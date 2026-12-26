use super::*;
use crate::browser::{
    dom::{ControlSummary, DomInventory},
    style::{
        BOUNDS_PROVENANCE_DOM_BOX_MODEL, ComputedStyleEvidence, ControlBounds,
        ControlStyleEvidence, RectBounds, STYLE_PROVENANCE_COMPUTED_CSS, StyleEvidenceReport,
        StyleField, VIEWPORT_PROVENANCE_LAYOUT_METRICS, ViewportMetrics,
    },
};
use crate::design::evaluate_design_rules_with_index;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

fn read_advisor_http_request(stream: &mut TcpStream) -> String {
    let mut reader = BufReader::new(stream);
    let mut headers = String::new();
    loop {
        let offset = headers.len();
        let count = reader
            .read_line(&mut headers)
            .expect("read mock request header");
        assert!(
            count > 0 && headers.len() <= 8_192,
            "invalid mock request headers"
        );
        if &headers[offset..] == "\r\n" {
            break;
        }
    }
    let body_size = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length").then(|| {
                value
                    .trim()
                    .parse::<usize>()
                    .expect("parse request body length")
            })
        })
        .expect("mock POST Content-Length");
    assert!(
        body_size <= 65_536,
        "unexpectedly large synthetic advisor prompt"
    );
    let mut body = vec![0; body_size];
    reader
        .read_exact(&mut body)
        .expect("read complete mock request body");
    serde_json::from_slice::<Value>(&body).expect("parse synthetic advisor request JSON");
    headers
}

fn sample_report_and_index() -> (DesignReviewReport, ObservationIndex) {
    let sf = |v: &str, u: &str| StyleField {
        value: v.to_string(),
        unit: u.to_string(),
        provenance: STYLE_PROVENANCE_COMPUTED_CSS.to_string(),
    };
    let r = RectBounds {
        unit: "css_px".to_string(),
        x: 40.0,
        y: 80.0,
        width: 280.0,
        height: 28.0,
    };
    let inv = DomInventory {
        schema_version: 1,
        frame_id: "FRAME_1".to_string(),
        observation_revision: 1,
        login_marker_verified: true,
        dashboard_marker_verified: false,
        controls: vec![ControlSummary {
            dom_node_id: 1,
            backend_node_id: 10,
            ax_node_id: Some("ax-1".to_string()),
            tag: "p".to_string(),
            role: None,
            accessible_name: Some("Low contrast".to_string()),
            test_id: Some("contrast-defect".to_string()),
            input_type: None,
            disabled: false,
            redacted: false,
        }],
        total_controls_matched: 1,
        total_dom_nodes_visited: 4,
        truncated: false,
    };
    let style = StyleEvidenceReport {
        schema_version: 1,
        frame_id: "FRAME_1".to_string(),
        observation_revision: 1,
        viewport: ViewportMetrics {
            unit: "css_px".to_string(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            viewport_width: 1280.0,
            viewport_height: 800.0,
            content_width: 1280.0,
            content_height: 800.0,
            device_pixel_ratio: 1.0,
            visual_scale: 1.0,
            provenance: VIEWPORT_PROVENANCE_LAYOUT_METRICS.to_string(),
        },
        controls: vec![ControlStyleEvidence {
            dom_node_id: 1,
            backend_node_id: 10,
            tag: "p".to_string(),
            role: None,
            test_id: Some("contrast-defect".to_string()),
            redacted: false,
            bounds: ControlBounds {
                viewport_css_px: r.clone(),
                document_css_px: r,
                viewport_physical_px: RectBounds {
                    unit: "physical_px".to_string(),
                    x: 40.0,
                    y: 80.0,
                    width: 280.0,
                    height: 28.0,
                },
                provenance: BOUNDS_PROVENANCE_DOM_BOX_MODEL.to_string(),
            },
            computed_style: ComputedStyleEvidence {
                color: sf("rgb(215, 217, 215)", "css_color"),
                background_color: sf("rgb(255, 255, 255)", "css_color"),
                font_family: sf("system-ui", "font_family_list"),
                font_size: sf("16px", "px"),
                font_weight: sf("400", "css_weight"),
                padding_top: sf("0px", "px"),
                padding_right: sf("0px", "px"),
                padding_bottom: sf("0px", "px"),
                padding_left: sf("0px", "px"),
                border_top_left_radius: sf("0px", "px"),
                border_top_right_radius: sf("0px", "px"),
                border_bottom_right_radius: sf("0px", "px"),
                border_bottom_left_radius: sf("0px", "px"),
            },
        }],
        total_controls_requested: 1,
        truncated: false,
    };
    evaluate_design_rules_with_index(&inv, &style, None).expect("rules")
}

#[test]
fn parses_dotenv_and_denies_cloud_egress_by_default_preserving_rules() {
    let env_raw = "\
# comment
GEMINI_API_KEY=SYNTHETIC_GEMINI_SECRET_9911
QA_AI_PROVIDER=gemini
QA_AI_MODE=advisory
QA_AI_ALLOW_CLOUD=false
";
    let map = parse_dotenv_str(env_raw).expect("parse dotenv");
    let cfg = AiConfig::from_env_map(&map, AiRunMode::Configured).expect("config");

    let (mut report, index) = sample_report_and_index();
    let baseline_findings = report.measured_findings.clone();
    assert!(!baseline_findings.is_empty());

    apply_ai_advisor(&mut report, &index, &cfg, "synthetic");
    assert_eq!(report.ai_advisor.status, AiAdvisorStatus::DeniedEgress);
    assert!(!report.ai_advisor.egress_used);
    assert_eq!(report.ai_advisor.calls_made, 0);
    assert_eq!(report.measured_findings, baseline_findings);

    let serialized = serde_json::to_string(&report).expect("serialize");
    assert!(!serialized.contains("SYNTHETIC_GEMINI_SECRET_9911"));
}

#[test]
fn mock_gemini_loopback_validates_schema_and_rejects_hallucinated_refs() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock gemini");
    let port = listener.local_addr().unwrap().port();

    let server = thread::spawn(move || {
        // 1. Valid Gemini response
        {
            let (mut s1, _) = listener.accept().expect("accept 1");
            let _ = s1.set_read_timeout(Some(Duration::from_secs(2)));
            let req1_str = read_advisor_http_request(&mut s1);
            assert!(req1_str.contains(&format!(
                "POST /v1beta/models/{DEFAULT_GEMINI_MODEL}:generateContent"
            )));
            assert!(req1_str.contains("x-goog-api-key: SYNTHETIC_MOCK_KEY_ABC"));
            assert!(!req1_str.contains("?key="));

            let advice_json = serde_json::json!({
                "suggestions": [
                    {
                        "element_ref": "contrast-defect",
                        "evidence_refs": ["finding:VIS-001", "style:contrast-defect:color"],
                        "observed_issue": "Helper text blends into the white card surface",
                        "proposed_change": "Use secondary text token #475569 (>= 7:1 on #FFFFFF)",
                        "reason": "Improves legibility without competing with primary heading",
                        "confidence": 0.91,
                        "review_required": true
                    }
                ]
            })
            .to_string();
            let gemini_body = serde_json::json!({
                "candidates": [{
                    "finishReason": "STOP",
                    "content": { "parts": [{ "text": advice_json }] }
                }],
                "usageMetadata": {
                    "promptTokenCount": 310,
                    "candidatesTokenCount": 75
                }
            })
            .to_string();
            let http_ok = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                gemini_body.len(),
                gemini_body
            );
            s1.write_all(http_ok.as_bytes()).expect("write 1");
            let _ = s1.flush();
        }

        // 2. Hallucinated element_ref must be rejected while preserving measured_findings
        {
            let (mut s2, _) = listener.accept().expect("accept 2");
            let _ = s2.set_read_timeout(Some(Duration::from_secs(2)));
            read_advisor_http_request(&mut s2);
            let bad_advice = serde_json::json!({
                "suggestions": [
                    {
                        "element_ref": "nonexistent-button-999",
                        "evidence_refs": ["finding:VIS-001"],
                        "observed_issue": "Invented control",
                        "proposed_change": "Invented fix",
                        "reason": "Hallucination check",
                        "confidence": 0.5,
                        "review_required": true
                    }
                ]
            })
            .to_string();
            let bad_body = serde_json::json!({
                "candidates": [{
                    "finishReason": "STOP",
                    "content": { "parts": [{ "text": bad_advice }] }
                }]
            })
            .to_string();
            let http_bad = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                bad_body.len(),
                bad_body
            );
            s2.write_all(http_bad.as_bytes()).expect("write 2");
            let _ = s2.flush();
        }
    });

    let mut map = HashMap::new();
    map.insert(
        "GEMINI_API_KEY".to_string(),
        "SYNTHETIC_MOCK_KEY_ABC".to_string(),
    );
    map.insert("QA_AI_MODE".to_string(), "advisory".to_string());
    map.insert("QA_AI_PROVIDER".to_string(), "gemini".to_string());
    map.insert(
        "QA_GEMINI_API_BASE".to_string(),
        format!("http://127.0.0.1:{port}/v1beta"),
    );
    let cfg = AiConfig::from_env_map(&map, AiRunMode::Configured).expect("cfg");

    let (mut report1, index1) = sample_report_and_index();
    apply_ai_advisor(&mut report1, &index1, &cfg, "synthetic");
    assert_eq!(
        report1.ai_advisor.status,
        AiAdvisorStatus::Advised,
        "{:?}",
        report1.ai_advisor.error
    );
    assert_eq!(report1.ai_advisor.input_tokens, Some(310));
    assert_eq!(report1.ai_advisor.output_tokens, Some(75));
    assert_eq!(report1.ai_suggestions.len(), 1);
    assert_eq!(report1.ai_suggestions[0].element_ref, "contrast-defect");
    assert!(report1.ai_suggestions[0].review_required);
    assert_eq!(
        report1.ai_suggestions[0].kind,
        "subjective_ai_recommendation"
    );
    assert!(
        !serde_json::to_string(&report1)
            .unwrap()
            .contains("SYNTHETIC_MOCK_KEY_ABC")
    );

    let (mut report2, index2) = sample_report_and_index();
    let preserved = report2.measured_findings.clone();
    apply_ai_advisor(&mut report2, &index2, &cfg, "synthetic");
    assert_eq!(
        report2.ai_advisor.status,
        AiAdvisorStatus::InvalidModelOutput
    );
    assert!(report2.ai_suggestions.is_empty());
    assert_eq!(report2.measured_findings, preserved);

    server.join().expect("join mock server");
}

#[test]
fn ai_config_debug_redacts_api_key() {
    let cfg = AiConfig {
        mode: AiMode::Advisory,
        provider: APPROVED_AI_PROVIDER.to_string(),
        key_env: APPROVED_GEMINI_KEY_ENV.to_string(),
        model: DEFAULT_GEMINI_MODEL.to_string(),
        api_base: DEFAULT_GEMINI_API_BASE.to_string(),
        allow_cloud: false,
        allowed_providers: vec![APPROVED_AI_PROVIDER.to_string()],
        allowed_data_classes: vec!["synthetic".to_string()],
        fallback: "disabled".to_string(),
        allow_redacted_crops: false,
        budget: AiBudget::default(),
        resolved_api_key: Some("SECRET_SYNTHETIC_KEY_DO_NOT_LOG".to_string()),
    };
    let formatted = format!("{cfg:?}");
    assert!(formatted.contains("[REDACTED]"));
    assert!(!formatted.contains("SECRET_SYNTHETIC_KEY_DO_NOT_LOG"));
}

#[test]
fn vertex_express_aq_key_routes_to_aiplatform_publisher_endpoint() {
    let mut map = HashMap::new();
    map.insert(
        "GEMINI_API_KEY".to_string(),
        "AQ.SyntheticVertexExpressTestKey1234567890".to_string(),
    );
    map.insert("QA_AI_PROVIDER".to_string(), "gemini".to_string());
    map.insert("QA_AI_MODE".to_string(), "advisory".to_string());
    map.insert("QA_AI_ALLOW_CLOUD".to_string(), "true".to_string());
    map.insert(
        "QA_GEMINI_API_BASE".to_string(),
        DEFAULT_GEMINI_API_BASE.to_string(),
    );
    let cfg = AiConfig::from_env_map(&map, AiRunMode::Configured).expect("vertex cfg");
    assert_eq!(cfg.api_base, DEFAULT_VERTEX_EXPRESS_API_BASE);
    assert_eq!(
        validate_api_endpoint(&cfg.api_base).expect("valid vertex endpoint"),
        ValidatedEndpoint::GeminiCloudHttps {
            host: "aiplatform.googleapis.com".to_string(),
            port: 443,
            base_path: "/v1/publishers/google".to_string(),
        }
    );
    assert!(validate_api_endpoint("https://aiplatform.googleapis.com/v1/projects/evil").is_err());
}

#[test]
fn d02_trickle_http_cannot_reset_monotonic_deadline() {
    use super::transport::{HttpEndpoint, HttpTransportError, post_json};
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::thread;
    use std::time::{Duration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop_server = Arc::new(AtomicBool::new(false));
    let flag = stop_server.clone();
    let server = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\n");
            for _ in 0..40 {
                if flag.load(Ordering::Acquire) {
                    break;
                }
                if stream.write_all(b"x").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(30));
            }
        }
    });

    let endpoint = HttpEndpoint::LoopbackHttp {
        addr,
        host_header: addr.to_string(),
        path: "/v1/chat/completions".into(),
    };
    let started = Instant::now();
    let res = post_json(&endpoint, &[], b"{}", Duration::from_millis(250));
    let elapsed = started.elapsed();
    stop_server.store(true, Ordering::Release);
    let _ = server.join();

    assert!(
        matches!(res, Err(HttpTransportError::Timeout(_))),
        "expected Timeout on trickle HTTP, got ok={}",
        res.is_ok()
    );
    assert!(
        elapsed < Duration::from_millis(600),
        "trickle HTTP exceeded 250ms budget: {}ms",
        elapsed.as_millis()
    );
}
