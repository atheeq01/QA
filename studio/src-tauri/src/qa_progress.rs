use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, State, WebviewWindow};
use ui_automation::run_progress::{ProgressSnapshot, RunProgress};

#[derive(Default)]
pub(crate) struct QaRequests {
    next: AtomicU32,
    active: Mutex<BTreeMap<u32, Arc<RunProgress>>>,
}

impl QaRequests {
    pub(crate) fn get(&self, id: Option<u32>) -> Result<Arc<RunProgress>, String> {
        let Some(id) = id else {
            return Ok(Arc::default());
        };
        self.active
            .lock()
            .map_err(|_| "QA request registry unavailable")?
            .get(&id)
            .cloned()
            .ok_or_else(|| "QA request is no longer active.".into())
    }
}

#[tauri::command]
pub(crate) fn ipc_begin_qa_request(
    window: WebviewWindow,
    requests: State<'_, QaRequests>,
    conversation_id: Option<String>,
    workspace_id: Option<String>,
    sequence: Option<i64>,
) -> Result<u32, String> {
    let mut active = requests
        .active
        .lock()
        .map_err(|_| "QA request registry unavailable")?;
    if active.len() >= 8 {
        return Err("Too many QA requests are active.".into());
    }
    let id = requests.next.fetch_add(1, Ordering::Relaxed);
    #[derive(Clone, Serialize)]
    struct ProgressUpdate {
        run_id: u32,
        snapshot: ProgressSnapshot,
    }
    let target = window.label().to_owned();
    let progress = RunProgress::with_listener(move |snapshot| {
        let _ = window.emit_to(
            target.as_str(),
            "qa-run-progress",
            ProgressUpdate {
                run_id: id,
                snapshot,
            },
        );
    });
    if let Some(conversation_id) = conversation_id {
        progress.bind_provider_conversation(conversation_id)?;
    }
    progress.bind_turn_scope(workspace_id, sequence);
    active.insert(id, Arc::new(progress));
    Ok(id)
}

#[tauri::command]
pub(crate) fn ipc_qa_request_progress(
    requests: State<'_, QaRequests>,
    run_id: u32,
) -> Result<ProgressSnapshot, String> {
    Ok(requests.get(Some(run_id))?.snapshot())
}

#[tauri::command]
pub(crate) fn ipc_answer_qa_login(
    requests: State<'_, QaRequests>,
    run_id: u32,
    workspace_id: String,
    sequence: i64,
    test_login: Option<(String, String)>,
) -> Result<(), String> {
    let progress = requests.get(Some(run_id))?;
    match test_login {
        Some((username, password)) => {
            progress.answer_login(&workspace_id, sequence, username, password)
        }
        None => progress.answer_saved_login(&workspace_id, sequence),
    }
}

#[tauri::command]
pub(crate) fn ipc_stop_qa_request(
    requests: State<'_, QaRequests>,
    run_id: u32,
) -> Result<(), String> {
    requests.get(Some(run_id))?.stop();
    Ok(())
}

#[tauri::command]
pub(crate) fn ipc_finish_qa_request(
    requests: State<'_, QaRequests>,
    run_id: u32,
) -> Result<ProgressSnapshot, String> {
    let progress = requests
        .active
        .lock()
        .map_err(|_| "QA request registry unavailable")?
        .remove(&run_id)
        .ok_or("QA request is no longer active.")?;
    Ok(progress.finish())
}
