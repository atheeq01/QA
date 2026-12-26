use super::{
    BROWSER_SCHEMA_VERSION, BrowserAttachError, BrowserSmokeStatus, OwnedBrowser, classify_cdp_err,
    next_browser_run_id, remove_profile_dir_with_retry, resolve_browser_data_root,
    style::StyleEvidenceReport, validate_browser_timeout_ms, validate_loopback_root_url,
    visual::VisualEvidenceReport,
};
use crate::runtime;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
#[cfg(test)]
use std::thread;
use std::time::{Duration, Instant};

pub const MAX_INVENTORY_CONTROLS: usize = 64;
pub const MAX_DOM_NODES_VISITED: usize = 2_000;
pub const MAX_DOM_DEPTH: usize = 64;
pub const MAX_TEXT_LEN: usize = 128;

pub const LOGIN_MARKER_TEST_ID: &str = "login-page";
pub const DASHBOARD_MARKER_TEST_ID: &str = "dashboard-page";
#[cfg(test)]
const DASHBOARD_NAV_SELECTOR: &str = r#"[data-testid="open-dashboard"]"#;
#[cfg(test)]
const DASHBOARD_MARKER_SELECTOR: &str = r#"[data-testid="dashboard-page"]"#;
#[cfg(test)]
const POLL_INTERVAL_MS: u64 = 50;

const SENSITIVE_KEYWORDS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "token",
    "api-key",
    "apikey",
    "credential",
    "ssn",
    "pin",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlSummary {
    pub dom_node_id: i64,
    pub backend_node_id: i64,
    pub ax_node_id: Option<String>,
    pub tag: String,
    pub role: Option<String>,
    pub accessible_name: Option<String>,
    pub test_id: Option<String>,
    pub input_type: Option<String>,
    pub disabled: bool,
    pub redacted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomInventory {
    pub schema_version: u32,
    pub frame_id: String,
    pub observation_revision: u64,
    pub login_marker_verified: bool,
    pub dashboard_marker_verified: bool,
    pub controls: Vec<ControlSummary>,
    pub total_controls_matched: usize,
    pub total_dom_nodes_visited: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FindQuery {
    TestId { test_id: String },
    RoleAndName { role: String, name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FindTarget {
    pub schema_version: u32,
    pub frame_id: String,
    pub observation_revision: u64,
    pub dom_node_id: i64,
    pub backend_node_id: i64,
    pub ax_node_id: Option<String>,
    pub tag: String,
    pub role: Option<String>,
    pub accessible_name: Option<String>,
    pub test_id: Option<String>,
    pub disabled: bool,
    pub redacted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum FindResult {
    Found { target: FindTarget },
    Zero,
    Ambiguous { match_count: usize },
    StaleRevision { expected: u64, actual: u64 },
    WrongFrame { expected: String, actual: String },
    Unsupported { reason: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserInspectReport {
    pub schema_version: u32,
    pub run_id: String,
    pub status: BrowserSmokeStatus,
    pub url: String,
    pub browser_pid: Option<u32>,
    pub process_start_time_100ns: Option<u64>,
    pub debug_port: Option<u16>,
    pub profile_dir: String,
    pub dom_ready_verified: bool,
    pub inventory: Option<DomInventory>,
    pub find_result: Option<FindResult>,
    pub style_evidence: Option<StyleEvidenceReport>,
    pub visual_evidence: Option<VisualEvidenceReport>,
    pub cleanup_confirmed: bool,
    pub profile_removed: bool,
    pub debug_port_closed: bool,
    pub duration_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
struct AxInfo {
    ax_node_id: String,
    role: Option<String>,
    name: Option<String>,
    disabled: bool,
}

#[derive(Debug, Default)]
struct AllowedAttrs {
    test_id: Option<String>,
    role: Option<String>,
    input_type: Option<String>,
    aria_label: Option<String>,
    disabled: bool,
}

fn truncate_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= MAX_TEXT_LEN {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(MAX_TEXT_LEN - 3).collect();
        out.push_str("...");
        out
    }
}

fn contains_sensitive_keyword(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    SENSITIVE_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

fn is_sensitive_control(
    input_type: Option<&str>,
    test_id: Option<&str>,
    aria_label: Option<&str>,
    ax_name: Option<&str>,
) -> bool {
    if let Some(ty) = input_type
        && matches!(ty.to_ascii_lowercase().as_str(), "password" | "hidden")
    {
        return true;
    }
    [test_id, aria_label, ax_name]
        .into_iter()
        .flatten()
        .any(contains_sensitive_keyword)
}

fn parse_allowlisted_attrs(raw_attrs: Option<&Vec<Value>>) -> AllowedAttrs {
    let mut out = AllowedAttrs::default();
    let Some(list) = raw_attrs else {
        return out;
    };
    let mut iter = list.iter();
    while let Some(k_val) = iter.next() {
        let Some(v_val) = iter.next() else {
            break;
        };
        let Some(key) = k_val.as_str() else {
            continue;
        };
        let val = v_val.as_str().unwrap_or("");
        match key {
            "data-testid" if !val.is_empty() => out.test_id = Some(truncate_text(val)),
            "role" if !val.is_empty() => out.role = Some(truncate_text(val)),
            "type" if !val.is_empty() => out.input_type = Some(truncate_text(val)),
            "aria-label" if !val.is_empty() => out.aria_label = Some(truncate_text(val)),
            "disabled" => out.disabled = true,
            "aria-disabled" if val.eq_ignore_ascii_case("true") => out.disabled = true,
            _ => {}
        }
    }
    out
}

fn parse_ax_map(ax_response: &Value, expected_frame_id: &str) -> HashMap<i64, AxInfo> {
    let mut map = HashMap::new();
    let Some(nodes) = ax_response.get("nodes").and_then(|v| v.as_array()) else {
        return map;
    };

    for node in nodes {
        if node.get("ignored").and_then(|v| v.as_bool()) == Some(true) {
            continue;
        }
        if let Some(node_frame) = node.get("frameId").and_then(|v| v.as_str())
            && node_frame != expected_frame_id
        {
            continue;
        }
        let Some(backend_id) = node.get("backendDOMNodeId").and_then(|v| v.as_i64()) else {
            continue;
        };
        let Some(ax_node_id) = node.get("nodeId").and_then(|v| v.as_str()) else {
            continue;
        };
        let role = node
            .pointer("/role/value")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(truncate_text);
        let name = node
            .pointer("/name/value")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(truncate_text);
        let disabled = node
            .get("properties")
            .and_then(|v| v.as_array())
            .is_some_and(|props| {
                props.iter().any(|p| {
                    p.get("name").and_then(|v| v.as_str()) == Some("disabled")
                        && p.pointer("/value/value").and_then(|v| v.as_bool()) == Some(true)
                })
            });

        map.entry(backend_id).or_insert(AxInfo {
            ax_node_id: ax_node_id.to_string(),
            role,
            name,
            disabled,
        });
    }

    map
}

fn is_control_element(tag: &str, attrs: &AllowedAttrs) -> bool {
    matches!(tag, "button" | "input" | "select" | "textarea" | "a")
        || attrs.test_id.is_some()
        || attrs.role.is_some()
}

fn default_role_for_tag(tag: &str, input_type: Option<&str>) -> Option<String> {
    match tag {
        "button" => Some("button".to_string()),
        "a" => Some("link".to_string()),
        "textarea" => Some("textbox".to_string()),
        "select" => Some("combobox".to_string()),
        "input" => match input_type.map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("checkbox") => Some("checkbox".to_string()),
            Some("radio") => Some("radio".to_string()),
            Some("submit") | Some("button") | Some("reset") => Some("button".to_string()),
            _ => Some("textbox".to_string()),
        },
        _ => None,
    }
}

fn collect_dom_inventory(
    doc_root: &Value,
    ax_map: &HashMap<i64, AxInfo>,
    frame_id: &str,
    observation_revision: u64,
) -> DomInventory {
    let mut controls = Vec::new();
    let mut seen_dom_ids = HashSet::new();
    let mut total_controls_matched = 0usize;
    let mut total_dom_nodes_visited = 0usize;
    let mut truncated = false;
    let mut login_marker_verified = false;
    let mut dashboard_marker_verified = false;

    let mut stack: Vec<(&Value, usize)> = vec![(doc_root, 0)];
    while let Some((node, depth)) = stack.pop() {
        if total_dom_nodes_visited >= MAX_DOM_NODES_VISITED {
            truncated = true;
            break;
        }
        total_dom_nodes_visited += 1;

        if let Some(node_frame) = node.get("frameId").and_then(|v| v.as_str())
            && node_frame != frame_id
        {
            continue;
        }

        let node_type = node.get("nodeType").and_then(|v| v.as_i64()).unwrap_or(0);
        if node_type == 1 {
            let dom_node_id = node.get("nodeId").and_then(|v| v.as_i64()).unwrap_or(0);
            let backend_node_id = node
                .get("backendNodeId")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let tag = node
                .get("nodeName")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let attrs = parse_allowlisted_attrs(node.get("attributes").and_then(|v| v.as_array()));

            if attrs.test_id.as_deref() == Some(LOGIN_MARKER_TEST_ID) {
                login_marker_verified = true;
            }
            if attrs.test_id.as_deref() == Some(DASHBOARD_MARKER_TEST_ID) {
                dashboard_marker_verified = true;
            }

            if dom_node_id > 0
                && backend_node_id > 0
                && is_control_element(&tag, &attrs)
                && seen_dom_ids.insert(dom_node_id)
            {
                total_controls_matched += 1;
                if controls.len() < MAX_INVENTORY_CONTROLS {
                    let ax = ax_map.get(&backend_node_id);
                    let ax_name = ax.and_then(|a| a.name.as_deref());
                    let sensitive = is_sensitive_control(
                        attrs.input_type.as_deref(),
                        attrs.test_id.as_deref(),
                        attrs.aria_label.as_deref(),
                        ax_name,
                    );
                    let role = attrs
                        .role
                        .clone()
                        .or_else(|| ax.and_then(|a| a.role.clone()))
                        .or_else(|| default_role_for_tag(&tag, attrs.input_type.as_deref()));
                    let accessible_name = if sensitive {
                        Some("[REDACTED]".to_string())
                    } else {
                        ax.and_then(|a| a.name.clone())
                            .or_else(|| attrs.aria_label.clone())
                    };
                    let disabled = attrs.disabled || ax.is_some_and(|a| a.disabled);

                    controls.push(ControlSummary {
                        dom_node_id,
                        backend_node_id,
                        ax_node_id: ax.map(|a| a.ax_node_id.clone()),
                        tag: truncate_text(&tag),
                        role,
                        accessible_name,
                        test_id: attrs.test_id,
                        input_type: attrs.input_type,
                        disabled,
                        redacted: sensitive,
                    });
                } else {
                    truncated = true;
                }
            }
        }

        if depth < MAX_DOM_DEPTH
            && let Some(children) = node.get("children").and_then(|v| v.as_array())
        {
            for child in children.iter().rev() {
                stack.push((child, depth + 1));
            }
        } else if node
            .get("children")
            .and_then(|v| v.as_array())
            .is_some_and(|c| !c.is_empty())
        {
            truncated = true;
        }
    }

    DomInventory {
        schema_version: BROWSER_SCHEMA_VERSION,
        frame_id: frame_id.to_string(),
        observation_revision,
        login_marker_verified,
        dashboard_marker_verified,
        controls,
        total_controls_matched,
        total_dom_nodes_visited,
        truncated,
    }
}

impl DomInventory {
    /// Resolves a control strictly by unique test ID or exact role+name within the expected frame and revision.
    pub fn find(
        &self,
        query: &FindQuery,
        expected_frame_id: &str,
        expected_revision: u64,
    ) -> FindResult {
        if expected_frame_id != self.frame_id {
            return FindResult::WrongFrame {
                expected: expected_frame_id.to_string(),
                actual: self.frame_id.clone(),
            };
        }
        if expected_revision != self.observation_revision {
            return FindResult::StaleRevision {
                expected: expected_revision,
                actual: self.observation_revision,
            };
        }
        if self.truncated {
            return FindResult::Unsupported {
                reason: "inventory truncated; locator uniqueness cannot be proven".to_string(),
            };
        }

        let matches: Vec<&ControlSummary> = match query {
            FindQuery::TestId { test_id } => {
                if test_id.trim().is_empty() {
                    return FindResult::Unsupported {
                        reason: "test_id query must not be empty".to_string(),
                    };
                }
                self.controls
                    .iter()
                    .filter(|c| c.test_id.as_deref() == Some(test_id.as_str()))
                    .collect()
            }
            FindQuery::RoleAndName { role, name } => {
                if role.trim().is_empty() || name.trim().is_empty() {
                    return FindResult::Unsupported {
                        reason: "role and name must both be non-empty".to_string(),
                    };
                }
                self.controls
                    .iter()
                    .filter(|c| {
                        !c.redacted
                            && c.role.as_deref() == Some(role.as_str())
                            && c.accessible_name.as_deref() == Some(name.as_str())
                    })
                    .collect()
            }
        };

        match matches.len() {
            0 => FindResult::Zero,
            1 => {
                let c = matches[0];
                FindResult::Found {
                    target: FindTarget {
                        schema_version: BROWSER_SCHEMA_VERSION,
                        frame_id: self.frame_id.clone(),
                        observation_revision: self.observation_revision,
                        dom_node_id: c.dom_node_id,
                        backend_node_id: c.backend_node_id,
                        ax_node_id: c.ax_node_id.clone(),
                        tag: c.tag.clone(),
                        role: c.role.clone(),
                        accessible_name: c.accessible_name.clone(),
                        test_id: c.test_id.clone(),
                        disabled: c.disabled,
                        redacted: c.redacted,
                    },
                }
            }
            n => FindResult::Ambiguous { match_count: n },
        }
    }
}

impl OwnedBrowser {
    /// Captures a bounded, redacted DOM/AX control inventory for the current attached frame and revision.
    pub fn inspect_dom_inventory(
        &mut self,
        timeout: Duration,
    ) -> Result<DomInventory, BrowserAttachError> {
        let deadline = Instant::now() + timeout;
        let frame_id = self
            .current_frame_id()
            .ok_or_else(|| {
                BrowserAttachError::Protocol(
                    "browser is not attached to a verified frame".to_string(),
                )
            })?
            .to_string();
        let revision = self.observation_revision();
        if revision == 0 {
            return Err(BrowserAttachError::Protocol(
                "observation revision is uninitialized".to_string(),
            ));
        }

        let cdp = self.cdp_mut()?;
        cdp.send_command("Accessibility.enable", serde_json::json!({}), deadline)
            .map_err(classify_cdp_err)?;
        let doc = cdp
            .send_command(
                "DOM.getDocument",
                serde_json::json!({ "depth": -1, "pierce": false }),
                deadline,
            )
            .map_err(classify_cdp_err)?;
        let ax_tree = cdp
            .send_command(
                "Accessibility.getFullAXTree",
                serde_json::json!({ "frameId": frame_id }),
                deadline,
            )
            .map_err(classify_cdp_err)?;

        let root = doc.get("root").ok_or_else(|| {
            BrowserAttachError::Protocol("missing root in DOM.getDocument".to_string())
        })?;
        let ax_map = parse_ax_map(&ax_tree, &frame_id);

        Ok(collect_dom_inventory(root, &ax_map, &frame_id, revision))
    }

    /// Fixed test-only helper that clicks the approved `[data-testid="open-dashboard"]` navigation button.
    #[cfg(test)]
    pub(crate) fn navigate_to_fixture_dashboard_for_test(
        &mut self,
        timeout: Duration,
    ) -> Result<(), BrowserAttachError> {
        let deadline = Instant::now() + timeout;
        let cdp = self.cdp_mut()?;

        let doc = cdp
            .send_command(
                "DOM.getDocument",
                serde_json::json!({ "depth": 0 }),
                deadline,
            )
            .map_err(classify_cdp_err)?;
        let root_id = doc
            .pointer("/root/nodeId")
            .and_then(|v| v.as_i64())
            .filter(|&id| id > 0)
            .ok_or_else(|| BrowserAttachError::Protocol("missing DOM root nodeId".to_string()))?;

        let query = cdp
            .send_command(
                "DOM.querySelector",
                serde_json::json!({
                    "nodeId": root_id,
                    "selector": DASHBOARD_NAV_SELECTOR,
                }),
                deadline,
            )
            .map_err(classify_cdp_err)?;
        let btn_node_id = query
            .get("nodeId")
            .and_then(|v| v.as_i64())
            .filter(|&id| id > 0)
            .ok_or_else(|| {
                BrowserAttachError::Protocol("open-dashboard button not found".to_string())
            })?;

        let box_model = cdp
            .send_command(
                "DOM.getBoxModel",
                serde_json::json!({ "nodeId": btn_node_id }),
                deadline,
            )
            .map_err(classify_cdp_err)?;
        let content = box_model
            .pointer("/model/content")
            .and_then(|v| v.as_array())
            .filter(|arr| arr.len() >= 8)
            .ok_or_else(|| {
                BrowserAttachError::Protocol("missing content quad in DOM.getBoxModel".to_string())
            })?;
        let x0 = content[0].as_f64().unwrap_or(0.0);
        let y0 = content[1].as_f64().unwrap_or(0.0);
        let x2 = content[4].as_f64().unwrap_or(0.0);
        let y2 = content[5].as_f64().unwrap_or(0.0);
        let cx = (x0 + x2) / 2.0;
        let cy = (y0 + y2) / 2.0;

        for event_type in ["mousePressed", "mouseReleased"] {
            cdp.send_command(
                "Input.dispatchMouseEvent",
                serde_json::json!({
                    "type": event_type,
                    "x": cx,
                    "y": cy,
                    "button": "left",
                    "clickCount": 1,
                }),
                deadline,
            )
            .map_err(classify_cdp_err)?;
        }

        loop {
            let doc = cdp
                .send_command(
                    "DOM.getDocument",
                    serde_json::json!({ "depth": 0 }),
                    deadline,
                )
                .map_err(classify_cdp_err)?;
            let root_id = doc
                .pointer("/root/nodeId")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if root_id > 0 {
                let q = cdp
                    .send_command(
                        "DOM.querySelector",
                        serde_json::json!({
                            "nodeId": root_id,
                            "selector": DASHBOARD_MARKER_SELECTOR,
                        }),
                        deadline,
                    )
                    .map_err(classify_cdp_err)?;
                if q.get("nodeId").and_then(|v| v.as_i64()).unwrap_or(0) > 0 {
                    self.bump_observation_revision();
                    return Ok(());
                }
            }

            let now = Instant::now();
            if now >= deadline {
                return Err(BrowserAttachError::Timeout(
                    "dashboard marker not found after approved navigation click".to_string(),
                ));
            }
            let sleep_for = deadline
                .saturating_duration_since(now)
                .min(Duration::from_millis(POLL_INTERVAL_MS));
            thread::sleep(sleep_for);
        }
    }
}

/// Runs the narrow read-only S2-T02 inspect check against the approved synthetic fixture URL (`http://127.0.0.1:4173/`).
pub fn run_browser_inspect(
    timeout_ms: u64,
    find_query: Option<FindQuery>,
) -> Result<BrowserInspectReport, String> {
    validate_browser_timeout_ms(timeout_ms)?;
    run_browser_inspect_for_url(
        runtime::APPROVED_URL,
        Duration::from_millis(timeout_ms),
        find_query,
    )
}

/// Internal helper for bounded read-only DOM/AX inspection against a validated loopback root URL.
pub fn run_browser_inspect_for_url(
    target_url: &str,
    timeout: Duration,
    find_query: Option<FindQuery>,
) -> Result<BrowserInspectReport, String> {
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
            return Ok(BrowserInspectReport {
                schema_version: BROWSER_SCHEMA_VERSION,
                run_id,
                status: BrowserSmokeStatus::Failed,
                url: target_url.to_string(),
                browser_pid: None,
                process_start_time_100ns: None,
                debug_port: None,
                profile_dir: profile_dir.display().to_string(),
                dom_ready_verified: false,
                inventory: None,
                find_result: None,
                style_evidence: None,
                visual_evidence: None,
                cleanup_confirmed: profile_removed,
                profile_removed,
                debug_port_closed: true,
                duration_ms: start.elapsed().as_millis() as u64,
                error: Some(err),
            });
        }
    };

    let pid = browser.pid();
    let start_id = browser.process_start_time_100ns();
    let debug_port = browser.debug_port();

    let remaining = timeout.saturating_sub(start.elapsed());
    let attach_res = browser.attach_and_verify_fixture(target_url, remaining);
    let inspect_res = match attach_res {
        Ok(()) => {
            let rem = timeout.saturating_sub(start.elapsed());
            match browser.inspect_dom_inventory(rem) {
                Ok(inv) => {
                    let style_rem = timeout.saturating_sub(start.elapsed());
                    match browser.inspect_style_evidence(
                        &inv,
                        &inv.frame_id,
                        inv.observation_revision,
                        style_rem,
                    ) {
                        Ok(style) => {
                            let visual_rem = timeout.saturating_sub(start.elapsed());
                            match browser.capture_visual_evidence(
                                &run_id,
                                &inv,
                                &style,
                                &inv.frame_id,
                                inv.observation_revision,
                                visual_rem,
                            ) {
                                Ok(visual) => Ok(Some((inv, Some(style), Some(visual)))),
                                Err(err) => Err(err.into_attach_error()),
                            }
                        }
                        Err(err) => Err(err.into_attach_error()),
                    }
                }
                Err(err) => Err(err),
            }
        }
        Err(err) => Err(err),
    };
    let cleanup = browser.close();

    let (
        mut status,
        dom_ready_verified,
        inventory,
        find_result,
        style_evidence,
        visual_evidence,
        mut error,
    ) = match inspect_res {
        Ok(Some((inv, style, visual))) => {
            let found = find_query
                .as_ref()
                .map(|q| inv.find(q, &inv.frame_id, inv.observation_revision));
            (
                BrowserSmokeStatus::Ready,
                true,
                Some(inv),
                found,
                style,
                visual,
                None,
            )
        }
        Ok(None) => (
            BrowserSmokeStatus::Ready,
            true,
            None,
            None,
            None,
            None,
            None,
        ),
        Err(err) => (
            err.status(),
            false,
            None,
            None,
            None,
            None,
            Some(err.message().to_string()),
        ),
    };

    if !cleanup.is_complete() && status == BrowserSmokeStatus::Ready {
        status = BrowserSmokeStatus::CleanupIncomplete;
        error = Some(format!(
            "browser cleanup incomplete (terminated={}, port_closed={}, profile_removed={})",
            cleanup.process_terminated, cleanup.debug_port_closed, cleanup.profile_removed
        ));
    }

    Ok(BrowserInspectReport {
        schema_version: BROWSER_SCHEMA_VERSION,
        run_id,
        status,
        url: target_url.to_string(),
        browser_pid: Some(pid),
        process_start_time_100ns: start_id,
        debug_port: Some(debug_port),
        profile_dir: profile_dir.display().to_string(),
        dom_ready_verified,
        inventory,
        find_result,
        style_evidence,
        visual_evidence,
        cleanup_confirmed: cleanup.is_complete(),
        profile_removed: cleanup.profile_removed,
        debug_port_closed: cleanup.debug_port_closed,
        duration_ms: start.elapsed().as_millis() as u64,
        error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    const SYNTHETIC_HTML: &str = r#"<!doctype html>
<html>
<body>
  <main id="app-root" data-testid="app-ready">
    <section id="login-view" data-testid="login-page" aria-label="Login fixture">
      <h1>QA Forge fixture</h1>
      <label for="synthetic-secret-input">Synthetic token</label>
      <input id="synthetic-secret-input" type="password" data-testid="synthetic-secret" aria-label="Synthetic token" value="SYNTHETIC_TEST_SECRET_VALUE" readonly />
      <button id="open-dash-btn" data-testid="open-dashboard">Open dashboard</button>
    </section>
  </main>
  <script>
    document.getElementById('open-dash-btn').addEventListener('click', function () {
      document.getElementById('app-root').innerHTML =
        '<section id="dash-view" data-testid="dashboard-page" aria-label="Dashboard fixture">' +
        '<h1>Dashboard</h1>' +
        '<button data-testid="open-first">Open</button>' +
        '<button data-testid="open-second">Open</button>' +
        '<button data-testid="disabled-action" disabled>Disabled action</button>' +
        '</section>';
    });
  </script>
</body>
</html>"#;

    #[test]
    fn redacts_sensitive_controls_and_never_reads_value_attribute() {
        let doc_root = serde_json::json!({
            "nodeId": 1,
            "backendNodeId": 10,
            "nodeType": 1,
            "nodeName": "DIV",
            "frameId": "FRAME_1",
            "children": [
                {
                    "nodeId": 2,
                    "backendNodeId": 20,
                    "nodeType": 1,
                    "nodeName": "INPUT",
                    "frameId": "FRAME_1",
                    "attributes": [
                        "type", "password",
                        "data-testid", "synthetic-secret",
                        "aria-label", "Synthetic token",
                        "value", "DO_NOT_LEAK_THIS_SECRET"
                    ]
                },
                {
                    "nodeId": 3,
                    "backendNodeId": 30,
                    "nodeType": 1,
                    "nodeName": "BUTTON",
                    "frameId": "FRAME_1",
                    "attributes": ["data-testid", "open-dashboard"]
                }
            ]
        });

        let ax_response = serde_json::json!({
            "nodes": [
                {
                    "nodeId": "ax-20",
                    "ignored": false,
                    "frameId": "FRAME_1",
                    "backendDOMNodeId": 20,
                    "role": { "value": "textbox" },
                    "name": { "value": "Synthetic token" },
                    "value": { "value": "DO_NOT_LEAK_THIS_SECRET" }
                },
                {
                    "nodeId": "ax-30",
                    "ignored": false,
                    "frameId": "FRAME_1",
                    "backendDOMNodeId": 30,
                    "role": { "value": "button" },
                    "name": { "value": "Open dashboard" }
                }
            ]
        });

        let ax_map = parse_ax_map(&ax_response, "FRAME_1");
        let inv = collect_dom_inventory(&doc_root, &ax_map, "FRAME_1", 1);
        let serialized = serde_json::to_string(&inv).expect("serialize");
        assert!(!serialized.contains("DO_NOT_LEAK_THIS_SECRET"));

        let secret = inv
            .controls
            .iter()
            .find(|c| c.test_id.as_deref() == Some("synthetic-secret"))
            .expect("secret control present");
        assert!(secret.redacted);
        assert_eq!(secret.accessible_name.as_deref(), Some("[REDACTED]"));
        assert_eq!(secret.dom_node_id, 2);
        assert_eq!(secret.backend_node_id, 20);
        assert_eq!(secret.ax_node_id.as_deref(), Some("ax-20"));

        assert_eq!(
            inv.find(
                &FindQuery::RoleAndName {
                    role: "textbox".to_string(),
                    name: "[REDACTED]".to_string(),
                },
                "FRAME_1",
                1
            ),
            FindResult::Zero
        );
    }

    #[test]
    fn find_returns_explicit_zero_ambiguous_stale_and_wrong_frame() {
        let inv = DomInventory {
            schema_version: BROWSER_SCHEMA_VERSION,
            frame_id: "FRAME_1".to_string(),
            observation_revision: 2,
            login_marker_verified: false,
            dashboard_marker_verified: true,
            controls: vec![
                ControlSummary {
                    dom_node_id: 11,
                    backend_node_id: 101,
                    ax_node_id: Some("ax-1".to_string()),
                    tag: "button".to_string(),
                    role: Some("button".to_string()),
                    accessible_name: Some("Open".to_string()),
                    test_id: Some("open-first".to_string()),
                    input_type: None,
                    disabled: false,
                    redacted: false,
                },
                ControlSummary {
                    dom_node_id: 12,
                    backend_node_id: 102,
                    ax_node_id: Some("ax-2".to_string()),
                    tag: "button".to_string(),
                    role: Some("button".to_string()),
                    accessible_name: Some("Open".to_string()),
                    test_id: Some("open-second".to_string()),
                    input_type: None,
                    disabled: false,
                    redacted: false,
                },
            ],
            total_controls_matched: 2,
            total_dom_nodes_visited: 10,
            truncated: false,
        };

        assert!(matches!(
            inv.find(
                &FindQuery::TestId {
                    test_id: "open-first".to_string()
                },
                "FRAME_1",
                2
            ),
            FindResult::Found { .. }
        ));
        assert_eq!(
            inv.find(
                &FindQuery::RoleAndName {
                    role: "button".to_string(),
                    name: "Open".to_string()
                },
                "FRAME_1",
                2
            ),
            FindResult::Ambiguous { match_count: 2 }
        );
        assert_eq!(
            inv.find(
                &FindQuery::TestId {
                    test_id: "missing".to_string()
                },
                "FRAME_1",
                2
            ),
            FindResult::Zero
        );
        assert_eq!(
            inv.find(
                &FindQuery::TestId {
                    test_id: "open-first".to_string()
                },
                "FRAME_1",
                1
            ),
            FindResult::StaleRevision {
                expected: 1,
                actual: 2
            }
        );
        assert_eq!(
            inv.find(
                &FindQuery::TestId {
                    test_id: "open-first".to_string()
                },
                "FRAME_OTHER",
                2
            ),
            FindResult::WrongFrame {
                expected: "FRAME_OTHER".to_string(),
                actual: "FRAME_1".to_string()
            }
        );

        let mut incomplete = inv.clone();
        incomplete.truncated = true;
        assert!(matches!(
            incomplete.find(
                &FindQuery::TestId {
                    test_id: "open-first".to_string()
                },
                "FRAME_1",
                2
            ),
            FindResult::Unsupported { .. }
        ));
    }

    #[test]
    fn real_chrome_dom_inventory_navigation_ambiguity_stale_and_redaction() {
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
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                        let mut req_buf = [0_u8; 1024];
                        let _ = stream.read(&mut req_buf);
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            SYNTHETIC_HTML.len(),
                            SYNTHETIC_HTML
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
        let profile_dir = data_root.join(format!("{}-dom-test", next_browser_run_id()));

        let mut browser =
            OwnedBrowser::launch(&profile_dir, Duration::from_secs(10)).expect("launch Chrome");
        browser
            .attach_and_verify_fixture(&url, Duration::from_secs(10))
            .expect("attach to synthetic fixture");

        let login_inv = browser
            .inspect_dom_inventory(Duration::from_secs(5))
            .expect("login inventory");
        assert!(login_inv.login_marker_verified);
        assert!(!login_inv.dashboard_marker_verified);
        let login_json = serde_json::to_string(&login_inv).expect("serialize login inventory");
        assert!(!login_json.contains("SYNTHETIC_TEST_SECRET_VALUE"));

        let login_rev = login_inv.observation_revision;
        let frame_id = login_inv.frame_id.clone();

        let secret_find = login_inv.find(
            &FindQuery::TestId {
                test_id: "synthetic-secret".to_string(),
            },
            &frame_id,
            login_rev,
        );
        match secret_find {
            FindResult::Found { target } => {
                assert!(target.redacted);
                assert_eq!(target.accessible_name.as_deref(), Some("[REDACTED]"));
            }
            other => panic!("expected redacted secret target, got {other:?}"),
        }

        let nav_find = login_inv.find(
            &FindQuery::RoleAndName {
                role: "button".to_string(),
                name: "Open dashboard".to_string(),
            },
            &frame_id,
            login_rev,
        );
        match nav_find {
            FindResult::Found { target } => {
                assert!(target.dom_node_id > 0);
                assert!(target.backend_node_id > 0);
                assert!(target.ax_node_id.is_some());
                assert_ne!(target.dom_node_id.to_string(), target.ax_node_id.unwrap());
            }
            other => panic!("expected Open dashboard button, got {other:?}"),
        }

        browser
            .navigate_to_fixture_dashboard_for_test(Duration::from_secs(5))
            .expect("navigate to dashboard");
        let dash_inv = browser
            .inspect_dom_inventory(Duration::from_secs(5))
            .expect("dashboard inventory");
        assert!(dash_inv.dashboard_marker_verified);
        assert!(dash_inv.observation_revision > login_rev);

        // Stale revision check against dashboard inventory using login revision.
        assert_eq!(
            dash_inv.find(
                &FindQuery::TestId {
                    test_id: "open-first".to_string(),
                },
                &frame_id,
                login_rev
            ),
            FindResult::StaleRevision {
                expected: login_rev,
                actual: dash_inv.observation_revision
            }
        );

        // Duplicate exact button name "Open" must fail as Ambiguous.
        assert_eq!(
            dash_inv.find(
                &FindQuery::RoleAndName {
                    role: "button".to_string(),
                    name: "Open".to_string(),
                },
                &frame_id,
                dash_inv.observation_revision
            ),
            FindResult::Ambiguous { match_count: 2 }
        );

        // Unique test IDs on dashboard resolve cleanly.
        assert!(matches!(
            dash_inv.find(
                &FindQuery::TestId {
                    test_id: "open-first".to_string(),
                },
                &frame_id,
                dash_inv.observation_revision
            ),
            FindResult::Found { .. }
        ));
        match dash_inv.find(
            &FindQuery::TestId {
                test_id: "disabled-action".to_string(),
            },
            &frame_id,
            dash_inv.observation_revision,
        ) {
            FindResult::Found { target } => assert!(target.disabled),
            other => panic!("expected disabled-action, got {other:?}"),
        }

        let cleanup = browser.close();
        stop.store(true, Ordering::Relaxed);
        let _ = server.join();

        assert!(cleanup.is_complete());
        assert!(!Path::new(&profile_dir).exists());
    }
}
