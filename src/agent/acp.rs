use crate::agent::provider::{
    ChatMessage, ChatRole, ProviderConfig, ProviderKind, ProviderResponse, TokenUsage, ToolCall,
    ToolDefinition,
};
use crate::mcp::BoundedLineChannel;
use crate::run_progress::RunProgress;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

mod options;
pub(crate) use options::AcpSelection;
pub use options::{AcpCapabilities, AcpChoice, AcpModelOptions, discover_model_options};

const MAX_ACP_LINE_BYTES: usize = 2 * 1024 * 1024;
const MAX_ACP_REPLY_BYTES: usize = 128 * 1024;
const MAX_ACP_STDERR_BYTES: usize = 8 * 1024;
const MAX_ACP_PROMPT_CHARS: usize = 32_000;
const MAX_IDLE_CONNECTIONS_PER_KEY: usize = 2;
const MAX_TOTAL_IDLE_CONNECTIONS: usize = 4;
const ACP_IDLE_TTL: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct AcpLaunchSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub codex_read_only: bool,
}

#[derive(Default)]
pub(crate) struct AcpPool {
    idle: HashMap<AcpLaunchSpec, Vec<(AcpConnection, Instant)>>,
}

struct AcpTurn<'a> {
    selection: AcpSelection<'a>,
    timeout: Duration,
    system_prompt: &'a str,
    messages: &'a [ChatMessage],
    tools: &'a [ToolDefinition],
    mcp_servers: &'a [Value],
    progress: Option<&'a RunProgress>,
}

impl AcpTurn<'_> {
    fn conversation(&self) -> Option<&str> {
        if !self.tools.is_empty() || !self.mcp_servers.is_empty() {
            return None;
        }
        self.progress.and_then(RunProgress::provider_conversation)
    }

    fn session_scope(&self) -> Option<&str> {
        if !self.tools.is_empty()
            || !self.mcp_servers.is_empty()
            || self.messages.iter().any(|message| message.image.is_some())
        {
            return None;
        }
        self.progress
            .and_then(RunProgress::qa_provider_session)
            .or_else(|| self.conversation())
    }
}

struct RetainedSession {
    conversation: String,
    id: String,
    model: String,
    reasoning: Option<String>,
    instructions: String,
    user: String,
    assistant: String,
}

impl RetainedSession {
    fn matches(&self, turn: &AcpTurn<'_>) -> bool {
        if turn.session_scope() != Some(self.conversation.as_str())
            || turn.selection.model != self.model
            || turn.selection.reasoning != self.reasoning.as_deref()
            || turn.system_prompt != self.instructions
        {
            return false;
        }
        turn.progress
            .and_then(RunProgress::qa_provider_session)
            .is_some()
            && matches!(turn.messages, [message] if message.role == ChatRole::User)
            || matches!(turn.messages, [.., user, answer, _]
            if user.role == ChatRole::User && answer.role == ChatRole::Assistant
            && self.user == user.content.chars().take(800).collect::<String>()
            && self.assistant == answer.content.chars().take(1_800).collect::<String>())
    }
}

static GLOBAL_ACP_POOL: OnceLock<Mutex<AcpPool>> = OnceLock::new();

fn global_pool() -> &'static Mutex<AcpPool> {
    GLOBAL_ACP_POOL.get_or_init(|| Mutex::new(AcpPool::default()))
}

pub(crate) fn resolve_agy_binary() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(local_app) = std::env::var_os("LOCALAPPDATA") {
            let candidate = Path::new(&local_app)
                .join("agy")
                .join("bin")
                .join("agy.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        find_executable_on_path("agy.exe")
    }
    #[cfg(not(windows))]
    {
        find_executable_on_path("agy")
    }
}

fn find_executable_on_path(name: &str) -> Option<PathBuf> {
    let direct = Path::new(name);
    if direct.components().count() > 1 {
        return direct.is_file().then(|| direct.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        if direct.extension().is_none() {
            let with_exe = dir.join(format!("{name}.exe"));
            if with_exe.is_file() {
                return Some(with_exe);
            }
        }
    }
    None
}

fn installed_acp_cli(
    command: &str,
    default_command: &str,
    npm_entry: &str,
) -> Option<(PathBuf, Vec<String>)> {
    if let Some(program) = find_executable_on_path(command)
        && (!cfg!(windows)
            || program
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))
    {
        return Some((program, Vec::new()));
    }
    if !cfg!(windows) || command != default_command {
        return None;
    }
    // Invoke installed npm entry points with Node instead of executing a shell shim.
    let shim = find_executable_on_path(&format!("{default_command}.cmd"));
    let npm_bin = shim.as_deref().and_then(Path::parent);
    let windows_npm = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .map(|app_data| app_data.join("npm").join("node_modules"));
    let entry = [
        npm_bin.map(|dir| dir.join("node_modules")),
        npm_bin.and_then(Path::parent).map(Path::to_path_buf),
        windows_npm,
    ]
    .into_iter()
    .flatten()
    .map(|modules| modules.join(npm_entry))
    .find(|entry| entry.is_file())?;
    let node = find_executable_on_path("node.exe")?;
    Some((node, vec![entry.to_string_lossy().into_owned()]))
}

fn split_acp_args(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in raw.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

pub(crate) fn resolve_acp_launch_spec(
    provider: ProviderKind,
    api_base: &str,
) -> Result<AcpLaunchSpec, String> {
    match provider {
        ProviderKind::AgyAcp => {
            let program = resolve_agy_binary().ok_or_else(|| {
                "Antigravity ACP provider could not find agy.exe on PATH or in %LOCALAPPDATA%\\agy\\bin."
                    .to_string()
            })?;
            Ok(AcpLaunchSpec {
                program,
                args: vec!["acp".into(), "--stdio".into(), "--sandbox".into()],
                codex_read_only: false,
            })
        }
        ProviderKind::CodexAcp => {
            let command = api_base.strip_prefix("acp://").unwrap_or(api_base);
            let missing = || {
                "Start Studio with an installed Codex ACP adapter on PATH, or set QA_CODEX_ACP_API_BASE to acp://<adapter executable>.".to_string()
            };
            let (program, args) = installed_acp_cli(
                command,
                "codex-acp",
                "@agentclientprotocol/codex-acp/dist/index.js",
            )
            .ok_or_else(missing)?;
            Ok(AcpLaunchSpec {
                program,
                args,
                codex_read_only: true,
            })
        }
        ProviderKind::GeminiAcp => {
            let command = api_base.strip_prefix("acp://").unwrap_or(api_base);
            let missing = || {
                "Install Gemini CLI or set QA_GEMINI_ACP_API_BASE to its adapter executable."
                    .to_string()
            };
            let (program, mut args) =
                installed_acp_cli(command, "gemini", "@google/gemini-cli/dist/index.js")
                    .ok_or_else(missing)?;
            args.extend(["--acp", "--approval-mode", "plan"].map(str::to_string));
            Ok(AcpLaunchSpec {
                program,
                args,
                codex_read_only: false,
            })
        }
        ProviderKind::AcpAgent => {
            let env_cmd = std::env::var("QA_ACP_COMMAND")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let base_cmd = api_base
                .trim()
                .strip_prefix("acp://")
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != "agent")
                .map(str::to_string);
            let raw_cmd = env_cmd.or(base_cmd).ok_or_else(|| {
                "Compatible ACP agent requires QA_ACP_COMMAND or QA_ACP_API_BASE=acp://<command>."
                    .to_string()
            })?;
            if raw_cmd.chars().any(char::is_control) {
                return Err("QA_ACP_COMMAND contains invalid control characters".into());
            }
            let program = find_executable_on_path(&raw_cmd).ok_or_else(|| {
                format!(
                    "Compatible ACP agent executable '{raw_cmd}' was not found on PATH or disk."
                )
            })?;
            let args = std::env::var("QA_ACP_ARGS")
                .ok()
                .map(|raw| split_acp_args(&raw))
                .unwrap_or_default();
            Ok(AcpLaunchSpec {
                program,
                args,
                codex_read_only: false,
            })
        }
        _ => Err(format!(
            "provider '{}' is not an ACP provider",
            provider.as_str()
        )),
    }
}

pub(crate) fn build_acp_prompt(
    system_prompt: &str,
    messages: &[ChatMessage],
    tools: &[ToolDefinition],
) -> Result<String, String> {
    use std::fmt::Write;
    let history = super::provider::correlated(messages, true)?;
    let messages = history.as_ref();
    let mut out = String::new();
    if !system_prompt.trim().is_empty() {
        let _ = writeln!(out, "System instruction:\n{}\n", system_prompt.trim());
    }
    if !tools.is_empty() {
        let _ = writeln!(
            out,
            "Available QA Forge tools (do not invoke shell or edit files; call only from this allowlist):"
        );
        for tool in tools {
            let schema = serde_json::to_string(&tool.parameters).unwrap_or_else(|_| "{}".into());
            let _ = writeln!(
                out,
                "- {} — {} | schema: {}",
                tool.name, tool.description, schema
            );
        }
        let _ = writeln!(
            out,
            "\nIf you need to call one or more of the tools above, respond ONLY with JSON in this exact format:\n{{\"tool_calls\":[{{\"id\":\"call_1\",\"name\":\"<tool_name>\",\"arguments\":{{...}}}}]}}\nOtherwise respond directly with your final answer.\n"
        );
    }
    let header = out.len();
    let latest = messages
        .iter()
        .rposition(|msg| msg.role == ChatRole::User)
        .unwrap_or(0);
    let mut start = header;
    for (i, msg) in messages.iter().enumerate() {
        if i == latest {
            start = out.len();
        }
        let role = match msg.role {
            ChatRole::System => "System",
            ChatRole::User => "User",
            ChatRole::Assistant => "Assistant",
            ChatRole::Tool => "Tool",
        };
        if !msg.content.trim().is_empty() {
            let _ = writeln!(out, "{role}:\n{}\n", msg.content.trim());
        }
        if !msg.tool_calls.is_empty() {
            let calls_json: Vec<Value> = msg
                .tool_calls
                .iter()
                .map(|c| {
                    json!({
                        "id": c.id,
                        "name": c.name,
                        "arguments": c.arguments
                    })
                })
                .collect();
            let _ = writeln!(
                out,
                "Assistant tool_calls:\n{}\n",
                serde_json::to_string(&calls_json).unwrap_or_default()
            );
        }
        if msg.role == ChatRole::Tool
            && let Some(tool_name) = &msg.tool_name
        {
            let _ = writeln!(
                out,
                "(Result for tool {tool_name}, id {})\n",
                json!(msg.tool_call_id)
            );
        }
    }
    if tools.is_empty() {
        let _ = writeln!(
            out,
            "Respond directly with the requested answer or JSON only. Do not modify files or execute commands."
        );
    }
    if out.chars().count() > MAX_ACP_PROMPT_CHARS && latest > 0 {
        out.replace_range(
            header..start,
            &format!("[omitted {latest} earlier messages]\n"),
        );
    }
    if out.chars().count() > MAX_ACP_PROMPT_CHARS {
        return Err("ACP context limit: latest objective and evidence cannot fit".into());
    }
    Ok(out)
}

fn resolve_qa_forge_cli_binary() -> Option<PathBuf> {
    let exe_name = if cfg!(windows) {
        "ui_automation.exe"
    } else {
        "ui_automation"
    };
    if let Ok(cur) = std::env::current_exe()
        && let Some(dir) = cur.parent()
    {
        let sibling = dir.join(exe_name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    let manifest_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for profile in ["release", "debug"] {
        let candidate = manifest_root.join("target").join(profile).join(exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    find_executable_on_path(exe_name)
}

pub(crate) fn resolve_acp_mcp_servers(data_class: &str, tools: &[ToolDefinition]) -> Vec<Value> {
    let force = std::env::var("QA_ACP_MCP_FORCE")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"));
    // Single-turn JSON planners (`qa_prompt` with empty tools) already run Rust MCP handlers directly;
    // avoid attaching 30+ MCP tool schemas unless explicitly forced so latency and tokens stay bounded.
    if data_class == "qa_prompt" && tools.is_empty() && !force {
        return Vec::new();
    }
    let raw_groups = std::env::var("QA_ACP_MCP_GROUPS")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| {
            const MAX_DOTENV_BYTES: u64 = 64 * 1024;
            let dotenv = crate::ai::active_dotenv_path()?;
            let file = std::fs::File::open(dotenv).ok()?;
            let mut buf = Vec::new();
            std::io::Read::read_to_end(
                &mut std::io::Read::take(file, MAX_DOTENV_BYTES + 1),
                &mut buf,
            )
            .ok()?;
            if buf.len() as u64 > MAX_DOTENV_BYTES {
                return None;
            }
            let raw = String::from_utf8(buf).ok()?;
            crate::ai::parse_dotenv_str(&raw)
                .ok()?
                .get("QA_ACP_MCP_GROUPS")
                .cloned()
        })
        .unwrap_or_default();
    let trimmed = raw_groups.trim();
    if trimmed.is_empty()
        || matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "none" | "off" | "false" | "0"
        )
    {
        return Vec::new();
    }
    let Some(cli_bin) = resolve_qa_forge_cli_binary() else {
        return Vec::new();
    };
    let cli_str = cli_bin.to_string_lossy().into_owned();
    let mut servers = Vec::new();
    for part in trimmed.split(',') {
        let token = part.trim();
        if token.is_empty() {
            continue;
        }
        if let Ok(group) = crate::mcp_tools::McpGroup::parse(token) {
            // ACP receives only support-safe tools. Other groups are available
            // through the host dispatcher under its normal approval checks.
            if crate::mcp_tools::tools_for(group, crate::mcp_tools::McpScope::Support).is_empty() {
                crate::studio_log::log(
                    "ACP",
                    format!(
                        "{} has no support tools; skipping ACP attachment",
                        group.server_name()
                    ),
                );
                continue;
            }
            let group_arg = match group {
                crate::mcp_tools::McpGroup::Full => "full",
                crate::mcp_tools::McpGroup::GitOps => "gitops",
                crate::mcp_tools::McpGroup::Browser => "browser",
                crate::mcp_tools::McpGroup::Desktop => "desktop",
                crate::mcp_tools::McpGroup::Qe => "qe",
                crate::mcp_tools::McpGroup::Security => "security",
                crate::mcp_tools::McpGroup::Oracle => "oracle",
                crate::mcp_tools::McpGroup::Knowledge => "knowledge",
            };
            if servers
                .iter()
                .any(|server: &Value| server["name"] == group.server_name())
            {
                continue;
            }
            servers.push(json!({
                "name": group.server_name(),
                "command": cli_str,
                "args": ["mcp", group_arg, "--scope", "support"],
                "env": []
            }));
        }
    }
    servers
}

fn parse_acp_tool_calls(
    reply_text: &str,
    allowed_tools: &[ToolDefinition],
) -> Result<Vec<ToolCall>, String> {
    if allowed_tools.is_empty() {
        return Ok(Vec::new());
    }
    let cleaned = crate::workspace::extract_json_payload(reply_text);
    let Ok(val) = serde_json::from_str::<Value>(cleaned) else {
        if cleaned.contains("\"tool_calls\"") {
            return Err("invalid ACP tool batch".into());
        }
        return Ok(Vec::new());
    };
    let Some(calls) = val.get("tool_calls") else {
        return Ok(Vec::new());
    };
    let mut ids = std::collections::HashSet::new();
    calls
        .as_array()
        .ok_or("invalid ACP tool batch")?
        .iter()
        .map(|item| {
            let id = super::provider::native_id(&item["id"])?;
            if !ids.insert(id.clone()) {
                return Err("duplicate ACP call ID".into());
            }
            let name = item["name"].as_str().ok_or("missing ACP tool name")?;
            if !item["arguments"].is_object() {
                return Err("invalid ACP tool arguments".into());
            }
            Ok(ToolCall::new(id, name.into(), item["arguments"].clone()))
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_acp_turn(
    config: &ProviderConfig,
    system_prompt: &str,
    messages: &[ChatMessage],
    tools: &[ToolDefinition],
    mcp_data_class: Option<&str>,
    progress: Option<&RunProgress>,
) -> Result<ProviderResponse, String> {
    let spec = resolve_acp_launch_spec(config.provider, &config.api_base)?;
    let mcp_servers = mcp_data_class
        .filter(|_| !spec.codex_read_only && config.provider != ProviderKind::GeminiAcp)
        .map(|data_class| resolve_acp_mcp_servers(data_class, tools))
        .unwrap_or_default();
    run_acp_turn_with_pool_and_mcp(
        global_pool(),
        &spec,
        AcpSelection {
            model: &config.model,
            reasoning: config.acp_reasoning.as_deref(),
        },
        config.timeout_ms,
        system_prompt,
        messages,
        tools,
        &mcp_servers,
        progress,
    )
}

#[cfg(test)]
pub(crate) fn run_acp_turn_with_pool(
    pool_mutex: &Mutex<AcpPool>,
    spec: &AcpLaunchSpec,
    model: &str,
    timeout_ms: u64,
    system_prompt: &str,
    messages: &[ChatMessage],
    tools: &[ToolDefinition],
) -> Result<ProviderResponse, String> {
    run_acp_turn_with_pool_and_mcp(
        pool_mutex,
        spec,
        AcpSelection {
            model,
            reasoning: None,
        },
        timeout_ms,
        system_prompt,
        messages,
        tools,
        &[],
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_acp_turn_with_pool_and_mcp(
    pool_mutex: &Mutex<AcpPool>,
    spec: &AcpLaunchSpec,
    selection: AcpSelection<'_>,
    timeout_ms: u64,
    system_prompt: &str,
    messages: &[ChatMessage],
    tools: &[ToolDefinition],
    mcp_servers: &[Value],
    progress: Option<&RunProgress>,
) -> Result<ProviderResponse, String> {
    if let Some(progress) = progress {
        progress.check()?;
    }
    let timeout = Duration::from_millis(timeout_ms.clamp(2_000, 180_000));
    let timeout = progress
        .and_then(RunProgress::remaining)
        .map_or(timeout, |remaining| timeout.min(remaining));
    let turn = AcpTurn {
        selection,
        timeout,
        system_prompt,
        messages,
        tools,
        mcp_servers,
        progress,
    };
    let mut conn = {
        let mut pool = pool_mutex
            .lock()
            .map_err(|_| "ACP connection pool lock poisoned".to_string())?;
        pool.take(spec, turn.session_scope())
    };

    let (reused, mut conn) = match conn.take() {
        Some(existing) => {
            crate::studio_log::log(
                "ACP",
                format!(
                    "reusing warm worker pid={} binary={}",
                    existing.child.id(),
                    spec.program.display()
                ),
            );
            (true, existing)
        }
        None => (
            false,
            AcpConnection::spawn_and_initialize(spec, timeout, progress)?,
        ),
    };

    let mut turn_result = conn.execute_turn(&turn);
    if reused
        && let Err(err) = &turn_result
        && err.contains("before session/prompt")
        && progress.is_none_or(|progress| progress.check().is_ok())
    {
        crate::studio_log::log(
            "ACP",
            format!(
                "warm worker pid={} died before prompt; respawning once ({})",
                conn.child.id(),
                crate::studio_log::summarize_text(err, 120)
            ),
        );
        drop(conn);
        conn = AcpConnection::spawn_and_initialize(spec, timeout, progress)?;
        turn_result = conn.execute_turn(&turn);
    }
    if turn_result.is_ok()
        && conn.is_alive()
        && (conn.supports_close || conn.sessions_started < 8)
        && let Ok(mut pool) = pool_mutex.lock()
    {
        pool.put(spec.clone(), conn);
    } else if let Err(err) = &turn_result {
        crate::studio_log::log(
            "ACP",
            format!(
                "evicting worker pid={} after error: {}",
                conn.child.id(),
                crate::studio_log::summarize_text(err, 180)
            ),
        );
    }
    // On error or dead connection, `conn` drops here and kills/reaps the child process.
    turn_result
}

impl AcpPool {
    fn take(&mut self, spec: &AcpLaunchSpec, conversation: Option<&str>) -> Option<AcpConnection> {
        let now = Instant::now();
        let list = self.idle.get_mut(spec)?;
        while let Some(index) = list
            .iter()
            .rposition(|(conn, _)| {
                conn.session
                    .as_ref()
                    .is_some_and(|session| conversation == Some(&session.conversation))
            })
            .or_else(|| list.iter().rposition(|(conn, _)| conn.session.is_none()))
        {
            let (mut conn, last_used) = list.remove(index);
            if now.duration_since(last_used) <= ACP_IDLE_TTL && conn.is_alive() {
                return Some(conn);
            }
        }
        None
    }

    fn put(&mut self, spec: AcpLaunchSpec, conn: AcpConnection) {
        let now = Instant::now();
        self.evict_stale(now);
        let total_idle: usize = self.idle.values().map(Vec::len).sum();
        if total_idle >= MAX_TOTAL_IDLE_CONNECTIONS
            && let Some(oldest_key) = self
                .idle
                .iter()
                .filter_map(|(k, v)| v.first().map(|(_, t)| (k.clone(), *t)))
                .min_by_key(|(_, t)| *t)
                .map(|(k, _)| k)
            && let Some(vec) = self.idle.get_mut(&oldest_key)
            && !vec.is_empty()
        {
            vec.remove(0);
        }
        let entry = self.idle.entry(spec).or_default();
        while entry.len() >= MAX_IDLE_CONNECTIONS_PER_KEY {
            entry.remove(0);
        }
        entry.push((conn, now));
    }

    fn evict_stale(&mut self, now: Instant) {
        for list in self.idle.values_mut() {
            list.retain_mut(|(conn, last_used)| {
                now.duration_since(*last_used) <= ACP_IDLE_TTL && conn.is_alive()
            });
        }
        self.idle.retain(|_, list| !list.is_empty());
    }
}

pub(crate) struct AcpConnection {
    child: Child,
    stdin: ChildStdin,
    stdout: BoundedLineChannel,
    stderr_tail: Arc<Mutex<String>>,
    next_id: u64,
    supports_close: bool,
    capabilities: AcpCapabilities,
    session: Option<RetainedSession>,
    sessions_started: usize,
}

impl Drop for AcpConnection {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl AcpConnection {
    fn spawn_and_initialize(
        spec: &AcpLaunchSpec,
        timeout: Duration,
        progress: Option<&RunProgress>,
    ) -> Result<Self, String> {
        crate::studio_log::log(
            "ACP",
            format!("spawning worker program={}", spec.program.display()),
        );
        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args)
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if spec.codex_read_only {
            cmd.env("INITIAL_AGENT_MODE", "read-only").env(
                "CODEX_CONFIG",
                r#"{"sandbox_mode":"read-only","approval_policy":"on-request"}"#,
            );
        }
        crate::runtime::hide_console(&mut cmd);

        let mut child = cmd.spawn().map_err(|e| {
            format!(
                "failed launching ACP agent '{}': {e}",
                spec.program.display()
            )
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or("ACP agent stdin pipe unavailable")?;
        let stdout = child
            .stdout
            .take()
            .ok_or("ACP agent stdout pipe unavailable")?;
        let stderr = child.stderr.take();

        let stdout = BoundedLineChannel::spawn(stdout, MAX_ACP_LINE_BYTES);

        let stderr_tail = Arc::new(Mutex::new(String::new()));
        if let Some(err_pipe) = stderr {
            let tail_ref = Arc::clone(&stderr_tail);
            std::thread::spawn(move || {
                use std::io::Read;
                let mut reader = err_pipe;
                let mut chunk = [0u8; 2048];
                while let Ok(n) = reader.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    let piece = String::from_utf8_lossy(&chunk[..n]);
                    if let Ok(mut guard) = tail_ref.lock() {
                        guard.push_str(&piece);
                        if guard.len() > MAX_ACP_STDERR_BYTES {
                            let trim_from = guard.len() - MAX_ACP_STDERR_BYTES;
                            let mut idx = trim_from;
                            while !guard.is_char_boundary(idx) && idx < guard.len() {
                                idx += 1;
                            }
                            guard.drain(..idx);
                        }
                    }
                }
            });
        }

        let mut conn = Self {
            child,
            stdin,
            stdout,
            stderr_tail,
            next_id: 1,
            supports_close: false,
            capabilities: AcpCapabilities::default(),
            session: None,
            sessions_started: 0,
        };
        conn.initialize(timeout, progress)?;
        Ok(conn)
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    fn stderr_snippet(&self) -> String {
        let raw = self
            .stderr_tail
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let cleaned = crate::studio_log::scrub_log_text(raw.trim());
        cleaned.chars().take(300).collect()
    }

    fn send_json(&mut self, value: &Value) -> Result<(), String> {
        let mut line =
            serde_json::to_string(value).map_err(|e| format!("serializing ACP JSON: {e}"))?;
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| self.format_io_err("writing to ACP agent", &e.to_string()))
    }

    fn format_io_err(&self, context: &str, detail: &str) -> String {
        let stderr = self.stderr_snippet();
        if stderr.is_empty() {
            format!("{context}: {detail}")
        } else {
            format!("{context}: {detail} ({stderr})")
        }
    }

    fn read_json(
        &self,
        deadline: Instant,
        progress: Option<&RunProgress>,
    ) -> Result<Value, String> {
        loop {
            if let Some(progress) = progress {
                progress.check()?;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("ACP agent request timed out".into());
            }
            let wait = if progress.is_some() {
                remaining.min(Duration::from_millis(50))
            } else {
                remaining
            };
            match self.stdout.receive(wait) {
                Ok(Ok(Some(line))) if line.trim().is_empty() => continue,
                Ok(Ok(Some(line))) => {
                    let message: Value = serde_json::from_str(&line)
                        .map_err(|e| format!("invalid JSON-RPC message from ACP agent: {e}"))?;
                    if message["jsonrpc"] != "2.0" {
                        return Err("ACP agent sent a message without JSON-RPC 2.0".into());
                    }
                    return Ok(message);
                }
                Ok(Err(err)) => return Err(self.format_io_err("ACP agent stream error", &err)),
                Err(RecvTimeoutError::Timeout) => continue,
                Ok(Ok(None)) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(self.format_io_err("ACP agent closed connection", "EOF"));
                }
            }
        }
    }

    fn handle_agent_request(&mut self, msg: &Value) -> Result<(), String> {
        let Some(req_id) = msg.get("id") else {
            return Ok(());
        };
        let method = msg
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if method == "session/request_permission" {
            let selected_id = msg
                .pointer("/params/options")
                .and_then(Value::as_array)
                .and_then(|opts| {
                    opts.iter()
                        .find(|option| option["kind"] == "reject_once")
                        .and_then(|option| option["optionId"].as_str())
                });
            crate::studio_log::log("ACP", "denied adapter permission request");
            let outcome = match selected_id {
                Some(option_id) => json!({ "outcome": "selected", "optionId": option_id }),
                None => json!({ "outcome": "cancelled" }),
            };
            self.send_json(&json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": { "outcome": outcome }
            }))
        } else {
            self.send_json(&json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32601, "message": "client capabilities disabled" }
            }))
        }
    }

    fn wait_for_response(&mut self, req_id: u64, deadline: Instant) -> Result<Value, String> {
        self.wait_for_response_with_progress(req_id, deadline, None)
    }

    fn wait_for_response_with_progress(
        &mut self,
        req_id: u64,
        deadline: Instant,
        progress: Option<&RunProgress>,
    ) -> Result<Value, String> {
        loop {
            let msg = self.read_json(deadline, progress)?;
            if msg.get("id").and_then(Value::as_u64) == Some(req_id) && msg.get("method").is_none()
            {
                if let Some(err) = msg.get("error") {
                    let message = err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("ACP request failed");
                    return Err(format!(
                        "ACP error: {}",
                        crate::studio_log::summarize_text(message, 220)
                    ));
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
            if msg.get("id").is_some() && msg.get("method").is_some() {
                self.handle_agent_request(&msg)?;
            }
        }
    }

    fn initialize(
        &mut self,
        timeout: Duration,
        progress: Option<&RunProgress>,
    ) -> Result<(), String> {
        let id = self.alloc_id();
        let deadline = Instant::now() + timeout;
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": {},
                "clientInfo": {
                    "name": "qa-forge",
                    "version": "0.1.0"
                }
            }
        }))?;
        let result = self.wait_for_response_with_progress(id, deadline, progress)?;
        if result["protocolVersion"].as_u64() != Some(1) {
            return Err("ACP adapter did not negotiate supported protocol version 1".into());
        }
        self.supports_close = result
            .pointer("/agentCapabilities/sessionCapabilities/close")
            .is_some()
            || result
                .pointer("/agentCapabilities/session_capabilities/close")
                .is_some();
        self.capabilities = AcpCapabilities::from_initialize(&result);
        crate::studio_log::log(
            "ACP",
            format!(
                "initialized worker pid={} supports_close={}",
                self.child.id(),
                self.supports_close
            ),
        );
        Ok(())
    }

    fn open_session(
        &mut self,
        mcp_servers: &[Value],
        deadline: Instant,
        progress: Option<&RunProgress>,
    ) -> Result<(String, Value), String> {
        let cwd = std::env::temp_dir().to_string_lossy().into_owned();

        if !mcp_servers.is_empty() {
            crate::studio_log::log(
                "ACP",
                format!(
                    "attaching {} custom MCP server(s) to session",
                    mcp_servers.len()
                ),
            );
        }

        let new_id = self.alloc_id();
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": new_id,
            "method": "session/new",
            "params": {
                "cwd": cwd,
                "mcpServers": mcp_servers
            }
        }))
        .map_err(|e| format!("{e} (before session/prompt)"))?;
        let session_result = self
            .wait_for_response_with_progress(new_id, deadline, progress)
            .map_err(|e| {
                if e.contains("closed connection") {
                    format!("{e} (before session/prompt)")
                } else {
                    e
                }
            })?;
        let session_id = session_result
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or("ACP session/new response missing sessionId")?
            .to_string();
        self.sessions_started += 1;

        Ok((session_id, session_result))
    }

    fn close_session(&mut self, session_id: &str) {
        if self.supports_close {
            let close_id = self.alloc_id();
            let close_deadline = Instant::now() + Duration::from_secs(2);
            if self
                .send_json(&json!({
                    "jsonrpc": "2.0",
                    "id": close_id,
                    "method": "session/close",
                    "params": { "sessionId": session_id }
                }))
                .is_ok()
            {
                let _ = self.wait_for_response(close_id, close_deadline);
            }
        }
    }

    fn cancel_prompt(&mut self, session_id: &str, prompt_id: u64) {
        if self
            .send_json(&json!({
                "jsonrpc": "2.0",
                "method": "session/cancel",
                "params": { "sessionId": session_id }
            }))
            .is_ok()
        {
            let _ = self.wait_for_response(prompt_id, Instant::now() + Duration::from_millis(300));
        }
    }

    fn execute_turn(&mut self, turn: &AcpTurn<'_>) -> Result<ProviderResponse, String> {
        let AcpTurn {
            selection,
            timeout,
            system_prompt,
            messages,
            tools,
            mcp_servers,
            progress,
        } = *turn;
        let images: Vec<_> = messages
            .iter()
            .filter_map(|message| message.image.as_ref())
            .collect();
        if !images.is_empty() && !self.capabilities.prompt_images {
            return Err("The selected ACP adapter did not negotiate image input.".into());
        }
        let retained = self.session.take();
        let setup_started = Instant::now();
        let reuse = retained
            .as_ref()
            .is_some_and(|session| session.matches(turn));
        let hard_deadline =
            Instant::now() + timeout.saturating_mul(2).min(Duration::from_secs(180));
        let session_id = if reuse {
            retained
                .ok_or("ACP session was unavailable for continuation")?
                .id
        } else {
            if let Some(session) = retained {
                self.close_session(&session.id);
            }
            let setup_deadline = hard_deadline;
            let (id, session_result) = self.open_session(mcp_servers, setup_deadline, progress)?;
            if let Err(error) =
                self.apply_selection(&id, &session_result, selection, setup_deadline)
            {
                self.close_session(&id);
                return Err(error);
            }
            id
        };
        if let Some(progress) = progress {
            progress.check()?;
        }

        let prompt_started = Instant::now();
        let mut deadline = hard_deadline;
        let prompt_text = if reuse && messages.last().is_some_and(|m| m.role == ChatRole::User) {
            messages
                .last()
                .map_or_else(String::new, |message| message.content.clone())
        } else {
            build_acp_prompt(system_prompt, messages, tools)?
        };
        if prompt_text.chars().count() > MAX_ACP_PROMPT_CHARS {
            return Err("ACP context limit exceeded".into());
        }
        crate::studio_log::log(
            "ACP",
            format!(
                "session/prompt native_session_reused={} model={} prompt_chars={} setup_ms={} timeout_ms={}",
                reuse,
                selection.model,
                prompt_text.chars().count(),
                setup_started.elapsed().as_millis(),
                timeout.as_millis()
            ),
        );
        let mut prompt = vec![json!({"type":"text", "text": prompt_text})];
        prompt.extend(images.into_iter().map(|image| {
            json!({
                "type":"image", "mimeType":"image/png", "data":image.0
            })
        }));
        let prompt_id = self.alloc_id();
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": prompt_id,
            "method": "session/prompt",
            "params": {
                "sessionId": session_id,
                "prompt": prompt
            }
        }))?;

        let mut reply_text = String::new();
        let prompt_result = loop {
            let msg = match self.read_json(deadline, progress) {
                Ok(m) => m,
                Err(err)
                    if err == "ACP agent request timed out"
                        || progress.is_some_and(|progress| progress.check().is_err()) =>
                {
                    self.cancel_prompt(&session_id, prompt_id);
                    return Err(err);
                }
                Err(err) => return Err(err),
            };
            if msg.get("id").and_then(Value::as_u64) == Some(prompt_id)
                && msg.get("method").is_none()
            {
                if let Some(err) = msg.get("error") {
                    let message = err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("ACP session/prompt failed");
                    return Err(format!(
                        "ACP error: {}",
                        crate::studio_log::summarize_text(message, 220)
                    ));
                }
                break msg.get("result").cloned().unwrap_or(Value::Null);
            }
            if msg.get("id").is_some() && msg.get("method").is_some() {
                self.handle_agent_request(&msg)?;
                continue;
            }
            if msg.get("method").and_then(Value::as_str) == Some("session/update")
                && msg.pointer("/params/sessionId").and_then(Value::as_str) == Some(&session_id)
                && let Some(update) = msg.pointer("/params/update")
            {
                let kind = update
                    .get("sessionUpdate")
                    .or_else(|| update.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if matches!(
                    kind,
                    "agent_message_chunk"
                        | "agent_thought_chunk"
                        | "tool_call"
                        | "tool_call_update"
                ) {
                    // Refresh idle deadline while the agent actively streams output, bounded by hard_deadline.
                    deadline = (Instant::now() + timeout).min(hard_deadline);
                }
                if kind == "agent_message_chunk" {
                    append_acp_content_text(&mut reply_text, update.get("content"));
                    if reply_text.len() > MAX_ACP_REPLY_BYTES {
                        return Err("ACP reply exceeded size limit".into());
                    }
                    if let Some(progress) = progress {
                        progress.preview_message(&reply_text);
                    }
                }
            }
        };

        if prompt_result["stopReason"] == "cancelled" {
            return Err("Request stopped.".into());
        }

        if reply_text.is_empty()
            && let Some(fallback) = prompt_result
                .get("text")
                .or_else(|| prompt_result.get("response"))
                .and_then(Value::as_str)
        {
            reply_text.push_str(fallback);
        }
        if reply_text.len() > MAX_ACP_REPLY_BYTES {
            return Err("ACP reply exceeded size limit".into());
        }

        let usage_obj = prompt_result
            .get("usage")
            .or_else(|| prompt_result.pointer("/_meta/usage"));
        let usage = TokenUsage {
            // ACP v1 does not define the scope of adapter-specific result counters.
            // A new session has no earlier prompts that can contribute to its total.
            reported: !reuse && usage_obj.is_some_and(Value::is_object),
            input_tokens: usage_obj
                .and_then(|u| u.get("inputTokens").or_else(|| u.get("input_tokens")))
                .and_then(Value::as_u64)
                .unwrap_or(0),
            output_tokens: usage_obj
                .and_then(|u| u.get("outputTokens").or_else(|| u.get("output_tokens")))
                .and_then(Value::as_u64)
                .unwrap_or(0),
            reasoning_tokens: usage_obj
                .and_then(|u| {
                    u.get("thoughtTokens")
                        .or_else(|| u.get("thinking_tokens"))
                        .or_else(|| u.get("reasoningTokens"))
                })
                .and_then(Value::as_u64)
                .unwrap_or(0),
        };
        let finish_reason = prompt_result
            .get("stopReason")
            .or_else(|| prompt_result.get("stop_reason"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| Some("end_turn".to_string()));

        let tool_calls = parse_acp_tool_calls(&reply_text, tools)?;
        let (final_text, finish_reason) = if !tool_calls.is_empty() {
            (String::new(), Some("tool_calls".to_string()))
        } else {
            (reply_text, finish_reason)
        };

        if let Some(conversation) = turn.session_scope()
            && finish_reason.as_deref() == Some("end_turn")
            && !final_text.trim().is_empty()
            && let Some(user) = messages.last()
        {
            let answer = crate::run_progress::public_message(&final_text);
            self.session = Some(RetainedSession {
                conversation: conversation.into(),
                id: session_id.clone(),
                model: selection.model.into(),
                reasoning: selection.reasoning.map(str::to_owned),
                instructions: system_prompt.to_owned(),
                user: user.content.chars().take(800).collect(),
                assistant: answer.chars().take(1_800).collect(),
            });
        } else {
            self.close_session(&session_id);
        }

        crate::studio_log::log(
            "ACP",
            format!(
                "session/prompt completed elapsed={}ms reply_chars={} tool_calls={} finish={}",
                prompt_started.elapsed().as_millis(),
                final_text.chars().count(),
                tool_calls.len(),
                finish_reason.as_deref().unwrap_or("end_turn")
            ),
        );

        Ok(ProviderResponse {
            text: final_text,
            tool_calls,
            usage,
            finish_reason,
        })
    }
}

fn append_acp_content_text(out: &mut String, content: Option<&Value>) {
    let Some(val) = content else {
        return;
    };
    if let Some(arr) = val.as_array() {
        for item in arr {
            append_acp_content_text(out, Some(item));
        }
        return;
    }
    if val.get("type").and_then(Value::as_str) == Some("text")
        && let Some(text) = val.get("text").and_then(Value::as_str)
    {
        out.push_str(text);
    } else if let Some(text) = val.as_str() {
        out.push_str(text);
    }
}

#[test]
#[ignore = "requires the installed Codex ACP adapter"]
fn installed_codex_acp_initializes_in_read_only_mode() -> Result<(), String> {
    let spec = resolve_acp_launch_spec(ProviderKind::CodexAcp, "acp://codex-acp")?;
    assert!(spec.codex_read_only);
    let _connection = AcpConnection::spawn_and_initialize(&spec, Duration::from_secs(15), None)?;
    Ok(())
}

#[test]
#[ignore = "requires an installed, authenticated Codex ACP adapter"]
fn installed_codex_acp_advertises_model_options() -> Result<(), String> {
    let config = ProviderConfig::from_env_and_dotenv(Some(ProviderKind::CodexAcp), None, None)?;
    let options = discover_model_options(&config, None)?;
    assert!(options.configuration_error.is_none(), "{options:?}");
    assert!(!options.models.is_empty(), "{options:?}");
    assert!(!options.reasoning.is_empty(), "{options:?}");
    Ok(())
}

#[test]
#[ignore = "requires the installed Antigravity ACP adapter"]
fn installed_antigravity_acp_advertises_model_options() -> Result<(), String> {
    let config = ProviderConfig::from_env_and_dotenv(Some(ProviderKind::AgyAcp), None, None)?;
    let options = discover_model_options(&config, Some("default"))?;
    assert!(!options.models.is_empty(), "{options:?}");
    let configured = discover_model_options(&config, None)?;
    assert!(configured.configuration_error.is_none(), "{configured:?}");
    if config.model == "gemini-4-hydrogen-low"
        && options
            .models
            .iter()
            .any(|model| model.id == "gemini-4-hydrogen")
    {
        assert_eq!(
            configured.current_model.as_deref(),
            Some("gemini-4-hydrogen")
        );
        assert_eq!(configured.current_reasoning.as_deref(), Some("low"));
    }
    let chosen = discover_model_options(&config, Some(&options.models[0].id))?;
    assert!(chosen.configuration_error.is_none(), "{chosen:?}");
    eprintln!(
        "Antigravity: {} model choices, {} separate reasoning levels",
        options.models.len(),
        chosen.reasoning.len()
    );
    Ok(())
}

#[cfg(test)]
#[test]
fn b04_acp_rejects_whole_malformed_batches() {
    let tools = super::tools::ToolRegistry::definitions();
    let good = json!({"name":"pilot_report","id":"one","arguments":{}});
    for bad in [
        good.clone(),
        json!({"name":"pilot_report","arguments":{}}),
        json!({"id":"two","arguments":{}}),
        json!({"id":"two","name":"pilot_report","arguments":[]}),
        json!({"id":" ","name":"pilot_report","arguments":{}}),
    ] {
        assert!(
            parse_acp_tool_calls(&json!({"tool_calls":[good,bad]}).to_string(), &tools).is_err()
        );
    }
    assert!(
        build_acp_prompt("sys", &[ChatMessage::user("x".repeat(32001))], &[])
            .unwrap_err()
            .contains("context limit")
    );
}
