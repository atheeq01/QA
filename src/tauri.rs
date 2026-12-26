use crate::browser;
use crate::browser::cdp::CdpClient;
use crate::observability::{self, IncidentKind, IncidentRecord};
use crate::runtime::{self, LifecycleStatus, RunState};
use crate::windows::{WinBuildConfig, WindowsMcpClient};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub const TAURI_SCHEMA_VERSION: u32 = 1;
pub const APPROVED_TAURI_PROFILE_ID: &str = "composite-tauri-dev";
const EXPECTED_TAURI_TITLE: &str = "QA Forge Tauri Fixture";
const EXPECTED_TAURI_URL_PREFIX: &str = "http://127.0.0.1:4174/";
const TAURI_DEV_PORT: u16 = 4174;
const POLL_INTERVAL_MS: u64 = 100;

static TAURI_RUN_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeComponentSpec {
    pub id: String,
    pub language: String,
    pub role: String,
    pub owner: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositeProfile {
    pub profile_id: String,
    pub components: Vec<CompositeComponentSpec>,
}

pub fn approved_composite_profile() -> CompositeProfile {
    CompositeProfile {
        profile_id: APPROVED_TAURI_PROFILE_ID.to_string(),
        components: vec![
            CompositeComponentSpec {
                id: "tauri-host".to_string(),
                language: "rust".to_string(),
                role: "desktop_host".to_string(),
                owner: None,
            },
            CompositeComponentSpec {
                id: "react-ui".to_string(),
                language: "typescript".to_string(),
                role: "webview_ui".to_string(),
                owner: Some("tauri-host".to_string()),
            },
            CompositeComponentSpec {
                id: "target-agent".to_string(),
                language: "rust".to_string(),
                role: "mcp_client_agent".to_string(),
                owner: Some("tauri-host".to_string()),
            },
            CompositeComponentSpec {
                id: "target-csharp-mcp".to_string(),
                language: "csharp".to_string(),
                role: "mcp_server".to_string(),
                owner: Some("target-agent".to_string()),
            },
        ],
    }
}

pub fn validate_composite_profile(profile: &CompositeProfile) -> Result<(), String> {
    if profile.profile_id != APPROVED_TAURI_PROFILE_ID {
        return Err(format!(
            "unsupported composite profile '{}'",
            profile.profile_id
        ));
    }
    let mut by_id: HashMap<&str, Option<&str>> = HashMap::new();
    for c in &profile.components {
        if c.id.trim().is_empty() {
            return Err("empty component id".to_string());
        }
        if !matches!(
            c.role.as_str(),
            "desktop_host" | "webview_ui" | "mcp_client_agent" | "mcp_server"
        ) {
            return Err(format!("unknown component role '{}'", c.role));
        }
        if by_id.insert(c.id.as_str(), c.owner.as_deref()).is_some() {
            return Err(format!("duplicate component id '{}'", c.id));
        }
    }
    for c in &profile.components {
        if let Some(owner) = c.owner.as_deref()
            && !by_id.contains_key(owner)
        {
            return Err(format!(
                "component '{}' references unknown owner '{owner}'",
                c.id
            ));
        }
        // Detect ownership cycles.
        let mut seen = HashSet::new();
        let mut cur = Some(c.id.as_str());
        while let Some(id) = cur {
            if !seen.insert(id) {
                return Err(format!("dependency ownership cycle involving '{id}'"));
            }
            cur = by_id.get(id).copied().flatten();
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TauriWorkflowReport {
    pub schema_version: u32,
    pub profile_id: String,
    pub run_id: String,
    pub build_config: WinBuildConfig,
    pub tauri_pid: u32,
    pub cdp_port: u16,
    pub login_status: String,
    pub search_text: String,
    pub form_result: String,
    pub oracle_authenticated: bool,
    pub oracle_order_count: usize,
    pub oracle_saved_total_minor: i64,
    pub native_dialog_observed: bool,
    pub native_dialog_dismissed: bool,
    pub fixture_cleanup_confirmed: bool,
    pub worker_cleanup_confirmed: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct OracleOrder {
    order_id: String,
    operation_id: Option<String>,
    amount_minor: i64,
    department: String,
    saved_total_minor: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct OracleState {
    authenticated: bool,
    authenticated_user: Option<String>,
    orders: Vec<OracleOrder>,
}

pub struct OwnedTauriFixture {
    child: Child,
    pub pid: u32,
    pub start_time: Option<u64>,
    vite_child: Option<Child>,
    vite_pid: Option<u32>,
    vite_start_time: Option<u64>,
    pub cdp_port: Option<u16>,
    pub run_id: String,
    pub state_path: PathBuf,
    pub stderr_log: PathBuf,
    run_dir: PathBuf,
    closed: bool,
    last_cleanup_ok: bool,
}

fn next_vite_nonce() -> String {
    let seq = TAURI_RUN_SEQ.fetch_add(1, Ordering::Relaxed);
    format!(
        "tauri-nonce-{}-{}-{}",
        runtime::epoch_ms_now(),
        std::process::id(),
        seq
    )
}

fn spawn_tauri_vite_dev(
    repo_root: &Path,
    deadline: Instant,
) -> Result<(Child, u32, Option<u64>), String> {
    let script = repo_root
        .join("fixtures")
        .join("tauri")
        .join("scripts")
        .join("run-vite.mjs");
    if !script.is_file() {
        return Err(format!("missing tauri vite runner '{}'", script.display()));
    }
    let vite_nonce = next_vite_nonce();
    let mut cmd = Command::new("node");
    runtime::apply_sanitized_env(&mut cmd);
    cmd.env("QA_FORGE_RUN_NONCE", &vite_nonce)
        .arg(&script)
        .arg("dev")
        .current_dir(repo_root.join("fixtures").join("tauri"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    runtime::configure_detached_stdio_and_flags(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed spawning tauri vite dev server: {e}"))?;
    let pid = child.id();
    let Some(start_time) = runtime::process_start_identity(pid) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("failed querying Vite dev server process creation identity".to_string());
    };

    let addr: std::net::SocketAddr = format!("127.0.0.1:{TAURI_DEV_PORT}").parse().unwrap();
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!(
                "tauri vite dev server exited prematurely with {status}"
            ));
        }
        let now = Instant::now();
        if now >= deadline {
            let _ = runtime::terminate_owned_tree(&mut child, pid, Some(start_time));
            return Err(format!(
                "timed out waiting for owned tauri vite dev server on 127.0.0.1:{TAURI_DEV_PORT}"
            ));
        }
        let io_budget = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(250));
        if runtime::check_health_identity(addr, TAURI_DEV_PORT, &vite_nonce, io_budget)
            && let Ok(None) = child.try_wait()
        {
            return Ok((child, pid, Some(start_time)));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

impl OwnedTauriFixture {
    pub fn resolve_exe(config: WinBuildConfig) -> Result<PathBuf, String> {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let canonical_root = fs::canonicalize(manifest_dir)
            .map_err(|e| format!("failed canonicalizing repo root: {e}"))?;
        let exe = canonical_root
            .join("fixtures")
            .join("tauri")
            .join("src-tauri")
            .join("target")
            .join(config.dir_name().to_ascii_lowercase())
            .join("qa-forge-tauri-fixture.exe");
        if !exe.is_file() {
            return Err(format!(
                "built Tauri fixture not found at '{}'; build fixtures/tauri/src-tauri first",
                exe.display()
            ));
        }
        Ok(exe)
    }

    pub fn launch(config: WinBuildConfig) -> Result<Self, String> {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let canonical_root = fs::canonicalize(manifest_dir)
            .map_err(|e| format!("failed canonicalizing repo root: {e}"))?;
        let exe = Self::resolve_exe(config)?;
        let seq = TAURI_RUN_SEQ.fetch_add(1, Ordering::Relaxed);
        let run_id = format!(
            "tauri-{}-{}-{}",
            runtime::epoch_ms_now(),
            std::process::id(),
            seq
        );
        let tauri_root = runtime::resolve_qa_data_subdir("tauri")?;
        let run_dir = tauri_root.join(&run_id);
        fs::create_dir_all(&run_dir).map_err(|e| format!("failed creating tauri run dir: {e}"))?;
        let state_path = run_dir.join("target_state.json");
        let wv2_profile = run_dir.join("webview2_profile");
        fs::create_dir_all(&wv2_profile)
            .map_err(|e| format!("failed creating webview2 profile dir: {e}"))?;

        let (vite_child, vite_pid, vite_start_time) = if config == WinBuildConfig::Debug {
            let (vc, vpid, vst) =
                spawn_tauri_vite_dev(&canonical_root, Instant::now() + Duration::from_secs(10))?;
            (Some(vc), Some(vpid), vst)
        } else {
            (None, None, None)
        };

        let cdp_port = if config == WinBuildConfig::Debug {
            let listener = TcpListener::bind("127.0.0.1:0")
                .map_err(|e| format!("failed allocating ephemeral CDP port: {e}"))?;
            let port = listener
                .local_addr()
                .map_err(|e| format!("failed reading ephemeral CDP port: {e}"))?
                .port();
            drop(listener);
            Some(port)
        } else {
            None
        };

        let mut cmd = Command::new(&exe);
        runtime::apply_sanitized_env(&mut cmd);
        let stdout_log = run_dir.join("stdout.log");
        let stderr_log = run_dir.join("stderr.log");
        let stdout_file = fs::File::create(&stdout_log)
            .map_err(|e| format!("failed creating tauri stdout.log: {e}"))?;
        let stderr_file = fs::File::create(&stderr_log)
            .map_err(|e| format!("failed creating tauri stderr.log: {e}"))?;

        cmd.env("QA_FORGE_RUN_ID", &run_id)
            .env("QA_TARGET_STATE_PATH", &state_path)
            .env("WEBVIEW2_USER_DATA_FOLDER", &wv2_profile)
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout_file))
            .stderr(Stdio::from(stderr_file));
        if let Some(port) = cdp_port {
            cmd.env("QA_TAURI_CDP_PORT", port.to_string());
        }
        runtime::configure_detached_stdio_and_flags(&mut cmd);

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed spawning Tauri fixture '{}': {e}", exe.display()))?;
        let pid = child.id();
        let Some(start_time) = runtime::process_start_identity(pid) else {
            let _ = child.kill();
            let _ = child.wait();
            if let (Some(mut vc), Some(vpid)) = (vite_child, vite_pid) {
                let _ = runtime::terminate_owned_tree(&mut vc, vpid, vite_start_time);
            }
            return Err("failed querying Tauri process creation identity".to_string());
        };

        Ok(Self {
            child,
            pid,
            start_time: Some(start_time),
            vite_child,
            vite_pid,
            vite_start_time,
            cdp_port,
            run_id,
            state_path,
            stderr_log,
            run_dir,
            closed: false,
            last_cleanup_ok: false,
        })
    }

    pub fn close(mut self) -> bool {
        self.cleanup_internal(true)
    }

    pub fn close_preserving_evidence(mut self) -> bool {
        self.cleanup_internal(false)
    }

    fn cleanup_internal(&mut self, remove_run_dir: bool) -> bool {
        if self.closed {
            return self.last_cleanup_ok;
        }
        self.closed = true;
        let ok_tauri = runtime::terminate_owned_tree(&mut self.child, self.pid, self.start_time);
        let ok_vite = match (self.vite_child.as_mut(), self.vite_pid) {
            (Some(vc), Some(vpid)) => runtime::terminate_owned_tree(vc, vpid, self.vite_start_time),
            _ => true,
        };
        let confirmed = ok_tauri && ok_vite;
        self.last_cleanup_ok = confirmed;
        // Preserve run evidence on disk whenever cleanup cannot be confirmed or caller requested preservation.
        if confirmed {
            if remove_run_dir {
                let _ = fs::remove_dir_all(&self.run_dir);
            } else {
                let _ = fs::remove_dir_all(self.run_dir.join("webview2_profile"));
            }
        }
        confirmed
    }
}

impl Drop for OwnedTauriFixture {
    fn drop(&mut self) {
        let _ = self.cleanup_internal(true);
    }
}

fn validate_test_id(test_id: &str) -> Result<(), String> {
    if test_id.is_empty() || test_id.len() > 64 {
        return Err("invalid data-testid length".to_string());
    }
    if !test_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(format!("invalid characters in data-testid '{test_id}'"));
    }
    Ok(())
}

fn validate_unique_node_ids(node_ids: &[i64], test_id: &str) -> Result<i64, String> {
    match node_ids {
        [] => Err(format!(
            "locator '[data-testid={test_id}]' matched 0 elements"
        )),
        [only] if *only > 0 => Ok(*only),
        [_] => Err(format!(
            "locator '[data-testid={test_id}]' returned invalid nodeId"
        )),
        many => Err(format!(
            "ambiguous locator '[data-testid={test_id}]' matched {} elements",
            many.len()
        )),
    }
}

fn resolve_unique_node_object_id(
    cdp: &mut CdpClient,
    test_id: &str,
    deadline: Instant,
) -> Result<String, String> {
    validate_test_id(test_id)?;
    let doc = cdp.send_command("DOM.getDocument", json!({ "depth": 0 }), deadline)?;
    let root_id = doc
        .pointer("/root/nodeId")
        .and_then(|v| v.as_i64())
        .filter(|&id| id > 0)
        .ok_or_else(|| "DOM.getDocument missing root nodeId".to_string())?;

    let selector = format!(r#"[data-testid="{test_id}"]"#);
    let query = cdp.send_command(
        "DOM.querySelectorAll",
        json!({ "nodeId": root_id, "selector": selector }),
        deadline,
    )?;
    let ids: Vec<i64> = query
        .get("nodeIds")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_i64()).collect())
        .unwrap_or_default();
    let unique_id = validate_unique_node_ids(&ids, test_id)?;

    let resolved = cdp.send_command("DOM.resolveNode", json!({ "nodeId": unique_id }), deadline)?;
    resolved
        .pointer("/object/objectId")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| format!("stale or unresolvable node for '[data-testid={test_id}]'"))
}

fn interpret_action_check_result(res: &Value, test_id: &str) -> Result<(), String> {
    match res.pointer("/result/value").and_then(|v| v.as_str()) {
        Some("ok") => Ok(()),
        Some(reason) => Err(format!(
            "element '[data-testid={test_id}]' not actionable: {reason}"
        )),
        None => Err(format!(
            "unexpected action check result for '[data-testid={test_id}]'"
        )),
    }
}

fn wait_for_dom_text(
    cdp: &mut CdpClient,
    test_id: &str,
    expected_substr: &str,
    deadline: Instant,
) -> Result<String, String> {
    validate_test_id(test_id)?;
    loop {
        if let Ok(object_id) = resolve_unique_node_object_id(cdp, test_id, deadline)
            && let Ok(res) = cdp.send_command(
                "Runtime.callFunctionOn",
                json!({
                    "objectId": object_id,
                    "functionDeclaration": "function() { return this.isConnected ? (this.textContent || '') : null; }",
                    "returnByValue": true
                }),
                deadline,
            )
            && let Some(text) = res.pointer("/result/value").and_then(|v| v.as_str())
            && text.contains(expected_substr)
        {
            return Ok(text.to_string());
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(format!(
                "timed out waiting for [data-testid='{test_id}'] to contain '{expected_substr}'"
            ));
        }
        thread::sleep(
            deadline
                .saturating_duration_since(now)
                .min(Duration::from_millis(POLL_INTERVAL_MS)),
        );
    }
}

fn set_react_input_value(
    cdp: &mut CdpClient,
    test_id: &str,
    value: &str,
    deadline: Instant,
) -> Result<(), String> {
    let object_id = resolve_unique_node_object_id(cdp, test_id, deadline)?;
    let res = cdp.send_command(
        "Runtime.callFunctionOn",
        json!({
            "objectId": object_id,
            "functionDeclaration": r#"function(val) {
                if (!this.isConnected) return 'disconnected';
                const st = window.getComputedStyle(this);
                const r = this.getBoundingClientRect();
                if (st.display === 'none' || st.visibility === 'hidden' || r.width <= 0 || r.height <= 0) return 'hidden';
                if (this.disabled) return 'disabled';
                const prototype = this instanceof window.HTMLTextAreaElement
                    ? window.HTMLTextAreaElement.prototype : window.HTMLInputElement.prototype;
                const setter = Object.getOwnPropertyDescriptor(prototype, 'value').set;
                setter.call(this, val);
                this.dispatchEvent(new Event('input', { bubbles: true }));
                return 'ok';
            }"#,
            "arguments": [{ "value": value }],
            "returnByValue": true
        }),
        deadline,
    )?;
    interpret_action_check_result(&res, test_id)
}

fn click_testid(cdp: &mut CdpClient, test_id: &str, deadline: Instant) -> Result<(), String> {
    let object_id = resolve_unique_node_object_id(cdp, test_id, deadline)?;
    let res = cdp.send_command(
        "Runtime.callFunctionOn",
        json!({
            "objectId": object_id,
            "functionDeclaration": r#"function() {
                if (!this.isConnected) return 'disconnected';
                const st = window.getComputedStyle(this);
                const r = this.getBoundingClientRect();
                if (st.display === 'none' || st.visibility === 'hidden' || r.width <= 0 || r.height <= 0) return 'hidden';
                if (this.disabled) return 'disabled';
                this.click();
                return 'ok';
            }"#,
            "returnByValue": true
        }),
        deadline,
    )?;
    interpret_action_check_result(&res, test_id)
}

pub fn run_tauri_e2e_workflow(timeout_ms: u64) -> Result<TauriWorkflowReport, String> {
    if timeout_ms == 0 || timeout_ms > 60_000 {
        return Err("timeout_ms must be between 1 and 60000".to_string());
    }
    validate_composite_profile(&approved_composite_profile())?;

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let fixture = OwnedTauriFixture::launch(WinBuildConfig::Debug)?;
    let cdp_port = fixture
        .cdp_port
        .ok_or_else(|| "missing debug CDP port".to_string())?;

    let mut cdp = browser::attach_webview2_cdp(
        cdp_port,
        EXPECTED_TAURI_URL_PREFIX,
        EXPECTED_TAURI_TITLE,
        deadline,
    )?;

    wait_for_dom_text(
        &mut cdp,
        "tauri-app-ready",
        "QA Forge Tauri Fixture",
        deadline,
    )?;

    // 1. Login via WebView2 -> Tauri IPC -> C# target MCP.
    set_react_input_value(&mut cdp, "login-username", "qa_user", deadline)?;
    set_react_input_value(
        &mut cdp,
        "login-password",
        "SYNTHETIC_VALID_PASS_2026",
        deadline,
    )?;
    click_testid(&mut cdp, "login-submit", deadline)?;
    let login_status =
        wait_for_dom_text(&mut cdp, "login-status", "authenticated:qa_user", deadline)?;

    // 2. Search via WebView2 -> Tauri IPC -> C# target MCP.
    set_react_input_value(&mut cdp, "search-query", "Alpha", deadline)?;
    set_react_input_value(&mut cdp, "search-department", "qa", deadline)?;
    click_testid(&mut cdp, "search-submit", deadline)?;
    let search_text = wait_for_dom_text(&mut cdp, "search-results", "Customer Alpha", deadline)?;

    // 3. Submit order form via WebView2 -> Tauri IPC -> C# target MCP.
    set_react_input_value(&mut cdp, "form-customer", "Customer Alpha", deadline)?;
    set_react_input_value(&mut cdp, "form-department", "qa", deadline)?;
    set_react_input_value(&mut cdp, "form-amount", "10000", deadline)?;
    click_testid(&mut cdp, "form-submit", deadline)?;
    let form_result = wait_for_dom_text(
        &mut cdp,
        "form-result",
        "saved:ord-001:total=9000:count=1",
        deadline,
    )?;

    // 4. Independent read-only persisted state oracle check.
    let oracle_raw = fs::read_to_string(&fixture.state_path)
        .map_err(|e| format!("failed reading persisted state oracle: {e}"))?;
    let oracle: OracleState = serde_json::from_str(&oracle_raw)
        .map_err(|e| format!("failed parsing persisted state oracle: {e}"))?;
    if !oracle.authenticated
        || oracle.authenticated_user.as_deref() != Some("qa_user")
        || oracle.orders.len() != 1
        || oracle.orders[0].saved_total_minor != 9000
    {
        return Err("read-only persisted state oracle mismatch".to_string());
    }

    // 5. Attach C# UI worker to owned Tauri HWND/PID, trigger native Win32 dialog, observe & dismiss via UIA.
    let mut win_client = WindowsMcpClient::spawn_initialized(WinBuildConfig::Debug)?;
    let attach_val = win_client.call_tool_json(
        "session_attach",
        json!({
            "pid": fixture.pid,
            "expected_start_time_100ns": fixture.start_time,
            "timeout_ms": 8000
        }),
    )?;
    let session_id = attach_val["session_id"]
        .as_str()
        .ok_or_else(|| "missing session_id from windows-mcp".to_string())?
        .to_string();

    click_testid(&mut cdp, "native-dialog-btn", deadline)?;

    let mut dialog_observed = false;
    let mut obs_rev = 0u64;
    while Instant::now() < deadline {
        let obs = win_client.call_tool_json(
            "ui_observe",
            json!({ "session_id": session_id, "timeout_ms": 4000 }),
        )?;
        obs_rev = obs["observation_revision"].as_u64().unwrap_or(0);
        if let Some(elements) = obs["elements"].as_array()
            && elements.iter().any(|e| {
                e["role"] == "button"
                    && e["name"] == "OK"
                    && e["visible"] == true
                    && e["enabled"] == true
            })
        {
            dialog_observed = true;
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    if !dialog_observed {
        return Err("C# UI worker did not observe native Win32 dialog OK button".to_string());
    }

    let act_res = win_client.call_tool_json(
        "ui_act",
        json!({
            "session_id": session_id,
            "locator": { "kind": "role_and_name", "role": "button", "name": "OK" },
            "action": { "kind": "click" },
            "expected_revision": obs_rev,
            "timeout_ms": 5000
        }),
    )?;
    let dialog_dismissed = if act_res["status"] == "performed" {
        let wait = win_client.call_tool_json(
            "ui_wait",
            json!({
                "session_id": session_id,
                "predicate": "hidden",
                "locator": { "kind": "role_and_name", "role": "button", "name": "OK" },
                "timeout_ms": 3000
            }),
        )?;
        wait["matched"] == true
    } else {
        false
    };

    let _ = win_client.call_tool_json("session_close", json!({ "session_id": session_id }));
    let worker_cleanup = win_client.close();
    drop(cdp);
    let tauri_pid = fixture.pid;
    let run_id = fixture.run_id.clone();
    let fixture_cleanup = fixture.close();

    Ok(TauriWorkflowReport {
        schema_version: TAURI_SCHEMA_VERSION,
        profile_id: APPROVED_TAURI_PROFILE_ID.to_string(),
        run_id,
        build_config: WinBuildConfig::Debug,
        tauri_pid,
        cdp_port,
        login_status,
        search_text,
        form_result,
        oracle_authenticated: oracle.authenticated,
        oracle_order_count: oracle.orders.len(),
        oracle_saved_total_minor: oracle.orders[0].saved_total_minor,
        native_dialog_observed: dialog_observed,
        native_dialog_dismissed: dialog_dismissed,
        fixture_cleanup_confirmed: fixture_cleanup,
        worker_cleanup_confirmed: worker_cleanup,
    })
}

const MAX_ORACLE_STATE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct OrderObservation {
    pub amount_minor: i64,
    pub department: &'static str,
    pub expected_total_minor: i64,
    pub ui: String,
    pub order_id: String,
    pub operation_id: Option<String>,
    pub saved_total_minor: i64,
    pub durable_order_count: usize,
    pub expected_order_count: usize,
    pub artifact_sha256: String,
    pub matches: bool,
    pub comparison: crate::rules::Comparison,
}

#[derive(Debug, Clone, Serialize)]
pub struct OrderObservations {
    pub run_id: String,
    pub build: String,
    pub cleanup_confirmed: bool,
    pub checks: Vec<OrderObservation>,
}

pub fn order_build() -> Result<String, String> {
    let exe = OwnedTauriFixture::resolve_exe(WinBuildConfig::Debug)?;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    crate::qa_checks::build_digest(&[
        exe,
        repo.join("fixtures/tauri/src/App.tsx"),
        repo.join(
            "workers/target-mcp/QaForge.TargetMcp/bin/Debug/net9.0-windows/QaForge.TargetMcp.dll",
        ),
    ])
}

pub(crate) fn run_order_observations(
    rule: &crate::rules::BusinessRule,
) -> Result<OrderObservations, String> {
    use crate::rules::{self, Layer, Value, Verdict};
    use std::collections::BTreeMap;
    let deadline = Instant::now() + Duration::from_secs(35);
    let build = order_build()?;
    let fixture = OwnedTauriFixture::launch(WinBuildConfig::Debug)?;
    let mut cdp = browser::attach_webview2_cdp(
        fixture.cdp_port.ok_or("missing owned Tauri CDP port")?,
        EXPECTED_TAURI_URL_PREFIX,
        EXPECTED_TAURI_TITLE,
        deadline,
    )?;
    wait_for_dom_text(&mut cdp, "tauri-app-ready", EXPECTED_TAURI_TITLE, deadline)?;
    let mut checks = Vec::new();
    for (amount, department, seed, retry, expected_count) in ORDER_FIXTURE_INPUTS {
        if !retry {
            set_react_input_value(&mut cdp, "form-customer", ORDER_CUSTOMER, deadline)?;
            set_react_input_value(&mut cdp, "form-department", department, deadline)?;
            set_react_input_value(&mut cdp, "form-amount", &amount.to_string(), deadline)?;
            click_testid(&mut cdp, "form-new-order", deadline)?;
        }
        if seed {
            click_testid(&mut cdp, "form-seed-wrong-total", deadline)?;
        }
        click_testid(&mut cdp, "form-submit", deadline)?;
        let ui = wait_for_dom_text(&mut cdp, "form-result", "saved:", deadline)?;
        let order_id = ui
            .split(':')
            .nth(1)
            .ok_or("order identity missing in UI response")?;
        let (oracle, durable) = read_oracle_snapshot(&fixture.state_path)?;
        let order = oracle
            .orders
            .iter()
            .find(|order| order.order_id == order_id)
            .ok_or("UI order was not found in the durable record")?;
        let expected_outputs = crate::business_oracle::evaluate_order(rule, department, amount)?;
        let expected = crate::business_oracle::integer_output(&expected_outputs, "total_minor")?;
        let displayed_total = ui
            .split(':')
            .nth(2)
            .and_then(|part| part.strip_prefix("total="))
            .and_then(|total| total.parse::<i64>().ok());
        let mut observed = BTreeMap::from([(
            (Layer::DurableJson, "total_minor".into()),
            Value::Integer(order.saved_total_minor),
        )]);
        if let Some(total) = displayed_total {
            observed.insert((Layer::Ui, "total_minor".into()), Value::Integer(total));
        }
        let comparison = rules::compare(rule, &expected_outputs, &observed);
        let current = OrderObservation {
            amount_minor: amount,
            department,
            expected_total_minor: expected,
            ui: ui.clone(),
            order_id: order_id.into(),
            operation_id: order.operation_id.clone(),
            saved_total_minor: order.saved_total_minor,
            durable_order_count: oracle.orders.len(),
            expected_order_count: expected_count,
            artifact_sha256: crate::invoice::sha256(&durable),
            matches: order.amount_minor == amount
                && order.department == department
                && order.operation_id.is_some()
                && comparison.verdict == Verdict::Verified
                && ui == format!("saved:{order_id}:total={expected}:count={expected_count}")
                && oracle.orders.len() == expected_count
                && (!retry
                    || checks.last().is_some_and(|prior: &OrderObservation| {
                        prior.operation_id == order.operation_id
                    })),
            comparison,
        };
        crate::cli::write_atomic_bytes(
            &fixture
                .run_dir
                .join(format!("order-check-{}.json", checks.len() + 1)),
            &durable,
        )?;
        checks.push(current);
    }
    drop(cdp);
    let run_id = fixture.run_id.clone();
    let cleanup_confirmed = fixture.close_preserving_evidence() && order_build()? == build;
    Ok(OrderObservations {
        run_id,
        build,
        cleanup_confirmed,
        checks,
    })
}

const ORDER_CUSTOMER: &str = "Customer Alpha";
const ORDER_FIXTURE_INPUTS: [(i64, &str, bool, bool, usize); 5] = [
    (9_999, "qa", false, false, 1),
    (10_000, "qa", false, false, 2),
    (10_000, "qa", false, true, 2),
    (10_000, "ops", false, false, 3),
    (10_000, "qa", true, false, 4),
];

pub(crate) fn order_fixture_hash() -> Result<String, String> {
    serde_json::to_vec(&(ORDER_CUSTOMER, ORDER_FIXTURE_INPUTS))
        .map(|bytes| crate::invoice::sha256(&bytes))
        .map_err(|error| error.to_string())
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "requires the built synthetic Tauri fixture and an interactive Windows session"]
fn typed_order_oracle_verifies_live_cdp_and_rejects_wrong_durable_total() {
    use crate::rules::Verdict;
    let evidence = run_order_observations(&crate::business_oracle::order_rule(1, true))
        .expect("live typed order fixture");
    assert!(evidence.cleanup_confirmed);
    assert_eq!(evidence.checks.len(), 5);
    assert!(evidence.checks[..4].iter().all(|check| check.matches));
    let faulty = &evidence.checks[4];
    assert!(!faulty.matches);
    assert_eq!(faulty.comparison.verdict, Verdict::Failed);
    assert!(faulty.comparison.details.iter().any(|check| {
        check.layer == crate::rules::Layer::DurableJson && check.verdict == Verdict::Failed
    }));
}

fn read_oracle_state_bounded(state_path: &Path) -> Result<OracleState, String> {
    read_oracle_snapshot(state_path).map(|(state, _)| state)
}

fn read_oracle_snapshot(state_path: &Path) -> Result<(OracleState, Vec<u8>), String> {
    use std::io::Read;
    let file = fs::File::open(state_path)
        .map_err(|e| format!("failed opening persisted state oracle: {e}"))?;
    let total_len = file
        .metadata()
        .map_err(|e| format!("failed reading oracle metadata: {e}"))?
        .len();
    if total_len > MAX_ORACLE_STATE_BYTES as u64 {
        return Err(format!(
            "oracle state file exceeded {MAX_ORACLE_STATE_BYTES} byte bound"
        ));
    }
    let mut buf = Vec::with_capacity(total_len as usize);
    file.take((MAX_ORACLE_STATE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed reading persisted state oracle: {e}"))?;
    if buf.len() > MAX_ORACLE_STATE_BYTES {
        return Err(format!(
            "oracle state file exceeded {MAX_ORACLE_STATE_BYTES} byte bound"
        ));
    }
    serde_json::from_slice::<OracleState>(&buf)
        .map(|state| (state, buf))
        .map_err(|e| format!("failed parsing persisted state oracle: {e}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TauriFaultScenario {
    WrongTotal,
    Malformed,
    Crash,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TauriFaultReport {
    pub schema_version: u32,
    pub run_id: String,
    pub scenario: TauriFaultScenario,
    pub ui_evidence: String,
    pub evidence_dir: String,
    pub stderr_log_path: String,
    pub oracle_saved_total_minor: Option<i64>,
    pub oracle_order_count: usize,
    pub oracle_mismatch_detected: bool,
    pub incidents: Vec<IncidentRecord>,
    pub verdict_passed: bool,
    pub cleanup_confirmed: bool,
}

pub fn validate_fault_report_verdict(report: &TauriFaultReport) -> Result<(), String> {
    if !report.cleanup_confirmed {
        return Err("tauri fault check cleanup could not be confirmed".to_string());
    }
    let scenario_ok = match report.scenario {
        TauriFaultScenario::WrongTotal => {
            report.oracle_mismatch_detected && report.oracle_order_count == 1
        }
        TauriFaultScenario::Malformed => report.incidents.iter().any(|i| {
            i.kind == IncidentKind::ProtocolError
                && i.is_product_defect
                && i.correlation == "propagated"
        }),
        TauriFaultScenario::Crash => {
            report.incidents.iter().any(|i| {
                i.kind == IncidentKind::ProcessCrash
                    && i.is_product_defect
                    && i.correlation == "propagated"
            }) && !report
                .incidents
                .iter()
                .any(|i| i.kind == IncidentKind::ExpectedShutdown)
        }
    };
    if !scenario_ok {
        return Err(format!(
            "tauri fault check missing required scenario-specific evidence for {:?}",
            report.scenario
        ));
    }
    Ok(())
}

pub fn run_tauri_fault_scenario(
    scenario: TauriFaultScenario,
    timeout_ms: u64,
) -> Result<TauriFaultReport, String> {
    if timeout_ms == 0 || timeout_ms > 60_000 {
        return Err("timeout_ms must be between 1 and 60000".to_string());
    }
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let fixture = OwnedTauriFixture::launch(WinBuildConfig::Debug)?;
    let cdp_port = fixture
        .cdp_port
        .ok_or_else(|| "missing debug CDP port".to_string())?;
    let mut cdp = browser::attach_webview2_cdp(
        cdp_port,
        EXPECTED_TAURI_URL_PREFIX,
        EXPECTED_TAURI_TITLE,
        deadline,
    )?;

    wait_for_dom_text(
        &mut cdp,
        "tauri-app-ready",
        "QA Forge Tauri Fixture",
        deadline,
    )?;

    let mut ui_evidence;
    let mut oracle_saved_total_minor = None;
    let mut oracle_order_count = 0usize;
    let mut oracle_mismatch_detected = false;

    match scenario {
        TauriFaultScenario::WrongTotal => {
            set_react_input_value(&mut cdp, "form-customer", "Customer Alpha", deadline)?;
            set_react_input_value(&mut cdp, "form-department", "qa", deadline)?;
            set_react_input_value(&mut cdp, "form-amount", "10000", deadline)?;
            click_testid(&mut cdp, "form-seed-wrong-total", deadline)?;
            click_testid(&mut cdp, "form-submit", deadline)?;
            ui_evidence = wait_for_dom_text(
                &mut cdp,
                "form-result",
                "saved:ord-001:total=9000:count=1",
                deadline,
            )?;
            let oracle = read_oracle_state_bounded(&fixture.state_path)?;
            oracle_order_count = oracle.orders.len();
            oracle_saved_total_minor = oracle.orders.first().map(|o| o.saved_total_minor);
            oracle_mismatch_detected =
                oracle_order_count == 1 && oracle_saved_total_minor != Some(9000);
        }
        TauriFaultScenario::Malformed => {
            click_testid(&mut cdp, "seed-malformed-btn", deadline)?;
            ui_evidence = wait_for_dom_text(&mut cdp, "error-banner", "protocol_error", deadline)?;
        }
        TauriFaultScenario::Crash => {
            click_testid(&mut cdp, "crash-target-btn", deadline)?;
            ui_evidence = wait_for_dom_text(&mut cdp, "error-banner", "target MCP", deadline)?;
            // Second UI action must preserve first failure and never auto-restart or mutate.
            let _ = click_testid(&mut cdp, "form-submit", deadline);
            let second_banner = wait_for_dom_text(
                &mut cdp,
                "error-banner",
                "preserving first failure",
                deadline,
            )?;
            ui_evidence = format!("{ui_evidence} | {second_banner}");
            if fixture.state_path.exists()
                && let Ok(oracle) = read_oracle_state_bounded(&fixture.state_path)
            {
                oracle_order_count = oracle.orders.len();
            }
        }
    }

    // Give stderr drain thread a brief moment to flush before classifying incidents.
    thread::sleep(Duration::from_millis(120));
    let synthetic_state = RunState {
        schema_version: 1,
        run_id: fixture.run_id.clone(),
        profile_id: APPROVED_TAURI_PROFILE_ID.to_string(),
        component_id: "tauri-composite".to_string(),
        status: LifecycleStatus::Ready,
        url: EXPECTED_TAURI_URL_PREFIX.to_string(),
        pid: Some(fixture.pid),
        process_start_time_100ns: fixture.start_time,
        started_at_epoch_ms: runtime::epoch_ms_now(),
        startup_duration_ms: None,
        exit_code: None,
        cleanup_confirmed: false,
        error: None,
        stdout_log: fixture.run_dir.join("stdout.log").display().to_string(),
        stderr_log: fixture.stderr_log.display().to_string(),
    };
    let inc_report = observability::classify_run_incidents(&synthetic_state, &fixture.run_dir);

    drop(cdp);
    let run_id = fixture.run_id.clone();
    let evidence_dir = fixture.run_dir.display().to_string();
    let stderr_log_path = fixture.stderr_log.display().to_string();
    let cleanup_confirmed = fixture.close_preserving_evidence();

    let mut report = TauriFaultReport {
        schema_version: TAURI_SCHEMA_VERSION,
        run_id,
        scenario,
        ui_evidence,
        evidence_dir,
        stderr_log_path,
        oracle_saved_total_minor,
        oracle_order_count,
        oracle_mismatch_detected,
        incidents: inc_report.incidents,
        verdict_passed: false,
        cleanup_confirmed,
    };
    report.verdict_passed = validate_fault_report_verdict(&report).is_ok();
    Ok(report)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TauriPackageReport {
    pub schema_version: u32,
    pub package_dir: String,
    pub release_alive: bool,
    pub sidecar_handshake_verified: bool,
    pub fault_hook_absent: bool,
    pub debug_cdp_closed: bool,
    pub installer_available: bool,
    pub cleanup_confirmed: bool,
}

fn verify_release_sidecar_stdio(
    sidecar_exe: &Path,
    state_path: &Path,
) -> Result<(bool, bool), String> {
    use std::io::Write;
    let mut child = Command::new(sidecar_exe)
        .arg("--state-file")
        .arg(state_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            format!(
                "failed spawning Release sidecar '{}': {e}",
                sidecar_exe.display()
            )
        })?;

    let mut stdin = child.stdin.take().ok_or("missing sidecar stdin")?;
    let stdout = child.stdout.take().ok_or("missing sidecar stdout")?;
    let reader = crate::mcp::BoundedLineChannel::spawn(stdout, crate::mcp::MAX_MCP_RESPONSE_BYTES);

    let send_and_read = |stdin: &mut std::process::ChildStdin,
                         reader: &crate::mcp::BoundedLineChannel,
                         req: Value|
     -> Result<Value, String> {
        let line = format!("{}\n", serde_json::to_string(&req).unwrap());
        stdin
            .write_all(line.as_bytes())
            .and_then(|_| stdin.flush())
            .map_err(|e| format!("sidecar write error: {e}"))?;
        let resp_line = reader
            .read_line_timeout(crate::mcp::DEFAULT_MCP_RESPONSE_TIMEOUT)?
            .ok_or_else(|| "unexpected EOF from Release sidecar".to_string())?;
        serde_json::from_str(&resp_line).map_err(|e| format!("invalid sidecar JSON: {e}"))
    };

    let init = send_and_read(
        &mut stdin,
        &reader,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-11-25" }
        }),
    )?;
    let handshake_ok = init["result"]["protocolVersion"] == "2025-11-25"
        && init["result"]["serverInfo"]["name"] == "qa-forge-target-mcp";

    let list = send_and_read(
        &mut stdin,
        &reader,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
    )?;
    let no_fault_in_list = list["result"]["tools"]
        .as_array()
        .is_some_and(|arr| !arr.iter().any(|t| t["name"] == "target_seed_fault"));

    let call_fault = send_and_read(
        &mut stdin,
        &reader,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "target_seed_fault", "arguments": { "mode": "crash" } }
        }),
    )?;
    let fault_call_rejected = call_fault["error"]["code"] == -32602;

    drop(stdin);
    let _ = child.wait();
    Ok((handshake_ok, no_fault_in_list && fault_call_rejected))
}

/// Stages an isolated portable Release package outside the repo source tree, launches it,
/// verifies Release sidecar handshake, fault hook absence, closed debug CDP port, and cleans up.
pub fn run_tauri_packaged_release_smoke(timeout_ms: u64) -> Result<TauriPackageReport, String> {
    if timeout_ms == 0 || timeout_ms > 30_000 {
        return Err("timeout_ms must be between 1 and 30000".to_string());
    }
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let canonical_root = fs::canonicalize(manifest_dir)
        .map_err(|e| format!("failed canonicalizing repo root: {e}"))?;

    let tauri_release_exe = OwnedTauriFixture::resolve_exe(WinBuildConfig::Release)?;
    let sidecar_dir = canonical_root
        .join("workers")
        .join("target-mcp")
        .join("QaForge.TargetMcp")
        .join("bin")
        .join("Release")
        .join("net9.0-windows");
    for req_file in [
        "QaForge.TargetMcp.exe",
        "QaForge.TargetMcp.dll",
        "QaForge.TargetMcp.runtimeconfig.json",
        "QaForge.TargetMcp.deps.json",
    ] {
        if !sidecar_dir.join(req_file).is_file() {
            return Err(format!(
                "missing Release C# sidecar file '{}' under '{}'",
                req_file,
                sidecar_dir.display()
            ));
        }
    }

    let seq = TAURI_RUN_SEQ.fetch_add(1, Ordering::Relaxed);
    let pkg_dir = std::env::temp_dir().join(format!(
        "qa_forge_tauri_portable_pkg_{}_{}_{}",
        runtime::epoch_ms_now(),
        std::process::id(),
        seq
    ));
    // Create unique owned directory without pre-deleting anything.
    fs::create_dir(&pkg_dir).map_err(|e| format!("failed creating unique package dir: {e}"))?;

    let copy_result = (|| -> Result<(), String> {
        fs::copy(
            &tauri_release_exe,
            pkg_dir.join("qa-forge-tauri-fixture.exe"),
        )
        .map_err(|e| format!("failed copying Release Tauri exe: {e}"))?;
        for req_file in [
            "QaForge.TargetMcp.exe",
            "QaForge.TargetMcp.dll",
            "QaForge.TargetMcp.runtimeconfig.json",
            "QaForge.TargetMcp.deps.json",
        ] {
            fs::copy(sidecar_dir.join(req_file), pkg_dir.join(req_file))
                .map_err(|e| format!("failed copying sidecar '{req_file}': {e}"))?;
        }
        Ok(())
    })();
    if let Err(e) = copy_result {
        let _ = fs::remove_dir_all(&pkg_dir);
        return Err(e);
    }

    let sidecar_state_path = pkg_dir.join("sidecar_probe_state.json");
    let (sidecar_handshake_verified, fault_hook_absent) =
        verify_release_sidecar_stdio(&pkg_dir.join("QaForge.TargetMcp.exe"), &sidecar_state_path)?;

    let probe_listener =
        TcpListener::bind("127.0.0.1:0").map_err(|e| format!("failed binding probe port: {e}"))?;
    let probe_port = probe_listener
        .local_addr()
        .map_err(|e| format!("failed reading probe port: {e}"))?
        .port();
    drop(probe_listener);

    let wv2_profile = pkg_dir.join("wv2_profile");
    let state_path = pkg_dir.join("pkg_state.json");
    let pkg_stderr_path = pkg_dir.join("pkg_stderr.log");
    let pkg_stderr_file = fs::File::create(&pkg_stderr_path)
        .map_err(|e| format!("failed creating pkg_stderr.log: {e}"))?;

    let mut cmd = Command::new(pkg_dir.join("qa-forge-tauri-fixture.exe"));
    runtime::apply_sanitized_env(&mut cmd);
    cmd.current_dir(&pkg_dir)
        .env("QA_FORGE_RUN_ID", "tauri-portable-pkg")
        .env("QA_TARGET_STATE_PATH", &state_path)
        .env("WEBVIEW2_USER_DATA_FOLDER", &wv2_profile)
        // Deliberately pass QA_TAURI_CDP_PORT to prove Release ignores it completely.
        .env("QA_TAURI_CDP_PORT", probe_port.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(pkg_stderr_file));
    runtime::configure_detached_stdio_and_flags(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed spawning portable Release package: {e}"))?;
    let pid = child.id();
    let Some(start_time) = runtime::process_start_identity(pid) else {
        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_dir_all(&pkg_dir);
        return Err("failed querying packaged Release Tauri process creation identity".to_string());
    };

    thread::sleep(Duration::from_millis(timeout_ms.min(2000)));
    let release_alive = child.try_wait().ok().flatten().is_none();
    let probe_addr: std::net::SocketAddr = format!("127.0.0.1:{probe_port}").parse().unwrap();
    let debug_cdp_closed =
        std::net::TcpStream::connect_timeout(&probe_addr, Duration::from_millis(250)).is_err();

    let cleanup_confirmed = runtime::terminate_owned_tree(&mut child, pid, Some(start_time));
    let pkg_stderr_raw = fs::read_to_string(&pkg_stderr_path).unwrap_or_default();
    let host_started_sidecar = pkg_stderr_raw.contains("target-mcp started");

    if cleanup_confirmed {
        let _ = fs::remove_dir_all(&pkg_dir);
    }

    Ok(TauriPackageReport {
        schema_version: TAURI_SCHEMA_VERSION,
        package_dir: pkg_dir.display().to_string(),
        release_alive,
        sidecar_handshake_verified: sidecar_handshake_verified && host_started_sidecar,
        fault_hook_absent,
        debug_cdp_closed,
        installer_available: ["nsis", "msi"].iter().any(|kind| {
            let dir = canonical_root
                .join("fixtures/tauri/src-tauri/target/release/bundle")
                .join(kind);
            fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .any(|entry| {
                    let path = entry.path();
                    path.is_file()
                        && matches!(
                            path.extension().and_then(|s| s.to_str()),
                            Some("exe" | "msi")
                        )
                })
        }),
        cleanup_confirmed,
    })
}

#[cfg(all(test, windows))]
#[path = "studio_smoke.rs"]
mod studio_smoke;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_composite_profile_and_rejects_unknown_or_cyclic_dependencies() {
        assert!(validate_composite_profile(&approved_composite_profile()).is_ok());

        let mut bad_role = approved_composite_profile();
        bad_role.components[1].role = "arbitrary_shell".to_string();
        assert!(validate_composite_profile(&bad_role).is_err());

        let mut unknown_owner = approved_composite_profile();
        unknown_owner.components[1].owner = Some("ghost-owner".to_string());
        assert!(validate_composite_profile(&unknown_owner).is_err());

        let mut cyclic = approved_composite_profile();
        cyclic.components[0].owner = Some("target-agent".to_string());
        assert!(validate_composite_profile(&cyclic).is_err());
    }

    #[test]
    fn rejects_wrong_or_ambiguous_webview2_cdp_targets() {
        let wrong_url = r#"[{"type":"page","url":"https://example.com/","title":"QA Forge Tauri Fixture","webSocketDebuggerUrl":"ws://127.0.0.1:9225/devtools/page/1"}]"#;
        assert!(
            browser::select_matching_page_ws_url(
                wrong_url,
                9225,
                EXPECTED_TAURI_URL_PREFIX,
                EXPECTED_TAURI_TITLE,
            )
            .unwrap()
            .is_none()
        );

        let wrong_title = r#"[{"type":"page","url":"http://tauri.localhost/","title":"Wrong Window","webSocketDebuggerUrl":"ws://127.0.0.1:9225/devtools/page/1"}]"#;
        assert!(
            browser::select_matching_page_ws_url(
                wrong_title,
                9225,
                EXPECTED_TAURI_URL_PREFIX,
                EXPECTED_TAURI_TITLE,
            )
            .unwrap()
            .is_none()
        );

        let wrong_port = r#"[{"type":"page","url":"http://127.0.0.1:4174/","title":"QA Forge Tauri Fixture","webSocketDebuggerUrl":"ws://127.0.0.1:9999/devtools/page/1"}]"#;
        assert!(
            browser::select_matching_page_ws_url(
                wrong_port,
                9225,
                EXPECTED_TAURI_URL_PREFIX,
                EXPECTED_TAURI_TITLE,
            )
            .is_err()
        );

        let ambiguous = r#"[
            {"type":"page","url":"http://127.0.0.1:4174/","title":"QA Forge Tauri Fixture","webSocketDebuggerUrl":"ws://127.0.0.1:9225/devtools/page/1"},
            {"type":"page","url":"http://127.0.0.1:4174/","title":"QA Forge Tauri Fixture","webSocketDebuggerUrl":"ws://127.0.0.1:9225/devtools/page/2"}
        ]"#;
        assert!(
            browser::select_matching_page_ws_url(
                ambiguous,
                9225,
                EXPECTED_TAURI_URL_PREFIX,
                EXPECTED_TAURI_TITLE,
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_zero_duplicate_invalid_and_non_actionable_locators() {
        assert!(validate_test_id("login-submit").is_ok());
        assert!(validate_test_id("").is_err());
        assert!(validate_test_id("x\"];alert(1);//").is_err());

        assert_eq!(validate_unique_node_ids(&[42], "login-submit").unwrap(), 42);
        assert!(validate_unique_node_ids(&[], "login-submit").is_err());
        assert!(validate_unique_node_ids(&[42, 43], "login-submit").is_err());
        assert!(validate_unique_node_ids(&[0], "login-submit").is_err());

        assert!(interpret_action_check_result(&json!({"result":{"value":"ok"}}), "btn").is_ok());
        for reason in ["disconnected", "hidden", "disabled"] {
            assert!(
                interpret_action_check_result(&json!({"result":{"value":reason}}), "btn").is_err()
            );
        }
        assert!(interpret_action_check_result(&json!({}), "btn").is_err());
    }

    #[test]
    fn rejects_foreign_vite_listener_on_4174_without_killing_it() {
        let listener =
            TcpListener::bind(format!("127.0.0.1:{TAURI_DEV_PORT}")).expect("bind foreign 4174");
        let addr = listener.local_addr().unwrap();

        let repo_root = fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let res = spawn_tauri_vite_dev(&repo_root, Instant::now() + Duration::from_secs(6));
        assert!(
            res.is_err(),
            "foreign listener on 4174 must never satisfy owned Vite readiness"
        );

        // Foreign listener must remain alive and accept a connection.
        let _client = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(1))
            .expect("foreign listener must remain untouched");
        let (_accepted, _) = listener.accept().expect("foreign listener accepts");
        drop(listener);
    }

    #[test]
    fn preserves_run_dir_when_cleanup_is_unconfirmed() {
        let run_dir = std::env::temp_dir().join(format!(
            "qa_forge_tauri_unconfirmed_cleanup_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&run_dir);
        fs::create_dir_all(&run_dir).unwrap();
        let marker = run_dir.join("target_state.json");
        fs::write(&marker, r#"{"Authenticated":true}"#).unwrap();

        // Spawn a short-lived harmless child that exits immediately so `terminate_owned_tree`
        // sees an absent root with mismatched identity and returns `false` (unconfirmed).
        let mut child = Command::new("cmd")
            .args(["/C", "exit", "0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn short-lived cmd");
        let pid = child.id();
        let _ = child.wait();

        let fixture = OwnedTauriFixture {
            child,
            pid,
            start_time: Some(1),
            vite_child: None,
            vite_pid: None,
            vite_start_time: None,
            cdp_port: None,
            run_id: "unconfirmed-test".to_string(),
            state_path: marker.clone(),
            stderr_log: run_dir.join("stderr.log"),
            run_dir: run_dir.clone(),
            closed: false,
            last_cleanup_ok: false,
        };

        let confirmed = fixture.close();
        assert!(!confirmed, "cleanup must not be reported confirmed");
        assert!(
            marker.exists(),
            "run evidence must be preserved when cleanup is unconfirmed"
        );
        let _ = fs::remove_dir_all(&run_dir);
    }

    #[test]
    fn fault_verdict_fails_when_seeded_evidence_absent_despite_clean_cleanup() {
        let base = TauriFaultReport {
            schema_version: TAURI_SCHEMA_VERSION,
            run_id: "r1".to_string(),
            scenario: TauriFaultScenario::WrongTotal,
            ui_evidence: "ok".to_string(),
            evidence_dir: "dir".to_string(),
            stderr_log_path: "stderr.log".to_string(),
            oracle_saved_total_minor: Some(9000),
            oracle_order_count: 1,
            oracle_mismatch_detected: false,
            incidents: Vec::new(),
            verdict_passed: false,
            cleanup_confirmed: true,
        };
        assert!(validate_fault_report_verdict(&base).is_err());

        let mut mal = base.clone();
        mal.scenario = TauriFaultScenario::Malformed;
        assert!(validate_fault_report_verdict(&mal).is_err());

        let mut crash = base;
        crash.scenario = TauriFaultScenario::Crash;
        assert!(validate_fault_report_verdict(&crash).is_err());
    }
}
