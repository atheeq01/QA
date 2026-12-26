use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
pub const APPROVED_AI_PROVIDER: &str = "gemini";
pub const APPROVED_GEMINI_KEY_ENV: &str = "GEMINI_API_KEY";
pub const DEFAULT_GEMINI_MODEL: &str = "gemini-3.5-flash-lite";

pub fn current_gemini_model(model: &str) -> &str {
    match model {
        "gemini-2.5-flash" | "gemini-3.1-flash-lite" => DEFAULT_GEMINI_MODEL,
        _ => model,
    }
}
pub const DEFAULT_GEMINI_API_BASE: &str = "https://generativelanguage.googleapis.com/v1beta";
pub const DEFAULT_VERTEX_EXPRESS_API_BASE: &str =
    "https://aiplatform.googleapis.com/v1/publishers/google";

pub(super) const MAX_DOTENV_BYTES: usize = 64 * 1024;
pub(super) const MAX_AI_RESPONSE_BYTES: usize = 512 * 1024;
pub(super) const MAX_AI_SUGGESTIONS: usize = 16;
pub(super) const MAX_CROP_PNG_BYTES: usize = 256 * 1024;
pub(super) const MAX_CROP_DIM_PX: u32 = 512;
pub(super) const RETRY_BACKOFF_MS: u64 = 150;

// Conservative per-1M token estimate used strictly for pre-dispatch USD budget reservation.
pub(super) const EST_INPUT_USD_PER_1M: f64 = 0.30;
pub(super) const EST_OUTPUT_USD_PER_1M: f64 = 2.50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiRunMode {
    /// Force offline deterministic rules only (`--ai disabled`), ignoring advisory mode in `.env`.
    Disabled,
    /// Use configured mode/egress settings from process env and `.env` (`--ai configured`).
    Configured,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiMode {
    Disabled,
    Advisory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiAdvisorStatus {
    Disabled,
    DeniedEgress,
    DeniedPolicy,
    MissingCredential,
    BudgetExceeded,
    HttpError,
    Timeout,
    InvalidModelOutput,
    Advised,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiBudget {
    pub max_calls: u32,
    pub max_input_tokens: u64,
    pub max_output_tokens: u64,
    pub max_estimated_usd: f64,
    pub timeout_seconds: u64,
    pub max_retries: u32,
}

impl Default for AiBudget {
    fn default() -> Self {
        Self {
            max_calls: 10,
            max_input_tokens: 40_000,
            max_output_tokens: 8_000,
            max_estimated_usd: 1.0,
            timeout_seconds: 60,
            max_retries: 1,
        }
    }
}

#[derive(Clone)]
pub struct AiConfig {
    pub mode: AiMode,
    pub provider: String,
    pub key_env: String,
    pub model: String,
    pub api_base: String,
    pub allow_cloud: bool,
    pub allowed_providers: Vec<String>,
    pub allowed_data_classes: Vec<String>,
    pub fallback: String,
    pub allow_redacted_crops: bool,
    pub budget: AiBudget,
    pub(super) resolved_api_key: Option<String>,
}

impl fmt::Debug for AiConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AiConfig")
            .field("mode", &self.mode)
            .field("provider", &self.provider)
            .field("key_env", &self.key_env)
            .field("model", &self.model)
            .field("api_base", &self.api_base)
            .field("allow_cloud", &self.allow_cloud)
            .field("allowed_providers", &self.allowed_providers)
            .field("allowed_data_classes", &self.allowed_data_classes)
            .field("fallback", &self.fallback)
            .field("allow_redacted_crops", &self.allow_redacted_crops)
            .field("budget", &self.budget)
            .field(
                "resolved_api_key",
                &self.resolved_api_key.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiAdvisorOutcome {
    pub status: AiAdvisorStatus,
    pub provider: String,
    pub model: Option<String>,
    pub egress_used: bool,
    pub crop_attached: bool,
    pub calls_made: u32,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub estimated_usd: Option<f64>,
    pub finish_reason: Option<String>,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
}

impl AiAdvisorOutcome {
    pub fn disabled_default() -> Self {
        Self {
            status: AiAdvisorStatus::Disabled,
            provider: APPROVED_AI_PROVIDER.to_string(),
            model: None,
            egress_used: false,
            crop_attached: false,
            calls_made: 0,
            input_tokens: None,
            output_tokens: None,
            estimated_usd: None,
            finish_reason: None,
            latency_ms: None,
            error: None,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawGeminiAdvicePayload {
    pub(super) suggestions: Vec<RawGeminiSuggestion>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawGeminiSuggestion {
    pub(super) element_ref: String,
    pub(super) evidence_refs: Vec<String>,
    pub(super) observed_issue: String,
    pub(super) proposed_change: String,
    pub(super) reason: String,
    pub(super) confidence: f64,
    pub(super) review_required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ValidatedEndpoint {
    LoopbackHttp {
        addr: SocketAddr,
        host_header: String,
        base_path: String,
    },
    GeminiCloudHttps {
        host: String,
        port: u16,
        base_path: String,
    },
}

/// Parses a bounded `.env` file content into key-value pairs without shell execution.
pub fn parse_dotenv_str(raw: &str) -> Result<HashMap<String, String>, String> {
    if raw.len() > MAX_DOTENV_BYTES {
        return Err(format!(
            ".env file exceeds maximum allowed size of {MAX_DOTENV_BYTES} bytes"
        ));
    }

    let mut map = HashMap::new();
    for (idx, raw_line) in raw.trim_start_matches('\u{FEFF}').lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let line = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!("malformed .env entry on line {}", idx + 1));
        };
        let key = k.trim();
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(format!("invalid .env variable name on line {}", idx + 1));
        }

        let val = strip_dotenv_value(v.trim());
        map.insert(key.to_string(), val);
    }
    Ok(map)
}

fn strip_dotenv_value(raw_val: &str) -> String {
    if raw_val.len() >= 2
        && ((raw_val.starts_with('"') && raw_val.ends_with('"'))
            || (raw_val.starts_with('\'') && raw_val.ends_with('\'')))
    {
        return raw_val[1..raw_val.len() - 1].to_string();
    }
    // Strip trailing inline ` # comment` for unquoted values.
    if let Some(comment_idx) = raw_val.find(" #") {
        raw_val[..comment_idx].trim().to_string()
    } else {
        raw_val.to_string()
    }
}

fn read_bounded_dotenv_file(path: &Path) -> Result<Option<String>, String> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("failed to open .env file: {err}")),
    };
    let mut buf = Vec::new();
    file.take((MAX_DOTENV_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|err| format!("failed reading .env file: {err}"))?;
    if buf.len() > MAX_DOTENV_BYTES {
        return Err(format!(
            ".env file exceeds maximum allowed size of {MAX_DOTENV_BYTES} bytes"
        ));
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| ".env file must be valid UTF-8".to_string())
}

fn default_repo_dotenv_path() -> Result<PathBuf, String> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    if crate::runtime::installed_root().is_none()
        && manifest_dir.is_dir()
        && let Ok(canonical) = fs::canonicalize(manifest_dir)
    {
        let repo = canonical.join(".env");
        return Ok(active_dotenv_path().unwrap_or(repo));
    }
    let dir = crate::runtime::resolve_qa_data_subdir("secrets")?;
    fs::create_dir_all(&dir).map_err(|err| format!("failed creating secrets directory: {err}"))?;
    Ok(dir.join(".env"))
}

pub fn active_dotenv_path() -> Option<PathBuf> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_env = manifest_dir.join(".env");
    if crate::runtime::installed_root().is_none() && repo_env.is_file() {
        return Some(repo_env);
    }
    let user_env = crate::runtime::resolve_qa_data_subdir("secrets")
        .ok()?
        .join(".env");
    user_env.is_file().then_some(user_env)
}

pub(crate) fn save_repo_dotenv_secret(name: &str, secret: &str) -> Result<(), String> {
    save_dotenv_secret(&default_repo_dotenv_path()?, name, secret)
}

fn save_dotenv_secret(path: &Path, name: &str, secret: &str) -> Result<(), String> {
    save_dotenv_values(path, &[(name, secret)])
}

pub(crate) fn save_studio_policy(provider: &str, allow: bool, classes: &str) -> Result<(), String> {
    let path = default_repo_dotenv_path()?;
    save_dotenv_values(
        &path,
        &[
            ("QA_AI_PROVIDER", provider),
            ("QA_AI_ALLOW_CLOUD", if allow { "true" } else { "false" }),
            ("QA_AI_ALLOWED_DATA_CLASSES", classes),
        ],
    )
}

fn save_dotenv_values(path: &Path, values: &[(&str, &str)]) -> Result<(), String> {
    static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = WRITE_LOCK
        .lock()
        .map_err(|_| "Could not lock local API key settings.")?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() || metadata.file_type().is_symlink() => {
            return Err("The local .env must be a regular file.".into());
        }
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err("Could not inspect the local .env file.".into()),
    }
    let original = read_bounded_dotenv_file(path)?.unwrap_or_default();
    let mut updated = original;
    for (name, value) in values {
        updated = replace_dotenv_secret(&updated, name, value)?;
    }
    crate::cli::write_atomic_bytes(path, updated.as_bytes())
}

fn replace_dotenv_secret(original: &str, name: &str, secret: &str) -> Result<String, String> {
    let secret = secret.trim();
    if secret.is_empty() || secret.len() > 2_048 {
        return Err("Enter a nonempty API key of up to 2,048 characters.".into());
    }
    if !secret.bytes().all(|byte| {
        byte.is_ascii_alphanumeric()
            || b"-_.~+/=".contains(&byte)
            || (name == "QA_AI_ALLOWED_DATA_CLASSES" && byte == b',')
    }) {
        return Err("The API key contains an invalid character.".into());
    }
    parse_dotenv_str(original)?;
    let source = original.trim_start_matches('\u{feff}');
    let mut updated = original[..original.len() - source.len()].to_owned();
    let line_end = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let assignment = format!("{name}=\"{secret}\"{line_end}");
    let mut replaced = false;
    for line in source.split_inclusive('\n') {
        let entry = line.trim_start();
        let entry = entry.strip_prefix("export ").unwrap_or(entry);
        if entry
            .split_once('=')
            .is_some_and(|(key, _)| key.trim() == name)
        {
            if !replaced {
                updated.push_str(&assignment);
                replaced = true;
            }
        } else {
            updated.push_str(line);
        }
    }
    if !replaced {
        if !source.is_empty() && !source.ends_with('\n') {
            updated.push_str(line_end);
        }
        updated.push_str(&assignment);
    }
    parse_dotenv_str(&updated)?;
    Ok(updated)
}

#[cfg(test)]
#[test]
fn provider_key_update_preserves_other_dotenv_entries() {
    let original = "\u{feff}# Local config\r\nexport OPENCODE_API_KEY=prior\r\nOTHER=unchanged\r\nOPENCODE_API_KEY=duplicate\r\n";
    let updated = replace_dotenv_secret(original, "OPENCODE_API_KEY", "synthetic-key").unwrap();
    assert_eq!(
        updated,
        "\u{feff}# Local config\r\nOPENCODE_API_KEY=\"synthetic-key\"\r\nOTHER=unchanged\r\n"
    );
    assert_eq!(
        parse_dotenv_str(&updated).unwrap()["OPENCODE_API_KEY"],
        "synthetic-key"
    );
    assert_eq!(
        replace_dotenv_secret("OTHER=keep", "OPENAI_API_KEY", "synthetic").unwrap(),
        "OTHER=keep\nOPENAI_API_KEY=\"synthetic\"\n"
    );
    assert!(replace_dotenv_secret(original, "OPENCODE_API_KEY", "fake\nOTHER=changed").is_err());
    let temporary =
        crate::gitops::clone::DisposableCloneDir::create(None).expect("temporary config directory");
    let dotenv = temporary.path().join(".env");
    fs::write(&dotenv, original).unwrap();
    save_dotenv_secret(&dotenv, "OPENCODE_API_KEY", "synthetic-key").unwrap();
    assert_eq!(fs::read_to_string(&dotenv).unwrap(), updated);
    assert!(save_dotenv_secret(&dotenv, "OPENCODE_API_KEY", "fake\nOTHER=changed").is_err());
    assert_eq!(fs::read_to_string(&dotenv).unwrap(), updated);
}

pub(crate) fn repo_dotenv_value(key: &str) -> Option<String> {
    let path = default_repo_dotenv_path().ok()?;
    let raw = read_bounded_dotenv_file(&path).ok()??;
    parse_dotenv_str(&raw).ok()?.remove(key)
}

impl AiConfig {
    /// Loads AI configuration from optional `.env` file + current process environment.
    pub fn load(dotenv_override: Option<&Path>, run_mode: AiRunMode) -> Result<Self, String> {
        let dotenv_path = match dotenv_override {
            Some(p) => p.to_path_buf(),
            None => default_repo_dotenv_path()?,
        };
        let mut merged = match read_bounded_dotenv_file(&dotenv_path)? {
            Some(raw) => parse_dotenv_str(&raw)?,
            None => HashMap::new(),
        };

        for key in [
            "GEMINI_API_KEY",
            "QA_AI_PROVIDER",
            "QA_GEMINI_KEY_ENV",
            "QA_GEMINI_MODEL",
            "QA_GEMINI_API_BASE",
            "QA_AI_MODE",
            "QA_AI_ALLOW_CLOUD",
            "QA_AI_ALLOWED_PROVIDERS",
            "QA_AI_ALLOWED_DATA_CLASSES",
            "QA_AI_FALLBACK",
            "QA_AI_ALLOW_REDACTED_CROPS",
            "QA_AI_MAX_CALLS",
            "QA_AI_MAX_INPUT_TOKENS",
            "QA_AI_MAX_OUTPUT_TOKENS",
            "QA_AI_MAX_ESTIMATED_USD",
            "QA_AI_TIMEOUT_SECONDS",
            "QA_AI_MAX_RETRIES",
        ] {
            if let Ok(val) = std::env::var(key) {
                merged.insert(key.to_string(), val);
            }
        }

        Self::from_env_map(&merged, run_mode)
    }

    pub fn from_env_map(
        map: &HashMap<String, String>,
        run_mode: AiRunMode,
    ) -> Result<Self, String> {
        let mode = match run_mode {
            AiRunMode::Disabled => AiMode::Disabled,
            AiRunMode::Configured => match map
                .get("QA_AI_MODE")
                .map(|s| s.trim().to_ascii_lowercase())
            {
                None => AiMode::Disabled,
                Some(ref m) if m.is_empty() || m == "disabled" => AiMode::Disabled,
                Some(ref m) if m == "advisory" => AiMode::Advisory,
                Some(_) => {
                    return Err("invalid QA_AI_MODE: expected 'disabled' or 'advisory'".to_string());
                }
            },
        };

        let provider = non_empty_or(map, "QA_AI_PROVIDER", APPROVED_AI_PROVIDER);
        let key_env = non_empty_or(map, "QA_GEMINI_KEY_ENV", APPROVED_GEMINI_KEY_ENV);
        let model =
            current_gemini_model(&non_empty_or(map, "QA_GEMINI_MODEL", DEFAULT_GEMINI_MODEL))
                .to_owned();
        let resolved_api_key = map
            .get(&key_env)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let explicit_api_base = map
            .get("QA_GEMINI_API_BASE")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        let api_base = match explicit_api_base {
            Some(base)
                if !(base.trim_end_matches('/') == DEFAULT_GEMINI_API_BASE
                    && resolved_api_key
                        .as_deref()
                        .is_some_and(|k| k.starts_with("AQ."))) =>
            {
                base.to_string()
            }
            _ if resolved_api_key
                .as_deref()
                .is_some_and(|k| k.starts_with("AQ.")) =>
            {
                DEFAULT_VERTEX_EXPRESS_API_BASE.to_string()
            }
            _ => DEFAULT_GEMINI_API_BASE.to_string(),
        };
        let allow_cloud = parse_bool_opt(map, "QA_AI_ALLOW_CLOUD", false)?;
        let allow_redacted_crops = parse_bool_opt(map, "QA_AI_ALLOW_REDACTED_CROPS", false)?;
        let fallback = non_empty_or(map, "QA_AI_FALLBACK", "disabled");

        let allowed_providers =
            parse_csv_or(map, "QA_AI_ALLOWED_PROVIDERS", &[APPROVED_AI_PROVIDER]);
        let allowed_data_classes = parse_csv_or(map, "QA_AI_ALLOWED_DATA_CLASSES", &["synthetic"]);

        let def_budget = AiBudget::default();
        let max_calls = parse_u32_opt(map, "QA_AI_MAX_CALLS", def_budget.max_calls)?;
        let max_input_tokens =
            parse_u64_opt(map, "QA_AI_MAX_INPUT_TOKENS", def_budget.max_input_tokens)?;
        let max_output_tokens =
            parse_u64_opt(map, "QA_AI_MAX_OUTPUT_TOKENS", def_budget.max_output_tokens)?;
        let max_estimated_usd =
            parse_f64_opt(map, "QA_AI_MAX_ESTIMATED_USD", def_budget.max_estimated_usd)?;
        let timeout_seconds =
            parse_u64_opt(map, "QA_AI_TIMEOUT_SECONDS", def_budget.timeout_seconds)?;
        let max_retries = parse_u32_opt(map, "QA_AI_MAX_RETRIES", def_budget.max_retries)?;

        if timeout_seconds == 0 || timeout_seconds > 120 {
            return Err("QA_AI_TIMEOUT_SECONDS must be between 1 and 120".to_string());
        }
        if max_retries > 2 {
            return Err("QA_AI_MAX_RETRIES must be at most 2".to_string());
        }

        Ok(Self {
            mode,
            provider,
            key_env,
            model,
            api_base,
            allow_cloud,
            allowed_providers,
            allowed_data_classes,
            fallback,
            allow_redacted_crops,
            budget: AiBudget {
                max_calls,
                max_input_tokens,
                max_output_tokens,
                max_estimated_usd,
                timeout_seconds,
                max_retries,
            },
            resolved_api_key,
        })
    }
}

fn non_empty_or(map: &HashMap<String, String>, key: &str, default: &str) -> String {
    map.get(key)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or(default)
        .to_string()
}

fn parse_csv_or(map: &HashMap<String, String>, key: &str, defaults: &[&str]) -> Vec<String> {
    match map.get(key) {
        Some(raw) if !raw.trim().is_empty() => raw
            .split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect(),
        _ => defaults.iter().map(|s| (*s).to_string()).collect(),
    }
}

fn parse_bool_opt(map: &HashMap<String, String>, key: &str, default: bool) -> Result<bool, String> {
    let Some(raw) = map.get(key) else {
        return Ok(default);
    };
    match raw.trim().to_ascii_lowercase().as_str() {
        "" => Ok(default),
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(format!("invalid boolean for {key}; expected true or false")),
    }
}

fn parse_u32_opt(map: &HashMap<String, String>, key: &str, default: u32) -> Result<u32, String> {
    match map.get(key).map(|s| s.trim()).filter(|s| !s.is_empty()) {
        None => Ok(default),
        Some(v) => v
            .parse::<u32>()
            .map_err(|_| format!("invalid integer for {key}")),
    }
}

fn parse_u64_opt(map: &HashMap<String, String>, key: &str, default: u64) -> Result<u64, String> {
    match map.get(key).map(|s| s.trim()).filter(|s| !s.is_empty()) {
        None => Ok(default),
        Some(v) => v
            .parse::<u64>()
            .map_err(|_| format!("invalid integer for {key}")),
    }
}

fn parse_f64_opt(map: &HashMap<String, String>, key: &str, default: f64) -> Result<f64, String> {
    match map.get(key).map(|s| s.trim()).filter(|s| !s.is_empty()) {
        None => Ok(default),
        Some(v) => {
            let parsed = v
                .parse::<f64>()
                .map_err(|_| format!("invalid number for {key}"))?;
            if !parsed.is_finite() || parsed < 0.0 {
                return Err(format!("{key} must be a non-negative finite number"));
            }
            Ok(parsed)
        }
    }
}

pub(super) fn validate_model_id(model: &str) -> Result<(), String> {
    if model.is_empty() || model.len() > 96 {
        return Err("Gemini model ID must be 1..=96 characters".to_string());
    }
    if !model
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err("Gemini model ID contains disallowed characters".to_string());
    }
    Ok(())
}

pub(super) fn validate_api_endpoint(api_base: &str) -> Result<ValidatedEndpoint, String> {
    let trimmed = api_base.trim().trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("http://127.0.0.1:") {
        let (port_str, tail) = match rest.split_once('/') {
            Some((p, t)) => (p, format!("/{t}")),
            None => (rest, String::new()),
        };
        if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
            return Err("invalid loopback mock port in QA_GEMINI_API_BASE".to_string());
        }
        let port: u16 = port_str
            .parse()
            .map_err(|_| "invalid loopback mock port in QA_GEMINI_API_BASE".to_string())?;
        if port == 0 {
            return Err("loopback mock port in QA_GEMINI_API_BASE must be > 0".to_string());
        }
        let addr: SocketAddr = format!("127.0.0.1:{port}")
            .parse()
            .map_err(|e| format!("invalid loopback address: {e}"))?;
        return Ok(ValidatedEndpoint::LoopbackHttp {
            addr,
            host_header: format!("127.0.0.1:{port}"),
            base_path: tail,
        });
    }

    if let Some(rest) = trimmed.strip_prefix("https://generativelanguage.googleapis.com") {
        if !rest.is_empty() && !rest.starts_with('/') {
            return Err(
                "rejected unapproved HTTPS host; only generativelanguage.googleapis.com is allowed"
                    .to_string(),
            );
        }
        let base_path = if rest.is_empty() {
            "/v1beta".to_string()
        } else {
            rest.to_string()
        };
        return Ok(ValidatedEndpoint::GeminiCloudHttps {
            host: "generativelanguage.googleapis.com".to_string(),
            port: 443,
            base_path,
        });
    }

    if let Some(rest) = trimmed.strip_prefix("https://aiplatform.googleapis.com") {
        let valid_vertex_path = rest == "/v1/publishers/google"
            || rest == "/v1beta1/publishers/google"
            || rest.starts_with("/v1/publishers/google/")
            || rest.starts_with("/v1beta1/publishers/google/");
        if !valid_vertex_path {
            return Err(
                "rejected unapproved Vertex AI path; only /v1/publishers/google or /v1beta1/publishers/google is allowed"
                    .to_string(),
            );
        }
        return Ok(ValidatedEndpoint::GeminiCloudHttps {
            host: "aiplatform.googleapis.com".to_string(),
            port: 443,
            base_path: rest.to_string(),
        });
    }

    Err(
        "rejected QA_GEMINI_API_BASE: only https://generativelanguage.googleapis.com/..., https://aiplatform.googleapis.com/v1/publishers/google, or loopback http://127.0.0.1:<port>/... is permitted"
            .to_string(),
    )
}

pub(crate) fn scrub_secret(msg: &str, secret: Option<&str>) -> String {
    match secret {
        Some(s) if !s.is_empty() => msg.replace(s, "[REDACTED_KEY]"),
        _ => msg.to_string(),
    }
}
