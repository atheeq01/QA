use super::{
    BROWSER_SCHEMA_VERSION, BrowserAttachError, OwnedBrowser, classify_cdp_err,
    dom::{ControlSummary, DomInventory, FindQuery, FindResult, FindTarget},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::thread;
use std::time::{Duration, Instant};

pub const MAX_INPUT_CHARS: usize = 512;
const WAIT_POLL_MS: u64 = 50;

/// Trusted in-memory secret store used only by local scenario execution (`secret_ref`).
#[derive(Debug, Clone, Default)]
pub struct SecretStore {
    entries: HashMap<String, String>,
}

impl SecretStore {
    pub fn with_synthetic_defaults() -> Self {
        let mut store = Self::default();
        store.insert("fixture.password", "SYNTHETIC_VALID_PASS_2026");
        store.insert("fixture.wrong_password", "SYNTHETIC_WRONG_PASS_0000");
        store
    }

    pub fn insert(&mut self, key: impl Into<String>, secret: impl Into<String>) {
        self.entries.insert(key.into(), secret.into());
    }

    pub fn resolve(&self, secret_ref: &str) -> Option<&str> {
        self.entries.get(secret_ref).map(String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputSource {
    Literal(String),
    SecretRef(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AllowedKey {
    Enter,
    Tab,
    Escape,
    Backspace,
    Space,
    ArrowDown,
    ArrowUp,
}

impl AllowedKey {
    fn key_spec(self) -> (&'static str, &'static str, i64, Option<&'static str>) {
        match self {
            Self::Enter => ("Enter", "Enter", 13, Some("\r")),
            Self::Tab => ("Tab", "Tab", 9, None),
            Self::Escape => ("Escape", "Escape", 27, None),
            Self::Backspace => ("Backspace", "Backspace", 8, None),
            Self::Space => (" ", "Space", 32, Some(" ")),
            Self::ArrowDown => ("ArrowDown", "ArrowDown", 40, None),
            Self::ArrowUp => ("ArrowUp", "ArrowUp", 38, None),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum WebAction {
    Click {
        locator: FindQuery,
    },
    Fill {
        locator: FindQuery,
        input: InputSource,
    },
    TypeText {
        locator: FindQuery,
        input: InputSource,
    },
    PressKey {
        locator: Option<FindQuery>,
        key: AllowedKey,
    },
    Select {
        locator: FindQuery,
        option_value: String,
    },
    SetChecked {
        locator: FindQuery,
        checked: bool,
    },
    Scroll {
        delta_x: f64,
        delta_y: f64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionStatus {
    Performed,
    NotFound,
    Ambiguous,
    StaleRevision,
    Disabled,
    Obscured,
    SecretPolicyViolation,
    InvalidOption,
    Unsupported,
    Timeout,
    ProtocolError,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionOutcome {
    pub schema_version: u32,
    pub status: ActionStatus,
    pub method: String,
    pub observation_revision: u64,
    pub elapsed_ms: u64,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "predicate", rename_all = "snake_case")]
pub enum WaitPredicate {
    Visible {
        locator: FindQuery,
    },
    Hidden {
        locator: FindQuery,
    },
    Enabled {
        locator: FindQuery,
    },
    AccessibleNameContains {
        locator: FindQuery,
        substring: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaitOutcome {
    pub matched: bool,
    pub observation_revision: u64,
    pub elapsed_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateDiff {
    pub from_revision: u64,
    pub to_revision: u64,
    pub added_refs: Vec<String>,
    pub removed_refs: Vec<String>,
    pub changed_refs: Vec<String>,
}

fn control_stable_key(ctrl: &ControlSummary) -> String {
    if let Some(ref tid) = ctrl.test_id
        && !tid.is_empty()
    {
        return format!("testid:{tid}");
    }
    format!("backend:{}", ctrl.backend_node_id)
}

/// Computes bounded control state changes (`added`, `removed`, `changed`) between two DOM snapshots.
pub fn diff_dom_inventories(before: &DomInventory, after: &DomInventory) -> StateDiff {
    let before_map: BTreeMap<String, (&Option<String>, bool, &Option<String>)> = before
        .controls
        .iter()
        .map(|c| {
            (
                control_stable_key(c),
                (&c.role, c.disabled, &c.accessible_name),
            )
        })
        .collect();
    let after_map: BTreeMap<String, (&Option<String>, bool, &Option<String>)> = after
        .controls
        .iter()
        .map(|c| {
            (
                control_stable_key(c),
                (&c.role, c.disabled, &c.accessible_name),
            )
        })
        .collect();

    let mut added_refs = Vec::new();
    let mut removed_refs = Vec::new();
    let mut changed_refs = Vec::new();

    for (k, v_after) in &after_map {
        match before_map.get(k) {
            None => added_refs.push(k.clone()),
            Some(v_before) if v_before != v_after => changed_refs.push(k.clone()),
            Some(_) => {}
        }
    }
    for k in before_map.keys() {
        if !after_map.contains_key(k) {
            removed_refs.push(k.clone());
        }
    }

    StateDiff {
        from_revision: before.observation_revision,
        to_revision: after.observation_revision,
        added_refs,
        removed_refs,
        changed_refs,
    }
}

fn resolve_input_text(
    input: &InputSource,
    target_redacted: bool,
    secrets: &SecretStore,
) -> Result<String, (ActionStatus, String)> {
    let resolved = match input {
        InputSource::Literal(val) => {
            if target_redacted {
                return Err((
                    ActionStatus::SecretPolicyViolation,
                    "sensitive/redacted fields require a secret_ref and reject literal text"
                        .to_string(),
                ));
            }
            val.clone()
        }
        InputSource::SecretRef(r) => secrets
            .resolve(r)
            .ok_or_else(|| {
                (
                    ActionStatus::SecretPolicyViolation,
                    format!("unknown secret_ref '{r}' in trusted local SecretStore"),
                )
            })?
            .to_string(),
    };

    if resolved.chars().count() > MAX_INPUT_CHARS {
        return Err((
            ActionStatus::Unsupported,
            format!("input exceeds MAX_INPUT_CHARS ({MAX_INPUT_CHARS})"),
        ));
    }
    Ok(resolved)
}

impl OwnedBrowser {
    /// Performs a single typed S4a action with live locator re-resolution, hit-test, and secret guards.
    pub fn perform_action(
        &mut self,
        action: &WebAction,
        expected_revision: Option<u64>,
        secrets: &SecretStore,
        timeout: Duration,
    ) -> ActionOutcome {
        let start = Instant::now();
        let deadline = start + timeout;

        if let Some(exp_rev) = expected_revision
            && exp_rev != self.observation_revision()
        {
            return ActionOutcome {
                schema_version: BROWSER_SCHEMA_VERSION,
                status: ActionStatus::StaleRevision,
                method: "revision_guard".to_string(),
                observation_revision: self.observation_revision(),
                elapsed_ms: start.elapsed().as_millis() as u64,
                detail: Some(format!(
                    "expected observation_revision {exp_rev}, current is {}",
                    self.observation_revision()
                )),
            };
        }

        match action {
            WebAction::Scroll { delta_x, delta_y } => {
                if !delta_x.is_finite() || !delta_y.is_finite() {
                    return self.outcome(
                        ActionStatus::Unsupported,
                        "cdp_mouse_wheel",
                        start,
                        Some("non-finite scroll delta".to_string()),
                    );
                }
                let res = self.cdp_mut().and_then(|cdp| {
                    cdp.send_command(
                        "Input.dispatchMouseEvent",
                        json!({
                            "type": "mouseWheel",
                            "x": 120.0,
                            "y": 120.0,
                            "deltaX": delta_x,
                            "deltaY": delta_y,
                        }),
                        deadline,
                    )
                    .map_err(classify_cdp_err)
                });
                match res {
                    Ok(_) => {
                        self.bump_observation_revision();
                        self.outcome(ActionStatus::Performed, "cdp_mouse_wheel", start, None)
                    }
                    Err(err) => self.attach_err_outcome("cdp_mouse_wheel", start, err),
                }
            }
            WebAction::Click { locator } => self.exec_click(locator, start, deadline),
            WebAction::Fill { locator, input } => {
                self.exec_fill(locator, input, secrets, start, deadline)
            }
            WebAction::TypeText { locator, input } => {
                self.exec_type_text(locator, input, secrets, start, deadline)
            }
            WebAction::PressKey { locator, key } => {
                self.exec_press_key(locator.as_ref(), *key, start, deadline)
            }
            WebAction::Select {
                locator,
                option_value,
            } => self.exec_select(locator, option_value, start, deadline),
            WebAction::SetChecked { locator, checked } => {
                self.exec_set_checked(locator, *checked, start, deadline)
            }
        }
    }

    /// Waits up to `timeout` for a specific DOM/AX state predicate to hold.
    pub fn wait_for_predicate(
        &mut self,
        predicate: &WaitPredicate,
        timeout: Duration,
    ) -> WaitOutcome {
        let start = Instant::now();
        let deadline = start + timeout;

        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return WaitOutcome {
                    matched: false,
                    observation_revision: self.observation_revision(),
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    error: Some("timed out waiting for UI state predicate".to_string()),
                };
            }

            match self.inspect_dom_inventory(rem) {
                Ok(inv) => {
                    let matched = match predicate {
                        WaitPredicate::Visible { locator } => matches!(
                            inv.find(locator, &inv.frame_id, inv.observation_revision),
                            FindResult::Found { .. }
                        ),
                        WaitPredicate::Hidden { locator } => matches!(
                            inv.find(locator, &inv.frame_id, inv.observation_revision),
                            FindResult::Zero
                        ),
                        WaitPredicate::Enabled { locator } => {
                            match inv.find(locator, &inv.frame_id, inv.observation_revision) {
                                FindResult::Found { target } => !target.disabled,
                                _ => false,
                            }
                        }
                        WaitPredicate::AccessibleNameContains { locator, substring } => {
                            match inv.find(locator, &inv.frame_id, inv.observation_revision) {
                                FindResult::Found { target } => {
                                    !target.redacted
                                        && target
                                            .accessible_name
                                            .as_deref()
                                            .is_some_and(|n| n.contains(substring.as_str()))
                                }
                                _ => false,
                            }
                        }
                    };

                    if matched {
                        return WaitOutcome {
                            matched: true,
                            observation_revision: self.observation_revision(),
                            elapsed_ms: start.elapsed().as_millis() as u64,
                            error: None,
                        };
                    }
                }
                Err(BrowserAttachError::Timeout(msg))
                | Err(BrowserAttachError::Protocol(msg))
                | Err(BrowserAttachError::WrongTarget(msg)) => {
                    return WaitOutcome {
                        matched: false,
                        observation_revision: self.observation_revision(),
                        elapsed_ms: start.elapsed().as_millis() as u64,
                        error: Some(msg),
                    };
                }
            }

            let sleep_for = deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(WAIT_POLL_MS));
            if sleep_for.is_zero() {
                return WaitOutcome {
                    matched: false,
                    observation_revision: self.observation_revision(),
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    error: Some("timed out waiting for UI state predicate".to_string()),
                };
            }
            thread::sleep(sleep_for);
        }
    }

    /// Reads whether a checkbox/radio control is currently checked via an audited fixed DOM property read.
    pub fn read_checked_state(
        &mut self,
        locator: &FindQuery,
        timeout: Duration,
    ) -> Result<bool, String> {
        let deadline = Instant::now() + timeout;
        let target = self
            .resolve_unique_live_target(locator, deadline)
            .map_err(|(_, msg)| msg)?;
        let cdp = self.cdp_mut().map_err(|e| format!("{e:?}"))?;
        read_node_checked_fixed(cdp, target.backend_node_id, deadline)
    }

    fn outcome(
        &self,
        status: ActionStatus,
        method: &str,
        start: Instant,
        detail: Option<String>,
    ) -> ActionOutcome {
        ActionOutcome {
            schema_version: BROWSER_SCHEMA_VERSION,
            status,
            method: method.to_string(),
            observation_revision: self.observation_revision(),
            elapsed_ms: start.elapsed().as_millis() as u64,
            detail,
        }
    }

    fn attach_err_outcome(
        &self,
        method: &str,
        start: Instant,
        err: BrowserAttachError,
    ) -> ActionOutcome {
        let (st, msg) = match err {
            BrowserAttachError::Timeout(m) => (ActionStatus::Timeout, m),
            BrowserAttachError::WrongTarget(m) | BrowserAttachError::Protocol(m) => {
                (ActionStatus::ProtocolError, m)
            }
        };
        self.outcome(st, method, start, Some(msg))
    }

    fn resolve_unique_live_target(
        &mut self,
        locator: &FindQuery,
        deadline: Instant,
    ) -> Result<FindTarget, (ActionStatus, String)> {
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Err((
                ActionStatus::Timeout,
                "deadline exhausted before live locator resolution".to_string(),
            ));
        }
        let inv = self.inspect_dom_inventory(rem).map_err(|e| match e {
            BrowserAttachError::Timeout(m) => (ActionStatus::Timeout, m),
            BrowserAttachError::WrongTarget(m) | BrowserAttachError::Protocol(m) => {
                (ActionStatus::ProtocolError, m)
            }
        })?;

        match inv.find(locator, &inv.frame_id, inv.observation_revision) {
            FindResult::Found { target } => Ok(target),
            FindResult::Zero => Err((
                ActionStatus::NotFound,
                "locator matched zero controls in current frame".to_string(),
            )),
            FindResult::Ambiguous { match_count } => Err((
                ActionStatus::Ambiguous,
                format!("locator matched {match_count} controls; refusing ambiguous action"),
            )),
            FindResult::StaleRevision { expected, actual } => Err((
                ActionStatus::StaleRevision,
                format!("stale revision: expected {expected}, actual {actual}"),
            )),
            FindResult::WrongFrame { expected, actual } => Err((
                ActionStatus::ProtocolError,
                format!("wrong frame: expected '{expected}', actual '{actual}'"),
            )),
            FindResult::Unsupported { reason } => Err((ActionStatus::Unsupported, reason)),
        }
    }

    fn scroll_and_verify_unobscured_center(
        &mut self,
        backend_node_id: i64,
        deadline: Instant,
    ) -> Result<(f64, f64), (ActionStatus, String)> {
        let cdp = self
            .cdp_mut()
            .map_err(|e| (ActionStatus::ProtocolError, format!("{e:?}")))?;

        cdp.send_command(
            "DOM.scrollIntoViewIfNeeded",
            json!({ "backendNodeId": backend_node_id }),
            deadline,
        )
        .map_err(|m| map_cdp_msg_err(&m))?;

        let box_model = cdp
            .send_command(
                "DOM.getBoxModel",
                json!({ "backendNodeId": backend_node_id }),
                deadline,
            )
            .map_err(|m| map_cdp_msg_err(&m))?;

        let quad = box_model
            .pointer("/model/border")
            .or_else(|| box_model.pointer("/model/content"))
            .and_then(|v| v.as_array())
            .filter(|a| a.len() >= 8)
            .ok_or_else(|| {
                (
                    ActionStatus::NotFound,
                    "control has no rendered box model".to_string(),
                )
            })?;

        let mut xs = [0.0_f64; 4];
        let mut ys = [0.0_f64; 4];
        for i in 0..4 {
            xs[i] = quad[i * 2].as_f64().unwrap_or(0.0);
            ys[i] = quad[i * 2 + 1].as_f64().unwrap_or(0.0);
        }
        let min_x = xs.into_iter().fold(f64::INFINITY, f64::min);
        let max_x = xs.into_iter().fold(f64::NEG_INFINITY, f64::max);
        let min_y = ys.into_iter().fold(f64::INFINITY, f64::min);
        let max_y = ys.into_iter().fold(f64::NEG_INFINITY, f64::max);
        if (max_x - min_x) <= 0.0 || (max_y - min_y) <= 0.0 {
            return Err((
                ActionStatus::NotFound,
                "control has zero-area bounds".to_string(),
            ));
        }

        let cx = (min_x + max_x) / 2.0;
        let cy = (min_y + max_y) / 2.0;

        // Verify hit target at (cx, cy) belongs to target node or one of its descendants.
        let hit = cdp
            .send_command(
                "DOM.getNodeForLocation",
                json!({
                    "x": cx.round() as i64,
                    "y": cy.round() as i64,
                    "includeUserAgentShadowDOM": false,
                }),
                deadline,
            )
            .map_err(|m| map_cdp_msg_err(&m))?;

        let hit_backend = hit
            .get("backendNodeId")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if hit_backend != backend_node_id
            && !subtree_contains_backend_id(cdp, backend_node_id, hit_backend, deadline)?
        {
            return Err((
                ActionStatus::Obscured,
                format!(
                    "pointer target at ({cx:.1}, {cy:.1}) is obscured by another element (hit backendNodeId={hit_backend})"
                ),
            ));
        }

        Ok((cx, cy))
    }

    fn exec_click(
        &mut self,
        locator: &FindQuery,
        start: Instant,
        deadline: Instant,
    ) -> ActionOutcome {
        let target = match self.resolve_unique_live_target(locator, deadline) {
            Ok(t) => t,
            Err((st, msg)) => return self.outcome(st, "cdp_mouse_click", start, Some(msg)),
        };
        if target.disabled {
            return self.outcome(
                ActionStatus::Disabled,
                "cdp_mouse_click",
                start,
                Some("refusing click on disabled control".to_string()),
            );
        }

        let (cx, cy) =
            match self.scroll_and_verify_unobscured_center(target.backend_node_id, deadline) {
                Ok(pt) => pt,
                Err((st, msg)) => return self.outcome(st, "cdp_mouse_click", start, Some(msg)),
            };

        let click_res = self.cdp_mut().and_then(|cdp| {
            cdp.send_command(
                "Input.dispatchMouseEvent",
                json!({ "type": "mouseMoved", "x": cx, "y": cy }),
                deadline,
            )
            .map_err(classify_cdp_err)?;
            cdp.dispatch_left_click(cx, cy, deadline)
                .map_err(classify_cdp_err)
        });

        match click_res {
            Ok(_) => {
                self.bump_observation_revision();
                self.outcome(ActionStatus::Performed, "cdp_mouse_click", start, None)
            }
            Err(err) => self.attach_err_outcome("cdp_mouse_click", start, err),
        }
    }

    fn focus_editable_target(
        &mut self,
        locator: &FindQuery,
        deadline: Instant,
    ) -> Result<FindTarget, (ActionStatus, String)> {
        let target = self.resolve_unique_live_target(locator, deadline)?;
        if target.disabled {
            return Err((
                ActionStatus::Disabled,
                "refusing text entry on disabled control".to_string(),
            ));
        }
        if !matches!(target.tag.as_str(), "input" | "textarea") {
            return Err((
                ActionStatus::Unsupported,
                format!(
                    "control tag '{}' does not support text fill/type",
                    target.tag
                ),
            ));
        }

        let (cx, cy) =
            self.scroll_and_verify_unobscured_center(target.backend_node_id, deadline)?;
        let cdp = self
            .cdp_mut()
            .map_err(|e| (ActionStatus::ProtocolError, format!("{e:?}")))?;
        cdp.send_command(
            "Input.dispatchMouseEvent",
            json!({
                "type": "mousePressed",
                "x": cx,
                "y": cy,
                "button": "left",
                "buttons": 1,
                "clickCount": 1,
            }),
            deadline,
        )
        .map_err(|m| map_cdp_msg_err(&m))?;
        cdp.send_command(
            "Input.dispatchMouseEvent",
            json!({
                "type": "mouseReleased",
                "x": cx,
                "y": cy,
                "button": "left",
                "buttons": 0,
                "clickCount": 1,
            }),
            deadline,
        )
        .map_err(|m| map_cdp_msg_err(&m))?;
        cdp.send_command(
            "DOM.focus",
            json!({ "backendNodeId": target.backend_node_id }),
            deadline,
        )
        .map_err(|m| map_cdp_msg_err(&m))?;

        Ok(target)
    }

    fn exec_fill(
        &mut self,
        locator: &FindQuery,
        input: &InputSource,
        secrets: &SecretStore,
        start: Instant,
        deadline: Instant,
    ) -> ActionOutcome {
        let target = match self.focus_editable_target(locator, deadline) {
            Ok(t) => t,
            Err((st, msg)) => return self.outcome(st, "cdp_fill", start, Some(msg)),
        };
        let text = match resolve_input_text(input, target.redacted, secrets) {
            Ok(t) => t,
            Err((st, msg)) => return self.outcome(st, "cdp_fill", start, Some(msg)),
        };

        let fill_res = self.cdp_mut().and_then(|cdp| {
            // Select existing text via Blink's native selectAll editing command, then Backspace, then insertText.
            cdp.send_command(
                "Input.dispatchKeyEvent",
                json!({
                    "type": "rawKeyDown",
                    "key": "a",
                    "code": "KeyA",
                    "windowsVirtualKeyCode": 65,
                    "modifiers": 2,
                    "commands": ["selectAll"],
                }),
                deadline,
            )
            .map_err(classify_cdp_err)?;
            cdp.send_command(
                "Input.dispatchKeyEvent",
                json!({
                    "type": "keyUp",
                    "key": "a",
                    "code": "KeyA",
                    "windowsVirtualKeyCode": 65,
                    "modifiers": 2,
                }),
                deadline,
            )
            .map_err(classify_cdp_err)?;
            cdp.send_command(
                "Input.dispatchKeyEvent",
                json!({
                    "type": "rawKeyDown",
                    "key": "Backspace",
                    "code": "Backspace",
                    "windowsVirtualKeyCode": 8,
                }),
                deadline,
            )
            .map_err(classify_cdp_err)?;
            cdp.send_command(
                "Input.dispatchKeyEvent",
                json!({
                    "type": "keyUp",
                    "key": "Backspace",
                    "code": "Backspace",
                    "windowsVirtualKeyCode": 8,
                }),
                deadline,
            )
            .map_err(classify_cdp_err)?;

            if !text.is_empty() {
                cdp.send_command("Input.insertText", json!({ "text": text }), deadline)
                    .map_err(classify_cdp_err)?;
            }
            Ok(())
        });

        match fill_res {
            Ok(()) => {
                self.bump_observation_revision();
                self.outcome(ActionStatus::Performed, "cdp_fill", start, None)
            }
            Err(err) => self.attach_err_outcome("cdp_fill", start, err),
        }
    }

    fn exec_type_text(
        &mut self,
        locator: &FindQuery,
        input: &InputSource,
        secrets: &SecretStore,
        start: Instant,
        deadline: Instant,
    ) -> ActionOutcome {
        let target = match self.focus_editable_target(locator, deadline) {
            Ok(t) => t,
            Err((st, msg)) => return self.outcome(st, "cdp_type_keys", start, Some(msg)),
        };
        let text = match resolve_input_text(input, target.redacted, secrets) {
            Ok(t) => t,
            Err((st, msg)) => return self.outcome(st, "cdp_type_keys", start, Some(msg)),
        };

        let type_res = self.cdp_mut().and_then(|cdp| {
            // Move caret to end so typing enters at caret rather than replacing selection.
            cdp.send_command(
                "Input.dispatchKeyEvent",
                json!({
                    "type": "rawKeyDown",
                    "key": "End",
                    "code": "End",
                    "windowsVirtualKeyCode": 35,
                }),
                deadline,
            )
            .map_err(classify_cdp_err)?;
            cdp.send_command(
                "Input.dispatchKeyEvent",
                json!({
                    "type": "keyUp",
                    "key": "End",
                    "code": "End",
                    "windowsVirtualKeyCode": 35,
                }),
                deadline,
            )
            .map_err(classify_cdp_err)?;

            for ch in text.chars() {
                let s = ch.to_string();
                if ch.is_ascii() && !ch.is_ascii_control() {
                    let vk = ch.to_ascii_uppercase() as i64;
                    cdp.send_command(
                        "Input.dispatchKeyEvent",
                        json!({
                            "type": "keyDown",
                            "key": s,
                            "text": s,
                            "unmodifiedText": s,
                            "windowsVirtualKeyCode": vk,
                        }),
                        deadline,
                    )
                    .map_err(classify_cdp_err)?;
                    cdp.send_command(
                        "Input.dispatchKeyEvent",
                        json!({
                            "type": "keyUp",
                            "key": s,
                            "windowsVirtualKeyCode": vk,
                        }),
                        deadline,
                    )
                    .map_err(classify_cdp_err)?;
                } else {
                    // Non-ASCII / Unicode characters use insertText while still emitting a synthetic keyDown notification.
                    cdp.send_command(
                        "Input.dispatchKeyEvent",
                        json!({
                            "type": "keyDown",
                            "key": "Process",
                            "windowsVirtualKeyCode": 229,
                        }),
                        deadline,
                    )
                    .map_err(classify_cdp_err)?;
                    cdp.send_command("Input.insertText", json!({ "text": s }), deadline)
                        .map_err(classify_cdp_err)?;
                    cdp.send_command(
                        "Input.dispatchKeyEvent",
                        json!({
                            "type": "keyUp",
                            "key": "Process",
                            "windowsVirtualKeyCode": 229,
                        }),
                        deadline,
                    )
                    .map_err(classify_cdp_err)?;
                }
            }
            Ok(())
        });

        match type_res {
            Ok(()) => {
                self.bump_observation_revision();
                self.outcome(ActionStatus::Performed, "cdp_type_keys", start, None)
            }
            Err(err) => self.attach_err_outcome("cdp_type_keys", start, err),
        }
    }

    fn exec_press_key(
        &mut self,
        locator: Option<&FindQuery>,
        key: AllowedKey,
        start: Instant,
        deadline: Instant,
    ) -> ActionOutcome {
        if let Some(loc) = locator {
            let target = match self.resolve_unique_live_target(loc, deadline) {
                Ok(t) => t,
                Err((st, msg)) => return self.outcome(st, "cdp_press_key", start, Some(msg)),
            };
            if target.disabled {
                return self.outcome(
                    ActionStatus::Disabled,
                    "cdp_press_key",
                    start,
                    Some("refusing press_key on disabled control".to_string()),
                );
            }
            if let Err(err) = self.cdp_mut().and_then(|cdp| {
                cdp.send_command(
                    "DOM.focus",
                    json!({ "backendNodeId": target.backend_node_id }),
                    deadline,
                )
                .map_err(classify_cdp_err)
            }) {
                return self.attach_err_outcome("cdp_press_key", start, err);
            }
        }

        let (k_name, k_code, vk, maybe_text) = key.key_spec();
        let res = self.cdp_mut().and_then(|cdp| {
            let mut down = json!({
                "type": if maybe_text.is_some() { "keyDown" } else { "rawKeyDown" },
                "key": k_name,
                "code": k_code,
                "windowsVirtualKeyCode": vk,
                "nativeVirtualKeyCode": vk,
            });
            if let Some(txt) = maybe_text {
                down["text"] = json!(txt);
                down["unmodifiedText"] = json!(txt);
            }
            cdp.send_command("Input.dispatchKeyEvent", down, deadline)
                .map_err(classify_cdp_err)?;
            cdp.send_command(
                "Input.dispatchKeyEvent",
                json!({
                    "type": "keyUp",
                    "key": k_name,
                    "code": k_code,
                    "windowsVirtualKeyCode": vk,
                    "nativeVirtualKeyCode": vk,
                }),
                deadline,
            )
            .map_err(classify_cdp_err)
        });

        match res {
            Ok(_) => {
                self.bump_observation_revision();
                self.outcome(ActionStatus::Performed, "cdp_press_key", start, None)
            }
            Err(err) => self.attach_err_outcome("cdp_press_key", start, err),
        }
    }

    fn exec_select(
        &mut self,
        locator: &FindQuery,
        option_value: &str,
        start: Instant,
        deadline: Instant,
    ) -> ActionOutcome {
        if option_value.is_empty() || option_value.len() > MAX_INPUT_CHARS {
            return self.outcome(
                ActionStatus::InvalidOption,
                "cdp_select_option",
                start,
                Some("option_value must be 1..=512 characters".to_string()),
            );
        }
        let target = match self.resolve_unique_live_target(locator, deadline) {
            Ok(t) => t,
            Err((st, msg)) => return self.outcome(st, "cdp_select_option", start, Some(msg)),
        };
        if target.disabled {
            return self.outcome(
                ActionStatus::Disabled,
                "cdp_select_option",
                start,
                Some("refusing select on disabled control".to_string()),
            );
        }
        if target.tag != "select" {
            return self.outcome(
                ActionStatus::Unsupported,
                "cdp_select_option",
                start,
                Some(format!("expected <select> element, found <{}>", target.tag)),
            );
        }
        if let Err((st, msg)) =
            self.scroll_and_verify_unobscured_center(target.backend_node_id, deadline)
        {
            return self.outcome(st, "cdp_select_option", start, Some(msg));
        }

        let res = self.cdp_mut().and_then(|cdp| {
            select_native_option_fixed(cdp, target.backend_node_id, option_value, deadline)
        });

        match res {
            Ok(true) => {
                self.bump_observation_revision();
                self.outcome(ActionStatus::Performed, "cdp_select_option", start, None)
            }
            Ok(false) => self.outcome(
                ActionStatus::InvalidOption,
                "cdp_select_option",
                start,
                Some(format!("option '{option_value}' not found in <select>")),
            ),
            Err(err) => self.attach_err_outcome("cdp_select_option", start, err),
        }
    }

    fn exec_set_checked(
        &mut self,
        locator: &FindQuery,
        desired: bool,
        start: Instant,
        deadline: Instant,
    ) -> ActionOutcome {
        let target = match self.resolve_unique_live_target(locator, deadline) {
            Ok(t) => t,
            Err((st, msg)) => return self.outcome(st, "cdp_set_checked", start, Some(msg)),
        };
        if target.disabled {
            return self.outcome(
                ActionStatus::Disabled,
                "cdp_set_checked",
                start,
                Some("refusing set_checked on disabled control".to_string()),
            );
        }

        let current = match self
            .cdp_mut()
            .map_err(|e| format!("{e:?}"))
            .and_then(|cdp| read_node_checked_fixed(cdp, target.backend_node_id, deadline))
        {
            Ok(val) => val,
            Err(msg) => {
                return self.outcome(
                    ActionStatus::ProtocolError,
                    "cdp_set_checked",
                    start,
                    Some(msg),
                );
            }
        };

        if current != desired {
            let click_out = self.exec_click(locator, start, deadline);
            if click_out.status != ActionStatus::Performed {
                return click_out;
            }
        } else {
            self.bump_observation_revision();
        }

        match self
            .cdp_mut()
            .map_err(|e| format!("{e:?}"))
            .and_then(|cdp| read_node_checked_fixed(cdp, target.backend_node_id, deadline))
        {
            Ok(actual) if actual == desired => {
                self.outcome(ActionStatus::Performed, "cdp_set_checked", start, None)
            }
            Ok(actual) => self.outcome(
                ActionStatus::ProtocolError,
                "cdp_set_checked",
                start,
                Some(format!(
                    "checkbox state remained {actual} after toggling toward {desired}"
                )),
            ),
            Err(msg) => self.outcome(
                ActionStatus::ProtocolError,
                "cdp_set_checked",
                start,
                Some(msg),
            ),
        }
    }
}

fn map_cdp_msg_err(msg: &str) -> (ActionStatus, String) {
    if msg.contains("timed out") {
        (ActionStatus::Timeout, msg.to_string())
    } else {
        (ActionStatus::ProtocolError, msg.to_string())
    }
}

fn subtree_contains_backend_id(
    cdp: &mut super::cdp::CdpClient,
    root_backend_id: i64,
    needle_backend_id: i64,
    deadline: Instant,
) -> Result<bool, (ActionStatus, String)> {
    let desc = cdp
        .send_command(
            "DOM.describeNode",
            json!({ "backendNodeId": root_backend_id, "depth": 8 }),
            deadline,
        )
        .map_err(|m| map_cdp_msg_err(&m))?;
    let Some(node) = desc.get("node") else {
        return Ok(false);
    };
    Ok(node_contains_backend(node, needle_backend_id))
}

fn node_contains_backend(node: &Value, needle: i64) -> bool {
    if node.get("backendNodeId").and_then(|v| v.as_i64()) == Some(needle) {
        return true;
    }
    node.get("children")
        .and_then(|v| v.as_array())
        .is_some_and(|arr| arr.iter().any(|c| node_contains_backend(c, needle)))
}

/// Fixed, audited internal helper reading `.checked` boolean on a resolved checkbox/radio element.
/// Never accepts caller/model script strings.
fn read_node_checked_fixed(
    cdp: &mut super::cdp::CdpClient,
    backend_node_id: i64,
    deadline: Instant,
) -> Result<bool, String> {
    const AUDITED_READ_CHECKED_FN: &str = "function() { return Boolean(this && this.checked); }";
    let resolved = cdp.send_command(
        "DOM.resolveNode",
        json!({ "backendNodeId": backend_node_id }),
        deadline,
    )?;
    let obj_id = resolved
        .pointer("/object/objectId")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing objectId in DOM.resolveNode".to_string())?;

    let call = cdp.send_command(
        "Runtime.callFunctionOn",
        json!({
            "objectId": obj_id,
            "functionDeclaration": AUDITED_READ_CHECKED_FN,
            "returnByValue": true,
        }),
        deadline,
    )?;
    call.pointer("/result/value")
        .and_then(|v| v.as_bool())
        .ok_or_else(|| "checked property did not return a boolean".to_string())
}

/// Fixed, audited internal helper selecting a matching `<option>` on a `<select>` and dispatching native `input` + `change` events.
/// Option text/value is passed strictly as a structured CDP `CallArgument`, never interpolated into source.
fn select_native_option_fixed(
    cdp: &mut super::cdp::CdpClient,
    backend_node_id: i64,
    option_value: &str,
    deadline: Instant,
) -> Result<bool, BrowserAttachError> {
    const AUDITED_SELECT_FN: &str = "function(desired) {
        if (!this || !this.options) return false;
        let idx = -1;
        for (let i = 0; i < this.options.length; i++) {
            const opt = this.options[i];
            if (!opt.disabled && (opt.value === desired || (opt.text && opt.text.trim() === desired))) {
                idx = i;
                break;
            }
        }
        if (idx < 0) return false;
        this.selectedIndex = idx;
        this.dispatchEvent(new Event('input', { bubbles: true }));
        this.dispatchEvent(new Event('change', { bubbles: true }));
        return true;
    }";

    let resolved = cdp
        .send_command(
            "DOM.resolveNode",
            json!({ "backendNodeId": backend_node_id }),
            deadline,
        )
        .map_err(classify_cdp_err)?;
    let obj_id = resolved
        .pointer("/object/objectId")
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            BrowserAttachError::Protocol("missing objectId in DOM.resolveNode".to_string())
        })?;

    let call = cdp
        .send_command(
            "Runtime.callFunctionOn",
            json!({
                "objectId": obj_id,
                "functionDeclaration": AUDITED_SELECT_FN,
                "arguments": [{ "value": option_value }],
                "returnByValue": true,
            }),
            deadline,
        )
        .map_err(classify_cdp_err)?;

    Ok(call
        .pointer("/result/value")
        .and_then(|v| v.as_bool())
        .unwrap_or(false))
}
