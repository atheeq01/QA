pub mod act;
pub mod cdp;
pub mod dom;
pub(crate) mod snapshot_buttons;
pub mod style;
pub mod visual;

use crate::runtime;
use cdp::CdpClient;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub const BROWSER_SCHEMA_VERSION: u32 = 1;
#[cfg(target_os = "macos")]
pub const CHROME_EXECUTABLE: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
#[cfg(target_os = "linux")]
pub const CHROME_EXECUTABLE: &str = "/usr/bin/google-chrome";
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub const CHROME_EXECUTABLE: &str = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
pub const DOM_READY_SELECTOR: &str = r#"[data-testid="app-ready"]"#;

pub const DEFAULT_BROWSER_TIMEOUT_MS: u64 = 15_000;
pub const MIN_BROWSER_TIMEOUT_MS: u64 = 500;
pub const MAX_BROWSER_TIMEOUT_MS: u64 = 120_000;

const POLL_INTERVAL_MS: u64 = 50;
const HTTP_IO_TIMEOUT_MS: u64 = 300;
const MAX_HTTP_RESPONSE_BYTES: usize = 256 * 1024;
const PROFILE_CLEANUP_RETRIES: usize = 20;
const PROFILE_CLEANUP_RETRY_MS: u64 = 50;

static BROWSER_RUN_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserSmokeStatus {
    Ready,
    Failed,
    Timeout,
    WrongTarget,
    CleanupIncomplete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserCleanupReport {
    pub pid: u32,
    pub process_start_time_100ns: Option<u64>,
    pub process_terminated: bool,
    pub debug_port_closed: bool,
    pub profile_removed: bool,
}

impl BrowserCleanupReport {
    pub fn is_complete(&self) -> bool {
        self.process_terminated && self.debug_port_closed && self.profile_removed
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserSmokeReport {
    pub schema_version: u32,
    pub run_id: String,
    pub status: BrowserSmokeStatus,
    pub url: String,
    pub browser_pid: Option<u32>,
    pub process_start_time_100ns: Option<u64>,
    pub debug_port: Option<u16>,
    pub profile_dir: String,
    pub dom_ready_verified: bool,
    pub cleanup_confirmed: bool,
    pub profile_removed: bool,
    pub debug_port_closed: bool,
    pub duration_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserAttachError {
    WrongTarget(String),
    Timeout(String),
    Protocol(String),
}

impl BrowserAttachError {
    fn status(&self) -> BrowserSmokeStatus {
        match self {
            Self::WrongTarget(_) => BrowserSmokeStatus::WrongTarget,
            Self::Timeout(_) => BrowserSmokeStatus::Timeout,
            Self::Protocol(_) => BrowserSmokeStatus::Failed,
        }
    }

    pub(crate) fn message(&self) -> &str {
        match self {
            Self::WrongTarget(m) | Self::Timeout(m) | Self::Protocol(m) => m,
        }
    }
}

pub struct OwnedBrowser {
    child: Option<Child>,
    pid: u32,
    start_id: Option<u64>,
    debug_port: u16,
    profile_dir: PathBuf,
    cdp: Option<CdpClient>,
    cleaned_up: bool,
    observation_revision: u64,
    current_frame_id: Option<String>,
}

pub fn validate_browser_timeout_ms(timeout_ms: u64) -> Result<(), String> {
    if !(MIN_BROWSER_TIMEOUT_MS..=MAX_BROWSER_TIMEOUT_MS).contains(&timeout_ms) {
        return Err(format!(
            "timeout_ms {timeout_ms} out of bounds ({MIN_BROWSER_TIMEOUT_MS}..={MAX_BROWSER_TIMEOUT_MS})"
        ));
    }
    Ok(())
}

/// Validates that a target URL is strictly a root loopback HTTP URL (`http://127.0.0.1:<port>/` or `http://127.0.0.1:<port>`).
pub fn validate_loopback_root_url(url: &str) -> Result<u16, String> {
    let rest = url
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| url.strip_prefix("http://localhost:"))
        .ok_or_else(|| {
            format!("rejected unapproved target URL '{url}'; only http://127.0.0.1:<port>/ or http://localhost:<port>/ is allowed")
        })?;
    let port_str = rest.strip_suffix('/').unwrap_or(rest);
    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "rejected malformed or non-root target URL '{url}'; expected http://127.0.0.1:<port>/"
        ));
    }
    let port: u16 = port_str
        .parse()
        .map_err(|_| format!("invalid port in target URL '{url}'"))?;
    if port == 0 {
        return Err(format!("rejected port 0 in target URL '{url}'"));
    }
    Ok(port)
}

/// Validates that a target URL is strictly an approved local synthetic fixture URL (`http://127.0.0.1:<port>/`).
pub fn validate_approved_fixture_url(url: &str, expected_url: &str) -> Result<(), String> {
    let expected_port = validate_loopback_root_url(expected_url)?;
    let actual_port = validate_loopback_root_url(url)
        .map_err(|_| format!("target URL mismatch: expected '{expected_url}', got '{url}'"))?;
    if actual_port != expected_port {
        return Err(format!(
            "target URL mismatch: expected '{expected_url}', got '{url}'"
        ));
    }
    Ok(())
}

pub(crate) fn resolve_browser_data_root() -> Result<PathBuf, String> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let canonical_root = fs::canonicalize(manifest_dir).map_err(|err| {
        format!(
            "failed to canonicalize repository root '{}': {err}",
            manifest_dir.display()
        )
    })?;
    Ok(canonical_root.join(".qa-data").join("browser"))
}

pub(crate) fn next_browser_run_id() -> String {
    let seq = BROWSER_RUN_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let ts = runtime::epoch_ms_now();
    format!("chrome-{ts}-{pid}-{seq}")
}

/// Runs the fixed S2-T01 smoke check against the approved synthetic fixture URL (`http://127.0.0.1:4173/`).
pub fn run_browser_smoke(timeout_ms: u64) -> Result<BrowserSmokeReport, String> {
    validate_browser_timeout_ms(timeout_ms)?;
    run_browser_smoke_for_url(runtime::APPROVED_URL, Duration::from_millis(timeout_ms))
}

/// Internal helper allowing tests to target a local synthetic test server while still enforcing loopback-only rules.
pub fn run_browser_smoke_for_url(
    target_url: &str,
    timeout: Duration,
) -> Result<BrowserSmokeReport, String> {
    validate_loopback_root_url(target_url)?;
    let start = Instant::now();
    let run_id = next_browser_run_id();
    let data_root = resolve_browser_data_root()?;
    fs::create_dir_all(&data_root).map_err(|err| {
        format!(
            "failed to create browser data directory '{}': {err}",
            data_root.display()
        )
    })?;
    let profile_dir = data_root.join(&run_id);

    let mut browser = match OwnedBrowser::launch(&profile_dir, timeout) {
        Ok(b) => b,
        Err(err) => {
            let profile_removed = remove_profile_dir_with_retry(&profile_dir);
            let error = classify_cdp_err(err);
            return Ok(BrowserSmokeReport {
                schema_version: BROWSER_SCHEMA_VERSION,
                run_id,
                status: error.status(),
                url: target_url.to_string(),
                browser_pid: None,
                process_start_time_100ns: None,
                debug_port: None,
                profile_dir: profile_dir.display().to_string(),
                dom_ready_verified: false,
                cleanup_confirmed: profile_removed,
                profile_removed,
                debug_port_closed: true,
                duration_ms: start.elapsed().as_millis() as u64,
                error: Some(error.message().to_owned()),
            });
        }
    };

    let pid = browser.pid();
    let start_id = browser.process_start_time_100ns();
    let debug_port = browser.debug_port();

    let remaining = timeout.saturating_sub(start.elapsed());
    let attach_result = browser.attach_and_verify_fixture(target_url, remaining);
    let cleanup = browser.close();

    let (mut status, dom_ready_verified, mut error) = match attach_result {
        Ok(()) => (BrowserSmokeStatus::Ready, true, None),
        Err(err) => (err.status(), false, Some(err.message().to_string())),
    };

    if !cleanup.is_complete() && status == BrowserSmokeStatus::Ready {
        status = BrowserSmokeStatus::CleanupIncomplete;
        error = Some(format!(
            "browser cleanup incomplete (terminated={}, port_closed={}, profile_removed={})",
            cleanup.process_terminated, cleanup.debug_port_closed, cleanup.profile_removed
        ));
    }

    Ok(BrowserSmokeReport {
        schema_version: BROWSER_SCHEMA_VERSION,
        run_id,
        status,
        url: target_url.to_string(),
        browser_pid: Some(pid),
        process_start_time_100ns: start_id,
        debug_port: Some(debug_port),
        profile_dir: profile_dir.display().to_string(),
        dom_ready_verified,
        cleanup_confirmed: cleanup.is_complete(),
        profile_removed: cleanup.profile_removed,
        debug_port_closed: cleanup.debug_port_closed,
        duration_ms: start.elapsed().as_millis() as u64,
        error,
    })
}

fn chrome_launch_args(profile_dir: &Path) -> Vec<String> {
    vec![
        "--headless=new".to_string(),
        "--disable-gpu".to_string(),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--disable-background-networking".to_string(),
        "--disable-sync".to_string(),
        "--disable-extensions".to_string(),
        "--disable-default-apps".to_string(),
        "--mute-audio".to_string(),
        "--remote-debugging-address=127.0.0.1".to_string(),
        "--remote-debugging-port=0".to_string(),
        "--window-size=1280,800".to_string(),
        format!("--user-data-dir={}", profile_dir.display()),
        "about:blank".to_string(),
    ]
}

impl OwnedBrowser {
    /// Launches an owned headless Chrome instance with a fresh disposable profile and ephemeral loopback CDP port.
    pub fn launch(profile_dir: &Path, timeout: Duration) -> Result<Self, String> {
        Self::launch_profile(profile_dir, timeout, false, &[])
    }

    pub(crate) fn launch_private_web(profile_dir: &Path, ports: &[u16]) -> Result<Self, String> {
        if ports.is_empty() {
            return Err("Missing local test origin.".into());
        }
        Self::launch_profile(profile_dir, Duration::from_secs(25), false, ports)
    }

    pub(crate) fn launch_print_preview(
        profile_dir: &Path,
        timeout: Duration,
    ) -> Result<Self, String> {
        Self::launch_profile(profile_dir, timeout, true, &[])
    }

    fn launch_profile(
        profile_dir: &Path,
        timeout: Duration,
        print_preview: bool,
        private_ports: &[u16],
    ) -> Result<Self, String> {
        let chrome_path = Path::new(CHROME_EXECUTABLE);
        if !chrome_path.is_file() {
            return Err(format!(
                "approved Chrome executable not found at '{CHROME_EXECUTABLE}'"
            ));
        }

        if profile_dir.exists() {
            return Err(format!(
                "disposable profile directory '{}' already exists",
                profile_dir.display()
            ));
        }
        fs::create_dir_all(profile_dir).map_err(|err| {
            format!(
                "failed to create disposable profile directory '{}': {err}",
                profile_dir.display()
            )
        })?;

        let deadline = Instant::now() + timeout;
        let mut args = chrome_launch_args(profile_dir);
        if !private_ports.is_empty() {
            // Remove Chrome's implicit blanket loopback exemption first.
            let mut bypass = String::from("<-loopback>");
            for port in private_ports {
                bypass.push_str(&format!(";127.0.0.1:{port};localhost:{port}"));
            }
            args.insert(0, "--proxy-server=http://127.0.0.1:0".into());
            args.insert(0, format!("--proxy-bypass-list={bypass}"));
            args.insert(0, "--disable-quic".into());
        }
        if print_preview {
            args.retain(|arg| arg != "--headless=new");
            // Occluded Windows can acknowledge CDP input without delivering the Print click.
            args.insert(0, "--disable-backgrounding-occluded-windows".to_string());
            args.insert(0, "--disable-search-engine-choice-screen".to_string());
            args.insert(0, "--force-renderer-accessibility".to_string());
            args.insert(0, "--lang=en-US".to_string());
            let prefs = profile_dir.join("Default");
            fs::create_dir(&prefs).map_err(|err| format!("creating print profile: {err}"))?;
            let app_state = serde_json::json!({
                "version": 2,
                "recentDestinations": [{"id": "Save as PDF", "origin": "local", "account": ""}],
                "selectedDestinationId": "Save as PDF",
                "isHeaderFooterEnabled": false,
                "isCssBackgroundEnabled": true,
                "scaling": "100",
                "scalingType": 0,
            });
            fs::write(prefs.join("Preferences"), serde_json::json!({
                "printing": {"print_preview_sticky_settings": {"appState": app_state.to_string()}},
                "intl": {"accept_languages": "en-US,en"},
            }).to_string()).map_err(|err| format!("writing print profile: {err}"))?;
        }

        let mut cmd = Command::new(chrome_path);
        cmd.args(&args);
        runtime::apply_sanitized_env(&mut cmd);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        runtime::configure_detached_stdio_and_flags(&mut cmd);

        let child = cmd
            .spawn()
            .map_err(|err| format!("failed to spawn Chrome: {err}"))?;
        let pid = child.id();
        let start_id = runtime::child_start_identity(&child);

        let mut owned = Self {
            child: Some(child),
            pid,
            start_id,
            debug_port: 0,
            profile_dir: profile_dir.to_path_buf(),
            cdp: None,
            cleaned_up: false,
            observation_revision: 0,
            current_frame_id: None,
        };

        let active_port_path = profile_dir.join("DevToolsActivePort");
        let port = match wait_for_devtools_active_port(
            owned.child.as_mut().expect("child present"),
            &active_port_path,
            deadline,
        ) {
            Ok(p) => p,
            Err(err) => {
                let _ = owned.cleanup_internal();
                return Err(err);
            }
        };
        owned.debug_port = port;

        if !runtime::is_owned_process_alive(pid, start_id) {
            let _ = owned.cleanup_internal();
            return Err(format!(
                "owned Chrome process (pid={pid}) exited before CDP attach"
            ));
        }

        let ws_url = match discover_page_ws_url(port, deadline) {
            Ok(url) => url,
            Err(err) => {
                let _ = owned.cleanup_internal();
                return Err(err);
            }
        };

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            let _ = owned.cleanup_internal();
            return Err("timed out before connecting to the Chrome page target".into());
        }
        let cdp = match CdpClient::connect(&ws_url, remaining) {
            Ok(client) => client,
            Err(err) => {
                let _ = owned.cleanup_internal();
                return Err(err);
            }
        };
        owned.cdp = Some(cdp);

        Ok(owned)
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn process_start_time_100ns(&self) -> Option<u64> {
        self.start_id
    }

    pub fn debug_port(&self) -> u16 {
        self.debug_port
    }

    pub fn observation_revision(&self) -> u64 {
        self.observation_revision
    }

    pub fn current_frame_id(&self) -> Option<&str> {
        self.current_frame_id.as_deref()
    }

    pub(crate) fn cdp_mut(&mut self) -> Result<&mut CdpClient, BrowserAttachError> {
        self.cdp
            .as_mut()
            .ok_or_else(|| BrowserAttachError::Protocol("CDP client not connected".to_string()))
    }

    pub(crate) fn bump_observation_revision(&mut self) -> u64 {
        self.observation_revision = self.observation_revision.saturating_add(1);
        self.observation_revision
    }

    /// Navigates the owned page target to `expected_url`, verifies exact URL identity, and confirms the DOM-ready marker.
    pub fn attach_and_verify_fixture(
        &mut self,
        expected_url: &str,
        timeout: Duration,
    ) -> Result<(), BrowserAttachError> {
        validate_loopback_root_url(expected_url).map_err(BrowserAttachError::WrongTarget)?;

        let deadline = Instant::now() + timeout;
        let cdp = self
            .cdp
            .as_mut()
            .ok_or_else(|| BrowserAttachError::Protocol("CDP client not connected".to_string()))?;

        cdp.send_command("Page.enable", serde_json::json!({}), deadline)
            .map_err(classify_cdp_err)?;
        cdp.send_command("DOM.enable", serde_json::json!({}), deadline)
            .map_err(classify_cdp_err)?;

        let nav_res = cdp
            .send_command(
                "Page.navigate",
                serde_json::json!({ "url": expected_url }),
                deadline,
            )
            .map_err(classify_cdp_err)?;

        if let Some(error_text) = nav_res.get("errorText").and_then(|v| v.as_str()) {
            return Err(BrowserAttachError::WrongTarget(format!(
                "navigation to '{expected_url}' failed: {error_text}"
            )));
        }

        cdp.wait_for_event("Page.loadEventFired", deadline)
            .map_err(classify_cdp_err)?;

        let doc = cdp
            .send_command(
                "DOM.getDocument",
                serde_json::json!({ "depth": 0 }),
                deadline,
            )
            .map_err(classify_cdp_err)?;
        let actual_url = doc
            .pointer("/root/documentURL")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        validate_approved_fixture_url(actual_url, expected_url)
            .map_err(BrowserAttachError::WrongTarget)?;

        let frame_tree = cdp
            .send_command("Page.getFrameTree", serde_json::json!({}), deadline)
            .map_err(classify_cdp_err)?;
        let main_frame_id = frame_tree
            .pointer("/frameTree/frame/id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                BrowserAttachError::Protocol(
                    "missing main frameId in Page.getFrameTree".to_string(),
                )
            })?
            .to_string();

        // Poll DOM.querySelector for the React-rendered DOM-ready marker within the bounded deadline.
        let marker_timeout = || {
            BrowserAttachError::Timeout(format!(
                "DOM-ready marker '{DOM_READY_SELECTOR}' not found at '{expected_url}' before timeout"
            ))
        };
        let classify_marker_error = |error| match classify_cdp_err(error) {
            BrowserAttachError::Timeout(_) => marker_timeout(),
            other => other,
        };
        loop {
            if Instant::now() >= deadline {
                return Err(marker_timeout());
            }
            let doc = cdp
                .send_command(
                    "DOM.getDocument",
                    serde_json::json!({ "depth": 0 }),
                    deadline,
                )
                .map_err(classify_marker_error)?;
            let actual_url = doc
                .pointer("/root/documentURL")
                .and_then(Value::as_str)
                .unwrap_or("");
            validate_approved_fixture_url(actual_url, expected_url)
                .map_err(BrowserAttachError::WrongTarget)?;
            let root_id = doc
                .pointer("/root/nodeId")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);

            if root_id > 0 {
                let query = cdp
                    .send_command(
                        "DOM.querySelector",
                        serde_json::json!({
                            "nodeId": root_id,
                            "selector": DOM_READY_SELECTOR,
                        }),
                        deadline,
                    )
                    .map_err(classify_marker_error)?;
                let matched_id = query.get("nodeId").and_then(|v| v.as_i64()).unwrap_or(0);
                if matched_id > 0 {
                    self.current_frame_id = Some(main_frame_id);
                    self.observation_revision += 1;
                    return Ok(());
                }
            }

            let sleep_for = deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(POLL_INTERVAL_MS));
            thread::sleep(sleep_for);
        }
    }

    /// Navigates the owned page target to any validated loopback HTTP URL without requiring fixture-specific markers.
    pub(crate) fn navigate_loopback(
        &mut self,
        target_url: &str,
        timeout: Duration,
    ) -> Result<(), BrowserAttachError> {
        let (_, expected_port, _) =
            crate::workspace::profile::validate_loopback_http_url(target_url)
                .map_err(BrowserAttachError::WrongTarget)?;

        let deadline = Instant::now() + timeout;
        let cdp = self
            .cdp
            .as_mut()
            .ok_or_else(|| BrowserAttachError::Protocol("CDP client not connected".to_string()))?;

        cdp.send_command("Page.enable", serde_json::json!({}), deadline)
            .map_err(classify_cdp_err)?;
        cdp.send_command("DOM.enable", serde_json::json!({}), deadline)
            .map_err(classify_cdp_err)?;

        let effective_url = if let Some(rest) = target_url.strip_prefix("http://127.0.0.1:")
            && std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], expected_port)),
                Duration::from_millis(150),
            )
            .is_err()
            && std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], expected_port)),
                Duration::from_millis(150),
            )
            .is_ok()
        {
            format!("http://localhost:{rest}")
        } else {
            target_url.to_owned()
        };

        let mut nav_res = cdp
            .send_command(
                "Page.navigate",
                serde_json::json!({ "url": effective_url }),
                deadline,
            )
            .map_err(classify_cdp_err)?;

        if nav_res
            .get("errorText")
            .and_then(|v| v.as_str())
            .is_some_and(|e| e.contains("ERR_CONNECTION_REFUSED"))
            && let Some(alt_url) = target_url
                .strip_prefix("http://127.0.0.1:")
                .map(|rest| format!("http://localhost:{rest}"))
                .or_else(|| {
                    target_url
                        .strip_prefix("http://localhost:")
                        .map(|rest| format!("http://127.0.0.1:{rest}"))
                })
        {
            nav_res = cdp
                .send_command(
                    "Page.navigate",
                    serde_json::json!({ "url": alt_url }),
                    deadline,
                )
                .map_err(classify_cdp_err)?;
        }

        if let Some(error_text) = nav_res.get("errorText").and_then(|v| v.as_str()) {
            return Err(BrowserAttachError::WrongTarget(format!(
                "navigation to '{target_url}' failed: {error_text}"
            )));
        }

        cdp.wait_for_event("Page.loadEventFired", deadline)
            .map_err(classify_cdp_err)?;

        let doc = cdp
            .send_command(
                "DOM.getDocument",
                serde_json::json!({ "depth": 0 }),
                deadline,
            )
            .map_err(classify_cdp_err)?;
        let actual_url = doc
            .pointer("/root/documentURL")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let (_, actual_port, _) = crate::workspace::profile::validate_loopback_http_url(actual_url)
            .map_err(|_| {
                BrowserAttachError::WrongTarget(format!(
                    "target URL mismatch: expected port {expected_port}, got '{actual_url}'"
                ))
            })?;
        if actual_port != expected_port {
            return Err(BrowserAttachError::WrongTarget(format!(
                "target port mismatch: expected {expected_port}, got {actual_port}"
            )));
        }

        let frame_tree = cdp
            .send_command("Page.getFrameTree", serde_json::json!({}), deadline)
            .map_err(classify_cdp_err)?;
        let main_frame_id = frame_tree
            .pointer("/frameTree/frame/id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                BrowserAttachError::Protocol(
                    "missing main frameId in Page.getFrameTree".to_string(),
                )
            })?
            .to_string();

        self.current_frame_id = Some(main_frame_id);
        self.observation_revision += 1;
        Ok(())
    }

    pub(crate) fn enable_network_and_console(&mut self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        if let Ok(cdp) = self.cdp_mut() {
            enable_cdp_telemetry(cdp, deadline);
        }
    }

    pub(crate) fn collect_network_and_console(
        &mut self,
        poll_timeout: Duration,
    ) -> (serde_json::Value, serde_json::Value) {
        if let Ok(cdp) = self.cdp_mut() {
            collect_cdp_telemetry(cdp, poll_timeout)
        } else {
            (
                serde_json::json!({"total_requests":0,"failed_requests":0,"http_4xx":0,"http_5xx":0,"requests":[]}),
                serde_json::json!({"errors":0,"warnings":0,"exceptions":0,"items":[]}),
            )
        }
    }

    /// Terminates the owned Chrome process tree, verifies port closure, and removes the disposable profile.
    pub fn close(mut self) -> BrowserCleanupReport {
        self.cleanup_internal()
    }

    fn cleanup_internal(&mut self) -> BrowserCleanupReport {
        if self.cleaned_up {
            return BrowserCleanupReport {
                pid: self.pid,
                process_start_time_100ns: self.start_id,
                process_terminated: !runtime::is_owned_process_alive(self.pid, self.start_id),
                debug_port_closed: self.debug_port == 0 || is_loopback_port_closed(self.debug_port),
                profile_removed: !self.profile_dir.exists(),
            };
        }
        self.cleaned_up = true;

        let graceful_exit = if let Some(mut cdp) = self.cdp.take() {
            // Give Chrome a chance to shut down its own subprocesses and release profile files.
            let _ = cdp.send_command(
                "Browser.close",
                serde_json::json!({}),
                Instant::now() + Duration::from_millis(1_500),
            );
            cdp.close();
            self.child
                .as_mut()
                .is_some_and(|child| wait_for_child_exit(child, Duration::from_millis(1_500)))
        } else {
            false
        };

        let process_terminated = if graceful_exit {
            true
        } else if let Some(child) = self.child.as_mut() {
            if matches!(child.try_wait(), Ok(Some(_))) {
                true
            } else {
                runtime::terminate_owned_tree(child, self.pid, self.start_id)
                    || wait_for_child_exit(child, Duration::from_millis(1_500))
            }
        } else {
            runtime::terminate_pid_tree_with_identity(self.pid, self.start_id)
        };

        // Let Chrome's terminating processes release their socket before removing the profile.
        // Use the existing profile retry window for both resources rather than sampling the port once.
        let (mut debug_port_closed, mut profile_removed) =
            release_browser_resources(self.debug_port, &self.profile_dir);
        if (!debug_port_closed || !profile_removed)
            && graceful_exit
            && runtime::terminate_pid_tree_with_identity(self.pid, self.start_id)
        {
            (debug_port_closed, profile_removed) =
                release_browser_resources(self.debug_port, &self.profile_dir);
        }
        let process_terminated = process_terminated
            || self
                .child
                .as_mut()
                .is_some_and(|child| matches!(child.try_wait(), Ok(Some(_))));

        BrowserCleanupReport {
            pid: self.pid,
            process_start_time_100ns: self.start_id,
            process_terminated,
            debug_port_closed,
            profile_removed,
        }
    }
}

fn wait_for_child_exit(child: &mut Child, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(15)),
            _ => return false,
        }
    }
}

impl Drop for OwnedBrowser {
    fn drop(&mut self) {
        if !self.cleaned_up {
            let _ = self.cleanup_internal();
        }
    }
}

pub(crate) fn classify_cdp_err(msg: String) -> BrowserAttachError {
    if msg.contains("timed out") {
        BrowserAttachError::Timeout(msg)
    } else {
        BrowserAttachError::Protocol(msg)
    }
}

fn wait_for_devtools_active_port(
    child: &mut Child,
    active_port_path: &Path,
    deadline: Instant,
) -> Result<u16, String> {
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!(
                "Chrome exited prematurely with code {:?} before writing DevToolsActivePort",
                status.code()
            ));
        }

        if let Ok(raw) = fs::read_to_string(active_port_path) {
            let mut lines = raw.lines();
            if let (Some(port_line), Some(ws_path)) = (lines.next(), lines.next())
                && let Ok(port) = port_line.trim().parse::<u16>()
                && port > 0
                && ws_path.trim().starts_with("/devtools/")
            {
                return Ok(port);
            }
        }

        let now = Instant::now();
        if now >= deadline {
            return Err("timed out waiting for Chrome DevToolsActivePort".to_string());
        }
        let sleep_for = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(POLL_INTERVAL_MS));
        thread::sleep(sleep_for);
    }
}

fn select_page_ws_url(body: &str, expected_port: u16) -> Result<Option<String>, String> {
    let Ok(targets) = serde_json::from_str::<Vec<Value>>(body) else {
        return Ok(None);
    };
    for target in targets {
        let target_type = target.get("type").and_then(|v| v.as_str());
        let ws_url = target.get("webSocketDebuggerUrl").and_then(|v| v.as_str());
        if target_type == Some("page")
            && let Some(url) = ws_url
        {
            let (ws_addr, _) = cdp::validate_loopback_ws_url(url)?;
            if ws_addr.port() != expected_port {
                return Err(format!(
                    "discovered CDP page WebSocket port {} does not match DevToolsActivePort {expected_port}",
                    ws_addr.port()
                ));
            }
            return Ok(Some(url.to_string()));
        }
    }
    Ok(None)
}

pub(crate) fn select_matching_page_ws_url(
    body: &str,
    expected_port: u16,
    expected_url_prefix: &str,
    expected_title: &str,
) -> Result<Option<String>, String> {
    let Ok(targets) = serde_json::from_str::<Vec<Value>>(body) else {
        return Ok(None);
    };
    let mut matched_urls = Vec::new();
    for target in targets {
        if target.get("type").and_then(|v| v.as_str()) != Some("page") {
            continue;
        }
        let target_url = target.get("url").and_then(|v| v.as_str()).unwrap_or("");
        let target_title = target.get("title").and_then(|v| v.as_str()).unwrap_or("");
        let prefix_matches = target_url == expected_url_prefix
            || (expected_url_prefix.ends_with('/') && target_url.starts_with(expected_url_prefix))
            || target_url
                .strip_prefix(expected_url_prefix)
                .is_some_and(|rest| rest.starts_with(['/', '?', '#']));
        if !prefix_matches {
            continue;
        }
        if !expected_title.is_empty() && target_title != expected_title {
            continue;
        }
        if let Some(ws_url) = target.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) {
            let (ws_addr, _) = cdp::validate_loopback_ws_url(ws_url)?;
            if ws_addr.port() != expected_port {
                return Err(format!(
                    "discovered WebView2 CDP port {} does not match expected port {expected_port}",
                    ws_addr.port()
                ));
            }
            matched_urls.push(ws_url.to_string());
        }
    }
    match matched_urls.len() {
        0 => Ok(None),
        1 => Ok(Some(matched_urls.remove(0))),
        n => Err(format!(
            "ambiguous WebView2 CDP targets ({n} matched '{expected_url_prefix}')"
        )),
    }
}

pub(crate) fn attach_webview2_cdp(
    port: u16,
    expected_url_prefix: &str,
    expected_title: &str,
    deadline: Instant,
) -> Result<CdpClient, String> {
    let addr: SocketAddr = format!("127.0.0.1:{port}")
        .parse()
        .map_err(|err| format!("invalid loopback address: {err}"))?;

    let ws_url = loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(format!(
                "timed out discovering WebView2 CDP target '{expected_url_prefix}' on 127.0.0.1:{port}"
            ));
        }
        let io_budget = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(HTTP_IO_TIMEOUT_MS));
        if let Ok(body) = http_get_loopback(addr, port, "/json/list", io_budget)
            && let Some(url) =
                select_matching_page_ws_url(&body, port, expected_url_prefix, expected_title)?
        {
            break url;
        }
        let sleep_for = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(POLL_INTERVAL_MS));
        if !sleep_for.is_zero() {
            thread::sleep(sleep_for);
        }
    };

    let remaining = deadline.saturating_duration_since(Instant::now());
    let mut cdp = CdpClient::connect(&ws_url, remaining)?;
    cdp.send_command("Page.enable", serde_json::json!({}), deadline)?;
    cdp.send_command("DOM.enable", serde_json::json!({}), deadline)?;
    cdp.send_command("Runtime.enable", serde_json::json!({}), deadline)?;
    Ok(cdp)
}

fn discover_page_ws_url(port: u16, deadline: Instant) -> Result<String, String> {
    let addr: SocketAddr = format!("127.0.0.1:{port}")
        .parse()
        .map_err(|err| format!("invalid loopback address: {err}"))?;

    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(format!(
                "timed out discovering CDP page target on 127.0.0.1:{port}"
            ));
        }

        let io_budget = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(HTTP_IO_TIMEOUT_MS));

        if let Ok(body) = http_get_loopback(addr, port, "/json/list", io_budget)
            && let Some(url) = select_page_ws_url(&body, port)?
        {
            return Ok(url);
        }

        let sleep_for = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(POLL_INTERVAL_MS));
        if !sleep_for.is_zero() {
            thread::sleep(sleep_for);
        }
    }
}

fn http_get_loopback(
    addr: SocketAddr,
    port: u16,
    path: &str,
    timeout: Duration,
) -> Result<String, String> {
    if timeout.is_zero() {
        return Err("HTTP timeout budget exhausted".to_string());
    }
    let deadline = Instant::now() + timeout;
    let mut stream = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|err| format!("failed to connect to {addr}: {err}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(req.as_bytes())
        .map_err(|err| format!("failed writing HTTP request: {err}"))?;

    let mut buf = Vec::new();
    let mut tmp = [0_u8; 4096];
    let header_end = loop {
        if buf.len() >= MAX_HTTP_RESPONSE_BYTES {
            return Err("HTTP response headers exceeded limit".to_string());
        }
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| "HTTP response headers timed out".to_string())?;
        let _ = stream.set_read_timeout(Some(remaining));
        let n = stream
            .read(&mut tmp)
            .map_err(|err| format!("failed reading HTTP headers: {err}"))?;
        if n == 0 {
            break None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break Some(pos);
        }
    };

    let Some(header_end) = header_end else {
        return Err("malformed HTTP response from Chrome DevTools".to_string());
    };
    let head = String::from_utf8_lossy(&buf[..header_end]);
    let status_line = head.lines().next().unwrap_or("");
    if !status_line.starts_with("HTTP/1.") || !status_line.contains(" 200") {
        return Err(format!("unexpected HTTP status '{status_line}'"));
    }

    let content_length = head.lines().find_map(|line| {
        let (name, val) = line.split_once(':')?;
        if name.trim().eq_ignore_ascii_case("content-length") {
            val.trim().parse::<usize>().ok()
        } else {
            None
        }
    });

    let body_start = header_end + 4;
    if let Some(expected_len) = content_length {
        if expected_len > MAX_HTTP_RESPONSE_BYTES {
            return Err("HTTP response body exceeded limit".to_string());
        }
        let needed = body_start + expected_len;
        while buf.len() < needed {
            let n = stream
                .read(&mut tmp)
                .map_err(|err| format!("failed reading HTTP body: {err}"))?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        let end = needed.min(buf.len());
        return Ok(String::from_utf8_lossy(&buf[body_start..end]).into_owned());
    }

    while buf.len() < MAX_HTTP_RESPONSE_BYTES {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                break;
            }
            Err(err) => return Err(format!("failed reading HTTP body: {err}")),
        }
    }
    Ok(String::from_utf8_lossy(&buf[body_start..]).into_owned())
}

fn is_loopback_port_closed(port: u16) -> bool {
    // A TCP connect to a closed port can take seconds to return ConnectionRefused on Windows.
    // Binding the same loopback address verifies that the listener has released it immediately.
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok()
}

pub(crate) fn remove_profile_dir_with_retry(profile_dir: &Path) -> bool {
    release_browser_resources(0, profile_dir).1
}

fn release_browser_resources(debug_port: u16, profile_dir: &Path) -> (bool, bool) {
    let mut port_closed = debug_port == 0;
    let mut profile_removed = matches!(profile_dir.try_exists(), Ok(false));
    for _ in 0..PROFILE_CLEANUP_RETRIES {
        port_closed = port_closed || is_loopback_port_closed(debug_port);
        if port_closed && !profile_removed {
            let _ = fs::remove_dir_all(profile_dir);
            profile_removed = matches!(profile_dir.try_exists(), Ok(false));
        }
        if port_closed && profile_removed {
            break;
        }
        thread::sleep(Duration::from_millis(PROFILE_CLEANUP_RETRY_MS));
    }
    (port_closed, profile_removed)
}

pub(crate) fn capture_cdp_png(
    cdp: &mut CdpClient,
    path: &Path,
    timeout: Duration,
) -> Result<bool, String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let deadline = Instant::now() + timeout;
    let eval = cdp.send_command(
            "Runtime.evaluate",
            serde_json::json!({
                "expression": "[...document.querySelectorAll('input[type=password]')].every(e => !e.value)",
                "returnByValue": true
            }),
            deadline,
        )?;
    if eval.pointer("/result/value").and_then(|v| v.as_bool()) != Some(true) {
        return Ok(false);
    }
    let image = cdp.send_command(
        "Page.captureScreenshot",
        serde_json::json!({"format":"png","captureBeyondViewport":false,"fromSurface":true}),
        deadline,
    )?;
    let data = image["data"]
        .as_str()
        .filter(|v| v.len() <= 2_000_000)
        .ok_or("Captured screenshot was empty or too large.")?;
    let bytes = STANDARD.decode(data).map_err(|e| e.to_string())?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("Invalid PNG screenshot bytes.".into());
    }
    crate::cli::write_atomic_bytes(path, &bytes)?;
    Ok(true)
}

pub(crate) fn enable_cdp_telemetry(cdp: &mut CdpClient, deadline: Instant) {
    let _ = cdp.send_command("Network.enable", serde_json::json!({}), deadline);
    let _ = cdp.send_command("Runtime.enable", serde_json::json!({}), deadline);
    let _ = cdp.send_command("Log.enable", serde_json::json!({}), deadline);
}

pub(crate) fn collect_cdp_telemetry(
    cdp: &mut CdpClient,
    poll_timeout: Duration,
) -> (serde_json::Value, serde_json::Value) {
    let events = cdp.drain_events(poll_timeout);
    summarize_cdp_telemetry(&events)
}

fn summarize_cdp_telemetry(events: &[cdp::CdpEvent]) -> (serde_json::Value, serde_json::Value) {
    #[derive(Default)]
    struct Request {
        method: Option<String>,
        url: Option<String>,
        started: Option<f64>,
        wall_started: Option<f64>,
        row: Option<usize>,
    }
    let mut active = std::collections::HashMap::<&str, Request>::new();
    let mut requests = Vec::new();
    let mut total_requests = 0usize;
    let mut http_4xx = 0usize;
    let mut http_5xx = 0usize;
    let mut failed_requests = 0usize;

    let mut console_items = Vec::new();
    let mut errors = 0usize;
    let mut warnings = 0usize;
    let mut exceptions = 0usize;

    for ev in events {
        let id = ev.params["requestId"].as_str();
        match ev.method.as_str() {
            "Network.requestWillBeSent" => {
                if let Some(id) = id {
                    active.insert(
                        id,
                        Request {
                            method: ev
                                .params
                                .pointer("/request/method")
                                .and_then(serde_json::Value::as_str)
                                .map(str::to_owned),
                            url: ev
                                .params
                                .pointer("/request/url")
                                .and_then(serde_json::Value::as_str)
                                .map(telemetry_url),
                            started: ev.params["timestamp"].as_f64(),
                            wall_started: ev.params["wallTime"].as_f64(),
                            row: None,
                        },
                    );
                }
            }
            "Network.responseReceived" => {
                total_requests += 1;
                let resp = &ev.params["response"];
                let url = resp["url"].as_str().unwrap_or_default();
                let transport = if url.starts_with("http://ipc.localhost/")
                    || url.starts_with("https://ipc.localhost/")
                    || url.starts_with("ipc://")
                {
                    "webview_ipc_bridge"
                } else if url.starts_with("http://") || url.starts_with("https://") {
                    "http"
                } else {
                    "browser_resource"
                };
                let status = resp["status"].as_u64().unwrap_or(0);
                let resource_type = ev.params["type"].as_str().unwrap_or("");
                let req_id = resp
                    .pointer("/headers/x-request-id")
                    .or_else(|| resp.pointer("/headers/X-Request-Id"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_owned());
                if (400..500).contains(&status) {
                    http_4xx += 1;
                } else if status >= 500 {
                    http_5xx += 1;
                    failed_requests += 1;
                }
                if requests.len() < 40
                    && (status >= 400 || resource_type == "XHR" || resource_type == "Fetch")
                {
                    let mut request = id.and_then(|id| active.get_mut(id));
                    if let Some(request) = request.as_mut() {
                        request.row = Some(requests.len());
                    }
                    let method = request
                        .as_ref()
                        .and_then(|request| request.method.as_deref());
                    let start = request.as_ref().and_then(|request| request.started);
                    let wall_start = request.as_ref().and_then(|request| request.wall_started);
                    let ttfb = (transport == "http")
                        .then(|| resp.pointer("/timing/receiveHeadersStart")?.as_f64())
                        .flatten()
                        .filter(|milliseconds| *milliseconds >= 0.0);
                    requests.push(serde_json::json!({
                        "url": telemetry_url(url),
                        "transport": transport,
                        "method": method,
                        "cdp_request_id": id,
                        "started_monotonic_s": start,
                        "started_epoch_ms": wall_start.map(|seconds| seconds * 1_000.0),
                        "ttfb_ms": ttfb,
                        "status": status,
                        "cached": resp["fromDiskCache"].as_bool() == Some(true)
                            || resp["fromPrefetchCache"].as_bool() == Some(true),
                        "resource_type": resource_type,
                        "request_id": req_id,
                        "failed": status >= 500,
                    }));
                }
            }
            "Network.loadingFinished" => {
                if let Some(request) = id.and_then(|id| active.remove(id))
                    && let Some(row) = request.row
                {
                    let end = ev.params["timestamp"].as_f64();
                    requests[row]["ended_monotonic_s"] = serde_json::json!(end);
                    requests[row]["duration_ms"] =
                        serde_json::json!(request_duration_ms(request.started, end));
                    requests[row]["encoded_bytes"] = ev.params["encodedDataLength"].clone();
                }
            }
            "Network.loadingFailed" => {
                let request = id.and_then(|id| active.remove(id)).unwrap_or_default();
                if ev.params["canceled"].as_bool() != Some(true) {
                    failed_requests += 1;
                    let error_text = ev.params["errorText"].as_str().unwrap_or("loading failed");
                    let end = ev.params["timestamp"].as_f64();
                    let update = |row: &mut serde_json::Value| {
                        row["ended_monotonic_s"] = serde_json::json!(end);
                        row["duration_ms"] =
                            serde_json::json!(request_duration_ms(request.started, end));
                        row["error"] = serde_json::json!(crate::ai::scrub_secret(error_text, None));
                        row["timed_out"] = serde_json::json!(error_text == "net::ERR_TIMED_OUT");
                        row["failed"] = serde_json::json!(true);
                    };
                    if let Some(row) = request.row {
                        update(&mut requests[row]);
                    } else if requests.len() < 40 {
                        let mut row = serde_json::json!({
                            "url": request.url,
                            "method": request.method,
                            "cdp_request_id": id,
                            "started_monotonic_s": request.started,
                            "started_epoch_ms": request.wall_started.map(|seconds| seconds * 1_000.0),
                            "status": 0
                        });
                        update(&mut row);
                        requests.push(row);
                    }
                }
            }
            "Runtime.consoleAPICalled" => {
                let kind = ev.params["type"].as_str().unwrap_or("");
                if matches!(kind, "error" | "warning") {
                    if kind == "error" {
                        errors += 1;
                    } else {
                        warnings += 1;
                    }
                    let joined: String = ev.params["args"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|arg| {
                            arg["value"]
                                .as_str()
                                .or_else(|| arg["description"].as_str())
                        })
                        .collect::<Vec<_>>()
                        .join(" ");
                    let msg = crate::ai::scrub_secret(
                        &joined.chars().take(320).collect::<String>(),
                        None,
                    );
                    if !msg.is_empty() && console_items.len() < 40 {
                        console_items.push(serde_json::json!({
                            "level": kind,
                            "source": "console",
                            "message": msg,
                        }));
                    }
                }
            }
            "Log.entryAdded" => {
                let entry = &ev.params["entry"];
                let level = entry["level"].as_str().unwrap_or("");
                if matches!(level, "error" | "warning") {
                    if level == "error" {
                        errors += 1;
                    } else {
                        warnings += 1;
                    }
                    let msg = crate::ai::scrub_secret(
                        &entry["text"]
                            .as_str()
                            .unwrap_or_default()
                            .chars()
                            .take(320)
                            .collect::<String>(),
                        None,
                    );
                    if !msg.is_empty() && console_items.len() < 40 {
                        console_items.push(serde_json::json!({
                            "level": level,
                            "source": entry["source"].as_str().unwrap_or("browser"),
                            "message": msg,
                        }));
                    }
                }
            }
            "Runtime.exceptionThrown" => {
                exceptions += 1;
                errors += 1;
                let details = &ev.params["exceptionDetails"];
                let text = details
                    .pointer("/exception/description")
                    .or_else(|| details.get("text"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Uncaught page exception");
                let msg =
                    crate::ai::scrub_secret(&text.chars().take(320).collect::<String>(), None);
                if console_items.len() < 40 {
                    console_items.push(serde_json::json!({
                        "level": "exception",
                        "source": "runtime",
                        "message": msg,
                    }));
                }
            }
            _ => {}
        }
    }

    let timings = summarize_network_timings(&requests);
    (
        serde_json::json!({
            "total_requests": total_requests,
            "failed_requests": failed_requests,
            "http_4xx": http_4xx,
            "http_5xx": http_5xx,
            "requests": requests,
            "timings": timings,
        }),
        serde_json::json!({
            "errors": errors,
            "warnings": warnings,
            "exceptions": exceptions,
            "items": console_items,
        }),
    )
}

fn summarize_network_timings(requests: &[serde_json::Value]) -> Vec<serde_json::Value> {
    let mut groups = std::collections::BTreeMap::<_, Vec<f64>>::new();
    for request in requests {
        if let (Some(url), Some(duration)) =
            (request["url"].as_str(), request["duration_ms"].as_f64())
        {
            let key = (
                request["transport"].as_str().unwrap_or("unknown"),
                request["method"].as_str().unwrap_or(""),
                url,
            );
            groups.entry(key).or_default().push(duration);
        }
    }
    groups
        .into_iter()
        .map(|((transport, method, url), mut values)| {
            values.sort_unstable_by(f64::total_cmp);
            let n = values.len();
            let median = (values[(n - 1) / 2] + values[n / 2]) / 2.0;
            serde_json::json!({
                "transport": transport, "method": method, "url": url,
                "count": n, "min_ms": values[0], "median_ms": median, "max_ms": values[n - 1],
                "p95_ms": (n >= 20).then(|| values[(95 * n).div_ceil(100) - 1]),
            })
        })
        .collect()
}

fn telemetry_url(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    crate::ai::scrub_secret(path, None)
}

fn request_duration_ms(start: Option<f64>, end: Option<f64>) -> Option<f64> {
    let elapsed = (end? - start?) * 1_000.0;
    (elapsed.is_finite() && elapsed >= 0.0).then_some(elapsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, BufRead, BufReader};

    pub(super) fn read_fixture_request(stream: &mut TcpStream) -> io::Result<String> {
        stream.set_read_timeout(Some(Duration::from_millis(500)))?;
        // Chrome can split request headers across packets. Closing with unread request data
        // can reset the connection before the client receives the fixture response.
        let mut reader = BufReader::new(stream.take(16 * 1024));
        let mut request = String::new();
        reader.read_line(&mut request)?;
        let mut line = String::new();
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "incomplete fixture request headers",
                ));
            }
            if line == "\r\n" {
                return Ok(request);
            }
        }
    }

    #[test]
    fn cleanup_waits_for_the_debug_listener_before_removing_the_profile() {
        let root = resolve_browser_data_root().expect("approved browser directory");
        let profile = root.join(next_browser_run_id());
        fs::create_dir_all(&root).unwrap();
        fs::create_dir(&profile).unwrap();
        fs::write(profile.join("test-marker"), b"owned profile").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(!is_loopback_port_closed(port));
        let marker = profile.join("test-marker");
        let server = thread::spawn(move || {
            thread::sleep(Duration::from_millis(125));
            assert!(marker.is_file(), "the listener is still open");
            drop(listener);
        });
        assert_eq!(release_browser_resources(port, &profile), (true, true));
        server.join().unwrap();
        assert!(!profile.exists());
    }

    #[test]
    fn rejects_unapproved_timeout_and_url_mismatch() {
        assert!(validate_browser_timeout_ms(0).is_err());
        assert!(validate_browser_timeout_ms(MAX_BROWSER_TIMEOUT_MS + 1).is_err());
        assert!(validate_browser_timeout_ms(DEFAULT_BROWSER_TIMEOUT_MS).is_ok());

        assert!(
            validate_approved_fixture_url("http://127.0.0.1:4173/", "http://127.0.0.1:4173/")
                .is_ok()
        );
        assert!(
            validate_approved_fixture_url("https://example.com/", "http://127.0.0.1:4173/")
                .is_err()
        );
        assert!(
            validate_approved_fixture_url("http://127.0.0.1:4173/other", "http://127.0.0.1:4173/")
                .is_err()
        );
        assert!(
            validate_approved_fixture_url("https://example.com/", "https://example.com/").is_err()
        );
        assert!(validate_loopback_root_url("http://127.0.0.1:4173/").is_ok());
        assert!(validate_loopback_root_url("http://127.0.0.1:4173@evil.com/").is_err());
        assert!(validate_loopback_root_url("http://user@127.0.0.1:4173/").is_err());
        assert!(validate_loopback_root_url("http://127.0.0.1:4173/path").is_err());
        assert!(validate_loopback_root_url("http://127.0.0.1:4173?q=1").is_err());
        assert!(validate_loopback_root_url("http://127.0.0.1:0/").is_err());
        assert!(validate_loopback_root_url("http://127.0.0.1:+4173/").is_err());
        assert!(
            run_browser_smoke_for_url("http://127.0.0.1:4173@evil.com/", Duration::from_secs(1))
                .is_err()
        );
    }

    #[test]
    fn chrome_launch_args_pin_loopback_debug_address() {
        let args = chrome_launch_args(Path::new(r"C:\temp\profile"));
        assert!(args.contains(&"--remote-debugging-address=127.0.0.1".to_string()));
        assert!(args.contains(&"--remote-debugging-port=0".to_string()));
    }

    #[test]
    fn rejects_discovered_page_ws_port_mismatch() {
        let body =
            r#"[{"type":"page","webSocketDebuggerUrl":"ws://127.0.0.1:9999/devtools/page/1"}]"#;
        let err = select_page_ws_url(body, 9222).expect_err("port mismatch must fail");
        assert!(err.contains("does not match DevToolsActivePort"));

        let ok_body =
            r#"[{"type":"page","webSocketDebuggerUrl":"ws://127.0.0.1:9222/devtools/page/1"}]"#;
        assert_eq!(
            select_page_ws_url(ok_body, 9222).expect("matching port"),
            Some("ws://127.0.0.1:9222/devtools/page/1".to_string())
        );
    }

    #[test]
    fn real_chrome_wrong_target_missing_marker_times_out_and_cleans_up() {
        use std::sync::Arc;
        use std::sync::atomic::AtomicBool;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral HTTP server");
        listener.set_nonblocking(true).expect("set nonblocking");
        let port = listener.local_addr().unwrap().port();
        let url = format!("http://127.0.0.1:{port}/");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);

        let server = thread::spawn(move || {
            while !stop_srv.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        if read_fixture_request(&mut stream).is_err() {
                            continue;
                        }
                        let body =
                            "<!doctype html><html><body><main>No marker</main></body></html>";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(resp.as_bytes());
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        let data_root = resolve_browser_data_root().expect("approved browser directory");
        fs::create_dir_all(&data_root).unwrap();
        let profile = data_root.join(format!("{}-missing-marker", next_browser_run_id()));
        let mut browser = OwnedBrowser::launch(&profile, Duration::from_secs(10))
            .expect("Chrome connects before the fixture deadline starts");
        let attach = browser.attach_and_verify_fixture(&url, Duration::from_secs(3));
        let cleanup = browser.close();

        stop.store(true, Ordering::Relaxed);
        let _ = server.join();

        assert!(
            matches!(&attach, Err(BrowserAttachError::Timeout(message)) if message.contains("DOM-ready marker")),
            "{attach:?}"
        );
        assert!(cleanup.is_complete(), "{cleanup:?}");
        assert!(!runtime::is_owned_process_alive(
            cleanup.pid,
            cleanup.process_start_time_100ns
        ));
        assert!(!profile.exists());
    }

    #[test]
    fn real_chrome_redirect_to_wrong_path_reports_wrong_target_and_cleans_up() {
        use std::sync::Arc;
        use std::sync::atomic::AtomicBool;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral HTTP server");
        listener.set_nonblocking(true).expect("set nonblocking");
        let port = listener.local_addr().unwrap().port();
        let url = format!("http://127.0.0.1:{port}/");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);

        let server = thread::spawn(move || {
            while !stop_srv.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let Ok(req) = read_fixture_request(&mut stream) else {
                            continue;
                        };
                        let resp = if req.starts_with("GET / ") {
                            format!(
                                "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/wrong\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            )
                        } else {
                            let body = "<!doctype html><html><body><main data-testid=\"app-ready\">Wrong</main></body></html>";
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                        };
                        let _ = stream.write_all(resp.as_bytes());
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        let report = run_browser_smoke_for_url(&url, Duration::from_millis(8_000))
            .expect("smoke returns report");

        stop.store(true, Ordering::Relaxed);
        let _ = server.join();

        assert_eq!(report.status, BrowserSmokeStatus::WrongTarget);
        assert!(!report.dom_ready_verified);
        assert!(report.cleanup_confirmed);
        assert!(report.profile_removed);
        assert!(report.debug_port_closed);

        let pid = report.browser_pid.expect("Chrome PID recorded");
        assert!(!runtime::is_owned_process_alive(
            pid,
            report.process_start_time_100ns
        ));
        assert!(!Path::new(&report.profile_dir).exists());
    }

    #[test]
    fn owned_browser_drop_guard_cleans_up_chrome_and_profile() {
        let data_root = resolve_browser_data_root().expect("browser data root");
        fs::create_dir_all(&data_root).expect("create browser data root");
        let profile_dir = data_root.join(format!("{}-drop-test", next_browser_run_id()));

        let browser =
            OwnedBrowser::launch(&profile_dir, Duration::from_secs(10)).expect("launch Chrome");
        let pid = browser.pid();
        let start_id = browser.process_start_time_100ns();
        let debug_port = browser.debug_port();
        assert!(profile_dir.is_dir());
        assert!(runtime::is_owned_process_alive(pid, start_id));

        drop(browser);

        assert!(!runtime::is_owned_process_alive(pid, start_id));
        assert!(is_loopback_port_closed(debug_port));
        assert!(!profile_dir.exists());
    }

    #[test]
    fn summarizes_cdp_network_and_console_events() {
        let events = vec![
            cdp::CdpEvent {
                method: "Network.requestWillBeSent".into(),
                params: serde_json::json!({
                    "requestId":"42.1","timestamp":1.0,"wallTime":1700000000.0,
                    "request":{"method":"POST","url":"http://127.0.0.1:8000/api/orders?fixture_secret=never-store"}
                }),
            },
            cdp::CdpEvent {
                method: "Network.responseReceived".into(),
                params: serde_json::json!({
                    "requestId":"42.1",
                    "type": "Fetch",
                    "response": {
                        "url": "http://127.0.0.1:8000/api/orders?fixture_secret=never-store",
                        "status": 500,
                        "timing":{"receiveHeadersStart":108.0},
                        "headers": {"x-request-id": "req-99"}
                    }
                }),
            },
            cdp::CdpEvent {
                method: "Network.loadingFinished".into(),
                params: serde_json::json!({"requestId":"42.1","timestamp":1.125,"encodedDataLength":1024}),
            },
            cdp::CdpEvent {
                method: "Runtime.consoleAPICalled".into(),
                params: serde_json::json!({
                    "type": "error",
                    "args": [{"value": "Uncaught TypeError: order failed"}]
                }),
            },
            cdp::CdpEvent {
                method: "Runtime.exceptionThrown".into(),
                params: serde_json::json!({
                    "exceptionDetails": {"text": "ReferenceError: x is not defined"}
                }),
            },
        ];
        let (network, console) = summarize_cdp_telemetry(&events);
        assert_eq!(network["requests"][0]["duration_ms"], 125.0);
        assert_eq!(network["requests"][0]["ttfb_ms"], 108.0);
        assert_eq!(network["requests"][0]["encoded_bytes"], 1024);
        assert_eq!(
            network["requests"][0]["url"],
            "http://127.0.0.1:8000/api/orders"
        );
        assert_eq!(network["timings"][0]["count"], 1);
        assert!(network["timings"][0]["p95_ms"].is_null());
        assert_eq!(network["total_requests"], 1);
        assert_eq!(network["http_5xx"], 1);
        assert_eq!(network["failed_requests"], 1);
        assert_eq!(console["errors"], 2);
        assert_eq!(console["exceptions"], 1);
    }

    #[test]
    fn chromium_measures_delayed_successful_transport_with_application_error() {
        const DELAY: Duration = Duration::from_millis(250);
        let listener =
            TcpListener::bind("127.0.0.1:0").expect("bind synthetic delayed HTTP target");
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let server = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(18);
            while Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let Ok(request) = read_fixture_request(&mut stream) else {
                            continue;
                        };
                        let slow = request.starts_with("GET /delayed ");
                        let (content_type, body) = if slow {
                            thread::sleep(DELAY);
                            (
                                "application/json",
                                r#"{"success":false,"message":"synthetic application rejection"}"#,
                            )
                        } else {
                            (
                                "text/html",
                                "<!doctype html><title>Local timing fixture</title>",
                            )
                        };
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        if stream.write_all(response.as_bytes()).is_ok() && slow {
                            return;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(_) => return,
                }
            }
        });
        let data = resolve_browser_data_root().expect("approved browser directory");
        fs::create_dir_all(&data).unwrap();
        let profile = data.join(format!("{}-timing", next_browser_run_id()));
        let mut browser = OwnedBrowser::launch(&profile, Duration::from_secs(10)).unwrap();
        browser.enable_network_and_console(Duration::from_secs(2));
        browser
            .navigate_loopback(&origin, Duration::from_secs(4))
            .unwrap();
        let result = browser.cdp_mut().unwrap().send_command(
            "Runtime.evaluate",
            serde_json::json!({
                "expression":"(async () => { const response = await fetch('/delayed'); return {status: response.status, success: (await response.json()).success}; })()",
                "awaitPromise":true,"returnByValue":true
            }),
            Instant::now() + Duration::from_secs(5),
        ).unwrap();
        assert_eq!(
            result.pointer("/result/value"),
            Some(&serde_json::json!({"status":200,"success":false})),
            "{result}"
        );
        let (network, _) = browser.collect_network_and_console(Duration::from_millis(250));
        let request = network["requests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| {
                entry["url"]
                    .as_str()
                    .is_some_and(|url| url.ends_with("/delayed"))
            })
            .expect("delayed request appeared in real browser telemetry");
        assert_eq!(request["transport"], "http");
        assert_eq!(request["status"], 200);
        assert!(request["duration_ms"].as_f64().unwrap() >= DELAY.as_millis() as f64);
        assert!(request["ttfb_ms"].as_f64().unwrap() >= 240.0);
        assert!(browser.close().profile_removed);
        server.join().unwrap();
    }
}
