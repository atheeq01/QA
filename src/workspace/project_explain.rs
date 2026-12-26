use super::{Project, Symbol, indexed_bytes};
use crate::run_progress::RunProgress;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use tree_sitter::{Node, Parser};

#[derive(Clone, Deserialize, Serialize)]
pub struct SourceFocus {
    pub path: String,
    pub name: String,
    pub line: Option<usize>,
}

#[derive(Serialize)]
pub struct SourceDetail {
    pub path: String,
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
    pub signature: String,
    pub excerpt: String,
    pub summary: String,
    pub behavior: Vec<Observation>,
    pub calls: Vec<Observation>,
    pub test_drafts: Vec<String>,
}

#[derive(Serialize)]
pub struct Observation {
    pub path: String,
    pub line: usize,
    pub detail: String,
}

#[derive(Serialize)]
pub struct CodeExplanation {
    pub summary: String,
    pub functions: Vec<SourceDetail>,
}

impl Project {
    pub(in crate::workspace) fn navigation_expectations(
        &self,
        goal: &str,
    ) -> Result<Vec<crate::dynamic_runner::NavigationExpectation>, String> {
        use crate::dynamic_runner::{NavigationExpectation, matches_target_control};
        let mut expectations = Vec::new();
        for surface in self
            .analysis
            .surface_list
            .iter()
            .filter(|surface| {
                surface.kind == "ui_button" && matches_target_control(goal, &surface.name)
            })
            .take(12)
        {
            let Some(file) = self.files.iter().find(|file| file.path == surface.path) else {
                continue;
            };
            if !matches!(file.language.as_str(), "tsx" | "ts_js") {
                continue;
            }
            let bytes = indexed_bytes(&self.root, file)?;
            let mut parser = Parser::new();
            parser
                .set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())
                .map_err(|error| error.to_string())?;
            let Some(tree) = parser.parse(&bytes, None) else {
                continue;
            };
            let nodes: Vec<_> = descendants(tree.root_node()).collect();
            for node in nodes.iter().filter(|node| node.kind() == "jsx_attribute") {
                let Some(opening) = node.parent() else {
                    continue;
                };
                if opening.start_position().row + 1 != surface.line {
                    continue;
                }
                let Some(route) = literal_navigation_route(*node, tree.root_node(), &bytes) else {
                    continue;
                };
                if self
                    .analysis
                    .surface_list
                    .iter()
                    .any(|entry| entry.kind == "ui_route" && entry.name == route)
                {
                    expectations.push(NavigationExpectation {
                        button: surface.name.clone(),
                        route,
                        source_path: surface.path.clone(),
                        source_line: node.start_position().row + 1,
                    });
                }
            }
        }
        Ok(expectations)
    }

    pub(crate) fn explain_conversation(
        &self,
        question: &str,
        progress: &RunProgress,
    ) -> Result<CodeExplanation, String> {
        let lower = question.to_ascii_lowercase();
        let words: Vec<_> = lower.split(|ch: char| !ch.is_alphanumeric()).collect();
        let inventory = words
            .iter()
            .any(|word| matches!(*word, "inventory" | "stock"));
        let order = words
            .iter()
            .any(|word| matches!(*word, "order" | "orders" | "buy" | "purchase"));
        let mut candidates: Vec<_> = self
            .symbols
            .iter()
            .filter(|symbol| {
                symbol.is_function()
                    && (is_conversation_path(&symbol.path)
                        || (inventory && symbol.name == "GetInventory")
                        || (order
                            && matches!(
                                symbol.name.as_str(),
                                "CreateOrder" | "OrderItemsBuilder" | "Orders"
                            )))
            })
            .collect();
        candidates.sort_by_key(|symbol| {
            let name = symbol.name.to_ascii_lowercase();
            let direct = (inventory
                && (name == "getinventory"
                    || (name.starts_with("inventory") && is_conversation_path(&symbol.path))))
                || (order && matches!(name.as_str(), "createorder" | "orderitemsbuilder"));
            let preferred = [
                "sendmessage",
                "handlesend",
                "submitmissingparams",
                "processintent",
                "process_intent",
            ]
            .contains(&name.as_str())
                || (!inventory && name == "orderitemsbuilder");
            (!direct, !preferred, symbol.path.as_str(), symbol.start_line)
        });
        let focus: Vec<_> = candidates
            .into_iter()
            .take(4)
            .map(|symbol| SourceFocus {
                path: symbol.path.clone(),
                name: symbol.name.clone(),
                line: Some(symbol.start_line),
            })
            .collect();
        if focus.is_empty() {
            return Ok(CodeExplanation {
                summary: "The source graph did not locate the chat interface.".into(),
                functions: Vec::new(),
            });
        }
        self.explain(question, &focus, progress)
    }
    pub(crate) fn explain(
        &self,
        question: &str,
        focus: &[SourceFocus],
        progress: &RunProgress,
    ) -> Result<CodeExplanation, String> {
        progress.phase("Locating functions in the selected project")?;
        let query = question.to_ascii_lowercase().replace('\\', "/");
        let terms: BTreeSet<_> = query
            .split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
            .collect();
        let button = if focus.is_empty() && (terms.contains("button") || terms.contains("buttons"))
        {
            self.analysis
                .surface_list
                .iter()
                .filter(|surface| surface.kind == "ui_button")
                .filter_map(|surface| {
                    let label = surface.name.to_ascii_lowercase();
                    let terms_matched = label
                        .split(|ch: char| !ch.is_alphanumeric())
                        .filter(|word| {
                            word.len() >= 3
                                && !matches!(*word, "the" | "this" | "how" | "button" | "with")
                                && terms.contains(word)
                        })
                        .count();
                    let filename = surface
                        .path
                        .rsplit('/')
                        .next()
                        .unwrap_or(&surface.path)
                        .to_ascii_lowercase();
                    (terms_matched != 0).then_some((
                        (
                            query.contains(&label),
                            terms_matched,
                            label
                                .split_whitespace()
                                .any(|word| terms.contains(word) && filename.contains(word)),
                        ),
                        surface,
                    ))
                })
                .max_by_key(|(score, _)| *score)
                .map(|(_, button)| button)
        } else {
            None
        };
        let mut selected = Vec::new();
        for target in focus.iter().take(3) {
            if let Some(symbol) = self
                .symbols
                .iter()
                .filter(|s| {
                    s.is_function()
                        && s.path.eq_ignore_ascii_case(&target.path)
                        && s.name == target.name
                })
                .min_by_key(|s| target.line.map_or(0, |line| line.abs_diff(s.start_line)))
            {
                selected.push(symbol);
            }
        }
        if focus.is_empty() {
            let mut candidates: Vec<_> = self
                .symbols
                .iter()
                .filter(|s| s.is_function())
                .filter_map(|s| {
                    let path = s.path.to_ascii_lowercase();
                    let filename = path.rsplit('/').next().unwrap_or(&path);
                    let exact_file = query.contains(&path) || query.contains(filename);
                    let exact_name = terms.contains(s.name.to_ascii_lowercase().as_str());
                    if exact_file || exact_name {
                        Some((3 + u8::from(exact_file) + 2 * u8::from(exact_name), s))
                    } else if let Some(button) = button.filter(|button| s.path == button.path) {
                        let name = s.name.to_ascii_lowercase();
                        let label = button.name.to_ascii_lowercase();
                        if name.starts_with("handle")
                            && label.split_whitespace().any(|word| {
                                word.len() >= 4 && terms.contains(word) && name.contains(word)
                            })
                        {
                            Some((2, s))
                        } else if (s.start_line..=s.end_line).contains(&button.line) {
                            Some((1, s))
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                })
                .collect();
            candidates.sort_by_key(|(score, s)| {
                (std::cmp::Reverse(*score), s.path.as_str(), s.start_line)
            });
            if let Some((best, _)) = candidates.first() {
                let best = *best;
                selected.extend(
                    candidates
                        .into_iter()
                        .take_while(|(score, _)| *score == best)
                        .take(3)
                        .map(|(_, s)| s),
                );
            }
        }
        let entry_overview = selected.is_empty()
            && focus.is_empty()
            && terms.iter().all(|term| {
                matches!(
                    *term,
                    "" | "then"
                        | "explain"
                        | "trace"
                        | "the"
                        | "code"
                        | "this"
                        | "project"
                        | "repository"
                        | "please"
                        | "can"
                        | "you"
                        | "walk"
                        | "through"
                        | "it"
                        | "how"
                        | "does"
                        | "work"
                        | "analysis"
                        | "analyze"
                        | "source"
                )
            });
        if entry_overview {
            let entry_ids: BTreeSet<_> = self
                .manifests
                .entries
                .iter()
                .filter_map(|entry| entry.symbol_id)
                .collect();
            selected.extend(
                self.symbols
                    .iter()
                    .filter(|s| {
                        s.is_function()
                            && entry_ids.contains(&s.id)
                            && !s.path.starts_with("fixtures/")
                            && !s.path.starts_with("tests/")
                    })
                    .take(3),
            );
        }
        selected.dedup_by_key(|s| s.id);
        progress.phase("Reading function bodies and tracing call sites")?;
        let mut functions = Vec::new();
        let total_files = selected
            .iter()
            .map(|symbol| symbol.path.as_str())
            .collect::<BTreeSet<_>>()
            .len();
        let mut read_files = BTreeSet::new();
        for symbol in selected {
            progress.files(read_files.len(), total_files)?;
            if let Some(detail) = self.explain_function(symbol)? {
                functions.push(detail);
            }
            read_files.insert(symbol.path.as_str());
        }
        progress.files(read_files.len(), total_files)?;
        let summary = if let Some(button) = button {
            let mut summary = format!(
                "The **{}** button is defined in `{}` at line {}.",
                button.name, button.path, button.line
            );
            if let Some(function) = functions.first() {
                summary.push_str(&format!(
                    " See `{}` under **Source evidence** for the source and call sites.",
                    function.name
                ));
            }
            summary
        } else if functions.is_empty() {
            "I couldn't identify a supported function for this request. Give a function name or project-relative file path.".into()
        } else if entry_overview {
            "These entry functions are starting points for understanding the project. Each explanation links to statements in its body.".into()
        } else {
            format!(
                "Read {} function {} and traced its available call sites. The test suggestions are drafts.",
                functions.len(),
                if functions.len() == 1 {
                    "body"
                } else {
                    "bodies"
                }
            )
        };
        Ok(CodeExplanation { summary, functions })
    }

    fn explain_function(&self, symbol: &Symbol) -> Result<Option<SourceDetail>, String> {
        let Some(file) = self.files.iter().find(|file| file.path == symbol.path) else {
            return Ok(None);
        };
        let language = match file.language.as_str() {
            "rust" => tree_sitter_rust::LANGUAGE.into(),
            "tsx" => tree_sitter_typescript::LANGUAGE_TSX.into(),
            "ts_js" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            "csharp" => tree_sitter_c_sharp::LANGUAGE.into(),
            "python" => tree_sitter_python::LANGUAGE.into(),
            _ => return Ok(None),
        };
        let bytes = indexed_bytes(&self.root, file)?;
        let mut parser = Parser::new();
        parser
            .set_language(&language)
            .map_err(|error| error.to_string())?;
        let tree = parser
            .parse(&bytes, None)
            .ok_or("Unable to parse the selected function.")?;
        let mut node = None;
        for candidate in descendants(tree.root_node()) {
            if candidate.start_position().row + 1 != symbol.start_line
                || candidate.end_position().row + 1 != symbol.end_line
            {
                continue;
            }
            if candidate
                .child_by_field_name("name")
                .is_some_and(|name| name.utf8_text(&bytes) == Ok(symbol.name.as_str()))
                && let Some(body) = candidate.child_by_field_name("body").or_else(|| {
                    candidate
                        .child_by_field_name("value")
                        .and_then(|value| value.child_by_field_name("body"))
                })
            {
                node = Some((candidate, body));
                break;
            }
        }
        let Some((declaration, body)) = node else {
            return Ok(None);
        };
        let signature = snippet(&bytes[declaration.start_byte()..body.start_byte()]);
        let mut behavior = Vec::new();
        let observe = |n: Node, detail| Observation {
            path: symbol.path.clone(),
            line: n.start_position().row + 1,
            detail,
        };
        let mut arm_count = 0;
        let mut test_drafts = Vec::new();
        for current in descendants(body).filter(|n| !n.is_error() && !n.is_missing()) {
            if current.kind() == "match_arm"
                && let Some(pattern) = current.child_by_field_name("pattern")
                && arm_count < 8
            {
                let pattern = node_text(pattern, &bytes);
                if pattern == "_" {
                    continue;
                }
                let keys: BTreeSet<_> = descendants(current)
                    .filter_map(|n| written_key(n, &bytes))
                    .collect();
                let effect = if keys.is_empty() {
                    "runs its own branch".into()
                } else {
                    format!(
                        "can populate {}",
                        keys.iter()
                            .take(8)
                            .map(|key| format!("`{key}`"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                behavior.push(observe(
                    current,
                    format!("For `{pattern}`, this function {effect}."),
                ));
                if !keys.is_empty() && test_drafts.len() < 3 {
                    test_drafts.push(format!("Exercise {pattern} with valid and missing inputs. Check which of {} the application should populate.", keys.iter().take(5).cloned().collect::<Vec<_>>().join(", ")));
                }
                arm_count += 1;
            }
        }
        if let Some(dispatch) = descendants(body).find(|n| n.kind() == "match_expression")
            && let Some(value) = dispatch.child_by_field_name("value")
        {
            behavior.insert(
                0,
                observe(
                    dispatch,
                    format!("Selects a branch using `{}`.", node_text(value, &bytes)),
                ),
            );
        }
        for current in descendants(body)
            .filter(|n| matches!(n.kind(), "if_expression" | "if_statement"))
            .rev()
            .take(if arm_count > 0 { 2 } else { 4 })
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            if let Some(condition) = current.child_by_field_name("condition") {
                behavior.push(observe(
                    current,
                    format!(
                        "Takes a conditional path when `{}`.",
                        node_text(condition, &bytes)
                    ),
                ));
            }
        }
        for current in descendants(body)
            .filter(|n| matches!(n.kind(), "return_expression" | "return_statement"))
            .take(3)
        {
            behavior.push(observe(
                current,
                format!("Returns explicitly with `{}`.", node_text(current, &bytes)),
            ));
        }
        let mut cursor = body.walk();
        if matches!(file.language.as_str(), "rust")
            && let Some(tail) = body.named_children(&mut cursor).last()
            && !matches!(
                tail.kind(),
                "let_declaration" | "expression_statement" | "line_comment" | "block_comment"
            )
            && !node_text(tail, &bytes).is_empty()
        {
            behavior.push(observe(
                tail,
                format!(
                    "The final expression returns `{}`.",
                    node_text(tail, &bytes)
                ),
            ));
        }
        let mut calls = Vec::new();
        for call in self
            .calls
            .iter()
            .filter(|edge| {
                edge.candidate_id == Some(symbol.id) && edge.caller_id != Some(symbol.id)
            })
            .take(3)
        {
            calls.push(Observation {
                path: call.reference.path.clone(),
                line: call.reference.line,
                detail: format!(
                    "Potential caller `{}` invokes `{}` here.",
                    call.reference.caller, call.reference.target
                ),
            });
        }
        let mut names = BTreeSet::new();
        for position in self.outgoing.get(&symbol.id).into_iter().flatten() {
            let call = &self.calls[*position];
            let target = &call.reference.target;
            if !names.insert(target) {
                continue;
            }
            let candidate = call
                .candidate_id
                .and_then(|id| self.symbols.iter().find(|node| node.id == id));
            let detail = candidate.map_or_else(
                || format!("Calls `{target}`."),
                |candidate| {
                    format!(
                        "Calls `{target}`; candidate definition at `{}:{}`.",
                        candidate.path, candidate.start_line
                    )
                },
            );
            calls.push(Observation {
                path: call.reference.path.clone(),
                line: call.reference.line,
                detail,
            });
            if calls.len() >= 9 {
                break;
            }
        }
        let summary = if arm_count > 0 {
            format!(
                "`{}` dispatches by value and runs different logic in its named branches. The fields below come from writes in those branches.",
                symbol.name
            )
        } else {
            format!(
                "`{}` is defined in this file. The behavior below follows its conditions, returns, and call sites.",
                symbol.name
            )
        };
        if arm_count > 0 {
            test_drafts.push("Provide an unsupported branch value and missing input. Verify the fallback and the exact missing fields or error.".into());
        } else if !behavior.is_empty() {
            test_drafts.push("Exercise the normal path and both sides of each applicable condition. Assert the returned value or state change.".into());
        }
        Ok(Some(SourceDetail {
            path: symbol.path.clone(),
            name: symbol.name.clone(),
            start_line: symbol.start_line,
            end_line: symbol.end_line,
            signature,
            excerpt: crate::ai::scrub_secret(
                &declaration
                    .utf8_text(&bytes)
                    .unwrap_or_default()
                    .lines()
                    .take(24)
                    .collect::<Vec<_>>()
                    .join("\n")
                    .chars()
                    .take(2_000)
                    .collect::<String>(),
                None,
            ),
            summary,
            behavior,
            calls,
            test_drafts,
        }))
    }
}

fn enclosing_js_function(mut node: Node<'_>) -> Option<Node<'_>> {
    while let Some(parent) = node.parent() {
        if matches!(
            parent.kind(),
            "function_declaration" | "arrow_function" | "function_expression"
        ) {
            return Some(parent);
        }
        node = parent;
    }
    None
}

fn literal_navigation_route(
    attribute: Node<'_>,
    module: Node<'_>,
    source: &[u8],
) -> Option<String> {
    let text = |node: Node<'_>| node.utf8_text(source).ok();
    if text(attribute.named_child(0)?)? != "onClick" {
        return None;
    }
    let container = enclosing_js_function(attribute)?;
    let body = container.child_by_field_name("body")?;
    let mut handler = attribute.named_child(1)?.named_child(0)?;
    if handler.kind() == "identifier" {
        let handler_name = text(handler)?;
        let mut definitions = descendants(container).filter(|node| {
            matches!(node.kind(), "variable_declarator" | "function_declaration")
                && node.child_by_field_name("name").and_then(text) == Some(handler_name)
        });
        let declaration = definitions.next()?;
        if definitions.next().is_some() {
            return None;
        }
        handler = match declaration.kind() {
            "function_declaration" if declaration.parent() == Some(body) => declaration,
            "variable_declarator"
                if declaration.start_byte() < attribute.start_byte()
                    && declaration.parent().and_then(|node| node.parent()) == Some(body)
                    && declaration.parent()?.child(0)?.kind() == "const" =>
            {
                declaration.child_by_field_name("value")?
            }
            _ => return None,
        };
    }
    if !matches!(
        handler.kind(),
        "arrow_function" | "function_declaration" | "function_expression"
    ) || handler
        .child_by_field_name("parameters")?
        .named_child_count()
        != 0
    {
        return None;
    }
    let mut call = handler.child_by_field_name("body")?;
    if call.kind() == "statement_block" && call.named_child_count() == 1 {
        let statement = call.named_child(0)?;
        if !matches!(
            statement.kind(),
            "expression_statement" | "return_statement"
        ) {
            return None;
        }
        call = statement.named_child(0)?;
    }
    let navigator = call.child_by_field_name("function")?;
    let args = call.child_by_field_name("arguments")?;
    if call.kind() != "call_expression"
        || navigator.kind() != "identifier"
        || args.named_child_count() != 1
    {
        return None;
    }
    let name = text(navigator)?;
    let mut bindings = descendants(container).filter(|node| {
        node.kind() == "variable_declarator"
            && node.child_by_field_name("name").and_then(text) == Some(name)
    });
    let binding = bindings.next()?;
    let declaration = binding.parent()?;
    if bindings.next().is_some()
        || declaration.parent() != Some(body)
        || declaration.child(0)?.kind() != "const"
        || binding.start_byte() >= attribute.start_byte()
    {
        return None;
    }
    let initializer = binding.child_by_field_name("value")?;
    let hook = text(initializer.child_by_field_name("function")?)?;
    if initializer.kind() != "call_expression"
        || initializer
            .child_by_field_name("arguments")?
            .named_child_count()
            != 0
    {
        return None;
    }
    // Reject shadowed hooks and anything more complex than an unconditional call.
    let mut ancestry = Some(container);
    while let Some(scope) = ancestry {
        if scope
            .child_by_field_name("parameters")
            .is_some_and(|params| {
                descendants(params)
                    .any(|node| node.kind() == "identifier" && text(node) == Some(hook))
            })
        {
            return None;
        }
        ancestry = scope.parent();
    }
    if descendants(module).any(|node| {
        matches!(
            node.kind(),
            "variable_declarator" | "function_declaration" | "class_declaration"
        ) && node.child_by_field_name("name").is_some_and(|pattern| {
            descendants(pattern).any(|identifier| {
                matches!(
                    identifier.kind(),
                    "identifier" | "shorthand_property_identifier_pattern"
                ) && text(identifier) == Some(hook)
            })
        })
    }) || !descendants(module).any(|node| {
        node.kind() == "import_statement"
            && node
                .child_by_field_name("source")
                .and_then(text)
                .is_some_and(|module| {
                    matches!(
                        module.trim_matches(['\'', '"']),
                        "react-router-dom" | "react-router"
                    )
                })
            && descendants(node).any(|specifier| {
                specifier.kind() == "import_specifier"
                    && specifier.child_by_field_name("name").and_then(text) == Some("useNavigate")
                    && specifier
                        .child_by_field_name("alias")
                        .or_else(|| specifier.child_by_field_name("name"))
                        .and_then(text)
                        == Some(hook)
            })
    }) {
        return None;
    }
    let argument = args.named_child(0)?;
    let route = text(argument)?.trim_matches(['\'', '"']);
    (argument.kind() == "string"
        && route.starts_with('/')
        && !route.starts_with("//")
        && route
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/_-".contains(&byte)))
    .then(|| route.to_owned())
}

#[cfg(test)]
#[test]
fn navigation_trace_resolves_real_router_aliases_and_checks_scope() {
    let trace = |source: &str| {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())
            .unwrap();
        let tree = parser.parse(source, None).unwrap();
        descendants(tree.root_node())
            .find(|node| node.kind() == "jsx_attribute")
            .and_then(|attribute| {
                literal_navigation_route(attribute, tree.root_node(), source.as_bytes())
            })
    };
    let inline = r#"import {useNavigate as useRouter} from 'react-router-dom';
        function Screen() { const go = useRouter(); return <button onClick={() => { go('/reports'); }}>Browse</button>; }"#;
    assert_eq!(trace(inline).as_deref(), Some("/reports"));
    let named = r#"import {useNavigate} from 'react-router';
        function Screen() { const open = useNavigate(); const handle = () => open('/activity'); return <button onClick={handle}>Browse</button>; }"#;
    assert_eq!(trace(named).as_deref(), Some("/activity"));
    assert_eq!(
        trace(&inline.replace("go('/reports');", "if (allowed) go('/reports');")),
        None
    );
    assert_eq!(
        trace(&inline.replace("function Screen()", "function Screen(useRouter)")),
        None
    );
    assert_eq!(
        trace(&inline.replace("react-router-dom", "other-library")),
        None
    );
}

pub(crate) fn is_conversation_path(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    ["chat", "chatbot", "assistant", "conversation", "copilot"]
        .iter()
        .any(|surface| path.contains(surface))
}

fn descendants(root: Node<'_>) -> std::vec::IntoIter<Node<'_>> {
    let mut pending = vec![root];
    let mut nodes = Vec::new();
    while let Some(node) = pending.pop() {
        nodes.push(node);
        let mut cursor = node.walk();
        let children: Vec<_> = node.named_children(&mut cursor).collect();
        pending.extend(children.into_iter().rev());
    }
    nodes.into_iter()
}

fn written_key(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    if node.kind() != "call_expression" {
        return None;
    }
    let function = node.child_by_field_name("function")?;
    if !function.utf8_text(bytes).ok()?.ends_with(".insert") {
        return None;
    }
    let arguments = node.child_by_field_name("arguments")?;
    let first = arguments.named_child(0)?;
    let key = first
        .utf8_text(bytes)
        .ok()?
        .strip_prefix('"')?
        .split('"')
        .next()?;
    (!key.is_empty() && key.len() <= 80 && key.chars().all(|c| c.is_alphanumeric() || c == '_'))
        .then(|| key.into())
}

fn node_text(node: Node<'_>, bytes: &[u8]) -> String {
    snippet(&bytes[node.byte_range()])
}

fn snippet(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let cleaned =
        crate::ai::scrub_secret(&text.split_whitespace().collect::<Vec<_>>().join(" "), None);
    let mut chars = cleaned.chars();
    let mut prefix: String = chars.by_ref().take(180).collect();
    if chars.next().is_some() {
        prefix.push('…');
    }
    prefix
}
