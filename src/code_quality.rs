use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::{Language as TsLanguage, Node, Parser};

/// Maximum input size in bytes accepted by `analyze_source`.
pub const MAX_SOURCE_BYTES: usize = 512 * 1024;
/// Maximum AST nodes visited before bounding traversal.
pub const MAX_AST_NODES: usize = 100_000;
/// Maximum AST recursion depth before bounding traversal.
pub const MAX_NESTING_DEPTH: usize = 128;
/// Maximum number of functions recorded in a single report.
pub const MAX_FUNCTIONS: usize = 2_000;
/// Maximum number of parse problems recorded in a single report.
pub const MAX_PARSE_PROBLEMS: usize = 100;
/// Maximum number of body tokens hashed for a single function fingerprint.
pub const MAX_BODY_TOKENS: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    Rust,
    JavaScript,
    TypeScript,
    Tsx,
    CSharp,
    Python,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    Public,
    Private,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FunctionReport {
    pub name: String,
    pub kind: String,
    pub start_line: usize,
    pub end_line: usize,
    pub line_count: usize,
    pub start_byte: usize,
    pub end_byte: usize,
    pub visibility: Visibility,
    pub cyclomatic_complexity: usize,
    pub body_fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DuplicateBodyGroup {
    pub body_fingerprint: String,
    pub functions: Vec<DuplicateFunctionRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DuplicateFunctionRef {
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnreferencedPrivateHypothesis {
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
    pub confidence: String,
    pub uncertainty_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParseProblem {
    pub kind: String,
    pub start_line: usize,
    pub end_line: usize,
    pub start_column: usize,
    pub end_column: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QualityReport {
    pub path: String,
    pub language: Language,
    pub total_lines: usize,
    pub source_bytes: usize,
    pub visited_nodes: usize,
    pub truncated: bool,
    pub limit_notes: Vec<String>,
    pub unsupported_notes: Vec<String>,
    pub has_parse_errors: bool,
    pub parse_problems: Vec<ParseProblem>,
    pub functions: Vec<FunctionReport>,
    pub duplicate_body_groups: Vec<DuplicateBodyGroup>,
    pub unreferenced_private_hypotheses: Vec<UnreferencedPrivateHypothesis>,
    pub unreferenced_evidence_omitted_reason: Option<String>,
}

/// Parses a source file into a tree-sitter syntax tree using the inferred language.
pub(crate) fn parse_tree(path: &str, source: &str) -> Result<tree_sitter::Tree, String> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(format!(
            "source exceeds MAX_SOURCE_BYTES ({} > {})",
            source.len(),
            MAX_SOURCE_BYTES
        ));
    }
    let language = infer_language(path)?;
    let (ts_language, _) = ts_language_for(language);
    let mut parser = Parser::new();
    parser
        .set_language(&ts_language)
        .map_err(|err| format!("failed to configure tree-sitter language: {err}"))?;
    parser
        .parse(source, None)
        .ok_or_else(|| "tree-sitter returned no syntax tree".to_string())
}

/// Analyzes a single source file using bounded tree-sitter parsing and AST inspection.
pub fn analyze_source(path: &str, source: &str) -> Result<QualityReport, String> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(format!(
            "source exceeds MAX_SOURCE_BYTES ({} > {})",
            source.len(),
            MAX_SOURCE_BYTES
        ));
    }

    let language = infer_language(path)?;
    let (ts_language, unsupported_notes) = ts_language_for(language);

    let mut parser = Parser::new();
    parser
        .set_language(&ts_language)
        .map_err(|err| format!("failed to configure tree-sitter language: {err}"))?;

    let tree = parser
        .parse(source, None)
        .ok_or_else(|| "tree-sitter returned no syntax tree".to_string())?;

    let root = tree.root_node();
    let total_lines = count_lines(source);

    let mut ctx = TraversalContext {
        language,
        source,
        visited_nodes: 0,
        truncated: false,
        limit_notes: BTreeSet::new(),
        parse_problems: Vec::new(),
        functions: Vec::new(),
        all_identifier_counts: BTreeMap::new(),
        private_candidates: Vec::new(),
    };

    ctx.walk(root, 0, None);

    let has_parse_errors = root.has_error() || !ctx.parse_problems.is_empty();
    let duplicate_body_groups = build_duplicate_groups(&ctx.functions);

    let (unreferenced_private_hypotheses, unreferenced_evidence_omitted_reason) = if ctx.truncated
        || has_parse_errors
    {
        let reason = if ctx.truncated {
            "omitted unreferenced private function hypotheses because AST traversal hit bounds"
                .to_string()
        } else {
            "omitted unreferenced private function hypotheses because parse errors prevent reliable reference evidence".to_string()
        };
        (Vec::new(), Some(reason))
    } else {
        (build_unreferenced_hypotheses(&ctx), None)
    };

    Ok(QualityReport {
        path: path.to_string(),
        language,
        total_lines,
        source_bytes: source.len(),
        visited_nodes: ctx.visited_nodes,
        truncated: ctx.truncated,
        limit_notes: ctx.limit_notes.into_iter().collect(),
        unsupported_notes,
        has_parse_errors,
        parse_problems: ctx.parse_problems,
        functions: ctx.functions,
        duplicate_body_groups,
        unreferenced_private_hypotheses,
        unreferenced_evidence_omitted_reason,
    })
}

fn infer_language(path: &str) -> Result<Language, String> {
    let ext = path
        .rsplit('.')
        .next()
        .filter(|_| path.contains('.'))
        .map(|s| s.to_ascii_lowercase());

    match ext.as_deref() {
        Some("rs") => Ok(Language::Rust),
        Some("js") => Ok(Language::JavaScript),
        Some("ts") => Ok(Language::TypeScript),
        Some("tsx") => Ok(Language::Tsx),
        Some("cs") => Ok(Language::CSharp),
        Some("py") => Ok(Language::Python),
        _ => Err(format!("unsupported file extension for path: {path}")),
    }
}

fn ts_language_for(language: Language) -> (TsLanguage, Vec<String>) {
    match language {
        Language::Rust => (tree_sitter_rust::LANGUAGE.into(), Vec::new()),
        Language::JavaScript => (
            tree_sitter_typescript::LANGUAGE_TSX.into(),
            vec!["JavaScript parsed using tree-sitter-typescript TSX grammar".to_string()],
        ),
        Language::TypeScript => (
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Vec::new(),
        ),
        Language::Tsx => (tree_sitter_typescript::LANGUAGE_TSX.into(), Vec::new()),
        Language::CSharp => (tree_sitter_c_sharp::LANGUAGE.into(), Vec::new()),
        Language::Python => (tree_sitter_python::LANGUAGE.into(), Vec::new()),
    }
}

fn count_lines(source: &str) -> usize {
    if source.is_empty() {
        return 0;
    }
    let newlines = source.as_bytes().iter().filter(|&&b| b == b'\n').count();
    if source.ends_with('\n') {
        newlines
    } else {
        newlines + 1
    }
}

struct PrivateCandidate {
    name: String,
    start_line: usize,
    end_line: usize,
    definition_name_byte_range: (usize, usize),
}

struct TraversalContext<'a> {
    language: Language,
    source: &'a str,
    visited_nodes: usize,
    truncated: bool,
    limit_notes: BTreeSet<String>,
    parse_problems: Vec<ParseProblem>,
    functions: Vec<FunctionReport>,
    all_identifier_counts: BTreeMap<String, usize>,
    private_candidates: Vec<PrivateCandidate>,
}

impl<'a> TraversalContext<'a> {
    fn record_limit(&mut self, note: &str) {
        self.truncated = true;
        self.limit_notes.insert(note.to_string());
    }

    fn walk(&mut self, node: Node<'a>, depth: usize, parent: Option<Node<'a>>) {
        if self.visited_nodes >= MAX_AST_NODES {
            self.record_limit("MAX_AST_NODES reached");
            return;
        }
        if depth > MAX_NESTING_DEPTH {
            self.record_limit("MAX_NESTING_DEPTH reached");
            return;
        }
        self.visited_nodes += 1;

        if (node.is_error() || node.is_missing()) && self.parse_problems.len() < MAX_PARSE_PROBLEMS
        {
            let start = node.start_position();
            let end = node.end_position();
            self.parse_problems.push(ParseProblem {
                kind: if node.is_missing() {
                    format!("missing:{}", node.kind())
                } else {
                    "syntax_error".to_string()
                },
                start_line: start.row + 1,
                end_line: end.row + 1,
                start_column: start.column + 1,
                end_column: end.column + 1,
            });
            if self.parse_problems.len() >= MAX_PARSE_PROBLEMS {
                self.record_limit("MAX_PARSE_PROBLEMS reached");
            }
        }

        if is_identifier_node(self.language, node.kind())
            && let Some(text) = node_text(node, self.source)
        {
            *self
                .all_identifier_counts
                .entry(text.to_string())
                .or_insert(0) += 1;
        }

        if is_function_node(self.language, node.kind()) {
            if self.functions.len() >= MAX_FUNCTIONS {
                self.record_limit("MAX_FUNCTIONS reached");
            } else {
                self.extract_function(node, parent);
            }
        }

        let count = node.child_count();
        for i in 0..count {
            if let Some(child) = node.child(i) {
                self.walk(child, depth + 1, Some(node));
            }
        }
    }

    fn extract_function(&mut self, node: Node<'a>, parent: Option<Node<'a>>) {
        let name_node = function_name_node(node);
        let name = name_node
            .and_then(|n| node_text(n, self.source))
            .map(|s| s.to_string())
            .unwrap_or_else(|| "<anonymous>".to_string());

        let start_line = node.start_position().row + 1;
        let end_line = node.end_position().row + 1;
        let line_count = end_line.saturating_sub(start_line) + 1;
        let visibility = infer_visibility(self.language, node, parent, &name, self.source);

        let body_node = function_body_node(node).unwrap_or(node);
        let (cyclomatic_complexity, body_truncated) =
            compute_cyclomatic_complexity(self.language, body_node, self.source);
        if body_truncated {
            self.record_limit("MAX_NESTING_DEPTH reached during complexity analysis");
        }

        let (body_fingerprint, fp_truncated) =
            compute_body_fingerprint(self.language, body_node, self.source);
        if fp_truncated {
            self.record_limit("MAX_BODY_TOKENS or MAX_NESTING_DEPTH reached during fingerprinting");
        }

        if visibility == Visibility::Private
            && name != "<anonymous>"
            && let Some(nn) = name_node
        {
            self.private_candidates.push(PrivateCandidate {
                name: name.clone(),
                start_line,
                end_line,
                definition_name_byte_range: (nn.start_byte(), nn.end_byte()),
            });
        }

        self.functions.push(FunctionReport {
            name,
            kind: node.kind().to_string(),
            start_line,
            end_line,
            line_count,
            start_byte: node.start_byte(),
            end_byte: node.end_byte(),
            visibility,
            cyclomatic_complexity,
            body_fingerprint,
        });
    }
}

fn node_text<'a>(node: Node<'a>, source: &'a str) -> Option<&'a str> {
    node.utf8_text(source.as_bytes()).ok()
}

fn is_identifier_node(language: Language, kind: &str) -> bool {
    match language {
        Language::Rust => matches!(kind, "identifier" | "field_identifier"),
        Language::JavaScript | Language::TypeScript | Language::Tsx => {
            matches!(kind, "identifier" | "property_identifier")
        }
        Language::CSharp => kind == "identifier",
        Language::Python => kind == "identifier",
    }
}

fn is_function_node(language: Language, kind: &str) -> bool {
    match language {
        Language::Rust => matches!(kind, "function_item" | "closure_expression"),
        Language::JavaScript | Language::TypeScript | Language::Tsx => matches!(
            kind,
            "function_declaration"
                | "function_expression"
                | "arrow_function"
                | "method_definition"
                | "generator_function_declaration"
        ),
        Language::CSharp => matches!(
            kind,
            "method_declaration" | "local_function_statement" | "constructor_declaration"
        ),
        Language::Python => matches!(kind, "function_definition" | "lambda"),
    }
}

fn function_name_node(node: Node<'_>) -> Option<Node<'_>> {
    node.child_by_field_name("name")
}

fn function_body_node(node: Node<'_>) -> Option<Node<'_>> {
    node.child_by_field_name("body")
}

fn infer_visibility(
    language: Language,
    node: Node<'_>,
    parent: Option<Node<'_>>,
    name: &str,
    source: &str,
) -> Visibility {
    match language {
        Language::Rust => {
            if node.kind() == "closure_expression" {
                return Visibility::Private;
            }
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i)
                    && child.kind() == "visibility_modifier"
                {
                    return Visibility::Public;
                }
            }
            Visibility::Private
        }
        Language::JavaScript | Language::TypeScript | Language::Tsx => {
            if let Some(p) = parent
                && p.kind() == "export_statement"
            {
                return Visibility::Public;
            }
            if node.kind() == "method_definition" {
                for i in 0..node.child_count() {
                    if let Some(child) = node.child(i)
                        && child.kind() == "accessibility_modifier"
                        && let Some(txt) = node_text(child, source)
                    {
                        return match txt.trim() {
                            "private" => Visibility::Private,
                            "public" | "protected" => Visibility::Public,
                            _ => Visibility::Unknown,
                        };
                    }
                }
                return Visibility::Unknown;
            }
            if node.kind() == "function_declaration"
                && parent.is_some_and(|p| p.kind() == "program")
            {
                return Visibility::Private;
            }
            Visibility::Unknown
        }
        Language::CSharp => {
            let mut saw_modifier = false;
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i)
                    && child.kind() == "modifier"
                    && let Some(txt) = node_text(child, source)
                {
                    saw_modifier = true;
                    match txt.trim() {
                        "public" | "internal" | "protected" => return Visibility::Public,
                        "private" => return Visibility::Private,
                        _ => {}
                    }
                }
            }
            if saw_modifier
                || node.kind() == "method_declaration"
                || node.kind() == "local_function_statement"
            {
                Visibility::Private
            } else {
                Visibility::Unknown
            }
        }
        Language::Python => {
            if node.kind() == "lambda" {
                return Visibility::Private;
            }
            if name.starts_with("__") && name.ends_with("__") {
                Visibility::Public
            } else if name.starts_with('_') {
                Visibility::Private
            } else {
                Visibility::Public
            }
        }
    }
}

fn compute_cyclomatic_complexity(
    language: Language,
    body: Node<'_>,
    source: &str,
) -> (usize, bool) {
    let mut decisions = 0usize;
    let mut truncated = false;
    let mut stack = Vec::with_capacity(64);

    for i in (0..body.child_count()).rev() {
        if let Some(child) = body.child(i) {
            stack.push((child, 1usize));
        }
    }

    while let Some((node, depth)) = stack.pop() {
        if depth > MAX_NESTING_DEPTH {
            truncated = true;
            continue;
        }
        if is_function_node(language, node.kind()) {
            continue;
        }

        if is_decision_node(language, node, source) {
            decisions += 1;
        }

        for i in (0..node.child_count()).rev() {
            if let Some(child) = node.child(i) {
                stack.push((child, depth + 1));
            }
        }
    }

    (1 + decisions, truncated)
}

fn is_decision_node(language: Language, node: Node<'_>, source: &str) -> bool {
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

    if language == Language::Python && kind == "boolean_operator" {
        return true;
    }

    false
}

fn compute_body_fingerprint(language: Language, body: Node<'_>, source: &str) -> (String, bool) {
    let mut hasher = Sha256::new();
    let mut token_count = 0usize;
    let mut truncated = false;
    let mut stack = vec![(body, 0usize)];

    while let Some((node, depth)) = stack.pop() {
        if depth > MAX_NESTING_DEPTH {
            truncated = true;
            continue;
        }
        if is_comment_node(language, node.kind()) {
            continue;
        }
        if node.child_count() == 0 {
            if let Some(txt) = node_text(node, source) {
                let trimmed = txt.trim();
                if !trimmed.is_empty() {
                    if token_count >= MAX_BODY_TOKENS {
                        truncated = true;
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
        return (String::new(), truncated);
    }

    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    (hex, truncated)
}

fn is_comment_node(_language: Language, kind: &str) -> bool {
    matches!(kind, "line_comment" | "block_comment" | "comment")
}

fn build_duplicate_groups(functions: &[FunctionReport]) -> Vec<DuplicateBodyGroup> {
    let mut by_fp: BTreeMap<&str, Vec<DuplicateFunctionRef>> = BTreeMap::new();
    for f in functions {
        if f.body_fingerprint.is_empty() || f.line_count < 2 {
            continue;
        }
        by_fp
            .entry(f.body_fingerprint.as_str())
            .or_default()
            .push(DuplicateFunctionRef {
                name: f.name.clone(),
                start_line: f.start_line,
                end_line: f.end_line,
            });
    }

    by_fp
        .into_iter()
        .filter(|(_, refs)| refs.len() >= 2)
        .map(|(fp, refs)| DuplicateBodyGroup {
            body_fingerprint: fp.to_string(),
            functions: refs,
        })
        .collect()
}

fn build_unreferenced_hypotheses(ctx: &TraversalContext<'_>) -> Vec<UnreferencedPrivateHypothesis> {
    let mut out = Vec::new();
    for cand in &ctx.private_candidates {
        let _ = cand.definition_name_byte_range;
        let count = ctx
            .all_identifier_counts
            .get(&cand.name)
            .copied()
            .unwrap_or(0);
        if count <= 1 {
            out.push(UnreferencedPrivateHypothesis {
                name: cand.name.clone(),
                start_line: cand.start_line,
                end_line: cand.end_line,
                confidence: "low".to_string(),
                uncertainty_note: "Single-file syntactic check only: identifier appears once (at definition); may still be referenced via macros, reflection, decorators, tests, or other modules".to_string(),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_seeded_defects_complexity_duplicates_and_unreferenced_private() {
        let rust_src = r#"
pub fn active_entry(x: i32) -> i32 {
    if x > 0 && x < 10 {
        for i in 0..x {
            if i == 2 {
                return i;
            }
        }
        x
    } else {
        0
    }
}

fn unused_helper_a(v: i32) -> i32 {
    // comment ignored by fingerprint
    let y = v + 1;
    y * 2
}

fn unused_helper_b(v: i32) -> i32 {
    let y = v + 1;
    y * 2
}
"#;

        let report = analyze_source("synthetic/sample.rs", rust_src).expect("should analyze");
        assert_eq!(report.language, Language::Rust);
        assert!(!report.has_parse_errors);
        assert!(!report.truncated);
        assert_eq!(report.functions.len(), 3);

        let entry = &report.functions[0];
        assert_eq!(entry.name, "active_entry");
        assert_eq!(entry.visibility, Visibility::Public);
        assert!(entry.cyclomatic_complexity >= 4);

        assert_eq!(report.duplicate_body_groups.len(), 1);
        assert_eq!(report.duplicate_body_groups[0].functions.len(), 2);

        let unref_names: Vec<&str> = report
            .unreferenced_private_hypotheses
            .iter()
            .map(|h| h.name.as_str())
            .collect();
        assert_eq!(unref_names, vec!["unused_helper_a", "unused_helper_b"]);
        assert!(
            report.unreferenced_private_hypotheses[0]
                .uncertainty_note
                .contains("Single-file syntactic check only")
        );

        let json_a = serde_json::to_string(&report).expect("serialize");
        let json_b = serde_json::to_string(
            &analyze_source("synthetic/sample.rs", rust_src).expect("re-analyze"),
        )
        .expect("serialize");
        assert_eq!(json_a, json_b);
    }

    #[test]
    fn enforces_parse_limits_and_reports_parse_problems() {
        let oversized = "a".repeat(MAX_SOURCE_BYTES + 1);
        let err =
            analyze_source("synthetic/big.py", &oversized).expect_err("must reject oversized");
        assert!(err.contains("MAX_SOURCE_BYTES"));

        let unsupported = analyze_source("synthetic/readme.txt", "hello");
        assert!(unsupported.is_err());

        let broken_ts = "export function broken(x: number { if (x > 1) { return x; }";
        let broken_report = analyze_source("synthetic/broken.ts", broken_ts)
            .expect("partial report on syntax error");
        assert!(broken_report.has_parse_errors);
        assert!(!broken_report.parse_problems.is_empty());
        assert!(broken_report.unreferenced_private_hypotheses.is_empty());
        assert!(broken_report.unreferenced_evidence_omitted_reason.is_some());

        let deep_py = format!(
            "def deep():\n    return {}1{}",
            "(".repeat(150),
            ")".repeat(150)
        );
        let deep_report = analyze_source("synthetic/deep.py", &deep_py).expect("bounded report");
        assert!(deep_report.truncated);
        assert!(!deep_report.limit_notes.is_empty());
        assert!(deep_report.unreferenced_evidence_omitted_reason.is_some());
    }
}
