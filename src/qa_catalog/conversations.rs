//! Local workspace chat. Provider sessions are disposable and never own history.

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{agent::ChatIntent, qa_workflow::QaTurnContext, workspace::SourceFocus};

mod follow_up;
mod resolution;

pub(super) fn migrate(db: &Connection) -> Result<(), String> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS workspace_conversations_v1 (
            workspace TEXT NOT NULL, id TEXT NOT NULL, title TEXT NOT NULL, touched INTEGER NOT NULL,
            PRIMARY KEY (workspace, id)
        );
        CREATE TABLE IF NOT EXISTS workspace_turns_v1 (
            workspace TEXT NOT NULL, conversation TEXT NOT NULL, seq INTEGER NOT NULL,
            request TEXT NOT NULL, reply TEXT, progress TEXT, sent INTEGER NOT NULL,
            answered INTEGER, PRIMARY KEY (workspace, conversation, seq),
            FOREIGN KEY (workspace, conversation) REFERENCES workspace_conversations_v1(workspace, id)
            ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS workspace_turn_runs_v1 (
            workspace TEXT NOT NULL, conversation TEXT NOT NULL, seq INTEGER NOT NULL,
            payload TEXT NOT NULL,
            PRIMARY KEY (workspace, conversation, seq),
            FOREIGN KEY (workspace, conversation, seq) REFERENCES workspace_turns_v1(workspace, conversation, seq)
            ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS workspace_turn_run_claims_v1 (
            workspace TEXT NOT NULL, conversation TEXT NOT NULL, seq INTEGER NOT NULL,
            PRIMARY KEY (workspace, conversation, seq),
            FOREIGN KEY (workspace, conversation, seq) REFERENCES workspace_turns_v1(workspace, conversation, seq)
            ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS workspace_chat_summaries_v1 (
            workspace TEXT NOT NULL, conversation TEXT NOT NULL, through_seq INTEGER NOT NULL,
            summary TEXT NOT NULL,
            PRIMARY KEY (workspace, conversation),
            FOREIGN KEY (workspace, conversation) REFERENCES workspace_conversations_v1(workspace, id)
            ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS workspace_active_chat_v1 (
            workspace TEXT PRIMARY KEY NOT NULL, conversation TEXT NOT NULL,
            FOREIGN KEY (workspace, conversation) REFERENCES workspace_conversations_v1(workspace, id)
            ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS workspace_chat_clear_boundary_v1 (
            workspace TEXT NOT NULL, conversation TEXT NOT NULL, next_seq INTEGER NOT NULL,
            PRIMARY KEY (workspace, conversation),
            FOREIGN KEY (workspace, conversation) REFERENCES workspace_conversations_v1(workspace, id)
            ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS workspace_chat_legacy_import_v1 (
            workspace TEXT PRIMARY KEY NOT NULL
        );
        CREATE TABLE IF NOT EXISTS workspace_chat_working_memory_v1 (
            workspace TEXT NOT NULL, conversation TEXT NOT NULL, seq INTEGER NOT NULL, payload TEXT NOT NULL,
            PRIMARY KEY (workspace,conversation),
            FOREIGN KEY (workspace,conversation,seq) REFERENCES workspace_turns_v1(workspace,conversation,seq)
            ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS workspace_chat_pins_v1 (
            workspace TEXT NOT NULL, conversation TEXT NOT NULL,
            PRIMARY KEY (workspace,conversation),
            FOREIGN KEY (workspace,conversation) REFERENCES workspace_conversations_v1(workspace,id)
            ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS workspace_chat_resolved_turns_v1 (
            workspace TEXT NOT NULL, conversation TEXT NOT NULL, seq INTEGER NOT NULL, payload TEXT NOT NULL,
            PRIMARY KEY (workspace,conversation,seq),
            FOREIGN KEY (workspace,conversation,seq) REFERENCES workspace_turns_v1(workspace,conversation,seq)
            ON DELETE CASCADE
        );",
    )
    .map_err(super::err)
}

#[derive(Deserialize, Serialize)]
pub struct Turn {
    pub id: u32,
    pub request: String,
    pub reply: Option<Value>,
    pub progress: Option<Value>,
}

#[derive(Deserialize, Serialize)]
pub struct Conversation {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub updated_ms: i64,
    pub turns: Vec<Turn>,
}

#[derive(Serialize)]
pub struct Prepared {
    pub sequence: u32,
    pub title: String,
    pub provider_scope: String,
    pub route: ChatIntent,
    pub execute: bool,
    pub history: Vec<QaTurnContext>,
    pub follow_up: Option<Value>,
    resolved: Option<resolution::ResolvedRequest>,
}

fn scope(workspace: Option<&str>) -> Result<&str, String> {
    if let Some(workspace) = workspace {
        crate::workspace::resolve_registered(workspace)?;
        return Ok(workspace);
    }
    Ok("general")
}

fn valid_id(id: &str) -> Result<(), String> {
    if id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit() && !b.is_ascii_uppercase(),
        })
    {
        Ok(())
    } else {
        Err("Invalid conversation identifier.".into())
    }
}

fn provider_scope(workspace: &str, id: &str, boundary: u32) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("{workspace}\0{id}"));
    if boundary > 0 {
        hasher.update(boundary.to_be_bytes());
    }
    let digest = format!("{:x}", hasher.finalize());
    format!(
        "{}-{}-{}-{}-{}",
        &digest[..8],
        &digest[8..12],
        &digest[12..16],
        &digest[16..20],
        &digest[20..32]
    )
}

fn insert_chat(db: &Connection, workspace: &str, id: &str, question: &str) -> Result<(), String> {
    let title: String = question.chars().take(72).collect();
    db.execute(
        "INSERT INTO workspace_conversations_v1 VALUES (?1, ?2, ?3, unixepoch('subsec') * 1000)
         ON CONFLICT (workspace, id) DO UPDATE SET touched = excluded.touched,
            title = COALESCE(NULLIF(workspace_conversations_v1.title, ''), excluded.title)",
        params![workspace, id, title],
    )
    .map_err(super::err)?;
    Ok(())
}

fn read_turns(db: &Connection, workspace: &str, id: &str) -> Result<Vec<Turn>, String> {
    let mut statement = db
        .prepare("SELECT t.seq, t.request, t.reply, t.progress,
                  CASE WHEN t.reply IS NULL THEN r.payload END
                  FROM workspace_turns_v1 t LEFT JOIN workspace_turn_runs_v1 r USING(workspace, conversation, seq)
                  WHERE t.workspace=?1 AND t.conversation=?2 ORDER BY t.seq")
        .map_err(super::err)?;
    let rows = statement
        .query_map(params![workspace, id], |row| {
            Ok((
                row.get(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })
        .map_err(super::err)?;
    rows.map(|row| {
        let (id, request, reply, progress, recovered_run) = row.map_err(super::err)?;
        if contains_inline_login(&request) {
            return Ok(Turn {id,request:"[Private test login omitted]".into(), reply:Some(serde_json::json!({"localEvidence":true,"text":"Private login details are not restored from chat history."})),progress:None});
        }
        let reply = match (reply, recovered_run) {
            (Some(reply), _) => Some(serde_json::from_str(&reply).map_err(super::err)?),
            (None, Some(run)) => {
                let mut run: Value = serde_json::from_str(&run).map_err(super::err)?;
                run["text"] = Value::String(
                    "The QA run saved its evidence before the chat response was completed.".into(),
                );
                Some(run)
            }
            (None, None) => None,
        };
        Ok(Turn {
            id,
            request,
            reply,
            progress: progress
                .map(|value| serde_json::from_str(&value))
                .transpose()
                .map_err(super::err)?,
        })
    })
    .collect()
}

pub fn list(
    workspace: Option<&str>,
    legacy: Vec<Conversation>,
) -> Result<Vec<Conversation>, String> {
    let workspace = scope(workspace)?;
    let mut db = super::open()?;
    if !legacy.is_empty() {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(super::err)?;
        let first_import = tx
            .execute(
                "INSERT OR IGNORE INTO workspace_chat_legacy_import_v1 VALUES (?1)",
                [workspace],
            )
            .map_err(super::err)?
            == 1;
        for chat in legacy
            .into_iter()
            .rev()
            .take(if first_import { 8 } else { 0 })
        {
            valid_id(&chat.id)?;
            let Some(first) = chat.turns.first() else {
                continue;
            };
            let existing: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM workspace_conversations_v1 WHERE workspace=?1 AND id=?2)",
                params![workspace, chat.id], |row| row.get(0),
            ).map_err(super::err)?;
            if existing {
                continue;
            }
            insert_chat(
                &tx,
                workspace,
                &chat.id,
                &crate::run_progress::public_message(&first.request),
            )?;
            for mut turn in chat.turns.into_iter().take(20) {
                if let Some(reply) = turn.reply.as_mut().and_then(Value::as_object_mut) {
                    reply.insert("localEvidence".into(), Value::Bool(true));
                    reply.insert("legacyEvidence".into(), Value::Bool(true));
                }
                let request = crate::run_progress::public_message(&turn.request);
                tx.execute(
                    "INSERT INTO workspace_turns_v1 VALUES (?1,?2,?3,?4,?5,NULL,unixepoch(),unixepoch())",
                    params![workspace, chat.id, turn.id, request, encode(turn.reply)?],
                ).map_err(super::err)?;
            }
        }
        tx.commit().map_err(super::err)?;
    }
    list_chats(&db, workspace)
}

fn list_chats(db: &Connection, workspace: &str) -> Result<Vec<Conversation>, String> {
    let mut statement = db
        .prepare(
        "SELECT c.id,c.title,p.conversation IS NOT NULL,CAST(c.touched AS INTEGER) FROM workspace_conversations_v1 c
         LEFT JOIN workspace_active_chat_v1 a ON a.workspace=c.workspace AND a.conversation=c.id
         LEFT JOIN workspace_chat_pins_v1 p ON p.workspace=c.workspace AND p.conversation=c.id
         WHERE c.workspace=?1 ORDER BY a.conversation IS NULL, c.touched DESC, c.rowid DESC",
        )
        .map_err(super::err)?;
    statement
        .query_map([workspace], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
            ))
        })
        .map_err(super::err)?
        .enumerate()
        .map(|(index, row)| {
            let (id, title, pinned, updated_ms) = row.map_err(super::err)?;
            let turns = if index == 0 {
                read_turns(db, workspace, &id)?
            } else {
                Vec::new()
            };
            Ok(Conversation {
                id,
                title,
                turns,
                pinned,
                updated_ms,
            })
        })
        .collect()
}

pub fn load(workspace: Option<&str>, id: &str) -> Result<Vec<Turn>, String> {
    let workspace = scope(workspace)?;
    valid_id(id)?;
    let mut db = super::open()?;
    select_chat(&mut db, workspace, id, false)
}

pub fn create(workspace: Option<&str>, id: &str) -> Result<(), String> {
    let workspace = scope(workspace)?;
    valid_id(id)?;
    select_chat(&mut super::open()?, workspace, id, true)?;
    Ok(())
}

pub fn rename(workspace: Option<&str>, id: &str, title: &str) -> Result<String, String> {
    let workspace = scope(workspace)?;
    valid_id(id)?;
    let title = crate::run_progress::public_message(title);
    if title.is_empty() || title.chars().count() > 72 || title.chars().any(char::is_control) {
        return Err("Enter a title of up to 72 characters.".into());
    }
    let count = super::open()?
        .execute(
            "UPDATE workspace_conversations_v1 SET title=?3 WHERE workspace=?1 AND id=?2",
            params![workspace, id, title],
        )
        .map_err(super::err)?;
    if count == 0 {
        return Err("This chat could not be found.".into());
    }
    Ok(title)
}

pub fn pin(workspace: Option<&str>, id: &str, pinned: bool) -> Result<(), String> {
    let workspace = scope(workspace)?;
    valid_id(id)?;
    let db = super::open()?;
    if pinned {
        db.execute(
            "INSERT INTO workspace_chat_pins_v1 VALUES (?1,?2) ON CONFLICT DO NOTHING",
            params![workspace, id],
        )
    } else {
        db.execute(
            "DELETE FROM workspace_chat_pins_v1 WHERE workspace=?1 AND conversation=?2",
            params![workspace, id],
        )
    }
    .map_err(super::err)?;
    Ok(())
}

fn select_chat(
    db: &mut Connection,
    workspace: &str,
    id: &str,
    create: bool,
) -> Result<Vec<Turn>, String> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(super::err)?;
    if create {
        insert_chat(&tx, workspace, id, "")?;
    }
    let count = tx
        .execute(
            "INSERT INTO workspace_active_chat_v1
         SELECT workspace,id FROM workspace_conversations_v1 WHERE workspace=?1 AND id=?2
         ON CONFLICT(workspace) DO UPDATE SET conversation=excluded.conversation",
            params![workspace, id],
        )
        .map_err(super::err)?;
    if count == 0 {
        return Err("This chat could not be found.".into());
    }
    let turns = read_turns(&tx, workspace, id)?;
    tx.commit().map_err(super::err)?;
    Ok(turns)
}

fn contains_inline_login(question: &str) -> bool {
    let lower = question.to_ascii_lowercase();
    (lower.contains("password") || lower.contains("passwd"))
        && (lower.contains("username") || lower.contains("user name") || lower.contains("login"))
        && (lower.contains(['"', '\'', '=', ':'])
            || lower
                .split_whitespace()
                .any(|s| s.len() >= 6 && s.chars().any(|c| c.is_ascii_digit())))
}

pub fn begin(workspace: Option<&str>, id: &str, question: &str) -> Result<Prepared, String> {
    begin_turn(workspace, id, question, false)
}

pub fn begin_browser(workspace: &str, id: &str, question: &str) -> Result<Prepared, String> {
    begin_turn(Some(workspace), id, question, true)
}

fn begin_turn(
    workspace: Option<&str>,
    id: &str,
    question: &str,
    browser: bool,
) -> Result<Prepared, String> {
    if contains_inline_login(question) {
        return Err(
            "Enter test credentials using the local login option. They cannot be stored in chat."
                .into(),
        );
    }
    let root = workspace;
    let workspace = scope(workspace)?;
    let mut db = super::open()?;
    let (sequence, turns, boundary) = append_request(&mut db, workspace, id, question)?;
    let title = db
        .query_row(
            "SELECT title FROM workspace_conversations_v1 WHERE workspace=?1 AND id=?2",
            params![workspace, id],
            |row| row.get(0),
        )
        .map_err(super::err)?;
    if browser {
        return Ok(Prepared {
            sequence,
            title,
            provider_scope: provider_scope(workspace, id, boundary),
            route: ChatIntent::Execution,
            execute: true,
            history: Vec::new(),
            follow_up: None,
            resolved: None,
        });
    }
    let memory: Option<resolution::WorkingMemory> = db.query_row(
        "SELECT payload FROM workspace_chat_working_memory_v1 WHERE workspace=?1 AND conversation=?2",
        params![workspace,id], |row| row.get::<_, String>(0),
    ).optional().map_err(super::err)?.map(|payload| serde_json::from_str(&payload)).transpose().map_err(super::err)?;
    let resolved = resolution::resolve(question, &turns, memory.as_ref());
    if let Some(resolution) = &resolved {
        db.execute(
            "INSERT INTO workspace_chat_resolved_turns_v1 VALUES (?1,?2,?3,?4)",
            params![
                workspace,
                id,
                sequence,
                serde_json::to_string(resolution).map_err(super::err)?
            ],
        )
        .map_err(super::err)?;
    }
    let classified = crate::agent::chat_intent_with_context(
        question,
        turns
            .iter()
            .rev()
            .any(|turn| turn.reply.as_ref().is_some_and(|r| r["git"].is_object())),
    );
    let route = if matches!(classified, ChatIntent::Report | ChatIntent::ReportDraft) {
        classified
    } else if !crate::agent::forbids_chat_execution(question)
        && resolved.as_ref().is_some_and(|request| request.execute)
    {
        ChatIntent::Execution
    } else if classified == ChatIntent::Conversation
        && report_follow_up(question)
        && previous_report_turn(&turns).is_some()
    {
        ChatIntent::Report
    } else {
        classified
    };
    let mut history = recent_history(&turns);
    if let Some(summary) = summarize_older(&db, workspace, id, &turns)? {
        // Keep historical excerpts separate from recent verbatim user/assistant pairs.
        history.insert(
            0,
            QaTurnContext {
                prompt: summary,
                response: String::new(),
                verdict: String::new(),
                blocker: None,
                focus: Vec::new(),
            },
        );
    }
    let follow_up = resolved
        .as_ref()
        .filter(|_| !matches!(route, ChatIntent::Report | ChatIntent::ReportDraft))
        .and_then(resolution::local_response)
        .or_else(|| {
            if resolved.is_some() || matches!(route, ChatIntent::Report | ChatIntent::ReportDraft) {
                None
            } else {
                follow_up::answer(question, root, &turns)
            }
        })
        .map(|mut reply| {
            reply["localEvidence"] = Value::Bool(true);
            reply
        });
    crate::studio_log::log(
        "CHAT",
        format!(
            "workspace={workspace} conversation={id} sequence={sequence} exchanges={} prior_run={:?} route={route:?} local={} context_bytes={}",
            history.len(),
            resolved
                .as_ref()
                .and_then(|request| request.previous_run.as_deref()),
            follow_up.is_some(),
            history
                .iter()
                .map(|turn| turn.prompt.len() + turn.response.len())
                .sum::<usize>(),
        ),
    );
    Ok(Prepared {
        sequence,
        title,
        provider_scope: provider_scope(workspace, id, boundary),
        route,
        execute: route == ChatIntent::Execution && follow_up.is_none(),
        history,
        follow_up,
        resolved,
    })
}

fn previous_report_turn(turns: &[Turn]) -> Option<&Turn> {
    turns
        .iter()
        .rev()
        .find(|turn| turn.reply.is_some())
        .filter(|turn| {
            turn.reply.as_ref().is_some_and(|reply| {
                reply["reports"]
                    .as_array()
                    .is_some_and(|hits| !hits.is_empty())
            })
        })
}

fn report_follow_up(question: &str) -> bool {
    let lower = question.to_ascii_lowercase();
    [
        "that rule",
        "this rule",
        "that policy",
        "this policy",
        "that requirement",
        "those requirements",
        "that deadline",
        "that report",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase))
}

pub fn answer_report_turn(
    workspace: &str,
    id: &str,
    sequence: u32,
    prefer_gemini: bool,
    progress: &crate::run_progress::RunProgress,
) -> Result<crate::workspace::report_knowledge::ReportSummary, String> {
    answer_report_turn_with_strategy(
        workspace,
        id,
        sequence,
        prefer_gemini,
        Default::default(),
        progress,
    )
}

pub fn answer_report_turn_with_strategy(
    workspace: &str,
    id: &str,
    sequence: u32,
    prefer_gemini: bool,
    strategy: crate::workspace::report_knowledge::retrieval::SearchStrategy,
    progress: &crate::run_progress::RunProgress,
) -> Result<crate::workspace::report_knowledge::ReportSummary, String> {
    let workspace = scope(Some(workspace))?;
    valid_id(id)?;
    let turns = {
        let db = super::open()?;
        let boundary: u32 = db.query_row(
            "SELECT next_seq FROM workspace_chat_clear_boundary_v1 WHERE workspace=?1 AND conversation=?2",
            params![workspace, id], |row| row.get(0),
        ).optional().map_err(super::err)?.unwrap_or_default();
        if progress.provider_conversation() != Some(&provider_scope(workspace, id, boundary)) {
            return Err("The request belongs to another conversation.".into());
        }
        read_turns(&db, workspace, id)?
    };
    let (turn, prior) = turns.split_last().ok_or("No report turn is pending.")?;
    if turn.id != sequence || turn.reply.is_some() {
        return Err("The report turn is no longer pending.".into());
    }
    let route = crate::agent::chat_intent(&turn.request);
    let draft = route == ChatIntent::ReportDraft;
    let follow_up = report_follow_up(&turn.request);
    if !matches!(route, ChatIntent::Report | ChatIntent::ReportDraft) && !follow_up {
        return Err("The pending turn does not request report evidence.".into());
    }
    let previous = follow_up
        .then(|| previous_report_turn(prior))
        .flatten()
        .and_then(|turn| turn.reply.as_ref())
        .and_then(|reply| reply["reports"].as_array())
        .map(Vec::as_slice);
    let question = crate::workspace::report_chat::catalog_query(
        &turn.request,
        prior
            .iter()
            .rev()
            .take_while(|turn| turn.reply.is_some())
            .map(|turn| turn.request.as_str()),
    );
    crate::workspace::report_chat::answer(
        workspace,
        &question,
        draft,
        follow_up.then_some(previous.unwrap_or_default()),
        prefer_gemini.then_some(strategy),
        progress,
    )
}

fn summarize_older(
    db: &Connection,
    workspace: &str,
    id: &str,
    turns: &[Turn],
) -> Result<Option<String>, String> {
    let completed: Vec<_> = turns.iter().filter(|turn| turn.reply.is_some()).collect();
    let end = completed.len().saturating_sub(history_window());
    let Some(last) = completed.get(..end).and_then(|older| older.last()) else {
        return Ok(None);
    };
    let summary: String = completed[..end]
        .iter()
        .rev()
        .take(6)
        .rev()
        .map(|turn| format!("[{}] {}", turn.id, bounded(&turn.request, 120)))
        .collect::<Vec<_>>()
        .join("\n");
    db.execute(
        "INSERT INTO workspace_chat_summaries_v1 VALUES (?1,?2,?3,?4)
         ON CONFLICT (workspace,conversation) DO UPDATE SET through_seq=excluded.through_seq, summary=excluded.summary
         WHERE excluded.through_seq > through_seq",
        params![workspace,id,last.id,summary],
    ).map_err(super::err)?;
    Ok(Some(format!(
        "Earlier conversation requests (local message references):\n{summary}"
    )))
}

fn append_request(
    db: &mut Connection,
    workspace: &str,
    id: &str,
    question: &str,
) -> Result<(u32, Vec<Turn>, u32), String> {
    valid_id(id)?;
    let question = question.trim();
    if contains_inline_login(question) {
        return Err("Private credentials must stay outside stored chat.".into());
    }
    if question.is_empty() || question.len() > 4_000 {
        return Err("Enter a message of up to 4,000 bytes.".into());
    }
    let safe = crate::run_progress::public_message(question);
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(super::err)?;
    let turns = read_turns(&tx, workspace, id)?;
    let boundary: u32 = tx.query_row(
        "SELECT next_seq FROM workspace_chat_clear_boundary_v1 WHERE workspace=?1 AND conversation=?2",
        params![workspace,id], |row| row.get(0),
    ).optional().map_err(super::err)?.unwrap_or_default();
    let sequence = turns
        .last()
        .map_or(Some(0), |turn| turn.id.checked_add(1))
        .ok_or("Conversation is full.")?
        .max(boundary);
    insert_chat(&tx, workspace, id, &safe)?;
    tx.execute(
        "INSERT OR IGNORE INTO workspace_active_chat_v1 VALUES (?1,?2)",
        params![workspace, id],
    )
    .map_err(super::err)?;
    tx.execute(
        "INSERT INTO workspace_turns_v1 (workspace,conversation,seq,request,sent) VALUES (?1,?2,?3,?4,unixepoch())",
        params![workspace, id, sequence, safe],
    ).map_err(super::err)?;
    tx.commit().map_err(super::err)?;
    Ok((sequence, turns, boundary))
}

fn encode(value: Option<Value>) -> Result<Option<String>, String> {
    fn project(value: Value) -> Value {
        match value {
            Value::Object(fields) => Value::Object(
                fields
                    .into_iter()
                    .map(|(key, value)| {
                        let value = match key.as_str() {
                            "screenshot" => Value::Null,
                            "captures" | "images" => Value::Array(Vec::new()),
                            _ => project(value),
                        };
                        (key, value)
                    })
                    .collect(),
            ),
            Value::Array(items) => Value::Array(items.into_iter().map(project).collect()),
            Value::String(text) => Value::String(crate::run_progress::public_message(&text)),
            other => other,
        }
    }
    let encoded = value.map(|value| project(value).to_string());
    if encoded.as_ref().is_some_and(|text| text.len() > 512 * 1024) {
        return Err("This reply exceeds the conversation storage limit. The QA report remains in project evidence.".into());
    }
    Ok(encoded)
}

pub fn finish(
    workspace: Option<&str>,
    id: &str,
    sequence: u32,
    reply: Value,
    progress: Option<Value>,
) -> Result<(), String> {
    let workspace = scope(workspace)?;
    valid_id(id)?;
    finish_turn(&super::open()?, workspace, id, sequence, reply, progress)
}

pub fn claim_workflow_turn(workspace: &str, id: &str, sequence: u32) -> Result<(), String> {
    claim_project_turn(workspace, id, sequence, Some(false)).map(|_| ())
}

pub fn claim_case_draft_turn(workspace: &str, id: &str, sequence: u32) -> Result<String, String> {
    claim_project_turn(workspace, id, sequence, Some(true))
}

pub fn claim_browser_workflow_turn(
    workspace: &str,
    id: &str,
    sequence: u32,
) -> Result<String, String> {
    claim_project_turn(workspace, id, sequence, None)
}

fn claim_project_turn(
    workspace: &str,
    id: &str,
    sequence: u32,
    draft: Option<bool>,
) -> Result<String, String> {
    let workspace = scope(Some(workspace))?;
    valid_id(id)?;
    let db = super::open()?;
    let question: String = db.query_row(
        "SELECT request FROM workspace_turns_v1 WHERE workspace=?1 AND conversation=?2 AND seq=?3",
        params![workspace, id, sequence],
        |row| row.get(0),
    ).map_err(super::err)?;
    if let Some(draft) = draft {
        let intent = crate::agent::chat_intent(&question);
        if draft {
            if intent != ChatIntent::ReportDraft {
                return Err("This turn does not request a test case draft.".into());
            }
        } else if matches!(intent, ChatIntent::Report | ChatIntent::ReportDraft)
            || crate::agent::forbids_chat_execution(&question)
            || report_follow_up(&question)
        {
            return Err("This turn requests read-only evidence.".into());
        }
    }
    let count = db.execute(
        "INSERT OR IGNORE INTO workspace_turn_run_claims_v1
         SELECT workspace, conversation, seq FROM workspace_turns_v1
         WHERE workspace=?1 AND conversation=?2 AND seq=?3 AND answered IS NULL
         AND NOT EXISTS (SELECT 1 FROM workspace_turn_runs_v1 WHERE workspace=?1 AND conversation=?2 AND seq=?3)",
        params![workspace,id,sequence],
    ).map_err(super::err)?;
    if count != 1 {
        return Err("This conversation turn is unavailable for a new QA run.".into());
    }
    Ok(question)
}

pub fn apply_resolved_workflow(
    request: &mut crate::qa_workflow::QaRequest,
    id: &str,
    sequence: u32,
    progress: &crate::run_progress::RunProgress,
) -> Result<(), String> {
    let workspace = scope(Some(&request.workspace_id))?;
    valid_id(id)?;
    let saved: Option<String> = super::open()?.query_row(
        "SELECT payload FROM workspace_chat_resolved_turns_v1 WHERE workspace=?1 AND conversation=?2 AND seq=?3",
        params![workspace,id,sequence], |row| row.get(0),
    ).optional().map_err(super::err)?;
    if let Some(saved) = saved {
        let saved: Value = serde_json::from_str(&saved).map_err(super::err)?;
        if saved["execute"] != true {
            return Err("This follow-up requires a reviewed new request before execution.".into());
        }
        request.prompt = saved["objective"]
            .as_str()
            .ok_or("Missing resolved QA objective.")?
            .into();
        request.web = saved["execution"]
            .get("web")
            .filter(|value| !value.is_null())
            .cloned();
        request.base = saved["execution"]["base"].as_str().map(str::to_owned);
        request.head = saved["execution"]["head"].as_str().map(str::to_owned);
        if crate::dynamic_runner::targeted_control(&request.prompt) {
            progress.require_local_qa();
        }
    }
    Ok(())
}

pub fn record_workflow(
    workspace: &str,
    id: &str,
    sequence: u32,
    workflow: &crate::qa_workflow::QaWorkflow,
    prompt: &str,
    execution: Value,
) -> Result<(), String> {
    let workspace = scope(Some(workspace))?;
    valid_id(id)?;
    let mut workflow = serde_json::to_value(workflow).map_err(super::err)?;
    // The owned report retains full telemetry. Chat keeps the assertion and evidence indexes.
    for (group, key) in [("network_lab", "requests"), ("console_issues", "items")] {
        if let Some(items) = workflow[group][key].as_array_mut() {
            items.truncate(24);
        }
    }
    let payload = encode(Some(serde_json::json!({
        "workflow": workflow, "workflowRequest": prompt, "execution": execution,
    })))?;
    let memory = resolution::WorkingMemory::from_workflow(sequence, prompt, &workflow, &execution);
    let mut db = super::open()?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(super::err)?;
    tx.execute(
        "INSERT INTO workspace_turn_runs_v1 VALUES (?1,?2,?3,?4)",
        params![workspace, id, sequence, payload],
    )
    .map_err(super::err)?;
    tx.execute(
        "INSERT INTO workspace_chat_working_memory_v1 VALUES (?1,?2,?3,?4)
         ON CONFLICT(workspace,conversation) DO UPDATE SET seq=excluded.seq,payload=excluded.payload WHERE excluded.seq>seq",
        params![workspace,id,sequence, encode(Some(serde_json::to_value(memory).map_err(super::err)?))?],
    ).map_err(super::err)?;
    tx.commit().map_err(super::err)
}

fn finish_turn(
    db: &Connection,
    workspace: &str,
    id: &str,
    sequence: u32,
    mut reply: Value,
    progress: Option<Value>,
) -> Result<(), String> {
    let run: Option<String> = db.query_row(
        "SELECT payload FROM workspace_turn_runs_v1 WHERE workspace=?1 AND conversation=?2 AND seq=?3",
        params![workspace, id, sequence], |row| row.get(0),
    ).optional().map_err(super::err)?;
    let fields = reply
        .as_object_mut()
        .ok_or("Invalid conversation response.")?;
    for key in ["workflow", "workflowRequest", "execution"] {
        fields.remove(key);
    }
    if let Some(run) = run {
        let run: serde_json::Map<String, Value> = serde_json::from_str(&run).map_err(super::err)?;
        fields.extend(run);
    }
    let encoded = encode(Some(reply))?;
    let count = db
        .execute(
            "UPDATE workspace_turns_v1 SET reply=?4,progress=?5,answered=unixepoch()
         WHERE workspace=?1 AND conversation=?2 AND seq=?3 AND answered IS NULL",
            params![workspace, id, sequence, encoded, encode(progress)?],
        )
        .map_err(super::err)?;
    if count == 0 {
        let previous: Option<String> = db.query_row(
            "SELECT reply FROM workspace_turns_v1 WHERE workspace=?1 AND conversation=?2 AND seq=?3",
            params![workspace, id, sequence], |row| row.get(0),
        ).optional().map_err(super::err)?;
        if previous != encoded {
            return Err("Conversation turn is unavailable or already completed.".into());
        }
    }
    Ok(())
}

pub fn delete(workspace: Option<&str>, id: &str) -> Result<(), String> {
    let workspace = scope(workspace)?;
    valid_id(id)?;
    delete_chat(&super::open()?, workspace, id)?;
    Ok(())
}

fn delete_chat(db: &Connection, workspace: &str, id: &str) -> Result<(), String> {
    db.execute(
        "DELETE FROM workspace_conversations_v1 WHERE workspace=?1 AND id=?2",
        params![workspace, id],
    )
    .map_err(super::err)?;
    Ok(())
}

pub fn delete_all(workspace: Option<&str>) -> Result<usize, String> {
    let db = super::open()?;
    let count = match workspace.map(str::trim).filter(|s| !s.is_empty()) {
        Some(ws) => {
            let ws = scope(Some(ws))?;
            let _ = db.execute(
                "DELETE FROM workspace_active_conversation_v1 WHERE workspace=?1",
                params![ws],
            );
            db.execute(
                "DELETE FROM workspace_conversations_v1 WHERE workspace=?1",
                params![ws],
            )
            .map_err(super::err)?
        }
        None => {
            let _ = db.execute("DELETE FROM workspace_active_conversation_v1", []);
            db.execute("DELETE FROM workspace_conversations_v1", [])
                .map_err(super::err)?
        }
    };
    let _ = db.execute_batch("VACUUM;");
    Ok(count)
}

pub fn clear(workspace: Option<&str>, id: &str) -> Result<(), String> {
    let workspace = scope(workspace)?;
    valid_id(id)?;
    clear_chat(&mut super::open()?, workspace, id)
}

fn clear_chat(db: &mut Connection, workspace: &str, id: &str) -> Result<(), String> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(super::err)?;
    let count = tx
        .execute(
            "UPDATE workspace_conversations_v1 SET title='' WHERE workspace=?1 AND id=?2",
            params![workspace, id],
        )
        .map_err(super::err)?;
    if count == 0 {
        return Err("This chat could not be found.".into());
    }
    tx.execute(
        "INSERT INTO workspace_chat_clear_boundary_v1
         SELECT workspace,conversation,MAX(seq)+1 FROM workspace_turns_v1
         WHERE workspace=?1 AND conversation=?2 GROUP BY workspace,conversation
         ON CONFLICT(workspace,conversation) DO UPDATE SET next_seq=excluded.next_seq",
        params![workspace, id],
    )
    .map_err(super::err)?;
    for statement in [
        "DELETE FROM workspace_turns_v1 WHERE workspace=?1 AND conversation=?2",
        "DELETE FROM workspace_chat_summaries_v1 WHERE workspace=?1 AND conversation=?2",
    ] {
        tx.execute(statement, params![workspace, id])
            .map_err(super::err)?;
    }
    tx.commit().map_err(super::err)
}

pub fn history_window() -> usize {
    std::env::var("QA_CHAT_HISTORY_EXCHANGES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .map_or(7, |value| value.clamp(1, 20))
}

fn recent_history(turns: &[Turn]) -> Vec<QaTurnContext> {
    let mut remaining = std::env::var("QA_CHAT_HISTORY_BYTES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(18_000)
        .clamp(1_024, 48_000);
    let mut history: Vec<_> = turns
        .iter()
        .rev()
        .filter_map(|turn| {
            let reply = turn.reply.as_ref()?;
            let workflow = &reply["workflow"];
            let prompt = bounded(
                reply["workflowRequest"].as_str().unwrap_or(&turn.request),
                800.min(remaining),
            );
            remaining -= prompt.len();
            let private_evidence = reply["localEvidence"].as_bool() == Some(true)
                || ["workflow", "git", "code", "run", "reports"]
                    .iter()
                    .any(|key| !reply[*key].is_null());
            let response = if private_evidence {
                String::new()
            } else {
                bounded(
                    reply["text"].as_str().unwrap_or_default(),
                    1_600.min(remaining),
                )
            };
            remaining -= response.len();
            if prompt.is_empty() {
                return None;
            }
            let focus = reply["code"]
                .as_array()
                .into_iter()
                .flatten()
                .take(3)
                .filter_map(|function| {
                    Some(SourceFocus {
                        path: function["path"].as_str()?.into(),
                        name: function["name"].as_str()?.into(),
                        line: function["start_line"]
                            .as_u64()
                            .and_then(|line| line.try_into().ok()),
                    })
                })
                .collect();
            let blocker = workflow["steps"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|step| step["kind"] != "cleanup")
                .find_map(|step| {
                    step["checks"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|check| {
                            check["cleanup"] != true
                                && matches!(check["status"].as_str(), Some("blocked" | "failed"))
                        })
                        .and_then(|check| {
                            check["detail"]
                                .as_str()
                                .or_else(|| check["summary"].as_str())
                                .or_else(|| check["reason"].as_str())
                        })
                        .or_else(|| {
                            matches!(step["status"].as_str(), Some("blocked" | "failed"))
                                .then(|| {
                                    step["detail"].as_str().or_else(|| step["summary"].as_str())
                                })
                                .flatten()
                        })
                })
                .map(|raw| raw.chars().take(280).collect::<String>());
            Some(QaTurnContext {
                prompt,
                response,
                verdict: workflow["verdict"]
                    .as_str()
                    .filter(|v| {
                        matches!(
                            *v,
                            "Passed"
                                | "Failed"
                                | "Blocked"
                                | "Unable to verify"
                                | "Partial execution"
                                | "Not executed"
                        )
                    })
                    .unwrap_or_default()
                    .to_owned(),
                blocker,
                focus,
            })
        })
        .take(history_window())
        .collect();
    history.reverse();
    history
}

pub(crate) fn bounded(text: &str, maximum: usize) -> String {
    text[..text.floor_char_boundary(maximum.min(text.len()))].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CHAT: &str = "01234567-89ab-cdef-0123-456789abcdef";
    const OTHER: &str = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";

    fn database() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        migrate(&db).unwrap();
        db
    }

    #[test]
    fn orders_turns_and_isolates_workspace_and_provider_scope() {
        let mut db = database();
        assert_eq!(
            append_request(&mut db, "a", CHAT, "Check save").unwrap().0,
            0
        );
        assert_eq!(
            append_request(&mut db, "b", CHAT, "Check search")
                .unwrap()
                .0,
            0
        );
        assert_ne!(provider_scope("a", CHAT, 0), provider_scope("b", CHAT, 0));
        assert!(read_turns(&db, "b", CHAT).unwrap()[0].reply.is_none());
        let reply = json!({"text":"One assertion passed", "images":[["capture","data:private"]], "workflow":{"fake":true}});
        finish_turn(&db, "a", CHAT, 0, reply.clone(), None).unwrap();
        finish_turn(&db, "a", CHAT, 0, reply, None).unwrap();
        assert!(finish_turn(&db, "a", CHAT, 0, json!({"text":"different"}), None).is_err());
        let (seq, history, _) = append_request(&mut db, "a", CHAT, "Why?").unwrap();
        assert_eq!(seq, 1);
        assert_eq!(history[0].request, "Check save");
        let saved = history[0].reply.as_ref().unwrap();
        assert_eq!(saved["images"], json!([]));
        assert!(saved.get("workflow").is_none());
        assert_eq!(
            read_turns(&db, "b", CHAT).unwrap()[0].request,
            "Check search"
        );
    }

    #[test]
    fn private_login_stays_out_of_conversation_and_scope_is_preserved() {
        let mut db = database();
        assert!(
            append_request(
                &mut db,
                "a",
                CHAT,
                r#"use the username "sample" password "example""#
            )
            .is_err()
        );
        assert!(read_turns(&db, "a", CHAT).unwrap().is_empty());
        let (seq, _, _) = append_request(&mut db, "a", CHAT, "check the item").unwrap();
        let payload = json!({"workflowRequest":"check the item","workflow":{"verdict":"Blocked","steps":[{"status":"blocked","checks":[{"status":"blocked","kind":"preflight","detail":"Local test build missing"}]} ]}});
        db.execute(
            "INSERT INTO workspace_turn_runs_v1 VALUES (?1,?2,?3,?4)",
            params!["a", CHAT, seq, payload.to_string()],
        )
        .unwrap();
        finish_turn(
            &db,
            "a",
            CHAT,
            seq,
            json!({"localEvidence":true,"text":"private evidence"}),
            None,
        )
        .unwrap();
        let turns = read_turns(&db, "a", CHAT).unwrap();
        let history = recent_history(&turns);
        assert_eq!(history[0].verdict, "Blocked");
        assert!(history[0].response.is_empty());
        let retry =
            resolution::resolve("Use the provided test login and continue", &turns, None).unwrap();
        assert!(retry.execute);
        assert_eq!(
            serde_json::to_value(retry).unwrap()["objective"],
            "check the item"
        );
        assert!(read_turns(&db, "b", CHAT).unwrap().is_empty());
    }

    #[test]
    fn recent_context_and_older_summary_reference_original_turns() {
        let mut db = database();
        for i in 0..history_window() + 3 {
            let (id, _, _) = append_request(&mut db, "a", CHAT, &format!("Question {i}")).unwrap();
            finish_turn(&db, "a", CHAT, id, json!({"text":"Answer"}), None).unwrap();
        }
        let turns = read_turns(&db, "a", CHAT).unwrap();
        assert_eq!(recent_history(&turns).len(), history_window());
        let summary = summarize_older(&db, "a", CHAT, &turns).unwrap().unwrap();
        assert!(summary.contains("[2] Question 2"), "{summary}");
        assert!(!summary.contains("[3] Question 3"), "{summary}");
    }

    #[test]
    fn local_follow_ups_reuse_assertions_and_keep_retest_explicit() {
        let turns = [Turn {
            id: 0,
            request: "Test Save".into(),
            progress: None,
            reply: Some(json!({
                "text": "FAIL", "execution": {"web": null, "base":"HEAD~1","head":"HEAD"},
                "workflow": {"steps":[{"checks":[
                    {"title":"Submit valid form","status":"failed","detail":"Required displayName omitted"},
                    {"title":"Login","status":"passed"},
                ]}], "network_lab":{"timings":[
                    {"method":"GET","url":"/fixture","transport":"http","count":2,"median_ms":12.0,"max_ms":18.0}
                ]}},
            })),
        }];
        for question in [
            "Why did that fail?",
            "How can I fix it?",
            "Explain this to the developer",
            "Generate a Jira bug description",
        ] {
            let reply = follow_up::answer(question, None, &turns).unwrap();
            let answer = reply["text"].as_str().unwrap();
            assert!(answer.contains("Required displayName omitted"), "{answer}");
            assert!(!answer.contains("Login"), "{answer}");
            assert!(reply["compose"].is_null());
        }
        assert_eq!(
            follow_up::answer("Retest it", None, &turns).unwrap()["compose"],
            "Test Save"
        );
        let timing =
            follow_up::answer("What were the timings for the previous run?", None, &turns).unwrap();
        assert!(timing["findings"].to_string().contains("maximum 18.0 ms"));
        assert!(timing["compose"].is_null());
        assert!(follow_up::answer("Test the search field", None, &turns).is_none());
    }

    #[test]
    fn reopening_catalog_recovers_workflow_saved_before_the_chat_reply() {
        let path = std::env::temp_dir().join(format!(
            "{}-conversation.sqlite",
            crate::browser::next_browser_run_id()
        ));
        {
            let mut db = Connection::open(&path).unwrap();
            migrate(&db).unwrap();
            let (seq, _, _) = append_request(&mut db, "a", CHAT, "Verify checkout").unwrap();
            db.execute(
                "INSERT INTO workspace_turn_runs_v1 VALUES (?1,?2,?3,?4)",
                params![
                    "a", CHAT, seq,
                    json!({"workflow": {"steps": [{"status": "failed", "title": "Submit checkout", "summary": "Required field missing"}]}}).to_string()
                ],
            ).unwrap();
        }
        let db = Connection::open(&path).unwrap();
        let saved = read_turns(&db, "a", CHAT).unwrap();
        let reply = follow_up::answer("How can I fix it?", None, &saved).unwrap();
        assert!(
            reply["text"]
                .as_str()
                .unwrap()
                .contains("Required field missing")
        );
        assert!(read_turns(&db, "b", CHAT).unwrap().is_empty());
        drop(db);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn session_selection_clear_and_delete_are_workspace_scoped() {
        let mut db = database();
        append_request(&mut db, "a", CHAT, "First request").unwrap();
        append_request(&mut db, "b", CHAT, "Another workspace").unwrap();
        select_chat(&mut db, "a", OTHER, true).unwrap();
        let chats = list_chats(&db, "a").unwrap();
        assert_eq!(chats[0].id, OTHER);
        assert!(chats[0].turns.is_empty());
        assert_eq!(chats[1].id, CHAT);

        select_chat(&mut db, "a", CHAT, false).unwrap();
        assert_eq!(list_chats(&db, "a").unwrap()[0].id, CHAT);
        db.execute(
            "INSERT INTO workspace_turn_runs_v1 VALUES (?1,?2,0,'{}')",
            params!["a", CHAT],
        )
        .unwrap();
        clear_chat(&mut db, "a", CHAT).unwrap();
        clear_chat(&mut db, "a", CHAT).unwrap();
        let chats = list_chats(&db, "a").unwrap();
        assert_eq!(chats[0].id, CHAT);
        assert!(chats[0].title.is_empty());
        assert!(chats[0].turns.is_empty());
        let run_count: u32 = db
            .query_row("SELECT COUNT(*) FROM workspace_turn_runs_v1", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(run_count, 0);

        let (seq, history, boundary) =
            append_request(&mut db, "a", CHAT, "After clearing").unwrap();
        assert_eq!(seq, 1);
        assert!(history.is_empty());
        assert_ne!(
            provider_scope("a", CHAT, boundary),
            provider_scope("a", CHAT, 0)
        );
        assert!(finish_turn(&db, "a", CHAT, 0, json!({"text":"Late reply"}), None).is_err());
        delete_chat(&db, "a", CHAT).unwrap();
        assert_eq!(list_chats(&db, "a").unwrap()[0].id, OTHER);
        assert_eq!(
            list_chats(&db, "b").unwrap()[0].turns[0].request,
            "Another workspace"
        );
    }
}
