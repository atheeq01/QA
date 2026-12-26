//! Bounded, read-only impact planning over pinned Git revisions and business mappings.
mod runtime;

pub use runtime::{HttpObservation, RuntimeScope, RuntimeTrace, correlate};

use crate::{
    gitops::{func_diff::FunctionDiffReport, types::GitOid},
    source_graph::knowledge::{self, Gap, NodeKind, Provenance, Snapshot},
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::Path,
};

const MAX_DEPENDENCIES: usize = 600;
const MAX_HOPS: usize = 4;
const MAX_RESULT_PER_LEVEL: usize = 350;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Finding {
    pub label: String,
    pub commit: String,
    pub path: Option<String>,
    pub source: String,
    pub via: Option<String>,
    pub provenance: Provenance,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TestDisposition {
    Selected,
    Excluded,
    Missing,
    Stale,
    Unmapped,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct TestDecision {
    pub case_id: String,
    pub commit: String,
    pub disposition: TestDisposition,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeDecision {
    NoChanges,
    Focused,
    BroadenRegression,
    UnableToVerify,
}

#[derive(Clone, Debug, Serialize)]
pub struct BlastRadiusReport {
    pub base_commit: String,
    pub head_commit: String,
    pub base_graph_revision: String,
    pub head_graph_revision: String,
    pub l1_code: BTreeSet<Finding>,
    pub l2_dependencies: BTreeSet<Finding>,
    pub l3_system: BTreeSet<Finding>,
    pub l4_business: BTreeSet<Finding>,
    pub l5_tests: BTreeSet<TestDecision>,
    pub unknowns: BTreeSet<Gap>,
    pub decision: ScopeDecision,
    pub unable_to_verify: bool,
}

/// Use the immutable Git OIDs already resolved by the existing function diff.
pub fn analyze(repo: &Path, diff: &FunctionDiffReport) -> Result<BlastRadiusReport, String> {
    analyze_with_runtime(repo, diff, &[], &[])
}

/// The caller supplies only correlations derived from scoped, approved runtime adapters.
pub fn analyze_with_runtime(
    repo: &Path,
    diff: &FunctionDiffReport,
    expected_runtime: &[RuntimeScope],
    traces: &[RuntimeTrace],
) -> Result<BlastRadiusReport, String> {
    let base = GitOid::parse(&diff.base_oid)?;
    let head = GitOid::parse(&diff.head_oid)?;
    let base = knowledge::snapshot(repo, &base)?;
    let head = if diff.base_oid == diff.head_oid {
        base.clone()
    } else {
        knowledge::snapshot(repo, &head)?
    };
    Ok(plan(diff, &base, &head, expected_runtime, traces))
}

pub(crate) fn plan(
    diff: &FunctionDiffReport,
    base: &Snapshot,
    head: &Snapshot,
    expected_runtime: &[RuntimeScope],
    traces: &[RuntimeTrace],
) -> BlastRadiusReport {
    let mut report = BlastRadiusReport {
        base_commit: base.commit.clone(),
        head_commit: head.commit.clone(),
        base_graph_revision: base.revision.clone(),
        head_graph_revision: head.revision.clone(),
        l1_code: BTreeSet::new(),
        l2_dependencies: BTreeSet::new(),
        l3_system: BTreeSet::new(),
        l4_business: BTreeSet::new(),
        l5_tests: BTreeSet::new(),
        unknowns: BTreeSet::new(),
        decision: ScopeDecision::NoChanges,
        unable_to_verify: false,
    };
    if diff.base_oid != base.commit || diff.head_oid != head.commit || base.scope != head.scope {
        gap(
            &mut report,
            None,
            "The graph does not bind both sides of the pinned Git comparison.",
            true,
        );
        report.decision = ScopeDecision::UnableToVerify;
        report.unable_to_verify = true;
        return report;
    }
    let mut paths: BTreeSet<&str> = diff.changed_paths.iter().map(String::as_str).collect();
    paths.extend(
        diff.entries
            .iter()
            .filter_map(|entry| entry.previous_path.as_deref()),
    );
    if diff.truncated {
        gap(&mut report, None, "The Git diff was truncated.", true);
    }
    for path in &paths {
        report.l1_code.insert(Finding {
            label: (*path).into(),
            path: Some((*path).into()),
            commit: head.commit.clone(),
            source: "Git changed paths".into(),
            via: None,
            provenance: Provenance::Observed,
        });
        if ![base, head]
            .iter()
            .any(|graph| graph.nodes.contains_key(&format!("file:{path}")))
        {
            gap(
                &mut report,
                Some(path),
                "Changed path has no supported source inventory in either revision.",
                true,
            );
        }
    }
    for entry in &diff.entries {
        let previous = entry.start_line_before.is_some();
        let current = entry.start_line_after.is_some();
        for (present, path, name, commit, line) in [
            (
                previous,
                entry.previous_path.as_deref().unwrap_or(&entry.path),
                entry.previous_name.as_deref().unwrap_or(&entry.name),
                &base.commit,
                entry.start_line_before,
            ),
            (
                current,
                entry.path.as_str(),
                entry.name.as_str(),
                &head.commit,
                entry.start_line_after,
            ),
        ] {
            if present {
                report.l1_code.insert(Finding {
                    label: name.into(),
                    path: Some(path.into()),
                    commit: commit.clone(),
                    source: format!("Git function diff · {path}:{}", line.unwrap_or_default()),
                    via: None,
                    provenance: Provenance::Observed,
                });
            }
        }
    }
    if paths.is_empty() && report.unknowns.is_empty() {
        return report;
    }
    // Preserve removed and moved dependencies by walking each side of the comparison.
    let old = follow(base, &paths, &mut report);
    let new = follow(head, &paths, &mut report);
    add_runtime(
        &mut report,
        expected_runtime,
        traces,
        base,
        head,
        &old,
        &new,
    );
    if report
        .l3_system
        .iter()
        .any(|item| item.provenance == Provenance::Inferred)
        && !report
            .l3_system
            .iter()
            .any(|item| item.source.starts_with("CDP and backend request"))
    {
        gap(
            &mut report,
            None,
            "No scoped runtime correlation covers the affected system links.",
            true,
        );
    }
    if report.l4_business.is_empty() {
        gap(
            &mut report,
            None,
            "No current business-rule mapping covers the affected paths.",
            true,
        );
        report.l5_tests.insert(TestDecision {
            case_id: "Affected paths".into(),
            commit: head.commit.clone(),
            disposition: TestDisposition::Missing,
            reason: "No approved rule and test binding covers the affected paths.".into(),
        });
    }
    let critical = report.unknowns.iter().any(|item| item.critical);
    let planned = report
        .l5_tests
        .iter()
        .any(|item| item.disposition == TestDisposition::Selected);
    let discovered = report
        .l5_tests
        .iter()
        .any(|item| item.disposition == TestDisposition::Unmapped);
    let incomplete = report.l5_tests.iter().any(|item| {
        matches!(
            item.disposition,
            TestDisposition::Missing | TestDisposition::Stale
        )
    });
    report.decision = match (critical || incomplete, planned, discovered) {
        (false, true, _) => ScopeDecision::Focused,
        (true, true, _) | (_, _, true) => ScopeDecision::BroadenRegression,
        _ => ScopeDecision::UnableToVerify,
    };
    if report.decision != ScopeDecision::Focused {
        report.l5_tests = std::mem::take(&mut report.l5_tests)
            .into_iter()
            .map(|mut item| {
                if item.disposition == TestDisposition::Excluded {
                    item.disposition = TestDisposition::Unmapped;
                    item.reason = "An incomplete impact scope prevents exclusion.".into();
                }
                item
            })
            .collect();
    }
    report.unable_to_verify = report.decision != ScopeDecision::Focused;
    report
}

fn gap(report: &mut BlastRadiusReport, path: Option<&str>, reason: &str, critical: bool) {
    if report.unknowns.len() < MAX_RESULT_PER_LEVEL {
        report.unknowns.insert(Gap {
            path: path.map(str::to_owned),
            reason: reason.into(),
            critical,
        });
    }
}

fn follow(
    graph: &Snapshot,
    paths: &BTreeSet<&str>,
    report: &mut BlastRadiusReport,
) -> BTreeSet<String> {
    let mut affected: BTreeSet<String> = paths.iter().map(|path| (*path).into()).collect();
    let mut queue = VecDeque::new();
    let mut seen = BTreeSet::new();
    for (id, node) in &graph.nodes {
        if matches!(node.kind, NodeKind::File | NodeKind::Symbol)
            && node
                .path
                .as_deref()
                .is_some_and(|path| paths.contains(path))
        {
            seen.insert(id.as_str());
            queue.push_back((id.as_str(), 0));
        }
    }
    let mut callers: BTreeMap<&str, Vec<_>> = BTreeMap::new();
    for edge in &graph.edges {
        if edge.relation == "calls" || edge.relation == "imports" {
            callers.entry(&edge.to).or_default().push(edge);
        }
    }
    while let Some((id, hop)) = queue.pop_front() {
        for edge in callers.get(id).into_iter().flatten() {
            let Some(node) = graph.nodes.get(&edge.from) else {
                gap(
                    report,
                    None,
                    "A dependency edge has no committed source node.",
                    true,
                );
                continue;
            };
            if !seen.contains(edge.from.as_str()) {
                if hop >= MAX_HOPS || seen.len() >= MAX_DEPENDENCIES {
                    gap(
                        report,
                        None,
                        "Dependency traversal reached its bound.",
                        true,
                    );
                    break;
                }
                seen.insert(edge.from.as_str());
                queue.push_back((&edge.from, hop + 1));
            }
            if let Some(path) = &node.path {
                affected.insert(path.clone());
            }
            if report.l2_dependencies.len() < MAX_RESULT_PER_LEVEL {
                report.l2_dependencies.insert(Finding {
                    label: node.label.clone(),
                    commit: graph.commit.clone(),
                    path: node.path.clone(),
                    source: edge.source.clone(),
                    via: graph.nodes.get(id).map(|target| target.label.clone()),
                    provenance: edge.provenance,
                });
            } else {
                gap(
                    report,
                    None,
                    "Dependency results exceeded their display bound.",
                    true,
                );
            }
        }
    }
    for item in &graph.gaps {
        if item
            .path
            .as_ref()
            .is_none_or(|path| affected.contains(path))
        {
            gap(report, item.path.as_deref(), &item.reason, item.critical);
        }
    }
    add_system(graph, &affected, report);
    add_business(graph, &affected, report);
    affected
}

fn add_system(graph: &Snapshot, affected: &BTreeSet<String>, report: &mut BlastRadiusReport) {
    for edge in &graph.edges {
        let (Some(from), Some(to)) = (graph.nodes.get(&edge.from), graph.nodes.get(&edge.to))
        else {
            continue;
        };
        if !matches!(
            to.kind,
            NodeKind::Screen
                | NodeKind::Route
                | NodeKind::AuthBoundary
                | NodeKind::Api
                | NodeKind::DatabaseOperation
        ) || !to.path.as_ref().is_some_and(|path| affected.contains(path))
        {
            continue;
        }
        if report.l3_system.len() >= MAX_RESULT_PER_LEVEL {
            gap(
                report,
                None,
                "System results exceeded their display bound.",
                true,
            );
            break;
        }
        report.l3_system.insert(Finding {
            label: to.label.clone(),
            commit: graph.commit.clone(),
            path: to.path.clone(),
            source: edge.source.clone(),
            via: Some(from.label.clone()),
            provenance: edge.provenance,
        });
    }
}

fn add_business(graph: &Snapshot, affected: &BTreeSet<String>, report: &mut BlastRadiusReport) {
    let mut impacted_rules = BTreeSet::new();
    for edge in &graph.edges {
        if edge.relation != "maps_to_source" {
            continue;
        }
        let (Some(rule), Some(symbol)) = (graph.nodes.get(&edge.from), graph.nodes.get(&edge.to))
        else {
            continue;
        };
        if !symbol
            .path
            .as_ref()
            .is_some_and(|path| affected.contains(path))
        {
            continue;
        }
        impacted_rules.insert(rule.label.as_str());
        if report.l4_business.len() >= MAX_RESULT_PER_LEVEL {
            gap(
                report,
                None,
                "Business results exceeded their display bound.",
                true,
            );
            break;
        }
        if edge.stale {
            gap(
                report,
                symbol.path.as_deref(),
                "An affected business mapping is stale or unapproved.",
                true,
            );
        }
        let story = graph
            .rules
            .get(&rule.label)
            .map(|binding| binding.story.as_str());
        if graph
            .rules
            .get(&rule.label)
            .is_none_or(|binding| binding.cases.is_empty())
        {
            report.l5_tests.insert(TestDecision {
                case_id: rule.label.clone(),
                commit: graph.commit.clone(),
                disposition: TestDisposition::Missing,
                reason: "The affected rule has no linked regression case.".into(),
            });
        }
        report.l4_business.insert(Finding {
            label: rule.label.clone(),
            commit: graph.commit.clone(),
            path: symbol.path.clone(),
            source: edge.source.clone(),
            via: story.map(str::to_owned),
            provenance: if edge.stale {
                Provenance::Unknown
            } else {
                edge.provenance
            },
        });
    }
    for edge in graph
        .edges
        .iter()
        .filter(|edge| edge.relation == "covered_by")
    {
        if report.l5_tests.len() >= MAX_RESULT_PER_LEVEL {
            gap(
                report,
                None,
                "Test results exceeded their display bound.",
                true,
            );
            break;
        }
        let (Some(rule), Some(test)) = (graph.nodes.get(&edge.from), graph.nodes.get(&edge.to))
        else {
            continue;
        };
        let disposition = if test.fingerprint.is_none() {
            if !impacted_rules.contains(rule.label.as_str()) {
                continue;
            }
            TestDisposition::Missing
        } else if edge.stale && impacted_rules.contains(rule.label.as_str()) {
            TestDisposition::Stale
        } else if edge.stale {
            TestDisposition::Unmapped
        } else if impacted_rules.contains(rule.label.as_str()) {
            TestDisposition::Selected
        } else {
            TestDisposition::Excluded
        };
        let reason = match disposition {
            TestDisposition::Missing => "The affected rule has no approved versioned test mapping.",
            TestDisposition::Stale => {
                "The test binding does not match the current approved rule or mapping."
            }
            TestDisposition::Selected => "Current test binding covers an affected rule.",
            TestDisposition::Excluded => "The mapped rule is outside the known affected paths.",
            TestDisposition::Unmapped => {
                "The test binding is stale and was outside the known affected mappings."
            }
        };
        report.l5_tests.insert(TestDecision {
            case_id: test.label.clone(),
            commit: graph.commit.clone(),
            disposition,
            reason: reason.into(),
        });
    }
    for node in graph
        .nodes
        .values()
        .filter(|node| node.kind == NodeKind::TestCase && node.path.is_some())
    {
        if report.l5_tests.len() >= MAX_RESULT_PER_LEVEL {
            gap(
                report,
                None,
                "Test discovery results exceeded their display bound.",
                true,
            );
            break;
        }
        report.l5_tests.insert(TestDecision {
            case_id: format!(
                "{} · {}",
                node.path.as_deref().unwrap_or_default(),
                node.label
            ),
            commit: graph.commit.clone(),
            disposition: TestDisposition::Unmapped,
            reason:
                "Discovered in committed source. No approved rule and fixture binding was supplied."
                    .into(),
        });
    }
}

fn add_runtime(
    report: &mut BlastRadiusReport,
    expected_runtime: &[RuntimeScope],
    traces: &[RuntimeTrace],
    base: &Snapshot,
    head: &Snapshot,
    old: &BTreeSet<String>,
    new: &BTreeSet<String>,
) {
    for trace in traces.iter().take(1_000) {
        if !expected_runtime.contains(&trace.scope) {
            gap(
                report,
                None,
                "Runtime trace identity is stale or was not bound to the analysis.",
                true,
            );
            continue;
        }
        let (graph, affected) = if trace.scope.commit == head.commit {
            (head, new)
        } else if trace.scope.commit == base.commit {
            (base, old)
        } else {
            gap(
                report,
                None,
                "A runtime trace belongs to a different commit.",
                true,
            );
            continue;
        };
        if trace.scope.repository != graph.scope {
            gap(
                report,
                None,
                "A runtime trace belongs to a different repository.",
                true,
            );
            continue;
        }
        if !affected.contains(&trace.source_path) {
            continue;
        }
        if !graph.nodes.values().any(|node| {
            node.path.as_deref() == Some(&trace.source_path)
                && matches!(node.kind, NodeKind::Route | NodeKind::Api)
                && node.label == trace.path
        }) {
            gap(
                report,
                Some(&trace.source_path),
                "A runtime trace has no matching committed route or API anchor.",
                true,
            );
            continue;
        }
        if report.l3_system.len() >= MAX_RESULT_PER_LEVEL {
            gap(
                report,
                None,
                "Runtime impact results exceeded their display bound.",
                true,
            );
            break;
        }
        report.l3_system.insert(Finding {
            label: format!("{} {}", trace.method, trace.path),
            commit: graph.commit.clone(),
            path: Some(trace.source_path.clone()),
            source: format!(
                "CDP and backend request {} · {} · {}",
                trace.request_id, trace.scope.environment, trace.scope.run_id
            ),
            via: Some(trace.source_path.clone()),
            provenance: Provenance::Observed,
        });
    }
    if traces.len() > 1_000 {
        gap(
            report,
            None,
            "Runtime impact input exceeded its evidence limit.",
            true,
        );
    }
}
