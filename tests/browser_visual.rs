use png::{BitDepth, ColorType, Decoder};
use serde_json::Value;
use std::fs;
use std::io::{Cursor, Read};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::Duration;

static PORT_4173_LOCK: Mutex<()> = Mutex::new(());

const MASK_RGBA: [u8; 4] = [18, 20, 24, 255];
const OVERLAY_BORDER_RGBA: [u8; 4] = [220, 38, 38, 255];

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_ui_automation")
}

fn run_cli_with_deadline(args: &[&str], deadline: Duration) -> Output {
    let mut cmd = Command::new(bin_path());
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("failed to spawn ui_automation");

    let mut stdout_pipe = child.stdout.take().expect("piped stdout");
    let mut stderr_pipe = child.stderr.take().expect("piped stderr");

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
            panic!("captured cli {args:?} did not close stdout/stderr within {deadline:?}");
        }
    }

    let status = child.wait().expect("wait on ui_automation");
    let stdout = out_thread.join().expect("join stdout reader");
    let stderr = err_thread.join().expect("join stderr reader");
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
            "expected valid JSON on stdout, got error: {err}\nstdout:\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn decode_png_rgba(path: &str) -> (u32, u32, Vec<u8>) {
    let bytes = fs::read(path).unwrap_or_else(|e| panic!("failed to read PNG '{path}': {e}"));
    let mut decoder = Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().expect("read PNG info");
    let info = reader.info();
    let width = info.width;
    let height = info.height;
    let mut raw = vec![0_u8; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut raw).expect("decode PNG frame");
    assert_eq!(frame.bit_depth, BitDepth::Eight);
    assert_eq!(frame.color_type, ColorType::Rgba);
    raw.truncate(frame.buffer_size());
    (width, height, raw)
}

struct DevStopGuard {
    run_id: Option<String>,
}

impl Drop for DevStopGuard {
    fn drop(&mut self) {
        if let Some(ref run_id) = self.run_id {
            let _ = run_cli_with_deadline(
                &["dev", "stop", "--run-id", run_id],
                Duration::from_secs(15),
            );
        }
    }
}

#[test]
fn browser_visual_fails_cleanly_when_fixture_server_is_not_running() {
    let _guard = PORT_4173_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if TcpStream::connect("127.0.0.1:4173").is_ok() {
        panic!("port 4173 is unexpectedly occupied before negative browser visual test");
    }

    let out = run_cli_with_deadline(
        &["browser", "inspect", "--timeout-ms", "6000"],
        Duration::from_secs(20),
    );
    assert!(!out.status.success());
    let report = parse_stdout_json(&out);
    assert!(report["visual_evidence"].is_null());
    assert_eq!(report["cleanup_confirmed"], true);
}

#[test]
fn browser_visual_captures_redacted_screenshot_and_aligned_overlay_for_real_fixture() {
    let _lock = PORT_4173_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let start_out = run_cli_with_deadline(
        &[
            "dev",
            "start",
            "--profile",
            "web-dev",
            "--timeout-ms",
            "25000",
        ],
        Duration::from_secs(30),
    );
    assert!(
        start_out.status.success(),
        "dev start failed: stdout={} stderr={}",
        String::from_utf8_lossy(&start_out.stdout),
        String::from_utf8_lossy(&start_out.stderr)
    );
    let dev_state = parse_stdout_json(&start_out);
    let run_id = dev_state["run_id"].as_str().expect("run_id").to_string();
    let mut dev_guard = DevStopGuard {
        run_id: Some(run_id.clone()),
    };

    let inspect_out = run_cli_with_deadline(
        &["browser", "inspect", "--timeout-ms", "15000"],
        Duration::from_secs(25),
    );
    assert!(
        inspect_out.status.success(),
        "browser inspect failed: stdout={} stderr={}",
        String::from_utf8_lossy(&inspect_out.stdout),
        String::from_utf8_lossy(&inspect_out.stderr)
    );

    let raw_stdout = String::from_utf8_lossy(&inspect_out.stdout);
    assert!(
        !raw_stdout.contains("SYNTHETIC_TEST_SECRET_VALUE"),
        "synthetic secret value leaked into browser inspect JSON"
    );

    let report = parse_stdout_json(&inspect_out);
    assert_eq!(report["status"], "ready");
    assert_eq!(report["cleanup_confirmed"], true);
    assert_eq!(report["profile_removed"], true);
    assert_eq!(report["debug_port_closed"], true);

    let visual = &report["visual_evidence"];
    assert_eq!(visual["schema_version"], 1);
    assert_eq!(visual["artifact_count"], 2);
    assert_eq!(visual["coordinate_unit"], "physical_px");
    assert_eq!(visual["redacted_control_count"], 1);

    let screenshot_path = visual["screenshot_path"].as_str().expect("screenshot_path");
    let overlay_path = visual["overlay_path"].as_str().expect("overlay_path");
    assert_ne!(screenshot_path, overlay_path);
    assert!(screenshot_path.contains(".qa-data"));
    assert!(overlay_path.contains(".qa-data"));
    assert!(Path::new(screenshot_path).is_file());
    assert!(Path::new(overlay_path).is_file());

    let expected_w = visual["image_width"].as_u64().expect("image_width") as u32;
    let expected_h = visual["image_height"].as_u64().expect("image_height") as u32;
    let (sw, sh, s_rgba) = decode_png_rgba(screenshot_path);
    let (ow, oh, o_rgba) = decode_png_rgba(overlay_path);
    assert_eq!((sw, sh), (expected_w, expected_h));
    assert_eq!((ow, oh), (expected_w, expected_h));
    assert_ne!(s_rgba, o_rgba, "screenshot and overlay must differ");

    let boxes = visual["boxes"].as_array().expect("visual boxes");
    let secret_box = boxes
        .iter()
        .find(|b| b["test_id"] == "synthetic-secret")
        .expect("synthetic-secret visual box");
    assert_eq!(secret_box["redacted"], true);
    assert_eq!(secret_box["masked"], true);

    let sx = secret_box["pixel_rect"]["x"].as_u64().unwrap() as u32;
    let sy = secret_box["pixel_rect"]["y"].as_u64().unwrap() as u32;
    let sw_box = secret_box["pixel_rect"]["width"].as_u64().unwrap() as u32;
    let sh_box = secret_box["pixel_rect"]["height"].as_u64().unwrap() as u32;
    for y in sy..(sy + sh_box) {
        for x in sx..(sx + sw_box) {
            let idx = ((y as usize) * (sw as usize) + (x as usize)) * 4;
            assert_eq!(
                &s_rgba[idx..idx + 4],
                &MASK_RGBA,
                "unmasked pixel in screenshot at ({x}, {y})"
            );
            assert_eq!(
                &o_rgba[idx..idx + 4],
                &MASK_RGBA,
                "unmasked pixel in overlay at ({x}, {y})"
            );
        }
    }

    let btn_box = boxes
        .iter()
        .find(|b| b["test_id"] == "open-dashboard")
        .expect("open-dashboard visual box");
    assert_eq!(btn_box["redacted"], false);
    assert_eq!(btn_box["masked"], false);
    let bx0 = btn_box["pixel_rect"]["x"].as_u64().unwrap() as u32;
    let by0 = btn_box["pixel_rect"]["y"].as_u64().unwrap() as u32;
    let bx1 = bx0 + btn_box["pixel_rect"]["width"].as_u64().unwrap() as u32 - 1;
    let by1 = by0 + btn_box["pixel_rect"]["height"].as_u64().unwrap() as u32 - 1;
    for (px, py) in [(bx0, by0), (bx1, by0), (bx0, by1), (bx1, by1)] {
        let idx = ((py as usize) * (ow as usize) + (px as usize)) * 4;
        assert_eq!(
            &o_rgba[idx..idx + 4],
            &OVERLAY_BORDER_RGBA,
            "expected overlay border pixel at ({px}, {py})"
        );
    }

    let _ = fs::remove_dir_all(Path::new(screenshot_path).parent().unwrap());

    let stop_out = run_cli_with_deadline(
        &["dev", "stop", "--run-id", &run_id],
        Duration::from_secs(15),
    );
    assert!(stop_out.status.success(), "dev stop failed");
    dev_guard.run_id = None;
}
