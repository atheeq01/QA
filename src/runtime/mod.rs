use crate::write_atomic;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const RUNTIME_SCHEMA_VERSION: u32 = 1;
pub const APPROVED_PROFILE_ID: &str = "web-dev";
pub const APPROVED_COMPONENT_ID: &str = "qa-forge-web-fixture";
pub const APPROVED_HOST: &str = "127.0.0.1";
pub const APPROVED_PORT: u16 = 4173;
pub const APPROVED_URL: &str = "http://127.0.0.1:4173/";

pub const DEFAULT_BUILD_TIMEOUT_MS: u64 = 60_000;
pub const DEFAULT_START_TIMEOUT_MS: u64 = 30_000;
pub const MIN_TIMEOUT_MS: u64 = 100;
pub const MAX_TIMEOUT_MS: u64 = 120_000;

pub const DEFAULT_LOG_TAIL_LINES: usize = 200;
pub const MAX_LOG_TAIL_LINES: usize = 1_000;
const MAX_LOG_READ_BYTES: usize = 64 * 1024;
const STOP_WAIT_MS: u64 = 3_000;
const HTTP_POLL_INTERVAL_MS: u64 = 50;
const HTTP_IO_TIMEOUT_MS: u64 = 300;
const MAX_RUN_ID_LEN: usize = 64;

static RUN_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevCommand {
    Build { profile: String, timeout_ms: u64 },
    Start { profile: String, timeout_ms: u64 },
    Status { run_id: Option<String> },
    Logs { run_id: Option<String>, tail: usize },
    Stop { run_id: Option<String> },
    Cancel { run_id: Option<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleStatus {
    Building,
    Built,
    BuildFailed,
    Starting,
    Ready,
    Stopped,
    Cancelled,
    StartupTimeout,
    StartFailed,
    UnexpectedExit,
    CleanupIncomplete,
}

impl LifecycleStatus {
    pub fn is_pass(self) -> bool {
        matches!(self, Self::Built | Self::Ready | Self::Stopped)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunState {
    pub schema_version: u32,
    pub run_id: String,
    pub profile_id: String,
    pub component_id: String,
    pub status: LifecycleStatus,
    pub url: String,
    pub pid: Option<u32>,
    pub process_start_time_100ns: Option<u64>,
    pub started_at_epoch_ms: u64,
    pub startup_duration_ms: Option<u64>,
    pub exit_code: Option<i32>,
    pub cleanup_confirmed: bool,
    pub error: Option<String>,
    pub stdout_log: String,
    pub stderr_log: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevLogsOutput {
    pub schema_version: u32,
    pub run_id: String,
    pub status: LifecycleStatus,
    pub tail_lines: usize,
    pub stdout_lines: Vec<String>,
    pub stderr_lines: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone)]
struct RuntimePaths {
    fixture_dir: PathBuf,
    data_root: PathBuf,
}

#[derive(Debug, Clone)]
struct FixedProgramSpec {
    program: PathBuf,
    args: Vec<String>,
    working_dir: PathBuf,
}

pub fn validate_profile_id(profile: &str) -> Result<(), String> {
    if profile != APPROVED_PROFILE_ID {
        return Err(format!(
            "unsupported profile '{profile}'; only '{APPROVED_PROFILE_ID}' is approved in S1"
        ));
    }
    Ok(())
}

pub fn validate_timeout_ms(timeout_ms: u64) -> Result<(), String> {
    if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&timeout_ms) {
        return Err(format!(
            "timeout_ms {timeout_ms} out of bounds ({MIN_TIMEOUT_MS}..={MAX_TIMEOUT_MS})"
        ));
    }
    Ok(())
}

pub fn validate_tail_lines(tail: usize) -> Result<(), String> {
    if tail == 0 || tail > MAX_LOG_TAIL_LINES {
        return Err(format!(
            "tail lines {tail} out of bounds (1..={MAX_LOG_TAIL_LINES})"
        ));
    }
    Ok(())
}

pub fn validate_run_id(run_id: &str) -> Result<(), String> {
    if run_id.is_empty() || run_id.len() > MAX_RUN_ID_LEN {
        return Err(format!(
            "invalid run_id length {}; expected 1..={MAX_RUN_ID_LEN}",
            run_id.len()
        ));
    }
    if !run_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("invalid run_id: only ASCII alphanumeric, '-' and '_' are allowed".to_string());
    }
    Ok(())
}

pub fn execute_dev_command(cmd: DevCommand) -> Result<String, (Option<String>, String)> {
    let paths = resolve_runtime_paths().map_err(|e| (None, e))?;
    match cmd {
        DevCommand::Build {
            profile,
            timeout_ms,
        } => {
            validate_profile_id(&profile).map_err(|e| (None, e))?;
            validate_timeout_ms(timeout_ms).map_err(|e| (None, e))?;
            let state =
                run_build(&paths, Duration::from_millis(timeout_ms)).map_err(|e| (None, e))?;
            let json = serialize_pretty(&state).map_err(|e| (None, e))?;
            if state.status.is_pass() {
                Ok(json)
            } else {
                let err = state
                    .error
                    .clone()
                    .unwrap_or_else(|| "web-dev build failed".to_string());
                Err((Some(json), err))
            }
        }
        DevCommand::Start {
            profile,
            timeout_ms,
        } => {
            validate_profile_id(&profile).map_err(|e| (None, e))?;
            validate_timeout_ms(timeout_ms).map_err(|e| (None, e))?;
            let state = run_start(
                &paths,
                Duration::from_millis(timeout_ms),
                APPROVED_PORT,
                None,
                None,
            )
            .map_err(|e| (None, e))?;
            let json = serialize_pretty(&state).map_err(|e| (None, e))?;
            if state.status.is_pass() {
                Ok(json)
            } else {
                let err = state
                    .error
                    .clone()
                    .unwrap_or_else(|| "web-dev start failed".to_string());
                Err((Some(json), err))
            }
        }
        DevCommand::Status { run_id } => {
            let state = get_status(&paths, run_id.as_deref()).map_err(|e| (None, e))?;
            let json = serialize_pretty(&state).map_err(|e| (None, e))?;
            if state.status.is_pass() {
                Ok(json)
            } else {
                let err = state.error.clone().unwrap_or_else(|| {
                    format!("run '{}' is in state {:?}", state.run_id, state.status)
                });
                Err((Some(json), err))
            }
        }
        DevCommand::Logs { run_id, tail } => {
            validate_tail_lines(tail).map_err(|e| (None, e))?;
            let logs = read_logs(&paths, run_id.as_deref(), tail).map_err(|e| (None, e))?;
            let json = serialize_pretty(&logs).map_err(|e| (None, e))?;
            Ok(json)
        }
        DevCommand::Stop { run_id } => {
            let state = stop_run(&paths, run_id.as_deref(), false).map_err(|e| (None, e))?;
            let json = serialize_pretty(&state).map_err(|e| (None, e))?;
            if state.status.is_pass() {
                Ok(json)
            } else {
                let err = state
                    .error
                    .clone()
                    .unwrap_or_else(|| "web-dev stop failed".to_string());
                Err((Some(json), err))
            }
        }
        DevCommand::Cancel { run_id } => {
            let state = stop_run(&paths, run_id.as_deref(), true).map_err(|e| (None, e))?;
            let json = serialize_pretty(&state).map_err(|e| (None, e))?;
            let err = state
                .error
                .clone()
                .unwrap_or_else(|| format!("run '{}' cancelled", state.run_id));
            Err((Some(json), err))
        }
    }
}

fn serialize_pretty<T: Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string_pretty(value).map_err(|err| format!("failed to serialize output: {err}"))
}

fn resolve_runtime_paths() -> Result<RuntimePaths, String> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let canonical_root = fs::canonicalize(manifest_dir).map_err(|err| {
        format!(
            "failed to canonicalize repository root '{}': {err}",
            manifest_dir.display()
        )
    })?;
    let candidate = canonical_root.join("fixtures").join("web");
    if !candidate.join("package.json").is_file() {
        return Err(format!(
            "reviewed fixture 'fixtures/web/package.json' not found under '{}'",
            canonical_root.display()
        ));
    }
    let canonical_fixture = fs::canonicalize(&candidate).map_err(|err| {
        format!(
            "failed to canonicalize fixture directory '{}': {err}",
            candidate.display()
        )
    })?;
    if !canonical_fixture.starts_with(&canonical_root) {
        return Err("fixture directory resolves outside repository root".to_string());
    }
    let data_root = canonical_root.join(".qa-data").join("dev");
    Ok(RuntimePaths {
        fixture_dir: canonical_fixture,
        data_root,
    })
}

pub(crate) fn epoch_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn next_run_id() -> String {
    let seq = RUN_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let ts = epoch_ms_now();
    format!("{APPROVED_PROFILE_ID}-{ts}-{pid}-{seq}")
}

fn next_run_nonce() -> String {
    let seq = RUN_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let ts = epoch_ms_now();
    format!("qa-nonce-{ts}-{pid}-{seq}")
}

fn run_dir(paths: &RuntimePaths, run_id: &str) -> Result<PathBuf, String> {
    validate_run_id(run_id)?;
    Ok(paths.data_root.join(run_id))
}

fn ensure_run_dir(
    paths: &RuntimePaths,
    run_id: &str,
) -> Result<(PathBuf, PathBuf, PathBuf), String> {
    fs::create_dir_all(&paths.data_root).map_err(|err| {
        format!(
            "failed to create .qa-data directory '{}': {err}",
            paths.data_root.display()
        )
    })?;
    let dir = run_dir(paths, run_id)?;
    fs::create_dir_all(&dir)
        .map_err(|err| format!("failed to create run directory '{}': {err}", dir.display()))?;
    let stdout_path = dir.join("stdout.log");
    let stderr_path = dir.join("stderr.log");
    Ok((dir, stdout_path, stderr_path))
}

fn save_run_state(paths: &RuntimePaths, state: &RunState) -> Result<(), String> {
    let dir = run_dir(paths, &state.run_id)?;
    fs::create_dir_all(&dir)
        .map_err(|err| format!("failed to create run directory '{}': {err}", dir.display()))?;
    let state_path = dir.join("state.json");
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|err| format!("failed to serialize run state: {err}"))?;
    write_atomic(&state_path, &bytes)?;

    let latest_path = paths.data_root.join("latest.txt");
    write_atomic(&latest_path, state.run_id.as_bytes())
}

fn resolve_target_run_id(paths: &RuntimePaths, run_id: Option<&str>) -> Result<String, String> {
    match run_id {
        Some(id) => {
            validate_run_id(id)?;
            Ok(id.to_string())
        }
        None => {
            let latest_path = paths.data_root.join("latest.txt");
            let raw = fs::read_to_string(&latest_path).map_err(|err| {
                format!(
                    "no --run-id provided and no latest run recorded at '{}': {err}",
                    latest_path.display()
                )
            })?;
            let trimmed = raw.trim();
            validate_run_id(trimmed)?;
            Ok(trimmed.to_string())
        }
    }
}

fn load_run_state(paths: &RuntimePaths, run_id: &str) -> Result<RunState, String> {
    let dir = run_dir(paths, run_id)?;
    let state_path = dir.join("state.json");
    let raw = fs::read_to_string(&state_path).map_err(|err| {
        format!(
            "failed to read state for run '{run_id}' at '{}': {err}",
            state_path.display()
        )
    })?;
    serde_json::from_str(&raw)
        .map_err(|err| format!("malformed state.json for run '{run_id}': {err}"))
}

pub(crate) fn apply_sanitized_env(cmd: &mut Command) {
    cmd.env_clear();

    // Allowlist only essential OS/runtime variables; never inherit model or cloud keys.
    for key in [
        "PATH",
        "SystemRoot",
        "SYSTEMROOT",
        "ComSpec",
        "COMSPEC",
        "PATHEXT",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "HOMEDRIVE",
        "HOMEPATH",
        "windir",
    ] {
        if let Ok(val) = std::env::var(key) {
            cmd.env(key, val);
        }
    }
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot")
        && let Some(std::path::Component::Prefix(prefix)) = Path::new(&root).components().next()
        && matches!(prefix.kind(), std::path::Prefix::Disk(_))
    {
        // Windows expands ProgramData through SystemDrive. Preserve the drive
        // in sanitized children so Windows does not create a relative cache.
        cmd.env("SystemDrive", prefix.as_os_str());
    }
}

fn build_sanitized_command(spec: &FixedProgramSpec) -> Command {
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args);
    cmd.current_dir(&spec.working_dir);
    apply_sanitized_env(&mut cmd);
    cmd
}

fn node_program_path() -> Result<PathBuf, String> {
    Ok(PathBuf::from("node"))
}

fn fixed_build_steps(fixture_dir: &Path) -> Result<Vec<FixedProgramSpec>, String> {
    let tsc_script = fixture_dir
        .join("node_modules")
        .join("typescript")
        .join("bin")
        .join("tsc");
    let vite_script = fixture_dir
        .join("node_modules")
        .join("vite")
        .join("bin")
        .join("vite.js");

    if !tsc_script.is_file() || !vite_script.is_file() {
        return Err(
            "reviewed fixture dependencies missing (run offline npm ci in fixtures/web first)"
                .to_string(),
        );
    }

    let node = node_program_path()?;
    Ok(vec![
        FixedProgramSpec {
            program: node.clone(),
            args: vec![
                tsc_script.to_string_lossy().into_owned(),
                "--noEmit".to_string(),
            ],
            working_dir: fixture_dir.to_path_buf(),
        },
        FixedProgramSpec {
            program: node,
            args: vec![
                vite_script.to_string_lossy().into_owned(),
                "build".to_string(),
            ],
            working_dir: fixture_dir.to_path_buf(),
        },
    ])
}

fn fixed_dev_server_spec(fixture_dir: &Path) -> Result<FixedProgramSpec, String> {
    let vite_script = fixture_dir
        .join("node_modules")
        .join("vite")
        .join("bin")
        .join("vite.js");
    if !vite_script.is_file() {
        return Err(
            "reviewed fixture dependencies missing (node_modules/vite/bin/vite.js not found)"
                .to_string(),
        );
    }
    Ok(FixedProgramSpec {
        program: node_program_path()?,
        args: vec![
            vite_script.to_string_lossy().into_owned(),
            "--host".to_string(),
            APPROVED_HOST.to_string(),
            "--port".to_string(),
            APPROVED_PORT.to_string(),
            "--strictPort".to_string(),
        ],
        working_dir: fixture_dir.to_path_buf(),
    })
}

fn open_log_file_pair(
    stdout_path: &Path,
    stderr_path: &Path,
    append: bool,
) -> Result<(File, File), String> {
    let mut out_opts = OpenOptions::new();
    out_opts.create(true).write(true);
    if append {
        out_opts.append(true);
    } else {
        out_opts.truncate(true);
    }
    let stdout_file = out_opts.open(stdout_path).map_err(|err| {
        format!(
            "failed to open stdout log '{}': {err}",
            stdout_path.display()
        )
    })?;

    let mut err_opts = OpenOptions::new();
    err_opts.create(true).write(true);
    if append {
        err_opts.append(true);
    } else {
        err_opts.truncate(true);
    }
    let stderr_file = err_opts.open(stderr_path).map_err(|err| {
        format!(
            "failed to open stderr log '{}': {err}",
            stderr_path.display()
        )
    })?;

    Ok((stdout_file, stderr_file))
}

fn run_build(paths: &RuntimePaths, timeout: Duration) -> Result<RunState, String> {
    let steps = fixed_build_steps(&paths.fixture_dir)?;
    run_build_steps(paths, &steps, timeout)
}

fn run_build_steps(
    paths: &RuntimePaths,
    steps: &[FixedProgramSpec],
    timeout: Duration,
) -> Result<RunState, String> {
    let run_id = next_run_id();
    let (_dir, stdout_path, stderr_path) = ensure_run_dir(paths, &run_id)?;
    let started_at_epoch_ms = epoch_ms_now();
    let start_instant = Instant::now();
    let deadline = start_instant + timeout;

    let mut state = RunState {
        schema_version: RUNTIME_SCHEMA_VERSION,
        run_id: run_id.clone(),
        profile_id: APPROVED_PROFILE_ID.to_string(),
        component_id: APPROVED_COMPONENT_ID.to_string(),
        status: LifecycleStatus::Building,
        url: APPROVED_URL.to_string(),
        pid: None,
        process_start_time_100ns: None,
        started_at_epoch_ms,
        startup_duration_ms: None,
        exit_code: None,
        cleanup_confirmed: true,
        error: None,
        stdout_log: stdout_path.display().to_string(),
        stderr_log: stderr_path.display().to_string(),
    };
    save_run_state(paths, &state)?;

    for (idx, step) in steps.iter().enumerate() {
        let (stdout_file, stderr_file) = open_log_file_pair(&stdout_path, &stderr_path, idx > 0)?;
        let mut cmd = build_sanitized_command(step);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::from(stdout_file))
            .stderr(Stdio::from(stderr_file));

        let mut child = cmd.spawn().map_err(|err| {
            state.status = LifecycleStatus::BuildFailed;
            state.error = Some(format!("failed to spawn build step {}: {err}", idx + 1));
            let _ = save_run_state(paths, &state);
            format!("failed to spawn build step {}: {err}", idx + 1)
        })?;

        let pid = child.id();
        let start_id = process_start_identity(pid);
        state.pid = Some(pid);
        state.process_start_time_100ns = start_id;
        state.cleanup_confirmed = false;
        save_run_state(paths, &state)?;

        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let code = status.code();
                    state.exit_code = code;
                    state.cleanup_confirmed = true;
                    if !status.success() {
                        state.status = LifecycleStatus::BuildFailed;
                        state.startup_duration_ms =
                            Some(start_instant.elapsed().as_millis() as u64);
                        state.error = Some(format!(
                            "build step {} failed with exit code {:?}",
                            idx + 1,
                            code
                        ));
                        save_run_state(paths, &state)?;
                        return Ok(state);
                    }
                    break;
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let cleanup = terminate_owned_tree(&mut child, pid, start_id);
                        state.status = LifecycleStatus::BuildFailed;
                        state.cleanup_confirmed = cleanup;
                        state.startup_duration_ms =
                            Some(start_instant.elapsed().as_millis() as u64);
                        state.error = Some(format!(
                            "build timed out after {}ms (cleanup_confirmed={cleanup})",
                            timeout.as_millis()
                        ));
                        save_run_state(paths, &state)?;
                        return Ok(state);
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(err) => {
                    let cleanup = terminate_owned_tree(&mut child, pid, start_id);
                    state.status = LifecycleStatus::BuildFailed;
                    state.cleanup_confirmed = cleanup;
                    state.error = Some(format!("failed waiting on build step {}: {err}", idx + 1));
                    save_run_state(paths, &state)?;
                    return Ok(state);
                }
            }
        }
    }

    state.status = LifecycleStatus::Built;
    state.startup_duration_ms = Some(start_instant.elapsed().as_millis() as u64);
    state.cleanup_confirmed = true;
    save_run_state(paths, &state)?;
    Ok(state)
}

fn run_start(
    paths: &RuntimePaths,
    timeout: Duration,
    readiness_port: u16,
    override_spec: Option<FixedProgramSpec>,
    cancel_flag: Option<Arc<AtomicBool>>,
) -> Result<RunState, String> {
    let spec = match override_spec {
        Some(s) => s,
        None => fixed_dev_server_spec(&paths.fixture_dir)?,
    };
    let run_id = next_run_id();
    let run_nonce = next_run_nonce();
    let (dir, stdout_path, stderr_path) = ensure_run_dir(paths, &run_id)?;
    let (stdout_file, stderr_file) = open_log_file_pair(&stdout_path, &stderr_path, false)?;

    let started_at_epoch_ms = epoch_ms_now();
    let start_instant = Instant::now();
    let deadline = start_instant + timeout;
    let url = format!("http://{APPROVED_HOST}:{readiness_port}/");

    let mut cmd = build_sanitized_command(&spec);
    cmd.env("QA_FORGE_RUN_NONCE", &run_nonce);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file));
    configure_detached_stdio_and_flags(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|err| format!("failed to spawn web-dev process: {err}"))?;
    let pid = child.id();
    let start_id = process_start_identity(pid);

    let mut state = RunState {
        schema_version: RUNTIME_SCHEMA_VERSION,
        run_id: run_id.clone(),
        profile_id: APPROVED_PROFILE_ID.to_string(),
        component_id: APPROVED_COMPONENT_ID.to_string(),
        status: LifecycleStatus::Starting,
        url,
        pid: Some(pid),
        process_start_time_100ns: start_id,
        started_at_epoch_ms,
        startup_duration_ms: None,
        exit_code: None,
        cleanup_confirmed: false,
        error: None,
        stdout_log: stdout_path.display().to_string(),
        stderr_log: stderr_path.display().to_string(),
    };
    save_run_state(paths, &state)?;

    let cancel_marker = dir.join("cancel.requested");
    let addr: SocketAddr = format!("{APPROVED_HOST}:{readiness_port}")
        .parse()
        .map_err(|err| format!("invalid readiness socket address: {err}"))?;

    loop {
        if is_cancel_requested(&cancel_flag, &cancel_marker) {
            let cleanup = terminate_owned_tree(&mut child, pid, start_id);
            state.status = LifecycleStatus::Cancelled;
            state.cleanup_confirmed = cleanup;
            state.startup_duration_ms = Some(start_instant.elapsed().as_millis() as u64);
            state.error = Some("startup cancelled".to_string());
            save_run_state(paths, &state)?;
            return Ok(state);
        }

        match child.try_wait() {
            Ok(Some(status)) => {
                state.exit_code = status.code();
                // Root exited on its own; any descendant processes are unproved.
                state.cleanup_confirmed = false;
                state.status = LifecycleStatus::UnexpectedExit;
                state.startup_duration_ms = Some(start_instant.elapsed().as_millis() as u64);
                state.error = Some(format!(
                    "web-dev process exited prematurely with code {:?}",
                    status.code()
                ));
                save_run_state(paths, &state)?;
                return Ok(state);
            }
            Ok(None) => {}
            Err(err) => {
                let cleanup = terminate_owned_tree(&mut child, pid, start_id);
                state.cleanup_confirmed = cleanup;
                state.status = LifecycleStatus::StartFailed;
                state.startup_duration_ms = Some(start_instant.elapsed().as_millis() as u64);
                state.error = Some(format!("failed checking web-dev process state: {err}"));
                save_run_state(paths, &state)?;
                return Ok(state);
            }
        }

        let now = Instant::now();
        if now >= deadline {
            let cleanup = terminate_owned_tree(&mut child, pid, start_id);
            state.cleanup_confirmed = cleanup;
            state.status = LifecycleStatus::StartupTimeout;
            state.startup_duration_ms = Some(start_instant.elapsed().as_millis() as u64);
            state.error = Some(format!(
                "HTTP readiness at {} timed out after {}ms (cleanup_confirmed={cleanup})",
                state.url,
                timeout.as_millis()
            ));
            save_run_state(paths, &state)?;
            return Ok(state);
        }

        let remaining = deadline.saturating_duration_since(now);
        let io_budget = remaining.min(Duration::from_millis(HTTP_IO_TIMEOUT_MS));
        if check_health_identity(addr, readiness_port, &run_nonce, io_budget) {
            // Re-verify the owned process is still alive so we never attach to a foreign listener.
            if let Ok(None) = child.try_wait() {
                state.status = LifecycleStatus::Ready;
                state.startup_duration_ms = Some(start_instant.elapsed().as_millis() as u64);
                save_run_state(paths, &state)?;
                return Ok(state);
            }
        }

        let sleep_for = remaining.min(Duration::from_millis(HTTP_POLL_INTERVAL_MS));
        if !sleep_for.is_zero() {
            thread::sleep(sleep_for);
        }
    }
}

fn is_cancel_requested(flag: &Option<Arc<AtomicBool>>, marker: &Path) -> bool {
    flag.as_ref().is_some_and(|f| f.load(Ordering::Relaxed)) || marker.exists()
}

const MAX_HEALTH_RESPONSE_BYTES: usize = 4096;

#[derive(Deserialize)]
struct HealthIdentityPayload {
    status: String,
    run_nonce: Option<String>,
}

pub(crate) fn check_health_identity(
    addr: SocketAddr,
    port: u16,
    expected_nonce: &str,
    timeout: Duration,
) -> bool {
    if timeout.is_zero() || expected_nonce.is_empty() {
        return false;
    }
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let req = format!(
        "GET /__qa/health HTTP/1.0\r\nHost: {APPROVED_HOST}:{port}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }

    let mut buf = Vec::new();
    let mut chunk = [0_u8; 1024];
    let mut expected_total: Option<usize> = None;
    loop {
        if buf.len() > MAX_HEALTH_RESPONSE_BYTES {
            return false;
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > MAX_HEALTH_RESPONSE_BYTES {
                    return false;
                }
                if expected_total.is_none()
                    && let Some(sep) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let head = String::from_utf8_lossy(&buf[..sep]);
                    if let Some(cl) = head.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            v.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    }) {
                        expected_total = Some(sep + 4 + cl);
                    }
                }
                if let Some(t) = expected_total
                    && buf.len() >= t
                {
                    buf.truncate(t);
                    break;
                }
            }
            Err(_) => return false,
        }
    }
    if buf.is_empty() || buf.len() > MAX_HEALTH_RESPONSE_BYTES {
        return false;
    }

    let raw = String::from_utf8_lossy(&buf);
    let Some((head, body)) = raw
        .split_once("\r\n\r\n")
        .or_else(|| raw.split_once("\n\n"))
    else {
        return false;
    };
    let status_line = head.lines().next().unwrap_or("");
    if !status_line.starts_with("HTTP/1.") || !status_line.contains(" 200") {
        return false;
    }

    let Ok(payload) = serde_json::from_str::<HealthIdentityPayload>(body.trim()) else {
        return false;
    };
    payload.status == "ok" && payload.run_nonce.as_deref() == Some(expected_nonce)
}

pub(crate) fn inspect_run_state_and_dir(
    run_id: Option<&str>,
) -> Result<(RunState, PathBuf), String> {
    let paths = resolve_runtime_paths()?;
    let state = get_status(&paths, run_id)?;
    let dir = run_dir(&paths, &state.run_id)?;
    Ok((state, dir))
}

pub(crate) fn installed_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    dir.join("qa-forge-portable")
        .is_file()
        .then(|| dir.to_owned())
}

pub(crate) fn resolve_qa_data_subdir(name: &str) -> Result<PathBuf, String> {
    if let Some(root) = DATA_ROOT.get() {
        return Ok(root.join(name));
    }
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let canonical_root = fs::canonicalize(manifest_dir).map_err(|err| {
        format!(
            "failed to canonicalize repository root '{}': {err}",
            manifest_dir.display()
        )
    })?;
    Ok(canonical_root.join(".qa-data").join(name))
}

static DATA_ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Keep captured console helpers from opening a window in Studio.
pub(crate) fn hide_console(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// Set the host application's private evidence directory before starting any runs.
pub fn set_host_data_root(root: &Path) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let canonical = fs::canonicalize(root).map_err(|e| e.to_string())?;
    DATA_ROOT
        .set(canonical)
        .map_err(|_| "Evidence root is already configured.".into())
}

fn get_status(paths: &RuntimePaths, run_id: Option<&str>) -> Result<RunState, String> {
    let resolved_id = resolve_target_run_id(paths, run_id)?;
    let mut state = load_run_state(paths, &resolved_id)?;

    if matches!(
        state.status,
        LifecycleStatus::Starting | LifecycleStatus::Ready
    ) && let Some(pid) = state.pid
    {
        let alive = is_owned_process_alive(pid, state.process_start_time_100ns);
        if !alive {
            state.status = LifecycleStatus::UnexpectedExit;
            // Only root absence was observed; any descendant processes are unproved.
            state.cleanup_confirmed = false;
            if state.error.is_none() {
                state.error = Some(format!(
                    "owned web-dev process (pid={pid}) is no longer running"
                ));
            }
            save_run_state(paths, &state)?;
        }
    }

    Ok(state)
}

fn stop_run(
    paths: &RuntimePaths,
    run_id: Option<&str>,
    is_cancel: bool,
) -> Result<RunState, String> {
    let resolved_id = resolve_target_run_id(paths, run_id)?;
    let mut state = load_run_state(paths, &resolved_id)?;
    let dir = run_dir(paths, &resolved_id)?;

    if is_cancel {
        let _ = fs::write(dir.join("cancel.requested"), b"cancelled\n");
    }

    if let Some(pid) = state.pid {
        let confirmed = terminate_pid_tree_with_identity(pid, state.process_start_time_100ns);
        state.cleanup_confirmed = confirmed;
        if is_cancel {
            state.status = LifecycleStatus::Cancelled;
            state.error = Some(if confirmed {
                "run cancelled and owned process tree cleaned up".to_string()
            } else {
                "run cancelled but cleanup could not be fully confirmed".to_string()
            });
        } else if confirmed {
            state.status = LifecycleStatus::Stopped;
            state.error = None;
        } else {
            state.status = LifecycleStatus::CleanupIncomplete;
            state.error = Some(format!(
                "owned process tree for pid={pid} could not be confirmed stopped"
            ));
        }
    } else {
        state.cleanup_confirmed = true;
        if is_cancel {
            state.status = LifecycleStatus::Cancelled;
            state.error = Some("run cancelled (no active process)".to_string());
        } else {
            state.status = LifecycleStatus::Stopped;
        }
    }

    save_run_state(paths, &state)?;
    Ok(state)
}

fn read_logs(
    paths: &RuntimePaths,
    run_id: Option<&str>,
    tail: usize,
) -> Result<DevLogsOutput, String> {
    let resolved_id = resolve_target_run_id(paths, run_id)?;
    let state = load_run_state(paths, &resolved_id)?;
    let dir = run_dir(paths, &resolved_id)?;

    let (stdout_lines, out_trunc) = read_bounded_tail_lines(&dir.join("stdout.log"), tail)?;
    let (stderr_lines, err_trunc) = read_bounded_tail_lines(&dir.join("stderr.log"), tail)?;

    Ok(DevLogsOutput {
        schema_version: RUNTIME_SCHEMA_VERSION,
        run_id: state.run_id,
        status: state.status,
        tail_lines: tail,
        stdout_lines,
        stderr_lines,
        truncated: out_trunc || err_trunc,
    })
}

fn read_bounded_tail_lines(path: &Path, tail: usize) -> Result<(Vec<String>, bool), String> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok((Vec::new(), false)),
        Err(err) => return Err(format!("failed to open log '{}': {err}", path.display())),
    };

    let len = file
        .metadata()
        .map_err(|err| format!("failed to stat log '{}': {err}", path.display()))?
        .len();

    let mut truncated = false;
    if len > MAX_LOG_READ_BYTES as u64 {
        truncated = true;
        file.seek(SeekFrom::End(-(MAX_LOG_READ_BYTES as i64)))
            .map_err(|err| format!("failed to seek log '{}': {err}", path.display()))?;
    }

    let mut buf = Vec::new();
    file.take((MAX_LOG_READ_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|err| format!("failed to read log '{}': {err}", path.display()))?;

    let text = String::from_utf8_lossy(&buf);
    let mut ring: VecDeque<String> = VecDeque::with_capacity(tail);
    let mut line_iter = text.lines();
    if truncated {
        // Drop partial first line when seeking into the middle of a large log.
        let _ = line_iter.next();
    }
    for line in line_iter {
        if ring.len() == tail {
            truncated = true;
            ring.pop_front();
        }
        ring.push_back(line.to_string());
    }

    Ok((ring.into_iter().collect(), truncated))
}

pub(crate) fn terminate_owned_tree(child: &mut Child, pid: u32, start_id: Option<u64>) -> bool {
    let tree_ok = terminate_pid_tree_with_identity(pid, start_id);
    let _ = child.kill();
    let deadline = Instant::now() + Duration::from_millis(STOP_WAIT_MS);
    let mut reaped = false;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(_)) => {
                reaped = true;
                break;
            }
            Ok(None) => thread::sleep(Duration::from_millis(15)),
            Err(_) => break,
        }
    }
    tree_ok && reaped && !is_owned_process_alive(pid, start_id)
}

#[cfg(windows)]
mod win_proc {
    use super::*;
    use std::collections::HashSet;
    use std::ffi::c_void;

    const PROCESS_TERMINATE: u32 = 0x0001;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const STILL_ACTIVE: u32 = 259;
    const STD_INPUT_HANDLE: u32 = (-10_i32) as u32;
    const STD_OUTPUT_HANDLE: u32 = (-11_i32) as u32;
    const STD_ERROR_HANDLE: u32 = (-12_i32) as u32;
    const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    unsafe extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetProcessTimes(
            handle: *mut c_void,
            creation_time: *mut FileTime,
            exit_time: *mut FileTime,
            kernel_time: *mut FileTime,
            user_time: *mut FileTime,
        ) -> i32;
        fn GetExitCodeProcess(handle: *mut c_void, exit_code: *mut u32) -> i32;
        fn TerminateProcess(handle: *mut c_void, exit_code: u32) -> i32;
        fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
        fn CreateToolhelp32Snapshot(flags: u32, th32_process_id: u32) -> *mut c_void;
        fn Process32FirstW(snapshot: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snapshot: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
        fn GetStdHandle(n_std_handle: u32) -> *mut c_void;
        fn SetHandleInformation(h_object: *mut c_void, dw_mask: u32, dw_flags: u32) -> i32;
    }

    pub fn configure_detached_stdio_and_flags(cmd: &mut Command) {
        use std::os::windows::process::CommandExt;

        // Prevent a detached dev server from inheriting the caller's stdout/stderr
        // pipe handles, which would block captured callers waiting for EOF.
        let invalid = (-1_isize) as *mut c_void;
        for std_id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            let handle = unsafe { GetStdHandle(std_id) };
            if !handle.is_null() && handle != invalid {
                unsafe {
                    let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
                }
            }
        }

        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }

    struct HandleGuard(*mut c_void);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    fn filetime_to_u64(ft: FileTime) -> u64 {
        ((ft.high as u64) << 32) | (ft.low as u64)
    }

    fn query_creation_time(handle: *mut c_void) -> Option<u64> {
        let mut creation = FileTime { low: 0, high: 0 };
        let mut exit = FileTime { low: 0, high: 0 };
        let mut kernel = FileTime { low: 0, high: 0 };
        let mut user = FileTime { low: 0, high: 0 };
        let ok =
            unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
        if ok == 0 {
            None
        } else {
            Some(filetime_to_u64(creation))
        }
    }

    pub fn process_start_identity(pid: u32) -> Option<u64> {
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let _guard = HandleGuard(handle);
        query_creation_time(handle)
    }

    pub(crate) fn child_start_identity(child: &Child) -> Option<u64> {
        use std::os::windows::io::AsRawHandle;

        query_creation_time(child.as_raw_handle())
    }

    pub fn is_owned_process_alive(pid: u32, expected_start: Option<u64>) -> bool {
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return false;
        }
        let _guard = HandleGuard(handle);

        if let Some(expected) = expected_start {
            match query_creation_time(handle) {
                Some(actual) if actual == expected => {}
                _ => return false,
            }
        }

        let mut exit_code: u32 = 0;
        let ok = unsafe { GetExitCodeProcess(handle, &mut exit_code) };
        ok != 0 && exit_code == STILL_ACTIVE
    }

    #[derive(Clone, Copy)]
    struct TrackedProcess {
        pid: u32,
        start_time: u64,
    }

    enum TreeDiscovery {
        Complete(Vec<TrackedProcess>),
        Uncertain,
    }

    fn process_edges() -> Option<Vec<(u32, u32)>> {
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        let invalid = (-1_isize) as *mut c_void;
        if snap.is_null() || snap == invalid {
            return None;
        }
        let _guard = HandleGuard(snap);

        let mut edges: Vec<(u32, u32)> = Vec::new();
        let mut entry = ProcessEntry32W {
            dw_size: std::mem::size_of::<ProcessEntry32W>() as u32,
            cnt_usage: 0,
            th32_process_id: 0,
            th32_default_heap_id: 0,
            th32_module_id: 0,
            cnt_threads: 0,
            th32_parent_process_id: 0,
            pc_pri_class_base: 0,
            dw_flags: 0,
            sz_exe_file: [0; 260],
        };

        if unsafe { Process32FirstW(snap, &mut entry) } == 0 {
            return None;
        }
        loop {
            edges.push((entry.th32_process_id, entry.th32_parent_process_id));
            if unsafe { Process32NextW(snap, &mut entry) } == 0 {
                break;
            }
        }
        Some(edges)
    }

    fn collect_descendants(root_pid: u32, root_start: u64) -> TreeDiscovery {
        let Some(edges) = process_edges() else {
            return TreeDiscovery::Uncertain;
        };
        let mut owned = HashSet::new();
        let mut queue = VecDeque::new();
        owned.insert(root_pid);
        queue.push_back(TrackedProcess {
            pid: root_pid,
            start_time: root_start,
        });

        let mut descendants = Vec::new();
        while let Some(parent) = queue.pop_front() {
            for &(child_pid, ppid) in &edges {
                if ppid == parent.pid && child_pid != 0 && !owned.contains(&child_pid) {
                    let Some(child_start) = process_start_identity(child_pid) else {
                        // Transient utility processes can exit between the snapshot and OpenProcess.
                        // Only skip one when a new snapshot proves both it and its descendants are absent.
                        if process_edges().is_some_and(|current| {
                            !current
                                .iter()
                                .any(|&(pid, parent)| pid == child_pid || parent == child_pid)
                        }) {
                            continue;
                        }
                        return TreeDiscovery::Uncertain;
                    };
                    // A child cannot have started before its parent; skip reused/unrelated PIDs.
                    if child_start < parent.start_time {
                        continue;
                    }
                    let tracked = TrackedProcess {
                        pid: child_pid,
                        start_time: child_start,
                    };
                    owned.insert(child_pid);
                    queue.push_back(tracked);
                    descendants.push(tracked);
                }
            }
        }

        // Terminate deepest descendants first.
        descendants.reverse();
        TreeDiscovery::Complete(descendants)
    }

    pub fn terminate_pid_tree_with_identity(pid: u32, expected_start: Option<u64>) -> bool {
        let Some(root_start) = expected_start else {
            return false;
        };
        if !is_owned_process_alive(pid, Some(root_start)) {
            return false;
        }

        let TreeDiscovery::Complete(mut targets) = collect_descendants(pid, root_start) else {
            return false;
        };
        targets.push(TrackedProcess {
            pid,
            start_time: root_start,
        });

        let deadline = Instant::now() + Duration::from_millis(STOP_WAIT_MS);
        for target in &targets {
            let access = PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE;
            let handle = unsafe { OpenProcess(access, 0, target.pid) };
            if handle.is_null() {
                continue;
            }
            let _guard = HandleGuard(handle);
            if query_creation_time(handle) != Some(target.start_time) {
                continue;
            }
            let remaining_ms = deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(u32::MAX as u128) as u32;
            unsafe {
                let _ = TerminateProcess(handle, 1);
                let _ = WaitForSingleObject(handle, remaining_ms);
            }
        }

        targets
            .iter()
            .all(|target| !is_owned_process_alive(target.pid, Some(target.start_time)))
    }
}

#[cfg(not(windows))]
mod win_proc {
    pub(crate) fn child_start_identity(_child: &std::process::Child) -> Option<u64> {
        None
    }

    pub fn process_start_identity(_pid: u32) -> Option<u64> {
        None
    }

    pub fn is_owned_process_alive(_pid: u32, _expected_start: Option<u64>) -> bool {
        false
    }

    pub fn terminate_pid_tree_with_identity(_pid: u32, _expected_start: Option<u64>) -> bool {
        false
    }

    pub fn configure_detached_stdio_and_flags(_cmd: &mut std::process::Command) {}
}

pub(crate) use win_proc::{
    child_start_identity, configure_detached_stdio_and_flags, is_owned_process_alive,
    process_start_identity, terminate_pid_tree_with_identity,
};

#[cfg(test)]
mod tests;
