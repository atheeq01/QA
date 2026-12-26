use crate::studio;
use serde::Serialize;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};
use ui_automation::invoice::{self, Mode, Run};
use ui_automation::qa_catalog;

static TICKET: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Serialize)]
pub struct Approval {
    pub token: u64,
    pub build: String,
    pub case_id: &'static str,
    pub target: &'static str,
    pub subject: &'static str,
    pub rule: String,
    pub profile_revision: u32,
    pub workspace: &'static str,
    mode: Mode,
    previous: Option<String>,
    #[serde(skip)]
    created: Instant,
}

#[derive(Serialize)]
pub struct Reply {
    pub text: String,
    pub approval: Option<Approval>,
    pub evidence: Option<Run>,
}

#[derive(Serialize)]
pub struct Restored {
    pub runs: Vec<Run>,
    pub current_build: String,
    pub stale: Vec<String>,
    pub messages: Vec<qa_catalog::ChatMessage>,
}

pub struct Conversation {
    target: String,
    mode: Mode,
    pending: Option<Approval>,
    workflow: Option<WorkflowApproval>,
    last: Option<String>,
    active: Option<Arc<AtomicBool>>,
}

impl Default for Conversation {
    fn default() -> Self {
        Self {
            target: invoice::TARGET.into(),
            mode: Mode::Good,
            pending: None,
            workflow: None,
            last: None,
            active: None,
        }
    }
}

pub fn select(state: &Mutex<Conversation>, target: &str, mode: Mode) -> Result<(), String> {
    if target != invoice::TARGET {
        studio::find_approved_target(target)?;
    }
    let mut state = state.lock().map_err(|_| "conversation lock poisoned")?;
    if state.active.is_some() {
        return Err("Wait for the current run to finish or cancel it.".into());
    }
    if state.target != target || state.mode != mode {
        state.pending = None;
        state.workflow = None;
    }
    if state.mode.workspace() != mode.workspace() {
        state.last = None;
    }
    state.target = target.into();
    state.mode = mode;
    Ok(())
}

pub fn restore(state: &Mutex<Conversation>) -> Result<Restored, String> {
    let mut state = state.lock().map_err(|_| "conversation lock poisoned")?;
    let runs = invoice::history_for(state.mode.workspace(), 30)?;
    let current_build = invoice::current_build()?;
    let stale = runs
        .iter()
        .filter(|run| !invoice::is_current(run, &current_build))
        .map(|run| run.scope.run_id.clone())
        .collect();
    if state.last.is_none() {
        state.last = runs.first().map(|r| r.scope.run_id.clone());
    }
    Ok(Restored {
        runs,
        current_build,
        stale,
        messages: qa_catalog::chat_history(state.mode.workspace())?,
    })
}

pub fn turn(state: &Mutex<Conversation>, raw: &str) -> Result<Reply, String> {
    let message = studio::validate_chat_message(raw)?.to_ascii_lowercase();
    let message = message.trim_end_matches(['.', '?', '!']);
    let mut state = state.lock().map_err(|_| "conversation lock poisoned")?;
    if state.target != invoice::TARGET {
        return Err("Invoice Print is registered for the synthetic invoice target.".into());
    }
    let mut reply = Reply {
        text: String::new(),
        approval: None,
        evidence: None,
    };
    let rerun = matches!(message, "rerun" | "rerun after the fix" | "run again");
    let start = matches!(
        message,
        "test whether print saves my entire invoice" | "test invoice print" | "test print"
    );
    let inspect = matches!(
        message,
        "show me the evidence" | "show evidence" | "show the evidence"
    );
    let missing = matches!(
        message,
        "which lines are missing" | "show missing rows" | "why did this fail"
    );
    if inspect || missing {
        let Some(id) = state.last.as_deref() else {
            reply.text = "Run the invoice check first to collect evidence.".into();
            return Ok(reply);
        };
        let run = invoice::load_for(state.mode.workspace(), id)?;
        let scope = &run.scope;
        let context = format!(
            "{} · {} · {} · build {} · run {}",
            scope.target,
            scope.subject,
            scope.rule,
            scope.build.get(..12).unwrap_or(&scope.build),
            scope.run_id
        );
        let finding = if inspect {
            if run.pdf.is_some() {
                "This is the file captured for the selected run.".into()
            } else {
                "This run has no delivered PDF. The timeline records where it stopped.".into()
            }
        } else if run.actual_pages.is_none() {
            "No line verdict is available because the PDF was not verified.".into()
        } else if run.missing.is_empty() {
            "No invoice line IDs are missing.".into()
        } else {
            format!("Missing lines: {}.", run.missing.join(", "))
        };
        reply.text = format!("{finding}\n{context}");
        reply.evidence = Some(run);
    } else if start || rerun {
        if state.active.is_some() {
            return Err("An invoice run is already active.".into());
        }
        let previous = if rerun {
            Some(
                state
                    .last
                    .clone()
                    .ok_or("Run the invoice check once before rerunning.")?,
            )
        } else {
            None
        };
        let approval = Approval {
            token: TICKET.fetch_add(1, Ordering::Relaxed),
            build: invoice::current_build()?,
            case_id: state.mode.case(),
            target: invoice::TARGET,
            subject: invoice::SUBJECT,
            rule: invoice::execution_rule(state.mode)?,
            profile_revision: qa_catalog::profile(state.mode.workspace())?.revision,
            workspace: state.mode.workspace(),
            mode: state.mode,
            previous,
            created: Instant::now(),
        };
        qa_catalog::audit(
            state.mode.workspace(),
            "approval_requested",
            serde_json::json!({
                "operation": "invoice_print", "target": invoice::TARGET, "build": approval.build,
                "case": approval.case_id, "rule": approval.rule, "profile_revision": approval.profile_revision,
            }),
        )?;
        state.pending = Some(approval.clone());
        reply.text = "I’ll click Print on INV-QA-004, save the PDF, and compare the delivered pages with the approved invoice rows.".into();
        reply.approval = Some(approval);
    } else {
        reply.text = "Ask to test invoice print, list the missing lines, inspect evidence, or rerun after the fix.".into();
    }
    if start || rerun || inspect || missing {
        let request = if start {
            "Test whether Print saves my entire invoice."
        } else if rerun {
            "Rerun after the fix."
        } else if inspect {
            "Show me the evidence."
        } else {
            "Which lines are missing?"
        };
        qa_catalog::retain_chat(
            state.mode.workspace(),
            request,
            &reply.text,
            reply.evidence.as_ref().map(|run| run.scope.run_id.as_str()),
        )?;
    }
    Ok(reply)
}

pub fn cancel(state: &Mutex<Conversation>) -> Result<(), String> {
    let mut state = state.lock().map_err(|_| "conversation lock poisoned")?;
    if state.pending.is_some() || state.active.is_some() {
        qa_catalog::audit(
            state.mode.workspace(),
            "cancel_requested",
            serde_json::json!({"target": state.target}),
        )?;
    }
    state.pending = None;
    state.workflow = None;
    if let Some(active) = &state.active {
        active.store(true, Ordering::Release);
    }
    Ok(())
}

pub fn confirm(state: &Mutex<Conversation>, token: u64) -> Result<Run, String> {
    let (approval, cancel) = {
        let mut state = state.lock().map_err(|_| "conversation lock poisoned")?;
        let approval = state
            .pending
            .as_ref()
            .filter(|approval| {
                state.target == invoice::TARGET
                    && state.mode == approval.mode
                    && token == approval.token
                    && approval.created.elapsed() < Duration::from_secs(120)
            })
            .ok_or("Confirmation expired. Request the check again.")?;
        if state.active.is_some() {
            return Err("An invoice run is already active.".into());
        }
        let approval = approval.clone();
        state.pending = None;
        if invoice::execution_rule(approval.mode)? != approval.rule
            || qa_catalog::profile(approval.workspace)?.revision != approval.profile_revision
        {
            return Err("Rule or workspace profile changed. Request a new confirmation.".into());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        state.active = Some(cancel.clone());
        (approval, cancel)
    };
    struct ActiveRunGuard<'a>(&'a Mutex<Conversation>);
    impl Drop for ActiveRunGuard<'_> {
        fn drop(&mut self) {
            if let Ok(mut guard) = self.0.lock() {
                guard.active = None;
            }
        }
    }
    let _active_guard = ActiveRunGuard(state);
    let result = invoice::run(approval.mode, &approval.build, approval.previous, &cancel);
    drop(_active_guard);
    let mut state = state.lock().map_err(|_| "conversation lock poisoned")?;
    state.active = None;
    if let Ok(run) = &result {
        state.last = Some(run.scope.run_id.clone());
    }
    result
}

pub fn artifact(
    state: &Mutex<Conversation>,
    id: &str,
    page: Option<usize>,
) -> Result<Vec<u8>, String> {
    let state = state.lock().map_err(|_| "conversation lock poisoned")?;
    if state.target != invoice::TARGET {
        return Err("Select the invoice target before opening this evidence.".into());
    }
    invoice::artifact_for(state.mode.workspace(), id, page)
}

#[derive(Clone, Serialize)]
pub struct WorkflowApproval {
    pub token: u64,
    pub operation: String,
    pub target: String,
    pub build: String,
    pub rule: Option<String>,
    #[serde(skip)]
    mode: Option<String>,
    #[serde(skip)]
    issued: Instant,
}

pub fn prepare_workflow(
    state: &Mutex<Conversation>,
    operation: &str,
    mode: Option<String>,
) -> Result<WorkflowApproval, String> {
    let mut state = state.lock().map_err(|_| "conversation lock poisoned")?;
    if state.active.is_some() {
        return Err("A run is already active.".into());
    }
    let build = workflow_build(operation, &state.target)?;
    if operation == "WEB-FORM-001" {
        studio::validate_broken_mode(mode.as_deref())?;
    } else if mode.is_some() {
        return Err("Workflow mode is fixed by the case.".into());
    }
    let approval = WorkflowApproval {
        token: TICKET.fetch_add(1, Ordering::Relaxed),
        operation: operation.into(),
        target: state.target.clone(),
        build,
        rule: workflow_rule(operation)?,
        mode,
        issued: Instant::now(),
    };
    qa_catalog::audit(
        qa_catalog::DEFAULT_WORKSPACE,
        "approval_requested",
        serde_json::to_value(&approval).map_err(|e| e.to_string())?,
    )?;
    state.workflow = Some(approval.clone());
    Ok(approval)
}

fn workflow_build(operation: &str, target: &str) -> Result<String, String> {
    match (operation, target) {
        ("WEB-FORM-001" | "D02" | "D03", "web-fixture") => ui_automation::qa_checks::web_build(),
        ("D01", "tauri-fixture") => ui_automation::tauri::order_build(),
        _ => Err("This workflow is not registered for the active target.".into()),
    }
}

fn workflow_rule(operation: &str) -> Result<Option<String>, String> {
    if operation == "WEB-FORM-001" {
        Ok(None)
    } else {
        ui_automation::qa_checks::approved_revision(operation).map(Some)
    }
}

pub fn take_workflow(
    state: &Mutex<Conversation>,
    token: u64,
    expected_operation: Option<&str>,
) -> Result<(String, Option<String>), String> {
    let mut state = state.lock().map_err(|_| "conversation lock poisoned")?;
    let approval = state
        .workflow
        .as_ref()
        .filter(|approval| {
            token == approval.token
                && approval.target == state.target
                && approval.issued.elapsed() < Duration::from_secs(120)
                && expected_operation.map_or_else(
                    || approval.operation != "WEB-FORM-001",
                    |operation| operation == approval.operation,
                )
        })
        .ok_or("Workflow confirmation expired or no longer matches this target.")?
        .clone();
    if state.active.is_some() {
        return Err("A run is already active.".into());
    }
    state.workflow = None;
    if workflow_build(&approval.operation, &approval.target)? != approval.build {
        return Err("Target build changed. Request a new confirmation.".into());
    }
    if workflow_rule(&approval.operation)? != approval.rule {
        return Err("Approved rule changed. Request a new confirmation.".into());
    }
    qa_catalog::audit(
        qa_catalog::DEFAULT_WORKSPACE,
        "workflow_confirmed",
        serde_json::to_value(&approval).map_err(|e| e.to_string())?,
    )?;
    state.active = Some(Arc::new(AtomicBool::new(false)));
    Ok((approval.operation, approval.mode))
}

pub fn finish_workflow(state: &Mutex<Conversation>) -> Result<(), String> {
    state
        .lock()
        .map_err(|_| "conversation lock poisoned")?
        .active = None;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_and_parameters_invalidate_pending_confirmation() {
        let state = Mutex::new(Conversation::default());
        let ask = || {
            turn(&state, "Test whether Print saves my entire invoice.")
                .unwrap()
                .approval
                .unwrap()
                .token
        };
        let old = ask();
        select(&state, "wpf-fixture", Mode::Good).unwrap();
        assert!(confirm(&state, old).is_err());
        select(&state, invoice::TARGET, Mode::Good).unwrap();
        let second = ask();
        select(&state, invoice::TARGET, Mode::FirstPage).unwrap();
        assert!(confirm(&state, second).is_err());
        let third = ask();
        cancel(&state).unwrap();
        assert!(confirm(&state, third).is_err());
        assert!(
            turn(&state, "Show me the evidence")
                .unwrap()
                .approval
                .is_none()
        );
    }
}
