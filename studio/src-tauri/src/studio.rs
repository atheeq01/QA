use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use ui_automation::agent::provider::{MultiProviderClient, ProviderConfig, ProviderKind};
use ui_automation::agent::{AgentSession, AgentTurnResult, AutoApproveReadOnly, Outcome};
use ui_automation::browser::act::SecretStore;
use ui_automation::pilot_report::{self, PilotReport};
use ui_automation::probe::{self, ProjectProbeResult};
use ui_automation::runtime::{self, DevCommand, LifecycleStatus, RunState};
use ui_automation::scenario::{self, ScenarioRunReport, StepExecutionRecord};

pub const MAX_CHAT_INPUT_BYTES: usize = 4096;
pub const MAX_MODEL_NAME_BYTES: usize = 128;
const ALLOWED_BROKEN_MODES: &[&str] = &["wrong_identity", "broken_search", "slow_search"];

#[derive(Debug, Clone, Serialize)]
pub struct ApprovedTarget {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: &'static str,
    pub fixture_rel: &'static str,
    pub replay_scenario_id: Option<&'static str>,
    pub description: &'static str,
}

pub const APPROVED_TARGETS: &[ApprovedTarget] = &[
    ApprovedTarget {
        id: "web-fixture",
        label: "Web Fixture (127.0.0.1:4173)",
        kind: "web",
        fixture_rel: "fixtures/web",
        replay_scenario_id: Some("WEB-FORM-001"),
        description: "Approved synthetic React web fixture with deterministic WEB-FORM-001 replay.",
    },
    ApprovedTarget {
        id: "tauri-fixture",
        label: "Tauri Desktop Fixture",
        kind: "tauri",
        fixture_rel: "fixtures/tauri",
        replay_scenario_id: None,
        description: "Approved synthetic Tauri WebView2 + target MCP desktop fixture.",
    },
    ApprovedTarget {
        id: "winforms-fixture",
        label: "WinForms Desktop Fixture",
        kind: "winforms",
        fixture_rel: "fixtures/winforms",
        replay_scenario_id: None,
        description: "Approved synthetic .NET WinForms UIA fixture.",
    },
    ApprovedTarget {
        id: "wpf-fixture",
        label: "WPF Desktop Fixture",
        kind: "wpf",
        fixture_rel: "fixtures/wpf",
        replay_scenario_id: None,
        description: "Approved synthetic .NET WPF UIA fixture.",
    },
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProviderSettings {
    pub provider: ProviderKind,
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning: Option<String>,
    pub allow_cloud: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderPolicyStatus {
    pub provider: String,
    pub model: String,
    pub model_override: Option<String>,
    pub reasoning: Option<String>,
    pub allow_cloud: bool,
    pub is_local: bool,
    pub endpoint_host: String,
    pub key_configured: bool,
    pub egress_allowed: bool,
    pub context_permissions: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReplayIntent {
    pub scenario_id: String,
    pub target_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct StudioChatResponse {
    pub failure: Option<Outcome>,
    pub partial_evidence: Vec<String>,
    pub reply: String,
    pub steps_taken: usize,
    pub tool_trace: Vec<StudioTrace>,
    pub suggested_replay: Option<ReplayIntent>,
}

// Only trace metadata crosses the IPC boundary. Arguments and diagnostic
// summaries can contain untrusted inputs even for rejected calls.
#[derive(Debug, Clone, Serialize)]
pub struct StudioTrace {
    call_id: String,
    tool_name: String,
    approved: bool,
    status: Outcome,
    ok: bool,
}

impl From<AgentTurnResult> for StudioChatResponse {
    fn from(turn: AgentTurnResult) -> Self {
        let (reply, partial_evidence) = match (turn.failure, turn.partial) {
            (Some(_), Some(partial)) => (partial.reason, partial.evidence),
            (Some(_), None) => (String::new(), Vec::new()),
            (None, _) => (turn.reply, Vec::new()),
        };
        Self {
            failure: turn.failure,
            reply,
            partial_evidence,
            steps_taken: turn.steps_taken,
            tool_trace: turn
                .tool_trace
                .into_iter()
                .map(|entry| StudioTrace {
                    call_id: entry.call_id,
                    tool_name: entry.tool_name,
                    approved: entry.approved,
                    status: entry.status,
                    ok: entry.ok,
                })
                .collect(),
            suggested_replay: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StudioSnapshot {
    pub product_name: &'static str,
    pub build_version: &'static str,
    pub targets: Vec<ApprovedTarget>,
    pub provider: ProviderPolicyStatus,
    pub fixture_state: Option<RunState>,
    pub debug_cdp_bridge_enabled: bool,
    pub cdp_port: Option<u16>,
}

pub struct StudioState {
    pub provider_settings: Mutex<ProviderSettings>,
    pub active_fixture_run_id: Mutex<Option<String>>,
    pub last_replay: Mutex<Option<ScenarioRunReport>>,
    pub replay_progress: Mutex<Vec<StepExecutionRecord>>,
    pub fixture_operation: Mutex<()>,
}

impl Default for StudioState {
    fn default() -> Self {
        Self {
            provider_settings: Mutex::new(ProviderSettings::default()),
            active_fixture_run_id: Mutex::new(None),
            last_replay: Mutex::new(None),
            replay_progress: Mutex::new(Vec::new()),
            fixture_operation: Mutex::new(()),
        }
    }
}

#[cfg(debug_assertions)]
pub fn resolve_debug_cdp_port() -> Option<u16> {
    std::env::var("QA_STUDIO_CDP_PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|&p| p >= 1024)
}

#[cfg(not(debug_assertions))]
pub fn resolve_debug_cdp_port() -> Option<u16> {
    None
}

pub fn is_debug_cdp_bridge_enabled() -> bool {
    cfg!(debug_assertions)
}

pub fn find_approved_target(target_id: &str) -> Result<&'static ApprovedTarget, String> {
    APPROVED_TARGETS
        .iter()
        .find(|t| t.id == target_id)
        .ok_or_else(|| format!("unapproved target '{target_id}'"))
}

pub fn repo_root() -> Result<PathBuf, String> {
    if portable_root().is_some() {
        return Err("This Studio package requires Open Folder for source inspection".into());
    }
    let studio_tauri = Path::new(env!("CARGO_MANIFEST_DIR"));
    let raw_repo = studio_tauri.join("..").join("..");
    std::fs::canonicalize(&raw_repo).map_err(|e| format!("locating repository root: {e}"))
}

pub(crate) fn portable_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let root = exe.parent()?;
    #[cfg(target_os = "macos")]
    if root.ends_with("Contents/MacOS") {
        let resources = root.parent()?.join("Resources");
        if resources.join("qa-forge-portable").is_file() {
            return Some(resources);
        }
    }
    root.join("qa-forge-portable")
        .is_file()
        .then(|| root.to_path_buf())
}

pub fn resolve_approved_target_dir(target_id: &str) -> Result<PathBuf, String> {
    let target = find_approved_target(target_id)?;
    let repo = repo_root()?;
    let candidate = repo.join(target.fixture_rel);
    let meta = std::fs::symlink_metadata(&candidate)
        .map_err(|_| format!("approved fixture '{}' is unavailable", target.id))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!("approved fixture '{}' is redirected", target.id));
    }
    let canonical = std::fs::canonicalize(&candidate).map_err(|_| {
        format!(
            "approved fixture '{}' could not be canonicalized",
            target.id
        )
    })?;
    if canonical != candidate {
        return Err(format!(
            "approved fixture '{}' failed path check",
            target.id
        ));
    }
    Ok(canonical)
}

pub fn probe_approved_target(target_id: &str) -> Result<ProjectProbeResult, String> {
    let dir = resolve_approved_target_dir(target_id)?;
    probe::probe_project(&dir)
}

pub(crate) fn build_provider_config(settings: &ProviderSettings) -> Result<ProviderConfig, String> {
    let dotenv = ui_automation::ai::active_dotenv_path();
    let dotenv_opt = dotenv.as_deref();
    let mut cfg = ProviderConfig::from_env_and_dotenv(
        Some(settings.provider),
        settings.model.as_deref(),
        dotenv_opt,
    )?;
    cfg.acp_reasoning = settings
        .reasoning
        .clone()
        .filter(|_| settings.provider.is_acp());
    if !settings.provider.is_local() {
        cfg.allow_cloud = settings.allow_cloud;
    }
    Ok(cfg)
}

pub fn provider_status_from_settings(
    settings: &ProviderSettings,
) -> Result<ProviderPolicyStatus, String> {
    let cfg = build_provider_config(settings)?;
    let is_local = cfg.provider.is_local();
    let key_configured = cfg.key_configured();
    Ok(ProviderPolicyStatus {
        provider: cfg.provider.as_str().to_string(),
        model: cfg.model,
        model_override: settings.model.clone(),
        reasoning: cfg.acp_reasoning,
        allow_cloud: settings.allow_cloud,
        is_local,
        endpoint_host: cfg.api_base,
        key_configured,
        egress_allowed: is_local
            || (cfg.allow_cloud
                && cfg
                    .allowed_providers
                    .iter()
                    .any(|p| p.eq_ignore_ascii_case(cfg.provider.as_str()))),
        context_permissions: cfg
            .allowed_data_classes
            .into_iter()
            .filter(|class| {
                ui_automation::agent::provider::STUDIO_CONTEXT_CLASSES.contains(&class.as_str())
            })
            .collect(),
    })
}

fn clean_provider_choice(value: Option<String>, label: &str) -> Result<Option<String>, String> {
    let value = value.as_deref().unwrap_or_default().trim();
    if value.len() > MAX_MODEL_NAME_BYTES || value.chars().any(char::is_control) {
        return Err(format!("invalid {label}"));
    }
    Ok((!value.is_empty()).then(|| value.to_owned()))
}

pub fn discover_acp_options(
    provider: &str,
    model: Option<String>,
) -> Result<ui_automation::agent::acp::AcpModelOptions, String> {
    let provider = ProviderKind::parse(provider)?;
    if !provider.is_acp() {
        return Err("Choose an ACP provider to discover its models.".into());
    }
    let model = clean_provider_choice(model, "model name")?;
    let settings = ProviderSettings {
        provider,
        ..Default::default()
    };
    let config = build_provider_config(&settings)?;
    ui_automation::agent::acp::discover_model_options(&config, model.as_deref())
}

pub fn update_provider_settings(
    state: &StudioState,
    provider: &str,
    model: Option<String>,
    reasoning: Option<String>,
    allow_cloud: bool,
    context_permissions: Option<Vec<String>>,
) -> Result<ProviderPolicyStatus, String> {
    let kind = ProviderKind::parse(provider)?;
    let model = clean_provider_choice(model, "model name")?;
    let reasoning = clean_provider_choice(reasoning, "reasoning level")?;
    if reasoning.is_some() && !kind.is_acp() {
        return Err("Reasoning selection is available for ACP providers.".into());
    }
    let next = ProviderSettings {
        provider: kind,
        model,
        reasoning,
        allow_cloud,
    };
    let mut guard = state
        .provider_settings
        .lock()
        .map_err(|_| "provider settings lock poisoned".to_string())?;
    if let Some(permissions) = context_permissions {
        ui_automation::agent::provider::save_context_permissions(
            &build_provider_config(&next)?,
            &permissions,
        )?;
    }
    let status = provider_status_from_settings(&next)?;
    ui_automation::agent::provider::set_studio_provider_override(
        kind,
        next.model.clone(),
        next.reasoning.clone(),
        allow_cloud,
    );
    *guard = next;
    Ok(status)
}

pub fn validate_chat_message(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("chat message cannot be empty".into());
    }
    if trimmed.len() > MAX_CHAT_INPUT_BYTES {
        return Err(format!(
            "chat message exceeds {MAX_CHAT_INPUT_BYTES} byte limit"
        ));
    }
    if trimmed.contains('\0') {
        return Err("chat message contains NUL byte".into());
    }
    Ok(trimmed.to_string())
}

pub fn detect_replay_intent(message: &str, target_id: &str) -> Option<ReplayIntent> {
    if target_id != "web-fixture" {
        return None;
    }
    let lower = message.trim().to_ascii_lowercase();
    let trimmed = lower.trim_end_matches(['.', '!', '?']);
    let is_explanatory = trimmed.contains("explain")
        || trimmed.contains("why")
        || trimmed.contains("show ")
        || trimmed.contains("what ");
    let wants_replay = !is_explanatory
        && (trimmed.contains("replay web-form-001")
            || trimmed.contains("run web-form-001")
            || trimmed.contains("replay login-search")
            || trimmed.contains("run the fixture scenario")
            || matches!(trimmed, "web-form-001" | "login-search"));
    if wants_replay {
        Some(ReplayIntent {
            scenario_id: "WEB-FORM-001".to_string(),
            target_id: "web-fixture".to_string(),
            reason: "Mutating browser replay requires explicit confirmation before launching Chrome and executing WEB-FORM-001.".to_string(),
        })
    } else {
        None
    }
}

pub fn run_chat_turn(
    state: &StudioState,
    message: &str,
    target_id: &str,
) -> Result<StudioChatResponse, String> {
    let clean_msg = validate_chat_message(message)?;
    let target = find_approved_target(target_id)?;
    if target_id == "web-fixture"
        && matches!(
            clean_msg.to_ascii_lowercase().trim_end_matches(['.', '?']),
            "explain the last replay" | "show the last replay"
        )
    {
        let previous = state
            .last_replay
            .lock()
            .map_err(|_| "replay lock poisoned")?;
        let reply = previous.as_ref().map_or_else(
            || "No web replay is available yet.".into(),
            |report| {
                format!(
                    "WEB-FORM-001 run {} ended {:?}. The recorded timeline has {} steps.",
                    report.run_id,
                    report.aggregate_status,
                    report.steps.len()
                )
            },
        );
        return Ok(StudioChatResponse {
            reply,
            failure: None,
            partial_evidence: Vec::new(),
            steps_taken: 0,
            tool_trace: Vec::new(),
            suggested_replay: None,
        });
    }
    let suggested_replay = detect_replay_intent(&clean_msg, target.id);
    if suggested_replay.is_some() {
        return Ok(StudioChatResponse {
            reply: "Confirm WEB-FORM-001 to run the approved web replay.".into(),
            failure: None,
            partial_evidence: Vec::new(),
            steps_taken: 0,
            tool_trace: Vec::new(),
            suggested_replay,
        });
    }

    let settings = state
        .provider_settings
        .lock()
        .map_err(|_| "provider settings lock poisoned".to_string())?
        .clone();
    let cfg = build_provider_config(&settings)?;
    let is_local = cfg.provider.is_local();
    let client = MultiProviderClient::new(cfg);
    let mut session = AgentSession::new(client, is_local).with_headless_tools(true);
    let mut approver = AutoApproveReadOnly;

    let prompt = format!(
        "Selected approved target: {} ({}, path {}). User request: {}",
        target.id, target.label, target.fixture_rel, clean_msg
    );
    session
        .run_turn(&prompt, &mut approver)
        .map(StudioChatResponse::from)
}

fn parse_run_state(json_str: &str) -> Result<RunState, String> {
    serde_json::from_str::<RunState>(json_str).map_err(|e| format!("parsing runtime state: {e}"))
}

pub fn current_fixture_state(state: &StudioState) -> Result<Option<RunState>, String> {
    let run_id = state
        .active_fixture_run_id
        .lock()
        .map_err(|_| "fixture lock poisoned".to_string())?
        .clone();
    let Some(id) = run_id else {
        return Ok(None);
    };
    match runtime::execute_dev_command(DevCommand::Status { run_id: Some(id) }) {
        Ok(raw) => {
            let parsed = parse_run_state(&raw)?;
            if parsed.cleanup_confirmed
                && !matches!(
                    parsed.status,
                    LifecycleStatus::Starting | LifecycleStatus::Ready
                )
            {
                let mut guard = state
                    .active_fixture_run_id
                    .lock()
                    .map_err(|_| "fixture lock poisoned".to_string())?;
                *guard = None;
            }
            Ok(Some(parsed))
        }
        Err((_, err)) => Err(err),
    }
}

pub fn start_owned_fixture(state: &StudioState) -> Result<RunState, String> {
    if let Some(existing) = current_fixture_state(state)?
        && matches!(
            existing.status,
            LifecycleStatus::Starting | LifecycleStatus::Ready
        )
    {
        return Err(format!(
            "owned web-dev fixture '{}' is already running (no double launch)",
            existing.run_id
        ));
    }

    let raw = runtime::execute_dev_command(DevCommand::Start {
        profile: runtime::APPROVED_PROFILE_ID.to_string(),
        timeout_ms: runtime::DEFAULT_START_TIMEOUT_MS,
    })
    .map_err(|(_, e)| e)?;
    let parsed = parse_run_state(&raw)?;
    let mut guard = state
        .active_fixture_run_id
        .lock()
        .map_err(|_| "fixture lock poisoned".to_string())?;
    *guard = Some(parsed.run_id.clone());
    Ok(parsed)
}

pub fn stop_owned_fixture(state: &StudioState) -> Result<Option<RunState>, String> {
    let run_id = {
        let guard = state
            .active_fixture_run_id
            .lock()
            .map_err(|_| "fixture lock poisoned".to_string())?;
        guard.clone()
    };
    let Some(id) = run_id else {
        return Ok(None);
    };
    let raw =
        runtime::execute_dev_command(DevCommand::Stop { run_id: Some(id) }).map_err(|(_, e)| e)?;
    let parsed = parse_run_state(&raw)?;
    if !parsed.cleanup_confirmed {
        return Err("owned web fixture cleanup was not confirmed".into());
    }
    *state
        .active_fixture_run_id
        .lock()
        .map_err(|_| "fixture lock poisoned")? = None;
    Ok(Some(parsed))
}

pub fn validate_broken_mode(broken_mode: Option<&str>) -> Result<Option<&str>, String> {
    match broken_mode {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else if ALLOWED_BROKEN_MODES.contains(&trimmed) {
                Ok(Some(trimmed))
            } else {
                Err(format!("unsupported broken_mode '{trimmed}'"))
            }
        }
    }
}

pub fn run_web_replay(
    state: &StudioState,
    confirmed: bool,
    broken_mode: Option<String>,
) -> Result<ScenarioRunReport, String> {
    if !confirmed {
        return Err(
            "explicit user confirmation is required before running WEB-FORM-001 replay".into(),
        );
    }
    let clean_mode = validate_broken_mode(broken_mode.as_deref())?;
    let mut progress = state
        .replay_progress
        .lock()
        .map_err(|_| "progress lock poisoned")?;
    progress.clear();
    drop(progress);
    *state
        .last_replay
        .lock()
        .map_err(|_| "replay lock poisoned")? = None;

    let already_running = current_fixture_state(state)?
        .map(|s| s.status == LifecycleStatus::Ready)
        .unwrap_or(false);
    let mut started_by_replay = false;
    if !already_running {
        let _ = start_owned_fixture(state)?;
        started_by_replay = true;
    }

    let mut def = scenario::builtin_login_search_scenario(clean_mode);
    def.version += 1;
    def.steps.insert(
        def.steps.len() - 1,
        scenario::ScenarioStep {
            id: "studio_capture".into(),
            required: true,
            timeout_ms: None,
            op: scenario::ScenarioOp::Capture,
        },
    );
    let secrets = SecretStore::with_synthetic_defaults();
    let replay_res = scenario::execute_approved_scenario_with_progress(&def, &secrets, |step| {
        if let Ok(mut progress) = state.replay_progress.lock() {
            progress.push(step.clone());
        }
    });

    let cleanup_res = if started_by_replay {
        stop_owned_fixture(state).map(|_| ())
    } else {
        Ok(())
    };

    let report = match (replay_res, cleanup_res) {
        (Ok(report), Ok(())) => report,
        (Err(replay_err), Ok(())) => return Err(replay_err),
        (Ok(_), Err(cleanup_err)) => return Err(cleanup_err),
        (Err(replay_err), Err(cleanup_err)) => {
            return Err(format!(
                "{replay_err}; fixture cleanup also failed: {cleanup_err}"
            ));
        }
    };
    if let Ok(mut guard) = state.last_replay.lock() {
        *guard = Some(report.clone());
    }
    Ok(report)
}

pub fn load_evidence() -> Result<PilotReport, String> {
    pilot_report::render()
}

pub fn replay_preview(state: &StudioState) -> Result<Option<String>, String> {
    let report = state
        .last_replay
        .lock()
        .map_err(|_| "replay lock poisoned")?;
    let Some(report) = report.as_ref() else {
        return Ok(None);
    };
    if !report
        .steps
        .iter()
        .any(|step| step.step_id == "studio_capture" && !step.artifacts.is_empty())
    {
        return Ok(None);
    }
    runtime::validate_run_id(&report.run_id)?;
    let expected = repo_root()?
        .join(".qa-data")
        .join("visual")
        .join(format!("{}-studio_capture", report.run_id))
        .join("overlay.png");
    let resolved = std::fs::canonicalize(&expected).map_err(|_| "preview unavailable")?;
    if resolved != expected || !resolved.is_file() {
        return Err("preview path is outside the approved evidence location".into());
    }
    const MAX_BYTES: u64 = 4 * 1024 * 1024;
    let mut raw = Vec::new();
    std::fs::File::open(resolved)
        .map_err(|_| "preview unavailable")?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|_| "preview unreadable")?;
    if raw.len() as u64 > MAX_BYTES || !raw.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("preview is not a bounded PNG".into());
    }
    Ok(Some(format!(
        "data:image/png;base64,{}",
        STANDARD.encode(raw)
    )))
}

pub fn get_snapshot(state: &StudioState) -> Result<StudioSnapshot, String> {
    let settings = state
        .provider_settings
        .lock()
        .map_err(|_| "provider settings lock poisoned".to_string())?
        .clone();
    Ok(StudioSnapshot {
        product_name: "QA Forge Studio",
        build_version: env!("CARGO_PKG_VERSION"),
        targets: APPROVED_TARGETS.to_vec(),
        provider: provider_status_from_settings(&settings)?,
        fixture_state: current_fixture_state(state)?,
        debug_cdp_bridge_enabled: is_debug_cdp_bridge_enabled(),
        cdp_port: resolve_debug_cdp_port(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_wire_omits_arguments_and_diagnostic_content() {
        let turn = AgentTurnResult {
            partial: None,
            failure: Some(Outcome::ProviderFailure),
            reply: "private fallback".into(),
            steps_taken: 2,
            budget: Default::default(),
            tool_trace: vec![ui_automation::agent::ToolTraceEntry {
                tool_name: "search_knowledge".into(),
                call_id: "opaque-1".into(),
                approved: false,
                status: Outcome::Denied,
                ok: false,
                arguments: serde_json::json!({"query":"private input"}),
                summary: "private diagnostic".into(),
            }],
        };
        let wire = serde_json::to_value(StudioChatResponse::from(turn)).unwrap();
        assert_eq!(wire["failure"], "provider_failure");
        assert_eq!(
            wire["tool_trace"][0],
            serde_json::json!({"tool_name":"search_knowledge","call_id":"opaque-1","approved":false,"status":"denied","ok":false})
        );
        assert!(!wire.to_string().contains("private"));
    }

    #[test]
    fn fixed_target_allowlist_rejects_arbitrary_paths_and_urls() {
        assert!(find_approved_target("web-fixture").is_ok());
        assert!(find_approved_target("tauri-fixture").is_ok());
        assert!(find_approved_target("winforms-fixture").is_ok());
        assert!(find_approved_target("wpf-fixture").is_ok());
        assert!(find_approved_target("http://example.com").is_err());
        assert!(find_approved_target("C:\\company\\app").is_err());
        assert!(find_approved_target("../fixtures/web").is_err());
        assert!(probe_approved_target("web-fixture").is_ok());
        assert!(probe_approved_target("unknown").is_err());
    }

    #[test]
    fn provider_defaults_to_agy_acp_and_never_serializes_keys() {
        let state = StudioState::default();
        let snap = get_snapshot(&state).expect("snapshot");
        assert_eq!(snap.provider.provider, "agy_acp");
        assert!(!snap.provider.is_local);
        assert!(!snap.provider.allow_cloud);
        assert!(!snap.provider.egress_allowed);

        assert!(update_provider_settings(&state, "ollama", None, None, false, None).is_err());
        assert!(update_provider_settings(&state, "local_models", None, None, false, None).is_err());

        let acp_agent =
            update_provider_settings(&state, "acp", None, None, true, None).expect("acp");
        assert_eq!(acp_agent.provider, "acp");
        assert!(!acp_agent.is_local);
        assert!(acp_agent.egress_allowed);

        let codex = update_provider_settings(
            &state,
            "codex_acp",
            Some("example-model".into()),
            Some(" high ".into()),
            false,
            None,
        )
        .expect("Codex selection");
        assert_eq!(codex.model_override.as_deref(), Some("example-model"));
        assert_eq!(codex.reasoning.as_deref(), Some("high"));
        assert_eq!(
            get_snapshot(&state).unwrap().provider.reasoning,
            codex.reasoning
        );
        assert!(
            update_provider_settings(&state, "gemini", None, Some("high".into()), false, None)
                .is_err()
        );

        let cloud =
            update_provider_settings(&state, "gemini", None, None, false, None).expect("cloud off");
        assert!(!cloud.is_local);
        assert!(!cloud.allow_cloud);
        assert!(!cloud.egress_allowed);
        let serialized = serde_json::to_string(&cloud).expect("serialize");
        assert!(!serialized.contains("api_key"));
    }

    #[test]
    fn replay_requires_explicit_confirmation_and_valid_broken_mode() {
        let state = StudioState::default();
        let err = run_web_replay(&state, false, None).expect_err("unconfirmed must fail");
        assert!(err.contains("confirmation"));
        assert!(state.active_fixture_run_id.lock().expect("lock").is_none());
        assert!(state.last_replay.lock().expect("lock").is_none());

        let err_mode = run_web_replay(&state, true, Some("evil_mode".into()))
            .expect_err("invalid broken_mode must fail");
        assert!(err_mode.contains("unsupported broken_mode"));
    }

    #[test]
    fn chat_input_bounds_and_replay_intent_detection() {
        assert!(validate_chat_message("").is_err());
        assert!(validate_chat_message(&"a".repeat(MAX_CHAT_INPUT_BYTES + 1)).is_err());
        assert!(validate_chat_message("hello\0world").is_err());

        let intent = detect_replay_intent("Please replay WEB-FORM-001", "web-fixture");
        assert!(intent.is_some());
        assert!(detect_replay_intent("Please replay WEB-FORM-001", "tauri-fixture").is_none());
        assert!(detect_replay_intent("Probe the project", "web-fixture").is_none());
    }
}
