//! Declarative, validated runtime profiles for testing any registered workspace.
use super::{canonical_directory, is_redirected};
use crate::{cli, runtime};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

#[path = "nested.rs"]
pub(crate) mod nested;
#[path = "vite_config.rs"]
pub(crate) mod vite_config;

pub const RUNTIME_PROFILE_SCHEMA_VERSION: u32 = 1;
pub const MAX_ASSERTION_CHECKS: usize = 32;

const ALLOWED_COMMANDS: &[&str] = &[
    "npm", "npm.cmd", "npx", "npx.cmd", "node", "pnpm", "pnpm.cmd", "yarn", "yarn.cmd", "cargo",
    "python", "py", "uvicorn", "dotnet",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppKind {
    Web,
    Api,
    Tauri,
    PythonDesktop,
    Fullstack,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessCommand {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: String,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
}

fn default_timeout_secs() -> u64 {
    30
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SqlCheck {
    pub name: String,
    pub query: String,
    #[serde(default)]
    pub expected_non_empty: bool,
    #[serde(default)]
    pub expected_exact: Option<String>,
    #[serde(default)]
    pub expected_absent: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatabaseProfile {
    #[serde(default = "default_db_kind")]
    pub kind: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub read_only_checks: Vec<SqlCheck>,
}

fn default_db_kind() -> String {
    "none".into()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogsProfile {
    #[serde(default = "default_true")]
    pub capture_stdio: bool,
    #[serde(default)]
    pub framework: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
}

impl Default for LogsProfile {
    fn default() -> Self {
        Self {
            capture_stdio: true,
            framework: None,
            files: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiProbeSpec {
    pub name: String,
    #[serde(default = "default_get")]
    pub method: String,
    pub path: String,
    #[serde(default)]
    pub body: Option<Value>,
    #[serde(default = "default_status_200")]
    pub expected_status: u16,
    #[serde(default)]
    pub expected_contains: Option<String>,
}

fn default_get() -> String {
    "GET".into()
}

fn default_status_200() -> u16 {
    200
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthProfile {
    #[serde(default)]
    pub login_path: Option<String>,
    #[serde(default)]
    pub username_env: Option<String>,
    #[serde(default)]
    pub password_env: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpServerProfile {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub env_allowlist: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedSelector {
    pub name: String,
    pub selector: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectRuntimeProfile {
    pub schema_version: u32,
    pub workspace_id: String,
    pub app_type: AppKind,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub mcp_server: Option<ProcessCommand>,
    #[serde(default)]
    pub mcp_servers: Vec<McpServerProfile>,
    #[serde(default)]
    pub ui_selectors: Vec<NamedSelector>,
    #[serde(default)]
    pub routes: Vec<String>,
    #[serde(default)]
    pub regression_scenarios: Vec<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub ready_url: Option<String>,
    #[serde(default)]
    pub ready_text: Option<String>,
    #[serde(default)]
    pub build: Option<ProcessCommand>,
    #[serde(default)]
    pub start: Option<ProcessCommand>,
    #[serde(default)]
    pub auth: Option<AuthProfile>,
    #[serde(default)]
    pub database: Option<DatabaseProfile>,
    #[serde(default)]
    pub logs: LogsProfile,
    #[serde(default)]
    pub api_checks: Vec<ApiProbeSpec>,
    #[serde(default)]
    pub discovered_from: Vec<String>,
}

pub(crate) fn validate_loopback_http_url(raw: &str) -> Result<(String, u16, String), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 || trimmed.chars().any(char::is_control) {
        return Err(
            "Loopback target URL is empty, oversized, or contains control characters.".into(),
        );
    }
    let rest = trimmed
        .strip_prefix("http://")
        .ok_or_else(|| format!("Rejected target URL '{trimmed}': only local http://127.0.0.1 or http://localhost URLs are allowed."))?;
    if rest.contains('@') {
        return Err("Rejected target URL containing userinfo.".into());
    }
    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port_str) = authority
        .rsplit_once(':')
        .ok_or_else(|| format!("Target URL '{trimmed}' must include an explicit loopback port."))?;
    if !matches!(host, "127.0.0.1" | "localhost") {
        return Err(format!(
            "Rejected non-loopback host '{host}' in '{trimmed}'."
        ));
    }
    let port: u16 = port_str
        .parse()
        .ok()
        .filter(|&p| p > 0)
        .ok_or_else(|| format!("Invalid port in target URL '{trimmed}'."))?;
    let host_canon = if host == "localhost" {
        "127.0.0.1"
    } else {
        host
    };
    Ok((host_canon.into(), port, path_and_query.into()))
}

pub(crate) fn validate_relative_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(PathBuf::new());
    }
    if trimmed.len() > 512 || trimmed.chars().any(char::is_control) {
        return Err("Relative profile path is invalid.".into());
    }
    let candidate = Path::new(trimmed);
    if candidate.is_absolute() {
        return Err(format!(
            "Profile path '{trimmed}' must be relative to the project root."
        ));
    }
    for comp in candidate.components() {
        match comp {
            Component::CurDir | Component::Normal(_) => {}
            _ => {
                return Err(format!(
                    "Profile path '{trimmed}' contains disallowed traversal."
                ));
            }
        }
    }
    Ok(candidate.to_path_buf())
}

pub(crate) fn validate_readonly_sql(query: &str) -> Result<(), String> {
    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.len() > 2_000 || trimmed.chars().any(char::is_control) {
        return Err(
            "Database verification SQL must be non-empty and under 2,000 characters.".into(),
        );
    }
    let upper = trimmed.to_ascii_uppercase();
    if !(upper.starts_with("SELECT ") || upper.starts_with("WITH ")) {
        return Err("Database verification SQL must be a read-only SELECT/WITH query.".into());
    }
    if trimmed.contains(';') || trimmed.contains("--") || trimmed.contains("/*") {
        return Err(
            "Database verification SQL cannot contain statement separators or comments.".into(),
        );
    }
    for forbidden in [
        "INSERT",
        "UPDATE",
        "DELETE",
        "DROP",
        "ALTER",
        "CREATE",
        "ATTACH",
        "PRAGMA",
        "EXEC",
        "EXECUTE",
        "INTO",
        "OPENROWSET",
        "WAITFOR",
    ] {
        let mut search_from = 0;
        while let Some(pos) = upper[search_from..].find(forbidden) {
            let abs = search_from + pos;
            let before_ok = abs == 0 || !upper.as_bytes()[abs - 1].is_ascii_alphanumeric();
            let after_idx = abs + forbidden.len();
            let after_ok =
                after_idx >= upper.len() || !upper.as_bytes()[after_idx].is_ascii_alphanumeric();
            if before_ok && after_ok {
                return Err(format!(
                    "Database verification SQL contains disallowed keyword '{forbidden}'."
                ));
            }
            search_from = abs + forbidden.len();
        }
    }
    Ok(())
}

impl ProjectRuntimeProfile {
    pub fn validate(&self, root: &Path) -> Result<(), String> {
        if self.schema_version != RUNTIME_PROFILE_SCHEMA_VERSION {
            return Err(format!(
                "Unsupported runtime profile schema_version {}.",
                self.schema_version
            ));
        }
        if let Some(url) = &self.base_url {
            validate_loopback_http_url(url)?;
        }
        if let Some(url) = &self.ready_url {
            validate_loopback_http_url(url)?;
        }
        for cmd in [&self.build, &self.start].into_iter().flatten() {
            validate_command(cmd, root)?;
        }
        for file in &self.logs.files {
            if validate_relative_path(file)?.as_os_str().is_empty() {
                return Err("Log file path cannot be empty.".into());
            }
        }
        if let Some(db) = &self.database {
            if !matches!(db.kind.as_str(), "none" | "sqlite" | "mssql_localdb") {
                return Err(format!("Unsupported database adapter '{}'.", db.kind));
            }
            if db.kind == "sqlite" && !db.target.trim().is_empty() {
                validate_relative_path(&db.target)?;
            }
            if db.read_only_checks.len() > MAX_ASSERTION_CHECKS {
                return Err(format!(
                    "Profile configures {} SQLite checks (maximum supported is {MAX_ASSERTION_CHECKS}).",
                    db.read_only_checks.len()
                ));
            }
            let mut sql_names = BTreeSet::new();
            for check in &db.read_only_checks {
                let name = check.name.trim();
                if name.is_empty() {
                    return Err("SQL check name cannot be empty.".into());
                }
                if !sql_names.insert(name.to_ascii_lowercase()) {
                    return Err(format!("Duplicate SQLite check name '{name}'."));
                }
                validate_readonly_sql(&check.query)?;
                let has_exact = check
                    .expected_exact
                    .as_ref()
                    .is_some_and(|v| !v.trim().is_empty());
                if !check.expected_non_empty && !check.expected_absent && !has_exact {
                    return Err(format!(
                        "SQLite check '{name}' must specify an expected outcome (non-empty, exact value, or absent)."
                    ));
                }
            }
        }
        if self.api_checks.len() > MAX_ASSERTION_CHECKS {
            return Err(format!(
                "Profile configures {} API checks (maximum supported is {MAX_ASSERTION_CHECKS}).",
                self.api_checks.len()
            ));
        }
        let mut api_names = BTreeSet::new();
        for probe in &self.api_checks {
            let name = probe.name.trim();
            if name.is_empty() {
                return Err("API check name cannot be empty.".into());
            }
            if !api_names.insert(name.to_ascii_lowercase()) {
                return Err(format!("Duplicate API check name '{name}'."));
            }
            let method = probe.method.to_ascii_uppercase();
            if !matches!(
                method.as_str(),
                "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE"
            ) {
                return Err(format!("Unsupported HTTP method '{}'.", probe.method));
            }
            if !probe.path.starts_with('/')
                || probe.path.contains("://")
                || probe.path.chars().any(char::is_control)
            {
                return Err(format!(
                    "API probe path '{}' must start with '/'.",
                    probe.path
                ));
            }
            if !(100..=599).contains(&probe.expected_status) {
                return Err("API probe expected_status must be 100..=599.".into());
            }
        }
        if self.mcp_servers.len() > MAX_ASSERTION_CHECKS {
            return Err(format!(
                "Profile configures {} MCP servers (maximum supported is {MAX_ASSERTION_CHECKS}).",
                self.mcp_servers.len()
            ));
        }
        let mut mcp_names = BTreeSet::new();
        for server in &self.mcp_servers {
            let name = server.name.trim();
            if name.is_empty() || name.chars().any(char::is_control) {
                return Err(
                    "MCP server profile name cannot be empty or contain control characters.".into(),
                );
            }
            if !mcp_names.insert(name.to_ascii_lowercase()) {
                return Err(format!("Duplicate MCP server profile name '{name}'."));
            }
            let cmd = server.command.trim();
            if !ALLOWED_COMMANDS.contains(&cmd) {
                return Err(format!(
                    "MCP server '{name}' command '{cmd}' is not in the allowed command list."
                ));
            }
            if !server.cwd.trim().is_empty() {
                validate_relative_path(&server.cwd)?;
            }
            for env_key in &server.env_allowlist {
                let k = env_key.trim();
                if k.is_empty()
                    || k.len() > 64
                    || !k.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
                {
                    return Err(format!("Invalid MCP env_allowlist key '{env_key}'."));
                }
            }
        }
        for sel in &self.ui_selectors {
            if sel.name.trim().is_empty() || sel.selector.trim().is_empty() {
                return Err("Named UI selector requires non-empty name and selector.".into());
            }
        }
        for route in &self.routes {
            if !route.starts_with('/')
                || route.contains("://")
                || route.chars().any(char::is_control)
            {
                return Err(format!("Profile route '{route}' must start with '/'."));
            }
        }
        if let Some(auth) = &self.auth {
            for (label, env_name) in [
                ("username_env", auth.username_env.as_deref()),
                ("password_env", auth.password_env.as_deref()),
            ] {
                if let Some(raw) = env_name {
                    let trimmed = raw.trim();
                    if !trimmed.is_empty()
                        && (!trimmed
                            .chars()
                            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
                            || trimmed.len() > 64)
                    {
                        return Err(format!(
                            "Auth {label} must be an environment variable name reference, not a secret value."
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    pub fn preview_plan(&self, root: &Path) -> AssertionPlanPreview {
        let mut errors = Vec::new();
        let mut warnings = Vec::new();
        if let Err(err) = self.validate(root) {
            errors.push(err);
        }
        let api_count = self.api_checks.len();
        let sql_count = self
            .database
            .as_ref()
            .map_or(0, |db| db.read_only_checks.len());
        let has_base_url = self
            .base_url
            .as_deref()
            .is_some_and(|u| !u.trim().is_empty());
        let has_database = self
            .database
            .as_ref()
            .is_some_and(|db| db.kind != "none" && !db.target.trim().is_empty());

        if api_count > 0 && !has_base_url {
            errors.push("API checks are configured, but local base_url is missing.".into());
        }
        if sql_count > 0 && !has_database {
            errors.push("SQLite checks are configured, but database target is missing.".into());
        }
        if api_count == 0 && sql_count == 0 {
            warnings.push("No API or SQLite assertions configured yet.".into());
        }
        AssertionPlanPreview {
            valid: errors.is_empty(),
            api_count,
            sql_count,
            max_checks: MAX_ASSERTION_CHECKS,
            has_base_url,
            has_database,
            errors,
            warnings,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssertionPlanPreview {
    pub valid: bool,
    pub api_count: usize,
    pub sql_count: usize,
    pub max_checks: usize,
    pub has_base_url: bool,
    pub has_database: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

pub(crate) fn validate_command(cmd: &ProcessCommand, root: &Path) -> Result<(), String> {
    let exe = cmd.command.trim();
    if exe.is_empty() || exe.len() > 260 || exe.chars().any(char::is_control) {
        return Err("Runtime command executable is empty or invalid.".into());
    }
    let exe_lower = exe.to_ascii_lowercase();
    let allowed = ALLOWED_COMMANDS.iter().any(|item| *item == exe_lower) || {
        let rel = validate_relative_path(exe)?;
        let resolved = root.join(rel);
        resolved
            .canonicalize()
            .ok()
            .is_some_and(|c| c.starts_with(root) && c.is_file())
    };
    if !allowed {
        return Err(format!(
            "Command '{exe}' is not in the allowlisted runner tools or a verified binary inside the workspace."
        ));
    }
    if cmd.args.len() > 24
        || cmd
            .args
            .iter()
            .any(|arg| arg.len() > 512 || arg.chars().any(char::is_control))
    {
        return Err(
            "Runtime command arguments exceed bounds or contain control characters.".into(),
        );
    }
    let rel_cwd = validate_relative_path(&cmd.cwd)?;
    let full_cwd = if rel_cwd.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(rel_cwd)
    };
    let canon_cwd = canonical_directory(&full_cwd)?;
    if !canon_cwd.starts_with(root) {
        return Err("Command working directory must remain inside the workspace root.".into());
    }
    if cmd.timeout_secs == 0 || cmd.timeout_secs > 180 {
        return Err("Command timeout_secs must be between 1 and 180.".into());
    }
    Ok(())
}

fn profiles_store_dir() -> Result<PathBuf, String> {
    let dir = runtime::resolve_qa_data_subdir("workspace-profiles")?;
    fs::create_dir_all(&dir).map_err(|e| format!("Creating workspace profile directory: {e}"))?;
    if canonical_directory(&dir)? != dir {
        return Err("Workspace profile storage is redirected.".into());
    }
    Ok(dir)
}

pub fn discover_tauri_executables(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for base in nested::discover_tauri_target_dirs(root) {
        for profile_dir in ["release", "debug"] {
            let dir = base.join(profile_dir);
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            let mut exes = Vec::new();
            for entry in entries.filter_map(Result::ok) {
                let path = entry.path();
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if !meta.is_file() || is_redirected(&meta) {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                if !name.to_ascii_lowercase().ends_with(".exe") {
                    continue;
                }
                if let Some(rel) = nested::relative_slash_path(root, &path) {
                    exes.push(rel);
                }
            }
            exes.sort();
            found.extend(exes);
        }
    }
    found
}

pub(crate) fn desktop_build(
    root: &Path,
    profile: &ProjectRuntimeProfile,
) -> Result<(PathBuf, String), String> {
    let start = profile
        .start
        .as_ref()
        .filter(|cmd| {
            cmd.command.to_ascii_lowercase().ends_with(".exe")
                && cmd.args.is_empty()
                && cmd.cwd.is_empty()
        })
        .ok_or_else(|| {
            let candidates = discover_tauri_executables(root);
            if candidates.is_empty() {
                "This project requires Tauri IPC. Approve a workspace-relative standalone test .exe in Project files -> Runtime profile. A browser preview cannot run desktop commands.".to_owned()
            } else {
                let preview = candidates.into_iter().take(3).collect::<Vec<_>>().join(", ");
                format!("This project requires Tauri IPC. Approve a workspace-relative standalone test .exe in Project files -> Runtime profile or click Approve & Run below (detected: {preview}). A browser preview cannot run desktop commands.")
            }
        })?;
    let path = root.join(validate_relative_path(&start.command)?);
    let path = path
        .canonicalize()
        .map_err(|_| "The desktop test build is missing.")?;
    if !path.starts_with(root) || !path.is_file() {
        return Err("Desktop target must be a project executable.".into());
    }
    let fingerprint = desktop_fingerprint(&path)?;
    Ok((path, fingerprint))
}

pub(crate) fn desktop_fingerprint(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    std::io::copy(
        &mut fs::File::open(path).map_err(|e| e.to_string())?,
        &mut hash,
    )
    .map_err(|e| e.to_string())?;
    Ok(format!("desktop-sha256-{:x}", hash.finalize()))
}

pub(crate) fn approved_desktop(
    root: &Path,
    profile: &ProjectRuntimeProfile,
) -> Result<PathBuf, String> {
    let (path, hash) = desktop_build(root, profile)?;
    let saved = profiles_store_dir()?.join(format!("{}.saved.json", profile.workspace_id));
    if profile.profile_id.as_deref() != Some(&hash)
        || fs::read(saved)
            .ok()
            .and_then(|raw| serde_json::from_slice::<ProjectRuntimeProfile>(&raw).ok())
            .as_ref()
            != Some(profile)
    {
        return Err("Save the current standalone test build in Runtime profile to approve this exact desktop target.".into());
    }
    Ok(path)
}

pub fn load_or_discover(workspace_id: &str) -> Result<ProjectRuntimeProfile, String> {
    let root = super::resolve_registered(workspace_id)?;
    let store = profiles_store_dir()?;
    load_or_discover_at(&store, workspace_id, &root)
}

pub(crate) fn load_or_discover_at(
    store: &Path,
    workspace_id: &str,
    root: &Path,
) -> Result<ProjectRuntimeProfile, String> {
    let explicit = store.join(format!("{workspace_id}.saved.json"));
    if let Some(profile) = read_manifest(&explicit)
        .and_then(|raw| serde_json::from_str::<ProjectRuntimeProfile>(&raw).ok())
        && profile.workspace_id == workspace_id
        && profile.app_type == AppKind::Tauri
        && profile
            .profile_id
            .as_deref()
            .is_some_and(|id| id.starts_with("desktop-sha256-"))
    {
        profile.validate(root)?;
        return Ok(profile);
    }
    let repo_file = root.join(".qa-forge.json");
    if let Ok(meta) = fs::symlink_metadata(&repo_file)
        && meta.is_file()
        && !is_redirected(&meta)
        && meta.len() <= 262_144
    {
        let canon = repo_file.canonicalize().map_err(|e| e.to_string())?;
        if canon.starts_with(root) {
            let mut profile: ProjectRuntimeProfile =
                serde_json::from_slice(&fs::read(&canon).map_err(|e| e.to_string())?)
                    .map_err(|e| format!("Invalid .qa-forge.json: {e}"))?;
            profile.workspace_id = workspace_id.to_owned();
            profile.validate(root)?;
            if profile.app_type == AppKind::Web
                && profile.base_url.is_none()
                && profile.build.is_none()
                && profile.start.is_none()
                && profile.database.is_none()
                && profile.api_checks.is_empty()
            {
                let discovered = discover_from_project(workspace_id, root);
                if matches!(discovered.app_type, AppKind::Tauri | AppKind::PythonDesktop) {
                    discovered.validate(root)?;
                    return Ok(discovered);
                }
            }
            return Ok(profile);
        }
    }

    // Older versions wrote discoveries and user saves to the same file.
    let stored_path = if explicit.exists() {
        explicit.clone()
    } else {
        store.join(format!("{workspace_id}.json"))
    };
    if let Ok(meta) = fs::symlink_metadata(&stored_path)
        && meta.is_file()
        && !is_redirected(&meta)
        && meta.len() <= 262_144
    {
        let profile: ProjectRuntimeProfile =
            serde_json::from_slice(&fs::read(&stored_path).map_err(|e| e.to_string())?)
                .map_err(|e| format!("Invalid saved runtime profile: {e}"))?;
        if profile.workspace_id == workspace_id
            && profile.validate(root).is_ok()
            && (stored_path == explicit
                || (!legacy_discovery(&profile, root) && !stale_inferred(&profile, root)))
        {
            return Ok(profile);
        }
    }

    let discovered = discover_from_project(workspace_id, root);
    discovered.validate(root)?;
    Ok(discovered)
}

pub fn save(
    workspace_id: &str,
    mut profile: ProjectRuntimeProfile,
) -> Result<ProjectRuntimeProfile, String> {
    let root = super::resolve_registered(workspace_id)?;
    profile.schema_version = RUNTIME_PROFILE_SCHEMA_VERSION;
    profile.workspace_id = workspace_id.to_owned();
    profile.validate(&root)?;
    let store = profiles_store_dir()?;
    if profile.app_type == AppKind::Tauri
        && profile
            .start
            .as_ref()
            .is_some_and(|cmd| cmd.command.to_ascii_lowercase().ends_with(".exe"))
    {
        profile.base_url = None;
        profile.ready_url = None;
        profile.build = None;
        profile.api_checks.retain(|probe| {
            !(probe.name == "Probe root HTTP endpoint"
                && probe.method == "GET"
                && probe.path == "/")
        });
        profile.profile_id = Some(desktop_build(&root, &profile)?.1);
    }
    save_at(&store, &profile)?;
    Ok(profile)
}

fn save_at(store: &Path, profile: &ProjectRuntimeProfile) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(profile).map_err(|e| e.to_string())?;
    cli::write_atomic(
        &store.join(format!("{}.saved.json", profile.workspace_id)),
        &bytes,
    )
}

pub(crate) fn discover_from_project(workspace_id: &str, root: &Path) -> ProjectRuntimeProfile {
    let mut discovered_from = Vec::new();
    let mut has_web = false;
    let mut has_api = false;
    let mut has_tauri = false;
    let mut python_desktop = None;
    let mut base_url: Option<String> = None;
    let mut start: Option<ProcessCommand> = None;
    let mut framework: Option<String> = None;
    let mut sqlite_targets = Vec::new();

    let candidate_dirs = nested::collect_candidate_dirs(root);
    let mut web_scripts = Vec::new();
    for dir in &candidate_dirs {
        let rel_cwd = nested::relative_slash_path(root, dir).unwrap_or_default();

        let pkg = dir.join("package.json");
        if let Some(raw) = read_manifest(&pkg)
            && let Ok(val) = serde_json::from_str::<Value>(&raw)
        {
            discovered_from.push(if rel_cwd.is_empty() {
                "package.json".into()
            } else {
                format!("{rel_cwd}/package.json")
            });
            let scripts = val.get("scripts").and_then(Value::as_object);
            let web = has_any_dep(
                &val,
                &["vite", "react", "next", "vue", "svelte", "@angular/core"],
            );
            has_web |= web;
            has_api |= !web && node_api_package(&val, dir);
            if let Some(scripts) = scripts
                && let Some((name, script)) = ["dev", "start"]
                    .into_iter()
                    .find_map(|name| scripts.get(name)?.as_str().map(|script| (name, script)))
            {
                let dev_ui = script.split_whitespace().next() == Some("vite")
                    || matches!(
                        script.trim(),
                        "next dev"
                            | "ng serve"
                            | "vue-cli-service serve"
                            | "nuxt dev"
                            | "astro dev"
                    );
                has_web |= dev_ui;
                web_scripts.push((web || dev_ui, dir, rel_cwd.clone(), name, script.to_owned()));
            }
        }

        let pyproject = dir.join("pyproject.toml");
        let reqs = dir.join("requirements.txt");
        let py_raw = read_manifest(&pyproject);
        let req_raw = read_manifest(&reqs);
        if py_raw.is_some() || req_raw.is_some() {
            let py_text = format!(
                "{}\n{}",
                py_raw.unwrap_or_default(),
                req_raw.unwrap_or_default()
            )
            .to_ascii_lowercase();
            if py_text.contains("fastapi") || py_text.contains("uvicorn") {
                discovered_from.push(if rel_cwd.is_empty() {
                    "pyproject.toml/requirements.txt".into()
                } else {
                    format!("{rel_cwd}/requirements.txt")
                });
                has_api = true;
                framework.get_or_insert_with(|| "fastapi".into());
            } else if py_text.contains("flask") {
                discovered_from.push(if rel_cwd.is_empty() {
                    "flask".into()
                } else {
                    format!("{rel_cwd}/flask")
                });
                has_api = true;
                framework.get_or_insert_with(|| "flask".into());
            } else if py_text.contains("django") {
                discovered_from.push(if rel_cwd.is_empty() {
                    "django".into()
                } else {
                    format!("{rel_cwd}/django")
                });
                has_api = true;
                framework.get_or_insert_with(|| "django".into());
            }
        }

        let cargo = dir.join("Cargo.toml");
        if let Some(text) = read_manifest(&cargo) {
            discovered_from.push(if rel_cwd.is_empty() {
                "Cargo.toml".into()
            } else {
                format!("{rel_cwd}/Cargo.toml")
            });
            let lower = text.to_ascii_lowercase();
            if lower.contains("tauri") {
                has_tauri = true;
            }
            if lower.contains("axum") || lower.contains("actix-web") || lower.contains("rocket") {
                has_api = true;
                framework.get_or_insert_with(|| "rust-tracing".into());
            }
        }

        if let Ok(entries) = fs::read_dir(dir) {
            let mut files: Vec<String> = entries
                .filter_map(Result::ok)
                .filter_map(|entry| {
                    let path = entry.path();
                    let meta = fs::symlink_metadata(&path).ok()?;
                    if !meta.is_file() || is_redirected(&meta) {
                        return None;
                    }
                    Some(entry.file_name().to_string_lossy().to_string())
                })
                .collect();
            files.sort_by(|a, b| {
                a.to_ascii_lowercase()
                    .cmp(&b.to_ascii_lowercase())
                    .then_with(|| a.cmp(b))
            });
            for name in files {
                let lower = name.to_ascii_lowercase();
                if python_desktop.is_none()
                    && matches!(lower.as_str(), "main.py" | "app.py" | "quote.py")
                    && read_manifest(&dir.join(&name)).is_some_and(|source| {
                        source.lines().any(|line| {
                            let line = line.trim_start();
                            line.starts_with("from tkinter import ")
                                || line.starts_with("import tkinter ")
                                || line.trim_end() == "import tkinter"
                        }) && source.contains("Tk(")
                    })
                {
                    python_desktop = nested::relative_slash_path(root, &dir.join(name));
                } else if lower.ends_with(".csproj") {
                    discovered_from.push(if rel_cwd.is_empty() {
                        name
                    } else {
                        format!("{rel_cwd}/{name}")
                    });
                    has_api = true;
                    framework.get_or_insert_with(|| "dotnet".into());
                } else if lower.ends_with(".sqlite")
                    || lower.ends_with(".sqlite3")
                    || lower.ends_with(".db")
                {
                    let rel = if rel_cwd.is_empty() {
                        name
                    } else {
                        format!("{rel_cwd}/{name}")
                    };
                    sqlite_targets.push(rel);
                }
            }
        }

        let tauri_conf = dir.join("tauri.conf.json");
        if read_manifest(&tauri_conf).is_some() {
            has_tauri = true;
            discovered_from.push(if rel_cwd.is_empty() {
                "tauri.conf.json".into()
            } else {
                format!("{rel_cwd}/tauri.conf.json")
            });
        }
    }

    let mut database = if sqlite_targets.len() == 1 {
        Some(DatabaseProfile {
            kind: "sqlite".into(),
            target: sqlite_targets.remove(0),
            read_only_checks: Vec::new(),
        })
    } else {
        None
    };

    let app_type = if has_tauri {
        AppKind::Tauri
    } else if has_web && has_api {
        AppKind::Fullstack
    } else if has_api && !has_web {
        AppKind::Api
    } else if !has_web && python_desktop.is_some() {
        framework = Some("tkinter".into());
        discovered_from.extend(python_desktop);
        AppKind::PythonDesktop
    } else {
        AppKind::Web
    };

    // Never pair a backend command with a frontend URL, or guess between apps.
    // Tauri desktop apps require an operator-approved standalone .exe, not `npm run dev`.
    if app_type == AppKind::Tauri {
        database = None;
        for exe in discover_tauri_executables(root).into_iter().take(3) {
            discovered_from.push(format!("candidate_exe:{exe}"));
        }
    } else if app_type != AppKind::PythonDesktop {
        let mut candidates = web_scripts.into_iter().filter(|(web, ..)| *web == has_web);
        if let (Some((_, dir, cwd, name, script)), None) = (candidates.next(), candidates.next()) {
            let mut args = vec!["run".into(), name.into()];
            let mut port = infer_port(&script);
            if script.split_whitespace().next() == Some("vite")
                && !script.contains(['&', '|', ';'])
                && !script.contains("preview")
                && !script.contains("build")
            {
                if port.is_none() && !script.contains("--port") && !script.contains("--config") {
                    let config = ["js", "ts", "mjs", "mts", "cjs", "cts"]
                        .into_iter()
                        .map(|ext| dir.join(format!("vite.config.{ext}")))
                        .find(|file| {
                            fs::symlink_metadata(file)
                                .ok()
                                .is_some_and(|m| m.is_file() && !is_redirected(&m))
                        });
                    if let Some(config) = config {
                        if let Some(rel) = nested::relative_slash_path(root, &config) {
                            discovered_from.push(rel);
                        }
                        port =
                            read_manifest(&config).and_then(|raw| vite_config::server_port(&raw));
                    }
                    // Pin a free loopback port for a plain dev server without a declared port.
                    if port.is_none() && script.trim() == "vite" {
                        port = std::net::TcpListener::bind(("127.0.0.1", 0))
                            .ok()
                            .and_then(|socket| socket.local_addr().ok())
                            .map(|addr| addr.port());
                        if let Some(value) = port {
                            args.extend(["--".into(), "--port".into(), value.to_string()]);
                        }
                    }
                }
                if args.len() == 2 {
                    args.push("--".into());
                }
                args.push("--strictPort".into());
                if !script.contains("--host") {
                    args.extend(["--host".into(), "127.0.0.1".into()]);
                }
            }
            // Only pass framework flags to exact, unambiguous dev-server commands.
            // Preserve declared ports, proxy settings and operator-supplied profiles.
            if port.is_none()
                && let Some(host_flag) = match script.trim() {
                    "next dev" => Some("--hostname"),
                    "ng serve" | "vue-cli-service serve" | "nuxt dev" | "astro dev" => {
                        Some("--host")
                    }
                    _ => None,
                }
            {
                port = std::net::TcpListener::bind(("127.0.0.1", 0))
                    .ok()
                    .and_then(|socket| socket.local_addr().ok())
                    .map(|addr| addr.port());
                if let Some(value) = port {
                    args.extend([
                        "--".into(),
                        host_flag.into(),
                        "127.0.0.1".into(),
                        "--port".into(),
                        value.to_string(),
                    ]);
                }
            }
            if let Some(port) = port {
                base_url = Some(format!("http://127.0.0.1:{port}/"));
                start = Some(ProcessCommand {
                    command: if cfg!(windows) { "npm.cmd" } else { "npm" }.into(),
                    args,
                    cwd,
                    timeout_secs: 60,
                });
            }
        }
    }

    ProjectRuntimeProfile {
        schema_version: RUNTIME_PROFILE_SCHEMA_VERSION,
        workspace_id: workspace_id.to_owned(),
        app_type,
        profile_id: None,
        mcp_server: None,
        mcp_servers: Vec::new(),
        ui_selectors: Vec::new(),
        routes: Vec::new(),
        regression_scenarios: Vec::new(),
        ready_url: base_url.clone(),
        base_url,
        ready_text: None,
        build: None,
        start,
        auth: None,
        database,
        logs: LogsProfile {
            capture_stdio: true,
            framework,
            files: Vec::new(),
        },
        api_checks: Vec::new(),
        discovered_from,
    }
}

fn has_any_dep(val: &Value, deps: &[&str]) -> bool {
    deps.iter().any(|dep| {
        ["dependencies", "devDependencies"]
            .iter()
            .any(|key| val.get(*key).and_then(|obj| obj.get(*dep)).is_some())
    })
}

fn node_api_package(manifest: &Value, dir: &Path) -> bool {
    has_any_dep(
        manifest,
        &[
            "express",
            "fastify",
            "koa",
            "hono",
            "@nestjs/core",
            "restify",
        ],
    ) || ["dev", "start"].iter().any(|name| {
        manifest["scripts"][*name].as_str().is_some_and(|script| {
            node_entry(dir, script).is_some_and(|(source, _)| {
                ["'node:http'", "\"node:http\"", "'http'", "\"http\""]
                    .iter()
                    .any(|module| source.contains(module))
                    && source.contains(".createServer(")
                    && extract_source_loopback_port(&source).is_some()
            })
        })
    })
}

/// Discovers a unique sibling Node backend `dev`/`start` script for fullstack profiles
/// when explicit literal loopback host and port evidence is present without arbitrary shell syntax.
pub fn discover_api_service(
    root: &Path,
    profile: &ProjectRuntimeProfile,
) -> Option<(ProcessCommand, String)> {
    if profile.app_type != AppKind::Fullstack {
        return None;
    }
    let frontend_cwd = profile.start.as_ref()?.cwd.as_str();
    let mut candidates = Vec::new();
    let mut found_backend = false;

    for dir in nested::collect_candidate_dirs(root) {
        let rel_cwd = nested::relative_slash_path(root, &dir).unwrap_or_default();
        if frontend_cwd == rel_cwd {
            continue;
        }
        let Some(raw) = read_manifest(&dir.join("package.json")) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if has_any_dep(
            &val,
            &["vite", "react", "next", "vue", "svelte", "@angular/core"],
        ) {
            continue;
        }
        if !node_api_package(&val, &dir) {
            continue;
        }
        let Some(scripts) = val.get("scripts").and_then(Value::as_object) else {
            continue;
        };

        // A second backend is ambiguous even when only one port can be inferred.
        if found_backend {
            return None;
        }
        found_backend = true;
        for script_name in ["dev", "start"] {
            if scripts.contains_key(&format!("pre{script_name}"))
                || scripts.contains_key(&format!("post{script_name}"))
            {
                continue;
            }
            let Some(script) = scripts.get(script_name).and_then(Value::as_str) else {
                continue;
            };
            let port = extract_node_api_loopback_port(&dir, script).or_else(|| {
                let (source, args) = node_entry(&dir, script)?;
                if !args.is_empty() || !environment_listener(&source) {
                    return None;
                }
                let frontend = root.join(frontend_cwd);
                let mut configs = ["ts", "js", "mts", "mjs", "cts", "cjs"]
                    .into_iter()
                    .filter_map(|ext| read_manifest(&frontend.join(format!("vite.config.{ext}"))));
                let first = configs.next()?;
                if configs.next().is_some() {
                    return None;
                }
                let port = vite_config::proxy_port(&first)?;
                (port >= 1024).then_some(port)
            });
            if let Some(port) = port {
                let cmd = ProcessCommand {
                    command: if cfg!(windows) { "npm.cmd" } else { "npm" }.into(),
                    args: vec!["run".into(), script_name.into()],
                    cwd: rel_cwd.clone(),
                    timeout_secs: 60,
                };
                let url = format!("http://127.0.0.1:{port}/");
                if validate_command(&cmd, root).is_ok() && validate_loopback_http_url(&url).is_ok()
                {
                    candidates.push((cmd, url));
                    break;
                }
            }
        }
    }

    if candidates.len() == 1 {
        candidates.into_iter().next()
    } else {
        None
    }
}

// Accept a direct Node entry point, never a shell pipeline or an arbitrary
// command that merely happens to mention a local URL.
fn node_entry<'a>(dir: &Path, script: &'a str) -> Option<(String, Vec<&'a str>)> {
    if !script
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b" ./_-=".contains(&c))
    {
        return None;
    }
    let words: Vec<_> = script.split_ascii_whitespace().collect();
    let (file, args) = match words.as_slice() {
        ["tsx", "watch", file, args @ ..]
        | ["node", "--watch", file, args @ ..]
        | [
            "ts-node-dev",
            "--respawn",
            "--transpile-only",
            file,
            args @ ..,
        ]
        | [
            "node" | "tsx" | "ts-node" | "nodemon" | "ts-node-dev",
            file,
            args @ ..,
        ] => (*file, args),
        _ => return None,
    };
    if file.starts_with('-')
        || !matches!(
            file.rsplit('.').next(),
            Some("js" | "mjs" | "cjs" | "ts" | "mts")
        )
    {
        return None;
    }
    let entry = dir.join(validate_relative_path(file).ok()?);
    if !entry
        .canonicalize()
        .ok()?
        .starts_with(dir.canonicalize().ok()?)
    {
        return None;
    }
    Some((read_manifest(&entry)?, args.to_vec()))
}

// Resolve an environment-driven listener only when the selected UI declares
// one local proxy port. Never read secrets or evaluate the target config.
fn environment_listener(source: &str) -> bool {
    let mut calls = source.match_indices(".listen(");
    let Some((offset, _)) = calls.next() else {
        return false;
    };
    if calls.next().is_some() {
        return false;
    }
    let head = source[..offset]
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .trim();
    if head.is_empty()
        || !head
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.".contains(&b))
    {
        return false;
    }
    let Some((args, _)) = source[offset + 8..].split_once(')') else {
        return false;
    };
    let args: String = args.chars().filter(|c| !c.is_whitespace()).collect();
    let Some((fields, _)) = args.strip_prefix('{').and_then(|a| a.split_once('}')) else {
        return false;
    };
    let Some((a, b)) = fields.trim_end_matches(',').split_once(',') else {
        return false;
    };
    let (p, h) = if a.starts_with("port:") {
        (a, b)
    } else {
        (b, a)
    };
    matches!(p, "port:env.PORT" | "port:process.env.PORT")
        && matches!(h, "host:process.env.API_HOST" | "host:process.env.HOST")
}

fn extract_node_api_loopback_port(dir: &Path, script: &str) -> Option<u16> {
    let (source, args) = node_entry(dir, script)?;
    let port = match args.as_slice() {
        ["--host", "127.0.0.1" | "localhost", "--port", port]
        | ["--port", port, "--host", "127.0.0.1" | "localhost"] => port.parse().ok()?,
        [] => extract_source_loopback_port(&source)?,
        _ => return None,
    };
    (port > 0).then_some(port)
}

fn extract_source_loopback_port(source: &str) -> Option<u16> {
    let mut calls = source.match_indices(".listen(");
    let (offset, _) = calls.next()?;
    if calls.next().is_some() {
        return None;
    }
    let prefix = source[..offset].rsplit('\n').next()?.trim();
    if prefix.is_empty()
        || !prefix
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.".contains(&c))
    {
        return None;
    }
    let args = source[offset + 8..].split_once(')')?.0;
    let compact: String = args.chars().filter(|c| !c.is_whitespace()).collect();
    let (port, host) =
        if let Some(obj) = compact.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            let (first, second) = obj.trim_end_matches(',').split_once(',')?;
            let (p, h) = if first.starts_with("port:") {
                (first, second)
            } else {
                (second, first)
            };
            (p.strip_prefix("port:")?, h.strip_prefix("host:")?)
        } else {
            let (p, h) = compact.split_once(',')?;
            (p, h.split(',').next()?)
        };
    if !matches!(
        host,
        "'127.0.0.1'" | "\"127.0.0.1\"" | "'localhost'" | "\"localhost\""
    ) {
        return None;
    }
    port.parse().ok()
}

fn stale_inferred(saved: &ProjectRuntimeProfile, root: &Path) -> bool {
    let fresh = discover_from_project(&saved.workspace_id, root);
    if saved.app_type != fresh.app_type
        || saved.discovered_from != fresh.discovered_from
        || saved.database != fresh.database
        || saved.logs != fresh.logs
        || saved.start.is_some() != fresh.start.is_some()
        || saved.base_url.is_some() != fresh.base_url.is_some()
    {
        return true;
    }
    if let (Some(s_cmd), Some(f_cmd)) = (&saved.start, &fresh.start) {
        if s_cmd.cwd != f_cmd.cwd || s_cmd.command != f_cmd.command {
            return true;
        }
        if s_cmd.args.get(..2) != f_cmd.args.get(..2) {
            return true;
        }
        let ephemeral_vite = !saved
            .discovered_from
            .iter()
            .any(|f| f.contains("vite.config."))
            && s_cmd.args.windows(2).any(|w| w[0] == "--port")
            && f_cmd.args.windows(2).any(|w| w[0] == "--port");
        if !ephemeral_vite && (saved.base_url != fresh.base_url || s_cmd.args != f_cmd.args) {
            return true;
        }
    }
    false
}

fn read_manifest(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || is_redirected(&meta) || meta.len() > 524_288 {
        return None;
    }
    fs::read_to_string(path).ok()
}

fn legacy_discovery(saved: &ProjectRuntimeProfile, root: &Path) -> bool {
    if saved.app_type == AppKind::Tauri
        && saved.profile_id.is_none()
        && saved.start.as_ref().is_some_and(|cmd| {
            matches!(cmd.command.to_ascii_lowercase().as_str(), "npm.cmd" | "npm")
        })
    {
        return true;
    }
    let Some(cmd) = &saved.start else {
        return false;
    };
    if saved.discovered_from.is_empty()
        || cmd.timeout_secs != 30
        || cmd.args.len() != 2
        || cmd.args[0] != "run"
        || !matches!(cmd.args[1].as_str(), "dev" | "start")
        || saved.base_url != saved.ready_url
        || !matches!(
            saved.base_url.as_deref(),
            Some("http://127.0.0.1:5173/" | "http://127.0.0.1:3000/")
        )
    {
        return false;
    }
    let mut expected = discover_from_project(&saved.workspace_id, root);
    let Some(start) = expected.start.as_mut() else {
        return false;
    };
    start.timeout_secs = 30;
    start.args.truncate(2);
    expected.base_url.clone_from(&saved.base_url);
    expected.ready_url.clone_from(&saved.ready_url);
    expected
        .discovered_from
        .retain(|file| !file.contains("vite.config."));
    if saved.build.is_some() {
        expected.build = Some(ProcessCommand {
            command: start.command.clone(),
            args: vec!["run".into(), "build".into()],
            cwd: start.cwd.clone(),
            timeout_secs: 60,
        });
    }
    if !saved.api_checks.is_empty() {
        expected.api_checks.push(ApiProbeSpec {
            name: "Probe root HTTP endpoint".into(),
            method: "GET".into(),
            path: "/".into(),
            body: None,
            expected_status: 200,
            expected_contains: None,
        });
    }
    &expected == saved
}

fn infer_port(script: &str) -> Option<u16> {
    let tokens: Vec<_> = script
        .split(|c: char| c.is_whitespace() || c == '=')
        .collect();
    for (idx, token) in tokens.iter().enumerate() {
        if matches!(*token, "--port" | "-p" | "PORT")
            && let Some(port) = tokens.get(idx + 1).and_then(|s| s.parse::<u16>().ok())
            && port > 0
        {
            return Some(port);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_the_tk_fixture_as_native_desktop() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/python-tk");
        let profile = discover_from_project("tk-test", &root);
        assert_eq!(profile.app_type, AppKind::PythonDesktop);
        assert_eq!(profile.logs.framework.as_deref(), Some("tkinter"));
        assert!(
            profile
                .discovered_from
                .iter()
                .any(|path| path == "quote.py")
        );
        assert!(profile.base_url.is_none() && profile.start.is_none());
    }

    #[test]
    fn resolves_framework_dev_servers_without_guessing_a_fixed_port() {
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("qa-dev-frameworks-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for script in [
            "next dev",
            "ng serve",
            "astro dev",
            "nuxt dev",
            "vue-cli-service serve",
            "next dev && echo wrong",
        ] {
            fs::write(
                dir.join("package.json"),
                serde_json::json!({"scripts":{"dev":script}}).to_string(),
            )
            .unwrap();
            let profile = discover_from_project("framework-test", &dir);
            if script.contains("&&") {
                assert!(profile.start.is_none());
                continue;
            }
            profile.validate(&dir).unwrap();
            let cmd = profile.start.unwrap();
            let (_, port, _) =
                validate_loopback_http_url(profile.base_url.as_ref().unwrap()).unwrap();
            assert_eq!(cmd.args.last().unwrap(), &port.to_string());
            assert!(cmd.args.contains(&"127.0.0.1".to_string()));
        }
        fs::remove_file(dir.join("package.json")).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn discovers_fullstack_profile_and_rejects_unsafe_commands_or_sql() {
        let temp = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("qa-profile-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(temp.join("backend")).unwrap();
        fs::write(
            temp.join("package.json"),
            r#"{"scripts":{"dev":"vite --port 4321","build":"vite build"},"dependencies":{"react":"18.0","vite":"6.0"}}"#,
        )
        .unwrap();
        fs::write(temp.join("backend/requirements.txt"), "fastapi\nuvicorn\n").unwrap();
        fs::write(temp.join("app.sqlite"), b"").unwrap();

        let profile = discover_from_project("folder-00000000000000000000000000000000", &temp);
        assert_eq!(profile.app_type, AppKind::Fullstack);
        assert_eq!(profile.base_url.as_deref(), Some("http://127.0.0.1:4321/"));
        assert_eq!(profile.logs.framework.as_deref(), Some("fastapi"));
        assert_eq!(
            profile.database.as_ref().map(|d| d.target.as_str()),
            Some("app.sqlite")
        );
        assert!(profile.validate(&temp).is_ok());

        assert!(profile.api_checks.is_empty());
        assert!(profile.build.is_none());
        fs::write(
            temp.join("package.json"),
            r#"{"scripts":{"dev":"vite","build":"vite build"},"dependencies":{"vite":"6"}}"#,
        )
        .unwrap();
        fs::write(
            temp.join("vite.config.ts"),
            "export default { preview:{port:1234}, server:{port:6543} }",
        )
        .unwrap();
        let fresh = discover_from_project(&profile.workspace_id, &temp);
        assert_eq!(fresh.base_url.as_deref(), Some("http://127.0.0.1:6543/"));
        assert!(
            fresh
                .start
                .as_ref()
                .unwrap()
                .args
                .iter()
                .any(|arg| arg == "--strictPort")
        );
        let mut old = fresh.clone();
        old.start.as_mut().unwrap().args.truncate(2);
        old.start.as_mut().unwrap().timeout_secs = 30;
        old.discovered_from
            .retain(|file| !file.contains("vite.config"));
        old.base_url = Some("http://127.0.0.1:5173/".into());
        old.ready_url.clone_from(&old.base_url);
        assert!(legacy_discovery(&old, &temp));
        old.ready_text = Some("custom".into());
        assert!(!legacy_discovery(&old, &temp));
        fs::write(
            temp.join("backend/package.json"),
            r#"{"scripts":{"dev":"vite --port 2345"}}"#,
        )
        .unwrap();
        assert!(
            discover_from_project(&profile.workspace_id, &temp)
                .base_url
                .is_none()
        );

        let mut bad_cmd = profile.clone();
        bad_cmd.start = Some(ProcessCommand {
            command: "powershell".into(),
            args: vec!["-Command".into(), "whoami".into()],
            cwd: String::new(),
            timeout_secs: 10,
        });
        assert!(bad_cmd.validate(&temp).is_err());

        let mut bad_url = profile.clone();
        bad_url.base_url = Some("https://evil.example.com/".into());
        assert!(bad_url.validate(&temp).is_err());

        assert!(validate_readonly_sql("SELECT COUNT(*) FROM orders").is_ok());
        assert!(validate_readonly_sql("DROP TABLE orders").is_err());
        assert!(validate_readonly_sql("SELECT 1; DELETE FROM orders").is_err());

        let _ = fs::remove_dir_all(&temp);
    }

    fn make_temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("qa-profile-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn nested_discovery_finds_deep_services_excludes_vendor_and_avoids_ambiguity() {
        let temp = make_temp_dir("nested");
        fs::create_dir_all(temp.join("apps/web/frontend")).unwrap();
        fs::create_dir_all(temp.join("services/api/server")).unwrap();
        fs::create_dir_all(temp.join("node_modules/fake-pkg")).unwrap();
        fs::create_dir_all(temp.join("dist/bundle")).unwrap();
        fs::create_dir_all(temp.join("vendor/thirdparty")).unwrap();
        fs::create_dir_all(temp.join(".qa-data/cache")).unwrap();
        fs::create_dir_all(temp.join("a/b/c/d/e/f/g/too_deep")).unwrap();

        fs::write(
            temp.join("apps/web/frontend/package.json"),
            r#"{"scripts":{"dev":"vite --port 5179"},"dependencies":{"react":"18.0","vite":"6.0"}}"#,
        )
        .unwrap();
        fs::write(
            temp.join("services/api/server/package.json"),
            r#"{"scripts":{"dev":"node index.js --host 127.0.0.1 --port 3101"},"dependencies":{"express":"4.19"}}"#,
        )
        .unwrap();
        fs::write(
            temp.join("node_modules/fake-pkg/package.json"),
            r#"{"scripts":{"dev":"vite --port 9999"},"dependencies":{"vite":"6.0"}}"#,
        )
        .unwrap();
        fs::write(
            temp.join("dist/bundle/package.json"),
            r#"{"scripts":{"dev":"vite --port 9998"},"dependencies":{"vite":"6.0"}}"#,
        )
        .unwrap();
        fs::write(
            temp.join("vendor/thirdparty/package.json"),
            r#"{"scripts":{"dev":"node app.js --host 127.0.0.1 --port 9997"},"dependencies":{"express":"4.19"}}"#,
        )
        .unwrap();
        fs::write(
            temp.join(".qa-data/cache/package.json"),
            r#"{"scripts":{"dev":"vite --port 9996"},"dependencies":{"vite":"6.0"}}"#,
        )
        .unwrap();
        fs::write(
            temp.join("a/b/c/d/e/f/g/too_deep/package.json"),
            r#"{"scripts":{"dev":"vite --port 9995"},"dependencies":{"vite":"6.0"}}"#,
        )
        .unwrap();

        let profile = discover_from_project("folder-nested", &temp);
        assert_eq!(profile.app_type, AppKind::Fullstack);
        assert_eq!(profile.base_url.as_deref(), Some("http://127.0.0.1:5179/"));
        assert_eq!(
            profile.start.as_ref().map(|s| s.cwd.as_str()),
            Some("apps/web/frontend")
        );
        assert!(
            profile
                .discovered_from
                .iter()
                .all(|p| !p.contains("node_modules")
                    && !p.contains("dist/")
                    && !p.contains("vendor/")
                    && !p.contains(".qa-data")
                    && !p.contains("too_deep"))
        );

        fs::write(
            temp.join("services/api/server/index.js"),
            "// synthetic service",
        )
        .unwrap();
        let api = discover_api_service(&temp, &profile).expect("unique sibling node api");
        assert_eq!(api.0.cwd, "services/api/server");
        assert_eq!(api.0.args, vec!["run", "dev"]);
        assert_eq!(api.1, "http://127.0.0.1:3101/");

        // Multiple sqlite files should not be auto-selected ambiguously.
        fs::write(temp.join("apps/web/frontend/one.sqlite"), b"").unwrap();
        fs::write(temp.join("services/api/server/two.sqlite"), b"").unwrap();
        let ambiguous_db = discover_from_project("folder-nested", &temp);
        assert!(ambiguous_db.database.is_none());

        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn nested_tauri_executables_are_discovered() {
        let temp = make_temp_dir("nested-tauri");
        let target_debug = temp.join("apps/desktop/src-tauri/target/debug");
        fs::create_dir_all(&target_debug).unwrap();
        fs::write(
            temp.join("apps/desktop/src-tauri/tauri.conf.json"),
            r#"{"productName":"Demo"}"#,
        )
        .unwrap();
        fs::write(target_debug.join("demo-app.exe"), b"MZ").unwrap();

        let profile = discover_from_project("folder-tauri", &temp);
        assert_eq!(profile.app_type, AppKind::Tauri);
        assert!(
            profile
                .discovered_from
                .contains(&"candidate_exe:apps/desktop/src-tauri/target/debug/demo-app.exe".into())
        );

        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn discover_api_service_validates_fullstack_uniqueness_and_literal_loopback() {
        let temp = make_temp_dir("api-service");
        fs::create_dir_all(temp.join("web")).unwrap();
        fs::create_dir_all(temp.join("api")).unwrap();
        fs::write(
            temp.join("web/package.json"),
            r#"{"scripts":{"dev":"vite --port 5173"},"dependencies":{"vite":"6.0"}}"#,
        )
        .unwrap();
        fs::write(
            temp.join("api/package.json"),
            r#"{"scripts":{"start":"node server.js"},"dependencies":{"fastify":"4.0"}}"#,
        )
        .unwrap();
        fs::write(
            temp.join("api/server.js"),
            "const fastify = require('fastify')();\nfastify.listen({ port: 4002, host: '127.0.0.1' });\n",
        )
        .unwrap();

        let mut profile = discover_from_project("folder-api", &temp);
        assert_eq!(profile.app_type, AppKind::Fullstack);
        let api = discover_api_service(&temp, &profile).expect("source literal loopback");
        assert_eq!(api.0.cwd, "api");
        assert_eq!(api.0.args, vec!["run", "start"]);
        assert_eq!(api.1, "http://127.0.0.1:4002/");

        assert_eq!(
            extract_source_loopback_port("const url='127.0.0.1';\napp.listen(8080);"),
            None
        );
        assert_eq!(
            extract_source_loopback_port("app.listen(8080, '127.0.0.1');"),
            Some(8080)
        );
        fs::write(
            temp.join("api/package.json"),
            r#"{"scripts":{"dev":"tsx watch server.js"}}"#,
        )
        .unwrap();
        fs::write(temp.join("api/server.js"), "const server = require('node:http').createServer();\nserver.listen(4003, '127.0.0.1');").unwrap();
        let inferred = discover_from_project("folder-api", &temp);
        assert_eq!(
            discover_api_service(&temp, &inferred).unwrap().1,
            "http://127.0.0.1:4003/"
        );
        assert_eq!(
            extract_node_api_loopback_port(&temp.join("api"), "node --watch server.js"),
            Some(4003)
        );
        assert!(
            extract_node_api_loopback_port(&temp.join("api"), "tsx watch ../server.js").is_none()
        );
        // Non-fullstack must return None.
        profile.app_type = AppKind::Web;
        assert!(discover_api_service(&temp, &profile).is_none());
        profile.app_type = AppKind::Fullstack;

        // Shell metacharacters must be rejected.
        fs::write(
            temp.join("api/package.json"),
            r#"{"scripts":{"start":"node server.js && echo ok --host 127.0.0.1 --port 4002"},"dependencies":{"fastify":"4.0"}}"#,
        )
        .unwrap();
        assert!(discover_api_service(&temp, &profile).is_none());

        // 0.0.0.0 or process.env.PORT must be rejected.
        fs::write(
            temp.join("api/package.json"),
            r#"{"scripts":{"start":"node server.js"},"dependencies":{"fastify":"4.0"}}"#,
        )
        .unwrap();
        fs::write(
            temp.join("api/server.js"),
            "fastify.listen({ port: 4002, host: '0.0.0.0' });\n",
        )
        .unwrap();
        assert!(discover_api_service(&temp, &profile).is_none());

        // Ambiguous sibling backends must return None.
        fs::write(
            temp.join("api/server.js"),
            "fastify.listen({ port: 4002, host: '127.0.0.1' });\n",
        )
        .unwrap();
        fs::create_dir_all(temp.join("api2")).unwrap();
        fs::write(
            temp.join("api2/package.json"),
            r#"{"scripts":{"dev":"node index.js --host localhost --port 4003"},"dependencies":{"express":"4.19"}}"#,
        )
        .unwrap();
        assert!(discover_api_service(&temp, &profile).is_none());

        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn load_or_discover_at_refreshes_stale_inferred_and_preserves_explicit_and_desktop() {
        let temp = make_temp_dir("refresh");
        let store = temp.join("store");
        let project = temp.join("proj");
        fs::create_dir_all(&store).unwrap();
        fs::create_dir_all(project.join("web")).unwrap();
        fs::write(
            project.join("web/package.json"),
            r#"{"scripts":{"dev":"vite --port 5173"},"dependencies":{"vite":"6.0"}}"#,
        )
        .unwrap();

        let ws_id = "folder-refresh";
        let initial = discover_from_project(ws_id, &project);
        fs::write(
            store.join(format!("{ws_id}.json")),
            serde_json::to_vec_pretty(&initial).unwrap(),
        )
        .unwrap();

        // Add a nested API service so the inferred profile becomes stale.
        fs::create_dir_all(project.join("services/api")).unwrap();
        fs::write(
            project.join("services/api/package.json"),
            r#"{"scripts":{"dev":"node app.js --host 127.0.0.1 --port 3009"},"dependencies":{"express":"4.19"}}"#,
        )
        .unwrap();
        let refreshed = load_or_discover_at(&store, ws_id, &project).unwrap();
        assert_eq!(refreshed.app_type, AppKind::Fullstack);
        assert!(
            refreshed
                .discovered_from
                .contains(&"services/api/package.json".into())
        );

        // Explicit .saved.json must be preserved even if project changed.
        let mut explicit = initial.clone();
        explicit.ready_text = Some("Explicit Ready".into());
        save_at(&store, &explicit).unwrap();
        let loaded_explicit = load_or_discover_at(&store, ws_id, &project).unwrap();
        assert_eq!(loaded_explicit.app_type, AppKind::Web);
        assert_eq!(
            loaded_explicit.ready_text.as_deref(),
            Some("Explicit Ready")
        );

        // .qa-forge.json takes precedence over inferred and non-desktop .saved.json.
        let mut repo_cfg = initial;
        repo_cfg.ready_text = Some("Repo Config".into());
        fs::write(
            project.join(".qa-forge.json"),
            serde_json::to_vec_pretty(&repo_cfg).unwrap(),
        )
        .unwrap();
        let loaded_repo = load_or_discover_at(&store, ws_id, &project).unwrap();
        assert_eq!(loaded_repo.ready_text.as_deref(), Some("Repo Config"));

        // Desktop config in .saved.json must be preserved.
        let exe_dir = project.join("src-tauri/target/debug");
        fs::create_dir_all(&exe_dir).unwrap();
        let exe_path = exe_dir.join("app.exe");
        fs::write(&exe_path, b"MZ").unwrap();
        let fp = desktop_fingerprint(&exe_path).unwrap();
        let desktop = ProjectRuntimeProfile {
            schema_version: RUNTIME_PROFILE_SCHEMA_VERSION,
            workspace_id: ws_id.into(),
            app_type: AppKind::Tauri,
            profile_id: Some(fp),
            mcp_server: None,
            mcp_servers: Vec::new(),
            ui_selectors: Vec::new(),
            routes: Vec::new(),
            regression_scenarios: Vec::new(),
            base_url: None,
            ready_url: None,
            ready_text: None,
            build: None,
            start: Some(ProcessCommand {
                command: "src-tauri/target/debug/app.exe".into(),
                args: Vec::new(),
                cwd: String::new(),
                timeout_secs: 30,
            }),
            auth: None,
            database: None,
            logs: LogsProfile::default(),
            api_checks: Vec::new(),
            discovered_from: Vec::new(),
        };
        save_at(&store, &desktop).unwrap();
        let loaded_desktop = load_or_discover_at(&store, ws_id, &project).unwrap();
        desktop.validate(&project).unwrap();
        assert_eq!(loaded_desktop, desktop);

        let _ = fs::remove_dir_all(&temp);
    }
}
