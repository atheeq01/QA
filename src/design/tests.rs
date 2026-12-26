use super::*;
use crate::browser::style::{
    BOUNDS_PROVENANCE_DOM_BOX_MODEL, ComputedStyleEvidence, ControlBounds,
    STYLE_PROVENANCE_COMPUTED_CSS, StyleField, VIEWPORT_PROVENANCE_LAYOUT_METRICS,
};

fn sf(val: &str, unit: &str) -> StyleField {
    StyleField {
        value: val.to_string(),
        unit: unit.to_string(),
        provenance: STYLE_PROVENANCE_COMPUTED_CSS.to_string(),
    }
}

fn make_style(fg: &str, bg: &str, font_size: &str, font_unit: &str) -> ComputedStyleEvidence {
    ComputedStyleEvidence {
        color: sf(fg, "css_color"),
        background_color: sf(bg, "css_color"),
        font_family: sf("system-ui, sans-serif", "font_family_list"),
        font_size: sf(font_size, font_unit),
        font_weight: sf("400", "css_weight"),
        padding_top: sf("8px", "px"),
        padding_right: sf("12px", "px"),
        padding_bottom: sf("8px", "px"),
        padding_left: sf("12px", "px"),
        border_top_left_radius: sf("4px", "px"),
        border_top_right_radius: sf("4px", "px"),
        border_bottom_right_radius: sf("4px", "px"),
        border_bottom_left_radius: sf("4px", "px"),
    }
}

fn make_bounds(x: f64, y: f64, w: f64, h: f64) -> ControlBounds {
    let r = RectBounds {
        unit: "css_px".to_string(),
        x,
        y,
        width: w,
        height: h,
    };
    ControlBounds {
        viewport_css_px: r.clone(),
        document_css_px: r,
        viewport_physical_px: RectBounds {
            unit: "physical_px".to_string(),
            x,
            y,
            width: w,
            height: h,
        },
        provenance: BOUNDS_PROVENANCE_DOM_BOX_MODEL.to_string(),
    }
}

#[test]
fn detects_seeded_contrast_defect_uncertain_backdrop_layout_and_redaction_offline() {
    let inv = DomInventory {
        schema_version: 1,
        frame_id: "FRAME_MAIN".to_string(),
        observation_revision: 3,
        login_marker_verified: true,
        dashboard_marker_verified: false,
        controls: vec![
            ControlSummary {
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
            },
            ControlSummary {
                dom_node_id: 2,
                backend_node_id: 20,
                ax_node_id: Some("ax-2".to_string()),
                tag: "section".to_string(),
                role: Some("region".to_string()),
                accessible_name: Some("Login".to_string()),
                test_id: Some("login-page".to_string()),
                input_type: None,
                disabled: false,
                redacted: false,
            },
            ControlSummary {
                dom_node_id: 3,
                backend_node_id: 30,
                ax_node_id: Some("ax-3".to_string()),
                tag: "button".to_string(),
                role: Some("button".to_string()),
                accessible_name: Some("Tiny".to_string()),
                test_id: Some("tiny-btn".to_string()),
                input_type: None,
                disabled: false,
                redacted: false,
            },
            ControlSummary {
                dom_node_id: 4,
                backend_node_id: 40,
                ax_node_id: Some("ax-4".to_string()),
                tag: "input".to_string(),
                role: Some("textbox".to_string()),
                accessible_name: Some("[REDACTED]".to_string()),
                test_id: Some("synthetic-secret".to_string()),
                input_type: Some("password".to_string()),
                disabled: false,
                redacted: true,
            },
        ],
        total_controls_matched: 4,
        total_dom_nodes_visited: 12,
        truncated: false,
    };

    let style = StyleEvidenceReport {
        schema_version: 1,
        frame_id: "FRAME_MAIN".to_string(),
        observation_revision: 3,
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
        controls: vec![
            ControlStyleEvidence {
                dom_node_id: 1,
                backend_node_id: 10,
                tag: "p".to_string(),
                role: None,
                test_id: Some("contrast-defect".to_string()),
                redacted: false,
                bounds: make_bounds(40.0, 80.0, 300.0, 24.0),
                computed_style: make_style(
                    "rgb(215, 217, 215)",
                    "rgb(255, 255, 255)",
                    "16px",
                    "px",
                ),
            },
            ControlStyleEvidence {
                dom_node_id: 2,
                backend_node_id: 20,
                tag: "section".to_string(),
                role: Some("region".to_string()),
                test_id: Some("login-page".to_string()),
                redacted: false,
                bounds: make_bounds(20.0, 20.0, 600.0, 400.0),
                computed_style: make_style("rgb(23, 46, 42)", "rgba(0, 0, 0, 0)", "16px", "px"),
            },
            ControlStyleEvidence {
                dom_node_id: 3,
                backend_node_id: 30,
                tag: "button".to_string(),
                role: Some("button".to_string()),
                test_id: Some("tiny-btn".to_string()),
                redacted: false,
                bounds: make_bounds(40.0, 140.0, 18.0, 18.0),
                computed_style: make_style("rgb(255, 255, 255)", "rgb(23, 107, 77)", "10px", "px"),
            },
            ControlStyleEvidence {
                dom_node_id: 4,
                backend_node_id: 40,
                tag: "input".to_string(),
                role: Some("textbox".to_string()),
                test_id: Some("synthetic-secret".to_string()),
                redacted: true,
                bounds: make_bounds(40.0, 200.0, 200.0, 32.0),
                computed_style: make_style("rgb(1, 2, 3)", "rgb(4, 5, 6)", "14px", "px"),
            },
        ],
        total_controls_requested: 4,
        truncated: false,
    };

    let report = evaluate_design_rules(&inv, &style, None).expect("evaluate rules");
    assert_eq!(report.counts.redacted_controls_excluded, 1);
    assert_eq!(report.counts.controls_evaluated, 3);
    assert_eq!(
        report.ai_advisor.status,
        crate::ai::AiAdvisorStatus::Disabled
    );

    // Redacted control must never appear in palette, contrast, or findings.
    let json = serde_json::to_string(&report).expect("serialize");
    assert!(!json.contains("synthetic-secret"));
    assert!(!json.contains("#010203"));

    // Seeded low-contrast defect found deterministically.
    assert!(report.measured_findings.iter().any(|f| {
        f.element_ref.as_deref() == Some("contrast-defect")
            && f.category == DesignCategory::Contrast
            && f.status == FindingStatus::MeasuredViolation
    }));

    // Transparent backdrop labeled uncertain rather than false pass/fail.
    assert!(report.measured_findings.iter().any(|f| {
        f.element_ref.as_deref() == Some("login-page")
            && f.category == DesignCategory::Contrast
            && f.status == FindingStatus::Uncertain
            && f.uncertainty.is_some()
    }));

    // Small font-size (<12px) and small hit-target (<24x24) caught on tiny-btn.
    assert!(report.measured_findings.iter().any(|f| {
        f.element_ref.as_deref() == Some("tiny-btn")
            && f.category == DesignCategory::Typography
            && f.status == FindingStatus::MeasuredViolation
    }));
    assert!(report.measured_findings.iter().any(|f| {
        f.element_ref.as_deref() == Some("tiny-btn")
            && f.category == DesignCategory::Layout
            && f.status == FindingStatus::MeasuredViolation
    }));
}

#[test]
fn rejects_mismatched_frame_or_revision() {
    let inv = DomInventory {
        schema_version: 1,
        frame_id: "F1".to_string(),
        observation_revision: 1,
        login_marker_verified: true,
        dashboard_marker_verified: false,
        controls: Vec::new(),
        total_controls_matched: 0,
        total_dom_nodes_visited: 1,
        truncated: false,
    };
    let style = StyleEvidenceReport {
        schema_version: 1,
        frame_id: "F1".to_string(),
        observation_revision: 2,
        viewport: ViewportMetrics {
            unit: "css_px".to_string(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            viewport_width: 800.0,
            viewport_height: 600.0,
            content_width: 800.0,
            content_height: 600.0,
            device_pixel_ratio: 1.0,
            visual_scale: 1.0,
            provenance: VIEWPORT_PROVENANCE_LAYOUT_METRICS.to_string(),
        },
        controls: Vec::new(),
        total_controls_requested: 0,
        truncated: false,
    };
    assert!(evaluate_design_rules(&inv, &style, None).is_err());
}
