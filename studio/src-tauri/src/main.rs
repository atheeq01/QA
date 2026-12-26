#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod conversation;
mod platform_data;
mod platform_ipc;
mod platform_labs;
mod qa_progress;
mod studio;
mod workspace_ipc;

use base64::{Engine, engine::general_purpose::STANDARD};
use std::sync::Mutex;
use studio::StudioState;
use tauri::Manager;
use ui_automation::invoice;
use ui_automation::pilot_report::PilotReport;
use ui_automation::probe::ProjectProbeResult;
use ui_automation::runtime::RunState;
use ui_automation::scenario::{ScenarioRunReport, StepExecutionRecord};

#[tauri::command]
fn ipc_get_snapshot(
    state: tauri::State<'_, StudioState>,
) -> Result<studio::StudioSnapshot, String> {
    studio::get_snapshot(&state)
}

#[tauri::command]
fn ipc_probe_target(target_id: String) -> Result<ProjectProbeResult, String> {
    studio::probe_approved_target(&target_id)
}

#[tauri::command]
fn ipc_set_provider_policy(
    state: tauri::State<'_, StudioState>,
    provider: String,
    model: Option<String>,
    reasoning: Option<String>,
    allow_cloud: bool,
    context_permissions: Option<Vec<String>>,
) -> Result<studio::ProviderPolicyStatus, String> {
    let status = studio::update_provider_settings(
        &state,
        &provider,
        model,
        reasoning,
        allow_cloud,
        context_permissions,
    )?;
    ui_automation::studio_log::log(
        "STUDIO",
        format!(
            "provider policy updated provider={} model={} endpoint={} allow_cloud={} key_configured={}",
            status.provider,
            status.model,
            status.endpoint_host,
            status.allow_cloud,
            status.key_configured
        ),
    );
    Ok(status)
}

#[tauri::command]
async fn ipc_save_provider_api_key(provider: String, api_key: String) -> Result<(), String> {
    let provider = ui_automation::agent::provider::ProviderKind::parse(&provider)?;
    tauri::async_runtime::spawn_blocking(move || {
        ui_automation::agent::provider::save_provider_api_key(provider, &api_key)
    })
    .await
    .map_err(|_| "Could not save the local API key.")?
}

#[tauri::command]
async fn ipc_get_opencode_models(
    provider: Option<String>,
) -> Result<Vec<ui_automation::agent::provider::OpenCodeModel>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let dotenv = ui_automation::ai::active_dotenv_path();
        let provider = ui_automation::agent::provider::ProviderKind::parse(
            provider.as_deref().unwrap_or("opencode"),
        )?;
        ui_automation::agent::provider::discover_opencode_models(provider, dotenv.as_deref())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn ipc_get_acp_options(
    provider: String,
    model: Option<String>,
) -> Result<ui_automation::agent::acp::AcpModelOptions, String> {
    tauri::async_runtime::spawn_blocking(move || studio::discover_acp_options(&provider, model))
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn ipc_chat_turn(
    app: tauri::AppHandle,
    message: String,
    target_id: String,
) -> Result<studio::StudioChatResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        studio::run_chat_turn(&app.state::<StudioState>(), &message, &target_id)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
fn ipc_start_fixture(state: tauri::State<'_, StudioState>) -> Result<RunState, String> {
    let _guard = state
        .fixture_operation
        .try_lock()
        .map_err(|_| "fixture operation is already running")?;
    studio::start_owned_fixture(&state)
}

#[tauri::command]
fn ipc_stop_fixture(state: tauri::State<'_, StudioState>) -> Result<Option<RunState>, String> {
    let _guard = state
        .fixture_operation
        .try_lock()
        .map_err(|_| "fixture operation is already running")?;
    studio::stop_owned_fixture(&state)
}

#[tauri::command]
async fn ipc_run_web_replay(
    app: tauri::AppHandle,
    token: u64,
) -> Result<ScenarioRunReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<StudioState>();
        let _guard = state
            .fixture_operation
            .try_lock()
            .map_err(|_| "fixture operation is already running")?;
        let conversation = app.state::<Mutex<conversation::Conversation>>();
        let (_, mode) = conversation::take_workflow(&conversation, token, Some("WEB-FORM-001"))?;
        struct WorkflowGuard<'a>(&'a Mutex<conversation::Conversation>);
        impl Drop for WorkflowGuard<'_> {
            fn drop(&mut self) {
                let _ = conversation::finish_workflow(self.0);
            }
        }
        let _wf_guard = WorkflowGuard(&conversation);
        let result = studio::run_web_replay(&state, true, mode);
        drop(_wf_guard);
        result
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
fn ipc_prepare_workflow(
    state: tauri::State<'_, Mutex<conversation::Conversation>>,
    operation: String,
    mode: Option<String>,
) -> Result<conversation::WorkflowApproval, String> {
    conversation::prepare_workflow(&state, &operation, mode)
}

#[tauri::command]
async fn ipc_confirm_workflow(
    app: tauri::AppHandle,
    token: u64,
) -> Result<Vec<ui_automation::qa_checks::CaseRecord>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<StudioState>();
        let _fixture_guard = state.fixture_operation.try_lock().map_err(|_| "fixture operation is already running")?;
        let conversation = app.state::<Mutex<conversation::Conversation>>();
        let (case, _) = conversation::take_workflow(&conversation,token,None)?;
        struct WorkflowGuard<'a>(&'a Mutex<conversation::Conversation>);
        impl Drop for WorkflowGuard<'_> {
            fn drop(&mut self) {
                let _ = conversation::finish_workflow(self.0);
            }
        }
        let _wf_guard = WorkflowGuard(&conversation);
        let result = ui_automation::qa_checks::execute(&case);
        drop(_wf_guard);
        ui_automation::qa_catalog::audit(ui_automation::qa_catalog::DEFAULT_WORKSPACE,"workflow_finalized",serde_json::json!({
            "case":case,"runs":result.as_ref().map(|runs|runs.iter().map(|r|(&r.run_id,r.status)).collect::<Vec<_>>()).ok(),
        }))?;
        result
    }).await.map_err(|e|e.to_string())?
}

#[tauri::command]
fn ipc_workspace_rules(workspace: String) -> Result<Vec<ui_automation::qa_catalog::Rule>, String> {
    ui_automation::qa_catalog::rules(&workspace)
}

#[tauri::command]
fn ipc_workspace_save_draft(
    workspace: String,
    rule: String,
    revision: u32,
    statement: String,
    owner: String,
) -> Result<ui_automation::qa_catalog::Rule, String> {
    ui_automation::qa_catalog::save_draft(&workspace, &rule, revision, &statement, &owner)
}

#[tauri::command]
fn ipc_workspace_import_ba(
    workspace: String,
    source_name: String,
    owner: String,
    content: String,
) -> Result<ui_automation::qa_catalog::BaImportReport, String> {
    ui_automation::qa_catalog::import_ba_report(&workspace, &source_name, &owner, &content)
}

#[tauri::command]
fn ipc_open_export_folder(directory: String) -> Result<(), String> {
    let target = std::path::PathBuf::from(directory.trim());
    let reports_root = ui_automation::qa_catalog::root()?.join("reports");
    let canonical_root = std::fs::canonicalize(&reports_root).map_err(|e| e.to_string())?;
    let canonical_target = std::fs::canonicalize(&target).map_err(|e| e.to_string())?;
    if !canonical_target.starts_with(&canonical_root) || !canonical_target.is_dir() {
        return Err("Export folder path is outside the QA reports directory.".into());
    }
    #[cfg(windows)]
    let opener = "explorer.exe";
    #[cfg(target_os = "macos")]
    let opener = "/usr/bin/open";
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let opener = "/usr/bin/xdg-open";
    let mut child = std::process::Command::new(opener)
        .arg(&canonical_target)
        .spawn()
        .map_err(|e| format!("Opening export folder with {opener}: {e}"))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[tauri::command]
fn ipc_workspace_approve(
    workspace: String,
    rule: String,
    revision: u32,
) -> Result<ui_automation::qa_catalog::Rule, String> {
    ui_automation::qa_catalog::approve(&workspace, &rule, revision)
}

#[tauri::command]
fn ipc_order_rule_review() -> Result<ui_automation::qa_catalog::OrderRuleReview, String> {
    ui_automation::qa_catalog::order_rule_review()
}

#[tauri::command]
async fn ipc_approve_order_rule(
    window: tauri::WebviewWindow,
    revision: u32,
    rule_hash: String,
) -> Result<ui_automation::qa_catalog::OrderRuleReview, String> {
    if window.label() != "main" {
        return Err("Approve the rule from the Studio main window.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        ui_automation::qa_catalog::approve_order_rule(revision, &rule_hash, confirm_order_rule)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(windows)]
fn confirm_order_rule(
    review: &ui_automation::qa_catalog::OrderRuleReview,
) -> Result<String, String> {
    use windows::Win32::System::WindowsProgramming::GetUserNameW;
    use windows::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_SETFOREGROUND, MB_TASKMODAL, MB_YESNO,
        MessageBoxW,
    };
    use windows::core::{PCWSTR, PWSTR, w};

    let mut username = [0_u16; 257];
    let mut size = username.len() as u32;
    // The buffer and its writable length remain valid for the duration of the API call.
    unsafe { GetUserNameW(Some(PWSTR(username.as_mut_ptr())), &mut size) }
        .map_err(|error| error.to_string())?;
    let actor =
        String::from_utf16(&username[..size as usize - 1]).map_err(|error| error.to_string())?;
    let prompt: Vec<u16> = format!(
        "Approve {} revision {} for the synthetic QA fixture?\n\nBA report {} · Story {}\n{}\n\nRule SHA-256\n{}\n\nWindows approver: {}",
        review.rule.rule_id, review.rule.version, review.rule.ba_version, review.rule.story_id,
        review.statement, review.rule_hash, actor
    ).encode_utf16().chain([0]).collect();
    // The UTF-16 prompt remains alive and null-terminated until the modal call returns.
    let answer = unsafe {
        MessageBoxW(
            None,
            PCWSTR(prompt.as_ptr()),
            w!("QA Forge business rule approval"),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TASKMODAL,
        )
    };
    if answer != IDYES {
        return Err("Approval was not confirmed.".into());
    }
    Ok(actor)
}

#[cfg(not(windows))]
fn confirm_order_rule(_: &ui_automation::qa_catalog::OrderRuleReview) -> Result<String, String> {
    Err("Native business rule approval requires Windows Studio.".into())
}

#[tauri::command]
async fn ipc_workspace_export(
    workspace: String,
    pdf: bool,
) -> Result<ui_automation::qa_reports::Export, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if pdf {
            ui_automation::qa_reports::export_with_pdf(&workspace)
        } else {
            ui_automation::qa_reports::export(&workspace)
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn ipc_replay_progress(
    state: tauri::State<'_, StudioState>,
) -> Result<Vec<StepExecutionRecord>, String> {
    Ok(state
        .replay_progress
        .lock()
        .map_err(|_| "progress lock poisoned")?
        .clone())
}

#[tauri::command]
fn ipc_load_evidence() -> Result<PilotReport, String> {
    studio::load_evidence()
}

#[tauri::command]
fn ipc_replay_preview(state: tauri::State<'_, StudioState>) -> Result<Option<String>, String> {
    studio::replay_preview(&state)
}

#[tauri::command]
fn ipc_conversation_scope(
    state: tauri::State<'_, Mutex<conversation::Conversation>>,
    target: String,
    mode: invoice::Mode,
) -> Result<(), String> {
    conversation::select(&state, &target, mode)
}

#[tauri::command]
fn ipc_invoice_restore(
    state: tauri::State<'_, Mutex<conversation::Conversation>>,
) -> Result<conversation::Restored, String> {
    conversation::restore(&state)
}

#[tauri::command]
fn ipc_invoice_turn(
    state: tauri::State<'_, Mutex<conversation::Conversation>>,
    message: String,
) -> Result<conversation::Reply, String> {
    conversation::turn(&state, &message)
}

#[tauri::command]
async fn ipc_invoice_confirm(app: tauri::AppHandle, token: u64) -> Result<invoice::Run, String> {
    tauri::async_runtime::spawn_blocking(move || {
        conversation::confirm(&app.state::<Mutex<conversation::Conversation>>(), token)
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
fn ipc_invoice_cancel(
    state: tauri::State<'_, Mutex<conversation::Conversation>>,
) -> Result<(), String> {
    conversation::cancel(&state)
}

#[tauri::command]
fn ipc_invoice_artifact(
    state: tauri::State<'_, Mutex<conversation::Conversation>>,
    run_id: String,
    page: Option<usize>,
) -> Result<String, String> {
    conversation::artifact(&state, &run_id, page).map(|bytes| STANDARD.encode(bytes))
}

#[tauri::command]
fn ipc_workspace_zoom(window: tauri::WebviewWindow, percent: u16) -> Result<(), String> {
    if ![100, 125, 150, 175, 200].contains(&percent) {
        return Err("Unsupported zoom level.".into());
    }
    window
        .set_zoom(f64::from(percent) / 100.0)
        .map_err(|e| e.to_string())
}

fn main() {
    ui_automation::studio_log::enable();
    let builder = tauri::Builder::default();
    #[cfg(all(test, windows))]
    let builder = builder.any_thread(); // Rust runs each test on its own thread.
    let app = builder
        .manage(platform_ipc::PlatformState::default())
        .manage(qa_progress::QaRequests::default())
        .manage(std::sync::Arc::new(Mutex::new(
            ui_automation::workspace::startup_runner::ProjectStartupManager::new(),
        )))
        .manage(Mutex::new(conversation::Conversation::default()))
        .setup(|app| {
            if let Some(root) = studio::portable_root() {
                ui_automation::agent::skills::set_builtin_skills_dir(&root.join("skills"))
                    .map_err(std::io::Error::other)?;
            }
            if !studio::repo_root().is_ok_and(|root| root.join("Cargo.toml").is_file()) {
                ui_automation::runtime::set_host_data_root(&app.path().app_local_data_dir()?)
                    .map_err(std::io::Error::other)?;
            }
            let mut state = StudioState::default();
            let dotenv_path = ui_automation::ai::active_dotenv_path();
            let dotenv_opt = dotenv_path.as_deref();
            match ui_automation::agent::provider::ProviderConfig::from_env_and_dotenv(
                None, None, dotenv_opt,
            ) {
                Ok(cfg) => {
                    state.provider_settings = Mutex::new(studio::ProviderSettings {
                        provider: cfg.provider,
                        allow_cloud: cfg.allow_cloud,
                        ..Default::default()
                    });
                    ui_automation::studio_log::log(
                        "STUDIO",
                        format!(
                            "starting pid={} active_provider={} model={} endpoint={} local={} allow_cloud={} key_configured={} erp_project={}",
                            std::process::id(),
                            cfg.provider.as_str(),
                            cfg.model,
                            cfg.api_base,
                            cfg.provider.is_local(),
                            cfg.allow_cloud,
                            cfg.key_configured(),
                            std::env::var("QA_ERP_TEST_PROJECT").unwrap_or_else(|_| "<unset>".into())
                        ),
                    );
                }
                Err(err) => ui_automation::studio_log::log(
                    "STUDIO",
                    format!(
                        "starting pid={} provider_config_error={err}",
                        std::process::id()
                    ),
                ),
            }

            app.manage(state);
            #[allow(unused_mut)]
            let mut win = tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .title("QA Forge Studio")
            .inner_size(1240.0, 820.0)
            .resizable(true);

            #[cfg(all(debug_assertions, windows))]
            if let Some(port) = studio::resolve_debug_cdp_port() {
                win = win.additional_browser_args(&format!("--remote-debugging-port={port}"));
                if let Ok(nonce) = std::env::var("QA_STUDIO_SMOKE_NONCE")
                    && !nonce.is_empty()
                    && nonce.len() <= 64
                    && nonce
                        .bytes()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
                {
                    let title = format!("QA Forge Studio {nonce}");
                    win = win.title(&title).initialization_script(format!(
                        "addEventListener('DOMContentLoaded', () => {{ document.title = {}; }});",
                        serde_json::to_string(&title)?
                    ));
                }
            }

            win.build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ipc_get_snapshot,
            ipc_probe_target,
            ipc_set_provider_policy,
            ipc_save_provider_api_key,
            ipc_get_acp_options,
            ipc_get_opencode_models,
            ipc_chat_turn,
            ipc_start_fixture,
            ipc_stop_fixture,
            ipc_run_web_replay,
            ipc_replay_progress,
            ipc_load_evidence,
            ipc_replay_preview,
            ipc_prepare_workflow,
            ipc_confirm_workflow,
            ipc_workspace_rules,
            ipc_workspace_save_draft,
            ipc_workspace_import_ba,
            ipc_open_export_folder,
            ipc_workspace_approve,
            ipc_order_rule_review,
            ipc_approve_order_rule,
            ipc_workspace_export,
            ipc_conversation_scope,
            ipc_invoice_restore,
            ipc_invoice_turn,
            ipc_invoice_confirm,
            ipc_invoice_cancel,
            ipc_invoice_artifact,
            ipc_workspace_zoom,
            workspace_ipc::ipc_open_code_folder,
            workspace_ipc::ipc_restore_code_folder,
            workspace_ipc::ipc_clear_project_cache,
            workspace_ipc::ipc_get_runtime_profile,
            workspace_ipc::ipc_save_runtime_profile,
            workspace_ipc::ipc_preview_runtime_profile,
            workspace_ipc::ipc_analyze_project_startup,
            workspace_ipc::ipc_start_project_services,
            workspace_ipc::ipc_project_startup_status,
            workspace_ipc::ipc_stop_project_services,
            workspace_ipc::ipc_verify_project_startup,
            workspace_ipc::ipc_get_readiness_diagnostics,
            workspace_ipc::ipc_export_offline_bundle,
            workspace_ipc::ipc_load_offline_bundle,
            workspace_ipc::ipc_workspace_test_catalog,
            workspace_ipc::ipc_scan_workspace_logs,
            workspace_ipc::ipc_import_public_repository,
            workspace_ipc::ipc_review_project,
            workspace_ipc::ipc_run_project_qa,
            workspace_ipc::ipc_business_runs,
            workspace_ipc::ipc_jira_list,
            workspace_ipc::ipc_jira_contract,
            workspace_ipc::ipc_jira_intake,
            workspace_ipc::ipc_jira_triage,
            workspace_ipc::ipc_jira_verify,
            workspace_ipc::ipc_jira_approve_rule,
            workspace_ipc::ipc_start_business_run,
            workspace_ipc::ipc_advance_business_run,
            workspace_ipc::ipc_ask_project,
            workspace_ipc::ipc_investigate_git,
            workspace_ipc::ipc_preview_git_chat_source,
            workspace_ipc::ipc_classify_chat,
            workspace_ipc::ipc_answer_conversation,
            workspace_ipc::ipc_list_workspace_chats,
            workspace_ipc::ipc_load_workspace_chat,
            workspace_ipc::ipc_create_workspace_chat,
            workspace_ipc::ipc_rename_workspace_chat,
            workspace_ipc::ipc_pin_workspace_chat,
            workspace_ipc::ipc_begin_workspace_turn,
            workspace_ipc::ipc_finish_workspace_turn,
            workspace_ipc::ipc_delete_workspace_chat,
            workspace_ipc::ipc_clear_all_workspace_chats,
            workspace_ipc::ipc_clear_all_cache,
            workspace_ipc::ipc_load_workflow_screenshot,
            workspace_ipc::ipc_import_knowledge_report,
            workspace_ipc::ipc_import_knowledge_report_bytes,
            workspace_ipc::ipc_edit_report_document,
            workspace_ipc::ipc_remove_report_document,
            workspace_ipc::ipc_replace_report_document,
            workspace_ipc::ipc_index_project_reports,
            workspace_ipc::ipc_report_knowledge_coverage,
            workspace_ipc::ipc_save_report_embedding_key,
            workspace_ipc::ipc_report_embedding_test_connection,
            workspace_ipc::ipc_report_indexing_pause,
            workspace_ipc::ipc_report_indexing_resume,
            workspace_ipc::ipc_report_indexing_cancel,
            workspace_ipc::ipc_report_indexing_rebuild,
            workspace_ipc::ipc_report_ba_coverage,
            workspace_ipc::ipc_requirements_catalog,
            workspace_ipc::ipc_query_test_catalog,
            workspace_ipc::ipc_discover_target_capabilities,
            workspace_ipc::ipc_privacy_policy,
            workspace_ipc::ipc_report_similar_defects,
            workspace_ipc::ipc_search_knowledge_reports,
            workspace_ipc::ipc_answer_report_turn,
            workspace_ipc::ipc_review_commit,
            workspace_ipc::ipc_summarize_test_reports,
            workspace_ipc::ipc_explain_project,
            workspace_ipc::ipc_draft_qa,
            qa_progress::ipc_begin_qa_request,
            qa_progress::ipc_qa_request_progress,
            qa_progress::ipc_answer_qa_login,
            qa_progress::ipc_stop_qa_request,
            qa_progress::ipc_finish_qa_request,
            platform_ipc::ipc_overview_telemetry,
            platform_ipc::ipc_smart_route_prompt,
            platform_ipc::ipc_orchestrate_turn,
            platform_ipc::ipc_connectors_list,
            platform_ipc::ipc_connector_upsert,
            platform_ipc::ipc_prepare_notify,
            platform_ipc::ipc_confirm_notify,
            platform_ipc::ipc_mcp_tools_catalog,
            platform_ipc::ipc_mcp_config_snippet,
            platform_ipc::ipc_harness_set_schedule,
            platform_ipc::ipc_harness_tick_schedule,
            platform_data::ipc_gitops_func_diff,
            platform_data::ipc_gitops_commit_graph,
            platform_data::ipc_gitops_commit_patch,
            platform_data::ipc_sync_knowledge_graph,
            platform_data::ipc_gitops_trajectory,
            platform_data::ipc_defects_list,
            platform_data::ipc_defect_record,
            platform_data::ipc_defect_update_status,
            platform_data::ipc_defects_export,
            platform_data::ipc_code_quality_overview,
            platform_data::ipc_repo_lib_list,
            platform_data::ipc_repo_lib_branches,
            platform_data::ipc_repo_lib_scan,
            platform_data::ipc_repo_lib_query,
            platform_data::ipc_repo_lib_delta,
            platform_data::ipc_repo_lib_export_bundle,
            platform_data::ipc_specialists_list,
            platform_data::ipc_skills_list,
            platform_data::ipc_skill_get,
            platform_data::ipc_skill_save,
            platform_labs::ipc_lab_cdp_inspect,
            platform_labs::ipc_lab_design_audit,
            platform_labs::ipc_lab_windows_contracts,
            platform_labs::ipc_lab_windows_smoke,
            platform_labs::ipc_lab_visual_diff,
            platform_labs::ipc_lab_arch_boundaries,
            platform_labs::ipc_lab_repo_quality,
            platform_labs::ipc_lab_security_probes,
            platform_labs::ipc_lab_repo_security_audit,
            platform_labs::ipc_lab_run_hurl,
            platform_labs::ipc_lab_smoke_load,
            platform_labs::ipc_lab_business_oracle,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build QA Forge Studio");

    app.run(|app_handle, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            let state = app_handle.state::<StudioState>();
            let _ = conversation::cancel(&app_handle.state::<Mutex<conversation::Conversation>>());
            if let Ok(_guard) = state.fixture_operation.lock() {
                let _ = studio::stop_owned_fixture(&state);
            }
            let startup_mgr = app_handle.state::<std::sync::Arc<Mutex<ui_automation::workspace::startup_runner::ProjectStartupManager>>>();
            if let Ok(mut guard) = startup_mgr.lock() {
                let _ = guard.stop_all();
            }
        }
    });
}

// Test executable only. Launch the same Studio window and command handlers
// from a disposable build tree without reading a developer dotenv.
#[cfg(all(test, debug_assertions, windows))]
#[test]
#[ignore = "launched by studio_webview2_partial_agent_replies"]
fn r2_loopback_studio() {
    use ui_automation::agent::provider::{ProviderKind, set_studio_provider_override};
    assert!(
        !std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.env")
            .exists()
    );
    assert!(
        std::env::var("QA_LOCAL_API_BASE")
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
    let profile = std::path::PathBuf::from(std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").unwrap());
    ui_automation::runtime::set_host_data_root(&profile.join("synthetic")).unwrap();
    set_studio_provider_override(
        ProviderKind::LocalModel,
        Some("synthetic".into()),
        None,
        false,
    );
    main();
}
