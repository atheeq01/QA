use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use tree_sitter::{Node, Parser};

pub mod knowledge;

pub const SOURCE_GRAPH_SCHEMA_VERSION: u32 = 2;
const PARSER_CONTEXT: &str = "tree-sitter-0.25.10|rust-0.24.0|tsx-0.23.2|ts_js-0.23.2|csharp-0.23.1|python-0.23.6|module-calls-v6";
const BUILD_CONTEXT: &str = "qa-forge-s13-v1";
const MAX_TRAVERSAL_DEPTH: usize = 16;
const MAX_FILES_SCANNED: usize = 5_000;
const MAX_FILE_BYTES: usize = 1024 * 1024;
const MAX_SQLITE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_FTS_QUERY_LEN: usize = 128;
const MAX_FTS_LIMIT: usize = 100;
const MAX_IMPACT_PATHS: usize = 256;
const MAX_IMPACT_HOPS: usize = 4;
const MAX_IMPACT_ITEMS: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceGraphReport {
    pub schema_version: u32,
    pub root: String,
    pub db_path: String,
    pub revision: String,
    pub parser_context: String,
    pub build_context: String,
    pub context_invalidated: bool,
    pub files_scanned: usize,
    pub files_indexed: usize,
    pub cache_hits: usize,
    pub files_deleted: usize,
    pub unsupported_files: usize,
    pub parse_error_files: usize,
    pub total_files: usize,
    pub total_symbols: usize,
    pub total_controls: usize,
    pub total_edges: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExtractedSymbol {
    name: String,
    kind: &'static str,
    start_line: usize,
    end_line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExtractedControl {
    test_id: String,
    tag_name: String,
    input_type: Option<String>,
    start_line: usize,
    end_line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExtractedEdge {
    from_symbol: String,
    to_target: String,
    edge_kind: &'static str,
    provenance: &'static str,
    resolution_status: &'static str,
    start_line: usize,
    end_line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExtractedUnknown {
    unknown_kind: &'static str,
    detail: String,
    provenance: &'static str,
    start_line: usize,
    end_line: usize,
}

#[derive(Debug, Default)]
struct FileExtraction {
    partial: bool,
    symbols: Vec<ExtractedSymbol>,
    controls: Vec<ExtractedControl>,
    edges: Vec<ExtractedEdge>,
    unknowns: Vec<ExtractedUnknown>,
    buttons: Vec<StaticButton>,
}

#[derive(Debug)]
pub(crate) struct StaticButton {
    pub key: String,
    pub name: String,
    pub line: usize,
    pub fingerprint: String,
}

pub(crate) fn static_jsx_buttons(source: &str) -> Result<Vec<StaticButton>, String> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())
        .map_err(|error| error.to_string())?;
    extract_syntax(source.as_bytes(), &mut parser, "JSX", false, walk_tsx_node)?
        .map(|extracted| extracted.buttons)
        .ok_or_else(|| "JSX syntax could not be fully parsed".into())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FtsHit {
    pub entity_type: String,
    pub rel_path: String,
    pub component_id: String,
    pub name: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FtsQueryReport {
    pub schema_version: u32,
    pub query: String,
    pub normalized_query: String,
    pub truncated: bool,
    pub hits: Vec<FtsHit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImpactedFile {
    pub rel_path: String,
    pub component_id: String,
    pub reason: String,
    pub hop: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImpactedSymbol {
    pub rel_path: String,
    pub component_id: String,
    pub name: String,
    pub kind: String,
    pub hop: usize,
    pub provenance: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImpactedControl {
    pub rel_path: String,
    pub component_id: String,
    pub test_id: String,
    pub tag_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImpactedEdge {
    pub from_symbol: String,
    pub to_target: String,
    pub edge_kind: String,
    pub rel_path: String,
    pub hop: usize,
    pub provenance: String,
    pub resolution_status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnknownRecord {
    pub rel_path: String,
    pub component_id: String,
    pub unknown_kind: String,
    pub detail: String,
    pub start_line: usize,
    pub end_line: usize,
    pub provenance: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImpactReport {
    pub schema_version: u32,
    pub revision: String,
    pub max_hops: usize,
    pub changed_paths: Vec<String>,
    pub unmatched_paths: Vec<String>,
    pub impacted_files: Vec<ImpactedFile>,
    pub impacted_symbols: Vec<ImpactedSymbol>,
    pub impacted_controls: Vec<ImpactedControl>,
    pub impacted_edges: Vec<ImpactedEdge>,
    pub unknowns: Vec<UnknownRecord>,
    pub truncated: bool,
}

fn validate_revision(revision: &str) -> Result<(), String> {
    if revision.is_empty() || revision.len() > 128 {
        return Err("invalid revision length".to_string());
    }
    if !revision
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/'))
    {
        return Err("invalid revision characters".to_string());
    }
    Ok(())
}

fn check_no_symlink_or_junction(path: &Path) -> Result<fs::Metadata, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("failed inspecting metadata for '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "symlink rejected during source scan: '{}'",
            path.display()
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(format!(
                "junction/reparse point rejected during source scan: '{}'",
                path.display()
            ));
        }
    }
    Ok(meta)
}

fn is_excluded_dir_name(name: &str) -> bool {
    matches!(
        name,
        "target" | "node_modules" | ".git" | ".qa-data" | "bin" | "obj" | "dist" | ".vite"
    )
}

fn classify_component(rel_path: &str, tauri_fixture: bool) -> &'static str {
    if tauri_fixture && rel_path.starts_with("src/") {
        "tauri-react-ui"
    } else if rel_path.starts_with("src-tauri/") {
        "tauri-host"
    } else if rel_path.starts_with("src/") {
        "qa-forge-core"
    } else if rel_path.starts_with("fixtures/tauri/src/") {
        "tauri-react-ui"
    } else if rel_path.starts_with("fixtures/tauri/src-tauri/") {
        "tauri-host"
    } else if rel_path.starts_with("fixtures/web/") {
        "web-fixture"
    } else if rel_path.starts_with("workers/target-mcp/") {
        "target-csharp-mcp"
    } else if rel_path.starts_with("workers/windows-mcp/") {
        "windows-ui-worker"
    } else {
        "workspace-other"
    }
}

fn detect_language(rel_path: &str) -> (&'static str, bool) {
    if rel_path.ends_with(".rs") {
        ("rust", true)
    } else if rel_path.ends_with(".tsx") || rel_path.ends_with(".jsx") {
        ("tsx", true)
    } else if rel_path.ends_with(".ts")
        || rel_path.ends_with(".mts")
        || rel_path.ends_with(".cts")
        || rel_path.ends_with(".js")
        || rel_path.ends_with(".mjs")
        || rel_path.ends_with(".cjs")
    {
        ("ts_js", true)
    } else if rel_path.ends_with(".cs") {
        ("csharp", true)
    } else if rel_path.ends_with(".py") {
        ("python", true)
    } else if rel_path.ends_with(".json") || rel_path.ends_with(".toml") {
        ("manifest", false)
    } else {
        ("unsupported", false)
    }
}

fn collect_allowlisted_files(root: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let mut collected: BTreeMap<String, PathBuf> = BTreeMap::new();

    for root_file in ["Cargo.toml", "package.json"] {
        let p = root.join(root_file);
        if p.exists() {
            let meta = check_no_symlink_or_junction(&p)?;
            if meta.is_file() {
                collected.insert(root_file.to_string(), p);
            }
        }
    }

    for allow_dir in ["src", "fixtures", "workers", "contracts"] {
        let dir_path = root.join(allow_dir);
        if !dir_path.exists() {
            continue;
        }
        let meta = check_no_symlink_or_junction(&dir_path)?;
        if !meta.is_dir() {
            return Err(format!(
                "allowlisted path '{}' is not a directory",
                dir_path.display()
            ));
        }
        walk_bounded(root, &dir_path, 1, &mut collected)?;
    }
    let tauri = root.join("src-tauri");
    if tauri.exists() {
        check_no_symlink_or_junction(&tauri)?;
        let sources = tauri.join("src");
        if sources.exists() {
            check_no_symlink_or_junction(&sources)?;
            walk_bounded(root, &sources, 2, &mut collected)?;
        }
    }

    Ok(collected.into_iter().collect())
}

fn collect_project_files(root: &Path) -> Result<(Vec<(String, PathBuf)>, usize), String> {
    let mut files = Vec::new();
    let mut directories = vec![(root.to_path_buf(), 0)];
    let mut skipped = 0;
    let mut inspected = 0;
    let mut bytes = 0;
    while let Some((dir, depth)) = directories.pop() {
        let mut entries = Vec::new();
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            inspected += 1;
            if inspected > 40_000 {
                return Err("Project scan exceeded 40,000 directory entries".into());
            }
            entries.push(entry.map_err(|e| e.to_string())?);
        }
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.')
                || is_excluded_dir_name(&name)
                || matches!(
                    name.as_ref(),
                    "vendor" | "build" | "venv" | "__pycache__" | "coverage"
                )
            {
                continue;
            }
            let path = entry.path();
            let Ok(metadata) = check_no_symlink_or_junction(&path) else {
                skipped += 1;
                continue;
            };
            if metadata.is_dir() {
                if depth < MAX_TRAVERSAL_DEPTH {
                    directories.push((path, depth + 1));
                } else {
                    skipped += 1;
                }
            } else if metadata.is_file()
                && (detect_language(&name).1
                    || crate::workspace::project_graph::is_manifest(&name)
                    || path.extension().and_then(|s| s.to_str()).is_some_and(|s| {
                        matches!(
                            s,
                            "go" | "java"
                                | "kt"
                                | "cpp"
                                | "c"
                                | "rb"
                                | "php"
                                | "swift"
                                | "vue"
                                | "svelte"
                        )
                    }))
            {
                if metadata.len() > MAX_FILE_BYTES as u64 {
                    skipped += 1;
                    continue;
                }
                if files.len() == MAX_FILES_SCANNED {
                    return Err(format!(
                        "Project graph exceeded {MAX_FILES_SCANNED} indexable files"
                    ));
                }
                bytes += metadata.len();
                if bytes > 128 * 1024 * 1024 {
                    return Err("Project scan exceeded 128 MiB of indexable files".into());
                }
                let relative = path.strip_prefix(root).map_err(|e| e.to_string())?;
                let relative = relative
                    .to_str()
                    .ok_or("Project path is not valid Unicode")?;
                files.push((relative.replace('\\', "/"), path));
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((files, skipped))
}

fn walk_bounded(
    root: &Path,
    dir: &Path,
    depth: usize,
    collected: &mut BTreeMap<String, PathBuf>,
) -> Result<(), String> {
    if depth > MAX_TRAVERSAL_DEPTH {
        return Err(format!(
            "source traversal exceeded max depth {MAX_TRAVERSAL_DEPTH} at '{}'",
            dir.display()
        ));
    }

    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| format!("failed reading dir '{}': {e}", dir.display()))?
        .filter_map(|res| res.ok().map(|e| e.path()))
        .collect();
    entries.sort();

    for path in entries {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let meta = check_no_symlink_or_junction(&path)?;
        if meta.is_dir() {
            if is_excluded_dir_name(name) {
                continue;
            }
            walk_bounded(root, &path, depth + 1, collected)?;
        } else if meta.is_file() {
            if collected.len() >= MAX_FILES_SCANNED {
                return Err(format!(
                    "source scan exceeded max file bound ({MAX_FILES_SCANNED})"
                ));
            }
            let rel = path
                .strip_prefix(root)
                .map_err(|e| format!("failed computing relative path: {e}"))?
                .to_string_lossy()
                .replace('\\', "/");
            collected.insert(rel, path);
        }
    }
    Ok(())
}

fn read_bounded_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| format!("failed opening '{}': {e}", path.display()))?;
    let len = file
        .metadata()
        .map_err(|e| format!("failed reading metadata '{}': {e}", path.display()))?
        .len();
    if len > MAX_FILE_BYTES as u64 {
        return Err(format!(
            "file '{}' exceeded {MAX_FILE_BYTES} byte bound",
            path.display()
        ));
    }
    let mut buf = Vec::with_capacity(len as usize);
    file.take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed reading '{}': {e}", path.display()))?;
    if buf.len() > MAX_FILE_BYTES {
        return Err(format!(
            "file '{}' exceeded {MAX_FILE_BYTES} byte bound",
            path.display()
        ));
    }
    Ok(buf)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn node_text<'a>(node: Node, src: &'a [u8]) -> &'a str {
    node.utf8_text(src).unwrap_or("")
}

fn validate_syntax_tree(root: Node) -> Result<(), String> {
    let mut cursor = root.walk();
    let mut depth = 0;
    loop {
        if cursor.goto_first_child() {
            depth += 1;
            if depth > 128 {
                return Err("source syntax tree exceeds nesting limit".to_string());
            }
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return Ok(());
            }
            depth -= 1;
        }
    }
}

fn extract_syntax(
    bytes: &[u8],
    parser: &mut Parser,
    language: &str,
    allow_partial: bool,
    walk: fn(Node, &[u8], Option<&str>, &mut FileExtraction),
) -> Result<Option<FileExtraction>, String> {
    let tree = parser
        .parse(bytes, None)
        .ok_or_else(|| format!("tree-sitter failed parsing {language} source"))?;
    let root = tree.root_node();
    let partial = root.has_error();
    if partial && !allow_partial {
        return Ok(None);
    }
    validate_syntax_tree(root)?;
    let mut out = FileExtraction {
        partial,
        ..FileExtraction::default()
    };
    walk(root, bytes, None, &mut out);
    Ok(
        (!partial || !out.symbols.is_empty() || !out.controls.is_empty() || !out.edges.is_empty())
            .then_some(out),
    )
}

fn walk_rust_node(node: Node, src: &[u8], current_fn: Option<&str>, out: &mut FileExtraction) {
    if node.is_error() || node.is_missing() {
        return;
    }
    let mut next_fn: Option<String> = None;
    if node.kind() == "function_item"
        && let Some(name_node) = node.child_by_field_name("name")
    {
        let fn_name = node_text(name_node, src).trim().to_string();
        if !fn_name.is_empty() {
            out.symbols.push(ExtractedSymbol {
                name: fn_name.clone(),
                kind: "function",
                start_line: node.start_position().row + 1,
                end_line: node.end_position().row + 1,
            });
            next_fn = Some(fn_name);
        }
    } else if node.kind() == "use_declaration"
        && let Some(target) = node.child_by_field_name("argument")
    {
        record_project_edge(node, current_fn, node_text(target, src), "imports", out);
    } else if node.kind() == "call_expression"
        && let Some(callee_node) = node.child_by_field_name("function")
    {
        let callee = node_text(callee_node, src).trim();
        if !callee.is_empty() && callee.len() <= 128 && !callee.contains('\n') {
            out.edges.push(ExtractedEdge {
                from_symbol: current_fn.unwrap_or("<module>").to_string(),
                to_target: callee.to_string(),
                edge_kind: "calls",
                provenance: "syntactic_call",
                resolution_status: "unresolved_syntactic",
                start_line: node.start_position().row + 1,
                end_line: node.end_position().row + 1,
            });
        }
    }

    let active_fn = next_fn.as_deref().or(current_fn);
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_rust_node(child, src, active_fn, out);
    }
}

fn record_project_edge(
    node: Node,
    caller: Option<&str>,
    target: &str,
    kind: &'static str,
    out: &mut FileExtraction,
) {
    let target = target.trim();
    if !target.is_empty() && target.len() <= 128 && !target.contains('\n') {
        out.edges.push(ExtractedEdge {
            from_symbol: caller.unwrap_or("<module>").into(),
            to_target: target.into(),
            edge_kind: kind,
            provenance: if kind == "calls" {
                "syntactic_call"
            } else {
                "syntactic_import"
            },
            resolution_status: "unresolved_syntactic",
            start_line: node.start_position().row + 1,
            end_line: node.end_position().row + 1,
        });
    }
}

fn unquote_js_string(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        Some(&trimmed[1..trimmed.len() - 1])
    } else {
        None
    }
}

fn walk_tsx_node(node: Node, src: &[u8], current_fn: Option<&str>, out: &mut FileExtraction) {
    if node.is_error() || node.is_missing() {
        return;
    }
    let mut next_fn: Option<String> = None;
    match node.kind() {
        "function_declaration" | "method_definition" | "class_declaration" => {
            let kind = if node.kind() == "class_declaration" {
                "class"
            } else {
                "function"
            };
            if let Some(name_node) = node.child_by_field_name("name") {
                let fn_name = node_text(name_node, src).trim().to_string();
                if !fn_name.is_empty() {
                    out.symbols.push(ExtractedSymbol {
                        name: fn_name.clone(),
                        kind,
                        start_line: node.start_position().row + 1,
                        end_line: node.end_position().row + 1,
                    });
                    next_fn = Some(fn_name);
                }
            }
        }
        "variable_declarator" => {
            if let (Some(name_node), Some(val_node)) = (
                node.child_by_field_name("name"),
                node.child_by_field_name("value"),
            ) && matches!(val_node.kind(), "arrow_function" | "function_expression")
            {
                let fn_name = node_text(name_node, src).trim().to_string();
                if !fn_name.is_empty() {
                    out.symbols.push(ExtractedSymbol {
                        name: fn_name.clone(),
                        kind: "function",
                        start_line: node.start_position().row + 1,
                        end_line: node.end_position().row + 1,
                    });
                    next_fn = Some(fn_name);
                }
            }
        }
        "import_statement" => {
            if let Some(source_node) = node.child_by_field_name("source")
                && let Some(target) = unquote_js_string(node_text(source_node, src))
                && !target.is_empty()
                && target.len() <= 128
            {
                out.edges.push(ExtractedEdge {
                    from_symbol: current_fn.unwrap_or("<module>").to_string(),
                    to_target: target.to_string(),
                    edge_kind: "imports",
                    provenance: "syntactic_import",
                    resolution_status: "unresolved_syntactic",
                    start_line: node.start_position().row + 1,
                    end_line: node.end_position().row + 1,
                });
                if !target.contains('\t') {
                    let mut cursor = node.walk();
                    let clause = node
                        .named_children(&mut cursor)
                        .find(|child| child.kind() == "import_clause");
                    if let Some(clause) = clause {
                        let mut cursor = clause.walk();
                        let named = clause
                            .named_children(&mut cursor)
                            .find(|child| child.kind() == "named_imports");
                        if let Some(named) = named {
                            let mut cursor = named.walk();
                            for specifier in named
                                .named_children(&mut cursor)
                                .filter(|child| child.kind() == "import_specifier")
                            {
                                let Some(name) = specifier.child_by_field_name("name") else {
                                    continue;
                                };
                                let alias = specifier.child_by_field_name("alias").unwrap_or(name);
                                let name = node_text(name, src);
                                let alias = node_text(alias, src);
                                record_project_edge(
                                    specifier,
                                    current_fn,
                                    &format!("{target}\t{name}\t{alias}"),
                                    "imports_symbol",
                                    out,
                                );
                            }
                        }
                    }
                }
            }
        }
        "jsx_opening_element" | "jsx_self_closing_element" => {
            let tag_name = node
                .child_by_field_name("name")
                .map(|n| node_text(n, src).trim().to_string())
                .unwrap_or_else(|| "unknown".to_string());
            let mut label = None;
            let mut test_id = None;
            let mut test_id_lines = None;
            let mut input_type = None;
            let mut is_button = matches!(tag_name.as_str(), "button" | "Button" | "IconButton");
            let mut submits = false;
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if child.kind() == "jsx_attribute" {
                    let attr_text = node_text(child, src);
                    if let Some((key, value)) = attr_text.split_once('=')
                        && let Some(value) = unquote_js_string(value.trim())
                    {
                        match key.trim() {
                            "aria-label" | "title" => {
                                label.get_or_insert(value);
                            }
                            "data-testid" => {
                                test_id = Some(value);
                                test_id_lines = Some((
                                    child.start_position().row + 1,
                                    child.end_position().row + 1,
                                ));
                            }
                            "role" if value == "button" => is_button = true,
                            "type" if tag_name == "input" => {
                                is_button |= matches!(value, "button" | "submit" | "reset");
                                input_type = Some(value.to_owned());
                            }
                            _ => (),
                        }
                    }
                    submits |= tag_name == "form" && attr_text.trim_start().starts_with("onSubmit");
                    if tag_name == "Route"
                        && let Some((key, value)) = attr_text.split_once('=')
                        && key.trim() == "path"
                        && let Some(route) = unquote_js_string(value)
                    {
                        record_project_edge(child, current_fn, route, "ui_route", out);
                    }
                }
            }
            if let (Some(test_id), Some((start_line, end_line))) =
                (test_id.filter(|value| !value.is_empty()), test_id_lines)
            {
                out.controls.push(ExtractedControl {
                    test_id: test_id.into(),
                    tag_name: tag_name.clone(),
                    input_type,
                    start_line,
                    end_line,
                });
            }
            if is_button {
                let mut text = String::new();
                if let Some(parent) = node
                    .parent()
                    .filter(|parent| parent.kind() == "jsx_element")
                {
                    let mut cursor = parent.walk();
                    text = parent
                        .named_children(&mut cursor)
                        .filter(|child| child.kind() == "jsx_text")
                        .flat_map(|child| node_text(child, src).split_whitespace())
                        .collect::<Vec<_>>()
                        .join(" ");
                }
                let name = label
                    .filter(|text| !text.trim().is_empty())
                    .or_else(|| (!text.is_empty()).then_some(text.as_str()))
                    .or(test_id)
                    .unwrap_or("Button with a dynamic or missing label");
                let name: String = crate::ai::scrub_secret(name, None)
                    .chars()
                    .take(90)
                    .collect();
                let key = match test_id {
                    Some(id) => format!("id:{id}"),
                    None => format!("label:{}:{name}", current_fn.unwrap_or("<module>")),
                };
                out.buttons.push(StaticButton {
                    key,
                    name: name.clone(),
                    line: node.start_position().row + 1,
                    fingerprint: sha256_hex(
                        node_text(
                            node.parent()
                                .filter(|parent| parent.kind() == "jsx_element")
                                .unwrap_or(node),
                            src,
                        )
                        .as_bytes(),
                    ),
                });
                record_project_edge(node, current_fn, &name, "ui_button", out);
            }
            if submits {
                record_project_edge(node, current_fn, "Submit form", "ui_action", out);
            }
        }
        "call_expression" => {
            if let Some(func_node) = node.child_by_field_name("function") {
                let func_text = node_text(func_node, src).trim();
                let line_start = node.start_position().row + 1;
                let line_end = node.end_position().row + 1;
                if (func_text.ends_with(".registerTool")
                    || matches!(func_text, "mcp.tool" | "server.tool"))
                    && let Some(arg) = node
                        .child_by_field_name("arguments")
                        .and_then(|args| args.named_child(0))
                    && arg.kind() == "string"
                    && let Some(tool) = unquote_js_string(node_text(arg, src))
                {
                    record_project_edge(arg, current_fn, tool, "mcp_tool", out);
                }
                if func_text == "invokeTauri" {
                    let caller = current_fn.unwrap_or("<module>");
                    let mut recorded = false;
                    if let Some(args_node) = node.child_by_field_name("arguments") {
                        let mut cursor = args_node.walk();
                        if let Some(arg) = args_node.named_children(&mut cursor).next()
                            && arg.kind() == "string"
                            && let Some(cmd) = unquote_js_string(node_text(arg, src))
                            && !cmd.is_empty()
                        {
                            out.edges.push(ExtractedEdge {
                                from_symbol: caller.to_string(),
                                to_target: cmd.to_string(),
                                edge_kind: "tauri_ipc_call",
                                provenance: "syntactic_ipc_literal",
                                resolution_status: "unresolved_syntactic",
                                start_line: line_start,
                                end_line: line_end,
                            });
                            recorded = true;
                        }
                    }
                    if !recorded {
                        out.unknowns.push(ExtractedUnknown {
                            unknown_kind: "dynamic_ipc_target",
                            detail: "non_literal_invokeTauri_command".to_string(),
                            provenance: "syntactic_call",
                            start_line: line_start,
                            end_line: line_end,
                        });
                    }
                } else if func_text == "import" {
                    let mut literal = false;
                    if let Some(args_node) = node.child_by_field_name("arguments") {
                        let mut cursor = args_node.walk();
                        if let Some(arg) = args_node.named_children(&mut cursor).next()
                            && arg.kind() == "string"
                            && let Some(target) = unquote_js_string(node_text(arg, src))
                            && !target.is_empty()
                            && target.len() <= 128
                        {
                            out.edges.push(ExtractedEdge {
                                from_symbol: current_fn.unwrap_or("<module>").to_string(),
                                to_target: target.to_string(),
                                edge_kind: "imports",
                                provenance: "syntactic_import",
                                resolution_status: "unresolved_syntactic",
                                start_line: line_start,
                                end_line: line_end,
                            });
                            literal = true;
                        }
                    }
                    if !literal {
                        out.unknowns.push(ExtractedUnknown {
                            unknown_kind: "dynamic_import",
                            detail: "non_literal_dynamic_import".to_string(),
                            provenance: "syntactic_import",
                            start_line: line_start,
                            end_line: line_end,
                        });
                    }
                } else if !func_text.is_empty()
                    && func_text.len() <= 128
                    && !func_text.contains('\n')
                {
                    out.edges.push(ExtractedEdge {
                        from_symbol: current_fn.unwrap_or("<module>").to_string(),
                        to_target: func_text.to_string(),
                        edge_kind: "calls",
                        provenance: "syntactic_call",
                        resolution_status: "unresolved_syntactic",
                        start_line: line_start,
                        end_line: line_end,
                    });
                }
            }
        }
        _ => {}
    }

    let active_fn = next_fn.as_deref().or(current_fn);
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_tsx_node(child, src, active_fn, out);
    }
}

fn walk_csharp_node(node: Node, src: &[u8], current_fn: Option<&str>, out: &mut FileExtraction) {
    if node.is_error() || node.is_missing() {
        return;
    }
    let mut next_fn: Option<String> = None;
    match node.kind() {
        "global_statement"
            if out
                .symbols
                .iter()
                .all(|symbol| symbol.kind != "entry_point") =>
        {
            out.symbols.push(ExtractedSymbol {
                name: "<module>".into(),
                kind: "entry_point",
                start_line: node.start_position().row + 1,
                end_line: node.end_position().row + 1,
            });
        }
        "class_declaration"
        | "struct_declaration"
        | "interface_declaration"
        | "record_declaration"
        | "method_declaration" => {
            let kind = match node.kind() {
                "class_declaration" => "class",
                "struct_declaration" => "struct",
                "interface_declaration" => "interface",
                "record_declaration" => "record",
                _ => "method",
            };
            if let Some(name_node) = node.child_by_field_name("name") {
                let sym_name = node_text(name_node, src).trim().to_string();
                if !sym_name.is_empty() {
                    out.symbols.push(ExtractedSymbol {
                        name: sym_name.clone(),
                        kind,
                        start_line: node.start_position().row + 1,
                        end_line: node.end_position().row + 1,
                    });
                    if kind == "method" {
                        let mut cursor = node.walk();
                        for list in node
                            .named_children(&mut cursor)
                            .filter(|child| child.kind() == "attribute_list")
                        {
                            let mut cursor = list.walk();
                            for attribute in list
                                .named_children(&mut cursor)
                                .filter(|child| child.kind() == "attribute")
                            {
                                let raw = node_text(attribute, src).trim();
                                let (name, args) = raw.split_once('(').unwrap_or((raw, ""));
                                if matches!(name.trim(), "McpServerTool" | "McpServerToolAttribute")
                                {
                                    let tool = args
                                        .split_once("Name")
                                        .and_then(|(_, value)| value.trim_start().strip_prefix('='))
                                        .and_then(|value| value.trim_start().strip_prefix('"'))
                                        .and_then(|value| {
                                            value.split_once('"').map(|(tool, _)| tool)
                                        });
                                    record_project_edge(
                                        attribute,
                                        Some(&sym_name),
                                        tool.unwrap_or(&sym_name),
                                        "mcp_tool",
                                        out,
                                    );
                                }
                            }
                        }
                        next_fn = Some(sym_name);
                    }
                }
            }
        }
        "using_directive" => {
            let raw = node_text(node, src)
                .trim()
                .trim_start_matches("using")
                .trim_end_matches(';')
                .trim();
            if !raw.is_empty() && raw.len() <= 128 && !raw.contains('\n') {
                out.edges.push(ExtractedEdge {
                    from_symbol: current_fn.unwrap_or("<file>").to_string(),
                    to_target: raw.to_string(),
                    edge_kind: "imports",
                    provenance: "syntactic_import",
                    resolution_status: "unresolved_syntactic",
                    start_line: node.start_position().row + 1,
                    end_line: node.end_position().row + 1,
                });
            }
        }
        "invocation_expression" => {
            if let Some(func_node) = node.child_by_field_name("function") {
                let callee = node_text(func_node, src).trim();
                if !callee.is_empty() && callee.len() <= 128 && !callee.contains('\n') {
                    out.edges.push(ExtractedEdge {
                        from_symbol: current_fn.unwrap_or("<module>").to_string(),
                        to_target: callee.to_string(),
                        edge_kind: "calls",
                        provenance: "syntactic_call",
                        resolution_status: "unresolved_syntactic",
                        start_line: node.start_position().row + 1,
                        end_line: node.end_position().row + 1,
                    });
                }
            }
        }
        _ => {}
    }
    let active_fn = next_fn.as_deref().or(current_fn);
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_csharp_node(child, src, active_fn, out);
    }
}

fn walk_python_node(node: Node, src: &[u8], current_fn: Option<&str>, out: &mut FileExtraction) {
    if node.is_error() || node.is_missing() {
        return;
    }
    let mut next_fn: Option<String> = None;
    match node.kind() {
        "decorated_definition" => {
            if let Some(def) = node.child_by_field_name("definition")
                && def.kind() == "function_definition"
                && let Some(name) = def.child_by_field_name("name")
            {
                let function = node_text(name, src);
                let mut cursor = node.walk();
                for decorator in node
                    .named_children(&mut cursor)
                    .filter(|n| n.kind() == "decorator")
                {
                    let Some(call) = decorator.named_child(0) else {
                        continue;
                    };
                    let Some(callee) = call.child_by_field_name("function") else {
                        continue;
                    };
                    if !matches!(
                        node_text(callee, src),
                        "mcp.tool" | "server.tool" | "app.tool" | "fastmcp.tool"
                    ) {
                        continue;
                    }
                    let Some(args) = call.child_by_field_name("arguments") else {
                        continue;
                    };
                    let mut cursor = args.walk();
                    let named = args.named_children(&mut cursor).find(|arg| {
                        arg.kind() == "keyword_argument"
                            && arg
                                .child_by_field_name("name")
                                .is_some_and(|n| node_text(n, src) == "name")
                    });
                    let value = named
                        .and_then(|n| n.child_by_field_name("value"))
                        .or_else(|| {
                            args.named_child(0)
                                .filter(|n| n.kind() != "keyword_argument")
                        });
                    let tool = match value {
                        None => function,
                        Some(v) if v.kind() == "string" => {
                            match unquote_js_string(node_text(v, src)) {
                                Some(s) => s,
                                None => continue,
                            }
                        }
                        _ => continue,
                    };
                    record_project_edge(decorator, Some(function), tool, "mcp_tool", out);
                }
            }
        }
        "if_statement"
            if node
                .parent()
                .is_some_and(|parent| parent.kind() == "module") =>
        {
            if let Some(condition) = node.child_by_field_name("condition") {
                let test: String = node_text(condition, src)
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect();
                if matches!(
                    test.as_str(),
                    "__name__==\"__main__\""
                        | "__name__=='__main__'"
                        | "\"__main__\"==__name__"
                        | "'__main__'==__name__"
                ) {
                    out.symbols.push(ExtractedSymbol {
                        name: "<module>".into(),
                        kind: "entry_point",
                        start_line: node.start_position().row + 1,
                        end_line: node.end_position().row + 1,
                    });
                }
            }
        }
        "class_definition" | "function_definition" => {
            let kind = if node.kind() == "class_definition" {
                "class"
            } else {
                "function"
            };
            if let Some(name_node) = node.child_by_field_name("name") {
                let sym_name = node_text(name_node, src).trim().to_string();
                if !sym_name.is_empty() {
                    out.symbols.push(ExtractedSymbol {
                        name: sym_name.clone(),
                        kind,
                        start_line: node.start_position().row + 1,
                        end_line: node.end_position().row + 1,
                    });
                    if kind == "function" {
                        next_fn = Some(sym_name);
                    }
                }
            }
        }
        "import_statement" | "import_from_statement" => {
            if let Some(mod_node) = node.child_by_field_name("module_name") {
                let target = node_text(mod_node, src).trim();
                if !target.is_empty() && target.len() <= 128 && !target.contains('\n') {
                    out.edges.push(ExtractedEdge {
                        from_symbol: current_fn.unwrap_or("<module>").to_string(),
                        to_target: target.to_string(),
                        edge_kind: "imports",
                        provenance: "syntactic_import",
                        resolution_status: "unresolved_syntactic",
                        start_line: node.start_position().row + 1,
                        end_line: node.end_position().row + 1,
                    });
                }
            } else if let Some(name_node) = node.child_by_field_name("name") {
                let target = node_text(name_node, src).trim();
                if !target.is_empty() && target.len() <= 128 && !target.contains('\n') {
                    out.edges.push(ExtractedEdge {
                        from_symbol: current_fn.unwrap_or("<module>").to_string(),
                        to_target: target.to_string(),
                        edge_kind: "imports",
                        provenance: "syntactic_import",
                        resolution_status: "unresolved_syntactic",
                        start_line: node.start_position().row + 1,
                        end_line: node.end_position().row + 1,
                    });
                }
            }
        }
        "call" => {
            if let Some(func_node) = node.child_by_field_name("function") {
                let callee = node_text(func_node, src).trim();
                if !callee.is_empty() && callee.len() <= 128 && !callee.contains('\n') {
                    out.edges.push(ExtractedEdge {
                        from_symbol: current_fn.unwrap_or("<module>").to_string(),
                        to_target: callee.to_string(),
                        edge_kind: "calls",
                        provenance: "syntactic_call",
                        resolution_status: "unresolved_syntactic",
                        start_line: node.start_position().row + 1,
                        end_line: node.end_position().row + 1,
                    });
                }
            }
        }
        _ => {}
    }
    let active_fn = next_fn.as_deref().or(current_fn);
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_python_node(child, src, active_fn, out);
    }
}

fn ensure_metadata_table(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         CREATE TABLE IF NOT EXISTS index_metadata (
             key TEXT PRIMARY KEY,
             value TEXT NOT NULL
         );",
    )
    .map_err(|e| format!("failed initializing metadata table: {e}"))
}

fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        r#"
        PRAGMA foreign_keys = ON;
        CREATE TABLE IF NOT EXISTS index_metadata (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS files (
            rel_path TEXT PRIMARY KEY,
            component_id TEXT NOT NULL,
            language TEXT NOT NULL,
            content_sha256 TEXT NOT NULL,
            byte_len INTEGER NOT NULL,
            status TEXT NOT NULL,
            parser_context TEXT NOT NULL,
            build_context TEXT NOT NULL,
            last_revision TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS symbols (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            rel_path TEXT NOT NULL REFERENCES files(rel_path) ON DELETE CASCADE,
            component_id TEXT NOT NULL,
            name TEXT NOT NULL,
            kind TEXT NOT NULL,
            start_line INTEGER NOT NULL,
            end_line INTEGER NOT NULL,
            content_sha256 TEXT NOT NULL,
            provenance TEXT NOT NULL,
            confidence TEXT NOT NULL,
            revision TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS controls (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            rel_path TEXT NOT NULL REFERENCES files(rel_path) ON DELETE CASCADE,
            component_id TEXT NOT NULL,
            test_id TEXT NOT NULL,
            tag_name TEXT NOT NULL,
            start_line INTEGER NOT NULL,
            end_line INTEGER NOT NULL,
            provenance TEXT NOT NULL,
            confidence TEXT NOT NULL,
            revision TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS edges (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            from_symbol TEXT NOT NULL,
            to_target TEXT NOT NULL,
            edge_kind TEXT NOT NULL,
            rel_path TEXT NOT NULL REFERENCES files(rel_path) ON DELETE CASCADE,
            start_line INTEGER NOT NULL,
            end_line INTEGER NOT NULL,
            provenance TEXT NOT NULL,
            resolution_status TEXT NOT NULL,
            revision TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS unknowns (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            rel_path TEXT NOT NULL REFERENCES files(rel_path) ON DELETE CASCADE,
            component_id TEXT NOT NULL,
            unknown_kind TEXT NOT NULL,
            detail TEXT NOT NULL,
            start_line INTEGER NOT NULL,
            end_line INTEGER NOT NULL,
            provenance TEXT NOT NULL,
            revision TEXT NOT NULL
        );
        CREATE VIRTUAL TABLE IF NOT EXISTS graph_fts USING fts5(
            entity_type UNINDEXED,
            rel_path,
            component_id,
            name,
            detail,
            tokenize = 'unicode61'
        );
        CREATE INDEX IF NOT EXISTS idx_symbols_name ON symbols(name);
        CREATE INDEX IF NOT EXISTS idx_symbols_rel_path ON symbols(rel_path);
        CREATE INDEX IF NOT EXISTS idx_edges_to_target ON edges(to_target);
        CREATE INDEX IF NOT EXISTS idx_edges_rel_path ON edges(rel_path);
        CREATE INDEX IF NOT EXISTS idx_unknowns_rel_path ON unknowns(rel_path);
        "#,
    )
    .map_err(|e| format!("failed initializing SQLite schema: {e}"))
}

fn migrate_schema_if_needed(conn: &Connection) -> Result<bool, String> {
    let existing_sv = get_meta(conn, "schema_version")?;
    let needs_migration = match existing_sv {
        Some(ref sv) => sv != &SOURCE_GRAPH_SCHEMA_VERSION.to_string(),
        None => {
            // Handle legacy v1 DBs that might have tables without schema_version metadata.
            let has_files: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'files'",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            has_files > 0
        }
    };
    if needs_migration {
        conn.execute_batch(
            "DROP TABLE IF EXISTS graph_fts;
             DROP TABLE IF EXISTS unknowns;
             DROP TABLE IF EXISTS edges;
             DROP TABLE IF EXISTS controls;
             DROP TABLE IF EXISTS symbols;
             DROP TABLE IF EXISTS files;",
        )
        .map_err(|e| format!("failed migrating stale source graph schema: {e}"))?;
    }
    Ok(needs_migration)
}

fn get_meta(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT value FROM index_metadata WHERE key = ?1",
        params![key],
        |row| row.get(0),
    )
    .optional()
    .map_err(|e| format!("failed reading metadata '{key}': {e}"))
}

fn set_meta(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO index_metadata (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(|e| format!("failed writing metadata '{key}': {e}"))?;
    Ok(())
}

/// Indexes the approved synthetic source tree into a local SQLite source/component graph.
/// Transactional and fail-closed; never executes target code and never stores source text.
pub fn index(root: &Path, db: &Path, revision: &str) -> Result<SourceGraphReport, String> {
    index_source(root, db, revision, false, None).map(|(report, _)| report)
}

pub(crate) fn index_project(
    root: &Path,
    db: &Path,
    progress: &crate::run_progress::RunProgress,
) -> Result<(SourceGraphReport, usize), String> {
    index_source(root, db, "working-tree", true, Some(progress))
}

fn index_source(
    root: &Path,
    db: &Path,
    revision: &str,
    project: bool,
    progress: Option<&crate::run_progress::RunProgress>,
) -> Result<(SourceGraphReport, usize), String> {
    validate_revision(revision)?;
    let root_meta = check_no_symlink_or_junction(root)?;
    if !root_meta.is_dir() {
        return Err(format!(
            "source root '{}' is not a directory",
            root.display()
        ));
    }
    let canonical_root = fs::canonicalize(root)
        .map_err(|e| format!("failed canonicalizing root '{}': {e}", root.display()))?;
    let root_str = canonical_root.to_string_lossy().into_owned();

    if let Some(parent) = db.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed creating DB parent dir '{}': {e}", parent.display()))?;
    }

    let (discovered, skipped) = if project {
        collect_project_files(&canonical_root)?
    } else {
        (collect_allowlisted_files(&canonical_root)?, 0)
    };
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let mut name = db.as_os_str().to_os_string();
        name.push(suffix);
        let path = PathBuf::from(name);
        match fs::symlink_metadata(&path) {
            Ok(_) if check_no_symlink_or_junction(&path)?.is_file() => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            _ => return Err("source index cache path is unavailable or unsafe".to_string()),
        }
    }
    let mut rust_parser = Parser::new();
    rust_parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .map_err(|e| format!("failed loading Rust tree-sitter grammar: {e}"))?;
    let mut tsx_parser = Parser::new();
    tsx_parser
        .set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())
        .map_err(|e| format!("failed loading TSX tree-sitter grammar: {e}"))?;
    let mut ts_js_parser = Parser::new();
    ts_js_parser
        .set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())
        .map_err(|e| format!("failed loading TS/JS tree-sitter grammar: {e}"))?;
    let mut csharp_parser = Parser::new();
    csharp_parser
        .set_language(&tree_sitter_c_sharp::LANGUAGE.into())
        .map_err(|e| format!("failed loading C# tree-sitter grammar: {e}"))?;
    let mut python_parser = Parser::new();
    python_parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .map_err(|e| format!("failed loading Python tree-sitter grammar: {e}"))?;

    let mut conn = Connection::open(db)
        .map_err(|e| format!("failed opening SQLite DB '{}': {e}", db.display()))?;
    ensure_metadata_table(&conn)?;

    let tx = conn
        .transaction()
        .map_err(|e| format!("failed starting SQLite transaction: {e}"))?;

    if let Some(existing_root) = get_meta(&tx, "root_canonical")?
        && existing_root != root_str
    {
        return Err(format!(
            "SQLite DB '{}' is bound to root '{}', refusing to mix with '{}'",
            db.display(),
            existing_root,
            root_str
        ));
    }

    let migrated = migrate_schema_if_needed(&tx)?;
    ensure_schema(&tx)?;

    let context_invalidated = migrated
        || match (
            get_meta(&tx, "schema_version")?,
            get_meta(&tx, "parser_context")?,
            get_meta(&tx, "build_context")?,
        ) {
            (Some(sv), Some(pc), Some(bc)) => {
                sv != SOURCE_GRAPH_SCHEMA_VERSION.to_string()
                    || pc != PARSER_CONTEXT
                    || bc != BUILD_CONTEXT
            }
            (None, None, None) => false,
            _ => true,
        };

    if context_invalidated && !migrated {
        tx.execute("DELETE FROM files", [])
            .map_err(|e| format!("failed invalidating stale cache context: {e}"))?;
        tx.execute("DELETE FROM graph_fts", [])
            .map_err(|e| format!("failed invalidating stale FTS index: {e}"))?;
    }

    set_meta(
        &tx,
        "schema_version",
        &SOURCE_GRAPH_SCHEMA_VERSION.to_string(),
    )?;
    set_meta(&tx, "root_canonical", &root_str)?;
    set_meta(&tx, "parser_context", PARSER_CONTEXT)?;
    set_meta(&tx, "build_context", BUILD_CONTEXT)?;
    set_meta(&tx, "last_revision", revision)?;

    let mut existing_files: BTreeMap<String, (String, String, String)> = BTreeMap::new();
    {
        let mut stmt = tx
            .prepare("SELECT rel_path, content_sha256, parser_context, build_context FROM files")
            .map_err(|e| format!("failed querying cached files: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| format!("failed iterating cached files: {e}"))?;
        for row in rows {
            let (rp, sha, pc, bc) = row.map_err(|e| format!("row error: {e}"))?;
            existing_files.insert(rp, (sha, pc, bc));
        }
    }

    let mut current_paths = BTreeSet::new();
    let mut cache_hits = 0usize;
    let mut files_indexed = 0usize;
    let tauri_fixture = canonical_root.join("src-tauri").is_dir();

    for (position, (rel_path, abs_path)) in discovered.iter().enumerate() {
        if let Some(progress) = progress {
            progress.files(position, discovered.len())?;
        }
        current_paths.insert(rel_path.clone());
        let bytes = read_bounded_bytes(abs_path)?;
        let hash = sha256_hex(&bytes);
        let component_id = if project {
            rel_path
                .split_once('/')
                .map_or(".", |(directory, _)| directory)
        } else {
            classify_component(rel_path, tauri_fixture)
        };
        let (language, supported) = detect_language(rel_path);

        if let Some((old_sha, old_pc, old_bc)) = existing_files.get(rel_path)
            && old_sha == &hash
            && old_pc == PARSER_CONTEXT
            && old_bc == BUILD_CONTEXT
        {
            tx.execute(
                "UPDATE files SET last_revision = ?1 WHERE rel_path = ?2",
                params![revision, rel_path],
            )
            .map_err(|e| format!("failed updating cached file revision: {e}"))?;
            cache_hits += 1;
            continue;
        }

        let extraction = if !supported {
            None
        } else if language == "rust" {
            extract_syntax(&bytes, &mut rust_parser, language, project, walk_rust_node)?
        } else if language == "tsx" {
            extract_syntax(&bytes, &mut tsx_parser, language, project, walk_tsx_node)?
        } else if language == "csharp" {
            extract_syntax(
                &bytes,
                &mut csharp_parser,
                language,
                project,
                walk_csharp_node,
            )?
        } else if language == "python" {
            extract_syntax(
                &bytes,
                &mut python_parser,
                language,
                project,
                walk_python_node,
            )?
        } else {
            extract_syntax(&bytes, &mut ts_js_parser, language, project, walk_tsx_node)?
        };
        let manifest = project
            && crate::workspace::project_graph::is_manifest(
                rel_path.rsplit('/').next().unwrap_or(rel_path),
            );
        let status = match (&extraction, supported) {
            (Some(extraction), _) if extraction.partial => "partial_parse",
            (Some(_), _) => "indexed",
            (None, true) => "parse_error",
            (None, false) if manifest => "metadata",
            (None, false) => "unsupported",
        };
        let mut extraction = extraction.unwrap_or_default();
        if status == "unsupported" {
            extraction.unknowns.push(ExtractedUnknown {
                unknown_kind: "unsupported_language",
                detail: language.to_string(),
                provenance: "file_extension",
                start_line: 0,
                end_line: 0,
            });
        } else if matches!(status, "parse_error" | "partial_parse") {
            extraction.unknowns.push(ExtractedUnknown {
                unknown_kind: "parse_error",
                detail: format!("{language}_tree_sitter_syntax_error"),
                provenance: "tree_sitter",
                start_line: 0,
                end_line: 0,
            });
        }

        tx.execute("DELETE FROM files WHERE rel_path = ?1", params![rel_path])
            .map_err(|e| format!("failed replacing file record: {e}"))?;
        tx.execute(
            "DELETE FROM graph_fts WHERE rel_path = ?1",
            params![rel_path],
        )
        .map_err(|e| format!("failed replacing FTS records: {e}"))?;
        tx.execute(
            "INSERT INTO files (rel_path, component_id, language, content_sha256, byte_len, status, parser_context, build_context, last_revision)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                rel_path,
                component_id,
                language,
                hash,
                bytes.len() as i64,
                status,
                PARSER_CONTEXT,
                BUILD_CONTEXT,
                revision
            ],
        )
        .map_err(|e| format!("failed inserting file '{rel_path}': {e}"))?;
        tx.execute(
            "INSERT INTO graph_fts (entity_type, rel_path, component_id, name, detail)
             VALUES ('file', ?1, ?2, ?1, ?3)",
            params![rel_path, component_id, format!("{language} {status}")],
        )
        .map_err(|e| format!("failed inserting file FTS record: {e}"))?;

        for sym in extraction.symbols {
            tx.execute(
                "INSERT INTO symbols (rel_path, component_id, name, kind, start_line, end_line, content_sha256, provenance, confidence, revision)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'syntactic_declaration', 'declared', ?8)",
                params![
                    rel_path,
                    component_id,
                    sym.name,
                    sym.kind,
                    sym.start_line as i64,
                    sym.end_line as i64,
                    hash,
                    revision
                ],
            )
            .map_err(|e| format!("failed inserting symbol: {e}"))?;
            tx.execute(
                "INSERT INTO graph_fts (entity_type, rel_path, component_id, name, detail)
                 VALUES ('symbol', ?1, ?2, ?3, ?4)",
                params![rel_path, component_id, sym.name, sym.kind],
            )
            .map_err(|e| format!("failed inserting symbol FTS record: {e}"))?;
        }
        for ctrl in extraction.controls {
            tx.execute(
                "INSERT INTO controls (rel_path, component_id, test_id, tag_name, start_line, end_line, provenance, confidence, revision)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'syntactic_attribute', 'declared', ?7)",
                params![
                    rel_path,
                    component_id,
                    ctrl.test_id,
                    ctrl.tag_name,
                    ctrl.start_line as i64,
                    ctrl.end_line as i64,
                    revision
                ],
            )
            .map_err(|e| format!("failed inserting control: {e}"))?;
            tx.execute(
                "INSERT INTO graph_fts (entity_type, rel_path, component_id, name, detail)
                 VALUES ('control', ?1, ?2, ?3, ?4)",
                params![rel_path, component_id, ctrl.test_id, ctrl.tag_name],
            )
            .map_err(|e| format!("failed inserting control FTS record: {e}"))?;
        }
        for edge in extraction.edges {
            tx.execute(
                "INSERT INTO edges (from_symbol, to_target, edge_kind, rel_path, start_line, end_line, provenance, resolution_status, revision)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    edge.from_symbol,
                    edge.to_target,
                    edge.edge_kind,
                    rel_path,
                    edge.start_line as i64,
                    edge.end_line as i64,
                    edge.provenance,
                    edge.resolution_status,
                    revision
                ],
            )
            .map_err(|e| format!("failed inserting edge: {e}"))?;
            tx.execute(
                "INSERT INTO graph_fts (entity_type, rel_path, component_id, name, detail)
                 VALUES ('edge', ?1, ?2, ?3, ?4)",
                params![
                    rel_path,
                    component_id,
                    format!("{} -> {}", edge.from_symbol, edge.to_target),
                    format!("{} {}", edge.edge_kind, edge.provenance)
                ],
            )
            .map_err(|e| format!("failed inserting edge FTS record: {e}"))?;
        }
        for unk in extraction.unknowns {
            tx.execute(
                "INSERT INTO unknowns (rel_path, component_id, unknown_kind, detail, start_line, end_line, provenance, revision)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    rel_path,
                    component_id,
                    unk.unknown_kind,
                    unk.detail,
                    unk.start_line as i64,
                    unk.end_line as i64,
                    unk.provenance,
                    revision
                ],
            )
            .map_err(|e| format!("failed inserting unknown: {e}"))?;
            tx.execute(
                "INSERT INTO graph_fts (entity_type, rel_path, component_id, name, detail)
                 VALUES ('unknown', ?1, ?2, ?3, ?4)",
                params![rel_path, component_id, unk.unknown_kind, unk.detail],
            )
            .map_err(|e| format!("failed inserting unknown FTS record: {e}"))?;
        }

        files_indexed += 1;
    }

    let mut files_deleted = 0usize;
    if let Some(progress) = progress {
        progress.files(discovered.len(), discovered.len())?;
    }
    for old_path in existing_files.keys() {
        if !current_paths.contains(old_path) {
            tx.execute("DELETE FROM files WHERE rel_path = ?1", params![old_path])
                .map_err(|e| format!("failed deleting removed file '{old_path}': {e}"))?;
            tx.execute(
                "DELETE FROM graph_fts WHERE rel_path = ?1",
                params![old_path],
            )
            .map_err(|e| format!("failed deleting removed FTS records '{old_path}': {e}"))?;
            files_deleted += 1;
        }
    }

    for sql in [
        "UPDATE symbols SET revision = ?1 WHERE revision <> ?1",
        "UPDATE controls SET revision = ?1 WHERE revision <> ?1",
        "UPDATE edges SET revision = ?1 WHERE revision <> ?1",
        "UPDATE unknowns SET revision = ?1 WHERE revision <> ?1",
    ] {
        tx.execute(sql, [revision])
            .map_err(|e| format!("failed updating graph revision: {e}"))?;
    }

    let count_table = |sql: &str| -> Result<usize, String> {
        tx.query_row(sql, [], |r| r.get::<_, i64>(0))
            .map(|v| v as usize)
            .map_err(|e| format!("failed counting rows: {e}"))
    };
    let total_files = count_table("SELECT COUNT(*) FROM files")?;
    let unsupported_files = count_table("SELECT COUNT(*) FROM files WHERE status = 'unsupported'")?;
    let parse_error_files =
        count_table("SELECT COUNT(*) FROM files WHERE status IN ('parse_error', 'partial_parse')")?;
    let total_symbols = count_table("SELECT COUNT(*) FROM symbols")?;
    let total_controls = count_table("SELECT COUNT(*) FROM controls")?;
    let total_edges = count_table("SELECT COUNT(*) FROM edges")?;

    tx.commit()
        .map_err(|e| format!("failed committing source graph transaction: {e}"))?;

    Ok((
        SourceGraphReport {
            schema_version: SOURCE_GRAPH_SCHEMA_VERSION,
            root: root_str,
            db_path: db.display().to_string(),
            revision: revision.to_string(),
            parser_context: PARSER_CONTEXT.to_string(),
            build_context: BUILD_CONTEXT.to_string(),
            context_invalidated,
            files_scanned: discovered.len(),
            files_indexed,
            cache_hits,
            files_deleted,
            unsupported_files,
            parse_error_files,
            total_files,
            total_symbols,
            total_controls,
            total_edges,
        },
        skipped,
    ))
}

pub(crate) fn open_readonly_graph(db: &Path) -> Result<Connection, String> {
    let meta = check_no_symlink_or_junction(db)?;
    if !meta.is_file() || meta.len() > MAX_SQLITE_BYTES {
        return Err("source graph DB is missing, not a file, or exceeds size bound".to_string());
    }
    let conn = Connection::open_with_flags(
        db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("failed opening read-only source graph DB: {e}"))?;
    let sv = get_meta(&conn, "schema_version")?;
    if sv.as_deref() != Some(&SOURCE_GRAPH_SCHEMA_VERSION.to_string()) {
        return Err(format!(
            "source graph schema mismatch (expected {SOURCE_GRAPH_SCHEMA_VERSION}, got {:?})",
            sv
        ));
    }
    Ok(conn)
}

fn sanitize_fts_query(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_FTS_QUERY_LEN {
        return Err("invalid FTS query length".to_string());
    }
    let tokens: Vec<String> = trimmed
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .filter(|t| !t.is_empty())
        .take(16)
        .map(|t| format!("\"{}\"*", t.replace('"', "")))
        .collect();
    if tokens.is_empty() {
        return Err("FTS query contains no searchable tokens".to_string());
    }
    Ok(tokens.join(" AND "))
}

/// Executes a bounded, parameterized FTS5 search against the indexed source graph.
/// Rejects arbitrary SQL and FTS operator injection by tokenizing and quoting terms.
pub fn query_fts(db: &Path, query: &str, limit: usize) -> Result<FtsQueryReport, String> {
    if limit == 0 || limit > MAX_FTS_LIMIT {
        return Err(format!("FTS limit must be in 1..={MAX_FTS_LIMIT}"));
    }
    let normalized = sanitize_fts_query(query)?;
    let conn = open_readonly_graph(db)?;
    let fetch_limit = (limit + 1) as i64;
    let mut stmt = conn
        .prepare(
            "SELECT entity_type, rel_path, component_id, name, detail
             FROM graph_fts
             WHERE graph_fts MATCH ?1
             ORDER BY bm25(graph_fts), entity_type, rel_path, name
             LIMIT ?2",
        )
        .map_err(|e| format!("failed preparing FTS5 query: {e}"))?;
    let rows = stmt
        .query_map(params![normalized, fetch_limit], |row| {
            Ok(FtsHit {
                entity_type: row.get(0)?,
                rel_path: row.get(1)?,
                component_id: row.get(2)?,
                name: row.get(3)?,
                detail: row.get(4)?,
            })
        })
        .map_err(|e| format!("failed executing FTS5 query: {e}"))?;
    let mut hits = Vec::new();
    for row in rows {
        hits.push(row.map_err(|e| format!("FTS row error: {e}"))?);
    }
    let truncated = hits.len() > limit;
    if truncated {
        hits.truncate(limit);
    }
    Ok(FtsQueryReport {
        schema_version: SOURCE_GRAPH_SCHEMA_VERSION,
        query: query.to_string(),
        normalized_query: normalized,
        truncated,
        hits,
    })
}

fn normalize_changed_path(raw: &str) -> Result<String, String> {
    let norm = raw.trim().replace('\\', "/");
    if norm.is_empty()
        || norm.len() > 260
        || norm.contains('\0')
        || norm.starts_with('/')
        || norm.split('/').any(|seg| seg == "..")
    {
        return Err(format!("invalid changed path '{raw}'"));
    }
    Ok(norm)
}

fn target_matches_symbol(target: &str, sym: &str) -> bool {
    if target == sym {
        return true;
    }
    target
        .rsplit_once("::")
        .or_else(|| target.rsplit_once('.'))
        .is_some_and(|(_, tail)| tail == sym)
}

fn import_matches_path(import_target: &str, changed_path: &str) -> bool {
    let clean_target = import_target
        .trim_start_matches("./")
        .trim_start_matches("../");
    if clean_target.is_empty() {
        return false;
    }
    let stem = changed_path
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(changed_path);
    changed_path.ends_with(clean_target) || stem.ends_with(clean_target)
}

/// Computes bounded, typed syntactic impact from changed relative paths.
/// Surfaces provenance on every edge and explicit unknowns for blind spots.
pub fn impact_from_paths(
    db: &Path,
    changed_paths: &[String],
    max_hops: usize,
) -> Result<ImpactReport, String> {
    if changed_paths.is_empty() || changed_paths.len() > MAX_IMPACT_PATHS {
        return Err(format!(
            "changed_paths count must be in 1..={MAX_IMPACT_PATHS}"
        ));
    }
    if max_hops == 0 || max_hops > MAX_IMPACT_HOPS {
        return Err(format!("max_hops must be in 1..={MAX_IMPACT_HOPS}"));
    }
    let mut normalized_paths = Vec::with_capacity(changed_paths.len());
    let mut seen_input = BTreeSet::new();
    for raw in changed_paths {
        let p = normalize_changed_path(raw)?;
        if seen_input.insert(p.clone()) {
            normalized_paths.push(p);
        }
    }

    let conn = open_readonly_graph(db)?;
    let revision = get_meta(&conn, "last_revision")?.unwrap_or_else(|| "unknown".to_string());

    let mut file_components: BTreeMap<String, String> = BTreeMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT rel_path, component_id FROM files")
            .map_err(|e| format!("failed reading files for impact: {e}"))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| format!("failed querying files: {e}"))?;
        for r in rows {
            let (rp, cid) = r.map_err(|e| format!("file row error: {e}"))?;
            file_components.insert(rp, cid);
        }
    }

    let mut unmatched_paths = Vec::new();
    let mut impacted_file_map: BTreeMap<String, (String, usize)> = BTreeMap::new();
    let mut frontier_files: BTreeSet<String> = BTreeSet::new();
    for p in &normalized_paths {
        if file_components.contains_key(p) {
            impacted_file_map.insert(p.clone(), ("direct_change".to_string(), 0));
            frontier_files.insert(p.clone());
        } else {
            unmatched_paths.push(p.clone());
        }
    }

    let mut impacted_symbols: Vec<ImpactedSymbol> = Vec::new();
    let mut seen_symbols: BTreeSet<(String, String)> = BTreeSet::new();
    let mut frontier_symbols: BTreeSet<String> = BTreeSet::new();

    {
        let mut sym_stmt = conn
            .prepare("SELECT component_id, name, kind, provenance FROM symbols WHERE rel_path = ?1 ORDER BY start_line, name")
            .map_err(|e| format!("failed preparing symbol query: {e}"))?;
        for path in &frontier_files {
            let rows = sym_stmt
                .query_map([path], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })
                .map_err(|e| format!("failed querying symbols for '{path}': {e}"))?;
            for r in rows {
                let (cid, name, kind, prov) = r.map_err(|e| format!("symbol row error: {e}"))?;
                if seen_symbols.insert((path.clone(), name.clone())) {
                    frontier_symbols.insert(name.clone());
                    impacted_symbols.push(ImpactedSymbol {
                        rel_path: path.clone(),
                        component_id: cid,
                        name,
                        kind,
                        hop: 0,
                        provenance: prov,
                    });
                }
            }
        }
    }

    let mut all_edges = Vec::new();
    {
        let mut edge_stmt = conn
            .prepare("SELECT from_symbol, to_target, edge_kind, rel_path, provenance, resolution_status FROM edges ORDER BY rel_path, start_line, from_symbol, to_target")
            .map_err(|e| format!("failed preparing edge query: {e}"))?;
        let rows = edge_stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })
            .map_err(|e| format!("failed querying edges: {e}"))?;
        for r in rows {
            all_edges.push(r.map_err(|e| format!("edge row error: {e}"))?);
        }
    }

    let mut impacted_edges: Vec<ImpactedEdge> = Vec::new();
    let mut seen_edges: BTreeSet<(String, String, String, String)> = BTreeSet::new();
    let mut truncated = false;

    for hop in 1..=max_hops {
        let mut next_symbols = BTreeSet::new();
        let mut next_files = BTreeSet::new();
        for (from_sym, to_target, edge_kind, edge_path, prov, res_status) in &all_edges {
            let matches_sym = frontier_symbols
                .iter()
                .any(|s| target_matches_symbol(to_target, s));
            let matches_imp = edge_kind == "imports"
                && frontier_files
                    .iter()
                    .any(|f| import_matches_path(to_target, f));
            if !matches_sym && !matches_imp {
                continue;
            }
            if impacted_edges.len() >= MAX_IMPACT_ITEMS {
                truncated = true;
                break;
            }
            if seen_edges.insert((
                from_sym.clone(),
                to_target.clone(),
                edge_kind.clone(),
                edge_path.clone(),
            )) {
                impacted_edges.push(ImpactedEdge {
                    from_symbol: from_sym.clone(),
                    to_target: to_target.clone(),
                    edge_kind: edge_kind.clone(),
                    rel_path: edge_path.clone(),
                    hop,
                    provenance: prov.clone(),
                    resolution_status: res_status.clone(),
                });
            }
            let reason = match edge_kind.as_str() {
                "imports" => "syntactic_import",
                "tauri_ipc_call" => "syntactic_ipc",
                _ => "syntactic_caller",
            };
            if !impacted_file_map.contains_key(edge_path)
                && impacted_file_map.len() < MAX_IMPACT_ITEMS
            {
                impacted_file_map.insert(edge_path.clone(), (reason.to_string(), hop));
                next_files.insert(edge_path.clone());
            }
            if from_sym != "<module>"
                && from_sym != "<file>"
                && seen_symbols.insert((edge_path.clone(), from_sym.clone()))
                && impacted_symbols.len() < MAX_IMPACT_ITEMS
            {
                let cid = file_components
                    .get(edge_path)
                    .cloned()
                    .unwrap_or_else(|| "workspace-other".to_string());
                next_symbols.insert(from_sym.clone());
                impacted_symbols.push(ImpactedSymbol {
                    rel_path: edge_path.clone(),
                    component_id: cid,
                    name: from_sym.clone(),
                    kind: "caller".to_string(),
                    hop,
                    provenance: prov.clone(),
                });
            }
        }
        if truncated || (next_symbols.is_empty() && next_files.is_empty()) {
            break;
        }
        frontier_symbols = next_symbols;
        frontier_files = next_files;
    }

    let impacted_files: Vec<ImpactedFile> = impacted_file_map
        .into_iter()
        .map(|(rel_path, (reason, hop))| ImpactedFile {
            component_id: file_components
                .get(&rel_path)
                .cloned()
                .unwrap_or_else(|| "workspace-other".to_string()),
            rel_path,
            reason,
            hop,
        })
        .collect();

    let mut impacted_controls = Vec::new();
    {
        let mut ctrl_stmt = conn
            .prepare("SELECT component_id, test_id, tag_name FROM controls WHERE rel_path = ?1 ORDER BY start_line, test_id")
            .map_err(|e| format!("failed preparing controls query: {e}"))?;
        for f in &impacted_files {
            if impacted_controls.len() >= MAX_IMPACT_ITEMS {
                truncated = true;
                break;
            }
            let rows = ctrl_stmt
                .query_map([&f.rel_path], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(|e| format!("failed querying controls: {e}"))?;
            for r in rows {
                let (cid, test_id, tag_name) = r.map_err(|e| format!("control row error: {e}"))?;
                impacted_controls.push(ImpactedControl {
                    rel_path: f.rel_path.clone(),
                    component_id: cid,
                    test_id,
                    tag_name,
                });
            }
        }
    }

    let mut unknowns = Vec::new();
    {
        let mut unk_stmt = conn
            .prepare("SELECT component_id, unknown_kind, detail, start_line, end_line, provenance FROM unknowns WHERE rel_path = ?1 ORDER BY start_line, unknown_kind")
            .map_err(|e| format!("failed preparing unknowns query: {e}"))?;
        for f in &impacted_files {
            let rows = unk_stmt
                .query_map([&f.rel_path], |r| {
                    Ok(UnknownRecord {
                        rel_path: f.rel_path.clone(),
                        component_id: r.get(0)?,
                        unknown_kind: r.get(1)?,
                        detail: r.get(2)?,
                        start_line: r.get::<_, i64>(3)? as usize,
                        end_line: r.get::<_, i64>(4)? as usize,
                        provenance: r.get(5)?,
                    })
                })
                .map_err(|e| format!("failed querying unknowns: {e}"))?;
            for r in rows {
                unknowns.push(r.map_err(|e| format!("unknown row error: {e}"))?);
            }
        }
    }

    Ok(ImpactReport {
        schema_version: SOURCE_GRAPH_SCHEMA_VERSION,
        revision,
        max_hops,
        changed_paths: normalized_paths,
        unmatched_paths,
        impacted_files,
        impacted_symbols,
        impacted_controls,
        impacted_edges,
        unknowns,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    struct TempDirGuard {
        path: PathBuf,
    }
    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("qa_forge_s7a_{tag}_{}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self { path: p }
        }
    }
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn isolates_root_context_marks_unsupported_and_never_stores_source_text() {
        let root_a = TempDirGuard::new("root_a");
        let root_b = TempDirGuard::new("root_b");
        fs::create_dir_all(root_a.path.join("src")).unwrap();
        fs::create_dir_all(root_b.path.join("src")).unwrap();
        fs::create_dir_all(root_a.path.join("workers/target-mcp")).unwrap();

        let sentinel = "UNIQUE_SOURCE_TEXT_SENTINEL_DO_NOT_STORE";
        fs::write(
            root_a.path.join("src/lib.rs"),
            format!("pub fn alpha() {{ /* {sentinel} */ }}\n"),
        )
        .unwrap();
        fs::write(
            root_a.path.join("workers/target-mcp/Program.cs"),
            "public class Program {}\n",
        )
        .unwrap();
        fs::write(root_a.path.join("src/README.md"), "# docs\n").unwrap();
        fs::write(root_b.path.join("src/lib.rs"), "pub fn beta() {}\n").unwrap();

        let db_path = root_a.path.join("graph.sqlite");
        let rep = index(&root_a.path, &db_path, "rev-a").expect("index root A");
        assert_eq!(rep.total_symbols, 2);
        assert_eq!(rep.unsupported_files, 1);

        // Fail closed when mixing a different root into the same DB.
        assert!(index(&root_b.path, &db_path, "rev-b").is_err());

        // Verify source text sentinel is never persisted in SQLite.
        let raw_db = fs::read(&db_path).unwrap();
        assert!(!String::from_utf8_lossy(&raw_db).contains(sentinel));
    }

    #[test]
    fn large_scale_1000_functions_300_controls_incremental_vs_clean_rebuild() {
        let workspace = TempDirGuard::new("scale");
        let root = workspace.path.join("repo");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("fixtures/tauri/src")).unwrap();

        // Generate 20 Rust files * 55 functions = 1,100 functions.
        for f_idx in 0..20 {
            let mut f = File::create(root.join(format!("src/mod_{f_idx:02}.rs"))).unwrap();
            for fn_idx in 0..55 {
                writeln!(
                    f,
                    "pub fn synth_fn_{f_idx}_{fn_idx}() {{ helper_call_{fn_idx}(); }}"
                )
                .unwrap();
            }
        }

        // Generate 10 TSX files * 32 controls = 320 controls + 10 TSX functions.
        for t_idx in 0..10 {
            let mut f =
                File::create(root.join(format!("fixtures/tauri/src/View_{t_idx:02}.tsx"))).unwrap();
            writeln!(f, "export function View{t_idx}() {{").unwrap();
            writeln!(f, "  const go = () => invokeTauri('ipc_login');").unwrap();
            writeln!(f, "  return (<div>").unwrap();
            for c_idx in 0..32 {
                writeln!(
                    f,
                    "    <button data-testid=\"btn-{t_idx}-{c_idx}\" onClick={{go}}>Go</button>"
                )
                .unwrap();
            }
            writeln!(f, "  </div>);").unwrap();
            writeln!(f, "}}").unwrap();
        }

        let db_inc = workspace.path.join("inc.sqlite");
        let r1 = index(&root, &db_inc, "rev-1").expect("initial index");
        assert!(r1.total_symbols >= 1_000, "symbols={}", r1.total_symbols);
        assert!(r1.total_controls >= 300, "controls={}", r1.total_controls);
        assert_eq!(r1.cache_hits, 0);

        // Unchanged re-index must hit cache for every file.
        let r_cached = index(&root, &db_inc, "rev-1b").expect("cached index");
        assert_eq!(r_cached.cache_hits, r1.total_files);
        assert_eq!(r_cached.files_indexed, 0);

        // Edit 1 Rust file, rename 1 Rust file, delete 1 TSX file.
        fs::write(
            root.join("src/mod_00.rs"),
            "pub fn edited_fn_only() { new_target(); }\n",
        )
        .unwrap();
        fs::rename(
            root.join("src/mod_01.rs"),
            root.join("src/mod_01_renamed.rs"),
        )
        .unwrap();
        fs::remove_file(root.join("fixtures/tauri/src/View_09.tsx")).unwrap();

        let r2 = index(&root, &db_inc, "rev-2").expect("incremental update");
        assert!(r2.cache_hits > 0);
        assert_eq!(r2.files_deleted, 2); // mod_01.rs (renamed) + View_09.tsx (deleted)

        // Clean rebuild into fresh DB must match incremental DB deterministically.
        let db_clean = workspace.path.join("clean.sqlite");
        let r_clean = index(&root, &db_clean, "rev-2").expect("clean rebuild");
        assert_eq!(r2.total_files, r_clean.total_files);
        assert_eq!(r2.total_symbols, r_clean.total_symbols);
        assert_eq!(r2.total_controls, r_clean.total_controls);
        assert_eq!(r2.total_edges, r_clean.total_edges);

        let dump_snapshot = |path: &Path| {
            let db = Connection::open(path).unwrap();
            [
                "SELECT json_array(rel_path, component_id, language, content_sha256, byte_len, status, last_revision) FROM files ORDER BY 1",
                "SELECT json_array(rel_path, component_id, name, kind, start_line, end_line, content_sha256, provenance, confidence, revision) FROM symbols ORDER BY 1",
                "SELECT json_array(rel_path, component_id, test_id, tag_name, start_line, end_line, provenance, confidence, revision) FROM controls ORDER BY 1",
                "SELECT json_array(rel_path, from_symbol, to_target, edge_kind, start_line, end_line, provenance, resolution_status, revision) FROM edges ORDER BY 1",
                "SELECT json_array(rel_path, component_id, unknown_kind, detail, start_line, end_line, provenance, revision) FROM unknowns ORDER BY 1",
                "SELECT json_array(entity_type, rel_path, component_id, name, detail) FROM graph_fts ORDER BY 1",
            ].map(|sql| {
                db.prepare(sql).unwrap()
                    .query_map([], |row| row.get::<_, String>(0)).unwrap()
                    .collect::<Result<Vec<_>, _>>().unwrap()
            })
        };
        assert_eq!(dump_snapshot(&db_inc), dump_snapshot(&db_clean));
    }

    #[test]
    fn s13_fts5_impact_migration_and_js_ts_compact_graph() {
        let workspace = TempDirGuard::new("s13_compact");
        let root = workspace.path.join("repo");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("fixtures/web/src")).unwrap();
        fs::create_dir_all(root.join("workers/target-mcp")).unwrap();

        fs::write(
            root.join("src/api.ts"),
            "export function fetchUser(id: string): string { return id; }\n",
        )
        .unwrap();
        fs::write(
            root.join("src/helper.js"),
            "import { fetchUser } from './api';\nexport function loadProfile() { return fetchUser('1'); }\n",
        )
        .unwrap();
        fs::write(
            root.join("fixtures/web/src/Panel.tsx"),
            "import { loadProfile } from '../../../src/helper';\nexport function Panel() { const x = () => invokeTauri(dynCmd); return <button data-testid=\"panel-save\">Save</button>; }\n",
        )
        .unwrap();
        fs::write(
            root.join("src/broken.ts"),
            "export function broken( { return 1; }\n",
        )
        .unwrap();
        fs::write(root.join("src/notes.md"), "# ignored text\n").unwrap();
        fs::write(
            root.join("workers/target-mcp/Driver.cs"),
            "using System;\npublic class Driver { public void Run() { Check(); } }\n",
        )
        .unwrap();
        fs::write(
            root.join("src/check.py"),
            "import os\ndef run_check():\n    os.getpid()\n",
        )
        .unwrap();

        let db_path = workspace.path.join("s13.sqlite");
        let canonical_root = fs::canonicalize(&root).unwrap();
        {
            let v1 = Connection::open(&db_path).unwrap();
            v1.execute_batch(
                "CREATE TABLE index_metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE TABLE files (rel_path TEXT PRIMARY KEY, component_id TEXT NOT NULL, language TEXT NOT NULL, content_sha256 TEXT NOT NULL, byte_len INTEGER NOT NULL, status TEXT NOT NULL, parser_context TEXT NOT NULL, build_context TEXT NOT NULL, last_revision TEXT NOT NULL);
                 CREATE TABLE symbols (id INTEGER PRIMARY KEY);
                 CREATE TABLE controls (id INTEGER PRIMARY KEY);
                 CREATE TABLE edges (id INTEGER PRIMARY KEY);",
            )
            .unwrap();
            set_meta(&v1, "schema_version", "1").unwrap();
            set_meta(&v1, "root_canonical", &canonical_root.to_string_lossy()).unwrap();
        }

        let r1 = index(&root, &db_path, "rev-1").expect("migrate and index");
        assert!(r1.context_invalidated);
        assert_eq!(r1.parse_error_files, 1);
        assert_eq!(r1.unsupported_files, 1);
        assert!(r1.total_symbols >= 3);
        assert!(r1.total_controls >= 1);
        assert!(r1.total_edges >= 3);

        let fts = query_fts(&db_path, "fetchUser", 10).expect("fts query");
        assert!(
            fts.hits
                .iter()
                .any(|h| h.name == "fetchUser" && h.entity_type == "symbol")
        );
        let cs_fts = query_fts(&db_path, "Driver", 10).expect("fts csharp");
        assert!(
            cs_fts
                .hits
                .iter()
                .any(|h| h.name == "Driver" && h.entity_type == "symbol")
        );
        let py_fts = query_fts(&db_path, "run_check", 10).expect("fts python");
        assert!(
            py_fts
                .hits
                .iter()
                .any(|h| h.name == "run_check" && h.entity_type == "symbol")
        );
        let ctrl_fts = query_fts(&db_path, "panel-save", 10).expect("fts control");
        assert!(
            ctrl_fts
                .hits
                .iter()
                .any(|h| h.name == "panel-save" && h.entity_type == "control")
        );
        let inj = query_fts(&db_path, "fetchUser\"; DROP TABLE files; --", 10).expect("sanitized");
        assert!(inj.hits.is_empty());
        assert!(
            !query_fts(&db_path, "fetchUser", 10)
                .expect("files intact")
                .hits
                .is_empty()
        );

        let impact = impact_from_paths(&db_path, &["src/api.ts".to_string()], 2).expect("impact");
        assert!(
            impact
                .impacted_files
                .iter()
                .any(|f| f.rel_path == "src/helper.js" && f.hop == 1)
        );
        assert!(
            impact
                .impacted_files
                .iter()
                .any(|f| f.rel_path == "fixtures/web/src/Panel.tsx" && f.hop == 2)
        );
        assert!(
            impact
                .impacted_controls
                .iter()
                .any(|c| c.test_id == "panel-save")
        );
        assert!(
            impact
                .impacted_edges
                .iter()
                .all(|e| !e.provenance.is_empty() && !e.resolution_status.is_empty())
        );
        assert!(
            impact
                .unknowns
                .iter()
                .any(|u| u.unknown_kind == "dynamic_ipc_target")
        );

        let unk_impact = impact_from_paths(
            &db_path,
            &["src/broken.ts".to_string(), "src/notes.md".to_string()],
            1,
        )
        .expect("unknowns impact");
        assert!(
            unk_impact
                .unknowns
                .iter()
                .any(|u| u.unknown_kind == "parse_error")
        );
        assert!(
            unk_impact
                .unknowns
                .iter()
                .any(|u| u.unknown_kind == "unsupported_language")
        );
        assert!(impact_from_paths(&db_path, &["../escape.ts".to_string()], 1).is_err());
        assert!(impact_from_paths(&db_path, &["src/api.ts".to_string()], 0).is_err());

        fs::write(
            root.join("src/api.ts"),
            "export function fetchUserV2(id: string) { return id; }\n",
        )
        .unwrap();
        fs::rename(root.join("src/helper.js"), root.join("src/helper_v2.js")).unwrap();
        fs::remove_file(root.join("src/broken.ts")).unwrap();

        let r2 = index(&root, &db_path, "rev-2").expect("incremental update");
        let db_clean = workspace.path.join("clean.sqlite");
        let r_clean = index(&root, &db_clean, "rev-2").expect("clean rebuild");
        assert_eq!(r2.total_files, r_clean.total_files);
        assert_eq!(r2.total_symbols, r_clean.total_symbols);
        assert_eq!(r2.total_edges, r_clean.total_edges);
        let fts_old = query_fts(&db_path, "broken", 10).expect("deleted broken gone");
        assert!(fts_old.hits.is_empty());
    }

    #[test]
    fn s13_local_benchmark_timing_and_db_bytes() {
        let workspace = TempDirGuard::new("s13_bench");
        let root = workspace.path.join("repo");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("fixtures/tauri/src")).unwrap();

        for f_idx in 0..20 {
            let mut f = File::create(root.join(format!("src/mod_{f_idx:02}.rs"))).unwrap();
            for fn_idx in 0..55 {
                writeln!(
                    f,
                    "pub fn bench_fn_{f_idx}_{fn_idx}() {{ bench_helper_{fn_idx}(); }}"
                )
                .unwrap();
            }
        }
        for t_idx in 0..10 {
            let mut f =
                File::create(root.join(format!("fixtures/tauri/src/View_{t_idx:02}.tsx"))).unwrap();
            writeln!(f, "export function View{t_idx}() {{").unwrap();
            writeln!(f, "  const go = () => invokeTauri('ipc_login');").unwrap();
            writeln!(f, "  return (<div>").unwrap();
            for c_idx in 0..32 {
                writeln!(
                    f,
                    "    <button data-testid=\"btn-{t_idx}-{c_idx}\" onClick={{go}}>Go</button>"
                )
                .unwrap();
            }
            writeln!(f, "  </div>);").unwrap();
            writeln!(f, "}}").unwrap();
        }

        let db = workspace.path.join("bench.sqlite");
        let t0 = std::time::Instant::now();
        let cold = index(&root, &db, "bench-1").expect("cold bench");
        let cold_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = std::time::Instant::now();
        let warm = index(&root, &db, "bench-2").expect("warm bench");
        let warm_ms = t1.elapsed().as_secs_f64() * 1000.0;

        let t2 = std::time::Instant::now();
        let fts = query_fts(&db, "bench_fn_10_25", 20).expect("fts bench");
        let fts_ms = t2.elapsed().as_secs_f64() * 1000.0;

        let t3 = std::time::Instant::now();
        let imp = impact_from_paths(&db, &["src/mod_00.rs".to_string()], 2).expect("impact bench");
        let imp_ms = t3.elapsed().as_secs_f64() * 1000.0;

        let db_bytes = fs::metadata(&db).unwrap().len();
        println!(
            "S13_BENCH_SYNTH: files={} symbols={} controls={} edges={} cold_ms={:.2} warm_ms={:.2} fts_ms={:.2} (hits={}) impact_ms={:.2} (files={}) db_bytes={}",
            cold.total_files,
            cold.total_symbols,
            cold.total_controls,
            cold.total_edges,
            cold_ms,
            warm_ms,
            fts_ms,
            fts.hits.len(),
            imp_ms,
            imp.impacted_files.len(),
            db_bytes
        );
        assert_eq!(warm.cache_hits, cold.total_files);
        assert!(!fts.hits.is_empty());

        let tauri_fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/tauri");
        if tauri_fixture.is_dir() {
            let tauri_db = workspace.path.join("tauri_bench.sqlite");
            let tt0 = std::time::Instant::now();
            let tc = index(&tauri_fixture, &tauri_db, "tauri-1").expect("tauri cold");
            let tc_ms = tt0.elapsed().as_secs_f64() * 1000.0;
            let tt1 = std::time::Instant::now();
            let tw = index(&tauri_fixture, &tauri_db, "tauri-2").expect("tauri warm");
            let tw_ms = tt1.elapsed().as_secs_f64() * 1000.0;
            let tauri_bytes = fs::metadata(&tauri_db).unwrap().len();
            println!(
                "S13_BENCH_TAURI: files={} symbols={} controls={} edges={} cold_ms={:.2} warm_ms={:.2} (hits={}) db_bytes={}",
                tc.total_files,
                tc.total_symbols,
                tc.total_controls,
                tc.total_edges,
                tc_ms,
                tw_ms,
                tw.cache_hits,
                tauri_bytes
            );
        }
    }
}
