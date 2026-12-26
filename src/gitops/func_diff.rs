use crate::gitops::types::{GITOPS_SCHEMA_VERSION, GitOid, RevisionSpec};
use crate::source_graph::{self, ImpactedControl, ImpactedFile, ImpactedSymbol};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use tree_sitter::{Language as TsLanguage, Node, Parser};

/// Maximum number of changed files inspected in a single repository function diff.
pub const MAX_DIFF_FILES: usize = 200;
/// Maximum size in bytes read from a single Git blob (`512 KiB`).
pub const MAX_BLOB_BYTES: usize = 512 * 1024;

const MAX_GIT_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
const GIT_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_AST_NODES: usize = 100_000;
const MAX_NESTING_DEPTH: usize = 128;
const MAX_FUNCTIONS_PER_FILE: usize = 2_000;
const MAX_BODY_TOKENS: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupportedDiffLanguage {
    Rust,
    TypeScript,
    Tsx,
    JavaScript,
    Jsx,
    Python,
    CSharp,
}

/// Normalized function or method visibility extracted from syntax.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FunctionVisibility {
    Public,
    Private,
    Unknown,
}

/// Per-function AST metadata extracted from a single file revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedFunction {
    pub name: String,
    pub kind: String,
    pub signature: String,
    pub visibility: FunctionVisibility,
    pub start_line: usize,
    pub end_line: usize,
    pub line_count: usize,
    pub cyclomatic_complexity: usize,
    pub body_fingerprint: String,
}

/// Semantic classification of a function-level change between two revisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FunctionChangeKind {
    Added,
    Removed,
    SignatureChanged,
    VisibilityChanged,
    BodyModified,
    RenamedOrMoved,
}

/// Detailed semantic diff entry for a single changed function or method.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionDiffEntry {
    pub path: String,
    pub previous_path: Option<String>,
    pub name: String,
    pub previous_name: Option<String>,
    pub kind: String,
    pub change_kind: FunctionChangeKind,
    pub signature_before: Option<String>,
    pub signature_after: Option<String>,
    pub visibility_before: Option<FunctionVisibility>,
    pub visibility_after: Option<FunctionVisibility>,
    pub body_changed: bool,
    pub start_line_before: Option<usize>,
    pub end_line_before: Option<usize>,
    pub start_line_after: Option<usize>,
    pub end_line_after: Option<usize>,
    pub lines_delta: isize,
    pub complexity_before: Option<usize>,
    pub complexity_after: Option<usize>,
    pub complexity_delta: isize,
    pub body_fingerprint_before: Option<String>,
    pub body_fingerprint_after: Option<String>,
}

/// Aggregate counts and deltas across all changed functions in a diff.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionDiffSummary {
    pub added: usize,
    pub removed: usize,
    pub signature_changed: usize,
    pub visibility_changed: usize,
    pub body_modified: usize,
    pub renamed_or_moved: usize,
    pub net_lines_delta: isize,
    pub net_complexity_delta: isize,
}

/// Full read-only repository function-level AST diff report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionDiffReport {
    pub schema_version: u32,
    pub base_rev: String,
    pub head_rev: String,
    pub base_oid: String,
    pub head_oid: String,
    pub changed_paths: Vec<String>,
    pub skipped_files: Vec<String>,
    pub truncated: bool,
    pub summary: FunctionDiffSummary,
    pub entries: Vec<FunctionDiffEntry>,
    #[serde(default)]
    pub buttons: ButtonDiff,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ButtonDiff {
    pub files_compared: usize,
    pub changes: Vec<ButtonChange>,
    pub coverage_gaps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ButtonChange {
    pub change: String,
    pub before: Option<ButtonLocation>,
    pub after: Option<ButtonLocation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ButtonLocation {
    pub path: String,
    pub line: usize,
    pub name: String,
}

/// Rationale mapping a changed component or path to a concrete QA check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QaCheckRecommendation {
    pub check_id: String,
    pub component: String,
    pub reason: String,
}

/// Impacted QA verification plan computed from a `FunctionDiffReport` and optional source graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImpactedQaPlan {
    pub schema_version: u32,
    pub base_oid: String,
    pub head_oid: String,
    pub changed_paths: Vec<String>,
    pub source_graph_used: bool,
    pub source_graph_note: Option<String>,
    pub impacted_files: Vec<ImpactedFile>,
    pub impacted_symbols: Vec<ImpactedSymbol>,
    pub impacted_controls: Vec<ImpactedControl>,
    pub recommended_checks: Vec<String>,
    pub check_recommendations: Vec<QaCheckRecommendation>,
}

pub(crate) struct GitCommandOutput {
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_exceeded: bool,
}

/// Validates a revision selector using `RevisionSpec::parse`, while safely permitting
/// bounded ancestor suffixes (`~N`, `^N`) on validated base refs/OIDs (e.g. `HEAD~1`).
/// Rejects leading `-`, NUL, `..`, `@{`, `:`, and control characters.
pub(crate) fn validate_revision_selector(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 {
        return Err("revision selector must be 1..=256 characters".to_string());
    }
    if trimmed.starts_with('-')
        || trimmed.contains('\0')
        || trimmed.contains("@{")
        || trimmed.contains("..")
        || trimmed.contains(':')
        || trimmed.bytes().any(|b| b <= 0x20 || b == 0x7f)
    {
        return Err(format!("unsafe or invalid revision selector '{trimmed}'"));
    }

    if let Ok(spec) = RevisionSpec::parse(trimmed) {
        return Ok(spec.as_str().to_string());
    }

    if let Some(pos) = trimmed.find(['~', '^']) {
        let (base_part, suffix_part) = trimmed.split_at(pos);
        let base_spec = RevisionSpec::parse(base_part)
            .map_err(|e| format!("invalid base revision in '{trimmed}': {e}"))?;
        if suffix_part.is_empty() || suffix_part.len() > 32 {
            return Err(format!("invalid ancestor suffix in '{trimmed}'"));
        }
        if !suffix_part
            .bytes()
            .all(|b| matches!(b, b'~' | b'^' | b'0'..=b'9'))
        {
            return Err(format!(
                "revision suffix in '{trimmed}' contains forbidden characters"
            ));
        }
        if suffix_part.as_bytes()[0].is_ascii_digit() {
            return Err(format!("invalid ancestor suffix in '{trimmed}'"));
        }
        return Ok(format!("{}{suffix_part}", base_spec.as_str()));
    }

    Err(format!("invalid revision selector '{trimmed}'"))
}

pub(crate) fn normalize_repo_rel_path(raw: &str) -> Result<String, String> {
    let norm = raw.trim().replace('\\', "/");
    let norm = norm.strip_prefix("./").unwrap_or(&norm);
    if norm.is_empty()
        || norm.len() > 512
        || norm.contains('\0')
        || norm.starts_with('/')
        || norm.starts_with('-')
        || norm.split('/').any(|seg| seg.is_empty() || seg == "..")
    {
        return Err(format!("invalid repository relative path '{raw}'"));
    }
    Ok(norm.to_string())
}

pub(crate) fn ensure_repo_dir(repo_dir: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(repo_dir)
        .map_err(|e| format!("failed to inspect repo_dir '{}': {e}", repo_dir.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!(
            "repo_dir '{}' must be a real directory",
            repo_dir.display()
        ));
    }
    Ok(())
}

pub(crate) fn resolve_commit_oid_local(repo_dir: &Path, rev: &str) -> Result<GitOid, String> {
    let validated = validate_revision_selector(rev)?;
    let verify_arg = format!("{validated}^{{commit}}");
    let args = vec![
        "-c".to_string(),
        "core.hooksPath=NUL".to_string(),
        "-c".to_string(),
        "submodule.recurse=false".to_string(),
        "rev-parse".to_string(),
        "--verify".to_string(),
        "--end-of-options".to_string(),
        verify_arg,
    ];
    let out = run_sanitized_git(repo_dir, &args, 4096)?;
    if out.exit_code != Some(0) {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "failed resolving revision '{validated}' to commit OID: {}",
            stderr.trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    GitOid::parse(&stdout)
}

pub(crate) fn run_sanitized_git(
    repo_dir: &Path,
    args: &[String],
    max_output_bytes: usize,
) -> Result<GitCommandOutput, String> {
    ensure_repo_dir(repo_dir)?;

    let program = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .filter(|dir| dir.is_absolute())
        .filter_map(|dir| fs::canonicalize(dir).ok())
        .filter(|dir| dir.is_absolute() && !dir.starts_with(repo_dir))
        .map(|dir| dir.join(if cfg!(windows) { "git.exe" } else { "git" }))
        .find(|path| path.is_file())
        .ok_or("Git was not found on PATH")?;
    let mut cmd = Command::new(program);
    crate::runtime::hide_console(&mut cmd);
    crate::runtime::apply_sanitized_env(&mut cmd);
    cmd.arg("--no-pager")
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=NUL",
            "-c",
            "diff.external=",
            "-c",
            "core.pager=cat",
        ])
        .args(args)
        .current_dir(repo_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "NUL")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_SSH_COMMAND", "false");

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn sanitized git process: {e}"))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let out_cap = max_output_bytes;
    let stdout_handle = thread::spawn(move || read_bounded_pipe(stdout_pipe, out_cap));
    let stderr_handle = thread::spawn(move || read_bounded_pipe(stderr_pipe, 64 * 1024));

    let deadline = Instant::now() + GIT_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_git_child(&mut child);
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(format!(
                        "git command timed out after {} ms",
                        GIT_TIMEOUT.as_millis()
                    ));
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                kill_git_child(&mut child);
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(format!("failed waiting on git subprocess: {e}"));
            }
        }
    };

    let (stdout, stdout_exceeded) = stdout_handle.join().unwrap_or_else(|_| (Vec::new(), false));
    let (stderr, stderr_exceeded) = stderr_handle.join().unwrap_or_else(|_| (Vec::new(), false));
    if stderr_exceeded {
        return Err("git stderr exceeded safety buffer".to_string());
    }

    Ok(GitCommandOutput {
        exit_code: status.code(),
        stdout,
        stderr,
        stdout_exceeded,
    })
}

fn read_bounded_pipe<R: Read>(pipe: Option<R>, max_bytes: usize) -> (Vec<u8>, bool) {
    let Some(mut reader) = pipe else {
        return (Vec::new(), false);
    };
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut exceeded = false;
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(buf.len());
                if remaining > 0 {
                    let take = remaining.min(n);
                    buf.extend_from_slice(&chunk[..take]);
                }
                if n > remaining {
                    exceeded = true;
                }
            }
            Err(_) => break,
        }
    }
    (buf, exceeded)
}

fn kill_git_child(child: &mut Child) {
    #[cfg(windows)]
    {
        let pid = child.id();
        let mut kill = Command::new("taskkill");
        crate::runtime::hide_console(&mut kill);
        let _ = kill
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub(crate) fn infer_diff_language(rel_path: &str) -> Option<SupportedDiffLanguage> {
    let ext = rel_path
        .rsplit('.')
        .next()
        .filter(|_| rel_path.contains('.'))?
        .to_ascii_lowercase();
    match ext.as_str() {
        "rs" => Some(SupportedDiffLanguage::Rust),
        "ts" => Some(SupportedDiffLanguage::TypeScript),
        "tsx" => Some(SupportedDiffLanguage::Tsx),
        "js" => Some(SupportedDiffLanguage::JavaScript),
        "jsx" => Some(SupportedDiffLanguage::Jsx),
        "py" => Some(SupportedDiffLanguage::Python),
        "cs" => Some(SupportedDiffLanguage::CSharp),
        _ => None,
    }
}

fn ts_language_for(lang: SupportedDiffLanguage) -> TsLanguage {
    match lang {
        SupportedDiffLanguage::Rust => tree_sitter_rust::LANGUAGE.into(),
        SupportedDiffLanguage::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        SupportedDiffLanguage::Tsx
        | SupportedDiffLanguage::JavaScript
        | SupportedDiffLanguage::Jsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
        SupportedDiffLanguage::Python => tree_sitter_python::LANGUAGE.into(),
        SupportedDiffLanguage::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RawChangedFile {
    pub(crate) status_char: char,
    pub(crate) old_path: Option<String>,
    pub(crate) new_path: String,
}

pub(crate) fn list_changed_files(
    repo_dir: &Path,
    base_oid: &GitOid,
    head_oid: &GitOid,
    limit: usize,
) -> Result<(Vec<RawChangedFile>, bool), String> {
    let args = vec![
        "-c".to_string(),
        "core.hooksPath=NUL".to_string(),
        "-c".to_string(),
        "submodule.recurse=false".to_string(),
        "diff".to_string(),
        "--no-ext-diff".to_string(),
        "--no-textconv".to_string(),
        "--name-status".to_string(),
        "-M".to_string(),
        "-z".to_string(),
        base_oid.as_str().to_string(),
        head_oid.as_str().to_string(),
        "--".to_string(),
    ];
    let out = run_sanitized_git(repo_dir, &args, MAX_GIT_OUTPUT_BYTES)?;
    if out.stdout_exceeded {
        return Err("git diff --name-status output exceeded bound".to_string());
    }
    if out.exit_code != Some(0) {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("git diff --name-status failed: {}", stderr.trim()));
    }

    let tokens: Vec<String> = out
        .stdout
        .split(|&b| b == 0)
        .filter(|t| !t.is_empty())
        .map(|t| String::from_utf8_lossy(t).into_owned())
        .collect();

    let mut changes = Vec::new();
    let mut truncated = false;
    let mut idx = 0usize;
    while idx < tokens.len() {
        let status_token = &tokens[idx];
        let status_char = status_token.chars().next().unwrap_or('?');
        if matches!(status_char, 'R' | 'C') {
            if idx + 2 >= tokens.len() {
                break;
            }
            let old_p = normalize_repo_rel_path(&tokens[idx + 1])?;
            let new_p = normalize_repo_rel_path(&tokens[idx + 2])?;
            idx += 3;
            if changes.len() < limit {
                changes.push(RawChangedFile {
                    status_char,
                    old_path: Some(old_p),
                    new_path: new_p,
                });
            } else {
                truncated = true;
            }
        } else {
            if idx + 1 >= tokens.len() {
                break;
            }
            let p = normalize_repo_rel_path(&tokens[idx + 1])?;
            idx += 2;
            if changes.len() < limit {
                changes.push(RawChangedFile {
                    status_char,
                    old_path: None,
                    new_path: p,
                });
            } else {
                truncated = true;
            }
        }
    }

    Ok((changes, truncated))
}

pub(crate) enum BlobReadOutcome {
    Text(String),
    Skipped(String),
}

pub(crate) fn read_git_blob_text(
    repo_dir: &Path,
    oid: &GitOid,
    rel_path: &str,
) -> Result<BlobReadOutcome, String> {
    let clean_path = normalize_repo_rel_path(rel_path)?;
    // `<40-hex-oid>:<clean_path>` always begins with an ASCII hex digit, preventing option injection.
    let spec = format!("{}:{clean_path}", oid.as_str());
    let args = vec![
        "-c".to_string(),
        "core.hooksPath=NUL".to_string(),
        "-c".to_string(),
        "submodule.recurse=false".to_string(),
        "show".to_string(),
        spec,
    ];
    let out = run_sanitized_git(repo_dir, &args, MAX_BLOB_BYTES)?;
    if out.stdout_exceeded {
        return Ok(BlobReadOutcome::Skipped(format!(
            "{clean_path}@{}: exceeds MAX_BLOB_BYTES ({MAX_BLOB_BYTES})",
            &oid.as_str()[..8]
        )));
    }
    if out.exit_code != Some(0) {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "git show failed for '{clean_path}' at {}: {}",
            oid.as_str(),
            stderr.trim()
        ));
    }
    if out.stdout.contains(&0) {
        return Ok(BlobReadOutcome::Skipped(format!(
            "{clean_path}@{}: binary blob skipped",
            &oid.as_str()[..8]
        )));
    }
    match String::from_utf8(out.stdout) {
        Ok(text) => Ok(BlobReadOutcome::Text(text)),
        Err(_) => Ok(BlobReadOutcome::Skipped(format!(
            "{clean_path}@{}: non-UTF8 blob skipped",
            &oid.as_str()[..8]
        ))),
    }
}

/// Extracts AST function metadata for all named functions and methods in `source`.
pub fn extract_functions_from_source(
    rel_path: &str,
    source: &str,
) -> Result<Vec<ExtractedFunction>, String> {
    if source.len() > MAX_BLOB_BYTES {
        return Err(format!(
            "source for '{rel_path}' exceeds MAX_BLOB_BYTES ({} > {MAX_BLOB_BYTES})",
            source.len()
        ));
    }
    let language = infer_diff_language(rel_path)
        .ok_or_else(|| format!("unsupported extension for AST function diff: '{rel_path}'"))?;

    let mut parser = Parser::new();
    parser
        .set_language(&ts_language_for(language))
        .map_err(|e| format!("failed configuring tree-sitter language for '{rel_path}': {e}"))?;

    let tree = parser
        .parse(source, None)
        .ok_or_else(|| format!("tree-sitter returned no syntax tree for '{rel_path}'"))?;

    let mut extractor = FunctionAstExtractor {
        language,
        source,
        visited_nodes: 0,
        functions: Vec::new(),
    };
    extractor.walk(tree.root_node(), 0, None, None, false);
    Ok(extractor.functions)
}

struct FunctionAstExtractor<'a> {
    language: SupportedDiffLanguage,
    source: &'a str,
    visited_nodes: usize,
    functions: Vec<ExtractedFunction>,
}

impl<'a> FunctionAstExtractor<'a> {
    fn walk(
        &mut self,
        node: Node<'a>,
        depth: usize,
        parent: Option<Node<'a>>,
        grandparent: Option<Node<'a>>,
        in_method_container: bool,
    ) {
        if self.visited_nodes >= MAX_AST_NODES
            || depth > MAX_NESTING_DEPTH
            || self.functions.len() >= MAX_FUNCTIONS_PER_FILE
        {
            return;
        }
        self.visited_nodes += 1;

        self.try_extract(node, parent, grandparent, in_method_container);

        let next_container = in_method_container || is_method_container(self.language, node.kind());
        let count = node.child_count();
        for i in 0..count {
            if let Some(child) = node.child(i) {
                self.walk(child, depth + 1, Some(node), parent, next_container);
            }
        }
    }

    fn try_extract(
        &mut self,
        node: Node<'a>,
        parent: Option<Node<'a>>,
        grandparent: Option<Node<'a>>,
        in_method_container: bool,
    ) {
        match self.language {
            SupportedDiffLanguage::Rust => {
                if node.kind() == "function_item"
                    && let Some(name_node) = node.child_by_field_name("name")
                    && let Some(raw_name) = node_text(name_node, self.source)
                {
                    let name = raw_name.trim().to_string();
                    if name.is_empty() {
                        return;
                    }
                    let kind = if in_method_container {
                        "method"
                    } else {
                        "function"
                    };
                    let visibility =
                        infer_visibility(self.language, node, parent, &name, self.source);
                    let body = node.child_by_field_name("body");
                    self.record_function(node, name, kind, visibility, node, body);
                }
            }
            SupportedDiffLanguage::TypeScript
            | SupportedDiffLanguage::Tsx
            | SupportedDiffLanguage::JavaScript
            | SupportedDiffLanguage::Jsx => match node.kind() {
                "function_declaration" | "generator_function_declaration" | "method_definition" => {
                    if let Some(name_node) = node.child_by_field_name("name")
                        && let Some(raw_name) = node_text(name_node, self.source)
                    {
                        let name = raw_name.trim().to_string();
                        if name.is_empty() {
                            return;
                        }
                        let kind = if node.kind() == "method_definition" {
                            "method"
                        } else {
                            "function"
                        };
                        let visibility =
                            infer_visibility(self.language, node, parent, &name, self.source);
                        let body = node.child_by_field_name("body");
                        self.record_function(node, name, kind, visibility, node, body);
                    }
                }
                "variable_declarator" => {
                    if let (Some(name_node), Some(val_node)) = (
                        node.child_by_field_name("name"),
                        node.child_by_field_name("value"),
                    ) && name_node.kind() == "identifier"
                        && matches!(val_node.kind(), "arrow_function" | "function_expression")
                        && let Some(raw_name) = node_text(name_node, self.source)
                    {
                        let name = raw_name.trim().to_string();
                        if name.is_empty() {
                            return;
                        }
                        let visibility =
                            if grandparent.is_some_and(|gp| gp.kind() == "export_statement") {
                                FunctionVisibility::Public
                            } else {
                                FunctionVisibility::Private
                            };
                        let body = val_node.child_by_field_name("body");
                        self.record_function(node, name, "function", visibility, node, body);
                    }
                }
                _ => {}
            },
            SupportedDiffLanguage::Python => {
                if node.kind() == "function_definition"
                    && let Some(name_node) = node.child_by_field_name("name")
                    && let Some(raw_name) = node_text(name_node, self.source)
                {
                    let name = raw_name.trim().to_string();
                    if name.is_empty() {
                        return;
                    }
                    let kind = if in_method_container {
                        "method"
                    } else {
                        "function"
                    };
                    let visibility =
                        infer_visibility(self.language, node, parent, &name, self.source);
                    let body = node.child_by_field_name("body");
                    self.record_function(node, name, kind, visibility, node, body);
                }
            }
            SupportedDiffLanguage::CSharp => {
                if matches!(
                    node.kind(),
                    "method_declaration" | "constructor_declaration" | "local_function_statement"
                ) && let Some(name_node) = node.child_by_field_name("name")
                    && let Some(raw_name) = node_text(name_node, self.source)
                {
                    let name = raw_name.trim().to_string();
                    if name.is_empty() {
                        return;
                    }
                    let kind = if node.kind() == "local_function_statement" {
                        "function"
                    } else {
                        "method"
                    };
                    let visibility =
                        infer_visibility(self.language, node, parent, &name, self.source);
                    let body = node.child_by_field_name("body");
                    self.record_function(node, name, kind, visibility, node, body);
                }
            }
        }
    }

    fn record_function(
        &mut self,
        span_node: Node<'a>,
        name: String,
        kind: &str,
        visibility: FunctionVisibility,
        header_root: Node<'a>,
        body_node: Option<Node<'a>>,
    ) {
        let start_line = span_node.start_position().row + 1;
        let end_line = span_node.end_position().row + 1;
        let line_count = end_line.saturating_sub(start_line) + 1;

        let header_end_byte = body_node
            .map(|b| b.start_byte())
            .unwrap_or_else(|| header_root.end_byte());
        let signature =
            extract_normalized_signature(self.language, header_root, header_end_byte, self.source);

        let (cyclomatic_complexity, body_fingerprint) = match body_node {
            Some(body) => (
                compute_cyclomatic_complexity(self.language, body, self.source),
                compute_body_fingerprint(body, self.source),
            ),
            None => (1, String::new()),
        };

        self.functions.push(ExtractedFunction {
            name,
            kind: kind.to_string(),
            signature,
            visibility,
            start_line,
            end_line,
            line_count,
            cyclomatic_complexity,
            body_fingerprint,
        });
    }
}

fn is_method_container(lang: SupportedDiffLanguage, kind: &str) -> bool {
    match lang {
        SupportedDiffLanguage::Rust => matches!(kind, "impl_item" | "trait_item"),
        SupportedDiffLanguage::Python => kind == "class_definition",
        SupportedDiffLanguage::TypeScript
        | SupportedDiffLanguage::Tsx
        | SupportedDiffLanguage::JavaScript
        | SupportedDiffLanguage::Jsx => matches!(kind, "class_declaration" | "class"),
        SupportedDiffLanguage::CSharp => matches!(
            kind,
            "class_declaration"
                | "struct_declaration"
                | "interface_declaration"
                | "record_declaration"
        ),
    }
}

fn node_text<'a>(node: Node<'a>, source: &'a str) -> Option<&'a str> {
    node.utf8_text(source.as_bytes()).ok()
}

fn is_comment_kind(kind: &str) -> bool {
    matches!(kind, "line_comment" | "block_comment" | "comment")
}

fn is_visibility_node(lang: SupportedDiffLanguage, node: Node<'_>, source: &str) -> bool {
    match lang {
        SupportedDiffLanguage::Rust => node.kind() == "visibility_modifier",
        SupportedDiffLanguage::TypeScript
        | SupportedDiffLanguage::Tsx
        | SupportedDiffLanguage::JavaScript
        | SupportedDiffLanguage::Jsx => node.kind() == "accessibility_modifier",
        SupportedDiffLanguage::CSharp => {
            node.kind() == "modifier"
                && node_text(node, source).is_some_and(|t| {
                    matches!(t.trim(), "public" | "private" | "protected" | "internal")
                })
        }
        SupportedDiffLanguage::Python => false,
    }
}

fn extract_normalized_signature(
    lang: SupportedDiffLanguage,
    header_root: Node<'_>,
    header_end_byte: usize,
    source: &str,
) -> String {
    let mut tokens: Vec<&str> = Vec::new();
    let mut stack = vec![(header_root, 0usize)];

    while let Some((node, depth)) = stack.pop() {
        if depth > MAX_NESTING_DEPTH || node.start_byte() >= header_end_byte {
            continue;
        }
        if is_comment_kind(node.kind()) || is_visibility_node(lang, node, source) {
            continue;
        }
        if node.child_count() == 0 {
            if node.end_byte() <= header_end_byte
                && let Some(txt) = node_text(node, source)
            {
                let trimmed = txt.trim();
                if !trimmed.is_empty() {
                    tokens.push(trimmed);
                }
            }
            continue;
        }
        for i in (0..node.child_count()).rev() {
            if let Some(child) = node.child(i) {
                stack.push((child, depth + 1));
            }
        }
    }

    // Strip trailing comma immediately before `)` so formatting reflows do not alter signatures.
    let mut cleaned: Vec<&str> = Vec::with_capacity(tokens.len());
    for (idx, &tok) in tokens.iter().enumerate() {
        if tok == "," && tokens.get(idx + 1) == Some(&")") {
            continue;
        }
        cleaned.push(tok);
    }

    format_signature_tokens(&cleaned)
}

fn format_signature_tokens(tokens: &[&str]) -> String {
    let mut out = String::new();
    let mut prev: Option<&str> = None;
    for &tok in tokens {
        if let Some(p) = prev {
            let no_space_before = matches!(tok, "," | ")" | "]" | ";" | ":" | "::");
            let no_space_after = matches!(p, "(" | "[" | "::" | "&" | "'" | "#");
            let call_open = tok == "("
                && !matches!(
                    p,
                    "fn" | "function" | "return" | "where" | "=" | "=>" | "->" | ":" | ","
                );
            if !no_space_before && !no_space_after && !call_open {
                out.push(' ');
            }
        }
        out.push_str(tok);
        prev = Some(tok);
    }
    out
}

fn infer_visibility(
    lang: SupportedDiffLanguage,
    node: Node<'_>,
    parent: Option<Node<'_>>,
    name: &str,
    source: &str,
) -> FunctionVisibility {
    match lang {
        SupportedDiffLanguage::Rust => {
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i)
                    && child.kind() == "visibility_modifier"
                {
                    return FunctionVisibility::Public;
                }
            }
            FunctionVisibility::Private
        }
        SupportedDiffLanguage::TypeScript
        | SupportedDiffLanguage::Tsx
        | SupportedDiffLanguage::JavaScript
        | SupportedDiffLanguage::Jsx => {
            if parent.is_some_and(|p| p.kind() == "export_statement") {
                return FunctionVisibility::Public;
            }
            if node.kind() == "method_definition" {
                for i in 0..node.child_count() {
                    if let Some(child) = node.child(i)
                        && child.kind() == "accessibility_modifier"
                        && let Some(txt) = node_text(child, source)
                    {
                        return match txt.trim() {
                            "private" => FunctionVisibility::Private,
                            "public" | "protected" => FunctionVisibility::Public,
                            _ => FunctionVisibility::Unknown,
                        };
                    }
                }
                return FunctionVisibility::Public;
            }
            FunctionVisibility::Private
        }
        SupportedDiffLanguage::Python => {
            if name.starts_with("__") && name.ends_with("__") {
                FunctionVisibility::Public
            } else if name.starts_with('_') {
                FunctionVisibility::Private
            } else {
                FunctionVisibility::Public
            }
        }
        SupportedDiffLanguage::CSharp => {
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i)
                    && child.kind() == "modifier"
                    && let Some(txt) = node_text(child, source)
                {
                    match txt.trim() {
                        "public" | "internal" | "protected" => return FunctionVisibility::Public,
                        "private" => return FunctionVisibility::Private,
                        _ => {}
                    }
                }
            }
            FunctionVisibility::Private
        }
    }
}

fn is_nested_function_boundary(lang: SupportedDiffLanguage, kind: &str) -> bool {
    match lang {
        SupportedDiffLanguage::Rust => matches!(kind, "function_item" | "closure_expression"),
        SupportedDiffLanguage::TypeScript
        | SupportedDiffLanguage::Tsx
        | SupportedDiffLanguage::JavaScript
        | SupportedDiffLanguage::Jsx => matches!(
            kind,
            "function_declaration"
                | "function_expression"
                | "arrow_function"
                | "method_definition"
                | "generator_function_declaration"
        ),
        SupportedDiffLanguage::Python => matches!(kind, "function_definition" | "lambda"),
        SupportedDiffLanguage::CSharp => matches!(
            kind,
            "method_declaration" | "local_function_statement" | "constructor_declaration"
        ),
    }
}

fn compute_cyclomatic_complexity(
    lang: SupportedDiffLanguage,
    body: Node<'_>,
    source: &str,
) -> usize {
    let mut decisions = 0usize;
    let mut stack = Vec::with_capacity(64);
    for i in (0..body.child_count()).rev() {
        if let Some(child) = body.child(i) {
            stack.push((child, 1usize));
        }
    }
    while let Some((node, depth)) = stack.pop() {
        if depth > MAX_NESTING_DEPTH || is_nested_function_boundary(lang, node.kind()) {
            continue;
        }
        if is_decision_node(lang, node, source) {
            decisions += 1;
        }
        for i in (0..node.child_count()).rev() {
            if let Some(child) = node.child(i) {
                stack.push((child, depth + 1));
            }
        }
    }
    1 + decisions
}

fn is_decision_node(lang: SupportedDiffLanguage, node: Node<'_>, source: &str) -> bool {
    let kind = node.kind();
    if matches!(
        kind,
        "if_expression"
            | "if_statement"
            | "elif_clause"
            | "else_if_clause"
            | "for_expression"
            | "for_statement"
            | "for_in_statement"
            | "foreach_statement"
            | "while_expression"
            | "while_statement"
            | "do_statement"
            | "loop_expression"
            | "match_arm"
            | "switch_case"
            | "switch_section"
            | "switch_expression_arm"
            | "case_clause"
            | "catch_clause"
            | "except_clause"
            | "conditional_expression"
            | "ternary_expression"
    ) {
        return true;
    }
    if matches!(kind, "binary_expression" | "boolean_operator")
        && let Some(op) = node.child_by_field_name("operator")
        && let Some(txt) = node_text(op, source)
    {
        return matches!(txt, "&&" | "||" | "and" | "or" | "??");
    }
    lang == SupportedDiffLanguage::Python && kind == "boolean_operator"
}

fn compute_body_fingerprint(body: Node<'_>, source: &str) -> String {
    let mut hasher = Sha256::new();
    let mut token_count = 0usize;
    let mut stack = vec![(body, 0usize)];

    while let Some((node, depth)) = stack.pop() {
        if depth > MAX_NESTING_DEPTH || is_comment_kind(node.kind()) {
            continue;
        }
        if node.child_count() == 0 {
            if let Some(txt) = node_text(node, source) {
                let trimmed = txt.trim();
                if !trimmed.is_empty() {
                    if token_count >= MAX_BODY_TOKENS {
                        break;
                    }
                    token_count += 1;
                    hasher.update(trimmed.as_bytes());
                    hasher.update(b"\x1f");
                }
            }
            continue;
        }
        for i in (0..node.child_count()).rev() {
            if let Some(child) = node.child(i) {
                stack.push((child, depth + 1));
            }
        }
    }

    if token_count == 0 {
        return String::new();
    }
    format!("{:x}", hasher.finalize())
}

/// Compares `base` and `head` source strings for a single file path and classifies all
/// semantic function-level changes (`Added`, `Removed`, `SignatureChanged`,
/// `VisibilityChanged`, `BodyModified`, and `RenamedOrMoved`).
pub fn compare_source_pair(
    rel_path: &str,
    base_source: Option<&str>,
    head_source: Option<&str>,
) -> Result<Vec<FunctionDiffEntry>, String> {
    let clean_path = normalize_repo_rel_path(rel_path)?;
    let base_fns = match base_source {
        Some(src) => extract_functions_from_source(&clean_path, src)?,
        None => Vec::new(),
    };
    let head_fns = match head_source {
        Some(src) => extract_functions_from_source(&clean_path, src)?,
        None => Vec::new(),
    };

    let base_items: Vec<(String, ExtractedFunction)> = base_fns
        .into_iter()
        .map(|f| (clean_path.clone(), f))
        .collect();
    let head_items: Vec<(String, ExtractedFunction)> = head_fns
        .into_iter()
        .map(|f| (clean_path.clone(), f))
        .collect();

    Ok(diff_function_sets(&base_items, &head_items))
}

/// Performs a read-only semantic AST function diff between `base_rev` and `head_rev`
/// in `repo_dir`, reading Git object blobs directly without touching the working tree.
pub fn compare_repo_functions(
    repo_dir: &Path,
    base_rev: &str,
    head_rev: &str,
) -> Result<FunctionDiffReport, String> {
    let base_oid = resolve_commit_oid_local(repo_dir, base_rev)?;
    let head_oid = resolve_commit_oid_local(repo_dir, head_rev)?;

    let (raw_changes, truncated) =
        list_changed_files(repo_dir, &base_oid, &head_oid, MAX_DIFF_FILES)?;

    let mut changed_paths_set = BTreeSet::new();
    let mut skipped_files = Vec::new();
    let mut base_items: Vec<(String, ExtractedFunction)> = Vec::new();
    let mut head_items: Vec<(String, ExtractedFunction)> = Vec::new();
    let mut buttons = ButtonDiff::default();

    for ch in &raw_changes {
        changed_paths_set.insert(ch.new_path.clone());
        if let Some(old) = &ch.old_path {
            changed_paths_set.insert(old.clone());
        }

        let base_target_path = match ch.status_char {
            'A' => None,
            'R' | 'C' => ch.old_path.as_deref(),
            _ => Some(ch.new_path.as_str()),
        };
        let head_target_path = match ch.status_char {
            'D' => None,
            _ => Some(ch.new_path.as_str()),
        };
        compare_changed_buttons(
            repo_dir,
            &base_oid,
            &head_oid,
            base_target_path,
            head_target_path,
            &mut buttons,
        );

        if let Some(bp) = base_target_path {
            if infer_diff_language(bp).is_some() {
                match read_git_blob_text(repo_dir, &base_oid, bp)? {
                    BlobReadOutcome::Text(src) => {
                        let fns = extract_functions_from_source(bp, &src)?;
                        for f in fns {
                            base_items.push((bp.to_string(), f));
                        }
                    }
                    BlobReadOutcome::Skipped(reason) => skipped_files.push(reason),
                }
            } else {
                skipped_files.push(format!("{bp}: unsupported extension"));
            }
        }

        if let Some(hp) = head_target_path
            && ch.status_char != 'C'
        {
            if infer_diff_language(hp).is_some() {
                match read_git_blob_text(repo_dir, &head_oid, hp)? {
                    BlobReadOutcome::Text(src) => {
                        let fns = extract_functions_from_source(hp, &src)?;
                        for f in fns {
                            head_items.push((hp.to_string(), f));
                        }
                    }
                    BlobReadOutcome::Skipped(reason) => skipped_files.push(reason),
                }
            } else if base_target_path != Some(hp) {
                skipped_files.push(format!("{hp}: unsupported extension"));
            }
        }
    }

    let entries = diff_function_sets(&base_items, &head_items);
    let summary = summarize_entries(&entries);

    Ok(FunctionDiffReport {
        schema_version: GITOPS_SCHEMA_VERSION,
        base_rev: base_rev.trim().to_string(),
        head_rev: head_rev.trim().to_string(),
        base_oid: base_oid.as_str().to_string(),
        head_oid: head_oid.as_str().to_string(),
        changed_paths: changed_paths_set.into_iter().collect(),
        skipped_files,
        truncated,
        summary,
        entries,
        buttons,
    })
}

fn compare_changed_buttons(
    repo: &Path,
    base: &GitOid,
    head: &GitOid,
    before: Option<&str>,
    after: Option<&str>,
    result: &mut ButtonDiff,
) {
    let is_jsx = |path: &str| path.ends_with(".tsx") || path.ends_with(".jsx");
    if !before.is_some_and(is_jsx) && !after.is_some_and(is_jsx) {
        return;
    }
    let load = |oid: &GitOid, path: Option<&str>| {
        let Some(path) = path else {
            return Ok(Vec::new());
        };
        if !is_jsx(path) {
            return Err(format!("{path}: unsupported UI syntax"));
        }
        match read_git_blob_text(repo, oid, path)? {
            BlobReadOutcome::Text(source) => source_graph::static_jsx_buttons(&source)
                .map_err(|error| format!("{path}: {error}")),
            BlobReadOutcome::Skipped(reason) => Err(reason),
        }
    };
    let (old, new) = match (load(base, before), load(head, after)) {
        (Ok(old), Ok(new)) => (old, new),
        (Err(error), _) | (_, Err(error)) => {
            result.coverage_gaps.push(error);
            return;
        }
    };
    result.files_compared += 1;
    let keys: BTreeSet<_> = old
        .iter()
        .chain(&new)
        .map(|button| button.key.as_str())
        .collect();
    for key in keys {
        let mut old_matches = old.iter().filter(|button| button.key == key);
        let mut new_matches = new.iter().filter(|button| button.key == key);
        let (left, right) = (old_matches.next(), new_matches.next());
        if old_matches.next().is_some() || new_matches.next().is_some() {
            result.coverage_gaps.push(format!(
                "{}: ambiguous repeated button identity",
                after.or(before).unwrap_or_default()
            ));
            continue;
        }
        let change = match (left, right) {
            (Some(left), Some(right))
                if left.fingerprint != right.fingerprint || before != after =>
            {
                "changed"
            }
            (Some(_), None) => "removed",
            (None, Some(_)) => "added",
            _ => continue,
        };
        let location = |path: &str, button: &source_graph::StaticButton| ButtonLocation {
            path: path.into(),
            line: button.line,
            name: button.name.clone(),
        };
        result.changes.push(ButtonChange {
            change: change.into(),
            before: before
                .zip(left)
                .map(|(path, button)| location(path, button)),
            after: after
                .zip(right)
                .map(|(path, button)| location(path, button)),
        });
    }
}

fn summarize_entries(entries: &[FunctionDiffEntry]) -> FunctionDiffSummary {
    let mut s = FunctionDiffSummary::default();
    for e in entries {
        match e.change_kind {
            FunctionChangeKind::Added => s.added += 1,
            FunctionChangeKind::Removed => s.removed += 1,
            FunctionChangeKind::SignatureChanged => s.signature_changed += 1,
            FunctionChangeKind::VisibilityChanged => s.visibility_changed += 1,
            FunctionChangeKind::BodyModified => s.body_modified += 1,
            FunctionChangeKind::RenamedOrMoved => s.renamed_or_moved += 1,
        }
        s.net_lines_delta += e.lines_delta;
        s.net_complexity_delta += e.complexity_delta;
    }
    s
}

fn diff_function_sets(
    base_items: &[(String, ExtractedFunction)],
    head_items: &[(String, ExtractedFunction)],
) -> Vec<FunctionDiffEntry> {
    let mut base_used = vec![false; base_items.len()];
    let mut head_used = vec![false; head_items.len()];
    let mut entries = Vec::new();

    // Group indices by `(path, name)` for same-file semantic evolution checks.
    let mut base_by_key: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    for (idx, (p, f)) in base_items.iter().enumerate() {
        base_by_key
            .entry((p.as_str(), f.name.as_str()))
            .or_default()
            .push(idx);
    }
    let mut head_by_key: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    for (idx, (p, f)) in head_items.iter().enumerate() {
        head_by_key
            .entry((p.as_str(), f.name.as_str()))
            .or_default()
            .push(idx);
    }

    for (key, b_indices) in &base_by_key {
        let Some(h_indices) = head_by_key.get(key) else {
            continue;
        };

        // Pass 1: consume identical functions (unchanged).
        for &bi in b_indices {
            let bf = &base_items[bi].1;
            for &hi in h_indices {
                if head_used[hi] {
                    continue;
                }
                let hf = &head_items[hi].1;
                if bf.signature == hf.signature
                    && bf.visibility == hf.visibility
                    && bf.body_fingerprint == hf.body_fingerprint
                {
                    base_used[bi] = true;
                    head_used[hi] = true;
                    break;
                }
            }
        }

        // Pass 2: pair remaining same-file + same-name functions by matching signature first,
        // then in declaration order.
        for &bi in b_indices {
            if base_used[bi] {
                continue;
            }
            let (bp, bf) = &base_items[bi];
            let matched_hi = h_indices
                .iter()
                .copied()
                .find(|&hi| !head_used[hi] && head_items[hi].1.signature == bf.signature)
                .or_else(|| h_indices.iter().copied().find(|&hi| !head_used[hi]));

            if let Some(hi) = matched_hi {
                base_used[bi] = true;
                head_used[hi] = true;
                let (_hp, hf) = &head_items[hi];
                let body_changed = bf.body_fingerprint != hf.body_fingerprint;
                let change_kind = if bf.signature != hf.signature {
                    FunctionChangeKind::SignatureChanged
                } else if bf.visibility != hf.visibility {
                    FunctionChangeKind::VisibilityChanged
                } else {
                    FunctionChangeKind::BodyModified
                };
                entries.push(build_paired_entry(
                    bp,
                    bp,
                    bf,
                    hf,
                    change_kind,
                    body_changed,
                ));
            }
        }
    }

    // Pass 3: match remaining removed vs added functions with identical non-empty body_fingerprint
    // as RenamedOrMoved (preferring same function name first when moved across files).
    for prefer_same_name in [true, false] {
        for (bi, (bp, bf)) in base_items.iter().enumerate() {
            if base_used[bi] || bf.body_fingerprint.is_empty() {
                continue;
            }
            for (hi, (hp, hf)) in head_items.iter().enumerate() {
                if head_used[hi] || hf.body_fingerprint != bf.body_fingerprint {
                    continue;
                }
                if prefer_same_name && bf.name != hf.name {
                    continue;
                }
                base_used[bi] = true;
                head_used[hi] = true;
                entries.push(build_paired_entry(
                    bp,
                    hp,
                    bf,
                    hf,
                    FunctionChangeKind::RenamedOrMoved,
                    false,
                ));
                break;
            }
        }
    }

    // Pass 4: remaining removed and added functions.
    for (bi, (bp, bf)) in base_items.iter().enumerate() {
        if !base_used[bi] {
            entries.push(FunctionDiffEntry {
                path: bp.clone(),
                previous_path: None,
                name: bf.name.clone(),
                previous_name: None,
                kind: bf.kind.clone(),
                change_kind: FunctionChangeKind::Removed,
                signature_before: Some(bf.signature.clone()),
                signature_after: None,
                visibility_before: Some(bf.visibility),
                visibility_after: None,
                body_changed: true,
                start_line_before: Some(bf.start_line),
                end_line_before: Some(bf.end_line),
                start_line_after: None,
                end_line_after: None,
                lines_delta: -(bf.line_count as isize),
                complexity_before: Some(bf.cyclomatic_complexity),
                complexity_after: None,
                complexity_delta: -(bf.cyclomatic_complexity as isize),
                body_fingerprint_before: Some(bf.body_fingerprint.clone()),
                body_fingerprint_after: None,
            });
        }
    }

    for (hi, (hp, hf)) in head_items.iter().enumerate() {
        if !head_used[hi] {
            entries.push(FunctionDiffEntry {
                path: hp.clone(),
                previous_path: None,
                name: hf.name.clone(),
                previous_name: None,
                kind: hf.kind.clone(),
                change_kind: FunctionChangeKind::Added,
                signature_before: None,
                signature_after: Some(hf.signature.clone()),
                visibility_before: None,
                visibility_after: Some(hf.visibility),
                body_changed: true,
                start_line_before: None,
                end_line_before: None,
                start_line_after: Some(hf.start_line),
                end_line_after: Some(hf.end_line),
                lines_delta: hf.line_count as isize,
                complexity_before: None,
                complexity_after: Some(hf.cyclomatic_complexity),
                complexity_delta: hf.cyclomatic_complexity as isize,
                body_fingerprint_before: None,
                body_fingerprint_after: Some(hf.body_fingerprint.clone()),
            });
        }
    }

    entries.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then_with(|| {
                a.start_line_after
                    .or(a.start_line_before)
                    .cmp(&b.start_line_after.or(b.start_line_before))
            })
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.change_kind.cmp(&b.change_kind))
    });
    entries
}

fn build_paired_entry(
    base_path: &str,
    head_path: &str,
    bf: &ExtractedFunction,
    hf: &ExtractedFunction,
    change_kind: FunctionChangeKind,
    body_changed: bool,
) -> FunctionDiffEntry {
    FunctionDiffEntry {
        path: head_path.to_string(),
        previous_path: (base_path != head_path).then(|| base_path.to_string()),
        name: hf.name.clone(),
        previous_name: (bf.name != hf.name).then(|| bf.name.clone()),
        kind: hf.kind.clone(),
        change_kind,
        signature_before: Some(bf.signature.clone()),
        signature_after: Some(hf.signature.clone()),
        visibility_before: Some(bf.visibility),
        visibility_after: Some(hf.visibility),
        body_changed,
        start_line_before: Some(bf.start_line),
        end_line_before: Some(bf.end_line),
        start_line_after: Some(hf.start_line),
        end_line_after: Some(hf.end_line),
        lines_delta: hf.line_count as isize - bf.line_count as isize,
        complexity_before: Some(bf.cyclomatic_complexity),
        complexity_after: Some(hf.cyclomatic_complexity),
        complexity_delta: hf.cyclomatic_complexity as isize - bf.cyclomatic_complexity as isize,
        body_fingerprint_before: Some(bf.body_fingerprint.clone()),
        body_fingerprint_after: Some(hf.body_fingerprint.clone()),
    }
}

/// Maps changed paths and optional `source_graph` syntactic impact (`impacted_files`,
/// `impacted_symbols`, `impacted_controls` / `data-testid`s) into concrete QA Forge checks.
pub fn plan_impacted_qa(
    repo_dir: &Path,
    diff: &FunctionDiffReport,
) -> Result<ImpactedQaPlan, String> {
    ensure_repo_dir(repo_dir)?;

    let mut impacted_files = Vec::new();
    let mut impacted_symbols = Vec::new();
    let mut impacted_controls = Vec::new();
    let mut source_graph_used = false;
    let mut source_graph_note = None;

    if !diff.changed_paths.is_empty() {
        let canonical = fs::canonicalize(repo_dir)
            .map_err(|e| format!("failed canonicalizing '{}': {e}", repo_dir.display()))?;
        let mut root_hasher = Sha256::new();
        root_hasher.update(canonical.to_string_lossy().as_bytes());
        let root_hex = format!("{:x}", root_hasher.finalize());

        let subdir = crate::runtime::resolve_qa_data_subdir("gitops-impact")?;
        fs::create_dir_all(&subdir)
            .map_err(|e| format!("failed creating gitops-impact subdir: {e}"))?;
        let db_path = subdir.join(format!("impact_{}.sqlite", &root_hex[..16]));

        let rev_tag =
            if diff.head_oid.len() == 40 && diff.head_oid.bytes().all(|b| b.is_ascii_hexdigit()) {
                diff.head_oid.as_str()
            } else {
                "head"
            };

        match source_graph::index(&canonical, &db_path, rev_tag) {
            Ok(_) => {
                let capped_paths: Vec<String> =
                    diff.changed_paths.iter().take(256).cloned().collect();
                match source_graph::impact_from_paths(&db_path, &capped_paths, 2) {
                    Ok(impact) => {
                        source_graph_used = true;
                        impacted_files = impact.impacted_files;
                        impacted_symbols = impact.impacted_symbols;
                        impacted_controls = impact.impacted_controls;
                    }
                    Err(e) => {
                        source_graph_note = Some(format!("source_graph impact skipped: {e}"));
                    }
                }
            }
            Err(e) => {
                source_graph_note = Some(format!("source_graph index skipped: {e}"));
            }
        }
    }

    let mut check_map: BTreeMap<String, QaCheckRecommendation> = BTreeMap::new();
    let mut register = |check_id: &str, component: &str, reason: &str| {
        check_map
            .entry(check_id.to_string())
            .or_insert_with(|| QaCheckRecommendation {
                check_id: check_id.to_string(),
                component: component.to_string(),
                reason: reason.to_string(),
            });
    };

    let mut all_paths: BTreeSet<String> = diff.changed_paths.iter().cloned().collect();
    for f in &impacted_files {
        all_paths.insert(f.rel_path.clone());
    }

    for path in &all_paths {
        let lower = path.to_ascii_lowercase();

        if lower.contains("fixtures/web")
            || lower.contains("src/scenario")
            || lower.contains("src/explorer")
            || lower.contains("src/design")
            || lower.starts_with("web/")
        {
            register(
                "WEB-FORM-001",
                "web",
                &format!("web workflow impacted by {path}"),
            );
            register(
                "D02",
                "web",
                &format!("synthetic sign-in rule AUTH-01 impacted by {path}"),
            );
            register(
                "D03",
                "web",
                &format!("search/retry rule SEARCH-01 impacted by {path}"),
            );
        }

        if lower.contains("src/browser") || lower.contains("browser/") {
            register(
                "WEB-FORM-001",
                "browser",
                &format!("CDP browser driver impacted by {path}"),
            );
            register(
                "D02",
                "browser",
                &format!("CDP login check impacted by {path}"),
            );
            register(
                "D03",
                "browser",
                &format!("CDP search check impacted by {path}"),
            );
        }

        if lower.contains("invoice") {
            for case_id in ["P01", "P02", "P03", "P04", "P05", "P06", "P07", "P08"] {
                register(
                    case_id,
                    "invoice",
                    &format!("invoice print/export matrix impacted by {path}"),
                );
            }
        }

        if lower.contains("tauri")
            || lower.contains("business_oracle")
            || lower.contains("target-mcp")
        {
            register(
                "D01",
                "tauri",
                &format!("order discount oracle ORD-01 impacted by {path}"),
            );
            register(
                "tauri_run",
                "tauri",
                &format!("Tauri host/UI workflow impacted by {path}"),
            );
        }

        if lower.contains("winforms")
            || lower.contains("wpf")
            || lower.contains("windows-mcp")
            || lower.contains("src/windows")
        {
            let comp = if lower.contains("wpf") {
                "wpf"
            } else {
                "winforms"
            };
            register(
                "windows_smoke",
                comp,
                &format!("native Windows desktop automation impacted by {path}"),
            );
        }

        if lower.contains("observability") {
            register(
                "backend_logs_scan",
                "observability",
                &format!("observability correlation impacted by {path}"),
            );
            register(
                "tauri_run",
                "observability",
                &format!("correlated sidecar incident check impacted by {path}"),
            );
        }

        if lower.contains("backend_logs") {
            register(
                "backend_logs_scan",
                "backend_logs",
                &format!("backend log parser/audit oracle impacted by {path}"),
            );
        }
    }

    for ctrl in &impacted_controls {
        let tid = ctrl.test_id.to_ascii_lowercase();
        if tid.contains("login") || tid.contains("user") || tid.contains("pass") {
            register(
                "D02",
                "web",
                &format!("control data-testid='{}' impacted", ctrl.test_id),
            );
            register(
                "WEB-FORM-001",
                "web",
                &format!("control data-testid='{}' impacted", ctrl.test_id),
            );
        }
        if tid.contains("search") {
            register(
                "D03",
                "web",
                &format!("control data-testid='{}' impacted", ctrl.test_id),
            );
        }
        if tid.contains("order") || tid.contains("discount") {
            register(
                "D01",
                "tauri",
                &format!("control data-testid='{}' impacted", ctrl.test_id),
            );
        }
    }

    let recommended_checks: Vec<String> = check_map.keys().cloned().collect();
    let check_recommendations: Vec<QaCheckRecommendation> = check_map.into_values().collect();

    Ok(ImpactedQaPlan {
        schema_version: GITOPS_SCHEMA_VERSION,
        base_oid: diff.base_oid.clone(),
        head_oid: diff.head_oid.clone(),
        changed_paths: diff.changed_paths.clone(),
        source_graph_used,
        source_graph_note,
        impacted_files,
        impacted_symbols,
        impacted_controls,
        recommended_checks,
        check_recommendations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitops::clone::DisposableCloneDir;

    fn run_git_test(cwd: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "NUL")
            .output()
            .expect("spawn git for test");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn compares_button_declarations_on_two_branches() {
        let temp = DisposableCloneDir::create(None).unwrap();
        let repo = temp.path();
        run_git_test(repo, &["init", "--initial-branch=main"]);
        run_git_test(repo, &["config", "user.name", "QA Test"]);
        run_git_test(repo, &["config", "user.email", "qa@example.invalid"]);
        let app = repo.join("App.tsx");
        fs::write(&app, r#"const app = <><button data-testid="save" onClick={save}>Save</button><button data-testid="cancel">Cancel</button></>;"#).unwrap();
        run_git_test(repo, &["add", "App.tsx"]);
        run_git_test(repo, &["commit", "-m", "base buttons"]);
        run_git_test(repo, &["checkout", "-b", "review"]);
        fs::write(&app, r#"const app = <><button data-testid="save" onClick={saveDraft}>Save draft</button><button data-testid="reset">Reset</button></>;"#).unwrap();
        run_git_test(repo, &["add", "App.tsx"]);
        run_git_test(repo, &["commit", "-m", "review buttons"]);
        fs::write(&app, "working tree only").unwrap();
        let report = compare_repo_functions(repo, "main", "review").unwrap();
        assert_eq!(report.buttons.files_compared, 1);
        assert!(report.buttons.coverage_gaps.is_empty());
        assert_eq!(report.buttons.changes.len(), 3);
        let save = report
            .buttons
            .changes
            .iter()
            .find(|item| item.change == "changed")
            .unwrap();
        assert_eq!(save.before.as_ref().unwrap().name, "Save");
        assert_eq!(save.after.as_ref().unwrap().name, "Save draft");
        assert_eq!(fs::read_to_string(app).unwrap(), "working tree only");
    }

    #[test]
    fn compare_source_pair_rust_detects_all_change_kinds_and_complexity_delta() {
        let base_rs = r#"
pub fn unchanged(x: i32) -> i32 {
    // comment change in head must not trigger BodyModified
    x + 1
}

pub fn removed_fn(a: i32) -> i32 {
    if a > 0 { a } else { 0 }
}

fn vis_change(v: i32) -> i32 {
    v * 2
}

pub fn sig_change(x: i32) -> i32 {
    x + 10
}

pub fn body_mod(x: i32) -> i32 {
    x + 1
}

fn legacy_helper(n: i32) -> i32 {
    let step = n + 3;
    step * 5
}
"#;

        let head_rs = r#"
pub fn unchanged(x: i32) -> i32 {
    // updated comment only
    x + 1
}

pub fn vis_change(v: i32) -> i32 {
    v * 2
}

pub fn sig_change(x: i32, extra: i32) -> i32 {
    x + 10
}

pub fn body_mod(x: i32) -> i32 {
    if x > 0 && x < 100 {
        for i in 0..x {
            if i == 7 {
                return i;
            }
        }
        x + 2
    } else {
        0
    }
}

fn renamed_helper(n: i32) -> i32 {
    // comment ignored by fingerprint
    let step = n + 3;
    step * 5
}

pub fn newly_added(flag: bool) -> i32 {
    if flag { 1 } else { 2 }
}
"#;

        let entries = compare_source_pair("src/sample.rs", Some(base_rs), Some(head_rs))
            .expect("compare rust pair");

        assert!(
            !entries.iter().any(|e| e.name == "unchanged"),
            "comment-only change must not appear in diff"
        );

        let by_name: BTreeMap<&str, &FunctionDiffEntry> =
            entries.iter().map(|e| (e.name.as_str(), e)).collect();

        assert_eq!(
            by_name["removed_fn"].change_kind,
            FunctionChangeKind::Removed
        );
        assert!(by_name["removed_fn"].complexity_delta < 0);

        assert_eq!(
            by_name["vis_change"].change_kind,
            FunctionChangeKind::VisibilityChanged
        );
        assert_eq!(
            by_name["vis_change"].visibility_before,
            Some(FunctionVisibility::Private)
        );
        assert_eq!(
            by_name["vis_change"].visibility_after,
            Some(FunctionVisibility::Public)
        );
        assert!(!by_name["vis_change"].body_changed);

        assert_eq!(
            by_name["sig_change"].change_kind,
            FunctionChangeKind::SignatureChanged
        );
        assert!(!by_name["sig_change"].body_changed);

        let bm = by_name["body_mod"];
        assert_eq!(bm.change_kind, FunctionChangeKind::BodyModified);
        assert_eq!(bm.complexity_before, Some(1));
        assert!(bm.complexity_after.unwrap_or(0) >= 5);
        assert!(bm.complexity_delta >= 4);
        assert!(bm.lines_delta > 0);

        let ren = by_name["renamed_helper"];
        assert_eq!(ren.change_kind, FunctionChangeKind::RenamedOrMoved);
        assert_eq!(ren.previous_name.as_deref(), Some("legacy_helper"));
        assert!(!ren.body_changed);

        assert_eq!(
            by_name["newly_added"].change_kind,
            FunctionChangeKind::Added
        );
        assert_eq!(by_name["newly_added"].complexity_after, Some(2));
    }

    #[test]
    fn compare_source_pair_typescript_detects_exports_signatures_and_renames() {
        let base_ts = r#"
function internalCalc(a: number): number {
    return a * 2;
}

export function formatOrder(id: string): string {
    return id.trim();
}

export function oldTransform(items: number[]): number {
    let total = 0;
    for (const x of items) {
        total += x;
    }
    return total;
}
"#;

        let head_ts = r#"
export function internalCalc(a: number): number {
    return a * 2;
}

export function formatOrder(id: string, prefix: string): string {
    return prefix + id.trim();
}

export function newTransform(items: number[]): number {
    let total = 0;
    for (const x of items) {
        total += x;
    }
    return total;
}
"#;

        let entries =
            compare_source_pair("fixtures/web/src/utils.ts", Some(base_ts), Some(head_ts))
                .expect("compare ts pair");
        let by_name: BTreeMap<&str, &FunctionDiffEntry> =
            entries.iter().map(|e| (e.name.as_str(), e)).collect();

        assert_eq!(
            by_name["internalCalc"].change_kind,
            FunctionChangeKind::VisibilityChanged
        );
        assert_eq!(
            by_name["formatOrder"].change_kind,
            FunctionChangeKind::SignatureChanged
        );
        assert!(by_name["formatOrder"].body_changed);
        assert_eq!(
            by_name["newTransform"].change_kind,
            FunctionChangeKind::RenamedOrMoved
        );
        assert_eq!(
            by_name["newTransform"].previous_name.as_deref(),
            Some("oldTransform")
        );
    }

    #[test]
    fn compare_repo_functions_reads_git_blobs_without_touching_working_tree() {
        let temp = DisposableCloneDir::create(None).expect("temp dir");
        let repo = temp.path().join("repo");
        fs::create_dir_all(repo.join("fixtures/web/src")).expect("mkdir");
        fs::create_dir_all(repo.join("src/invoice")).expect("mkdir invoice");

        run_git_test(&repo, &["init", "--initial-branch=main"]);
        run_git_test(&repo, &["config", "user.name", "QA Test"]);
        run_git_test(&repo, &["config", "user.email", "qa@example.invalid"]);

        fs::write(
            repo.join("fixtures/web/src/App.tsx"),
            r#"
export function LoginView() {
    return <button data-testid="login-submit">Sign In</button>;
}

function moveMe(x: number): number {
    const y = x + 42;
    return y * 2;
}
"#,
        )
        .expect("write base App.tsx");
        fs::write(
            repo.join("src/invoice/calc.rs"),
            "pub fn total_cents(rows: usize) -> usize { rows * 100 }\n",
        )
        .expect("write base calc.rs");

        run_git_test(&repo, &["add", "."]);
        run_git_test(&repo, &["commit", "-m", "base commit"]);

        fs::write(
            repo.join("fixtures/web/src/App.tsx"),
            r##"
export function LoginView() {
    if (window.location.hash === "#retry") {
        return <button data-testid="login-submit">Retry Sign In</button>;
    }
    return <button data-testid="login-submit">Sign In</button>;
}
"##,
        )
        .expect("write head App.tsx");
        fs::write(
            repo.join("fixtures/web/src/helper.ts"),
            r#"
export function movedHelper(x: number): number {
    const y = x + 42;
    return y * 2;
}
"#,
        )
        .expect("write helper.ts");
        fs::write(
            repo.join("src/invoice/calc.rs"),
            "pub fn total_cents(rows: usize, tax: usize) -> usize { rows * 100 + tax }\n",
        )
        .expect("write head calc.rs");

        run_git_test(&repo, &["add", "-A"]);
        run_git_test(&repo, &["commit", "-m", "head commit"]);

        // Dirty working tree file AFTER commit to prove compare_repo_functions reads Git blobs only.
        let dirty_marker =
            "// DIRTY UNCOMMITTED WORKING TREE EDIT\npub fn uncommitted_ghost() {}\n";
        fs::write(repo.join("src/invoice/calc.rs"), dirty_marker).expect("dirty working tree");

        let report = compare_repo_functions(&repo, "HEAD~1", "HEAD").expect("repo func diff");
        assert_eq!(report.base_oid.len(), 40);
        assert_eq!(report.head_oid.len(), 40);
        assert!(
            !report.entries.iter().any(|e| e.name == "uncommitted_ghost"),
            "must read committed blobs via git show, never dirty working tree"
        );
        assert_eq!(
            fs::read_to_string(repo.join("src/invoice/calc.rs")).unwrap(),
            dirty_marker,
            "working tree must remain completely untouched"
        );

        assert_eq!(report.summary.body_modified, 1);
        assert_eq!(report.summary.signature_changed, 1);
        assert_eq!(report.summary.renamed_or_moved, 1);

        let moved = report
            .entries
            .iter()
            .find(|e| e.name == "movedHelper")
            .expect("cross-file movedHelper");
        assert_eq!(moved.change_kind, FunctionChangeKind::RenamedOrMoved);
        assert_eq!(
            moved.previous_path.as_deref(),
            Some("fixtures/web/src/App.tsx")
        );
        assert_eq!(moved.previous_name.as_deref(), Some("moveMe"));

        let qa_plan = plan_impacted_qa(&repo, &report).expect("plan impacted qa");
        assert!(qa_plan.source_graph_used);
        assert!(
            qa_plan
                .impacted_controls
                .iter()
                .any(|c| c.test_id == "login-submit")
        );
        assert!(
            qa_plan
                .recommended_checks
                .contains(&"WEB-FORM-001".to_string())
        );
        assert!(qa_plan.recommended_checks.contains(&"D02".to_string()));
        assert!(qa_plan.recommended_checks.contains(&"P01".to_string()));
        assert!(qa_plan.recommended_checks.contains(&"P08".to_string()));

        // Unsafe revision injection must fail closed.
        assert!(compare_repo_functions(&repo, "--upload-pack=bad", "HEAD").is_err());
        assert!(compare_repo_functions(&repo, "HEAD@{0}", "HEAD").is_err());
    }
}
