use crate::ai::scrub_secret;
use crate::cli::write_atomic;
use crate::observability::redact_log_line;
use crate::runtime::{epoch_ms_now, resolve_qa_data_subdir};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFECTS_SCHEMA_VERSION: u32 = 1;
pub const ALLOWED_AGENT_SOURCES: &[&str] = &["qa", "qe", "review", "security", "api", "oracle"];

const MAX_TEXT_FIELD_BYTES: usize = 16 * 1024;
const MAX_STEPS_COUNT: usize = 64;
const MAX_EVIDENCE_COUNT: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefectSeverity {
    Critical,
    High,
    Medium,
    Low,
}

impl DefectSeverity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Critical => "CRITICAL",
            Self::High => "HIGH",
            Self::Medium => "MEDIUM",
            Self::Low => "LOW",
        }
    }

    pub fn rank(self) -> u8 {
        match self {
            Self::Critical => 0,
            Self::High => 1,
            Self::Medium => 2,
            Self::Low => 3,
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "critical" => Ok(Self::Critical),
            "high" => Ok(Self::High),
            "medium" => Ok(Self::Medium),
            "low" => Ok(Self::Low),
            other => Err(format!(
                "invalid defect severity '{other}'; expected critical, high, medium, or low"
            )),
        }
    }
}

impl fmt::Display for DefectSeverity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefectStatus {
    Open,
    Triaged,
    Notified,
    Fixed,
    Resolved,
    FalsePositive,
}

impl DefectStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Triaged => "triaged",
            Self::Notified => "notified",
            Self::Fixed => "fixed",
            Self::Resolved => "resolved",
            Self::FalsePositive => "false_positive",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "open" => Ok(Self::Open),
            "triaged" => Ok(Self::Triaged),
            "notified" => Ok(Self::Notified),
            "fixed" => Ok(Self::Fixed),
            "resolved" => Ok(Self::Resolved),
            "false_positive" => Ok(Self::FalsePositive),
            other => Err(format!(
                "invalid defect status '{other}'; expected open, triaged, notified, fixed, resolved, or false_positive"
            )),
        }
    }

    pub fn is_dedup_eligible(self) -> bool {
        matches!(self, Self::Open | Self::Triaged)
    }
}

impl fmt::Display for DefectStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefectHistoryEntry {
    pub timestamp_ms: u64,
    pub event: String,
    pub status: DefectStatus,
    pub actor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefectRecord {
    pub id: String,
    pub fingerprint: String,
    pub app_name: String,
    pub branch: String,
    pub commit_sha: String,
    pub tested_date: String,
    pub tested_by: String,
    pub assigned_to: String,
    pub agent_source: String,
    pub severity: DefectSeverity,
    pub status: DefectStatus,
    pub title: String,
    pub expected: String,
    pub actual: String,
    pub repro_steps: Vec<String>,
    pub code_suggestion: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_ref: Option<String>,
    pub evidence_paths: Vec<String>,
    pub recurrence_count: u32,
    pub first_seen_ms: u64,
    pub last_seen_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_teams_at: Option<u64>,
    pub history: Vec<DefectHistoryEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewDefectInput {
    pub app_name: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub commit_sha: String,
    #[serde(default)]
    pub tested_date: String,
    #[serde(default)]
    pub tested_by: String,
    #[serde(default)]
    pub assigned_to: String,
    pub agent_source: String,
    pub severity: DefectSeverity,
    pub title: String,
    pub expected: String,
    pub actual: String,
    #[serde(default)]
    pub repro_steps: Vec<String>,
    #[serde(default)]
    pub code_suggestion: String,
    #[serde(default)]
    pub file_ref: Option<String>,
    #[serde(default)]
    pub evidence_paths: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefectFilter {
    #[serde(default)]
    pub severity: Option<DefectSeverity>,
    #[serde(default)]
    pub status: Option<DefectStatus>,
    #[serde(default)]
    pub agent_source: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamMember {
    pub id: String,
    pub name: String,
    pub role: String,
    pub email: String,
    #[serde(default)]
    pub git_aliases: Vec<String>,
    #[serde(default)]
    pub modules: Vec<String>,
    #[serde(default)]
    pub connector_slot: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BugSheetSeverityCounts {
    pub total: usize,
    pub critical: usize,
    pub high: usize,
    pub medium: usize,
    pub low: usize,
    pub open: usize,
    pub triaged: usize,
    pub notified: usize,
    pub fixed: usize,
    pub resolved: usize,
    pub false_positive: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BugSheetExport {
    pub schema_version: u32,
    pub generated_at_ms: u64,
    pub report_sha256: String,
    pub counts: BugSheetSeverityCounts,
    pub markdown: String,
    pub csv: String,
    pub html: String,
    pub markdown_path: String,
    pub csv_path: String,
    pub html_path: String,
}

pub fn default_defects_db_path() -> Result<PathBuf, String> {
    let dir = resolve_qa_data_subdir("defects")?;
    fs::create_dir_all(&dir).map_err(|e| format!("failed creating .qa-data/defects: {e}"))?;
    if fs::canonicalize(&dir).map_err(|e| e.to_string())? != dir {
        return Err("defects data directory is redirected".to_string());
    }
    Ok(dir.join("defects.sqlite"))
}

pub fn default_reports_dir() -> Result<PathBuf, String> {
    let dir = resolve_qa_data_subdir("reports")?;
    fs::create_dir_all(&dir).map_err(|e| format!("failed creating .qa-data/reports: {e}"))?;
    if fs::canonicalize(&dir).map_err(|e| e.to_string())? != dir {
        return Err("reports data directory is redirected".to_string());
    }
    Ok(dir)
}

fn open_db_at(db_path: &Path) -> Result<Connection, String> {
    if let Some(parent) = db_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed creating defects db parent directory: {e}"))?;
    }
    if let Ok(meta) = fs::symlink_metadata(db_path)
        && meta.file_type().is_symlink()
    {
        return Err("defects SQLite file cannot be a symbolic link".to_string());
    }
    let db = Connection::open(db_path).map_err(|e| format!("opening defects sqlite: {e}"))?;
    db.busy_timeout(Duration::from_secs(3))
        .map_err(|e| format!("setting sqlite busy_timeout: {e}"))?;
    db.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA journal_mode = WAL;
         CREATE TABLE IF NOT EXISTS defect_seq (
             singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
             last_seq INTEGER NOT NULL
         );
         INSERT OR IGNORE INTO defect_seq (singleton, last_seq) VALUES (1, 0);
         CREATE TABLE IF NOT EXISTS defects (
             id TEXT PRIMARY KEY,
             fingerprint TEXT NOT NULL,
             status TEXT NOT NULL,
             severity TEXT NOT NULL,
             agent_source TEXT NOT NULL,
             first_seen_ms INTEGER NOT NULL,
             last_seen_ms INTEGER NOT NULL,
             recurrence_count INTEGER NOT NULL,
             payload TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_defects_fingerprint ON defects(fingerprint);
         CREATE INDEX IF NOT EXISTS idx_defects_status ON defects(status);
         CREATE TABLE IF NOT EXISTS team_members (
             id TEXT PRIMARY KEY,
             name TEXT NOT NULL,
             role TEXT NOT NULL,
             email TEXT NOT NULL,
             payload TEXT NOT NULL
         );",
    )
    .map_err(|e| format!("initializing defects schema: {e}"))?;
    Ok(db)
}

fn normalize_fp_part(raw: &str, normalize_slashes: bool) -> String {
    let mut collapsed = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.trim().chars() {
        let mapped = if normalize_slashes && ch == '\\' {
            '/'
        } else {
            ch.to_ascii_lowercase()
        };
        if mapped.is_whitespace() {
            if !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            collapsed.push(mapped);
            prev_space = false;
        }
    }
    collapsed
}

pub fn compute_defect_fingerprint(
    app_name: &str,
    agent_source: &str,
    title: &str,
    file_ref: Option<&str>,
) -> String {
    let canonical = format!(
        "{}|{}|{}|{}",
        normalize_fp_part(app_name, false),
        normalize_fp_part(agent_source, false),
        normalize_fp_part(title, false),
        normalize_fp_part(file_ref.unwrap_or(""), true),
    );
    sha256_hex(canonical.as_bytes())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn scrub_token_patterns(line: &str) -> String {
    let prefixes = [
        "ghp_",
        "github_pat_",
        "AKIA",
        "AIza",
        "sk-ant-",
        "sk-proj-",
        "xoxb-",
        "xoxp-",
    ];
    let mut result = line.to_string();
    for prefix in prefixes {
        let mut search_from = 0usize;
        while let Some(rel) = result[search_from..].find(prefix) {
            let start = search_from + rel;
            let after_prefix = start + prefix.len();
            let token_end = result[after_prefix..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-')))
                .map(|off| after_prefix + off)
                .unwrap_or(result.len());
            if token_end.saturating_sub(start) >= 12 {
                result.replace_range(start..token_end, "[REDACTED_SECRET]");
                search_from = start + "[REDACTED_SECRET]".len();
            } else {
                search_from = after_prefix;
            }
        }
    }
    result
}

pub fn scrub_defect_text(raw: &str) -> String {
    let bounded = if raw.len() <= MAX_TEXT_FIELD_BYTES {
        raw
    } else {
        let mut end = MAX_TEXT_FIELD_BYTES;
        while end > 0 && !raw.is_char_boundary(end) {
            end -= 1;
        }
        &raw[..end]
    };

    let mut env_scrubbed = bounded.to_string();
    for env_key in [
        "GEMINI_API_KEY",
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "QA_AI_API_KEY",
    ] {
        if let Ok(secret) = std::env::var(env_key) {
            env_scrubbed = scrub_secret(&env_scrubbed, Some(&secret));
        }
    }

    if env_scrubbed.contains("-----BEGIN ") {
        env_scrubbed = "[REDACTED_PRIVATE_KEY_BLOCK]".to_string();
    }

    let mut lines_out = Vec::new();
    for line in env_scrubbed.lines() {
        let leading_ws: String = line
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let trimmed = &line[leading_ws.len()..];
        let (redacted_kv, was_kv_redacted) = redact_log_line(trimmed);
        let base_line = if was_kv_redacted {
            format!("{leading_ws}{redacted_kv}")
        } else {
            line.to_string()
        };
        lines_out.push(scrub_token_patterns(&base_line));
    }
    lines_out.join("\n")
}

fn validate_agent_source(source: &str) -> Result<String, String> {
    let normalized = source.trim().to_ascii_lowercase();
    if ALLOWED_AGENT_SOURCES.contains(&normalized.as_str()) {
        Ok(normalized)
    } else {
        Err(format!(
            "unsupported agent_source '{source}'; expected one of {}",
            ALLOWED_AGENT_SOURCES.join(", ")
        ))
    }
}

fn validate_member_id(id: &str) -> Result<String, String> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err("team member id must be 1..=64 characters".to_string());
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(
            "team member id may only contain ASCII alphanumeric, '-', and '_' characters"
                .to_string(),
        );
    }
    Ok(trimmed.to_string())
}

pub fn record_or_dedup_defect(input: NewDefectInput) -> Result<DefectRecord, String> {
    let db_path = default_defects_db_path()?;
    record_or_dedup_defect_at(&db_path, input)
}

pub fn record_or_dedup_defect_at(
    db_path: &Path,
    input: NewDefectInput,
) -> Result<DefectRecord, String> {
    let agent_source = validate_agent_source(&input.agent_source)?;
    let app_name = scrub_defect_text(input.app_name.trim());
    if app_name.is_empty() {
        return Err("defect app_name must not be empty".to_string());
    }
    let title = scrub_defect_text(input.title.trim());
    if title.is_empty() {
        return Err("defect title must not be empty".to_string());
    }

    let file_ref = input
        .file_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(scrub_defect_text);

    let fingerprint =
        compute_defect_fingerprint(&app_name, &agent_source, &title, file_ref.as_deref());
    let now_ms = epoch_ms_now();

    let branch = {
        let s = scrub_defect_text(input.branch.trim());
        if s.is_empty() { "main".to_string() } else { s }
    };
    let commit_sha = {
        let s = scrub_defect_text(input.commit_sha.trim());
        if s.is_empty() {
            "working-tree".to_string()
        } else {
            s
        }
    };
    let tested_date = {
        let s = scrub_defect_text(input.tested_date.trim());
        if s.is_empty() {
            format!("epoch:{now_ms}")
        } else {
            s
        }
    };
    let tested_by = {
        let s = scrub_defect_text(input.tested_by.trim());
        if s.is_empty() {
            format!("@{agent_source}")
        } else {
            s
        }
    };
    let assigned_to = scrub_defect_text(input.assigned_to.trim());
    let expected = scrub_defect_text(input.expected.trim());
    let actual = scrub_defect_text(input.actual.trim());
    let code_suggestion = scrub_defect_text(&input.code_suggestion);

    let repro_steps: Vec<String> = input
        .repro_steps
        .into_iter()
        .take(MAX_STEPS_COUNT)
        .map(|s| scrub_defect_text(s.trim()))
        .filter(|s| !s.is_empty())
        .collect();

    let mut clean_evidence = Vec::new();
    for ev in input.evidence_paths.into_iter().take(MAX_EVIDENCE_COUNT) {
        let cleaned = scrub_defect_text(ev.trim());
        if !cleaned.is_empty() && !clean_evidence.contains(&cleaned) {
            clean_evidence.push(cleaned);
        }
    }

    let mut db = open_db_at(db_path)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("starting defect transaction: {e}"))?;

    let existing_payload: Option<String> = tx
        .query_row(
            "SELECT payload FROM defects
             WHERE fingerprint = ?1 AND status IN ('open', 'triaged')
             ORDER BY last_seen_ms DESC LIMIT 1",
            params![fingerprint],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("querying existing defect fingerprint: {e}"))?;

    if let Some(raw_json) = existing_payload {
        let mut record: DefectRecord = serde_json::from_str(&raw_json)
            .map_err(|e| format!("corrupt stored defect record: {e}"))?;
        if record.status.is_dedup_eligible() {
            record.recurrence_count = record.recurrence_count.saturating_add(1);
            record.last_seen_ms = now_ms;
            if input.severity.rank() < record.severity.rank() {
                record.severity = input.severity;
            }
            for ev in clean_evidence {
                if record.evidence_paths.len() < MAX_EVIDENCE_COUNT
                    && !record.evidence_paths.contains(&ev)
                {
                    record.evidence_paths.push(ev);
                }
            }
            record.history.push(DefectHistoryEntry {
                timestamp_ms: now_ms,
                event: "recurrence_observed".to_string(),
                status: record.status,
                actor: tested_by,
                note: Some(format!(
                    "Duplicate SHA-256 fingerprint observed (count={})",
                    record.recurrence_count
                )),
            });

            let serialized = serde_json::to_string(&record)
                .map_err(|e| format!("serializing deduplicated defect: {e}"))?;
            tx.execute(
                "UPDATE defects
                 SET severity = ?1, last_seen_ms = ?2, recurrence_count = ?3, payload = ?4
                 WHERE id = ?5",
                params![
                    record.severity.as_str(),
                    record.last_seen_ms as i64,
                    record.recurrence_count,
                    serialized,
                    record.id,
                ],
            )
            .map_err(|e| format!("updating deduplicated defect: {e}"))?;
            tx.commit()
                .map_err(|e| format!("committing deduplicated defect: {e}"))?;
            return Ok(record);
        }
    }

    tx.execute(
        "UPDATE defect_seq SET last_seq = last_seq + 1 WHERE singleton = 1",
        [],
    )
    .map_err(|e| format!("incrementing defect sequence: {e}"))?;
    let seq: i64 = tx
        .query_row(
            "SELECT last_seq FROM defect_seq WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .map_err(|e| format!("reading defect sequence: {e}"))?;
    let id = format!("DEF-{seq:04}");

    let record = DefectRecord {
        id: id.clone(),
        fingerprint: fingerprint.clone(),
        app_name,
        branch,
        commit_sha,
        tested_date,
        tested_by: tested_by.clone(),
        assigned_to,
        agent_source: agent_source.clone(),
        severity: input.severity,
        status: DefectStatus::Open,
        title,
        expected,
        actual,
        repro_steps,
        code_suggestion,
        file_ref,
        evidence_paths: clean_evidence,
        recurrence_count: 1,
        first_seen_ms: now_ms,
        last_seen_ms: now_ms,
        sent_teams_at: None,
        history: vec![DefectHistoryEntry {
            timestamp_ms: now_ms,
            event: "created".to_string(),
            status: DefectStatus::Open,
            actor: tested_by,
            note: None,
        }],
    };

    let serialized =
        serde_json::to_string(&record).map_err(|e| format!("serializing new defect: {e}"))?;
    tx.execute(
        "INSERT INTO defects (
            id, fingerprint, status, severity, agent_source,
            first_seen_ms, last_seen_ms, recurrence_count, payload
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            id,
            fingerprint,
            record.status.as_str(),
            record.severity.as_str(),
            agent_source,
            now_ms as i64,
            now_ms as i64,
            record.recurrence_count,
            serialized,
        ],
    )
    .map_err(|e| format!("inserting defect '{id}': {e}"))?;
    tx.commit()
        .map_err(|e| format!("committing new defect '{id}': {e}"))?;
    Ok(record)
}

pub fn list_defects(filter: &DefectFilter) -> Result<Vec<DefectRecord>, String> {
    let db_path = default_defects_db_path()?;
    list_defects_at(&db_path, filter)
}

pub fn list_defects_at(db_path: &Path, filter: &DefectFilter) -> Result<Vec<DefectRecord>, String> {
    let db = open_db_at(db_path)?;
    let mut stmt = db
        .prepare("SELECT payload FROM defects ORDER BY last_seen_ms DESC, id ASC")
        .map_err(|e| format!("preparing list_defects query: {e}"))?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| format!("executing list_defects query: {e}"))?;

    let source_filter = filter
        .agent_source
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let query_filter = filter
        .query
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    let mut out = Vec::new();
    for raw_res in rows {
        let raw = raw_res.map_err(|e| format!("reading defect row: {e}"))?;
        let record: DefectRecord =
            serde_json::from_str(&raw).map_err(|e| format!("parsing defect row: {e}"))?;
        if let Some(sev) = filter.severity
            && record.severity != sev
        {
            continue;
        }
        if let Some(st) = filter.status
            && record.status != st
        {
            continue;
        }
        if let Some(ref src) = source_filter
            && !record.agent_source.eq_ignore_ascii_case(src)
        {
            continue;
        }
        if let Some(ref q) = query_filter {
            let matches_query = record.id.to_ascii_lowercase().contains(q)
                || record.title.to_ascii_lowercase().contains(q)
                || record.app_name.to_ascii_lowercase().contains(q)
                || record.expected.to_ascii_lowercase().contains(q)
                || record.actual.to_ascii_lowercase().contains(q)
                || record.assigned_to.to_ascii_lowercase().contains(q)
                || record
                    .file_ref
                    .as_deref()
                    .is_some_and(|f| f.to_ascii_lowercase().contains(q));
            if !matches_query {
                continue;
            }
        }
        out.push(record);
    }

    out.sort_by(|a, b| {
        a.severity
            .rank()
            .cmp(&b.severity.rank())
            .then_with(|| b.last_seen_ms.cmp(&a.last_seen_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(out)
}

pub fn get_defect(id: &str) -> Result<Option<DefectRecord>, String> {
    let db_path = default_defects_db_path()?;
    get_defect_at(&db_path, id)
}

pub fn get_defect_at(db_path: &Path, id: &str) -> Result<Option<DefectRecord>, String> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let db = open_db_at(db_path)?;
    let raw_opt: Option<String> = db
        .query_row(
            "SELECT payload FROM defects WHERE id = ?1",
            params![trimmed],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("querying defect '{trimmed}': {e}"))?;
    match raw_opt {
        Some(raw) => {
            let rec = serde_json::from_str(&raw)
                .map_err(|e| format!("parsing defect '{trimmed}': {e}"))?;
            Ok(Some(rec))
        }
        None => Ok(None),
    }
}

pub fn update_defect_status(
    id: &str,
    status: DefectStatus,
    assigned_to: Option<&str>,
    note: Option<&str>,
) -> Result<DefectRecord, String> {
    let db_path = default_defects_db_path()?;
    update_defect_status_at(&db_path, id, status, assigned_to, note)
}

pub fn update_defect_status_at(
    db_path: &Path,
    id: &str,
    status: DefectStatus,
    assigned_to: Option<&str>,
    note: Option<&str>,
) -> Result<DefectRecord, String> {
    let trimmed_id = id.trim();
    if trimmed_id.is_empty() {
        return Err("defect id must not be empty".to_string());
    }
    let mut db = open_db_at(db_path)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("starting status update transaction: {e}"))?;

    let raw: String = tx
        .query_row(
            "SELECT payload FROM defects WHERE id = ?1",
            params![trimmed_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("loading defect '{trimmed_id}': {e}"))?
        .ok_or_else(|| format!("defect '{trimmed_id}' not found"))?;

    let mut record: DefectRecord =
        serde_json::from_str(&raw).map_err(|e| format!("parsing defect '{trimmed_id}': {e}"))?;

    let prev_status = record.status;
    record.status = status;
    if let Some(assignee) = assigned_to {
        record.assigned_to = scrub_defect_text(assignee.trim());
    }
    let now_ms = epoch_ms_now();
    record.last_seen_ms = now_ms;

    let clean_note = note
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(scrub_defect_text);
    record.history.push(DefectHistoryEntry {
        timestamp_ms: now_ms,
        event: format!(
            "status_changed:{}->{}",
            prev_status.as_str(),
            status.as_str()
        ),
        status,
        actor: "operator".to_string(),
        note: clean_note,
    });

    let serialized =
        serde_json::to_string(&record).map_err(|e| format!("serializing defect: {e}"))?;
    tx.execute(
        "UPDATE defects SET status = ?1, last_seen_ms = ?2, payload = ?3 WHERE id = ?4",
        params![status.as_str(), now_ms as i64, serialized, trimmed_id],
    )
    .map_err(|e| format!("updating defect '{trimmed_id}': {e}"))?;
    tx.commit()
        .map_err(|e| format!("committing defect status update: {e}"))?;
    Ok(record)
}

pub fn mark_defect_notified(id: &str, channel_note: &str) -> Result<DefectRecord, String> {
    let db_path = default_defects_db_path()?;
    mark_defect_notified_at(&db_path, id, channel_note)
}

pub fn mark_defect_notified_at(
    db_path: &Path,
    id: &str,
    channel_note: &str,
) -> Result<DefectRecord, String> {
    let trimmed_id = id.trim();
    if trimmed_id.is_empty() {
        return Err("defect id must not be empty".to_string());
    }
    let mut db = open_db_at(db_path)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("starting notify update transaction: {e}"))?;

    let raw: String = tx
        .query_row(
            "SELECT payload FROM defects WHERE id = ?1",
            params![trimmed_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("loading defect '{trimmed_id}': {e}"))?
        .ok_or_else(|| format!("defect '{trimmed_id}' not found"))?;

    let mut record: DefectRecord =
        serde_json::from_str(&raw).map_err(|e| format!("parsing defect '{trimmed_id}': {e}"))?;

    let now_ms = epoch_ms_now();
    record.sent_teams_at = Some(now_ms);
    if matches!(record.status, DefectStatus::Open | DefectStatus::Triaged) {
        record.status = DefectStatus::Notified;
    }
    record.last_seen_ms = now_ms;
    record.history.push(DefectHistoryEntry {
        timestamp_ms: now_ms,
        event: "external_notification_sent".to_string(),
        status: record.status,
        actor: "connector_gate".to_string(),
        note: Some(scrub_defect_text(channel_note.trim())),
    });

    let serialized =
        serde_json::to_string(&record).map_err(|e| format!("serializing notified defect: {e}"))?;
    tx.execute(
        "UPDATE defects SET status = ?1, last_seen_ms = ?2, payload = ?3 WHERE id = ?4",
        params![
            record.status.as_str(),
            now_ms as i64,
            serialized,
            trimmed_id
        ],
    )
    .map_err(|e| format!("updating notified defect '{trimmed_id}': {e}"))?;
    tx.commit()
        .map_err(|e| format!("committing notified defect: {e}"))?;
    Ok(record)
}

pub fn list_team_members_at(db_path: &Path) -> Result<Vec<TeamMember>, String> {
    let db = open_db_at(db_path)?;
    let mut stmt = db
        .prepare("SELECT payload FROM team_members ORDER BY name ASC, id ASC")
        .map_err(|e| format!("preparing team_members query: {e}"))?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| format!("querying team_members: {e}"))?;
    let mut members = Vec::new();
    for raw_res in rows {
        let raw = raw_res.map_err(|e| format!("reading team_member row: {e}"))?;
        let member: TeamMember =
            serde_json::from_str(&raw).map_err(|e| format!("parsing team_member: {e}"))?;
        members.push(member);
    }
    Ok(members)
}

pub fn upsert_team_member_at(db_path: &Path, member: TeamMember) -> Result<TeamMember, String> {
    let id = validate_member_id(&member.id)?;
    let name = scrub_defect_text(member.name.trim());
    if name.is_empty() {
        return Err("team member name must not be empty".to_string());
    }
    let role = scrub_defect_text(member.role.trim());
    let email = scrub_defect_text(member.email.trim());
    let connector_slot = scrub_defect_text(member.connector_slot.trim());

    let mut aliases_set = BTreeSet::new();
    for alias in member.git_aliases {
        let cleaned = scrub_defect_text(alias.trim());
        if !cleaned.is_empty() {
            aliases_set.insert(cleaned);
        }
    }
    let mut modules_set = BTreeSet::new();
    for module in member.modules {
        let cleaned = scrub_defect_text(module.trim());
        if !cleaned.is_empty() {
            modules_set.insert(cleaned);
        }
    }

    let clean_member = TeamMember {
        id: id.clone(),
        name: name.clone(),
        role: role.clone(),
        email: email.clone(),
        git_aliases: aliases_set.into_iter().collect(),
        modules: modules_set.into_iter().collect(),
        connector_slot,
    };

    let serialized = serde_json::to_string(&clean_member)
        .map_err(|e| format!("serializing team member '{id}': {e}"))?;
    let db = open_db_at(db_path)?;
    db.execute(
        "INSERT INTO team_members (id, name, role, email, payload)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            role = excluded.role,
            email = excluded.email,
            payload = excluded.payload",
        params![id, name, role, email, serialized],
    )
    .map_err(|e| format!("upserting team member: {e}"))?;
    Ok(clean_member)
}

pub fn delete_team_member_at(db_path: &Path, id: &str) -> Result<bool, String> {
    let clean_id = validate_member_id(id)?;
    let db = open_db_at(db_path)?;
    let affected = db
        .execute("DELETE FROM team_members WHERE id = ?1", params![clean_id])
        .map_err(|e| format!("deleting team member: {e}"))?;
    Ok(affected > 0)
}

/// RFC-4180 CSV escaping with spreadsheet formula-injection neutralization (`=`, `+`, `-`, `@`, `\t`, `\r`).
pub fn escape_csv_cell(raw: &str) -> String {
    let trimmed_leading = raw.trim_start_matches([' ', '\t']);
    let formula_dangerous = raw.starts_with(['=', '+', '-', '@', '\t', '\r'])
        || trimmed_leading.starts_with(['=', '+', '-', '@']);
    let neutralized = if formula_dangerous {
        format!("'{raw}")
    } else {
        raw.to_string()
    };

    let needs_quotes = formula_dangerous
        || neutralized.contains([',', '"', '\n', '\r'])
        || neutralized.starts_with(' ')
        || neutralized.ends_with(' ');

    if needs_quotes {
        let doubled = neutralized.replace('"', "\"\"");
        format!("\"{doubled}\"")
    } else {
        neutralized
    }
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn summarize_counts(records: &[DefectRecord]) -> BugSheetSeverityCounts {
    let mut counts = BugSheetSeverityCounts {
        total: records.len(),
        ..Default::default()
    };
    for rec in records {
        match rec.severity {
            DefectSeverity::Critical => counts.critical += 1,
            DefectSeverity::High => counts.high += 1,
            DefectSeverity::Medium => counts.medium += 1,
            DefectSeverity::Low => counts.low += 1,
        }
        match rec.status {
            DefectStatus::Open => counts.open += 1,
            DefectStatus::Triaged => counts.triaged += 1,
            DefectStatus::Notified => counts.notified += 1,
            DefectStatus::Fixed => counts.fixed += 1,
            DefectStatus::Resolved => counts.resolved += 1,
            DefectStatus::FalsePositive => counts.false_positive += 1,
        }
    }
    counts
}

fn render_bug_sheet_markdown(
    records: &[DefectRecord],
    counts: &BugSheetSeverityCounts,
    generated_at_ms: u64,
) -> String {
    let mut md = String::new();
    md.push_str("# QA Forge Studio — Engineering Defect & Assurance Report\n\n");
    md.push_str(&format!(
        "- **Generated (epoch ms):** `{generated_at_ms}`\n\
         - **Total Defects:** `{}` (Critical: `{}`, High: `{}`, Medium: `{}`, Low: `{}`)\n\
         - **Lifecycle Breakdown:** Open `{}`, Triaged `{}`, Notified `{}`, Fixed `{}`, Resolved `{}`, False Positive `{}`\n\n",
        counts.total,
        counts.critical,
        counts.high,
        counts.medium,
        counts.low,
        counts.open,
        counts.triaged,
        counts.notified,
        counts.fixed,
        counts.resolved,
        counts.false_positive,
    ));

    md.push_str("## Executive Defect Table\n\n");
    md.push_str(
        "| ID | Severity | Status | Source | App / Branch | Title | Recurrence | Assignee |\n",
    );
    md.push_str("|---|---|---|---|---|---|---|---|\n");
    for rec in records {
        let assignee = if rec.assigned_to.is_empty() {
            "unassigned"
        } else {
            &rec.assigned_to
        };
        let safe_title = rec.title.replace('|', "\\|").replace('\n', " ");
        md.push_str(&format!(
            "| `{}` | **{}** | `{}` | `{}` | `{}` (`{}`) | {} | `x{}` | `{}` |\n",
            rec.id,
            rec.severity.label(),
            rec.status.as_str(),
            rec.agent_source,
            rec.app_name,
            rec.branch,
            safe_title,
            rec.recurrence_count,
            assignee,
        ));
    }
    md.push('\n');

    for rec in records {
        md.push_str(&format!(
            "## {} — {} [{}]\n\n",
            rec.id,
            rec.title,
            rec.severity.label()
        ));
        md.push_str(&format!(
            "- **Fingerprint (SHA-256):** `{}`\n\
             - **Status:** `{}` | **Recurrence:** `{}` | **Source Agent:** `@{}`\n\
             - **Target:** `{}` @ `{}` (`{}`)\n\
             - **Tested By:** `{}` on `{}` | **Assigned To:** `{}`\n",
            rec.fingerprint,
            rec.status.as_str(),
            rec.recurrence_count,
            rec.agent_source,
            rec.app_name,
            rec.branch,
            rec.commit_sha,
            rec.tested_by,
            rec.tested_date,
            if rec.assigned_to.is_empty() {
                "unassigned"
            } else {
                &rec.assigned_to
            },
        ));
        if let Some(ref fref) = rec.file_ref {
            md.push_str(&format!("- **File Reference:** `{fref}`\n"));
        }
        md.push_str(&format!(
            "\n### Expected\n{}\n\n### Actual\n{}\n\n",
            rec.expected, rec.actual
        ));
        if !rec.repro_steps.is_empty() {
            md.push_str("### Reproduction Steps\n");
            for (idx, step) in rec.repro_steps.iter().enumerate() {
                md.push_str(&format!("{}. {}\n", idx + 1, step));
            }
            md.push('\n');
        }
        if !rec.code_suggestion.trim().is_empty() {
            md.push_str("### Recommended Code Fix\n```\n");
            md.push_str(&rec.code_suggestion);
            md.push_str("\n```\n\n");
        }
        if !rec.evidence_paths.is_empty() {
            md.push_str("### Evidence Artifacts\n");
            for ev in &rec.evidence_paths {
                md.push_str(&format!("- `{ev}`\n"));
            }
            md.push('\n');
        }
    }

    md.push_str("---\n**Assurance Sign-Off:** QA Lead: _______________ | Engineering Owner: _______________ | Release Gate: _______________\n");
    md
}

fn render_bug_sheet_csv(records: &[DefectRecord]) -> String {
    let mut csv = String::from(
        "id,fingerprint,severity,status,agent_source,app_name,branch,commit_sha,tested_date,tested_by,assigned_to,recurrence_count,file_ref,title,expected,actual,repro_steps,code_suggestion,evidence_paths\r\n",
    );
    for rec in records {
        let steps_joined = rec.repro_steps.join(" -> ");
        let evidence_joined = rec.evidence_paths.join("; ");
        let cols = [
            escape_csv_cell(&rec.id),
            escape_csv_cell(&rec.fingerprint),
            escape_csv_cell(rec.severity.as_str()),
            escape_csv_cell(rec.status.as_str()),
            escape_csv_cell(&rec.agent_source),
            escape_csv_cell(&rec.app_name),
            escape_csv_cell(&rec.branch),
            escape_csv_cell(&rec.commit_sha),
            escape_csv_cell(&rec.tested_date),
            escape_csv_cell(&rec.tested_by),
            escape_csv_cell(&rec.assigned_to),
            rec.recurrence_count.to_string(),
            escape_csv_cell(rec.file_ref.as_deref().unwrap_or("")),
            escape_csv_cell(&rec.title),
            escape_csv_cell(&rec.expected),
            escape_csv_cell(&rec.actual),
            escape_csv_cell(&steps_joined),
            escape_csv_cell(&rec.code_suggestion),
            escape_csv_cell(&evidence_joined),
        ];
        csv.push_str(&cols.join(","));
        csv.push_str("\r\n");
    }
    csv
}

fn render_bug_sheet_html(
    records: &[DefectRecord],
    counts: &BugSheetSeverityCounts,
    generated_at_ms: u64,
) -> String {
    let mut html = String::with_capacity(8192);
    html.push_str(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <title>QA Forge Studio — Engineering Defect &amp; Assurance Report</title>\n\
         <style>\n\
         :root{--fg:#111827;--muted:#4b5563;--line:#d1d5db;--bg:#f9fafb;--card:#ffffff;\
         --crit:#b91c1c;--high:#c2410c;--med:#a16207;--low:#1d4ed8;}\n\
         *{box-sizing:border-box}\n\
         body{font-family:'Segoe UI',system-ui,-apple-system,sans-serif;color:var(--fg);background:var(--bg);margin:0;padding:32px;line-height:1.5}\n\
         header{border-bottom:2px solid var(--fg);padding-bottom:16px;margin-bottom:24px;display:flex;justify-content:space-between;align-items:flex-end}\n\
         h1{font-size:22px;margin:0}\n\
         .meta{font-size:12px;color:var(--muted);font-family:Consolas,monospace}\n\
         .summary-grid{display:grid;grid-template-columns:repeat(5,minmax(0,1fr));gap:12px;margin-bottom:28px}\n\
         .metric{background:var(--card);border:1px solid var(--line);border-radius:6px;padding:12px 16px}\n\
         .metric .k{font-size:11px;text-transform:uppercase;letter-spacing:.06em;color:var(--muted)}\n\
         .metric .v{font-size:24px;font-weight:700;margin-top:4px;font-variant-numeric:tabular-nums}\n\
         .defect-card{background:var(--card);border:1px solid var(--line);border-radius:8px;padding:20px;margin-bottom:20px;page-break-inside:avoid}\n\
         .card-head{display:flex;justify-content:space-between;align-items:center;gap:12px;border-bottom:1px solid var(--line);padding-bottom:10px;margin-bottom:12px}\n\
         .badge{font-size:11px;font-weight:700;padding:2px 8px;border-radius:4px;text-transform:uppercase;color:#fff}\n\
         .sev-critical{background:var(--crit)}.sev-high{background:var(--high)}.sev-medium{background:var(--med)}.sev-low{background:var(--low)}\n\
         .kv{font-size:12px;color:var(--muted);margin-bottom:12px;font-family:Consolas,monospace}\n\
         .compare{display:grid;grid-template-columns:1fr 1fr;gap:12px;margin-bottom:12px}\n\
         .box{border:1px solid var(--line);border-radius:6px;padding:10px 12px;background:#fcfcfd}\n\
         .box h4{margin:0 0 6px 0;font-size:12px;text-transform:uppercase;color:var(--muted)}\n\
         pre{background:#111827;color:#f9fafb;padding:12px;border-radius:6px;overflow-x:auto;font-size:12px;font-family:Consolas,monospace}\n\
         footer.signoff{margin-top:36px;padding-top:16px;border-top:2px solid var(--fg);display:grid;grid-template-columns:repeat(3,1fr);gap:24px;font-size:13px}\n\
         @media print{body{background:#fff;padding:0}.defect-card{box-shadow:none}}\n\
         </style>\n</head>\n<body>\n",
    );

    html.push_str(&format!(
        "<header><div><h1>QA Forge Studio — Engineering Defect &amp; Assurance Report</h1>\
         <div class=\"meta\">Deterministic SHA-256 Bug Sheet &middot; Schema v{DEFECTS_SCHEMA_VERSION}</div></div>\
         <div class=\"meta\">Generated: {generated_at_ms}</div></header>\n"
    ));

    html.push_str(&format!(
        "<section class=\"summary-grid\">\
         <div class=\"metric\"><div class=\"k\">Total Defects</div><div class=\"v\">{}</div></div>\
         <div class=\"metric\"><div class=\"k\">Critical</div><div class=\"v\" style=\"color:var(--crit)\">{}</div></div>\
         <div class=\"metric\"><div class=\"k\">High</div><div class=\"v\" style=\"color:var(--high)\">{}</div></div>\
         <div class=\"metric\"><div class=\"k\">Medium</div><div class=\"v\" style=\"color:var(--med)\">{}</div></div>\
         <div class=\"metric\"><div class=\"k\">Low</div><div class=\"v\" style=\"color:var(--low)\">{}</div></div>\
         </section>\n",
        counts.total, counts.critical, counts.high, counts.medium, counts.low
    ));

    if records.is_empty() {
        html.push_str(
            "<div class=\"defect-card\"><strong>Zero matching defects recorded.</strong></div>\n",
        );
    }

    for rec in records {
        let sev_class = format!("sev-{}", rec.severity.as_str());
        let assignee = if rec.assigned_to.is_empty() {
            "unassigned"
        } else {
            &rec.assigned_to
        };
        html.push_str("<article class=\"defect-card\">\n");
        html.push_str(&format!(
            "<div class=\"card-head\"><div><strong>{}</strong> &mdash; {}</div>\
             <div><span class=\"badge {sev_class}\">{}</span></div></div>\n",
            escape_html(&rec.id),
            escape_html(&rec.title),
            rec.severity.label()
        ));
        html.push_str(&format!(
            "<div class=\"kv\">status={} | recurrence=x{} | agent=@{} | app={} ({}@{}) | assignee={} | fp={}</div>\n",
            escape_html(rec.status.as_str()),
            rec.recurrence_count,
            escape_html(&rec.agent_source),
            escape_html(&rec.app_name),
            escape_html(&rec.branch),
            escape_html(&rec.commit_sha),
            escape_html(assignee),
            escape_html(&rec.fingerprint[..16]),
        ));
        if let Some(ref fref) = rec.file_ref {
            html.push_str(&format!(
                "<div class=\"kv\">file_ref: {}</div>\n",
                escape_html(fref)
            ));
        }
        html.push_str(&format!(
            "<div class=\"compare\">\
             <div class=\"box\"><h4>Expected</h4><div>{}</div></div>\
             <div class=\"box\"><h4>Actual</h4><div>{}</div></div>\
             </div>\n",
            escape_html(&rec.expected),
            escape_html(&rec.actual)
        ));
        if !rec.repro_steps.is_empty() {
            html.push_str(
                "<div class=\"box\" style=\"margin-bottom:12px\"><h4>Reproduction Steps</h4><ol>",
            );
            for step in &rec.repro_steps {
                html.push_str(&format!("<li>{}</li>", escape_html(step)));
            }
            html.push_str("</ol></div>\n");
        }
        if !rec.code_suggestion.trim().is_empty() {
            html.push_str(&format!(
                "<div><h4 style=\"margin:0 0 6px 0;font-size:12px;text-transform:uppercase;color:var(--muted)\">Code Fix Suggestion</h4><pre><code>{}</code></pre></div>\n",
                escape_html(&rec.code_suggestion)
            ));
        }
        html.push_str("</article>\n");
    }

    html.push_str(
        "<footer class=\"signoff\">\
         <div><strong>QA Assurance Lead:</strong><br><br>___________________________</div>\
         <div><strong>Engineering Triage Owner:</strong><br><br>___________________________</div>\
         <div><strong>Release Gate Verdict:</strong><br><br>___________________________</div>\
         </footer>\n</body>\n</html>\n",
    );
    html
}

pub fn build_bug_sheet(filter: &DefectFilter) -> Result<BugSheetExport, String> {
    let db_path = default_defects_db_path()?;
    let reports_dir = default_reports_dir()?;
    build_bug_sheet_at(&db_path, &reports_dir, filter)
}

pub fn build_bug_sheet_at(
    db_path: &Path,
    reports_dir: &Path,
    filter: &DefectFilter,
) -> Result<BugSheetExport, String> {
    fs::create_dir_all(reports_dir)
        .map_err(|e| format!("failed creating reports directory: {e}"))?;
    let records = list_defects_at(db_path, filter)?;
    let counts = summarize_counts(&records);
    let generated_at_ms = epoch_ms_now();

    let markdown = render_bug_sheet_markdown(&records, &counts, generated_at_ms);
    let csv = render_bug_sheet_csv(&records);
    let html = render_bug_sheet_html(&records, &counts, generated_at_ms);

    let mut digest_hasher = Sha256::new();
    digest_hasher.update(markdown.as_bytes());
    digest_hasher.update(b"\0");
    digest_hasher.update(csv.as_bytes());
    digest_hasher.update(b"\0");
    digest_hasher.update(html.as_bytes());
    let digest = digest_hasher.finalize();
    let mut report_sha256 = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut report_sha256, "{b:02x}");
    }

    let md_path = reports_dir.join("bug-sheet-latest.md");
    let csv_path = reports_dir.join("bug-sheet-latest.csv");
    let html_path = reports_dir.join("bug-sheet-latest.html");

    write_atomic(&md_path, markdown.as_bytes())?;
    write_atomic(&csv_path, csv.as_bytes())?;
    write_atomic(&html_path, html.as_bytes())?;

    Ok(BugSheetExport {
        schema_version: DEFECTS_SCHEMA_VERSION,
        generated_at_ms,
        report_sha256,
        counts,
        markdown,
        csv,
        html,
        markdown_path: md_path.display().to_string(),
        csv_path: csv_path.display().to_string(),
        html_path: html_path.display().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDefectEnv {
        dir: PathBuf,
        db_path: PathBuf,
        reports_dir: PathBuf,
    }

    impl TempDefectEnv {
        fn new(tag: &str) -> Self {
            let pid = std::process::id();
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("qa_forge_defects_{tag}_{pid}_{seq}"));
            let _ = fs::remove_dir_all(&dir);
            let reports_dir = dir.join("reports");
            fs::create_dir_all(&reports_dir).expect("create temp reports dir");
            let db_path = dir.join("defects.sqlite");
            Self {
                dir,
                db_path,
                reports_dir,
            }
        }
    }

    impl Drop for TempDefectEnv {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn sample_input(title: &str) -> NewDefectInput {
        NewDefectInput {
            app_name: "qa-forge-web-fixture".to_string(),
            branch: "feat/checkout".to_string(),
            commit_sha: "abc1234".to_string(),
            tested_date: "2026-11-30".to_string(),
            tested_by: "@qa".to_string(),
            assigned_to: "alice".to_string(),
            agent_source: "qa".to_string(),
            severity: DefectSeverity::High,
            title: title.to_string(),
            expected: "Discount rounded down to 9000 minor units".to_string(),
            actual: "Order persisted 9500 minor units with token=ghp_1234567890abcdefXYZ"
                .to_string(),
            repro_steps: vec![
                "Sign in as synthetic operator".to_string(),
                "Submit order >= 10000 minor units".to_string(),
            ],
            code_suggestion: "let discount = total * 10 / 100;".to_string(),
            file_ref: Some("src\\checkout\\pricing.rs".to_string()),
            evidence_paths: vec![".qa-data/runs/run-1/dom.json".to_string()],
        }
    }

    #[test]
    fn sha256_dedup_increments_recurrence_and_scrubs_secrets() {
        let env = TempDefectEnv::new("dedup");
        let first =
            record_or_dedup_defect_at(&env.db_path, sample_input("Order discount mismatch"))
                .expect("insert first defect");
        assert_eq!(first.id, "DEF-0001");
        assert_eq!(first.recurrence_count, 1);
        assert_eq!(first.status, DefectStatus::Open);
        assert!(
            !first.actual.contains("ghp_1234567890abcdefXYZ"),
            "planted token must be scrubbed on ingest"
        );

        let mut dup_input = sample_input("  order   discount MISMATCH ");
        dup_input.file_ref = Some("src/checkout/pricing.rs".to_string());
        dup_input.severity = DefectSeverity::Critical;
        dup_input.evidence_paths = vec![".qa-data/runs/run-2/screenshot.png".to_string()];

        let second =
            record_or_dedup_defect_at(&env.db_path, dup_input).expect("dedup second defect");
        assert_eq!(second.id, "DEF-0001");
        assert_eq!(second.fingerprint, first.fingerprint);
        assert_eq!(second.recurrence_count, 2);
        assert_eq!(second.severity, DefectSeverity::Critical);
        assert_eq!(second.evidence_paths.len(), 2);
        assert!(
            second
                .history
                .iter()
                .any(|h| h.event == "recurrence_observed")
        );
    }

    #[test]
    fn status_transitions_and_notified_history_persist() {
        let env = TempDefectEnv::new("transitions");
        let created = record_or_dedup_defect_at(&env.db_path, sample_input("Broken search retry"))
            .expect("create defect");

        let triaged = update_defect_status_at(
            &env.db_path,
            &created.id,
            DefectStatus::Triaged,
            Some("bob"),
            Some("Confirmed against deterministic oracle"),
        )
        .expect("triage defect");
        assert_eq!(triaged.status, DefectStatus::Triaged);
        assert_eq!(triaged.assigned_to, "bob");

        let notified =
            mark_defect_notified_at(&env.db_path, &created.id, "Sent to #qa-triage Teams")
                .expect("mark notified");
        assert_eq!(notified.status, DefectStatus::Notified);
        assert!(notified.sent_teams_at.is_some());

        let resolved = update_defect_status_at(
            &env.db_path,
            &created.id,
            DefectStatus::Resolved,
            None,
            Some("Verified green in regression replay"),
        )
        .expect("resolve defect");
        assert_eq!(resolved.status, DefectStatus::Resolved);
        assert_eq!(resolved.history.len(), 4);

        // Once resolved, a regression with the same fingerprint opens a fresh DEF-0002 record.
        let regression =
            record_or_dedup_defect_at(&env.db_path, sample_input("Broken search retry"))
                .expect("new regression record");
        assert_eq!(regression.id, "DEF-0002");
        assert_eq!(regression.recurrence_count, 1);
    }

    #[test]
    fn csv_formula_injection_and_bug_sheet_exports_are_safe() {
        assert_eq!(
            escape_csv_cell("=CMD|' /C calc'!A0"),
            "\"'=CMD|' /C calc'!A0\""
        );
        assert_eq!(escape_csv_cell("+SUM(A1:A2)"), "\"'+SUM(A1:A2)\"");
        assert_eq!(escape_csv_cell("-2+3"), "\"'-2+3\"");
        assert_eq!(escape_csv_cell("@IMPORTXML()"), "\"'@IMPORTXML()\"");
        assert_eq!(
            escape_csv_cell("  =HYPERLINK(\"evil\")"),
            "\"'  =HYPERLINK(\"\"evil\"\")\""
        );

        let env = TempDefectEnv::new("bugsheet");
        let mut xss_input = sample_input("=1+1 <script>alert(1)</script>");
        xss_input.expected = "@SUM(1,2)".to_string();
        let _ = record_or_dedup_defect_at(&env.db_path, xss_input).expect("record xss/csv defect");

        let sheet = build_bug_sheet_at(&env.db_path, &env.reports_dir, &DefectFilter::default())
            .expect("build bug sheet");
        assert_eq!(sheet.counts.total, 1);
        assert_eq!(sheet.counts.high, 1);
        assert!(
            sheet
                .html
                .contains("QA Forge Studio — Engineering Defect &amp; Assurance Report")
        );
        assert!(
            !sheet.html.contains("<script>alert(1)</script>"),
            "HTML bug sheet must escape untrusted script tags"
        );
        assert!(sheet.csv.contains("\"'=1+1 <script>alert(1)</script>\""));
        assert!(sheet.csv.contains("\"'@SUM(1,2)\""));
        assert!(Path::new(&sheet.html_path).is_file());
        assert!(Path::new(&sheet.csv_path).is_file());
        assert!(Path::new(&sheet.markdown_path).is_file());
    }

    #[test]
    fn team_directory_crud_round_trip() {
        let env = TempDefectEnv::new("team");
        let member = TeamMember {
            id: "eng-alice".to_string(),
            name: "Alice Nguyen".to_string(),
            role: "Staff Backend Engineer".to_string(),
            email: "alice@example.test".to_string(),
            git_aliases: vec!["alice-n".to_string(), "alice".to_string()],
            modules: vec![
                "src/business_oracle.rs".to_string(),
                "src/invoice.rs".to_string(),
            ],
            connector_slot: "teams_qa_channel".to_string(),
        };
        let saved = upsert_team_member_at(&env.db_path, member).expect("upsert member");
        assert_eq!(saved.git_aliases, vec!["alice", "alice-n"]);

        let listed = list_team_members_at(&env.db_path).expect("list members");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "eng-alice");

        assert!(delete_team_member_at(&env.db_path, "eng-alice").expect("delete existing"));
        assert!(!delete_team_member_at(&env.db_path, "eng-alice").expect("delete missing"));
        assert!(list_team_members_at(&env.db_path).unwrap().is_empty());
    }
}
