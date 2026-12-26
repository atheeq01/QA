use crate::code_quality::{self, MAX_SOURCE_BYTES, Visibility};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use tree_sitter::{Language as TsLanguage, Node, Parser};

/// Schema version for QE architecture boundary and repository quality reports.
pub const QE_SCHEMA_VERSION: u32 = 1;
/// Maximum number of source files scanned in a single project boundary/quality pass.
pub const MAX_QE_SCAN_FILES: usize = 500;

const MAX_WALK_DEPTH: usize = 16;
const MAX_AST_NODES: usize = 100_000;
const MAX_NESTING_DEPTH: usize = 128;
const MAX_REPORTED_EDGES: usize = 500;
const MAX_REPORTED_CYCLES: usize = 50;
const MAX_HIGH_COMPLEXITY_ITEMS: usize = 50;
const MAX_UNREFERENCED_ITEMS: usize = 200;

/// Resolved or syntactic import edge extracted from a source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportEdgeRecord {
    pub from_path: String,
    pub raw_target: String,
    pub resolved_path: Option<String>,
    pub line: usize,
}

/// Circular dependency cycle across relative project files (`first == last`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyCycle {
    pub files: Vec<String>,
}

/// Architectural or release/test layer boundary violation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundaryViolation {
    pub rule_id: String,
    pub severity: String,
    pub path: String,
    pub line: usize,
    pub forbidden_target: String,
    pub detail: String,
}

/// Report emitted by `check_arch_boundaries`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchBoundaryReport {
    pub schema_version: u32,
    pub files_scanned: usize,
    pub skipped_symlinks: usize,
    pub skipped_files: Vec<String>,
    pub truncated: bool,
    pub total_import_edges: usize,
    pub import_edges: Vec<ImportEdgeRecord>,
    pub cycles: Vec<DependencyCycle>,
    pub violations: Vec<BoundaryViolation>,
    pub passed: bool,
}

/// High-complexity function entry (`cyclomatic_complexity >= 10`) in a repository scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoFunctionComplexity {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub visibility: String,
    pub start_line: usize,
    pub end_line: usize,
    pub line_count: usize,
    pub cyclomatic_complexity: usize,
}

/// Location of a function participating in a duplicate-body group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoFunctionLocation {
    pub path: String,
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
    pub line_count: usize,
}

/// Cross-file or within-file duplicate function body group sharing an AST `body_fingerprint`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoDuplicateBodyGroup {
    pub body_fingerprint: String,
    pub cross_file: bool,
    pub distinct_files: usize,
    pub locations: Vec<RepoFunctionLocation>,
}

/// Aggregated unreferenced private symbol hypothesis across the repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoUnreferencedHypothesis {
    pub path: String,
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
    pub confidence: String,
    pub uncertainty_note: String,
}

/// Repository-wide static code quality summary produced by `scan_repo_code_quality`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoQualitySummary {
    pub schema_version: u32,
    pub files_scanned: usize,
    pub skipped_symlinks: usize,
    pub skipped_files: Vec<String>,
    pub truncated: bool,
    pub total_functions: usize,
    pub parse_error_files: Vec<String>,
    pub high_complexity_functions: Vec<RepoFunctionComplexity>,
    pub duplicate_body_groups: Vec<RepoDuplicateBodyGroup>,
    pub unreferenced_private_hypotheses: Vec<RepoUnreferencedHypothesis>,
    #[serde(default)]
    pub review: Option<crate::code_review::CodeReviewReport>,
}

/// Durable constraint tier recommended by the deterministic QE advisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConstraintKind {
    TypeOrApiInvariant,
    AstTier0Gate,
    ApprovedQaCatalogRule,
    SkillPlaybook,
}

impl ConstraintKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TypeOrApiInvariant => "type_or_api_invariant",
            Self::AstTier0Gate => "ast_tier0_gate",
            Self::ApprovedQaCatalogRule => "approved_qa_catalog_rule",
            Self::SkillPlaybook => "skill_playbook",
        }
    }
}

/// Input describing a recurring defect, architectural risk, or QA finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConstraintInput {
    pub defect_summary: String,
    pub affected_paths: Vec<String>,
    pub can_encode_in_type_or_api: bool,
    pub syntactically_detectable: bool,
    pub business_or_workflow_postcondition: bool,
    pub recurrence_count: usize,
}

impl Default for ConstraintInput {
    fn default() -> Self {
        Self {
            defect_summary: String::new(),
            affected_paths: Vec::new(),
            can_encode_in_type_or_api: false,
            syntactically_detectable: false,
            business_or_workflow_postcondition: false,
            recurrence_count: 1,
        }
    }
}

/// Deterministic durable constraint recommendation mapped to QA Forge enforcement layers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConstraintRecommendation {
    pub kind: ConstraintKind,
    pub rationale: String,
    pub concrete_next_action: String,
    pub qa_forge_target: String,
    pub mapped_qa_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanLang {
    Rust,
    TypeScript,
    Tsx,
    JavaScript,
    Python,
    CSharp,
}

fn infer_scan_lang(rel_path: &str) -> Option<ScanLang> {
    let ext = rel_path
        .rsplit('.')
        .next()
        .filter(|_| rel_path.contains('.'))?
        .to_ascii_lowercase();
    match ext.as_str() {
        "rs" => Some(ScanLang::Rust),
        "ts" => Some(ScanLang::TypeScript),
        "tsx" => Some(ScanLang::Tsx),
        "js" => Some(ScanLang::JavaScript),
        "py" => Some(ScanLang::Python),
        "cs" => Some(ScanLang::CSharp),
        _ => None,
    }
}

fn ts_lang(lang: ScanLang) -> TsLanguage {
    match lang {
        ScanLang::Rust => tree_sitter_rust::LANGUAGE.into(),
        ScanLang::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        ScanLang::Tsx | ScanLang::JavaScript => tree_sitter_typescript::LANGUAGE_TSX.into(),
        ScanLang::Python => tree_sitter_python::LANGUAGE.into(),
        ScanLang::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
    }
}

fn is_excluded_dir(name: &str) -> bool {
    matches!(
        name,
        "target"
            | "node_modules"
            | ".git"
            | ".qa-data"
            | ".agents"
            | ".codex"
            | "dist"
            | "bin"
            | "obj"
            | ".vite"
    )
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    false
}

pub struct WalkResult {
    pub files: Vec<(String, PathBuf, ScanLang)>,
    pub skipped_symlinks: usize,
    pub truncated: bool,
}

pub fn walk_repo_source_files_public(project_dir: &Path) -> Result<WalkResult, String> {
    collect_project_source_files(project_dir)
}

fn collect_project_source_files(project_dir: &Path) -> Result<WalkResult, String> {
    let root_meta = fs::symlink_metadata(project_dir).map_err(|e| {
        format!(
            "failed inspecting project_dir '{}': {e}",
            project_dir.display()
        )
    })?;
    if is_symlink_or_reparse(&root_meta) || !root_meta.is_dir() {
        return Err(format!(
            "project_dir '{}' must be a real directory",
            project_dir.display()
        ));
    }

    let mut out = WalkResult {
        files: Vec::new(),
        skipped_symlinks: 0,
        truncated: false,
    };
    walk_dir_bounded(project_dir, project_dir, 0, &mut out)?;
    Ok(out)
}

fn walk_dir_bounded(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut WalkResult,
) -> Result<(), String> {
    if depth > MAX_WALK_DEPTH {
        out.truncated = true;
        return Ok(());
    }

    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| format!("failed reading directory '{}': {e}", dir.display()))?
        .filter_map(|r| r.ok().map(|e| e.path()))
        .collect();
    entries.sort();

    for path in entries {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_symlink_or_reparse(&meta) {
            out.skipped_symlinks += 1;
            continue;
        }
        if meta.is_dir() {
            if is_excluded_dir(name) {
                continue;
            }
            walk_dir_bounded(root, &path, depth + 1, out)?;
            if out.truncated && out.files.len() >= MAX_QE_SCAN_FILES {
                return Ok(());
            }
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| format!("failed stripping root prefix: {e}"))?
                .to_string_lossy()
                .replace('\\', "/");
            let Some(lang) = infer_scan_lang(&rel) else {
                continue;
            };
            if out.files.len() >= MAX_QE_SCAN_FILES {
                out.truncated = true;
                return Ok(());
            }
            out.files.push((rel, path, lang));
        }
    }
    Ok(())
}

enum SourceFileLoad {
    Loaded(String),
    Skipped(String),
}

fn read_source_bounded(rel_path: &str, abs_path: &Path) -> Result<SourceFileLoad, String> {
    let file = File::open(abs_path)
        .map_err(|e| format!("failed opening '{}': {e}", abs_path.display()))?;
    let len = file
        .metadata()
        .map_err(|e| format!("failed reading metadata '{}': {e}", abs_path.display()))?
        .len();
    if len > MAX_SOURCE_BYTES as u64 {
        return Ok(SourceFileLoad::Skipped(format!(
            "{rel_path}: exceeds MAX_SOURCE_BYTES ({MAX_SOURCE_BYTES})"
        )));
    }
    let mut buf = Vec::with_capacity(len as usize);
    file.take((MAX_SOURCE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed reading '{}': {e}", abs_path.display()))?;
    if buf.len() > MAX_SOURCE_BYTES {
        return Ok(SourceFileLoad::Skipped(format!(
            "{rel_path}: exceeds MAX_SOURCE_BYTES ({MAX_SOURCE_BYTES})"
        )));
    }
    match String::from_utf8(buf) {
        Ok(s) => Ok(SourceFileLoad::Loaded(s)),
        Err(_) => Ok(SourceFileLoad::Skipped(format!(
            "{rel_path}: non-UTF8 file skipped"
        ))),
    }
}

#[derive(Debug, Default)]
struct FileAstImports {
    imports: Vec<(String, usize)>,
    rust_non_test_refs: Vec<(String, usize)>,
}

fn extract_file_imports(lang: ScanLang, source: &str) -> Result<FileAstImports, String> {
    let mut parser = Parser::new();
    parser
        .set_language(&ts_lang(lang))
        .map_err(|e| format!("failed loading tree-sitter grammar: {e}"))?;
    let tree = parser
        .parse(source, None)
        .ok_or_else(|| "tree-sitter returned no syntax tree".to_string())?;

    let mut out = FileAstImports::default();
    let mut visited = 0usize;
    match lang {
        ScanLang::Rust => {
            walk_rust_imports(
                tree.root_node(),
                source.as_bytes(),
                0,
                false,
                false,
                &mut visited,
                &mut out,
            );
        }
        ScanLang::TypeScript | ScanLang::Tsx | ScanLang::JavaScript => {
            walk_ts_imports(
                tree.root_node(),
                source.as_bytes(),
                0,
                &mut visited,
                &mut out,
            );
        }
        ScanLang::Python => {
            walk_python_imports(
                tree.root_node(),
                source.as_bytes(),
                0,
                &mut visited,
                &mut out,
            );
        }
        ScanLang::CSharp => {
            walk_csharp_imports(
                tree.root_node(),
                source.as_bytes(),
                0,
                &mut visited,
                &mut out,
            );
        }
    }
    Ok(out)
}

fn node_str<'a>(node: Node<'a>, src: &'a [u8]) -> &'a str {
    node.utf8_text(src).unwrap_or("")
}

fn item_preceding_attrs(node: Node<'_>, src: &[u8]) -> (bool, bool) {
    let mut is_test = false;
    let mut is_debug_only = false;
    let mut prev = node.prev_sibling();
    while let Some(sib) = prev {
        if sib.kind() == "attribute_item" {
            let compact: String = node_str(sib, src)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            if matches!(compact.as_str(), "#[cfg(test)]" | "#[test]")
                || compact.ends_with("::test]")
            {
                is_test = true;
            }
            if compact == "#[cfg(debug_assertions)]" {
                is_debug_only = true;
            }
            prev = sib.prev_sibling();
        } else if matches!(sib.kind(), "line_comment" | "block_comment") {
            prev = sib.prev_sibling();
        } else {
            break;
        }
    }
    (is_test, is_debug_only)
}

fn join_rust_use_prefix(prefix: &str, seg: &str) -> String {
    let seg_clean: String = seg.chars().filter(|c| !c.is_whitespace()).collect();
    if prefix.is_empty() {
        seg_clean
    } else if seg_clean.is_empty() || seg_clean == "self" {
        prefix.to_string()
    } else {
        format!("{prefix}::{seg_clean}")
    }
}

fn collect_rust_use_tree(
    node: Node<'_>,
    prefix: &str,
    src: &[u8],
    line: usize,
    out: &mut Vec<(String, usize)>,
) {
    match node.kind() {
        "identifier" | "scoped_identifier" | "crate" | "super" | "self" => {
            let full = join_rust_use_prefix(prefix, node_str(node, src));
            if !full.is_empty() {
                out.push((full, line));
            }
        }
        "use_as_clause" => {
            if let Some(path_node) = node.child_by_field_name("path") {
                collect_rust_use_tree(path_node, prefix, src, line, out);
            }
        }
        "use_wildcard" => {
            let raw: String = node_str(node, src)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let base = raw.trim_end_matches("::*").trim_end_matches('*');
            let full = join_rust_use_prefix(prefix, base);
            if !full.is_empty() {
                out.push((full, line));
            }
        }
        "scoped_use_list" => {
            let next_prefix = match node.child_by_field_name("path") {
                Some(p) => join_rust_use_prefix(prefix, node_str(p, src)),
                None => prefix.to_string(),
            };
            if let Some(list) = node.child_by_field_name("list") {
                let mut cursor = list.walk();
                for child in list.named_children(&mut cursor) {
                    collect_rust_use_tree(child, &next_prefix, src, line, out);
                }
            }
        }
        "use_list" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                collect_rust_use_tree(child, prefix, src, line, out);
            }
        }
        _ => {}
    }
}

fn walk_rust_imports(
    node: Node<'_>,
    src: &[u8],
    depth: usize,
    in_test_cfg: bool,
    in_debug_cfg: bool,
    visited: &mut usize,
    out: &mut FileAstImports,
) {
    if *visited >= MAX_AST_NODES || depth > MAX_NESTING_DEPTH {
        return;
    }
    *visited += 1;

    let (attr_test, attr_debug) = item_preceding_attrs(node, src);
    let next_test = in_test_cfg || attr_test;
    let next_debug = in_debug_cfg || attr_debug;

    if !next_test {
        let line = node.start_position().row + 1;
        match node.kind() {
            "use_declaration" => {
                if let Some(arg) = node.child_by_field_name("argument") {
                    let start = out.imports.len();
                    collect_rust_use_tree(arg, "", src, line, &mut out.imports);
                    if !next_debug {
                        out.rust_non_test_refs
                            .extend_from_slice(&out.imports[start..]);
                    }
                }
                return;
            }
            "scoped_identifier" => {
                let parent_kind = node.parent().map(|p| p.kind()).unwrap_or("");
                if !matches!(
                    parent_kind,
                    "scoped_identifier" | "use_declaration" | "scoped_use_list" | "use_as_clause"
                ) {
                    let compact: String = node_str(node, src)
                        .chars()
                        .filter(|c| !c.is_whitespace())
                        .collect();
                    if compact.starts_with("crate::")
                        || compact.starts_with("super::")
                        || compact.starts_with("self::")
                    {
                        out.imports.push((compact.clone(), line));
                    }
                    if !next_debug {
                        out.rust_non_test_refs.push((compact, line));
                    }
                }
            }
            "identifier" if !next_debug => {
                let name = node_str(node, src);
                if matches!(name, "debug_style_helper" | "mock_fixture")
                    && !node
                        .parent()
                        .is_some_and(|parent| parent.kind() == "scoped_identifier")
                {
                    out.rust_non_test_refs.push((name.to_string(), line));
                }
            }
            _ => {}
        }
    }

    let count = node.child_count();
    for i in 0..count {
        if let Some(child) = node.child(i) {
            walk_rust_imports(child, src, depth + 1, next_test, next_debug, visited, out);
        }
    }
}

fn unquote_literal(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        Some(t[1..t.len() - 1].to_string())
    } else {
        None
    }
}

fn walk_ts_imports(
    node: Node<'_>,
    src: &[u8],
    depth: usize,
    visited: &mut usize,
    out: &mut FileAstImports,
) {
    if *visited >= MAX_AST_NODES || depth > MAX_NESTING_DEPTH {
        return;
    }
    *visited += 1;

    let line = node.start_position().row + 1;
    match node.kind() {
        "import_statement" | "export_statement" => {
            if let Some(source_node) = node.child_by_field_name("source")
                && let Some(spec) = unquote_literal(node_str(source_node, src))
                && !spec.is_empty()
            {
                out.imports.push((spec, line));
            }
        }
        "call_expression" => {
            if let Some(fn_node) = node.child_by_field_name("function") {
                let fn_txt = node_str(fn_node, src).trim();
                if matches!(fn_txt, "import" | "require")
                    && let Some(args_node) = node.child_by_field_name("arguments")
                {
                    let mut cursor = args_node.walk();
                    if let Some(first_arg) = args_node.named_children(&mut cursor).next()
                        && let Some(spec) = unquote_literal(node_str(first_arg, src))
                        && !spec.is_empty()
                    {
                        out.imports.push((spec, line));
                    }
                }
            }
        }
        _ => {}
    }

    let count = node.child_count();
    for i in 0..count {
        if let Some(child) = node.child(i) {
            walk_ts_imports(child, src, depth + 1, visited, out);
        }
    }
}

fn walk_python_imports(
    node: Node<'_>,
    src: &[u8],
    depth: usize,
    visited: &mut usize,
    out: &mut FileAstImports,
) {
    if *visited >= MAX_AST_NODES || depth > MAX_NESTING_DEPTH {
        return;
    }
    *visited += 1;

    let line = node.start_position().row + 1;
    match node.kind() {
        "import_from_statement" => {
            if let Some(mod_node) = node.child_by_field_name("module_name") {
                let target = node_str(mod_node, src).trim();
                if !target.is_empty() {
                    out.imports.push((target.to_string(), line));
                }
            }
        }
        "import_statement" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if matches!(child.kind(), "dotted_name" | "aliased_import") {
                    let target = if child.kind() == "aliased_import" {
                        child
                            .child_by_field_name("name")
                            .map(|n| node_str(n, src).trim())
                            .unwrap_or("")
                    } else {
                        node_str(child, src).trim()
                    };
                    if !target.is_empty() {
                        out.imports.push((target.to_string(), line));
                    }
                }
            }
        }
        _ => {}
    }

    let count = node.child_count();
    for i in 0..count {
        if let Some(child) = node.child(i) {
            walk_python_imports(child, src, depth + 1, visited, out);
        }
    }
}

fn walk_csharp_imports(
    node: Node<'_>,
    src: &[u8],
    depth: usize,
    visited: &mut usize,
    out: &mut FileAstImports,
) {
    if *visited >= MAX_AST_NODES || depth > MAX_NESTING_DEPTH {
        return;
    }
    *visited += 1;

    if node.kind() == "using_directive" {
        let raw = node_str(node, src)
            .trim()
            .trim_start_matches("global")
            .trim()
            .trim_start_matches("using")
            .trim()
            .trim_start_matches("static")
            .trim()
            .trim_end_matches(';')
            .trim();
        if !raw.is_empty() && !raw.contains('\n') {
            out.imports
                .push((raw.to_string(), node.start_position().row + 1));
        }
    }

    let count = node.child_count();
    for i in 0..count {
        if let Some(child) = node.child(i) {
            walk_csharp_imports(child, src, depth + 1, visited, out);
        }
    }
}

fn parent_rel_dir(rel_path: &str) -> &str {
    rel_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
}

fn normalize_joined_rel(base_dir: &str, spec: &str) -> Option<String> {
    let mut stack: Vec<&str> = if base_dir.is_empty() {
        Vec::new()
    } else {
        base_dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    for seg in spec.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop()?;
            }
            other => stack.push(other),
        }
    }
    if stack.is_empty() {
        None
    } else {
        Some(stack.join("/"))
    }
}

fn resolve_import_to_file(
    lang: ScanLang,
    from_path: &str,
    raw_target: &str,
    known_files: &BTreeSet<String>,
) -> Option<String> {
    match lang {
        ScanLang::TypeScript | ScanLang::Tsx | ScanLang::JavaScript => {
            if !raw_target.starts_with("./") && !raw_target.starts_with("../") {
                return None;
            }
            let base = normalize_joined_rel(parent_rel_dir(from_path), raw_target)?;
            let stripped_ext = base
                .strip_suffix(".js")
                .or_else(|| base.strip_suffix(".ts"))
                .or_else(|| base.strip_suffix(".tsx"));
            let mut candidates = vec![
                base.clone(),
                format!("{base}.ts"),
                format!("{base}.tsx"),
                format!("{base}.js"),
                format!("{base}/index.ts"),
                format!("{base}/index.tsx"),
                format!("{base}/index.js"),
            ];
            if let Some(stem) = stripped_ext {
                candidates.push(format!("{stem}.ts"));
                candidates.push(format!("{stem}.tsx"));
                candidates.push(format!("{stem}.js"));
            }
            candidates
                .into_iter()
                .find(|c| c != from_path && known_files.contains(c))
        }
        ScanLang::Rust => resolve_rust_import(from_path, raw_target, known_files),
        ScanLang::Python => resolve_python_import(from_path, raw_target, known_files),
        ScanLang::CSharp => None,
    }
}

fn resolve_rust_import(
    from_path: &str,
    raw_target: &str,
    known_files: &BTreeSet<String>,
) -> Option<String> {
    let crate_src_dir = if let Some((prefix, _)) = from_path.rsplit_once("src/") {
        format!("{prefix}src")
    } else if from_path.starts_with("src/") {
        "src".to_string()
    } else {
        String::new()
    };

    let is_mod_root = from_path.ends_with("/mod.rs")
        || from_path.ends_with("/lib.rs")
        || from_path.ends_with("/main.rs")
        || matches!(from_path, "mod.rs" | "lib.rs" | "main.rs");

    let file_parent = parent_rel_dir(from_path);
    let self_dir = if is_mod_root {
        file_parent.to_string()
    } else {
        from_path
            .strip_suffix(".rs")
            .unwrap_or(from_path)
            .to_string()
    };

    let segments: Vec<&str> = raw_target.split("::").filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return None;
    }

    let (base_dir, tail): (String, &[&str]) = match segments[0] {
        "crate" => (crate_src_dir, &segments[1..]),
        "self" => (self_dir, &segments[1..]),
        "super" => {
            let mut cur = if is_mod_root {
                parent_rel_dir(file_parent).to_string()
            } else {
                file_parent.to_string()
            };
            let mut idx = 1usize;
            while idx < segments.len() && segments[idx] == "super" {
                cur = parent_rel_dir(&cur).to_string();
                idx += 1;
            }
            (cur, &segments[idx..])
        }
        _ => return None,
    };

    if tail.is_empty() {
        for root_cand in ["mod.rs", "lib.rs"] {
            let cand = if base_dir.is_empty() {
                root_cand.to_string()
            } else {
                format!("{base_dir}/{root_cand}")
            };
            if cand != from_path && known_files.contains(&cand) {
                return Some(cand);
            }
        }
        return None;
    }

    for len in (1..=tail.len()).rev() {
        let joined = tail[..len].join("/");
        let prefix = if base_dir.is_empty() {
            joined
        } else {
            format!("{base_dir}/{joined}")
        };
        for cand in [format!("{prefix}.rs"), format!("{prefix}/mod.rs")] {
            if cand != from_path && known_files.contains(&cand) {
                return Some(cand);
            }
        }
    }
    None
}

fn resolve_python_import(
    from_path: &str,
    raw_target: &str,
    known_files: &BTreeSet<String>,
) -> Option<String> {
    let leading_dots = raw_target.bytes().take_while(|&b| b == b'.').count();
    let remainder = &raw_target[leading_dots..];
    let rel_slashes = remainder.replace('.', "/");

    let base_dir = if leading_dots > 0 {
        let mut cur = parent_rel_dir(from_path);
        for _ in 1..leading_dots {
            cur = parent_rel_dir(cur);
        }
        cur.to_string()
    } else {
        String::new()
    };

    let prefix = if base_dir.is_empty() {
        rel_slashes
    } else if rel_slashes.is_empty() {
        base_dir
    } else {
        format!("{base_dir}/{rel_slashes}")
    };

    if prefix.is_empty() {
        return None;
    }
    [format!("{prefix}.py"), format!("{prefix}/__init__.py")]
        .into_iter()
        .find(|cand| cand != from_path && known_files.contains(cand))
}

fn is_frontend_ui_file(rel_path: &str, lang: ScanLang) -> bool {
    if rel_path.contains("src-tauri/") {
        return false;
    }
    if lang == ScanLang::Tsx {
        return true;
    }
    matches!(lang, ScanLang::TypeScript | ScanLang::JavaScript)
        && (rel_path.starts_with("ui/")
            || rel_path.starts_with("frontend/")
            || rel_path.starts_with("web/")
            || rel_path.starts_with("client/")
            || rel_path.starts_with("studio/src/")
            || rel_path.starts_with("fixtures/web/")
            || rel_path.starts_with("fixtures/tauri/src/")
            || rel_path.contains("/components/")
            || rel_path.contains("/pages/"))
}

fn is_non_test_release_rust_file(rel_path: &str) -> bool {
    rel_path.ends_with(".rs")
        && !rel_path.starts_with("tests/")
        && !rel_path.starts_with("benches/")
        && !rel_path.starts_with("examples/")
        && !rel_path.starts_with("fixtures/")
        && !rel_path.ends_with("/tests.rs")
        && !rel_path.ends_with("_test.rs")
        && rel_path != "tests.rs"
}

fn is_foundational_contract_file(rel_path: &str) -> bool {
    matches!(
        rel_path,
        "src/types.rs" | "src/policy.rs" | "types.rs" | "policy.rs"
    ) || rel_path.ends_with("/src/types.rs")
        || rel_path.ends_with("/src/policy.rs")
}

fn check_file_layer_violations(
    rel_path: &str,
    lang: ScanLang,
    extracted: &FileAstImports,
    violations: &mut Vec<BoundaryViolation>,
) {
    if is_frontend_ui_file(rel_path, lang) {
        for (target, line) in &extracted.imports {
            let trimmed = target.trim();
            let forbidden = matches!(
                trimmed,
                "rusqlite"
                    | "child_process"
                    | "node:child_process"
                    | "fs"
                    | "node:fs"
                    | "net"
                    | "node:net"
            ) || trimmed.contains("std::process::Command")
                || trimmed.contains("rusqlite")
                || trimmed.contains("cdp_driver")
                || trimmed.contains("windows_mcp")
                || trimmed.contains("QaForge.WindowsMcp");

            if forbidden {
                violations.push(BoundaryViolation {
                    rule_id: "frontend_forbidden_driver_or_db_import".to_string(),
                    severity: "error".to_string(),
                    path: rel_path.to_string(),
                    line: *line,
                    forbidden_target: trimmed.to_string(),
                    detail: format!(
                        "frontend/UI module '{rel_path}' must not import backend/process/driver internal '{trimmed}'"
                    ),
                });
            }
        }
    }

    if lang == ScanLang::Rust && is_non_test_release_rust_file(rel_path) {
        for (sym_ref, line) in &extracted.rust_non_test_refs {
            if sym_ref.split("::").any(|segment| {
                matches!(
                    segment,
                    "debug_style_helper" | "tests" | "fixtures" | "test_fixtures" | "mock_fixture"
                )
            }) {
                violations.push(BoundaryViolation {
                    rule_id: "release_rust_references_test_or_debug_only".to_string(),
                    severity: "error".to_string(),
                    path: rel_path.to_string(),
                    line: *line,
                    forbidden_target: sym_ref.clone(),
                    detail: format!(
                        "non-test release Rust module '{rel_path}' references debug/test-only symbol '{sym_ref}' without #[cfg(debug_assertions)] or #[cfg(test)]"
                    ),
                });
            }
        }
    }

    if lang == ScanLang::Rust && is_foundational_contract_file(rel_path) {
        for (target, line) in &extracted.imports {
            let hits_adapter = [
                "crate::browser",
                "crate::tauri",
                "crate::windows",
                "crate::agent",
                "crate::cli",
                "crate::studio",
                "super::browser",
                "super::tauri",
                "super::windows",
            ]
            .iter()
            .any(|pat| {
                target == *pat
                    || target
                        .strip_prefix(*pat)
                        .is_some_and(|rest| rest.starts_with("::"))
            }) || ["browser::", "tauri::", "windows::"]
                .iter()
                .any(|prefix| target.starts_with(*prefix));

            if hits_adapter {
                violations.push(BoundaryViolation {
                    rule_id: "foundational_contract_imports_adapter".to_string(),
                    severity: "error".to_string(),
                    path: rel_path.to_string(),
                    line: *line,
                    forbidden_target: target.clone(),
                    detail: format!(
                        "foundational contract/policy module '{rel_path}' must not depend on higher-level adapter '{target}'"
                    ),
                });
            }
        }
    }
}

fn find_dependency_cycles(adj: &BTreeMap<String, BTreeSet<String>>) -> Vec<DependencyCycle> {
    // Tarjan's strongly connected components (iterative-safe bounded recursion over <= 500 nodes).
    let nodes: Vec<String> = adj.keys().cloned().collect();
    let mut index = 0usize;
    let mut indices: BTreeMap<String, usize> = BTreeMap::new();
    let mut lowlink: BTreeMap<String, usize> = BTreeMap::new();
    let mut on_stack: BTreeSet<String> = BTreeSet::new();
    let mut stack: Vec<String> = Vec::new();
    let mut sccs: Vec<BTreeSet<String>> = Vec::new();

    #[allow(clippy::too_many_arguments)]
    fn strongconnect(
        v: &str,
        adj: &BTreeMap<String, BTreeSet<String>>,
        index: &mut usize,
        indices: &mut BTreeMap<String, usize>,
        lowlink: &mut BTreeMap<String, usize>,
        on_stack: &mut BTreeSet<String>,
        stack: &mut Vec<String>,
        sccs: &mut Vec<BTreeSet<String>>,
    ) {
        indices.insert(v.to_string(), *index);
        lowlink.insert(v.to_string(), *index);
        *index += 1;
        stack.push(v.to_string());
        on_stack.insert(v.to_string());

        if let Some(neighbors) = adj.get(v) {
            for w in neighbors {
                if !indices.contains_key(w) {
                    strongconnect(w, adj, index, indices, lowlink, on_stack, stack, sccs);
                    let lw = lowlink[w];
                    if let Some(lv) = lowlink.get_mut(v)
                        && lw < *lv
                    {
                        *lv = lw;
                    }
                } else if on_stack.contains(w) {
                    let iw = indices[w];
                    if let Some(lv) = lowlink.get_mut(v)
                        && iw < *lv
                    {
                        *lv = iw;
                    }
                }
            }
        }

        if lowlink[v] == indices[v] {
            let mut comp = BTreeSet::new();
            while let Some(w) = stack.pop() {
                on_stack.remove(&w);
                let done = w == v;
                comp.insert(w);
                if done {
                    break;
                }
            }
            if comp.len() >= 2 {
                sccs.push(comp);
            }
        }
    }

    for n in &nodes {
        if !indices.contains_key(n) {
            strongconnect(
                n,
                adj,
                &mut index,
                &mut indices,
                &mut lowlink,
                &mut on_stack,
                &mut stack,
                &mut sccs,
            );
        }
    }

    let mut seen_cycles: BTreeSet<Vec<String>> = BTreeSet::new();
    for scc in &sccs {
        for start in scc {
            if seen_cycles.len() >= MAX_REPORTED_CYCLES {
                break;
            }
            let mut path = vec![start.clone()];
            let mut visited = BTreeSet::new();
            visited.insert(start.clone());
            dfs_cycles_in_scc(
                start,
                start,
                scc,
                adj,
                &mut path,
                &mut visited,
                &mut seen_cycles,
            );
        }
    }

    seen_cycles
        .into_iter()
        .map(|files| DependencyCycle { files })
        .collect()
}

fn dfs_cycles_in_scc(
    start: &str,
    current: &str,
    scc: &BTreeSet<String>,
    adj: &BTreeMap<String, BTreeSet<String>>,
    path: &mut Vec<String>,
    visited: &mut BTreeSet<String>,
    seen_cycles: &mut BTreeSet<Vec<String>>,
) {
    if seen_cycles.len() >= MAX_REPORTED_CYCLES || path.len() > 16 {
        return;
    }
    let Some(neighbors) = adj.get(current) else {
        return;
    };
    for next in neighbors {
        if !scc.contains(next) {
            continue;
        }
        if next == start && path.len() >= 2 {
            let canonical = canonicalize_cycle(path);
            seen_cycles.insert(canonical);
            if seen_cycles.len() >= MAX_REPORTED_CYCLES {
                return;
            }
        } else if next.as_str() > start && !visited.contains(next) {
            visited.insert(next.clone());
            path.push(next.clone());
            dfs_cycles_in_scc(start, next, scc, adj, path, visited, seen_cycles);
            path.pop();
            visited.remove(next);
        }
    }
}

fn canonicalize_cycle(ring: &[String]) -> Vec<String> {
    let min_idx = ring
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| a.cmp(b))
        .map(|(i, _)| i)
        .unwrap_or(0);
    let mut out = Vec::with_capacity(ring.len() + 1);
    for offset in 0..ring.len() {
        out.push(ring[(min_idx + offset) % ring.len()].clone());
    }
    out.push(out[0].clone());
    out
}

/// Scans `project_dir` (`<= 500` source files, skipping build/cache dirs and symlinks)
/// to detect circular module dependencies and architectural layer boundary violations.
pub fn check_arch_boundaries(project_dir: &Path) -> Result<ArchBoundaryReport, String> {
    check_architecture(
        &collect_project_source_files(project_dir)?,
        &Default::default(),
    )
}

fn check_architecture(
    walk: &WalkResult,
    progress: &crate::run_progress::RunProgress,
) -> Result<ArchBoundaryReport, String> {
    progress.phase("Checking architecture and imports")?;
    let known_files: BTreeSet<String> = walk.files.iter().map(|(r, _, _)| r.clone()).collect();

    let mut skipped_files = Vec::new();
    let mut files_scanned = 0usize;
    let mut total_import_edges = 0usize;
    let mut import_edges = Vec::new();
    let mut adj: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut violations = Vec::new();

    for (index, (rel_path, abs_path, lang)) in walk.files.iter().enumerate() {
        progress.files(index, walk.files.len())?;
        let source = match read_source_bounded(rel_path, abs_path)? {
            SourceFileLoad::Loaded(s) => s,
            SourceFileLoad::Skipped(reason) => {
                skipped_files.push(reason);
                continue;
            }
        };
        files_scanned += 1;
        adj.entry(rel_path.clone()).or_default();

        let extracted = extract_file_imports(*lang, &source)?;
        check_file_layer_violations(rel_path, *lang, &extracted, &mut violations);

        for (raw_target, line) in &extracted.imports {
            total_import_edges += 1;
            let resolved = resolve_import_to_file(*lang, rel_path, raw_target, &known_files);
            if import_edges.len() < MAX_REPORTED_EDGES {
                import_edges.push(ImportEdgeRecord {
                    from_path: rel_path.clone(),
                    raw_target: raw_target.clone(),
                    resolved_path: resolved.clone(),
                    line: *line,
                });
            }
            if let Some(target_file) = resolved {
                adj.entry(rel_path.clone()).or_default().insert(target_file);
            }
        }
    }

    // Deduplicate and sort violations deterministically.
    violations.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.rule_id.cmp(&b.rule_id))
            .then_with(|| a.forbidden_target.cmp(&b.forbidden_target))
    });
    violations.dedup();

    progress.files(walk.files.len(), walk.files.len())?;
    let cycles = find_dependency_cycles(&adj);
    let passed = cycles.is_empty() && violations.is_empty();

    Ok(ArchBoundaryReport {
        schema_version: QE_SCHEMA_VERSION,
        files_scanned,
        skipped_symlinks: walk.skipped_symlinks,
        skipped_files,
        truncated: walk.truncated,
        total_import_edges,
        import_edges,
        cycles,
        violations,
        passed,
    })
}

/// Runs `crate::code_quality::analyze_source` across bounded source files in `project_dir`,
/// aggregating function counts, parse-error files, top high-complexity functions (`>= 10`),
/// cross-file and within-file duplicate function bodies, and unreferenced private hypotheses.
pub fn scan_repo_code_quality(project_dir: &Path) -> Result<RepoQualitySummary, String> {
    scan_repo_code_quality_with_progress(project_dir, &Default::default())
}

pub fn scan_repo_code_quality_with_progress(
    project_dir: &Path,
    progress: &crate::run_progress::RunProgress,
) -> Result<RepoQualitySummary, String> {
    progress.phase("Discovering source files")?;
    scan_quality(&collect_project_source_files(project_dir)?, progress)
}

pub fn inspect_source_tree(
    project_dir: &Path,
) -> Result<(RepoQualitySummary, ArchBoundaryReport), String> {
    inspect_source_tree_with_progress(project_dir, &Default::default())
}

pub fn inspect_source_tree_with_progress(
    project_dir: &Path,
    progress: &crate::run_progress::RunProgress,
) -> Result<(RepoQualitySummary, ArchBoundaryReport), String> {
    inspect_source_tree_with_llm(project_dir, None, progress)
}

pub fn inspect_source_tree_with_llm(
    project_dir: &Path,
    provider: Option<&crate::agent::provider::MultiProviderClient>,
    progress: &crate::run_progress::RunProgress,
) -> Result<(RepoQualitySummary, ArchBoundaryReport), String> {
    progress.phase("Discovering source files")?;
    let walk = collect_project_source_files(project_dir)?;
    Ok((
        scan_quality_with_llm(&walk, provider, progress)?,
        check_architecture(&walk, progress)?,
    ))
}

fn scan_quality(
    walk: &WalkResult,
    progress: &crate::run_progress::RunProgress,
) -> Result<RepoQualitySummary, String> {
    scan_quality_with_llm(walk, None, progress)
}

fn scan_quality_with_llm(
    walk: &WalkResult,
    provider: Option<&crate::agent::provider::MultiProviderClient>,
    progress: &crate::run_progress::RunProgress,
) -> Result<RepoQualitySummary, String> {
    progress.phase("Reading source files and analyzing functions")?;
    let mut files_scanned = 0usize;
    let mut skipped_files = Vec::new();
    let mut total_functions = 0usize;
    let mut parse_error_files = Vec::new();
    let mut high_complexity_functions = Vec::new();
    let mut by_fingerprint: BTreeMap<String, Vec<RepoFunctionLocation>> = BTreeMap::new();
    let mut unreferenced_private_hypotheses = Vec::new();
    let mut scanned_sources: Vec<(String, String, Vec<code_quality::FunctionReport>)> = Vec::new();

    for (index, (rel_path, abs_path, _lang)) in walk.files.iter().enumerate() {
        progress.files(index, walk.files.len())?;
        let source = match read_source_bounded(rel_path, abs_path)? {
            SourceFileLoad::Loaded(s) => s,
            SourceFileLoad::Skipped(reason) => {
                skipped_files.push(reason);
                continue;
            }
        };

        let report = match code_quality::analyze_source(rel_path, &source) {
            Ok(r) => r,
            Err(e) => {
                skipped_files.push(format!("{rel_path}: {e}"));
                continue;
            }
        };
        files_scanned += 1;
        scanned_sources.push((rel_path.clone(), source, report.functions.clone()));

        if report.has_parse_errors {
            parse_error_files.push(rel_path.clone());
        }

        total_functions += report.functions.len();
        for f in &report.functions {
            if f.cyclomatic_complexity >= 10 {
                let vis_label = match f.visibility {
                    Visibility::Public => "public",
                    Visibility::Private => "private",
                    Visibility::Unknown => "unknown",
                };
                high_complexity_functions.push(RepoFunctionComplexity {
                    path: rel_path.clone(),
                    name: f.name.clone(),
                    kind: f.kind.clone(),
                    visibility: vis_label.to_string(),
                    start_line: f.start_line,
                    end_line: f.end_line,
                    line_count: f.line_count,
                    cyclomatic_complexity: f.cyclomatic_complexity,
                });
            }

            if !f.body_fingerprint.is_empty() && f.line_count >= 2 {
                by_fingerprint
                    .entry(f.body_fingerprint.clone())
                    .or_default()
                    .push(RepoFunctionLocation {
                        path: rel_path.clone(),
                        name: f.name.clone(),
                        start_line: f.start_line,
                        end_line: f.end_line,
                        line_count: f.line_count,
                    });
            }
        }

        for h in report.unreferenced_private_hypotheses {
            if unreferenced_private_hypotheses.len() < MAX_UNREFERENCED_ITEMS {
                unreferenced_private_hypotheses.push(RepoUnreferencedHypothesis {
                    path: rel_path.clone(),
                    name: h.name,
                    start_line: h.start_line,
                    end_line: h.end_line,
                    confidence: h.confidence,
                    uncertainty_note: h.uncertainty_note,
                });
            }
        }
    }
    progress.files(walk.files.len(), walk.files.len())?;

    high_complexity_functions.sort_by(|a, b| {
        b.cyclomatic_complexity
            .cmp(&a.cyclomatic_complexity)
            .then_with(|| b.line_count.cmp(&a.line_count))
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.start_line.cmp(&b.start_line))
    });
    high_complexity_functions.truncate(MAX_HIGH_COMPLEXITY_ITEMS);

    let mut duplicate_body_groups: Vec<RepoDuplicateBodyGroup> = by_fingerprint
        .into_iter()
        .filter(|(_, locs)| locs.len() >= 2)
        .map(|(fp, locs)| {
            let distinct_files = locs
                .iter()
                .map(|l| l.path.as_str())
                .collect::<BTreeSet<_>>()
                .len();
            RepoDuplicateBodyGroup {
                body_fingerprint: fp,
                cross_file: distinct_files >= 2,
                distinct_files,
                locations: locs,
            }
        })
        .collect();

    duplicate_body_groups.sort_by(|a, b| {
        b.cross_file
            .cmp(&a.cross_file)
            .then_with(|| b.locations.len().cmp(&a.locations.len()))
            .then_with(|| a.body_fingerprint.cmp(&b.body_fingerprint))
    });

    let scanned_refs: Vec<crate::code_review::ScannedFile<'_>> = scanned_sources
        .iter()
        .map(|(p, s, funcs)| crate::code_review::ScannedFile {
            rel_path: p.as_str(),
            source: s.as_str(),
            functions: funcs.as_slice(),
        })
        .collect();
    let mut review = crate::code_review::review_scanned_files(
        &scanned_refs,
        "workspace",
        &parse_error_files,
        &skipped_files,
        walk.truncated,
    );
    if provider.is_some() {
        progress.phase("Running AI reviewer and critic validation")?;
        crate::code_review::run_llm_review_and_critic_pipeline(
            &mut review,
            &scanned_refs,
            provider,
            Some(progress),
        );
    }

    Ok(RepoQualitySummary {
        schema_version: QE_SCHEMA_VERSION,
        files_scanned,
        skipped_symlinks: walk.skipped_symlinks,
        skipped_files,
        truncated: walk.truncated,
        total_functions,
        parse_error_files,
        high_complexity_functions,
        duplicate_body_groups,
        unreferenced_private_hypotheses,
        review: Some(review),
    })
}

/// Deterministic QE advisor recommending the strongest durable engineering constraint
/// (`type_or_api_invariant` > `ast_tier0_gate` > `approved_qa_catalog_rule` > `skill_playbook`)
/// with concrete QA Forge module and rule/check mappings.
pub fn recommend_durable_constraint(input: &ConstraintInput) -> ConstraintRecommendation {
    let lower_summary = input.defect_summary.to_ascii_lowercase();
    let lower_paths: Vec<String> = input
        .affected_paths
        .iter()
        .map(|p| p.to_ascii_lowercase())
        .collect();

    let inferred_type_invariant = input.can_encode_in_type_or_api
        || [
            "deny_unknown_fields",
            "newtype",
            "schema_version",
            "option injection",
            "unvalidated oid",
            "unvalidated ref",
            "deserialize",
            "invalid state",
            "parse boundary",
        ]
        .iter()
        .any(|kw| lower_summary.contains(kw));

    if inferred_type_invariant {
        let target = if lower_paths.iter().any(|p| p.contains("gitops")) {
            "src/gitops/types.rs"
        } else {
            "src/types.rs | src/policy.rs"
        };
        return ConstraintRecommendation {
            kind: ConstraintKind::TypeOrApiInvariant,
            rationale: "Compile-time types and strict parse-at-the-boundary validation make invalid states unrepresentable before runtime execution.".to_string(),
            concrete_next_action: format!(
                "Encode the invariant as a validated newtype or #[serde(deny_unknown_fields)] contract in `{target}` with unit tests rejecting malformed inputs."
            ),
            qa_forge_target: target.to_string(),
            mapped_qa_ids: Vec::new(),
        };
    }

    let inferred_ast_gate = input.syntactically_detectable
        || [
            "circular dependency",
            "import cycle",
            "layer boundary",
            "forbidden import",
            "debug_style_helper",
            "cyclomatic complexity",
            "duplicate body",
            "apply_sanitized_env",
        ]
        .iter()
        .any(|kw| lower_summary.contains(kw));

    if inferred_ast_gate {
        return ConstraintRecommendation {
            kind: ConstraintKind::AstTier0Gate,
            rationale: "The defect pattern is statically observable in syntax/import structure and can be blocked in milliseconds by a deterministic Tier-0 AST check.".to_string(),
            concrete_next_action: "Add or tighten an AST rule in `src/qe/boundaries.rs` (`check_arch_boundaries` / `scan_repo_code_quality`) and gate pre-merge checks on `passed == true`.".to_string(),
            qa_forge_target: "src/qe/boundaries.rs | src/code_quality.rs".to_string(),
            mapped_qa_ids: Vec::new(),
        };
    }

    let touches_invoice = lower_summary.contains("invoice")
        || lower_summary.contains("print")
        || lower_paths.iter().any(|p| p.contains("invoice"));
    let touches_order = lower_summary.contains("discount")
        || lower_summary.contains("order")
        || lower_paths
            .iter()
            .any(|p| p.contains("tauri") || p.contains("business_oracle"));
    let touches_auth = lower_summary.contains("login")
        || lower_summary.contains("sign-in")
        || lower_summary.contains("identity");
    let touches_search = lower_summary.contains("search") || lower_summary.contains("retry");
    let touches_desktop = lower_paths
        .iter()
        .any(|p| p.contains("winforms") || p.contains("wpf"));

    if input.business_or_workflow_postcondition
        || touches_invoice
        || touches_order
        || touches_auth
        || touches_search
        || touches_desktop
    {
        let mut mapped = Vec::new();
        if touches_invoice {
            for id in ["INV-01", "P01", "P02", "P03", "P04"] {
                mapped.push(id.to_string());
            }
        }
        if touches_order {
            mapped.push("ORD-01".to_string());
            mapped.push("D01".to_string());
        }
        if touches_auth {
            mapped.push("AUTH-01".to_string());
            mapped.push("D02".to_string());
        }
        if touches_search {
            mapped.push("SEARCH-01".to_string());
            mapped.push("D03".to_string());
        }
        if touches_desktop {
            mapped.push("DESKTOP-01".to_string());
            mapped.push("DESKTOP-02".to_string());
            mapped.push("windows_smoke".to_string());
        }
        if mapped.is_empty() {
            mapped.push("WEB-FORM-001".to_string());
        }

        return ConstraintRecommendation {
            kind: ConstraintKind::ApprovedQaCatalogRule,
            rationale: "Workflow and business postconditions require an independent deterministic test oracle rather than syntactic checks or model judgment.".to_string(),
            concrete_next_action: format!(
                "Author/approve the governing rule in `src/qa_catalog.rs` and bind deterministic replay verification ({}) in `src/qa_checks.rs`.",
                mapped.join(", ")
            ),
            qa_forge_target: "src/qa_catalog.rs | src/qa_checks.rs | src/business_oracle.rs"
                .to_string(),
            mapped_qa_ids: mapped,
        };
    }

    let escalation_note = if input.recurrence_count >= 2 {
        " Recurrence >= 2 observed: extract a deterministic sub-check into `ast_tier0_gate` or `approved_qa_catalog_rule` as soon as a stable signal is isolated."
    } else {
        ""
    };

    ConstraintRecommendation {
        kind: ConstraintKind::SkillPlaybook,
        rationale: format!(
            "The scenario spans operational or exploratory judgment that cannot yet be fully reduced to a static AST rule or single deterministic oracle.{escalation_note}"
        ),
        concrete_next_action:
            "Document concrete triage preconditions, bounded commands, and verification evidence steps in an operational QA Forge skill/playbook."
                .to_string(),
        qa_forge_target: "docs/CHAT_QA_AUDIT.md | .agents/skills/".to_string(),
        mapped_qa_ids: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitops::clone::DisposableCloneDir;

    #[test]
    fn check_arch_boundaries_detects_cycles_and_layer_violations() {
        let temp = DisposableCloneDir::create(None).expect("temp project");
        let root = temp.path();

        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("fixtures/web/src")).unwrap();

        // 1. Rust cycle: `src/alpha.rs` <-> `src/beta.rs`
        fs::write(
            root.join("src/alpha.rs"),
            "use crate::beta::BetaItem;\npub struct AlphaItem(pub BetaItem);\n",
        )
        .unwrap();
        fs::write(
            root.join("src/beta.rs"),
            "use crate::alpha::AlphaItem;\npub struct BetaItem;\npub fn touch(_a: &AlphaItem) {}\n",
        )
        .unwrap();

        // 2. Foundational contract violation: `src/types.rs` importing `crate::browser`
        fs::write(
            root.join("src/types.rs"),
            "use crate::browser::Session;\npub struct BadContract;\n",
        )
        .unwrap();

        // 3. Release Rust referencing `debug_style_helper` outside #[cfg(test)] / #[cfg(debug_assertions)]
        fs::write(
            root.join("src/service.rs"),
            r#"
pub fn prod_entry() {
    let _ = crate::windows::debug_style_helper();
    let _ = "debug_style_helper";
}

#[cfg(debug_assertions)]
use crate::windows::debug_style_helper;

#[cfg(test)]
mod tests {
    #[test]
    fn allowed_in_test_cfg() {
        let _ = crate::windows::debug_style_helper();
    }
}
"#,
        )
        .unwrap();

        // 4. Frontend UI file importing `rusqlite` + TS cycle `ViewA.tsx` <-> `ViewB.tsx`
        fs::write(
            root.join("fixtures/web/src/ViewA.tsx"),
            r#"
import { db } from "rusqlite";
import { ViewB } from "./ViewB";
export const ViewA = () => ViewB();
"#,
        )
        .unwrap();
        fs::write(
            root.join("fixtures/web/src/ViewB.tsx"),
            r#"
import { ViewA } from "./ViewA";
export const ViewB = () => ViewA;
"#,
        )
        .unwrap();

        let report = check_arch_boundaries(root).expect("arch boundaries");
        assert!(!report.passed);
        assert_eq!(report.files_scanned, 6);

        // Must detect both the Rust cycle and the TSX cycle.
        assert!(
            report.cycles.iter().any(|c| {
                c.files.contains(&"src/alpha.rs".to_string())
                    && c.files.contains(&"src/beta.rs".to_string())
            }),
            "expected Rust cycle between src/alpha.rs and src/beta.rs, got {:?}",
            report.cycles
        );
        assert!(
            report.cycles.iter().any(|c| {
                c.files.contains(&"fixtures/web/src/ViewA.tsx".to_string())
                    && c.files.contains(&"fixtures/web/src/ViewB.tsx".to_string())
            }),
            "expected TSX cycle between ViewA.tsx and ViewB.tsx, got {:?}",
            report.cycles
        );

        let rules: BTreeSet<&str> = report
            .violations
            .iter()
            .map(|v| v.rule_id.as_str())
            .collect();
        assert!(rules.contains("foundational_contract_imports_adapter"));
        assert!(rules.contains("release_rust_references_test_or_debug_only"));
        assert!(rules.contains("frontend_forbidden_driver_or_db_import"));

        // Only the unguarded production call should emit a violation.
        let service_violations: Vec<_> = report
            .violations
            .iter()
            .filter(|v| v.path == "src/service.rs")
            .collect();
        assert_eq!(service_violations.len(), 1);
        assert_eq!(
            service_violations[0].forbidden_target,
            "crate::windows::debug_style_helper"
        );
        assert_eq!(service_violations[0].line, 3);
    }

    #[test]
    fn scan_repo_code_quality_detects_cross_file_duplicates_and_high_complexity() {
        let temp = DisposableCloneDir::create(None).expect("temp project");
        let root = temp.path();
        fs::create_dir_all(root.join("src")).unwrap();
        for path in ["node_modules/ignored", ".agents/skills", ".codex/tooling"] {
            fs::create_dir_all(root.join(path)).unwrap();
            fs::write(
                root.join(path).join("skip.js"),
                "function skippedDup(a) { const b = a + 99; return b * 3; }\n",
            )
            .unwrap();
        }

        fs::write(
            root.join("src/one.rs"),
            r#"
pub fn duplicate_alpha(v: i32) -> i32 {
    // comment ignored by AST body fingerprint
    let step = v + 11;
    step * 7
}

pub fn branch_heavy(x: i32) -> i32 {
    if x == 1 { return 1; }
    if x == 2 { return 2; }
    if x == 3 { return 3; }
    if x == 4 { return 4; }
    if x == 5 { return 5; }
    if x == 6 { return 6; }
    if x == 7 { return 7; }
    if x == 8 { return 8; }
    if x == 9 { return 9; }
    if x == 10 { return 10; }
    0
}
"#,
        )
        .unwrap();

        fs::write(
            root.join("src/two.rs"),
            r#"
fn duplicate_beta(v: i32) -> i32 {
    let step = v + 11;
    step * 7
}
"#,
        )
        .unwrap();

        let summary = scan_repo_code_quality(root).expect("scan repo quality");
        assert_eq!(summary.files_scanned, 2);
        assert_eq!(summary.total_functions, 3);
        assert!(summary.parse_error_files.is_empty());

        assert_eq!(summary.high_complexity_functions.len(), 1);
        assert_eq!(summary.high_complexity_functions[0].name, "branch_heavy");
        assert!(summary.high_complexity_functions[0].cyclomatic_complexity >= 11);

        assert_eq!(summary.duplicate_body_groups.len(), 1);
        let grp = &summary.duplicate_body_groups[0];
        assert!(grp.cross_file);
        assert_eq!(grp.distinct_files, 2);
        assert_eq!(grp.locations.len(), 2);

        assert!(
            summary
                .unreferenced_private_hypotheses
                .iter()
                .any(|h| h.path == "src/two.rs" && h.name == "duplicate_beta")
        );
    }

    #[test]
    fn recommend_durable_constraint_prioritizes_hierarchy_and_maps_qa_forge_rules() {
        let type_rec = recommend_durable_constraint(&ConstraintInput {
            defect_summary: "Unvalidated git ref allowed option injection".to_string(),
            affected_paths: vec!["src/gitops/func_diff.rs".to_string()],
            can_encode_in_type_or_api: true,
            syntactically_detectable: true,
            business_or_workflow_postcondition: false,
            recurrence_count: 1,
        });
        assert_eq!(type_rec.kind, ConstraintKind::TypeOrApiInvariant);
        assert_eq!(type_rec.qa_forge_target, "src/gitops/types.rs");

        let ast_rec = recommend_durable_constraint(&ConstraintInput {
            defect_summary: "Frontend TSX imported rusqlite driver internal".to_string(),
            affected_paths: vec!["fixtures/web/src/App.tsx".to_string()],
            can_encode_in_type_or_api: false,
            syntactically_detectable: true,
            business_or_workflow_postcondition: false,
            recurrence_count: 2,
        });
        assert_eq!(ast_rec.kind, ConstraintKind::AstTier0Gate);
        assert_eq!(ast_rec.kind.as_str(), "ast_tier0_gate");

        let catalog_rec = recommend_durable_constraint(&ConstraintInput {
            defect_summary: "Invoice A4 print dropped row 48 total".to_string(),
            affected_paths: vec!["src/invoice.rs".to_string()],
            can_encode_in_type_or_api: false,
            syntactically_detectable: false,
            business_or_workflow_postcondition: true,
            recurrence_count: 1,
        });
        assert_eq!(catalog_rec.kind, ConstraintKind::ApprovedQaCatalogRule);
        assert!(catalog_rec.mapped_qa_ids.contains(&"INV-01".to_string()));
        assert!(catalog_rec.mapped_qa_ids.contains(&"P01".to_string()));

        let skill_rec = recommend_durable_constraint(&ConstraintInput {
            defect_summary: "Intermittent Windows desktop focus contention during manual triage"
                .to_string(),
            affected_paths: Vec::new(),
            can_encode_in_type_or_api: false,
            syntactically_detectable: false,
            business_or_workflow_postcondition: false,
            recurrence_count: 3,
        });
        assert_eq!(skill_rec.kind, ConstraintKind::SkillPlaybook);
        assert!(skill_rec.rationale.contains("Recurrence >= 2"));
    }
}
