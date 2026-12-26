use super::*;
use crate::browser::{
    dom::ControlSummary,
    next_browser_run_id, resolve_browser_data_root,
    style::{ComputedStyleEvidence, ControlStyleEvidence, StyleField},
};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

const VISUAL_SYNTHETIC_HTML: &str = r#"<!doctype html>
<html>
<head>
<style>
  body {
    margin: 0;
    font-family: system-ui, sans-serif;
    background: #f5f7f5;
    color: #172e2a;
    height: 2200px;
  }
  main {
    margin-top: 260px;
    margin-left: 80px;
    width: 480px;
    padding: 24px;
    background: #ffffff;
  }
  input, button {
    display: block;
    margin: 16px 0;
    padding: 10px 16px;
    font-size: 16px;
  }
</style>
</head>
<body>
<main data-testid="app-ready">
  <section data-testid="login-page" aria-label="Visual synthetic fixture">
    <input
      type="password"
      data-testid="synthetic-secret"
      aria-label="Synthetic token"
      value="SYNTHETIC_TEST_SECRET_VALUE"
      readonly
    />
    <button data-testid="open-dashboard" style="color: rgb(255, 255, 255); background-color: rgb(23, 46, 42);">
      Open dashboard
    </button>
  </section>
</main>
</body>
</html>
"#;

fn start_synthetic_server(body: &'static str) -> (String, Arc<AtomicBool>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let port = listener.local_addr().expect("local_addr").port();
    listener
        .set_nonblocking(true)
        .expect("set_nonblocking on test listener");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop);

    let handle = thread::spawn(move || {
        while !stop_clone.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    stream
                        .set_read_timeout(Some(Duration::from_secs(1)))
                        .expect("configure fixture request timeout");
                    let mut headers = Vec::new();
                    let mut chunk = [0_u8; 1024];
                    while headers.len() < 16 * 1024
                        && !headers.windows(4).any(|bytes| bytes == b"\r\n\r\n")
                    {
                        match stream.read(&mut chunk) {
                            Ok(length) if length > 0 => headers.extend_from_slice(&chunk[..length]),
                            _ => break,
                        }
                    }
                    if !headers.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                        continue;
                    }
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    (format!("http://127.0.0.1:{port}/"), stop, handle)
}

fn decode_png_file(path: &str) -> (u32, u32, Vec<u8>) {
    let bytes = fs::read(path).expect("read PNG file");
    decode_bounded_png_bytes(&bytes).expect("decode PNG file")
}

fn dummy_style_field(val: &str) -> StyleField {
    StyleField {
        value: val.to_string(),
        unit: "px".to_string(),
        provenance: "computed_css".to_string(),
    }
}

fn dummy_computed_style() -> ComputedStyleEvidence {
    ComputedStyleEvidence {
        color: dummy_style_field("rgb(0, 0, 0)"),
        background_color: dummy_style_field("rgb(255, 255, 255)"),
        font_family: dummy_style_field("sans-serif"),
        font_size: dummy_style_field("16px"),
        font_weight: dummy_style_field("400"),
        padding_top: dummy_style_field("8px"),
        padding_right: dummy_style_field("8px"),
        padding_bottom: dummy_style_field("8px"),
        padding_left: dummy_style_field("8px"),
        border_top_left_radius: dummy_style_field("0px"),
        border_top_right_radius: dummy_style_field("0px"),
        border_bottom_right_radius: dummy_style_field("0px"),
        border_bottom_left_radius: dummy_style_field("0px"),
    }
}

#[test]
fn rejects_oversized_base64_and_invalid_png_without_writing_files() {
    let big = "A".repeat(MAX_SCREENSHOT_BASE64_BYTES + 1);
    assert!(matches!(
        decode_bounded_png_base64(&big),
        Err(VisualEvidenceError::BoundsExceeded(_))
    ));
    assert!(matches!(
        decode_bounded_png_base64(""),
        Err(VisualEvidenceError::Protocol(_))
    ));
    assert!(matches!(
        decode_bounded_png_bytes(b"not a png"),
        Err(VisualEvidenceError::Protocol(_))
    ));
}

#[test]
fn suppresses_artifacts_and_fails_closed_when_redaction_or_geometry_is_uncertain() {
    let rgba = vec![255_u8; 100 * 100 * 4];
    let png_bytes = encode_rgba_png(100, 100, &rgba).expect("encode 100x100 png");
    let b64 = BASE64_STANDARD.encode(&png_bytes);

    let inv = DomInventory {
        schema_version: 1,
        frame_id: "FRAME_1".to_string(),
        observation_revision: 1,
        login_marker_verified: true,
        dashboard_marker_verified: false,
        controls: vec![ControlSummary {
            dom_node_id: 42,
            backend_node_id: 420,
            ax_node_id: None,
            tag: "input".to_string(),
            role: Some("textbox".to_string()),
            accessible_name: None,
            test_id: Some("secret".to_string()),
            input_type: Some("password".to_string()),
            disabled: false,
            redacted: true,
        }],
        total_controls_matched: 1,
        total_dom_nodes_visited: 10,
        truncated: false,
    };

    // Case 1: Style report missing the redacted inventory control -> fail closed, no files written.
    let style_missing = StyleEvidenceReport {
        schema_version: 1,
        frame_id: "FRAME_1".to_string(),
        observation_revision: 1,
        viewport: ViewportMetrics {
            unit: "css_px".to_string(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            viewport_width: 100.0,
            viewport_height: 100.0,
            content_width: 100.0,
            content_height: 100.0,
            device_pixel_ratio: 1.0,
            visual_scale: 1.0,
            provenance: "page_layout_metrics".to_string(),
        },
        controls: vec![],
        total_controls_requested: 1,
        truncated: true,
    };

    let out_dir = resolve_visual_data_root()
        .expect("visual root")
        .join(format!("{}-fail-closed", next_browser_run_id()));
    let err = process_and_write_visual_artifacts(&b64, &inv, &style_missing, &out_dir)
        .expect_err("missing redacted control must fail closed");
    assert!(matches!(err, VisualEvidenceError::RedactionUncertain(_)));
    assert!(!out_dir.exists());

    // Case 2: Viewport geometry mismatch -> fail closed, no files written.
    let style_bad_geo = StyleEvidenceReport {
        schema_version: 1,
        frame_id: "FRAME_1".to_string(),
        observation_revision: 1,
        viewport: ViewportMetrics {
            unit: "css_px".to_string(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            viewport_width: 500.0,
            viewport_height: 500.0,
            content_width: 500.0,
            content_height: 500.0,
            device_pixel_ratio: 1.0,
            visual_scale: 1.0,
            provenance: "page_layout_metrics".to_string(),
        },
        controls: vec![ControlStyleEvidence {
            dom_node_id: 42,
            backend_node_id: 420,
            tag: "input".to_string(),
            role: Some("textbox".to_string()),
            test_id: Some("secret".to_string()),
            redacted: true,
            bounds: ControlBounds {
                viewport_css_px: RectBounds {
                    unit: "css_px".to_string(),
                    x: 10.0,
                    y: 10.0,
                    width: 40.0,
                    height: 20.0,
                },
                document_css_px: RectBounds {
                    unit: "css_px".to_string(),
                    x: 10.0,
                    y: 10.0,
                    width: 40.0,
                    height: 20.0,
                },
                viewport_physical_px: RectBounds {
                    unit: "physical_px".to_string(),
                    x: 10.0,
                    y: 10.0,
                    width: 40.0,
                    height: 20.0,
                },
                provenance: "dom_box_model".to_string(),
            },
            computed_style: dummy_computed_style(),
        }],
        total_controls_requested: 1,
        truncated: false,
    };
    let err = process_and_write_visual_artifacts(&b64, &inv, &style_bad_geo, &out_dir)
        .expect_err("viewport dimension mismatch must fail closed");
    assert!(matches!(err, VisualEvidenceError::RedactionUncertain(_)));
    assert!(!out_dir.exists());

    // Case 3: Truncated DOM inventory -> fail closed before any artifact write (F01).
    let mut truncated_inv = inv.clone();
    truncated_inv.truncated = true;
    let mut style_ok = style_bad_geo;
    style_ok.viewport.viewport_width = 100.0;
    style_ok.viewport.viewport_height = 100.0;
    style_ok.viewport.content_width = 100.0;
    style_ok.viewport.content_height = 100.0;
    let err = process_and_write_visual_artifacts(&b64, &truncated_inv, &style_ok, &out_dir)
        .expect_err("truncated DOM inventory must fail closed");
    assert!(matches!(err, VisualEvidenceError::RedactionUncertain(_)));
    assert!(!out_dir.exists());
}

#[test]
fn rejects_invalid_run_id_with_traversal_or_separators() {
    for bad in [
        "",
        "..",
        ".",
        "../escape",
        "..\\escape",
        "a/b",
        "a\\b",
        "C:\\temp",
        "run:id",
        "run id",
    ] {
        assert!(
            matches!(
                validate_visual_run_id(bad),
                Err(VisualEvidenceError::Protocol(_))
            ),
            "expected run_id '{bad}' to be rejected"
        );
        assert!(
            matches!(
                resolve_visual_output_dir(bad),
                Err(VisualEvidenceError::Protocol(_))
            ),
            "expected resolve_visual_output_dir('{bad}') to be rejected"
        );
    }
    assert!(validate_visual_run_id(&next_browser_run_id()).is_ok());
}

#[test]
fn suppresses_artifacts_when_geometry_changes_between_style_and_capture() {
    let (url, stop, handle) = start_synthetic_server(VISUAL_SYNTHETIC_HTML);
    let run_id = format!("{}-visual-drift", next_browser_run_id());
    let data_root = resolve_browser_data_root().expect("browser data root");
    fs::create_dir_all(&data_root).expect("create browser data root");
    let profile_dir = data_root.join(&run_id);
    let visual_out_dir = resolve_visual_data_root()
        .expect("visual data root")
        .join(&run_id);

    let mut browser =
        OwnedBrowser::launch(&profile_dir, Duration::from_secs(10)).expect("launch Chrome");
    browser
        .attach_and_verify_fixture(&url, Duration::from_secs(10))
        .expect("attach fixture");
    browser
        .set_test_dpr_and_scroll(2.0, 120.0, Duration::from_secs(5))
        .expect("set initial DPR=2 and scroll");
    thread::sleep(Duration::from_millis(150));

    let inv = browser
        .inspect_dom_inventory(Duration::from_secs(5))
        .expect("inspect dom");
    let frame_id = inv.frame_id.clone();
    let rev = inv.observation_revision;

    let style = browser
        .inspect_style_evidence_with_dpr(&inv, &frame_id, rev, Some(2.0), Duration::from_secs(5))
        .expect("inspect style with DPR=2");

    // Deterministically change scroll/control geometry between style inspection and capture
    // while keeping viewport dimensions, frame_id, and observation_revision unchanged.
    browser
        .set_test_dpr_and_scroll(2.0, 200.0, Duration::from_secs(5))
        .expect("scroll between style and capture");
    thread::sleep(Duration::from_millis(150));

    let err = browser
        .capture_visual_evidence(
            &run_id,
            &inv,
            &style,
            &frame_id,
            rev,
            Duration::from_secs(5),
        )
        .expect_err("geometry change between style and capture must fail closed");
    assert!(matches!(err, VisualEvidenceError::RedactionUncertain(_)));
    assert!(
        !visual_out_dir.exists(),
        "no visual artifacts or directory may be written on geometry mismatch"
    );

    // Also verify invalid run_id is rejected before any directory creation on OwnedBrowser.
    let bad_run_id_err = browser
        .capture_visual_evidence(
            "../escape",
            &inv,
            &style,
            &frame_id,
            rev,
            Duration::from_secs(2),
        )
        .expect_err("path traversal run_id must be rejected");
    assert!(matches!(bad_run_id_err, VisualEvidenceError::Protocol(_)));

    let cleanup = browser.close();
    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
    assert!(cleanup.is_complete());
}

#[test]
fn captures_real_chrome_visual_artifacts_under_dpr2_and_scroll_with_masking() {
    let (url, stop, handle) = start_synthetic_server(VISUAL_SYNTHETIC_HTML);
    let run_id = format!("{}-visual-dpr2", next_browser_run_id());
    let data_root = resolve_browser_data_root().expect("browser data root");
    fs::create_dir_all(&data_root).expect("create browser data root");
    let profile_dir = data_root.join(&run_id);

    let mut browser =
        OwnedBrowser::launch(&profile_dir, Duration::from_secs(10)).expect("launch Chrome");
    browser
        .attach_and_verify_fixture(&url, Duration::from_secs(10))
        .expect("attach fixture");
    browser
        .set_test_dpr_and_scroll(2.0, 120.0, Duration::from_secs(5))
        .expect("set DPR=2 and scroll");
    thread::sleep(Duration::from_millis(150));

    let inv = browser
        .inspect_dom_inventory(Duration::from_secs(5))
        .expect("inspect dom");
    let frame_id = inv.frame_id.clone();
    let rev = inv.observation_revision;

    let style = browser
        .inspect_style_evidence_with_dpr(&inv, &frame_id, rev, Some(2.0), Duration::from_secs(5))
        .expect("inspect style with DPR=2");
    assert!(style.viewport.scroll_y > 0.0, "expected scroll_y > 0");
    assert_eq!(style.viewport.device_pixel_ratio, 2.0);

    let visual = browser
        .capture_visual_evidence(
            &run_id,
            &inv,
            &style,
            &frame_id,
            rev,
            Duration::from_secs(5),
        )
        .expect("capture visual evidence");

    // Stale revision and wrong frame must fail closed before any capture.
    assert!(matches!(
        browser.capture_visual_evidence(
            &run_id,
            &inv,
            &style,
            "FRAME_OTHER",
            rev,
            Duration::from_secs(2)
        ),
        Err(VisualEvidenceError::WrongFrame { .. })
    ));
    assert!(matches!(
        browser.capture_visual_evidence(
            &run_id,
            &inv,
            &style,
            &frame_id,
            rev + 1,
            Duration::from_secs(2)
        ),
        Err(VisualEvidenceError::StaleRevision { .. })
    ));

    let cleanup = browser.close();
    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
    assert!(cleanup.is_complete());

    assert_eq!(visual.schema_version, 1);
    assert_eq!(visual.artifact_count, 2);
    assert_eq!(visual.coordinate_unit, "physical_px");
    assert_eq!(visual.device_pixel_ratio, 2.0);
    assert!(visual.scroll_y > 0.0);
    assert_ne!(visual.screenshot_path, visual.overlay_path);

    let (sw, sh, s_rgba) = decode_png_file(&visual.screenshot_path);
    let (ow, oh, o_rgba) = decode_png_file(&visual.overlay_path);
    assert_eq!((sw, sh), (2560, 1600));
    assert_eq!((ow, oh), (2560, 1600));
    assert_eq!((visual.image_width, visual.image_height), (2560, 1600));

    // Verify JSON serialization does not contain the synthetic secret.
    let json_str = serde_json::to_string(&visual).expect("serialize visual report");
    assert!(!json_str.contains("SYNTHETIC_TEST_SECRET_VALUE"));

    // Verify sensitive box is masked in BOTH screenshot.png and overlay.png.
    let secret_box = visual
        .boxes
        .iter()
        .find(|b| b.test_id.as_deref() == Some("synthetic-secret"))
        .expect("synthetic-secret overlay box");
    assert!(secret_box.redacted);
    assert!(secret_box.masked);
    for y in secret_box.pixel_rect.y..(secret_box.pixel_rect.y + secret_box.pixel_rect.height) {
        for x in secret_box.pixel_rect.x..(secret_box.pixel_rect.x + secret_box.pixel_rect.width) {
            let idx = ((y as usize) * (sw as usize) + (x as usize)) * 4;
            assert_eq!(&s_rgba[idx..idx + 4], &MASK_RGBA);
            assert_eq!(&o_rgba[idx..idx + 4], &MASK_RGBA);
        }
    }

    // Verify non-redacted button box aligns pixel-for-pixel on overlay.png and reflects DPR=2 + scroll.
    let btn_box = visual
        .boxes
        .iter()
        .find(|b| b.test_id.as_deref() == Some("open-dashboard"))
        .expect("open-dashboard overlay box");
    assert!(!btn_box.redacted);
    assert!(!btn_box.masked);
    assert!((btn_box.viewport_physical_px.x - btn_box.viewport_css_px.x * 2.0).abs() < 0.01);
    assert!(
        (btn_box.document_css_px.y - (btn_box.viewport_css_px.y + visual.scroll_y)).abs() < 0.01
    );

    let bx0 = btn_box.pixel_rect.x;
    let by0 = btn_box.pixel_rect.y;
    let bx1 = bx0 + btn_box.pixel_rect.width - 1;
    let by1 = by0 + btn_box.pixel_rect.height - 1;
    for (px, py) in [(bx0, by0), (bx1, by0), (bx0, by1), (bx1, by1)] {
        let idx = ((py as usize) * (ow as usize) + (px as usize)) * 4;
        assert_eq!(
            &o_rgba[idx..idx + 4],
            &OVERLAY_BORDER_RGBA,
            "expected overlay border pixel at ({px}, {py})"
        );
    }

    let _ = fs::remove_dir_all(Path::new(&visual.screenshot_path).parent().unwrap());
}
