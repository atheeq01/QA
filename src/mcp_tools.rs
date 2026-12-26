use crate::run_progress::RunProgress;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

mod handlers;
mod schema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpScope {
    Dev,
    Qa,
    Support,
}

impl McpScope {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "dev" => Ok(Self::Dev),
            "qa" => Ok(Self::Qa),
            "support" => Ok(Self::Support),
            other => Err(format!(
                "invalid MCP scope '{other}'; expected 'dev', 'qa', or 'support'"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dev => "dev",
            Self::Qa => "qa",
            Self::Support => "support",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpGroup {
    Full,
    GitOps,
    Browser,
    Desktop,
    Qe,
    Security,
    Oracle,
    Knowledge,
}

impl McpGroup {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "full" | "all" => Ok(Self::Full),
            "gitops" => Ok(Self::GitOps),
            "browser" => Ok(Self::Browser),
            "desktop" => Ok(Self::Desktop),
            "qe" => Ok(Self::Qe),
            "security" => Ok(Self::Security),
            "oracle" | "oracles" => Ok(Self::Oracle),
            "knowledge" => Ok(Self::Knowledge),
            other => Err(format!(
                "invalid MCP group '{other}'; expected full|gitops|browser|desktop|qe|security|oracle|knowledge"
            )),
        }
    }

    pub fn server_name(self) -> &'static str {
        match self {
            Self::Full => "qa-forge-full",
            Self::GitOps => "qa-forge-gitops",
            Self::Browser => "qa-forge-browser-cdp",
            Self::Desktop => "qa-forge-desktop-uia",
            Self::Qe => "qa-forge-qe",
            Self::Security => "qa-forge-security",
            Self::Oracle => "qa-forge-oracle",
            Self::Knowledge => "qa-forge-knowledge",
        }
    }

    fn matches_group_label(self, label: &str) -> bool {
        match self {
            Self::Full => true,
            Self::GitOps => label == "gitops",
            Self::Browser => label == "browser",
            Self::Desktop => label == "desktop",
            Self::Qe => label == "qe",
            Self::Security => label == "security",
            Self::Oracle => label == "oracle" || label == "outcomes" || label == "observability",
            Self::Knowledge => label == "knowledge",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolCatalogEntry {
    pub name: String,
    pub group: String,
    pub scopes: Vec<String>,
    pub risk_tier: String,
    pub requires_approval: bool,
    pub senior_project_exclusive: bool,
    pub description: String,
    pub input_schema: Value,
}

type ToolHandler = fn(&Map<String, Value>, &RunProgress) -> Result<Value, String>;
type SupportHandler = fn(&Map<String, Value>) -> Result<Value, (bool, String)>;

struct Registration {
    meta: McpToolCatalogEntry,
    invoke: ToolHandler,
    support: Option<SupportRegistration>,
}

struct SupportRegistration {
    invoke: SupportHandler,
    listing: Option<SupportListing>,
}

struct SupportListing {
    description: &'static str,
    input_schema: Value,
}

impl McpToolCatalogEntry {
    fn handled_by(self, invoke: ToolHandler) -> Registration {
        Registration {
            meta: self,
            invoke,
            support: None,
        }
    }
}

impl Registration {
    fn in_support(mut self, invoke: SupportHandler, listing: Option<SupportListing>) -> Self {
        self.support = Some(SupportRegistration { invoke, listing });
        self
    }
}

fn entry(
    name: &str,
    group: &str,
    scopes: &[&str],
    risk_tier: &str,
    approval_and_project_scope: (bool, bool),
    description: &str,
    input_schema: Value,
) -> McpToolCatalogEntry {
    let (requires_approval, senior_project_exclusive) = approval_and_project_scope;
    McpToolCatalogEntry {
        name: name.to_string(),
        group: group.to_string(),
        scopes: scopes.iter().map(|s| (*s).to_string()).collect(),
        risk_tier: risk_tier.to_string(),
        requires_approval,
        senior_project_exclusive,
        description: description.to_string(),
        input_schema,
    }
}

fn obj_schema(props: Value, required: &[&str]) -> Value {
    if required.is_empty() {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": props
        })
    } else {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": required,
            "properties": props
        })
    }
}

/// Catalog of the owned custom QA Forge MCP `2025-11-25` tools.
pub fn full_catalog() -> Vec<McpToolCatalogEntry> {
    registrations()
        .iter()
        .map(|tool| tool.meta.clone())
        .collect()
}

fn registrations() -> &'static [Registration] {
    static TOOLS: std::sync::LazyLock<Vec<Registration>> =
        std::sync::LazyLock::new(registered_tools);
    &TOOLS
}

fn registered_tools() -> Vec<Registration> {
    vec![
        // Outcomes & Observability (8)
        entry(
            "evaluate_outcomes",
            "outcomes",
            &["dev", "qa"],
            "read_only",
            (false, true),
            "Validate and summarize a typed QA Forge OutcomeSummaryInput payload (schema_version 1).",
            obj_schema(
                json!({
                    "schema_version": { "type": "integer", "const": 1 },
                    "tests": { "type": "array", "minItems": 1 }
                }),
                &["schema_version", "tests"],
            ),
        ).handled_by(handlers::evaluate_outcomes),
        entry(
            "monitor_start",
            "observability",
            &["dev", "qa"],
            "local_action",
            (false, true),
            "Attach an observability monitor cursor to an owned QA Forge runtime process.",
            obj_schema(
                json!({
                    "run_id": { "type": "string", "minLength": 1 },
                    "workspace_id": { "type": "string", "minLength": 1 }
                }),
                &[],
            ),
        ).handled_by(handlers::monitor_start),
        entry(
            "logs_read",
            "observability",
            &["dev", "qa"],
            "read_only",
            (false, true),
            "Read bounded, cursor-indexed, secret-redacted stdout/stderr lines from an owned run.",
            obj_schema(
                json!({
                    "run_id": { "type": "string" },
                    "stream": { "type": "string", "enum": ["stdout", "stderr"] },
                    "cursor": { "type": "integer", "minimum": 0 },
                    "max_lines": { "type": "integer", "minimum": 1, "maximum": 200 },
                    "level": { "type": "string", "enum": ["info", "warn", "error"] }
                }),
                &["stream"],
            ),
        ).handled_by(handlers::logs_read),
        entry(
            "process_status",
            "observability",
            &["dev", "qa"],
            "read_only",
            (false, true),
            "Inspect owned process liveness (PID + creation time identity).",
            obj_schema(json!({ "run_id": { "type": "string" } }), &[]),
        ).handled_by(handlers::process_status),
        entry(
            "health_read",
            "observability",
            &["dev", "qa"],
            "read_only",
            (false, true),
            "Probe loopback health identity for an owned web-dev run.",
            obj_schema(
                json!({
                    "run_id": { "type": "string" },
                    "timeout_ms": { "type": "integer", "minimum": 1, "maximum": 10000 }
                }),
                &[],
            ),
        ).handled_by(handlers::health_read),
        entry(
            "incidents_read",
            "observability",
            &["dev", "qa"],
            "read_only",
            (false, true),
            "Classify crashes, hangs, protocol errors, expected validation rejections, and lost collectors.",
            obj_schema(json!({ "run_id": { "type": "string" } }), &[]),
        ).handled_by(handlers::incidents_read),
        entry(
            "trace_read",
            "observability",
            &["dev", "qa"],
            "read_only",
            (false, true),
            "Read bounded step-correlated trace spans for an owned run.",
            obj_schema(
                json!({
                    "run_id": { "type": "string" },
                    "step_id": { "type": "string" }
                }),
                &[],
            ),
        ).handled_by(handlers::trace_read),
        entry(
            "monitor_stop",
            "observability",
            &["dev", "qa"],
            "local_action",
            (false, true),
            "Stop an active observability monitor session and record final byte offsets.",
            obj_schema(
                json!({ "monitor_id": { "type": "string" } }),
                &["monitor_id"],
            ),
        ).handled_by(handlers::monitor_stop),
        // GitOps Function-Level AST Diff & Trajectory (6)
        entry(
            "gitops_function_diff",
            "gitops",
            &["dev", "qa"],
            "read_only",
            (false, true),
            "Tree-sitter semantic function-by-function diff across Rust, TS/TSX, JS, Python, and C# without checkout.",
            obj_schema(
                json!({
                    "repo": { "type": "string" },
                    "base_rev": { "type": "string" },
                    "head_rev": { "type": "string" }
                }),
                &[],
            ),
        ).handled_by(handlers::gitops_function_diff),
        entry(
            "gitops_impact_test_plan",
            "gitops",
            &["dev", "qa"],
            "read_only",
            (false, true),
            "Compute AST blast-radius symbols, impacted UI data-testid controls, and recommended QA checks from a function diff.",
            obj_schema(
                json!({
                    "repo": { "type": "string" },
                    "base_rev": { "type": "string" },
                    "head_rev": { "type": "string" }
                }),
                &[],
            ),
        ).handled_by(handlers::gitops_impact_test_plan),
        entry(
            "co_changed",
            "gitops",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "Find companion files that historically co-change together with a target path.",
            obj_schema(
                json!({
                    "repo": { "type": "string" },
                    "path": { "type": "string", "minLength": 1 },
                    "max_commits": { "type": "integer", "minimum": 1, "maximum": 200 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                }),
                &["path"],
            ),
        ).handled_by(handlers::co_changed),
        entry(
            "qe_commit_trajectory",
            "gitops",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "Analyze commit trajectory, fixup/revert churn ratio, hotspot files, and cross-author overlaps.",
            obj_schema(
                json!({
                    "repo": { "type": "string" },
                    "max_commits": { "type": "integer", "minimum": 1, "maximum": 200 }
                }),
                &[],
            ),
        ).handled_by(handlers::qe_commit_trajectory),
        entry(
            "pr_readiness_report",
            "gitops",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "Compute deterministic PR readiness gate combining function diff, complexity spikes, and missing co-changed companions.",
            obj_schema(
                json!({
                    "repo": { "type": "string" },
                    "base_rev": { "type": "string" },
                    "head_rev": { "type": "string" }
                }),
                &[],
            ),
        ).handled_by(handlers::pr_readiness_report),
        entry(
            "project_crawl",
            "knowledge",
            &["dev","qa"],
            "read_only",
            (false,false),
            "Refresh the registered project's source graph and inventory README evidence, entry points, UI routes and declared MCP tools without launching processes.",
            obj_schema(json!({"workspace_id":{"type":"string"}}), &["workspace_id"]),
        ).handled_by(handlers::project_crawl),
        entry(
            "project_crawl_ui",
            "browser",
            &["qa"],
            "local_action",
            (true,false),
            "Analyze the registered test project and inspect up to 12 local pages using graph routes and visible links. No form submission.",
            obj_schema(json!({"workspace_id":{"type":"string"},"confirmed":{"type":"boolean"}}), &["workspace_id","confirmed"]),
        ).handled_by(handlers::project_crawl_ui),
        entry(
            "project_plan_cases",
            "knowledge",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "Index the selected project and draft source-backed cases for the requested workflow.",
            obj_schema(
                json!({
                    "workspace_id":{"type":"string"},
                    "browser_only":{"type":"boolean"},
                    "question":{"type":"string"},
                    "focus":{"type":"array","items":{"type":"object"}},
                    "history_hints":{"type":"array","items":{"type":"string"}}
                }),
                &["workspace_id", "question"],
            ),
        ).handled_by(handlers::project_plan_cases),
        entry(
            "project_explain_source",
            "knowledge",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "Explain matching function bodies in a registered project with source and call-site evidence.",
            obj_schema(
                json!({"workspace_id":{"type":"string"},"question":{"type":"string"}}),
                &["workspace_id", "question"],
            ),
        ).handled_by(handlers::project_explain_source),
        entry(
            "project_review_source",
            "qe",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "Run the bounded code-quality scan in a registered project.",
            obj_schema(json!({"workspace_id":{"type":"string"}}), &["workspace_id"]),
        ).handled_by(handlers::project_review_source),
        entry(
            "project_review_trace",
            "qe",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "Trace callers, affected tests, and provenance-tagged edges for a symbol at a specific snapshot.",
            obj_schema(
                json!({
                    "workspace_id":{"type":"string"},
                    "symbol_id":{"type":"string"},
                    "snapshot":{"type":"string"},
                    "max_depth":{"type":"integer","minimum":1,"maximum":5}
                }),
                &["workspace_id", "symbol_id", "snapshot"],
            ),
        ).handled_by(handlers::project_review_trace),
        entry(
            "project_review_page",
            "browser",
            &["dev", "qa"],
            "local_action",
            (true, false),
            "Check an explicitly supplied loopback page and capture its returned HTML and accessibility evidence.",
            obj_schema(
                json!({"workspace_id":{"type":"string"},"goal":{"type":"string"},"web":{"type":"object"}}),
                &["workspace_id", "goal", "web"],
            ),
        ).handled_by(handlers::project_review_page),
        entry(
            "project_run_universal_qa",
            "browser",
            &["qa"],
            "local_action",
            (true, false),
            "Run QA for a registered project. Set web.engine to react for adaptive browser QA, with an optional loopback web.url. The browser mode uses fresh DOM evidence and an ACP or cloud provider.",
            obj_schema(
                json!({
                    "workspace_id":{"type":"string"},
                    "goal":{"type":"string"},
                    "confirmed":{"type":"boolean"},
                    "web":{"type":["object","null"]},
                    "qa_brief":{"type":"string"},
                    "history_context":{"type":"string"}
                }),
                &["workspace_id", "goal", "confirmed"],
            ),
        ).handled_by(handlers::project_run_universal_qa),
        entry(
            "project_clear_cache",
            "knowledge",
            &["dev", "qa"],
            "local_action",
            (false, false),
            "Clear rebuildable source indexes and cached knowledge graphs for the selected project.",
            obj_schema(
                json!({
                    "workspace_id":{"type":"string","minLength":1},
                    "include_profiles":{"type":"boolean"}
                }),
                &["workspace_id"],
            ),
        ).handled_by(handlers::project_clear_cache),
        entry(
            "approved_web_replay",
            "browser",
            &["dev", "qa"],
            "local_action",
            (true, true),
            "Run the approved WEB-FORM-001 synthetic workflow and capture browser evidence.",
            obj_schema(
                json!({"confirmed":{"type":"boolean","const":true}}),
                &["confirmed"],
            ),
        ).handled_by(handlers::approved_web_replay),
        entry(
            "project_compare_revisions",
            "gitops",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "Compare two revisions of a registered project without changing its checkout.",
            obj_schema(
                json!({"workspace_id":{"type":"string"},"base":{"type":"string"},"head":{"type":"string"}}),
                &["workspace_id", "base", "head"],
            ),
        ).handled_by(handlers::project_compare_revisions),
        entry(
            "cdp_dom_ax_snapshot",
            "browser",
            &["dev", "qa"],
            "local_action",
            (true, true),
            "Capture DOM and Accessibility tree snapshot from the approved web fixture over owned Rust CDP (zero Playwright).",
            obj_schema(
                json!({
                    "timeout_ms": { "type": "integer", "minimum": 1000, "maximum": 60000 },
                    "url": { "type": "string", "minLength": 1 }
                }),
                &[],
            ),
        ).handled_by(handlers::cdp_dom_ax_snapshot),
        entry(
            "cdp_style_contrast_audit",
            "browser",
            &["dev", "qa"],
            "local_action",
            (true, true),
            "Run deterministic computed CSS provenance and WCAG contrast checks via owned Rust CDP (zero axe-core).",
            obj_schema(
                json!({
                    "timeout_ms": { "type": "integer", "minimum": 1000, "maximum": 60000 },
                    "url": { "type": "string", "minLength": 1 }
                }),
                &[],
            ),
        ).handled_by(handlers::cdp_style_contrast_audit),
        entry(
            "qa_visual_diff",
            "browser",
            &["dev", "qa"],
            "local_action",
            (false, true),
            "Compare baseline vs current PNG screenshots pixel-by-pixel using QA Forge's owned PNG engine and emit diff regions.",
            obj_schema(
                json!({
                    "baseline_path": { "type": "string", "minLength": 1 },
                    "current_path": { "type": "string", "minLength": 1 },
                    "threshold_pct": { "type": "number", "minimum": 0.0, "maximum": 100.0 }
                }),
                &["baseline_path", "current_path"],
            ),
        ).handled_by(handlers::qa_visual_diff),
        // Owned Native Windows Desktop UIA (2)
        entry(
            "uia_desktop_contracts",
            "desktop",
            &["dev", "qa"],
            "read_only",
            (false, true),
            "Validate versioned Rust <-> C# Windows UIA JSON contracts and golden fixtures (zero FlaUI).",
            obj_schema(json!({}), &[]),
        ).handled_by(handlers::uia_desktop_contracts),
        entry(
            "uia_desktop_smoke",
            "desktop",
            &["dev", "qa"],
            "local_action",
            (true, true),
            "Execute owned C# Windows UIA inspection & smoke check on approved WinForms or WPF fixture.",
            obj_schema(
                json!({
                    "target": { "type": "string", "enum": ["winforms", "wpf"] }
                }),
                &["target"],
            ),
        ).handled_by(handlers::uia_desktop_smoke),
        // QE & AST Architecture (3)
        entry(
            "qe_arch_boundaries",
            "qe",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "Detect Tarjan SCC circular module imports and architectural layer boundary violations.",
            obj_schema(
                json!({
                    "target": { "type": "string" }
                }),
                &[],
            ),
        ).handled_by(handlers::qe_arch_boundaries),
        entry(
            "qe_code_quality",
            "qe",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "Scan Tree-sitter cyclomatic complexity hotspots, cross-file duplicate function bodies, and unreferenced private symbols.",
            obj_schema(
                json!({
                    "target": { "type": "string" }
                }),
                &[],
            ),
        ).handled_by(handlers::qe_code_quality),
        entry(
            "qe_recommend_constraint",
            "qe",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "Recommend the strongest mechanical constraint (type invariant, Tier-0 AST check, QA rule, or skill) for a defect pattern.",
            obj_schema(
                json!({
                    "defect_summary": { "type": "string", "minLength": 1 },
                    "can_encode_in_type_or_api": { "type": "boolean" },
                    "syntactically_detectable": { "type": "boolean" },
                    "business_or_workflow_postcondition": { "type": "boolean" },
                    "recurrence_count": { "type": "integer", "minimum": 1 }
                }),
                &["defect_summary"],
            ),
        ).handled_by(handlers::qe_recommend_constraint),
        // Loopback HTTP headers and supply-chain audit
        entry(
            "qa_security_probes",
            "security",
            &["dev", "qa"],
            "local_action",
            (false, false),
            "Audit response security headers via a normal GET on a loopback base URL.",
            obj_schema(
                json!({
                    "base_url": { "type": "string", "minLength": 1 }
                }),
                &["base_url"],
            ),
        ).handled_by(handlers::qa_security_probes),
        entry(
            "sec_git_secret_scan",
            "security",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "Scan read-only git history for credential leaks (always redacted) and audit lockfiles for forbidden dependencies.",
            obj_schema(
                json!({
                    "repo": { "type": "string" },
                    "max_commits": { "type": "integer", "minimum": 1, "maximum": 50 }
                }),
                &[],
            ),
        ).handled_by(handlers::sec_git_secret_scan),
        // Deterministic Oracles, Defects & Guarded Notify (5)
        entry(
            "oracle_business_verify",
            "oracle",
            &["dev", "qa"],
            "local_action",
            (true, true),
            "Run QA Forge's independent HTTP + SQLite minor-unit financial business oracle.",
            obj_schema(json!({}), &[]),
        ).handled_by(handlers::oracle_business_verify),
        entry(
            "oracle_backend_logs_scan",
            "oracle",
            &["dev", "qa"],
            "read_only",
            (false, true),
            "Scan Rust/FastAPI/Django/Flask/JSONL server logs with secret redaction and incident deduplication.",
            obj_schema(
                json!({
                    "path": { "type": "string", "minLength": 1 },
                    "framework": { "type": "string" },
                    "request_id": { "type": "string" }
                }),
                &["path"],
            ),
        ).handled_by(handlers::oracle_backend_logs_scan),
        entry(
            "oracle_audit_log_verify",
            "oracle",
            &["dev", "qa"],
            "read_only",
            (false, true),
            "Verify target JSONL audit log contains expected actor/action/resource events with zero secret leaks.",
            obj_schema(
                json!({
                    "path": { "type": "string", "minLength": 1 },
                    "action": { "type": "string", "minLength": 1 },
                    "actor": { "type": "string", "minLength": 1 },
                    "resource_id": { "type": "string", "minLength": 1 },
                    "request_id": { "type": "string" }
                }),
                &["path", "action", "actor", "resource_id"],
            ),
        ).handled_by(handlers::oracle_audit_log_verify),
        entry(
            "qa_bug_sheet",
            "oracle",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "Export SHA-256 deduplicated Defects Bug Sheet (Markdown, CSV, HTML).",
            obj_schema(
                json!({
                    "severity": { "type": "string", "enum": ["critical", "high", "medium", "low"] },
                    "status": { "type": "string" }
                }),
                &[],
            ),
        ).handled_by(handlers::qa_bug_sheet),
        entry(
            "notify_external_webhook",
            "oracle",
            &["dev"],
            "external_notify",
            (true, false),
            "Returns the human-confirmation requirement for Studio webhook delivery.",
            obj_schema(json!({}), &[]),
        ).handled_by(handlers::notify_external_webhook),
        // Knowledge, rules, repository library, and skills
        entry(
            "list_rules",
            "knowledge",
            &["dev", "qa", "support"],
            "read_only",
            (false, false),
            "List versioned QA Forge workspace specification rules and approval states.",
            obj_schema(
                json!({
                    "workspace": { "type": "string", "enum": ["synthetic-billing", "synthetic-ledger"] }
                }),
                &[],
            ),
        ).handled_by(handlers::list_rules).in_support(handlers::support_list_rules, None),
        entry(
            "repo_library_scan",
            "knowledge",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "Index a repository branch via read-only git objects into a SQLite FTS5 Repo Knowledge Library snapshot.",
            obj_schema(
                json!({
                    "repo": { "type": "string" },
                    "branch": { "type": "string" }
                }),
                &[],
            ),
        ).handled_by(handlers::repo_library_scan),
        entry(
            "search_knowledge",
            "knowledge",
            &["dev", "qa", "support"],
            "read_only",
            (false, false),
            "Query indexed Repo Knowledge Library snapshots and approved QA rules with grounded citations.",
            obj_schema(
                json!({
                    "query": { "type": "string", "minLength": 1 },
                    "snapshot_id": { "type": "string" }
                }),
                &["query"],
            ),
        ).handled_by(handlers::search_knowledge).in_support(
            handlers::support_search_knowledge,
            Some(SupportListing {
                description: "Search the approved QA rule catalog.",
                input_schema: obj_schema(
                    json!({"query": {"type": "string", "minLength": 1}}),
                    &["query"],
                ),
            }),
        ),
        entry(
            "repo_branch_delta",
            "knowledge",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "Compare added/modified/deleted files, Markdown docs, and Tree-sitter symbols between two branches without checkout.",
            obj_schema(
                json!({
                    "repo": { "type": "string" },
                    "from_branch": { "type": "string", "minLength": 1 },
                    "to_branch": { "type": "string", "minLength": 1 }
                }),
                &["from_branch", "to_branch"],
            ),
        ).handled_by(handlers::repo_branch_delta),
        entry(
            "list_skills",
            "knowledge",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "List available QA, QE, Security, and Core SKILL.md playbooks.",
            obj_schema(
                json!({
                    "category": { "type": "string", "enum": ["qa", "qe", "security", "core"] }
                }),
                &[],
            ),
        ).handled_by(handlers::list_skills),
        entry(
            "get_skill",
            "knowledge",
            &["dev", "qa"],
            "read_only",
            (false, false),
            "Load the full Markdown instructions for a named SKILL.md playbook.",
            obj_schema(
                json!({
                    "name": { "type": "string", "minLength": 1 }
                }),
                &["name"],
            ),
        ).handled_by(handlers::get_skill),
    ]
}

pub fn tools_for(group: McpGroup, scope: McpScope) -> Vec<Value> {
    let scope_str = scope.as_str();
    registrations()
        .iter()
        .filter(|tool| group.matches_group_label(&tool.meta.group))
        .filter(|tool| tool.meta.scopes.iter().any(|scope| scope == scope_str))
        .map(|tool| {
            let support_listing = match (scope, &tool.support) {
                (McpScope::Support, Some(support)) => support.listing.as_ref(),
                _ => None,
            };
            json!({
                "name": tool.meta.name,
                "description": support_listing.map_or(tool.meta.description.as_str(), |listing| listing.description),
                "inputSchema": support_listing.map_or(&tool.meta.input_schema, |listing| &listing.input_schema),
            })
        })
        .collect()
}

pub fn resolve_named_repo_dir(repo_key: Option<&str>) -> Result<(String, PathBuf), String> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (id, path) = crate::workspace::resolve_builtin(manifest, repo_key.unwrap_or("workspace"))?;
    Ok((id.to_owned(), path))
}

pub fn call_tool(
    group: McpGroup,
    scope: McpScope,
    name: &str,
    args_val: &Value,
) -> Result<Value, (bool, String)> {
    call_tool_with_progress(group, scope, name, args_val, &Default::default())
}

pub(crate) fn call_tool_with_progress(
    group: McpGroup,
    scope: McpScope,
    name: &str,
    args_val: &Value,
    progress: &RunProgress,
) -> Result<Value, (bool, String)> {
    progress.check().map_err(|error| (false, error))?;
    let Some(tool) = registrations().iter().find(|tool| tool.meta.name == name) else {
        return Err((true, format!("unknown tool '{name}'")));
    };
    let call = progress.tool_started(&tool.meta.name);
    let started = std::time::Instant::now();
    let result = invoke_registered(tool, group, scope, args_val, progress);
    use crate::run_progress::ToolOutcome;
    let outcome = match &result {
        _ if progress.is_cancelled() => ToolOutcome::Cancelled,
        Ok(_) => ToolOutcome::Completed,
        Err((true, _)) => ToolOutcome::InvalidArguments,
        Err((false, _)) => ToolOutcome::Error,
    };
    progress.tool_finished(call, outcome, started.elapsed());
    result
}

fn invoke_registered(
    tool: &Registration,
    group: McpGroup,
    scope: McpScope,
    args_val: &Value,
    progress: &RunProgress,
) -> Result<Value, (bool, String)> {
    let Some(obj) = args_val.as_object() else {
        return Err((true, "tool arguments must be a JSON object".into()));
    };

    let name = &tool.meta.name;
    let scope_str = scope.as_str();
    if !group.matches_group_label(&tool.meta.group)
        || !tool.meta.scopes.iter().any(|s| s == scope_str)
    {
        return Err((
            true,
            format!("tool '{name}' is not permitted in group={group:?} scope={scope_str}"),
        ));
    }

    let support = if scope == McpScope::Support {
        Some(
            tool.support
                .as_ref()
                .ok_or_else(|| (true, "Tool is unavailable in support scope.".into()))?,
        )
    } else {
        None
    };
    let input_schema = support
        .and_then(|registration| registration.listing.as_ref())
        .map_or(&tool.meta.input_schema, |listing| &listing.input_schema);
    schema::validate(args_val, input_schema, "arguments").map_err(|error| (true, error))?;
    if input_schema["required"]
        .as_array()
        .is_some_and(|fields| fields.iter().any(|field| field == "workspace_id"))
        && obj
            .get("workspace_id")
            .and_then(Value::as_str)
            .is_none_or(|id| id.trim().is_empty())
    {
        return Err((true, "arguments.workspace_id must be nonblank".into()));
    }
    if let Some(support) = support {
        return (support.invoke)(obj);
    }
    let started = std::time::Instant::now();
    crate::studio_log::log(
        "MCP",
        format!("call tool={} group={:?} scope={}", name, group, scope_str,),
    );
    let result = (tool.invoke)(obj, progress).map_err(|err| (false, err));
    let elapsed_ms = started.elapsed().as_millis();
    match &result {
        Ok(_) => crate::studio_log::log(
            "MCP",
            format!("done tool={name} ok=true elapsed={elapsed_ms}ms"),
        ),
        Err((invalid, err)) => crate::studio_log::log(
            "MCP",
            format!(
                "done tool={name} ok=false invalid_args={invalid} elapsed={elapsed_ms}ms err={}",
                crate::studio_log::summarize_text(err, 180)
            ),
        ),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registrations_have_unique_names_and_a_handler_for_every_support_tool() {
        let mut names = std::collections::HashSet::new();
        for tool in registrations() {
            assert!(
                names.insert(&tool.meta.name),
                "duplicate tool {}",
                tool.meta.name
            );
            assert_eq!(
                tool.support.is_some(),
                tool.meta.scopes.iter().any(|scope| scope == "support"),
                "support registration for {}",
                tool.meta.name
            );
        }
    }

    #[test]
    fn support_scope_exposes_only_safe_knowledge_tools() {
        let support_tools = tools_for(McpGroup::Full, McpScope::Support);
        let names: Vec<&str> = support_tools
            .iter()
            .filter_map(|v| v.get("name").and_then(Value::as_str))
            .collect();
        assert_eq!(names, vec!["list_rules", "search_knowledge"]);
        let denied = call_tool(
            McpGroup::Full,
            McpScope::Support,
            "qa_security_probes",
            &json!({"base_url": "http://127.0.0.1:4173"}),
        );
        assert!(denied.is_err());
        assert!(
            call_tool(
                McpGroup::Knowledge,
                McpScope::Support,
                "search_knowledge",
                &json!({"query": "invoice", "snapshot_id": "workspace-head-123"}),
            )
            .is_err()
        );
    }

    #[test]
    fn unconfirmed_external_notify_is_refused_over_mcp() {
        let err = call_tool(
            McpGroup::Full,
            McpScope::Dev,
            "notify_external_webhook",
            &json!({}),
        )
        .expect_err("unconfirmed notify must fail");
        assert!(err.1.contains("REFUSED_UNCONFIRMED"), "got: {:?}", err);
    }

    #[test]
    fn custom_mcp_executes_skills_and_constraint_advisor() {
        let skills_val = call_tool(McpGroup::Full, McpScope::Dev, "list_skills", &json!({}))
            .expect("list_skills ok");
        assert!(skills_val.as_array().is_some_and(|a| a.len() >= 10));

        let rec = call_tool(
            McpGroup::Qe,
            McpScope::Qa,
            "qe_recommend_constraint",
            &json!({
                "defect_summary": "Repeated missing null check in parser",
                "can_encode_in_type_or_api": true,
                "recurrence_count": 3
            }),
        )
        .expect("constraint advisor ok");
        assert_eq!(
            rec.get("kind").and_then(Value::as_str),
            Some("type_or_api_invariant")
        );
    }
}

#[cfg(test)]
#[test]
fn b02_sibling_dispatch_rejects_ambiguous_scope_before_writes() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static WRITES: AtomicUsize = AtomicUsize::new(0);
    for name in ["project_clear_cache", "project_run_universal_qa"] {
        let meta = registrations()
            .iter()
            .find(|r| r.meta.name == name)
            .unwrap()
            .meta
            .clone();
        let double = meta.handled_by(|_, _| {
            WRITES.fetch_add(1, Ordering::SeqCst);
            Ok(json!({}))
        });
        let invoke = |args: &Value| {
            invoke_registered(
                &double,
                McpGroup::Full,
                McpScope::Qa,
                args,
                &RunProgress::default(),
            )
        };
        let mut args = if name == "project_clear_cache" {
            json!({})
        } else {
            json!({"goal":"synthetic","confirmed":true})
        };
        let before = WRITES.load(Ordering::SeqCst);
        assert!(invoke(&args).unwrap_err().0);
        for bad in [json!(" "), Value::Null, json!(42)] {
            args["workspace_id"] = bad;
            assert!(invoke(&args).unwrap_err().0);
        }
        assert_eq!(WRITES.load(Ordering::SeqCst), before);
        args["workspace_id"] = json!("fixture");
        invoke(&args).unwrap();
        assert_eq!(WRITES.load(Ordering::SeqCst), before + 1);
        eprintln!("B02 {name} rejected=4 unsafe_writes=0 valid_writes=1");
    }
}
