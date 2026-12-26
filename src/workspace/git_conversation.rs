//! Revision-bound evidence and scoped read-only tools for QA Chat.
use super::{
    TrackedProvider, model_context_allowed, project_prompt_client, project_prompts_allowed,
    select_git_ranges,
};
use crate::{
    agent::{
        AgentSession, AgentTools, AutoApproveReadOnly,
        budget::AgentBudget,
        provider::{
            ChatMessage, ChatRole, MultiProviderClient, ProviderAdapter, ProviderConfig,
            ProviderKind, ProviderResponse, ToolDefinition,
        },
    },
    gitops::{
        func_diff::{
            self, BlobReadOutcome, FunctionChangeKind, FunctionDiffReport, RawChangedFile,
        },
        types::GitOid,
    },
    qa_workflow::QaTurnContext,
    run_progress::{RunProgress, ToolOutcome},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fmt::Write,
    path::{Path, PathBuf},
    time::Instant,
};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GitRange {
    pub base: String,
    pub head: String,
}

#[derive(Serialize)]
pub struct GitChatReply {
    pub text: String,
    pub ranges: Vec<GitRange>,
    pub evidence: Vec<SourceReference>,
    pub drafts: Vec<TestDraft>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TestDraft {
    title: String,
    objective: String,
    preconditions: String,
    data: String,
    steps: Vec<String>,
    expected: String,
    priority: Priority,
    layer: TestLayer,
    assumption: String,
    evidence: Vec<usize>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Priority {
    High,
    Medium,
    Low,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum TestLayer {
    Unit,
    Integration,
    Api,
    Browser,
    Desktop,
    Visual,
    Manual,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Synthesis {
    answer: String,
    #[serde(default)]
    drafts: Vec<TestDraft>,
}

fn validate_synthesis(text: &str, evidence_count: usize) -> Result<Synthesis, String> {
    let mut result: Synthesis = serde_json::from_str(super::extract_json_payload(text))
        .map_err(|_| "The model returned an invalid investigation response.")?;
    if result.answer.trim().is_empty()
        || result.answer.len() > 4_800
        || result.answer.contains("```")
        || result.answer.lines().any(|line| {
            let line = line.trim_start();
            line.starts_with("diff --git ") || line.starts_with("~~~")
        })
        || result.drafts.len() > 8
    {
        return Err("The model response had no concise explanation.".into());
    }
    let mut titles = std::collections::BTreeSet::new();
    for draft in &result.drafts {
        let valid_text = |value: &str| !value.trim().is_empty() && value.len() <= 500;
        if ![
            &draft.title,
            &draft.objective,
            &draft.data,
            &draft.preconditions,
            &draft.expected,
            &draft.assumption,
        ]
        .into_iter()
        .all(|value| valid_text(value))
            || !titles.insert(draft.title.trim().to_ascii_lowercase())
            || draft.steps.is_empty()
            || draft.steps.len() > 8
            || !draft.steps.iter().all(|step| valid_text(step))
            || draft.evidence.is_empty()
            || draft
                .evidence
                .iter()
                .any(|index| *index == 0 || *index > evidence_count)
        {
            return Err(
                "A test draft was duplicated, incomplete, or cited unavailable source evidence."
                    .into(),
            );
        }
    }
    result.answer = crate::run_progress::public_message(&result.answer);
    if result.answer.trim().is_empty() {
        return Err("The model returned no user-facing analysis.".into());
    }
    for draft in &mut result.drafts {
        draft.title = crate::studio_log::scrub_log_text(&draft.title);
        draft.objective = crate::studio_log::scrub_log_text(&draft.objective);
        draft.preconditions = crate::studio_log::scrub_log_text(&draft.preconditions);
        draft.data = crate::studio_log::scrub_log_text(&draft.data);
        draft.expected = crate::studio_log::scrub_log_text(&draft.expected);
        draft.assumption = crate::studio_log::scrub_log_text(&draft.assumption);
        for step in &mut draft.steps {
            *step = crate::studio_log::scrub_log_text(step);
        }
    }
    Ok(result)
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceReference {
    pub revision: String,
    pub path: String,
    pub symbol: String,
    pub first_line: usize,
    pub last_line: usize,
}

const MAX_PATCHES: usize = 4;
const PATCH_TOOL: &str = "inspect_changed_file";
const IMPACT_TOOL: &str = "trace_git_impact";

pub(crate) fn relevant(question: &str) -> bool {
    working_scope(question).is_some()
        || question
            .split(|ch: char| !ch.is_alphanumeric())
            .any(crate::agent::project_chat::is_git_history_word)
}

fn working_scope(question: &str) -> Option<(&'static str, Option<&'static str>)> {
    let text = question.to_ascii_lowercase();
    let words: Vec<_> = text.split(|ch: char| !ch.is_alphanumeric()).collect();
    if words.contains(&"unstaged") {
        Some(("Unstaged tracked changes", None))
    } else if words.contains(&"staged") {
        Some(("Staged changes", Some("--cached")))
    } else if text.contains("working tree")
        || text.contains("working-tree")
        || words.contains(&"uncommitted")
    {
        Some(("Tracked changes since HEAD", Some("HEAD")))
    } else {
        None
    }
}

pub fn refers_to_git_context(question: &str) -> bool {
    let lower = question.to_ascii_lowercase();
    let words: Vec<_> = lower.split(|ch: char| !ch.is_alphanumeric()).collect();
    if words
        .iter()
        .any(|w| matches!(*w, "run" | "execute" | "replay" | "retry"))
    {
        return false;
    }
    words.iter().any(|w| {
        matches!(
            *w,
            "changed"
                | "changes"
                | "difference"
                | "differences"
                | "affected"
                | "impact"
                | "break"
                | "regression"
                | "evidence"
        )
    }) || words.contains(&"test") && words.contains(&"cases")
        || words.iter().any(|w| matches!(*w, "earlier" | "latest")) && words.contains(&"commit")
}

fn git_info(root: &Path, arguments: &[&str], maximum: usize) -> Result<(String, bool), String> {
    let output = func_diff::run_sanitized_git(
        root,
        &["-c", "core.fsmonitor=false"]
            .into_iter()
            .chain(arguments.iter().copied())
            .map(str::to_owned)
            .collect::<Vec<_>>(),
        maximum,
    )?;
    if output.exit_code != Some(0) && !output.stdout_exceeded {
        return Err("Git could not read repository information.".into());
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    Ok((text, output.stdout_exceeded))
}

fn check_repository_root(root: &Path) -> Result<(), String> {
    let (prefix, clipped) = git_info(root, &["rev-parse", "--show-prefix"], 4_096)?;
    if clipped || !prefix.trim().is_empty() {
        return Err("Open the repository root to investigate its Git history.".into());
    }
    Ok(())
}

pub(super) fn investigate(
    root: &Path,
    question: &str,
    history: &[QaTurnContext],
    prior: &[GitRange],
    config: Result<ProviderConfig, String>,
    progress: &RunProgress,
) -> Result<GitChatReply, String> {
    progress.phase("Resolving Git revisions")?;
    check_repository_root(root)?;
    if let Some((label, mode)) = working_scope(question) {
        progress.phase("Reading the requested working-tree comparison")?;
        let mut args = vec![
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--name-only",
            "-z",
        ];
        args.extend(mode);
        args.push("--");
        let (paths, clipped) = git_info(root, &args, 24_000)?;
        let count = paths.bytes().filter(|&byte| byte == 0).count();
        let summary = match (count, clipped) {
            (0, false) => "There are no tracked file changes in this comparison.".into(),
            (0, true) => "Changes exceed the local file listing limit.".into(),
            (1, false) => "One tracked file changed.".into(),
            (_, true) => format!("At least {count} tracked files changed."),
            (_, false) => format!("{count} tracked files changed."),
        };
        return Ok(GitChatReply {
            text: format!(
                "## {label}\n\n{summary}\n\nOpen **GitOps Diff** to inspect the details."
            ),
            ranges: Vec::new(),
            evidence: Vec::new(),
            drafts: Vec::new(),
        });
    }
    let go = config
        .as_ref()
        .is_ok_and(|config| config.provider == ProviderKind::OpenCodeGo);
    let client = git_prompt_client(config);
    let mut gaps = Vec::new();
    let requested = if prior.is_empty() {
        select_git_ranges(&question.to_ascii_lowercase(), question)
    } else {
        if prior.len() > 3 {
            return Err("Too many saved Git ranges.".into());
        }
        prior
            .iter()
            .map(|range| (range.base.clone(), range.head.clone()))
            .collect()
    };
    // Pin HEAD once for adjacent first-parent comparisons even if the branch moves mid-turn.
    let head = func_diff::resolve_commit_oid_local(root, "HEAD")?;
    let mut ranges = Vec::new();
    for (base, candidate) in requested {
        progress.check()?;
        let resolve = |revision: &str| -> Result<GitOid, String> {
            if !prior.is_empty() {
                GitOid::parse(revision)?;
            }
            if revision == "HEAD" || revision.starts_with("HEAD~") {
                func_diff::resolve_commit_oid_local(
                    root,
                    &format!("{}{}", head.as_str(), &revision[4..]),
                )
            } else {
                func_diff::resolve_commit_oid_local(root, revision)
            }
        };
        match (resolve(&base), resolve(&candidate)) {
            (Ok(base), Ok(head)) => ranges.push(GitRange { base: base.as_str().into(), head: head.as_str().into() }),
            _ => gaps.push(format!("Could not compare {base} with {candidate}. The revision or parent may be missing locally.")),
        }
    }
    if ranges.is_empty() {
        return Ok(GitChatReply {
            text: gaps.join("\n\n"),
            ranges,
            evidence: Vec::new(),
            drafts: Vec::new(),
        });
    }

    progress.phase("Reading committed changes")?;
    let mut views = Vec::new();
    let mut evidence = Vec::new();
    for range in &ranges {
        progress.check()?;
        let changes = ChangeSet::read(root, range, client.is_ok())?;
        let symbols = changes
            .symbols
            .as_ref()
            .map(|diff| diff.entries.as_slice())
            .unwrap_or_default();
        for entry in symbols.iter().take(10) {
            let (revision, path, first, last) = match (entry.start_line_after, entry.end_line_after)
            {
                (Some(first), Some(last)) => (&range.head, &entry.path, first, last),
                _ => {
                    let Some(first) = entry.start_line_before else {
                        continue;
                    };
                    (
                        &range.base,
                        entry.previous_path.as_ref().unwrap_or(&entry.path),
                        first,
                        entry.end_line_before.unwrap_or(first),
                    )
                }
            };
            if preview_priority(path) == 3 {
                continue;
            }
            evidence.push(SourceReference {
                revision: revision.clone(),
                path: path.clone(),
                symbol: entry.name.clone(),
                first_line: first,
                last_line: last,
            });
        }
        views.push(changes);
    }
    let combined = if let (Some(first), Some(last)) = (ranges.first(), ranges.last())
        && client.is_ok()
        && ranges.len() > 1
        && ranges.windows(2).all(|pair| pair[0].head == pair[1].base)
    {
        progress.check()?;
        match ChangeSet::read(
            root,
            &GitRange {
                base: first.base.clone(),
                head: last.head.clone(),
            },
            false,
        ) {
            Ok(view) => Some(view),
            Err(_) => {
                gaps.push("The combined comparison could not be read.".into());
                None
            }
        }
    } else {
        None
    };
    let mut drafts = Vec::new();
    let text = match client {
        Ok((client, data_class, history_allowed)) => {
            let branch = git_info(root, &["symbolic-ref", "--quiet", "--short", "HEAD"], 4_096)
                .map_or_else(
                    |_| "detached HEAD".into(),
                    |(branch, _)| branch.trim().to_owned(),
                );
            let net = combined.as_ref().or_else(|| views.last());
            let tools = GitTools {
                root: root.into(),
                views: views.clone(),
                impact: net.and_then(|view| view.symbols.clone()),
            };
            let input = json!({
                "question": question,
                "history": if history_allowed {
                    history.iter().rev().take(7).map(|turn| crate::qa_catalog::conversations::bounded(&turn.prompt, 240)).collect::<Vec<_>>()
                } else {
                    Vec::new()
                },
                "branch": branch,
                "comparisons": views.iter().map(ChangeSet::model_evidence).collect::<Vec<_>>(), "coverage_gaps": gaps,
                "source_references": evidence.iter().enumerate().map(|(index, reference)| json!({"id":index+1,"source":reference})).collect::<Vec<_>>(),
                "combined": combined.as_ref().map(|view| json!({"comparison":view.label(), "changed_entries":view.files.len()})),
            });
            let reply = run_synthesis(
                GitSynthesisProvider {
                    provider: TrackedProvider {
                        client,
                        progress,
                        phase: "Interpreting Git evidence",
                    },
                    go,
                },
                tools,
                &input,
                progress,
                data_class,
            );
            progress.check()?;
            if let Ok(turn) = &reply
                && turn.failure.is_some()
            {
                return Ok(GitChatReply {
                    text: local_summary(&views, &gaps, &turn.reply),
                    ranges,
                    evidence,
                    drafts,
                });
            }
            match reply.and_then(|turn| validate_synthesis(&turn.reply, evidence.len())) {
                Ok(reply) => {
                    drafts = reply.drafts;
                    reply.answer
                }
                Err(_) => {
                    crate::studio_log::log("WORKSPACE", "Git synthesis fell back");
                    local_summary(
                        &views,
                        &gaps,
                        "The model did not complete the Git analysis. Check the selected model or account access in Settings.",
                    )
                }
            }
        }
        Err(reason) => local_summary(&views, &gaps, reason),
    };
    Ok(GitChatReply {
        text,
        ranges,
        evidence,
        drafts,
    })
}

fn git_prompt_client(
    config: Result<ProviderConfig, String>,
) -> Result<(MultiProviderClient, &'static str, bool), &'static str> {
    let config = config.map_err(|_| "Studio could not read the model provider configuration.")?;
    if !config.provider.is_local() && !config.allow_cloud {
        return Err("Cloud prompts are off in Settings.");
    }
    let go_git_allowed = config.provider == ProviderKind::OpenCodeGo
        && config
            .allowed_data_classes
            .iter()
            .any(|class| class == "opencode_go_project");
    if !project_prompts_allowed(&config) && !go_git_allowed {
        return Err(
            "The model provider has permission for other prompts only. Git evidence stays local.",
        );
    }
    if !go_git_allowed && !model_context_allowed(&config, super::privacy::GIT_DIFF_DATA_CLASS) {
        return Err("Cloud Git diff permission is off. Git evidence stays local.");
    }
    if !config.key_configured() && config.provider.default_key_env().is_some() {
        return Err("The selected model provider needs an API key in Settings.");
    }
    let data_class = if go_git_allowed {
        "opencode_go_project"
    } else {
        super::privacy::GIT_DIFF_DATA_CLASS
    };
    let history_allowed = model_context_allowed(&config, "conversation");
    let client = project_prompt_client(config);
    client
        .enforce_policy(data_class)
        .map_err(|_| "The selected model provider is outside the cloud allowlist.")?;
    Ok((client, data_class, history_allowed))
}

fn local_summary(views: &[ChangeSet], gaps: &[String], reason: &str) -> String {
    let mut out = String::from("## Local Git comparison\n\n");
    let pair = match views {
        [earlier, latest] if earlier.range.head == latest.range.base => {
            if earlier.scope != latest.scope {
                let _ = writeln!(
                    out,
                    "The earlier commit {}. The latest commit {}.\n",
                    earlier.scope.description(),
                    latest.scope.description()
                );
            } else {
                let _ = writeln!(out, "Here is what each of the last two commits changed.\n");
            }
            true
        }
        _ => false,
    };
    for (index, view) in views.iter().enumerate() {
        let label = match (pair, index) {
            (true, 0) => "Earlier commit".into(),
            (true, 1) => "Latest commit".into(),
            _ => format!("Comparison {}", index + 1),
        };
        view.describe(&mut out, &label);
    }
    for gap in gaps {
        let _ = writeln!(out, "{gap}\n");
    }
    let _ = write!(out, "Based on the committed files. {reason}");
    out
}

struct GitSynthesisProvider<P> {
    provider: P,
    go: bool,
}

impl<P: ProviderAdapter> ProviderAdapter for GitSynthesisProvider<P> {
    fn complete(
        &self,
        system_prompt: &str,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        data_class: &str,
    ) -> Result<ProviderResponse, String> {
        if self.go
            && messages
                .iter()
                .any(|message| message.role == ChatRole::Tool)
        {
            // Some Go models reject translated tool-result messages upstream.
            // Send the observed results as data for the final, tool-free reply.
            let history = crate::agent::provider::correlated(messages, true)?;
            let evidence = history
                .iter()
                .filter(|message| message.role == ChatRole::Tool)
                .map(|message| json!({"id":message.tool_call_id,"tool": message.tool_name, "result": message.content}))
                .collect::<Vec<_>>();
            let input = json!({"initial_request": messages.iter().rev().find(|message|message.role==ChatRole::User).map(|message| message.content.as_str()), "local_tool_evidence": evidence, "next_step": "Return the final answer using the evidence above."});
            return self.provider.complete(
                system_prompt,
                &[ChatMessage::user(crate::ai::scrub_secret(
                    &input.to_string(),
                    None,
                ))],
                &[],
                data_class,
            );
        }
        self.provider
            .complete(system_prompt, messages, tools, data_class)
    }
}

fn run_synthesis(
    provider: impl ProviderAdapter,
    tools: GitTools,
    input: &Value,
    progress: &RunProgress,
    data_class: &'static str,
) -> Result<crate::agent::AgentTurnResult, String> {
    let mut session = AgentSession::with_tools(provider, false, tools.clone())
        .with_data_class(data_class)
        .with_budget(AgentBudget {
            max_calls: 4,
            ..AgentBudget::default()
        })
        .with_system_prompt(include_str!("../../prompts/qa-chat/git-investigation.md"));
    let mut calls = Vec::new();
    session.run_turn_with_executor(
        &crate::ai::scrub_secret(&input.to_string(), None),
        &mut AutoApproveReadOnly,
        |name, args| {
            progress.check()?;
            if calls
                .iter()
                .any(|(tool, previous)| tool == name && previous == args)
            {
                return Err(
                    "This evidence was already returned. Use it or request a different file."
                        .into(),
                );
            }
            if calls.len() >= 3 {
                return Err("The evidence retrieval budget is exhausted.".into());
            }
            calls.push((name.to_owned(), args.clone()));
            let event = progress.tool_started(name);
            let start = Instant::now();
            let result = tools.execute(name, args);
            let outcome = if result.is_ok() {
                ToolOutcome::Completed
            } else {
                ToolOutcome::Error
            };
            progress.tool_finished(event, outcome, start.elapsed());
            progress.check()?;
            result
        },
    )
}

#[derive(Clone)]
struct ChangeSet {
    range: GitRange,
    files: Vec<RawChangedFile>,
    truncated: bool,
    scope: ChangeScope,
    symbols: Option<FunctionDiffReport>,
    subject: Option<String>,
    patches: Vec<(String, String)>,
}

impl ChangeSet {
    fn read(root: &Path, range: &GitRange, include_patches: bool) -> Result<Self, String> {
        let base = GitOid::parse(&range.base)?;
        let head = GitOid::parse(&range.head)?;
        let (mut files, truncated) = func_diff::list_changed_files(root, &base, &head, usize::MAX)?;
        files.sort_by_key(|file| preview_priority(&file.new_path));
        let scope = ChangeScope::from_files(&files, truncated);
        let symbols = if files.iter().any(|file| {
            preview_priority(&file.new_path) == 0
                || file
                    .old_path
                    .as_deref()
                    .is_some_and(|path| preview_priority(path) == 0)
        }) {
            func_diff::compare_repo_functions(root, &range.base, &range.head).ok()
        } else {
            None
        };
        let subject =
            crate::gitops::trajectory::commits_in_comparison(root, &range.base, &range.head)
                .ok()
                .and_then(|entries| entries.into_iter().find(|entry| entry.oid == range.head))
                .map(|entry| entry.subject);
        let patches = files
            .iter()
            .take(if include_patches { files.len() } else { 0 })
            .filter(|file| preview_priority(&file.new_path) < 3)
            .take(MAX_PATCHES)
            .filter_map(|file| {
                patch(root, range, file)
                    .ok()
                    .map(|content| (file.new_path.clone(), content))
            })
            .collect();
        Ok(Self {
            range: range.clone(),
            files,
            truncated,
            scope,
            symbols,
            subject,
            patches,
        })
    }

    fn label(&self) -> String {
        format!("{} → {}", &self.range.base[..8], &self.range.head[..8])
    }

    fn model_evidence(&self) -> Value {
        json!({
            "range": self.range, "commit_subject": self.subject.as_ref().map(|text| super::truncate_chars(text, 280)),
            "files": self.files.iter().take(30).map(|file| json!([file.status_char, file.old_path, file.new_path])).collect::<Vec<_>>(),
            "file_count": self.files.len(), "inventory_capped": self.truncated,
            "patches": self.patches.iter().map(|(path, data)| json!([path, super::truncate_chars(data, 650)])).collect::<Vec<_>>(),
            "symbols": self.symbols.as_ref().map(|report| report.entries.iter().take(10).map(|entry| json!([entry.path, entry.name, entry.change_kind])).collect::<Vec<_>>()),
            "symbol_count": self.symbols.as_ref().map(|report| report.entries.len()),
            "symbol_scan_capped": self.symbols.as_ref().is_some_and(|report| report.truncated),
            "patch_preview_count": self.patches.len(),
        })
    }

    fn describe(&self, out: &mut String, label: &str) {
        let _ = writeln!(out, "### {label}\n");
        let count = self.files.len();
        let files = if count == 1 { "file" } else { "files" };
        let minimum = if self.truncated { "At least " } else { "" };
        let _ = writeln!(
            out,
            "**{}** · {minimum}{count} {files}\n",
            self.scope.label()
        );
        if let Some(subject) = &self.subject {
            let subject = super::truncate_chars(&crate::studio_log::scrub_log_text(subject), 180);
            let _ = writeln!(
                out,
                "The commit message says “{}”.\n",
                markdown_text(&subject)
            );
        }
        let Some(entry) = self.symbols.as_ref().and_then(|diff| {
            diff.entries.iter().find(|entry| {
                preview_priority(&entry.path) < 3
                    && !matches!(
                        entry.name.as_str(),
                        "new" | "default" | "main" | "init" | "build"
                    )
            })
        }) else {
            return;
        };
        let action = match entry.change_kind {
            FunctionChangeKind::Added => "added",
            FunctionChangeKind::Removed => "removed",
            FunctionChangeKind::SignatureChanged => "changed the signature of",
            FunctionChangeKind::VisibilityChanged => "changed access to",
            FunctionChangeKind::BodyModified => "changed the implementation of",
            FunctionChangeKind::RenamedOrMoved => "renamed or moved",
        };
        let name = super::truncate_chars(&crate::studio_log::scrub_log_text(&entry.name), 70);
        let _ = writeln!(
            out,
            "For example, it {action} **{}** in {}.\n",
            markdown_text(&name),
            markdown_text(&super::truncate_chars(&entry.path, 100))
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChangeScope {
    Empty,
    Documentation,
    CodeAndDocumentation,
    Code,
    Project,
}

impl ChangeScope {
    fn from_files(files: &[RawChangedFile], truncated: bool) -> Self {
        if files.is_empty() {
            return Self::Empty;
        }
        let mut code = false;
        let mut docs = false;
        let mut other = truncated;
        for path in files.iter().flat_map(|file| {
            std::iter::once(file.new_path.as_str()).chain(file.old_path.as_deref())
        }) {
            match preview_priority(path) {
                0 => code = true,
                2 => docs = true,
                _ => other = true,
            }
        }
        match (code, docs, other) {
            (true, true, _) => Self::CodeAndDocumentation,
            (true, false, _) => Self::Code,
            (false, true, false) => Self::Documentation,
            _ => Self::Project,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Empty => "leaves the files unchanged",
            Self::Documentation => "updates documentation only",
            Self::CodeAndDocumentation => "changes source code and documentation",
            Self::Code => "includes source code changes",
            Self::Project => "changes project files",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Empty => "Same file contents",
            Self::Documentation => "Documentation only",
            Self::CodeAndDocumentation => "Code and documentation",
            Self::Code => "Source code changes",
            Self::Project => "Project file changes",
        }
    }
}

fn markdown_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(
            ch,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|' | '~'
        ) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

fn preview_priority(path: &str) -> u8 {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    if name.starts_with(".env")
        || name.ends_with(".lock")
        || name.ends_with("-lock.json")
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || lower
            .split('/')
            .any(|part| matches!(part, "node_modules" | "dist" | "target" | "vendor"))
    {
        3
    } else if [".md", ".mdx", ".rst", ".adoc"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
    {
        2
    } else if [".rs", ".cs", ".ts", ".tsx", ".js", ".jsx", ".py", ".sql"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
    {
        0
    } else {
        1
    }
}

fn patch(root: &Path, range: &GitRange, file: &RawChangedFile) -> Result<String, String> {
    if preview_priority(&file.new_path) == 3
        || file
            .old_path
            .as_deref()
            .is_some_and(|path| preview_priority(path) == 3)
    {
        return Err("Patch content is excluded by the evidence policy.".into());
    }
    let mut args = [
        "--literal-pathspecs",
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--no-renames",
        &range.base,
        &range.head,
        "--",
        &file.new_path,
    ]
    .map(str::to_owned)
    .to_vec();
    args.extend(file.old_path.iter().cloned());
    let output = func_diff::run_sanitized_git(root, &args, 6_000)?;
    if output.exit_code != Some(0) && !output.stdout_exceeded {
        return Err("Git could not read the requested patch.".into());
    }
    let patch = String::from_utf8_lossy(&output.stdout);
    let mut result = crate::ai::scrub_secret(&patch, None);
    if output.stdout_exceeded {
        result.push_str("\n[Patch clipped at the byte limit.]");
    }
    Ok(result)
}

#[derive(Clone)]
struct GitTools {
    root: PathBuf,
    views: Vec<ChangeSet>,
    impact: Option<FunctionDiffReport>,
}

impl AgentTools for GitTools {
    fn definitions(&self) -> Vec<ToolDefinition> {
        vec![
            ToolDefinition { name: PATCH_TOOL.into(), description: "Inspect the patch for an exact changed path in one pinned comparison. Comparison numbers start at 1.".into(), parameters: json!({"type":"object","properties":{"comparison":{"type":"integer","minimum":1},"path":{"type":"string"}},"required":["comparison","path"],"additionalProperties":false}), read_only: true, requires_approval: false },
            ToolDefinition { name: IMPACT_TOOL.into(), description: "Trace syntax-based dependencies, business links and tests across the pinned net comparison.".into(), parameters: json!({"type":"object","properties":{},"additionalProperties":false}), read_only: true, requires_approval: false },
        ]
    }

    fn validate(&self, name: &str, args: &Value) -> Result<(), String> {
        match (name, args.as_object()) {
            (IMPACT_TOOL, Some(object)) if object.is_empty() => Ok(()),
            (PATCH_TOOL, Some(object)) if object.len() == 2 && self.file(args).is_some() => Ok(()),
            _ => {
                Err("The requested tool or arguments are outside the pinned investigation.".into())
            }
        }
    }

    fn execute(&self, name: &str, args: &Value) -> Result<String, String> {
        self.validate(name, args)?;
        if let Some((view, file)) = self.file(args) {
            return patch(&self.root, &view.range, file)
                .map(|patch| super::truncate_chars(&patch, 2_600));
        }
        let diff = self
            .impact
            .as_ref()
            .ok_or("Function analysis is unavailable for this range.")?;
        let impact = crate::blast_radius::analyze(&self.root, diff)?;
        let output = json!({
            "base": impact.base_commit, "head": impact.head_commit, "decision": impact.decision,
            "dependencies": impact.l2_dependencies.iter().take(10).collect::<Vec<_>>(),
            "system": impact.l3_system.iter().take(6).collect::<Vec<_>>(),
            "business": impact.l4_business.iter().take(6).collect::<Vec<_>>(),
            "tests": impact.l5_tests.iter().take(8).collect::<Vec<_>>(),
            "gaps": impact.unknowns.iter().take(6).collect::<Vec<_>>(),
            "dependency_count": impact.l2_dependencies.len(), "test_count": impact.l5_tests.len(),
            "omitted": impact.l2_dependencies.len().saturating_sub(10)
                + impact.l3_system.len().saturating_sub(6)
                + impact.l4_business.len().saturating_sub(6)
                + impact.l5_tests.len().saturating_sub(8)
                + impact.unknowns.len().saturating_sub(6),
        });
        Ok(crate::ai::scrub_secret(
            &crate::agent::tools::bounded_json(output, 3500),
            None,
        ))
    }
}

impl GitTools {
    fn file(&self, args: &Value) -> Option<(&ChangeSet, &RawChangedFile)> {
        let number = usize::try_from(args["comparison"].as_u64()?)
            .ok()?
            .checked_sub(1)?;
        let view = self.views.get(number)?;
        let path = args["path"].as_str()?;
        let file = view
            .files
            .iter()
            .find(|file| file.new_path == path || file.old_path.as_deref() == Some(path))?;
        Some((view, file))
    }
}

pub(super) fn source_preview(root: &Path, source: &SourceReference) -> Result<String, String> {
    check_repository_root(root)?;
    let revision = GitOid::parse(&source.revision)?;
    if preview_priority(&source.path) == 3
        || source.first_line == 0
        || source.last_line < source.first_line
    {
        return Err("Invalid or excluded source reference.".into());
    }
    let BlobReadOutcome::Text(text) = func_diff::read_git_blob_text(root, &revision, &source.path)?
    else {
        return Err("This Git object cannot be displayed as text.".into());
    };
    if source.last_line > text.lines().count() {
        return Err("The source range does not exist at the recorded revision.".into());
    }
    let lines = text
        .lines()
        .skip(source.first_line - 1)
        .take((source.last_line - source.first_line + 1).min(70))
        .enumerate()
        .map(|(offset, line)| {
            format!(
                "{:>5}  {}",
                source.first_line + offset,
                super::truncate_chars(line, 250)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    Ok(crate::ai::scrub_secret(&lines, None))
}

#[cfg(test)]
#[test]
fn git_synthesis_requires_readable_prose() {
    let answer =
        "The earlier change updates invoice rounding. The latest change is documentation only.";
    let result = validate_synthesis(&json!({"answer": answer, "drafts": []}).to_string(), 0)
        .expect("plain-language explanation");
    assert_eq!(result.answer, answer);

    for raw in ["```diff\n+raw line\n```", "  diff --git a/readme b/readme"] {
        assert!(validate_synthesis(&json!({"answer": raw}).to_string(), 0).is_err());
    }
}

#[cfg(test)]
#[test]
fn git_opencode_permission_is_provider_scoped() {
    for (provider, cloud, allowed) in [
        (ProviderKind::OpenCodeGo, true, true),
        (ProviderKind::OpenCodeGo, false, false),
        (ProviderKind::OpenCode, true, false),
    ] {
        let mut config = ProviderConfig::with_test_endpoint(
            provider,
            "synthetic",
            provider.default_api_base(),
            cloud,
            Some("synthetic-key".into()),
        );
        config
            .allowed_data_classes
            .push("opencode_go_project".into());
        assert!(!project_prompts_allowed(&config));
        assert_eq!(git_prompt_client(Ok(config)).is_ok(), allowed);
    }
}

#[cfg(test)]
#[test]
fn git_diff_cloud_permission_is_separate_from_source_and_prompt() {
    let mut cloud = ProviderConfig::with_test_endpoint(
        ProviderKind::OpenCode,
        "synthetic",
        ProviderKind::OpenCode.default_api_base(),
        true,
        Some("synthetic-key".into()),
    );
    cloud
        .allowed_data_classes
        .extend(["qa_source".into(), "qa_prompt".into()]);
    assert!(project_prompts_allowed(&cloud));
    assert!(git_prompt_client(Ok(cloud.clone())).is_err());
    cloud
        .allowed_data_classes
        .push(super::privacy::GIT_DIFF_DATA_CLASS.into());
    assert!(git_prompt_client(Ok(cloud)).is_ok());

    let local = ProviderConfig::with_test_endpoint(
        ProviderKind::LocalModel,
        "synthetic",
        "http://127.0.0.1:11434/v1",
        false,
        None,
    );
    assert!(git_prompt_client(Ok(local)).is_ok());
}

#[cfg(test)]
#[test]
fn b03_git_go_tool_free_followup_correlates_reverse_results() {
    use crate::agent::provider::ToolCall;
    struct Inspect;
    impl ProviderAdapter for Inspect {
        fn complete(
            &self,
            _: &str,
            messages: &[ChatMessage],
            tools: &[ToolDefinition],
            class: &str,
        ) -> Result<ProviderResponse, String> {
            assert_eq!(class, "synthetic");
            assert!(tools.is_empty());
            assert_eq!(messages.len(), 1);
            let wire: Value = serde_json::from_str(&messages[0].content).unwrap();
            assert_eq!(wire["initial_request"], "latest");
            assert_eq!(
                wire["local_tool_evidence"],
                json!([
                    {"id":"one","tool":PATCH_TOOL,"result":"source-A"},
                    {"id":"two","tool":PATCH_TOOL,"result":"source-B"}
                ])
            );
            Ok(ProviderResponse {
                text: "Two sources".into(),
                tool_calls: vec![],
                usage: Default::default(),
                finish_reason: None,
            })
        }
    }
    let client = GitSynthesisProvider {
        provider: Inspect,
        go: true,
    };
    let mut history = [
        ChatMessage::user("old"),
        ChatMessage::user("latest"),
        ChatMessage::assistant(
            "",
            ["one", "two"]
                .map(|id| {
                    ToolCall::new(
                        id.into(),
                        PATCH_TOOL.into(),
                        json!({"comparison":1,"path":id}),
                    )
                })
                .to_vec(),
        ),
        ChatMessage::tool_result("two", PATCH_TOOL, "source-B"),
        ChatMessage::tool_result("one", PATCH_TOOL, "source-A"),
    ];
    assert_eq!(
        client
            .complete("sys", &history, &[], "synthetic")
            .unwrap()
            .text,
        "Two sources"
    );
    history[3] = history[4].clone();
    assert!(client.complete("sys", &history, &[], "synthetic").is_err());
}
