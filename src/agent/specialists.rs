use super::provider::ToolDefinition;
use super::skills::{
    SkillDocument, builtin_skills_dir, custom_skills_dir, get_skill_at, validate_skill_slug,
};
use super::tools::ToolRegistry;
use crate::cli::write_atomic;
use crate::runtime::resolve_qa_data_subdir;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_ATTACHED_SKILLS_BYTES: usize = 12 * 1024;
const MAX_CUSTOM_AGENTS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpecialistRiskTier {
    ReadOnly,
    LocalAction,
    ExternalNotify,
}

impl SpecialistRiskTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::LocalAction => "local_action",
            Self::ExternalNotify => "external_notify",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpecialistCreator {
    System,
    User,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecialistSpec {
    pub id: String,
    pub name: String,
    pub role: String,
    pub description: String,
    #[serde(default)]
    pub default_skills: Vec<String>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    pub risk_tier: SpecialistRiskTier,
    pub enabled: bool,
    pub created_by: SpecialistCreator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteDestination {
    QuickKnowledge,
    WorkspaceMission,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrchestrationPlan {
    pub destination: RouteDestination,
    pub selected_agents: Vec<String>,
    pub attached_skills: Vec<String>,
    pub explicit_mentions: Vec<String>,
    pub explicit_skills: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slash_command: Option<String>,
    pub cleaned_prompt: String,
    pub reason: String,
    pub risk_tier: SpecialistRiskTier,
    pub system_prompt: String,
    pub allowed_tools: Vec<String>,
    pub filtered_tools: Vec<ToolDefinition>,
}

fn svec(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

/// Returns the 12 prebuilt QA Forge Specialist Sub-Agents.
pub fn builtin_specialists() -> Vec<SpecialistSpec> {
    vec![
        SpecialistSpec {
            id: "qa".to_string(),
            name: "QA Verification Specialist".to_string(),
            role: "Interactive Web, Desktop UIA & Scenario Verification Engineer".to_string(),
            description: "Executes owned CDP web scenarios, Windows UIA smoke/workflows, Tauri hybrid checks, and independent oracle assertions.".to_string(),
            default_skills: svec(&["qa-scenario-evidence", "qa-cdp-verification", "qa-windows-uia", "core-oracle-evidence"]),
            allowed_tools: svec(&[
                "probe_project",
                "pilot_report",
                "incidents_read",
                "business_oracle",
                "backend_logs_scan",
                "audit_log_verify",
                "browser_inspect",
                "run_scenario",
                "explore_web",
                "windows_smoke",
                "tauri_run",
            ]),
            risk_tier: SpecialistRiskTier::LocalAction,
            enabled: true,
            created_by: SpecialistCreator::System,
        },
        SpecialistSpec {
            id: "qe".to_string(),
            name: "Quality Engineering & GitOps Analyst".to_string(),
            role: "Function-Level Diff, Churn Hotspot & Test Impact Strategist".to_string(),
            description: "Analyzes Git branch/commit diffs at AST function granularity, maps source-graph blast radius, and designs targeted regression plans.".to_string(),
            default_skills: svec(&["qe-function-diff", "qe-commit-trajectory"]),
            allowed_tools: svec(&[
                "probe_project",
                "pilot_report",
                "source_index",
                "incidents_read",
                "backend_logs_scan",
                "gitops_function_diff",
                "qe_arch_boundaries",
                "search_knowledge",
            ]),
            risk_tier: SpecialistRiskTier::LocalAction,
            enabled: true,
            created_by: SpecialistCreator::System,
        },
        SpecialistSpec {
            id: "review".to_string(),
            name: "Code Review & Correctness Auditor".to_string(),
            role: "Staff Static Analysis, Contract & Regression Reviewer".to_string(),
            description: "Audits diffs and modules for edge-case bugs, unwrap/panic risks, contract drift, missing co-changes, and error handling gaps.".to_string(),
            default_skills: svec(&["qe-function-diff", "qe-arch-boundaries"]),
            allowed_tools: svec(&[
                "probe_project",
                "pilot_report",
                "source_index",
                "incidents_read",
                "backend_logs_scan",
                "audit_log_verify",
                "gitops_function_diff",
                "qe_arch_boundaries",
                "search_knowledge",
            ]),
            risk_tier: SpecialistRiskTier::ReadOnly,
            enabled: true,
            created_by: SpecialistCreator::System,
        },
        SpecialistSpec {
            id: "security".to_string(),
            name: "Application Security & Secret Auditor".to_string(),
            role: "AppSec Engineer — HTTP Headers, DPAPI & Secret Hygiene".to_string(),
            description: "Reviews fixture response headers and CORS configuration, audits secret redaction, and verifies supply-chain lockfiles.".to_string(),
            default_skills: svec(&["sec-localhost-probes", "sec-secret-supply-chain"]),
            allowed_tools: svec(&[
                "probe_project",
                "incidents_read",
                "backend_logs_scan",
                "audit_log_verify",
                "browser_inspect",
                "sec_git_secret_scan",
            ]),
            risk_tier: SpecialistRiskTier::LocalAction,
            enabled: true,
            created_by: SpecialistCreator::System,
        },
        SpecialistSpec {
            id: "api".to_string(),
            name: "API Contract & Schema Specialist".to_string(),
            role: "HTTP/JSON-RPC Contract, Schema Boundary & Oracle Engineer".to_string(),
            description: "Validates stateful HTTP chains, strict schema rejection envelopes, audit correlation, and backend oracle invariants.".to_string(),
            default_skills: svec(&["api-hurl-load", "core-oracle-evidence"]),
            allowed_tools: svec(&[
                "probe_project",
                "business_oracle",
                "backend_logs_scan",
                "audit_log_verify",
                "performance_check",
            ]),
            risk_tier: SpecialistRiskTier::LocalAction,
            enabled: true,
            created_by: SpecialistCreator::System,
        },
        SpecialistSpec {
            id: "a11y".to_string(),
            name: "Accessibility & Visual Design Specialist".to_string(),
            role: "WCAG 2.2 Contrast, AX Tree & Visual Provenance Auditor".to_string(),
            description: "Evaluates computed contrast ratios, target hit sizes, AX roles/names, layout clipping, and visual regression diffs.".to_string(),
            default_skills: svec(&["qa-visual-wcag", "qa-cdp-verification"]),
            allowed_tools: svec(&["probe_project", "browser_inspect", "design_review"]),
            risk_tier: SpecialistRiskTier::LocalAction,
            enabled: true,
            created_by: SpecialistCreator::System,
        },
        SpecialistSpec {
            id: "perf".to_string(),
            name: "Performance & Latency Specialist".to_string(),
            role: "Response Latency, p95 Regression & Resource Budget Analyst".to_string(),
            description: "Measures baseline vs regression search/API latencies, detects suspected hangs, and enforces runtime timeout budgets.".to_string(),
            default_skills: svec(&["api-hurl-load"]),
            allowed_tools: svec(&[
                "probe_project",
                "performance_check",
                "incidents_read",
                "backend_logs_scan",
            ]),
            risk_tier: SpecialistRiskTier::LocalAction,
            enabled: true,
            created_by: SpecialistCreator::System,
        },
        SpecialistSpec {
            id: "release".to_string(),
            name: "Release Readiness & Gate Lead".to_string(),
            role: "Go/No-Go Assurance Gatekeeper & Evidence Verifier".to_string(),
            description: "Synthesizes pilot reports, open critical/high defects, commit trajectory risks, and oracle pass rates into a release verdict.".to_string(),
            default_skills: svec(&["qe-commit-trajectory", "core-oracle-evidence"]),
            allowed_tools: svec(&[
                "pilot_report",
                "incidents_read",
                "backend_logs_scan",
                "audit_log_verify",
                "business_oracle",
            ]),
            risk_tier: SpecialistRiskTier::ReadOnly,
            enabled: true,
            created_by: SpecialistCreator::System,
        },
        SpecialistSpec {
            id: "architect".to_string(),
            name: "Systems Architecture & Hygiene Auditor".to_string(),
            role: "Module Boundary, Cycle Detection & Dependency Policy Architect".to_string(),
            description: "Inspects source graphs, module layering, forbidden third-party frameworks, and test isolation boundaries.".to_string(),
            default_skills: svec(&["qe-arch-boundaries"]),
            allowed_tools: svec(&["probe_project", "source_index", "pilot_report"]),
            risk_tier: SpecialistRiskTier::LocalAction,
            enabled: true,
            created_by: SpecialistCreator::System,
        },
        SpecialistSpec {
            id: "triage".to_string(),
            name: "Defect Triage & Ownership Coordinator".to_string(),
            role: "SHA-256 Deduplication, Severity Calibration & Owner Routing Lead".to_string(),
            description: "Deduplicates failure evidence, calibrates severity, maps file_ref to module owners, and prepares human-confirmed notifications.".to_string(),
            default_skills: svec(&["core-oracle-evidence", "sec-secret-supply-chain"]),
            allowed_tools: svec(&[
                "pilot_report",
                "incidents_read",
                "backend_logs_scan",
                "audit_log_verify",
            ]),
            risk_tier: SpecialistRiskTier::ExternalNotify,
            enabled: true,
            created_by: SpecialistCreator::System,
        },
        SpecialistSpec {
            id: "knowledge".to_string(),
            name: "QA & Engineering Knowledge Guide".to_string(),
            role: "Fast Conceptual QA/QE Reference & Playbook Advisor".to_string(),
            description: "Answers conceptual QA, testing strategy, WCAG, protocol, and architecture questions directly without mutating workspace state.".to_string(),
            default_skills: Vec::new(),
            allowed_tools: Vec::new(),
            risk_tier: SpecialistRiskTier::ReadOnly,
            enabled: true,
            created_by: SpecialistCreator::System,
        },
        SpecialistSpec {
            id: "report".to_string(),
            name: "Executive Bug Sheet & Assurance Reporter".to_string(),
            role: "Audit-Ready Markdown, CSV & Print HTML Report Author".to_string(),
            description: "Compiles verified evidence, expected-vs-actual diffs, and code fix suggestions into sign-off bug sheets.".to_string(),
            default_skills: svec(&["core-oracle-evidence"]),
            allowed_tools: svec(&["pilot_report", "incidents_read", "audit_log_verify", "qa_bug_sheet"]),
            risk_tier: SpecialistRiskTier::ReadOnly,
            enabled: true,
            created_by: SpecialistCreator::System,
        },
    ]
}

pub fn default_custom_agents_path() -> Result<PathBuf, String> {
    let dir = resolve_qa_data_subdir("agents")?;
    fs::create_dir_all(&dir).map_err(|e| format!("failed creating .qa-data/agents: {e}"))?;
    if fs::canonicalize(&dir).map_err(|e| e.to_string())? != dir {
        return Err("custom agents directory is redirected".to_string());
    }
    Ok(dir.join("custom_agents.json"))
}

pub fn validate_agent_id(id: &str) -> Result<String, String> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 48 {
        return Err("specialist agent id must be 1..=48 characters".to_string());
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    {
        return Err("specialist agent id must match [a-z0-9_-]+".to_string());
    }
    Ok(trimmed.to_string())
}

fn load_custom_specialists_at(custom_path: &Path) -> Result<Vec<SpecialistSpec>, String> {
    if !custom_path.exists() {
        return Ok(Vec::new());
    }
    let meta =
        fs::symlink_metadata(custom_path).map_err(|e| format!("stat custom_agents.json: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err("custom_agents.json cannot be a symbolic link".to_string());
    }
    if meta.len() > 256 * 1024 {
        return Err("custom_agents.json exceeds 256 KiB limit".to_string());
    }
    let raw =
        fs::read_to_string(custom_path).map_err(|e| format!("reading custom_agents.json: {e}"))?;
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let parsed: Vec<SpecialistSpec> =
        serde_json::from_str(&raw).map_err(|e| format!("malformed custom_agents.json: {e}"))?;
    Ok(parsed)
}

fn save_custom_specialists_at(custom_path: &Path, agents: &[SpecialistSpec]) -> Result<(), String> {
    if let Some(parent) = custom_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("creating custom agents parent dir: {e}"))?;
    }
    let serialized = serde_json::to_vec_pretty(agents)
        .map_err(|e| format!("serializing custom_agents.json: {e}"))?;
    write_atomic(custom_path, &serialized)
}

pub fn list_specialists() -> Result<Vec<SpecialistSpec>, String> {
    let path = default_custom_agents_path()?;
    list_specialists_at(&path)
}

pub fn list_specialists_at(custom_path: &Path) -> Result<Vec<SpecialistSpec>, String> {
    let mut all = builtin_specialists();
    let builtin_ids: BTreeSet<String> = all.iter().map(|s| s.id.clone()).collect();
    for custom in load_custom_specialists_at(custom_path)? {
        if !builtin_ids.contains(&custom.id) {
            all.push(custom);
        }
    }
    Ok(all)
}

pub fn upsert_custom_specialist_at(
    custom_path: &Path,
    mut spec: SpecialistSpec,
) -> Result<SpecialistSpec, String> {
    let id = validate_agent_id(&spec.id)?;
    if builtin_specialists().iter().any(|b| b.id == id) {
        return Err(format!(
            "cannot overwrite system specialist '@{id}'; choose a custom id"
        ));
    }
    spec.id = id;
    spec.name = spec.name.trim().to_string();
    spec.role = spec.role.trim().to_string();
    spec.description = spec.description.trim().to_string();
    if spec.name.is_empty() || spec.role.is_empty() || spec.description.is_empty() {
        return Err("custom specialist name, role, and description must not be empty".to_string());
    }
    spec.created_by = SpecialistCreator::User;

    let mut clean_skills = Vec::new();
    for sk in &spec.default_skills {
        let slug = validate_skill_slug(sk)?;
        if !clean_skills.contains(&slug) {
            clean_skills.push(slug);
        }
    }
    spec.default_skills = clean_skills;

    let known_tools: BTreeSet<String> = ToolRegistry::definitions()
        .into_iter()
        .map(|t| t.name)
        .collect();
    let mut clean_tools = Vec::new();
    for tool in &spec.allowed_tools {
        let t = tool.trim();
        if !known_tools.contains(t) {
            return Err(format!("unknown tool '{t}' in custom specialist allowlist"));
        }
        if !clean_tools.iter().any(|existing: &String| existing == t) {
            clean_tools.push(t.to_string());
        }
    }
    spec.allowed_tools = clean_tools;

    let mut existing = load_custom_specialists_at(custom_path)?;
    if let Some(slot) = existing.iter_mut().find(|s| s.id == spec.id) {
        *slot = spec.clone();
    } else if existing.len() >= MAX_CUSTOM_AGENTS {
        return Err(format!(
            "maximum custom specialist limit ({MAX_CUSTOM_AGENTS}) reached"
        ));
    } else {
        existing.push(spec.clone());
    }
    save_custom_specialists_at(custom_path, &existing)?;
    Ok(spec)
}

pub fn delete_custom_specialist_at(custom_path: &Path, id: &str) -> Result<bool, String> {
    let clean_id = validate_agent_id(id)?;
    if builtin_specialists().iter().any(|b| b.id == clean_id) {
        return Err(format!("system specialist '@{clean_id}' cannot be deleted"));
    }
    let mut existing = load_custom_specialists_at(custom_path)?;
    let before = existing.len();
    existing.retain(|s| s.id != clean_id);
    if existing.len() == before {
        return Ok(false);
    }
    save_custom_specialists_at(custom_path, &existing)?;
    Ok(true)
}

#[derive(Default)]
struct ParsedPromptDirectives {
    mentions: Vec<String>,
    skills: Vec<String>,
    slash_command: Option<String>,
    cleaned_prompt: String,
}

const SUPPORTED_SLASH_COMMANDS: &[&str] = &[
    "/diff",
    "/qa",
    "/review",
    "/security",
    "/defects",
    "/probe",
    "/library",
];

fn trim_token_trailing_punct(tok: &str) -> &str {
    tok.trim_end_matches([',', '.', ';', ':', ')', ']', '?', '!'])
}

fn parse_prompt_directives(
    prompt: &str,
    known_agents: &BTreeSet<String>,
) -> ParsedPromptDirectives {
    let mut out = ParsedPromptDirectives::default();
    let mut kept_words: Vec<&str> = Vec::new();

    for (idx, raw_tok) in prompt.split_whitespace().enumerate() {
        let stripped_lead = raw_tok.trim_start_matches(['(', '[']);
        let core = trim_token_trailing_punct(stripped_lead);

        if idx == 0 {
            let lower_cmd = core.to_ascii_lowercase();
            if SUPPORTED_SLASH_COMMANDS.contains(&lower_cmd.as_str()) {
                out.slash_command = Some(lower_cmd);
                continue;
            }
        }

        if let Some(agent_raw) = core.strip_prefix('@') {
            let candidate = agent_raw.to_ascii_lowercase();
            if !candidate.is_empty() && known_agents.contains(&candidate) {
                if !out.mentions.contains(&candidate) {
                    out.mentions.push(candidate);
                }
                continue;
            }
        }

        if let Some(skill_raw) = core.strip_prefix('#') {
            let candidate = skill_raw.to_ascii_lowercase();
            if validate_skill_slug(&candidate).is_ok() {
                if !out.skills.contains(&candidate) {
                    out.skills.push(candidate);
                }
                continue;
            }
        }

        kept_words.push(raw_tok);
    }

    out.cleaned_prompt = if kept_words.is_empty() {
        prompt.trim().to_string()
    } else {
        kept_words.join(" ")
    };
    out
}

fn contains_word_or_phrase(lower: &str, needle: &str) -> bool {
    if needle.contains(' ') || needle.contains('/') || needle.contains('.') || needle.contains('-')
    {
        return lower.contains(needle);
    }
    lower
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|w| w == needle)
}

fn is_conceptual_knowledge_prompt(lower: &str) -> bool {
    let operational_markers = [
        "run",
        "execute",
        "scan",
        "audit",
        "inspect",
        "replay",
        "verify",
        "probe",
        "check",
        "diff",
        "export",
        "notify",
        "triage",
        "smoke",
        "explore",
        "fixture",
        "fixtures/",
        "src/",
        ".rs",
        ".ts",
        ".cs",
        "branch",
        "commit",
        "head~",
        "127.0.0.1",
        "localhost",
        "bug sheet",
        "winforms",
        "wpf",
    ];
    if operational_markers
        .iter()
        .any(|m| contains_word_or_phrase(lower, m))
    {
        return false;
    }

    let question_starters = [
        "what is ",
        "what are ",
        "what does ",
        "how does ",
        "how do ",
        "why is ",
        "why do ",
        "explain ",
        "define ",
        "describe ",
        "difference between ",
        "when should ",
        "can you explain",
    ];
    let trimmed = lower.trim();
    trimmed.ends_with('?')
        || question_starters
            .iter()
            .any(|prefix| trimmed.starts_with(prefix))
}

fn classify_implicit_intent(prompt: &str) -> (RouteDestination, Vec<String>, String) {
    let lower = prompt.trim().to_ascii_lowercase();
    if lower.is_empty() || is_conceptual_knowledge_prompt(&lower) {
        return (
            RouteDestination::QuickKnowledge,
            svec(&["knowledge"]),
            "classified as conceptual knowledge query without workspace mutation/execution intent"
                .to_string(),
        );
    }

    if [
        "diff",
        "gitops",
        "commit",
        "branch",
        "blast radius",
        "hotspot",
        "co-change",
        "pr",
    ]
    .iter()
    .any(|k| contains_word_or_phrase(&lower, k))
    {
        return (
            RouteDestination::WorkspaceMission,
            svec(&["qe", "review"]),
            "matched GitOps / function-diff / code-review workspace intent".to_string(),
        );
    }

    if [
        "security",
        "secret",
        "secrets",
        "owasp",
        "cors",
        "traversal",
        "dpapi",
        "vulnerability",
        "supply-chain",
        "canary",
    ]
    .iter()
    .any(|k| contains_word_or_phrase(&lower, k))
    {
        return (
            RouteDestination::WorkspaceMission,
            svec(&["security"]),
            "matched security / secret-hygiene / loopback probe intent".to_string(),
        );
    }

    if [
        "wcag",
        "contrast",
        "a11y",
        "accessibility",
        "visual",
        "css",
        "design",
    ]
    .iter()
    .any(|k| contains_word_or_phrase(&lower, k))
    {
        return (
            RouteDestination::WorkspaceMission,
            svec(&["a11y", "qa"]),
            "matched accessibility / WCAG / visual design verification intent".to_string(),
        );
    }

    if [
        "hurl",
        "openapi",
        "endpoint",
        "api",
        "json-rpc",
        "status code",
    ]
    .iter()
    .any(|k| contains_word_or_phrase(&lower, k))
    {
        return (
            RouteDestination::WorkspaceMission,
            svec(&["api"]),
            "matched HTTP API contract / schema verification intent".to_string(),
        );
    }

    if [
        "performance",
        "latency",
        "p95",
        "slow",
        "benchmark",
        "throughput",
    ]
    .iter()
    .any(|k| contains_word_or_phrase(&lower, k))
    {
        return (
            RouteDestination::WorkspaceMission,
            svec(&["perf"]),
            "matched latency / p95 performance verification intent".to_string(),
        );
    }

    if [
        "defect",
        "defects",
        "bug sheet",
        "triage",
        "duplicate",
        "recurrence",
        "teams",
        "webhook",
        "notify",
    ]
    .iter()
    .any(|k| contains_word_or_phrase(&lower, k))
    {
        return (
            RouteDestination::WorkspaceMission,
            svec(&["triage", "report"]),
            "matched defect triage / bug-sheet / notification intent".to_string(),
        );
    }

    if [
        "architecture",
        "cycle",
        "dead code",
        "boundary",
        "source-index",
        "source graph",
    ]
    .iter()
    .any(|k| contains_word_or_phrase(&lower, k))
    {
        return (
            RouteDestination::WorkspaceMission,
            svec(&["architect", "qe"]),
            "matched architecture boundary / source-graph audit intent".to_string(),
        );
    }

    if ["release", "go/no-go", "sign-off", "pilot"]
        .iter()
        .any(|k| contains_word_or_phrase(&lower, k))
    {
        return (
            RouteDestination::WorkspaceMission,
            svec(&["release"]),
            "matched release readiness gate intent".to_string(),
        );
    }

    (
        RouteDestination::WorkspaceMission,
        svec(&["qa"]),
        "routed operational workspace verification prompt to @qa".to_string(),
    )
}

fn route_slash_command(slash: &str) -> (RouteDestination, Vec<String>, String) {
    match slash {
        "/diff" => (
            RouteDestination::WorkspaceMission,
            svec(&["qe", "review"]),
            "routed via /diff slash command".to_string(),
        ),
        "/qa" => (
            RouteDestination::WorkspaceMission,
            svec(&["qa"]),
            "routed via /qa slash command".to_string(),
        ),
        "/review" => (
            RouteDestination::WorkspaceMission,
            svec(&["review", "qe"]),
            "routed via /review slash command".to_string(),
        ),
        "/security" => (
            RouteDestination::WorkspaceMission,
            svec(&["security"]),
            "routed via /security slash command".to_string(),
        ),
        "/defects" => (
            RouteDestination::WorkspaceMission,
            svec(&["triage", "report"]),
            "routed via /defects slash command".to_string(),
        ),
        "/probe" => (
            RouteDestination::WorkspaceMission,
            svec(&["qa", "architect"]),
            "routed via /probe slash command".to_string(),
        ),
        "/library" => (
            RouteDestination::QuickKnowledge,
            svec(&["knowledge"]),
            "routed via /library slash command".to_string(),
        ),
        _ => (
            RouteDestination::WorkspaceMission,
            svec(&["qa"]),
            "routed via fallback slash command".to_string(),
        ),
    }
}

fn bound_utf8_prefix(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Smart Intent Router & Mention Parser.
pub fn route_prompt(prompt: &str) -> OrchestrationPlan {
    let custom_agents = default_custom_agents_path().ok();
    let builtin_skills = builtin_skills_dir()
        .unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("skills"));
    let custom_skills = custom_skills_dir()
        .unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join(".qa-data/skills"));
    route_prompt_at(
        prompt,
        custom_agents.as_deref(),
        &builtin_skills,
        &custom_skills,
    )
}

pub fn route_prompt_at(
    prompt: &str,
    custom_agents_path: Option<&Path>,
    builtin_skills_dir: &Path,
    custom_skills_dir: &Path,
) -> OrchestrationPlan {
    let catalog = match custom_agents_path {
        Some(p) => list_specialists_at(p).unwrap_or_else(|_| builtin_specialists()),
        None => builtin_specialists(),
    };
    let enabled_agents: Vec<SpecialistSpec> = catalog.into_iter().filter(|a| a.enabled).collect();
    let known_ids: BTreeSet<String> = enabled_agents.iter().map(|a| a.id.clone()).collect();

    let directives = parse_prompt_directives(prompt, &known_ids);

    let (mut destination, selected_ids, reason) = if !directives.mentions.is_empty() {
        let dest = if directives.mentions.len() == 1
            && directives.mentions[0] == "knowledge"
            && directives.slash_command.is_none()
            && directives.skills.is_empty()
        {
            RouteDestination::QuickKnowledge
        } else {
            RouteDestination::WorkspaceMission
        };
        let why = format!(
            "explicit specialist mention(s): {}",
            directives
                .mentions
                .iter()
                .map(|m| format!("@{m}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        (dest, directives.mentions.clone(), why)
    } else if let Some(ref slash) = directives.slash_command {
        route_slash_command(slash)
    } else {
        classify_implicit_intent(&directives.cleaned_prompt)
    };

    // Attaching an explicit execution playbook elevates a prompt to WorkspaceMission unless /library was used.
    if !directives.skills.is_empty()
        && destination == RouteDestination::QuickKnowledge
        && directives.slash_command.as_deref() != Some("/library")
    {
        destination = RouteDestination::WorkspaceMission;
    }

    let selected_specs: Vec<&SpecialistSpec> = selected_ids
        .iter()
        .filter_map(|id| enabled_agents.iter().find(|s| &s.id == id))
        .collect();

    // Order skill candidates: explicit #skills first, then each specialist's default_skills.
    let mut candidate_skill_slugs: Vec<String> = Vec::new();
    for explicit_sk in &directives.skills {
        if !candidate_skill_slugs.contains(explicit_sk) {
            candidate_skill_slugs.push(explicit_sk.clone());
        }
    }
    for spec in &selected_specs {
        for def_sk in &spec.default_skills {
            if !candidate_skill_slugs.contains(def_sk) {
                candidate_skill_slugs.push(def_sk.clone());
            }
        }
    }

    let mut loaded_skills: Vec<SkillDocument> = Vec::new();
    let mut skill_bytes_used = 0usize;
    let mut skill_prompt_block = String::new();

    for slug in &candidate_skill_slugs {
        if let Ok(Some(doc)) = get_skill_at(builtin_skills_dir, custom_skills_dir, slug) {
            let section_header = format!("\n\n### Attached Skill Playbook: #{}\n", doc.name);
            let remaining = MAX_ATTACHED_SKILLS_BYTES.saturating_sub(skill_bytes_used);
            if remaining <= section_header.len() + 32 {
                break;
            }
            let body_budget = remaining - section_header.len();
            let bounded_body = bound_utf8_prefix(&doc.body, body_budget);
            skill_prompt_block.push_str(&section_header);
            skill_prompt_block.push_str(bounded_body);
            skill_bytes_used += section_header.len() + bounded_body.len();
            loaded_skills.push(doc);
        }
    }

    let attached_skills: Vec<String> = loaded_skills.iter().map(|d| d.name.clone()).collect();

    let mut risk_tier = SpecialistRiskTier::ReadOnly;
    let mut allowed_tools: Vec<String> = Vec::new();
    for spec in &selected_specs {
        if spec.risk_tier > risk_tier {
            risk_tier = spec.risk_tier;
        }
        for tool_name in &spec.allowed_tools {
            if !allowed_tools.contains(tool_name) {
                allowed_tools.push(tool_name.clone());
            }
        }
    }

    let mut sys = include_str!("../../prompts/agent/specialist.md")
        .trim_end()
        .to_owned();
    if !selected_specs.is_empty() {
        sys.push_str("\n\n## Active Specialist Persona(s)");
        for spec in &selected_specs {
            sys.push_str(&format!(
                "\n- **@{} ({})** — {}: {}",
                spec.id, spec.name, spec.role, spec.description
            ));
        }
    }
    if !skill_prompt_block.is_empty() {
        sys.push_str("\n\n## Active Skill Playbooks");
        sys.push_str(&skill_prompt_block);
    }

    let all_defs = ToolRegistry::definitions();
    let allow_set: BTreeSet<&str> = allowed_tools.iter().map(String::as_str).collect();
    let filtered_tools: Vec<ToolDefinition> =
        if destination == RouteDestination::QuickKnowledge && allowed_tools.is_empty() {
            Vec::new()
        } else {
            all_defs
                .into_iter()
                .filter(|t| allow_set.contains(t.name.as_str()))
                .collect()
        };

    OrchestrationPlan {
        destination,
        selected_agents: selected_ids,
        attached_skills,
        explicit_mentions: directives.mentions,
        explicit_skills: directives.skills,
        slash_command: directives.slash_command,
        cleaned_prompt: directives.cleaned_prompt,
        reason,
        risk_tier,
        system_prompt: sys,
        allowed_tools,
        filtered_tools,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SPEC_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempAgentsEnv {
        dir: PathBuf,
        agents_json: PathBuf,
        custom_skills: PathBuf,
    }

    impl TempAgentsEnv {
        fn new(tag: &str) -> Self {
            let pid = std::process::id();
            let seq = SPEC_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("qa_forge_specs_{tag}_{pid}_{seq}"));
            let _ = fs::remove_dir_all(&dir);
            let custom_skills = dir.join("skills");
            fs::create_dir_all(&custom_skills).expect("create custom skills dir");
            let agents_json = dir.join("custom_agents.json");
            Self {
                dir,
                agents_json,
                custom_skills,
            }
        }
    }

    impl Drop for TempAgentsEnv {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn defines_all_twelve_prebuilt_specialists_and_persists_custom_agents() {
        let env = TempAgentsEnv::new("catalog");
        let builtins = builtin_specialists();
        assert_eq!(builtins.len(), 12);

        let custom = SpecialistSpec {
            id: "billing-auditor".to_string(),
            name: "Billing Invariant Auditor".to_string(),
            role: "Minor-Unit Rounding Specialist".to_string(),
            description: "Audits invoice and discount rounding invariants.".to_string(),
            default_skills: vec!["core-oracle-evidence".to_string()],
            allowed_tools: vec![
                "business_oracle".to_string(),
                "audit_log_verify".to_string(),
            ],
            risk_tier: SpecialistRiskTier::LocalAction,
            enabled: true,
            created_by: SpecialistCreator::User,
        };
        let saved =
            upsert_custom_specialist_at(&env.agents_json, custom).expect("save custom agent");
        assert_eq!(saved.id, "billing-auditor");

        let all = list_specialists_at(&env.agents_json).expect("list all agents");
        assert_eq!(all.len(), 13);

        // Cannot overwrite or delete system specialists.
        assert!(delete_custom_specialist_at(&env.agents_json, "qa").is_err());
        assert!(delete_custom_specialist_at(&env.agents_json, "billing-auditor").unwrap());
        assert_eq!(list_specialists_at(&env.agents_json).unwrap().len(), 12);
    }

    #[test]
    fn parses_mentions_skills_and_routes_knowledge_vs_workspace_missions() {
        let env = TempAgentsEnv::new("router");
        let builtin_skills = builtin_skills_dir().expect("builtin skills");

        // 1. Explicit @agent + #skill attachment
        let explicit = route_prompt_at(
            "@security #sec-localhost-probes Audit CORS headers on localhost fixture",
            Some(&env.agents_json),
            &builtin_skills,
            &env.custom_skills,
        );
        assert_eq!(explicit.destination, RouteDestination::WorkspaceMission);
        assert_eq!(explicit.selected_agents, vec!["security"]);
        assert_eq!(explicit.explicit_mentions, vec!["security"]);
        assert_eq!(explicit.explicit_skills, vec!["sec-localhost-probes"]);
        assert!(
            explicit
                .attached_skills
                .contains(&"sec-localhost-probes".to_string())
        );
        assert!(
            explicit
                .system_prompt
                .contains("Loopback HTTP Security Headers")
        );
        assert!(
            explicit
                .filtered_tools
                .iter()
                .all(|t| explicit.allowed_tools.contains(&t.name))
        );

        // 2. Pure conceptual question -> QuickKnowledge + @knowledge + zero mutating tools
        let conceptual = route_prompt_at(
            "What is WCAG 2.2 AA contrast ratio for normal body text?",
            Some(&env.agents_json),
            &builtin_skills,
            &env.custom_skills,
        );
        assert_eq!(conceptual.destination, RouteDestination::QuickKnowledge);
        assert_eq!(conceptual.selected_agents, vec!["knowledge"]);
        assert!(conceptual.filtered_tools.is_empty());

        // 3. Implicit operational diff prompt -> WorkspaceMission + ["qe", "review"]
        let diff_plan = route_prompt_at(
            "Analyze the branch commit diff and blast radius for src/business_oracle.rs",
            Some(&env.agents_json),
            &builtin_skills,
            &env.custom_skills,
        );
        assert_eq!(diff_plan.destination, RouteDestination::WorkspaceMission);
        assert_eq!(diff_plan.selected_agents, vec!["qe", "review"]);

        // 4. Slash command routing (/defects)
        let slash_plan = route_prompt_at(
            "/defects export executive bug sheet",
            Some(&env.agents_json),
            &builtin_skills,
            &env.custom_skills,
        );
        assert_eq!(slash_plan.slash_command.as_deref(), Some("/defects"));
        assert_eq!(slash_plan.selected_agents, vec!["triage", "report"]);
        assert_eq!(slash_plan.risk_tier, SpecialistRiskTier::ExternalNotify);
    }
}
