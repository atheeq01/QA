use serde::Serialize;
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

#[derive(Clone, Serialize)]
pub struct SequencedEvent {
    pub sequence: u64,
    #[serde(flatten)]
    pub event: RunEvent,
}

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunEvent {
    Phase {
        label: &'static str,
    },
    ToolStarted {
        tool: String,
    },
    ToolFinished {
        call: u64,
        outcome: ToolOutcome,
        duration_ms: u64,
    },
    Finished {
        cancelled: bool,
    },
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutcome {
    Completed,
    InvalidArguments,
    Error,
    Cancelled,
}

#[derive(Clone, Default, Serialize)]
pub struct ProgressSnapshot {
    pub revision: u64,
    pub awaiting_login: bool,
    pub saved_login_available: bool,
    pub account_setup: Option<&'static str>,
    pub elapsed_ms: u64,
    pub cancelled: bool,
    pub workspace_id: Option<String>,
    pub turn_sequence: Option<i64>,
    pub phases: Vec<&'static str>,
    pub plan: Vec<&'static str>,
    pub files_done: Option<usize>,
    pub files_total: Option<usize>,
    pub model_requests: u32,
    pub usage_reports: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub events: Vec<SequencedEvent>,
    pub message_preview: Option<String>,
    #[serde(skip)]
    sequence: u64,
}

impl ProgressSnapshot {
    fn record(&mut self, event: RunEvent) -> u64 {
        self.revision += 1;
        self.sequence += 1;
        if self.events.len() == 64 {
            self.events.remove(0);
        }
        self.events.push(SequencedEvent {
            sequence: self.sequence,
            event,
        });
        self.sequence
    }
}

type ProgressListener = Box<dyn Fn(ProgressSnapshot) + Send + Sync>;

struct LoginPrompt {
    reply: std::sync::mpsc::Sender<(String, String)>,
    slot: Option<String>,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct TestAccount {
    #[serde(default)]
    pub role: String,
    pub username: String,
    pub password: String,
}

pub struct RunProgress {
    dependency_prompt: OnceLock<fn(&str) -> bool>,
    pub(crate) prepared_qa: Mutex<Option<crate::universal_qa::PreparedQa>>,
    started_at: Instant,
    cancelled: AtomicBool,
    local_qa: AtomicBool,
    test_login: Mutex<Option<(String, String)>>,
    test_accounts: Mutex<Vec<TestAccount>>,
    login_reply: Mutex<Option<LoginPrompt>>,
    stream_messages: AtomicBool,
    deadline: OnceLock<Instant>,
    provider_conversation: OnceLock<String>,
    qa_provider: OnceLock<Result<crate::agent::provider::ProviderConfig, String>>,
    qa_provider_session: OnceLock<String>,
    qa_model_budget: OnceLock<u32>,
    navigation: OnceLock<Vec<crate::dynamic_runner::NavigationExpectation>>,
    snapshot: Mutex<ProgressSnapshot>,
    listener: Option<ProgressListener>,
}

impl Default for RunProgress {
    fn default() -> Self {
        Self {
            dependency_prompt: OnceLock::new(),
            prepared_qa: Mutex::new(None),
            started_at: Instant::now(),
            cancelled: AtomicBool::new(false),
            local_qa: AtomicBool::new(false),
            test_login: Mutex::new(None),
            test_accounts: Mutex::new(Vec::new()),
            login_reply: Mutex::new(None),
            stream_messages: AtomicBool::new(false),
            deadline: OnceLock::new(),
            provider_conversation: OnceLock::new(),
            qa_provider: OnceLock::new(),
            qa_provider_session: OnceLock::new(),
            qa_model_budget: OnceLock::new(),
            navigation: OnceLock::new(),
            snapshot: Mutex::new(ProgressSnapshot::default()),
            listener: None,
        }
    }
}

impl RunProgress {
    /// Only a local Studio host can offer an install. MCP arguments cannot grant permission.
    pub fn set_dependency_prompt(&self, prompt: fn(&str) -> bool) {
        let _ = self.dependency_prompt.set(prompt);
    }

    pub(crate) fn dependency_prompt(&self) -> Option<fn(&str) -> bool> {
        self.dependency_prompt.get().copied()
    }

    /// Local IPC only. Never include these values in snapshots, prompts or events.
    pub fn set_test_login(&self, username: String, password: String) -> Result<(), String> {
        Self::validate_login(&username, &password)?;
        *self
            .test_login
            .lock()
            .map_err(|_| "Test login unavailable.")? = Some((username, password));
        Ok(())
    }

    /// Local IPC only. Never include these values in snapshots, prompts or events.
    pub fn set_test_accounts(&self, accounts: Vec<TestAccount>) -> Result<(), String> {
        if accounts.len() > 8 {
            return Err("At most 8 test accounts are allowed per run.".into());
        }
        for acc in &accounts {
            let role = acc.role.trim();
            if role.len() > 48 || role.chars().any(char::is_control) {
                return Err("Each test account role must be at most 48 characters.".into());
            }
            Self::validate_login(&acc.username, &acc.password)?;
        }
        *self
            .test_accounts
            .lock()
            .map_err(|_| "Test accounts unavailable.")? = accounts;
        Ok(())
    }

    pub(crate) fn clone_test_accounts(&self) -> Vec<TestAccount> {
        self.test_accounts
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    fn validate_login(username: &str, password: &str) -> Result<(), String> {
        if username.trim().is_empty()
            || password.is_empty()
            || username.len() > 256
            || password.len() > 512
            || username
                .chars()
                .chain(password.chars())
                .any(char::is_control)
        {
            return Err("Invalid test login.".into());
        }
        Ok(())
    }

    pub fn answer_login(
        &self,
        workspace: &str,
        sequence: i64,
        username: String,
        password: String,
    ) -> Result<(), String> {
        self.answer_login_prompt(workspace, sequence, Some((username, password)))
    }

    pub fn answer_saved_login(&self, workspace: &str, sequence: i64) -> Result<(), String> {
        self.answer_login_prompt(workspace, sequence, None)
    }

    fn answer_login_prompt(
        &self,
        workspace: &str,
        sequence: i64,
        entered: Option<(String, String)>,
    ) -> Result<(), String> {
        self.check()?;
        let snapshot = self.snapshot();
        if !snapshot.awaiting_login
            || snapshot.workspace_id.as_deref() != Some(workspace)
            || snapshot.turn_sequence != Some(sequence)
        {
            return Err("This test is no longer waiting for a login.".into());
        }
        let mut pending = self
            .login_reply
            .lock()
            .map_err(|_| "Login request unavailable.")?;
        let prompt = pending.as_ref().ok_or("Login request already answered.")?;
        let login = match entered {
            Some(login) => {
                Self::validate_login(&login.0, &login.1)?;
                if let Some(slot) = &prompt.slot {
                    let value = serde_json::to_string(&login)
                        .map_err(|_| "Could not encode the private test login.")?;
                    crate::connectors::save_secret_slot(slot, &value)
                        .map_err(|_| "Could not save the test login securely for this page.")?;
                }
                login
            }
            None => prompt
                .slot
                .as_deref()
                .and_then(Self::saved_login)
                .ok_or("No saved test login is available. Enter the current credentials.")?,
        };
        pending
            .take()
            .ok_or("Login request already answered.")?
            .reply
            .send(login)
            .map_err(|_| "Login request expired.".into())
    }

    fn saved_login(slot: &str) -> Option<(String, String)> {
        let stored = crate::connectors::load_secret_slot(slot).ok()??;
        let login: (String, String) = serde_json::from_str(&stored).ok()?;
        Self::validate_login(&login.0, &login.1).ok()?;
        Some(login)
    }

    #[cfg(test)]
    pub(crate) fn request_login(&self) -> Result<(String, String), String> {
        self.request_login_while(|| Ok(true))?
            .ok_or_else(|| "The login screen changed.".into())
    }

    pub(crate) fn request_login_while(
        &self,
        still_login: impl FnMut() -> Result<bool, String>,
    ) -> Result<Option<(String, String)>, String> {
        self.request_scoped_login(None, still_login)
    }

    pub(crate) fn request_web_login(
        &self,
        page: &str,
        still_login: impl FnMut() -> Result<bool, String>,
    ) -> Result<Option<(String, String)>, String> {
        self.request_scoped_login(cfg!(windows).then_some(page), still_login)
    }

    fn request_scoped_login(
        &self,
        page: Option<&str>,
        mut still_login: impl FnMut() -> Result<bool, String>,
    ) -> Result<Option<(String, String)>, String> {
        let scope = self.snapshot();
        if self.listener.is_none() || scope.workspace_id.is_none() || scope.turn_sequence.is_none()
        {
            return Err(
                "The app displayed a sign-in form. Supply a private test login in Studio.".into(),
            );
        }
        let slot = scope
            .workspace_id
            .as_deref()
            .zip(page)
            .map(|(workspace, page)| {
                let digest = crate::invoice::sha256(format!("{workspace}\n{page}").as_bytes());
                format!("login-{}", &digest[..58])
            });
        let saved_login_available = slot.as_deref().and_then(Self::saved_login).is_some();
        self.phase("Waiting for a private test login on the current screen")?;
        let (tx, rx) = std::sync::mpsc::channel();
        *self
            .login_reply
            .lock()
            .map_err(|_| "Login request unavailable.")? = Some(LoginPrompt { reply: tx, slot });
        self.show_login_prompt(true, saved_login_available);
        let until = Instant::now() + Duration::from_secs(120);
        let result = loop {
            if let Err(err) = self.check() {
                break Err(err);
            }
            if Instant::now() >= until {
                break Err("The private login prompt expired. No login was submitted.".into());
            }
            if let Ok(login) = rx.recv_timeout(Duration::from_millis(250)) {
                break Ok(Some(login));
            }
            match still_login() {
                Ok(true) => (),
                Ok(false) => break Ok(None),
                Err(error) => break Err(error),
            }
        };
        self.show_login_prompt(false, false);
        self.login_reply
            .lock()
            .map_err(|_| "Login request unavailable.")?
            .take();
        result
    }

    pub(crate) fn account_setup(&self, instruction: Option<&'static str>) {
        {
            let mut snapshot = self.snapshot.lock().unwrap_or_else(|err| err.into_inner());
            if snapshot.account_setup == instruction {
                return;
            }
            snapshot.account_setup = instruction;
            snapshot.revision += 1;
        }
        self.publish();
    }

    fn show_login_prompt(&self, visible: bool, saved_login_available: bool) {
        {
            let mut snapshot = self.snapshot.lock().unwrap_or_else(|err| err.into_inner());
            snapshot.awaiting_login = visible;
            snapshot.saved_login_available = saved_login_available;
            snapshot.revision += 1;
        }
        self.publish();
    }

    pub(crate) fn take_test_login(&self) -> Option<(String, String)> {
        self.test_login.lock().ok()?.take()
    }

    pub(crate) fn require_local_qa(&self) {
        self.local_qa.store(true, Ordering::Relaxed);
    }

    pub(crate) fn requires_local_qa(&self) -> bool {
        self.local_qa.load(Ordering::Relaxed)
    }

    /// Starts a run with a listener for activity and reply previews.
    pub fn with_listener(listener: impl Fn(ProgressSnapshot) + Send + Sync + 'static) -> Self {
        Self {
            listener: Some(Box::new(listener)),
            ..Self::default()
        }
    }

    fn publish(&self) {
        if let Some(listener) = &self.listener {
            listener(self.snapshot());
        }
    }

    pub fn set_plan(&self, titles: Vec<&'static str>) -> Result<(), String> {
        self.check()?;
        crate::studio_log::log("PLAN", titles.join(" -> "));
        {
            let mut snapshot = self
                .snapshot
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            snapshot.plan = titles;
            snapshot.revision += 1;
        }
        self.publish();
        Ok(())
    }
    pub fn stop(&self) {
        self.cancelled.store(true, Ordering::Release);
        {
            let mut snapshot = self.snapshot.lock().unwrap_or_else(|err| err.into_inner());
            snapshot.cancelled = true;
            snapshot.elapsed_ms = self.started_at.elapsed().as_millis() as u64;
            snapshot.revision += 1;
        }
        self.publish();
    }

    pub fn bind_turn_scope(&self, workspace_id: Option<String>, sequence: Option<i64>) {
        let mut snapshot = self.snapshot.lock().unwrap_or_else(|err| err.into_inner());
        snapshot.workspace_id = workspace_id;
        snapshot.turn_sequence = sequence;
        snapshot.revision += 1;
    }

    pub fn check(&self) -> Result<(), String> {
        if self.is_cancelled() {
            Err("Request stopped.".into())
        } else if self.remaining().is_some_and(|time| time.is_zero()) {
            Err("QA run exceeded its time budget.".into())
        } else {
            Ok(())
        }
    }

    /// Reports whether an operator stopped the run.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn limit_runtime(&self, timeout: Duration) {
        let _ = self.deadline.set(Instant::now() + timeout);
    }

    pub(crate) fn remaining(&self) -> Option<Duration> {
        self.deadline
            .get()
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
    }

    /// Binds an opaque conversation ID to a tool-free provider turn.
    pub fn bind_provider_conversation(&self, id: String) -> Result<(), String> {
        if id.len() != 36
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
        {
            return Err("Invalid conversation identifier.".into());
        }
        self.provider_conversation
            .set(id)
            .map_err(|_| "Conversation is already assigned to this request.".into())
    }

    pub(crate) fn provider_conversation(&self) -> Option<&str> {
        self.provider_conversation.get().map(String::as_str)
    }

    pub(crate) fn qa_provider_config(
        &self,
        load: impl FnOnce() -> Result<crate::agent::provider::ProviderConfig, String>,
    ) -> Result<crate::agent::provider::ProviderConfig, String> {
        self.qa_provider.get_or_init(load).clone()
    }

    pub(crate) fn qa_provider_session(&self) -> Option<&str> {
        self.qa_provider.get()?.as_ref().ok()?;
        Some(self.qa_provider_session.get_or_init(|| {
            static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            format!("qa-run-{}", NEXT_ID.fetch_add(1, Ordering::Relaxed))
        }))
    }

    pub(crate) fn set_navigation_expectations(
        &self,
        expectations: Vec<crate::dynamic_runner::NavigationExpectation>,
    ) {
        let _ = self.navigation.set(expectations);
    }

    pub(crate) fn navigation_expectations(
        &self,
    ) -> &[crate::dynamic_runner::NavigationExpectation] {
        self.navigation.get().map_or(&[], Vec::as_slice)
    }

    pub fn snapshot(&self) -> ProgressSnapshot {
        let mut snap = self
            .snapshot
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone();
        snap.elapsed_ms = self.started_at.elapsed().as_millis() as u64;
        snap.cancelled = self.is_cancelled();
        snap
    }

    pub fn phase(&self, label: &'static str) -> Result<(), String> {
        self.check()?;
        let changed = {
            let mut snapshot = self.snapshot.lock().unwrap_or_else(|err| err.into_inner());
            if snapshot.phases.last() != Some(&label) {
                if snapshot.phases.len() == 24 {
                    snapshot.phases.remove(0);
                }
                snapshot.phases.push(label);
                snapshot.files_done = None;
                snapshot.files_total = None;
                snapshot.record(RunEvent::Phase { label });
                true
            } else {
                false
            }
        };
        if changed {
            crate::studio_log::log("PHASE", label);
            self.publish();
        }
        Ok(())
    }

    pub fn files(&self, done: usize, total: usize) -> Result<(), String> {
        self.check()?;
        let mut snapshot = self.snapshot.lock().unwrap_or_else(|err| err.into_inner());
        snapshot.files_done = Some(done);
        snapshot.files_total = Some(total);
        snapshot.revision += 1;
        Ok(())
    }

    pub fn model_request(&self, label: &'static str) -> Result<(), String> {
        self.phase(label)?;
        let mut snapshot = self.snapshot.lock().unwrap_or_else(|err| err.into_inner());
        if self
            .qa_model_budget
            .get()
            .is_some_and(|limit| snapshot.model_requests >= *limit)
        {
            return Err("This QA run reached its model request budget.".into());
        }
        let token_limit = std::env::var("QA_AI_MAX_INPUT_TOKENS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|limit| *limit > 0);
        if snapshot.usage_reports > 0
            && token_limit.is_some_and(|limit| snapshot.input_tokens >= limit)
        {
            return Err("This run reached its provider-reported input token budget.".into());
        }
        snapshot.model_requests += 1;
        snapshot.revision += 1;
        Ok(())
    }

    pub(crate) fn set_qa_model_budget(&self, default: u32) {
        let limit = std::env::var("QA_MODEL_REQUEST_BUDGET")
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(default)
            .clamp(1, 120);
        let _ = self.qa_model_budget.set(limit);
    }

    pub fn model_usage(&self, input: u64, output: u64, reasoning: u64) {
        let mut snapshot = self.snapshot.lock().unwrap_or_else(|err| err.into_inner());
        snapshot.usage_reports += 1;
        snapshot.input_tokens = snapshot.input_tokens.saturating_add(input);
        snapshot.output_tokens = snapshot.output_tokens.saturating_add(output);
        snapshot.reasoning_tokens = snapshot.reasoning_tokens.saturating_add(reasoning);
        snapshot.revision += 1;
    }

    pub(crate) fn tool_started(&self, tool: &str) -> u64 {
        let call = self
            .snapshot
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .record(RunEvent::ToolStarted { tool: tool.into() });
        self.publish();
        call
    }

    pub(crate) fn tool_finished(
        &self,
        call: u64,
        outcome: ToolOutcome,
        elapsed: std::time::Duration,
    ) {
        self.snapshot
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .record(RunEvent::ToolFinished {
                call,
                outcome,
                duration_ms: elapsed.as_millis().try_into().unwrap_or(u64::MAX),
            });
        self.publish();
    }

    /// Returns the final run snapshot after clearing any transient reply text.
    pub fn finish(&self) -> ProgressSnapshot {
        let mut snapshot = self
            .snapshot
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let cancelled = self.is_cancelled();
        snapshot.message_preview = None;
        snapshot.record(RunEvent::Finished { cancelled });
        let final_snapshot = snapshot.clone();
        drop(snapshot);
        self.publish();
        final_snapshot
    }

    pub(crate) fn enable_message_stream(&self) {
        self.stream_messages.store(true, Ordering::Release);
    }

    pub(crate) fn preview_message(&self, text: &str) {
        if !self.stream_messages.load(Ordering::Acquire) || self.check().is_err() {
            return;
        }
        // Only offer complete lines, so a token divided between chunks is redacted together.
        if let Some((complete_lines, _)) = text.rsplit_once('\n') {
            let visible = public_message(complete_lines);
            if !visible.trim().is_empty() {
                let mut snapshot = self
                    .snapshot
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                if snapshot.message_preview.as_deref() != Some(&visible) {
                    snapshot.message_preview = Some(visible);
                    snapshot.revision += 1;
                    drop(snapshot);
                    self.publish();
                }
            }
        }
    }
}

pub(crate) fn public_message(raw: &str) -> String {
    let mut cursor = raw;
    let mut visible = String::new();
    while let Some((before, thought)) = cursor.split_once("<think>") {
        visible.push_str(before);
        let Some((_, after)) = thought.split_once("</think>") else {
            return redact_lines(visible.trim());
        };
        cursor = after;
    }
    visible.push_str(cursor);
    redact_lines(visible.trim())
}

fn redact_lines(raw: &str) -> String {
    raw.split('\n')
        .map(crate::studio_log::scrub_log_text)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
#[test]
fn stopping_blocks_future_work_and_keeps_reported_usage() {
    let progress = RunProgress::default();
    progress.phase("Reading source").unwrap();
    progress.files(2, 50).unwrap();
    assert_eq!(progress.snapshot().files_done, Some(2));
    progress.model_request("Waiting for the model").unwrap();
    progress.stop();
    progress.model_usage(34, 8, 5);
    assert!(progress.phase("Starting another check").is_err());
    assert!(progress.model_request("Calling the model again").is_err());
    let snapshot = progress.snapshot();
    assert_eq!(snapshot.model_requests, 1);
    assert_eq!(snapshot.usage_reports, 1);
    assert_eq!(
        (
            snapshot.input_tokens,
            snapshot.output_tokens,
            snapshot.reasoning_tokens
        ),
        (34, 8, 5)
    );
    assert_eq!(snapshot.phases.last(), Some(&"Waiting for the model"));
}

#[cfg(test)]
#[test]
fn private_login_is_scoped_single_use_and_cancellable() {
    for cancel in [false, true] {
        let progress = RunProgress::with_listener(|_| {});
        progress.bind_turn_scope(Some("fixture".into()), Some(2));
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| progress.request_login());
            let end = Instant::now() + Duration::from_secs(2);
            while !progress.snapshot().awaiting_login && Instant::now() < end {
                std::thread::yield_now();
            }
            let answer = |workspace, sequence| {
                progress.answer_login(
                    workspace,
                    sequence,
                    "fixture-user".into(),
                    "private-canary".into(),
                )
            };
            assert!(answer("other", 2).is_err());
            assert!(answer("fixture", 1).is_err());
            if cancel {
                progress.stop()
            } else {
                answer("fixture", 2).unwrap();
            }
            assert!(answer("fixture", 2).is_err());
            assert_eq!(waiting.join().unwrap().is_err(), cancel);
            assert!(!progress.snapshot().awaiting_login);
            assert!(
                !serde_json::to_string(&progress.snapshot())
                    .unwrap()
                    .contains("private-canary")
            );
        });
    }
}
