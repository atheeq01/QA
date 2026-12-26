use crate::ai::scrub_secret;
use crate::ai::transport::{
    HttpEndpoint, HttpTransportError, get_https_json, post_json_with_progress,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct StudioProviderOverride {
    pub provider: ProviderKind,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub allow_cloud: bool,
}

static STUDIO_PROVIDER_OVERRIDE: OnceLock<RwLock<Option<StudioProviderOverride>>> = OnceLock::new();

pub fn set_studio_provider_override(
    provider: ProviderKind,
    model: Option<String>,
    reasoning: Option<String>,
    allow_cloud: bool,
) {
    let lock = STUDIO_PROVIDER_OVERRIDE.get_or_init(|| RwLock::new(None));
    if let Ok(mut guard) = lock.write() {
        *guard = Some(StudioProviderOverride {
            provider,
            model,
            reasoning,
            allow_cloud,
        });
    }
}

fn current_studio_override() -> Option<StudioProviderOverride> {
    let lock = STUDIO_PROVIDER_OVERRIDE.get_or_init(|| RwLock::new(None));
    lock.read().ok().and_then(|g| g.clone())
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Gemini,
    OpenAi,
    Anthropic,
    Nvidia,
    #[serde(rename = "opencode")]
    OpenCode,
    #[serde(rename = "opencode_go")]
    OpenCodeGo,
    #[default]
    AgyAcp,
    CodexAcp,
    GeminiAcp,
    AcpAgent,
    #[cfg(test)]
    Ollama,
    LocalModel,
}

impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gemini => "gemini",
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::Nvidia => "nvidia",
            Self::OpenCode => "opencode",
            Self::OpenCodeGo => "opencode_go",
            Self::AgyAcp => "agy_acp",
            Self::CodexAcp => "codex_acp",
            Self::GeminiAcp => "gemini_acp",
            Self::AcpAgent => "acp",
            #[cfg(test)]
            Self::Ollama => "ollama",
            Self::LocalModel => "local_models",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "gemini" => Ok(Self::Gemini),
            "openai" | "gpt" => Ok(Self::OpenAi),
            "anthropic" | "claude" => Ok(Self::Anthropic),
            "nvidia" | "nvidia_nim" | "nim" => Ok(Self::Nvidia),
            "opencode" | "opencode_zen" => Ok(Self::OpenCode),
            "opencode_go" | "opencode-go" => Ok(Self::OpenCodeGo),
            "agy_acp" | "agy-acp" | "agy" | "antigravity" => Ok(Self::AgyAcp),
            "codex_acp" | "codex-acp" => Ok(Self::CodexAcp),
            "gemini_acp" | "gemini-acp" => Ok(Self::GeminiAcp),
            "acp" | "acp_agent" | "acp-agent" | "compatible_agents" | "compatible-agents" => {
                Ok(Self::AcpAgent)
            }
            #[cfg(test)]
            "ollama" => Ok(Self::Ollama),
            #[cfg(test)]
            "local_models" | "local-models" | "local" | "local_openai" | "lmstudio" => {
                Ok(Self::LocalModel)
            }
            other => Err(format!(
                "unsupported provider '{other}'; expected opencode, opencode_go, agy_acp, codex_acp, gemini_acp, acp, openai, gemini, anthropic, or nvidia"
            )),
        }
    }

    pub fn is_local(self) -> bool {
        match self {
            Self::LocalModel => true,
            #[cfg(test)]
            Self::Ollama => true,
            _ => false,
        }
    }

    pub fn is_acp(self) -> bool {
        matches!(
            self,
            Self::AgyAcp | Self::CodexAcp | Self::GeminiAcp | Self::AcpAgent
        )
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Self::Gemini => crate::ai::DEFAULT_GEMINI_MODEL,
            Self::OpenAi => "gpt-4o-mini",
            Self::Anthropic => "claude-3-5-sonnet-latest",
            Self::Nvidia => "nvidia/nemotron-3.5-super-vl-120b-a12b",
            Self::OpenCode | Self::OpenCodeGo => "kimi-k3",
            Self::AgyAcp => "gemini-4-hydrogen-low",
            Self::CodexAcp | Self::GeminiAcp | Self::AcpAgent => "default",
            #[cfg(test)]
            Self::Ollama => "llama3.2",
            Self::LocalModel => "local-model",
        }
    }

    pub fn default_api_base(self) -> &'static str {
        match self {
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta",
            Self::OpenAi => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com/v1",
            Self::Nvidia => "https://integrate.api.nvidia.com/v1",
            Self::OpenCode => "https://opencode.ai/inference/openai/v1",
            Self::OpenCodeGo => "https://opencode.ai/inference/go/openai/v1",
            Self::AgyAcp => "acp://agy.exe",
            Self::AcpAgent => "acp://agent",
            Self::CodexAcp => "acp://codex-acp",
            Self::GeminiAcp => "acp://gemini",
            #[cfg(test)]
            Self::Ollama => "http://127.0.0.1:11434",
            Self::LocalModel => "http://127.0.0.1:1234/v1",
        }
    }

    pub fn default_key_env(self) -> Option<&'static str> {
        match self {
            Self::Gemini => Some("GEMINI_API_KEY"),
            Self::OpenAi => Some("OPENAI_API_KEY"),
            Self::Anthropic => Some("ANTHROPIC_API_KEY"),
            Self::Nvidia => Some("NVIDIA_API_KEY"),
            Self::OpenCode | Self::OpenCodeGo => Some("OPENCODE_API_KEY"),
            Self::AgyAcp | Self::CodexAcp | Self::GeminiAcp | Self::AcpAgent => None,
            #[cfg(test)]
            Self::Ollama => None,
            Self::LocalModel => None,
        }
    }

    fn is_allowed_cloud_host(self, host: &str) -> bool {
        match self {
            Self::Gemini => {
                host.eq_ignore_ascii_case("generativelanguage.googleapis.com")
                    || host.eq_ignore_ascii_case("aiplatform.googleapis.com")
            }
            Self::OpenAi => host.eq_ignore_ascii_case("api.openai.com"),
            Self::Anthropic => host.eq_ignore_ascii_case("api.anthropic.com"),
            Self::Nvidia => host.eq_ignore_ascii_case("integrate.api.nvidia.com"),
            Self::OpenCode | Self::OpenCodeGo => host.eq_ignore_ascii_case("opencode.ai"),
            Self::AgyAcp | Self::CodexAcp | Self::GeminiAcp | Self::AcpAgent => false,
            #[cfg(test)]
            Self::Ollama => false,
            Self::LocalModel => false,
        }
    }

    fn allowed_cloud_host_label(self) -> Option<&'static str> {
        match self {
            Self::Gemini => Some("generativelanguage.googleapis.com or aiplatform.googleapis.com"),
            Self::OpenAi => Some("api.openai.com"),
            Self::Anthropic => Some("api.anthropic.com"),
            Self::Nvidia => Some("integrate.api.nvidia.com"),
            Self::OpenCode | Self::OpenCodeGo => Some("opencode.ai"),
            Self::AgyAcp | Self::CodexAcp | Self::GeminiAcp | Self::AcpAgent => None,
            #[cfg(test)]
            Self::Ollama => None,
            Self::LocalModel => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
    #[serde(skip)]
    gemini_part: Option<Value>,
}

impl ToolCall {
    pub(crate) fn new(id: String, name: String, arguments: Value) -> Self {
        Self {
            id,
            name,
            arguments,
            gemini_part: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(skip)]
    pub(crate) image: Option<PromptImage>,
}

#[derive(Clone, PartialEq)]
pub(crate) struct PromptImage(pub(crate) String);

impl std::fmt::Debug for PromptImage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PromptImage(PNG)")
    }
}

impl ChatMessage {
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::User,
            content: content.into(),
            tool_call_id: None,
            tool_name: None,
            tool_calls: Vec::new(),
            image: None,
        }
    }

    pub fn assistant(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: ChatRole::Assistant,
            content: content.into(),
            tool_call_id: None,
            tool_name: None,
            tool_calls,
            image: None,
        }
    }

    pub fn tool_result(
        tool_call_id: impl Into<String>,
        tool_name: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            role: ChatRole::Tool,
            content: content.into(),
            tool_call_id: Some(tool_call_id.into()),
            tool_name: Some(tool_name.into()),
            tool_calls: Vec::new(),
            image: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    pub read_only: bool,
    pub requires_approval: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    #[serde(default)]
    pub reported: bool,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub reasoning_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderResponse {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub usage: TokenUsage,
    pub finish_reason: Option<String>,
}

#[derive(Clone)]
pub struct ProviderConfig {
    pub provider: ProviderKind,
    pub model: String,
    pub acp_reasoning: Option<String>,
    pub api_base: String,
    pub allow_cloud: bool,
    pub allowed_providers: Vec<String>,
    pub allowed_data_classes: Vec<String>,
    pub timeout_ms: u64,
    api_key: Option<String>,
}

impl fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("acp_reasoning", &self.acp_reasoning)
            .field("api_base", &self.api_base)
            .field("allow_cloud", &self.allow_cloud)
            .field("allowed_providers", &self.allowed_providers)
            .field("allowed_data_classes", &self.allowed_data_classes)
            .field("timeout_ms", &self.timeout_ms)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

impl ProviderConfig {
    pub fn key_configured(&self) -> bool {
        match self.provider {
            ProviderKind::AgyAcp => crate::agent::acp::resolve_agy_binary().is_some(),
            ProviderKind::AcpAgent | ProviderKind::CodexAcp | ProviderKind::GeminiAcp => {
                crate::agent::acp::resolve_acp_launch_spec(self.provider, &self.api_base).is_ok()
            }
            ProviderKind::LocalModel => true,
            _ => self
                .api_key
                .as_ref()
                .is_some_and(|key| !key.trim().is_empty()),
        }
    }

    pub fn with_test_endpoint(
        provider: ProviderKind,
        model: impl Into<String>,
        api_base: impl Into<String>,
        allow_cloud: bool,
        api_key: Option<String>,
    ) -> Self {
        Self {
            provider,
            model: model.into(),
            acp_reasoning: None,
            api_base: api_base.into(),
            allow_cloud,
            allowed_providers: vec![provider.as_str().to_string()],
            allowed_data_classes: vec!["synthetic".to_string()],
            timeout_ms: 10_000,
            api_key,
        }
    }

    pub fn from_env_and_dotenv(
        provider_override: Option<ProviderKind>,
        model_override: Option<&str>,
        dotenv_path: Option<&Path>,
    ) -> Result<Self, String> {
        let mut vars = HashMap::new();
        if let Some(path) = dotenv_path
            && path.is_file()
        {
            const MAX_DOTENV_BYTES: u64 = 64 * 1024;
            let file = std::fs::File::open(path)
                .map_err(|e| format!("failed reading dotenv '{}': {e}", path.display()))?;
            let mut buf = Vec::new();
            std::io::Read::read_to_end(
                &mut std::io::Read::take(file, MAX_DOTENV_BYTES + 1),
                &mut buf,
            )
            .map_err(|e| format!("failed reading dotenv '{}': {e}", path.display()))?;
            if buf.len() as u64 > MAX_DOTENV_BYTES {
                return Err(format!("dotenv '{}' exceeds 64 KiB limit", path.display()));
            }
            let raw = String::from_utf8(buf)
                .map_err(|e| format!("dotenv '{}' is not valid UTF-8: {e}", path.display()))?;
            vars.extend(crate::ai::parse_dotenv_str(&raw)?);
        }
        let get = |key: &str| -> Option<String> {
            std::env::var(key)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .or_else(|| vars.get(key).cloned().filter(|v| !v.trim().is_empty()))
        };

        let studio_override = if provider_override.is_none() {
            current_studio_override()
        } else {
            None
        };
        let provider = match provider_override {
            Some(p) => p,
            None => match &studio_override {
                Some(ov) => ov.provider,
                None => match get("QA_AI_PROVIDER") {
                    Some(raw)
                        if matches!(
                            raw.trim().to_ascii_lowercase().as_str(),
                            "agy_cli"
                                | "agy-cli"
                                | "ollama"
                                | "local_models"
                                | "local-models"
                                | "lmstudio"
                        ) =>
                    {
                        crate::studio_log::log(
                            "PROVIDER",
                            "migrated legacy QA_AI_PROVIDER to agy_acp",
                        );
                        ProviderKind::AgyAcp
                    }
                    Some(raw) => ProviderKind::parse(&raw)?,
                    None => ProviderKind::default(),
                },
            },
        };
        let model = model_override
            .map(str::to_string)
            .or_else(|| {
                studio_override
                    .as_ref()
                    .and_then(|ov| ov.model.clone())
                    .filter(|m| !m.trim().is_empty())
            })
            .or_else(|| {
                let key = match provider {
                    ProviderKind::Gemini => "QA_GEMINI_MODEL",
                    ProviderKind::OpenAi => "QA_OPENAI_MODEL",
                    ProviderKind::Anthropic => "QA_ANTHROPIC_MODEL",
                    ProviderKind::Nvidia => "QA_NVIDIA_MODEL",
                    ProviderKind::OpenCode => "QA_OPENCODE_MODEL",
                    ProviderKind::OpenCodeGo => "QA_OPENCODE_GO_MODEL",
                    ProviderKind::AgyAcp => "QA_AGY_MODEL",
                    ProviderKind::AcpAgent => "QA_ACP_MODEL",
                    ProviderKind::CodexAcp => "QA_CODEX_ACP_MODEL",
                    ProviderKind::GeminiAcp => "QA_GEMINI_ACP_MODEL",
                    #[cfg(test)]
                    ProviderKind::Ollama => "QA_OLLAMA_MODEL",
                    ProviderKind::LocalModel => "QA_LOCAL_MODEL",
                };
                get(key)
            })
            .unwrap_or_else(|| provider.default_model().to_string());
        let model = if provider == ProviderKind::Gemini {
            crate::ai::current_gemini_model(&model).to_owned()
        } else {
            model
        };
        let api_key = provider.default_key_env().and_then(get);
        let api_base = {
            let key = match provider {
                ProviderKind::Gemini => "QA_GEMINI_API_BASE",
                ProviderKind::OpenAi => "QA_OPENAI_API_BASE",
                ProviderKind::Anthropic => "QA_ANTHROPIC_API_BASE",
                ProviderKind::Nvidia => "QA_NVIDIA_API_BASE",
                ProviderKind::OpenCode | ProviderKind::OpenCodeGo => "",
                ProviderKind::AgyAcp => "QA_AGY_API_BASE",
                ProviderKind::AcpAgent => "QA_ACP_API_BASE",
                ProviderKind::CodexAcp => "QA_CODEX_ACP_API_BASE",
                ProviderKind::GeminiAcp => "QA_GEMINI_ACP_API_BASE",
                #[cfg(test)]
                ProviderKind::Ollama => "QA_OLLAMA_API_BASE",
                ProviderKind::LocalModel => "QA_LOCAL_API_BASE",
            };
            let explicit = if matches!(provider, ProviderKind::OpenCode | ProviderKind::OpenCodeGo)
            {
                None
            } else {
                get(key)
            };
            if provider == ProviderKind::Gemini
                && api_key.as_deref().is_some_and(|k| k.starts_with("AQ."))
                && explicit
                    .as_deref()
                    .is_none_or(|b| b.trim_end_matches('/') == crate::ai::DEFAULT_GEMINI_API_BASE)
            {
                crate::ai::DEFAULT_VERTEX_EXPRESS_API_BASE.to_string()
            } else {
                explicit.unwrap_or_else(|| provider.default_api_base().to_string())
            }
        };
        let allow_cloud = studio_override
            .as_ref()
            .map(|ov| ov.allow_cloud)
            .unwrap_or_else(|| {
                get("QA_AI_ALLOW_CLOUD")
                    .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
                    .unwrap_or(false)
            });
        let allowed_providers: Vec<String> = get("QA_AI_ALLOWED_PROVIDERS")
            .map(|v| {
                v.split(',')
                    .map(|s| match s.trim().to_ascii_lowercase().as_str() {
                        "agy_cli" | "agy-cli" => "agy_acp".to_string(),
                        other => other.to_string(),
                    })
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_else(|| {
                vec![
                    "agy_acp".to_string(),
                    "codex_acp".to_string(),
                    "gemini_acp".to_string(),
                    "acp".to_string(),
                    "gemini".to_string(),
                    "opencode".to_string(),
                    "opencode_go".to_string(),
                ]
            });
        let allowed_data_classes = get("QA_AI_ALLOWED_DATA_CLASSES")
            .map(|v| {
                v.split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_else(|| vec!["synthetic".to_string()]);
        let timeout_ms = get("QA_AI_TIMEOUT_SECONDS")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(60)
            .saturating_mul(1000)
            .clamp(1_000, 120_000);

        let acp_reasoning = studio_override
            .as_ref()
            .and_then(|settings| settings.reasoning.clone())
            .filter(|_| provider.is_acp());
        Ok(Self {
            provider,
            model,
            acp_reasoning,
            api_base,
            allow_cloud,
            allowed_providers,
            allowed_data_classes,
            timeout_ms,
            api_key,
        })
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct OpenCodeModel {
    pub id: String,
    pub name: String,
}

/// Saves the selected API provider's credential in the local configuration.
pub fn save_provider_api_key(provider: ProviderKind, api_key: &str) -> Result<(), String> {
    let name = provider
        .default_key_env()
        .ok_or("This provider manages its own sign-in.")?;
    if std::env::var(name).is_ok_and(|value| !value.trim().is_empty()) {
        return Err(format!(
            "{name} is set by the launch environment. Update it there and restart Studio. No local key was changed."
        ));
    }
    crate::ai::save_repo_dotenv_secret(name, api_key)
}

pub const STUDIO_CONTEXT_CLASSES: &[&str] = &[
    "conversation",
    "qa_prompt",
    "qa_source",
    "qa_runtime",
    crate::workspace::privacy::GIT_DIFF_DATA_CLASS,
    crate::workspace::privacy::DATABASE_EVIDENCE_DATA_CLASS,
    "qa_logs",
    "qa_screenshot",
];

pub(crate) fn configured_local_conversation(
    dotenv: Option<&Path>,
) -> Result<Option<ProviderConfig>, String> {
    let file = if let Some(dotenv) = dotenv.filter(|path| path.is_file()) {
        crate::ai::parse_dotenv_str(
            &std::fs::read_to_string(dotenv)
                .map_err(|_| "Could not read local model configuration.")?,
        )?
    } else {
        HashMap::new()
    };
    let model = std::env::var("QA_CONVERSATION_LOCAL_MODEL")
        .ok()
        .or_else(|| file.get("QA_CONVERSATION_LOCAL_MODEL").cloned());
    let Some(model) = model.filter(|model| !model.trim().is_empty()) else {
        return Ok(None);
    };
    let config = ProviderConfig::from_env_and_dotenv(
        Some(ProviderKind::LocalModel),
        Some(model.trim()),
        dotenv,
    )?;
    MultiProviderClient::new(config.clone()).resolve_endpoint("/chat/completions")?;
    Ok(Some(config))
}

pub fn save_context_permissions(
    config: &ProviderConfig,
    selected: &[String],
) -> Result<(), String> {
    if selected
        .iter()
        .any(|class| !STUDIO_CONTEXT_CLASSES.contains(&class.as_str()))
    {
        return Err("Unknown model context permission.".into());
    }
    if std::env::var("QA_AI_ALLOWED_DATA_CLASSES").is_ok_and(|value| !value.trim().is_empty()) {
        let effective: std::collections::BTreeSet<_> = config
            .allowed_data_classes
            .iter()
            .map(String::as_str)
            .filter(|class| STUDIO_CONTEXT_CLASSES.contains(class))
            .collect();
        if effective == selected.iter().map(String::as_str).collect() {
            return Ok(());
        }
        return Err("Cloud data permissions are managed by the launch environment. Edit QA_AI_ALLOWED_DATA_CLASSES there and restart Studio.".into());
    }
    let mut classes: std::collections::BTreeSet<_> = config
        .allowed_data_classes
        .iter()
        .map(String::as_str)
        .filter(|class| !STUDIO_CONTEXT_CLASSES.contains(class))
        .collect();
    classes.extend(selected.iter().map(String::as_str));
    if classes.is_empty() {
        // An explicit empty configuration must not be interpreted as the discovery default.
        classes.insert("none");
    }
    crate::ai::save_studio_policy(
        config.provider.as_str(),
        config.allow_cloud,
        &classes.into_iter().collect::<Vec<_>>().join(","),
    )
}

/// Lists OpenCode models that use the chat completions protocol supported in Studio.
pub fn discover_opencode_models(
    provider: ProviderKind,
    dotenv: Option<&Path>,
) -> Result<Vec<OpenCodeModel>, String> {
    let path = match provider {
        ProviderKind::OpenCode => "/inference/v1/models",
        ProviderKind::OpenCodeGo => "/inference/go/v1/models",
        _ => return Err("Choose OpenCode or OpenCode Go to load models.".into()),
    };
    let config = ProviderConfig::from_env_and_dotenv(Some(provider), None, dotenv)?;
    if !config.allow_cloud {
        return Err("Cloud AI egress is disabled (set QA_AI_ALLOW_CLOUD=true).".into());
    }
    if !config
        .allowed_providers
        .iter()
        .any(|p| p.eq_ignore_ascii_case(provider.as_str()))
    {
        return Err(format!(
            "Provider '{}' is not in QA_AI_ALLOWED_PROVIDERS.",
            provider.as_str()
        ));
    }
    let key = config
        .api_key
        .as_deref()
        .filter(|key| !key.trim().is_empty());
    if key.is_some_and(|key| key.chars().any(char::is_control)) {
        return Err("OPENCODE_API_KEY contains invalid characters.".into());
    }
    let authorization = key.map(|key| format!("Bearer {}", key.trim()));
    let headers: Vec<_> = authorization
        .as_deref()
        .map(|value| ("Authorization", value))
        .into_iter()
        .collect();
    let (status, body) = get_https_json("opencode.ai", path, &headers, Duration::from_secs(15))
        .map_err(|_| "Could not reach the OpenCode model catalog.")?;
    match status {
        200 => parse_opencode_models(&body, provider == ProviderKind::OpenCodeGo),
        401 => Err(
            "OpenCode rejected OPENCODE_API_KEY. Check the key in your local environment.".into(),
        ),
        403 => Err("The OpenCode key needs permission to read models.".into()),
        _ => Err(format!("OpenCode model discovery returned HTTP {status}.")),
    }
}

fn parse_opencode_models(body: &str, go: bool) -> Result<Vec<OpenCodeModel>, String> {
    let catalog: Value =
        serde_json::from_str(body).map_err(|_| "Invalid OpenCode model catalog.")?;
    let entries = catalog["data"]
        .as_array()
        .ok_or("Invalid OpenCode model catalog.")?;
    let mut models = std::collections::BTreeMap::new();
    for entry in entries {
        let Some(id) = entry["id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control))
        else {
            continue;
        };
        if entry["type"].as_str() != Some("chat")
            || (!go && (!entry["api"]["chat-completions"].is_object() || id.ends_with("-free")))
        {
            continue;
        }
        let name = entry["name"]
            .as_str()
            .filter(|name| {
                !name.trim().is_empty() && name.len() <= 160 && !name.chars().any(char::is_control)
            })
            .unwrap_or(id);
        models
            .entry(id.to_owned())
            .or_insert_with(|| name.to_owned());
    }
    if models.is_empty() {
        return Err("OpenCode returned no compatible chat models for this catalog.".into());
    }
    Ok(models
        .into_iter()
        .map(|(id, name)| OpenCodeModel { id, name })
        .collect())
}

#[cfg(test)]
#[test]
fn opencode_catalog_lists_compatible_chat_models() {
    let catalog = json!({"data": [
        {"id":"kimi-k2.6","name":"Kimi K2.6","type":"chat","api":{"chat-completions":{}}},
        {"id":"responses-only","type":"chat","api":{"responses":{}}},
        {"id":"demo-free","type":"chat","api":{"chat-completions":{}}},
        {"id":"embedding","type":"embedding","api":{"embeddings":{}}}
    ]});
    let models = parse_opencode_models(&catalog.to_string(), false).unwrap();
    assert_eq!(
        models,
        vec![OpenCodeModel {
            id: "kimi-k2.6".into(),
            name: "Kimi K2.6".into()
        }]
    );
    assert_eq!(
        parse_opencode_models(&catalog.to_string(), true)
            .unwrap()
            .len(),
        3
    );
    assert!(parse_opencode_models("{}", true).is_err());
}

/// Normalizes one chat completion for the agent loop.
///
/// A response may contain text, tool calls, or both. Each returned tool call
/// must carry a name, an ID that can correlate its result, and JSON arguments.
/// Return an error when the completion cannot be obtained or decoded.
pub trait ProviderAdapter: Send + Sync {
    fn allows_data_class(&self, _data_class: &str) -> bool {
        false
    }

    fn complete(
        &self,
        system_prompt: &str,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        data_class: &str,
    ) -> Result<ProviderResponse, String>;
}

pub(crate) const REPORT_EMBEDDING_MODEL: &str = "gemini-embedding-001";
pub(crate) const REPORT_EMBEDDING_DIMENSIONS: usize = 768;

pub struct MultiProviderClient {
    config: ProviderConfig,
    attach_acp_mcp: bool,
    opencode_session: std::sync::OnceLock<String>,
}

impl MultiProviderClient {
    pub fn new(config: ProviderConfig) -> Self {
        Self {
            config,
            attach_acp_mcp: true,
            opencode_session: std::sync::OnceLock::new(),
        }
    }

    pub(crate) fn without_acp_mcp(mut self) -> Self {
        self.attach_acp_mcp = false;
        self
    }

    pub(crate) fn enforce_policy(&self, data_class: &str) -> Result<(), String> {
        if !self.config.provider.is_local() {
            if data_class == "project" {
                return Err("Raw project tools are unavailable to cloud providers.".into());
            }
            if !self.config.allow_cloud {
                return Err(format!(
                    "cloud egress denied for provider '{}' (set QA_AI_ALLOW_CLOUD=true)",
                    self.config.provider.as_str()
                ));
            }
            if !self
                .config
                .allowed_providers
                .iter()
                .any(|p| p.eq_ignore_ascii_case(self.config.provider.as_str()))
            {
                return Err(format!(
                    "provider '{}' is not in QA_AI_ALLOWED_PROVIDERS",
                    self.config.provider.as_str()
                ));
            }
            if !self
                .config
                .allowed_data_classes
                .iter()
                .any(|c| c.eq_ignore_ascii_case(data_class))
            {
                return Err(format!(
                    "data class '{data_class}' is not permitted for cloud egress"
                ));
            }
            if self.config.provider.default_key_env().is_some()
                && self
                    .config
                    .api_key
                    .as_deref()
                    .is_none_or(|k| k.trim().is_empty())
            {
                return Err(format!(
                    "missing API key for cloud provider '{}'",
                    self.config.provider.as_str()
                ));
            }
        }
        Ok(())
    }

    fn resolve_endpoint(&self, suffix_path: &str) -> Result<HttpEndpoint, String> {
        let base = self.config.api_base.trim().trim_end_matches('/');
        if matches!(
            self.config.provider,
            ProviderKind::OpenCode | ProviderKind::OpenCodeGo
        ) && base != self.config.provider.default_api_base()
        {
            return Err("OpenCode requires the official HTTPS inference endpoint.".into());
        }
        if let Some(rest) = base.strip_prefix("http://") {
            let (host_port, base_path) = match rest.find('/') {
                Some(idx) => (&rest[..idx], &rest[idx..]),
                None => (rest, ""),
            };
            let normalized = host_port
                .strip_prefix("localhost:")
                .map(|p| format!("127.0.0.1:{p}"))
                .unwrap_or_else(|| host_port.to_string());
            let addr: SocketAddr = normalized
                .parse()
                .map_err(|_| format!("rejected non-loopback HTTP endpoint '{base}'"))?;
            if !addr.ip().is_loopback() {
                return Err(format!(
                    "rejected non-loopback HTTP endpoint '{base}'; only 127.0.0.1/localhost is allowed"
                ));
            }
            return Ok(HttpEndpoint::LoopbackHttp {
                addr,
                host_header: host_port.to_string(),
                path: format!("{base_path}{suffix_path}"),
            });
        }

        if self.config.provider.is_local() {
            return Err("Local model providers require an HTTP loopback endpoint.".into());
        }

        let Some(rest) = base.strip_prefix("https://") else {
            return Err(format!("unsupported api_base scheme '{base}'"));
        };
        let (host_port, base_path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, ""),
        };
        let (host, port) = match host_port.rsplit_once(':') {
            Some((h, p)) => (
                h,
                p.parse::<u16>()
                    .map_err(|_| format!("invalid port in api_base '{base}'"))?,
            ),
            None => (host_port, 443),
        };
        let expected_host = self
            .config
            .provider
            .allowed_cloud_host_label()
            .ok_or("missing cloud host allowlist")?;
        if !self.config.provider.is_allowed_cloud_host(host) {
            return Err(format!(
                "rejected api_base host '{host}'; expected '{expected_host}'"
            ));
        }
        if self.config.provider == ProviderKind::Gemini
            && host.eq_ignore_ascii_case("aiplatform.googleapis.com")
            && !(base_path == "/v1/publishers/google"
                || base_path == "/v1beta1/publishers/google"
                || base_path.starts_with("/v1/publishers/google/")
                || base_path.starts_with("/v1beta1/publishers/google/"))
        {
            return Err(
                "rejected Vertex AI api_base path; expected /v1/publishers/google or /v1beta1/publishers/google"
                    .into(),
            );
        }
        Ok(HttpEndpoint::Https {
            host: host.to_string(),
            port,
            path: format!("{base_path}{suffix_path}"),
        })
    }
}

impl ProviderAdapter for MultiProviderClient {
    fn allows_data_class(&self, data_class: &str) -> bool {
        self.enforce_policy(data_class).is_ok()
    }

    fn complete(
        &self,
        system_prompt: &str,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        data_class: &str,
    ) -> Result<ProviderResponse, String> {
        self.complete_with_progress(system_prompt, messages, tools, data_class, None)
    }
}

impl MultiProviderClient {
    pub fn complete_with_progress(
        &self,
        system_prompt: &str,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        data_class: &str,
        progress: Option<&crate::run_progress::RunProgress>,
    ) -> Result<ProviderResponse, String> {
        let started = std::time::Instant::now();
        crate::studio_log::log(
            "MODEL",
            format!(
                "request provider={} model={} endpoint={} data_class={} messages={} tools={}",
                self.config.provider.as_str(),
                self.config.model,
                self.config.api_base,
                data_class,
                messages.len(),
                tools.len()
            ),
        );
        let result = self.complete_inner(system_prompt, messages, tools, data_class, progress);
        let elapsed_ms = started.elapsed().as_millis();
        match &result {
            Ok(resp) => crate::studio_log::log(
                "MODEL",
                format!(
                    "response provider={} model={} elapsed={}ms in={} out={} reasoning={} tool_calls={} finish={}",
                    self.config.provider.as_str(),
                    self.config.model,
                    elapsed_ms,
                    resp.usage.input_tokens,
                    resp.usage.output_tokens,
                    resp.usage.reasoning_tokens,
                    resp.tool_calls.len(),
                    resp.finish_reason.as_deref().unwrap_or("none")
                ),
            ),
            Err(_) => crate::studio_log::log(
                "MODEL",
                format!(
                    "error provider={} model={} elapsed={}ms",
                    self.config.provider.as_str(),
                    self.config.model,
                    elapsed_ms
                ),
            ),
        }
        result
    }
}

impl MultiProviderClient {
    fn complete_inner(
        &self,
        system_prompt: &str,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        data_class: &str,
        progress: Option<&crate::run_progress::RunProgress>,
    ) -> Result<ProviderResponse, String> {
        self.enforce_policy(data_class)?;
        let history = correlated(
            messages,
            !matches!(
                self.config.provider,
                ProviderKind::OpenAi
                    | ProviderKind::LocalModel
                    | ProviderKind::OpenCode
                    | ProviderKind::OpenCodeGo
            ),
        )?;
        let messages = history.as_ref();
        if messages.iter().any(|message| message.image.is_some()) {
            self.enforce_policy("qa_screenshot")?;
            if !self.config.provider.is_acp()
                && !matches!(
                    self.config.provider,
                    ProviderKind::Gemini | ProviderKind::OpenAi | ProviderKind::Anthropic
                )
            {
                return Err(
                    "The selected provider has no configured screenshot input format.".into(),
                );
            }
        }
        if self.config.provider.is_acp() {
            return crate::agent::acp::run_acp_turn(
                &self.config,
                system_prompt,
                messages,
                tools,
                self.attach_acp_mcp.then_some(data_class),
                progress,
            );
        }
        let timeout = Duration::from_millis(self.config.timeout_ms);
        let timeout = progress
            .and_then(crate::run_progress::RunProgress::remaining)
            .map_or(timeout, |remaining| timeout.min(remaining));
        let key = self.config.api_key.as_deref().unwrap_or("");
        if key.chars().any(char::is_control) {
            return Err("API key contains invalid control characters.".into());
        }
        if self.config.model.trim().is_empty()
            || self
                .config
                .model
                .chars()
                .any(|c| c.is_control() || matches!(c, '?' | '#' | ' '))
        {
            return Err("Model identifier contains invalid characters.".into());
        }

        let (suffix, mut headers, payload) = match self.config.provider {
            ProviderKind::Gemini => {
                let suffix = format!("/models/{}:generateContent", self.config.model);
                let mut body = build_gemini_payload(system_prompt, messages, tools);
                if data_class == "qa_prompt" && self.config.model == crate::ai::DEFAULT_GEMINI_MODEL
                {
                    body["generationConfig"] =
                        json!({"thinkingConfig":{"thinkingLevel":"LOW"},"maxOutputTokens":1600});
                }
                (suffix, vec![("x-goog-api-key", key.to_string())], body)
            }
            ProviderKind::OpenAi | ProviderKind::OpenCode | ProviderKind::OpenCodeGo => {
                let suffix = "/chat/completions".to_string();
                let model = if self.config.provider == ProviderKind::OpenCodeGo {
                    self.config
                        .model
                        .strip_prefix("opencode-go/")
                        .unwrap_or(&self.config.model)
                } else {
                    &self.config.model
                };
                let body = build_openai_payload(model, system_prompt, messages, tools);
                (
                    suffix,
                    vec![("Authorization", format!("Bearer {key}"))],
                    body,
                )
            }
            ProviderKind::Nvidia => {
                let suffix = "/chat/completions".to_string();
                let mut body =
                    build_openai_payload(&self.config.model, system_prompt, messages, tools);
                body["temperature"] = json!(0.15);
                body["max_tokens"] = json!(2048);
                body["chat_template_kwargs"] = json!({"enable_thinking": false});
                (
                    suffix,
                    vec![("Authorization", format!("Bearer {key}"))],
                    body,
                )
            }
            ProviderKind::Anthropic => {
                let suffix = "/messages".to_string();
                let body =
                    build_anthropic_payload(&self.config.model, system_prompt, messages, tools);
                (
                    suffix,
                    vec![
                        ("x-api-key", key.to_string()),
                        ("anthropic-version", "2023-06-01".to_string()),
                    ],
                    body,
                )
            }
            #[cfg(test)]
            ProviderKind::Ollama => {
                let suffix = "/api/chat".to_string();
                let body = build_ollama_payload(&self.config.model, system_prompt, messages, tools);
                (suffix, Vec::new(), body)
            }
            ProviderKind::LocalModel => {
                let suffix = "/chat/completions".to_string();
                let body = build_openai_payload(&self.config.model, system_prompt, messages, tools);
                (suffix, Vec::new(), body)
            }
            ProviderKind::AgyAcp
            | ProviderKind::CodexAcp
            | ProviderKind::GeminiAcp
            | ProviderKind::AcpAgent => {
                unreachable!("handled above")
            }
        };

        if self.config.provider == ProviderKind::OpenCodeGo {
            let session = progress
                .and_then(crate::run_progress::RunProgress::provider_conversation)
                .unwrap_or_else(|| {
                    self.opencode_session.get_or_init(|| {
                        static NEXT_SESSION: std::sync::atomic::AtomicU64 =
                            std::sync::atomic::AtomicU64::new(0);
                        let sequence =
                            NEXT_SESSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let time = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_nanos();
                        format!("qa-forge-{}-{time}-{sequence}", std::process::id())
                    })
                });
            headers.push(("x-opencode-session", session.to_owned()));
        }

        let endpoint = self.resolve_endpoint(&suffix)?;
        let body_bytes =
            serde_json::to_vec(&payload).map_err(|e| format!("serializing request: {e}"))?;
        if body_bytes.len() > 256 * 1024 {
            return Err("provider request exceeds the 256 KiB limit".into());
        }
        let header_refs: Vec<(&str, &str)> =
            headers.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let (status, resp_body) =
            post_json_with_progress(&endpoint, &header_refs, &body_bytes, timeout, progress)
                .map_err(|err| {
                    let msg = match err {
                        HttpTransportError::Timeout(m)
                        | HttpTransportError::Cancelled(m)
                        | HttpTransportError::Io(m) => m,
                    };
                #[cfg(test)]
                if self.config.provider == ProviderKind::Ollama
                    && msg.starts_with("HTTP connect failed")
                    && let HttpEndpoint::LoopbackHttp { addr, .. } = endpoint
                {
                    return format!("The local Ollama service is unreachable at {addr}. Start Ollama or use a project QA check that runs locally.");
                }
                #[cfg(test)]
                if self.config.provider == ProviderKind::LocalModel
                    && msg.starts_with("HTTP connect failed")
                    && let HttpEndpoint::LoopbackHttp { addr, .. } = endpoint
                {
                    return format!("The local model service is unreachable at {addr}. Start your local model server or use a project QA check that runs locally.");
                }
                scrub_secret(&msg, self.config.api_key.as_deref())
            })?;

        if !(200..300).contains(&status) {
            let clean = scrub_secret(&resp_body, self.config.api_key.as_deref());
            let snippet: String = clean.chars().take(300).collect();
            return Err(format!(
                "provider '{}' returned HTTP {status}: {snippet}",
                self.config.provider.as_str()
            ));
        }

        let json_val: Value = serde_json::from_str(&resp_body)
            .map_err(|e| format!("invalid JSON from provider: {e}"))?;
        match self.config.provider {
            ProviderKind::Gemini => parse_gemini_response(&json_val),
            ProviderKind::OpenAi
            | ProviderKind::Nvidia
            | ProviderKind::OpenCode
            | ProviderKind::OpenCodeGo => parse_openai_response(&json_val),
            ProviderKind::LocalModel => parse_openai_response(&json_val),
            ProviderKind::Anthropic => parse_anthropic_response(&json_val),
            #[cfg(test)]
            ProviderKind::Ollama => parse_ollama_response(&json_val),
            ProviderKind::AgyAcp
            | ProviderKind::CodexAcp
            | ProviderKind::GeminiAcp
            | ProviderKind::AcpAgent => {
                unreachable!("handled above")
            }
        }
    }
}

pub(super) fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 256
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-/+=".contains(&b))
    {
        return Err("invalid tool call ID".into());
    }
    Ok(())
}

pub(super) fn native_id(value: &Value) -> Result<String, String> {
    let id = value.as_str().ok_or("missing tool call ID")?;
    validate_id(id)?;
    if id.starts_with("internal-slot-") {
        return Err("reserved tool call ID".into());
    }
    Ok(id.into())
}

fn optional_id(call: &Value) -> Result<String, String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    match call.get("id") {
        Some(id) => native_id(id),
        None => Ok(format!(
            "internal-slot-{}",
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        )),
    }
}

// Validate a bijection before any wire conversion. Positional protocols need
// the original call order even when results completed in reverse.
pub(crate) fn correlated(
    messages: &[ChatMessage],
    ordered: bool,
) -> Result<std::borrow::Cow<'_, [ChatMessage]>, String> {
    let mut history = std::borrow::Cow::Borrowed(messages);
    let mut i = 0;
    while i < messages.len() {
        let msg = &messages[i];
        if msg.role == ChatRole::Tool {
            return Err("orphan tool result".into());
        }
        i += 1;
        if msg.tool_calls.is_empty() {
            continue;
        }
        let end = i + msg.tool_calls.len();
        let results = messages.get(i..end).ok_or("missing tool result")?;
        let mut ids = std::collections::HashSet::new();
        for (offset, call) in msg.tool_calls.iter().enumerate() {
            validate_id(&call.id)?;
            if !ids.insert(&call.id) {
                return Err("duplicate tool call ID".into());
            }
            let result = results
                .iter()
                .find(|r| {
                    r.role == ChatRole::Tool
                        && r.tool_call_id.as_ref() == Some(&call.id)
                        && r.tool_name.as_ref() == Some(&call.name)
                })
                .ok_or("mismatched tool result")?;
            if ordered && !std::ptr::eq(result, &results[offset]) {
                history.to_mut()[i + offset] = result.clone();
            }
        }
        i = end;
    }
    Ok(history)
}

fn build_gemini_payload(
    system_prompt: &str,
    messages: &[ChatMessage],
    tools: &[ToolDefinition],
) -> Value {
    let mut contents = Vec::new();
    let mut native_calls = std::collections::BTreeSet::new();
    for m in messages {
        match m.role {
            ChatRole::User => {
                let mut parts = vec![json!({"text": m.content})];
                if let Some(image) = &m.image {
                    parts.push(json!({"inlineData": {"mimeType":"image/png", "data":image.0}}));
                }
                contents.push(json!({"role": "user", "parts": parts}));
            }
            ChatRole::Assistant => {
                let mut parts = Vec::new();
                if !m.content.is_empty() {
                    parts.push(json!({ "text": m.content }));
                }
                for tc in &m.tool_calls {
                    if let Some(part) = &tc.gemini_part {
                        if let Some(id) = part.pointer("/functionCall/id").and_then(Value::as_str) {
                            native_calls.insert(id);
                        }
                        parts.push(part.clone());
                        continue;
                    }
                    parts.push(json!({
                        "functionCall": { "name": tc.name, "args": tc.arguments }
                    }));
                }
                contents.push(json!({ "role": "model", "parts": parts }));
            }
            ChatRole::Tool => {
                let name = m.tool_name.as_deref().unwrap_or("tool");
                let mut response = json!({
                    "name": name,
                    "response": { "result": m.content }
                });
                if let Some(id) = m
                    .tool_call_id
                    .as_deref()
                    .filter(|id| native_calls.contains(id))
                {
                    response["id"] = json!(id);
                }
                let part = json!({"functionResponse": response});
                if let Some(parts) = contents
                    .last_mut()
                    .and_then(|item| item.get_mut("parts"))
                    .and_then(Value::as_array_mut)
                    && parts
                        .last()
                        .is_some_and(|part| part.get("functionResponse").is_some())
                {
                    parts.push(part);
                    continue;
                }
                contents.push(json!({
                    "role": "user",
                    "parts": [part]
                }));
            }
            ChatRole::System => {}
        }
    }
    let mut body = json!({
        "systemInstruction": { "parts": [{ "text": system_prompt }] },
        "contents": contents
    });
    if !tools.is_empty() {
        let decls: Vec<Value> = tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters
                })
            })
            .collect();
        body["tools"] = json!([{ "functionDeclarations": decls }]);
    }
    body
}

fn build_openai_payload(
    model: &str,
    system_prompt: &str,
    messages: &[ChatMessage],
    tools: &[ToolDefinition],
) -> Value {
    let mut msgs = vec![json!({ "role": "system", "content": system_prompt })];
    for m in messages {
        match m.role {
            ChatRole::User => {
                let content = m.image.as_ref().map_or_else(
                    || json!(m.content),
                    |image| json!([
                        {"type":"text", "text":m.content},
                        {"type":"image_url", "image_url":{"url": format!("data:image/png;base64,{}", image.0)}}
                    ]),
                );
                msgs.push(json!({"role":"user", "content":content}));
            }
            ChatRole::Assistant => {
                let mut obj = json!({ "role": "assistant", "content": m.content });
                if !m.tool_calls.is_empty() {
                    obj["tool_calls"] = json!(
                        m.tool_calls
                            .iter()
                            .map(|tc| json!({
                                "id": tc.id,
                                "type": "function",
                                "function": {
                                    "name": tc.name,
                                    "arguments": tc.arguments.to_string()
                                }
                            }))
                            .collect::<Vec<_>>()
                    );
                }
                msgs.push(obj);
            }
            ChatRole::Tool => msgs.push(json!({
                "role": "tool",
                "tool_call_id": m.tool_call_id,
                "content": m.content
            })),
            ChatRole::System => {}
        }
    }
    let mut body = json!({ "model": model, "messages": msgs });
    if !tools.is_empty() {
        body["tools"] = json!(
            tools
                .iter()
                .map(|t| json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters
                    }
                }))
                .collect::<Vec<_>>()
        );
    }
    body
}

fn build_anthropic_payload(
    model: &str,
    system_prompt: &str,
    messages: &[ChatMessage],
    tools: &[ToolDefinition],
) -> Value {
    let mut msgs = Vec::new();
    for m in messages {
        match m.role {
            ChatRole::User => {
                let content = m.image.as_ref().map_or_else(
                    || json!(m.content),
                    |image| json!([
                        {"type":"text", "text":m.content},
                        {"type":"image", "source":{"type":"base64", "media_type":"image/png", "data":image.0}}
                    ]),
                );
                msgs.push(json!({"role":"user", "content":content}));
            }
            ChatRole::Assistant => {
                let mut blocks = Vec::new();
                if !m.content.is_empty() {
                    blocks.push(json!({ "type": "text", "text": m.content }));
                }
                for tc in &m.tool_calls {
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": tc.id,
                        "name": tc.name,
                        "input": tc.arguments
                    }));
                }
                msgs.push(json!({ "role": "assistant", "content": blocks }));
            }
            ChatRole::Tool => {
                let block =
                    json!({"type":"tool_result","tool_use_id":m.tool_call_id,"content":m.content});
                if let Some(parts) = msgs
                    .last_mut()
                    .and_then(|v| v.get_mut("content"))
                    .and_then(Value::as_array_mut)
                    && parts.first().is_some_and(|v| v["type"] == "tool_result")
                {
                    parts.push(block);
                } else {
                    msgs.push(json!({"role":"user","content":[block]}));
                }
            }
            ChatRole::System => {}
        }
    }
    let mut body = json!({
        "model": model,
        "max_tokens": 2048,
        "system": system_prompt,
        "messages": msgs
    });
    if !tools.is_empty() {
        body["tools"] = json!(
            tools
                .iter()
                .map(|t| json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.parameters
                }))
                .collect::<Vec<_>>()
        );
    }
    body
}

#[cfg(test)]
fn build_ollama_payload(
    model: &str,
    system_prompt: &str,
    messages: &[ChatMessage],
    tools: &[ToolDefinition],
) -> Value {
    let mut msgs = vec![json!({ "role": "system", "content": system_prompt })];
    for m in messages {
        match m.role {
            ChatRole::User => msgs.push(json!({ "role": "user", "content": m.content })),
            ChatRole::Assistant => {
                let mut obj = json!({ "role": "assistant", "content": m.content });
                if !m.tool_calls.is_empty() {
                    obj["tool_calls"] = json!(
                        m.tool_calls
                            .iter()
                            .map(|tc| {
                                let mut item =
                                    json!({"function":{"name":tc.name,"arguments":tc.arguments}});
                                if !tc.id.starts_with("internal-slot-") {
                                    item["id"] = json!(tc.id);
                                }
                                item
                            })
                            .collect::<Vec<_>>()
                    );
                }
                msgs.push(obj);
            }
            ChatRole::Tool => {
                let mut result = json!({"role":"tool","tool_name":m.tool_name,"content":m.content});
                if let Some(id) = m
                    .tool_call_id
                    .as_ref()
                    .filter(|id| !id.starts_with("internal-slot-"))
                {
                    result["tool_call_id"] = json!(id);
                }
                msgs.push(result);
            }
            ChatRole::System => {}
        }
    }
    let mut body = json!({ "model": model, "stream": false, "messages": msgs });
    if !tools.is_empty() {
        body["tools"] = json!(
            tools
                .iter()
                .map(|t| json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters
                    }
                }))
                .collect::<Vec<_>>()
        );
    }
    body
}

fn parse_gemini_response(val: &Value) -> Result<ProviderResponse, String> {
    let cand = val
        .pointer("/candidates/0")
        .ok_or("Gemini response missing candidates[0]")?;
    let parts = cand
        .pointer("/content/parts")
        .and_then(Value::as_array)
        .ok_or("Gemini response missing content.parts")?;
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    for part in parts {
        if part["thought"].as_bool() != Some(true)
            && let Some(t) = part.get("text").and_then(Value::as_str)
        {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(t);
        }
        if let Some(fc) = part.get("functionCall") {
            let name = fc
                .get("name")
                .and_then(Value::as_str)
                .ok_or("Gemini functionCall missing name")?
                .to_string();
            let arguments = fc.get("args").ok_or("missing function arguments")?.clone();
            tool_calls.push(ToolCall {
                id: optional_id(fc)?,
                name,
                arguments,
                gemini_part: Some(part.clone()),
            });
        }
    }
    let usage = TokenUsage {
        reported: val.get("usageMetadata").is_some_and(Value::is_object),
        input_tokens: val
            .pointer("/usageMetadata/promptTokenCount")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        output_tokens: val
            .pointer("/usageMetadata/candidatesTokenCount")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        reasoning_tokens: val
            .pointer("/usageMetadata/thoughtsTokenCount")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    };
    let finish_reason = cand
        .get("finishReason")
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(ProviderResponse {
        text,
        tool_calls,
        usage,
        finish_reason,
    })
}

fn parse_openai_response(val: &Value) -> Result<ProviderResponse, String> {
    let choice = val
        .pointer("/choices/0")
        .ok_or("OpenAI response missing choices[0]")?;
    let msg = choice
        .get("message")
        .ok_or("OpenAI response missing message")?;
    let text = msg
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut tool_calls = Vec::new();
    if let Some(calls) = msg.get("tool_calls").filter(|v| !v.is_null()) {
        let arr = calls.as_array().ok_or("invalid tool call list")?;
        for tc in arr {
            let id = native_id(&tc["id"])?;
            if tc.get("type").is_some_and(|kind| kind != "function") {
                return Err("unsupported tool call type".into());
            }
            let name = tc
                .pointer("/function/name")
                .and_then(Value::as_str)
                .ok_or("OpenAI tool_call missing function.name")?
                .to_string();
            let raw_args = tc.pointer("/function/arguments").and_then(Value::as_str);
            let arguments = match raw_args {
                Some(s) if !s.trim().is_empty() => serde_json::from_str(s)
                    .map_err(|e| format!("invalid OpenAI tool arguments JSON: {e}"))?,
                _ => return Err("invalid OpenAI tool arguments".into()),
            };
            tool_calls.push(ToolCall {
                id,
                name,
                arguments,
                gemini_part: None,
            });
        }
    }
    let usage = TokenUsage {
        reported: val.get("usage").is_some_and(Value::is_object),
        input_tokens: val
            .pointer("/usage/prompt_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        output_tokens: val
            .pointer("/usage/completion_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        reasoning_tokens: val
            .pointer("/usage/completion_tokens_details/reasoning_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    };
    let finish_reason = choice
        .get("finish_reason")
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(ProviderResponse {
        text,
        tool_calls,
        usage,
        finish_reason,
    })
}

fn parse_anthropic_response(val: &Value) -> Result<ProviderResponse, String> {
    let blocks = val
        .get("content")
        .and_then(Value::as_array)
        .ok_or("Anthropic response missing content array")?;
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    for block in blocks {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(t) = block.get("text").and_then(Value::as_str) {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(t);
                }
            }
            Some("tool_use") => {
                let id = native_id(&block["id"])?;
                let name = block
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or("Anthropic tool_use missing name")?
                    .to_string();
                let arguments = block.get("input").ok_or("missing tool input")?.clone();
                tool_calls.push(ToolCall {
                    id,
                    name,
                    arguments,
                    gemini_part: None,
                });
            }
            _ => {}
        }
    }
    let usage = TokenUsage {
        reported: val.get("usage").is_some_and(Value::is_object),
        input_tokens: val
            .pointer("/usage/input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        output_tokens: val
            .pointer("/usage/output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        reasoning_tokens: 0,
    };
    let finish_reason = val
        .get("stop_reason")
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(ProviderResponse {
        text,
        tool_calls,
        usage,
        finish_reason,
    })
}

#[cfg(test)]
fn parse_ollama_response(val: &Value) -> Result<ProviderResponse, String> {
    let msg = val
        .get("message")
        .ok_or("Ollama response missing message")?;
    let text = msg
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut tool_calls = Vec::new();
    if let Some(calls) = msg.get("tool_calls").filter(|v| !v.is_null()) {
        let arr = calls.as_array().ok_or("invalid tool call list")?;
        for tc in arr {
            let name = tc
                .pointer("/function/name")
                .and_then(Value::as_str)
                .ok_or("Ollama tool_call missing function.name")?
                .to_string();
            let arguments = tc
                .pointer("/function/arguments")
                .ok_or("missing tool arguments")?
                .clone();
            tool_calls.push(ToolCall {
                id: optional_id(tc)?,
                name,
                arguments,
                gemini_part: None,
            });
        }
    }
    let usage = TokenUsage {
        reported: val.get("prompt_eval_count").is_some() || val.get("eval_count").is_some(),
        input_tokens: val
            .get("prompt_eval_count")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        output_tokens: val.get("eval_count").and_then(Value::as_u64).unwrap_or(0),
        reasoning_tokens: 0,
    };
    let finish_reason = val
        .get("done_reason")
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(ProviderResponse {
        text,
        tool_calls,
        usage,
        finish_reason,
    })
}
