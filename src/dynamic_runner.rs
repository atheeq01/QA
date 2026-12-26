//! Closed-loop Observe -> Plan -> Act -> Verify scenario runner across UI (CDP) and read-only DB.
use crate::run_progress::RunProgress;
use crate::workspace::profile::validate_readonly_sql;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_PLAN_TURNS: usize = 36;
const MAX_CONSECUTIVE_FAILURES: usize = 6;

pub(crate) fn targeted_control(goal: &str) -> bool {
    let goal = goal
        .trim()
        .trim_end_matches(['.', '?'])
        .to_ascii_lowercase();
    let Some((verb, target)) = goal.split_once(' ') else {
        return false;
    };
    matches!(verb, "check" | "test" | "verify")
        && target.ends_with(" button")
        && !target
            .split_whitespace()
            .any(|word| matches!(word, "and" | "then"))
}

pub(crate) fn matches_target_control(goal: &str, label: &str) -> bool {
    if !targeted_control(goal) {
        return false;
    }
    let mut words = goal
        .split_whitespace()
        .skip(1)
        .map(|word| word.trim_matches(|ch: char| !ch.is_alphanumeric()))
        .filter(|word| {
            !word.is_empty()
                && !word.eq_ignore_ascii_case("the")
                && !word.eq_ignore_ascii_case("button")
        })
        .peekable();
    words.peek().is_some()
        && words.all(|word| {
            label
                .split(|character: char| !character.is_alphanumeric())
                .any(|part| {
                    let word = word.to_ascii_lowercase();
                    let part = part.to_ascii_lowercase();
                    word == part
                        || (["add", "create", "new"].contains(&word.as_str())
                            && ["add", "create", "new"].contains(&part.as_str()))
                        || near_word(&word, &part)
                })
        })
}

/// One edit or adjacent transposition. Short identifiers require an exact match.
pub(crate) fn near_word(left: &str, right: &str) -> bool {
    if !left.is_ascii() || !right.is_ascii() || left.len().min(right.len()) < 4 {
        return false;
    }
    let (short, long) = if left.len() <= right.len() {
        (left.as_bytes(), right.as_bytes())
    } else {
        (right.as_bytes(), left.as_bytes())
    };
    if short.len() == long.len() {
        let mut mismatches = short
            .iter()
            .zip(long)
            .enumerate()
            .filter_map(|(i, (a, b))| (a != b).then_some(i));
        let Some(first) = mismatches.next() else {
            return true;
        };
        return match mismatches.next() {
            None => true,
            Some(second) => {
                second == first + 1
                    && short[first] == long[second]
                    && short[second] == long[first]
                    && mismatches.next().is_none()
            }
        };
    }
    long.len() == short.len() + 1 && {
        let prefix = short.iter().zip(long).take_while(|(a, b)| a == b).count();
        short[prefix..] == long[prefix + 1..]
    }
}

#[derive(Debug)]
pub(crate) struct NavigationExpectation {
    pub(crate) button: String,
    pub(crate) route: String,
    pub(crate) source_path: String,
    pub(crate) source_line: usize,
}

pub(crate) fn runtime_limit() -> Duration {
    let seconds = std::env::var("QA_RUN_TIMEOUT_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(420)
        .clamp(15, 900);
    Duration::from_secs(seconds)
}

pub(crate) fn aggregate_runtime_status(results: &[Value]) -> &'static str {
    for status in ["cancelled", "failed", "error", "blocked", "inconclusive"] {
        if results.iter().any(|case| {
            case["status"] == status && case["kind"] != "supporting" && case["kind"] != "cleanup"
        }) {
            return status;
        }
    }
    if results.iter().any(|case| {
        case["status"] == "incomplete" && case["kind"] != "supporting" && case["kind"] != "cleanup"
    }) || !results.iter().any(|case| {
        case["status"] == "passed" && case["kind"] != "cleanup" && case["kind"] != "supporting"
    }) {
        "inconclusive"
    } else if results
        .iter()
        .any(|case| case["kind"] == "cleanup" && case["status"] != "passed")
    {
        "blocked"
    } else {
        "passed"
    }
}

pub(crate) fn requested_control_outcome(goal: &str) -> Option<(&str, &str)> {
    let goal = goal.trim();
    let lower = goal.to_ascii_lowercase();
    lower.strip_prefix("click ")?;
    let start = "click ".len();
    let (end, at) = [
        " and verify the visible text ",
        " and verify visible text ",
        " and expect visible text ",
    ]
    .into_iter()
    .find_map(|separator| {
        lower[start..]
            .find(separator)
            .map(|offset| (start + offset, start + offset + separator.len()))
    })?;
    let label = &goal[start..end];
    let lower_label = &lower[start..end];
    let start = if lower_label.starts_with("the ") {
        4
    } else {
        0
    };
    let end = if lower_label.ends_with(" button") {
        label.len() - 7
    } else {
        label.len()
    };
    let name = label.get(start..end)?.trim_matches(['\'', '"', ' ']);
    let text = goal[at..].trim_start();
    let quote = text.chars().next()?;
    if !matches!(quote, '\'' | '"') {
        return None;
    }
    let (expected, tail) = text[1..].split_once(quote)?;
    let expected = expected.trim();
    (!name.is_empty()
        && !expected.is_empty()
        && expected.len() <= 200
        && tail.trim().trim_matches(['.', '!', '?']).is_empty())
    .then_some((name, expected))
}

const LABEL_FOR_JS: &str = r#"const labelFor = el => {
    const refs = (el.getAttribute('aria-labelledby') || '').trim().split(/\s+/)
        .filter(Boolean).map(id => document.getElementById(id)?.textContent?.trim()).filter(Boolean);
    const direct = refs.join(' ') || el.getAttribute('aria-label')?.trim()
        || [...(el.labels || [])].map(label => label.innerText.trim()).filter(Boolean).join(' ')
        || el.closest('label')?.innerText.trim() || '';
    if (direct) return direct;
    if (!/^(INPUT|SELECT|TEXTAREA)$/.test(el.tagName)) return '';
    const prev = el.previousElementSibling?.tagName === 'LABEL' ? el.previousElementSibling.innerText.trim() : '';
    if (prev) return prev;
    const parent = el.parentElement;
    if (parent) {
        if (parent.previousElementSibling?.tagName === 'LABEL') {
            const pPrev = parent.previousElementSibling.innerText.trim();
            if (pPrev) return pPrev;
        }
        const ctrlSel = 'input:not([type=hidden]), select, textarea';
        if (parent.querySelectorAll(ctrlSel).length === 1) {
            const pLbl = parent.querySelector('label')?.innerText.trim() || '';
            if (pLbl) return pLbl;
        } else if (parent.parentElement && parent.parentElement.querySelectorAll(ctrlSel).length === 1) {
            const gpLbl = parent.parentElement.querySelector('label')?.innerText.trim() || '';
            if (gpLbl) return gpLbl;
        }
    }
    if (el.tagName === 'SELECT' && el.options?.length > 0) {
        return (el.options[0]?.textContent || '').trim();
    }
    return '';
};"#;

const BUTTONS: &str = "button,[role=button],[role=tab],[role=switch],[role=menuitem],input[type=submit],input[type=button]";
const BUTTON_NAME_JS: &str = r#"const buttonName = el => (labelFor(el) || el.innerText || el.value || el.title || '').trim();"#;

pub(crate) trait ScenarioDriver {
    fn origin(&self) -> &str;
    fn has_sqlite(&self) -> bool {
        false
    }
    fn progress(&self) -> &RunProgress;
    fn eval_raw(&mut self, expr: &str, timeout: Duration) -> Result<Value, String>;
    fn click_point(&mut self, x: f64, y: f64) -> Result<(), String>;
    fn press_enter_key(&mut self) -> Result<(), String>;
    fn capture_png(
        &mut self,
        evidence_dir: &Path,
        name: &str,
        artifacts: &mut Vec<PathBuf>,
    ) -> Result<(), String>;
    fn record_count(&self, _entity: &str, _marker: &str) -> Option<i64> {
        None
    }
    fn managed_session(&self) -> bool {
        false
    }
    fn restore_session(&mut self) -> Result<bool, String> {
        Ok(false)
    }
    fn disposable_database(&self) -> bool {
        false
    }
    fn reopen_list(&mut self) -> Result<(), String> {
        Err("Fresh list navigation unavailable.".into())
    }
    fn query_readonly_sql(&mut self, _query: &str) -> Result<String, String> {
        Err("Read-only database verification is not configured for this runtime.".into())
    }
}

pub(crate) struct ScenarioConfig<'a> {
    pub goal: &'a str,
    pub qa_brief: &'a str,
    pub history_context: &'a str,
    pub db_schema_hint: &'a str,
    pub synthetic_seed_id: &'a str,
    pub admin_username: Option<&'a str>,
    pub admin_password: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TurnPlan {
    #[serde(default)]
    milestone: String,
    #[serde(default)]
    completed_subgoal_ids: Vec<usize>,
    #[serde(default)]
    actions: Vec<PlannedAction>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
struct SubGoal {
    id: usize,
    description: String,
    #[serde(default)]
    done: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlannedAction {
    op: String,
    #[serde(default)]
    target: String,
    #[serde(default)]
    value: String,
    #[serde(default)]
    option: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    absent: bool,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    query: String,
    #[serde(default)]
    expect_non_empty: bool,
    #[serde(default)]
    expect_exact: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    outcome: String,
    #[serde(default)]
    detail: String,
}

enum DispatchState {
    Uncertain,
    Acknowledged,
}

type DispatchLedger = HashMap<(String, String), DispatchState>;

fn dispatch_once<T>(
    ledger: &mut DispatchLedger,
    key: (String, String),
    send: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    match ledger.entry(key) {
        Entry::Occupied(entry) => Err(match entry.get() {
            DispatchState::Uncertain =>
                "Dispatch may have reached the application. Verify the resulting state before trying again.".into(),
            DispatchState::Acknowledged =>
                "The driver acknowledged this action earlier. Verify its outcome before repeating it.".into(),
        }),
        Entry::Vacant(entry) => {
            let state = entry.insert(DispatchState::Uncertain);
            let result = send()?;
            *state = DispatchState::Acknowledged;
            Ok(result)
        }
    }
}

struct VariableLedger {
    managed_session: bool,
    values: HashMap<String, String>,
    secrets: Vec<String>,
    role_hints: Vec<String>,
}

impl VariableLedger {
    fn new(seed_id: &str, admin_user: Option<&str>, admin_pass: Option<&str>) -> Self {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(seed_id, &mut hasher);
        let hash = std::hash::Hasher::finish(&hasher);
        let suffix = format!("{:08x}", (hash & 0xffff_ffff) as u32);
        let mut values = HashMap::new();
        let mut secrets = Vec::new();
        let synth_user = format!("qa_user_{suffix}");
        let synth_pass = format!("QA-Test!{suffix}9");
        values.insert(
            "synthetic_record".into(),
            format!(
                "QA{}",
                seed_id
                    .chars()
                    .filter(char::is_ascii_alphanumeric)
                    .collect::<String>()
            ),
        );
        values.insert("synthetic_user".into(), synth_user);
        values.insert("synthetic_password".into(), synth_pass.clone());
        values.insert("synthetic_customer".into(), "QA Synthetic Customer".into());
        values.insert("synthetic_phone".into(), "2025550199".into());
        values.insert(
            "synthetic_email".into(),
            format!("qa_{suffix}@example.test"),
        );
        secrets.push(synth_pass);
        if let Some(user) = admin_user.filter(|s| !s.trim().is_empty()) {
            values.insert("admin_username".into(), user.trim().to_owned());
        }
        if let Some(pass) = admin_pass.filter(|s| !s.is_empty()) {
            values.insert("admin_password".into(), pass.to_owned());
            secrets.push(pass.to_owned());
        }
        Self {
            values,
            secrets,
            managed_session: false,
            role_hints: Vec::new(),
        }
    }

    fn register_role_accounts(&mut self, accounts: &[crate::run_progress::TestAccount]) {
        for acc in accounts {
            let slug: String = acc
                .role
                .trim()
                .to_ascii_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            let slug = slug.trim_matches('_');
            let slug = if slug.is_empty() { "user" } else { slug };
            let email_key = format!("{slug}_email");
            let user_key = format!("{slug}_username");
            let pass_key = format!("{slug}_password");
            self.values.insert(email_key.clone(), acc.username.clone());
            self.values.insert(user_key, acc.username.clone());
            self.values.insert(pass_key.clone(), acc.password.clone());
            self.secrets.push(acc.password.clone());
            if accounts.len() == 1 {
                self.values
                    .insert("test_email".into(), acc.username.clone());
                self.values
                    .insert("test_username".into(), acc.username.clone());
                self.values
                    .insert("test_password".into(), acc.password.clone());
            }
            self.role_hints.push(format!(
                "{}: {{{{{email_key}}}}} / {{{{{pass_key}}}}}",
                acc.role.trim()
            ));
        }
    }

    fn resolve(&self, raw: &str) -> String {
        let mut out = raw.to_owned();
        for (key, val) in &self.values {
            out = out.replace(&format!("{{{{{key}}}}}"), val);
        }
        out
    }

    fn redact(&self, text: &str) -> String {
        let mut out = crate::ai::scrub_secret(text, None);
        for secret in &self.secrets {
            if !secret.is_empty() {
                out = out.replace(secret, "[REDACTED]");
            }
        }
        out
    }

    fn reserve_login_for_driver(&mut self) {
        self.managed_session = true;
        for key in [
            "synthetic_user",
            "synthetic_password",
            "admin_username",
            "admin_password",
        ] {
            self.values.remove(key);
        }
    }

    fn available_prompt_hint(&self) -> String {
        if self.managed_session {
            return "{{synthetic_record}}, {{synthetic_customer}}, {{synthetic_phone}}, {{synthetic_email}}".into();
        }
        let mut hints = vec![
            format!(
                "{{{{synthetic_user}}}}='{}'",
                self.values
                    .get("synthetic_user")
                    .map(String::as_str)
                    .unwrap_or("")
            ),
            "{{synthetic_password}}=<per-run secret>".into(),
            "{{synthetic_customer}}='QA Synthetic Customer'".into(),
            "{{synthetic_phone}}='2025550199'".into(),
            "{{synthetic_email}}".into(),
        ];
        if let Some(admin) = self.values.get("admin_username") {
            hints.push(format!("{{{{admin_username}}}}='{admin}'"));
        }
        if self.values.contains_key("admin_password") {
            hints.push("{{admin_password}}=<per-run secret>".into());
        }
        for role_hint in &self.role_hints {
            hints.push(role_hint.clone());
        }
        hints.join(", ")
    }
}

#[cfg(test)]
fn fresh_reply(
    driver: &mut dyn ScenarioDriver,
    question: &str,
    answer: &str,
) -> Result<bool, String> {
    let expr = format!(
        r#"(() => {{
        if (!({})) return false;
        const visible=e=>e.getClientRects().length && getComputedStyle(e).visibility==='visible'
          && !e.closest('form,[role=alert],[aria-busy=true],input,textarea,[contenteditable=true]');
        const lines=[...document.querySelectorAll('p,span,div,li,code,pre,[role=article]')].filter(visible);
        const question={},answer={};
        const sent=lines.find(e=>e.innerText.trim()===question);
        return !!sent && lines.some(e=>e.innerText.trim()===answer && !sent.contains(e)
          && !e.closest('[data-role=user],[data-message-author-role=user]')
          && (sent.compareDocumentPosition(e)&Node.DOCUMENT_POSITION_FOLLOWING));
    }})()"#,
        same_loopback_origin_expr(driver.origin()),
        json!(question),
        json!(answer)
    );
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        driver.progress().check()?;
        if driver.eval_raw(&expr, Duration::from_secs(2))? == true {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        thread::sleep(Duration::from_millis(200));
    }
}

const SESSION_NOTE: &str = "The current desktop session has already signed in. Preserve it. The local runner handles authentication. Never invent credentials or use synthetic form data for login. Do not sign out unless explicitly requested. Continue with the remaining checks using the live screen.";

fn session_exit(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let words = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>();
    words.iter().any(|w| matches!(*w, "logout" | "signout"))
        || words.windows(2).any(|w| {
            matches!(
                w,
                ["log" | "sign", "out"] | ["end" | "terminate", "session"]
            )
        })
}

fn conflicts_with_session(action: &PlannedAction, allow_exit: bool) -> bool {
    match action.op.trim().to_ascii_lowercase().as_str() {
        "click_button" | "click_link" | "navigate" => {
            !allow_exit && (session_exit(&action.target) || session_exit(&action.path))
        }
        "fill" => [
            "{{synthetic_user}}",
            "{{synthetic_password}}",
            "{{admin_username}}",
            "{{admin_password}}",
        ]
        .iter()
        .any(|key| action.value.contains(key)),
        _ => false,
    }
}

pub(crate) fn run_scenario(
    driver: &mut dyn ScenarioDriver,
    cfg: ScenarioConfig<'_>,
    evidence_dir: &Path,
    results: &mut Vec<Value>,
    artifacts: &mut Vec<PathBuf>,
) -> Result<(), String> {
    driver.progress().limit_runtime(runtime_limit());
    driver.progress().check()?;
    let mut ledger = VariableLedger::new(
        cfg.synthetic_seed_id,
        cfg.admin_username,
        cfg.admin_password,
    );
    let managed = driver.managed_session();
    let allow_exit = session_exit(cfg.goal) && !crate::agent::forbids_chat_execution(cfg.goal);
    let mut recovered = false;
    if managed {
        ledger.reserve_login_for_driver();
    }
    if verify_source_navigation(driver, &cfg, evidence_dir, results, artifacts)? {
        return Ok(());
    }
    if !crate::workspace::qa_context_allowed(driver.progress(), "qa_runtime")
        || !crate::workspace::qa_context_allowed(driver.progress(), "qa_prompt")
    {
        results.push(case(
            "Adaptive runtime execution",
            "blocked",
            "The selected model cannot receive both QA prompts and live browser observations. Review these permissions in Model provider settings.",
        ));
        return Ok(());
    }
    ledger.register_role_accounts(&driver.progress().clone_test_accounts());
    let mut creation = Creation::prepare(driver, cfg.goal, &ledger);
    let mut subgoals = decompose_goal_subgoals(&cfg, driver.progress(), managed);
    crate::studio_log::log(
        "WORKER:dynamic_runner",
        format!(
            "start goal={} subgoals={} [{}]",
            crate::studio_log::summarize_text(cfg.goal, 120),
            subgoals.len(),
            subgoals
                .iter()
                .map(|sg| format!(
                    "#{}:{}",
                    sg.id,
                    crate::studio_log::summarize_text(&sg.description, 40)
                ))
                .collect::<Vec<_>>()
                .join("; ")
        ),
    );
    let mut history_log: Vec<String> = Vec::new();
    let share_database_evidence = database_model_context_allowed(driver.progress());
    let mut pending_retry_failures: Vec<Value> = Vec::new();
    let mut consecutive_failures = 0usize;
    let mut rejected_finishes = 0usize;
    let mut finished = false;
    let mut passed_cleanly = false;
    let mut turns_started = 0;
    let mut termination = "the configured turn budget was exhausted";
    let mut previous_failure = None;
    let mut attempted_vision = false;
    let mut trace = Vec::new();
    let mut last_captured_path = String::new();
    let mut dispatched = DispatchLedger::new();
    let mut verified_predicates = HashSet::new();
    let mut control_search = String::new();
    let mut checked_button = false;
    let mut attempted_target_control = false;
    let explicit_control = requested_control_outcome(cfg.goal);
    let expected_button = explicit_control.map(|(button, _)| button);
    let expected_text = explicit_control.map(|(_, text)| text);

    for turn in 1..=MAX_PLAN_TURNS {
        driver.progress().check()?;
        driver
            .progress()
            .phase("Observing live UI state and planning next scenario step")?;
        if managed && !allow_exit && !recovered && driver.restore_session()? {
            recovered = true;
            history_log.push("The runner restored the same account. Recheck the current screen before continuing. Never replay a submission.".into());
            results.push(case(
                "Restore test session",
                "observed",
                "Signed back in with the verified account from this run.",
            ));
        }
        let mut dom = observe_dom(driver)?;
        if !control_search.is_empty() {
            let extra = observe_controls(driver, &control_search)?;
            if extra["pathname"] == dom["pathname"] {
                dom["controlSearch"] = extra;
            }
        }
        turns_started = turn;
        let current_path = dom["pathname"].as_str().unwrap_or("");
        crate::studio_log::log(
            "WORKER:dynamic_runner",
            format!(
                "turn={}/{} path={} buttons={} links={} inputs={}",
                turn,
                MAX_PLAN_TURNS,
                current_path,
                dom["buttons"].as_array().map_or(0, Vec::len),
                dom["navLinks"].as_array().map_or(0, Vec::len),
                dom["inputs"].as_array().map_or(0, Vec::len),
            ),
        );
        if !current_path.is_empty() && current_path != last_captured_path && artifacts.len() < 12 {
            let slug: String = current_path
                .trim_matches('/')
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_lowercase()
                    } else {
                        '-'
                    }
                })
                .take(24)
                .collect();
            let shot_name = if slug.is_empty() {
                format!("screen-turn-{turn}")
            } else {
                format!("screen-{slug}-{turn}")
            };
            if safe_capture(driver, evidence_dir, &shot_name, artifacts).is_ok() {
                last_captured_path = current_path.to_owned();
            }
        }
        let dom_compact = ledger.redact(&dom.to_string());

        let plan = match plan_next_turn(
            turn,
            &cfg,
            &ledger,
            &subgoals,
            &dom_compact,
            &history_log,
            driver.has_sqlite(),
            driver.progress(),
        ) {
            Ok(plan) => plan,
            Err(error) => {
                driver.progress().check()?;
                let status = if error.to_ascii_lowercase().contains("model request budget") {
                    "inconclusive"
                } else {
                    "error"
                };
                results.push(case(
                    "Plan the next runtime actions",
                    status,
                    &ledger.redact(&error),
                ));
                termination = "the action planner failed";
                break;
            }
        };

        let milestone = if plan.milestone.trim().is_empty() {
            format!("Scenario step {turn}")
        } else {
            ledger.redact(plan.milestone.trim())
        };
        crate::studio_log::log(
            "WORKER:dynamic_runner",
            format!(
                "turn={} milestone={} actions=[{}]",
                turn,
                crate::studio_log::summarize_text(&milestone, 80),
                plan.actions
                    .iter()
                    .map(|a| if a.target.is_empty() {
                        a.op.clone()
                    } else {
                        format!("{}:{}", a.op, a.target)
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
        let mut step_notes: Vec<String> = Vec::new();
        let mut turn_predicates = Vec::new();
        let mut turn_failed = false;
        let mut turn_failure_case: Option<Value> = None;
        let mut finish_requested: Option<(String, String, String)> = None;

        for (index, action) in plan.actions.iter().enumerate() {
            driver.progress().check()?;
            let op = action.op.trim().to_ascii_lowercase();
            let record_turn_failure =
                |title: &str, err: &str, log_prefix: &str, history: &mut Vec<String>| -> Value {
                    let msg = ledger.redact(err);
                    history.push(format!("Turn {turn} {log_prefix} ({title}): {msg}"));
                    case(title, "inconclusive", &msg)
                };
            if managed && conflicts_with_session(action, allow_exit) {
                turn_failure_case = Some(record_turn_failure(
                    &milestone,
                    SESSION_NOTE,
                    "SESSION",
                    &mut history_log,
                ));
                turn_failed = true;
                break;
            }
            if targeted_control(cfg.goal)
                && !match op.as_str() {
                    "click_button" => {
                        !attempted_target_control
                            && matches_target_control(cfg.goal, &action.target)
                    }
                    "click_link" | "navigate" | "wait_text" | "wait_url" | "assert_text"
                    | "inspect_controls" | "capture" | "finish" => true,
                    _ => false,
                }
            {
                turn_failure_case = Some(record_turn_failure(
                    &milestone,
                    "An action was outside the requested control check.",
                    "SCOPE",
                    &mut history_log,
                ));
                turn_failed = true;
                break;
            }
            if let Some((button, _)) = explicit_control
                && !match op.as_str() {
                    "click_button" => {
                        !attempted_target_control
                            && action.target.trim().eq_ignore_ascii_case(button)
                    }
                    "inspect_controls" | "assert_text" | "wait_text" | "wait_url" | "capture"
                    | "finish" => true,
                    _ => false,
                }
            {
                turn_failure_case = Some(record_turn_failure(
                    &milestone,
                    "This objective only authorizes interacting with the named control and checking its outcome.",
                    "SCOPE",
                    &mut history_log,
                ));
                turn_failed = true;
                break;
            }
            if !observed_target(&dom, &op, action) {
                turn_failure_case = Some(record_turn_failure(
                    &milestone,
                    "The action target was absent from the current observation. Inspect the live controls before retrying.",
                    "UNOBSERVED TARGET",
                    &mut history_log,
                ));
                turn_failed = true;
                break;
            }
            if matches!(
                op.as_str(),
                "fill" | "select" | "click_button" | "click_link" | "navigate" | "press_enter"
            ) {
                let still_on_page = format!(
                    "({}) && location.pathname === {}",
                    same_loopback_origin_expr(driver.origin()),
                    json!(current_path)
                );
                if driver.eval_raw(&still_on_page, Duration::from_secs(2))? != true {
                    turn_failure_case = Some(record_turn_failure(
                        &milestone,
                        "The page changed since the controls were observed. Plan the next action from a fresh observation.",
                        "STALE OBSERVATION",
                        &mut history_log,
                    ));
                    turn_failed = true;
                    break;
                }
            }
            trace.push(json!({
                "id": format!("turn-{turn}-action-{}", index + 1),
                "operation": op,
                "target": ledger.redact(&action.target),
                "route_at_turn_start": current_path,
                "started_epoch_ms": epoch_millis(),
                "status": "started",
            }));
            match op.as_str() {
                "inspect_controls" => {
                    control_search = action.text.trim().to_owned();
                    step_notes.push(format!(
                        "Requested live control search for {:?}",
                        ledger.redact(&control_search)
                    ));
                }
                "finish" => {
                    let status = match action.outcome.trim().to_ascii_lowercase().as_str() {
                        "passed" | "pass" => "passed",
                        "blocked" => "blocked",
                        _ => "inconclusive",
                    };
                    let title = if action.title.trim().is_empty() {
                        milestone.clone()
                    } else {
                        ledger.redact(action.title.trim())
                    };
                    let detail = if action.detail.trim().is_empty() {
                        "Dynamic scenario completed.".into()
                    } else {
                        ledger.redact(action.detail.trim())
                    };
                    finish_requested = Some((status.to_owned(), title, detail));
                    break;
                }
                "fill" => {
                    let trimmed = action.value.trim();
                    let is_placeholder = trimmed.starts_with("{{") && trimmed.ends_with("}}");
                    let is_secret = is_placeholder && trimmed.contains("password");
                    let resolved = ledger.resolve(&action.value);
                    match perform_fill(driver, action, &resolved, is_secret) {
                        Ok((desc, assistant_input)) => {
                            if let Some(check) = &mut creation
                                && resolved.contains(&check.marker)
                                && !is_secret
                            {
                                check.entered = !check.assistant || assistant_input;
                            }
                            let safe_val = if is_placeholder {
                                action.value.clone()
                            } else {
                                ledger.redact(&action.value)
                            };
                            step_notes.push(format!("{desc} = '{safe_val}'"));
                        }
                        Err(err) => {
                            turn_failure_case = Some(record_turn_failure(
                                &milestone,
                                &err,
                                "FAILED",
                                &mut history_log,
                            ));
                            turn_failed = true;
                            break;
                        }
                    }
                }
                "select" => {
                    let resolved_opt = ledger.resolve(&action.option);
                    match perform_select(driver, action, &resolved_opt) {
                        Ok(desc) => step_notes.push(desc),
                        Err(err) => {
                            turn_failure_case = Some(record_turn_failure(
                                &milestone,
                                &err,
                                "FAILED",
                                &mut history_log,
                            ));
                            turn_failed = true;
                            break;
                        }
                    }
                }
                "click_button" => {
                    attempted_target_control = true;
                    let check = expected_button
                        .zip(expected_text)
                        .filter(|(name, _)| name.eq_ignore_ascii_case(action.target.trim()));
                    let baseline_absent = if let Some((_, text)) = check {
                        !read_requested_text(driver, text)?
                    } else {
                        false
                    };
                    match perform_click_button(driver, action, &mut dispatched, creation.as_ref()) {
                        Ok((label, bound)) => {
                            step_notes.push(format!("Clicked button '{label}'"));
                            checked_button |= baseline_absent;
                            if let Some(check) = &mut creation {
                                check.submitted |= check.entered && bound;
                            }
                        }
                        Err(err) => {
                            turn_failure_case = Some(record_turn_failure(
                                &milestone,
                                &err,
                                "FAILED",
                                &mut history_log,
                            ));
                            turn_failed = true;
                            break;
                        }
                    }
                }
                "click_link" | "navigate" => {
                    match perform_navigate(driver, action, &mut dispatched) {
                        Ok(desc) => {
                            step_notes.push(desc);
                        }
                        Err(err) => {
                            turn_failure_case = Some(record_turn_failure(
                                &milestone,
                                &err,
                                "FAILED",
                                &mut history_log,
                            ));
                            turn_failed = true;
                            break;
                        }
                    }
                }
                "press_enter" => match dispatch_once(
                    &mut dispatched,
                    (
                        current_path.to_owned(),
                        format!("enter:{}", action.target.trim().to_ascii_lowercase()),
                    ),
                    || perform_press_enter(driver, action, creation.as_ref()),
                ) {
                    Ok((desc, bound)) => {
                        if let Some(check) = &mut creation {
                            check.submitted |= check.entered && bound;
                        }
                        step_notes.push(desc);
                    }
                    Err(err) => {
                        turn_failure_case = Some(record_turn_failure(
                            &milestone,
                            &err,
                            "FAILED",
                            &mut history_log,
                        ));
                        turn_failed = true;
                        break;
                    }
                },
                "wait_text" | "wait_url" => {
                    let needle = ledger.resolve(if action.text.is_empty() {
                        &action.path
                    } else {
                        &action.text
                    });
                    let is_url = op == "wait_url";
                    let timeout = Duration::from_millis(
                        action.timeout_ms.unwrap_or(8_000).clamp(500, 12_000),
                    );
                    match perform_wait(driver, &needle, is_url, timeout) {
                        Ok(desc) => step_notes.push(desc),
                        Err(err) => {
                            turn_failure_case = Some(record_turn_failure(
                                &milestone,
                                &err,
                                "FAILED",
                                &mut history_log,
                            ));
                            turn_failed = true;
                            break;
                        }
                    }
                }
                "assert_text" => {
                    let needle = ledger.resolve(&action.text);
                    let title = if action.title.trim().is_empty() {
                        milestone.clone()
                    } else {
                        ledger.redact(action.title.trim())
                    };
                    match perform_assert_text(driver, &needle, action.absent) {
                        Ok(detail) => {
                            results.push(case(&title, "observed", &ledger.redact(&detail)));
                            turn_predicates.push(format!(
                                "text:{}:{}:{}",
                                current_path,
                                action.absent,
                                needle.trim().to_lowercase()
                            ));
                            step_notes.push(detail);
                        }
                        Err(err) => {
                            turn_failure_case = Some(record_turn_failure(
                                &title,
                                &err,
                                "FAILED",
                                &mut history_log,
                            ));
                            turn_failed = true;
                            break;
                        }
                    }
                }
                "sql_assert" => {
                    let title = if action.title.trim().is_empty() {
                        format!("Verify database state ({milestone})")
                    } else {
                        ledger.redact(action.title.trim())
                    };
                    match perform_sql_assert(driver, action, &ledger) {
                        Ok(detail) => {
                            results.push(case(&title, "observed", &ledger.redact(&detail)));
                            if let Some(expectation) = &action.expect_exact {
                                turn_predicates.push(format!(
                                    "sql:{}:{}",
                                    action.query.trim(),
                                    expectation.trim()
                                ));
                            }
                            step_notes.push(if share_database_evidence {
                                detail
                            } else {
                                "Database check passed. Details are kept locally.".to_owned()
                            });
                        }
                        Err(err) => {
                            turn_failure_case = Some(if share_database_evidence {
                                record_turn_failure(&title, &err, "SQL FAILED", &mut history_log)
                            } else {
                                history_log.push(
                                    "Database check failed. Details are kept locally.".to_owned(),
                                );
                                case(&title, "inconclusive", &ledger.redact(&err))
                            });
                            turn_failed = true;
                            break;
                        }
                    }
                }
                "capture" => {
                    let raw_name = if action.name.trim().is_empty() {
                        format!("scenario-step-{turn}")
                    } else {
                        action.name.trim().to_owned()
                    };
                    let safe_name: String = raw_name
                        .chars()
                        .map(|c| {
                            if c.is_ascii_alphanumeric() || c == '-' {
                                c
                            } else {
                                '-'
                            }
                        })
                        .take(48)
                        .collect();
                    match safe_capture(driver, evidence_dir, &safe_name, artifacts) {
                        Ok(note) => step_notes.push(note),
                        Err(err) => step_notes.push(format!("capture skipped: {err}")),
                    }
                }
                other => {
                    turn_failure_case = Some(record_turn_failure(
                        &milestone,
                        &format!("Unsupported action '{other}'."),
                        "INVALID ACTION",
                        &mut history_log,
                    ));
                    turn_failed = true;
                    break;
                }
            }
            if let Some(record) = trace.last_mut() {
                record["finished_epoch_ms"] = json!(epoch_millis());
                record["status"] = json!("completed");
            }
        }
        if let Some(record) = trace
            .last_mut()
            .filter(|record| record["status"] == "started")
        {
            record["finished_epoch_ms"] = json!(epoch_millis());
            record["status"] = json!(if turn_failed {
                "failed"
            } else {
                "finish_requested"
            });
        }

        if turn_failed {
            driver
                .progress()
                .phase("Diagnosing the failed runtime action")?;
            let after = observe_dom(driver)?;
            let failure = turn_failure_case.unwrap_or_else(|| {
                case(
                    &milestone,
                    "inconclusive",
                    "The action failed without a driver detail.",
                )
            });
            let detail = failure["detail"].as_str().unwrap_or_default();
            let state = json!({
                "route": after["pathname"],
                "buttons": after["buttons"],
                "dialogs": after["dialogs"],
                "headings": after["headings"],
            });
            let fingerprint = (state.clone(), detail.to_owned());
            let repeated = previous_failure.as_ref() == Some(&fingerprint);
            previous_failure = Some(fingerprint);
            history_log.push(format!(
                "Failure observation: {}",
                ledger.redact(&state.to_string())
            ));
            pending_retry_failures.push(failure);
            consecutive_failures += 1;
            let captured = safe_capture(
                driver,
                evidence_dir,
                &format!("scenario-error-{turn}"),
                artifacts,
            );
            if !attempted_vision
                && captured.is_ok()
                && let Some(path) = artifacts.last()
            {
                attempted_vision = true;
                let detail = pending_retry_failures
                    .last()
                    .and_then(|item| item["detail"].as_str())
                    .unwrap_or_default();
                let mut assessment = screenshot_assessment(path, detail, driver.progress());
                if let Some(detail) = assessment["detail"].as_str() {
                    assessment["detail"] = json!(ledger.redact(detail));
                }
                results.push(assessment);
            }
            if repeated {
                termination = "the same failure recurred without a control-state change";
                break;
            }
            if consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                termination = "the consecutive failure limit was reached";
                break;
            }
        } else {
            consecutive_failures = 0;
            previous_failure = None;
            if !plan.completed_subgoal_ids.is_empty()
                && !record_verified_progress(
                    &mut subgoals,
                    &plan.completed_subgoal_ids,
                    &turn_predicates,
                    &mut verified_predicates,
                )
            {
                history_log.push("Completion was not credited. Verify one pending objective with a new explicit assertion from the live application.".into());
            }
            if !step_notes.is_empty() {
                let summary = ledger.redact(&step_notes.join("; "));
                history_log.push(format!("Turn {turn} ({milestone}): {summary}"));
                let has_explicit_assert = plan
                    .actions
                    .iter()
                    .any(|a| matches!(a.op.as_str(), "assert_text" | "sql_assert" | "finish"));
                if has_explicit_assert && artifacts.len() < 7 {
                    let _ = safe_capture(
                        driver,
                        evidence_dir,
                        &format!("verified-step-{turn}"),
                        artifacts,
                    );
                }
                if !has_explicit_assert {
                    results.push(case(&milestone, "observed", &summary));
                }
            }

            if let Some((status, title, detail)) = finish_requested {
                let remaining = pending_subgoals_summary(&subgoals);
                let bound_final_check =
                    subgoals.len() == 1 && (checked_button || creation.is_some());
                if status != "blocked"
                    && rejected_finishes < 3
                    && let (Some(button), Some(text)) = (expected_button, expected_text)
                    && !attempted_target_control
                {
                    rejected_finishes += 1;
                    history_log.push(format!(
                        "Finish rejected. Click the requested button {button:?} and verify that {text:?} appears. No button click was attempted."
                    ));
                    continue;
                }
                if status == "passed"
                    && !remaining.is_empty()
                    && !bound_final_check
                    && rejected_finishes < 3
                {
                    rejected_finishes += 1;
                    history_log.push(format!(
                        "Turn {turn}: PREMATURE FINISH REJECTED — remaining [TODO] sub-goals still incomplete: {remaining}. Continue executing the remaining sub-goals in the live browser."
                    ));
                    continue;
                }
                if status == "passed" && !remaining.is_empty() && !bound_final_check {
                    results.push(case(
                        &title,
                        "incomplete",
                        &format!("{detail} Unverified remaining sub-goals: {remaining}"),
                    ));
                } else {
                    let (status, detail) = match (status.as_str(), expected_text, checked_button, creation.as_ref()) {
                        ("passed", Some(expected), true, _) => {
                            match observe_requested_text(driver, expected)? {
                                true => (
                                    "passed",
                                    format!(
                                        "Confirmed visible text '{expected}' after interacting with the application."
                                    ),
                                ),
                                false => (
                                    "failed",
                                    format!(
                                        "Expected visible text '{expected}' was not found after interacting with the application."
                                    ),
                                ),
                            }
                        }
                        ("passed", _, _, Some(check)) => check.verify(driver,results)?,
                        ("passed", _, _, _) if !verified_predicates.is_empty() => ("passed", detail),
                        ("passed", _, _, _) => (
                            "inconclusive",
                            "The run lacks an independent check for the requested outcome. Observed interactions alone cannot verify it.".into(),
                        ),
                        (status, _, _, _) => (status, detail),
                    };
                    passed_cleanly = status == "passed";
                    let mut outcome = case(&title, status, &ledger.redact(&detail));
                    if let ("passed", Some(button), Some(text), true) =
                        (status, expected_button, expected_text, checked_button)
                    {
                        outcome["kind"] = json!("contract");
                        outcome["assertion"] = json!({"type":"contract", "id":"requested-control-text", "target":ledger.redact(button), "expected":ledger.redact(text), "observed":ledger.redact(text), "baseline_present":false});
                    }
                    results.push(outcome);
                }
                finished = true;
                break;
            }
        }
    }

    if !passed_cleanly {
        results.extend(pending_retry_failures);
    }

    if !finished {
        let remaining = pending_subgoals_summary(&subgoals);
        results.push(case(
                "Verify full scenario completion",
                "incomplete",
                &format!(
                    "Stopped after {turns_started} of {MAX_PLAN_TURNS} allowed turns because {termination}. Remaining sub-goals: {remaining}"
                ),
            ));
    }
    if !trace.is_empty() {
        save_action_trace(evidence_dir, &trace, results);
    }
    Ok(())
}

pub(crate) fn epoch_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

pub(crate) fn save_action_trace(directory: &Path, trace: &[Value], results: &mut Vec<Value>) {
    let path = directory.join("scenario-actions.json");
    let saved = serde_json::to_vec_pretty(trace)
        .map_err(|error| error.to_string())
        .and_then(|bytes| crate::cli::write_atomic(&path, &bytes));
    let mut entry = match saved {
        Ok(()) => case(
            "Runtime action trace",
            "observed",
            &path.display().to_string(),
        ),
        Err(error) => case("Runtime action trace", "unavailable", &error),
    };
    entry["kind"] = json!("supporting");
    results.push(entry);
}

pub(crate) fn correlate_runtime_requests(directory: &Path, network: &mut Value) {
    let Ok(bytes) = std::fs::read(directory.join("scenario-actions.json")) else {
        return;
    };
    let Ok(actions) = serde_json::from_slice::<Vec<Value>>(&bytes) else {
        return;
    };
    for request in network["requests"].as_array_mut().into_iter().flatten() {
        let Some(started) = request["started_epoch_ms"].as_f64() else {
            continue;
        };
        let ids = actions
            .iter()
            .filter(|action| {
                action["started_epoch_ms"]
                    .as_f64()
                    .is_some_and(|begin| begin <= started)
                    && action["finished_epoch_ms"]
                        .as_f64()
                        .is_some_and(|end| started <= end)
            })
            .filter_map(|action| action["id"].as_str())
            .collect::<Vec<_>>();
        if !ids.is_empty() {
            request["action_window_ids"] = json!(ids);
        }
    }
}

fn verify_source_navigation(
    driver: &mut dyn ScenarioDriver,
    cfg: &ScenarioConfig<'_>,
    evidence_dir: &Path,
    results: &mut Vec<Value>,
    artifacts: &mut Vec<PathBuf>,
) -> Result<bool, String> {
    if !targeted_control(cfg.goal) || driver.progress().navigation_expectations().is_empty() {
        return Ok(false);
    }
    let dom = observe_dom(driver)?;
    let mut matches = driver
        .progress()
        .navigation_expectations()
        .iter()
        .filter(|expected| {
            matches_target_control(cfg.goal, &expected.button)
                && dom["buttons"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|button| button["text"] == expected.button)
        });
    let Some(expected) = matches.next() else {
        return Ok(false);
    };
    if matches.next().is_some() {
        results.push(case("Resolve the requested control", "blocked", "Multiple visible controls match the request and declare navigation. Specify the control label or screen."));
        return Ok(true);
    }
    if dom["pathname"] == expected.route {
        return Ok(false);
    }
    let (button, route, source) = (
        expected.button.clone(),
        expected.route.clone(),
        format!("{}:{}", expected.source_path, expected.source_line),
    );
    driver
        .progress()
        .phase("Verifying the control and its source-declared route")?;
    let _ = safe_capture(driver, evidence_dir, "control-before", artifacts);
    let action = serde_json::from_value(json!({"op":"click_button","target":button}))
        .map_err(|error| error.to_string())?;
    let started_epoch_ms = epoch_millis();
    let (status, detail) = match perform_click_button(
        driver,
        &action,
        &mut DispatchLedger::new(),
        None,
    ) {
        Ok(_) => {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                driver.progress().check()?;
                let actual = observe_dom(driver)?;
                if actual["pathname"] == route {
                    break (
                        "passed",
                        format!(
                            "Clicked {button} and verified navigation to {route}, declared at {source}."
                        ),
                    );
                }
                if Instant::now() >= deadline {
                    let current = actual["pathname"].as_str().unwrap_or("<unavailable>");
                    break (
                        "inconclusive",
                        format!(
                            "Clicked {button}, which declares navigation to {route} at {source}. The route after three seconds was {current}."
                        ),
                    );
                }
                thread::sleep(Duration::from_millis(80));
            }
        }
        Err(error) => (
            "inconclusive",
            format!(
                "The driver could not verify dispatch of {button}. {error} The expected route is {route} ({source})."
            ),
        ),
    };
    let mut result = case(
        "Verify the requested control",
        status,
        &crate::run_progress::public_message(&detail),
    );
    result["kind"] = json!("contract");
    result["assertion"] = json!({"type":"contract", "id":"source-declared-navigation", "target":button, "expected":route, "source":source});
    result["target_control"] = json!(button);
    result["expected_route"] = json!(route);
    result["observed_route"] = observe_dom(driver)
        .ok()
        .and_then(|state| state["pathname"].as_str().map(str::to_owned))
        .map_or(Value::Null, |path| json!(path));
    results.push(result);
    save_action_trace(
        evidence_dir,
        &[json!({
            "id": "control-action-1",
            "operation": "click_button",
            "target": button,
            "route_at_turn_start": dom["pathname"],
            "expected_route": route,
            "source": source,
            "started_epoch_ms": started_epoch_ms,
            "finished_epoch_ms": epoch_millis(),
            "status": status,
        })],
        results,
    );
    if safe_capture(driver, evidence_dir, "control-after", artifacts).is_ok()
        && status != "passed"
        && let Some(path) = artifacts.last()
    {
        results.push(screenshot_assessment(path, &detail, driver.progress()));
    }
    Ok(true)
}

pub(crate) fn screenshot_assessment(path: &Path, detail: &str, progress: &RunProgress) -> Value {
    let label = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("failure screenshot");
    if !crate::workspace::qa_context_allowed(progress, "qa_screenshot") {
        return case(
            "Screenshot captured",
            "observed",
            &format!("{label} saved locally."),
        );
    }
    match crate::workspace::analyze_qa_screenshot(path, detail, progress) {
        Ok(finding) => case(
            "Screenshot assessment",
            "observed",
            &format!("{label} — {finding}"),
        ),
        Err(error) => case(
            "Screenshot assessment",
            "unavailable",
            &format!("{label} — {}", crate::run_progress::public_message(&error)),
        ),
    }
}

// One persisted record can only verify a single creation request.
pub(crate) fn creation_target(goal: &str) -> Option<(String, bool)> {
    let lower = goal
        .trim()
        .trim_end_matches(['.', '?'])
        .to_ascii_lowercase();
    let lower = [
        "login and ",
        "log in and ",
        "sign in and ",
        "login then ",
        "log in then ",
    ]
    .iter()
    .find_map(|prefix| lower.strip_prefix(prefix))
    .unwrap_or(&lower);
    let (prefix, target) = lower.split_once("create ")?;
    if !prefix.is_empty() && !prefix.ends_with(' ') {
        return None;
    }
    let assistant_subject = crate::qa_workflow::requests_conversation(prefix)
        && prefix
            .split_whitespace()
            .any(|word| matches!(word, "assistant" | "chatbot" | "copilot" | "chat"));
    if !prefix.split_whitespace().all(|w| {
        matches!(
            w,
            "check" | "test" | "verify" | "if" | "can" | "i" | "we" | "please" | "whether"
        ) || (assistant_subject
            && matches!(
                w,
                "the" | "an" | "ai" | "assistant" | "chat" | "chatbot" | "copilot"
            ))
    }) {
        return None;
    }
    let channel = [" using ", " through ", " via ", " with "]
        .into_iter()
        .find_map(|sep| target.split_once(sep));
    let (target, assistant) = match channel {
        Some((entity, channel))
            if crate::qa_workflow::requests_conversation(channel)
                && channel.split_whitespace().all(|word| {
                    matches!(
                        word,
                        "the" | "an" | "ai" | "assistant" | "chat" | "chatbot" | "copilot"
                    )
                }) =>
        {
            (entity, true)
        }
        Some(_) => return None,
        None => (target, assistant_subject),
    };
    let mut words = target.split_whitespace().peekable();
    words.next_if(|w| matches!(*w, "a" | "an" | "the"));
    let words: Vec<_> = words.collect();
    if !(1..=3).contains(&words.len())
        || words.iter().any(|w| {
            !w.bytes().all(|b| b.is_ascii_alphabetic())
                || matches!(
                    *w,
                    "and" | "or" | "then" | "with" | "without" | "using" | "as" | "for" | "not"
                )
        })
    {
        return None;
    }
    Some((words.concat(), assistant))
}

struct Creation {
    marker: String,
    entity: String,
    assistant: bool,
    absent: bool,
    entered: bool,
    submitted: bool,
}
impl Creation {
    fn prepare(driver: &dyn ScenarioDriver, goal: &str, ledger: &VariableLedger) -> Option<Self> {
        let (entity, assistant) = creation_target(goal)?;
        let marker = ledger.resolve("{{synthetic_record}}");
        let absent = driver.record_count(&entity, &marker) == Some(0);
        Some(Self {
            marker,
            entity,
            assistant,
            absent,
            entered: false,
            submitted: false,
        })
    }

    fn visible(&self, driver: &mut dyn ScenarioDriver) -> Result<bool, String> {
        let js = format!(
            r#"({}) && [...document.querySelectorAll('td,[role="cell"],[role="gridcell"]')].filter(el => el.getClientRects().length && getComputedStyle(el).visibility === 'visible' && el.innerText.trim() === {}).length === 1"#,
            same_loopback_origin_expr(driver.origin()),
            json!(self.marker)
        );
        Ok(driver.eval_raw(&js, Duration::from_secs(2))? == true)
    }

    fn verify(
        &self,
        driver: &mut dyn ScenarioDriver,
        results: &mut Vec<Value>,
    ) -> Result<(&'static str, String), String> {
        if !self.submitted || !self.entered {
            return Ok((
                "inconclusive",
                "No submission with the unique test name through the requested input was observed."
                    .into(),
            ));
        }
        // Reloading a desktop SPA can destroy the in-memory native session.
        // A separate read of the private SQL catalog supplies persistence evidence.
        if driver.disposable_database()
            && self.absent
            && self.visible(driver)?
            && driver.record_count(&self.entity, &self.marker) == Some(1)
        {
            let detail = format!(
                "Confirmed {} in one visible list cell and verified the matching {} count changed from zero to one in this run's LocalDB.",
                self.marker, self.entity
            );
            results.push(json!({"step_id":"Verify saved record","status":"passed","kind":"db","detail":detail}));
            return Ok(("passed", detail));
        }
        if !self.visible(driver)? || driver.reopen_list().is_err() {
            return Ok((
                "inconclusive",
                "Could not reopen a list showing the submitted name in a unique row.".into(),
            ));
        }
        let until = Instant::now() + Duration::from_secs(4);
        while !self.visible(driver)? {
            driver.progress().check()?;
            if Instant::now() >= until {
                return Ok((
                    "inconclusive",
                    "The submitted name was not confirmed after reopening the list.".into(),
                ));
            }
            thread::sleep(Duration::from_millis(125));
        }
        if !self.absent || driver.record_count(&self.entity, &self.marker) != Some(1) {
            return Ok(("inconclusive","The record survived a fresh list load. Could not verify a change from zero to one matching name in a unique database table.".into()));
        }
        let detail = format!(
            "Confirmed {} in the refreshed list and independently verified zero matching names before submission and exactly one after in the database ({}).",
            self.marker, self.entity
        );
        results.push(
            json!({"step_id":"Verify saved record","status":"passed","kind":"db","detail":detail}),
        );
        Ok(("passed", detail))
    }
}

fn observe_requested_text(driver: &mut dyn ScenarioDriver, text: &str) -> Result<bool, String> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        driver.progress().check()?;
        if read_requested_text(driver, text)? {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        thread::sleep(Duration::from_millis(75));
    }
}

fn same_loopback_origin_expr(expected_origin: &str) -> String {
    format!(
        "((a,b)=>{{const pa=new URL(a),pb=new URL(b);const nh=h=>h==='localhost'?'127.0.0.1':h;return pa.protocol===pb.protocol&&pa.port===pb.port&&nh(pa.hostname)===nh(pb.hostname);}})(location.origin,{})",
        json!(expected_origin)
    )
}
fn read_requested_text(driver: &mut dyn ScenarioDriver, text: &str) -> Result<bool, String> {
    let expression = format!(
        r#"(() => {{
            if (!({})) return null;
            const normalize = value => String(value || '').replace(/\s+/g, ' ').trim()
                .replace(/\s*\*+$/, '').trim().toLowerCase();
            const expected = normalize({});
            if (!expected) return false;
            return [...document.querySelectorAll('h1,h2,h3,h4,h5,h6,label,legend,p,li,span,div,td,th,button,[role=status],[role=alert]')]
                .some(el => el.getClientRects().length > 0 && getComputedStyle(el).visibility === 'visible'
                    && !el.closest('[contenteditable=true]') && normalize(el.innerText) === expected);
        }})()"#,
        same_loopback_origin_expr(driver.origin()),
        json!(text)
    );
    driver
        .eval_raw(&expression, Duration::from_secs(2))?
        .as_bool()
        .ok_or_else(|| {
            "The expected text could not be checked in the pinned browser target.".into()
        })
}

fn database_model_context_allowed(progress: &RunProgress) -> bool {
    crate::workspace::qa_context_allowed(progress, "qa_runtime")
        && crate::workspace::qa_context_allowed(
            progress,
            crate::workspace::privacy::DATABASE_EVIDENCE_DATA_CLASS,
        )
}

fn decompose_goal_subgoals(
    cfg: &ScenarioConfig<'_>,
    progress: &RunProgress,
    managed: bool,
) -> Vec<SubGoal> {
    if targeted_control(cfg.goal) || requested_control_outcome(cfg.goal).is_some() {
        return vec![SubGoal {
            id: 1,
            description: cfg.goal.trim().to_owned(),
            done: false,
        }];
    }
    let mut prompt = format!("User QA Goal:\n{}", cfg.goal);
    if managed {
        let _ = writeln!(prompt, "\n{SESSION_NOTE}");
    }
    if !cfg.qa_brief.trim().is_empty()
        && crate::workspace::qa_context_allowed(progress, "qa_source")
    {
        let brief_excerpt: String = cfg.qa_brief.chars().take(2_400).collect();
        let _ = write!(
            prompt,
            "\n\nDiscovered project capabilities, blast radius & BA rules:\n{brief_excerpt}"
        );
    }
    if !cfg.db_schema_hint.trim().is_empty() && database_model_context_allowed(progress) {
        let schema_excerpt: String = cfg.db_schema_hint.chars().take(1_200).collect();
        let _ = write!(prompt, "\n\nLive database schema:\n{schema_excerpt}");
    }
    let instruction = include_str!("../prompts/agent/scenario.md");
    if let Ok((_, raw)) = crate::workspace::gemini_qa_request(
        &prompt,
        instruction,
        "Breaking scenario goal and blast radius into verifiable sub-goals",
        progress,
    ) && let Some(parsed) = parse_subgoal_list(&raw)
        && !parsed.is_empty()
    {
        return parsed;
    }
    fallback_subgoals_from_goal(cfg.goal)
}

fn parse_subgoal_list(raw: &str) -> Option<Vec<SubGoal>> {
    let cleaned = crate::workspace::extract_json_payload(raw);
    let mut items = serde_json::from_str::<Vec<SubGoal>>(cleaned).ok()?;
    if items.len() > 6 || items.iter().any(|sg| sg.description.trim().is_empty()) {
        return None;
    }
    for (idx, item) in items.iter_mut().enumerate() {
        if item.id == 0 {
            item.id = idx + 1;
        }
        item.done = false;
    }
    if items
        .iter()
        .enumerate()
        .any(|(i, sg)| items[..i].iter().any(|prior| prior.id == sg.id))
    {
        return None;
    }
    Some(items)
}

fn fallback_subgoals_from_goal(goal: &str) -> Vec<SubGoal> {
    let lower = goal.to_ascii_lowercase();
    let mut out = Vec::new();
    let normalized = lower
        .replace(" then ", " | ")
        .replace(" and ", " | ")
        .replace(", ", " | ");
    for part in normalized.splitn(6, '|') {
        let trimmed = part.trim();
        if !trimmed.is_empty() {
            out.push(SubGoal {
                id: out.len() + 1,
                description: trimmed.to_owned(),
                done: false,
            });
        }
    }
    if out.is_empty() {
        out.push(SubGoal {
            id: 1,
            description: goal.trim().to_owned(),
            done: false,
        });
    }
    out
}

fn pending_subgoals_summary(subgoals: &[SubGoal]) -> String {
    subgoals
        .iter()
        .filter(|sg| !sg.done)
        .map(|sg| format!("#{} ({})", sg.id, sg.description))
        .collect::<Vec<_>>()
        .join(", ")
}

fn record_verified_progress(
    subgoals: &mut [SubGoal],
    completed: &[usize],
    predicates: &[String],
    recorded: &mut HashSet<String>,
) -> bool {
    let [id] = completed else { return false };
    let Some(goal) = subgoals
        .iter_mut()
        .find(|goal| goal.id == *id && !goal.done)
    else {
        return false;
    };
    if predicates
        .iter()
        .all(|predicate| recorded.contains(predicate))
    {
        return false;
    }
    recorded.extend(predicates.iter().cloned());
    goal.done = true;
    true
}

fn observed_target(dom: &Value, op: &str, action: &PlannedAction) -> bool {
    let (group, fields): (&str, &[&str]) = match op {
        "click_button" => ("buttons", &["text"]),
        "click_link" | "navigate" => ("navLinks", &["text", "href"]),
        "fill" | "select" | "press_enter" => ("inputs", &["id", "name", "label", "placeholder"]),
        _ => return true,
    };
    let mut needle = action.target.trim();
    if matches!(op, "click_link" | "navigate") && !action.path.trim().is_empty() {
        needle = action.path.trim();
    }
    let needle = needle.trim_end_matches('*').trim_end().to_lowercase();
    !needle.is_empty()
        && [dom, &dom["controlSearch"]].into_iter().any(|inventory| {
            inventory[group]
                .as_array()
                .into_iter()
                .flatten()
                .any(|item| {
                    item["disabled"] != true
                        && (op != "select" || item["tag"] == "select")
                        && (!matches!(op, "fill" | "press_enter")
                            || item["tag"] != "select" && item["readOnly"] != true)
                        && fields.iter().any(|field| {
                            item[*field].as_str().is_some_and(|label| {
                                label.trim().trim_end_matches('*').trim_end().to_lowercase()
                                    == needle
                            })
                        })
                })
        })
}

#[cfg(test)]
#[test]
fn live_inventory_and_evidence_gate_reject_guessed_actions_and_reused_proof() {
    assert_eq!(
        requested_control_outcome("Click View report and verify visible text 'Report details'."),
        Some(("View report", "Report details"))
    );
    assert!(
        requested_control_outcome(
            "Click View report and verify visible text 'Report details' then print it"
        )
        .is_none()
    );
    let dom = json!({"buttons": [{"text":"Open filters","disabled":false}],
        "controlSearch":{"inputs":[{"tag":"input","label":"Postal code","readOnly":false}]}});
    let click: PlannedAction =
        serde_json::from_value(json!({"op":"click_button","target":"Open filters"})).unwrap();
    assert!(observed_target(&dom, "click_button", &click));
    let guessed: PlannedAction =
        serde_json::from_value(json!({"op":"click_button","target":"Apply filters"})).unwrap();
    assert!(!observed_target(&dom, "click_button", &guessed));
    let fill: PlannedAction =
        serde_json::from_value(json!({"op":"fill","target":"Postal code"})).unwrap();
    assert!(observed_target(&dom, "fill", &fill));
    let mut goals = fallback_subgoals_from_goal("open filters and verify an empty result");
    let mut recorded = HashSet::new();
    let predicates = vec!["empty-result-state".to_owned()];
    assert!(!record_verified_progress(
        &mut goals,
        &[1],
        &[],
        &mut recorded
    ));
    assert!(!record_verified_progress(
        &mut goals,
        &[1, 2],
        &predicates,
        &mut recorded
    ));
    assert!(record_verified_progress(
        &mut goals,
        &[1],
        &predicates,
        &mut recorded
    ));
    assert!(!record_verified_progress(
        &mut goals,
        &[2],
        &predicates,
        &mut recorded
    ));
}

fn observe_dom(driver: &mut dyn ScenarioDriver) -> Result<Value, String> {
    observe_controls(driver, "")
}

fn observe_controls(driver: &mut dyn ScenarioDriver, query: &str) -> Result<Value, String> {
    let origin = driver.origin().to_owned();
    let script = format!(
        r#"(() => {{
            if (!({})) return null;
            const vis = el => {{
                if (!el) return false;
                const st = getComputedStyle(el);
                return st.visibility !== 'hidden' && st.display !== 'none' && el.getClientRects().length > 0;
            }};
            {}
            {}
            const query = {}.trim().toLowerCase();
            const includes = (...terms) => !query || terms.some(term => String(term || '').toLowerCase().includes(query));
            const headings = [...document.querySelectorAll('h1,h2,h3')]
                .filter(vis).slice(0, 8).map(h => h.innerText.trim()).filter(Boolean);
            const visibleLinks = [...document.querySelectorAll('a[href]')]
                .filter(a => vis(a) && a.origin === location.origin && (!a.target || a.target === '_self') && !a.hasAttribute('download'))
                .map(a => ({{text: (labelFor(a) || a.innerText).trim().slice(0, 80), href: a.getAttribute('href') || ''}}))
                .filter(a => includes(a.text, a.href));
            const visibleButtons = [...document.querySelectorAll({})]
                .filter(vis)
                .map(b => ({{
                    text: buttonName(b).slice(0, 100),
                    role: b.getAttribute('role') || 'button',
                    type: b.getAttribute('type') || '',
                    disabled: b.matches(':disabled') || !!b.closest('[inert], [aria-disabled=true]'),
                    expanded: b.getAttribute('aria-expanded'),
                    selected: b.getAttribute('aria-selected'),
                    pressed: b.getAttribute('aria-pressed'),
                    checked: b.getAttribute('aria-checked')
                }}))
                .filter(b => b.text && includes(b.text));
            const visibleInputs = [...document.querySelectorAll('input, textarea, select')]
                .filter(el => el.type !== 'hidden' && vis(el)).map(el => {{
                    const tag = el.tagName.toLowerCase();
                    const type = (el.type || tag).toLowerCase();
                    const item = {{
                        tag,
                        type,
                        id: el.id || '',
                        name: el.name || '',
                        placeholder: el.placeholder || '',
                        label: labelFor(el).slice(0, 80),
                        disabled: el.matches(':disabled') || !!el.closest('[inert], [aria-disabled=true]'),
                        readOnly: !!el.readOnly,
                        required: !!el.required || el.getAttribute('aria-required') === 'true',
                        filled: Boolean(el.value)
                    }};
                    if (tag === 'select') {{
                        item.options = [...el.options].slice(0, 25).map(o => ({{
                            value: o.value,
                            text: o.text.trim().slice(0, 80)
                        }}));
                    }}
                    return item;
                }}).filter(el => includes(el.label, el.name, el.id, el.placeholder, el.type));
            const alerts = [...document.querySelectorAll('[role=alert],[role=status],[aria-live]:not([aria-live=off])')]
                .filter(vis).map(e => e.innerText.trim()).filter(t => t && t.length <= 240);
            const text = (document.body?.innerText || '').replace(/\s+/g, ' ').trim();
            const visibleText = text.length<=2400 ? text : text.slice(0,800)+' ... '+text.slice(-1590);
            return {{
                pathname: location.pathname,
                title: document.title,
                dialogs: [...document.querySelectorAll('dialog, [role=dialog], [aria-modal=true]')]
                    .filter(vis).slice(0, 6).map(el => (el.getAttribute('aria-label')
                        || el.querySelector('h1,h2,h3')?.innerText || el.tagName).slice(0, 80)),
                headings,
                query,
                navLinks: visibleLinks.slice(0, 20),
                buttons: visibleButtons.slice(0, 30),
                inputs: visibleInputs.slice(0, 25),
                omittedControls: {{
                    links: Math.max(0, visibleLinks.length - 20),
                    buttons: Math.max(0, visibleButtons.length - 30),
                    inputs: Math.max(0, visibleInputs.length - 25)
                }},
                alerts: [...new Set(alerts)].slice(0, 6),
                visibleText: query ? '' : visibleText
            }};
        }})()"#,
        same_loopback_origin_expr(&origin),
        LABEL_FOR_JS,
        BUTTON_NAME_JS,
        json!(query),
        json!(BUTTONS)
    );
    let result = driver.eval_raw(&script, Duration::from_secs(4))?;
    if !result.is_object() {
        return Err("The browser is outside the approved origin or could not be observed.".into());
    }
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
fn plan_next_turn(
    turn: usize,
    cfg: &ScenarioConfig<'_>,
    ledger: &VariableLedger,
    subgoals: &[SubGoal],
    dom_json: &str,
    history_log: &[String],
    has_sqlite: bool,
    progress: &RunProgress,
) -> Result<TurnPlan, String> {
    let mut prompt = format!(
        "Scenario Turn {turn}/{MAX_PLAN_TURNS}\nGoal: {}\nSQLite database available: {has_sqlite}\n",
        cfg.goal
    );
    if !has_sqlite {
        prompt.push_str(
            "Do NOT use sql_assert; verify persistence through UI/API flows and finish once verified.\n",
        );
    }
    if ledger.managed_session {
        let _ = writeln!(prompt, "{SESSION_NOTE}");
    }
    prompt.push_str("Sub-goal checklist (ALL must be executed and verified before calling finish with passed):\n");
    for sg in subgoals {
        let mark = if sg.done { "DONE" } else { "TODO" };
        let _ = writeln!(prompt, "- [{}] #{}: {}", mark, sg.id, sg.description);
    }
    if !cfg.history_context.trim().is_empty()
        && crate::workspace::qa_context_allowed(progress, "conversation")
        && crate::workspace::qa_context_allowed(progress, "qa_source")
    {
        let _ = writeln!(prompt, "Prior chat context: {}", cfg.history_context);
    }
    let _ = writeln!(
        prompt,
        "Synthetic variables: {}",
        ledger.available_prompt_hint()
    );
    if !cfg.db_schema_hint.trim().is_empty() && database_model_context_allowed(progress) {
        let _ = writeln!(
            prompt,
            "Database schema & baseline:\n{}",
            cfg.db_schema_hint
        );
    }
    if !cfg.qa_brief.trim().is_empty()
        && crate::workspace::qa_context_allowed(progress, "qa_source")
    {
        let brief_cap = if turn <= 1 { 3_500 } else { 1_200 };
        let excerpt: String = cfg.qa_brief.chars().take(brief_cap).collect();
        let _ = writeln!(
            prompt,
            "Project capability & blast-radius brief:\n{excerpt}"
        );
    }
    if !history_log.is_empty() {
        let recent: Vec<&String> = history_log.iter().rev().take(10).collect();
        let chronological: Vec<&str> = recent.into_iter().rev().map(String::as_str).collect();
        let _ = writeln!(prompt, "Completed steps:\n- {}", chronological.join("\n- "));
    }
    let _ = writeln!(prompt, "Live DOM observation:\n{dom_json}");
    if targeted_control(cfg.goal) {
        prompt.push_str("Scope: verify the named control and its immediate expected result. Do not submit a form opened by the control, create records, or test connected screens. Resolve ambiguity from the current route and report competing controls if necessary.\n");
    }

    if crate::qa_workflow::requests_conversation(cfg.goal) {
        prompt.push_str("Use the observed composer for the requested interaction. Require a message and expected outcome from the objective or cited requirements before sending. Verify a new reply separately from the user's message.\n");
    }
    if creation_target(cfg.goal).is_some() {
        prompt.push_str("For authorized creation, use {{synthetic_record}} only where the discovered form or documented interaction accepts a distinct test identifier. Verify the resulting record through the application's own presentation and independent persisted state.\n");
    }
    let instruction = include_str!("../prompts/agent/web_actions.md");

    let (_, raw) = crate::workspace::gemini_qa_request(
        &prompt,
        instruction,
        "Waiting for AI planner to plan next live UI scenario actions",
        progress,
    )?;
    match parse_turn_plan(&raw) {
        Ok(plan) => Ok(plan),
        Err(error) => {
            progress.check()?;
            let observation = dom_json.chars().take(1_800).collect::<String>();
            let repair = format!(
                "Return a valid action plan for this turn. Validation error: {error}\nGoal: {}\nPending checks: {}\nCurrent controls (excerpt): {observation}\nDo not execute anything.",
                cfg.goal,
                pending_subgoals_summary(subgoals)
            );
            let (_, corrected) = crate::workspace::gemini_qa_request(
                &repair,
                instruction,
                "Retrying AI planner after invalid action JSON",
                progress,
            )?;
            parse_turn_plan(&corrected)
        }
    }
}

fn parse_turn_plan(raw: &str) -> Result<TurnPlan, String> {
    let cleaned = crate::workspace::extract_json_payload(raw);
    let plan: TurnPlan = serde_json::from_str(cleaned)
        .map_err(|e| format!("Scenario planner returned invalid action JSON: {e}"))?;
    if !(1..=6).contains(&plan.actions.len()) {
        return Err("Scenario planner must return between one and six actions.".into());
    }
    for (index, action) in plan.actions.iter().enumerate() {
        let target = !action.target.trim().is_empty();
        let path = !action.path.trim().is_empty();
        let text = !action.text.trim().is_empty();
        let valid = match action.op.trim().to_ascii_lowercase().as_str() {
            "fill" | "click_button" => target,
            "select" => target && !action.option.trim().is_empty(),
            "click_link" | "navigate" => target || path,
            "wait_text" | "wait_url" => text || path,
            "assert_text" => text,
            "sql_assert" => validate_readonly_sql(&action.query).is_ok(),
            "press_enter" => target,
            "inspect_controls" => plan.actions.len() == 1 && text && action.text.len() <= 120,
            "capture" => true,
            "finish" => {
                index + 1 == plan.actions.len()
                    && matches!(
                        action.outcome.trim().to_ascii_lowercase().as_str(),
                        "passed" | "pass" | "failed" | "inconclusive" | "blocked"
                    )
            }
            _ => false,
        };
        if !valid {
            return Err(format!(
                "Invalid scenario action at position {}.",
                index + 1
            ));
        }
    }
    Ok(plan)
}

fn perform_fill(
    driver: &mut dyn ScenarioDriver,
    action: &PlannedAction,
    value: &str,
    is_secret: bool,
) -> Result<(String, bool), String> {
    let origin = driver.origin().to_owned();
    let script = format!(
        r#"(() => {{
            if (!({})) return {{err: 'wrong origin'}};
            const vis = el => el && getComputedStyle(el).visibility !== 'hidden' && getComputedStyle(el).display !== 'none' && el.getClientRects().length > 0 && el.type !== 'hidden' && !el.matches(':disabled') && !el.readOnly && !el.closest('[inert], [aria-disabled=true]');
            let all = [...document.querySelectorAll('input, textarea')].filter(vis);
            const norm = s => (s || '').trim().toLowerCase().replace(/\s*\*+$/, '').trim();
            const needle = {}.trim().toLowerCase();
            const needleNorm = norm(needle);
            {}
            const lblOf = el => labelFor(el).trim().toLowerCase();
            if ({} || needle.includes('password')) {{
                all = all.filter(n => n.type === 'password');
            }}
            let el = null;
            if (needle.length > 0) {{
                const exactMatch = (n, q) => (n.name||'').toLowerCase() === q || (n.placeholder||'').toLowerCase() === q || lblOf(n) === q || (n.id||'').toLowerCase() === q || norm(lblOf(n)) === needleNorm;
                const partialMatch = (n, q) => (n.name||'').toLowerCase().includes(q) || (n.placeholder||'').toLowerCase().includes(q) || lblOf(n).includes(q) || (n.title||'').toLowerCase().includes(q) || (needleNorm.length > 0 && norm(lblOf(n)).includes(needleNorm));
                const exact = all.filter(n => exactMatch(n, needle));
                const candidates = exact.length > 0 ? exact : all.filter(n => partialMatch(n, needle));
                if (candidates.length > 1) return {{err: 'The input locator matched multiple elements.'}};
                el = candidates[0];
            }}
            if (!el) return {{err: 'Input matching ' + JSON.stringify(needle) + ' was absent or disabled.'}};
            if ({} && (el.type === 'password' || el.autocomplete === 'current-password' ||
                el.form?.querySelector('input[type=password],input[autocomplete=current-password]'))) {{
                return {{err: 'Desktop login fields are reserved for the local session handler.'}};
            }}
            const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
            const setter = Object.getOwnPropertyDescriptor(proto, 'value').set;
            el.focus();
            setter.call(el, {});
            el.dispatchEvent(new Event('input', {{bubbles: true}}));
            el.dispatchEvent(new Event('change', {{bubbles: true}}));
            const context = [el.name,el.placeholder,lblOf(el),el.getAttribute('aria-label'),el.closest('[aria-label]')?.getAttribute('aria-label'),location.pathname,location.hash].join(' ');
            const composer=el.tagName==='TEXTAREA' && [...(el.closest('form') || el.parentElement).querySelectorAll('button')]
                .some(b=>/^send\b/i.test((b.innerText||b.title||b.getAttribute('aria-label')||'').trim()));
            return {{ok: el.name || el.placeholder || labelFor(el) || el.type || 'input', assistant: composer || /\b(assistant|chat|chatbot|copilot)\b/i.test(context)}};
        }})()"#,
        same_loopback_origin_expr(&origin),
        json!(action.target),
        LABEL_FOR_JS,
        json!(is_secret),
        json!(driver.disposable_database()),
        json!(value)
    );
    let out = driver.eval_raw(&script, Duration::from_secs(3))?;
    if let Some(err) = out["err"].as_str() {
        return Err(err.to_owned());
    }
    Ok((
        format!("Filled {}", out["ok"].as_str().unwrap_or("input")),
        out["assistant"] == true,
    ))
}

fn perform_select(
    driver: &mut dyn ScenarioDriver,
    action: &PlannedAction,
    option_needle: &str,
) -> Result<String, String> {
    let origin = driver.origin().to_owned();
    let target = action.target.trim();
    let script = format!(
        r#"(() => {{
            if (!({})) return {{err: 'wrong origin'}};
            const vis = el => el && getComputedStyle(el).visibility !== 'hidden' && el.getClientRects().length > 0 && !el.matches(':disabled') && !el.closest('[inert], [aria-disabled=true]');
            const selects = [...document.querySelectorAll('select')].filter(vis);
            const norm = s => (s || '').trim().toLowerCase().replace(/\s*\*+$/, '').trim();
            const needle = {}.toLowerCase();
            const needleNorm = norm(needle);
            {}
            const lblOf = el => labelFor(el).trim().toLowerCase();
            const matchingSelects = selects.filter(s => needleNorm && [s.id, s.name, lblOf(s)].some(value => norm(value) === needleNorm));
            if (matchingSelects.length > 1) return {{err: 'Ambiguous select dropdown matching ' + JSON.stringify(needle)}};
            const sel = matchingSelects[0];
            if (!sel) return {{err: 'Select dropdown matching ' + JSON.stringify(needle) + ' was absent or disabled.'}};
            const optNeedle = {}.trim().toLowerCase();
            const opts = [...sel.options].filter(o => !o.matches(':disabled'));
            const exactOpts = opts.filter(o => o.value.toLowerCase() === optNeedle || o.text.trim().toLowerCase() === optNeedle);
            if (exactOpts.length > 1) return {{err: 'Ambiguous option ' + JSON.stringify(optNeedle) + ' in select.'}};
            const chosen = exactOpts[0];
            if (!chosen) return {{err: 'Option ' + JSON.stringify(optNeedle) + ' not found in select.'}};
            const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set;
            sel.focus();
            setter.call(sel, chosen.value);
            sel.dispatchEvent(new Event('change', {{bubbles: true}}));
            sel.dispatchEvent(new Event('input', {{bubbles: true}}));
            return {{ok: chosen.text.trim() || chosen.value}};
        }})()"#,
        same_loopback_origin_expr(&origin),
        json!(target),
        LABEL_FOR_JS,
        json!(option_needle)
    );
    let out = driver.eval_raw(&script, Duration::from_secs(3))?;
    if let Some(err) = out["err"].as_str() {
        return Err(err.to_owned());
    }
    Ok(format!(
        "Selected '{}'",
        out["ok"].as_str().unwrap_or(option_needle)
    ))
}

fn perform_click_button(
    driver: &mut dyn ScenarioDriver,
    action: &PlannedAction,
    dispatched: &mut DispatchLedger,
    creation: Option<&Creation>,
) -> Result<(String, bool), String> {
    let origin = driver.origin().to_owned();
    let script = format!(
        r#"(() => {{
            if (!({})) return {{err: 'wrong origin'}};
            const visible = el => getComputedStyle(el).visibility === 'visible' && el.getClientRects().length > 0;
            {}
            {}
            const needle = {}.trim().toLowerCase();
            if (!needle) return {{err: 'A button name is required.'}};
            const matches = [...document.querySelectorAll({})]
                .filter(el => visible(el) && buttonName(el).toLowerCase() === needle);
            if (matches.length !== 1) return {{err: 'Expected one visible button named ' + JSON.stringify(needle) + '; found ' + matches.length + '.'}};
            const el = matches[0];
            if (el.matches(':disabled') || el.closest('[inert], [aria-disabled=true]')) return {{err: 'The button is disabled.'}};
            el.scrollIntoView({{block: 'center', behavior: 'instant'}});
            const r = el.getBoundingClientRect();
            const x = r.x + r.width / 2, y = r.y + r.height / 2;
            const hit = document.elementFromPoint(x, y);
            if (!hit || !el.contains(hit)) return {{err: 'Button ' + JSON.stringify(buttonName(el)) +
                ' was obscured by ' + (hit?.closest('dialog,[role=dialog],[aria-modal=true]')?.tagName
                    || hit?.tagName || 'the viewport') + '.'}};
            const marker = {};
            let container = el.form || el.closest('form,[role=form]') || el.parentElement;
            if (!container.querySelector('input,textarea')) {{
                const group=container.parentElement;
                if (group && group.querySelectorAll('textarea').length===1 && group.querySelectorAll('button').length===1)
                    container=group;
            }}
            const bound = !!marker && [...container.querySelectorAll('input,textarea')].some(field =>
                visible(field) && field.value.includes(marker));
            return {{x, y, bound, width: r.width, height: r.height, label: buttonName(el), path: location.pathname}};
        }})()"#,
        same_loopback_origin_expr(&origin),
        LABEL_FOR_JS,
        BUTTON_NAME_JS,
        json!(action.target),
        json!(BUTTONS),
        json!(creation.map(|check| &check.marker))
    );
    let point = stable_click_point(driver, &script)?;
    let (Some(x), Some(y)) = (point["x"].as_f64(), point["y"].as_f64()) else {
        return Err("Button coordinates were unavailable.".into());
    };
    let label = point["label"]
        .as_str()
        .ok_or("Button name was unavailable.")?;
    let path = point["path"]
        .as_str()
        .ok_or("Button page was unavailable.")?;
    driver.progress().check()?;
    dispatch_once(
        dispatched,
        (path.into(), format!("click:{}", label.to_ascii_lowercase())),
        || driver.click_point(x, y),
    )?;
    Ok((label.into(), point["bound"] == true))
}

fn stable_click_point(driver: &mut dyn ScenarioDriver, script: &str) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut prior = Value::Null;
    loop {
        driver.progress().check()?;
        let point = driver.eval_raw(script, Duration::from_millis(500))?;
        if point["x"].is_number() && point["y"].is_number() && point == prior {
            return Ok(point);
        }
        if Instant::now() >= deadline {
            return Err(point["err"]
                .as_str()
                .unwrap_or("The target did not become stable and actionable.")
                .into());
        }
        prior = point;
        thread::sleep(Duration::from_millis(50));
    }
}

fn perform_navigate(
    driver: &mut dyn ScenarioDriver,
    action: &PlannedAction,
    dispatched: &mut DispatchLedger,
) -> Result<String, String> {
    let origin = driver.origin().to_owned();
    let needle = if action.path.trim().is_empty() {
        action.target.trim()
    } else {
        action.path.trim()
    };
    let script = format!(
        r#"(() => {{
            if (!({})) return {{err: 'wrong origin'}};
            const needle = {};
            if (!needle.length) return {{err: 'A link name or path is required.'}};
            {}
            const name = el => (labelFor(el) || el.innerText).trim();
            const links = [...document.querySelectorAll('a[href]')].filter(el =>
                getComputedStyle(el).visibility === 'visible' && el.getClientRects().length > 0
                && !el.closest('[inert], [aria-disabled=true]') && (!el.target || el.target === '_self')
                && !el.hasAttribute('download') && el.origin === location.origin
                && (el.getAttribute('href') === needle || name(el).toLowerCase() === needle.toLowerCase()));
            if (links.length !== 1) return {{err: 'The pinned page did not have one matching actionable link.'}};
            const el = links[0];
            el.scrollIntoView({{block: 'center', behavior: 'instant'}});
            const r = el.getBoundingClientRect();
            const x = r.x + r.width / 2, y = r.y + r.height / 2;
            const hit = document.elementFromPoint(x, y);
            if (!hit || !el.contains(hit)) return {{err: 'The matching link was obstructed by ' +
                (hit?.closest('dialog,[role=dialog],[aria-modal=true]')?.tagName
                    || hit?.tagName || 'the viewport') + '.'}};
            return {{x, y, width: r.width, height: r.height, label: name(el), path: location.pathname, href: el.href}};
        }})()"#,
        same_loopback_origin_expr(&origin),
        json!(needle),
        LABEL_FOR_JS
    );
    let point = stable_click_point(driver, &script)?;
    let (Some(x), Some(y), Some(path), Some(href)) = (
        point["x"].as_f64(),
        point["y"].as_f64(),
        point["path"].as_str(),
        point["href"].as_str(),
    ) else {
        return Err("The link coordinates and destination were unavailable.".into());
    };
    driver.progress().check()?;
    let key = (path.into(), format!("link:{href}"));
    dispatch_once(dispatched, key.clone(), || driver.click_point(x, y))?;
    // Release only acknowledged navigation to a different verified same-origin page.
    let arrived = driver.eval_raw(
        &format!(
            "location.href === {} && location.pathname !== {}",
            json!(href),
            json!(path)
        ),
        Duration::from_millis(500),
    );
    if arrived == Ok(Value::Bool(true)) {
        dispatched.remove(&key);
    }
    Ok(format!(
        "Activated link '{}'",
        point["label"].as_str().unwrap_or(needle)
    ))
}

fn perform_press_enter(
    driver: &mut dyn ScenarioDriver,
    action: &PlannedAction,
    creation: Option<&Creation>,
) -> Result<(String, bool), String> {
    let focus_script = format!(
        r#"(() => {{
                if (!location.href.startsWith({})) return false;
                const needle = {}.trim().toLowerCase();
                {}
                const active = document.activeElement;
                const fields = [...document.querySelectorAll('input:not([type=hidden]), textarea')].filter(el => el.getClientRects().length && !el.matches(':disabled') && !el.readOnly && !el.closest('[inert]'));
                if (!needle) return fields.includes(active);
                const matches = fields.filter(el => [el.name, el.placeholder, el.id, labelFor(el)].some(label => label?.trim().toLowerCase() === needle));
                if (matches.length !== 1) return false;
                matches[0].focus();
                return document.activeElement === matches[0];
            }})()"#,
        same_loopback_origin_expr(driver.origin()),
        json!(action.target),
        LABEL_FOR_JS
    );
    if driver.eval_raw(&focus_script, Duration::from_secs(2))? != true {
        return Err("Enter requires a unique, focused editable field in the pinned page.".into());
    }
    driver.progress().check()?;
    let bound = if let Some(check) = creation {
        driver.eval_raw(
            &format!(
                "location.href.startsWith({}) && document.activeElement?.value?.includes({})",
                same_loopback_origin_expr(driver.origin()),
                json!(check.marker)
            ),
            Duration::from_secs(1),
        )? == true
    } else {
        false
    };
    driver.press_enter_key()?;
    Ok(("Pressed Enter".into(), bound))
}

fn perform_wait(
    driver: &mut dyn ScenarioDriver,
    needle: &str,
    is_url: bool,
    timeout: Duration,
) -> Result<String, String> {
    let origin = driver.origin().to_owned();
    let deadline = Instant::now() + timeout;
    let needle_lower = needle.trim().to_lowercase();
    while Instant::now() < deadline {
        driver.progress().check()?;
        let expr = if is_url {
            format!(
                "({}) && location.pathname === {}",
                same_loopback_origin_expr(&origin),
                json!(needle.trim())
            )
        } else {
            format!(
                r#"(() => {{
                    if (!({})) return false;
                    const q = {};
                    if ((document.body?.innerText || '').toLowerCase().includes(q)) return true;
                    const vis = el => el && getComputedStyle(el).visibility !== 'hidden' && getComputedStyle(el).display !== 'none' && el.getClientRects().length > 0;
                    return [...document.querySelectorAll('button, [role=button], a, input, textarea, select, [aria-label], [title]')].some(el => vis(el) && [el.innerText, el.getAttribute('aria-label'), el.title, el.placeholder].some(v => (v || '').toLowerCase().includes(q)));
                }})()"#,
                same_loopback_origin_expr(&origin),
                json!(needle_lower)
            )
        };
        if driver.eval_raw(&expr, Duration::from_secs(2))? == true {
            return Ok(if is_url {
                format!("URL matched '{needle}'")
            } else {
                format!("Observed expected text '{needle}'")
            });
        }
        thread::sleep(Duration::from_millis(150));
    }
    Err(format!(
        "Timed out waiting for {} '{needle}'.",
        if is_url { "route" } else { "text" }
    ))
}

fn perform_assert_text(
    driver: &mut dyn ScenarioDriver,
    needle: &str,
    absent: bool,
) -> Result<String, String> {
    let origin = driver.origin().to_owned();
    let expr = format!(
        "({}) ? ((document.body?.innerText || '').toLowerCase().includes({})) : null",
        same_loopback_origin_expr(&origin),
        json!(needle.trim().to_ascii_lowercase())
    );
    let mut observe = || {
        driver.progress().check()?;
        driver
            .eval_raw(&expr, Duration::from_secs(2))?
            .as_bool()
            .ok_or_else(|| {
                "The expected text could not be checked in the pinned browser target.".to_owned()
            })
    };
    let mut found = observe()?;
    if !absent && !found {
        let settle_deadline = Instant::now() + Duration::from_millis(1_500);
        while Instant::now() < settle_deadline {
            thread::sleep(Duration::from_millis(150));
            if observe()? {
                found = true;
                break;
            }
        }
    }
    if absent {
        if found {
            return Err(format!("Text '{needle}' was unexpectedly present on page."));
        }
        Ok(format!("Confirmed '{needle}' is absent from the page."))
    } else {
        if !found {
            return Err(format!(
                "Expected text '{needle}' was not visible on the page."
            ));
        }
        Ok(format!("Confirmed visible text '{needle}'."))
    }
}

fn perform_sql_assert(
    driver: &mut dyn ScenarioDriver,
    action: &PlannedAction,
    ledger: &VariableLedger,
) -> Result<String, String> {
    let resolved_query = ledger.resolve(&action.query);
    validate_readonly_sql(&resolved_query)?;
    let observed = driver.query_readonly_sql(&resolved_query)?;
    if let Some(expected) = action.expect_exact.as_deref() {
        let exp_resolved = ledger.resolve(expected);
        if observed.trim() != exp_resolved.trim() {
            return Err(format!(
                "Read-only SQL returned '{}', expected '{}'.",
                observed.trim(),
                exp_resolved.trim()
            ));
        }
    } else if action.expect_non_empty && observed.trim().is_empty() {
        return Err("Read-only SQL assertion returned zero rows.".into());
    }
    Ok(format!("Read-only SQL verified: {}", observed.trim()))
}

fn safe_capture(
    driver: &mut dyn ScenarioDriver,
    evidence_dir: &Path,
    name: &str,
    artifacts: &mut Vec<PathBuf>,
) -> Result<String, String> {
    let origin = driver.origin().to_owned();
    let pw_filled = driver.eval_raw(
        &format!(
            "location.href.startsWith({}) && [...document.querySelectorAll('input[type=password]')].some(e => !!e.value)",
            same_loopback_origin_expr(&origin)
        ),
        Duration::from_secs(2),
    )? == true;
    if pw_filled {
        return Err("password field currently contains input".into());
    }
    driver.capture_png(evidence_dir, name, artifacts)?;
    Ok(format!("Captured screenshot '{name}'"))
}

fn case(title: &str, status: &str, detail: &str) -> Value {
    let mut item = json!({"step_id": title, "status": status, "detail": detail});
    if status == "observed" {
        item["kind"] = json!("supporting");
    }
    item
}

#[cfg(test)]
pub(crate) fn exercise_reply(driver: &mut dyn ScenarioDriver) -> Result<(), String> {
    let ledger = VariableLedger::new("test243", None, None);
    let answer = ledger.resolve("{{synthetic_record}}");
    let question = format!("Reply with only this code: {answer}");
    assert!(!read_requested_text(driver, &answer)?);
    let fill = serde_json::from_value(json!({"op":"fill","target":"Chat message"})).unwrap();
    let (_, assistant) = perform_fill(driver, &fill, &question, false)?;
    assert!(assistant);
    let send = serde_json::from_value(json!({"op":"click_button","target":"Send"})).unwrap();
    let check = Creation::prepare(
        driver,
        "login and create an order using the ai assistant",
        &ledger,
    )
    .unwrap();
    let (_, bound) = perform_click_button(driver, &send, &mut DispatchLedger::new(), Some(&check))?;
    assert!(bound);
    assert!(fresh_reply(driver, &question, &answer)?);
    // Separate synthetic order request. The fixture forwards it to the native form.
    let order = format!("Create order for {}", check.marker);
    assert!(perform_fill(driver, &fill, &order, false)?.1);
    let mut attempts = DispatchLedger::new();
    assert!(perform_click_button(driver, &send, &mut attempts, Some(&check))?.1);
    assert!(perform_click_button(driver, &send, &mut attempts, Some(&check)).is_err());
    assert!(observe_requested_text(driver, "saved:ord-001")?);
    Ok(())
}

#[cfg(test)]
pub(crate) fn exercise_creation(driver: &mut dyn ScenarioDriver) -> Result<(), String> {
    let ledger = VariableLedger::new("fixture123", None, None);
    let mut check = Creation::prepare(
        driver,
        "check can create the inventory item using ai assistant",
        &ledger,
    )
    .unwrap();
    let mut results = Vec::new();
    assert_eq!(check.verify(driver, &mut results)?.0, "inconclusive");
    let fill = serde_json::from_value(json!({"op":"fill","target":"AI assistant"})).unwrap();
    let (_, assistant) = perform_fill(driver, &fill, &check.marker, false)?;
    assert!(assistant);
    check.entered = assistant;
    let send = serde_json::from_value(json!({"op":"click_button","target":"Send"})).unwrap();
    let (_, bound) = perform_click_button(driver, &send, &mut DispatchLedger::new(), Some(&check))?;
    assert!(bound);
    check.submitted = bound;
    let until = Instant::now() + Duration::from_secs(5);
    while !check.visible(driver).unwrap_or(false) {
        if Instant::now() >= until {
            return Err("Synthetic row never appeared".into());
        }
        thread::sleep(Duration::from_millis(100));
    }
    let outcome = check.verify(driver, &mut results)?;
    assert_eq!(outcome.0, "passed", "{outcome:?}");
    assert_eq!(results[0]["kind"], "db");
    check.absent = false;
    assert_eq!(check.verify(driver, &mut results)?.0, "inconclusive");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_keeps_synthetic_login_out_of_plans() {
        let mut ledger = VariableLedger::new("123", None, None);
        ledger.reserve_login_for_driver();
        assert!(!ledger.available_prompt_hint().contains("password"));
        assert_eq!(ledger.resolve("{{synthetic_user}}"), "{{synthetic_user}}");
        for action in [
            json!({"op":"click_button","target":"Logout"}),
            json!({"op":"navigate","path":"/sign-out"}),
            json!({"op":"fill","target":"username","value":"{{synthetic_user}}"}),
        ] {
            assert!(conflicts_with_session(
                &serde_json::from_value(action).unwrap(),
                false
            ));
        }
        let send = serde_json::from_value(json!({"op":"click_button","target":"Send"})).unwrap();
        assert!(!conflicts_with_session(&send, false));
    }

    #[test]
    fn creation_is_bound_to_one_entity_and_requested_channel() {
        assert_eq!(
            creation_target("check can create the inventory item using ai assistant"),
            Some(("inventoryitem".into(), true))
        );
        assert_eq!(
            creation_target("create a customer"),
            Some(("customer".into(), false))
        );
        assert_eq!(
            creation_target("login and create an order using the ai assistant"),
            Some(("order".into(), true))
        );
        assert_eq!(
            creation_target("login and do not create an order using the ai assistant"),
            None
        );
        assert_eq!(
            creation_target("login and check if the AI assistant can create an order"),
            Some(("order".into(), true))
        );
        assert_eq!(
            creation_target("do not let the assistant create an order"),
            None
        );
        assert_eq!(creation_target("create a customer and delete"), None);
        assert_eq!(creation_target("do not create a customer"), None);
        assert!(
            parse_subgoal_list(r#"[{"id":1,"description":"one"},{"id":1,"description":"two"}]"#)
                .is_none()
        );
    }

    #[test]
    fn f06_failed_cleanup_blocks_pass_and_preserves_failure() {
        let pass_bad_cleanup = vec![
            json!({"step_id": "primary", "status": "passed"}),
            json!({"step_id": "cleanup", "kind": "cleanup", "status": "blocked"}),
        ];
        assert_ne!(aggregate_runtime_status(&pass_bad_cleanup), "passed");

        let fail_bad_cleanup = vec![
            json!({"step_id": "primary", "status": "failed"}),
            json!({"step_id": "cleanup", "kind": "cleanup", "status": "blocked"}),
        ];
        assert_eq!(aggregate_runtime_status(&fail_bad_cleanup), "failed");
    }

    #[test]
    fn variable_ledger_generates_unique_synthetic_emails_per_run_id() {
        let a = VariableLedger::new("universal-chrome-1797580000000-1234-0", None, None);
        let b = VariableLedger::new("universal-chrome-1797580000100-1234-1", None, None);
        assert_ne!(
            a.resolve("{{synthetic_email}}"),
            b.resolve("{{synthetic_email}}")
        );
    }

    #[test]
    fn variable_ledger_registers_multi_role_accounts_and_redacts_passwords() {
        let mut ledger = VariableLedger::new("seed12", None, None);
        ledger.register_role_accounts(&[
            crate::run_progress::TestAccount {
                role: "Doctor".into(),
                username: "nimal@medicare.com".into(),
                password: "doc_secret_123".into(),
            },
            crate::run_progress::TestAccount {
                role: "Patient".into(),
                username: "kasun@medicare.com".into(),
                password: "pat_secret_456".into(),
            },
        ]);
        assert_eq!(ledger.resolve("{{doctor_email}}"), "nimal@medicare.com");
        assert_eq!(ledger.resolve("{{doctor_password}}"), "doc_secret_123");
        assert_eq!(ledger.resolve("{{patient_email}}"), "kasun@medicare.com");
        assert_eq!(ledger.resolve("{{patient_password}}"), "pat_secret_456");
        let redacted = ledger.redact("doc_secret_123 and pat_secret_456");
        assert!(!redacted.contains("doc_secret_123"));
        assert!(!redacted.contains("pat_secret_456"));
        let hints = ledger.available_prompt_hint();
        assert!(hints.contains("{{doctor_email}}"));
        assert!(hints.contains("{{doctor_password}}"));
        assert!(!hints.contains("doc_secret_123"));
    }

    #[test]
    fn variable_ledger_substitutes_and_redacts_secrets() {
        let ledger = VariableLedger::new("179627-99-42", Some("qa-admin"), Some("TopSecret!99"));
        let filled = ledger.resolve("user={{synthetic_user}} pass={{synthetic_password}}");
        let password = &ledger.values["synthetic_password"];
        assert!(filled.contains(&ledger.values["synthetic_user"]));
        assert!(filled.contains(password));
        assert!(!filled.contains("{{"));
        let redacted = ledger.redact(&format!("admin=TopSecret!99 store={filled}"));
        assert!(!redacted.contains("TopSecret!99"));
        assert!(!redacted.contains(password));
        assert!(redacted.contains("[REDACTED]"));
    }

    #[test]
    fn parse_turn_plan_accepts_fenced_json_and_select_actions() {
        let raw = r#"```json
{"milestone":"Create store user","actions":[{"op":"fill","target":"username","value":"{{synthetic_user}}"},{"op":"select","target":"role","option":"Store"},{"op":"click_button","target":"Create User Account"}]}
```"#;
        let plan = parse_turn_plan(raw).unwrap();
        assert_eq!(plan.milestone, "Create store user");
        assert_eq!(plan.actions.len(), 3);
        assert_eq!(plan.actions[1].op, "select");
        assert_eq!(plan.actions[1].option, "Store");
    }

    #[test]
    fn scenario_reply_requires_actions_before_execution() {
        for reply in [
            "I would click the button.",
            "{}",
            r#"{"actions":[]}"#,
            r#"{"actions":[{"op":"click_button","target":"Next"},{"op":"click_button"}]}"#,
            r#"{"actions":[{"op":"finish","outcome":"passed"},{"op":"capture"}]}"#,
            r#"{"actions":[{"op":"sql_assert","query":"DELETE FROM orders"}]}"#,
        ] {
            assert!(parse_turn_plan(reply).is_err(), "{reply}");
        }
    }

    #[test]
    fn uncertain_dispatch_cannot_repeat_even_when_driver_did_not_acknowledge() {
        let mut ledger = DispatchLedger::new();
        let key = ("/form".into(), "click:submit".into());
        let mut application_writes = 0;
        let first = dispatch_once(&mut ledger, key.clone(), || {
            application_writes += 1;
            Err::<(), _>("lost response after dispatch".into())
        });
        assert!(first.is_err());
        let second = dispatch_once(&mut ledger, key, || {
            application_writes += 1;
            Ok(())
        });
        assert!(second.unwrap_err().contains("may have reached"));
        assert_eq!(application_writes, 1);
    }

    struct DummyDriver;
    impl ScenarioDriver for DummyDriver {
        fn origin(&self) -> &str {
            "http://127.0.0.1:4173/"
        }
        fn progress(&self) -> &RunProgress {
            unreachable!()
        }
        fn eval_raw(&mut self, _: &str, _: Duration) -> Result<Value, String> {
            Ok(Value::Null)
        }
        fn click_point(&mut self, _: f64, _: f64) -> Result<(), String> {
            Ok(())
        }
        fn press_enter_key(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn capture_png(&mut self, _: &Path, _: &str, _: &mut Vec<PathBuf>) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn sql_assert_rejects_mutating_statements_fail_closed() {
        let mut driver = DummyDriver;
        let ledger = VariableLedger::new("run-1", None, None);
        let bad = PlannedAction {
            op: "sql_assert".into(),
            target: String::new(),
            value: String::new(),
            option: String::new(),
            path: String::new(),
            text: String::new(),
            absent: false,
            timeout_ms: None,
            title: "Drop check".into(),
            query: "DELETE FROM dbo.Users".into(),
            expect_non_empty: false,
            expect_exact: None,
            name: String::new(),
            outcome: String::new(),
            detail: String::new(),
        };
        let err = perform_sql_assert(&mut driver, &bad, &ledger).unwrap_err();
        assert!(err.contains("SELECT"));
    }

    #[test]
    fn subgoal_decomposition_and_pending_guard_track_compound_goals() {
        let parsed = parse_subgoal_list(
            r#"```json
[{"id":1,"description":"Create store_user as admin"},{"id":2,"description":"Login as store_user"},{"id":3,"description":"Place order as store_user"}]
```"#,
        )
        .unwrap();
        assert_eq!(parsed.len(), 3);
        assert!(pending_subgoals_summary(&parsed).contains("#2 (Login as store_user)"));

        let mut list = fallback_subgoals_from_goal(
            "create the user as the store_user using the admin account and make order using the store_user",
        );
        assert_eq!(list.len(), 2);
        list[0].done = true;
        let rem = pending_subgoals_summary(&list);
        assert!(!rem.contains("#1"));
        assert!(rem.contains("#2 (make order using the store_user)"));
        assert!(!rem.contains("#3"));

        let turn = parse_turn_plan(
            "<think>checking</think>Sure, here is the next step:\n```json\n{\"milestone\":\"Open users\",\"completed_subgoal_ids\":[],\"actions\":[{\"op\":\"click_link\",\"target\":\"/users\"}]}\n```\nHope that helps!",
        )
        .expect("wrapped turn plan");
        assert_eq!(turn.milestone, "Open users");
        assert_eq!(turn.actions.len(), 1);
        assert_eq!(turn.actions[0].op, "click_link");
    }

    #[test]
    fn fill_and_wait_scripts_match_observed_accessible_names() {
        struct RecordingDriver {
            scripts: Vec<String>,
            reply: Value,
        }
        impl ScenarioDriver for RecordingDriver {
            fn origin(&self) -> &str {
                "http://127.0.0.1:4173/"
            }
            fn progress(&self) -> &RunProgress {
                static PROGRESS: std::sync::OnceLock<RunProgress> = std::sync::OnceLock::new();
                PROGRESS.get_or_init(RunProgress::default)
            }
            fn eval_raw(&mut self, expr: &str, _: Duration) -> Result<Value, String> {
                self.scripts.push(expr.to_owned());
                Ok(self.reply.clone())
            }
            fn click_point(&mut self, _: f64, _: f64) -> Result<(), String> {
                Ok(())
            }
            fn press_enter_key(&mut self) -> Result<(), String> {
                Ok(())
            }
            fn capture_png(
                &mut self,
                _: &Path,
                _: &str,
                _: &mut Vec<PathBuf>,
            ) -> Result<(), String> {
                Ok(())
            }
        }

        let mut fill_driver = RecordingDriver {
            scripts: Vec::new(),
            reply: json!({"ok": "customerName"}),
        };
        let fill_action = PlannedAction {
            op: "fill".into(),
            target: "customer full name *".into(),
            value: "Test".into(),
            option: String::new(),
            path: String::new(),
            text: String::new(),
            absent: false,
            timeout_ms: None,
            title: String::new(),
            query: String::new(),
            expect_non_empty: false,
            expect_exact: None,
            name: String::new(),
            outcome: String::new(),
            detail: String::new(),
        };
        assert_eq!(
            perform_fill(&mut fill_driver, &fill_action, "Test", false)
                .unwrap()
                .0,
            "Filled customerName"
        );
        assert!(fill_driver.scripts[0].contains("getAttribute('aria-labelledby')"));
        assert!(fill_driver.scripts[0].contains("replace(/\\s*\\*+$/, '')"));

        let mut wait_driver = RecordingDriver {
            scripts: Vec::new(),
            reply: json!(true),
        };
        assert!(
            perform_wait(
                &mut wait_driver,
                "Send instruction",
                false,
                Duration::from_millis(500)
            )
            .is_ok()
        );
        assert!(wait_driver.scripts[0].contains("getAttribute('aria-label')"));
        assert!(wait_driver.scripts[0].contains("el.title"));
    }

    #[test]
    fn label_for_js_includes_sibling_label_and_select_option_fallbacks() {
        #[derive(Default)]
        struct RecordingDriver {
            scripts: Vec<String>,
            reply: Value,
        }
        impl ScenarioDriver for RecordingDriver {
            fn origin(&self) -> &str {
                "http://127.0.0.1:4173/"
            }
            fn progress(&self) -> &RunProgress {
                static PROGRESS: std::sync::OnceLock<RunProgress> = std::sync::OnceLock::new();
                PROGRESS.get_or_init(RunProgress::default)
            }
            fn eval_raw(&mut self, expr: &str, _: Duration) -> Result<Value, String> {
                self.scripts.push(expr.to_owned());
                Ok(self.reply.clone())
            }
            fn click_point(&mut self, _: f64, _: f64) -> Result<(), String> {
                Ok(())
            }
            fn press_enter_key(&mut self) -> Result<(), String> {
                Ok(())
            }
            fn capture_png(
                &mut self,
                _: &Path,
                _: &str,
                _: &mut Vec<PathBuf>,
            ) -> Result<(), String> {
                Ok(())
            }
        }

        let mut observe_driver = RecordingDriver {
            scripts: Vec::new(),
            reply: json!({"pathname": "/patient/appointments"}),
        };
        assert!(observe_dom(&mut observe_driver).is_ok());

        let mut fill_driver = RecordingDriver {
            scripts: Vec::new(),
            reply: json!({"ok": "Date"}),
        };
        let fill_action = PlannedAction {
            op: "fill".into(),
            target: "Date".into(),
            value: "2026-12-20".into(),
            option: String::new(),
            path: String::new(),
            text: String::new(),
            absent: false,
            timeout_ms: None,
            title: String::new(),
            query: String::new(),
            expect_non_empty: false,
            expect_exact: None,
            name: String::new(),
            outcome: String::new(),
            detail: String::new(),
        };
        assert_eq!(
            perform_fill(&mut fill_driver, &fill_action, "2026-12-20", false)
                .unwrap()
                .0,
            "Filled Date"
        );

        let mut select_driver = RecordingDriver {
            scripts: Vec::new(),
            reply: json!({"ok": "Dr. Smith"}),
        };
        let select_action = PlannedAction {
            op: "select".into(),
            target: "Doctor & Specialty".into(),
            value: String::new(),
            option: "Dr. Smith".into(),
            path: String::new(),
            text: String::new(),
            absent: false,
            timeout_ms: None,
            title: String::new(),
            query: String::new(),
            expect_non_empty: false,
            expect_exact: None,
            name: String::new(),
            outcome: String::new(),
            detail: String::new(),
        };
        assert_eq!(
            perform_select(&mut select_driver, &select_action, "Dr. Smith").unwrap(),
            "Selected 'Dr. Smith'"
        );

        for script in [
            &observe_driver.scripts[0],
            &fill_driver.scripts[0],
            &select_driver.scripts[0],
        ] {
            assert!(script.contains("previousElementSibling?.tagName === 'LABEL'"));
            assert!(script.contains("el.tagName === 'SELECT' && el.options?.length > 0"));
        }
        assert!(fill_driver.scripts[0].contains("el.placeholder || labelFor(el) || el.type"));
    }
}
