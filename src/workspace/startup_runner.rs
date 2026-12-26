//! Owned multi-service process manager for starting and stopping analyzed projects.
use super::profile::{validate_command, validate_loopback_http_url, validate_relative_path};
use super::startup_plan::{ServiceRole, StartupService};
use crate::runtime;
use crate::universal_qa::probe_loopback_http;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const MAX_LOG_LINES: usize = 80;
const MAX_LOG_CHARS: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceRunStatus {
    Starting,
    Ready,
    Exited,
    Failed,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunningServiceSnapshot {
    pub id: String,
    pub name: String,
    pub role: ServiceRole,
    pub status: ServiceRunStatus,
    pub pid: Option<u32>,
    pub url: Option<String>,
    pub command_display: String,
    pub recent_logs: Vec<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSessionSnapshot {
    pub workspace_id: Option<String>,
    pub running: bool,
    pub services: Vec<RunningServiceSnapshot>,
    pub primary_frontend_url: Option<String>,
    pub primary_backend_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceHealthCheck {
    pub id: String,
    pub name: String,
    pub role: ServiceRole,
    pub process_alive: bool,
    pub pid: Option<u32>,
    pub url: Option<String>,
    pub http_status: Option<u16>,
    pub latency_ms: Option<u64>,
    pub reachable: bool,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectHealthReport {
    pub workspace_id: String,
    pub any_running: bool,
    pub all_reachable: bool,
    pub checks: Vec<ServiceHealthCheck>,
    pub summary: String,
}

struct OwnedProjectService {
    id: String,
    name: String,
    role: ServiceRole,
    url: Option<String>,
    command_display: String,
    child: Option<Child>,
    pid: u32,
    start_id: Option<u64>,
    status: ServiceRunStatus,
    error: Option<String>,
    logs: Arc<Mutex<VecDeque<String>>>,
}

#[derive(Default)]
pub struct ProjectStartupManager {
    workspace_id: Option<String>,
    services: Vec<OwnedProjectService>,
}

impl ProjectStartupManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start_services(
        &mut self,
        workspace_id: &str,
        root: &Path,
        services: &[StartupService],
    ) -> Result<ProjectSessionSnapshot, String> {
        if services.is_empty() {
            return Err("No services selected to start.".into());
        }
        self.stop_all();
        self.workspace_id = Some(workspace_id.to_owned());

        for svc in services {
            if !svc.can_auto_start {
                self.stop_all();
                return Err(format!("Service '{}' is not auto-startable.", svc.name));
            }
            let cmd_spec = svc
                .command
                .as_ref()
                .ok_or_else(|| format!("Service '{}' has no start command.", svc.name))?;
            validate_command(cmd_spec, root)?;
            if let Some(ready_url) = svc.ready_url.as_deref() {
                validate_loopback_http_url(ready_url)?;
            }

            let cwd = if cmd_spec.cwd.trim().is_empty() {
                root.to_path_buf()
            } else {
                root.join(validate_relative_path(&cmd_spec.cwd)?)
            };

            let command_display = if cmd_spec.args.is_empty() {
                cmd_spec.command.clone()
            } else {
                format!("{} {}", cmd_spec.command, cmd_spec.args.join(" "))
            };

            if let Some(ready_url) = svc.ready_url.as_deref()
                && let Ok((http_status, _)) =
                    probe_loopback_http("GET", ready_url, None, "startup-precheck")
                && ((200..400).contains(&http_status)
                    || matches!(http_status, 401 | 403 | 404 | 405))
            {
                let logs = Arc::new(Mutex::new(VecDeque::from([format!(
                    "Attached to already-running service at {ready_url} (HTTP {http_status})."
                )])));
                self.services.push(OwnedProjectService {
                    id: svc.id.clone(),
                    name: svc.name.clone(),
                    role: svc.role.clone(),
                    url: svc.url.clone(),
                    command_display,
                    child: None,
                    pid: 0,
                    start_id: None,
                    status: ServiceRunStatus::Ready,
                    error: None,
                    logs,
                });
                continue;
            }

            let mut cmd = Command::new(&cmd_spec.command);
            cmd.args(&cmd_spec.args)
                .current_dir(cwd)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            runtime::apply_sanitized_env(&mut cmd);
            if let Some(port) = svc.port {
                cmd.env("PORT", port.to_string()).env("HOST", "127.0.0.1");
            }
            runtime::configure_detached_stdio_and_flags(&mut cmd);

            let mut child = match cmd.spawn() {
                Ok(child) => child,
                Err(err) => {
                    self.stop_all();
                    return Err(format!("Failed to start '{}': {err}", svc.name));
                }
            };

            let pid = child.id();
            let start_id = runtime::process_start_identity(pid);
            let logs = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOG_LINES)));
            if let Some(stdout) = child.stdout.take() {
                spawn_log_reader(stdout, Arc::clone(&logs));
            }
            if let Some(stderr) = child.stderr.take() {
                spawn_log_reader(stderr, Arc::clone(&logs));
            }

            let mut error = None;
            let status = if let Some(ready_url) = svc.ready_url.as_deref() {
                let timeout = Duration::from_secs(cmd_spec.timeout_secs.min(25));
                match wait_ready(ready_url, timeout, &mut child) {
                    Ok(()) => ServiceRunStatus::Ready,
                    Err(err) => {
                        error = Some(err);
                        ServiceRunStatus::Failed
                    }
                }
            } else {
                ServiceRunStatus::Ready
            };

            self.services.push(OwnedProjectService {
                id: svc.id.clone(),
                name: svc.name.clone(),
                role: svc.role.clone(),
                url: svc.url.clone(),
                command_display,
                child: Some(child),
                pid,
                start_id,
                status,
                error,
                logs,
            });
        }

        Ok(self.snapshot())
    }

    pub fn status(&mut self) -> ProjectSessionSnapshot {
        for svc in &mut self.services {
            if let Some(child) = svc.child.as_mut()
                && let Ok(Some(exit)) = child.try_wait()
            {
                if svc.status == ServiceRunStatus::Starting || svc.status == ServiceRunStatus::Ready
                {
                    svc.status = if exit.success() {
                        ServiceRunStatus::Exited
                    } else {
                        ServiceRunStatus::Failed
                    };
                    if !exit.success() && svc.error.is_none() {
                        svc.error = Some(format!("Process exited with {exit}."));
                    }
                }
                svc.child = None;
            }
        }
        self.snapshot()
    }

    pub fn stop_all(&mut self) -> ProjectSessionSnapshot {
        for svc in &mut self.services {
            if let Some(mut child) = svc.child.take() {
                let _ = runtime::terminate_owned_tree(&mut child, svc.pid, svc.start_id);
                svc.status = ServiceRunStatus::Stopped;
            }
        }
        let snap = self.snapshot();
        self.services.clear();
        self.workspace_id = None;
        snap
    }

    pub fn verify_running(&mut self, workspace_id: &str) -> ProjectHealthReport {
        let snap = self.status();
        if snap.workspace_id.as_deref() != Some(workspace_id) || snap.services.is_empty() {
            return ProjectHealthReport {
                workspace_id: workspace_id.to_owned(),
                any_running: false,
                all_reachable: false,
                checks: Vec::new(),
                summary: "No services are currently started for this project in QA Forge Studio. Click Start Project to launch them.".into(),
            };
        }

        let mut checks = Vec::with_capacity(snap.services.len());
        for svc in snap.services {
            let process_alive = matches!(
                svc.status,
                ServiceRunStatus::Starting | ServiceRunStatus::Ready
            );
            let (http_status, latency_ms, reachable, detail) = if let Some(url) = svc.url.as_deref()
            {
                let started = Instant::now();
                match probe_loopback_http("GET", url, None, "verify-running") {
                    Ok((status, _)) => {
                        let ms = started.elapsed().as_millis() as u64;
                        let ok_status =
                            (200..400).contains(&status) || matches!(status, 401 | 403 | 404 | 405);
                        (
                            Some(status),
                            Some(ms),
                            process_alive && ok_status,
                            format!("HTTP {status} in {ms} ms"),
                        )
                    }
                    Err(err) => (None, None, false, err),
                }
            } else {
                let detail = if process_alive {
                    "Process alive (no HTTP URL configured)".into()
                } else {
                    "Process not running".into()
                };
                (None, None, process_alive, detail)
            };

            checks.push(ServiceHealthCheck {
                id: svc.id,
                name: svc.name,
                role: svc.role,
                process_alive,
                pid: svc.pid,
                url: svc.url,
                http_status,
                latency_ms,
                reachable,
                detail,
            });
        }

        let any_running = checks.iter().any(|c| c.process_alive);
        let all_reachable = !checks.is_empty() && checks.iter().all(|c| c.reachable);
        let running_count = checks.iter().filter(|c| c.process_alive).count();
        let reachable_count = checks.iter().filter(|c| c.reachable).count();
        let summary = format!(
            "{} of {} service(s) running; {} of {} reachable.",
            running_count,
            checks.len(),
            reachable_count,
            checks.len()
        );

        ProjectHealthReport {
            workspace_id: workspace_id.to_owned(),
            any_running,
            all_reachable,
            checks,
            summary,
        }
    }

    fn snapshot(&self) -> ProjectSessionSnapshot {
        let services: Vec<RunningServiceSnapshot> = self
            .services
            .iter()
            .map(|svc| {
                let recent_logs = svc
                    .logs
                    .lock()
                    .map(|buf| buf.iter().cloned().collect())
                    .unwrap_or_default();
                RunningServiceSnapshot {
                    id: svc.id.clone(),
                    name: svc.name.clone(),
                    role: svc.role.clone(),
                    status: svc.status.clone(),
                    pid: (svc.pid != 0).then_some(svc.pid),
                    url: svc.url.clone(),
                    command_display: svc.command_display.clone(),
                    recent_logs,
                    error: svc.error.clone(),
                }
            })
            .collect();

        let running = services.iter().any(|s| {
            matches!(
                s.status,
                ServiceRunStatus::Starting | ServiceRunStatus::Ready
            )
        });
        let primary_frontend_url = services
            .iter()
            .find(|s| s.role == ServiceRole::Frontend)
            .and_then(|s| s.url.clone());
        let primary_backend_url = services
            .iter()
            .find(|s| s.role == ServiceRole::Backend)
            .and_then(|s| s.url.clone());

        ProjectSessionSnapshot {
            workspace_id: self.workspace_id.clone(),
            running,
            services,
            primary_frontend_url,
            primary_backend_url,
        }
    }
}

impl Drop for ProjectStartupManager {
    fn drop(&mut self) {
        self.stop_all();
    }
}

fn spawn_log_reader<R: std::io::Read + Send + 'static>(
    stream: R,
    logs: Arc<Mutex<VecDeque<String>>>,
) {
    thread::spawn(move || {
        let reader = BufReader::new(stream);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed: String = line.chars().take(MAX_LOG_CHARS).collect();
            if let Ok(mut buf) = logs.lock() {
                if buf.len() >= MAX_LOG_LINES {
                    buf.pop_front();
                }
                buf.push_back(trimmed);
            }
        }
    });
}

fn wait_ready(url: &str, timeout: Duration, child: &mut Child) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|e| format!("Checking process status: {e}"))?
        {
            return Err(format!("Process exited before readiness ({status})."));
        }
        if let Ok((status, _)) = probe_loopback_http("GET", url, None, "startup-ready")
            && ((200..400).contains(&status) || matches!(status, 401 | 403 | 404 | 405))
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("Timed out waiting for {url}."));
        }
        thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::profile::ProcessCommand;
    use std::fs;
    use std::net::TcpListener;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn starts_polls_and_stops_owned_service() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("qaforge-runner-{nanos}"));
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();

        let port = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let script = format!(
            "import http from 'node:http';\nconst s = http.createServer((req, res) => {{ res.writeHead(200); res.end('ok'); }});\ns.listen({port}, '127.0.0.1', () => console.log('READY_LOG'));\n"
        );
        fs::write(root.join("server.mjs"), script).unwrap();

        let url = format!("http://127.0.0.1:{port}/");
        let svc = StartupService {
            id: "node-test".into(),
            name: "Test Server".into(),
            role: ServiceRole::Backend,
            framework: "node".into(),
            cwd: String::new(),
            command: Some(ProcessCommand {
                command: "node".into(),
                args: vec!["server.mjs".into()],
                cwd: String::new(),
                timeout_secs: 10,
            }),
            url: Some(url.clone()),
            ready_url: Some(url.clone()),
            port: Some(port),
            env_hints: Vec::new(),
            missing_deps: None,
            evidence: vec!["server.mjs".into()],
            can_auto_start: true,
            notes: Vec::new(),
        };

        let mut mgr = ProjectStartupManager::new();
        let snap = mgr.start_services("ws-test", &root, &[svc]).unwrap();
        assert!(snap.running);
        assert_eq!(snap.services.len(), 1);
        assert_eq!(snap.services[0].status, ServiceRunStatus::Ready);

        // Give log reader a brief moment if needed, then stop.
        thread::sleep(Duration::from_millis(50));
        let status_snap = mgr.status();
        assert!(
            status_snap.services[0]
                .recent_logs
                .iter()
                .any(|l| l.contains("READY_LOG"))
        );

        let health = mgr.verify_running("ws-test");
        assert!(health.any_running);
        assert!(health.all_reachable);
        assert_eq!(health.checks[0].http_status, Some(200));

        let stopped = mgr.stop_all();
        assert!(!stopped.running);
        assert!(!mgr.verify_running("ws-test").any_running);
        assert!(probe_loopback_http("GET", &url, None, "after-stop").is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
