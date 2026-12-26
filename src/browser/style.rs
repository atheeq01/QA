use super::{
    BROWSER_SCHEMA_VERSION, BrowserAttachError, OwnedBrowser, classify_cdp_err, dom::DomInventory,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const MAX_STYLE_CONTROLS: usize = 32;
pub const MAX_STYLE_VALUE_LEN: usize = 128;
pub const STYLE_PROVENANCE_COMPUTED_CSS: &str = "computed_css";
pub const BOUNDS_PROVENANCE_DOM_BOX_MODEL: &str = "dom_box_model";
pub const VIEWPORT_PROVENANCE_LAYOUT_METRICS: &str = "page_layout_metrics";

const ALLOWLISTED_STYLE_PROPERTIES: &[&str] = &[
    "color",
    "background-color",
    "font-family",
    "font-size",
    "font-weight",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "border-top-left-radius",
    "border-top-right-radius",
    "border-bottom-right-radius",
    "border-bottom-left-radius",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StyleField {
    pub value: String,
    pub unit: String,
    pub provenance: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComputedStyleEvidence {
    pub color: StyleField,
    pub background_color: StyleField,
    pub font_family: StyleField,
    pub font_size: StyleField,
    pub font_weight: StyleField,
    pub padding_top: StyleField,
    pub padding_right: StyleField,
    pub padding_bottom: StyleField,
    pub padding_left: StyleField,
    pub border_top_left_radius: StyleField,
    pub border_top_right_radius: StyleField,
    pub border_bottom_right_radius: StyleField,
    pub border_bottom_left_radius: StyleField,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewportMetrics {
    pub unit: String,
    pub scroll_x: f64,
    pub scroll_y: f64,
    pub viewport_width: f64,
    pub viewport_height: f64,
    pub content_width: f64,
    pub content_height: f64,
    pub device_pixel_ratio: f64,
    pub visual_scale: f64,
    pub provenance: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RectBounds {
    pub unit: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlBounds {
    pub viewport_css_px: RectBounds,
    pub document_css_px: RectBounds,
    pub viewport_physical_px: RectBounds,
    pub provenance: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlStyleEvidence {
    pub dom_node_id: i64,
    pub backend_node_id: i64,
    pub tag: String,
    pub role: Option<String>,
    pub test_id: Option<String>,
    pub redacted: bool,
    pub bounds: ControlBounds,
    pub computed_style: ComputedStyleEvidence,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StyleEvidenceReport {
    pub schema_version: u32,
    pub frame_id: String,
    pub observation_revision: u64,
    pub viewport: ViewportMetrics,
    pub controls: Vec<ControlStyleEvidence>,
    pub total_controls_requested: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StyleEvidenceError {
    StaleRevision { expected: u64, actual: u64 },
    WrongFrame { expected: String, actual: String },
    StaleNode { dom_node_id: i64, reason: String },
    Timeout(String),
    Protocol(String),
}

impl StyleEvidenceError {
    pub fn into_attach_error(self) -> BrowserAttachError {
        match self {
            Self::StaleRevision { expected, actual } => BrowserAttachError::Protocol(format!(
                "stale observation revision: expected {expected}, actual {actual}"
            )),
            Self::WrongFrame { expected, actual } => BrowserAttachError::Protocol(format!(
                "wrong frame: expected '{expected}', actual '{actual}'"
            )),
            Self::StaleNode {
                dom_node_id,
                reason,
            } => BrowserAttachError::Protocol(format!("stale DOM node {dom_node_id}: {reason}")),
            Self::Timeout(msg) => BrowserAttachError::Timeout(msg),
            Self::Protocol(msg) => BrowserAttachError::Protocol(msg),
        }
    }
}

fn truncate_style_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= MAX_STYLE_VALUE_LEN {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(MAX_STYLE_VALUE_LEN - 3).collect();
        out.push_str("...");
        out
    }
}

fn infer_length_unit(value: &str, default_unit: &str) -> String {
    let trimmed = value.trim();
    if trimmed.ends_with("px") {
        "px".to_string()
    } else if trimmed.ends_with('%') {
        "%".to_string()
    } else if trimmed.ends_with("rem") {
        "rem".to_string()
    } else if trimmed.ends_with("em") {
        "em".to_string()
    } else {
        default_unit.to_string()
    }
}

fn make_style_field(
    map: &HashMap<String, String>,
    name: &str,
    unit_kind: &str,
) -> Result<StyleField, StyleEvidenceError> {
    let raw = map.get(name).ok_or_else(|| {
        StyleEvidenceError::Protocol(format!(
            "missing allowlisted computed style property '{name}'"
        ))
    })?;
    let value = truncate_style_value(raw);
    let unit = match unit_kind {
        "length" => infer_length_unit(&value, "px"),
        other => other.to_string(),
    };
    Ok(StyleField {
        value,
        unit,
        provenance: STYLE_PROVENANCE_COMPUTED_CSS.to_string(),
    })
}

/// Parses `CSS.getComputedStyleForNode` response into bounded allowlisted fields with `computed_css` provenance.
pub fn parse_computed_style(response: &Value) -> Result<ComputedStyleEvidence, StyleEvidenceError> {
    let entries = response
        .get("computedStyle")
        .and_then(|v| v.as_array())
        .ok_or_else(|| {
            StyleEvidenceError::Protocol(
                "missing computedStyle array in CSS.getComputedStyleForNode".to_string(),
            )
        })?;

    let mut map = HashMap::with_capacity(ALLOWLISTED_STYLE_PROPERTIES.len());
    for entry in entries {
        let Some(name) = entry.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        if !ALLOWLISTED_STYLE_PROPERTIES.contains(&name) {
            continue;
        }
        if let Some(val) = entry.get("value").and_then(|v| v.as_str()) {
            map.insert(name.to_string(), val.to_string());
        }
    }

    Ok(ComputedStyleEvidence {
        color: make_style_field(&map, "color", "css_color")?,
        background_color: make_style_field(&map, "background-color", "css_color")?,
        font_family: make_style_field(&map, "font-family", "font_family_list")?,
        font_size: make_style_field(&map, "font-size", "length")?,
        font_weight: make_style_field(&map, "font-weight", "css_weight")?,
        padding_top: make_style_field(&map, "padding-top", "length")?,
        padding_right: make_style_field(&map, "padding-right", "length")?,
        padding_bottom: make_style_field(&map, "padding-bottom", "length")?,
        padding_left: make_style_field(&map, "padding-left", "length")?,
        border_top_left_radius: make_style_field(&map, "border-top-left-radius", "length")?,
        border_top_right_radius: make_style_field(&map, "border-top-right-radius", "length")?,
        border_bottom_right_radius: make_style_field(&map, "border-bottom-right-radius", "length")?,
        border_bottom_left_radius: make_style_field(&map, "border-bottom-left-radius", "length")?,
    })
}

/// Parses `Page.getLayoutMetrics` into explicit CSS-pixel viewport and scroll metrics.
pub fn parse_viewport_metrics(
    response: &Value,
    emulated_dpr: Option<f64>,
) -> Result<ViewportMetrics, StyleEvidenceError> {
    let css_layout = response.get("cssLayoutViewport").ok_or_else(|| {
        StyleEvidenceError::Protocol(
            "missing cssLayoutViewport in Page.getLayoutMetrics".to_string(),
        )
    })?;
    let css_visual = response.get("cssVisualViewport").ok_or_else(|| {
        StyleEvidenceError::Protocol(
            "missing cssVisualViewport in Page.getLayoutMetrics".to_string(),
        )
    })?;
    let css_content = response.get("cssContentSize").ok_or_else(|| {
        StyleEvidenceError::Protocol("missing cssContentSize in Page.getLayoutMetrics".to_string())
    })?;

    let scroll_x = css_visual
        .get("pageX")
        .or_else(|| css_layout.get("pageX"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let scroll_y = css_visual
        .get("pageY")
        .or_else(|| css_layout.get("pageY"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let viewport_width = css_layout
        .get("clientWidth")
        .and_then(|v| v.as_f64())
        .filter(|&w| w > 0.0)
        .ok_or_else(|| {
            StyleEvidenceError::Protocol(
                "invalid cssLayoutViewport.clientWidth in Page.getLayoutMetrics".to_string(),
            )
        })?;
    let viewport_height = css_layout
        .get("clientHeight")
        .and_then(|v| v.as_f64())
        .filter(|&h| h > 0.0)
        .ok_or_else(|| {
            StyleEvidenceError::Protocol(
                "invalid cssLayoutViewport.clientHeight in Page.getLayoutMetrics".to_string(),
            )
        })?;
    let content_width = css_content
        .get("width")
        .and_then(|v| v.as_f64())
        .unwrap_or(viewport_width);
    let content_height = css_content
        .get("height")
        .and_then(|v| v.as_f64())
        .unwrap_or(viewport_height);
    let visual_scale = css_visual
        .get("scale")
        .and_then(|v| v.as_f64())
        .filter(|&s| s > 0.0)
        .unwrap_or(1.0);

    let inferred_dpr = response
        .pointer("/layoutViewport/clientWidth")
        .and_then(|v| v.as_f64())
        .filter(|&phys_w| phys_w > 0.0)
        .map(|phys_w| phys_w / viewport_width)
        .filter(|&r| r > 0.0)
        .unwrap_or(1.0);
    let device_pixel_ratio = emulated_dpr.filter(|&d| d > 0.0).unwrap_or(inferred_dpr);

    Ok(ViewportMetrics {
        unit: "css_px".to_string(),
        scroll_x,
        scroll_y,
        viewport_width,
        viewport_height,
        content_width,
        content_height,
        device_pixel_ratio,
        visual_scale,
        provenance: VIEWPORT_PROVENANCE_LAYOUT_METRICS.to_string(),
    })
}

/// Parses `DOM.getBoxModel` border quad into explicit CSS-pixel and physical-pixel bounds.
pub fn parse_box_model_bounds(
    response: &Value,
    viewport: &ViewportMetrics,
) -> Result<ControlBounds, StyleEvidenceError> {
    let quad = response
        .pointer("/model/border")
        .or_else(|| response.pointer("/model/content"))
        .and_then(|v| v.as_array())
        .filter(|arr| arr.len() >= 8)
        .ok_or_else(|| {
            StyleEvidenceError::Protocol(
                "missing border/content quad in DOM.getBoxModel".to_string(),
            )
        })?;

    let mut xs = [0.0_f64; 4];
    let mut ys = [0.0_f64; 4];
    for i in 0..4 {
        xs[i] = quad[i * 2].as_f64().ok_or_else(|| {
            StyleEvidenceError::Protocol("non-numeric x coordinate in DOM.getBoxModel".to_string())
        })?;
        ys[i] = quad[i * 2 + 1].as_f64().ok_or_else(|| {
            StyleEvidenceError::Protocol("non-numeric y coordinate in DOM.getBoxModel".to_string())
        })?;
    }

    let min_x = xs.into_iter().fold(f64::INFINITY, f64::min);
    let max_x = xs.into_iter().fold(f64::NEG_INFINITY, f64::max);
    let min_y = ys.into_iter().fold(f64::INFINITY, f64::min);
    let max_y = ys.into_iter().fold(f64::NEG_INFINITY, f64::max);
    let width = (max_x - min_x).max(0.0);
    let height = (max_y - min_y).max(0.0);
    let dpr = viewport.device_pixel_ratio;

    Ok(ControlBounds {
        viewport_css_px: RectBounds {
            unit: "css_px".to_string(),
            x: min_x,
            y: min_y,
            width,
            height,
        },
        document_css_px: RectBounds {
            unit: "css_px".to_string(),
            x: min_x + viewport.scroll_x,
            y: min_y + viewport.scroll_y,
            width,
            height,
        },
        viewport_physical_px: RectBounds {
            unit: "physical_px".to_string(),
            x: min_x * dpr,
            y: min_y * dpr,
            width: width * dpr,
            height: height * dpr,
        },
        provenance: BOUNDS_PROVENANCE_DOM_BOX_MODEL.to_string(),
    })
}

fn classify_node_cdp_err(dom_node_id: i64, msg: String) -> StyleEvidenceError {
    if msg.contains("timed out") {
        StyleEvidenceError::Timeout(msg)
    } else if msg.contains("Could not find node")
        || msg.contains("No node with given id")
        || msg.contains("Could not compute box model")
        || msg.contains("Node is not an Element")
    {
        StyleEvidenceError::StaleNode {
            dom_node_id,
            reason: msg,
        }
    } else {
        StyleEvidenceError::Protocol(msg)
    }
}

impl OwnedBrowser {
    /// Captures bounded read-only computed styles, CSS/physical bounds, DPR, and scroll metadata.
    pub fn inspect_style_evidence(
        &mut self,
        inventory: &DomInventory,
        expected_frame_id: &str,
        expected_revision: u64,
        timeout: Duration,
    ) -> Result<StyleEvidenceReport, StyleEvidenceError> {
        self.inspect_style_evidence_with_dpr(
            inventory,
            expected_frame_id,
            expected_revision,
            None,
            timeout,
        )
    }

    pub(crate) fn inspect_style_evidence_with_dpr(
        &mut self,
        inventory: &DomInventory,
        expected_frame_id: &str,
        expected_revision: u64,
        emulated_dpr: Option<f64>,
        timeout: Duration,
    ) -> Result<StyleEvidenceReport, StyleEvidenceError> {
        let actual_frame = self
            .current_frame_id()
            .ok_or_else(|| {
                StyleEvidenceError::Protocol(
                    "browser is not attached to a verified frame".to_string(),
                )
            })?
            .to_string();
        if actual_frame != expected_frame_id {
            return Err(StyleEvidenceError::WrongFrame {
                expected: expected_frame_id.to_string(),
                actual: actual_frame,
            });
        }
        if inventory.frame_id != expected_frame_id {
            return Err(StyleEvidenceError::WrongFrame {
                expected: expected_frame_id.to_string(),
                actual: inventory.frame_id.clone(),
            });
        }

        let actual_rev = self.observation_revision();
        if actual_rev == 0 {
            return Err(StyleEvidenceError::Protocol(
                "observation revision is uninitialized".to_string(),
            ));
        }
        if actual_rev != expected_revision {
            return Err(StyleEvidenceError::StaleRevision {
                expected: expected_revision,
                actual: actual_rev,
            });
        }
        if inventory.observation_revision != expected_revision {
            return Err(StyleEvidenceError::StaleRevision {
                expected: expected_revision,
                actual: inventory.observation_revision,
            });
        }

        let deadline = Instant::now() + timeout;
        let cdp = self
            .cdp_mut()
            .map_err(|e| StyleEvidenceError::Protocol(format!("{e:?}")))?;

        cdp.send_command("CSS.enable", serde_json::json!({}), deadline)
            .map_err(|m| match classify_cdp_err(m) {
                BrowserAttachError::Timeout(t) => StyleEvidenceError::Timeout(t),
                BrowserAttachError::Protocol(p) | BrowserAttachError::WrongTarget(p) => {
                    StyleEvidenceError::Protocol(p)
                }
            })?;

        let layout_metrics = cdp
            .send_command("Page.getLayoutMetrics", serde_json::json!({}), deadline)
            .map_err(|m| match classify_cdp_err(m) {
                BrowserAttachError::Timeout(t) => StyleEvidenceError::Timeout(t),
                BrowserAttachError::Protocol(p) | BrowserAttachError::WrongTarget(p) => {
                    StyleEvidenceError::Protocol(p)
                }
            })?;
        let viewport = parse_viewport_metrics(&layout_metrics, emulated_dpr)?;

        let total_controls_requested = inventory.controls.len();
        let truncated = inventory.truncated || total_controls_requested > MAX_STYLE_CONTROLS;

        let mut controls = Vec::with_capacity(total_controls_requested.min(MAX_STYLE_CONTROLS));
        for ctrl in inventory.controls.iter().take(MAX_STYLE_CONTROLS) {
            if ctrl.dom_node_id <= 0 {
                return Err(StyleEvidenceError::StaleNode {
                    dom_node_id: ctrl.dom_node_id,
                    reason: "dom_node_id must be positive".to_string(),
                });
            }

            let style_res = cdp
                .send_command(
                    "CSS.getComputedStyleForNode",
                    serde_json::json!({ "nodeId": ctrl.dom_node_id }),
                    deadline,
                )
                .map_err(|m| classify_node_cdp_err(ctrl.dom_node_id, m))?;
            let computed_style = parse_computed_style(&style_res)?;

            let box_res = cdp
                .send_command(
                    "DOM.getBoxModel",
                    serde_json::json!({ "nodeId": ctrl.dom_node_id }),
                    deadline,
                )
                .map_err(|m| classify_node_cdp_err(ctrl.dom_node_id, m))?;
            let bounds = parse_box_model_bounds(&box_res, &viewport)?;

            controls.push(ControlStyleEvidence {
                dom_node_id: ctrl.dom_node_id,
                backend_node_id: ctrl.backend_node_id,
                tag: ctrl.tag.clone(),
                role: ctrl.role.clone(),
                test_id: ctrl.test_id.clone(),
                redacted: ctrl.redacted,
                bounds,
                computed_style,
            });
        }

        Ok(StyleEvidenceReport {
            schema_version: BROWSER_SCHEMA_VERSION,
            frame_id: expected_frame_id.to_string(),
            observation_revision: expected_revision,
            viewport,
            controls,
            total_controls_requested,
            truncated,
        })
    }

    /// Fixed internal test-only helper to set DPR and scroll offset deterministically.
    #[cfg(test)]
    pub(crate) fn set_test_dpr_and_scroll(
        &mut self,
        dpr: f64,
        scroll_delta_y: f64,
        timeout: Duration,
    ) -> Result<(), BrowserAttachError> {
        let deadline = Instant::now() + timeout;
        let cdp = self.cdp_mut()?;
        cdp.send_command(
            "Emulation.setDeviceMetricsOverride",
            serde_json::json!({
                "width": 1280,
                "height": 800,
                "deviceScaleFactor": dpr,
                "mobile": false,
            }),
            deadline,
        )
        .map_err(classify_cdp_err)?;

        if scroll_delta_y != 0.0 {
            cdp.send_command(
                "Input.dispatchMouseEvent",
                serde_json::json!({
                    "type": "mouseWheel",
                    "x": 100,
                    "y": 100,
                    "deltaX": 0.0,
                    "deltaY": scroll_delta_y,
                }),
                deadline,
            )
            .map_err(classify_cdp_err)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::tests::read_fixture_request;
    use crate::browser::{dom::ControlSummary, next_browser_run_id, resolve_browser_data_root};
    use std::fs;
    use std::io::Write;
    use std::net::TcpListener;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    const STYLE_SYNTHETIC_HTML: &str = r#"<!doctype html>
<html>
<head>
<style>
  body {
    margin: 0;
    font-family: system-ui, sans-serif;
    background: #f5f7f5;
    color: #172e2a;
  }
  main {
    margin: 0;
    padding: 0;
    height: 2400px;
  }
  #styled-btn {
    position: absolute;
    left: 40px;
    top: 320px;
    color: #172e2a;
    background-color: #ffffff;
    font-size: 16px;
    font-weight: 600;
    padding: 12px 20px;
    border-radius: 8px;
    border: 0;
  }
  #secret-input {
    position: absolute;
    left: 40px;
    top: 400px;
    color: #111111;
    background-color: #eeeeee;
    font-size: 14px;
    padding: 6px 10px;
    border-radius: 4px;
  }
</style>
</head>
<body>
  <main data-testid="app-ready">
    <button id="styled-btn" data-testid="styled-button">Styled button</button>
    <input id="secret-input" type="password" data-testid="synthetic-secret" aria-label="Synthetic token" value="SYNTHETIC_TEST_SECRET_VALUE" readonly />
  </main>
</body>
</html>"#;

    #[test]
    fn parses_allowlisted_computed_styles_with_provenance_and_units() {
        let cdp_resp = serde_json::json!({
            "computedStyle": [
                { "name": "color", "value": "rgb(23, 46, 42)" },
                { "name": "background-color", "value": "rgb(255, 255, 255)" },
                { "name": "font-family", "value": "system-ui, sans-serif" },
                { "name": "font-size", "value": "16px" },
                { "name": "font-weight", "value": "600" },
                { "name": "padding-top", "value": "12px" },
                { "name": "padding-right", "value": "20px" },
                { "name": "padding-bottom", "value": "12px" },
                { "name": "padding-left", "value": "20px" },
                { "name": "border-top-left-radius", "value": "8px" },
                { "name": "border-top-right-radius", "value": "8px" },
                { "name": "border-bottom-right-radius", "value": "8px" },
                { "name": "border-bottom-left-radius", "value": "8px" },
                { "name": "unlisted-secret-prop", "value": "ignored" }
            ]
        });

        let parsed = parse_computed_style(&cdp_resp).expect("parse computed styles");
        assert_eq!(parsed.color.value, "rgb(23, 46, 42)");
        assert_eq!(parsed.color.unit, "css_color");
        assert_eq!(parsed.color.provenance, STYLE_PROVENANCE_COMPUTED_CSS);
        assert_eq!(parsed.padding_top.value, "12px");
        assert_eq!(parsed.padding_top.unit, "px");
        assert_eq!(parsed.padding_top.provenance, STYLE_PROVENANCE_COMPUTED_CSS);
        assert_eq!(parsed.border_top_left_radius.value, "8px");
        assert_eq!(parsed.border_top_left_radius.unit, "px");
        assert_eq!(
            parsed.border_top_left_radius.provenance,
            STYLE_PROVENANCE_COMPUTED_CSS
        );
    }

    #[test]
    fn truncates_oversized_style_values() {
        let long_family = "a, ".repeat(80);
        let cdp_resp = serde_json::json!({
            "computedStyle": [
                { "name": "color", "value": "rgb(0, 0, 0)" },
                { "name": "background-color", "value": "rgb(255, 255, 255)" },
                { "name": "font-family", "value": long_family },
                { "name": "font-size", "value": "16px" },
                { "name": "font-weight", "value": "400" },
                { "name": "padding-top", "value": "0px" },
                { "name": "padding-right", "value": "0px" },
                { "name": "padding-bottom", "value": "0px" },
                { "name": "padding-left", "value": "0px" },
                { "name": "border-top-left-radius", "value": "0px" },
                { "name": "border-top-right-radius", "value": "0px" },
                { "name": "border-bottom-right-radius", "value": "0px" },
                { "name": "border-bottom-left-radius", "value": "0px" }
            ]
        });
        let parsed = parse_computed_style(&cdp_resp).expect("parse long font-family");
        assert!(parsed.font_family.value.chars().count() <= MAX_STYLE_VALUE_LEN);
        assert!(parsed.font_family.value.ends_with("..."));
    }

    #[test]
    fn converts_css_bounds_to_document_and_physical_coordinates() {
        let layout_resp = serde_json::json!({
            "cssLayoutViewport": { "pageX": 0.0, "pageY": 100.0, "clientWidth": 1280.0, "clientHeight": 800.0 },
            "cssVisualViewport": { "pageX": 0.0, "pageY": 100.0, "clientWidth": 1280.0, "clientHeight": 800.0, "scale": 1.0 },
            "cssContentSize": { "width": 1280.0, "height": 2400.0 },
            "layoutViewport": { "pageX": 0.0, "pageY": 200.0, "clientWidth": 2560.0, "clientHeight": 1600.0 }
        });
        let viewport = parse_viewport_metrics(&layout_resp, Some(2.0)).expect("viewport");
        assert_eq!(viewport.unit, "css_px");
        assert_eq!(viewport.scroll_y, 100.0);
        assert_eq!(viewport.device_pixel_ratio, 2.0);
        assert_eq!(viewport.provenance, VIEWPORT_PROVENANCE_LAYOUT_METRICS);

        let box_resp = serde_json::json!({
            "model": {
                "border": [40.0, 220.0, 140.0, 220.0, 140.0, 260.0, 40.0, 260.0]
            }
        });
        let bounds = parse_box_model_bounds(&box_resp, &viewport).expect("bounds");
        assert_eq!(bounds.provenance, BOUNDS_PROVENANCE_DOM_BOX_MODEL);
        assert_eq!(bounds.viewport_css_px.unit, "css_px");
        assert_eq!(bounds.viewport_css_px.x, 40.0);
        assert_eq!(bounds.viewport_css_px.y, 220.0);
        assert_eq!(bounds.viewport_css_px.width, 100.0);
        assert_eq!(bounds.viewport_css_px.height, 40.0);

        assert_eq!(bounds.document_css_px.unit, "css_px");
        assert_eq!(bounds.document_css_px.y, 320.0);

        assert_eq!(bounds.viewport_physical_px.unit, "physical_px");
        assert_eq!(bounds.viewport_physical_px.x, 80.0);
        assert_eq!(bounds.viewport_physical_px.y, 440.0);
        assert_eq!(bounds.viewport_physical_px.width, 200.0);
        assert_eq!(bounds.viewport_physical_px.height, 80.0);
    }

    #[test]
    fn real_chrome_style_bounds_dpr_scroll_and_stale_fail_closed() {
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
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            STYLE_SYNTHETIC_HTML.len(),
                            STYLE_SYNTHETIC_HTML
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

        let data_root = resolve_browser_data_root().expect("browser data root");
        fs::create_dir_all(&data_root).expect("create browser data root");
        let profile_dir = data_root.join(format!("{}-style-test", next_browser_run_id()));

        let mut browser =
            OwnedBrowser::launch(&profile_dir, Duration::from_secs(10)).expect("launch Chrome");
        browser
            .attach_and_verify_fixture(&url, Duration::from_secs(10))
            .expect("attach to synthetic fixture");

        let inv = browser
            .inspect_dom_inventory(Duration::from_secs(5))
            .expect("dom inventory");
        let frame_id = inv.frame_id.clone();
        let rev = inv.observation_revision;

        // 1. Baseline style and bounds at DPR=1, scroll_y=0
        let baseline = browser
            .inspect_style_evidence(&inv, &frame_id, rev, Duration::from_secs(5))
            .expect("baseline style evidence");
        let base_json = serde_json::to_string(&baseline).expect("serialize baseline");
        assert!(!base_json.contains("SYNTHETIC_TEST_SECRET_VALUE"));

        let btn_base = baseline
            .controls
            .iter()
            .find(|c| c.test_id.as_deref() == Some("styled-button"))
            .expect("styled-button present");
        assert_eq!(btn_base.computed_style.color.value, "rgb(23, 46, 42)");
        assert_eq!(
            btn_base.computed_style.color.provenance,
            STYLE_PROVENANCE_COMPUTED_CSS
        );
        assert_eq!(btn_base.computed_style.font_size.value, "16px");
        assert_eq!(btn_base.computed_style.font_size.unit, "px");
        assert_eq!(btn_base.computed_style.padding_top.value, "12px");
        assert_eq!(btn_base.computed_style.padding_left.value, "20px");
        assert_eq!(btn_base.computed_style.border_top_left_radius.value, "8px");
        assert_eq!(btn_base.bounds.viewport_css_px.x, 40.0);
        assert_eq!(btn_base.bounds.viewport_css_px.y, 320.0);
        assert_eq!(btn_base.bounds.document_css_px.y, 320.0);

        let secret_ctrl = baseline
            .controls
            .iter()
            .find(|c| c.test_id.as_deref() == Some("synthetic-secret"))
            .expect("synthetic-secret present");
        assert!(secret_ctrl.redacted);

        // 2. Deterministic DPR=2.0 and scroll_delta_y=120.0 case
        browser
            .set_test_dpr_and_scroll(2.0, 120.0, Duration::from_secs(5))
            .expect("set DPR and scroll");
        thread::sleep(Duration::from_millis(150));

        let scrolled = browser
            .inspect_style_evidence_with_dpr(
                &inv,
                &frame_id,
                rev,
                Some(2.0),
                Duration::from_secs(5),
            )
            .expect("scrolled style evidence");
        assert!(
            scrolled.viewport.scroll_y > 0.0,
            "expected positive scroll_y after mouseWheel, got {}",
            scrolled.viewport.scroll_y
        );
        assert_eq!(scrolled.viewport.device_pixel_ratio, 2.0);

        let btn_scrolled = scrolled
            .controls
            .iter()
            .find(|c| c.test_id.as_deref() == Some("styled-button"))
            .expect("styled-button present after scroll");
        assert!(
            btn_scrolled.bounds.viewport_css_px.y < btn_base.bounds.viewport_css_px.y,
            "viewport y should decrease after scrolling down"
        );
        assert!(
            (btn_scrolled.bounds.document_css_px.y - 320.0).abs() <= 1.5,
            "document y should remain ~320.0, got {}",
            btn_scrolled.bounds.document_css_px.y
        );
        assert!(
            (btn_scrolled.bounds.viewport_physical_px.y
                - btn_scrolled.bounds.viewport_css_px.y * 2.0)
                .abs()
                <= 0.01
        );

        // 3. Fail-closed checks: wrong frame, stale revision, stale DOM node ID
        assert_eq!(
            browser.inspect_style_evidence(&inv, "FRAME_OTHER", rev, Duration::from_secs(5)),
            Err(StyleEvidenceError::WrongFrame {
                expected: "FRAME_OTHER".to_string(),
                actual: frame_id.clone(),
            })
        );
        assert_eq!(
            browser.inspect_style_evidence(&inv, &frame_id, rev + 1, Duration::from_secs(5)),
            Err(StyleEvidenceError::StaleRevision {
                expected: rev + 1,
                actual: rev,
            })
        );

        let mut stale_inv = inv.clone();
        stale_inv.controls = vec![ControlSummary {
            dom_node_id: 999_999,
            backend_node_id: 999_999,
            ax_node_id: None,
            tag: "button".to_string(),
            role: Some("button".to_string()),
            accessible_name: Some("Missing".to_string()),
            test_id: Some("missing".to_string()),
            input_type: None,
            disabled: false,
            redacted: false,
        }];
        let stale_node_err = browser
            .inspect_style_evidence(&stale_inv, &frame_id, rev, Duration::from_secs(5))
            .expect_err("stale node ID must fail closed");
        assert!(matches!(
            stale_node_err,
            StyleEvidenceError::StaleNode {
                dom_node_id: 999_999,
                ..
            }
        ));

        let cleanup = browser.close();
        stop.store(true, Ordering::Relaxed);
        let _ = server.join();

        assert!(cleanup.is_complete(), "{cleanup:?}");
        assert!(!Path::new(&profile_dir).exists());
    }
}
