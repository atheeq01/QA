use super::{GraphNode, NodeKind, Provenance, Snapshot, digest};
use crate::gitops::{
    func_diff::{self, BlobReadOutcome},
    types::GitOid,
};
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};
use tree_sitter::{Node, Parser};

const FILE_LIMIT: usize = 160;
const SOURCE_LIMIT: usize = 12 * 1024 * 1024;
const NODE_LIMIT: usize = 15_000;

struct Fact {
    caller: String,
    path: String,
    line: usize,
    kind: NodeKind,
    label: String,
    relation: &'static str,
}

struct Call {
    caller: String,
    path: String,
    target: String,
    source: String,
    relation: &'static str,
}

pub(super) fn committed(repo: &Path, scope: &str, oid: &GitOid) -> Result<Snapshot, String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let args = ["ls-tree", "-r", "-z", "--full-tree", oid.as_str()].map(str::to_owned);
    let tree = func_diff::run_sanitized_git(repo, &args, 1024 * 1024)?;
    if tree.exit_code != Some(0) && !tree.stdout_exceeded {
        return Err("Unable to read the pinned Git tree.".into());
    }
    let mut graph = Snapshot::new(scope, oid.as_str());
    if tree.stdout_exceeded {
        graph.gap(
            None,
            "The pinned Git tree exceeded the inventory limit.",
            true,
        );
    }
    let mut files = 0;
    let mut bytes = 0;
    let mut calls = Vec::new();
    let mut facts = Vec::new();
    for raw in tree
        .stdout
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        let Some((entry, path)) = std::str::from_utf8(raw)
            .ok()
            .and_then(|row| row.split_once('\t'))
        else {
            graph.gap(None, "The Git tree contains an unsupported entry.", true);
            continue;
        };
        let path = match func_diff::normalize_repo_rel_path(path) {
            Ok(path) => path,
            Err(_) => {
                graph.gap(None, "A Git path could not be normalized safely.", true);
                continue;
            }
        };
        let (language, supported) = super::super::detect_language(&path);
        if entry.starts_with("160000 ") || entry.starts_with("120000 ") {
            graph.gap(Some(&path), "Git link content was not traversed.", true);
            continue;
        }
        if !(entry.starts_with("100644 blob ") || entry.starts_with("100755 blob ")) {
            continue;
        }
        if !supported {
            if path.ends_with(".sql") {
                graph.gap(
                    Some(&path),
                    "Database source requires a supported SQL mapping.",
                    true,
                );
            }
            continue;
        }
        if files >= FILE_LIMIT
            || bytes >= SOURCE_LIMIT
            || graph.nodes.len() >= NODE_LIMIT
            || Instant::now() >= deadline
        {
            graph.gap(
                None,
                "The committed source scan reached its resource limit.",
                true,
            );
            break;
        }
        files += 1;
        let text = match func_diff::read_git_blob_text(repo, oid, &path)? {
            BlobReadOutcome::Text(text) => text,
            BlobReadOutcome::Skipped(_) => {
                graph.gap(
                    Some(&path),
                    "The committed source blob could not be parsed within supported bounds.",
                    true,
                );
                continue;
            }
        };
        bytes += text.len();
        extract(&mut graph, &path, language, &text, &mut calls, &mut facts)?;
    }
    link_calls(&mut graph, calls);
    for fact in facts {
        add_fact(&mut graph, fact);
    }
    Ok(graph)
}

fn extract(
    graph: &mut Snapshot,
    path: &str,
    language: &str,
    text: &str,
    calls: &mut Vec<Call>,
    facts: &mut Vec<Fact>,
) -> Result<(), String> {
    use super::super::{walk_csharp_node, walk_python_node, walk_rust_node, walk_tsx_node};
    let mut parser = Parser::new();
    let (grammar, walk): (_, fn(_, _, _, _)) = match language {
        "rust" => (tree_sitter_rust::LANGUAGE.into(), walk_rust_node),
        "tsx" => (tree_sitter_typescript::LANGUAGE_TSX.into(), walk_tsx_node),
        "csharp" => (tree_sitter_c_sharp::LANGUAGE.into(), walk_csharp_node),
        "python" => (tree_sitter_python::LANGUAGE.into(), walk_python_node),
        _ => (
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            walk_tsx_node,
        ),
    };
    parser
        .set_language(&grammar)
        .map_err(|err| err.to_string())?;
    let Some(tree) = parser.parse(text.as_bytes(), None) else {
        graph.gap(
            Some(path),
            "Tree-sitter did not return a syntax tree.",
            true,
        );
        return Ok(());
    };
    let root = tree.root_node();
    let file_id = format!("file:{path}");
    insert_node(
        graph,
        &file_id,
        NodeKind::File,
        path,
        path,
        1,
        Some(digest(text.as_bytes())),
    );
    if root.has_error() {
        graph.gap(
            Some(path),
            "The committed source was only partially parsed.",
            true,
        );
    }
    if super::super::validate_syntax_tree(root).is_err() {
        graph.gap(
            Some(path),
            "The committed syntax tree exceeded the nesting limit.",
            true,
        );
        return Ok(());
    }
    let mut extracted = super::super::FileExtraction::default();
    walk(root, text.as_bytes(), None, &mut extracted);
    let mut symbols: BTreeMap<String, Vec<(String, usize, usize)>> = BTreeMap::new();
    for item in extracted.symbols {
        if graph.nodes.len() >= NODE_LIMIT {
            graph.gap(None, "The symbol inventory reached its node limit.", true);
            break;
        }
        let id = format!("symbol:{path}:{}:{}", item.start_line, item.name);
        insert_node(
            graph,
            &id,
            NodeKind::Symbol,
            &item.name,
            path,
            item.start_line,
            None,
        );
        graph.link(
            &file_id,
            &id,
            "defines",
            &format!("{path}:{}", item.start_line),
            Provenance::Observed,
            false,
        );
        symbols
            .entry(item.name)
            .or_default()
            .push((id, item.start_line, item.end_line));
    }
    let owner = |name: &str, line: usize| {
        symbols
            .get(name)
            .and_then(|matches| {
                matches
                    .iter()
                    .find(|(_, start, end)| (*start..=*end).contains(&line))
            })
            .map_or_else(|| file_id.clone(), |(id, _, _)| id.clone())
    };
    for item in extracted.controls.into_iter().take(512) {
        let relation = match (item.tag_name.as_str(), item.input_type.as_deref()) {
            ("input", Some("checkbox")) => "exposes_toggle",
            ("input", Some("password")) => "exposes_secret",
            ("input", Some("submit" | "button" | "reset")) | ("button", _) => "exposes_button",
            ("input" | "textarea", _) => "exposes_input",
            _ => "exposes_control",
        };
        if relation == "exposes_secret" {
            facts.push(Fact {
                caller: file_id.clone(),
                path: path.into(),
                line: item.start_line,
                kind: NodeKind::AuthBoundary,
                label: item.test_id.clone(),
                relation: "declares_access_control",
            });
        }
        facts.push(Fact {
            caller: file_id.clone(),
            path: path.into(),
            line: item.start_line,
            kind: NodeKind::Screen,
            label: item.test_id,
            relation,
        });
    }
    for edge in extracted.edges.into_iter().take(1_000) {
        let caller = owner(&edge.from_symbol, edge.start_line);
        match edge.edge_kind {
            "calls" | "imports" => calls.push(Call {
                caller,
                path: path.into(),
                target: edge.to_target,
                source: format!("{path}:{}", edge.start_line),
                relation: edge.edge_kind,
            }),
            "ui_route" if valid_route(&edge.to_target) => facts.push(Fact {
                caller,
                path: path.into(),
                line: edge.start_line,
                kind: NodeKind::Route,
                label: edge.to_target,
                relation: "navigates_to",
            }),
            "tauri_ipc_call" => facts.push(Fact {
                caller,
                path: path.into(),
                line: edge.start_line,
                kind: NodeKind::Api,
                label: edge.to_target,
                relation: "calls_ipc",
            }),
            _ => {}
        }
    }
    for unknown in extracted.unknowns.into_iter().take(100) {
        graph.gap(Some(path), unknown.unknown_kind, true);
    }
    collect_facts(root, text.as_bytes(), path, &file_id, graph, facts);
    Ok(())
}

fn insert_node(
    graph: &mut Snapshot,
    id: &str,
    kind: NodeKind,
    label: &str,
    path: &str,
    line: usize,
    fingerprint: Option<String>,
) {
    graph.nodes.entry(id.into()).or_insert_with(|| GraphNode {
        kind,
        label: label.into(),
        path: Some(path.into()),
        line: Some(line),
        fingerprint,
    });
}

fn link_calls(graph: &mut Snapshot, calls: Vec<Call>) {
    let mut targets: BTreeMap<String, Vec<(String, Option<String>)>> = BTreeMap::new();
    for (id, node) in &graph.nodes {
        if node.kind == NodeKind::Symbol {
            targets
                .entry(node.label.clone())
                .or_default()
                .push((id.clone(), node.path.clone()));
        }
    }
    for call in calls {
        if call.relation == "imports" {
            if !call.target.starts_with('.') {
                continue;
            }
            let mut candidates = import_paths(&call.path, &call.target)
                .into_iter()
                .map(|path| format!("file:{path}"))
                .filter(|key| graph.nodes.contains_key(key));
            match (candidates.next(), candidates.next()) {
                (Some(target), None) => graph.link(
                    &call.caller,
                    &target,
                    "imports",
                    &call.source,
                    Provenance::Inferred,
                    false,
                ),
                _ => graph.gap(
                    Some(&call.path),
                    "A relative import has no unique committed target.",
                    true,
                ),
            }
            continue;
        }
        let target = call.target.rsplit("::").next().unwrap_or(&call.target);
        let Some(candidates) = targets.get(target) else {
            if !target.contains('.') {
                graph.gap(
                    Some(&call.path),
                    "A syntactic call has no resolved local target.",
                    true,
                );
            }
            continue;
        };
        let local: Vec<_> = candidates
            .iter()
            .filter(|(_, path)| path.as_deref() == Some(&call.path))
            .collect();
        let resolved = match (local.as_slice(), candidates.as_slice()) {
            ([one], _) => Some(*one),
            ([], [one]) => Some(one),
            _ => None,
        };
        if let Some((id, _)) = resolved {
            graph.link(
                &call.caller,
                id,
                "calls",
                &call.source,
                Provenance::Inferred,
                false,
            );
        } else {
            graph.gap(
                Some(&call.path),
                "A syntactic call has ambiguous local targets.",
                true,
            );
        }
    }
}

fn import_paths(source: &str, target: &str) -> Vec<String> {
    let mut parts: Vec<&str> = source.split('/').collect();
    parts.pop();
    for part in target.split('/') {
        match part {
            "." => {}
            ".." if parts.pop().is_some() => {}
            ".." | "" => return Vec::new(),
            _ => parts.push(part),
        }
    }
    let base = parts.join("/");
    [
        "",
        ".ts",
        ".tsx",
        ".js",
        ".jsx",
        ".mts",
        "/index.ts",
        "/index.tsx",
        "/index.js",
    ]
    .into_iter()
    .map(|suffix| format!("{base}{suffix}"))
    .collect()
}

fn valid_route(path: &str) -> bool {
    path.starts_with('/')
        && !path.starts_with("//")
        && path.len() <= 160
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/:_-.{}*".contains(&byte))
}

fn call_argument(node: Node<'_>, index: usize) -> Option<Node<'_>> {
    let args = node.child_by_field_name("arguments")?;
    args.named_child(index)
}

fn literal<'a>(node: Node<'_>, bytes: &'a [u8]) -> Option<&'a str> {
    matches!(node.kind(), "string" | "string_literal")
        .then(|| super::super::unquote_js_string(super::super::node_text(node, bytes)))
        .flatten()
}

fn collect_facts(
    root: Node<'_>,
    bytes: &[u8],
    path: &str,
    file_id: &str,
    graph: &mut Snapshot,
    facts: &mut Vec<Fact>,
) {
    let start = facts.len();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if facts.len() - start >= 500 {
            graph.gap(
                Some(path),
                "Static route and test extraction reached its per-file limit.",
                true,
            );
            break;
        }
        let mut cursor = node.walk();
        stack.extend(node.named_children(&mut cursor));
        let line = node.start_position().row + 1;
        let mut record = |kind, label: &str, relation| {
            facts.push(Fact {
                caller: file_id.into(),
                path: path.into(),
                line,
                kind,
                label: label.into(),
                relation,
            })
        };
        if node.kind() == "attribute_item"
            && super::super::node_text(node, bytes).trim() == "#[test]"
            && let Some(function) = node.next_named_sibling()
            && let Some(name) = function.child_by_field_name("name")
        {
            record(
                NodeKind::TestCase,
                super::super::node_text(name, bytes),
                "declares_test",
            );
        }
        if !matches!(node.kind(), "call_expression" | "call") {
            continue;
        }
        let Some(function) = node.child_by_field_name("function") else {
            continue;
        };
        let callee = super::super::node_text(function, bytes).trim();
        let member = callee.rsplit(['.', ':']).next().unwrap_or(callee);
        let first = call_argument(node, 0).and_then(|arg| literal(arg, bytes));
        if matches!(callee, "test" | "it")
            && let Some(name) =
                first.filter(|name| name.len() <= 100 && !name.chars().any(char::is_control))
        {
            record(NodeKind::TestCase, name, "declares_test");
        }
        if matches!(
            member,
            "fetch" | "route" | "get" | "post" | "put" | "patch" | "delete"
        ) {
            if let Some(route) = first.filter(|route| valid_route(route)) {
                let kind = if member == "fetch" {
                    NodeKind::Api
                } else {
                    NodeKind::Route
                };
                let relation = if kind == NodeKind::Api && call_argument(node, 1).is_none() {
                    "reads_endpoint"
                } else {
                    "references_endpoint"
                };
                record(kind, route, relation);
                // A route with a separate callback before its handler exposes a middleware boundary.
                if kind == NodeKind::Route
                    && call_argument(node, 2).is_some()
                    && let Some(middleware) = call_argument(node, 1)
                    && middleware.kind() == "identifier"
                {
                    record(
                        NodeKind::AuthBoundary,
                        super::super::node_text(middleware, bytes),
                        "declares_middleware",
                    );
                }
            } else if matches!(member, "fetch" | "route")
                || ["router.", "app.", "server."]
                    .iter()
                    .any(|prefix| callee.starts_with(prefix))
            {
                graph.gap(
                    Some(path),
                    "An endpoint expression could not be resolved statically.",
                    true,
                );
            }
        }
        if matches!(member, "query" | "query_as" | "prepare" | "execute") {
            if let Some(operation) = first.and_then(sql_operation) {
                record(
                    NodeKind::DatabaseOperation,
                    &operation,
                    "references_database_operation",
                );
            } else if ["db.", "sqlx::"]
                .iter()
                .any(|prefix| callee.starts_with(prefix))
            {
                graph.gap(
                    Some(path),
                    "A database call has no supported literal operation mapping.",
                    true,
                );
            }
        }
    }
}

fn sql_operation(statement: &str) -> Option<String> {
    let mut tokens = statement.split_ascii_whitespace();
    let verb = tokens.next()?.to_ascii_uppercase();
    let marker = match verb.as_str() {
        "SELECT" | "DELETE" => Some("FROM"),
        "INSERT" => Some("INTO"),
        "CREATE" | "ALTER" => Some("TABLE"),
        "UPDATE" => None,
        _ => return None,
    };
    if let Some(marker) = marker {
        tokens
            .by_ref()
            .find(|token| token.eq_ignore_ascii_case(marker))?;
    }
    let table = tokens.next()?.trim_end_matches(';');
    (!table.is_empty()
        && table.len() <= 100
        && table
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.".contains(&byte)))
    .then(|| format!("{verb} {table}"))
}

fn add_fact(graph: &mut Snapshot, fact: Fact) {
    if graph.nodes.len() >= NODE_LIMIT {
        graph.gap(
            None,
            "The committed source graph reached its node limit.",
            true,
        );
        return;
    }
    let key = format!("{:?}:{}:{}:{}", fact.kind, fact.path, fact.line, fact.label);
    insert_node(
        graph,
        &key,
        fact.kind,
        &fact.label,
        &fact.path,
        fact.line,
        None,
    );
    graph.link(
        &fact.caller,
        &key,
        fact.relation,
        &format!("{}:{}", fact.path, fact.line),
        Provenance::Inferred,
        false,
    );
}
