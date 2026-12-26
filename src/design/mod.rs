use crate::ai::{AiAdvisorOutcome, AiConfig, AiRunMode, apply_ai_advisor};
use crate::browser::{
    BrowserSmokeStatus,
    dom::{BrowserInspectReport, ControlSummary, DomInventory, run_browser_inspect_for_url},
    style::{ControlStyleEvidence, RectBounds, StyleEvidenceReport, ViewportMetrics},
    visual::VisualEvidenceReport,
};
use crate::runtime;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::time::{Duration, Instant};

pub const DESIGN_SCHEMA_VERSION: u32 = 1;
pub const WCAG_AA_NORMAL_CONTRAST: f64 = 4.5;
pub const WCAG_AA_LARGE_CONTRAST: f64 = 3.0;
pub const MIN_READABLE_FONT_PX: f64 = 12.0;
pub const MIN_TARGET_SIZE_CSS_PX: f64 = 24.0;
const NEAR_DUPLICATE_RGB_DISTANCE: f64 = 24.0;
const MAX_SAMPLE_ELEMENTS_PER_COLOR: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesignCategory {
    Palette,
    Contrast,
    Typography,
    Layout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    MeasuredRule,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingStatus {
    MeasuredViolation,
    NeedsReview,
    Uncertain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaletteEntry {
    pub hex: String,
    pub rgb: [u8; 3],
    pub occurrences: usize,
    pub roles: Vec<String>,
    pub sample_elements: Vec<String>,
    pub provenance: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContrastMeasurement {
    pub element_ref: String,
    pub foreground_raw: String,
    pub background_raw: String,
    pub foreground_hex: Option<String>,
    pub background_hex: Option<String>,
    pub ratio: Option<f64>,
    pub required_ratio: f64,
    pub is_large_text: bool,
    pub status: FindingStatus,
    pub provenance: String,
    pub uncertainty: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesignFinding {
    pub id: String,
    pub category: DesignCategory,
    pub kind: FindingKind,
    pub status: FindingStatus,
    pub element_ref: Option<String>,
    pub evidence_refs: Vec<String>,
    pub observed: String,
    pub recommendation: String,
    pub uncertainty: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiSuggestion {
    pub element_ref: String,
    pub evidence_refs: Vec<String>,
    pub observed_issue: String,
    pub proposed_change: String,
    pub reason: String,
    pub confidence: f64,
    pub review_required: bool,
    pub kind: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesignSummaryCounts {
    pub measured_violations: usize,
    pub needs_review: usize,
    pub uncertain: usize,
    pub ai_suggestions: usize,
    pub palette_colors: usize,
    pub controls_evaluated: usize,
    pub redacted_controls_excluded: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesignReviewReport {
    pub schema_version: u32,
    pub frame_id: String,
    pub observation_revision: u64,
    pub screen_purpose: String,
    pub screenshot_evidence_ref: Option<String>,
    pub overlay_evidence_ref: Option<String>,
    pub truncated_observation: bool,
    pub counts: DesignSummaryCounts,
    pub palette: Vec<PaletteEntry>,
    pub contrast_measurements: Vec<ContrastMeasurement>,
    pub measured_findings: Vec<DesignFinding>,
    pub uncertainty_notes: Vec<String>,
    pub ai_advisor: AiAdvisorOutcome,
    pub ai_suggestions: Vec<AiSuggestion>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserDesignCliReport {
    pub schema_version: u32,
    pub run_id: String,
    pub status: BrowserSmokeStatus,
    pub url: String,
    pub dom_ready_verified: bool,
    pub cleanup_confirmed: bool,
    pub profile_removed: bool,
    pub debug_port_closed: bool,
    pub duration_ms: u64,
    pub design_review: Option<DesignReviewReport>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PromptControlSummary {
    pub element_ref: String,
    pub tag: String,
    pub role: Option<String>,
    pub disabled: bool,
    pub foreground: String,
    pub background: String,
    pub font_size: String,
    pub font_weight: String,
    pub bounds_css_px: RectBounds,
    pub evidence_refs: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ObservationIndex {
    pub screen_purpose: String,
    pub frame_id: String,
    pub observation_revision: u64,
    pub allowed_element_refs: BTreeSet<String>,
    pub allowed_evidence_refs: BTreeSet<String>,
    pub prompt_controls: Vec<PromptControlSummary>,
    pub screenshot_path: Option<String>,
    pub visual_has_unmasked_redacted: bool,
    pub target_crop_physical_px: Option<RectBounds>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParsedCssColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub alpha: f64,
}

impl ParsedCssColor {
    pub fn hex_rgb(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    pub fn is_opaque(self) -> bool {
        (self.alpha - 1.0).abs() < 1e-6
    }
}

/// Parses CSS `rgb()`, `rgba()`, `#rgb`, `#rrggbb`, `#rrggbbaa`, and `transparent`.
pub fn parse_css_color(raw: &str) -> Option<ParsedCssColor> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("transparent") {
        return Some(ParsedCssColor {
            r: 0,
            g: 0,
            b: 0,
            alpha: 0.0,
        });
    }

    if let Some(hex) = trimmed.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some(ParsedCssColor {
                    r,
                    g,
                    b,
                    alpha: 1.0,
                })
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(ParsedCssColor {
                    r,
                    g,
                    b,
                    alpha: 1.0,
                })
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
                Some(ParsedCssColor {
                    r,
                    g,
                    b,
                    alpha: (a as f64) / 255.0,
                })
            }
            _ => None,
        };
    }

    let lower = trimmed.to_ascii_lowercase();
    let inner = lower
        .strip_prefix("rgba(")
        .or_else(|| lower.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let parts: Vec<&str> = inner
        .split([',', '/'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }

    let r = parse_color_channel(parts[0])?;
    let g = parse_color_channel(parts[1])?;
    let b = parse_color_channel(parts[2])?;
    let alpha = if parts.len() == 4 {
        parse_alpha_channel(parts[3])?
    } else {
        1.0
    };

    Some(ParsedCssColor { r, g, b, alpha })
}

fn parse_color_channel(part: &str) -> Option<u8> {
    let val: f64 = part.parse().ok()?;
    if !val.is_finite() || !(0.0..=255.0).contains(&val) {
        return None;
    }
    Some(val.round() as u8)
}

fn parse_alpha_channel(part: &str) -> Option<f64> {
    if let Some(pct) = part.strip_suffix('%') {
        let v: f64 = pct.trim().parse().ok()?;
        if !v.is_finite() || !(0.0..=100.0).contains(&v) {
            return None;
        }
        return Some(v / 100.0);
    }
    let v: f64 = part.parse().ok()?;
    if !v.is_finite() || !(0.0..=1.0).contains(&v) {
        return None;
    }
    Some(v)
}

fn srgb_channel_luminance(c: u8) -> f64 {
    let s = (c as f64) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// Computes WCAG 2.2 relative luminance for an opaque RGB color.
pub fn relative_luminance(c: ParsedCssColor) -> f64 {
    0.2126 * srgb_channel_luminance(c.r)
        + 0.7152 * srgb_channel_luminance(c.g)
        + 0.0722 * srgb_channel_luminance(c.b)
}

/// Computes WCAG 2.2 contrast ratio rounded to 2 decimal places.
pub fn wcag_contrast_ratio(fg: ParsedCssColor, bg: ParsedCssColor) -> f64 {
    let l1 = relative_luminance(fg);
    let l2 = relative_luminance(bg);
    let (lighter, darker) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    let raw = (lighter + 0.05) / (darker + 0.05);
    (raw * 100.0).round() / 100.0
}

fn parse_px_value(raw: &str, unit: &str) -> Option<f64> {
    if unit != "px" {
        return None;
    }
    let num = raw.trim().strip_suffix("px").unwrap_or(raw.trim());
    let val: f64 = num.trim().parse().ok()?;
    val.is_finite().then_some(val)
}

fn parse_font_weight(raw: &str) -> u16 {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("bold") {
        return 700;
    }
    if trimmed.eq_ignore_ascii_case("normal") {
        return 400;
    }
    trimmed.parse::<u16>().unwrap_or(400)
}

fn is_interactive_control(tag: &str, role: Option<&str>) -> bool {
    if matches!(tag, "button" | "input" | "select" | "textarea" | "a") {
        return true;
    }
    matches!(
        role,
        Some("button" | "link" | "textbox" | "checkbox" | "radio" | "combobox" | "menuitem")
    )
}

fn infer_screen_purpose(inventory: &DomInventory) -> String {
    if inventory.login_marker_verified {
        "login".to_string()
    } else if inventory.dashboard_marker_verified {
        "dashboard".to_string()
    } else {
        "web_screen".to_string()
    }
}

fn element_ref_for_control(
    ctrl: &ControlStyleEvidence,
    test_id_counts: &HashMap<String, usize>,
) -> String {
    if let Some(ref tid) = ctrl.test_id
        && !tid.is_empty()
        && test_id_counts.get(tid).copied().unwrap_or(0) == 1
    {
        return tid.clone();
    }
    format!("dom-{}", ctrl.dom_node_id)
}

/// Evaluates deterministic S3 palette, contrast, typography, and layout rules completely offline.
#[cfg(test)]
pub fn evaluate_design_rules(
    inventory: &DomInventory,
    style: &StyleEvidenceReport,
    visual: Option<&VisualEvidenceReport>,
) -> Result<DesignReviewReport, String> {
    let (report, _index) = evaluate_design_rules_with_index(inventory, style, visual)?;
    Ok(report)
}

pub(crate) fn evaluate_design_rules_with_index(
    inventory: &DomInventory,
    style: &StyleEvidenceReport,
    visual: Option<&VisualEvidenceReport>,
) -> Result<(DesignReviewReport, ObservationIndex), String> {
    if inventory.observation_revision == 0 || style.observation_revision == 0 {
        return Err("observation_revision must be greater than 0".to_string());
    }
    if inventory.frame_id != style.frame_id {
        return Err(format!(
            "frame_id mismatch between DOM inventory ('{}') and style evidence ('{}')",
            inventory.frame_id, style.frame_id
        ));
    }
    if inventory.observation_revision != style.observation_revision {
        return Err(format!(
            "observation_revision mismatch between DOM inventory ({}) and style evidence ({})",
            inventory.observation_revision, style.observation_revision
        ));
    }
    if let Some(vis) = visual {
        if vis.frame_id != inventory.frame_id {
            return Err(format!(
                "frame_id mismatch between DOM inventory ('{}') and visual evidence ('{}')",
                inventory.frame_id, vis.frame_id
            ));
        }
        if vis.observation_revision != inventory.observation_revision {
            return Err(format!(
                "observation_revision mismatch between DOM inventory ({}) and visual evidence ({})",
                inventory.observation_revision, vis.observation_revision
            ));
        }
    }

    let dom_by_id: HashMap<i64, &ControlSummary> = inventory
        .controls
        .iter()
        .map(|c| (c.dom_node_id, c))
        .collect();

    let mut test_id_counts: HashMap<String, usize> = HashMap::new();
    for ctrl in &style.controls {
        if let Some(ref tid) = ctrl.test_id
            && !tid.is_empty()
        {
            *test_id_counts.entry(tid.clone()).or_insert(0) += 1;
        }
    }

    let mut allowed_element_refs = BTreeSet::new();
    let mut allowed_evidence_refs = BTreeSet::new();
    let mut uncertainty_notes = Vec::new();
    let truncated_observation =
        inventory.truncated || style.truncated || visual.is_some_and(|v| v.truncated);

    if truncated_observation {
        uncertainty_notes.push(
            "observation was truncated by bounded node/control caps; unscanned controls are excluded"
                .to_string(),
        );
    }
    uncertainty_notes.push(
        "computed_css font-family reflects declared font stack, not glyph-level rendered font shaping"
            .to_string(),
    );

    let (screenshot_evidence_ref, overlay_evidence_ref) = if visual.is_some() {
        let s_ref = "artifact:screenshot".to_string();
        let o_ref = "artifact:overlay".to_string();
        allowed_evidence_refs.insert(s_ref.clone());
        allowed_evidence_refs.insert(o_ref.clone());
        (Some(s_ref), Some(o_ref))
    } else {
        (None, None)
    };

    let mut redacted_controls_excluded = 0usize;
    let mut evaluated_controls: Vec<(String, &ControlStyleEvidence, bool)> = Vec::new();
    for ctrl in &style.controls {
        let dom_redacted = dom_by_id.get(&ctrl.dom_node_id).is_some_and(|d| d.redacted);
        if ctrl.redacted || dom_redacted {
            redacted_controls_excluded += 1;
            continue;
        }
        let disabled = dom_by_id.get(&ctrl.dom_node_id).is_some_and(|d| d.disabled);
        let elem_ref = element_ref_for_control(ctrl, &test_id_counts);
        allowed_element_refs.insert(elem_ref.clone());
        evaluated_controls.push((elem_ref, ctrl, disabled));
    }

    // Count any redacted controls in DomInventory beyond style.controls cap.
    let style_ids: BTreeSet<i64> = style.controls.iter().map(|c| c.dom_node_id).collect();
    for dom_ctrl in &inventory.controls {
        if dom_ctrl.redacted && !style_ids.contains(&dom_ctrl.dom_node_id) {
            redacted_controls_excluded += 1;
        }
    }

    let mut findings: Vec<DesignFinding> = Vec::new();
    let mut next_finding_seq = 1usize;
    let mut target_crop_physical_px: Option<RectBounds> = None;

    // 1. Palette extraction & near-duplicate drift
    let palette = extract_palette(&evaluated_controls, &mut findings, &mut next_finding_seq);

    // 2. Contrast checks (WCAG 2.2 AA)
    let mut contrast_measurements = Vec::new();
    let mut font_families_seen: BTreeSet<String> = BTreeSet::new();
    let mut prompt_controls = Vec::new();

    for (elem_ref, ctrl, disabled) in &evaluated_controls {
        let fg_ref = format!("style:{elem_ref}:color");
        let bg_ref = format!("style:{elem_ref}:background-color");
        let font_ref = format!("style:{elem_ref}:font-size");
        let fam_ref = format!("style:{elem_ref}:font-family");
        let bounds_ref = format!("bounds:{elem_ref}");
        for r in [&fg_ref, &bg_ref, &font_ref, &fam_ref, &bounds_ref] {
            allowed_evidence_refs.insert(r.clone());
        }

        prompt_controls.push(PromptControlSummary {
            element_ref: elem_ref.clone(),
            tag: ctrl.tag.clone(),
            role: ctrl.role.clone(),
            disabled: *disabled,
            foreground: ctrl.computed_style.color.value.clone(),
            background: ctrl.computed_style.background_color.value.clone(),
            font_size: ctrl.computed_style.font_size.value.clone(),
            font_weight: ctrl.computed_style.font_weight.value.clone(),
            bounds_css_px: ctrl.bounds.viewport_css_px.clone(),
            evidence_refs: vec![
                fg_ref.clone(),
                bg_ref.clone(),
                font_ref.clone(),
                bounds_ref.clone(),
            ],
        });

        let font_px = parse_px_value(
            &ctrl.computed_style.font_size.value,
            &ctrl.computed_style.font_size.unit,
        );
        let weight = parse_font_weight(&ctrl.computed_style.font_weight.value);
        let is_large_text = font_px.is_some_and(|px| px >= 24.0 || (px >= 18.66 && weight >= 700));
        let required_ratio = if is_large_text {
            WCAG_AA_LARGE_CONTRAST
        } else {
            WCAG_AA_NORMAL_CONTRAST
        };

        // Contrast evaluation (skip disabled controls per WCAG 2.2 AA inactive control exemption)
        if !*disabled {
            evaluate_single_contrast(
                elem_ref,
                ctrl,
                required_ratio,
                is_large_text,
                font_px.is_none(),
                (&fg_ref, &bg_ref),
                &mut contrast_measurements,
                &mut findings,
                &mut next_finding_seq,
            );
            if target_crop_physical_px.is_none()
                && findings.last().is_some_and(|f| {
                    f.element_ref.as_deref() == Some(elem_ref.as_str())
                        && f.status == FindingStatus::MeasuredViolation
                })
            {
                target_crop_physical_px = Some(ctrl.bounds.viewport_physical_px.clone());
            }
        }

        // 3. Typography checks
        match font_px {
            Some(px) if px < MIN_READABLE_FONT_PX => {
                let id = format!("VIS-{next_finding_seq:03}");
                next_finding_seq += 1;
                findings.push(DesignFinding {
                    id,
                    category: DesignCategory::Typography,
                    kind: FindingKind::MeasuredRule,
                    status: FindingStatus::MeasuredViolation,
                    element_ref: Some(elem_ref.clone()),
                    evidence_refs: vec![font_ref],
                    observed: format!(
                        "font-size {:.1}px is below minimum readable threshold {:.1}px",
                        px, MIN_READABLE_FONT_PX
                    ),
                    recommendation:
                        "Use at least 12px (14pxâ€“16px preferred) for body and control labels"
                            .to_string(),
                    uncertainty: None,
                });
            }
            None => {
                let id = format!("VIS-{next_finding_seq:03}");
                next_finding_seq += 1;
                findings.push(DesignFinding {
                    id,
                    category: DesignCategory::Typography,
                    kind: FindingKind::MeasuredRule,
                    status: FindingStatus::Uncertain,
                    element_ref: Some(elem_ref.clone()),
                    evidence_refs: vec![font_ref],
                    observed: format!(
                        "font-size '{}' uses unit '{}' rather than comparable css px",
                        ctrl.computed_style.font_size.value, ctrl.computed_style.font_size.unit
                    ),
                    recommendation: "Inspect rendered pixel font size before comparing typography thresholds".to_string(),
                    uncertainty: Some(
                        "non-px font-size unit cannot be compared without root/parent font scaling conversion"
                            .to_string(),
                    ),
                });
            }
            Some(_) => {}
        }

        let fam_norm = ctrl
            .computed_style
            .font_family
            .value
            .trim()
            .to_ascii_lowercase();
        if !fam_norm.is_empty() {
            font_families_seen.insert(fam_norm);
        }
    }

    if font_families_seen.len() > 2 {
        let id = format!("VIS-{next_finding_seq:03}");
        next_finding_seq += 1;
        findings.push(DesignFinding {
            id,
            category: DesignCategory::Typography,
            kind: FindingKind::MeasuredRule,
            status: FindingStatus::NeedsReview,
            element_ref: None,
            evidence_refs: Vec::new(),
            observed: format!(
                "{} distinct font-family stacks observed on a single screen",
                font_families_seen.len()
            ),
            recommendation: "Consolidate typography to a shared primary UI font stack".to_string(),
            uncertainty: Some(
                "declared CSS font stacks may still resolve to the same fallback system font"
                    .to_string(),
            ),
        });
    }

    // 4. Layout & geometry checks
    evaluate_layout_rules(
        &evaluated_controls,
        &style.viewport,
        &mut findings,
        &mut next_finding_seq,
    );

    for f in &findings {
        allowed_evidence_refs.insert(format!("finding:{}", f.id));
    }

    let mut counts = DesignSummaryCounts {
        measured_violations: 0,
        needs_review: 0,
        uncertain: 0,
        ai_suggestions: 0,
        palette_colors: palette.len(),
        controls_evaluated: evaluated_controls.len(),
        redacted_controls_excluded,
    };
    for f in &findings {
        match f.status {
            FindingStatus::MeasuredViolation => counts.measured_violations += 1,
            FindingStatus::NeedsReview => counts.needs_review += 1,
            FindingStatus::Uncertain => counts.uncertain += 1,
        }
    }

    let screen_purpose = infer_screen_purpose(inventory);
    let visual_has_unmasked_redacted =
        visual.is_some_and(|v| v.boxes.iter().any(|b| b.redacted && !b.masked));

    let index = ObservationIndex {
        screen_purpose: screen_purpose.clone(),
        frame_id: inventory.frame_id.clone(),
        observation_revision: inventory.observation_revision,
        allowed_element_refs,
        allowed_evidence_refs,
        prompt_controls,
        screenshot_path: visual.map(|v| v.screenshot_path.clone()),
        visual_has_unmasked_redacted,
        target_crop_physical_px,
    };

    let report = DesignReviewReport {
        schema_version: DESIGN_SCHEMA_VERSION,
        frame_id: inventory.frame_id.clone(),
        observation_revision: inventory.observation_revision,
        screen_purpose,
        screenshot_evidence_ref,
        overlay_evidence_ref,
        truncated_observation,
        counts,
        palette,
        contrast_measurements,
        measured_findings: findings,
        uncertainty_notes,
        ai_advisor: AiAdvisorOutcome::disabled_default(),
        ai_suggestions: Vec::new(),
    };

    Ok((report, index))
}

#[allow(clippy::too_many_arguments)]
fn evaluate_single_contrast(
    elem_ref: &str,
    ctrl: &ControlStyleEvidence,
    required_ratio: f64,
    is_large_text: bool,
    font_unit_uncertain: bool,
    refs: (&String, &String),
    measurements: &mut Vec<ContrastMeasurement>,
    findings: &mut Vec<DesignFinding>,
    next_seq: &mut usize,
) {
    let fg_raw = &ctrl.computed_style.color.value;
    let bg_raw = &ctrl.computed_style.background_color.value;
    let fg_parsed = parse_css_color(fg_raw);
    let bg_parsed = parse_css_color(bg_raw);

    let evidence_refs = vec![refs.0.clone(), refs.1.clone()];

    match (fg_parsed, bg_parsed) {
        (Some(fg), Some(bg)) if fg.is_opaque() && bg.is_opaque() => {
            let ratio = wcag_contrast_ratio(fg, bg);
            let unit_note = font_unit_uncertain.then(|| {
                "font-size unit was non-px; conservative 4.5:1 normal-text threshold applied"
                    .to_string()
            });
            let status = if ratio < required_ratio {
                let id = format!("VIS-{next_seq:03}");
                *next_seq += 1;
                findings.push(DesignFinding {
                    id,
                    category: DesignCategory::Contrast,
                    kind: FindingKind::MeasuredRule,
                    status: FindingStatus::MeasuredViolation,
                    element_ref: Some(elem_ref.to_string()),
                    evidence_refs,
                    observed: format!(
                        "foreground {} on background {} has contrast ratio {:.2}:1 (below WCAG 2.2 AA {:.1}:1)",
                        fg.hex_rgb(),
                        bg.hex_rgb(),
                        ratio,
                        required_ratio
                    ),
                    recommendation: format!(
                        "Adjust foreground or background color token to reach at least {:.1}:1 contrast",
                        required_ratio
                    ),
                    uncertainty: unit_note.clone(),
                });
                FindingStatus::MeasuredViolation
            } else if unit_note.is_some() {
                FindingStatus::Uncertain
            } else {
                FindingStatus::NeedsReview
            };

            measurements.push(ContrastMeasurement {
                element_ref: elem_ref.to_string(),
                foreground_raw: fg_raw.clone(),
                background_raw: bg_raw.clone(),
                foreground_hex: Some(fg.hex_rgb()),
                background_hex: Some(bg.hex_rgb()),
                ratio: Some(ratio),
                required_ratio,
                is_large_text,
                status,
                provenance: ctrl.computed_style.color.provenance.clone(),
                uncertainty: unit_note,
            });
        }
        (fg_opt, bg_opt) => {
            let reason = if bg_opt.is_some_and(|b| !b.is_opaque()) {
                "computed background-color is non-opaque (alpha < 1.0); effective contrast depends on ancestor or composited pixels".to_string()
            } else if fg_opt.is_some_and(|f| !f.is_opaque()) {
                "computed foreground color is non-opaque (alpha < 1.0); effective contrast depends on composited pixels".to_string()
            } else {
                "computed color syntax could not be resolved to deterministic sRGB channels"
                    .to_string()
            };

            let id = format!("VIS-{next_seq:03}");
            *next_seq += 1;
            findings.push(DesignFinding {
                id,
                category: DesignCategory::Contrast,
                kind: FindingKind::MeasuredRule,
                status: FindingStatus::Uncertain,
                element_ref: Some(elem_ref.to_string()),
                evidence_refs,
                observed: format!(
                    "contrast between '{}' and '{}' cannot be proven from node computed_css alone",
                    fg_raw, bg_raw
                ),
                recommendation:
                    "Declare an explicit opaque surface token or verify composited pixel contrast"
                        .to_string(),
                uncertainty: Some(reason.clone()),
            });

            measurements.push(ContrastMeasurement {
                element_ref: elem_ref.to_string(),
                foreground_raw: fg_raw.clone(),
                background_raw: bg_raw.clone(),
                foreground_hex: fg_opt.filter(|c| c.is_opaque()).map(|c| c.hex_rgb()),
                background_hex: bg_opt.filter(|c| c.is_opaque()).map(|c| c.hex_rgb()),
                ratio: None,
                required_ratio,
                is_large_text,
                status: FindingStatus::Uncertain,
                provenance: ctrl.computed_style.color.provenance.clone(),
                uncertainty: Some(reason),
            });
        }
    }
}

fn extract_palette(
    evaluated_controls: &[(String, &ControlStyleEvidence, bool)],
    findings: &mut Vec<DesignFinding>,
    next_seq: &mut usize,
) -> Vec<PaletteEntry> {
    struct Bucket {
        rgb: [u8; 3],
        occurrences: usize,
        roles: BTreeSet<String>,
        elements: Vec<String>,
        provenance: String,
    }

    let mut buckets: BTreeMap<String, Bucket> = BTreeMap::new();
    for (elem_ref, ctrl, _disabled) in evaluated_controls {
        let is_action = is_interactive_control(&ctrl.tag, ctrl.role.as_deref());
        if let Some(fg) = parse_css_color(&ctrl.computed_style.color.value)
            && fg.is_opaque()
        {
            let hex = fg.hex_rgb();
            let role = if is_action { "action_text" } else { "text" };
            let entry = buckets.entry(hex).or_insert_with(|| Bucket {
                rgb: [fg.r, fg.g, fg.b],
                occurrences: 0,
                roles: BTreeSet::new(),
                elements: Vec::new(),
                provenance: ctrl.computed_style.color.provenance.clone(),
            });
            entry.occurrences += 1;
            entry.roles.insert(role.to_string());
            if entry.elements.len() < MAX_SAMPLE_ELEMENTS_PER_COLOR
                && !entry.elements.contains(elem_ref)
            {
                entry.elements.push(elem_ref.clone());
            }
        }

        if let Some(bg) = parse_css_color(&ctrl.computed_style.background_color.value)
            && bg.is_opaque()
        {
            let hex = bg.hex_rgb();
            let role = if is_action {
                "action_surface"
            } else {
                "surface"
            };
            let entry = buckets.entry(hex).or_insert_with(|| Bucket {
                rgb: [bg.r, bg.g, bg.b],
                occurrences: 0,
                roles: BTreeSet::new(),
                elements: Vec::new(),
                provenance: ctrl.computed_style.background_color.provenance.clone(),
            });
            entry.occurrences += 1;
            entry.roles.insert(role.to_string());
            if entry.elements.len() < MAX_SAMPLE_ELEMENTS_PER_COLOR
                && !entry.elements.contains(elem_ref)
            {
                entry.elements.push(elem_ref.clone());
            }
        }
    }

    let mut entries: Vec<PaletteEntry> = buckets
        .into_iter()
        .map(|(hex, b)| PaletteEntry {
            hex,
            rgb: b.rgb,
            occurrences: b.occurrences,
            roles: b.roles.into_iter().collect(),
            sample_elements: b.elements,
            provenance: b.provenance,
        })
        .collect();
    entries.sort_by(|a, b| {
        b.occurrences
            .cmp(&a.occurrences)
            .then_with(|| a.hex.cmp(&b.hex))
    });

    // Detect near-duplicate color variants in the palette.
    for i in 0..entries.len() {
        for j in (i + 1)..entries.len() {
            let dist = rgb_distance(entries[i].rgb, entries[j].rgb);
            if dist > 0.0 && dist <= NEAR_DUPLICATE_RGB_DISTANCE {
                let id = format!("VIS-{next_seq:03}");
                *next_seq += 1;
                findings.push(DesignFinding {
                    id,
                    category: DesignCategory::Palette,
                    kind: FindingKind::MeasuredRule,
                    status: FindingStatus::NeedsReview,
                    element_ref: entries[j].sample_elements.first().cloned(),
                    evidence_refs: Vec::new(),
                    observed: format!(
                        "near-duplicate palette colors {} and {} (RGB distance {:.1}) detected",
                        entries[i].hex, entries[j].hex, dist
                    ),
                    recommendation: "Consolidate near-identical colors into one shared design token"
                        .to_string(),
                    uncertainty: None,
                });
            }
        }
    }

    entries
}

fn rgb_distance(a: [u8; 3], b: [u8; 3]) -> f64 {
    let dr = (a[0] as f64) - (b[0] as f64);
    let dg = (a[1] as f64) - (b[1] as f64);
    let db = (a[2] as f64) - (b[2] as f64);
    (dr * dr + dg * dg + db * db).sqrt()
}

fn evaluate_layout_rules(
    evaluated_controls: &[(String, &ControlStyleEvidence, bool)],
    viewport: &ViewportMetrics,
    findings: &mut Vec<DesignFinding>,
    next_seq: &mut usize,
) {
    let max_doc_width = viewport.content_width.max(viewport.viewport_width);
    let mut interactive_boxes: Vec<(&str, &RectBounds)> = Vec::new();

    for (elem_ref, ctrl, disabled) in evaluated_controls {
        let vp_box = &ctrl.bounds.viewport_css_px;
        let doc_box = &ctrl.bounds.document_css_px;
        let bounds_ref = format!("bounds:{elem_ref}");
        let interactive = is_interactive_control(&ctrl.tag, ctrl.role.as_deref());

        if vp_box.width <= 0.0 || vp_box.height <= 0.0 {
            let id = format!("VIS-{next_seq:03}");
            *next_seq += 1;
            findings.push(DesignFinding {
                id,
                category: DesignCategory::Layout,
                kind: FindingKind::MeasuredRule,
                status: FindingStatus::MeasuredViolation,
                element_ref: Some(elem_ref.clone()),
                evidence_refs: vec![bounds_ref],
                observed: format!(
                    "control '{}' has collapsed bounds ({:.1}x{:.1} css_px)",
                    elem_ref, vp_box.width, vp_box.height
                ),
                recommendation: "Ensure rendered controls have positive width and height"
                    .to_string(),
                uncertainty: None,
            });
            continue;
        }

        if interactive
            && !*disabled
            && (vp_box.width < MIN_TARGET_SIZE_CSS_PX || vp_box.height < MIN_TARGET_SIZE_CSS_PX)
        {
            let id = format!("VIS-{next_seq:03}");
            *next_seq += 1;
            findings.push(DesignFinding {
                id,
                category: DesignCategory::Layout,
                kind: FindingKind::MeasuredRule,
                status: FindingStatus::MeasuredViolation,
                element_ref: Some(elem_ref.clone()),
                evidence_refs: vec![bounds_ref.clone()],
                observed: format!(
                    "interactive target '{}' measures {:.1}x{:.1} css_px (below 24x24 css_px WCAG 2.2 AA minimum)",
                    elem_ref, vp_box.width, vp_box.height
                ),
                recommendation: "Increase interactive hit-target dimensions or padding to at least 24x24 css_px".to_string(),
                uncertainty: None,
            });
        }

        if max_doc_width > 0.0
            && (doc_box.x < -0.5 || (doc_box.x + doc_box.width) > (max_doc_width + 0.5))
        {
            let id = format!("VIS-{next_seq:03}");
            *next_seq += 1;
            findings.push(DesignFinding {
                id,
                category: DesignCategory::Layout,
                kind: FindingKind::MeasuredRule,
                status: FindingStatus::MeasuredViolation,
                element_ref: Some(elem_ref.clone()),
                evidence_refs: vec![bounds_ref],
                observed: format!(
                    "control '{}' overflows horizontal document bounds (x={:.1}, right={:.1}, max_width={:.1} css_px)",
                    elem_ref,
                    doc_box.x,
                    doc_box.x + doc_box.width,
                    max_doc_width
                ),
                recommendation: "Constrain horizontal layout within the viewport/content width".to_string(),
                uncertainty: None,
            });
        }

        if interactive {
            interactive_boxes.push((elem_ref.as_str(), doc_box));
        }
    }

    // Sibling interactive overlap check (excluding parent-child containment).
    for i in 0..interactive_boxes.len() {
        for j in (i + 1)..interactive_boxes.len() {
            let (ref_a, a) = interactive_boxes[i];
            let (ref_b, b) = interactive_boxes[j];
            if rects_overlap_non_nested(a, b) {
                let id = format!("VIS-{next_seq:03}");
                *next_seq += 1;
                findings.push(DesignFinding {
                    id,
                    category: DesignCategory::Layout,
                    kind: FindingKind::MeasuredRule,
                    status: FindingStatus::MeasuredViolation,
                    element_ref: Some(ref_a.to_string()),
                    evidence_refs: vec![format!("bounds:{ref_a}"), format!("bounds:{ref_b}")],
                    observed: format!(
                        "interactive controls '{}' and '{}' overlap in document_css_px space",
                        ref_a, ref_b
                    ),
                    recommendation:
                        "Separate adjacent interactive targets so pointer bounds do not intersect"
                            .to_string(),
                    uncertainty: None,
                });
            }
        }
    }
}

fn rects_overlap_non_nested(a: &RectBounds, b: &RectBounds) -> bool {
    let ax2 = a.x + a.width;
    let ay2 = a.y + a.height;
    let bx2 = b.x + b.width;
    let by2 = b.y + b.height;

    let inter_w = ax2.min(bx2) - a.x.max(b.x);
    let inter_h = ay2.min(by2) - a.y.max(b.y);
    if inter_w <= 1.0 || inter_h <= 1.0 {
        return false;
    }

    let a_contains_b = a.x <= b.x && a.y <= b.y && ax2 >= bx2 && ay2 >= by2;
    let b_contains_a = b.x <= a.x && b.y <= a.y && bx2 >= ax2 && by2 >= ay2;
    !(a_contains_b || b_contains_a)
}

/// Runs the S3 design review against the approved fixture (`http://127.0.0.1:4173/`),
/// combining deterministic offline rules with the optional configured Gemini advisor.
pub fn run_browser_design_review(
    timeout_ms: u64,
    ai_run_mode: AiRunMode,
    dotenv_override: Option<&Path>,
) -> Result<BrowserDesignCliReport, String> {
    run_browser_design_review_for_url(
        runtime::APPROVED_URL,
        timeout_ms,
        ai_run_mode,
        dotenv_override,
    )
}

pub fn run_browser_design_review_for_url(
    target_url: &str,
    timeout_ms: u64,
    ai_run_mode: AiRunMode,
    dotenv_override: Option<&Path>,
) -> Result<BrowserDesignCliReport, String> {
    let start = Instant::now();
    let inspect: BrowserInspectReport =
        run_browser_inspect_for_url(target_url, Duration::from_millis(timeout_ms), None)?;

    if inspect.status != BrowserSmokeStatus::Ready || !inspect.cleanup_confirmed {
        return Ok(BrowserDesignCliReport {
            schema_version: DESIGN_SCHEMA_VERSION,
            run_id: inspect.run_id,
            status: inspect.status,
            url: inspect.url,
            dom_ready_verified: inspect.dom_ready_verified,
            cleanup_confirmed: inspect.cleanup_confirmed,
            profile_removed: inspect.profile_removed,
            debug_port_closed: inspect.debug_port_closed,
            duration_ms: start.elapsed().as_millis() as u64,
            design_review: None,
            error: inspect.error,
        });
    }

    let inv = inspect
        .inventory
        .as_ref()
        .ok_or_else(|| "missing S2 DOM inventory in ready inspect report".to_string())?;
    let style = inspect
        .style_evidence
        .as_ref()
        .ok_or_else(|| "missing S2 style evidence in ready inspect report".to_string())?;
    let visual = inspect.visual_evidence.as_ref();

    let (mut review, obs_index) = evaluate_design_rules_with_index(inv, style, visual)?;
    let ai_config = AiConfig::load(dotenv_override, ai_run_mode)?;
    apply_ai_advisor(&mut review, &obs_index, &ai_config, "synthetic");

    Ok(BrowserDesignCliReport {
        schema_version: DESIGN_SCHEMA_VERSION,
        run_id: inspect.run_id,
        status: inspect.status,
        url: inspect.url,
        dom_ready_verified: inspect.dom_ready_verified,
        cleanup_confirmed: inspect.cleanup_confirmed,
        profile_removed: inspect.profile_removed,
        debug_port_closed: inspect.debug_port_closed,
        duration_ms: start.elapsed().as_millis() as u64,
        design_review: Some(review),
        error: None,
    })
}

#[cfg(test)]
mod tests;
