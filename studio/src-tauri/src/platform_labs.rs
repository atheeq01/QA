use crate::platform_ipc::blocking;
use crate::studio::{self, StudioState};
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use tauri::Manager;
use ui_automation::ai::AiRunMode;
use ui_automation::browser::DEFAULT_BROWSER_TIMEOUT_MS;
use ui_automation::browser::dom::{BrowserInspectReport, run_browser_inspect};
use ui_automation::business_oracle::{self, BusinessOracleReport};
use ui_automation::design::{BrowserDesignCliReport, run_browser_design_review};
use ui_automation::qe::{self, ArchBoundaryReport, RepoQualitySummary};
use ui_automation::runtime::{APPROVED_HOST, APPROVED_PORT, APPROVED_URL, LifecycleStatus};
use ui_automation::sec_api::probes::audit_http_security_headers;
use ui_automation::sec_api::{self, HurlRunReport, SecurityProbeReport, SmokeLoadReport};
use ui_automation::visual_diff::{self, VisualDiffOptions, VisualDiffReport};
use ui_automation::windows::{
    self, ContractValidationSummary, DEFAULT_WINDOWS_TIMEOUT_MS, WinBuildConfig, WinTargetKind,
    WindowsSmokeReport,
};

const FIXTURE_HURL_CONTRACT: &str = "GET /\nHTTP 200\n[Asserts]\nstatus == 200\nduration_ms < 2000";

async fn with_fixture_lock<T: Send + 'static>(
    app: tauri::AppHandle,
    operation: impl FnOnce(&StudioState) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    blocking(move || {
        let state = app.state::<StudioState>();
        let _guard = state
            .fixture_operation
            .try_lock()
            .map_err(|_| "fixture operation is already running")?;
        operation(&state)
    })
    .await
}

async fn with_web_fixture<T: Send + 'static>(
    app: tauri::AppHandle,
    operation: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    with_fixture_lock(app, |state| {
        if studio::current_fixture_state(state)?
            .is_some_and(|run| run.status == LifecycleStatus::Ready)
        {
            return operation();
        }

        studio::start_owned_fixture(state)?;
        let result = operation();
        let cleanup = studio::stop_owned_fixture(state).and_then(|receipt| {
            if receipt
                .is_some_and(|run| run.cleanup_confirmed && run.status == LifecycleStatus::Stopped)
            {
                Ok(())
            } else {
                Err("no confirmed stop receipt".to_string())
            }
        });
        match (result, cleanup) {
            (result, Ok(())) => result,
            (Ok(_), Err(err)) => Err(format!("lab web fixture cleanup failed: {err}")),
            (Err(operation_err), Err(cleanup_err)) => Err(format!(
                "{operation_err}. Lab web fixture cleanup failed: {cleanup_err}"
            )),
        }
    })
    .await
}

fn validate_fixture_url(url: &str) -> Result<(), String> {
    let error = || format!("Use the approved QA Forge web fixture at {APPROVED_URL}");
    let target = sec_api::parse_loopback_base_url(url).map_err(|_| error())?;
    if (target.host == APPROVED_HOST || target.host == "localhost")
        && target.port == APPROVED_PORT
        && target.path_and_query == "/"
    {
        Ok(())
    } else {
        Err(error())
    }
}

fn validate_fixture_hurl(text: &str) -> Result<(), String> {
    if text.trim().lines().eq(FIXTURE_HURL_CONTRACT.lines()) {
        Ok(())
    } else {
        Err("Studio Hurl runs the reviewed GET / contract for the approved fixture. Use the default script.".into())
    }
}

#[tauri::command]
pub(crate) async fn ipc_lab_cdp_inspect(
    app: tauri::AppHandle,
) -> Result<BrowserInspectReport, String> {
    with_web_fixture(app, || {
        run_browser_inspect(DEFAULT_BROWSER_TIMEOUT_MS, None)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_lab_design_audit(
    app: tauri::AppHandle,
) -> Result<BrowserDesignCliReport, String> {
    with_web_fixture(app, || {
        run_browser_design_review(DEFAULT_BROWSER_TIMEOUT_MS, AiRunMode::Disabled, None)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_lab_windows_contracts() -> Result<ContractValidationSummary, String> {
    blocking(windows::validate_bidirectional_contracts).await
}

#[tauri::command]
pub(crate) async fn ipc_lab_windows_smoke(
    app: tauri::AppHandle,
    target: String,
) -> Result<WindowsSmokeReport, String> {
    let kind = match target.as_str() {
        "winforms" => WinTargetKind::Winforms,
        "wpf" => WinTargetKind::Wpf,
        _ => return Err("Select an approved Windows target (WinForms or WPF).".into()),
    };
    with_fixture_lock(app, move |_| {
        windows::run_windows_smoke(kind, WinBuildConfig::Debug, DEFAULT_WINDOWS_TIMEOUT_MS)
    })
    .await
}

fn path_within_dir(path: &Path, directory: &Path) -> Result<PathBuf, String> {
    let resolved = path
        .canonicalize()
        .map_err(|err| format!("locating QA evidence: {err}"))?;
    if !resolved.starts_with(directory) {
        return Err("QA evidence must stay within the approved directory.".into());
    }
    Ok(resolved)
}

fn resolve_evidence_png(root: &Path, path: &str) -> Result<PathBuf, String> {
    let path = Path::new(path);
    let relative = path.strip_prefix(root).or_else(|_| {
        let plain_root = root.to_str().and_then(|text| text.strip_prefix(r"\\?\"));
        path.strip_prefix(plain_root.map(Path::new).unwrap_or(root))
    });
    let relative = relative.unwrap_or(path);
    if !relative.starts_with(".qa-data")
        || !relative
            .components()
            .all(|component| matches!(component, Component::Normal(part) if !part.to_string_lossy().contains(':')))
    {
        return Err("Select a PNG file within the repository's .qa-data directory.".into());
    }
    let data_dir = path_within_dir(&root.join(".qa-data"), root)?;
    if data_dir != root.join(".qa-data") {
        return Err("The QA evidence directory must be located at .qa-data.".into());
    }
    let path = path_within_dir(&root.join(relative), &data_dir)?;
    if !path.is_file()
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
    {
        return Err("Select a PNG file in the QA evidence directory.".into());
    }
    Ok(path)
}

#[tauri::command]
pub(crate) async fn ipc_lab_visual_diff(
    baseline_path: String,
    current_path: String,
) -> Result<VisualDiffReport, String> {
    blocking(move || {
        let root = studio::repo_root()?;
        let baseline = resolve_evidence_png(&root, &baseline_path)?;
        let current = resolve_evidence_png(&root, &current_path)?;
        let output_dir = root.join(".qa-data").join("visual-diff");
        match output_dir.symlink_metadata() {
            Ok(metadata) if metadata.is_dir() => {
                path_within_dir(&output_dir, &root.join(".qa-data"))?;
            }
            Ok(_) => return Err("The visual diff output requires an owned directory.".into()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(format!("checking visual diff output directory: {err}")),
        }
        visual_diff::compare_png_files(&baseline, &current, &VisualDiffOptions::default())
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_lab_arch_boundaries() -> Result<ArchBoundaryReport, String> {
    blocking(|| qe::check_arch_boundaries(&studio::repo_root()?)).await
}

#[tauri::command]
pub(crate) async fn ipc_lab_repo_quality() -> Result<RepoQualitySummary, String> {
    blocking(|| qe::scan_repo_code_quality(&studio::repo_root()?)).await
}

#[tauri::command]
pub(crate) async fn ipc_lab_security_probes(
    app: tauri::AppHandle,
    base_url: String,
) -> Result<SecurityProbeReport, String> {
    validate_fixture_url(&base_url)?;
    with_web_fixture(app, || audit_http_security_headers(APPROVED_URL)).await
}

#[tauri::command]
pub(crate) async fn ipc_lab_repo_security_audit() -> Result<Value, String> {
    blocking(|| {
        let root = studio::repo_root()?;
        let git_secrets = sec_api::scan_git_history_secrets(&root, 20)?;
        let mut lockfiles = Vec::new();
        for relative in ["", "studio", "studio/src-tauri"] {
            let directory = path_within_dir(&root.join(relative), &root)?;
            for entry in ["Cargo.lock", "package-lock.json"] {
                let file = directory.join(entry);
                match file.symlink_metadata() {
                    Ok(_) => {
                        path_within_dir(&file, &directory)?;
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => return Err(format!("checking lockfile scope: {err}")),
                }
            }
            lockfiles.push(sec_api::audit_repo_lockfiles(&directory)?);
        }
        Ok(json!({ "git_secrets": git_secrets, "lockfiles": lockfiles }))
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_lab_run_hurl(
    app: tauri::AppHandle,
    base_url: String,
    hurl_text: String,
) -> Result<HurlRunReport, String> {
    validate_fixture_url(&base_url)?;
    validate_fixture_hurl(&hurl_text)?;
    with_web_fixture(app, || {
        sec_api::run_hurl_suite(APPROVED_URL, FIXTURE_HURL_CONTRACT)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_lab_smoke_load(
    app: tauri::AppHandle,
    url: String,
    vus: usize,
    duration_secs: u64,
    p95_budget_ms: u64,
) -> Result<SmokeLoadReport, String> {
    validate_fixture_url(&url)?;
    with_web_fixture(app, move || {
        sec_api::run_smoke_load(APPROVED_URL, vus, duration_secs, p95_budget_ms)
    })
    .await
}

#[tauri::command]
pub(crate) async fn ipc_lab_business_oracle(
    app: tauri::AppHandle,
) -> Result<BusinessOracleReport, String> {
    with_fixture_lock(app, |_| business_oracle::verify()).await
}

#[cfg(test)]
mod tests {
    use super::{FIXTURE_HURL_CONTRACT, validate_fixture_hurl, validate_fixture_url};

    #[test]
    fn lab_http_commands_scope_to_owned_web_fixture() {
        for url in ["http://127.0.0.1:4173/", "http://localhost:4173"] {
            assert!(validate_fixture_url(url).is_ok());
        }
        for url in [
            "http://127.0.0.1:4174",
            "http://127.0.0.1:4173/other",
            "http://127.0.0.1:4173/?query=value",
            "https://example.com",
        ] {
            assert!(validate_fixture_url(url).is_err());
        }
    }

    #[test]
    fn lab_hurl_accepts_only_the_reviewed_contract() {
        assert!(validate_fixture_hurl(FIXTURE_HURL_CONTRACT).is_ok());
        assert!(validate_fixture_hurl(&FIXTURE_HURL_CONTRACT.replace('\n', "\r\n")).is_ok());
        assert!(validate_fixture_hurl("POST /\nHTTP 200").is_err());
        assert!(
            validate_fixture_hurl(&format!("{FIXTURE_HURL_CONTRACT}\nGET /\nHTTP 200")).is_err()
        );
    }
}
