use crate::studio::{self, StudioState};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Mutex;
use tauri::Manager;
use ui_automation::agent::{
    coordinator,
    specialists::{RouteDestination, route_prompt},
};
use ui_automation::connectors::{self, ConnectorConfig, ConnectorKind, NotifyApprovalStore};
use ui_automation::defects::{self, DefectFilter, DefectSeverity, DefectStatus};
use ui_automation::mcp_tools::{self, McpScope};
use ui_automation::{qa_catalog, qa_reports, repo_library, sec_api};

#[derive(Default)]
pub(crate) struct PlatformState {
    approvals: Mutex<NotifyApprovalStore>,
}

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn ipc_overview_telemetry(app: tauri::AppHandle) -> Result<Value, String> {
    blocking(move || {
        let state = app.state::<StudioState>();
        let settings = state
            .provider_settings
            .lock()
            .map_err(|_| "provider settings lock poisoned")?
            .clone();
        let provider = studio::provider_status_from_settings(&settings)?;
        let items = defects::list_defects(&DefectFilter::default())?;
        let mut severity = BTreeMap::new();
        let mut sources = BTreeMap::new();
        for item in &items {
            *severity.entry(item.severity.as_str()).or_insert(0usize) += 1;
            *sources.entry(item.agent_source.as_str()).or_insert(0usize) += 1;
        }
        let mut verified_rules = 0;
        let mut total_rules = 0;
        for workspace in [qa_catalog::DEFAULT_WORKSPACE, qa_catalog::ALTERNATE_WORKSPACE] {
            let (verified, approved) = qa_reports::coverage_counts(workspace)?;
            verified_rules += verified;
            total_rules += approved;
        }
        let dependencies_checked = studio::repo_root()
            .and_then(|root| sec_api::audit_repo_lockfiles(&root))
            .is_ok_and(|report| report.passed && !report.lockfiles_found.is_empty());

        Ok(json!({
            "defects_total": items.len(),
            "defects_open": items.iter().filter(|item| matches!(
                item.status, DefectStatus::Open | DefectStatus::Triaged | DefectStatus::Notified
            )).count(),
            "defects_critical_high": items.iter().filter(|item| matches!(
                item.severity, DefectSeverity::Critical | DefectSeverity::High
            )).count(),
            "verified_rules": verified_rules,
            "total_rules": total_rules,
            "skills_count": ui_automation::agent::skills::list_skills(None)?.len(),
            "specialists_count": ui_automation::agent::specialists::list_specialists()?.len(),
            "mcp_tools_count": mcp_tools::full_catalog().len(),
            "snapshots_count": repo_library::list_snapshots()?.len(),
            "defects_by_severity": severity.into_iter().map(|(label, count)| json!({"severity": label, "count": count})).collect::<Vec<_>>(),
            "defects_by_source": sources.into_iter().map(|(label, count)| json!({"source": label, "count": count})).collect::<Vec<_>>(),
            "guardrails": {
                "zero_forbidden_deps": dependencies_checked,
                "loopback_only_probes": true,
                "cloud_egress_enabled": !provider.is_local && provider.egress_allowed,
                "dpapi_secret_vault": cfg!(windows),
                "human_approval_required": true
            }
        }))
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_smart_route_prompt(prompt: String) -> Result<Value, String> {
    let prompt = studio::validate_chat_message(&prompt)?;
    blocking(move || {
        let plan = route_prompt(&prompt);
        if plan.destination == RouteDestination::WorkspaceMission {
            return Ok(json!({
                "destination": "workspace", "agents": plan.selected_agents, "reason": plan.reason
            }));
        }
        let question = plan.cleaned_prompt.trim();
        let mut result = json!({
            "destination": "knowledge", "agents": plan.selected_agents, "reason": plan.reason
        });
        if question.is_empty() {
            return Ok(result);
        }
        if let Some(snapshot) = repo_library::list_snapshots()?.first() {
            let answer = repo_library::query_snapshot(&snapshot.snapshot_id, question, 8)?;
            result["quick_answer"] = json!(answer.summary);
            result["citations"] = json!(answer.citations);
        } else {
            let question = question.to_ascii_lowercase();
            let rules = qa_catalog::rules(qa_catalog::DEFAULT_WORKSPACE)?;
            let matches: Vec<_> = rules
                .iter()
                .filter(|rule| {
                    rule.state == qa_catalog::RuleState::Approved
                        && [&rule.id, &rule.statement, &rule.target]
                            .iter()
                            .any(|field| field.to_ascii_lowercase().contains(&question))
                })
                .take(8)
                .collect();
            if !matches.is_empty() {
                result["quick_answer"] = json!(
                    matches
                        .iter()
                        .map(|r| r.statement.as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                );
                result["citations"] = json!(
                    matches
                        .iter()
                        .map(|r| json!({
                            "kind": "rule", "path": r.locator, "title": r.id
                        }))
                        .collect::<Vec<_>>()
                );
            }
        }
        Ok(result)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_orchestrate_turn(
    app: tauri::AppHandle,
    prompt: String,
) -> Result<Value, String> {
    let prompt = studio::validate_chat_message(&prompt)?;
    blocking(move || {
        let plan = route_prompt(&prompt);
        ui_automation::studio_log::log(
            "AGENT",
            format!(
                "specialists=[{}] skills=[{}] reason={}",
                plan.selected_agents.join(","),
                plan.attached_skills.join(","),
                ui_automation::studio_log::summarize_text(&plan.reason, 120)
            ),
        );
        let turn = match coordinator::run_library_lookup(&plan) {
            Some(result) => result?,
            None => {
                let state = app.state::<StudioState>();
                let settings = state
                    .provider_settings
                    .lock()
                    .map_err(|_| "provider settings lock poisoned")?
                    .clone();
                if !settings.provider.is_local() && !settings.allow_cloud {
                    return Err(
                        "Select a local provider or enable cloud/ACP access in Settings.".into(),
                    );
                }
                let mut config = studio::build_provider_config(&settings)?;
                if !settings.provider.is_local()
                    && settings.allow_cloud
                    && !config
                        .allowed_data_classes
                        .iter()
                        .any(|c| c.eq_ignore_ascii_case("synthetic"))
                {
                    config.allowed_data_classes.push("synthetic".into());
                }
                coordinator::run_advisory(&plan, config)?
            }
        };
        let turn=studio::StudioChatResponse::from(turn);
        Ok(json!({
            "reply": turn.reply, "agents": plan.selected_agents, "skills": plan.attached_skills,
            "tool_trace": turn.tool_trace, "failure":turn.failure, "partial_evidence":turn.partial_evidence
        }))
    })
    .await
}

#[derive(Serialize)]
pub(crate) struct ConnectorInfo {
    id: String,
    name: String,
    kind: ConnectorKind,
    enabled: bool,
    has_secret: bool,
    last_sent_ms: Option<u64>,
}

fn connector_info(config: ConnectorConfig) -> Result<ConnectorInfo, String> {
    Ok(ConnectorInfo {
        id: config.id.clone(),
        has_secret: connectors::has_secret_slot(&config.url_secret_slot)?,
        last_sent_ms: connectors::last_dispatched_at(&config.id)?,
        name: config.name,
        kind: config.kind,
        enabled: config.enabled,
    })
}

#[tauri::command]
pub(crate) async fn ipc_connectors_list(
    app: tauri::AppHandle,
) -> Result<Vec<ConnectorInfo>, String> {
    blocking(move || {
        let state = app.state::<PlatformState>();
        let _guard = state
            .approvals
            .lock()
            .map_err(|_| "connector lock poisoned")?;
        connectors::list_connectors()?
            .into_iter()
            .map(connector_info)
            .collect()
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_connector_upsert(
    app: tauri::AppHandle,
    name: String,
    kind: ConnectorKind,
    secret_url: String,
) -> Result<ConnectorInfo, String> {
    blocking(move || {
        let state = app.state::<PlatformState>();
        let _guard = state
            .approvals
            .lock()
            .map_err(|_| "connector lock poisoned")?;
        let name = name.trim();
        if name.is_empty() || name.len() > 96 || name.chars().any(char::is_control) {
            return Err("Provide a connector name of up to 96 bytes.".into());
        }
        if secret_url.trim().is_empty() || secret_url.len() > 4096 {
            return Err("Provide a webhook endpoint of up to 4096 bytes.".into());
        }
        let mut all = connectors::list_connectors()?;
        let existing = all
            .iter()
            .position(|item| item.kind == kind && item.name == name);
        let config = if let Some(index) = existing {
            all.swap_remove(index)
        } else {
            let id = (1..=all.len() + 1)
                .map(|n| format!("studio-{n}"))
                .find(|id| all.iter().all(|item| item.id != *id))
                .ok_or("No connector ID available")?;
            ConnectorConfig {
                url_secret_slot: format!("{id}-url"),
                id,
                name: name.into(),
                kind,
                channel_label: name.into(),
                bearer_secret_slot: None,
                enabled: true,
                created_at_ms: 0,
            }
        };
        let config = connectors::upsert_connector(config, Some(secret_url.trim()), None)
            .map_err(|error| error.replace(secret_url.trim(), "[REDACTED]"))?;
        connector_info(config)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_prepare_notify(
    app: tauri::AppHandle,
    connector_id: String,
    title: String,
    summary_markdown: String,
    defect_ids: Vec<String>,
) -> Result<Value, String> {
    if title.len() > 512 || summary_markdown.len() > 8192 || !(1..=10).contains(&defect_ids.len()) {
        return Err("Use a short notification title, summary, and one to ten defect IDs.".into());
    }
    blocking(move || {
        let state = app.state::<PlatformState>();
        let mut approvals = state.approvals.lock().map_err(|_| "connector lock poisoned")?;
        for id in &defect_ids {
            if id.len() > 64 || defects::get_defect(id)?.is_none() {
                return Err("Notification references an unknown defect.".into());
            }
        }
        let preview = connectors::prepare_notification_with_store(
            &mut approvals,
            &connectors::default_connectors_path()?,
            &connectors::default_secrets_dir()?,
            &connector_id,
            &title,
            &summary_markdown,
            &defect_ids,
        )?;
        Ok(json!({
            "token": preview.token.to_string(),
            "connector_id": preview.connector_id,
            "connector_name": preview.connector_name,
            "destination_origin": preview.destination_origin,
            "payload_preview_json": serde_json::to_string_pretty(&preview.payload_preview).map_err(|e| e.to_string())?,
            "expires_in_secs": (preview.expires_at_ms - preview.issued_at_ms) / 1000
        }))
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_confirm_notify(app: tauri::AppHandle, token: String) -> Result<(), String> {
    let token = token
        .parse()
        .map_err(|_| connectors::REFUSED_UNCONFIRMED_ERR.to_string())?;
    blocking(move || {
        let state = app.state::<PlatformState>();
        let mut approvals = state
            .approvals
            .lock()
            .map_err(|_| "connector lock poisoned")?;
        let receipt = connectors::confirm_and_send_with_store(
            &mut approvals,
            &connectors::default_connectors_path()?,
            &connectors::default_secrets_dir()?,
            &connectors::default_dispatch_audit_path()?,
            token,
        )?;
        if receipt.connector_kind == ConnectorKind::MsTeamsWebhook {
            for id in &receipt.defect_ids {
                defects::mark_defect_notified(id, &receipt.channel_label).map_err(|e| {
                    format!(
                        "Notification was delivered, but recording delivery for {id} failed: {e}"
                    )
                })?;
            }
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub(crate) fn ipc_mcp_tools_catalog() -> Vec<mcp_tools::McpToolCatalogEntry> {
    mcp_tools::full_catalog()
}

#[tauri::command]
pub(crate) fn ipc_mcp_config_snippet(scope: String) -> Result<String, String> {
    let scope = McpScope::parse(&scope)?;
    let command_name = if cfg!(windows) {
        "ui_automation.exe"
    } else {
        "ui_automation"
    };
    let built = match studio::portable_root() {
        Some(root) => root.join(command_name),
        None => studio::repo_root()?
            .join("target")
            .join("debug")
            .join(command_name),
    };
    let command = if built.is_file() {
        built.to_string_lossy().into_owned()
    } else {
        command_name.into()
    };
    serde_json::to_string_pretty(&json!({
        "mcpServers": {
            "qa-forge": { "command": command, "args": ["mcp", "full", "--scope", scope.as_str()] }
        }
    }))
    .map_err(|err| err.to_string())
}

#[tauri::command]
pub(crate) async fn ipc_harness_set_schedule(
    workspace: String,
    schedule_id: String,
    minutes: u32,
) -> Result<(), String> {
    blocking(move || qa_catalog::set_schedule(&workspace, &schedule_id, minutes)).await
}

#[tauri::command]
pub(crate) async fn ipc_harness_tick_schedule(
    app: tauri::AppHandle,
    workspace: String,
    schedule_id: String,
) -> Result<Option<qa_catalog::TriggerResult>, String> {
    blocking(move || {
        let state = app.state::<StudioState>();
        let _guard = state
            .fixture_operation
            .try_lock()
            .map_err(|_| "fixture operation is already running")?;
        qa_catalog::tick_schedule(&workspace, &schedule_id)
    })
    .await
}
