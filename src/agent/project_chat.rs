use crate::workspace::{
    self,
    project_graph::{self, Project},
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Selects the context and capabilities available to a Studio chat turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatIntent {
    Greeting,
    Conversation,
    Project,
    SourceAnalysis,
    Report,
    ReportDraft,
    Execution,
    Git,
    GitFollowUp,
}

pub fn chat_intent_with_context(question: &str, has_git_context: bool) -> ChatIntent {
    let route = chat_intent(question);
    if matches!(
        route,
        ChatIntent::Greeting | ChatIntent::Execution | ChatIntent::Report | ChatIntent::ReportDraft
    ) {
        return route;
    }
    let text = question.to_ascii_lowercase();
    let fresh = [
        "last two",
        "last 2",
        "recent diffs",
        "last diffs",
        "latest diffs",
        " from ",
        " between ",
    ]
    .iter()
    .any(|phrase| text.contains(phrase));
    if has_git_context && !fresh && crate::workspace::refers_to_git_context(question) {
        return ChatIntent::GitFollowUp;
    }
    if crate::workspace::is_git_investigation(question) {
        return ChatIntent::Git;
    }
    route
}

fn collapse_repeats(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut prev = None;
    for ch in word.chars() {
        if prev != Some(ch) {
            out.push(ch);
            prev = Some(ch);
        }
    }
    out
}

pub(crate) fn near_word(word: &str, target: &str) -> bool {
    if word == target || collapse_repeats(word) == collapse_repeats(target) {
        return true;
    }
    let a: Vec<u8> = word.bytes().collect();
    let b: Vec<u8> = target.bytes().collect();
    if a.len() < 4 || b.len() < 4 || a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    if a.len() == b.len() {
        let diffs: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
        return diffs.len() == 1
            || (diffs.len() == 2
                && diffs[1] == diffs[0] + 1
                && a[diffs[0]] == b[diffs[1]]
                && a[diffs[1]] == b[diffs[0]]);
    }
    let (short, long) = if a.len() < b.len() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    let (mut i, mut j, mut skipped) = (0, 0, false);
    while i < short.len() && j < long.len() {
        if short[i] == long[j] {
            i += 1;
            j += 1;
        } else if !skipped {
            skipped = true;
            j += 1;
        } else {
            return false;
        }
    }
    true
}

/// Classifies chat before any workspace retrieval or application execution.
pub fn chat_intent(question: &str) -> ChatIntent {
    if !super::forbids_chat_execution(question)
        && (crate::repo_tests::requested(question)
            || crate::universal_qa::sqlite_schema_request(question).is_some()
            || crate::universal_qa::registration_request(question)
            || crate::universal_qa::login_request(question)
            || crate::universal_qa::crawl_request(question))
    {
        return ChatIntent::Execution;
    }
    let text = question.trim().to_ascii_lowercase();
    let mut text = text.trim_end_matches(['.', '!', '?']).trim_end();
    while let Some(rest) = ["please ", "can you ", "could you ", "then ", "now "]
        .iter()
        .find_map(|prefix| text.strip_prefix(prefix))
    {
        text = rest.trim_start();
    }
    if matches!(
        text,
        "hello" | "hi" | "hey" | "good morning" | "good afternoon" | "good evening"
    ) {
        return ChatIntent::Greeting;
    }
    if matches!(
        text.split_whitespace().next(),
        Some("/reports" | "/reports-gemini" | "/reports-summary")
    ) {
        return ChatIntent::Report;
    }
    let words: Vec<_> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let has = |choices: &[&str]| choices.iter().any(|word| words.contains(word));
    let questions = [
        "what", "why", "how", "when", "where", "which", "does", "is", "are",
    ];
    let first = words.first().copied().unwrap_or_default();
    let draft_artifact = text.contains("test case")
        || text.contains("test cases")
        || text.contains("test plan")
        || text.contains("test plans")
        || text.contains("checklist")
        || text.contains("qa cases");
    let draft_verb = matches!(
        first,
        "draft" | "create" | "write" | "generate" | "design" | "prepare"
    ) || text.starts_with("how should ")
        || text.starts_with("how can ");
    let draft = (draft_verb && (draft_artifact || has(&["test", "tests", "qa"])))
        && !matches!(first, "run" | "rerun" | "execute" | "replay");
    let source = has(&[
        "source",
        "code",
        "architecture",
        "function",
        "functions",
        "repository",
        "repo",
        "implementation",
        "module",
    ]);
    let report_question = has(&[
        "requirement",
        "requirements",
        "policy",
        "policies",
        "refund",
        "refunds",
        "warranty",
        "guarantee",
        "eligibility",
        "eligible",
        "deadline",
        "deadlines",
    ]) || text.contains("user story")
        || text.contains("user stories")
        || text.contains("business rule")
        || text.contains("ba report")
        || text.contains("attached report")
        || text.contains("source of truth")
        || text.contains("report say")
        || (has(&["return", "returns"]) || (has(&["send", "sending"]) && has(&["back"])))
            && has(&[
                "purchase",
                "purchases",
                "order",
                "orders",
                "item",
                "items",
                "product",
                "products",
            ]);
    if draft {
        return ChatIntent::ReportDraft;
    }
    if crate::workspace::report_knowledge::requirements_catalog::catalog_request(text).is_some() {
        return ChatIntent::Report;
    }
    if super::forbids_chat_execution(text) {
        return if report_question || has(&["explain"]) {
            ChatIntent::Report
        } else {
            ChatIntent::Conversation
        };
    }
    if matches!(
        text,
        "click"
            | "press"
            | "click it"
            | "press it"
            | "click the button"
            | "press the button"
            | "check the button"
    ) {
        return ChatIntent::Conversation;
    }
    if matches!(first, "explain" | "trace" | "describe")
        && text.split(" and ").skip(1).any(|clause| {
            ["verify ", "check ", "test "]
                .iter()
                .any(|prefix| clause.starts_with(prefix))
        })
    {
        return ChatIntent::Execution;
    }
    if source
        && !text.contains("compare")
        && !has(&["report", "reports", "policy", "policies", "ba"])
    {
        return ChatIntent::SourceAnalysis;
    }
    if report_question && !matches!(first, "run" | "rerun" | "execute" | "replay") {
        return ChatIntent::Report;
    }
    let prior = has(&["previous", "earlier", "prior"]) || text.contains("did it fail");
    let target = has(&[
        "app",
        "application",
        "page",
        "button",
        "form",
        "workflow",
        "order",
        "login",
        "logout",
        "sort",
        "sorting",
        "filtering",
        "tk",
        "screenshot",
        "browser",
        "runtime",
        "test",
        "tests",
        "erp",
        "fixture",
        "backend",
        "api",
        "mcp",
        "inventory",
        "dashboard",
        "logs",
        "chatbot",
        "assistant",
        "assitent",
    ]) || words
        .windows(2)
        .any(|pair| matches!(pair, ["log" | "sign", "out"]))
        || text.contains("http://")
        || text.contains("https://");
    if text.contains("code quality") || text.contains("architecture boundaries") {
        return ChatIntent::SourceAnalysis;
    }
    if prior && questions.contains(&first) {
        return ChatIntent::Project;
    }
    let exec_verbs = [
        "run", "replay", "rerun", "execute", "test", "verify", "check", "click", "navigate",
        "launch", "open", "create", "add", "submit", "fill", "place", "login", "log", "sign",
        "register", "book", "update", "edit", "delete", "remove", "select", "choose", "toggle",
        "save",
    ];
    let asks_working = target
        && !source
        && (text.contains("working or not")
            || text.contains("woriking or not")
            || text.contains("work or not"));
    let behavior_question = matches!(first, "does" | "is" | "are")
        && (has(&["login", "logout", "sort", "sorting", "filtering"])
            || words
                .windows(2)
                .any(|pair| matches!(pair, ["log" | "sign", "in" | "out"])))
        && has(&["work", "works", "working"]);
    let named_control_action = matches!(first, "click" | "press")
        && words.len() > 1
        && !matches!(
            words.last(),
            Some(&("it" | "that" | "this" | "something" | "the"))
        );
    let concrete_action_objective = (exec_verbs.iter().any(|verb| near_word(first, verb))
        && words.len() >= 3
        && (!matches!(
            words.last(),
            Some(&("it" | "that" | "this" | "again" | "againg"))
        ) || words.iter().skip(1).any(|w| {
            matches!(
                *w,
                "create"
                    | "add"
                    | "register"
                    | "book"
                    | "submit"
                    | "fill"
                    | "select"
                    | "delete"
                    | "update"
                    | "edit"
                    | "login"
                    | "signup"
            )
        })))
        || ((text.starts_with("can i ") || text.starts_with("can we "))
            && words.iter().skip(2).any(|w| {
                matches!(
                    *w,
                    "create"
                        | "add"
                        | "register"
                        | "book"
                        | "submit"
                        | "fill"
                        | "select"
                        | "delete"
                        | "update"
                        | "edit"
                        | "login"
                        | "signup"
                        | "order"
                        | "checkout"
                )
            }));
    if text.starts_with("/commit-qa")
        || asks_working
        || behavior_question
        || named_control_action
        || concrete_action_objective
        || text.contains("assistant check ")
        || exec_verbs.iter().any(|verb| near_word(first, verb))
            && (target
                || has(&["commit", "revision", "qa", "web"])
                || text.contains("web-form-001"))
    {
        return ChatIntent::Execution;
    }
    if words.iter().any(|word| is_git_history_word(word)) || has(&["graph"]) || prior {
        return ChatIntent::Project;
    }
    if has(&["rules", "report", "reports", "requirements"])
        && has(&["business", "ba", "attached", "project", "test"])
    {
        return ChatIntent::Report;
    }
    if has(&["button", "buttons", "form"])
        && has(&["the", "this", "our"])
        && (questions.contains(&first) || ["explain", "trace", "describe"].contains(&first))
    {
        return ChatIntent::SourceAnalysis;
    }
    let has_code_noun = has(&[
        "app",
        "component",
        "function",
        "method",
        "module",
        "file",
        "class",
        "code",
        "handler",
        "service",
        "controller",
        "route",
        "endpoint",
        "page",
        "form",
        "button",
    ]);
    let has_symbol_token = question
        .split(|c: char| c.is_whitespace() || matches!(c, '.' | ',' | '?' | '!' | ':' | ';'))
        .filter(|tok| !tok.is_empty())
        .skip(1)
        .any(|tok| {
            let lower = tok.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "explain"
                    | "then"
                    | "now"
                    | "please"
                    | "can"
                    | "you"
                    | "could"
                    | "the"
                    | "this"
                    | "that"
                    | "what"
                    | "does"
                    | "do"
                    | "rust"
                    | "python"
                    | "javascript"
                    | "typescript"
                    | "react"
                    | "sql"
                    | "http"
                    | "html"
                    | "css"
            ) {
                return false;
            }
            let has_upper = tok.chars().any(|c| c.is_ascii_uppercase());
            let has_snake_or_path = tok.contains('_') || tok.contains('/') || tok.contains('\\');
            has_upper || has_snake_or_path
        });
    let source_explain = (matches!(first, "explain" | "trace" | "analyze" | "analyse")
        || text.starts_with("walk through ")
        || text.starts_with("walk me through ")
        || (text.starts_with("what does ")
            && has(&[
                "do",
                "component",
                "function",
                "method",
                "module",
                "file",
                "class",
            ])))
        && words.len() >= 2
        && (has_code_noun || has_symbol_token)
        && !has(&[
            "report",
            "reports",
            "rule",
            "rules",
            "policy",
            "policies",
            "ba",
            "requirement",
            "requirements",
        ])
        && !has(&[
            "verdict",
            "failure",
            "failed",
            "error",
            "screenshot",
            "logs",
            "result",
            "outcome",
        ])
        && !text.contains("project structure")
        && !text.contains("file structure");
    if source_explain {
        return ChatIntent::SourceAnalysis;
    }
    if source
        && (has(&["this", "selected", "project", "our", "repository", "repo"])
            || ["explain", "trace", "analyze", "analyse", "review"].contains(&first))
    {
        return ChatIntent::SourceAnalysis;
    }
    if has(&["project", "workspace", "codebase", "codebases"])
        || (has(&["this", "our", "selected", "current"])
            && has(&["app", "application", "folder", "files"]))
    {
        return ChatIntent::Project;
    }
    ChatIntent::Conversation
}

pub(crate) fn is_git_history_word(word: &str) -> bool {
    [
        "git",
        "diff",
        "diffs",
        "commit",
        "commits",
        "branches",
        "revisions",
    ]
    .iter()
    .any(|keyword| word.eq_ignore_ascii_case(keyword))
}

#[cfg(test)]
#[test]
fn studio_chat_routes_before_project_or_runtime_work() {
    use ChatIntent::*;
    for (question, expected) in [
        ("Hello.", Greeting),
        ("what this codebase does", Project),
        ("What does this codebase do?", Project),
        ("What is this app for?", Project),
        ("What is the weather today?", Conversation),
        ("What is a singleton?", Conversation),
        ("Explain Rust ownership", Conversation),
        ("How do I return an array?", Conversation),
        (
            "can you explain how the order button is wroking",
            SourceAnalysis,
        ),
        ("How does the Create Order button work?", SourceAnalysis),
        ("Explain this project's architecture.", SourceAnalysis),
        ("Why did the previous test fail?", Project),
        ("Check the Create Order button.", Execution),
        ("Can I log in?", Execution),
        ("Crawl this project", Execution),
        ("Crawl MCP tools", Execution),
        (
            "check the login button in this poreject working or not",
            Execution,
        ),
        (
            "can you check the register new user is working or nto",
            Execution,
        ),
        ("check this can i login or not", Execution),
        (
            "can you check this project and check the login button is working or not",
            Execution,
        ),
        ("Compare Git revisions", Project),
        ("can explain last diffs differents", Project),
        ("Run WEB-FORM-001", Execution),
        ("What does the BA report say?", Report),
        ("have any test cases acoding to test the order", Report),
        ("can you list down the test cases", Report),
        ("show me the order user stories", Report),
        ("list the acceptance criteria", Report),
        (
            "How long do I have to return an Asterplum purchase?",
            Report,
        ),
        ("What are the user stories for refunds?", Report),
        ("What are the business requirements for refunds?", Report),
        ("Check the requirements for login", Report),
        ("Do not run anything, explain login", Report),
        ("Run the approved login test", Execution),
        ("Draft tests for that rule", ReportDraft),
        ("Explain App.", SourceAnalysis),
        ("Then explain App", SourceAnalysis),
        ("Explain this component.", SourceAnalysis),
        ("Explain the code.", SourceAnalysis),
        ("What does CheckoutForm do?", SourceAnalysis),
        ("Explain the last two commits", Project),
        ("Explain the previous result", Project),
        ("check can you create the user as patient", Execution),
        ("can I create a patient user?", Execution),
        ("create a user as patient", Execution),
        ("test booking an appointment with date and time", Execution),
    ] {
        assert_eq!(chat_intent(question), expected, "{question}");
    }
}

#[derive(Default)]
pub(crate) struct Selection {
    pub(crate) folder: Option<PathBuf>,
    pub(crate) import: Option<String>,
    pub(crate) reports: Vec<PathBuf>,
}

impl Selection {
    pub(crate) fn prepare(&self) -> Result<Option<Project>, String> {
        let path = match (&self.folder, &self.import) {
            (Some(path), None) => path.clone(),
            (None, Some(url)) => {
                let workspace = workspace::import_public_repository(url)?;
                workspace::resolve_registered(&workspace.id)?
            }
            (None, None) if self.reports.is_empty() => return Ok(None),
            (None, None) => return Err("Attach reports with --project or --import".into()),
            _ => return Err("Choose either --project or --import".into()),
        };
        project_graph::prepare(&path, &self.reports).map(Some)
    }
}

pub(crate) fn describe(project: &Project) -> Value {
    json!({"directory": project.directory, "overview": project.overview(),
        "artifacts": ["PROJECT-STRUCTURE.md", "BA.md", "USER-STORIES.md", "test-cases.json", "coverage-matrix.json", "file-structure.json", "knowledge-graph.json", "function-graph.json", "source.sqlite3"]})
}

const TOOLS: [(&str, &str); 7] = [
    (
        "project_overview",
        "Read project graph coverage and detected entry points.",
    ),
    (
        "project_structure",
        "Read the project areas, package manifests, and entry files with source references.",
    ),
    (
        "project_search",
        "Find files, symbols, controls and declared libraries by specific keywords. Use 'dependencies' for a limited list of libraries.",
    ),
    (
        "project_trace",
        "Trace calls from an exact function name or project-relative entry file. The result distinguishes candidates and unresolved targets.",
    ),
    (
        "project_source",
        "Read 16 indexed source lines starting at a specific line in a project-relative file.",
    ),
    (
        "project_evidence",
        "Find lines matching a short phrase or report filename among attached reports.",
    ),
    (
        "project_test_plan",
        "Draft a versioned TestCase from the selected repository's pinned Knowledge Graph. Discovers project-specific controls, auth boundaries, routes, API and DB facts. Requires the operator-provided fixture digest and returns a review draft, never an execution verdict.",
    ),
];

pub(super) fn validate(name: &str, args: &Value) -> Option<Result<(), String>> {
    if !TOOLS.iter().any(|(tool, _)| *tool == name) {
        return None;
    }
    let valid = args.as_object().is_some_and(|object| {
        let valid_text = |key: &str, limit| {
            object
                .get(key)
                .and_then(Value::as_str)
                .is_some_and(|value| {
                    !value.trim().is_empty()
                        && value.len() <= limit
                        && !value.chars().any(char::is_control)
                })
        };
        match name {
            "project_overview" | "project_structure" => object.is_empty(),
            "project_source" => {
                object.len() == 2
                    && valid_text("path", 1024)
                    && object
                        .get("line")
                        .and_then(Value::as_u64)
                        .is_some_and(|line| (1..=1_048_576).contains(&line))
            }
            "project_trace" => object.len() == 1 && valid_text("query", 1024),
            "project_test_plan" => {
                object.len() == 3
                    && valid_text("path", 512)
                    && valid_text("revision", 256)
                    && object
                        .get("fixture_sha256")
                        .and_then(Value::as_str)
                        .is_some_and(|digest| {
                            digest.len() == 64
                                && digest
                                    .bytes()
                                    .all(|byte| matches!(byte, b'a'..=b'f' | b'0'..=b'9'))
                        })
            }
            _ => object.len() == 1 && valid_text("query", 128),
        }
    });
    Some(if valid {
        Ok(())
    } else {
        Err(format!("Invalid arguments for {name}"))
    })
}

pub(crate) fn execute(project: &Project, tool: &str, args: &Value) -> Result<Value, String> {
    validate(tool, args).ok_or("Unknown project tool")??;
    let query = args["query"].as_str().unwrap_or_default().trim();
    match tool {
        "project_overview" => Ok(project.overview()),
        "project_structure" => Ok(json!(
            project
                .analysis
                .structure
                .chars()
                .take(3500)
                .collect::<String>()
        )),
        "project_search" => project.search(query),
        "project_trace" => Ok(project.trace(query)),
        "project_source" => project.source(
            args["path"].as_str().unwrap_or_default(),
            args["line"].as_u64().unwrap_or(1) as usize,
        ),
        "project_evidence" => Ok(project.evidence(query)),
        "project_test_plan" => {
            let field = |key: &str| args[key].as_str().unwrap_or_default();
            let draft = project.draft_test_plan(
                field("revision"),
                field("path"),
                field("fixture_sha256"),
            )?;
            serde_json::to_value(draft).map_err(|error| error.to_string())
        }
        _ => Err("Unknown project tool".into()),
    }
}

pub(crate) fn command(project: &Project, raw: &str) -> Option<Result<Value, String>> {
    let (command, query) = raw.split_once(' ').unwrap_or((raw, ""));
    let query = query.trim();
    if command == "/explain" {
        return Some(
            project
                .explain(query, &[], &Default::default())
                .and_then(|result| serde_json::to_value(result).map_err(|error| error.to_string())),
        );
    }
    match command {
        "/structure" if query.is_empty() => return Some(Ok(json!(project.analysis.structure))),
        "/ba" if query.is_empty() => return Some(Ok(json!(project.analysis.ba))),
        _ => (),
    }
    let (tool, args) = match command {
        "/overview" => ("project_overview", json!({})),
        "/find" => ("project_search", json!({"query":query})),
        "/trace" => ("project_trace", json!({"query":query})),
        "/evidence" => ("project_evidence", json!({"query":query})),
        _ => return None,
    };
    Some(execute(project, tool, &args))
}

pub(crate) fn select_folder(raw: &str) -> Result<Project, String> {
    project_graph::prepare(command_path(raw)?, &[])
}

pub(crate) fn command_path(raw: &str) -> Result<&Path, String> {
    let path = raw.trim().trim_matches('"');
    if path.is_empty() {
        return Err("Provide a path after the command".into());
    }
    Ok(Path::new(path))
}
