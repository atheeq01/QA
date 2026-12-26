//! Environment and provider readiness diagnostics with actionable fallback guidance.
use crate::workspace::profile::{AppKind, ProjectRuntimeProfile};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrerequisiteStatus {
    pub ready: bool,
    pub summary: String,
    pub correction: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowAvailability {
    pub source_and_report_review: bool,
    pub offline_draft_template: bool,
    pub ai_synthesized_chat: bool,
    pub browser_ui_replay: bool,
    pub api_and_db_checks: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvironmentReadiness {
    pub model: PrerequisiteStatus,
    pub browser: PrerequisiteStatus,
    pub profile: PrerequisiteStatus,
    pub workflows: WorkflowAvailability,
}

/// Evaluates model, browser, and runtime profile prerequisites independently and reports available workflows.
pub fn assess_readiness(
    model_ready: bool,
    model_reason: &str,
    browser_path: Option<&Path>,
    profile: Option<&ProjectRuntimeProfile>,
) -> EnvironmentReadiness {
    let model = if model_ready {
        PrerequisiteStatus {
            ready: true,
            summary: model_reason.to_owned(),
            correction: String::new(),
        }
    } else {
        PrerequisiteStatus {
            ready: false,
            summary: if model_reason.trim().is_empty() {
                "AI model or API key is not configured.".into()
            } else {
                model_reason.to_owned()
            },
            correction: "Configure a local model endpoint or save a provider API key in Settings."
                .into(),
        }
    };

    let browser = match browser_path {
        Some(path) if path.is_file() => PrerequisiteStatus {
            ready: true,
            summary: format!("Browser detected at {}", path.display()),
            correction: String::new(),
        },
        _ => PrerequisiteStatus {
            ready: false,
            summary: "Compatible Chromium browser executable is unavailable.".into(),
            correction:
                "Install Google Chrome at the standard path to enable browser UI replay and DOM/style capture."
                    .into(),
        },
    };

    let (profile_status, has_base_url, has_api_or_db) = match profile {
        Some(p) if p.app_type == AppKind::PythonDesktop => (
            PrerequisiteStatus {
                ready: false,
                summary: "Python Tk desktop source detected.".into(),
                correction: "Native verification requires the approved quote fixture and a pinned Python executable.".into(),
            }, false, false,
        ),
        Some(p) if p.app_type == AppKind::Tauri => {
            let saved = p
                .profile_id
                .as_deref()
                .is_some_and(|id| id.starts_with("desktop-sha256-"));
            (PrerequisiteStatus {
                ready:saved,
                summary:if saved {"Standalone Tauri build selected. The sandbox checks its fingerprint on launch."} else {"Tauri requires a standalone sandbox test build."}.into(),
                correction:if saved {String::new()} else {"Save the workspace-relative test executable in Runtime profile.".into()}
            },false,false)
        }
        Some(p) => {
            let has_url = p.base_url.as_deref().is_some_and(|u| !u.trim().is_empty());
            let has_db = p
                .database
                .as_ref()
                .is_some_and(|db| db.kind != "none" && !db.target.trim().is_empty());
            let has_checks = !p.api_checks.is_empty()
                || p.database
                    .as_ref()
                    .is_some_and(|db| !db.read_only_checks.is_empty());
            if has_url || has_db {
                (
                    PrerequisiteStatus {
                        ready: true,
                        summary: format!(
                            "Runtime profile configured ({} API checks, {} SQLite checks).",
                            p.api_checks.len(),
                            p.database
                                .as_ref()
                                .map_or(0, |db| db.read_only_checks.len())
                        ),
                        correction: String::new(),
                    },
                    has_url,
                    has_url || has_db || has_checks,
                )
            } else {
                (
                    PrerequisiteStatus {
                        ready: false,
                        summary: "Runtime profile is incomplete (missing local base URL and database target).".into(),
                        correction: "Open Runtime profile in Project QA and set a local http://127.0.0.1 URL or relative SQLite file.".into(),
                    },
                    false,
                    false,
                )
            }
        }
        None => (
            PrerequisiteStatus {
                ready: false,
                summary: "No workspace runtime profile loaded.".into(),
                correction:
                    "Select a project folder and configure its Runtime profile in Project QA."
                        .into(),
            },
            false,
            false,
        ),
    };

    let workflows = WorkflowAvailability {
        source_and_report_review: true,
        offline_draft_template: true,
        ai_synthesized_chat: model.ready,
        browser_ui_replay: browser.ready && has_base_url,
        api_and_db_checks: profile_status.ready && has_api_or_db,
    };

    EnvironmentReadiness {
        model,
        browser,
        profile: profile_status,
        workflows,
    }
}

/// Checks live workspace readiness on the current machine using the standard browser path and saved profile.
pub fn check_workspace_readiness(
    workspace_id: Option<&str>,
    model_ready: bool,
    model_reason: &str,
) -> EnvironmentReadiness {
    let browser_path = Path::new(crate::browser::CHROME_EXECUTABLE);
    let profile = workspace_id.and_then(|id| crate::workspace::profile::load_or_discover(id).ok());
    assess_readiness(
        model_ready,
        model_reason,
        browser_path.is_file().then_some(browser_path),
        profile.as_ref(),
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityItem {
    pub supported: bool,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExistingTestCapability {
    pub supported: bool,
    pub runners: Vec<String>,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetCapabilities {
    pub web: CapabilityItem,
    pub desktop: CapabilityItem,
    pub backend_api: CapabilityItem,
    pub database: CapabilityItem,
    pub existing_tests: ExistingTestCapability,
    pub authentication: CapabilityItem,
    pub unsupported_technologies: Vec<String>,
    pub missing_environment: Vec<String>,
}

/// Inspects a target workspace, browser availability, and runtime profile before execution planning.
pub fn discover_target_capabilities(
    workspace_root: Option<&Path>,
    browser_path: Option<&Path>,
    profile: Option<&ProjectRuntimeProfile>,
) -> TargetCapabilities {
    capabilities_for_target(workspace_root, browser_path, profile, None)
}

fn capabilities_for_target(
    workspace_root: Option<&Path>,
    browser_path: Option<&Path>,
    profile: Option<&ProjectRuntimeProfile>,
    requested_url: Option<&str>,
) -> TargetCapabilities {
    let mut unsupported_technologies = Vec::new();
    let mut missing_environment = Vec::new();

    let sandbox_desktop = profile.is_some_and(|p| p.app_type == AppKind::Tauri);
    let python_desktop = profile.is_some_and(|p| p.app_type == AppKind::PythonDesktop);
    let has_base_url = !sandbox_desktop
        && !python_desktop
        && profile
            .and_then(|p| p.base_url.as_deref())
            .is_some_and(|u| !u.trim().is_empty());
    let target_configured = requested_url.map_or(has_base_url, |url| {
        crate::workspace::profile::validate_loopback_http_url(url).is_ok()
    });
    let web = match (browser_path.is_some_and(Path::is_file), target_configured) {
        (true, true) => CapabilityItem {
            supported: true,
            detail: "Authorized Chromium browser and target URL configured.".into(),
        },
        (false, true) => {
            missing_environment
                .push("Chromium browser executable not found for web execution.".into());
            CapabilityItem {
                supported: false,
                detail: "Target URL configured, but Chromium browser is unavailable.".into(),
            }
        }
        (_, false) if sandbox_desktop => CapabilityItem {
            supported: false,
            detail: "Tauri uses WebView2 inside the desktop sandbox.".into(),
        },
        (_, false) if python_desktop => CapabilityItem {
            supported: false,
            detail: "Python Tk is a native desktop surface.".into(),
        },
        (_, false) => {
            missing_environment.push("No authorized web target URL configured.".into());
            CapabilityItem {
                supported: false,
                detail: "No authorized web URL configured in runtime profile.".into(),
            }
        }
    };

    let has_desktop_markers = workspace_root.is_some_and(|r| {
        r.join("QaForge.Windows.sln").is_file()
            || r.read_dir().ok().is_some_and(|rd| {
                rd.flatten().any(|e| {
                    e.path().extension().is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("sln") || ext.eq_ignore_ascii_case("csproj")
                    })
                })
            })
    });
    let has_tauri_target = profile.is_some_and(|profile| profile.app_type == AppKind::Tauri)
        || workspace_root.is_some_and(|root| {
            let tauri = root.join("src-tauri");
            tauri.join("Cargo.toml").is_file()
                && ["tauri.conf.json", "tauri.conf.json5", "Tauri.toml"]
                    .iter()
                    .any(|config| tauri.join(config).is_file())
        });
    if sandbox_desktop
        && !profile.is_some_and(|p| {
            p.profile_id
                .as_deref()
                .is_some_and(|id| id.starts_with("desktop-sha256-"))
        })
    {
        missing_environment.push(
            "Save a standalone Tauri test executable in Project QA under Runtime profile.".into(),
        );
    }
    let desktop = if python_desktop {
        let supported = cfg!(windows)
            && workspace_root.is_some_and(crate::windows::is_tk_fixture)
            && std::env::var_os("QA_FORGE_TK_PYTHON_EXE").is_some()
            && std::env::var_os("QA_FORGE_TK_PYTHON_SHA256").is_some();
        CapabilityItem { supported, detail: "Tk desktop detected. Input is limited to the owned quote fixture with a pinned Python executable.".into() }
    } else if cfg!(windows) && (has_desktop_markers || has_tauri_target) {
        CapabilityItem {
            supported: true,
            detail: if has_tauri_target {
                "Tauri target identified. Desktop execution uses an approved standalone build with a fresh local profile and LocalDB under your Windows account."
            } else {
                "Windows desktop project detected. Execution requires a running target."
            }
            .into(),
        }
    } else if !cfg!(windows) {
        unsupported_technologies
            .push("Windows UIA desktop automation is unsupported on non-Windows hosts.".into());
        CapabilityItem {
            supported: false,
            detail: "Desktop UIA requires Windows.".into(),
        }
    } else {
        CapabilityItem {
            supported: false,
            detail: "No supported desktop application target detected in workspace root.".into(),
        }
    };

    let api_count = profile.map_or(0, |p| p.api_checks.len());
    let backend_api = if api_count > 0 || has_base_url {
        CapabilityItem {
            supported: true,
            detail: if api_count > 0 {
                format!("{api_count} approved API contract check(s) configured.")
            } else {
                "Target URL configured. Add API assertions in the runtime profile.".into()
            },
        }
    } else {
        CapabilityItem {
            supported: false,
            detail: "No approved backend API endpoints or checks configured.".into(),
        }
    };

    let db_info = profile.and_then(|p| p.database.as_ref());
    let database = match db_info {
        _ if sandbox_desktop => CapabilityItem {
            supported: false,
            detail: "Desktop runs supply fresh LocalDB. Host database assertions are disabled."
                .into(),
        },
        Some(db) if db.kind == "sqlite" && !db.target.trim().is_empty() => CapabilityItem {
            supported: true,
            detail: format!(
                "SQLite target configured with {} read-only assertion(s).",
                db.read_only_checks.len()
            ),
        },
        _ => {
            let detail = "Configure a workspace-relative SQLite fixture and read-only assertions in the runtime profile.";
            missing_environment.push(detail.into());
            CapabilityItem {
                supported: false,
                detail: detail.into(),
            }
        }
    };

    let mut runners = Vec::new();
    if let Some(root) = workspace_root {
        if root.join("Cargo.toml").is_file() {
            runners.push("cargo test".into());
        }
        if root.join("pyproject.toml").is_file() || root.join("pytest.ini").is_file() {
            runners.push("pytest".into());
        }
        if has_desktop_markers {
            runners.push("dotnet test".into());
        }
        for test in crate::workspace::test_catalog::discover_existing_tests(root) {
            if !runners.contains(&test.framework) {
                runners.push(test.framework);
            }
        }
        if root.join("ios").is_dir() || root.join("android").is_dir() {
            unsupported_technologies
                .push("Native mobile (iOS/Android) UI execution is not supported.".into());
        }
    }
    let existing_tests = ExistingTestCapability {
        supported: !runners.is_empty(),
        detail: if runners.is_empty() {
            "No repository tests or supported test tools detected.".into()
        } else {
            format!(
                "Detected test formats: {}. Test execution is reported in the catalog.",
                runners.join(", ")
            )
        },
        runners,
    };

    let nonempty = |value: Option<&str>| value.is_some_and(|value| !value.trim().is_empty());
    let has_auth = profile.and_then(|p| p.auth.as_ref()).is_some_and(|auth| {
        nonempty(auth.username_env.as_deref()) && nonempty(auth.password_env.as_deref())
    });
    let authentication = if has_auth {
        CapabilityItem {
            supported: true,
            detail: "Both test credential environment references are configured. Login has not been checked.".into(),
        }
    } else {
        CapabilityItem {
            supported: false,
            detail:
                "Set both approved test credential environment references in the runtime profile."
                    .into(),
        }
    };

    TargetCapabilities {
        web,
        desktop,
        backend_api,
        database,
        existing_tests,
        authentication,
        unsupported_technologies,
        missing_environment,
    }
}

/// Assesses target capabilities for a registered workspace using local browser and runtime profile discovery.
pub fn assess_workspace_capabilities(
    workspace_id: &str,
    workspace_root: &Path,
) -> TargetCapabilities {
    assess_run_capabilities(workspace_id, workspace_root, None)
}

pub(super) fn assess_run_capabilities(
    workspace_id: &str,
    workspace_root: &Path,
    requested_url: Option<&str>,
) -> TargetCapabilities {
    let browser_path = Path::new(crate::browser::CHROME_EXECUTABLE);
    let profile = crate::workspace::profile::load_or_discover(workspace_id).ok();
    capabilities_for_target(
        Some(workspace_root),
        browser_path.is_file().then_some(browser_path),
        profile.as_ref(),
        requested_url,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_loopback_target_is_checked_independently_of_profile() {
        let executable = std::env::current_exe().unwrap();
        let check = |url| capabilities_for_target(None, Some(&executable), None, Some(url));
        assert!(check("http://127.0.0.1:8123/").web.supported);
        assert!(!check("https://example.invalid/").web.supported);
    }

    #[test]
    fn discovers_missing_environment_and_unsupported_mobile() {
        let temp = std::env::temp_dir().join(format!("qa-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(temp.join("ios")).unwrap();
        std::fs::write(temp.join("Cargo.toml"), "[package]\nname=\"demo\"\n").unwrap();

        let caps = discover_target_capabilities(Some(&temp), None, None);
        assert!(!caps.web.supported);
        assert!(!caps.database.supported);
        assert!(caps.existing_tests.supported);
        assert!(
            caps.existing_tests
                .runners
                .contains(&"cargo test".to_string())
        );
        assert!(!caps.unsupported_technologies.is_empty());
        assert!(!caps.missing_environment.is_empty());

        let _ = std::fs::remove_dir_all(&temp);
    }
}
