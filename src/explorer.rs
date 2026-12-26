use crate::ai::{AiAdvisorOutcome, AiConfig, AiRunMode, propose_scenarios_with_ai};
use crate::browser::{
    OwnedBrowser,
    act::{ActionStatus, SecretStore, WaitPredicate, WebAction},
    dom::{DomInventory, FindQuery},
    next_browser_run_id, remove_profile_dir_with_retry, resolve_browser_data_root,
    validate_loopback_root_url,
};
use crate::runtime;
use crate::scenario::{ScenarioRunReport, reset_fixture_http};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

pub const EXPLORER_SCHEMA_VERSION: u32 = 1;
pub const APPROVED_EXPLORE_PROFILE_ID: &str = "web-nav";
pub const DEFAULT_MAX_STATES: usize = 15;
pub const DEFAULT_MAX_ACTIONS: usize = 30;
pub const DEFAULT_MAX_DEPTH: usize = 4;
pub const DEFAULT_EXPLORE_TIMEOUT_MS: u64 = 30_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExploreBounds {
    pub max_states: usize,
    pub max_actions: usize,
    pub max_depth: usize,
    pub timeout_ms: u64,
}

impl Default for ExploreBounds {
    fn default() -> Self {
        Self {
            max_states: DEFAULT_MAX_STATES,
            max_actions: DEFAULT_MAX_ACTIONS,
            max_depth: DEFAULT_MAX_DEPTH,
            timeout_ms: DEFAULT_EXPLORE_TIMEOUT_MS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovedNavEdge {
    pub id: String,
    pub from_screen: String,
    pub action_test_id: String,
    pub expected_to_screen: String,
    pub target_marker_test_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    NotInNavigationAllowlist,
    ExternalLink,
    Disabled,
    RedactedSensitive,
    AmbiguousName,
    BudgetReached,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkippedControlRecord {
    pub screen: String,
    pub control_ref: String,
    pub tag: String,
    pub reason: SkipReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisitedState {
    pub state_key: String,
    pub screen: String,
    pub frame_id: String,
    pub first_revision: u64,
    pub depth: usize,
    pub control_test_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraversedEdge {
    pub edge_id: String,
    pub from_screen: String,
    pub to_screen: String,
    pub action_test_id: String,
    pub observation_revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExploreStopReason {
    CompletedApprovedGraph,
    MaxStatesReached,
    MaxActionsReached,
    MaxDepthReached,
    TimeoutReached,
    NavigationFailed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposedScenario {
    pub id: String,
    pub title: String,
    pub target_screen: String,
    pub step_test_ids: Vec<String>,
    pub rationale: String,
    pub confidence: f64,
    pub approved: bool,
    pub approval_required: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExploreReport {
    pub schema_version: u32,
    pub run_id: String,
    pub profile_id: String,
    pub target_url: String,
    pub stop_reason: ExploreStopReason,
    pub bounds: ExploreBounds,
    pub actions_performed: usize,
    pub visited_states: Vec<VisitedState>,
    pub traversed_edges: Vec<TraversedEdge>,
    pub unvisited_approved_edges: Vec<String>,
    pub skipped_controls: Vec<SkippedControlRecord>,
    pub ai_advisor: AiAdvisorOutcome,
    pub proposed_scenarios: Vec<ProposedScenario>,
    pub cleanup_confirmed: bool,
    pub profile_removed: bool,
    pub debug_port_closed: bool,
    pub duration_ms: u64,
    pub error: Option<String>,
}

/// Returns the reviewed navigation allowlist for the synthetic `web-nav` profile (Guide 8.7).
pub fn reviewed_web_nav_allowlist() -> Vec<ApprovedNavEdge> {
    vec![
        ApprovedNavEdge {
            id: "nav-login-to-dashboard".to_string(),
            from_screen: "login".to_string(),
            action_test_id: "open-dashboard".to_string(),
            expected_to_screen: "dashboard".to_string(),
            target_marker_test_id: "dashboard-page".to_string(),
        },
        ApprovedNavEdge {
            id: "nav-dashboard-to-customers".to_string(),
            from_screen: "dashboard".to_string(),
            action_test_id: "customers-nav".to_string(),
            expected_to_screen: "customers".to_string(),
            target_marker_test_id: "customers-page".to_string(),
        },
        ApprovedNavEdge {
            id: "nav-customers-to-dashboard".to_string(),
            from_screen: "customers".to_string(),
            action_test_id: "dashboard-nav".to_string(),
            expected_to_screen: "dashboard".to_string(),
            target_marker_test_id: "dashboard-page".to_string(),
        },
        ApprovedNavEdge {
            id: "nav-dashboard-to-settings".to_string(),
            from_screen: "dashboard".to_string(),
            action_test_id: "settings-nav".to_string(),
            expected_to_screen: "settings".to_string(),
            target_marker_test_id: "settings-page".to_string(),
        },
        ApprovedNavEdge {
            id: "nav-settings-to-dashboard".to_string(),
            from_screen: "settings".to_string(),
            action_test_id: "dashboard-nav".to_string(),
            expected_to_screen: "dashboard".to_string(),
            target_marker_test_id: "dashboard-page".to_string(),
        },
        ApprovedNavEdge {
            id: "nav-dashboard-to-login".to_string(),
            from_screen: "dashboard".to_string(),
            action_test_id: "back-to-login".to_string(),
            expected_to_screen: "login".to_string(),
            target_marker_test_id: "login-page".to_string(),
        },
    ]
}

pub fn validate_explore_bounds(profile: &str, bounds: &ExploreBounds) -> Result<(), String> {
    if profile != APPROVED_EXPLORE_PROFILE_ID {
        return Err(format!(
            "unsupported explore profile '{profile}'; only '{APPROVED_EXPLORE_PROFILE_ID}' is approved"
        ));
    }
    if bounds.max_states == 0 || bounds.max_states > 50 {
        return Err("max_states must be between 1 and 50".to_string());
    }
    if bounds.max_actions == 0 || bounds.max_actions > 100 {
        return Err("max_actions must be between 1 and 100".to_string());
    }
    if bounds.max_depth == 0 || bounds.max_depth > 10 {
        return Err("max_depth must be between 1 and 10".to_string());
    }
    if !(500..=120_000).contains(&bounds.timeout_ms) {
        return Err("timeout_ms must be between 500 and 120000".to_string());
    }
    Ok(())
}

fn identify_screen_and_key(inv: &DomInventory) -> (String, String, Vec<String>) {
    let mut test_ids: Vec<String> = inv
        .controls
        .iter()
        .filter(|c| !c.redacted)
        .filter_map(|c| c.test_id.clone())
        .collect();
    test_ids.sort();
    test_ids.dedup();

    let screen = if test_ids.iter().any(|t| t == "login-page") {
        "login"
    } else if test_ids.iter().any(|t| t == "dashboard-page") {
        "dashboard"
    } else if test_ids.iter().any(|t| t == "customers-page") {
        "customers"
    } else if test_ids.iter().any(|t| t == "settings-page") {
        "settings"
    } else {
        "unknown"
    };

    let state_key = format!("{screen}:{}:{}", inv.frame_id, test_ids.join(","));
    (screen.to_string(), state_key, test_ids)
}

fn catalogue_skipped_controls(
    screen: &str,
    inv: &DomInventory,
    allowlisted_test_ids: &BTreeSet<&str>,
    seen_skips: &mut BTreeSet<(String, String)>,
    out: &mut Vec<SkippedControlRecord>,
) {
    let mut name_counts: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for c in &inv.controls {
        if !c.redacted
            && let (Some(r), Some(n)) = (c.role.as_deref(), c.accessible_name.as_deref())
        {
            *name_counts.entry((r, n)).or_insert(0) += 1;
        }
    }

    for c in &inv.controls {
        let ctrl_ref = c
            .test_id
            .clone()
            .unwrap_or_else(|| format!("dom-{}", c.dom_node_id));
        if matches!(
            ctrl_ref.as_str(),
            "app-ready"
                | "login-page"
                | "dashboard-page"
                | "customers-page"
                | "settings-page"
                | "contrast-defect"
                | "keydown-count"
                | "customers-summary"
                | "settings-summary"
                | "signed-in-banner"
        ) {
            continue;
        }

        if let Some(tid) = c.test_id.as_deref()
            && allowlisted_test_ids.contains(tid)
        {
            continue;
        }

        let reason = if c.redacted {
            SkipReason::RedactedSensitive
        } else if c.disabled {
            SkipReason::Disabled
        } else if c.tag == "a" {
            SkipReason::ExternalLink
        } else if let (Some(r), Some(n)) = (c.role.as_deref(), c.accessible_name.as_deref())
            && name_counts.get(&(r, n)).copied().unwrap_or(0) > 1
        {
            SkipReason::AmbiguousName
        } else {
            SkipReason::NotInNavigationAllowlist
        };

        let safe_ref = if c.redacted {
            "[REDACTED_CONTROL]".to_string()
        } else {
            ctrl_ref
        };
        if seen_skips.insert((screen.to_string(), safe_ref.clone())) {
            out.push(SkippedControlRecord {
                screen: screen.to_string(),
                control_ref: safe_ref,
                tag: c.tag.clone(),
                reason,
            });
        }
    }
}

/// Runs the bounded S4b safe explorer on the approved fixture (`http://127.0.0.1:4173/`)
/// and optionally requests unapproved typed scenario proposals via the S3 Gemini gateway.
pub fn run_bounded_explore(
    profile: &str,
    bounds: ExploreBounds,
    ai_mode: AiRunMode,
    dotenv_override: Option<&Path>,
) -> Result<ExploreReport, String> {
    validate_explore_bounds(profile, &bounds)?;
    run_bounded_explore_for_url(
        runtime::APPROVED_URL,
        profile,
        bounds,
        ai_mode,
        dotenv_override,
    )
}

pub fn run_bounded_explore_for_url(
    target_url: &str,
    profile: &str,
    bounds: ExploreBounds,
    ai_mode: AiRunMode,
    dotenv_override: Option<&Path>,
) -> Result<ExploreReport, String> {
    validate_explore_bounds(profile, &bounds)?;
    let port = validate_loopback_root_url(target_url)?;
    let start = Instant::now();
    let deadline = start + Duration::from_millis(bounds.timeout_ms);
    let run_id = next_browser_run_id();

    let _ = reset_fixture_http(port, None, Duration::from_secs(2));

    let data_root = resolve_browser_data_root()?;
    fs::create_dir_all(&data_root)
        .map_err(|err| format!("failed creating browser data root: {err}"))?;
    let profile_dir = data_root.join(&run_id);

    let allowlist = reviewed_web_nav_allowlist();
    let allowlisted_test_ids: BTreeSet<&str> = allowlist
        .iter()
        .map(|e| e.action_test_id.as_str())
        .collect();
    let secrets = SecretStore::default();

    let mut browser =
        match OwnedBrowser::launch(&profile_dir, Duration::from_millis(bounds.timeout_ms)) {
            Ok(b) => b,
            Err(err) => {
                let profile_removed = remove_profile_dir_with_retry(&profile_dir);
                return Ok(ExploreReport {
                    schema_version: EXPLORER_SCHEMA_VERSION,
                    run_id,
                    profile_id: profile.to_string(),
                    target_url: target_url.to_string(),
                    stop_reason: ExploreStopReason::NavigationFailed,
                    bounds,
                    actions_performed: 0,
                    visited_states: Vec::new(),
                    traversed_edges: Vec::new(),
                    unvisited_approved_edges: allowlist.into_iter().map(|e| e.id).collect(),
                    skipped_controls: Vec::new(),
                    ai_advisor: AiAdvisorOutcome::disabled_default(),
                    proposed_scenarios: Vec::new(),
                    cleanup_confirmed: profile_removed,
                    profile_removed,
                    debug_port_closed: true,
                    duration_ms: start.elapsed().as_millis() as u64,
                    error: Some(err),
                });
            }
        };

    let mut visited_states: Vec<VisitedState> = Vec::new();
    let mut visited_keys: BTreeSet<String> = BTreeSet::new();
    let mut screen_depth: BTreeMap<String, usize> = BTreeMap::new();
    let mut traversed_edges: Vec<TraversedEdge> = Vec::new();
    let mut traversed_ids: BTreeSet<String> = BTreeSet::new();
    let mut skipped_controls: Vec<SkippedControlRecord> = Vec::new();
    let mut seen_skips: BTreeSet<(String, String)> = BTreeSet::new();
    let mut actions_performed = 0usize;
    let stop_reason: ExploreStopReason;
    let mut nav_error: Option<String> = None;

    let rem_attach = deadline.saturating_duration_since(Instant::now());
    if let Err(err) = browser.attach_and_verify_fixture(target_url, rem_attach) {
        stop_reason = ExploreStopReason::NavigationFailed;
        nav_error = Some(format!("{err:?}"));
    } else {
        loop {
            if Instant::now() >= deadline {
                stop_reason = ExploreStopReason::TimeoutReached;
                break;
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            let inv = match browser.inspect_dom_inventory(rem) {
                Ok(i) => i,
                Err(e) => {
                    stop_reason = ExploreStopReason::NavigationFailed;
                    nav_error = Some(format!("{e:?}"));
                    break;
                }
            };

            let (screen, state_key, test_ids) = identify_screen_and_key(&inv);
            let cur_depth = *screen_depth.get(&screen).unwrap_or(&0);

            if !visited_keys.contains(&state_key) {
                if visited_states.len() >= bounds.max_states {
                    stop_reason = ExploreStopReason::MaxStatesReached;
                    break;
                }
                visited_keys.insert(state_key.clone());
                visited_states.push(VisitedState {
                    state_key,
                    screen: screen.clone(),
                    frame_id: inv.frame_id.clone(),
                    first_revision: inv.observation_revision,
                    depth: cur_depth,
                    control_test_ids: test_ids,
                });
            }

            catalogue_skipped_controls(
                &screen,
                &inv,
                &allowlisted_test_ids,
                &mut seen_skips,
                &mut skipped_controls,
            );

            // Pick next unvisited approved edge from current screen, or a shortest approved path edge toward an screen with unvisited outgoing edges.
            let next_edge = select_next_approved_edge(&screen, &allowlist, &traversed_ids);
            let Some(edge) = next_edge else {
                stop_reason = ExploreStopReason::CompletedApprovedGraph;
                break;
            };

            if cur_depth >= bounds.max_depth && !screen_depth.contains_key(&edge.expected_to_screen)
            {
                stop_reason = ExploreStopReason::MaxDepthReached;
                break;
            }
            if actions_performed >= bounds.max_actions {
                stop_reason = ExploreStopReason::MaxActionsReached;
                break;
            }

            let step_rem = deadline.saturating_duration_since(Instant::now());
            let act_out = browser.perform_action(
                &WebAction::Click {
                    locator: FindQuery::TestId {
                        test_id: edge.action_test_id.clone(),
                    },
                },
                None,
                &secrets,
                step_rem,
            );
            actions_performed += 1;
            if act_out.status != ActionStatus::Performed {
                stop_reason = ExploreStopReason::NavigationFailed;
                nav_error = act_out.detail;
                break;
            }

            let wait_rem = deadline.saturating_duration_since(Instant::now());
            let wait_out = browser.wait_for_predicate(
                &WaitPredicate::Visible {
                    locator: FindQuery::TestId {
                        test_id: edge.target_marker_test_id.clone(),
                    },
                },
                wait_rem,
            );
            if !wait_out.matched {
                stop_reason = ExploreStopReason::NavigationFailed;
                nav_error = wait_out.error;
                break;
            }

            screen_depth
                .entry(edge.expected_to_screen.clone())
                .or_insert(cur_depth + 1);
            if traversed_ids.insert(edge.id.clone()) {
                traversed_edges.push(TraversedEdge {
                    edge_id: edge.id.clone(),
                    from_screen: edge.from_screen.clone(),
                    to_screen: edge.expected_to_screen.clone(),
                    action_test_id: edge.action_test_id.clone(),
                    observation_revision: wait_out.observation_revision,
                });
            }
        }
    }

    let cleanup = browser.close();
    let unvisited_approved_edges: Vec<String> = allowlist
        .iter()
        .filter(|e| !traversed_ids.contains(&e.id))
        .map(|e| e.id.clone())
        .collect();

    let ai_cfg = AiConfig::load(dotenv_override, ai_mode)?;
    let (ai_advisor, proposed_scenarios) =
        propose_scenarios_with_ai(&visited_states, &traversed_edges, &ai_cfg, "synthetic");

    Ok(ExploreReport {
        schema_version: EXPLORER_SCHEMA_VERSION,
        run_id,
        profile_id: profile.to_string(),
        target_url: target_url.to_string(),
        stop_reason,
        bounds,
        actions_performed,
        visited_states,
        traversed_edges,
        unvisited_approved_edges,
        skipped_controls,
        ai_advisor,
        proposed_scenarios,
        cleanup_confirmed: cleanup.is_complete(),
        profile_removed: cleanup.profile_removed,
        debug_port_closed: cleanup.debug_port_closed,
        duration_ms: start.elapsed().as_millis() as u64,
        error: nav_error,
    })
}

fn select_next_approved_edge<'a>(
    current_screen: &str,
    allowlist: &'a [ApprovedNavEdge],
    traversed_ids: &BTreeSet<String>,
) -> Option<&'a ApprovedNavEdge> {
    // 1. Prefer direct unvisited outgoing edge from current_screen.
    if let Some(direct) = allowlist
        .iter()
        .find(|e| e.from_screen == current_screen && !traversed_ids.contains(&e.id))
    {
        return Some(direct);
    }

    // 2. Otherwise BFS along approved edges to reach a screen that still has an unvisited outgoing edge.
    let screens_with_unvisited: BTreeSet<&str> = allowlist
        .iter()
        .filter(|e| !traversed_ids.contains(&e.id))
        .map(|e| e.from_screen.as_str())
        .collect();
    if screens_with_unvisited.is_empty() {
        return None;
    }

    let mut queue: VecDeque<(&str, &'a ApprovedNavEdge)> = VecDeque::new();
    let mut seen_screens: BTreeSet<&str> = BTreeSet::new();
    seen_screens.insert(current_screen);

    for edge in allowlist.iter().filter(|e| e.from_screen == current_screen) {
        if seen_screens.insert(edge.expected_to_screen.as_str()) {
            queue.push_back((edge.expected_to_screen.as_str(), edge));
        }
    }

    while let Some((scr, first_step)) = queue.pop_front() {
        if screens_with_unvisited.contains(scr) {
            return Some(first_step);
        }
        for edge in allowlist.iter().filter(|e| e.from_screen == scr) {
            if seen_screens.insert(edge.expected_to_screen.as_str()) {
                queue.push_back((edge.expected_to_screen.as_str(), first_step));
            }
        }
    }

    None
}

/// Renders a concise Markdown report for a scenario replay or bounded exploration run (Guide 17.3 & 19.1 S4).
pub fn format_concise_markdown_report(
    explore: Option<&ExploreReport>,
    scenario: Option<&ScenarioRunReport>,
) -> String {
    let mut out = String::from("# QA Forge Web MVP Report\n\n");

    if let Some(sc) = scenario {
        out.push_str(&format!(
            "## Scenario Replay: `{}` (v{})\n\
             - **Aggregate verdict:** `{:?}`\n\
             - **AI inference calls during replay:** `{}` (zero-model deterministic replay={})\n\
             - **Duration:** `{} ms`\n\
             - **Cleanup confirmed:** `{}`\n\n\
             | Step | Required | Status | Elapsed (ms) | Detail |\n\
             |---|---|---|---|---|\n",
            sc.scenario_id,
            sc.scenario_version,
            sc.aggregate_status,
            if sc.zero_ai_calls { 0 } else { 1 },
            sc.zero_ai_calls,
            sc.duration_ms,
            sc.cleanup_confirmed,
        ));
        for step in &sc.steps {
            out.push_str(&format!(
                "| `{}` | `{}` | `{:?}` | `{}` | {} |\n",
                step.step_id,
                step.required,
                step.status,
                step.elapsed_ms,
                step.detail.as_deref().unwrap_or("-"),
            ));
        }
        out.push('\n');
    }

    if let Some(ex) = explore {
        out.push_str(&format!(
            "## Bounded Exploration: `{}`\n\
             - **Stop reason:** `{:?}`\n\
             - **States visited:** `{}` / `{}`\n\
             - **Actions performed:** `{}` / `{}`\n\
             - **Traversed approved edges:** `{}` (unvisited: `{}`)\n\
             - **Skipped unsafe/unapproved controls:** `{}`\n\
             - **AI proposal status:** `{:?}` (proposals: `{}`, all require human approval)\n\
             - **Cleanup confirmed:** `{}`\n",
            ex.profile_id,
            ex.stop_reason,
            ex.visited_states.len(),
            ex.bounds.max_states,
            ex.actions_performed,
            ex.bounds.max_actions,
            ex.traversed_edges.len(),
            ex.unvisited_approved_edges.len(),
            ex.skipped_controls.len(),
            ex.ai_advisor.status,
            ex.proposed_scenarios.len(),
            ex.cleanup_confirmed,
        ));
    }

    out
}
