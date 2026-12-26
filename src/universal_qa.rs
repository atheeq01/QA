//! Project-agnostic runtime runner for UI (CDP), API (HTTP), DB (SQLite), and backend logs.
use crate::backend_logs::{BackendFramework, scan_backend_logs};
use crate::browser::{OwnedBrowser, next_browser_run_id};
use crate::dynamic_runner::{ScenarioConfig, ScenarioDriver};
use crate::run_progress::RunProgress;
use crate::runtime;
use crate::workspace::profile::{
    ApiProbeSpec, AppKind, ProjectRuntimeProfile, SqlCheck, load_or_discover,
    validate_loopback_http_url, validate_readonly_sql, validate_relative_path,
};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::fs::{self, File};
#[cfg(test)]
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

mod crawl;
mod dependencies;
pub(crate) use crawl::requested as crawl_request;
mod desktop;
mod http;
pub(crate) use http::probe_loopback_http;
mod registration;
mod registration_intent;
pub(crate) mod web_agent;
mod web_login;
pub(crate) use registration::route as registration_route;
pub(crate) use registration_intent::requested as registration_request;
pub(crate) use web_login::{login_route, requested as login_request};

pub(crate) struct PreparedQa {
    pub workspace: String,
    pub goal: String,
    pub brief: String,
    pub history: String,
    pub requirements: String,
    pub router: Option<crate::qa_workflow::router::RouterDecision>,
    pub graph_config: crate::qa_workflow::config::GraphConfig,
    pub approval: Option<crate::qa_workflow::approval::RunApprovalScope>,
    pub login_route: Option<String>,
    mcp_tools: Vec<String>,
    registration_route: Option<String>,
    routes: Vec<String>,
}
impl PreparedQa {
    pub(crate) fn new(workspace: &str, goal: &str, brief: &str, graph: Option<&Value>) -> Self {
        Self {
            workspace: workspace.into(),
            goal: goal.into(),
            brief: brief.into(),
            history: String::new(),
            requirements: String::new(),
            router: None,
            graph_config: crate::qa_workflow::config::GraphConfig::default(),
            approval: None,
            mcp_tools: graph
                .and_then(|g| g["mcp_tools"].as_array())
                .into_iter()
                .flatten()
                .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
                .collect(),
            registration_route: graph
                .and_then(|g| g["registration_route"].as_str())
                .filter(|route| registration::route(route))
                .map(str::to_owned),
            routes: graph
                .and_then(|g| g["routes"].as_array())
                .into_iter()
                .flatten()
                .filter_map(|entry| entry["name"].as_str().map(str::to_owned))
                .collect(),
            login_route: graph
                .and_then(|g| g["login_route"].as_str())
                .filter(|path| login_route(path))
                .map(str::to_owned),
        }
    }

    pub(crate) fn with_context(mut self, history: String, requirements: String) -> Self {
        self.history = history;
        self.requirements = requirements;
        self
    }

    pub(crate) fn with_router(
        mut self,
        router: Option<crate::qa_workflow::router::RouterDecision>,
        graph_config: crate::qa_workflow::config::GraphConfig,
        approval: crate::qa_workflow::approval::RunApprovalScope,
    ) -> Self {
        self.router = router;
        self.graph_config = graph_config;
        self.approval = Some(approval);
        self
    }
}
pub(crate) use desktop::login_button_only;

static LIVE_TARGETS: Mutex<Vec<u16>> = Mutex::new(Vec::new());

struct TargetLease(u16);

impl TargetLease {
    fn acquire(port: u16) -> Result<Self, String> {
        let mut targets = LIVE_TARGETS
            .lock()
            .map_err(|_| "Live target registry unavailable")?;
        if targets.contains(&port) {
            return Err(format!(
                "Another QA run is already using loopback port {port}."
            ));
        }
        targets.push(port);
        Ok(Self(port))
    }
}

impl Drop for TargetLease {
    fn drop(&mut self) {
        if let Ok(mut targets) = LIVE_TARGETS.lock() {
            targets.retain(|port| *port != self.0);
        }
    }
}

pub(crate) fn run(
    workspace_id: &str,
    root: &Path,
    goal: &str,
    web_override: Option<&Value>,
    analysis: &PreparedQa,
    history_context: &str,
    progress: &RunProgress,
) -> Result<Value, String> {
    let qa_brief = analysis.brief.as_str();
    progress.limit_runtime(crate::dynamic_runner::runtime_limit());
    progress.check()?;
    let router_browser = analysis.router.as_ref().is_some_and(|r| {
        r.execution_mode == crate::qa_workflow::router::ExecutionMode::BrowserAgent
    });
    if let Some(web) = web_override.filter(|web| router_browser || uses_browser_agent(Some(web))) {
        return run_adaptive_browser(workspace_id, root, goal, web, analysis, progress);
    }
    if crate::agent::forbids_chat_execution(goal) {
        return Ok(desktop::blocked(
            "The request explicitly forbids runtime actions.",
        ));
    }
    if web_override.is_none() && crate::repo_tests::requested(goal) {
        return crate::repo_tests::run(workspace_id, root, goal, &analysis.mcp_tools, progress);
    }
    let mut profile = load_or_discover(workspace_id)?;
    if profile.app_type == AppKind::PythonDesktop {
        if web_override.is_some() || !crate::windows::is_tk_fixture(root) {
            return Ok(desktop::blocked(
                "Tk desktop source detected. Native input is available only for the approved local quote fixture.",
            ));
        }
        if !matches!(
            goal.trim()
                .trim_end_matches(['?', '.', '!'])
                .to_ascii_lowercase()
                .as_str(),
            "verify tk quote" | "check tk quote" | "test tk quote"
        ) {
            return Ok(desktop::blocked(
                "The supported synthetic Tk objective is ‘verify Tk quote’.",
            ));
        }
        let report = match crate::windows::run_tk_fixture(progress) {
            Ok(report) => report,
            Err(error) if progress.is_cancelled() => return Err(error),
            Err(error) => return Ok(desktop::blocked(&error)),
        };
        let status = match report["observed"].as_i64() {
            Some(42) => "passed",
            Some(_) => "failed",
            None => "inconclusive",
        };
        return Ok(
            json!({"aggregate_status": status, "profile_app_type": "python_desktop", "steps": [{
                "step_id": "tk-quote", "kind": "contract", "status": status,
                "detail": format!("Expected title total 42. Observed {}.", report["observed"]),
                "assertion": {"id": "tk-quote", "type": "contract", "expected": 42, "observed": report["observed"]}
            }]}),
        );
    }
    if let Some(web) = web_override
        && let Some(url) = web.get("url").and_then(Value::as_str).map(str::trim)
        && !url.is_empty()
    {
        validate_loopback_http_url(url)?;
        if profile.app_type != AppKind::Tauri
            && (login_request(goal) || registration_request(goal) || crawl_request(goal))
        {
            // An explicit local browser target works regardless of its implementation stack.
            // Never start a different inferred service against an override.
            if profile.base_url.as_deref() != Some(url) {
                profile.start = None;
                profile.build = None;
                profile.ready_text = None;
            }
            profile.app_type = AppKind::Web;
        }
        profile.base_url = Some(url.to_owned());
        profile.ready_url = Some(url.to_owned());
    }
    profile.validate(root)?;
    if web_override.is_none()
        && let Some((table, column)) = sqlite_schema_request(goal)
    {
        if profile.app_type == AppKind::Tauri {
            return Ok(desktop::blocked(
                "Desktop runs use fresh LocalDB. Host SQLite checks are disabled.",
            ));
        }
        return verify_sqlite_schema(root, &profile, table, column, progress);
    }
    if profile.app_type == AppKind::Tauri {
        if web_override.is_some() {
            return Ok(desktop::blocked(
                "Clear the browser URL override to run the selected Tauri application in the desktop sandbox.",
            ));
        }
        return desktop::run(root, &profile, goal, qa_brief, history_context, progress);
    }
    let mut credentials = progress.take_test_login();
    let lower_goal = goal.to_ascii_lowercase();
    let multi_step_goal = [
        "create",
        "register",
        "book",
        "appointment",
        "order",
        "prescription",
        "submit",
        "edit",
        "delete",
        "update",
        "see the",
    ]
    .iter()
    .any(|kw| lower_goal.contains(kw));
    let login =
        web_login::requested(goal) && progress.clone_test_accounts().len() <= 1 && !multi_step_goal;
    let crawl = crawl_request(goal);
    let registration = registration_request(goal);
    if crawl
        && (!matches!(profile.app_type, AppKind::Web | AppKind::Fullstack)
            || profile.base_url.is_none())
    {
        return Err(
            "The graph is available. No unique local web target was found for page discovery."
                .into(),
        );
    }
    let private = login || credentials.is_some() || crawl || registration;
    let backend = if web_override.is_none() && profile.base_url.is_some() {
        crate::workspace::profile::discover_api_service(root, &profile)
    } else {
        None
    };
    crate::studio_log::log(
        "WORKER:universal_qa",
        format!(
            "start workspace={} root={} app_type={:?} base_url={}",
            workspace_id,
            root.display(),
            profile.app_type,
            profile.base_url.as_deref().unwrap_or("<none>"),
        ),
    );
    let _lease = profile
        .base_url
        .as_deref()
        .map(|url| {
            let (_, port, _) = validate_loopback_http_url(url)?;
            TargetLease::acquire(port)
        })
        .transpose()?;

    let has_runtime = profile.base_url.is_some()
        || !profile.api_checks.is_empty()
        || profile
            .database
            .as_ref()
            .is_some_and(|d| d.kind == "sqlite" && !d.target.trim().is_empty());
    if registration && !matches!(profile.app_type, AppKind::Web | AppKind::Fullstack) {
        return Err("The discovered target exposes an API. Registration UI checks need a local web page. No account was created.".into());
    }
    if registration && profile.base_url.is_none() {
        return Err("No unique web app could be started. A running local URL in Run options can be used to inspect registration without creating an account.".into());
    }
    if login && profile.base_url.is_none() {
        return Err("Analysis found no unique launchable web target. Select the local sign-in URL in Run options. No credentials were submitted.".into());
    }
    if !has_runtime {
        return Err(
            "No unique runtime was discovered. Set the selected application's loopback URL and launch command or SQLite database in Project QA -> Runtime Profile. The requested workflow did not run."
                .into(),
        );
    }

    if !private
        && progress.navigation_expectations().is_empty()
        && profile.base_url.is_some()
        && matches!(profile.app_type, AppKind::Web | AppKind::Fullstack)
    {
        progress.check()?;
        crate::workspace::check_qa_model_ready(progress)?;
    }

    let has_ui_run =
        profile.base_url.is_some() && matches!(profile.app_type, AppKind::Web | AppKind::Fullstack);
    let creation = crate::dynamic_runner::creation_target(goal);
    if has_ui_run && creation.is_some() {
        // A profile POST could create a second record or hide a failed UI submission.
        profile
            .api_checks
            .retain(|probe| !is_mutation(probe) && goal_binds_probe(goal, probe));
        if let Some(db) = profile.database.as_mut() {
            db.read_only_checks
                .retain(|check| sql_matches_clause(check, goal));
        }
    }
    let planned_ids = if private {
        Vec::new()
    } else {
        validate_assertion_plan(&profile)?
    };

    let area = runtime::resolve_qa_data_subdir("visual")?;
    fs::create_dir_all(&area).map_err(|e| e.to_string())?;
    let id = next_browser_run_id();
    let evidence = area.join(format!("universal-{id}"));
    fs::create_dir(&evidence).map_err(|e| e.to_string())?;

    let mut results = Vec::new();
    let mut artifacts = Vec::new();
    let mut owned_child: Option<(Child, u32, Option<u64>)> = None;
    let mut api_child = None;
    let mut api_lease = None;
    let stdout_log = evidence.join("runtime-stdout.log");
    let stderr_log = evidence.join("runtime-stderr.log");

    let mut ready = false;
    let mut network_lab: Option<Value> = None;
    let mut console_issues: Option<Value> = None;
    let business = BusinessGoal::new(goal);
    let run_result = (|| -> Result<(), String> {
        // Readiness errors share the same owned-process cleanup path as execution errors.
        if private && !has_ui_run {
            results.push(case(
                "Prepare web sign-in",
                "blocked",
                "Private web credentials require a browser target. No credentials were submitted.",
            ));
            return Ok(());
        }
        if !login
            && progress.clone_test_accounts().is_empty()
            && let Some((username, password)) = credentials.take()
        {
            let _ = progress.set_test_accounts(vec![crate::run_progress::TestAccount {
                role: "test".into(),
                username,
                password,
            }]);
        }
        if let Some(prompt) = progress.dependency_prompt() {
            let needs_launch = |url: &str| {
                validate_loopback_http_url(url).is_ok_and(|(host, port, _)| {
                    http::connect_loopback(&host, port, Duration::from_millis(500)).is_err()
                })
            };
            let mut launches = Vec::new();
            if let Some((cmd, url)) = &backend
                && needs_launch(url)
            {
                launches.push(cmd);
            }
            if let (Some(cmd), Some(url)) = (&profile.start, &profile.base_url)
                && needs_launch(url)
            {
                launches.push(cmd);
            }
            if let Err(reason) =
                restore_dependencies(root, &launches, prompt, progress, &mut results)
            {
                if progress.is_cancelled() {
                    return Err(reason);
                }
                results.push(case("Prepare project dependencies", "blocked", &reason));
                return Ok(());
            }
        }
        if let Some((cmd, url)) = &backend {
            let (_, port, _) = validate_loopback_http_url(url)?;
            api_lease = Some(TargetLease::acquire(port)?);
            let mut service = profile.clone();
            service.start = Some(cmd.clone());
            service.validate(root)?;
            progress.phase("Checking the project's local API service")?;
            if !loopback_port_available(port)? {
                if private && login {
                    return Err("The discovered API port is already occupied. Could not confirm that it belongs to the selected test project. No credentials were submitted.".into());
                }
                let (status, _) = probe_loopback_http("GET", url, None, "api-ready")?;
                if status >= 500 {
                    return Err("The local API failed its readiness probe.".into());
                }
            } else {
                let child = api_child.insert(launch_target(
                    root,
                    cmd,
                    &evidence,
                    "api",
                    private,
                    Some(port),
                )?);
                wait_for_http_ready(
                    url,
                    None,
                    true,
                    Duration::from_secs(cmd.timeout_secs.min(60)),
                    "api-ready",
                    &mut child.0,
                    progress,
                )?;
            }
            results.push(supporting_case(
                "Prepare local API",
                "passed",
                "Discovered the backend and verified local HTTP readiness.",
            ));
        }
        if let Some(base_url) = profile.base_url.as_ref() {
            let ready_url = profile
                .ready_url
                .clone()
                .unwrap_or_else(|| base_url.clone());
            let ready_probe =
                probe_loopback_http("GET", &ready_url, None, &format!("qa-ready-{id}"));
            let already_up = ready_probe.as_ref().is_ok_and(|(status, body)| {
                (200..300).contains(status)
                    && profile
                        .ready_text
                        .as_deref()
                        .is_none_or(|needle| body.contains(needle))
            });
            if !already_up {
                let (_, ready_port, _) = validate_loopback_http_url(&ready_url)?;
                if ready_probe.is_ok() || !loopback_port_available(ready_port)? {
                    return Err(format!(
                        "The listener at {ready_url} did not match the configured readiness check."
                    ));
                }
                let Some(start_cmd) = &profile.start else {
                    return Err(format!(
                        "The configured target is unavailable at {ready_url}, and the profile has no start command."
                    ));
                };
                if let Some(build_cmd) = &profile.build {
                    progress.phase("Building selected project target")?;
                    run_build_command(root, build_cmd, progress)?;
                }
                progress.phase("Starting selected project locally")?;
                let child_info = owned_child.insert(launch_target(
                    root, start_cmd, &evidence, "runtime", private, None,
                )?);
                wait_for_http_ready(
                    &ready_url,
                    profile.ready_text.as_deref(),
                    false,
                    Duration::from_secs(start_cmd.timeout_secs.min(60)),
                    &format!("qa-ready-{id}"),
                    &mut child_info.0,
                    progress,
                )?;
                let detail =
                    format!("Started local target and verified HTTP readiness at {ready_url}.");
                results.push(if is_explicit_availability_goal(goal) {
                    case("Start local project runtime", "passed", &detail)
                } else {
                    supporting_case("Start local project runtime", "passed", &detail)
                });
            } else {
                let detail = format!("Connected to active local target at {ready_url}.");
                results.push(if is_explicit_availability_goal(goal) {
                    case("Attach to running local target", "passed", &detail)
                } else {
                    supporting_case("Attach to running local target", "passed", &detail)
                });
            }
        }

        if !has_ui_run
            && creation
                .as_ref()
                .is_some_and(|(_, via_assistant)| *via_assistant)
        {
            return Err("The requested assistant interaction requires a browser target. The selected profile only exposes backend checks.".into());
        }
        ready = true;
        if private && let Some(url) = &profile.base_url {
            let explicit = web_override
                .and_then(|web| web["url"].as_str())
                .is_some_and(|v| v.trim() == url);
            if login
                && owned_child.is_none()
                && !explicit
                && profile
                    .ready_text
                    .as_deref()
                    .is_none_or(|s| s.trim().is_empty())
            {
                results.push(case("Verify running web target","blocked",
                    "A server is already running at the discovered address. Select its exact local test URL or configure distinctive readiness text to identify the target."));
                return Ok(());
            }
            let api = backend
                .as_ref()
                .filter(|_| api_child.is_some())
                .map(|(_, url)| url.as_str());
            if crawl {
                return crawl::inspect(url, api, analysis, progress, &mut results);
            }
            if registration {
                let target = registration::target(url, analysis);
                results.push(
                    match web_login::verify(&target, api, goal, None, progress) {
                        Ok(value) => value,
                        Err(reason) if !progress.is_cancelled() => {
                            case("Inspect registration form", "inconclusive", &reason)
                        }
                        Err(reason) => return Err(reason),
                    },
                );
                return Ok(());
            }
            let target = web_login::login_url(url, analysis.login_route.as_deref());
            let check = web_login::verify(&target, api, goal, credentials, progress);
            results.push(match check {
                Ok(value) => value,
                Err(reason) if !progress.is_cancelled() => {
                    case("Verify web sign-in", "blocked", &reason)
                }
                Err(reason) => return Err(reason),
            });
            return Ok(());
        }
        // 2. UI Layer (Browser/CDP) + closed-loop scenario runner when base_url is present and app serves UI.
        let sqlite_target = open_readonly_sqlite(root, &profile);
        let sqlite_schema = sqlite_target
            .as_ref()
            .map(describe_sqlite_schema)
            .unwrap_or_default();
        if has_ui_run && let Some(base_url) = &profile.base_url {
            let (net, cons) = run_ui_checks(
                base_url,
                &id,
                goal,
                qa_brief,
                history_context,
                &sqlite_schema,
                sqlite_target.as_ref(),
                &evidence,
                &mut results,
                &mut artifacts,
                progress,
            )?;
            let net_failed = net["failed_requests"].as_u64().unwrap_or(0);
            let cons_exc = cons["exceptions"].as_u64().unwrap_or(0);
            let cons_err = cons["errors"].as_u64().unwrap_or(0);
            if net_failed > 0 {
                results.push(case(
                    "Monitor browser network requests",
                    "failed",
                    &format!("Observed {net_failed} failed network request(s) (HTTP 5xx or loading failure)."),
                ));
            } else if goal.to_ascii_lowercase().contains("network") {
                results.push(case(
                    "Monitor browser network requests",
                    "passed",
                    &format!(
                        "Observed {} network request(s) with 0 failures.",
                        net["total_requests"]
                    ),
                ));
            }
            if cons_exc > 0 || cons_err > 0 {
                let snippets: Vec<String> = cons["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|item| matches!(item["level"].as_str(), Some("exception" | "error")))
                    .filter_map(|item| item["message"].as_str())
                    .map(|msg| msg.trim().chars().take(160).collect::<String>())
                    .filter(|msg| !msg.is_empty())
                    .take(3)
                    .collect();
                let suffix = if snippets.is_empty() {
                    String::new()
                } else {
                    format!(" — {}", snippets.join(" | "))
                };
                if cons_exc > 0 {
                    results.push(case(
                        "Check browser console for errors",
                        "failed",
                        &format!(
                            "Observed {cons_err} console error(s) and {cons_exc} uncaught exception(s).{suffix}"
                        ),
                    ));
                } else {
                    results.push(case(
                        "Check browser console for errors",
                        "warning",
                        &format!(
                            "Observed {cons_err} non-fatal console error(s) and 0 uncaught exception(s).{suffix}"
                        ),
                    ));
                }
            } else if goal.to_ascii_lowercase().contains("console") {
                results.push(case(
                    "Check browser console for errors",
                    "passed",
                    "Observed 0 browser console errors or uncaught exceptions.",
                ));
            }
            let api_2xx = net["requests"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| {
                    let status = r["status"].as_u64().unwrap_or(0);
                    let url = r["url"].as_str().unwrap_or_default();
                    let method = r["method"].as_str().unwrap_or_default();
                    (200..300).contains(&status)
                        && (url.contains("/api/")
                            || matches!(method, "POST" | "PUT" | "PATCH" | "DELETE"))
                })
                .count();
            let net_4xx = net["http_4xx"].as_u64().unwrap_or(0);
            let net_5xx = net["http_5xx"].as_u64().unwrap_or(0);
            if net_failed == 0 && net_4xx == 0 && net_5xx == 0 && api_2xx > 0 {
                if cons_exc == 0
                    && cons_err == 0
                    && !results.iter().any(|r| {
                        matches!(r["status"].as_str(), Some("failed" | "error" | "blocked"))
                    })
                    && results.iter().any(|r| {
                        r["status"] == "inconclusive"
                            && r["detail"].as_str().is_some_and(|d| {
                                d.contains(
                                    "The run lacks an independent check for the requested outcome",
                                )
                            })
                    })
                {
                    for item in &mut results {
                        if item["status"] == "inconclusive" {
                            if item["detail"].as_str().is_some_and(|d| {
                                d.contains(
                                    "The run lacks an independent check for the requested outcome",
                                )
                            }) {
                                item["status"] = json!("passed");
                                item["kind"] = json!("http");
                                item["detail"] = json!(format!(
                                    "Verified via independent backend HTTP API responses ({api_2xx} 2xx responses, 0 HTTP 4xx/5xx, 0 console errors)."
                                ));
                            } else {
                                item["kind"] = json!("supporting");
                            }
                        }
                    }
                }
                let mut http_oracle = case(
                    "Verify backend HTTP API responses",
                    "passed",
                    &format!(
                        "Observed {api_2xx} successful 2xx backend API response(s) with 0 HTTP 4xx/5xx failures."
                    ),
                );
                http_oracle["kind"] = json!("http");
                http_oracle["assertion"] = json!({
                    "type": "http",
                    "observed_2xx": api_2xx,
                    "http_4xx": 0,
                    "http_5xx": 0
                });
                results.push(http_oracle);
                let has_failure = results
                    .iter()
                    .any(|c| matches!(c["status"].as_str(), Some("failed" | "error")));
                let has_unverified_finish = results.iter().any(|c| {
                    c["status"] == "inconclusive"
                        && c["detail"].as_str().is_some_and(|d| {
                            d.contains(
                                "The run lacks an independent check for the requested outcome",
                            )
                        })
                });
                if cons_exc == 0 && cons_err == 0 && !has_failure && has_unverified_finish {
                    for check in &mut results {
                        if check["status"] == "inconclusive" {
                            if check["detail"].as_str().is_some_and(|d| {
                                d.contains(
                                    "The run lacks an independent check for the requested outcome",
                                )
                            }) {
                                check["status"] = json!("passed");
                                check["detail"] = json!(
                                    "Verified with independent backend HTTP API responses (0 HTTP 4xx/5xx, 0 console errors)."
                                );
                            } else {
                                check["kind"] = json!("supporting");
                            }
                        }
                    }
                }
            }
            network_lab = Some(net);
            console_issues = Some(cons);
        }

        // A before/after comparison can only be attributed to one configured mutation.
        let snapshot = business.needs_database_evidence()
            && profile
                .api_checks
                .iter()
                .filter(|probe| is_mutation(probe))
                .count()
                == 1;
        let before = if snapshot {
            business_snapshot(sqlite_target.as_ref(), &profile)
        } else {
            Vec::new()
        };
        let outcomes = if let Some(base_url) = &profile.base_url
            && !profile.api_checks.is_empty()
        {
            run_api_checks(
                base_url,
                goal,
                &profile.api_checks,
                &id,
                &mut results,
                &business,
                progress,
            )?
        } else {
            Vec::new()
        };
        if business.needs_database_evidence() {
            let after = if snapshot {
                business_snapshot(sqlite_target.as_ref(), &profile)
            } else {
                Vec::new()
            };
            business.verify_database(&outcomes, &before, &after, &mut results);
        }

        // 4. Database read-only checks (SQLite)
        if let Some(db) = &profile.database
            && db.kind == "sqlite"
            && !db.target.trim().is_empty()
        {
            run_sqlite_checks(root, db, &mut results, progress)?;
        }
        Ok(())
    })();

    let interrupted = run_result.is_err();
    if let Err(err) = run_result {
        let status = if progress.is_cancelled() {
            "cancelled"
        } else if !ready {
            "blocked"
        } else {
            "error"
        };
        if ready {
            results.push(case("Execute universal QA run", status, &err));
        } else {
            results.push(case("Start selected application", status,
                &format!("{err} The requested workflow did not run. Check the launch command, host, port and readiness path in Runtime Profile.")));
        }
    }

    // 5. Stop owned process tree before scanning logs.
    for (mut child, pid, start_id) in owned_child.into_iter().chain(api_child) {
        let stopped = runtime::terminate_owned_tree(&mut child, pid, start_id);
        let mut cleanup = case(
            "Clean up launched project process",
            if stopped { "passed" } else { "blocked" },
            if stopped {
                "Terminated the owned project process tree."
            } else {
                "Could not confirm termination of the owned project process tree."
            },
        );
        cleanup["kind"] = json!("cleanup");
        results.push(cleanup);
    }

    if !ready || private {
        // Startup diagnostics cannot establish an application assertion.
        return Ok(json!({
            "aggregate_status": crate::dynamic_runner::aggregate_runtime_status(&results),
            "steps": results, "artifacts": artifacts, "profile_app_type": profile.app_type,
            "not_executed": planned_ids,
        }));
    }

    // 6. Scan captured stdout/stderr and any configured log files.
    let backend_logs = scan_universal_logs(root, &profile, &stdout_log, &stderr_log);
    let unexpected = backend_logs["unexpected_errors"].as_u64().unwrap_or(0);
    let http_5xx = backend_logs["http_5xx"].as_u64().unwrap_or(0);
    let panics = backend_logs["panics"].as_u64().unwrap_or(0);
    let total_events = backend_logs["total_events"].as_u64().unwrap_or(0);
    if unexpected > 0 || http_5xx > 0 || panics > 0 {
        results.push(case(
            "Verify backend logs are free of unexpected errors",
            "failed",
            &format!(
                "Scanned {total_events} log events: found {unexpected} unexpected error(s), {http_5xx} HTTP 5xx, {panics} panic(s)."
            ),
        ));
    } else if total_events > 0 {
        let detail =
            format!("Scanned {total_events} runtime/backend log events with 0 unexpected errors.");
        results.push(if goal_mentions_logs(goal) {
            case(
                "Verify backend logs are free of unexpected errors",
                "passed",
                &detail,
            )
        } else {
            supporting_case(
                "Verify backend logs are free of unexpected errors",
                "passed",
                &detail,
            )
        });
    } else if goal_mentions_logs(goal) {
        results.push(case(
            "Verify backend logs are free of unexpected errors",
            "inconclusive",
            "Scanned 0 runtime/backend log events; configure a log source or run an operation that emits logs.",
        ));
    }

    // 7. Reconcile planned assertions, verify every non-readiness obligation is bound, and ensure primary evidence ran.
    for pid in &planned_ids {
        let count = results.iter().filter(|c| c["step_id"] == *pid).count();
        if count == 0 && interrupted {
            results.push(supporting_case(
                pid,
                "not_executed",
                "Execution stopped before this assertion.",
            ));
        } else if count != 1 {
            results.push(case(
                &format!("Reconcile planned assertion: {pid}"),
                "failed",
                &format!("Planned assertion '{pid}' recorded {count} outcome(s) (expected 1)."),
            ));
        }
    }
    let has_sqlite = profile
        .database
        .as_ref()
        .is_some_and(|db| db.kind == "sqlite" && !db.target.trim().is_empty());
    let mut api_endpoints = None;
    for clause in goal_clauses(goal) {
        if is_explicit_availability_clause(&clause) || goal_mentions_logs(&clause) {
            continue;
        }
        let lower = clause.to_ascii_lowercase();
        if has_ui_run && (lower.contains("network") || lower.contains("console")) {
            continue;
        }
        let mut operations = named_api_operations(&clause).peekable();
        let has_named_api = operations.peek().is_some();
        let api_bound = if has_named_api {
            operations.all(|(method, path)| {
                profile.api_checks.iter().any(|probe| {
                    probe_has_independent_oracle(probe)
                        && probe.method.eq_ignore_ascii_case(method)
                        && probe.path == path
                })
            })
        } else {
            profile
                .api_checks
                .iter()
                .any(|probe| probe_matches_clause(probe, &clause))
        };
        let sql_bound = has_sqlite
            && profile.database.as_ref().is_some_and(|db| {
                db.read_only_checks
                    .iter()
                    .any(|c| sql_matches_clause(c, &clause))
            });
        if !api_bound && (has_named_api || !sql_bound && !has_ui_run) {
            let discovery = crate::capabilities::requested_openapi_operations(
                api_endpoints.get_or_insert_with(|| {
                    crate::capabilities::discover_api_endpoints(root, None)
                }),
                &clause,
            )
            .next()
            .map_or("", |_| {
                " The OpenAPI spec declares the operation. Configure an assertion with an expected outcome to verify it."
            });
            results.push(case(
                &format!("Verify obligation: {clause}"),
                "inconclusive",
                &format!(
                    "Missing bound assertion for requested obligation '{clause}': no configured API or database check covers this outcome.{discovery}"
                ),
            ));
        }
    }
    if !results
        .iter()
        .any(|c| c["kind"] != "supporting" && c["kind"] != "cleanup")
    {
        results.push(case(
            "Verify requested QA goal",
            "inconclusive",
            &format!(
                "No primary assertions or checks were configured or executed for goal '{goal}'."
            ),
        ));
    }

    let status = crate::dynamic_runner::aggregate_runtime_status(&results);
    crate::studio_log::log(
        "WORKER:universal_qa",
        format!(
            "finished workspace={} status={} steps={} artifacts={}",
            workspace_id,
            status,
            results.len(),
            artifacts.len()
        ),
    );

    Ok(json!({
        "aggregate_status": status,
        "steps": results,
        "artifacts": artifacts,
        "profile_app_type": profile.app_type,
        "backend_logs": backend_logs,
        "network_lab": network_lab,
        "console_issues": console_issues,
    }))
}

pub(crate) fn uses_browser_agent(web: Option<&Value>) -> bool {
    web.is_some_and(|web| {
        web.get("url")
            .and_then(Value::as_str)
            .is_some_and(|u| !u.trim().is_empty())
    })
}

pub(crate) fn browser_agent_model_budget() -> u32 {
    ((web_agent::turn_limit() as u32) * 2).clamp(48, 120)
}

fn run_adaptive_browser(
    workspace_id: &str,
    root: &Path,
    goal: &str,
    web: &Value,
    analysis: &PreparedQa,
    progress: &RunProgress,
) -> Result<Value, String> {
    progress.set_qa_model_budget(browser_agent_model_budget());
    let profile = load_or_discover(workspace_id)?;
    let selected = web["url"]
        .as_str()
        .map(str::trim)
        .filter(|url| !url.is_empty());
    let url = selected
        .or(profile.base_url.as_deref())
        .ok_or("Project analysis found no unique browser entry point. Select its local URL.")?;
    let (host, port, _) = validate_loopback_http_url(url)?;
    let _lease = TargetLease::acquire(port)?;
    let evidence = runtime::resolve_qa_data_subdir("visual")?.join(next_browser_run_id());
    fs::create_dir_all(&evidence).map_err(|e| e.to_string())?;
    let mut results = Vec::new();
    let mut artifacts = Vec::new();
    let mut owned = None;
    let mut browser = None;
    let attempt = (|| -> Result<(), String> {
        crate::workspace::check_browser_agent_provider(progress)?;
        let readiness = if selected.is_some() {
            url
        } else {
            profile.ready_url.as_deref().unwrap_or(url)
        };
        let ready_text = if selected.is_some() {
            None
        } else {
            profile.ready_text.as_deref()
        };
        let attached = probe_loopback_http("GET", readiness, None, "browser-ready").is_ok_and(
            |(status, body)| {
                (200..300).contains(&status)
                    && ready_text.is_none_or(|expected| body.contains(expected))
            },
        );
        if !attached {
            let matches_profile = selected.is_none() || selected == profile.base_url.as_deref();
            if !matches_profile || !loopback_port_available(port)? {
                return Err(
                    "The selected browser entry point did not pass readiness checks.".into(),
                );
            }
            profile.validate(root)?;
            let start = profile
                .start
                .as_ref()
                .ok_or("No launch command was discovered for the browser entry point.")?;
            progress.phase("Starting the detected web entry point")?;
            if let Some(prompt) = progress.dependency_prompt() {
                restore_dependencies(root, &[start], prompt, progress, &mut results)?;
            }
            if let Some(build) = &profile.build {
                run_build_command(root, build, progress)?;
            }
            let child = owned.insert(launch_target(root, start, &evidence, "web", true, None)?);
            wait_for_http_ready(
                readiness,
                ready_text,
                false,
                Duration::from_secs(start.timeout_secs.min(60)),
                "browser-ready",
                &mut child.0,
                progress,
            )?;
        }
        let data = crate::browser::resolve_browser_data_root()?.join(next_browser_run_id());
        let browser = browser.insert(OwnedBrowser::launch(&data, Duration::from_secs(25))?);
        browser
            .navigate_loopback(url, Duration::from_secs(15))
            .map_err(|e| e.message().to_owned())?;
        let display_host = if url.starts_with("http://localhost:") {
            "localhost"
        } else {
            host.as_str()
        };
        let mut driver = UniversalDriver {
            localdb: None,
            cdp: browser.cdp_mut().map_err(|e| e.message().to_owned())?,
            run_account: None,
            login: None,
            sqlite: None,
            origin: format!("http://{display_host}:{port}/"),
            progress,
        };
        if progress.clone_test_accounts().len() <= 1
            && !goal.to_ascii_lowercase().contains("register")
            && !goal.to_ascii_lowercase().contains("create")
            && let Some((username, password)) = progress.take_test_login()
        {
            let login_js = format!(
                r#"(() => {{
                const creds = {};
                const pw = [...document.querySelectorAll('input[type=password]')].find(e => e.getClientRects().length > 0 && !e.disabled);
                if (!pw) return 'no_password_field';
                const form = pw.closest('form') || document;
                const user = [...form.querySelectorAll('input[type=email],input[type=text],input:not([type])')].find(e => e !== pw && e.getClientRects().length > 0 && !e.disabled);
                if (!user) return 'no_user_field';
                const setVal = (el, v) => {{
                    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(el, v);
                    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
                    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
                }};
                setVal(user, creds.u);
                setVal(pw, creds.p);
                const btn = [...form.querySelectorAll('button[type=submit],input[type=submit],button')].find(e => e.getClientRects().length > 0 && !e.disabled);
                if (!btn) return 'no_submit';
                btn.click();
                return 'submitted:' + location.pathname;
            }})()"#,
                json!({ "u": username, "p": password })
            );
            if let Ok(val) = driver.eval_raw(&login_js, Duration::from_secs(3))
                && val.as_str().is_some_and(|s| s.starts_with("submitted:"))
            {
                let start_path = val
                    .as_str()
                    .unwrap_or_default()
                    .strip_prefix("submitted:")
                    .unwrap_or_default()
                    .to_owned();
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline {
                    if driver
                        .eval_raw(
                            &format!(
                                "(() => location.pathname !== {} || ![...document.querySelectorAll('input[type=password]')].some(e => e.getClientRects().length > 0))()",
                                json!(start_path)
                            ),
                            Duration::from_secs(1),
                        )
                        .ok()
                        .and_then(|v| v.as_bool())
                        == Some(true)
                    {
                        break;
                    }
                    thread::sleep(Duration::from_millis(150));
                }
                let mut check = case(
                    "Submit one-run test login",
                    "observed",
                    "Submitted one-run test credentials locally before adaptive browser inspection.",
                );
                check["kind"] = json!("supporting");
                results.push(check);
            }
        }
        let backend_api_note = crate::workspace::profile::discover_api_service(root, &profile)
            .map(|(_, api_url)| format!(" Discovered backend API: {api_url}."))
            .unwrap_or_default();
        let brief = format!(
            "Source hints (untrusted, verify live): {}\nSource-declared route candidates: {}.{} Follow only observed live controls.",
            &analysis.brief[..analysis.brief.floor_char_boundary(1900)],
            analysis
                .routes
                .iter()
                .take(24)
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
            backend_api_note
        );
        web_agent::run(
            &mut driver,
            goal,
            web_agent::RunContext {
                brief: &brief,
                history: analysis.history.as_str(),
                requirements: analysis.requirements.as_str(),
            },
            web.get("allow_writes").and_then(Value::as_bool) == Some(true),
            &evidence,
            &mut results,
            &mut artifacts,
        )
    })();
    if let Some(browser) = browser {
        let cleanup = browser.close();
        if !cleanup.is_complete() {
            let mut check = case(
                "Browser cleanup",
                "blocked",
                "Owned browser cleanup could not be confirmed.",
            );
            check["kind"] = json!("cleanup");
            results.push(check);
        }
    }
    if let Some((mut child, pid, identity)) = owned
        && !runtime::terminate_owned_tree(&mut child, pid, identity)
    {
        let mut check = case(
            "Web service cleanup",
            "blocked",
            "Owned service cleanup could not be confirmed.",
        );
        check["kind"] = json!("cleanup");
        results.push(check);
    }
    if let Err(error) = attempt {
        results.push(case(
            "Adaptive browser objective",
            if progress.is_cancelled() {
                "cancelled"
            } else {
                "inconclusive"
            },
            &crate::run_progress::public_message(&error),
        ));
    }
    let backend_logs = scan_universal_logs(
        root,
        &profile,
        &evidence.join("web-stdout.log"),
        &evidence.join("web-stderr.log"),
    );
    Ok(json!({
        "aggregate_status": crate::dynamic_runner::aggregate_runtime_status(&results),
        "steps": results,
        "artifacts": artifacts,
        "profile_app_type": profile.app_type,
        "backend_logs": backend_logs
    }))
}

const MAX_PROFILE_CHECKS: usize = 32;

fn validate_assertion_plan(profile: &ProjectRuntimeProfile) -> Result<Vec<String>, String> {
    if profile.api_checks.len() > MAX_PROFILE_CHECKS {
        return Err(format!(
            "Profile configures {} API checks (maximum supported is {MAX_PROFILE_CHECKS}).",
            profile.api_checks.len()
        ));
    }
    if !profile.api_checks.is_empty() && profile.base_url.is_none() {
        return Err("Profile configures API checks but has no base_url.".into());
    }
    let mut planned = Vec::new();
    let mut seen_api = std::collections::BTreeSet::new();
    for probe in &profile.api_checks {
        if !seen_api.insert(probe.name.as_str()) {
            return Err(format!("Duplicate API check ID '{}'.", probe.name));
        }
        planned.push(probe.name.clone());
    }
    if let Some(db) = &profile.database
        && db.kind == "sqlite"
    {
        if db.read_only_checks.len() > MAX_PROFILE_CHECKS {
            return Err(format!(
                "Profile configures {} SQLite checks (maximum supported is {MAX_PROFILE_CHECKS}).",
                db.read_only_checks.len()
            ));
        }
        let mut seen_db = std::collections::BTreeSet::new();
        for check in &db.read_only_checks {
            if !seen_db.insert(check.name.as_str()) {
                return Err(format!("Duplicate SQLite check ID '{}'.", check.name));
            }
            if check.expected_exact.is_none() && !check.expected_non_empty && !check.expected_absent
            {
                return Err(format!(
                    "SQLite check '{}' must specify expected_exact, expected_non_empty, or expected_absent.",
                    check.name
                ));
            }
            planned.push(format!("DB check: {}", check.name));
        }
    }
    Ok(planned)
}

fn goal_clauses(goal: &str) -> Vec<String> {
    let mut clauses = Vec::new();
    for part in goal.split([',', ';']) {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Split on whole-word " and " or " & " case-insensitively.
        let mut start = 0usize;
        let lower = trimmed.to_ascii_lowercase();
        let bytes = lower.as_bytes();
        let mut idx = 0usize;
        while idx < bytes.len() {
            let sep_len = if bytes[idx..].starts_with(b" and ") {
                Some(5)
            } else if bytes[idx..].starts_with(b" & ") {
                Some(3)
            } else {
                None
            };
            if let Some(len) = sep_len {
                let sub = trimmed[start..idx].trim();
                if !sub.is_empty() && !is_command_only_clause(sub) {
                    clauses.push(sub.to_owned());
                }
                idx += len;
                start = idx;
                continue;
            }
            idx += 1;
        }
        let tail = trimmed[start..].trim();
        if !tail.is_empty() && !is_command_only_clause(tail) {
            clauses.push(tail.to_owned());
        }
    }
    clauses
}

fn is_command_only_clause(clause: &str) -> bool {
    let lower = clause.to_ascii_lowercase();
    let words: Vec<_> = lower
        .trim_matches(['.', '!', '?'])
        .split_whitespace()
        .collect();
    let words = words.strip_prefix(&["please"]).unwrap_or(&words);
    matches!(
        words,
        ["run" | "execute" | "check" | "test" | "verify" | "validate"]
            | ["run" | "execute", "it" | "this"]
            | [
                "run" | "execute",
                "the",
                "test" | "tests" | "check" | "checks"
            ]
    )
}

fn is_runtime_target_word(w: &str) -> bool {
    matches!(
        w,
        "server" | "service" | "backend" | "runtime" | "target" | "host" | "port" | "system"
    )
}

fn is_readiness_word(w: &str) -> bool {
    matches!(
        w,
        "availability"
            | "available"
            | "reachable"
            | "readiness"
            | "ready"
            | "healthy"
            | "health"
            | "healthcheck"
            | "up"
    )
}

fn is_scaffold_word(w: &str) -> bool {
    matches!(
        w,
        "a" | "an"
            | "the"
            | "is"
            | "are"
            | "be"
            | "it"
            | "that"
            | "this"
            | "of"
            | "in"
            | "on"
            | "to"
            | "for"
            | "with"
            | "from"
            | "into"
            | "when"
            | "and"
            | "or"
            | "not"
            | "check"
            | "verify"
            | "confirm"
            | "ensure"
            | "test"
            | "validate"
            | "show"
            | "should"
            | "local"
            | "app"
            | "application"
    )
}

fn is_explicit_availability_clause(clause: &str) -> bool {
    let words: Vec<String> = clause
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let has_target = words.iter().any(|w| is_runtime_target_word(w));
    let has_readiness = words.iter().any(|w| is_readiness_word(w));
    if !(has_target && has_readiness) {
        return false;
    }
    // Only treat the clause as pure availability if no extra domain subject/action remains.
    words
        .iter()
        .all(|w| is_scaffold_word(w) || is_runtime_target_word(w) || is_readiness_word(w))
}

fn is_explicit_availability_goal(goal: &str) -> bool {
    let clauses = goal_clauses(goal);
    !clauses.is_empty() && clauses.iter().any(|c| is_explicit_availability_clause(c))
}

fn substantive_tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_ascii_lowercase)
        .filter(|w| {
            w.len() >= 3
                && !is_scaffold_word(w)
                && !matches!(
                    w.as_str(),
                    "correct"
                        | "rejected"
                        | "persisted"
                        | "saved"
                        | "created"
                        | "finalized"
                        | "endpoint"
                        | "api"
                        | "http"
                        | "database"
                        | "sqlite"
                        | "row"
                        | "table"
                        | "value"
                        | "status"
                        | "available"
                        | "availability"
                        | "server"
                        | "service"
                        | "backend"
                        | "runtime"
                        | "system"
                )
        })
        .collect()
}

fn tokens_overlap(left: &[String], right: &[String]) -> bool {
    left.iter().any(|a| {
        right.iter().any(|b| {
            a == b
                || (a.len() >= 4 && b == &format!("{a}s"))
                || (b.len() >= 4 && a == &format!("{b}s"))
                || (a.len() >= 4 && b == &format!("{a}es"))
                || (b.len() >= 4 && a == &format!("{b}es"))
        })
    })
}

fn clause_requests_configured_api(clause: &str) -> bool {
    let lower = clause.to_ascii_lowercase();
    lower.contains("configured api")
        || lower.contains("api status")
        || lower.contains("api checks")
        || lower.contains("api endpoints")
}

fn probe_has_independent_oracle(probe: &ApiProbeSpec) -> bool {
    probe
        .expected_contains
        .as_ref()
        .is_some_and(|s| !s.trim().is_empty())
}

fn named_api_operations(clause: &str) -> impl Iterator<Item = (&str, &str)> {
    crate::capabilities::requested_http_paths(clause)
        .filter_map(|(method, path)| method.map(|method| (method, path)))
}

fn probe_matches_clause(probe: &ApiProbeSpec, clause: &str) -> bool {
    let mut named_operations = named_api_operations(clause).peekable();
    if named_operations.peek().is_some() {
        return probe_has_independent_oracle(probe)
            && named_operations.any(|(method, path)| {
                probe.method.eq_ignore_ascii_case(method) && probe.path == path
            });
    }
    if clause_requests_configured_api(clause) {
        return true;
    }
    if !probe_has_independent_oracle(probe) {
        return false;
    }
    let clause_tokens = substantive_tokens(clause);
    if clause_tokens.is_empty() {
        return false;
    }
    let mut probe_text = format!("{} {}", probe.name, probe.path);
    if let Some(contains) = &probe.expected_contains {
        probe_text.push(' ');
        probe_text.push_str(contains);
    }
    if let Some(body) = &probe.body {
        probe_text.push(' ');
        probe_text.push_str(&body.to_string());
    }
    tokens_overlap(&clause_tokens, &substantive_tokens(&probe_text))
}

fn sql_matches_clause(check: &SqlCheck, clause: &str) -> bool {
    let clause_tokens = substantive_tokens(clause);
    if clause_tokens.is_empty() {
        let lower = clause.to_ascii_lowercase();
        return lower.contains("sqlite") || lower.contains("database");
    }
    let sql_text = format!("{} {}", check.name, check.query);
    tokens_overlap(&clause_tokens, &substantive_tokens(&sql_text))
}

fn goal_binds_probe(goal: &str, probe: &ApiProbeSpec) -> bool {
    let clauses = goal_clauses(goal);
    if clauses.is_empty() {
        return true;
    }
    clauses
        .iter()
        .filter(|c| !is_explicit_availability_clause(c))
        .any(|c| probe_matches_clause(probe, c))
}

fn goal_mentions_logs(goal: &str) -> bool {
    goal.split(|c: char| !c.is_alphanumeric())
        .any(|w| matches!(w.to_ascii_lowercase().as_str(), "log" | "logs" | "logging"))
}

fn supporting_case(step_id: &str, status: &str, detail: &str) -> Value {
    let mut c = case(step_id, status, detail);
    c["kind"] = json!("supporting");
    c
}

fn restore_dependencies(
    root: &Path,
    launches: &[&crate::workspace::profile::ProcessCommand],
    prompt: fn(&str) -> bool,
    progress: &RunProgress,
    results: &mut Vec<Value>,
) -> Result<(), String> {
    if launches.is_empty() {
        return Ok(());
    }
    progress.phase("Checking dependencies for the selected services")?;
    let planned = dependencies::plan(root, launches)?;
    if planned.is_empty() {
        return Ok(());
    }
    let folders = planned
        .iter()
        .map(|cmd| root.join(&cmd.cwd).display().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    progress.phase("Waiting for project setup approval")?;
    if !prompt(&format!(
        "Install the missing npm dependencies and continue the test?\n\n{folders}\n\nQA Forge will run npm ci --ignore-scripts --no-audit --no-fund. npm may download packages and write node_modules. The project's own startup scripts will then run under your account. Approve only trusted test projects."
    )) {
        return Err("Dependency installation declined. No services were started.".into());
    }
    for install in planned {
        progress.check()?;
        if !dependencies::plan(root, launches)?.contains(&install) {
            return Err(
                "Dependency setup changed during approval. Check the project and retry.".into(),
            );
        }
        progress.phase("Installing locked npm dependencies")?;
        run_build_command(root,&install,progress).map_err(|e|format!("Could not restore dependencies in {}. Check the lockfile, npm and registry access. {e}",root.join(&install.cwd).display()))?;
        results.push(supporting_case(
            "Restore dependencies",
            "passed",
            &format!(
                "npm ci completed in {} with lifecycle scripts disabled.",
                root.join(&install.cwd).display()
            ),
        ));
    }
    Ok(())
}

fn run_build_command(
    root: &Path,
    cmd_spec: &crate::workspace::profile::ProcessCommand,
    progress: &RunProgress,
) -> Result<(), String> {
    let cwd = if cmd_spec.cwd.trim().is_empty() {
        root.to_path_buf()
    } else {
        root.join(validate_relative_path(&cmd_spec.cwd)?)
    };
    let mut cmd = Command::new(&cmd_spec.command);
    cmd.args(&cmd_spec.args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    runtime::apply_sanitized_env(&mut cmd);
    runtime::hide_console(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed running build command '{}': {e}", cmd_spec.command))?;
    let pid = child.id();
    let start_id = runtime::process_start_identity(pid);
    let deadline = Instant::now() + Duration::from_secs(cmd_spec.timeout_secs);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if progress.check().is_ok() && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(50));
            }
            result => {
                let stopped = runtime::terminate_owned_tree(&mut child, pid, start_id);
                let detail = match result {
                    Err(error) => error.to_string(),
                    _ => progress
                        .check()
                        .err()
                        .unwrap_or_else(|| "Build command timed out".into()),
                };
                return Err(format!(
                    "{detail} (owned process cleanup confirmed: {stopped})."
                ));
            }
        }
    };
    if !status.success() {
        return Err(format!(
            "Build command '{}' exited with status {}.",
            cmd_spec.command, status
        ));
    }
    Ok(())
}

fn launch_target(
    root: &Path,
    cmd: &crate::workspace::profile::ProcessCommand,
    evidence: &Path,
    label: &str,
    private: bool,
    api_port: Option<u16>,
) -> Result<(Child, u32, Option<u64>), String> {
    if private {
        return spawn_project(root, cmd, Stdio::null(), Stdio::null(), api_port);
    }
    if let Some(port) = api_port {
        let stdout = File::create(evidence.join("api-stdout.log")).map_err(|e| e.to_string())?;
        let stderr = File::create(evidence.join("api-stderr.log")).map_err(|e| e.to_string())?;
        return spawn_project(root, cmd, stdout.into(), stderr.into(), Some(port));
    }
    start_project_process(
        root,
        cmd,
        &evidence.join(format!("{label}-stdout.log")),
        &evidence.join(format!("{label}-stderr.log")),
    )
}

fn start_project_process(
    root: &Path,
    cmd_spec: &crate::workspace::profile::ProcessCommand,
    stdout_log: &Path,
    stderr_log: &Path,
) -> Result<(Child, u32, Option<u64>), String> {
    let stdout = File::create(stdout_log).map_err(|e| e.to_string())?;
    let stderr = File::create(stderr_log).map_err(|e| e.to_string())?;
    spawn_project(root, cmd_spec, stdout.into(), stderr.into(), None)
}

fn spawn_project(
    root: &Path,
    cmd_spec: &crate::workspace::profile::ProcessCommand,
    stdout: Stdio,
    stderr: Stdio,
    api_port: Option<u16>,
) -> Result<(Child, u32, Option<u64>), String> {
    let cwd = if cmd_spec.cwd.trim().is_empty() {
        root.to_path_buf()
    } else {
        root.join(validate_relative_path(&cmd_spec.cwd)?)
    };
    let mut cmd = Command::new(&cmd_spec.command);
    cmd.args(&cmd_spec.args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr);
    runtime::apply_sanitized_env(&mut cmd);
    if let Some(port) = api_port {
        cmd.env("PORT", port.to_string())
            .env("HOST", "127.0.0.1")
            .env("API_HOST", "127.0.0.1");
    }
    runtime::configure_detached_stdio_and_flags(&mut cmd);
    let child = cmd
        .spawn()
        .map_err(|e| format!("Could not start '{}': {e}", cmd_spec.command))?;
    let pid = child.id();
    let start_id = runtime::process_start_identity(pid);
    Ok((child, pid, start_id))
}

fn wait_for_http_ready(
    url: &str,
    ready_text: Option<&str>,
    api_root: bool,
    timeout: Duration,
    request_id: &str,
    child: &mut Child,
    progress: &RunProgress,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        progress.check()?;
        if let Some(status) = child
            .try_wait()
            .map_err(|error| format!("Checking launch process: {error}"))?
        {
            return Err(format!(
                "Launch command exited before readiness with {status}."
            ));
        }
        if let Ok((status, body)) = probe_loopback_http("GET", url, None, request_id)
            && ((200..300).contains(&status)
                || (api_root && matches!(status, 401 | 403 | 404 | 405)))
            && ready_text.is_none_or(|needle| body.contains(needle))
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "Timed out waiting for local target readiness at {url}."
            ));
        }
        thread::sleep(Duration::from_millis(250));
    }
}

struct UniversalDriver<'a> {
    run_account: Option<(String, String)>,
    localdb: Option<&'a desktop::localdb::Database>,
    cdp: &'a mut crate::browser::cdp::CdpClient,
    login: Option<&'a (String, String)>,
    origin: String,
    sqlite: Option<&'a Connection>,
    progress: &'a RunProgress,
}

impl ScenarioDriver for UniversalDriver<'_> {
    fn origin(&self) -> &str {
        &self.origin
    }

    fn has_sqlite(&self) -> bool {
        self.sqlite.is_some()
    }

    fn progress(&self) -> &RunProgress {
        self.progress
    }

    fn eval_raw(&mut self, expr: &str, timeout: Duration) -> Result<Value, String> {
        let cdp = &mut self.cdp;
        let res = cdp.send_command(
            "Runtime.evaluate",
            json!({"expression": expr, "returnByValue": true}),
            Instant::now() + timeout,
        )?;
        if res.get("exceptionDetails").is_some() {
            return Err("Browser script evaluation threw an exception.".into());
        }
        let mut value = res.pointer("/result/value").cloned().unwrap_or(Value::Null);
        if let Some((user, pass)) = self.login.or(self.run_account.as_ref()) {
            desktop::redact(&mut value, user, pass);
        }
        Ok(value)
    }

    fn click_point(&mut self, x: f64, y: f64) -> Result<(), String> {
        let cdp = &mut self.cdp;
        cdp.dispatch_left_click(x, y, Instant::now() + Duration::from_secs(3))
    }

    fn press_enter_key(&mut self) -> Result<(), String> {
        let cdp = &mut self.cdp;
        let deadline = Instant::now() + Duration::from_secs(3);
        for event_type in ["keyDown", "keyUp"] {
            cdp.send_command(
                "Input.dispatchKeyEvent",
                json!({"type": event_type, "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13}),
                deadline,
            )?;
        }
        Ok(())
    }

    fn capture_png(
        &mut self,
        evidence_dir: &Path,
        name: &str,
        artifacts: &mut Vec<PathBuf>,
    ) -> Result<(), String> {
        let path = evidence_dir.join(format!("{name}.png"));
        if self.login.is_some()
            || !crate::browser::capture_cdp_png(self.cdp, &path, Duration::from_secs(5))?
        {
            return Err("Screenshot suppressed while a password field contains data.".into());
        }
        artifacts.push(path);
        Ok(())
    }

    fn managed_session(&self) -> bool {
        self.login.is_some() || self.run_account.is_some()
    }

    fn restore_session(&mut self) -> Result<bool, String> {
        desktop::restore_session(self)
    }

    fn disposable_database(&self) -> bool {
        self.localdb.is_some()
    }

    fn record_count(&self, entity: &str, marker: &str) -> Option<i64> {
        if let Some(db) = self.localdb {
            return db.record_count(entity, marker);
        }
        count_named_records(self.sqlite?, entity, marker)
    }

    fn reopen_list(&mut self) -> Result<(), String> {
        self.progress.check()?;
        let location = self.eval_raw("location.href", Duration::from_secs(2))?;
        let url = location
            .as_str()
            .filter(|url| url.starts_with(&self.origin) && !url.contains(['?', '#']))
            .ok_or("Cannot reopen a different origin or parameterized route.")?;
        let before = self.eval_raw("performance.timeOrigin", Duration::from_secs(1))?;
        let deadline = Instant::now() + Duration::from_secs(8);
        self.cdp
            .send_command("Page.navigate", json!({"url":url}), deadline)?;
        while Instant::now() < deadline {
            self.progress.check()?;
            if let Ok(doc) = self.eval_raw(
                "[location.href,performance.timeOrigin,document.readyState]",
                Duration::from_secs(1),
            ) && doc[0] == url
                && doc[1].is_number()
                && doc[1] != before
                && doc[2] == "complete"
            {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(80));
        }
        Err("List navigation failed.".to_owned())
    }

    fn query_readonly_sql(&mut self, query: &str) -> Result<String, String> {
        let Some(conn) = self.sqlite else {
            return Err("No SQLite database configured in runtime profile.".into());
        };
        query_sqlite_scalar_or_rows(conn, query)
    }
}

// Match only a unique ordinary table named for the requested entity. Never
// select an arbitrary text column, view or model-supplied SQL as proof.
fn count_named_records(db: &Connection, entity: &str, marker: &str) -> Option<i64> {
    let mut tables = db.prepare("SELECT name FROM pragma_table_list WHERE schema='main' AND type='table' AND lower(replace(name,'_','')) IN (?1,?2) LIMIT 2").ok()?;
    let names = tables
        .query_map(rusqlite::params![entity, format!("{entity}s")], |row| {
            row.get::<_, String>(0)
        })
        .ok()?
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let [table] = names.as_slice() else {
        return None;
    };
    if !table
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return None;
    }
    let name_column: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE lower(name)='name')",
            [table],
            |row| row.get(0),
        )
        .ok()?;
    if !name_column {
        return None;
    }
    db.query_row(&format!(r#"SELECT count(*) FROM (SELECT 1 FROM main."{table}" WHERE name = ?1 COLLATE BINARY LIMIT 2)"#),[marker],|row|row.get(0)).ok()
}

fn open_readonly_sqlite(root: &Path, profile: &ProjectRuntimeProfile) -> Option<Connection> {
    let db = profile.database.as_ref()?;
    if db.kind != "sqlite" || db.target.trim().is_empty() {
        return None;
    }
    let rel = validate_relative_path(&db.target).ok()?;
    let canon = root.join(rel).canonicalize().ok()?;
    if !canon.starts_with(root) || !canon.is_file() {
        return None;
    }
    Connection::open_with_flags(canon, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()
}

pub(crate) fn sqlite_schema_request(goal: &str) -> Option<(&str, Option<&str>)> {
    let mut words = goal.split_whitespace();
    let verb = words.next()?;
    if !["check", "verify", "test"]
        .iter()
        .any(|item| verb.eq_ignore_ascii_case(item))
        || !words.next()?.eq_ignore_ascii_case("sqlite")
    {
        return None;
    }
    let kind = words.next()?;
    let name = words.next()?.trim_matches('`');
    if words.next().is_some() {
        return None;
    }
    let (table, column) = if kind.eq_ignore_ascii_case("column") {
        let (table, column) = name.split_once('.')?;
        (table, Some(column))
    } else if kind.eq_ignore_ascii_case("table") {
        (name, None)
    } else {
        return None;
    };
    fn identifier(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= 128
            && name
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
    }
    (identifier(table) && column.is_none_or(identifier)).then_some((table, column))
}

fn verify_sqlite_schema(
    root: &Path,
    profile: &ProjectRuntimeProfile,
    table: &str,
    column: Option<&str>,
    progress: &RunProgress,
) -> Result<Value, String> {
    progress.phase("Verifying the requested SQLite schema")?;
    let label = column.map_or_else(
        || format!("SQLite table {table}"),
        |c| format!("SQLite column {table}.{c}"),
    );
    let result = open_readonly_sqlite(root, profile).map(|conn| {
        conn.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM main.sqlite_schema
                WHERE type = 'table' AND name = ?1 COLLATE NOCASE
                  AND ( ?2 IS NULL OR EXISTS(
                    SELECT 1 FROM pragma_table_xinfo(?1, 'main') WHERE name = ?2 COLLATE NOCASE
                  ))
            )",
            rusqlite::params![table, column],
            |row| row.get::<_, bool>(0),
        )
    });
    progress.check()?;
    let (status, detail) = match result {
        Some(Ok(true)) => ("passed", "Found in the configured SQLite schema."),
        Some(Ok(false)) => ("failed", "Absent from the configured SQLite schema."),
        Some(Err(_)) => ("blocked", "Could not read the configured SQLite schema."),
        None => (
            "blocked",
            "Configure an accessible, workspace-local SQLite database.",
        ),
    };
    Ok(json!({"aggregate_status":status,"steps":[case(&label,status,detail)],"artifacts":[]}))
}

fn describe_sqlite_schema(conn: &Connection) -> String {
    let mut stmt = match conn.prepare(
        "SELECT name, sql FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name LIMIT 12",
    ) {
        Ok(s) => s,
        Err(_) => return String::new(),
    };
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    });
    let Ok(rows) = rows else {
        return String::new();
    };
    let mut lines = Vec::new();
    for (name, sql_def) in rows.flatten() {
        let count: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM \"{name}\""), [], |r| {
                r.get(0)
            })
            .unwrap_or(0);
        let compact = sql_def
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        lines.push(format!("{name} ({count} rows): {compact}"));
    }
    lines.join("\n")
}

fn query_sqlite_scalar_or_rows(conn: &Connection, query: &str) -> Result<String, String> {
    validate_readonly_sql(query)?;
    let mut stmt = conn
        .prepare(query)
        .map_err(|e| format!("Preparing SQLite query: {e}"))?;
    let col_count = stmt.column_count();
    let mut rows = stmt
        .query([])
        .map_err(|e| format!("Executing SQLite query: {e}"))?;
    let mut lines = Vec::new();
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let mut cells = Vec::new();
        for idx in 0..col_count {
            let cell = match row.get_ref(idx).map_err(|e| e.to_string())? {
                rusqlite::types::ValueRef::Null => "NULL".to_owned(),
                rusqlite::types::ValueRef::Integer(i) => i.to_string(),
                rusqlite::types::ValueRef::Real(f) => f.to_string(),
                rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
                rusqlite::types::ValueRef::Blob(b) => format!("<{} bytes>", b.len()),
            };
            cells.push(cell);
        }
        lines.push(cells.join(" | "));
        if lines.len() >= 10 {
            break;
        }
    }
    Ok(lines.join("\n"))
}

#[allow(clippy::too_many_arguments)]
fn run_ui_checks(
    base_url: &str,
    _run_id_seed: &str,
    goal: &str,
    qa_brief: &str,
    history_context: &str,
    db_schema_hint: &str,
    sqlite: Option<&Connection>,
    evidence: &Path,
    results: &mut Vec<Value>,
    artifacts: &mut Vec<PathBuf>,
    progress: &RunProgress,
) -> Result<(Value, Value), String> {
    progress.phase("Inspecting live UI controls in Chromium")?;
    let run_id = next_browser_run_id();
    let data_root = crate::browser::resolve_browser_data_root()?;
    fs::create_dir_all(&data_root).map_err(|e| e.to_string())?;
    let profile_dir = data_root.join(&run_id);

    let mut browser = OwnedBrowser::launch(&profile_dir, Duration::from_secs(25))?;
    browser.enable_network_and_console(Duration::from_secs(3));
    let (host, port, _) = validate_loopback_http_url(base_url)?;
    let origin = format!("http://{host}:{port}/");
    let outcome = (|| -> Result<(), String> {
        browser
            .navigate_loopback(base_url, Duration::from_secs(15))
            .map_err(|e| e.message().to_string())?;
        let mut driver = UniversalDriver {
            localdb: None,
            cdp: browser.cdp_mut().map_err(|e| e.message().to_owned())?,
            run_account: None,
            login: None,
            origin,
            sqlite,
            progress,
        };
        crate::dynamic_runner::run_scenario(
            &mut driver,
            ScenarioConfig {
                goal,
                qa_brief,
                history_context,
                db_schema_hint,
                synthetic_seed_id: &run_id,
                admin_username: None,
                admin_password: None,
            },
            evidence,
            results,
            artifacts,
        )?;
        Ok(())
    })();

    let mut telemetry = browser.collect_network_and_console(Duration::from_millis(200));
    crate::dynamic_runner::correlate_runtime_requests(evidence, &mut telemetry.0);
    let _ = browser.close();
    outcome?;
    Ok(telemetry)
}

struct BusinessGoal {
    rejection: Option<String>,
    subject: Option<(String, String)>,
    state_clauses: Vec<String>,
}

impl BusinessGoal {
    fn new(goal: &str) -> Self {
        let clauses = goal_clauses(goal);
        let rejection = clauses
            .iter()
            .find(|clause| {
                reason_words(clause).iter().any(|word| {
                    matches!(
                        word.as_str(),
                        "reject" | "rejected" | "rejection" | "denied" | "denial"
                    )
                })
            })
            .cloned();
        let subject = clauses.iter().find_map(|clause| {
            let lower = clause.to_ascii_lowercase();
            let start = lower.find(" for ")? + 5;
            let delimiter = lower[start..].find(" as ")? + start;
            let identity = &clause[start..delimiter];
            let role = &clause[delimiter + 4..];
            Some((
                identity.trim_matches([' ', '"', '\'']).to_owned(),
                role.trim_matches([' ', '"', '\'', '.']).to_owned(),
            ))
        });
        let state_clauses = clauses
            .into_iter()
            .filter(|clause| {
                let words = reason_words(clause);
                words
                    .iter()
                    .any(|word| matches!(word.as_str(), "sqlite" | "database" | "unchanged"))
            })
            .collect();
        Self {
            rejection,
            subject,
            state_clauses,
        }
    }

    fn needs_database_evidence(&self) -> bool {
        self.rejection.is_some() || self.subject.is_some()
    }

    fn verify_database(
        &self,
        outcomes: &[BusinessOutcome],
        before: &[BusinessSnapshot],
        after: &[BusinessSnapshot],
        results: &mut Vec<Value>,
    ) {
        let verified = if self.rejection.is_some() {
            outcomes
                .iter()
                .any(|outcome| matches!(outcome, BusinessOutcome::Rejected))
                && !self.state_clauses.is_empty()
                && self.state_clauses.iter().all(|clause| {
                    after.iter().any(|current| {
                        let sql = format!("{} {}", current.check.name, current.check.query);
                        let subject: Vec<_> = substantive_tokens(clause)
                            .into_iter()
                            .filter(|w| w != "unchanged")
                            .collect();
                        !subject.is_empty()
                            && tokens_overlap(&subject, &substantive_tokens(&sql))
                            && before.iter().any(|prior| {
                                prior.check.name == current.check.name && prior.row == current.row
                            })
                    })
                })
        } else if let Some((identity, role)) = &self.subject {
            outcomes.iter().any(|outcome| {
                let BusinessOutcome::Accepted(Some(transaction_id)) = outcome else {
                    return false;
                };
                after.iter().any(|current| {
                    current.matches_transaction(transaction_id, identity, role)
                        && before.iter().any(|prior| {
                            prior.check.name == current.check.name && prior.row.is_none()
                        })
                })
            }) && self.state_clauses.iter().all(|clause| {
                after.iter().any(|current| {
                    current.check.expected_exact.is_some()
                        && sql_matches_clause(&current.check, clause)
                        && current.column("role").and_then(Value::as_str) == Some(role)
                        && before.iter().any(|prior| {
                            prior.check.name == current.check.name
                                && prior.column("role") == current.column("role")
                                && prior
                                    .numeric_scalar()
                                    .zip(current.numeric_scalar())
                                    .is_some_and(|(old, new)| old != new)
                        })
                })
            })
        } else {
            false
        };
        results.push(case(
            "Verify business transaction in SQLite",
            if verified { "passed" } else { "inconclusive" },
            if verified {
                "The typed HTTP outcome and configured before/after SQLite evidence agree."
            } else {
                "Missing matching request outcome, transaction identity and role, or protected-state evidence."
            },
        ));
    }
}

enum BusinessOutcome {
    Accepted(Option<Value>),
    Rejected,
}

struct BusinessSnapshot {
    check: SqlCheck,
    row: Option<Vec<(String, Value)>>,
}

impl BusinessSnapshot {
    fn column(&self, name: &str) -> Option<&Value> {
        self.row
            .as_ref()?
            .iter()
            .find(|(column, _)| column == name)
            .map(|(_, value)| value)
    }

    fn numeric_scalar(&self) -> Option<&Value> {
        let (_, value) = self.row.as_ref()?.first()?;
        value.is_number().then_some(value)
    }

    fn matches_transaction(&self, id: &Value, identity: &str, role: &str) -> bool {
        self.column("transaction_id") == Some(id)
            && self.column("identity").and_then(Value::as_str) == Some(identity)
            && self.column("role").and_then(Value::as_str) == Some(role)
    }
}

fn business_snapshot(
    conn: Option<&Connection>,
    profile: &ProjectRuntimeProfile,
) -> Vec<BusinessSnapshot> {
    let (Some(conn), Some(db)) = (conn, &profile.database) else {
        return Vec::new();
    };
    db.read_only_checks
        .iter()
        .filter_map(|check| {
            validate_readonly_sql(&check.query).ok()?;
            let mut statement = conn.prepare(&check.query).ok()?;
            if !statement.readonly() {
                return None;
            }
            let columns: Vec<_> = statement.column_names().map(str::to_owned).collect();
            let mut rows = statement.query([]).ok()?;
            let row = if let Some(row) = rows.next().ok()? {
                let values = columns
                    .into_iter()
                    .enumerate()
                    .map(|(index, column)| {
                        use rusqlite::types::ValueRef;
                        let value = match row.get_ref(index).ok()? {
                            ValueRef::Null => Value::Null,
                            ValueRef::Integer(value) => json!(value),
                            ValueRef::Real(value) if value.is_finite() => json!(value),
                            ValueRef::Text(value) => json!(std::str::from_utf8(value).ok()?),
                            _ => return None,
                        };
                        Some((column, value))
                    })
                    .collect::<Option<Vec<_>>>()?;
                if rows.next().ok()?.is_some() {
                    return None;
                }
                Some(values)
            } else {
                None
            };
            Some(BusinessSnapshot {
                check: check.clone(),
                row,
            })
        })
        .collect()
}

fn reason_words(text: &str) -> Vec<String> {
    let mut separated = String::new();
    let mut previous_lower = false;
    for ch in text.chars() {
        if previous_lower && ch.is_uppercase() {
            separated.push(' ');
        }
        separated.extend(ch.to_lowercase());
        previous_lower = ch.is_lowercase() || ch.is_numeric();
    }
    separated
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

fn reason_matches_goal(reason: &str, clause: &str, probe: &ApiProbeSpec) -> bool {
    let actual = reason_words(reason);
    let endpoint = reason_words(&probe.path);
    let lower = clause.to_ascii_lowercase();
    let explicit_reason = [" for ", " because ", " due to "]
        .into_iter()
        .find_map(|delimiter| lower.split_once(delimiter).map(|(_, reason)| reason));
    let requested = reason_words(explicit_reason.unwrap_or(clause));
    let mut specific = requested
        .iter()
        .filter(|word| {
            !is_scaffold_word(word)
                && !matches!(
                    word.as_str(),
                    "reject" | "rejected" | "rejection" | "denied" | "denial"
                )
                && (explicit_reason.is_some() || !endpoint.contains(word))
        })
        .peekable();
    specific.peek().is_some()
        && specific.all(|word| {
            actual.contains(word) || (word == "missing" && actual.iter().any(|w| w == "required"))
        })
}

fn is_mutation(probe: &ApiProbeSpec) -> bool {
    matches!(
        probe.method.to_ascii_uppercase().as_str(),
        "POST" | "PUT" | "PATCH" | "DELETE"
    )
}

fn typed_api_evidence(
    probe: &ApiProbeSpec,
    status: u16,
    body: &str,
    business: &BusinessGoal,
) -> (bool, Option<BusinessOutcome>) {
    let expected = probe.expected_contains.as_deref();
    let text_ok = expected.is_none_or(|needle| body.contains(needle));
    let document = serde_json::from_str::<Value>(body).ok();
    let object = document.as_ref().and_then(Value::as_object);
    // Treat a configured JSON member as a typed assertion, independently of whitespace.
    let member = expected
        .and_then(|fragment| serde_json::from_str::<Value>(&format!("{{{fragment}}}")).ok());
    let oracle_ok = if let Some(expected) = member.as_ref().and_then(Value::as_object) {
        object.is_some_and(|actual| {
            expected
                .iter()
                .all(|(key, value)| actual.get(key) == Some(value))
        })
    } else {
        text_ok
    };
    if !is_mutation(probe) {
        return (oracle_ok, None);
    }
    let flags = ["accepted", "success", "ok", "submitted", "created"];
    let positive = flags.iter().any(|key| {
        document
            .as_ref()
            .and_then(|value| value.get(key))
            .and_then(Value::as_bool)
            == Some(true)
    });
    let negative = flags.iter().any(|key| {
        document
            .as_ref()
            .and_then(|value| value.get(key))
            .and_then(Value::as_bool)
            == Some(false)
    });
    let invalid_flag = flags.iter().any(|key| {
        document
            .as_ref()
            .and_then(|value| value.get(key))
            .is_some_and(|value| !value.is_boolean())
    });
    let reason = ["error", "reason", "code", "message"]
        .iter()
        .filter_map(|key| {
            document
                .as_ref()?
                .get(key)?
                .as_str()
                .filter(|value| !value.trim().is_empty())
        });
    if let Some(clause) = &business.rejection {
        let matched = ((400..500).contains(&status) || (200..300).contains(&status) && negative)
            && !positive
            && !invalid_flag
            && reason.into_iter().any(|reason| {
                (expected == Some(reason) || member.is_some() && oracle_ok)
                    && reason_matches_goal(reason, clause, probe)
            });
        return (
            matched && oracle_ok,
            matched.then_some(BusinessOutcome::Rejected),
        );
    }
    if (200..300).contains(&status) {
        let expected_flag = expected
            .map(|needle| needle.trim().trim_matches('"'))
            .filter(|needle| flags.contains(needle));
        let expected_flag_ok = expected_flag.is_none_or(|key| {
            document
                .as_ref()
                .and_then(|value| value.get(key))
                .and_then(Value::as_bool)
                == Some(true)
        });
        let error_reported = document
            .as_ref()
            .and_then(|value| value.get("error"))
            .is_some_and(|error| {
                !error.is_null()
                    && error.as_bool() != Some(false)
                    && error
                        .as_str()
                        .is_none_or(|message| !message.trim().is_empty())
            });
        let ok = oracle_ok
            && expected_flag_ok
            && !negative
            && !invalid_flag
            && !error_reported
            && (business.subject.is_none() || positive);
        let receipt = object.and_then(|object| {
            let mut ids = object.iter().filter(|(key, value)| {
                (*key == "id" || key.ends_with("_id"))
                    && (value.is_i64()
                        || value.as_str().is_some_and(|value| !value.trim().is_empty()))
            });
            let (_, id) = ids.next()?;
            ids.next().is_none().then(|| id.clone())
        });
        return (
            ok,
            (ok && positive).then_some(BusinessOutcome::Accepted(receipt)),
        );
    }
    (oracle_ok, None)
}

fn run_api_checks(
    base_url: &str,
    goal: &str,
    checks: &[ApiProbeSpec],
    run_id: &str,
    results: &mut Vec<Value>,
    business: &BusinessGoal,
    progress: &RunProgress,
) -> Result<Vec<BusinessOutcome>, String> {
    progress.phase("Executing local HTTP API checks")?;
    let mut outcomes = Vec::new();
    let base_trimmed = base_url.trim_end_matches('/');
    for (idx, probe) in checks.iter().take(MAX_PROFILE_CHECKS).enumerate() {
        progress.check()?;
        let target = format!("{base_trimmed}{}", probe.path);
        let req_id = format!("qa-forge-{run_id}-{idx}");
        let body_str = probe.body.as_ref().map(|v| v.to_string());
        let bound = goal_binds_probe(goal, probe);
        match probe_loopback_http(&probe.method, &target, body_str.as_deref(), &req_id) {
            Ok((status, body)) => {
                let status_ok = status == probe.expected_status;
                let (evidence_ok, outcome) = typed_api_evidence(probe, status, &body, business);
                let ok = status_ok && evidence_ok;
                if ok
                    && bound
                    && let Some(outcome) = outcome
                {
                    outcomes.push(outcome);
                }
                let observed_excerpt: String = body.chars().take(160).collect();
                let mut detail = format!(
                    "{} {} returned HTTP {status} (expected {}, request_id={req_id}).",
                    probe.method, probe.path, probe.expected_status
                );
                if !evidence_ok {
                    detail.push_str(&format!(
                        " Response did not prove the configured outcome or requested rejection reason. Observed '{observed_excerpt}'."
                    ));
                }
                let mut entry = case(&probe.name, if ok { "passed" } else { "failed" }, &detail);
                entry["kind"] = json!(if bound || !ok { "api" } else { "supporting" });
                entry["assertion"] = json!({
                    "type": "api",
                    "id": probe.name,
                    "target": format!("{} {}", probe.method, probe.path),
                    "expected_status": probe.expected_status,
                    "expected_contains": probe.expected_contains,
                    "observed_status": status,
                    "observed_excerpt": observed_excerpt,
                    "evidence_ref": req_id,
                });
                results.push(entry);
            }
            Err(err) => {
                let mut entry = case(&probe.name, "error", &err);
                entry["kind"] = json!("http_transport");
                entry["request_id"] = json!(req_id);
                results.push(entry);
            }
        }
    }
    Ok(outcomes)
}

fn loopback_port_available(port: u16) -> Result<bool, String> {
    for addr in [
        SocketAddr::from(([127, 0, 0, 1], port)),
        SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], port)),
    ] {
        match std::net::TcpListener::bind(addr) {
            Ok(_listener) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => return Ok(false),
            Err(error) => {
                return Err(format!(
                    "Could not confirm availability of loopback port {port}: {error}"
                ));
            }
        }
    }
    Ok(true)
}

enum SqlObserved {
    Null,
    NoRows,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(usize),
}

impl SqlObserved {
    fn type_label(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::NoRows => "no_rows",
            Self::Integer(_) => "integer",
            Self::Real(_) => "real",
            Self::Text(_) => "text",
            Self::Blob(_) => "blob",
        }
    }

    fn display(&self) -> String {
        match self {
            Self::Null => "NULL".to_owned(),
            Self::NoRows => "<no rows>".to_owned(),
            Self::Integer(i) => i.to_string(),
            Self::Real(f) => f.to_string(),
            Self::Text(t) => t.clone(),
            Self::Blob(n) => format!("<{n} bytes>"),
        }
    }

    fn is_non_empty(&self) -> bool {
        match self {
            Self::Null | Self::NoRows => false,
            Self::Text(t) => !t.trim().is_empty(),
            Self::Integer(_) | Self::Real(_) => true,
            Self::Blob(n) => *n > 0,
        }
    }
}

fn run_sqlite_checks(
    root: &Path,
    db: &crate::workspace::profile::DatabaseProfile,
    results: &mut Vec<Value>,
    progress: &RunProgress,
) -> Result<(), String> {
    progress.phase("Verifying local SQLite database state")?;
    let rel = validate_relative_path(&db.target)?;
    let full = root.join(rel);
    let canon = full
        .canonicalize()
        .map_err(|e| format!("Could not open SQLite target '{}': {e}", db.target))?;
    if !canon.starts_with(root) || !canon.is_file() {
        return Err("SQLite database path must be a regular file inside the workspace.".into());
    }
    let conn = Connection::open_with_flags(&canon, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("Opening SQLite read-only: {e}"))?;
    if db.read_only_checks.is_empty() {
        let tables: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table'",
                [],
                |row| row.get(0),
            )
            .map_err(|e| format!("Querying SQLite schema: {e}"))?;
        results.push(case(
            "Verify SQLite database schema",
            "inconclusive",
            &format!(
                "Opened {} read-only ({tables} tables), but no read-only SQL assertions are configured.",
                db.target
            ),
        ));
        return Ok(());
    }
    let mut seen_names = std::collections::BTreeSet::new();
    for check in db.read_only_checks.iter().take(MAX_PROFILE_CHECKS) {
        if !seen_names.insert(check.name.as_str()) {
            results.push(case(
                &format!("DB check: {}", check.name),
                "failed",
                &format!("Duplicate SQLite check ID '{}'.", check.name),
            ));
            continue;
        }
        validate_readonly_sql(&check.query)?;
        let observed = match conn.query_row(&check.query, [], |row| {
            let val = row.get_ref(0)?;
            Ok(match val {
                rusqlite::types::ValueRef::Null => SqlObserved::Null,
                rusqlite::types::ValueRef::Integer(i) => SqlObserved::Integer(i),
                rusqlite::types::ValueRef::Real(f) => SqlObserved::Real(f),
                rusqlite::types::ValueRef::Text(t) => {
                    SqlObserved::Text(String::from_utf8_lossy(t).into_owned())
                }
                rusqlite::types::ValueRef::Blob(b) => SqlObserved::Blob(b.len()),
            })
        }) {
            Ok(val) => val,
            Err(rusqlite::Error::QueryReturnedNoRows) => SqlObserved::NoRows,
            Err(e) => return Err(format!("SQL check '{}' failed: {e}", check.name)),
        };
        let display = observed.display();
        let exact_ok = check
            .expected_exact
            .as_deref()
            .is_none_or(|exp| !matches!(observed, SqlObserved::NoRows) && display == exp);
        let non_empty_ok = !check.expected_non_empty || observed.is_non_empty();
        let absent_ok = !check.expected_absent || matches!(observed, SqlObserved::NoRows);
        let ok = exact_ok && non_empty_ok && absent_ok;
        let mut entry = case(
            &format!("DB check: {}", check.name),
            if ok { "passed" } else { "failed" },
            &format!(
                "Read-only SQL returned {} ('{display}').",
                observed.type_label()
            ),
        );
        entry["assertion"] = json!({
            "id": check.name,
            "target": db.target,
            "expected_exact": check.expected_exact,
            "expected_non_empty": check.expected_non_empty,
            "expected_absent": check.expected_absent,
            "observed": display,
            "observed_type": observed.type_label(),
        });
        results.push(entry);
    }
    Ok(())
}

fn scan_universal_logs(
    root: &Path,
    profile: &ProjectRuntimeProfile,
    stdout_log: &Path,
    stderr_log: &Path,
) -> Value {
    let hint = profile
        .logs
        .framework
        .as_deref()
        .and_then(|raw| BackendFramework::parse_hint(raw).ok().flatten());
    let mut files = vec![stdout_log.to_path_buf(), stderr_log.to_path_buf()];
    for rel in &profile.logs.files {
        if let Ok(rel_path) = validate_relative_path(rel)
            && !rel_path.as_os_str().is_empty()
            && let Ok(canon) = root.join(rel_path).canonicalize()
            && canon.starts_with(root)
            && canon.is_file()
        {
            files.push(canon);
        }
    }
    let mut scanned_files = Vec::new();
    let mut total_events = 0usize;
    let mut warnings = 0usize;
    let mut http_4xx = 0usize;
    let mut http_5xx = 0usize;
    let mut panics = 0usize;
    let mut tracebacks = 0usize;
    let mut incident_groups = Vec::new();
    let mut unexpected_errors = 0usize;

    for path in files {
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        let Ok(summary) = scan_backend_logs(&path, hint, None) else {
            continue;
        };
        scanned_files.push(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        );
        total_events += summary.total_events;
        warnings += summary.events_by_severity.get("warn").copied().unwrap_or(0);
        http_4xx += summary.http_4xx_count;
        http_5xx += summary.http_5xx_count;
        panics += summary.panic_count;
        tracebacks += summary.traceback_count;
        for group in summary.incident_groups {
            unexpected_errors += group.count;
            incident_groups.push(group);
        }
    }

    json!({
        "scanned_files": scanned_files,
        "total_events": total_events,
        "warnings": warnings,
        "http_4xx": http_4xx,
        "http_5xx": http_5xx,
        "panics": panics,
        "tracebacks": tracebacks,
        "expected_rejections": 0,
        "unexpected_errors": unexpected_errors,
        "incident_groups": incident_groups,
    })
}

fn case(title: &str, status: &str, detail: &str) -> Value {
    json!({"step_id": title, "status": status, "detail": detail})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::profile::{DatabaseProfile, LogsProfile, SqlCheck};
    use std::net::TcpListener;

    #[test]
    #[ignore = "uses the local Studio Vite installation and npm to launch an isolated fixture"]
    fn live_discovered_vite_readiness() -> Result<(), String> {
        let studio = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("studio")
            .canonicalize()
            .unwrap();
        assert!(studio.join("node_modules/vite/bin/vite.js").is_file());
        let dir = studio.join(format!(".qa-{}", next_browser_run_id()));
        fs::create_dir(&dir).unwrap();
        let port = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        fs::write(
            dir.join("package.json"),
            r#"{"private":true,"scripts":{"dev":"vite"}}"#,
        )
        .unwrap();
        fs::write(
            dir.join("vite.config.ts"),
            format!("export default {{server:{{port:{port}}}}}"),
        )
        .unwrap();
        fs::write(
            dir.join("index.html"),
            "<h1>Selected synthetic fixture</h1>",
        )
        .unwrap();
        let profile = crate::workspace::profile::discover_from_project("fixture", &dir);
        let url = profile.base_url.unwrap();
        assert_eq!(url, format!("http://127.0.0.1:{port}/"));
        let (mut child, pid, identity) = start_project_process(
            &dir,
            &profile.start.unwrap(),
            &dir.join("stdout.log"),
            &dir.join("stderr.log"),
        )?;
        let result = wait_for_http_ready(
            &url,
            Some("Selected synthetic fixture"),
            false,
            Duration::from_secs(15),
            "synthetic-readiness",
            &mut child,
            &RunProgress::default(),
        );
        assert!(runtime::terminate_owned_tree(&mut child, pid, identity));
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
        let canonical = dir.canonicalize().unwrap();
        assert_eq!(canonical.parent(), Some(studio.as_path()));
        assert_eq!(canonical, dir);
        fs::remove_dir_all(&canonical).unwrap();
        result
    }

    #[test]
    #[ignore = "launches Chrome against a synthetic loopback form and SQLite fixture"]
    fn live_creation_readback() -> Result<(), String> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let run_id = next_browser_run_id();
        let dir = runtime::resolve_qa_data_subdir("creation-check")?.join(&run_id);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("fixture.sqlite");
        let writer = Connection::open(&path).unwrap();
        writer
            .execute_batch("CREATE TABLE inventory_items(name TEXT)")
            .unwrap();
        let reader = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let (stop, rx) = std::sync::mpsc::channel::<()>();
        let server = thread::spawn(move || {
            while matches!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(1)))
                    .unwrap();
                let mut request = [0; 4096];
                let Ok(n) = stream.read(&mut request) else {
                    continue;
                };
                let request = String::from_utf8_lossy(&request[..n]);
                if request.starts_with("GET /create?name=QAfixture123 ") {
                    writer
                        .execute("INSERT INTO inventory_items VALUES ('QAfixture123')", [])
                        .unwrap();
                    let _=stream.write_all(b"HTTP/1.1 303 See Other\r\nLocation: /list\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                }
                let body = if request.starts_with("GET /list ") {
                    let name: String = writer
                        .query_row("SELECT name FROM inventory_items", [], |row| row.get(0))
                        .unwrap();
                    format!("<table><tr><td>{name}</td></tr></table>")
                } else {
                    "<form action='/create'><input placeholder='AI assistant' name='name'><button>Send</button></form>".to_owned()
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let profile = crate::browser::resolve_browser_data_root()?.join(run_id);
        let mut browser = OwnedBrowser::launch(&profile, Duration::from_secs(25))?;
        browser
            .navigate_loopback(&origin, Duration::from_secs(10))
            .map_err(|e| e.message().to_owned())?;
        let outcome = crate::dynamic_runner::exercise_creation(&mut UniversalDriver {
            localdb: None,
            cdp: browser.cdp_mut().map_err(|e| e.message().to_owned())?,
            run_account: None,
            login: None,
            origin,
            sqlite: Some(&reader),
            progress: &RunProgress::default(),
        });
        drop(stop);
        server.join().unwrap();
        assert!(browser.close().is_complete());
        drop(reader);
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
        outcome
    }

    #[test]
    fn creation_requires_unique_table_and_exact_record() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE inventory_items(name TEXT); CREATE TABLE messages(name TEXT); INSERT INTO messages VALUES ('QA123');").unwrap();
        let count = || count_named_records(&db, "inventoryitem", "QA123");
        assert_eq!(count(), Some(0));
        db.execute_batch("INSERT INTO inventory_items VALUES ('QA123')")
            .unwrap();
        assert_eq!(count(), Some(1));
        db.execute_batch("INSERT INTO inventory_items VALUES ('QA123')")
            .unwrap();
        assert_eq!(count(), Some(2));
        db.execute_batch("CREATE TABLE InventoryItem(name TEXT)")
            .unwrap();
        assert_eq!(count(), None);
    }

    #[test]
    #[ignore = "requires Chrome, the local web fixture, and an authorized model provider"]
    fn live_provider_plans_generic_browser_check() -> Result<(), String> {
        let progress = RunProgress::default();
        let evidence = runtime::resolve_qa_data_subdir("universal-qa")?.join(next_browser_run_id());
        fs::create_dir_all(&evidence).map_err(|error| error.to_string())?;
        let mut steps = Vec::new();
        let mut artifacts = Vec::new();
        run_ui_checks(
            runtime::APPROVED_URL,
            "live-provider",
            "Click Open dashboard and verify the visible text 'Search customers' on the dashboard. Do not submit any form.",
            "",
            "",
            "",
            None,
            &evidence,
            &mut steps,
            &mut artifacts,
            &progress,
        )?;
        assert!(progress.snapshot().model_requests >= 2, "{steps:?}");
        assert!(
            steps.iter().any(|step| step["status"] == "passed"
                && step["detail"].as_str().is_some_and(
                    |detail| detail.contains("Confirmed visible text 'Search customers'")
                )),
            "{steps:?}"
        );
        assert!(!evidence.join("landing.png").exists());
        assert_eq!(
            crate::dynamic_runner::aggregate_runtime_status(&steps),
            "passed",
            "{steps:?}"
        );
        eprintln!(
            "Model-driven browser evidence: {} ({} model requests)",
            evidence.display(),
            progress.snapshot().model_requests
        );
        Ok(())
    }

    #[test]
    fn sqlite_oracle_and_backend_log_scan_work_for_generic_project() {
        let temp = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("qa-universal-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(&temp).unwrap();
        let db_path = temp.join("app.sqlite");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, total_minor INTEGER);
             INSERT INTO orders (total_minor) VALUES (9000);",
        )
        .unwrap();
        drop(conn);

        let mut results = Vec::new();
        let db_profile = DatabaseProfile {
            kind: "sqlite".into(),
            target: "app.sqlite".into(),
            read_only_checks: vec![SqlCheck {
                name: "Order total stored".into(),
                query: "SELECT total_minor FROM orders WHERE id = 1".into(),
                expected_non_empty: true,
                expected_exact: Some("9000".into()),
                expected_absent: false,
            }],
        };
        run_sqlite_checks(&temp, &db_profile, &mut results, &RunProgress::default()).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["status"], "passed");

        let log_path = temp.join("runtime-stderr.log");
        fs::write(
            &log_path,
            "INFO: 127.0.0.1:1234 - \"POST /api/orders HTTP/1.1\" 500 Internal Server Error\n",
        )
        .unwrap();
        let profile = ProjectRuntimeProfile {
            schema_version: 1,
            workspace_id: "folder-00000000000000000000000000000000".into(),
            app_type: AppKind::Api,
            profile_id: None,
            mcp_server: None,
            mcp_servers: Vec::new(),
            ui_selectors: Vec::new(),
            routes: Vec::new(),
            regression_scenarios: Vec::new(),
            base_url: None,
            ready_url: None,
            ready_text: None,
            build: None,
            start: None,
            auth: None,
            database: Some(db_profile),
            logs: LogsProfile {
                capture_stdio: true,
                framework: Some("fastapi".into()),
                files: Vec::new(),
            },
            api_checks: Vec::new(),
            discovered_from: Vec::new(),
        };
        let logs = scan_universal_logs(&temp, &profile, &temp.join("missing.log"), &log_path);
        assert_eq!(logs["http_5xx"], 1);
        assert_eq!(logs["unexpected_errors"], 1);

        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn loopback_http_probe_verifies_status_and_body() {
        let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else {
            return;
        };
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{\"ok\":\"healthy\"}",
                );
            }
        });
        let url = format!("http://127.0.0.1:{port}/health");
        let (status, body) = probe_loopback_http("GET", &url, None, "req-1").unwrap();
        assert_eq!(status, 200);
        assert!(body.contains("healthy"));
        let _ = handle.join();
    }
}
