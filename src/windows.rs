use crate::runtime;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub const WINDOWS_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_WINDOWS_TIMEOUT_MS: u64 = 30_000;

static WIN_RUN_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WinTargetKind {
    Winforms,
    Wpf,
}

impl WinTargetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Winforms => "winforms",
            Self::Wpf => "wpf",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WinBuildConfig {
    Debug,
    Release,
}

impl WinBuildConfig {
    pub fn dir_name(self) -> &'static str {
        match self {
            Self::Debug => "Debug",
            Self::Release => "Release",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WinRectBounds {
    pub unit: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WinStyleField {
    pub value: String,
    pub unit: String,
    pub provenance: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WinElementStyle {
    pub foreground: Option<WinStyleField>,
    pub background: Option<WinStyleField>,
    pub font_family: WinStyleField,
    pub font_size: WinStyleField,
    pub font_weight: WinStyleField,
    pub padding: WinStyleField,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StyleHelperControlEntry {
    pub automation_id: String,
    pub foreground: Option<WinStyleField>,
    pub background: Option<WinStyleField>,
    pub font_family: WinStyleField,
    pub font_size: WinStyleField,
    pub font_weight: WinStyleField,
    pub padding: WinStyleField,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StyleHelperSnapshot {
    pub schema_version: u32,
    pub pid: u32,
    pub toolkit: String,
    pub controls: Vec<StyleHelperControlEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WinObservedElement {
    pub automation_id: Option<String>,
    pub role: String,
    pub name: Option<String>,
    pub class_name: String,
    pub enabled: bool,
    pub visible: bool,
    pub offscreen: bool,
    pub redacted: bool,
    pub patterns: Vec<String>,
    pub bounds_physical_px: WinRectBounds,
    pub bounds_window_px: WinRectBounds,
    pub bounds_dip: WinRectBounds,
    pub style: Option<WinElementStyle>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiObserveReport {
    pub schema_version: u32,
    pub session_id: String,
    pub target_kind: String,
    pub pid: u32,
    pub process_start_time_100ns: u64,
    pub hwnd: i64,
    pub observation_revision: u64,
    pub window_title: String,
    pub dpi: u32,
    pub scale_factor: f64,
    pub style_mode: String,
    pub truncated: bool,
    pub elements: Vec<WinObservedElement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WinCandidateTarget {
    pub target_kind: String,
    pub pid: u32,
    pub process_start_time_100ns: u64,
    pub hwnd: i64,
    pub window_title: String,
    pub dpi: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionListReport {
    pub schema_version: u32,
    pub targets: Vec<WinCandidateTarget>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionAttachReport {
    pub schema_version: u32,
    pub session_id: String,
    pub target_kind: String,
    pub pid: u32,
    pub process_start_time_100ns: u64,
    pub hwnd: i64,
    pub dpi: u32,
    pub scale_factor: f64,
    pub observation_revision: u64,
    pub input_lease_acquired: bool,
    pub style_helper_connected: bool,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WinLocator {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ancestor_automation_id: Option<String>,
}

impl WinLocator {
    pub fn by_id(id: &str) -> Self {
        Self {
            kind: "automation_id".to_string(),
            automation_id: Some(id.to_string()),
            role: None,
            name: None,
            ancestor_automation_id: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiCaptureReport {
    pub schema_version: u32,
    pub session_id: String,
    pub capture_id: String,
    pub observation_revision: u64,
    pub dpi: u32,
    pub scale_factor: f64,
    pub window_width_px: i32,
    pub window_height_px: i32,
    pub redacted_control_count: i32,
    pub screenshot_path: String,
    pub overlay_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WinInputSource {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub literal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WinActionSpec {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<WinInputSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub option_value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta_y: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiActArgs {
    pub schema_version: u32,
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locator: Option<WinLocator>,
    pub action: WinActionSpec,
    pub mode: String,
    pub timeout_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiActOutcome {
    pub schema_version: u32,
    pub status: String,
    pub method: String,
    pub observation_revision: u64,
    pub elapsed_ms: u64,
    pub detail: Option<String>,
    pub artifacts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiWaitReport {
    pub schema_version: u32,
    pub matched: bool,
    pub observation_revision: u64,
    pub elapsed_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiTrackReport {
    pub schema_version: u32,
    pub from_revision: u64,
    pub to_revision: u64,
    pub added_refs: Vec<String>,
    pub removed_refs: Vec<String>,
    pub changed_refs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContractValidationSummary {
    pub schema_version: u32,
    pub rust_contracts_verified: usize,
    pub csharp_contracts_verified: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsSmokeReport {
    pub schema_version: u32,
    pub target_kind: WinTargetKind,
    pub build_config: WinBuildConfig,
    pub session_id: String,
    pub dpi: u32,
    pub scale_factor: f64,
    pub style_helper_connected: bool,
    pub style_mode: String,
    pub observed_element_count: usize,
    pub redacted_control_count: i32,
    pub screenshot_path: String,
    pub overlay_path: String,
    pub fixture_cleanup_confirmed: bool,
    pub worker_cleanup_confirmed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsWorkflowReport {
    pub schema_version: u32,
    pub target_kind: WinTargetKind,
    pub build_config: WinBuildConfig,
    pub broken_mode: Option<String>,
    pub status: String,
    pub zero_ai_calls: bool,
    pub style_helper_connected: bool,
    pub style_mode: String,
    pub password_fill_method: String,
    pub keydown_label: String,
    pub oracle_authenticated: bool,
    pub oracle_user: Option<String>,
    pub added_on_dashboard: Vec<String>,
    pub fixture_cleanup_confirmed: bool,
    pub worker_cleanup_confirmed: bool,
    pub duration_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FixtureStateOracle {
    schema_version: u32,
    authenticated: bool,
    authenticated_user: Option<String>,
    department: Option<String>,
    remember_me: bool,
    #[allow(dead_code)]
    broken_mode: Option<String>,
}

fn canonical_repo_root() -> Result<PathBuf, String> {
    if let Some(root) = runtime::installed_root() {
        return Ok(root);
    }
    fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")))
        .map_err(|e| format!("failed resolving repo root: {e}"))
}

pub(crate) fn is_tk_fixture(root: &Path) -> bool {
    canonical_repo_root()
        .and_then(|repo| {
            repo.join("fixtures/python-tk")
                .canonicalize()
                .map_err(|e| e.to_string())
        })
        .ok()
        .zip(root.canonicalize().ok())
        .is_some_and(|(fixture, selected)| fixture == selected)
}

pub(crate) fn run_tk_fixture(progress: &crate::run_progress::RunProgress) -> Result<Value, String> {
    progress.phase("Verifying the approved Python Tk quote fixture")?;
    let worker = resolve_worker_exe(WinBuildConfig::Debug)
        .or_else(|_| resolve_worker_exe(WinBuildConfig::Release))?;
    let mut command = Command::new(worker);
    runtime::apply_sanitized_env(&mut command);
    for key in ["QA_FORGE_TK_PYTHON_EXE", "QA_FORGE_TK_PYTHON_SHA256"] {
        let value = std::env::var_os(key)
            .ok_or("Configure an approved Python executable and its SHA-256 for the Tk fixture.")?;
        command.env(key, value);
    }
    let mut child = command
        .arg("--verify-tk-fixture")
        .arg("correct")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let pid = child.id();
    let identity = runtime::process_start_identity(pid);
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let result = progress.check().and_then(|()| {
            if Instant::now() >= deadline {
                return Err("Tk fixture verification deadline expired.".into());
            }
            child.try_wait().map_err(|e| e.to_string())
        });
        match result {
            Ok(Some(_)) => break,
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => {
                let stopped = runtime::terminate_owned_tree(&mut child, pid, identity);
                return Err(if stopped {
                    error
                } else {
                    format!("{error} Tk worker cleanup could not be confirmed.")
                });
            }
        }
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    progress.check()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    serde_json::from_slice(&output.stdout).map_err(|e| format!("Invalid Tk fixture result: {e}"))
}

pub fn resolve_worker_exe(config: WinBuildConfig) -> Result<PathBuf, String> {
    if let Some(root) = runtime::installed_root() {
        let exe = root.join("workers/windows-mcp/QaForge.WindowsMcp.exe");
        return exe.is_file().then_some(exe).ok_or_else(|| {
            "The installed Windows MCP worker is missing. Repair the Studio installation.".into()
        });
    }
    let root = canonical_repo_root()?;
    let p = root
        .join("workers")
        .join("windows-mcp")
        .join("QaForge.WindowsMcp")
        .join("bin")
        .join(config.dir_name())
        .join("net9.0-windows")
        .join("QaForge.WindowsMcp.exe");
    if !p.is_file() {
        return Err(format!(
            "C# Windows worker executable not built at '{}'; run `dotnet build QaForge.Windows.sln -c {}` first",
            p.display(),
            config.dir_name()
        ));
    }
    Ok(p)
}

pub fn resolve_fixture_exe(
    target: WinTargetKind,
    config: WinBuildConfig,
) -> Result<PathBuf, String> {
    let root = canonical_repo_root()?;
    let p = match target {
        WinTargetKind::Winforms => root
            .join("fixtures")
            .join("winforms")
            .join("QaForge.WinFormsFixture")
            .join("bin")
            .join(config.dir_name())
            .join("net9.0-windows")
            .join("QaForge.WinFormsFixture.exe"),
        WinTargetKind::Wpf => root
            .join("fixtures")
            .join("wpf")
            .join("QaForge.WpfFixture")
            .join("bin")
            .join(config.dir_name())
            .join("net9.0-windows")
            .join("QaForge.WpfFixture.exe"),
    };
    if !p.is_file() {
        return Err(format!(
            "Windows fixture executable not built at '{}'; run `dotnet build QaForge.Windows.sln -c {}` first",
            p.display(),
            config.dir_name()
        ));
    }
    Ok(p)
}

/// Validates all shared golden JSON contracts in `contracts/windows-ui-v1/` using both Rust serde and C# System.Text.Json.
pub fn validate_bidirectional_contracts() -> Result<ContractValidationSummary, String> {
    let root = canonical_repo_root()?;
    let dir = root.join("contracts").join("windows-ui-v1");

    let obs_raw = fs::read_to_string(dir.join("observe_sample.json"))
        .map_err(|e| format!("failed reading observe_sample.json: {e}"))?;
    let obs: UiObserveReport =
        serde_json::from_str(&obs_raw).map_err(|e| format!("rust observe_sample failed: {e}"))?;
    if obs.schema_version != 1 || obs.elements.len() != 2 || !obs.elements[1].redacted {
        return Err("rust observe_sample invariant failed".to_string());
    }

    let req_raw = fs::read_to_string(dir.join("act_request.json"))
        .map_err(|e| format!("failed reading act_request.json: {e}"))?;
    let req: UiActArgs =
        serde_json::from_str(&req_raw).map_err(|e| format!("rust act_request failed: {e}"))?;
    if req
        .action
        .input
        .as_ref()
        .and_then(|i| i.secret_ref.as_deref())
        != Some("fixture.password")
    {
        return Err("rust act_request invariant failed".to_string());
    }

    let resp_raw = fs::read_to_string(dir.join("act_response.json"))
        .map_err(|e| format!("failed reading act_response.json: {e}"))?;
    let resp: UiActOutcome =
        serde_json::from_str(&resp_raw).map_err(|e| format!("rust act_response failed: {e}"))?;
    if resp.status != "performed" || resp.observation_revision != 4 {
        return Err("rust act_response invariant failed".to_string());
    }

    let cap_raw = fs::read_to_string(dir.join("capture_sample.json"))
        .map_err(|e| format!("failed reading capture_sample.json: {e}"))?;
    let cap: UiCaptureReport =
        serde_json::from_str(&cap_raw).map_err(|e| format!("rust capture_sample failed: {e}"))?;
    if cap.redacted_control_count != 1 {
        return Err("rust capture_sample invariant failed".to_string());
    }

    let style_raw = fs::read_to_string(dir.join("style_helper_sample.json"))
        .map_err(|e| format!("failed reading style_helper_sample.json: {e}"))?;
    let style: StyleHelperSnapshot = serde_json::from_str(&style_raw)
        .map_err(|e| format!("rust style_helper_sample failed: {e}"))?;
    if style.toolkit != "wpf" || style.controls.len() != 1 {
        return Err("rust style_helper_sample invariant failed".to_string());
    }

    let worker_exe = resolve_worker_exe(WinBuildConfig::Debug)
        .or_else(|_| resolve_worker_exe(WinBuildConfig::Release))?;
    let mut cmd = Command::new(&worker_exe);
    runtime::apply_sanitized_env(&mut cmd);
    let out = cmd
        .arg("--validate-contracts")
        .arg(&dir)
        .output()
        .map_err(|e| format!("failed spawning C# contract validator: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "C# contract validation failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let cs_json: Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("invalid JSON from C# contract validator: {e}"))?;
    let cs_count = cs_json["contracts_verified"]
        .as_u64()
        .ok_or_else(|| "missing contracts_verified".to_string())? as usize;

    Ok(ContractValidationSummary {
        schema_version: WINDOWS_SCHEMA_VERSION,
        rust_contracts_verified: 5,
        csharp_contracts_verified: cs_count,
    })
}

pub struct OwnedWinFixture {
    child: Option<Child>,
    pub pid: u32,
    pub start_time: Option<u64>,
    pub state_file: PathBuf,
    pub style_pipe: String,
    pub style_token: String,
}

impl OwnedWinFixture {
    pub fn launch(
        target: WinTargetKind,
        config: WinBuildConfig,
        broken_mode: Option<&str>,
    ) -> Result<Self, String> {
        let exe = resolve_fixture_exe(target, config)?;
        let seq = WIN_RUN_SEQ.fetch_add(1, Ordering::Relaxed);
        let host_pid = std::process::id();
        let ts = runtime::epoch_ms_now();
        let dir = runtime::resolve_qa_data_subdir("windows")?;
        fs::create_dir_all(&dir).map_err(|e| format!("failed creating .qa-data/windows: {e}"))?;

        let state_file = dir.join(format!(
            "oracle-{}-{ts}-{host_pid}-{seq}.json",
            target.as_str()
        ));
        let style_pipe = format!("qa-forge-style-{host_pid}-{ts}-{seq}");
        let style_token = format!("tok-{ts}-{host_pid}-{seq}");

        let mut cmd = Command::new(&exe);
        runtime::apply_sanitized_env(&mut cmd);
        cmd.arg("--state-file").arg(&state_file);
        if let Some(bm) = broken_mode {
            cmd.arg("--broken-mode").arg(bm);
        }
        // Always pass pipe+token env so Debug connects and Release proves helper code is compiled out!
        cmd.env("QA_STYLE_HELPER_PIPE", &style_pipe)
            .env("QA_STYLE_HELPER_TOKEN", &style_token)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        let child = cmd
            .spawn()
            .map_err(|e| format!("failed launching Windows fixture '{}': {e}", exe.display()))?;
        let pid = child.id();
        let start_time = runtime::process_start_identity(pid);

        Ok(Self {
            child: Some(child),
            pid,
            start_time,
            state_file,
            style_pipe,
            style_token,
        })
    }

    fn read_oracle(&self) -> Result<FixtureStateOracle, String> {
        let raw = fs::read_to_string(&self.state_file)
            .map_err(|e| format!("missing or unreadable fixture state oracle: {e}"))?;
        let parsed: FixtureStateOracle =
            serde_json::from_str(&raw).map_err(|e| format!("invalid oracle JSON: {e}"))?;
        if parsed.schema_version != 1 {
            return Err("unsupported oracle schema_version".to_string());
        }
        Ok(parsed)
    }

    pub fn close(mut self) -> bool {
        self.cleanup_internal()
    }

    fn cleanup_internal(&mut self) -> bool {
        let mut confirmed = true;
        if let Some(mut c) = self.child.take() {
            if runtime::is_owned_process_alive(self.pid, self.start_time) {
                confirmed = runtime::terminate_pid_tree_with_identity(self.pid, self.start_time);
            }
            let _ = c.kill();
            let _ = c.wait();
            if runtime::is_owned_process_alive(self.pid, self.start_time) {
                confirmed = false;
            }
        }
        let _ = fs::remove_file(&self.state_file);
        confirmed
    }
}

impl Drop for OwnedWinFixture {
    fn drop(&mut self) {
        let _ = self.cleanup_internal();
    }
}

pub struct WindowsMcpClient {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    reader: crate::mcp::BoundedLineChannel,
    worker_pid: u32,
    worker_start: Option<u64>,
    next_id: u64,
}

impl WindowsMcpClient {
    pub fn spawn_initialized(config: WinBuildConfig) -> Result<Self, String> {
        let exe = resolve_worker_exe(config)?;
        let root = canonical_repo_root()?;

        let mut cmd = Command::new(&exe);
        runtime::apply_sanitized_env(&mut cmd);
        let mut child = cmd
            .arg("--repo-root")
            .arg(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed spawning QaForge.WindowsMcp: {e}"))?;

        let worker_pid = child.id();
        let worker_start = runtime::process_start_identity(worker_pid);
        let stdin = child.stdin.take().ok_or("missing worker stdin")?;
        let stdout = child.stdout.take().ok_or("missing worker stdout")?;

        let mut client = Self {
            child: Some(child),
            stdin: Some(stdin),
            reader: crate::mcp::BoundedLineChannel::spawn(
                stdout,
                crate::mcp::MAX_MCP_RESPONSE_BYTES,
            ),
            worker_pid,
            worker_start,
            next_id: 1,
        };

        let init = client.rpc_request(
            "initialize",
            json!({ "protocolVersion": crate::mcp::MCP_PROTOCOL_VERSION }),
        )?;
        if init["protocolVersion"].as_str() != Some(crate::mcp::MCP_PROTOCOL_VERSION) {
            return Err("C# Windows MCP worker returned unexpected protocolVersion".to_string());
        }
        client.rpc_notify("notifications/initialized", json!({}))?;

        let list = client.rpc_request("tools/list", json!({}))?;
        let count = list["tools"].as_array().map(Vec::len).unwrap_or(0);
        if count != 9 {
            return Err(format!("expected 9 Windows MCP tools, got {count}"));
        }

        Ok(client)
    }

    fn rpc_notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let st = self.stdin.as_mut().ok_or("worker stdin closed")?;
        let msg = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });
        let line = format!("{msg}\n");
        st.write_all(line.as_bytes())
            .map_err(|e| format!("failed writing MCP notification: {e}"))?;
        st.flush()
            .map_err(|e| format!("failed flushing stdin: {e}"))
    }

    fn rpc_request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let st = self.stdin.as_mut().ok_or("worker stdin closed")?;
        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        let line = format!("{msg}\n");
        st.write_all(line.as_bytes())
            .map_err(|e| format!("failed writing MCP request: {e}"))?;
        st.flush()
            .map_err(|e| format!("failed flushing MCP request: {e}"))?;

        let resp_line = self
            .reader
            .read_line_timeout(crate::mcp::DEFAULT_MCP_RESPONSE_TIMEOUT)?
            .ok_or_else(|| "unexpected EOF from QaForge.WindowsMcp".to_string())?;
        let parsed: Value = serde_json::from_str(&resp_line)
            .map_err(|e| format!("malformed JSON-RPC from QaForge.WindowsMcp: {e}"))?;
        if let Some(err) = parsed.get("error") {
            return Err(format!("MCP error from worker: {err}"));
        }
        Ok(parsed["result"].clone())
    }

    pub fn call_tool_json(&mut self, name: &str, arguments: Value) -> Result<Value, String> {
        let res = self.rpc_request(
            "tools/call",
            json!({
                "name": name,
                "arguments": arguments
            }),
        )?;
        if res["isError"].as_bool() == Some(true) {
            let txt = res
                .pointer("/content/0/text")
                .and_then(Value::as_str)
                .unwrap_or("unknown tool error");
            return Err(format!("Windows MCP tool '{name}' error: {txt}"));
        }
        Ok(res["structuredContent"].clone())
    }

    pub fn close(mut self) -> bool {
        self.cleanup_internal()
    }

    fn cleanup_internal(&mut self) -> bool {
        drop(self.stdin.take());
        let Some(mut c) = self.child.take() else {
            return true;
        };
        let deadline = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = c.try_wait() {
                return !runtime::is_owned_process_alive(self.worker_pid, self.worker_start);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let killed = runtime::terminate_pid_tree_with_identity(self.worker_pid, self.worker_start);
        let _ = c.kill();
        let _ = c.wait();
        killed && !runtime::is_owned_process_alive(self.worker_pid, self.worker_start)
    }
}

impl Drop for WindowsMcpClient {
    fn drop(&mut self) {
        let _ = self.cleanup_internal();
    }
}

pub fn run_windows_smoke(
    target: WinTargetKind,
    config: WinBuildConfig,
    timeout_ms: u64,
) -> Result<WindowsSmokeReport, String> {
    let fixture = OwnedWinFixture::launch(target, config, None)?;
    let mut client = WindowsMcpClient::spawn_initialized(config)?;

    let attach_val = client.call_tool_json(
        "session_attach",
        json!({
            "pid": fixture.pid,
            "expected_start_time_100ns": fixture.start_time,
            "style_pipe": fixture.style_pipe,
            "style_token": fixture.style_token,
            "timeout_ms": timeout_ms.min(10_000)
        }),
    )?;
    let attach: SessionAttachReport =
        serde_json::from_value(attach_val).map_err(|e| format!("invalid attach report: {e}"))?;

    let list_val = client.call_tool_json("session_list", json!({}))?;
    let list: SessionListReport =
        serde_json::from_value(list_val).map_err(|e| format!("invalid session_list: {e}"))?;
    if !list.targets.iter().any(|t| t.pid == fixture.pid) {
        return Err("launched fixture missing from session_list".to_string());
    }

    let obs_val = client.call_tool_json(
        "ui_observe",
        json!({ "session_id": attach.session_id, "timeout_ms": 5000 }),
    )?;
    let obs: UiObserveReport =
        serde_json::from_value(obs_val).map_err(|e| format!("invalid observe report: {e}"))?;

    let cap_id = format!("win-smoke-{}-{}", target.as_str(), fixture.pid);
    let cap_val = client.call_tool_json(
        "ui_capture",
        json!({
            "session_id": attach.session_id,
            "capture_id": cap_id,
            "timeout_ms": 8000
        }),
    )?;
    let cap: UiCaptureReport =
        serde_json::from_value(cap_val).map_err(|e| format!("invalid capture report: {e}"))?;

    let _ = client.call_tool_json("session_close", json!({ "session_id": attach.session_id }))?;
    let worker_cleanup = client.close();
    let fixture_cleanup = fixture.close();

    Ok(WindowsSmokeReport {
        schema_version: WINDOWS_SCHEMA_VERSION,
        target_kind: target,
        build_config: config,
        session_id: attach.session_id,
        dpi: obs.dpi,
        scale_factor: obs.scale_factor,
        style_helper_connected: attach.style_helper_connected,
        style_mode: obs.style_mode,
        observed_element_count: obs.elements.len(),
        redacted_control_count: cap.redacted_control_count,
        screenshot_path: cap.screenshot_path,
        overlay_path: cap.overlay_path,
        fixture_cleanup_confirmed: fixture_cleanup,
        worker_cleanup_confirmed: worker_cleanup,
    })
}

pub fn run_windows_login_search(
    target: WinTargetKind,
    config: WinBuildConfig,
    broken_mode: Option<&str>,
    timeout_ms: u64,
) -> Result<WindowsWorkflowReport, String> {
    let start = Instant::now();
    let fixture = OwnedWinFixture::launch(target, config, broken_mode)?;
    let mut client = WindowsMcpClient::spawn_initialized(config)?;

    let attach_val = client.call_tool_json(
        "session_attach",
        json!({
            "pid": fixture.pid,
            "expected_start_time_100ns": fixture.start_time,
            "style_pipe": fixture.style_pipe,
            "style_token": fixture.style_token,
            "timeout_ms": timeout_ms.min(10_000)
        }),
    )?;
    let attach: SessionAttachReport =
        serde_json::from_value(attach_val).map_err(|e| format!("attach parse error: {e}"))?;
    let sid = attach.session_id.clone();

    let obs0: UiObserveReport =
        serde_json::from_value(client.call_tool_json("ui_observe", json!({ "session_id": sid }))?)
            .map_err(|e| format!("observe parse error: {e}"))?;
    let rev0 = obs0.observation_revision;

    let act = |client: &mut WindowsMcpClient,
               locator: WinLocator,
               action: WinActionSpec,
               mode: &str|
     -> Result<UiActOutcome, String> {
        let req = UiActArgs {
            schema_version: WINDOWS_SCHEMA_VERSION,
            session_id: sid.clone(),
            expected_revision: None,
            locator: Some(locator),
            action,
            mode: mode.to_string(),
            timeout_ms: 5000,
        };
        let v = client.call_tool_json("ui_act", serde_json::to_value(&req).unwrap())?;
        serde_json::from_value(v).map_err(|e| format!("act parse error: {e}"))
    };

    // 1. Fill Username + SecretRef Password + Select Dept + Check Remember + Click SignIn
    let r_user = act(
        &mut client,
        WinLocator::by_id("UsernameInput"),
        WinActionSpec {
            kind: "fill".to_string(),
            input: Some(WinInputSource {
                literal: Some("fixture-user".to_string()),
                secret_ref: None,
            }),
            key: None,
            option_value: None,
            checked: None,
            delta_y: None,
        },
        "semantic",
    )?;
    if r_user.status != "performed" {
        return Err(format!("username fill failed: {r_user:?}"));
    }

    let r_pass = act(
        &mut client,
        WinLocator::by_id("PasswordInput"),
        WinActionSpec {
            kind: "fill".to_string(),
            input: Some(WinInputSource {
                literal: None,
                secret_ref: Some("fixture.password".to_string()),
            }),
            key: None,
            option_value: None,
            checked: None,
            delta_y: None,
        },
        if target == WinTargetKind::Wpf {
            "keyboard"
        } else {
            "semantic"
        },
    )?;
    if r_pass.status != "performed" {
        return Err(format!("password fill failed: {r_pass:?}"));
    }
    let password_fill_method = r_pass.method.clone();
    if target == WinTargetKind::Wpf {
        let input_ready: UiWaitReport = serde_json::from_value(client.call_tool_json(
            "ui_wait",
            json!({
                "session_id": sid, "predicate": "name_contains",
                "locator": WinLocator::by_id("EntryReadyIndicator"),
                "substring": "Input ready", "timeout_ms": 1500,
            }),
        )?)
        .map_err(|e| format!("WPF input readiness result: {e}"))?;
        if !input_ready.matched {
            return Err("The WPF fixture did not confirm input readiness before sign-in.".into());
        }
    }

    let r_dept = act(
        &mut client,
        WinLocator::by_id("DepartmentSelect"),
        WinActionSpec {
            kind: "select".to_string(),
            input: None,
            key: None,
            option_value: Some("ops".to_string()),
            checked: None,
            delta_y: None,
        },
        "semantic",
    )?;
    if r_dept.status != "performed" {
        return Err(format!("department select failed: {r_dept:?}"));
    }

    let r_chk = act(
        &mut client,
        WinLocator::by_id("RememberMeCheck"),
        WinActionSpec {
            kind: "set_checked".to_string(),
            input: None,
            key: None,
            option_value: None,
            checked: Some(true),
            delta_y: None,
        },
        "semantic",
    )?;
    if r_chk.status != "performed" {
        return Err(format!("remember_me toggle failed: {r_chk:?}"));
    }

    let r_sign = act(
        &mut client,
        WinLocator::by_id("SignInButton"),
        WinActionSpec {
            kind: "click".to_string(),
            input: None,
            key: None,
            option_value: None,
            checked: None,
            delta_y: None,
        },
        "semantic",
    )?;
    if r_sign.status != "performed" {
        return Err(format!("sign-in invoke failed: {r_sign:?}"));
    }

    let dashboard_marker = if target == WinTargetKind::Wpf {
        "SignedInBanner"
    } else {
        "DashboardView"
    };
    let w_dash: UiWaitReport = serde_json::from_value(client.call_tool_json(
        "ui_wait",
        json!({
            "session_id": sid,
            "predicate": "visible",
            "locator": WinLocator::by_id(dashboard_marker),
            "timeout_ms": 5000
        }),
    )?)
    .map_err(|e| format!("wait parse error: {e}"))?;

    let oracle = fixture.read_oracle()?;
    let track: UiTrackReport = serde_json::from_value(client.call_tool_json(
        "ui_track",
        json!({ "session_id": sid, "from_revision": rev0 }),
    )?)
    .map_err(|e| format!("track parse error: {e}"))?;

    let mut status = "passed".to_string();
    let mut err_detail: Option<String> = None;
    let mut keydown_label = String::new();

    if !w_dash.matched {
        status = "failed".to_string();
        err_detail = w_dash.error;
    } else if !oracle.authenticated
        || oracle.authenticated_user.as_deref() != Some("fixture-user")
        || oracle.department.as_deref() != Some("ops")
        || !oracle.remember_me
    {
        status = "failed".to_string();
        err_detail = Some(format!(
            "state-file identity oracle mismatch: auth={} user={:?} dept={:?} remember={}",
            oracle.authenticated, oracle.authenticated_user, oracle.department, oracle.remember_me
        ));
    } else {
        let search = (|| -> Result<(), String> {
            let search_ready: UiWaitReport = serde_json::from_value(client.call_tool_json(
                "ui_wait",
                json!({
                    "session_id": sid,
                    "predicate": "visible",
                    "locator": WinLocator::by_id("SearchInput"),
                    "timeout_ms": 2500,
                }),
            )?)
            .map_err(|error| format!("wait for the search control: {error}"))?;
            if !search_ready.matched {
                return Err("The search control did not become visible after sign-in.".into());
            }
            // 2. Physical keyboard type "Alpha" + Enter -> verify CustomerAlphaRow + Keydowns: 6
            let typed = act(
                &mut client,
                WinLocator::by_id("SearchInput"),
                WinActionSpec {
                    kind: "type_text".to_string(),
                    input: Some(WinInputSource {
                        literal: Some("Alpha".to_string()),
                        secret_ref: None,
                    }),
                    key: None,
                    option_value: None,
                    checked: None,
                    delta_y: None,
                },
                "keyboard",
            )?;
            if typed.status != "performed" {
                return Err(format!("physical search typing failed: {typed:?}"));
            }

            let typed_keys: UiWaitReport = serde_json::from_value(client.call_tool_json(
                "ui_wait",
                json!({
                    "session_id": sid,
                    "predicate": "name_contains",
                    "locator": WinLocator::by_id("KeydownCountLabel"),
                    "substring": "Keydowns: 5",
                    "timeout_ms": 2000
                }),
            )?)
            .map_err(|error| format!("wait for typed search keys: {error}"))?;
            if !typed_keys.matched {
                return Err("The fixture did not observe all five search characters.".into());
            }

            let submit = act(
                &mut client,
                WinLocator::by_id("SearchInput"),
                WinActionSpec {
                    kind: "press_key".to_string(),
                    input: None,
                    key: Some("Enter".to_string()),
                    option_value: None,
                    checked: None,
                    delta_y: None,
                },
                "keyboard",
            )?;

            if submit.status != "performed" {
                return Err(format!("physical search Enter failed: {submit:?}"));
            }

            let w_row: UiWaitReport = serde_json::from_value(client.call_tool_json(
                "ui_wait",
                json!({
                    "session_id": sid,
                    "predicate": "visible",
                    "locator": WinLocator::by_id("CustomerAlphaRow"),
                    "timeout_ms": 3000
                }),
            )?)
            .map_err(|e| format!("wait row parse error: {e}"))?;

            if !w_row.matched {
                return Err("expected CustomerAlphaRow did not appear after search".into());
            }
            Ok(())
        })();

        let obs_final: UiObserveReport = serde_json::from_value(
            client.call_tool_json("ui_observe", json!({ "session_id": sid }))?,
        )
        .map_err(|e| format!("final observe error: {e}"))?;
        keydown_label = obs_final
            .elements
            .iter()
            .find(|e| e.automation_id.as_deref() == Some("KeydownCountLabel"))
            .and_then(|e| e.name.clone())
            .unwrap_or_default();

        if let Err(error) = search {
            status = "failed".to_string();
            err_detail = Some(error);
        } else if keydown_label != "Keydowns: 6" {
            status = "failed".to_string();
            err_detail = Some(format!("expected 'Keydowns: 6', got '{keydown_label}'"));
        }
    }

    let _ = client.call_tool_json("session_close", json!({ "session_id": sid }));
    let worker_cleanup = client.close();
    let fixture_cleanup = fixture.close();
    if (!worker_cleanup || !fixture_cleanup) && status == "passed" {
        status = "incomplete".to_string();
    }

    Ok(WindowsWorkflowReport {
        schema_version: WINDOWS_SCHEMA_VERSION,
        target_kind: target,
        build_config: config,
        broken_mode: broken_mode.map(str::to_string),
        status,
        zero_ai_calls: true,
        style_helper_connected: attach.style_helper_connected,
        style_mode: obs0.style_mode,
        password_fill_method,
        keydown_label,
        oracle_authenticated: oracle.authenticated,
        oracle_user: oracle.authenticated_user,
        added_on_dashboard: track.added_refs,
        fixture_cleanup_confirmed: fixture_cleanup,
        worker_cleanup_confirmed: worker_cleanup,
        duration_ms: start.elapsed().as_millis() as u64,
        error: err_detail,
    })
}
