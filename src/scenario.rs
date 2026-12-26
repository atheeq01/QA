use crate::browser::{
    OwnedBrowser,
    act::{
        ActionStatus, AllowedKey, InputSource, SecretStore, WaitPredicate, WebAction,
        diff_dom_inventories,
    },
    dom::{FindQuery, FindResult},
    next_browser_run_id, remove_profile_dir_with_retry, resolve_browser_data_root,
    validate_loopback_root_url,
};
use crate::policy;
use crate::runtime;
use crate::types::{AggregateStatus, OutcomeStatus, TestOutcome};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

pub const SCENARIO_SCHEMA_VERSION: u32 = 1;
const MAX_SCENARIO_FILE_BYTES: usize = 128 * 1024;
const MAX_SCENARIO_STEPS: usize = 64;
const DEFAULT_STEP_TIMEOUT_MS: u64 = 8_000;
const ORACLE_HTTP_TIMEOUT_MS: u64 = 2_000;
const MAX_ORACLE_RESP_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenarioDefinition {
    pub schema_version: u32,
    pub id: String,
    pub version: u32,
    pub fixture: String,
    pub approved: bool,
    pub deadline_ms: u64,
    pub steps: Vec<ScenarioStep>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenarioStep {
    pub id: String,
    pub required: bool,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    pub op: ScenarioOp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScenarioOp {
    Reset {
        broken_mode: Option<String>,
    },
    Attach,
    Click {
        locator: FindQuery,
    },
    Fill {
        locator: FindQuery,
        input: InputSource,
    },
    Type {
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
    Wait {
        predicate: WaitPredicate,
    },
    Assert {
        assertion: AssertionSpec,
    },
    TrackSince {
        from_step_id: String,
    },
    Capture,
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "check", rename_all = "snake_case")]
pub enum AssertionSpec {
    Visible {
        locator: FindQuery,
        expected: bool,
    },
    Disabled {
        locator: FindQuery,
        expected: bool,
    },
    Checked {
        locator: FindQuery,
        expected: bool,
    },
    AccessibleNameContains {
        locator: FindQuery,
        expected_substring: String,
    },
    /// Independent read-only server identity oracle (`GET /__qa/identity`).
    FixtureIdentity {
        expected_user: Option<String>,
        expected_authenticated: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepExecutionRecord {
    pub step_id: String,
    pub required: bool,
    pub status: OutcomeStatus,
    pub elapsed_ms: u64,
    pub observation_revision: Option<u64>,
    pub detail: Option<String>,
    pub artifacts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenarioRunReport {
    pub schema_version: u32,
    pub scenario_id: String,
    pub scenario_version: u32,
    pub run_id: String,
    pub target_url: String,
    pub aggregate_status: AggregateStatus,
    pub zero_ai_calls: bool,
    pub cleanup_confirmed: bool,
    pub profile_removed: bool,
    pub debug_port_closed: bool,
    pub duration_ms: u64,
    pub steps: Vec<StepExecutionRecord>,
}

/// Parses and validates a versioned `ScenarioDefinition` JSON file.
pub fn load_and_validate_scenario(path: &Path) -> Result<ScenarioDefinition, String> {
    let bytes = fs::read(path)
        .map_err(|err| format!("failed to read scenario '{}': {err}", path.display()))?;
    if bytes.len() > MAX_SCENARIO_FILE_BYTES {
        return Err(format!(
            "scenario file exceeds {MAX_SCENARIO_FILE_BYTES} byte limit"
        ));
    }
    let raw =
        String::from_utf8(bytes).map_err(|_| "scenario file must be UTF-8 JSON".to_string())?;
    parse_and_validate_scenario_str(&raw)
}

pub fn parse_and_validate_scenario_str(raw: &str) -> Result<ScenarioDefinition, String> {
    let scenario: ScenarioDefinition =
        serde_json::from_str(raw).map_err(|err| format!("invalid scenario JSON: {err}"))?;
    validate_scenario(&scenario)?;
    Ok(scenario)
}

pub fn validate_scenario(scenario: &ScenarioDefinition) -> Result<(), String> {
    if scenario.schema_version != SCENARIO_SCHEMA_VERSION {
        return Err(format!(
            "unsupported scenario schema_version {}; expected {SCENARIO_SCHEMA_VERSION}",
            scenario.schema_version
        ));
    }
    if scenario.id.trim().is_empty() || scenario.fixture.trim().is_empty() {
        return Err("scenario id and fixture must not be empty".to_string());
    }
    if !scenario.approved {
        return Err(format!(
            "scenario '{}' is not approved (`approved: false`); human approval is required before execution",
            scenario.id
        ));
    }
    if scenario.steps.is_empty() || scenario.steps.len() > MAX_SCENARIO_STEPS {
        return Err(format!(
            "scenario steps count {} must be within 1..={MAX_SCENARIO_STEPS}",
            scenario.steps.len()
        ));
    }
    if !(500..=180_000).contains(&scenario.deadline_ms) {
        return Err("scenario deadline_ms must be between 500 and 180000".to_string());
    }

    let mut ids = std::collections::HashSet::new();
    for step in &scenario.steps {
        if step.id.trim().is_empty() {
            return Err("scenario step id must not be empty".to_string());
        }
        if !ids.insert(step.id.as_str()) {
            return Err(format!("duplicate scenario step id '{}'", step.id));
        }
    }
    Ok(())
}

/// Built-in reviewed S4a login + customer-search regression scenario (Section 14.3).
pub fn builtin_login_search_scenario(broken_mode: Option<&str>) -> ScenarioDefinition {
    ScenarioDefinition {
        schema_version: SCENARIO_SCHEMA_VERSION,
        id: "WEB-FORM-001".to_string(),
        version: 1,
        fixture: "qa-forge-web-fixture".to_string(),
        approved: true,
        deadline_ms: 45_000,
        steps: vec![
            ScenarioStep {
                id: "s1_reset".to_string(),
                required: true,
                timeout_ms: Some(3_000),
                op: ScenarioOp::Reset {
                    broken_mode: broken_mode.map(str::to_string),
                },
            },
            ScenarioStep {
                id: "s2_attach".to_string(),
                required: true,
                timeout_ms: Some(12_000),
                op: ScenarioOp::Attach,
            },
            ScenarioStep {
                id: "s3_fill_username".to_string(),
                required: true,
                timeout_ms: Some(5_000),
                op: ScenarioOp::Fill {
                    locator: FindQuery::TestId {
                        test_id: "username".to_string(),
                    },
                    input: InputSource::Literal("fixture-user".to_string()),
                },
            },
            ScenarioStep {
                id: "s4_fill_secret".to_string(),
                required: true,
                timeout_ms: Some(5_000),
                op: ScenarioOp::Fill {
                    locator: FindQuery::TestId {
                        test_id: "synthetic-secret".to_string(),
                    },
                    input: InputSource::SecretRef("fixture.password".to_string()),
                },
            },
            ScenarioStep {
                id: "s5_select_dept".to_string(),
                required: true,
                timeout_ms: Some(5_000),
                op: ScenarioOp::Select {
                    locator: FindQuery::TestId {
                        test_id: "department-select".to_string(),
                    },
                    option_value: "qa".to_string(),
                },
            },
            ScenarioStep {
                id: "s6_check_remember".to_string(),
                required: true,
                timeout_ms: Some(5_000),
                op: ScenarioOp::SetChecked {
                    locator: FindQuery::TestId {
                        test_id: "remember-me".to_string(),
                    },
                    checked: true,
                },
            },
            ScenarioStep {
                id: "s7_click_sign_in".to_string(),
                required: true,
                timeout_ms: Some(5_000),
                op: ScenarioOp::Click {
                    locator: FindQuery::TestId {
                        test_id: "sign-in".to_string(),
                    },
                },
            },
            ScenarioStep {
                id: "s8_wait_dashboard".to_string(),
                required: true,
                timeout_ms: Some(6_000),
                op: ScenarioOp::Wait {
                    predicate: WaitPredicate::Visible {
                        locator: FindQuery::TestId {
                            test_id: "dashboard-page".to_string(),
                        },
                    },
                },
            },
            ScenarioStep {
                id: "s9_assert_oracle_identity".to_string(),
                required: true,
                timeout_ms: Some(3_000),
                op: ScenarioOp::Assert {
                    assertion: AssertionSpec::FixtureIdentity {
                        expected_user: Some("fixture-user".to_string()),
                        expected_authenticated: true,
                    },
                },
            },
            ScenarioStep {
                id: "s10_type_search_query".to_string(),
                required: true,
                timeout_ms: Some(5_000),
                op: ScenarioOp::Type {
                    locator: FindQuery::TestId {
                        test_id: "search-input".to_string(),
                    },
                    input: InputSource::Literal("Alpha".to_string()),
                },
            },
            ScenarioStep {
                id: "s11_press_enter_search".to_string(),
                required: true,
                timeout_ms: Some(5_000),
                op: ScenarioOp::PressKey {
                    locator: Some(FindQuery::TestId {
                        test_id: "search-input".to_string(),
                    }),
                    key: AllowedKey::Enter,
                },
            },
            ScenarioStep {
                id: "s12_wait_customer_row".to_string(),
                required: true,
                timeout_ms: Some(5_000),
                op: ScenarioOp::Wait {
                    predicate: WaitPredicate::Visible {
                        locator: FindQuery::TestId {
                            test_id: "customer-alpha-row".to_string(),
                        },
                    },
                },
            },
            ScenarioStep {
                id: "s13_assert_keydowns_fired".to_string(),
                required: true,
                timeout_ms: Some(3_000),
                op: ScenarioOp::Assert {
                    assertion: AssertionSpec::AccessibleNameContains {
                        locator: FindQuery::TestId {
                            test_id: "keydown-count".to_string(),
                        },
                        expected_substring: "Keydowns: 6".to_string(),
                    },
                },
            },
            ScenarioStep {
                id: "s14_close".to_string(),
                required: true,
                timeout_ms: Some(5_000),
                op: ScenarioOp::Close,
            },
        ],
    }
}

/// Executes an approved `ScenarioDefinition` deterministically against the approved fixture (`http://127.0.0.1:4173/`)
/// with zero AI calls and guaranteed owned-browser cleanup.
pub fn execute_approved_scenario(
    scenario: &ScenarioDefinition,
    secrets: &SecretStore,
) -> Result<ScenarioRunReport, String> {
    execute_scenario_for_url(scenario, runtime::APPROVED_URL, secrets)
}

pub fn execute_scenario_for_url(
    scenario: &ScenarioDefinition,
    target_url: &str,
    secrets: &SecretStore,
) -> Result<ScenarioRunReport, String> {
    execute_scenario_for_url_with_progress(scenario, target_url, secrets, |_| (), None)
}

pub fn execute_approved_scenario_with_progress(
    scenario: &ScenarioDefinition,
    secrets: &SecretStore,
    progress: impl FnMut(&StepExecutionRecord),
) -> Result<ScenarioRunReport, String> {
    execute_scenario_for_url_with_progress(scenario, runtime::APPROVED_URL, secrets, progress, None)
}

pub(crate) fn execute_cancellable_fixture(
    scenario: &ScenarioDefinition,
    secrets: &SecretStore,
    progress: &crate::run_progress::RunProgress,
) -> Result<ScenarioRunReport, String> {
    execute_scenario_for_url_with_progress(
        scenario,
        runtime::APPROVED_URL,
        secrets,
        |_| (),
        Some(progress),
    )
}

fn execute_scenario_for_url_with_progress(
    scenario: &ScenarioDefinition,
    target_url: &str,
    secrets: &SecretStore,
    mut progress: impl FnMut(&StepExecutionRecord),
    stop: Option<&crate::run_progress::RunProgress>,
) -> Result<ScenarioRunReport, String> {
    validate_scenario(scenario)?;
    let port = validate_loopback_root_url(target_url)?;

    let run_start = Instant::now();
    let run_deadline = run_start + Duration::from_millis(scenario.deadline_ms);
    let run_id = next_browser_run_id();
    let data_root = resolve_browser_data_root()?;
    fs::create_dir_all(&data_root)
        .map_err(|err| format!("failed creating browser data root: {err}"))?;
    let profile_dir = data_root.join(&run_id);

    let mut browser: Option<OwnedBrowser> = None;
    let mut cleanup_confirmed = true;
    let mut profile_removed = true;
    let mut debug_port_closed = true;
    let mut snapshots_by_step: std::collections::HashMap<
        String,
        crate::browser::dom::DomInventory,
    > = std::collections::HashMap::new();
    let mut step_records: Vec<StepExecutionRecord> = Vec::with_capacity(scenario.steps.len());
    let mut aborted = false;

    for step in &scenario.steps {
        if aborted
            || stop.is_some_and(|request| request.check().is_err())
            || Instant::now() >= run_deadline
        {
            let record = StepExecutionRecord {
                step_id: step.id.clone(),
                required: step.required,
                status: OutcomeStatus::NotRun,
                elapsed_ms: 0,
                observation_revision: browser.as_ref().map(OwnedBrowser::observation_revision),
                detail: Some("skipped after earlier failure or scenario deadline".to_string()),
                artifacts: Vec::new(),
            };
            progress(&record);
            step_records.push(record);
            continue;
        }

        let step_start = Instant::now();
        let rem_scenario = run_deadline.saturating_duration_since(step_start);
        let step_budget = Duration::from_millis(step.timeout_ms.unwrap_or(DEFAULT_STEP_TIMEOUT_MS))
            .min(rem_scenario);

        let record = execute_single_step(
            step,
            target_url,
            port,
            &run_id,
            &profile_dir,
            step_budget,
            secrets,
            &mut browser,
            &mut snapshots_by_step,
            &mut cleanup_confirmed,
            &mut profile_removed,
            &mut debug_port_closed,
        );

        let should_stop = step.required && !matches!(record.status, OutcomeStatus::Passed);
        progress(&record);
        step_records.push(record);
        if should_stop {
            aborted = true;
        }
    }

    // Always close and reap owned browser in finally path.
    if let Some(b) = browser.take() {
        let rep = b.close();
        cleanup_confirmed = rep.is_complete();
        profile_removed = rep.profile_removed;
        debug_port_closed = rep.debug_port_closed;
    } else if profile_dir.exists() {
        profile_removed = remove_profile_dir_with_retry(&profile_dir);
        cleanup_confirmed = cleanup_confirmed && profile_removed;
    }

    let outcome_items: Vec<TestOutcome> = step_records
        .iter()
        .map(|r| TestOutcome {
            name: r.step_id.clone(),
            required: r.required,
            status: r.status,
        })
        .collect();
    let mut aggregate_status = policy::evaluate_aggregate_status(&outcome_items);
    if !cleanup_confirmed && aggregate_status == AggregateStatus::Passed {
        aggregate_status = AggregateStatus::Incomplete;
    }

    Ok(ScenarioRunReport {
        schema_version: SCENARIO_SCHEMA_VERSION,
        scenario_id: scenario.id.clone(),
        scenario_version: scenario.version,
        run_id,
        target_url: target_url.to_string(),
        aggregate_status,
        zero_ai_calls: true,
        cleanup_confirmed,
        profile_removed,
        debug_port_closed,
        duration_ms: run_start.elapsed().as_millis() as u64,
        steps: step_records,
    })
}

#[allow(clippy::too_many_arguments)]
fn execute_single_step(
    step: &ScenarioStep,
    target_url: &str,
    port: u16,
    run_id: &str,
    profile_dir: &Path,
    budget: Duration,
    secrets: &SecretStore,
    browser: &mut Option<OwnedBrowser>,
    snapshots: &mut std::collections::HashMap<String, crate::browser::dom::DomInventory>,
    cleanup_confirmed: &mut bool,
    profile_removed: &mut bool,
    debug_port_closed: &mut bool,
) -> StepExecutionRecord {
    let start = Instant::now();

    match &step.op {
        ScenarioOp::Reset { broken_mode } => {
            match reset_fixture_http(port, broken_mode.as_deref(), budget) {
                Ok(()) => StepExecutionRecord {
                    step_id: step.id.clone(),
                    required: step.required,
                    status: OutcomeStatus::Passed,
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    observation_revision: browser.as_ref().map(OwnedBrowser::observation_revision),
                    detail: Some("fixture reset confirmed".to_string()),
                    artifacts: Vec::new(),
                },
                Err(msg) => StepExecutionRecord {
                    step_id: step.id.clone(),
                    required: step.required,
                    status: OutcomeStatus::Blocked,
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    observation_revision: None,
                    detail: Some(msg),
                    artifacts: Vec::new(),
                },
            }
        }
        ScenarioOp::Attach => {
            if browser.is_some() {
                return StepExecutionRecord {
                    step_id: step.id.clone(),
                    required: step.required,
                    status: OutcomeStatus::Error,
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    observation_revision: None,
                    detail: Some("browser session already attached".to_string()),
                    artifacts: Vec::new(),
                };
            }
            let mut b = match OwnedBrowser::launch(profile_dir, budget) {
                Ok(b) => b,
                Err(err) => {
                    *profile_removed = remove_profile_dir_with_retry(profile_dir);
                    *cleanup_confirmed = *profile_removed;
                    return StepExecutionRecord {
                        step_id: step.id.clone(),
                        required: step.required,
                        status: OutcomeStatus::Error,
                        elapsed_ms: start.elapsed().as_millis() as u64,
                        observation_revision: None,
                        detail: Some(err),
                        artifacts: Vec::new(),
                    };
                }
            };
            let rem = budget.saturating_sub(start.elapsed());
            match b.attach_and_verify_fixture(target_url, rem) {
                Ok(()) => {
                    let rev = b.observation_revision();
                    if let Ok(inv) = b.inspect_dom_inventory(budget.saturating_sub(start.elapsed()))
                    {
                        snapshots.insert(step.id.clone(), inv);
                    }
                    *browser = Some(b);
                    StepExecutionRecord {
                        step_id: step.id.clone(),
                        required: step.required,
                        status: OutcomeStatus::Passed,
                        elapsed_ms: start.elapsed().as_millis() as u64,
                        observation_revision: Some(rev),
                        detail: Some("attached to verified fixture".to_string()),
                        artifacts: Vec::new(),
                    }
                }
                Err(err) => {
                    let rep = b.close();
                    *cleanup_confirmed = rep.is_complete();
                    *profile_removed = rep.profile_removed;
                    *debug_port_closed = rep.debug_port_closed;
                    StepExecutionRecord {
                        step_id: step.id.clone(),
                        required: step.required,
                        status: OutcomeStatus::Error,
                        elapsed_ms: start.elapsed().as_millis() as u64,
                        observation_revision: None,
                        detail: Some(format!("{err:?}")),
                        artifacts: Vec::new(),
                    }
                }
            }
        }
        ScenarioOp::Close => {
            if let Some(b) = browser.take() {
                let rep = b.close();
                *cleanup_confirmed = rep.is_complete();
                *profile_removed = rep.profile_removed;
                *debug_port_closed = rep.debug_port_closed;
                StepExecutionRecord {
                    step_id: step.id.clone(),
                    required: step.required,
                    status: if rep.is_complete() {
                        OutcomeStatus::Passed
                    } else {
                        OutcomeStatus::Error
                    },
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    observation_revision: None,
                    detail: Some(format!("cleanup_confirmed={}", rep.is_complete())),
                    artifacts: Vec::new(),
                }
            } else {
                StepExecutionRecord {
                    step_id: step.id.clone(),
                    required: step.required,
                    status: OutcomeStatus::Passed,
                    elapsed_ms: 0,
                    observation_revision: None,
                    detail: Some("already closed".to_string()),
                    artifacts: Vec::new(),
                }
            }
        }
        ScenarioOp::Click { locator } => run_web_action_step(
            step,
            WebAction::Click {
                locator: locator.clone(),
            },
            budget,
            secrets,
            browser,
            snapshots,
        ),
        ScenarioOp::Fill { locator, input } => run_web_action_step(
            step,
            WebAction::Fill {
                locator: locator.clone(),
                input: input.clone(),
            },
            budget,
            secrets,
            browser,
            snapshots,
        ),
        ScenarioOp::Type { locator, input } => run_web_action_step(
            step,
            WebAction::TypeText {
                locator: locator.clone(),
                input: input.clone(),
            },
            budget,
            secrets,
            browser,
            snapshots,
        ),
        ScenarioOp::PressKey { locator, key } => run_web_action_step(
            step,
            WebAction::PressKey {
                locator: locator.clone(),
                key: *key,
            },
            budget,
            secrets,
            browser,
            snapshots,
        ),
        ScenarioOp::Select {
            locator,
            option_value,
        } => run_web_action_step(
            step,
            WebAction::Select {
                locator: locator.clone(),
                option_value: option_value.clone(),
            },
            budget,
            secrets,
            browser,
            snapshots,
        ),
        ScenarioOp::SetChecked { locator, checked } => run_web_action_step(
            step,
            WebAction::SetChecked {
                locator: locator.clone(),
                checked: *checked,
            },
            budget,
            secrets,
            browser,
            snapshots,
        ),
        ScenarioOp::Scroll { delta_x, delta_y } => run_web_action_step(
            step,
            WebAction::Scroll {
                delta_x: *delta_x,
                delta_y: *delta_y,
            },
            budget,
            secrets,
            browser,
            snapshots,
        ),
        ScenarioOp::Wait { predicate } => {
            let Some(b) = browser.as_mut() else {
                return missing_session_record(step, start);
            };
            let out = b.wait_for_predicate(predicate, budget);
            if out.matched
                && let Ok(inv) = b.inspect_dom_inventory(Duration::from_secs(2))
            {
                snapshots.insert(step.id.clone(), inv);
            }
            StepExecutionRecord {
                step_id: step.id.clone(),
                required: step.required,
                status: if out.matched {
                    OutcomeStatus::Passed
                } else {
                    OutcomeStatus::Failed
                },
                elapsed_ms: out.elapsed_ms,
                observation_revision: Some(out.observation_revision),
                detail: out.error,
                artifacts: Vec::new(),
            }
        }
        ScenarioOp::Assert { assertion } => {
            evaluate_assertion_step(step, assertion, port, budget, browser, start)
        }
        ScenarioOp::TrackSince { from_step_id } => {
            let Some(b) = browser.as_mut() else {
                return missing_session_record(step, start);
            };
            let Some(before) = snapshots.get(from_step_id) else {
                return StepExecutionRecord {
                    step_id: step.id.clone(),
                    required: step.required,
                    status: OutcomeStatus::Blocked,
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    observation_revision: Some(b.observation_revision()),
                    detail: Some(format!("no stored snapshot for step '{from_step_id}'")),
                    artifacts: Vec::new(),
                };
            };
            match b.inspect_dom_inventory(budget) {
                Ok(after) => {
                    let diff = diff_dom_inventories(before, &after);
                    let detail = format!(
                        "added={}, removed={}, changed={}",
                        diff.added_refs.len(),
                        diff.removed_refs.len(),
                        diff.changed_refs.len()
                    );
                    snapshots.insert(step.id.clone(), after);
                    StepExecutionRecord {
                        step_id: step.id.clone(),
                        required: step.required,
                        status: OutcomeStatus::Passed,
                        elapsed_ms: start.elapsed().as_millis() as u64,
                        observation_revision: Some(b.observation_revision()),
                        detail: Some(detail),
                        artifacts: Vec::new(),
                    }
                }
                Err(e) => StepExecutionRecord {
                    step_id: step.id.clone(),
                    required: step.required,
                    status: OutcomeStatus::Error,
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    observation_revision: Some(b.observation_revision()),
                    detail: Some(format!("{e:?}")),
                    artifacts: Vec::new(),
                },
            }
        }
        ScenarioOp::Capture => {
            let Some(b) = browser.as_mut() else {
                return missing_session_record(step, start);
            };
            let inv = match b.inspect_dom_inventory(budget) {
                Ok(i) => i,
                Err(e) => {
                    return StepExecutionRecord {
                        step_id: step.id.clone(),
                        required: step.required,
                        status: OutcomeStatus::Error,
                        elapsed_ms: start.elapsed().as_millis() as u64,
                        observation_revision: Some(b.observation_revision()),
                        detail: Some(format!("{e:?}")),
                        artifacts: Vec::new(),
                    };
                }
            };
            let rem = budget.saturating_sub(start.elapsed());
            let style = match b.inspect_style_evidence(
                &inv,
                &inv.frame_id,
                inv.observation_revision,
                rem,
            ) {
                Ok(s) => s,
                Err(e) => {
                    return StepExecutionRecord {
                        step_id: step.id.clone(),
                        required: step.required,
                        status: OutcomeStatus::Error,
                        elapsed_ms: start.elapsed().as_millis() as u64,
                        observation_revision: Some(b.observation_revision()),
                        detail: Some(format!("{e:?}")),
                        artifacts: Vec::new(),
                    };
                }
            };
            let cap_id = format!("{run_id}-{}", step.id);
            let rem2 = budget.saturating_sub(start.elapsed());
            match b.capture_visual_evidence(
                &cap_id,
                &inv,
                &style,
                &inv.frame_id,
                inv.observation_revision,
                rem2,
            ) {
                Ok(vis) => StepExecutionRecord {
                    step_id: step.id.clone(),
                    required: step.required,
                    status: OutcomeStatus::Passed,
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    observation_revision: Some(vis.observation_revision),
                    detail: Some("captured masked screenshot and overlay".to_string()),
                    artifacts: vec![vis.screenshot_path, vis.overlay_path],
                },
                Err(e) => StepExecutionRecord {
                    step_id: step.id.clone(),
                    required: step.required,
                    status: OutcomeStatus::Blocked,
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    observation_revision: Some(b.observation_revision()),
                    detail: Some(format!("{e:?}")),
                    artifacts: Vec::new(),
                },
            }
        }
    }
}

fn missing_session_record(step: &ScenarioStep, start: Instant) -> StepExecutionRecord {
    StepExecutionRecord {
        step_id: step.id.clone(),
        required: step.required,
        status: OutcomeStatus::Error,
        elapsed_ms: start.elapsed().as_millis() as u64,
        observation_revision: None,
        detail: Some("step requires an attached browser session".to_string()),
        artifacts: Vec::new(),
    }
}

fn run_web_action_step(
    step: &ScenarioStep,
    action: WebAction,
    budget: Duration,
    secrets: &SecretStore,
    browser: &mut Option<OwnedBrowser>,
    snapshots: &mut std::collections::HashMap<String, crate::browser::dom::DomInventory>,
) -> StepExecutionRecord {
    let start = Instant::now();
    let Some(b) = browser.as_mut() else {
        return missing_session_record(step, start);
    };
    let out = b.perform_action(&action, None, secrets, budget);
    let mapped_status = match out.status {
        ActionStatus::Performed => {
            if let Ok(inv) = b.inspect_dom_inventory(Duration::from_secs(2)) {
                snapshots.insert(step.id.clone(), inv);
            }
            OutcomeStatus::Passed
        }
        ActionStatus::NotFound | ActionStatus::InvalidOption => OutcomeStatus::Failed,
        ActionStatus::Ambiguous
        | ActionStatus::Disabled
        | ActionStatus::Obscured
        | ActionStatus::SecretPolicyViolation
        | ActionStatus::StaleRevision => OutcomeStatus::Blocked,
        ActionStatus::Unsupported => OutcomeStatus::Unsupported,
        ActionStatus::Timeout | ActionStatus::ProtocolError => OutcomeStatus::Error,
    };

    StepExecutionRecord {
        step_id: step.id.clone(),
        required: step.required,
        status: mapped_status,
        elapsed_ms: out.elapsed_ms,
        observation_revision: Some(out.observation_revision),
        detail: out.detail.or(Some(out.method)),
        artifacts: Vec::new(),
    }
}

fn evaluate_assertion_step(
    step: &ScenarioStep,
    assertion: &AssertionSpec,
    port: u16,
    budget: Duration,
    browser: &mut Option<OwnedBrowser>,
    start: Instant,
) -> StepExecutionRecord {
    match assertion {
        AssertionSpec::FixtureIdentity {
            expected_user,
            expected_authenticated,
        } => match read_fixture_identity_oracle(port, budget) {
            Ok((auth, actual_user)) => {
                let matches = auth == *expected_authenticated
                    && actual_user.as_deref() == expected_user.as_deref();
                StepExecutionRecord {
                    step_id: step.id.clone(),
                    required: step.required,
                    status: if matches {
                        OutcomeStatus::Passed
                    } else {
                        OutcomeStatus::Failed
                    },
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    observation_revision: browser.as_ref().map(OwnedBrowser::observation_revision),
                    detail: Some(format!(
                        "identity oracle authenticated={auth} user={actual_user:?} (expected authenticated={expected_authenticated} user={expected_user:?})"
                    )),
                    artifacts: Vec::new(),
                }
            }
            Err(msg) => StepExecutionRecord {
                step_id: step.id.clone(),
                required: step.required,
                status: OutcomeStatus::Blocked,
                elapsed_ms: start.elapsed().as_millis() as u64,
                observation_revision: browser.as_ref().map(OwnedBrowser::observation_revision),
                detail: Some(format!(
                    "trusted identity oracle unavailable (blocking full login claim): {msg}"
                )),
                artifacts: Vec::new(),
            },
        },
        other => {
            let Some(b) = browser.as_mut() else {
                return missing_session_record(step, start);
            };
            match other {
                AssertionSpec::Checked { locator, expected } => {
                    match b.read_checked_state(locator, budget) {
                        Ok(actual) => StepExecutionRecord {
                            step_id: step.id.clone(),
                            required: step.required,
                            status: if actual == *expected {
                                OutcomeStatus::Passed
                            } else {
                                OutcomeStatus::Failed
                            },
                            elapsed_ms: start.elapsed().as_millis() as u64,
                            observation_revision: Some(b.observation_revision()),
                            detail: Some(format!("checked={actual} (expected {expected})")),
                            artifacts: Vec::new(),
                        },
                        Err(msg) => StepExecutionRecord {
                            step_id: step.id.clone(),
                            required: step.required,
                            status: OutcomeStatus::Failed,
                            elapsed_ms: start.elapsed().as_millis() as u64,
                            observation_revision: Some(b.observation_revision()),
                            detail: Some(msg),
                            artifacts: Vec::new(),
                        },
                    }
                }
                AssertionSpec::Visible { locator, expected } => {
                    let Ok(inv) = b.inspect_dom_inventory(budget) else {
                        return StepExecutionRecord {
                            step_id: step.id.clone(),
                            required: step.required,
                            status: OutcomeStatus::Error,
                            elapsed_ms: start.elapsed().as_millis() as u64,
                            observation_revision: Some(b.observation_revision()),
                            detail: Some("failed reading DOM inventory for assertion".to_string()),
                            artifacts: Vec::new(),
                        };
                    };
                    let res = inv.find(locator, &inv.frame_id, inv.observation_revision);
                    let status = match (res, *expected) {
                        (FindResult::Found { .. }, true) | (FindResult::Zero, false) => {
                            OutcomeStatus::Passed
                        }
                        (FindResult::Found { .. }, false) | (FindResult::Zero, true) => {
                            OutcomeStatus::Failed
                        }
                        _ => OutcomeStatus::Blocked,
                    };
                    StepExecutionRecord {
                        step_id: step.id.clone(),
                        required: step.required,
                        status,
                        elapsed_ms: start.elapsed().as_millis() as u64,
                        observation_revision: Some(inv.observation_revision),
                        detail: Some(format!("expected visible={expected}")),
                        artifacts: Vec::new(),
                    }
                }
                AssertionSpec::Disabled { locator, expected } => {
                    let Ok(inv) = b.inspect_dom_inventory(budget) else {
                        return StepExecutionRecord {
                            step_id: step.id.clone(),
                            required: step.required,
                            status: OutcomeStatus::Error,
                            elapsed_ms: start.elapsed().as_millis() as u64,
                            observation_revision: Some(b.observation_revision()),
                            detail: Some("failed reading DOM inventory for assertion".to_string()),
                            artifacts: Vec::new(),
                        };
                    };
                    let status = match inv.find(locator, &inv.frame_id, inv.observation_revision) {
                        FindResult::Found { target } if target.disabled == *expected => {
                            OutcomeStatus::Passed
                        }
                        FindResult::Found { .. } | FindResult::Zero => OutcomeStatus::Failed,
                        _ => OutcomeStatus::Blocked,
                    };
                    StepExecutionRecord {
                        step_id: step.id.clone(),
                        required: step.required,
                        status,
                        elapsed_ms: start.elapsed().as_millis() as u64,
                        observation_revision: Some(inv.observation_revision),
                        detail: Some(format!("expected disabled={expected}")),
                        artifacts: Vec::new(),
                    }
                }
                AssertionSpec::AccessibleNameContains {
                    locator,
                    expected_substring,
                } => {
                    let Ok(inv) = b.inspect_dom_inventory(budget) else {
                        return StepExecutionRecord {
                            step_id: step.id.clone(),
                            required: step.required,
                            status: OutcomeStatus::Error,
                            elapsed_ms: start.elapsed().as_millis() as u64,
                            observation_revision: Some(b.observation_revision()),
                            detail: Some("failed reading DOM inventory for assertion".to_string()),
                            artifacts: Vec::new(),
                        };
                    };
                    let status = match inv.find(locator, &inv.frame_id, inv.observation_revision) {
                        FindResult::Found { target }
                            if !target.redacted
                                && target
                                    .accessible_name
                                    .as_deref()
                                    .is_some_and(|n| n.contains(expected_substring.as_str())) =>
                        {
                            OutcomeStatus::Passed
                        }
                        FindResult::Found { .. } | FindResult::Zero => OutcomeStatus::Failed,
                        _ => OutcomeStatus::Blocked,
                    };
                    StepExecutionRecord {
                        step_id: step.id.clone(),
                        required: step.required,
                        status,
                        elapsed_ms: start.elapsed().as_millis() as u64,
                        observation_revision: Some(inv.observation_revision),
                        detail: Some(format!(
                            "expected accessible_name containing '{expected_substring}'"
                        )),
                        artifacts: Vec::new(),
                    }
                }
                AssertionSpec::FixtureIdentity { .. } => unreachable!(),
            }
        }
    }
}

/// Calls the narrow trusted fixture reset endpoint (`POST http://127.0.0.1:<port>/__qa/reset`).
pub fn reset_fixture_http(
    port: u16,
    broken_mode: Option<&str>,
    timeout: Duration,
) -> Result<(), String> {
    let body = json!({ "broken_mode": broken_mode }).to_string();
    let (status, resp) = loopback_oracle_request(
        port,
        "POST",
        "/__qa/reset",
        Some(&body),
        timeout.min(Duration::from_millis(ORACLE_HTTP_TIMEOUT_MS)),
    )?;
    if status != 200 {
        return Err(format!("fixture reset returned HTTP {status}"));
    }
    let parsed: Value =
        serde_json::from_str(&resp).map_err(|e| format!("invalid reset JSON: {e}"))?;
    if parsed.get("reset").and_then(|v| v.as_bool()) != Some(true) {
        return Err("fixture reset endpoint did not confirm reset=true".to_string());
    }
    Ok(())
}

/// Calls the narrow read-only identity oracle (`GET http://127.0.0.1:<port>/__qa/identity`).
pub fn read_fixture_identity_oracle(
    port: u16,
    timeout: Duration,
) -> Result<(bool, Option<String>), String> {
    let (status, resp) = loopback_oracle_request(
        port,
        "GET",
        "/__qa/identity",
        None,
        timeout.min(Duration::from_millis(ORACLE_HTTP_TIMEOUT_MS)),
    )?;
    if status != 200 {
        return Err(format!("identity oracle returned HTTP {status}"));
    }
    let parsed: Value =
        serde_json::from_str(&resp).map_err(|e| format!("invalid identity oracle JSON: {e}"))?;
    let auth = parsed
        .get("authenticated")
        .and_then(|v| v.as_bool())
        .ok_or_else(|| "identity oracle missing boolean 'authenticated'".to_string())?;
    let user = parsed
        .get("authenticated_user")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    Ok((auth, user))
}

pub(crate) fn loopback_oracle_request(
    port: u16,
    method: &str,
    path: &str,
    json_body: Option<&str>,
    timeout: Duration,
) -> Result<(u16, String), String> {
    if timeout.is_zero() {
        return Err("oracle timeout exhausted".to_string());
    }
    let addr: SocketAddr = format!("127.0.0.1:{port}")
        .parse()
        .map_err(|e| format!("invalid loopback address: {e}"))?;
    let mut stream = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|e| format!("failed connecting to loopback oracle {addr}: {e}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let req = match json_body {
        Some(b) => format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
            b.len()
        ),
        None => format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ),
    };
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("failed writing oracle request: {e}"))?;
    let _ = stream.flush();

    let mut raw = Vec::new();
    let mut chunk = [0u8; 2048];
    let mut expected_total: Option<usize> = None;
    loop {
        if raw.len() > MAX_ORACLE_RESP_BYTES {
            return Err("oracle HTTP response exceeded limit".to_string());
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&chunk[..n]);
                if expected_total.is_none()
                    && let Some(sep) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let head = String::from_utf8_lossy(&raw[..sep]);
                    if let Some(cl) = head.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            v.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    }) {
                        expected_total = Some(sep + 4 + cl);
                    }
                }
                if let Some(t) = expected_total
                    && raw.len() >= t
                {
                    raw.truncate(t);
                    break;
                }
            }
            Err(e) => return Err(format!("failed reading oracle response: {e}")),
        }
    }

    let Some(sep) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Err("malformed HTTP response from oracle".to_string());
    };
    let head = String::from_utf8_lossy(&raw[..sep]);
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| "invalid HTTP status from oracle".to_string())?;
    let body = String::from_utf8_lossy(&raw[(sep + 4)..]).into_owned();
    Ok((status, body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn scenario_validator_rejects_unapproved_and_duplicate_step_ids() {
        let mut sc = builtin_login_search_scenario(None);
        sc.approved = false;
        let err = validate_scenario(&sc).expect_err("unapproved must fail");
        assert!(err.contains("approved: false"));

        let mut sc2 = builtin_login_search_scenario(None);
        sc2.steps[1].id = sc2.steps[0].id.clone();
        let err2 = validate_scenario(&sc2).expect_err("duplicate step id must fail");
        assert!(err2.contains("duplicate scenario step id"));
    }

    #[test]
    fn real_chrome_blocks_obscured_pointer_stale_revision_and_missing_identity_oracle() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind synthetic server");
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for _ in 0..8 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let mut req = [0u8; 4096];
                let n = stream.read(&mut req).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let req_str = String::from_utf8_lossy(&req[..n]);
                if req_str.contains("GET /__qa/identity") {
                    let body = r#"{"error":"oracle not implemented"}"#;
                    let resp = format!(
                        "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                } else {
                    let html = concat!(
                        "<!doctype html><html><body style='margin:0'>",
                        "<main data-testid='app-ready'>",
                        "<section data-testid='login-page'>",
                        "<button data-testid='covered-btn' style='margin:40px;padding:12px 24px'>Covered</button>",
                        "<div id='blocker' style='position:fixed;inset:0;z-index:9999;background:rgba(0,0,0,0.4)'>Overlay</div>",
                        "</section>",
                        "</main></body></html>"
                    );
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                        html.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
                let _ = stream.flush();
            }
        });

        let url = format!("http://127.0.0.1:{port}/");
        let run_id = next_browser_run_id();
        let data_root = resolve_browser_data_root().expect("browser data root");
        fs::create_dir_all(&data_root).unwrap();
        let profile_dir = data_root.join(&run_id);

        let mut browser =
            OwnedBrowser::launch(&profile_dir, Duration::from_secs(12)).expect("launch chrome");
        browser
            .attach_and_verify_fixture(&url, Duration::from_secs(10))
            .expect("attach synthetic page");

        let secrets = SecretStore::with_synthetic_defaults();
        let stale_rev = browser.observation_revision().saturating_add(99);
        let stale_out = browser.perform_action(
            &WebAction::Click {
                locator: FindQuery::TestId {
                    test_id: "covered-btn".to_string(),
                },
            },
            Some(stale_rev),
            &secrets,
            Duration::from_secs(5),
        );
        assert_eq!(stale_out.status, ActionStatus::StaleRevision);

        let obscured_out = browser.perform_action(
            &WebAction::Click {
                locator: FindQuery::TestId {
                    test_id: "covered-btn".to_string(),
                },
            },
            None,
            &secrets,
            Duration::from_secs(5),
        );
        assert_eq!(
            obscured_out.status,
            ActionStatus::Obscured,
            "expected Obscured when fixed overlay covers button, got: {obscured_out:?}"
        );

        let cleanup = browser.close();
        assert!(cleanup.is_complete());

        // Missing identity oracle must yield OutcomeStatus::Blocked -> AggregateStatus::Incomplete (never Passed).
        let missing_oracle_scenario = ScenarioDefinition {
            schema_version: SCENARIO_SCHEMA_VERSION,
            id: "MISSING-ORACLE-001".to_string(),
            version: 1,
            fixture: "synthetic-loopback".to_string(),
            approved: true,
            deadline_ms: 20_000,
            steps: vec![
                ScenarioStep {
                    id: "s1_attach".to_string(),
                    required: true,
                    timeout_ms: Some(10_000),
                    op: ScenarioOp::Attach,
                },
                ScenarioStep {
                    id: "s2_identity".to_string(),
                    required: true,
                    timeout_ms: Some(3_000),
                    op: ScenarioOp::Assert {
                        assertion: AssertionSpec::FixtureIdentity {
                            expected_user: Some("fixture-user".to_string()),
                            expected_authenticated: true,
                        },
                    },
                },
            ],
        };
        let rep = execute_scenario_for_url(&missing_oracle_scenario, &url, &secrets)
            .expect("run missing oracle scenario");
        assert_eq!(rep.steps[1].status, OutcomeStatus::Blocked);
        assert_eq!(rep.aggregate_status, AggregateStatus::Incomplete);
        assert!(rep.cleanup_confirmed);

        drop(server);
    }
}
