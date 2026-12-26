use crate::qa_progress::QaRequests;
use ui_automation::jira::{self, Disposition, VerifyRequest};
use ui_automation::qa_catalog::conversations;
use ui_automation::qa_workflow::durable::{self, EntryPoint, ResponseSource, RunContext};
use ui_automation::workspace::Workspace;

#[tauri::command]
pub(crate) async fn ipc_list_workspace_chats(
    workspace_id: Option<String>,
    legacy: Option<Vec<conversations::Conversation>>,
) -> Result<Vec<conversations::Conversation>, String> {
    crate::platform_ipc::blocking(move || {
        conversations::list(workspace_id.as_deref(), legacy.unwrap_or_default())
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_load_workspace_chat(
    workspace_id: Option<String>,
    conversation_id: String,
) -> Result<Vec<conversations::Turn>, String> {
    crate::platform_ipc::blocking(move || {
        conversations::load(workspace_id.as_deref(), &conversation_id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_create_workspace_chat(
    workspace_id: Option<String>,
    conversation_id: String,
) -> Result<(), String> {
    crate::platform_ipc::blocking(move || {
        conversations::create(workspace_id.as_deref(), &conversation_id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_rename_workspace_chat(
    workspace_id: Option<String>,
    conversation_id: String,
    title: String,
) -> Result<String, String> {
    crate::platform_ipc::blocking(move || {
        conversations::rename(workspace_id.as_deref(), &conversation_id, &title)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_pin_workspace_chat(
    workspace_id: Option<String>,
    conversation_id: String,
    pinned: bool,
) -> Result<(), String> {
    crate::platform_ipc::blocking(move || {
        conversations::pin(workspace_id.as_deref(), &conversation_id, pinned)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_begin_workspace_turn(
    workspace_id: Option<String>,
    conversation_id: String,
    question: String,
    browser_qa: Option<bool>,
) -> Result<conversations::Prepared, String> {
    crate::platform_ipc::blocking(move || {
        if browser_qa == Some(true) {
            let id = workspace_id
                .as_deref()
                .ok_or("Open a project before running browser QA.")?;
            conversations::begin_browser(id, &conversation_id, &question)
        } else {
            conversations::begin(workspace_id.as_deref(), &conversation_id, &question)
        }
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_finish_workspace_turn(
    workspace_id: Option<String>,
    conversation_id: String,
    sequence: u32,
    reply: serde_json::Value,
    progress: Option<serde_json::Value>,
) -> Result<(), String> {
    crate::platform_ipc::blocking(move || {
        conversations::finish(
            workspace_id.as_deref(),
            &conversation_id,
            sequence,
            reply,
            progress,
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_delete_workspace_chat(
    workspace_id: Option<String>,
    conversation_id: String,
) -> Result<Vec<conversations::Conversation>, String> {
    crate::platform_ipc::blocking(move || {
        conversations::delete(workspace_id.as_deref(), &conversation_id)?;
        conversations::list(workspace_id.as_deref(), Vec::new())
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_clear_all_workspace_chats(
    workspace_id: Option<String>,
) -> Result<usize, String> {
    crate::platform_ipc::blocking(move || conversations::delete_all(workspace_id.as_deref()))
        .await
}

#[tauri::command]
pub(crate) async fn ipc_jira_list() -> Result<Vec<RunContext>, String> {
    crate::platform_ipc::blocking(jira::list).await
}

#[tauri::command]
pub(crate) async fn ipc_jira_contract(
    id: String,
    revision: u32,
) -> Result<jira::FixtureContract, String> {
    crate::platform_ipc::blocking(move || jira::fixture_contract(&id, revision)).await
}

#[tauri::command]
pub(crate) async fn ipc_jira_intake(raw: String) -> Result<RunContext, String> {
    crate::platform_ipc::blocking(move || jira::intake(&raw)).await
}

#[tauri::command]
pub(crate) async fn ipc_jira_triage(
    window: tauri::WebviewWindow,
    id: String,
    revision: u32,
    disposition: Disposition,
) -> Result<RunContext, String> {
    if window.label() != "main" {
        return Err("Confirm Jira triage from the Studio main window.".into());
    }
    crate::platform_ipc::blocking(move || jira::confirm_triage(&id, revision, disposition)).await
}

#[tauri::command]
pub(crate) async fn ipc_jira_verify(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    id: String,
    revision: u32,
    request: VerifyRequest,
) -> Result<RunContext, String> {
    use tauri::Manager;
    if window.label() != "main" {
        return Err("Verify Jira fixtures from the Studio main window.".into());
    }
    crate::platform_ipc::blocking(move || {
        let state = app.state::<crate::studio::StudioState>();
        let _fixture_guard = state
            .fixture_operation
            .try_lock()
            .map_err(|_| "A Studio fixture operation is already running.")?;
        jira::verify(&id, revision, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_jira_approve_rule(
    window: tauri::WebviewWindow,
    id: String,
    revision: u32,
) -> Result<ui_automation::qa_catalog::OrderRuleReview, String> {
    if window.label() != "main" {
        return Err("Approve the Jira fixture rule from the Studio main window.".into());
    }
    crate::platform_ipc::blocking(move || {
        let review = jira::rule_for_review(&id, revision)?;
        ui_automation::qa_catalog::approve_jira_fixture_rule(
            review.rule.version,
            &review.rule_hash,
            crate::confirm_order_rule,
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_business_runs() -> Result<Vec<RunContext>, String> {
    crate::platform_ipc::blocking(durable::list).await
}

#[tauri::command]
pub(crate) async fn ipc_start_business_run(entry: EntryPoint) -> Result<RunContext, String> {
    crate::platform_ipc::blocking(move || durable::start(entry)).await
}

#[tauri::command]
pub(crate) async fn ipc_advance_business_run(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    id: String,
    revision: u32,
    answer: Option<String>,
) -> Result<RunContext, String> {
    use tauri::Manager;
    if window.label() != "main" {
        return Err("Resume workflow checkpoints from the Studio main window.".into());
    }
    crate::platform_ipc::blocking(move || {
        let state = app.state::<crate::studio::StudioState>();
        let _fixture_guard = state
            .fixture_operation
            .try_lock()
            .map_err(|_| "A Studio fixture operation is already running.")?;
        durable::advance(&id, revision, answer, ResponseSource::StudioOperator)
    })
    .await
}

#[cfg(windows)]
fn confirm_dependency_setup(message: &str) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_SETFOREGROUND, MB_TASKMODAL, MB_YESNO,
        MessageBoxW,
    };
    use windows::core::{PCWSTR, w};
    let prompt: Vec<u16> = message.encode_utf16().chain([0]).collect();
    // Keep the terminated UTF-16 buffer alive until the modal call returns.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(prompt.as_ptr()),
            w!("QA Forge project setup"),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TASKMODAL,
        ) == IDYES
    }
}

#[tauri::command]
pub(crate) async fn ipc_run_project_qa(
    test_login: Option<(String, String)>,
    test_accounts: Option<Vec<ui_automation::run_progress::TestAccount>>,
    mut request: ui_automation::qa_workflow::QaRequest,
    draft_only: Option<bool>,
    run_id: Option<u32>,
    conversation_id: Option<String>,
    sequence: Option<u32>,
    requests: tauri::State<'_, QaRequests>,
    startup_mgr: tauri::State<
        '_,
        std::sync::Arc<std::sync::Mutex<ui_automation::workspace::startup_runner::ProjectStartupManager>>,
    >,
) -> Result<ui_automation::qa_workflow::QaWorkflow, String> {
    let progress = requests.get(run_id)?;
    ui_automation::studio_log::log(
        "IPC",
        format!(
            "ipc_run_project_qa workspace={} run_id={:?} prompt_bytes={}",
            request.workspace_id,
            run_id,
            request.prompt.len()
        ),
    );
    let startup_mgr = std::sync::Arc::clone(startup_mgr.inner());
    crate::platform_ipc::blocking(move || {
        let workspace = request.workspace_id.clone();
        if request
            .web
            .as_ref()
            .and_then(|web| web.get("url").and_then(serde_json::Value::as_str))
            .is_some_and(|url| !url.trim().is_empty())
        {
            let (Some(id), Some(sequence)) = (&conversation_id, sequence) else {
                return Err("Browser QA requires a selected conversation turn.".into());
            };
            request.prompt = conversations::claim_browser_workflow_turn(&workspace, id, sequence)?;
            request.base = None;
            request.head = None;
        } else if draft_only == Some(true) {
            let (Some(id), Some(sequence)) = (&conversation_id, sequence) else {
                return Err("A project case draft requires a selected conversation turn.".into());
            };
            request.prompt = conversations::claim_case_draft_turn(&workspace, id, sequence)?;
            request.web = None;
            request.base = None;
            request.head = None;
        } else if let (Some(id), Some(sequence)) = (&conversation_id, sequence) {
            conversations::claim_workflow_turn(&workspace, id, sequence)?;
            conversations::apply_resolved_workflow(&mut request, id, sequence, &progress)?;
        }
        if draft_only != Some(true)
            && let Ok(mut guard) = startup_mgr.lock()
        {
            let snap = guard.status();
            if snap.running
                && snap.workspace_id.as_deref() == Some(workspace.as_str())
                && let Some(live_url) = snap.primary_frontend_url
            {
                let web_obj = request
                    .web
                    .get_or_insert_with(|| serde_json::json!({}));
                if let Some(obj) = web_obj.as_object_mut() {
                    let has_url = obj
                        .get("url")
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|u| !u.trim().is_empty());
                    if !has_url {
                        obj.insert("url".into(), serde_json::Value::String(live_url));
                    }
                    obj.entry("allow_writes")
                        .or_insert(serde_json::Value::Bool(true));
                }
            }
        }
        if draft_only != Some(true) {
            if let Some(accounts) = test_accounts
                && !accounts.is_empty()
            {
                progress.set_test_accounts(accounts)?;
            }
            if let Some((username, password)) = test_login {
                progress.set_test_login(username, password)?;
            }
        }
        #[cfg(windows)]
        progress.set_dependency_prompt(confirm_dependency_setup);
        let prompt = request.prompt.clone();
        let execution =
            serde_json::json!({"web": request.web, "base": request.base, "head": request.head});
        let result = ui_automation::qa_workflow::run(request, &progress)?;
        if let (Some(id), Some(sequence)) = (conversation_id, sequence) {
            conversations::record_workflow(&workspace, &id, sequence, &result, &prompt, execution)?;
        }
        Ok(result)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_explain_project(
    id: String,
    question: String,
    focus: Vec<ui_automation::workspace::SourceFocus>,
    run_id: Option<u32>,
    requests: tauri::State<'_, QaRequests>,
) -> Result<ui_automation::workspace::CodeExplanation, String> {
    let progress = requests.get(run_id)?;
    ui_automation::studio_log::log(
        "IPC",
        format!(
            "ipc_explain_project workspace={} focus={} question={}",
            id,
            focus.len(),
            ui_automation::studio_log::summarize_text(&question, 120)
        ),
    );
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::explain_project(&id, &question, &focus, &progress)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_draft_qa(
    question: String,
    run_id: Option<u32>,
    requests: tauri::State<'_, QaRequests>,
) -> Result<String, String> {
    let progress = requests.get(run_id)?;
    ui_automation::studio_log::log(
        "IPC",
        format!(
            "ipc_draft_qa question={}",
            ui_automation::studio_log::summarize_text(&question, 120)
        ),
    );
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::draft_qa_with_gemini(&question, &progress)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_answer_report_turn(
    workspace_id: String,
    conversation_id: String,
    sequence: u32,
    prefer_gemini: bool,
    strategy: Option<ui_automation::workspace::report_knowledge::retrieval::SearchStrategy>,
    run_id: u32,
    requests: tauri::State<'_, QaRequests>,
) -> Result<ui_automation::workspace::report_knowledge::ReportSummary, String> {
    let progress = requests.get(Some(run_id))?;
    crate::platform_ipc::blocking(move || {
        ui_automation::qa_catalog::conversations::answer_report_turn_with_strategy(
            &workspace_id,
            &conversation_id,
            sequence,
            prefer_gemini,
            strategy.unwrap_or_default(),
            &progress,
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_load_workflow_screenshot(path: String) -> Result<String, String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::qa_workflow::load_screenshot(&path)
            .ok_or_else(|| "Screenshot evidence is unavailable.".into())
    })
    .await
}

#[tauri::command]
pub(crate) fn ipc_classify_chat(
    question: &str,
    has_git_context: Option<bool>,
) -> ui_automation::agent::ChatIntent {
    ui_automation::agent::chat_intent_with_context(question, has_git_context.unwrap_or(false))
}

#[tauri::command]
pub(crate) async fn ipc_answer_conversation(
    question: String,
    history: Vec<ui_automation::qa_workflow::QaTurnContext>,
    run_id: Option<u32>,
    conversation_id: Option<String>,
    requests: tauri::State<'_, QaRequests>,
) -> Result<String, String> {
    let progress = requests.get(run_id)?;
    if let Some(conversation_id) = conversation_id {
        progress.bind_provider_conversation(conversation_id)?;
    }
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::answer_conversation(&question, &history, &progress)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_ask_project(
    id: String,
    question: String,
    history: Option<Vec<ui_automation::qa_workflow::QaTurnContext>>,
    run_id: Option<u32>,
    requests: tauri::State<'_, QaRequests>,
) -> Result<String, String> {
    let progress = requests.get(run_id)?;
    let history = history.unwrap_or_default();
    ui_automation::studio_log::log(
        "IPC",
        format!(
            "ipc_ask_project workspace={} history={} question={}",
            id,
            history.len(),
            ui_automation::studio_log::summarize_text(&question, 120)
        ),
    );
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::ask_project_with_history(&id, &question, &history, &progress)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_investigate_git(
    id: String,
    question: String,
    history: Vec<ui_automation::qa_workflow::QaTurnContext>,
    ranges: Vec<ui_automation::workspace::GitRange>,
    run_id: Option<u32>,
    requests: tauri::State<'_, QaRequests>,
) -> Result<ui_automation::workspace::GitChatReply, String> {
    let progress = requests.get(run_id)?;
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::investigate_git_chat(&id, &question, &history, &ranges, &progress)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_preview_git_chat_source(
    id: String,
    source: ui_automation::workspace::SourceReference,
) -> Result<String, String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::preview_git_chat_source(&id, &source)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_import_knowledge_report(
    id: String,
    name: String,
    kind: ui_automation::workspace::report_knowledge::ReportKind,
    text: String,
    gemini_test_data: bool,
) -> Result<ui_automation::workspace::report_knowledge::IngestedReport, String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::report_knowledge::import_report(
            &id,
            &name,
            kind,
            &text,
            gemini_test_data,
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_import_knowledge_report_bytes(
    id: String,
    name: String,
    kind: ui_automation::workspace::report_knowledge::ReportKind,
    bytes_base64: String,
    gemini_test_data: bool,
) -> Result<ui_automation::workspace::report_knowledge::IngestedReport, String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::report_knowledge::import_report_base64(
            &id,
            &name,
            kind,
            &bytes_base64,
            gemini_test_data,
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_edit_report_document(
    id: String,
    document: ui_automation::workspace::report_knowledge::ReportDocumentKey,
    name: String,
    kind: ui_automation::workspace::report_knowledge::ReportKind,
) -> Result<(), String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::report_knowledge::edit_document(&id, &document, &name, kind)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_remove_report_document(
    id: String,
    document: ui_automation::workspace::report_knowledge::ReportDocumentKey,
) -> Result<(), String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::report_knowledge::remove_document(&id, &document)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_replace_report_document(
    id: String,
    document: ui_automation::workspace::report_knowledge::ReportDocumentKey,
    filename: String,
    bytes_base64: String,
    gemini_test_data: bool,
) -> Result<ui_automation::workspace::report_knowledge::IngestedReport, String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::report_knowledge::replace_document(
            &id,
            &document,
            &filename,
            &bytes_base64,
            gemini_test_data,
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_index_project_reports(
    id: String,
) -> Result<Vec<ui_automation::workspace::report_knowledge::IngestedReport>, String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::report_knowledge::index_project_drafts(&id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_report_knowledge_coverage(
    id: String,
) -> Result<ui_automation::workspace::report_knowledge::ReportCoverage, String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::report_knowledge::get_coverage(&id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_save_report_embedding_key(api_key: String) -> Result<(), String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::report_knowledge::embedding::save_api_key(&api_key)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_report_embedding_test_connection()
-> Result<ui_automation::workspace::report_knowledge::embedding::EmbeddingConnectionStatus, String>
{
    crate::platform_ipc::blocking(move || {
        Ok(ui_automation::workspace::report_knowledge::embedding::test_connection())
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_report_indexing_pause(id: String) -> Result<(), String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::report_knowledge::pause_indexing(&id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_report_indexing_resume(
    id: String,
) -> Result<ui_automation::workspace::report_knowledge::ReportCoverage, String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::report_knowledge::resume_indexing(&id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_report_indexing_cancel(id: String) -> Result<(), String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::report_knowledge::cancel_indexing(&id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_report_indexing_rebuild(
    id: String,
    gemini: bool,
) -> Result<ui_automation::workspace::report_knowledge::ReportCoverage, String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::report_knowledge::rebuild_index(&id, gemini)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_report_ba_coverage(
    id: String,
    processed_sections: Vec<String>,
) -> Result<ui_automation::workspace::report_knowledge::progressive::ProgressiveBaAnalysis, String>
{
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::report_knowledge::progressive::analyze_ba_document_coverage(
            &id,
            &processed_sections,
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_requirements_catalog(
    id: String,
) -> Result<
    ui_automation::workspace::report_knowledge::requirements_catalog::RequirementCatalog,
    String,
> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::report_knowledge::requirements_catalog::extract_requirements_catalog(&id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_query_test_catalog(
    id: String,
    query: ui_automation::workspace::test_catalog::TestCatalogQuery,
) -> Result<ui_automation::workspace::test_catalog::PaginatedTestCatalog, String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::test_catalog::query_unified_catalog(&id, &query)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_discover_target_capabilities(
    id: String,
) -> Result<ui_automation::qa_workflow::readiness::TargetCapabilities, String> {
    crate::platform_ipc::blocking(move || {
        let root = ui_automation::workspace::resolve_registered(&id)?;
        let profile = ui_automation::workspace::profile::load_or_discover(&id).ok();
        let browser = std::path::Path::new(ui_automation::browser::CHROME_EXECUTABLE);
        Ok(
            ui_automation::qa_workflow::readiness::discover_target_capabilities(
                Some(&root),
                browser.is_file().then_some(browser),
                profile.as_ref(),
            ),
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_privacy_policy()
-> Result<ui_automation::workspace::privacy::PrivacyPolicy, String> {
    Ok(ui_automation::workspace::privacy::PrivacyPolicy::default())
}

#[tauri::command]
pub(crate) async fn ipc_report_similar_defects(
    id: String,
    query: String,
    strategy: String,
    top_k: Option<usize>,
) -> Result<Vec<ui_automation::workspace::report_knowledge::progressive::SimilarRecordHit>, String>
{
    crate::platform_ipc::blocking(move || {
        let parsed = ui_automation::workspace::report_knowledge::retrieval::SearchStrategy::parse(
            &strategy,
        )?;
        ui_automation::workspace::report_knowledge::progressive::find_similar_defects_or_jira(
            &id,
            &query,
            parsed,
            top_k.unwrap_or(8),
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_search_knowledge_reports(
    id: String,
    question: String,
    gemini: bool,
    run_id: Option<u32>,
    requests: tauri::State<'_, QaRequests>,
) -> Result<Vec<ui_automation::workspace::report_knowledge::ReportHit>, String> {
    let progress = requests.get(run_id)?;
    crate::platform_ipc::blocking(move || {
        progress.phase("Searching workspace reports")?;
        let hits = ui_automation::workspace::report_knowledge::search_with_progress(
            &id, &question, gemini, &progress,
        )?;
        progress.check()?;
        Ok(hits)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_review_commit(
    request: ui_automation::workspace::commit_review::CommitReviewRequest,
    run_id: Option<u32>,
    requests: tauri::State<'_, QaRequests>,
) -> Result<ui_automation::workspace::commit_review::CommitReview, String> {
    let progress = requests.get(run_id)?;
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::commit_review::review(request, &progress)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_summarize_test_reports(
    id: String,
    question: String,
    gemini: bool,
    run_id: Option<u32>,
    requests: tauri::State<'_, QaRequests>,
) -> Result<ui_automation::workspace::report_knowledge::ReportSummary, String> {
    let progress = requests.get(run_id)?;
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::report_knowledge::summarize_test_reports(
            &id, &question, gemini, &progress,
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_import_public_repository(url: String) -> Result<Workspace, String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::import_public_repository(&url)?.with_project_analysis()
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_review_project(
    id: String,
    goal: String,
    web: Option<ui_automation::workspace::WebExpectation>,
    run_id: Option<u32>,
    requests: tauri::State<'_, QaRequests>,
) -> Result<ui_automation::workspace::ProjectReview, String> {
    let progress = requests.get(run_id)?;
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::review_project_with_progress(&id, &goal, web, &progress)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_restore_code_folder(id: String) -> Result<Workspace, String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::inspect_registered(&id)?.with_project_analysis()
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_clear_project_cache(
    id: Option<String>,
    include_profiles: Option<bool>,
) -> Result<ui_automation::workspace::ClearCacheReport, String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::clear_project_cache(
            id.as_deref(),
            include_profiles.unwrap_or(false),
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_clear_all_cache() -> Result<ui_automation::workspace::ClearCacheReport, String>
{
    crate::platform_ipc::blocking(ui_automation::workspace::clear_all_cache_and_artifacts).await
}

#[tauri::command]
pub(crate) async fn ipc_get_runtime_profile(
    id: String,
) -> Result<ui_automation::workspace::profile::ProjectRuntimeProfile, String> {
    crate::platform_ipc::blocking(move || ui_automation::workspace::profile::load_or_discover(&id))
        .await
}

#[tauri::command]
pub(crate) async fn ipc_save_runtime_profile(
    id: String,
    profile: ui_automation::workspace::profile::ProjectRuntimeProfile,
) -> Result<ui_automation::workspace::profile::ProjectRuntimeProfile, String> {
    crate::platform_ipc::blocking(move || ui_automation::workspace::profile::save(&id, profile))
        .await
}

#[tauri::command]
pub(crate) async fn ipc_preview_runtime_profile(
    id: String,
    profile: ui_automation::workspace::profile::ProjectRuntimeProfile,
) -> Result<ui_automation::workspace::profile::AssertionPlanPreview, String> {
    crate::platform_ipc::blocking(move || {
        let root = ui_automation::workspace::resolve_registered(&id)?;
        Ok(profile.preview_plan(&root))
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_analyze_project_startup(
    id: String,
) -> Result<ui_automation::workspace::startup_plan::ProjectStartupPlan, String> {
    crate::platform_ipc::blocking(move || {
        let root = ui_automation::workspace::resolve_registered(&id)?;
        Ok(ui_automation::workspace::startup_plan::analyze_project_startup(&id, &root))
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_start_project_services(
    state: tauri::State<
        '_,
        std::sync::Arc<std::sync::Mutex<ui_automation::workspace::startup_runner::ProjectStartupManager>>,
    >,
    id: String,
    service_ids: Option<Vec<String>>,
) -> Result<ui_automation::workspace::startup_runner::ProjectSessionSnapshot, String> {
    let mgr = std::sync::Arc::clone(state.inner());
    crate::platform_ipc::blocking(move || {
        let root = ui_automation::workspace::resolve_registered(&id)?;
        let plan = ui_automation::workspace::startup_plan::analyze_project_startup(&id, &root);
        let selected: Vec<_> = plan
            .services
            .into_iter()
            .filter(|svc| match service_ids.as_ref() {
                Some(ids) => ids.contains(&svc.id),
                None => svc.can_auto_start,
            })
            .collect();
        let mut guard = mgr
            .lock()
            .map_err(|_| "Project startup manager lock poisoned.".to_owned())?;
        guard.start_services(&id, &root, &selected)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_project_startup_status(
    state: tauri::State<
        '_,
        std::sync::Arc<std::sync::Mutex<ui_automation::workspace::startup_runner::ProjectStartupManager>>,
    >,
) -> Result<ui_automation::workspace::startup_runner::ProjectSessionSnapshot, String> {
    let mgr = std::sync::Arc::clone(state.inner());
    crate::platform_ipc::blocking(move || {
        let mut guard = mgr
            .lock()
            .map_err(|_| "Project startup manager lock poisoned.".to_owned())?;
        Ok(guard.status())
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_stop_project_services(
    state: tauri::State<
        '_,
        std::sync::Arc<std::sync::Mutex<ui_automation::workspace::startup_runner::ProjectStartupManager>>,
    >,
) -> Result<ui_automation::workspace::startup_runner::ProjectSessionSnapshot, String> {
    let mgr = std::sync::Arc::clone(state.inner());
    crate::platform_ipc::blocking(move || {
        let mut guard = mgr
            .lock()
            .map_err(|_| "Project startup manager lock poisoned.".to_owned())?;
        Ok(guard.stop_all())
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_verify_project_startup(
    state: tauri::State<
        '_,
        std::sync::Arc<std::sync::Mutex<ui_automation::workspace::startup_runner::ProjectStartupManager>>,
    >,
    id: String,
) -> Result<ui_automation::workspace::startup_runner::ProjectHealthReport, String> {
    let mgr = std::sync::Arc::clone(state.inner());
    crate::platform_ipc::blocking(move || {
        let mut guard = mgr
            .lock()
            .map_err(|_| "Project startup manager lock poisoned.".to_owned())?;
        Ok(guard.verify_running(&id))
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_get_readiness_diagnostics(
    state: tauri::State<'_, crate::studio::StudioState>,
    id: Option<String>,
) -> Result<ui_automation::qa_workflow::readiness::EnvironmentReadiness, String> {
    let snap = crate::studio::get_snapshot(&state)?;
    let model_ready = snap.provider.is_local || snap.provider.key_configured;
    let model_reason = if model_ready {
        format!(
            "Provider {} ({}) ready on {}.",
            snap.provider.provider, snap.provider.model, snap.provider.endpoint_host
        )
    } else {
        format!(
            "Provider {} ({}) has no API key configured.",
            snap.provider.provider, snap.provider.model
        )
    };
    crate::platform_ipc::blocking(move || {
        Ok(
            ui_automation::qa_workflow::readiness::check_workspace_readiness(
                id.as_deref(),
                model_ready,
                &model_reason,
            ),
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_export_offline_bundle(
    directory: String,
    workspace_id: String,
    run_id: String,
    goal: String,
    requirement_version: Option<String>,
    cases: Vec<ui_automation::qa_workflow::evidence_bundle::ReviewedTestCase>,
    steps: Vec<ui_automation::qa_workflow::evidence_bundle::BundleStepRecord>,
) -> Result<String, String> {
    crate::platform_ipc::blocking(move || {
        let reports_root = ui_automation::qa_catalog::root()?.join("reports");
        std::fs::create_dir_all(&reports_root).map_err(|e| e.to_string())?;
        let canonical_root = std::fs::canonicalize(&reports_root).map_err(|e| e.to_string())?;
        let raw_dir = std::path::PathBuf::from(directory.trim());
        std::fs::create_dir_all(&raw_dir).map_err(|e| e.to_string())?;
        let canonical_dir = std::fs::canonicalize(&raw_dir).map_err(|e| e.to_string())?;
        if !canonical_dir.starts_with(&canonical_root) || !canonical_dir.is_dir() {
            return Err("Bundle export directory is outside the QA reports directory.".into());
        }
        let written = ui_automation::qa_workflow::evidence_bundle::export_redacted_bundle(
            &canonical_dir,
            &workspace_id,
            &run_id,
            None,
            &goal,
            requirement_version.as_deref(),
            &cases,
            &steps,
        )?;
        Ok(written.to_string_lossy().into_owned())
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_load_offline_bundle(
    path: String,
) -> Result<ui_automation::qa_workflow::evidence_bundle::OfflineEvidenceBundle, String> {
    crate::platform_ipc::blocking(move || {
        let reports_root = ui_automation::qa_catalog::root()?.join("reports");
        let canonical_root = std::fs::canonicalize(&reports_root).map_err(|e| e.to_string())?;
        let canonical_path =
            std::fs::canonicalize(std::path::Path::new(path.trim())).map_err(|e| e.to_string())?;
        if !canonical_path.starts_with(&canonical_root) || !canonical_path.is_file() {
            return Err("Offline bundle path is outside the QA reports directory.".into());
        }
        ui_automation::qa_workflow::evidence_bundle::load_offline_bundle(&canonical_path)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_workspace_test_catalog(
    id: String,
) -> Result<ui_automation::workspace::test_catalog::WorkspaceTestCatalog, String> {
    crate::platform_ipc::blocking(move || ui_automation::workspace::test_catalog::collect(&id))
        .await
}

#[tauri::command]
pub(crate) async fn ipc_scan_workspace_logs(
    id: String,
    framework_hint: Option<String>,
    pasted_log: Option<String>,
) -> Result<serde_json::Value, String> {
    crate::platform_ipc::blocking(move || {
        ui_automation::workspace::test_catalog::scan_logs(
            &id,
            framework_hint.as_deref(),
            pasted_log.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_open_code_folder(
    window: tauri::WebviewWindow,
) -> Result<Option<Workspace>, String> {
    #[cfg(windows)]
    let owner = window.hwnd().map_err(|e| e.to_string())?.0 as usize;
    #[cfg(not(windows))]
    let _ = window;
    crate::platform_ipc::blocking(move || {
        #[cfg(windows)]
        let folder = pick_folder(owner)?;
        #[cfg(not(windows))]
        let folder = pick_folder()?;
        folder
            .as_deref()
            .map(|path| {
                ui_automation::studio_log::log(
                    "IPC",
                    format!("ipc_open_code_folder path={}", path.display()),
                );
                ui_automation::workspace::register(path)?.with_project_analysis()
            })
            .transpose()
    })
    .await
}

#[cfg(not(windows))]
fn pick_folder() -> Result<Option<std::path::PathBuf>, String> {
    #[cfg(target_os = "macos")]
    let (program, args) = (
        "/usr/bin/osascript",
        [
            "-e",
            r#"try
return POSIX path of (choose folder with prompt "Open project folder")
on error number -128
return ""
end try"#,
        ],
    );
    #[cfg(not(target_os = "macos"))]
    let (program, args) = ("/usr/bin/zenity", ["--file-selection", "--directory"]);
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("Cannot start {program} for Open Folder: {e}"))?;
    if cfg!(target_os = "linux") && output.status.code() == Some(1) && output.stderr.is_empty() {
        return Ok(None);
    }
    if !output.status.success() {
        return Err(format!(
            "{program} failed to open the folder picker ({})",
            output.status
        ));
    }
    let raw = String::from_utf8(output.stdout).map_err(|_| "Choose a folder with a UTF-8 path")?;
    let path = raw.strip_suffix('\n').unwrap_or(&raw);
    if path.is_empty() {
        return Ok(None);
    }
    let path = std::path::PathBuf::from(path);
    if !path.is_absolute() || !path.is_dir() {
        return Err("Choose an existing project directory".into());
    }
    Ok(Some(path))
}

#[cfg(windows)]
fn pick_folder(owner: usize) -> Result<Option<std::path::PathBuf>, String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
        SIGDN_FILESYSPATH,
    };

    // The blocking thread owns the apartment and all COM objects used by the dialog.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|e| e.to_string())?;
        let selected = (|| {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(
                dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR,
            )?;
            match dialog.Show(Some(HWND(owner as *mut _))) {
                Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
                result => result?,
            }
            let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let selected = OsString::from_wide(path.as_wide()).into();
            CoTaskMemFree(Some(path.0.cast()));
            Ok::<_, windows::core::Error>(Some(selected))
        })();
        CoUninitialize();
        selected.map_err(|e| format!("Opening folder picker: {e}"))
    }
}
