//! Bound proposals derived from pinned source evidence.
pub(crate) mod execution;
#[cfg(test)]
mod graph_tests;
mod model;

pub use model::{Action, Bindings, TestCase, TestStep};

use crate::gitops::func_diff;
use crate::invoice::sha256;
use crate::source_graph::knowledge::{self, GraphNode, NodeKind, Provenance, Snapshot};
use serde::Serialize;
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Debug, Serialize)]
pub struct Discovery {
    pub evidence_id: String,
    pub graph_node_id: String,
    pub kind: NodeKind,
    pub label: String,
    pub path: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Draft {
    pub case: TestCase,
    pub sha256: String,
    pub discovery: Vec<Discovery>,
    pub gaps: Vec<String>,
    pub blocked: bool,
}

pub fn draft_registered(
    repository_id: &str,
    revision: &str,
    scope: &str,
    fixture_hash: &str,
) -> Result<Draft, String> {
    let repo = crate::workspace::resolve_registered(repository_id)?;
    draft_catalog(&repo, revision, scope, fixture_hash)
}

pub(crate) fn draft_catalog(
    repo: &Path,
    revision: &str,
    scope: &str,
    fixture_hash: &str,
) -> Result<Draft, String> {
    let oid = func_diff::resolve_commit_oid_local(repo, revision)?;
    let graph = knowledge::snapshot(repo, &oid)?;
    let review = crate::qa_catalog::order_rule_review()?;
    let bindings = Bindings {
        source_revision: graph.commit.clone(),
        graph_revision: graph.revision.clone(),
        story_id: review.rule.story_id,
        rule_id: review.rule.rule_id,
        ba_version: review.rule.ba_version,
        approved_rule_hash: review.rule_hash,
        fixture_hash: fixture_hash.into(),
        environment: "isolated-loopback".into(),
    };
    let rule_graph_id = format!("rule:{}", bindings.rule_id);
    let scoped = func_diff::normalize_repo_rel_path(scope)?;
    let approved = review.approved
        && graph.rules.get(&bindings.rule_id).is_some_and(|rule| {
            rule.approved
                && rule.hash == bindings.approved_rule_hash
                && rule.ba_version == bindings.ba_version
                && rule.story == bindings.story_id
        })
        && graph.edges.iter().any(|edge| {
            edge.from == rule_graph_id
                && edge.relation == "maps_to_source"
                && !edge.stale
                && edge.commit == graph.commit
                && graph
                    .nodes
                    .get(&edge.to)
                    .and_then(|node| node.path.as_ref())
                    == Some(&scoped)
        });
    draft(&graph, &scoped, bindings, approved)
}

pub(crate) fn draft(
    graph: &Snapshot,
    scope: &str,
    bindings: Bindings,
    rule_approved: bool,
) -> Result<Draft, String> {
    let scope = func_diff::normalize_repo_rel_path(scope)?;
    if graph.commit != bindings.source_revision || graph.revision != bindings.graph_revision {
        return Err("The plan bindings do not match the pinned graph.".into());
    }
    let mut scoped: Vec<_> = graph
        .nodes
        .iter()
        .filter(|(_, node)| node.path.as_deref() == Some(scope.as_str()))
        .collect();
    if scoped.is_empty() {
        return Err("The selected source file has no bounded graph inventory.".into());
    }
    let roles: BTreeMap<&str, &str> = graph
        .edges
        .iter()
        .filter(|edge| {
            !edge.stale && edge.commit == graph.commit && edge.provenance != Provenance::Unknown
        })
        .map(|edge| (edge.to.as_str(), edge.relation.as_str()))
        .collect();
    scoped.sort_by_key(|(id, node)| {
        (
            node.line.unwrap_or_default(),
            roles.get(id.as_str()) == Some(&"exposes_button"),
            id.as_str(),
        )
    });
    let mut steps = Vec::new();
    let mut gaps: Vec<_> = graph
        .gaps
        .iter()
        .filter(|gap| gap.critical && gap.path.as_ref().is_none_or(|path| path == &scope))
        .map(|gap| gap.reason.clone())
        .collect();
    if !rule_approved || graph.stale_rules.contains(&bindings.rule_id) {
        gaps.push("Current human approval is required for the exact rule hash.".into());
    }
    let file_id = format!("file:{scope}");
    let mut add = |evidence: &str, action| {
        steps.push(TestStep {
            id: format!("step-{}", steps.len() + 1),
            evidence_node_id: sha256(evidence.as_bytes()),
            action,
        });
    };
    add(
        &file_id,
        Action::UiInspect {
            target: sha256(file_id.as_bytes()),
        },
    );

    let mut controls = BTreeMap::new();
    let mut actions = 0_usize;
    let mut buttons = std::collections::BTreeSet::new();
    let mut relevant = Vec::new();
    for (id, node) in scoped.iter().take(256) {
        if !is_discoverable(node) {
            continue;
        }
        relevant.push(discovery(id, node));
        let target = sha256(id.as_bytes());
        let relation = roles.get(id.as_str()).copied();
        match node.kind {
            NodeKind::Screen => {
                if controls.insert(node.label.as_str(), id.as_str()).is_some() {
                    gaps.push(format!("Ambiguous control identity in {scope}."));
                    continue;
                }
                match relation {
                    Some("exposes_input" | "exposes_secret" | "exposes_toggle")
                        if is_input_alias(&node.label) =>
                    {
                        actions += 1;
                        add(
                            id,
                            Action::UiFind {
                                target: target.clone(),
                            },
                        );
                        add(
                            id,
                            Action::UiFill {
                                target,
                                input_alias: node.label.clone(),
                            },
                        );
                    }
                    Some("exposes_button") => {
                        if !buttons.insert(node.line) {
                            gaps.push("Multiple controls submit on the same source line. Confirm their sequence before execution.".into());
                        }
                        actions += 1;
                        add(
                            id,
                            Action::UiFind {
                                target: target.clone(),
                            },
                        );
                        add(id, Action::UiClick { target });
                    }
                    _ => {}
                }
            }
            NodeKind::Api if relation == Some("reads_endpoint") => add(
                id,
                Action::ApiRequest {
                    endpoint_id: target,
                    method: "GET".into(),
                    payload_alias: None,
                },
            ),
            NodeKind::DatabaseOperation if node.label.starts_with("SELECT ") => add(
                id,
                Action::DbQuery {
                    query_id: target,
                    params_alias: None,
                },
            ),
            NodeKind::TestCase => add(id, Action::TestRun { suite_id: target }),
            _ => {}
        }
    }
    if relevant.is_empty() || relevant.len() >= 256 {
        gaps.push("The selected source evidence is missing or exceeds the planning bound.".into());
    }
    if actions == 0 && !relevant.iter().any(|node| node.kind == NodeKind::TestCase) {
        gaps.push(
            "No uniquely identified controls or native tests were discovered in this file.".into(),
        );
    }
    let blocked = gaps.iter().any(|gap| {
        // Unresolved incidental calls are reported. Step operands still require exact nodes
        // and adapter verification on this pinned revision.
        gap != "A syntactic call has no resolved local target."
    });
    let native_tests = relevant.iter().any(|node| node.kind == NodeKind::TestCase);
    if !native_tests {
        gaps.push("No native test coverage was discovered in the selected file. Review the generated steps.".into());
    }
    let remaining = 256_usize.saturating_sub(relevant.len());
    relevant.extend(
        graph
            .nodes
            .iter()
            .filter(|(_, node)| {
                node.path.as_deref() != Some(scope.as_str())
                    && matches!(
                        node.kind,
                        NodeKind::Api
                            | NodeKind::Route
                            | NodeKind::AuthBoundary
                            | NodeKind::DatabaseOperation
                            | NodeKind::TestCase
                    )
            })
            .take(remaining)
            .map(|(id, node)| discovery(id, node)),
    );
    let rule_node = format!("rule:{}", bindings.rule_id);
    add(
        &rule_node,
        Action::RuleEvaluate {
            rule_id: bindings.rule_id.clone(),
            input_alias: None,
        },
    );
    let case = TestCase {
        schema_version: "1.0".into(),
        id: format!("case-{}", &sha256(scope.as_bytes())[..16]),
        revision: bindings.graph_revision.clone(),
        bindings,
        steps,
    };
    let sha256 = case.digest().map_err(|error| error.to_string())?;
    gaps.sort();
    gaps.dedup();
    Ok(Draft {
        case,
        sha256,
        discovery: relevant,
        gaps,
        blocked,
    })
}

fn is_discoverable(node: &GraphNode) -> bool {
    matches!(
        node.kind,
        NodeKind::Screen
            | NodeKind::Route
            | NodeKind::Api
            | NodeKind::AuthBoundary
            | NodeKind::DatabaseOperation
            | NodeKind::TestCase
    )
}

fn discovery(id: &str, node: &GraphNode) -> Discovery {
    Discovery {
        evidence_id: sha256(id.as_bytes()),
        graph_node_id: id.into(),
        kind: node.kind,
        label: node.label.clone(),
        path: node.path.clone(),
    }
}

fn is_input_alias(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
