//! Exact-commit business graph stored alongside the versioned source index schema.
mod scan;
mod store;
#[cfg(test)]
mod tests;

use crate::gitops::{func_diff, types::GitOid};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    File,
    Symbol,
    Screen,
    Route,
    AuthBoundary,
    Api,
    DatabaseOperation,
    JiraTicket,
    UserStory,
    BusinessRule,
    TestCase,
    RunEvidence,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    Observed,
    Inferred,
    Unknown,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    High,
    Medium,
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GraphNode {
    pub kind: NodeKind,
    pub label: String,
    pub path: Option<String>,
    pub line: Option<usize>,
    pub fingerprint: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub relation: String,
    pub source: String,
    pub commit: String,
    pub provenance: Provenance,
    pub confidence: Confidence,
    pub stale: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct Gap {
    pub path: Option<String>,
    pub reason: String,
    pub critical: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct RuleBinding {
    pub id: String,
    pub story: String,
    pub ba_version: String,
    pub hash: String,
    pub approved: bool,
    pub locator: String,
    pub cases: Vec<String>,
    pub jira: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct TestBinding {
    pub id: String,
    pub version: String,
    pub rule_id: String,
    pub rule_hash: String,
    pub fixture_hash: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct CoverageBinding {
    pub case_id: String,
    pub test_version: String,
    pub commit: String,
    pub rule_hash: String,
    pub fixture_hash: String,
    pub artifact_hash: String,
    pub outcome: crate::types::OutcomeStatus,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub scope: String,
    pub commit: String,
    pub revision: String,
    pub nodes: BTreeMap<String, GraphNode>,
    pub edges: BTreeSet<Edge>,
    pub gaps: BTreeSet<Gap>,
    pub stale_rules: BTreeSet<String>,
    pub stale_tests: BTreeSet<String>,
    pub stale_evidence: BTreeSet<String>,
    pub(crate) rules: BTreeMap<String, RuleBinding>,
    pub(crate) tests: BTreeMap<String, TestBinding>,
    pub(crate) coverage: BTreeMap<String, CoverageBinding>,
}

impl Snapshot {
    fn new(scope: &str, commit: &str) -> Self {
        Self {
            scope: scope.into(),
            commit: commit.into(),
            revision: String::new(),
            nodes: BTreeMap::new(),
            edges: BTreeSet::new(),
            gaps: BTreeSet::new(),
            stale_rules: BTreeSet::new(),
            stale_tests: BTreeSet::new(),
            stale_evidence: BTreeSet::new(),
            rules: BTreeMap::new(),
            tests: BTreeMap::new(),
            coverage: BTreeMap::new(),
        }
    }

    fn gap(&mut self, path: Option<&str>, reason: &str, critical: bool) {
        self.gaps.insert(Gap {
            path: path.map(str::to_owned),
            reason: reason.into(),
            critical,
        });
    }

    fn link(
        &mut self,
        from: &str,
        to: &str,
        relation: &str,
        source: &str,
        provenance: Provenance,
        stale: bool,
    ) {
        if self.edges.len() >= 25_000 {
            self.gap(None, "The knowledge graph reached its edge limit.", true);
            return;
        }
        self.edges.insert(Edge {
            from: from.into(),
            to: to.into(),
            relation: relation.into(),
            source: source.into(),
            commit: self.commit.clone(),
            provenance,
            confidence: match provenance {
                Provenance::Observed => Confidence::High,
                Provenance::Inferred => Confidence::Medium,
                Provenance::Unknown => Confidence::Unknown,
            },
            stale,
        });
    }

    fn business_node(&mut self, id: &str, kind: NodeKind, label: &str, hash: Option<&str>) {
        self.nodes.insert(
            id.into(),
            GraphNode {
                kind,
                label: label.into(),
                path: None,
                line: None,
                fingerprint: hash.map(str::to_owned),
            },
        );
    }

    fn seal(&mut self) -> Result<(), String> {
        self.revision.clear();
        let bytes = serde_json::to_vec(self).map_err(|err| err.to_string())?;
        self.revision = digest(&bytes);
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SyncReport {
    pub commit: String,
    pub graph_revision: String,
    pub nodes: usize,
    pub edges: usize,
    pub blocked_rules: Vec<String>,
    pub stale_rules: BTreeSet<String>,
    pub stale_tests: BTreeSet<String>,
    pub stale_evidence: BTreeSet<String>,
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn digest_valid(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn open_scope(repo: &Path, create: bool) -> Result<(String, PathBuf), String> {
    let root = std::fs::canonicalize(repo).map_err(|err| err.to_string())?;
    let scope = digest(root.to_string_lossy().as_bytes());
    let dir = crate::runtime::resolve_qa_data_subdir("knowledge-graph")?;
    if create {
        std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    }
    if dir.exists() && std::fs::canonicalize(&dir).ok().as_ref() != Some(&dir) {
        return Err("Knowledge graph directory is redirected.".into());
    }
    let path = dir.join(format!("{scope}.sqlite"));
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let file = PathBuf::from(format!("{}{suffix}", path.display()));
        if std::fs::symlink_metadata(&file).is_ok()
            && std::fs::canonicalize(&file).ok().as_ref() != Some(&file)
        {
            return Err("Knowledge graph database or sidecar is redirected.".into());
        }
    }
    Ok((scope, path))
}

pub(crate) fn snapshot(repo: &Path, commit: &GitOid) -> Result<Snapshot, String> {
    let (scope, db) = open_scope(repo, false)?;
    if let Some(mut snapshot) = store::read(&db, &scope, commit.as_str())? {
        validate_snapshot(&snapshot)?;
        if !snapshot.rules.is_empty()
            && std::fs::canonicalize(repo).ok()
                == std::fs::canonicalize(env!("CARGO_MANIFEST_DIR")).ok()
        {
            let current =
                crate::qa_catalog::knowledge_order_rule(crate::qa_catalog::DEFAULT_WORKSPACE);
            if current
                .as_ref()
                .ok()
                .and_then(|rule| snapshot.rules.get(&rule.id))
                != current.as_ref().ok()
                || current.is_err()
            {
                snapshot.gap(None, "Stored graph and current approved requirements differ. Sync before relying on affected coverage.", true);
                let edges = std::mem::take(&mut snapshot.edges);
                snapshot.edges = edges
                    .into_iter()
                    .map(|mut edge| {
                        if ["specifies", "maps_to_source", "covered_by", "has_evidence"]
                            .contains(&edge.relation.as_str())
                        {
                            edge.stale = true;
                        }
                        edge
                    })
                    .collect();
                snapshot.seal()?;
            }
        }
        return Ok(snapshot);
    }
    let mut next = scan::committed(repo, &scope, commit)?;
    next.seal()?;
    Ok(next)
}

/// BA Workspace entry point for the local catalog. Scope comes from the host, not the UI.
pub fn sync_catalog(workspace: &str) -> Result<SyncReport, String> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let commit = func_diff::resolve_commit_oid_local(repo, "HEAD")?;
    let (scope, db) = open_scope(repo, true)?;
    let rule = crate::qa_catalog::knowledge_order_rule(workspace)?;
    let verify_current = || {
        if crate::qa_catalog::knowledge_order_rule(workspace)? != rule
            || func_diff::resolve_commit_oid_local(repo, "HEAD")? != commit
        {
            return Err(
                "The source revision or BA approval changed during sync. Refresh and retry.".into(),
            );
        }
        Ok(())
    };
    let result = if let Some(current) = store::read(&db, &scope, commit.as_str())?
        && current.rules.len() == 1
        && current.rules.get(&rule.id) == Some(&rule)
    {
        verify_current()?;
        current
    } else {
        let next = scan::committed(repo, &scope, &commit)?;
        sync(&db, next, [rule.clone()], [], [], verify_current)?
    };
    Ok(SyncReport {
        commit: result.commit,
        graph_revision: result.revision,
        nodes: result.nodes.len(),
        edges: result.edges.len(),
        blocked_rules: result
            .rules
            .values()
            .filter(|rule| !rule.approved)
            .map(|rule| rule.id.clone())
            .collect(),
        stale_rules: result.stale_rules,
        stale_tests: result.stale_tests,
        stale_evidence: result.stale_evidence,
    })
}

pub(crate) fn catalog_case_invalidated(case: &str) -> Result<bool, String> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (scope, db) = open_scope(repo, false)?;
    if !db.exists() {
        return Ok(false);
    }
    let commit = func_diff::resolve_commit_oid_local(repo, "HEAD")?;
    let Some(graph) = store::read(&db, &scope, commit.as_str())? else {
        return Ok(false);
    };
    validate_snapshot(&graph)?;
    Ok(graph.stale_tests.contains(case))
}

fn validate_snapshot(graph: &Snapshot) -> Result<(), String> {
    let mut expected = graph.clone();
    expected.seal()?;
    if graph.revision != expected.revision {
        return Err("Knowledge graph revision does not match its content.".into());
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn evaluation_rules(
    mut graph: Snapshot,
    rules: impl IntoIterator<Item = RuleBinding>,
) -> Snapshot {
    graph
        .rules
        .extend(rules.into_iter().map(|rule| (rule.id.clone(), rule)));
    attach_business(&mut graph);
    graph.seal().expect("seal evaluation graph");
    graph
}

fn sync(
    db: &Path,
    mut next: Snapshot,
    rules: impl IntoIterator<Item = RuleBinding>,
    tests: impl IntoIterator<Item = TestBinding>,
    evidence: impl IntoIterator<Item = CoverageBinding>,
    verify_current: impl FnOnce() -> Result<(), String>,
) -> Result<Snapshot, String> {
    for rule in rules {
        if rule.id.is_empty()
            || rule.story.is_empty()
            || rule.ba_version.is_empty()
            || !digest_valid(&rule.hash)
        {
            return Err(
                "A rule mapping requires content hash, rule ID, BA version and story.".into(),
            );
        }
        if next.rules.insert(rule.id.clone(), rule).is_some() {
            return Err("Duplicate knowledge graph rule ID.".into());
        }
    }
    for test in tests {
        if test.id.is_empty()
            || !digest_valid(&test.version)
            || !digest_valid(&test.fixture_hash)
            || !digest_valid(&test.rule_hash)
            || !next.rules.contains_key(&test.rule_id)
            || next.tests.insert(test.id.clone(), test).is_some()
        {
            return Err("Invalid or duplicate versioned test binding.".into());
        }
    }
    for record in evidence {
        if !digest_valid(&record.artifact_hash)
            || !next.tests.contains_key(&record.case_id)
            || next
                .coverage
                .insert(record.case_id.clone(), record)
                .is_some()
        {
            return Err("Invalid or duplicate run-evidence binding.".into());
        }
    }
    let scope = next.scope.clone();
    let commit = next.commit.clone();
    store::update(db, &scope, &commit, |previous| {
        if let Some(prior) = previous {
            validate_snapshot(&prior)?;
            invalidate(&prior, &mut next);
        }
        attach_business(&mut next);
        next.seal()?;
        verify_current()?;
        Ok(next)
    })
}

fn invalidate(prior: &Snapshot, next: &mut Snapshot) {
    next.stale_rules = prior.stale_rules.clone();
    next.stale_tests = prior.stale_tests.clone();
    next.stale_evidence = prior.stale_evidence.clone();
    for (id, previous) in &prior.rules {
        if next
            .rules
            .get(id)
            .is_some_and(|current| same_requirement(current, previous))
        {
            continue;
        }
        next.stale_rules.insert(id.clone());
        next.stale_tests.extend(previous.cases.iter().cloned());
        for test in prior.tests.values().filter(|test| &test.rule_id == id) {
            next.stale_tests.insert(test.id.clone());
            if let Some(record) = prior.coverage.get(&test.id) {
                next.stale_evidence.insert(record.artifact_hash.clone());
            }
        }
        if let Some(current) = next.rules.get(id) {
            next.stale_tests.extend(current.cases.iter().cloned());
        }
    }
    for (id, record) in &prior.coverage {
        if next.coverage.get(id) != Some(record) {
            next.stale_evidence.insert(record.artifact_hash.clone());
        }
    }
}

fn same_requirement(current: &RuleBinding, previous: &RuleBinding) -> bool {
    current.hash == previous.hash
        && current.approved == previous.approved
        && current.locator == previous.locator
        && current.story == previous.story
        && current.cases == previous.cases
        && current.jira == previous.jira
}

fn attach_business(graph: &mut Snapshot) {
    for rule in graph.rules.values().cloned().collect::<Vec<_>>() {
        let rule_id = format!("rule:{}", rule.id);
        let story_id = format!("story:{}", rule.story);
        graph.business_node(&rule_id, NodeKind::BusinessRule, &rule.id, Some(&rule.hash));
        graph.business_node(&story_id, NodeKind::UserStory, &rule.story, None);
        if let Some(key) = &rule.jira {
            let ticket = format!("jira:{key}");
            graph.business_node(&ticket, NodeKind::JiraTicket, key, None);
            graph.link(
                &ticket,
                &story_id,
                "describes",
                &rule.ba_version,
                Provenance::Inferred,
                !rule.approved,
            );
        }
        let stale = !rule.approved || graph.stale_rules.contains(&rule.id);
        let provenance = if rule.approved {
            Provenance::Observed
        } else {
            Provenance::Unknown
        };
        graph.link(
            &story_id,
            &rule_id,
            "specifies",
            &rule.ba_version,
            provenance,
            stale,
        );

        if let Some((path, name)) = rule.locator.split_once('#') {
            let matches: Vec<_> = graph
                .nodes
                .iter()
                .filter(|(_, node)| {
                    node.kind == NodeKind::Symbol
                        && node.path.as_deref() == Some(path)
                        && node.label == name
                })
                .map(|(id, _)| id.clone())
                .collect();
            if let [symbol] = matches.as_slice() {
                graph.link(
                    &rule_id,
                    symbol,
                    "maps_to_source",
                    &rule.locator,
                    Provenance::Inferred,
                    stale,
                );
            } else {
                graph.gap(
                    Some(path),
                    "The rule source locator has no unique committed symbol.",
                    true,
                );
            }
        } else {
            graph.gap(
                None,
                "A rule has no supported committed source locator.",
                true,
            );
        }
        for case in rule.cases {
            let test_id = format!("test:{case}");
            let binding = graph.tests.get(&case).cloned();
            let current = binding
                .as_ref()
                .is_some_and(|test| test.rule_hash == rule.hash && test.rule_id == rule.id);
            let test_stale = stale || !current || graph.stale_tests.contains(&case);
            graph.business_node(
                &test_id,
                NodeKind::TestCase,
                &case,
                binding.as_ref().map(|test| test.version.as_str()),
            );
            graph.link(
                &rule_id,
                &test_id,
                "covered_by",
                &rule.ba_version,
                provenance,
                test_stale,
            );
            if let Some(record) = graph.coverage.get(&case).cloned() {
                let evidence_id = format!("evidence:{}", record.artifact_hash);
                let fresh = !test_stale
                    && binding.as_ref().is_some_and(|test| {
                        record.commit == graph.commit
                            && record.fixture_hash == test.fixture_hash
                            && record.test_version == test.version
                            && record.rule_hash == test.rule_hash
                    })
                    && !graph.stale_evidence.contains(&record.artifact_hash);
                graph.business_node(
                    &evidence_id,
                    NodeKind::RunEvidence,
                    &format!("{case} · {:?}", record.outcome),
                    Some(&record.artifact_hash),
                );
                graph.link(
                    &test_id,
                    &evidence_id,
                    "has_evidence",
                    &record.artifact_hash,
                    Provenance::Observed,
                    !fresh,
                );
            }
        }
    }
}
