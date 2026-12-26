use super::provider::ToolDefinition;
use crate::{
    backend_logs, browser, business_oracle, design, explorer, observability, performance,
    pilot_report, probe, scenario, source_graph, tauri, windows,
};
use serde_json::{Map, Value, json};
use std::path::{Component, Path, PathBuf};

pub(crate) const MAX_TOOL_OUTPUT_BYTES: usize = 16 * 1024;
const MAX_TOOL_ERROR_BYTES: usize = 512;
const TRUNCATED_SUFFIX: &str = "\n...[truncated]";
const APPROVED_PROBE_FIXTURES: &[&str] = &["web", "tauri", "winforms", "wpf"];
const ALLOWED_BROKEN_MODES: &[&str] = &["wrong_identity", "broken_search", "slow_search"];

// Serialize through a capped writer. For a large record set retain a whole
// suffix (including the decisive last record) and account for all omissions.
pub(crate) fn bounded_json(mut value: Value, limit: usize) -> String {
    fn fits(value: &Value, limit: usize) -> Option<String> {
        let mut bytes = vec![0; limit];
        let mut writer = std::io::Cursor::new(bytes.as_mut_slice());
        serde_json::to_writer(&mut writer, value).ok()?;
        let used = writer.position() as usize;
        bytes.truncate(used);
        String::from_utf8(bytes).ok()
    }
    if let Some(text) = fits(&value, limit) {
        return text;
    }
    let limitation = || {
        json!({"status":"context_limit","error":"Complete evidence cannot fit the context limit"})
            .to_string()
    };
    if value.is_array() {
        value = json!({"records":value});
    }
    let Some(key) = [
        "records",
        "hits",
        "matches",
        "results",
        "matched_rules",
        "items",
    ]
    .into_iter()
    .find(|k| value[k].is_array()) else {
        return limitation();
    };
    let Value::Array(records) = value[key].take() else {
        return limitation();
    };
    let prior = value["omitted"].as_u64().unwrap_or_default();
    let total = prior.saturating_add(records.len() as u64);
    value[key] = Value::Array(Vec::new());
    value["omitted"] = json!(total);
    let Some(envelope) = fits(&value, limit) else {
        return limitation();
    };
    let mut remaining = limit - envelope.len();
    let mut kept = Vec::new();
    for row in records.into_iter().rev() {
        let Some(encoded) = fits(&row, remaining) else {
            break;
        };
        let used = encoded.len() + usize::from(!kept.is_empty());
        if used > remaining {
            break;
        }
        remaining -= used;
        kept.push(row);
    }
    if kept.is_empty() {
        return limitation();
    }
    kept.reverse();
    value["omitted"] = json!(total - kept.len() as u64);
    value[key] = Value::Array(kept);
    fits(&value, limit).unwrap_or_else(limitation)
}

fn encode_output(value: &impl serde::Serialize) -> Result<String, String> {
    serde_json::to_value(value)
        .map(|v| bounded_json(v, MAX_TOOL_OUTPUT_BYTES))
        .map_err(|e| e.to_string())
}

pub(crate) fn bound_output_bytes(out: String, max_bytes: usize) -> String {
    if out.len() <= max_bytes {
        return out;
    }
    if let Ok(value) = serde_json::from_str::<Value>(&out) {
        return bounded_json(value, max_bytes);
    }
    let budget = max_bytes.saturating_sub(TRUNCATED_SUFFIX.len());
    let mut end = budget.min(out.len());
    while end > 0 && !out.is_char_boundary(end) {
        end -= 1;
    }
    let mut truncated = out[..end].to_string();
    truncated.push_str(TRUNCATED_SUFFIX);
    truncated
}

pub(crate) fn sanitize_tool_error(err: &str) -> String {
    let mut cleaned = String::with_capacity(err.len().min(MAX_TOOL_ERROR_BYTES));
    let mut prev_space = false;
    for ch in err.chars() {
        let mapped = if ch.is_control() { ' ' } else { ch };
        if mapped == ' ' {
            if !prev_space && !cleaned.is_empty() {
                cleaned.push(' ');
            }
            prev_space = true;
        } else {
            cleaned.push(mapped);
            prev_space = false;
        }
    }
    let mut cleaned = cleaned.trim().to_string();

    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    if !manifest_dir.is_empty() {
        cleaned = cleaned.replace(manifest_dir, "<repo>");
    }
    if let Ok(canonical_repo) = std::fs::canonicalize(manifest_dir) {
        let canon_str = canonical_repo.to_string_lossy();
        if !canon_str.is_empty() {
            cleaned = cleaned.replace(canon_str.as_ref(), "<repo>");
        }
        if let Some(stripped) = canon_str.strip_prefix(r"\\?\") {
            cleaned = cleaned.replace(stripped, "<repo>");
        }
    }

    for env_key in [
        "GEMINI_API_KEY",
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "NVIDIA_API_KEY",
        "OPENCODE_API_KEY",
        "QA_AI_API_KEY",
    ] {
        if let Ok(secret) = std::env::var(env_key) {
            cleaned = crate::ai::scrub_secret(&cleaned, Some(&secret));
        }
    }

    bound_output_bytes(cleaned, MAX_TOOL_ERROR_BYTES)
}

pub struct ToolRegistry;

impl super::AgentTools for ToolRegistry {
    fn definitions(&self) -> Vec<ToolDefinition> {
        Self::definitions()
    }

    fn validate(&self, name: &str, arguments: &Value) -> Result<(), String> {
        Self::validate_args(name, arguments)
    }

    fn execute(&self, name: &str, arguments: &Value) -> Result<String, String> {
        Self::execute(name, arguments)
    }
}

type ToolValidator = fn(&str, &Map<String, Value>) -> Result<(), String>;
type ToolExecutor = fn(&str, &Value) -> Result<String, String>;

struct RegisteredTool {
    definition: ToolDefinition,
    validate: ToolValidator,
    execute: ToolExecutor,
}

impl ToolRegistry {
    fn registrations() -> &'static [RegisteredTool] {
        static TOOLS: std::sync::LazyLock<Box<[RegisteredTool]>> = std::sync::LazyLock::new(|| {
            Box::new([
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "probe_project".into(),
                        description:
                            "Read-only inspection of an approved synthetic fixture's QA manifests.".into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "project_dir": {
                                    "type": "string",
                                    "minLength": 1,
                                    "maxLength": 512,
                                    "description": "Approved synthetic fixture path (e.g. fixtures/web)"
                                }
                            },
                            "required": ["project_dir"]
                        }),
                        read_only: true,
                        requires_approval: false,
                    },
                    validate: |name, obj| {
                        reject_unknown_keys(name, obj, &["project_dir"])?;
                        let dir = require_non_empty_str(name, obj, "project_dir", 512)?;
                        if dir.contains('\0') {
                            return Err("tool 'probe_project' project_dir contains NUL byte".into());
                        }
                        Ok(())
                    },
                    execute: |_, args| {
                        let dir = args
                            .get("project_dir")
                            .and_then(Value::as_str)
                            .ok_or("probe_project requires project_dir")?;
                        let canonical_fixture = resolve_approved_probe_fixture_dir(dir)?;
                        let res = probe::probe_project(&canonical_fixture)?;
                        encode_output(&res)
                    },
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "pilot_report".into(),
                        description: "Read-only consolidated local QA report from .qa-data.".into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {}
                        }),
                        read_only: true,
                        requires_approval: false,
                    },
                    validate: |name, obj| reject_unknown_keys(name, obj, &[]),
                    execute: |_, _args| {
                        let res = pilot_report::render()?;
                        encode_output(&res)
                    },
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "incidents_read".into(),
                        description: "Read-only observability incident summary for an optional run_id."
                            .into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "run_id": { "type": "string", "minLength": 1, "maxLength": 128 }
                            }
                        }),
                        read_only: true,
                        requires_approval: false,
                    },
                    validate: |name, obj| {
                        reject_unknown_keys(name, obj, &["run_id"])?;
                        if let Some(val) = obj.get("run_id") {
                            let run_id = val.as_str().ok_or_else(|| {
                                "tool 'incidents_read' run_id must be a string".to_string()
                            })?;
                            if run_id.is_empty() || run_id.len() > 128 {
                                return Err(
                                    "tool 'incidents_read' run_id must be 1..=128 bytes".to_string()
                                );
                            }
                            if run_id == "."
                                || run_id == ".."
                                || !run_id
                                    .chars()
                                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                            {
                                return Err(
                                    "tool 'incidents_read' run_id contains invalid characters".to_string()
                                );
                            }
                        }
                        Ok(())
                    },
                    execute: |_, args| {
                        let run_id = args.get("run_id").and_then(Value::as_str);
                        let res = observability::incidents_read(run_id)?;
                        encode_output(&res)
                    },
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "source_index".into(),
                        description: "Index the approved Tauri fixture source graph into local SQLite."
                            .into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {}
                        }),
                        read_only: false,
                        requires_approval: true,
                    },
                    validate: |name, obj| reject_unknown_keys(name, obj, &[]),
                    execute: |_, _args| {
                        let repo = std::fs::canonicalize(env!("CARGO_MANIFEST_DIR"))
                            .map_err(|e| format!("locating repository: {e}"))?;
                        let fixture = repo.join("fixtures").join("tauri");
                        if std::fs::canonicalize(&fixture).ok().as_deref() != Some(fixture.as_path()) {
                            return Err("approved Tauri source fixture is missing or redirected".into());
                        }
                        let data = repo.join(".qa-data");
                        let cache = data.join("source-index");
                        for dir in [&data, &cache] {
                            match std::fs::create_dir(dir) {
                                Ok(()) => (),
                                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                                Err(e) => return Err(format!("creating source index directory: {e}")),
                            }
                            if !dir.is_dir() || std::fs::canonicalize(dir).ok().as_ref() != Some(dir) {
                                return Err("source index directory is redirected or unavailable".into());
                            }
                        }
                        let res =
                            source_graph::index(&fixture, &cache.join("tauri.sqlite3"), "working-tree")?;
                        encode_output(&res)
                    },
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "business_oracle".into(),
                        description: "Run the deterministic HTTP/SQLite business oracle verification."
                            .into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {}
                        }),
                        read_only: false,
                        requires_approval: true,
                    },
                    validate: |name, obj| reject_unknown_keys(name, obj, &[]),
                    execute: |_, _args| {
                        let res = business_oracle::verify()?;
                        encode_output(&res)
                    },
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "backend_logs_scan".into(),
                        description: "Scan Rust (tracing/panic) or Python (FastAPI/Django/Flask) server logs with secret redaction and incident deduplication.".into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "path": { "type": "string", "description": "Path to backend log file" },
                                "framework": { "type": "string", "description": "auto|rust-tracing|fastapi|django|flask|jsonl" },
                                "request_id": { "type": "string", "description": "Optional request_id filter" }
                            },
                            "required": ["path"]
                        }),
                        read_only: true,
                        requires_approval: false,
                    },
                    validate: |name, obj| {
                        reject_unknown_keys(name, obj, &["path", "framework", "request_id"])?;
                        let _ = require_non_empty_str(name, obj, "path", 512)?;
                        if let Some(val) = obj.get("framework") {
                            let s = val.as_str().ok_or("framework must be a string")?;
                            let _ = backend_logs::BackendFramework::parse_hint(s)?;
                        }
                        if let Some(val) = obj.get("request_id")
                            && val.as_str().is_none_or(|s| s.is_empty() || s.len() > 128)
                        {
                            return Err("request_id must be a non-empty string <= 128 bytes".into());
                        }
                        Ok(())
                    },
                    execute: |_, args| {
                        let path = args
                            .get("path")
                            .and_then(Value::as_str)
                            .ok_or("backend_logs_scan requires path")?;
                        let hint = match args.get("framework").and_then(Value::as_str) {
                            Some(f) => backend_logs::BackendFramework::parse_hint(f)?,
                            None => None,
                        };
                        let req_id = args.get("request_id").and_then(Value::as_str);
                        let res = backend_logs::scan_backend_logs(Path::new(path), hint, req_id)?;
                        encode_output(&res)
                    },
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "audit_log_verify".into(),
                        description: "Verify target JSONL audit log contains expected actor/action/resource events with zero secret leaks.".into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "path": { "type": "string" },
                                "action": { "type": "string" },
                                "actor": { "type": "string" },
                                "resource_id": { "type": "string" },
                                "request_id": { "type": "string" }
                            },
                            "required": ["path", "action", "actor", "resource_id"]
                        }),
                        read_only: true,
                        requires_approval: false,
                    },
                    validate: |name, obj| {
                        reject_unknown_keys(
                            name,
                            obj,
                            &["path", "action", "actor", "resource_id", "request_id"],
                        )?;
                        let _ = require_non_empty_str(name, obj, "path", 512)?;
                        let _ = require_non_empty_str(name, obj, "action", 128)?;
                        let _ = require_non_empty_str(name, obj, "actor", 128)?;
                        let _ = require_non_empty_str(name, obj, "resource_id", 128)?;
                        if let Some(val) = obj.get("request_id")
                            && val.as_str().is_none_or(|s| s.is_empty() || s.len() > 128)
                        {
                            return Err("request_id must be a non-empty string <= 128 bytes".into());
                        }
                        Ok(())
                    },
                    execute: |_, args| {
                        let path = args
                            .get("path")
                            .and_then(Value::as_str)
                            .ok_or("audit_log_verify requires path")?;
                        let exp = backend_logs::audit::AuditExpectation {
                            action: args
                                .get("action")
                                .and_then(Value::as_str)
                                .ok_or("audit_log_verify requires action")?
                                .to_string(),
                            actor: args
                                .get("actor")
                                .and_then(Value::as_str)
                                .ok_or("audit_log_verify requires actor")?
                                .to_string(),
                            resource_id: args
                                .get("resource_id")
                                .and_then(Value::as_str)
                                .ok_or("audit_log_verify requires resource_id")?
                                .to_string(),
                            request_id: args
                                .get("request_id")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            allowed_statuses: Vec::new(),
                        };
                        let res = backend_logs::audit::verify_audit_log(Path::new(path), &[exp])?;
                        encode_output(&res)
                    },
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "browser_inspect".into(),
                        description: "Inspect the approved web fixture DOM/AX tree via CDP.".into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "timeout_ms": {
                                    "type": "integer",
                                    "minimum": browser::MIN_BROWSER_TIMEOUT_MS,
                                    "maximum": browser::MAX_BROWSER_TIMEOUT_MS
                                }
                            }
                        }),
                        read_only: false,
                        requires_approval: true,
                    },
                    validate: validate_browser_timeout,
                    execute: |_, args| {
                        let timeout_ms = args
                            .get("timeout_ms")
                            .and_then(Value::as_u64)
                            .unwrap_or(browser::DEFAULT_BROWSER_TIMEOUT_MS);
                        let res = browser::dom::run_browser_inspect(timeout_ms, None)?;
                        encode_output(&res)
                    },
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "design_review".into(),
                        description: "Run offline deterministic UI/UX design rules on the web fixture."
                            .into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "timeout_ms": {
                                    "type": "integer",
                                    "minimum": browser::MIN_BROWSER_TIMEOUT_MS,
                                    "maximum": browser::MAX_BROWSER_TIMEOUT_MS
                                }
                            }
                        }),
                        read_only: false,
                        requires_approval: true,
                    },
                    validate: validate_browser_timeout,
                    execute: |_, args| {
                        let timeout_ms = args
                            .get("timeout_ms")
                            .and_then(Value::as_u64)
                            .unwrap_or(browser::DEFAULT_BROWSER_TIMEOUT_MS);
                        let res = design::run_browser_design_review(
                            timeout_ms,
                            crate::ai::AiRunMode::Disabled,
                            None,
                        )?;
                        encode_output(&res)
                    },
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "run_scenario".into(),
                        description: "Run the builtin login-search web scenario against the web fixture."
                            .into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "broken_mode": {
                                    "type": "string",
                                    "enum": ALLOWED_BROKEN_MODES
                                }
                            }
                        }),
                        read_only: false,
                        requires_approval: true,
                    },
                    validate: |name, obj| {
                        reject_unknown_keys(name, obj, &["broken_mode"])?;
                        if let Some(val) = obj.get("broken_mode") {
                            let mode = val.as_str().ok_or_else(|| {
                                "tool 'run_scenario' broken_mode must be a string".to_string()
                            })?;
                            if !ALLOWED_BROKEN_MODES.contains(&mode) {
                                return Err(format!(
                                    "tool 'run_scenario' broken_mode '{mode}' is not allowed"
                                ));
                            }
                        }
                        Ok(())
                    },
                    execute: |_, args| {
                        let broken = args.get("broken_mode").and_then(Value::as_str);
                        let def = scenario::builtin_login_search_scenario(broken);
                        let secrets = browser::act::SecretStore::with_synthetic_defaults();
                        let res = scenario::execute_approved_scenario(&def, &secrets)?;
                        encode_output(&res)
                    },
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "explore_web".into(),
                        description: "Run bounded web exploration on the approved web-nav profile.".into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "max_states": { "type": "integer", "minimum": 1, "maximum": 50 },
                                "max_actions": { "type": "integer", "minimum": 1, "maximum": 100 }
                            }
                        }),
                        read_only: false,
                        requires_approval: true,
                    },
                    validate: |name, obj| {
                        reject_unknown_keys(name, obj, &["max_states", "max_actions"])?;
                        optional_u64_in_range(name, obj, "max_states", 1, 50)?;
                        optional_u64_in_range(name, obj, "max_actions", 1, 100)?;
                        Ok(())
                    },
                    execute: |_, args| {
                        let mut bounds = explorer::ExploreBounds::default();
                        if let Some(ms) = args.get("max_states").and_then(Value::as_u64) {
                            bounds.max_states = ms as usize;
                        }
                        if let Some(ma) = args.get("max_actions").and_then(Value::as_u64) {
                            bounds.max_actions = ma as usize;
                        }
                        explorer::validate_explore_bounds(explorer::APPROVED_EXPLORE_PROFILE_ID, &bounds)?;
                        let res = explorer::run_bounded_explore(
                            explorer::APPROVED_EXPLORE_PROFILE_ID,
                            bounds,
                            crate::ai::AiRunMode::Disabled,
                            None,
                        )?;
                        encode_output(&res)
                    },
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "performance_check".into(),
                        description: "Run the S7b web fixture latency baseline comparison.".into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {}
                        }),
                        read_only: false,
                        requires_approval: true,
                    },
                    validate: |name, obj| reject_unknown_keys(name, obj, &[]),
                    execute: |_, _args| {
                        let res = performance::measure()?;
                        encode_output(&res)
                    },
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "windows_smoke".into(),
                        description: "Run Windows desktop UIA smoke test on winforms or wpf fixture."
                            .into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "target": { "type": "string", "enum": ["winforms", "wpf"] }
                            },
                            "required": ["target"]
                        }),
                        read_only: false,
                        requires_approval: true,
                    },
                    validate: |name, obj| {
                        reject_unknown_keys(name, obj, &["target"])?;
                        let target = require_non_empty_str(name, obj, "target", 32)?;
                        if !matches!(target, "winforms" | "wpf") {
                            return Err(format!("invalid windows target '{target}'"));
                        }
                        Ok(())
                    },
                    execute: |_, args| {
                        let target = match args.get("target").and_then(Value::as_str) {
                            Some("winforms") => windows::WinTargetKind::Winforms,
                            Some("wpf") => windows::WinTargetKind::Wpf,
                            other => return Err(format!("invalid windows target: {other:?}")),
                        };
                        let res = windows::run_windows_smoke(
                            target,
                            windows::WinBuildConfig::Debug,
                            windows::DEFAULT_WINDOWS_TIMEOUT_MS,
                        )?;
                        encode_output(&res)
                    },
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "tauri_run".into(),
                        description: "Run the Tauri WebView2 + native dialog workflow.".into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "timeout_ms": { "type": "integer", "minimum": 1, "maximum": 60_000 }
                            }
                        }),
                        read_only: false,
                        requires_approval: true,
                    },
                    validate: |name, obj| {
                        reject_unknown_keys(name, obj, &["timeout_ms"])?;
                        optional_u64_in_range(name, obj, "timeout_ms", 1, 60_000)?;
                        Ok(())
                    },
                    execute: |_, args| {
                        let timeout_ms = args
                            .get("timeout_ms")
                            .and_then(Value::as_u64)
                            .unwrap_or(30_000);
                        let res = tauri::run_tauri_e2e_workflow(timeout_ms)?;
                        encode_output(&res)
                    },
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "gitops_function_diff".into(),
                        description:
                            "Read-only Tree-sitter function-level semantic diff between two git revisions."
                                .into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "base_rev": { "type": "string", "minLength": 1, "maxLength": 128 },
                                "head_rev": { "type": "string", "minLength": 1, "maxLength": 128 }
                            }
                        }),
                        read_only: true,
                        requires_approval: false,
                    },
                    validate: |name, obj| {
                        reject_unknown_keys(name, obj, &["base_rev", "head_rev"])?;
                        if let Some(v) = obj.get("base_rev")
                            && v.as_str().is_none_or(|s| s.is_empty() || s.len() > 128)
                        {
                            return Err("base_rev must be 1..=128 bytes".into());
                        }
                        if let Some(v) = obj.get("head_rev")
                            && v.as_str().is_none_or(|s| s.is_empty() || s.len() > 128)
                        {
                            return Err("head_rev must be 1..=128 bytes".into());
                        }
                        Ok(())
                    },
                    execute: execute_mcp_tool,
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "qe_arch_boundaries".into(),
                        description:
                            "Read-only Tarjan SCC circular dependency and architectural layer boundary check."
                                .into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {}
                        }),
                        read_only: true,
                        requires_approval: false,
                    },
                    validate: |name, obj| reject_unknown_keys(name, obj, &[]),
                    execute: execute_mcp_tool,
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "sec_git_secret_scan".into(),
                        description:
                            "Read-only redacted git history credential leak and lockfile dependency audit."
                                .into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {}
                        }),
                        read_only: true,
                        requires_approval: false,
                    },
                    validate: |name, obj| reject_unknown_keys(name, obj, &[]),
                    execute: execute_mcp_tool,
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "qa_bug_sheet".into(),
                        description: "Export a SHA-256 deduplicated defects Bug Sheet report.".into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {}
                        }),
                        read_only: false,
                        requires_approval: true,
                    },
                    validate: |name, obj| reject_unknown_keys(name, obj, &[]),
                    execute: execute_mcp_tool,
                },
                RegisteredTool {
                    definition: ToolDefinition {
                        name: "search_knowledge".into(),
                        description:
                            "Read-only grounded search across Repo Knowledge Library FTS5 snapshots and QA rules."
                                .into(),
                        parameters: json!({
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "query": { "type": "string", "minLength": 1, "maxLength": 256 }
                            },
                            "required": ["query"]
                        }),
                        read_only: true,
                        requires_approval: false,
                    },
                    validate: |name, obj| {
                        reject_unknown_keys(name, obj, &["query"])?;
                        let _ = require_non_empty_str(name, obj, "query", 256)?;
                        Ok(())
                    },
                    execute: execute_mcp_tool,
                },
            ])
        });
        &TOOLS
    }

    fn registration(name: &str) -> Option<&'static RegisteredTool> {
        Self::registrations()
            .iter()
            .find(|tool| tool.definition.name == name)
    }

    pub fn definitions() -> Vec<ToolDefinition> {
        Self::registrations()
            .iter()
            .map(|tool| tool.definition.clone())
            .collect()
    }

    pub fn find(name: &str) -> Option<ToolDefinition> {
        Self::registration(name).map(|tool| tool.definition.clone())
    }

    pub fn validate_args(name: &str, args: &Value) -> Result<(), String> {
        if let Some(result) = super::project_chat::validate(name, args) {
            return result;
        }
        let obj = args
            .as_object()
            .ok_or_else(|| format!("tool '{name}' arguments must be a JSON object"))?;
        let tool = Self::registration(name).ok_or_else(|| format!("unknown tool '{name}'"))?;
        (tool.validate)(name, obj)
    }

    pub fn execute(name: &str, args: &Value) -> Result<String, String> {
        Self::validate_args(name, args).map_err(|error| sanitize_tool_error(&error))?;
        let tool = Self::registration(name)
            .ok_or_else(|| sanitize_tool_error(&format!("unknown tool '{name}'")))?;
        (tool.execute)(name, args)
            .map(|output| bound_output_bytes(output, MAX_TOOL_OUTPUT_BYTES))
            .map_err(|error| sanitize_tool_error(&error))
    }
}

fn validate_browser_timeout(name: &str, obj: &Map<String, Value>) -> Result<(), String> {
    reject_unknown_keys(name, obj, &["timeout_ms"])?;
    optional_u64_in_range(
        name,
        obj,
        "timeout_ms",
        browser::MIN_BROWSER_TIMEOUT_MS,
        browser::MAX_BROWSER_TIMEOUT_MS,
    )?;
    Ok(())
}

fn execute_mcp_tool(name: &str, args: &Value) -> Result<String, String> {
    let value = crate::mcp_tools::call_tool(
        crate::mcp_tools::McpGroup::Full,
        crate::mcp_tools::McpScope::Dev,
        name,
        args,
    )
    .map_err(|(_, error)| error)?;
    encode_output(&value)
}

fn reject_unknown_keys(
    tool: &str,
    obj: &Map<String, Value>,
    allowed: &[&str],
) -> Result<(), String> {
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("tool '{tool}' does not accept argument '{key}'"));
        }
    }
    Ok(())
}

fn require_non_empty_str<'a>(
    tool: &str,
    obj: &'a Map<String, Value>,
    field: &str,
    max_len: usize,
) -> Result<&'a str, String> {
    let val = obj
        .get(field)
        .ok_or_else(|| format!("tool '{tool}' requires '{field}'"))?;
    let s = val
        .as_str()
        .ok_or_else(|| format!("tool '{tool}' '{field}' must be a string"))?;
    if s.is_empty() || s.len() > max_len {
        return Err(format!(
            "tool '{tool}' '{field}' must be 1..={max_len} bytes"
        ));
    }
    Ok(s)
}

fn optional_u64_in_range(
    tool: &str,
    obj: &Map<String, Value>,
    field: &str,
    min: u64,
    max: u64,
) -> Result<(), String> {
    let Some(val) = obj.get(field) else {
        return Ok(());
    };
    let n = val
        .as_u64()
        .ok_or_else(|| format!("tool '{tool}' '{field}' must be a non-negative integer"))?;
    if !(min..=max).contains(&n) {
        return Err(format!(
            "tool '{tool}' '{field}' must be between {min} and {max}"
        ));
    }
    Ok(())
}

fn resolve_approved_probe_fixture_dir(raw: &str) -> Result<PathBuf, String> {
    let repo = std::fs::canonicalize(env!("CARGO_MANIFEST_DIR"))
        .map_err(|e| format!("locating repository: {e}"))?;
    let fixtures_root = repo.join("fixtures");
    let fixtures_meta = std::fs::symlink_metadata(&fixtures_root)
        .map_err(|_| "approved fixtures root is unavailable".to_string())?;
    if fixtures_meta.file_type().is_symlink()
        || !fixtures_meta.is_dir()
        || std::fs::canonicalize(&fixtures_root).ok().as_ref() != Some(&fixtures_root)
    {
        return Err("approved fixtures root is redirected or unavailable".into());
    }

    let raw_path = Path::new(raw);
    let candidate = if raw_path.is_absolute() {
        raw_path.to_path_buf()
    } else {
        let mut rel = PathBuf::new();
        for comp in raw_path.components() {
            match comp {
                Component::Normal(part) => rel.push(part),
                Component::CurDir => {}
                Component::ParentDir | Component::Prefix(_) | Component::RootDir => {
                    return Err("probe_project path traversal is not allowed".into());
                }
            }
        }
        repo.join(rel)
    };

    let meta = std::fs::symlink_metadata(&candidate)
        .map_err(|_| "probe_project path is not an approved synthetic fixture".to_string())?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("probe_project path is redirected or not a directory".into());
    }

    let canonical = std::fs::canonicalize(&candidate)
        .map_err(|_| "probe_project path could not be canonicalized".to_string())?;
    let canon_no_verbatim = canonical
        .to_str()
        .and_then(|s| s.strip_prefix(r"\\?\"))
        .map(Path::new)
        .unwrap_or(canonical.as_path());
    if canonical != candidate && canon_no_verbatim != candidate {
        return Err("probe_project path traversal or reparse redirection is not allowed".into());
    }

    let approved = APPROVED_PROBE_FIXTURES.iter().any(|name| {
        let expected = fixtures_root.join(name);
        std::fs::canonicalize(&expected).ok().as_ref() == Some(&expected) && canonical == expected
    });
    if !approved {
        return Err("probe_project allows only approved synthetic fixture roots".into());
    }

    Ok(canonical)
}
