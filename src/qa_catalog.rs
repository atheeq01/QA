use crate::{invoice, runtime};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{fs, path::PathBuf, time::Duration};

pub const DEFAULT_WORKSPACE: &str = "synthetic-billing";
pub const ALTERNATE_WORKSPACE: &str = "synthetic-ledger";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub workspace: String,
    pub revision: u32,
    pub target: String,
    pub operations: Vec<String>,
    pub roles: Vec<String>,
    pub invoice_term: String,
    pub currency: String,
    pub rounding: String,
    pub locale: String,
    pub print_profile: String,
    pub max_run_seconds: u32,
    pub retention_days: u32,
    pub required_checks: Vec<String>,
    pub report_fields: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuleState {
    Draft,
    Approved,
    Superseded,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rule {
    pub workspace: String,
    pub id: String,
    pub revision: u32,
    pub target: String,
    pub statement: String,
    pub owner: Option<String>,
    pub origin: String,
    pub locator: String,
    pub state: RuleState,
    pub cases: Vec<String>,
    pub open_question: Option<String>,
}

struct Seed {
    id: &'static str,
    target: &'static str,
    text: &'static str,
    source: &'static str,
    state: RuleState,
    cases: &'static [&'static str],
    question: Option<&'static str>,
}

const RULES: &[Seed] = &[
    Seed {
        id: "INV-01",
        target: "invoice-fixture",
        text: "Full A4 export preserves 48 readable, ordered, unique invoice rows and the visible USD 4800 final total, across four pages.",
        source: "docs/CHAT_QA_BA.md#worked-ba-record--inv-01-v01-draft",
        state: RuleState::Approved,
        cases: &["P01", "P02", "P03", "P04"],
        question: None,
    },
    Seed {
        id: "INV-02",
        target: "invoice-fixture",
        text: "Cancellation and reprinting preserve invoice state. Explicit partial export follows the selected range.",
        source: "docs/CHAT_QA_BA.md",
        state: RuleState::Draft,
        cases: &["P06", "P07", "P08"],
        question: Some("Which roles, invoice states, and requested page ranges are authorized?"),
    },
    Seed {
        id: "ORD-01",
        target: "tauri-fixture",
        text: "QA orders of at least 10000 minor units receive a 10 percent discount rounded down to minor units. The same order must be visible in the UI and durable state.",
        source: "src/business_oracle.rs#compute_expected_discount_bps",
        state: RuleState::Approved,
        cases: &["D01"],
        question: None,
    },
    Seed {
        id: "AUTH-01",
        target: "web-fixture",
        text: "Successful sign-in establishes the exact requested synthetic identity.",
        source: "docs/CHAT_QA_BA.md",
        state: RuleState::Approved,
        cases: &["D02"],
        question: None,
    },
    Seed {
        id: "SEARCH-01",
        target: "web-fixture",
        text: "The operator can distinguish a successful empty query from a service failure and retry the failure.",
        source: "docs/CHAT_QA_AUDIT.md#cross-workflow-regression-design",
        state: RuleState::Approved,
        cases: &["D03"],
        question: None,
    },
    Seed {
        id: "DESKTOP-01",
        target: "winforms-fixture",
        text: "Draft the business postcondition governing submit and search on the native desktop fixture.",
        source: "fixtures/winforms/QaForge.WinFormsFixture/Program.cs",
        state: RuleState::Draft,
        cases: &[],
        question: Some("Who owns the WinForms workflow and which stored record is authoritative?"),
    },
    Seed {
        id: "DESKTOP-02",
        target: "wpf-fixture",
        text: "Draft the native WPF dialog and workflow outcome.",
        source: "fixtures/wpf/QaForge.WpfFixture/Program.cs",
        state: RuleState::Draft,
        cases: &[],
        question: Some("Who owns the WPF workflow and which recovery states matter?"),
    },
];

const ALTERNATE_RULE: Seed = Seed {
    id: "INV-ALT",
    target: "invoice-fixture",
    text: "Letter landscape may change pagination. The same 48 rows and USD 4800 total must remain readable and in order.",
    source: "docs/CHAT_QA_AUDIT.md#invoice-test-design",
    state: RuleState::Approved,
    cases: &["P05"],
    question: None,
};

pub fn validate_workspace(workspace: &str) -> Result<(), String> {
    if matches!(workspace, DEFAULT_WORKSPACE | ALTERNATE_WORKSPACE) {
        Ok(())
    } else {
        Err("unregistered workspace".into())
    }
}

pub fn root() -> Result<PathBuf, String> {
    let dir = runtime::resolve_qa_data_subdir("workspace")?;
    fs::create_dir_all(&dir).map_err(err)?;
    if fs::canonicalize(&dir).map_err(err)? != dir {
        return Err("Workspace catalog is redirected.".into());
    }
    Ok(dir)
}

fn err(e: impl ToString) -> String {
    e.to_string()
}

fn seeded_profile(workspace: &str) -> Profile {
    let alt = workspace == ALTERNATE_WORKSPACE;
    Profile {
        workspace: workspace.into(),
        revision: 1,
        target: invoice::TARGET.into(),
        operations: if alt {
            vec!["print_letter".into()]
        } else {
            vec!["print_a4".into(), "workflow_verify".into()]
        },
        roles: vec!["operator".into(), "owner".into()],
        invoice_term: if alt {
            "Statement".into()
        } else {
            "Invoice".into()
        },
        currency: "USD".into(),
        rounding: if alt {
            "half_even".into()
        } else {
            "truncate_minor".into()
        },
        locale: if alt { "en-CA".into() } else { "en-US".into() },
        print_profile: if alt {
            "letter_landscape".into()
        } else {
            "a4_portrait".into()
        },
        max_run_seconds: 75,
        retention_days: 30,
        required_checks: if alt {
            vec!["P05".into()]
        } else {
            vec!["P01".into(), "D01".into(), "D02".into(), "D03".into()]
        },
        report_fields: ["scope", "build", "expected", "actual", "evidence", "repair"]
            .map(str::to_owned)
            .into(),
    }
}

pub mod conversations;

pub(crate) fn open() -> Result<Connection, String> {
    let path = root()?.join("catalog.sqlite");
    if fs::symlink_metadata(&path).is_ok() && fs::canonicalize(&path).map_err(err)? != path {
        return Err("Workspace database is redirected.".into());
    }
    let mut db = Connection::open(path).map_err(err)?;
    initialize_catalog(&mut db)?;
    Ok(db)
}

fn initialize_catalog(db: &mut Connection) -> Result<(), String> {
    db.busy_timeout(Duration::from_secs(3)).map_err(err)?;
    db.execute_batch("PRAGMA foreign_keys = ON; PRAGMA max_page_count = 8192;
        CREATE TABLE IF NOT EXISTS profiles (workspace TEXT NOT NULL, revision INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(workspace, revision));
        CREATE TABLE IF NOT EXISTS rules (workspace TEXT NOT NULL, id TEXT NOT NULL, revision INTEGER NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(workspace, id, revision));
        CREATE TABLE IF NOT EXISTS typed_rule_approvals (workspace TEXT NOT NULL, id TEXT NOT NULL, revision INTEGER NOT NULL, rule_hash TEXT NOT NULL, ba_version TEXT NOT NULL, actor TEXT NOT NULL, approved_at_ms INTEGER NOT NULL, PRIMARY KEY(workspace, id, revision), FOREIGN KEY(workspace, id, revision) REFERENCES rules(workspace, id, revision));
        CREATE TABLE IF NOT EXISTS audit (workspace TEXT NOT NULL, seq INTEGER NOT NULL, event TEXT NOT NULL, previous TEXT NOT NULL, digest TEXT NOT NULL, PRIMARY KEY(workspace, seq));
        CREATE TABLE IF NOT EXISTS triggers (workspace TEXT NOT NULL, operation_id TEXT NOT NULL, status TEXT NOT NULL, run_id TEXT, PRIMARY KEY(workspace, operation_id));
        CREATE TABLE IF NOT EXISTS chat_messages (seq INTEGER PRIMARY KEY, workspace TEXT NOT NULL, request TEXT NOT NULL, response TEXT NOT NULL, run_id TEXT);
        CREATE TABLE IF NOT EXISTS schedules (workspace TEXT NOT NULL, name TEXT NOT NULL, interval_minutes INTEGER NOT NULL, next_due INTEGER NOT NULL, profile_revision INTEGER NOT NULL, PRIMARY KEY(workspace, name));").map_err(err)?;
    conversations::migrate(db)?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    for workspace in [DEFAULT_WORKSPACE, ALTERNATE_WORKSPACE] {
        let p = seeded_profile(workspace);
        tx.execute(
            "INSERT OR IGNORE INTO profiles VALUES (?1, 1, ?2)",
            params![workspace, serde_json::to_string(&p).map_err(err)?],
        )
        .map_err(err)?;
        let seeds = if workspace == DEFAULT_WORKSPACE {
            RULES
        } else {
            std::slice::from_ref(&ALTERNATE_RULE)
        };
        for seed in seeds {
            let rule = Rule {
                workspace: workspace.into(),
                id: seed.id.into(),
                revision: 1,
                target: seed.target.into(),
                statement: seed.text.into(),
                owner: (seed.state == RuleState::Approved)
                    .then(|| "Synthetic fixture owner".into()),
                origin: if seed.state == RuleState::Approved {
                    "supplied_requirement".into()
                } else {
                    "source_inspection".into()
                },
                locator: seed.source.into(),
                state: seed.state,
                cases: seed.cases.iter().map(|id| (*id).into()).collect(),
                open_question: seed.question.map(str::to_owned),
            };
            tx.execute(
                "INSERT OR IGNORE INTO rules VALUES (?1, ?2, 1, ?3)",
                params![
                    workspace,
                    seed.id,
                    serde_json::to_string(&rule).map_err(err)?
                ],
            )
            .map_err(err)?;
        }
    }
    tx.commit().map_err(err)?;
    Ok(())
}

pub fn profile(workspace: &str) -> Result<Profile, String> {
    validate_workspace(workspace)?;
    let db = open()?;
    let payload: String = db
        .query_row(
            "SELECT payload FROM profiles WHERE workspace=?1 ORDER BY revision DESC LIMIT 1",
            [workspace],
            |r| r.get(0),
        )
        .map_err(err)?;
    serde_json::from_str(&payload).map_err(err)
}

fn validate_profile(candidate: &Profile) -> Result<(), String> {
    validate_workspace(&candidate.workspace)?;
    let approved = seeded_profile(&candidate.workspace);
    if candidate.target != approved.target
        || candidate.roles != approved.roles
        || candidate.currency != approved.currency
        || candidate.print_profile != approved.print_profile
        || candidate.rounding != approved.rounding
        || candidate.operations != approved.operations
        || candidate.required_checks != approved.required_checks
        || candidate.report_fields != approved.report_fields
        || !matches!(candidate.locale.as_str(), "en-US" | "en-CA" | "en-GB")
        || !(65..=120).contains(&candidate.max_run_seconds)
        || !(1..=365).contains(&candidate.retention_days)
        || candidate.invoice_term.is_empty()
        || candidate.invoice_term.len() > 48
        || candidate.invoice_term.chars().any(char::is_control)
    {
        return Err(
            "Profile exceeds registered target capabilities, formats, roles or budgets.".into(),
        );
    }
    Ok(())
}

pub fn preview_profile(raw: &str) -> Result<(Profile, Profile), String> {
    if raw.len() > 8192 {
        return Err("Workspace profile exceeds 8 KiB.".into());
    }
    let candidate: Profile = serde_json::from_str(raw).map_err(err)?;
    validate_profile(&candidate)?;
    let current = profile(&candidate.workspace)?;
    if current.revision != candidate.revision {
        return Err("Profile version changed. Preview from the current revision.".into());
    }
    Ok((current, candidate))
}

pub fn install_profile(raw: &str) -> Result<Profile, String> {
    let (current, candidate) = preview_profile(raw)?;
    write_profile(candidate, current.revision, "profile_updated")
}

pub fn restore_profile(workspace: &str, revision: u32) -> Result<Profile, String> {
    validate_workspace(workspace)?;
    let db = open()?;
    let raw: String = db
        .query_row(
            "SELECT payload FROM profiles WHERE workspace=?1 AND revision=?2",
            params![workspace, revision],
            |r| r.get(0),
        )
        .map_err(err)?;
    let candidate: Profile = serde_json::from_str(&raw).map_err(err)?;
    validate_profile(&candidate)?;
    let current = profile(workspace)?;
    write_profile(candidate, current.revision, "profile_restored")
}

fn write_profile(mut profile: Profile, current: u32, action: &str) -> Result<Profile, String> {
    let mut db = open()?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    verify_chain(&tx, &profile.workspace)?;
    let latest: u32 = tx
        .query_row(
            "SELECT MAX(revision) FROM profiles WHERE workspace=?1",
            [&profile.workspace],
            |r| r.get(0),
        )
        .map_err(err)?;
    if latest != current {
        return Err("Workspace changed during profile editing.".into());
    }
    profile.revision = latest
        .checked_add(1)
        .ok_or("Workspace revision limit reached")?;
    tx.execute(
        "INSERT INTO profiles VALUES (?1,?2,?3)",
        params![
            profile.workspace,
            profile.revision,
            serde_json::to_string(&profile).map_err(err)?
        ],
    )
    .map_err(err)?;
    append(
        &tx,
        &profile.workspace,
        action,
        json!({"revision":profile.revision,"previous":latest}),
    )?;
    tx.commit().map_err(err)?;
    Ok(profile)
}

pub fn rules(workspace: &str) -> Result<Vec<Rule>, String> {
    validate_workspace(workspace)?;
    let db = open()?;
    let mut stmt = db
        .prepare(
            "SELECT payload FROM rules WHERE workspace=?1 ORDER BY id, revision DESC LIMIT 256",
        )
        .map_err(err)?;
    stmt.query_map([workspace], |r| r.get::<_, String>(0))
        .map_err(err)?
        .map(|row| serde_json::from_str(&row.map_err(err)?).map_err(err))
        .collect()
}

pub fn save_draft(
    workspace: &str,
    id: &str,
    original: u32,
    statement: &str,
    owner: &str,
) -> Result<Rule, String> {
    validate_workspace(workspace)?;
    let statement = statement.trim();
    let owner = owner.trim();
    if statement.is_empty() || statement.len() > 2048 || owner.is_empty() || owner.len() > 80 {
        return Err("A rule statement and accountable owner are required.".into());
    }
    let mut db = open()?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    verify_chain(&tx, workspace)?;
    let mut rule = latest_rule(&tx, workspace, id)?;
    if rule.revision != original {
        return Err("Rule changed. Refresh the review before editing.".into());
    }
    rule.revision += 1;
    let catalog = if workspace == DEFAULT_WORKSPACE {
        RULES
    } else {
        std::slice::from_ref(&ALTERNATE_RULE)
    };
    rule.cases = catalog
        .iter()
        .find(|seed| seed.id == id && seed.text == statement)
        .map(|seed| seed.cases.iter().map(|case| (*case).into()).collect())
        .unwrap_or_default();
    rule.statement = statement.into();
    rule.owner = Some(owner.into());
    rule.origin = "owner_decision".into();
    rule.state = RuleState::Draft;
    tx.execute(
        "INSERT INTO rules VALUES (?1,?2,?3,?4)",
        params![
            workspace,
            id,
            rule.revision,
            serde_json::to_string(&rule).map_err(err)?
        ],
    )
    .map_err(err)?;
    append(
        &tx,
        workspace,
        "rule_draft",
        json!({"id":id,"revision":rule.revision}),
    )?;
    tx.commit().map_err(err)?;
    Ok(rule)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BaImportReport {
    pub workspace: String,
    pub source_name: String,
    pub imported_count: usize,
    pub rules: Vec<Rule>,
}

fn extract_ba_rules_from_text(source_name: &str, content: &str) -> Vec<(String, String)> {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    // Try JSON array or { "rules": [...] } first
    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed)
    {
        let arr = val
            .as_array()
            .or_else(|| val.get("rules").and_then(|r| r.as_array()));
        if let Some(items) = arr {
            let mut out = Vec::new();
            for (idx, item) in items.iter().enumerate() {
                let stmt = item
                    .get("statement")
                    .or_else(|| item.get("description"))
                    .or_else(|| item.get("rule"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(stmt) = stmt {
                    let id = item
                        .get("id")
                        .or_else(|| item.get("rule_id"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("BA-{:02}", idx + 1));
                    out.push((id, stmt.chars().take(2000).collect()));
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
    }

    // Markdown / plain text extraction: look for explicit rule IDs (e.g. BR-01:, ORD-01:, REQ-01:)
    // or bulleted/numbered requirements.
    let mut extracted: Vec<(String, String)> = Vec::new();
    let mut seq = 1usize;
    for raw_line in trimmed.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with("```")
            || line.starts_with("---")
        {
            continue;
        }
        let cleaned = line
            .trim_start_matches(['-', '*', '•'])
            .trim()
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ')')
            .trim();
        if cleaned.len() < 12 {
            continue;
        }
        let without_bold = cleaned.replace("**", "");
        let candidate = if let Some((prefix, rest)) = without_bold.split_once(':') {
            let p = prefix.trim();
            if !p.is_empty()
                && p.len() <= 24
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                && p.chars().any(|c| c.is_ascii_digit())
                && !rest.trim().is_empty()
            {
                (p.to_ascii_uppercase(), rest.trim().to_owned())
            } else {
                let id = format!("BA-{:02}", seq);
                seq += 1;
                (id, without_bold)
            }
        } else {
            let id = format!("BA-{:02}", seq);
            seq += 1;
            (id, without_bold)
        };
        if !extracted.iter().any(|(id, _)| id == &candidate.0) {
            extracted.push((candidate.0, candidate.1.chars().take(2000).collect()));
        }
        if extracted.len() >= 32 {
            break;
        }
    }
    let _ = source_name;
    extracted
}

/// Imports a BA report (Markdown, JSON, or plain text) as Draft rules into the workspace catalog
/// so the BA/QA team can review and approve the source of truth before running QA.
pub fn import_ba_report(
    workspace: &str,
    source_name: &str,
    owner: &str,
    content: &str,
) -> Result<BaImportReport, String> {
    validate_workspace(workspace)?;
    let source_name = source_name.trim();
    let owner = owner.trim();
    if source_name.is_empty() || source_name.len() > 160 {
        return Err("Provide a BA report file name or source title (1..=160 chars).".into());
    }
    if owner.is_empty() || owner.len() > 80 {
        return Err("An accountable owner is required to import a BA report.".into());
    }
    if content.len() > 128 * 1024 {
        return Err("BA report exceeds the 128 KiB import limit.".into());
    }
    let extracted = extract_ba_rules_from_text(source_name, content);
    if extracted.is_empty() {
        return Err(
            "No business rules or requirements could be extracted from the BA report.".into(),
        );
    }

    let mut db = open()?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    verify_chain(&tx, workspace)?;

    let mut imported_rules = Vec::with_capacity(extracted.len());
    for (id, statement) in extracted {
        let next_rev = match latest_rule(&tx, workspace, &id) {
            Ok(existing) => existing.revision + 1,
            Err(_) => 1,
        };
        let rule = Rule {
            workspace: workspace.to_owned(),
            id: id.clone(),
            revision: next_rev,
            target: "imported-ba".to_owned(),
            statement,
            owner: Some(owner.to_owned()),
            origin: "imported_ba_report".to_owned(),
            locator: source_name.to_owned(),
            state: RuleState::Draft,
            cases: Vec::new(),
            open_question: None,
        };
        tx.execute(
            "INSERT INTO rules VALUES (?1,?2,?3,?4)",
            params![
                workspace,
                &id,
                rule.revision,
                serde_json::to_string(&rule).map_err(err)?
            ],
        )
        .map_err(err)?;
        imported_rules.push(rule);
    }

    append(
        &tx,
        workspace,
        "import_ba_report",
        json!({
            "source_name": source_name,
            "owner": owner,
            "count": imported_rules.len(),
        }),
    )?;
    tx.commit().map_err(err)?;

    Ok(BaImportReport {
        workspace: workspace.to_owned(),
        source_name: source_name.to_owned(),
        imported_count: imported_rules.len(),
        rules: imported_rules,
    })
}

pub fn approve(workspace: &str, id: &str, revision: u32) -> Result<Rule, String> {
    validate_workspace(workspace)?;
    if workspace == DEFAULT_WORKSPACE && id == "ORD-01" {
        return Err("Use the typed order rule review to approve ORD-01.".into());
    }
    let mut db = open()?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    verify_chain(&tx, workspace)?;
    let mut rule = latest_rule(&tx, workspace, id)?;
    if rule.revision != revision || rule.state != RuleState::Draft || rule.owner.is_none() {
        return Err("Only the latest owned draft can be approved.".into());
    }
    tx.execute("UPDATE rules SET payload=json_set(payload,'$.state','superseded') WHERE workspace=?1 AND id=?2 AND json_extract(payload,'$.state')='approved'", params![workspace,id]).map_err(err)?;
    rule.state = RuleState::Approved;
    rule.open_question = None;
    tx.execute(
        "UPDATE rules SET payload=?4 WHERE workspace=?1 AND id=?2 AND revision=?3",
        params![
            workspace,
            id,
            revision,
            serde_json::to_string(&rule).map_err(err)?
        ],
    )
    .map_err(err)?;
    append(
        &tx,
        workspace,
        "rule_approved",
        json!({"id":id,"revision":revision}),
    )?;
    tx.commit().map_err(err)?;
    Ok(rule)
}

pub fn active_rule(workspace: &str, id: &str) -> Result<Rule, String> {
    validate_workspace(workspace)?;
    let db = open()?;
    let raw: String = db.query_row("SELECT payload FROM rules WHERE workspace=?1 AND id=?2 AND json_extract(payload,'$.state')='approved' ORDER BY revision DESC LIMIT 1", params![workspace,id], |r| r.get(0)).map_err(err)?;
    serde_json::from_str(&raw).map_err(err)
}

#[derive(Debug, Serialize)]
pub struct OrderRuleReview {
    pub rule: crate::rules::BusinessRule,
    pub rule_hash: String,
    pub statement: String,
    pub previous_statement: Option<String>,
    pub approved: bool,
    pub blocked_reason: Option<String>,
}

fn order_rule_review_at(db: &Connection) -> Result<OrderRuleReview, String> {
    verify_chain(db, DEFAULT_WORKSPACE)?;
    let latest = latest_rule(db, DEFAULT_WORKSPACE, "ORD-01")?;
    let mut rule = crate::business_oracle::order_rule(latest.revision, true);
    let previous_statement = db
        .query_row(
            "SELECT json_extract(payload, '$.statement') FROM rules WHERE workspace=?1 AND id='ORD-01' AND revision<?2 ORDER BY revision DESC LIMIT 1",
            params![DEFAULT_WORKSPACE, latest.revision],
            |row| row.get(0),
        )
        .optional()
        .map_err(err)?;
    let original = RULES
        .iter()
        .find(|seed| seed.id == "ORD-01")
        .ok_or("Order rule seed is missing.")?;
    if latest.statement != original.text
        || latest.target != original.target
        || !latest.cases.iter().any(|case| case == "D01")
    {
        rule.open_questions.push(
            "Update the typed order definition and its examples to match the revised requirement."
                .into(),
        );
    }
    if let Some(question) = latest.open_question {
        rule.open_questions.push(question);
    }
    let rule_hash = rule.hash()?;
    let validation = rule.validate();
    let approved = validation.is_ok()
        && db
            .query_row(
                "SELECT EXISTS(
                SELECT 1 FROM typed_rule_approvals AS a JOIN audit AS e ON e.workspace=a.workspace
                WHERE a.workspace=?1 AND a.id='ORD-01' AND a.revision=?2 AND a.rule_hash=?3
                AND a.ba_version=?4 AND a.actor<>'' AND a.approved_at_ms>0
                AND json_extract(e.event, '$.action')='typed_rule_approved'
                AND json_extract(e.event, '$.data.id')=a.id
                AND json_extract(e.event, '$.data.revision')=a.revision
                AND json_extract(e.event, '$.data.hash')=a.rule_hash
                AND json_extract(e.event, '$.data.ba_version')=a.ba_version
                AND json_extract(e.event, '$.data.story_id')=?5
                AND json_extract(e.event, '$.data.actor')=a.actor
                AND json_extract(e.event, '$.data.approved_at_ms')=a.approved_at_ms
            )",
                params![
                    DEFAULT_WORKSPACE,
                    rule.version,
                    rule_hash,
                    rule.ba_version,
                    rule.story_id
                ],
                |row| row.get::<_, bool>(0),
            )
            .map_err(err)?;
    let blocked_reason = validation.err().or_else(|| {
        (!approved).then(|| "Human approval of this typed revision is required.".into())
    });
    Ok(OrderRuleReview {
        rule,
        rule_hash,
        statement: latest.statement,
        previous_statement,
        approved,
        blocked_reason,
    })
}

pub fn order_rule_review() -> Result<OrderRuleReview, String> {
    let mut db = open()?;
    let tx = db.transaction().map_err(err)?;
    order_rule_review_at(&tx)
}

pub fn approved_order_rule() -> Result<OrderRuleReview, String> {
    let review = order_rule_review()?;
    if let Some(reason) = review.blocked_reason {
        return Err(reason);
    }
    Ok(review)
}

fn jira_rule_review_at(db: &Connection) -> Result<OrderRuleReview, String> {
    let existing = order_rule_review_at(db)?;
    let mut rule = crate::business_oracle::order_rule(existing.rule.version, false);
    rule.rule_id = "ORD-JIRA".into();
    rule.open_questions = existing.rule.open_questions;
    let rule_hash = rule.hash()?;
    let approval: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM audit WHERE workspace=?1
          AND json_extract(event,'$.action')='jira_fixture_rule_approved'
          AND json_extract(event,'$.data.hash')=?2
          AND json_extract(event,'$.data.revision')=?3
          AND json_extract(event,'$.data.actor')<>'')",
            params![DEFAULT_WORKSPACE, rule_hash, rule.version],
            |row| row.get(0),
        )
        .map_err(err)?;
    let blocked_reason = rule
        .validate()
        .err()
        .or_else(|| (!approval).then(|| "The Jira fixture rule requires human approval.".into()));
    Ok(OrderRuleReview {
        rule,
        rule_hash,
        approved: blocked_reason.is_none(),
        blocked_reason,
        statement: existing.statement,
        previous_statement: existing.previous_statement,
    })
}

pub fn jira_rule_review() -> Result<OrderRuleReview, String> {
    let mut db = open()?;
    let tx = db.transaction().map_err(err)?;
    jira_rule_review_at(&tx)
}

pub fn approve_jira_fixture_rule(
    revision: u32,
    hash: &str,
    confirm: impl FnOnce(&OrderRuleReview) -> Result<String, String>,
) -> Result<OrderRuleReview, String> {
    let review = jira_rule_review()?;
    check_order_review(&review, revision, hash)?;
    if review.approved {
        return Ok(review);
    }
    let actor = confirm(&review)?;
    if actor.trim().is_empty() || actor.len() > 256 {
        return Err("The local approver could not be identified.".into());
    }
    let mut db = open()?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    let current = jira_rule_review_at(&tx)?;
    check_order_review(&current, revision, hash)?;
    if !current.approved {
        append(
            &tx,
            DEFAULT_WORKSPACE,
            "jira_fixture_rule_approved",
            json!({
                "hash":hash, "revision":revision, "actor":actor,
                "story_id":current.rule.story_id, "ba_version":current.rule.ba_version, "target":current.rule.target
            }),
        )?;
    }
    let reviewed = jira_rule_review_at(&tx)?;
    tx.commit().map_err(err)?;
    Ok(reviewed)
}

pub(crate) fn knowledge_order_rule(
    workspace: &str,
) -> Result<crate::source_graph::knowledge::RuleBinding, String> {
    if workspace != DEFAULT_WORKSPACE {
        return Err("This BA workspace has no registered typed graph mappings.".into());
    }
    let mut db = open()?;
    let tx = db.transaction().map_err(err)?;
    let review = order_rule_review_at(&tx)?;
    let source = latest_rule(&tx, workspace, &review.rule.rule_id)?;
    Ok(crate::source_graph::knowledge::RuleBinding {
        id: review.rule.rule_id,
        story: review.rule.story_id,
        ba_version: review.rule.ba_version,
        hash: review.rule_hash,
        approved: review.approved,
        locator: source.locator,
        cases: source.cases,
        jira: None,
    })
}

/// The desktop supplies confirmation from a native prompt and the local OS identity.
pub fn approve_order_rule(
    revision: u32,
    hash: &str,
    confirm: impl FnOnce(&OrderRuleReview) -> Result<String, String>,
) -> Result<OrderRuleReview, String> {
    let review = order_rule_review()?;
    check_order_review(&review, revision, hash)?;
    if review.approved {
        return Ok(review);
    }
    let actor = confirm(&review)?;
    let mut db = open()?;
    approve_order_rule_at(&mut db, revision, hash, &actor)
}

fn check_order_review(review: &OrderRuleReview, revision: u32, hash: &str) -> Result<(), String> {
    if review.rule.version != revision || review.rule_hash != hash {
        return Err("Rule changed. Refresh the review before approving.".into());
    }
    review.rule.validate()
}

fn approve_order_rule_at(
    db: &mut Connection,
    revision: u32,
    hash: &str,
    actor: &str,
) -> Result<OrderRuleReview, String> {
    if actor.trim().is_empty() || actor.len() > 256 {
        return Err("The local approver could not be identified.".into());
    }
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    let review = order_rule_review_at(&tx)?;
    check_order_review(&review, revision, hash)?;
    if !review.approved {
        let approved_at_ms = i64::try_from(runtime::epoch_ms_now()).map_err(err)?;
        tx.execute(
            "INSERT INTO typed_rule_approvals VALUES (?1, 'ORD-01', ?2, ?3, ?4, ?5, ?6) ON CONFLICT(workspace, id, revision) DO UPDATE SET rule_hash=excluded.rule_hash, ba_version=excluded.ba_version, actor=excluded.actor, approved_at_ms=excluded.approved_at_ms",
            params![DEFAULT_WORKSPACE, revision, hash, review.rule.ba_version, actor, approved_at_ms],
        ).map_err(err)?;
        tx.execute(
            "UPDATE rules SET payload=json_set(payload,'$.state',CASE WHEN revision=?2 THEN 'approved' ELSE 'superseded' END) WHERE workspace=?1 AND id='ORD-01' AND (revision=?2 OR json_extract(payload,'$.state')='approved')",
            params![DEFAULT_WORKSPACE, revision],
        ).map_err(err)?;
        append(
            &tx,
            DEFAULT_WORKSPACE,
            "typed_rule_approved",
            json!({"id":"ORD-01","revision":revision,"hash":hash,"ba_version":review.rule.ba_version,"story_id":review.rule.story_id,"actor":actor,"approved_at_ms":approved_at_ms}),
        )?;
    }
    let approved = order_rule_review_at(&tx)?;
    tx.commit().map_err(err)?;
    Ok(approved)
}

#[derive(Clone, Serialize)]
pub struct ChatMessage {
    pub request: String,
    pub response: String,
    pub run_id: Option<String>,
}

pub fn retain_chat(
    workspace: &str,
    request: &str,
    response: &str,
    run_id: Option<&str>,
) -> Result<(), String> {
    validate_workspace(workspace)?;
    if request.len() > 128 || response.len() > 4096 {
        return Err("Redacted chat message exceeds its bound.".into());
    }
    let db = open()?;
    db.execute(
        "INSERT INTO chat_messages(workspace,request,response,run_id) VALUES (?1,?2,?3,?4)",
        params![workspace, request, response, run_id],
    )
    .map_err(err)?;
    Ok(())
}

pub fn chat_history(workspace: &str) -> Result<Vec<ChatMessage>, String> {
    validate_workspace(workspace)?;
    let db = open()?;
    let mut stmt = db.prepare("SELECT request,response,run_id FROM chat_messages WHERE workspace=?1 ORDER BY seq DESC LIMIT 60").map_err(err)?;
    let mut messages: Vec<_> = stmt
        .query_map([workspace], |r| {
            Ok(ChatMessage {
                request: r.get(0)?,
                response: r.get(1)?,
                run_id: r.get(2)?,
            })
        })
        .map_err(err)?
        .collect::<Result<_, _>>()
        .map_err(err)?;
    messages.reverse();
    Ok(messages)
}

fn latest_rule(db: &Connection, workspace: &str, id: &str) -> Result<Rule, String> {
    let raw: String = db
        .query_row(
            "SELECT payload FROM rules WHERE workspace=?1 AND id=?2 ORDER BY revision DESC LIMIT 1",
            params![workspace, id],
            |r| r.get(0),
        )
        .map_err(err)?;
    serde_json::from_str(&raw).map_err(err)
}

pub(crate) fn append(
    tx: &Transaction<'_>,
    workspace: &str,
    action: &str,
    payload: serde_json::Value,
) -> Result<(), String> {
    let prior: Option<(i64, String)> = tx
        .query_row(
            "SELECT seq,digest FROM audit WHERE workspace=?1 ORDER BY seq DESC LIMIT 1",
            [workspace],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(err)?;
    let (seq, previous) = prior.map_or((1, "genesis".into()), |(seq, digest)| (seq + 1, digest));
    let event = json!({"action":action,"at_ms":runtime::epoch_ms_now(),"data":payload}).to_string();
    let digest = event_digest(workspace, seq, &previous, &event);
    tx.execute(
        "INSERT INTO audit VALUES (?1,?2,?3,?4,?5)",
        params![workspace, seq, event, previous, digest],
    )
    .map_err(err)?;
    Ok(())
}

pub fn audit(workspace: &str, action: &str, data: serde_json::Value) -> Result<(), String> {
    validate_workspace(workspace)?;
    if action == "jira_fixture_rule_approved" {
        return Err("Use the human review command to record a fixture rule approval.".into());
    }
    let mut db = open()?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    verify_chain(&tx, workspace)?;
    append(&tx, workspace, action, data)?;
    tx.commit().map_err(err)
}

fn event_digest(workspace: &str, seq: i64, previous: &str, event: &str) -> String {
    invoice::sha256(format!("{workspace}\n{seq}\n{previous}\n{event}").as_bytes())
}

pub fn check_audit(workspace: &str) -> Result<usize, String> {
    validate_workspace(workspace)?;
    verify_chain(&open()?, workspace)
}

#[derive(Debug, Serialize)]
pub struct TriggerResult {
    pub operation_id: String,
    pub status: String,
    pub run_id: Option<String>,
    pub reused: bool,
}

pub fn set_schedule(workspace: &str, name: &str, minutes: u32) -> Result<(), String> {
    validate_workspace(workspace)?;
    runtime::validate_run_id(name)?;
    if name.len() > 32 || !(5..=10_080).contains(&minutes) {
        return Err("Schedule requires a short ID and a 5–10080 minute interval.".into());
    }
    let profile = profile(workspace)?;
    let mut db = open()?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    verify_chain(&tx, workspace)?;
    tx.execute("INSERT INTO schedules VALUES (?1,?2,?3,?4,?5) ON CONFLICT(workspace,name) DO UPDATE SET interval_minutes=excluded.interval_minutes,next_due=excluded.next_due,profile_revision=excluded.profile_revision",
        params![workspace,name,minutes,runtime::epoch_ms_now() as i64,profile.revision]).map_err(err)?;
    append(
        &tx,
        workspace,
        "schedule_configured",
        json!({"name":name,"interval_minutes":minutes,"profile_revision":profile.revision}),
    )?;
    tx.commit().map_err(err)
}

pub fn tick_schedule(workspace: &str, name: &str) -> Result<Option<TriggerResult>, String> {
    validate_workspace(workspace)?;
    runtime::validate_run_id(name)?;
    let before = profile(workspace)?;
    let mut db = open()?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    verify_chain(&tx, workspace)?;
    let (interval,due,revision): (i64,i64,u32) = tx.query_row(
        "SELECT interval_minutes,next_due,profile_revision FROM schedules WHERE workspace=?1 AND name=?2",
        params![workspace,name],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(err)?;
    let now = runtime::epoch_ms_now() as i64;
    if due > now {
        return Ok(None);
    }
    if revision != before.revision {
        return Err("Profile changed. Reauthorize the schedule for the current revision.".into());
    }
    let operation_id = format!("{name}-{due}");
    if !claim_trigger(&tx, workspace, &operation_id)? {
        return Err("Trigger already claimed; inspect its recorded state before retrying.".into());
    }
    tx.execute(
        "UPDATE schedules SET next_due=?3 WHERE workspace=?1 AND name=?2",
        params![workspace, name, now + interval * 60_000],
    )
    .map_err(err)?;
    tx.commit().map_err(err)?;
    run_claimed(workspace, &operation_id).map(Some)
}

fn claim_trigger(tx: &Transaction<'_>, workspace: &str, id: &str) -> Result<bool, String> {
    let claimed = tx
        .execute(
            "INSERT OR IGNORE INTO triggers VALUES (?1,?2,'running',NULL)",
            params![workspace, id],
        )
        .map_err(err)?
        == 1;
    if claimed {
        append(tx, workspace, "trigger_claimed", json!({"operation_id":id}))?;
    }
    Ok(claimed)
}

pub fn run_trigger(workspace: &str, id: &str) -> Result<TriggerResult, String> {
    validate_workspace(workspace)?;
    runtime::validate_run_id(id)?;
    let mut db = open()?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    verify_chain(&tx, workspace)?;
    if !claim_trigger(&tx, workspace, id)? {
        let (status, run_id) = tx
            .query_row(
                "SELECT status,run_id FROM triggers WHERE workspace=?1 AND operation_id=?2",
                params![workspace, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(err)?;
        return Ok(TriggerResult {
            operation_id: id.into(),
            status,
            run_id,
            reused: true,
        });
    }
    tx.commit().map_err(err)?;
    run_claimed(workspace, id)
}

fn run_claimed(workspace: &str, id: &str) -> Result<TriggerResult, String> {
    let mode = if workspace == DEFAULT_WORKSPACE {
        invoice::Mode::Good
    } else {
        invoice::Mode::Alternative
    };
    let completed = invoice::current_build()
        .and_then(|build| invoice::run(mode, &build, None, &Default::default()));
    let (status, run_id) = match &completed {
        Ok(run) => (
            if run.cancelled {
                "cancelled".into()
            } else {
                format!("{:?}", run.status).to_ascii_lowercase()
            },
            Some(run.scope.run_id.clone()),
        ),
        Err(_) => ("blocked".into(), None),
    };
    let mut db = open()?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    verify_chain(&tx, workspace)?;
    tx.execute("UPDATE triggers SET status=?3,run_id=?4 WHERE workspace=?1 AND operation_id=?2 AND status='running'",
        params![workspace,id,status,run_id]).map_err(err)?;
    append(
        &tx,
        workspace,
        "trigger_finalized",
        json!({"operation_id":id,"status":status,"run_id":run_id,"error":completed.err()}),
    )?;
    tx.commit().map_err(err)?;
    Ok(TriggerResult {
        operation_id: id.into(),
        status,
        run_id,
        reused: false,
    })
}

fn verify_chain(db: &Connection, workspace: &str) -> Result<usize, String> {
    let mut stmt = db
        .prepare("SELECT seq,event,previous,digest FROM audit WHERE workspace=?1 ORDER BY seq")
        .map_err(err)?;
    let mut rows = stmt.query([workspace]).map_err(err)?;
    let mut expected_seq = 1;
    let mut previous = "genesis".to_string();
    while let Some(row) = rows.next().map_err(err)? {
        let seq: i64 = row.get(0).map_err(err)?;
        let event: String = row.get(1).map_err(err)?;
        let prior: String = row.get(2).map_err(err)?;
        let digest: String = row.get(3).map_err(err)?;
        if seq != expected_seq
            || prior != previous
            || digest != event_digest(workspace, seq, &prior, &event)
        {
            return Err(format!("Audit chain mismatch at event {seq}."));
        }
        expected_seq += 1;
        previous = digest;
    }
    Ok(expected_seq as usize - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_tampering_and_claims_each_operation_once() -> Result<(), String> {
        let mut db = Connection::open_in_memory().map_err(err)?;
        db.execute_batch("CREATE TABLE audit(workspace,seq,event,previous,digest,PRIMARY KEY(workspace,seq)); CREATE TABLE triggers(workspace,operation_id,status,run_id,PRIMARY KEY(workspace,operation_id));").map_err(err)?;
        let tx = db.transaction().map_err(err)?;
        assert!(claim_trigger(&tx, DEFAULT_WORKSPACE, "nightly-1")?);
        assert!(!claim_trigger(&tx, DEFAULT_WORKSPACE, "nightly-1")?);
        assert!(claim_trigger(&tx, ALTERNATE_WORKSPACE, "nightly-1")?);
        tx.commit().map_err(err)?;
        assert_eq!(verify_chain(&db, DEFAULT_WORKSPACE)?, 1);
        db.execute(
            "UPDATE audit SET event='{}' WHERE workspace=?1",
            [DEFAULT_WORKSPACE],
        )
        .map_err(err)?;
        assert!(verify_chain(&db, DEFAULT_WORKSPACE).is_err());
        assert_eq!(verify_chain(&db, ALTERNATE_WORKSPACE)?, 1);
        Ok(())
    }

    #[test]
    fn profiles_pin_distinct_approved_capabilities() {
        let billing = seeded_profile(DEFAULT_WORKSPACE);
        let ledger = seeded_profile(ALTERNATE_WORKSPACE);
        assert_ne!(billing.print_profile, ledger.print_profile);
        assert_ne!(billing.rounding, ledger.rounding);
        assert!(validate_profile(&billing).is_ok());
        assert!(validate_profile(&ledger).is_ok());
        assert!(
            validate_profile(&Profile {
                target: "https://other.example/".into(),
                ..ledger
            })
            .is_err()
        );
    }

    #[test]
    fn typed_order_approval_binds_the_latest_revision_and_audit() -> Result<(), String> {
        let mut db = Connection::open_in_memory().map_err(err)?;
        initialize_catalog(&mut db)?;
        let pending = order_rule_review_at(&db)?;
        assert!(
            !pending.approved,
            "legacy approval cannot satisfy the typed gate"
        );
        assert!(approve_order_rule_at(&mut db, 1, "wrong-hash", "Synthetic reviewer").is_err());
        assert!(approve_order_rule_at(&mut db, 1, &pending.rule_hash, "").is_err());
        assert!(
            approve_order_rule_at(&mut db, 1, &pending.rule_hash, "Synthetic reviewer")?.approved
        );
        assert!(
            approve_order_rule_at(&mut db, 1, &pending.rule_hash, "Synthetic reviewer")?.approved
        );
        assert_eq!(verify_chain(&db, DEFAULT_WORKSPACE)?, 1);

        db.execute("UPDATE typed_rule_approvals SET actor='Other reviewer'", [])
            .map_err(err)?;
        assert!(!order_rule_review_at(&db)?.approved);
        db.execute(
            "UPDATE typed_rule_approvals SET actor='Synthetic reviewer'",
            [],
        )
        .map_err(err)?;
        let mut draft = latest_rule(&db, DEFAULT_WORKSPACE, "ORD-01")?;
        draft.revision = 2;
        draft.state = RuleState::Draft;
        draft.statement.push_str(" Threshold is unresolved.");
        db.execute(
            "INSERT INTO rules VALUES (?1, 'ORD-01', 2, ?2)",
            params![
                DEFAULT_WORKSPACE,
                serde_json::to_string(&draft).map_err(err)?
            ],
        )
        .map_err(err)?;
        let changed = order_rule_review_at(&db)?;
        assert!(!changed.approved);
        assert!(
            approve_order_rule_at(&mut db, 1, &pending.rule_hash, "Synthetic reviewer").is_err()
        );
        assert!(
            approve_order_rule_at(&mut db, 2, &changed.rule_hash, "Synthetic reviewer").is_err()
        );
        Ok(())
    }
}
