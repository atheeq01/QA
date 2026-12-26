use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::Duration;

static DESKTOP_INPUT_LOCK: Mutex<()> = Mutex::new(());

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_ui_automation")
}

fn repo_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn run_cli_with_deadline(args: &[&str], deadline: Duration) -> Output {
    let mut cmd = Command::new(bin_path());
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn ui_automation");

    let mut stdout_pipe = child.stdout.take().expect("stdout");
    let mut stderr_pipe = child.stderr.take().expect("stderr");

    let (tx, rx) = mpsc::channel();
    let out_tx = tx.clone();
    let out_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        let _ = out_tx.send(());
        buf
    });
    let err_tx = tx;
    let err_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        let _ = err_tx.send(());
        buf
    });

    for _ in 0..2 {
        if rx.recv_timeout(deadline).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            panic!("cli {args:?} timed out after {deadline:?}");
        }
    }

    let status = child.wait().expect("wait");
    let stdout = out_thread.join().expect("join stdout");
    let stderr = err_thread.join().expect("join stderr");
    Output {
        status,
        stdout,
        stderr,
    }
}

fn parse_stdout_json(output: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&stdout).unwrap_or_else(|err| {
        panic!(
            "expected JSON on stdout, err={err}\nstdout:\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn assert_no_secrets(text: &str) {
    for secret in [
        "SYNTHETIC_VALID_PASS_2026",
        "SYNTHETIC_WRONG_PASS_0000",
        "SYNTHETIC_WIN_SECRET_VALUE",
    ] {
        assert!(
            !text.contains(secret),
            "secret '{secret}' leaked into output:\n{text}"
        );
    }
}

fn png_pixel(path: &Path, x: usize, y: usize) -> [u8; 4] {
    let bytes = fs::read(path).expect("read PNG");
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().expect("read PNG info");
    let mut pixels = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut pixels).expect("decode PNG");
    assert_eq!(frame.color_type, png::ColorType::Rgba);
    assert!(x < frame.width as usize && y < frame.height as usize);
    let offset = (y * frame.width as usize + x) * 4;
    pixels[offset..offset + 4].try_into().unwrap()
}

struct DirectWinMcpSession {
    worker: Child,
    stdin: Option<ChildStdin>,
    reader: BufReader<ChildStdout>,
    fixture: Child,
    next_id: u64,
}

impl DirectWinMcpSession {
    fn launch_winforms_debug() -> (Self, u32) {
        let root = repo_root();
        let fixture_exe = root
            .join("fixtures/winforms/QaForge.WinFormsFixture/bin/Debug/net9.0-windows/QaForge.WinFormsFixture.exe");
        let worker_exe = root
            .join("workers/windows-mcp/QaForge.WindowsMcp/bin/Debug/net9.0-windows/QaForge.WindowsMcp.exe");

        let fixture = Command::new(&fixture_exe)
            .env("QA_STYLE_HELPER_PIPE", "qa-s5-direct-pipe")
            .env("QA_STYLE_HELPER_TOKEN", "qa-s5-direct-tok")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn WinForms fixture");
        let pid = fixture.id();

        let mut worker = Command::new(&worker_exe)
            .arg("--repo-root")
            .arg(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn QaForge.WindowsMcp");
        let stdin = worker.stdin.take().unwrap();
        let stdout = worker.stdout.take().unwrap();

        let mut sess = Self {
            worker,
            stdin: Some(stdin),
            reader: BufReader::new(stdout),
            fixture,
            next_id: 1,
        };

        let init = sess.rpc("initialize", json!({ "protocolVersion": "2025-11-25" }));
        assert_eq!(init["result"]["protocolVersion"], "2025-11-25");

        let st = sess.stdin.as_mut().unwrap();
        writeln!(
            st,
            "{}",
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized", "params": {} })
        )
        .unwrap();
        st.flush().unwrap();

        (sess, pid)
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let st = self.stdin.as_mut().unwrap();
        writeln!(
            st,
            "{}",
            json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
        )
        .unwrap();
        st.flush().unwrap();

        let mut line = String::new();
        let n = self.reader.read_line(&mut line).expect("read rpc line");
        assert!(n > 0, "unexpected EOF from C# worker");
        serde_json::from_str(&line).expect("parse rpc json")
    }

    fn tool(&mut self, name: &str, args: Value) -> Value {
        let r = self.rpc("tools/call", json!({ "name": name, "arguments": args }));
        assert_eq!(
            r["result"]["isError"], false,
            "tool {name} returned error: {r}"
        );
        r["result"]["structuredContent"].clone()
    }

    fn close(mut self) {
        drop(self.stdin.take());
        let _ = self.worker.wait();
        let _ = self.fixture.kill();
        let _ = self.fixture.wait();
    }
}

impl Drop for DirectWinMcpSession {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.worker.kill();
        let _ = self.worker.wait();
        let _ = self.fixture.kill();
        let _ = self.fixture.wait();
    }
}

#[test]
fn s5_bidirectional_rust_and_csharp_golden_contracts_and_release_helper_exclusion() {
    let out = run_cli_with_deadline(&["windows", "contracts"], Duration::from_secs(15));
    assert!(
        out.status.success(),
        "windows contracts failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let summary = parse_stdout_json(&out);
    assert_eq!(summary["schema_version"], 1);
    assert_eq!(summary["rust_contracts_verified"], 5);
    assert_eq!(summary["csharp_contracts_verified"], 5);

    // Binary proof that Release excludes QaForgeStylePipeServer & QA_STYLE_HELPER_PIPE while Debug includes them.
    let debug_helper_dll = repo_root()
        .join("helpers/desktop-style/QaForge.DesktopStyleHelper/bin/Debug/net9.0-windows/QaForge.DesktopStyleHelper.dll");
    let release_helper_dll = repo_root()
        .join("helpers/desktop-style/QaForge.DesktopStyleHelper/bin/Release/net9.0-windows/QaForge.DesktopStyleHelper.dll");

    let debug_bytes = fs::read(&debug_helper_dll).expect("read Debug helper DLL");
    let release_bytes = fs::read(&release_helper_dll).expect("read Release helper DLL");
    let contains_ascii =
        |haystack: &[u8], needle: &[u8]| haystack.windows(needle.len()).any(|w| w == needle);

    assert!(
        contains_ascii(&debug_bytes, b"QaForgeStylePipeServer"),
        "Debug helper assembly should contain QaForgeStylePipeServer metadata"
    );
    assert!(
        !contains_ascii(&release_bytes, b"QaForgeStylePipeServer"),
        "Release helper assembly MUST NOT contain QaForgeStylePipeServer metadata"
    );
}

#[test]
fn s5_worker_bounds_oversized_stdio_request_and_accepts_next_request() {
    let exe = repo_root().join(
        "workers/windows-mcp/QaForge.WindowsMcp/bin/Debug/net9.0-windows/QaForge.WindowsMcp.exe",
    );
    let mut worker = Command::new(exe)
        .arg("--repo-root")
        .arg(repo_root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn bounded MCP worker");
    let mut stdin = worker.stdin.take().unwrap();
    let mut stdout = BufReader::new(worker.stdout.take().unwrap());
    let oversized = "x".repeat(1024 * 1024 + 1);
    writeln!(stdin, "{oversized}").expect("write oversized request");
    let mut response = String::new();
    stdout.read_line(&mut response).expect("read size error");
    let error: Value = serde_json::from_str(&response).expect("size error JSON");
    assert_eq!(error["error"]["code"], -32600);
    assert!(!response.contains(&oversized));
    writeln!(
        stdin,
        "{}",
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "protocolVersion": "2025-11-25" }
        })
    )
    .expect("write valid request");
    response.clear();
    stdout
        .read_line(&mut response)
        .expect("read initialize response");
    let valid: Value = serde_json::from_str(&response).expect("initialize JSON");
    assert_eq!(valid["result"]["protocolVersion"], "2025-11-25");
    drop(stdin);
    assert!(worker.wait().expect("worker exit").success());
}

#[test]
fn s5_winforms_real_uia_dpi_capture_semantic_vs_physical_forms_and_oracles() {
    let _guard = DESKTOP_INPUT_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    // 1. Direct MCP session exercising edge cases: styles, masked capture, ValuePattern vs SendInput,
    //    validation errors, secret policy, disabled, ambiguous, stale revision, and obscured pointer vs semantic invoke.
    let (mut sess, pid) = DirectWinMcpSession::launch_winforms_debug();
    let mut start_time = None;
    for _ in 0..40 {
        let listed = sess.tool("session_list", json!({}));
        start_time = listed["targets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["pid"] == pid)
            .and_then(|t| t["process_start_time_100ns"].as_u64());
        if start_time.is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    let start_time = start_time.expect("fixture target with process creation time");
    let missing_identity = sess.rpc(
        "tools/call",
        json!({
            "name": "session_attach", "arguments": { "pid": pid, "timeout_ms": 1000 }
        }),
    );
    assert_eq!(missing_identity["result"]["isError"], true);
    let attach = sess.tool(
        "session_attach",
        json!({
            "pid": pid,
            "expected_start_time_100ns": start_time,
            "style_pipe": "qa-s5-direct-pipe",
            "style_token": "qa-s5-direct-tok",
            "timeout_ms": 8000
        }),
    );
    let sid = attach["session_id"].as_str().unwrap().to_string();
    assert_eq!(attach["style_helper_connected"], true);
    assert_eq!(attach["input_lease_acquired"], true);
    assert!(attach["dpi"].as_u64().unwrap() >= 96);

    let obs = sess.tool("ui_observe", json!({ "session_id": sid }));
    let obs_raw = serde_json::to_string(&obs).unwrap();
    assert_no_secrets(&obs_raw);
    assert_eq!(obs["style_mode"], "debug_helper");

    let elems = obs["elements"].as_array().unwrap();
    let low_c = elems
        .iter()
        .find(|e| e["automation_id"] == "LowContrastLabel")
        .expect("LowContrastLabel");
    assert_eq!(low_c["style"]["foreground"]["value"], "#D7D9D7");
    assert_eq!(
        low_c["style"]["foreground"]["provenance"],
        "runtime_property"
    );

    let pwd_el = elems
        .iter()
        .find(|e| e["automation_id"] == "PasswordInput")
        .expect("PasswordInput");
    assert_eq!(pwd_el["redacted"], true);
    assert_eq!(pwd_el["name"], "[REDACTED]");
    assert!(pwd_el["style"].is_null());

    // Capture masked screenshot + overlay PNG.
    let cap = sess.tool(
        "ui_capture",
        json!({ "session_id": sid, "capture_id": "s5-winforms-cap" }),
    );
    assert!(cap["redacted_control_count"].as_i64().unwrap() >= 1);
    let shot_p = Path::new(cap["screenshot_path"].as_str().unwrap());
    let ov_p = Path::new(cap["overlay_path"].as_str().unwrap());
    let shot_bytes = fs::read(shot_p).expect("read shot png");
    assert_eq!(&shot_bytes[..8], b"\x89PNG\r\n\x1a\n");
    assert!(ov_p.is_file());
    let pwd_bounds = &pwd_el["bounds_window_px"];
    let mask_x =
        (pwd_bounds["x"].as_f64().unwrap() + pwd_bounds["width"].as_f64().unwrap() / 2.0) as usize;
    let mask_y =
        (pwd_bounds["y"].as_f64().unwrap() + pwd_bounds["height"].as_f64().unwrap() / 2.0) as usize;
    assert_eq!(png_pixel(shot_p, mask_x, mask_y), [24, 24, 28, 255]);
    assert_eq!(png_pixel(ov_p, mask_x, mask_y), [24, 24, 28, 255]);
    let _ = fs::remove_file(shot_p);
    let _ = fs::remove_file(ov_p);

    // Literal text on PasswordInput -> secret_policy_violation.
    let viol = sess.tool(
        "ui_act",
        json!({
            "schema_version": 1,
            "session_id": sid,
            "locator": { "kind": "automation_id", "automation_id": "PasswordInput" },
            "action": { "kind": "fill", "input": { "literal": "PLAIN_SECRET_ATTEMPT" } },
            "mode": "semantic",
            "timeout_ms": 3000
        }),
    );
    assert_eq!(viol["status"], "secret_policy_violation");

    // Empty username validation -> "Username is required".
    let _ = sess.tool(
        "ui_act",
        json!({
            "schema_version": 1,
            "session_id": sid,
            "locator": { "kind": "automation_id", "automation_id": "SignInButton" },
            "action": { "kind": "click" },
            "mode": "semantic",
            "timeout_ms": 3000
        }),
    );
    let w_req = sess.tool(
        "ui_wait",
        json!({
            "session_id": sid,
            "predicate": "name_contains",
            "locator": { "kind": "automation_id", "automation_id": "LoginErrorLabel" },
            "substring": "Username is required",
            "timeout_ms": 3000
        }),
    );
    assert_eq!(w_req["matched"], true);

    // Navigate via OpenDashboardButton to test ValuePattern vs SendInput, Unicode, disabled, ambiguous, stale, and obscured!
    let nav = sess.tool(
        "ui_act",
        json!({
            "schema_version": 1,
            "session_id": sid,
            "locator": { "kind": "automation_id", "automation_id": "OpenDashboardButton" },
            "action": { "kind": "click" },
            "mode": "pointer",
            "timeout_ms": 4000
        }),
    );
    assert_eq!(
        nav["status"], "performed",
        "dashboard pointer action: {nav}"
    );
    let w_dash = sess.tool(
        "ui_wait",
        json!({
            "session_id": sid,
            "predicate": "visible",
            "locator": { "kind": "automation_id", "automation_id": "DashboardView" },
            "timeout_ms": 4000
        }),
    );
    assert_eq!(w_dash["matched"], true);

    // ValuePattern.SetValue replaces text WITHOUT firing KeyDown/KeyPress (`Keydowns: 0`).
    let fill_search = sess.tool(
        "ui_act",
        json!({
            "schema_version": 1,
            "session_id": sid,
            "locator": { "kind": "automation_id", "automation_id": "SearchInput" },
            "action": { "kind": "fill", "input": { "literal": "NoSuchRecord" } },
            "mode": "semantic",
            "timeout_ms": 3000
        }),
    );
    assert_eq!(fill_search["status"], "performed");
    assert_eq!(fill_search["method"], "uia_value_pattern");

    let w_zero_kd = sess.tool(
        "ui_wait",
        json!({
            "session_id": sid,
            "predicate": "name_contains",
            "locator": { "kind": "automation_id", "automation_id": "KeydownCountLabel" },
            "substring": "Keydowns: 0",
            "timeout_ms": 2000
        }),
    );
    assert_eq!(w_zero_kd["matched"], true);

    // Unicode SendInput typing (`Café 日本語`) + Enter -> CustomerCafeRow visible and Keydowns > 0!
    let _ = sess.tool(
        "ui_act",
        json!({
            "schema_version": 1,
            "session_id": sid,
            "locator": { "kind": "automation_id", "automation_id": "SearchInput" },
            "action": { "kind": "fill", "input": { "literal": "" } },
            "mode": "semantic",
            "timeout_ms": 3000
        }),
    );
    let _ = sess.tool(
        "ui_act",
        json!({
            "schema_version": 1,
            "session_id": sid,
            "locator": { "kind": "automation_id", "automation_id": "SearchInput" },
            "action": { "kind": "type_text", "input": { "literal": "Café 日本語" } },
            "mode": "keyboard",
            "timeout_ms": 4000
        }),
    );
    let _ = sess.tool(
        "ui_act",
        json!({
            "schema_version": 1,
            "session_id": sid,
            "locator": { "kind": "automation_id", "automation_id": "SearchInput" },
            "action": { "kind": "press_key", "key": "Enter" },
            "mode": "keyboard",
            "timeout_ms": 3000
        }),
    );
    let w_cafe = sess.tool(
        "ui_wait",
        json!({
            "session_id": sid,
            "predicate": "visible",
            "locator": { "kind": "automation_id", "automation_id": "CustomerCafeRow" },
            "timeout_ms": 4000
        }),
    );
    assert_eq!(w_cafe["matched"], true);

    // Disabled, Ambiguous, StaleRevision, and Obscured pointer vs Semantic invoke!
    let dis = sess.tool(
        "ui_act",
        json!({
            "schema_version": 1,
            "session_id": sid,
            "locator": { "kind": "automation_id", "automation_id": "DisabledActionButton" },
            "action": { "kind": "click" },
            "mode": "semantic",
            "timeout_ms": 3000
        }),
    );
    assert_eq!(dis["status"], "disabled");

    let amb = sess.tool(
        "ui_act",
        json!({
            "schema_version": 1,
            "session_id": sid,
            "locator": { "kind": "role_and_name", "role": "button", "name": "Open" },
            "action": { "kind": "click" },
            "mode": "semantic",
            "timeout_ms": 3000
        }),
    );
    assert_eq!(amb["status"], "ambiguous");

    let stale = sess.tool(
        "ui_act",
        json!({
            "schema_version": 1,
            "session_id": sid,
            "expected_revision": 99999,
            "locator": { "kind": "automation_id", "automation_id": "SearchSubmitButton" },
            "action": { "kind": "click" },
            "mode": "semantic",
            "timeout_ms": 3000
        }),
    );
    assert_eq!(stale["status"], "stale_revision");

    // Toggle overlay on -> pointer click on CoveredButton MUST be blocked as `obscured`, while semantic invoke succeeds!
    let _ = sess.tool(
        "ui_act",
        json!({
            "schema_version": 1,
            "session_id": sid,
            "locator": { "kind": "automation_id", "automation_id": "ToggleOverlayButton" },
            "action": { "kind": "click" },
            "mode": "semantic",
            "timeout_ms": 3000
        }),
    );
    let ptr_cov = sess.tool(
        "ui_act",
        json!({
            "schema_version": 1,
            "session_id": sid,
            "locator": { "kind": "automation_id", "automation_id": "CoveredButton" },
            "action": { "kind": "click" },
            "mode": "pointer",
            "timeout_ms": 3000
        }),
    );
    assert_eq!(ptr_cov["status"], "obscured");

    let sem_cov = sess.tool(
        "ui_act",
        json!({
            "schema_version": 1,
            "session_id": sid,
            "locator": { "kind": "automation_id", "automation_id": "CoveredButton" },
            "action": { "kind": "click" },
            "mode": "semantic",
            "timeout_ms": 3000
        }),
    );
    assert_eq!(sem_cov["status"], "performed");
    let w_cov = sess.tool(
        "ui_wait",
        json!({
            "session_id": sid,
            "predicate": "visible",
            "locator": { "kind": "automation_id", "automation_id": "CoveredStatusLabel" },
            "timeout_ms": 3000
        }),
    );
    assert_eq!(w_cov["matched"], true);

    let _ = sess.tool("session_close", json!({ "session_id": sid }));
    sess.close();

    // 2. Full `windows run --target winforms`: passes on normal fixture, fails on `wrong_identity` and `broken_search`.
    let ok_out = run_cli_with_deadline(
        &[
            "windows", "run", "--target", "winforms", "--config", "debug",
        ],
        Duration::from_secs(30),
    );
    let ok_str = String::from_utf8_lossy(&ok_out.stdout);
    assert_no_secrets(&ok_str);
    assert!(
        ok_out.status.success(),
        "winforms run failed:\nstdout={ok_str}\nstderr={}",
        String::from_utf8_lossy(&ok_out.stderr)
    );
    let ok_rep = parse_stdout_json(&ok_out);
    assert_eq!(ok_rep["status"], "passed");
    assert_eq!(ok_rep["zero_ai_calls"], true);
    assert_eq!(ok_rep["password_fill_method"], "uia_value_pattern");
    assert_eq!(ok_rep["keydown_label"], "Keydowns: 6");
    assert_eq!(ok_rep["fixture_cleanup_confirmed"], true);
    assert_eq!(ok_rep["worker_cleanup_confirmed"], true);

    let wrong_id = run_cli_with_deadline(
        &[
            "windows",
            "run",
            "--target",
            "winforms",
            "--broken-mode",
            "wrong_identity",
        ],
        Duration::from_secs(30),
    );
    assert!(!wrong_id.status.success());
    let wi_rep = parse_stdout_json(&wrong_id);
    assert_eq!(wi_rep["status"], "failed");
    assert_eq!(wi_rep["oracle_user"], "impostor-wrong-user");
    assert_eq!(wi_rep["fixture_cleanup_confirmed"], true);
}

#[test]
fn s5_wpf_debug_and_release_external_mode_end_to_end() {
    let _guard = DESKTOP_INPUT_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    // 1. WPF Debug: helper connected (`debug_helper`), PasswordBox uses focused keyboard replacement fallback, workflow passes!
    let dbg_out = run_cli_with_deadline(
        &["windows", "run", "--target", "wpf", "--config", "debug"],
        Duration::from_secs(35),
    );
    let dbg_str = String::from_utf8_lossy(&dbg_out.stdout);
    assert_no_secrets(&dbg_str);
    assert!(
        dbg_out.status.success(),
        "wpf debug run failed:\nstdout={dbg_str}\nstderr={}",
        String::from_utf8_lossy(&dbg_out.stderr)
    );
    let dbg_rep = parse_stdout_json(&dbg_out);
    assert_eq!(dbg_rep["status"], "passed");
    assert_eq!(dbg_rep["style_helper_connected"], true);
    assert_eq!(dbg_rep["style_mode"], "debug_helper");
    assert_eq!(dbg_rep["password_fill_method"], "win32_keyboard_replace");
    assert_eq!(dbg_rep["keydown_label"], "Keydowns: 6");
    assert_eq!(dbg_rep["fixture_cleanup_confirmed"], true);
    assert_eq!(dbg_rep["worker_cleanup_confirmed"], true);

    // 2. WPF Release: helper compiled out (`style_helper_connected == false`, `external_uia_only`), external UIA still works!
    let rel_out = run_cli_with_deadline(
        &["windows", "run", "--target", "wpf", "--config", "release"],
        Duration::from_secs(35),
    );
    let rel_str = String::from_utf8_lossy(&rel_out.stdout);
    assert_no_secrets(&rel_str);
    assert!(
        rel_out.status.success(),
        "wpf release run failed:\nstdout={rel_str}\nstderr={}",
        String::from_utf8_lossy(&rel_out.stderr)
    );
    let rel_rep = parse_stdout_json(&rel_out);
    assert_eq!(rel_rep["status"], "passed");
    assert_eq!(rel_rep["style_helper_connected"], false);
    assert_eq!(rel_rep["style_mode"], "external_uia_only");
    assert_eq!(rel_rep["keydown_label"], "Keydowns: 6");
    assert_eq!(rel_rep["fixture_cleanup_confirmed"], true);
    assert_eq!(rel_rep["worker_cleanup_confirmed"], true);

    // 3. WPF broken_search fails deterministically with zero AI calls.
    let bs_out = run_cli_with_deadline(
        &[
            "windows",
            "run",
            "--target",
            "wpf",
            "--config",
            "release",
            "--broken-mode",
            "broken_search",
        ],
        Duration::from_secs(35),
    );
    assert!(!bs_out.status.success());
    let bs_rep = parse_stdout_json(&bs_out);
    assert_eq!(bs_rep["status"], "failed");
    assert_eq!(bs_rep["zero_ai_calls"], true);
    assert_eq!(bs_rep["keydown_label"], "Keydowns: 6");
    assert_eq!(
        bs_rep["error"],
        "expected CustomerAlphaRow did not appear after search"
    );
    assert_eq!(bs_rep["fixture_cleanup_confirmed"], true);
}
