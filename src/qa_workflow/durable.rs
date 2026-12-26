//! Durable coordination for the registered synthetic order workflow.
mod store;

use crate::{gitops::func_diff, qa_catalog, qa_checks, runtime, tauri, types::OutcomeStatus};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::atomic::{AtomicU32, Ordering},
};
use store::Store;

const REPOSITORY: &str = "qa-forge-synthetic";
const STORY: &str = "ORD-01/order-submission";
const RESPONSE_BUDGET_MS: u64 = 15 * 60 * 1_000;
const EXECUTION_BUDGET_MS: u64 = 2 * 60 * 1_000;
const MAX_RETRIES: u8 = 2;
const TRIAGE_QUESTION: &str = "Does this Jira reference describe a defect?";
const SCOPE_QUESTION: &str = "Can this run use the registered synthetic order story?";
static RUN_SEQUENCE: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    content = "reference",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum EntryPoint {
    JiraTicket(String),
    Repository(String),
    UserStory(String),
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Triage,
    Scope,
    Requirements,
    Setup,
    Baseline,
    Execute,
    Complete,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ready,
    Waiting,
    Running,
    EvidenceCollected,
    Failed,
    Blocked,
    UnableToVerify,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointKind {
    TriageConfirmation,
    Clarification,
    BaApproval,
    FixtureIdentity,
    BuildIdentity,
    BaselineReproduction,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Checkpoint {
    pub kind: CheckpointKind,
    pub question: String,
    pub owner: String,
    pub requires_answer: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResponseSource {
    StudioOperator,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CheckpointResponse {
    pub checkpoint: CheckpointKind,
    pub answer: String,
    pub source: ResponseSource,
    pub reviewed_revision: u32,
    pub recorded_at_ms: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Bindings {
    pub commit_id: Option<String>,
    pub ba_version: Option<String>,
    pub rule_hash: Option<String>,
    pub graph_revision: Option<String>,
    pub test_plan_id: Option<String>,
    pub fixture_hash: Option<String>,
    pub build_digest: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CaseEvidence {
    pub variation: String,
    pub status: OutcomeStatus,
    pub run_id: String,
    pub artifact: String,
    pub artifact_sha256: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunContext {
    pub run_id: String,
    pub revision: u32,
    pub entry_point: EntryPoint,
    pub stage: Stage,
    pub status: Status,
    pub waiting_checkpoint: Option<Checkpoint>,
    pub escalation_deadline_ms: Option<u64>,
    pub retry_counts: BTreeMap<CheckpointKind, u8>,
    pub bindings: Bindings,
    pub responses: Vec<CheckpointResponse>,
    pub evidence: Vec<CaseEvidence>,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jira: Option<crate::jira::JiraRun>,
}

#[derive(Clone, Copy)]
struct Pending(CheckpointKind, &'static str);

impl Pending {
    fn checkpoint(self) -> Checkpoint {
        let (owner, requires_answer) = match self.0 {
            CheckpointKind::TriageConfirmation => ("QA reviewer", true),
            CheckpointKind::Clarification => ("QA operator", true),
            CheckpointKind::BaApproval => ("Business analyst", false),
            _ => ("QA operator", false),
        };
        Checkpoint {
            kind: self.0,
            question: self.1.into(),
            owner: owner.into(),
            requires_answer,
        }
    }
}

trait Checks {
    fn approval(&self) -> Result<(String, String), Pending>;
    fn setup(&self) -> Result<(String, String, String), Pending>;
    fn execute(&self, bindings: &Bindings) -> Result<Vec<CaseEvidence>, String>;
}

struct OrderChecks;

impl Checks for OrderChecks {
    fn approval(&self) -> Result<(String, String), Pending> {
        qa_catalog::approved_order_rule()
            .map(|review| (review.rule.ba_version, review.rule_hash))
            .map_err(|_| {
                Pending(
                    CheckpointKind::BaApproval,
                    "Approve the current typed order rule in the BA Workspace, then recheck.",
                )
            })
    }

    fn setup(&self) -> Result<(String, String, String), Pending> {
        let repository = Path::new(env!("CARGO_MANIFEST_DIR"));
        let commit = func_diff::resolve_commit_oid_local(repository, "HEAD").map_err(|_| {
            Pending(
                CheckpointKind::BuildIdentity,
                "Restore the repository revision so the build can be identified.",
            )
        })?;
        let build = tauri::order_build().map_err(|_| {
            Pending(
                CheckpointKind::BuildIdentity,
                "Restore the registered Tauri fixture build and companion worker.",
            )
        })?;
        let fixture = tauri::order_fixture_hash().map_err(|_| {
            Pending(
                CheckpointKind::FixtureIdentity,
                "Restore the registered order fixture definition.",
            )
        })?;
        Ok((commit.as_str().into(), build, fixture))
    }

    fn execute(&self, bindings: &Bindings) -> Result<Vec<CaseEvidence>, String> {
        let Some((hash, (build, fixture))) = bindings.rule_hash.as_deref().zip(
            bindings
                .build_digest
                .as_deref()
                .zip(bindings.fixture_hash.as_deref()),
        ) else {
            return Err("Order rule and fixture bindings are required.".into());
        };
        let records = qa_checks::execute_bound_order(hash, build, fixture)?;
        let (commit, current_build, current_fixture) = self.setup().map_err(|pending| pending.1)?;
        if bindings.commit_id.as_deref() != Some(&commit)
            || current_build != build
            || current_fixture != fixture
        {
            return Err("The bound repository, build, or fixture changed during execution.".into());
        }
        Ok(records
            .into_iter()
            .map(|record| CaseEvidence {
                variation: record.variation,
                status: record.status,
                run_id: record.run_id,
                artifact: record.artifact,
                artifact_sha256: record.artifact_sha256,
            })
            .collect())
    }
}

fn open() -> Result<Store, String> {
    let dir = runtime::resolve_qa_data_subdir("business-workflow")?;
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let path = dir.join("runs.sqlite");
    if std::fs::canonicalize(&dir).map_err(|error| error.to_string())? != dir
        || (std::fs::symlink_metadata(&path).is_ok()
            && std::fs::canonicalize(&path).ok().as_ref() != Some(&path))
    {
        return Err("The workflow store is redirected.".into());
    }
    Store::open(&path)
}

pub fn start(entry: EntryPoint) -> Result<RunContext, String> {
    let now = runtime::epoch_ms_now();
    let seq = RUN_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    start_at(
        &mut open()?,
        format!("bdqa-{now}-{}-{seq}", std::process::id()),
        entry,
        now,
    )
}

pub fn list() -> Result<Vec<RunContext>, String> {
    list_kind(false)
}

pub(crate) fn list_kind(jira: bool) -> Result<Vec<RunContext>, String> {
    let mut db = open()?;
    let now = runtime::epoch_ms_now();
    db.list_ids(40, jira)?
        .into_iter()
        .map(|id| read_at(&mut db, &id, now))
        .collect()
}

pub(crate) fn start_jira(jira: crate::jira::JiraRun) -> Result<RunContext, String> {
    let now = runtime::epoch_ms_now();
    let seq = RUN_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let entry = EntryPoint::JiraTicket(jira.ticket.key.clone());
    let mut db = open()?;
    store_run(
        &mut db,
        format!("bdqa-{now}-{}-{seq}", std::process::id()),
        entry,
        now,
        Some(jira),
    )
}

pub(crate) fn update_jira(
    id: &str,
    revision: u32,
    change: impl FnOnce(&mut RunContext) -> Result<(), String>,
) -> Result<RunContext, String> {
    let mut db = open()?;
    let now = runtime::epoch_ms_now();
    let current = read_at(&mut db, id, now)?;
    if current.jira.is_none() || current.revision != revision {
        return Err("The Jira run changed. Reload the workspace.".into());
    }
    db.update(id, Some(revision), |run| {
        if expire(run, runtime::epoch_ms_now()) {
            return Ok(true);
        }
        change(run)?;
        Ok(true)
    })
}

pub(crate) fn read_jira(id: &str, revision: u32) -> Result<RunContext, String> {
    let mut db = open()?;
    let current = read_at(&mut db, id, runtime::epoch_ms_now())?;
    if current.jira.is_none() || current.revision != revision {
        return Err("The Jira run changed. Reload the workspace.".into());
    }
    Ok(current)
}

pub fn advance(
    id: &str,
    revision: u32,
    answer: Option<String>,
    source: ResponseSource,
) -> Result<RunContext, String> {
    runtime::validate_run_id(id)?;
    advance_at(
        &mut open()?,
        id,
        revision,
        answer,
        source,
        runtime::epoch_ms_now,
        &OrderChecks,
    )
}

fn start_at(
    db: &mut Store,
    run_id: String,
    entry_point: EntryPoint,
    now: u64,
) -> Result<RunContext, String> {
    store_run(db, run_id, entry_point, now, None)
}

fn store_run(
    db: &mut Store,
    run_id: String,
    entry_point: EntryPoint,
    now: u64,
    jira: Option<crate::jira::JiraRun>,
) -> Result<RunContext, String> {
    let stage = match &entry_point {
        EntryPoint::Repository(reference) if reference == REPOSITORY => Stage::Requirements,
        EntryPoint::UserStory(reference) if reference == STORY => Stage::Requirements,
        EntryPoint::Repository(reference) | EntryPoint::UserStory(reference)
            if (1..=96).contains(&reference.len()) && !reference.chars().any(char::is_control) =>
        {
            Stage::Scope
        }
        EntryPoint::JiraTicket(key) if valid_ticket(key) => Stage::Triage,
        _ => return Err("The entry point is invalid.".into()),
    };
    let mut run = RunContext {
        run_id,
        revision: 1,
        entry_point,
        stage,
        status: Status::Ready,
        waiting_checkpoint: None,
        escalation_deadline_ms: None,
        retry_counts: BTreeMap::new(),
        bindings: Bindings::default(),
        responses: vec![],
        evidence: vec![],
        detail: "Ready to check the run's prerequisites.".into(),
        jira,
    };
    match stage {
        Stage::Triage => wait(
            &mut run,
            Pending(CheckpointKind::TriageConfirmation, TRIAGE_QUESTION),
            now,
        ),
        Stage::Scope => wait(
            &mut run,
            Pending(CheckpointKind::Clarification, SCOPE_QUESTION),
            now,
        ),
        _ => {}
    }
    db.insert(&run)?;
    Ok(run)
}

fn valid_ticket(key: &str) -> bool {
    let Some((project, number)) = key.split_once('-') else {
        return false;
    };
    (1..=16).contains(&project.len())
        && project
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && (1..=10).contains(&number.len())
        && number.bytes().all(|c| c.is_ascii_digit())
        && !number.starts_with('0')
}

fn read_at(db: &mut Store, id: &str, now: u64) -> Result<RunContext, String> {
    let current = db.get(id)?;
    if current
        .escalation_deadline_ms
        .is_some_and(|deadline| now >= deadline)
    {
        return db.update(id, None, |run| Ok(expire(run, now)));
    }
    Ok(current)
}

fn expire(run: &mut RunContext, now: u64) -> bool {
    if run
        .escalation_deadline_ms
        .is_none_or(|deadline| now < deadline)
    {
        return false;
    }
    let (status, detail) = match run.status {
        Status::Waiting
            if run
                .waiting_checkpoint
                .as_ref()
                .is_some_and(|checkpoint| checkpoint.requires_answer) =>
        {
            (
                Status::Blocked,
                "The response deadline expired. The required decision remains unresolved.",
            )
        }
        Status::Waiting => (
            Status::UnableToVerify,
            "The evidence deadline expired before the prerequisite could be verified.",
        ),
        Status::Running => (
            Status::UnableToVerify,
            "Execution was interrupted or timed out. Start a new run to collect fresh evidence.",
        ),
        _ => return false,
    };
    terminal(run, status, detail);
    true
}

fn terminal(run: &mut RunContext, status: Status, detail: &str) {
    run.status = status;
    run.detail = detail.into();
    run.waiting_checkpoint = None;
    run.escalation_deadline_ms = None;
}

fn ready(run: &mut RunContext, stage: Stage, detail: &str) {
    terminal(run, Status::Ready, detail);
    run.stage = stage;
}

fn wait(run: &mut RunContext, pending: Pending, now: u64) {
    if run
        .waiting_checkpoint
        .as_ref()
        .map(|checkpoint| checkpoint.kind)
        != Some(pending.0)
    {
        run.escalation_deadline_ms = Some(now.saturating_add(RESPONSE_BUDGET_MS));
    }
    run.status = Status::Waiting;
    run.detail = pending.1.into();
    run.waiting_checkpoint = Some(pending.checkpoint());
}

fn advance_at(
    db: &mut Store,
    id: &str,
    revision: u32,
    answer: Option<String>,
    source: ResponseSource,
    clock: impl Fn() -> u64,
    checks: &impl Checks,
) -> Result<RunContext, String> {
    let now = clock();
    let current = read_at(db, id, now)?;
    if current.jira.is_some() {
        return Err("Use the Jira verification workspace to advance this run.".into());
    }
    if current.revision != revision {
        return Err("The run changed. Refresh before resuming.".into());
    }
    if !matches!(current.status, Status::Ready | Status::Waiting) {
        return Err("This run cannot be advanced.".into());
    }
    let answer = answer
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    if answer.is_some_and(|text| text.len() > 500 || text.chars().any(char::is_control)) {
        return Err("Answer in a single line of at most 500 bytes.".into());
    }
    let checkpoint = current.waiting_checkpoint.as_ref();
    if checkpoint.is_some_and(|checkpoint| checkpoint.requires_answer) && answer.is_none() {
        return Err("The checkpoint requires an answer.".into());
    }
    if answer.is_some() && checkpoint.is_none() {
        return Err("There is no checkpoint to answer.".into());
    }

    let decision = decide(&current, answer, checks);
    let updated = db.update(id, Some(revision), |run| {
        if expire(run, clock()) {
            return Ok(true);
        }
        let previous = run.waiting_checkpoint.as_ref().map(|checkpoint| checkpoint.kind);
        if let Some((checkpoint, answer)) = previous.zip(answer) {
            run.responses.push(CheckpointResponse {
                checkpoint, answer: answer.into(), source, reviewed_revision: revision, recorded_at_ms: now,
            });
        }
        match decision {
            Decision::Wait(pending) => {
                if let Some(previous) = previous {
                    let retries = run.retry_counts.entry(previous).or_default();
                    *retries = retries.saturating_add(1);
                    if *retries >= MAX_RETRIES {
                        terminal(run, if pending.checkpoint().requires_answer { Status::Blocked } else { Status::UnableToVerify },
                            "The checkpoint retry limit was reached. The prerequisite remains unresolved.");
                        return Ok(true);
                    }
                }
                wait(run, pending, now);
            }
            Decision::Ready(stage, detail) => ready(run, stage, detail),
            Decision::Approved(ba_version, rule_hash) => {
                run.bindings.ba_version = Some(ba_version);
                run.bindings.rule_hash = Some(rule_hash);
                ready(run, Stage::Setup, "Exact business-rule approval verified.");
            }
            Decision::Setup(commit, build, fixture) => {
                run.bindings.commit_id = Some(commit);
                run.bindings.build_digest = Some(build);
                run.bindings.fixture_hash = Some(fixture);
                ready(run, Stage::Execute, "Build and fixture bound. Run the registered synthetic check.");
            }
            Decision::Execute => {
                terminal(run, Status::Running, "The registered synthetic check is running.");
                run.escalation_deadline_ms = Some(clock().saturating_add(EXECUTION_BUDGET_MS));
            }
            Decision::Invalid => return Err("This run is already complete.".into()),
        }
        Ok(true)
    })?;

    if updated.status != Status::Running {
        return Ok(updated);
    }
    let result = checks.execute(&updated.bindings);
    db.update(id, Some(updated.revision), |run| {
        if !expire(run, clock()) {
            finish(run, result);
        }
        Ok(true)
    })
}

enum Decision {
    Wait(Pending),
    Ready(Stage, &'static str),
    Approved(String, String),
    Setup(String, String, String),
    Execute,
    Invalid,
}

fn decide(run: &RunContext, answer: Option<&str>, checks: &impl Checks) -> Decision {
    use CheckpointKind as Kind;
    use Decision::{Ready, Wait};
    match run.stage {
        Stage::Triage if answer == Some("valid_defect") => Ready(
            Stage::Baseline,
            "Defect triage recorded. Baseline evidence is required.",
        ),
        Stage::Triage => Wait(Pending(Kind::TriageConfirmation, TRIAGE_QUESTION)),
        Stage::Scope if answer == Some(STORY) => Ready(
            Stage::Requirements,
            "The registered synthetic order story was selected.",
        ),
        Stage::Scope => Wait(Pending(Kind::Clarification, SCOPE_QUESTION)),
        Stage::Baseline => Wait(Pending(
            Kind::BaselineReproduction,
            "Jira baseline reproduction has no registered adapter in this phase.",
        )),
        Stage::Requirements => match checks.approval() {
            Ok((version, hash)) => Decision::Approved(version, hash),
            Err(pending) => Wait(pending),
        },
        Stage::Setup => match checks.setup() {
            Ok((commit, build, fixture)) => Decision::Setup(commit, build, fixture),
            Err(pending) => Wait(pending),
        },
        Stage::Execute => {
            let (version, hash) = match checks.approval() {
                Ok(approval) => approval,
                Err(pending) => return Wait(pending),
            };
            if run.bindings.ba_version.as_deref() != Some(&version)
                || run.bindings.rule_hash.as_deref() != Some(&hash)
            {
                return Wait(Pending(
                    Kind::BaApproval,
                    "The approved rule changed. Restore the exact approval or start a new run.",
                ));
            }
            match checks.setup() {
                Ok((commit, build, _))
                    if run.bindings.commit_id.as_deref() != Some(&commit)
                        || run.bindings.build_digest.as_deref() != Some(&build) =>
                {
                    Wait(Pending(
                        Kind::BuildIdentity,
                        "The repository or build changed. Restore the pinned inputs or start a new run.",
                    ))
                }
                Ok((_, _, fixture)) if run.bindings.fixture_hash.as_deref() != Some(&fixture) => {
                    Wait(Pending(
                        Kind::FixtureIdentity,
                        "The fixture changed. Restore the pinned fixture or start a new run.",
                    ))
                }
                Ok(_) => Decision::Execute,
                Err(pending) => Wait(pending),
            }
        }
        Stage::Complete => Decision::Invalid,
    }
}

fn finish(run: &mut RunContext, result: Result<Vec<CaseEvidence>, String>) {
    run.stage = Stage::Complete;
    let Ok(evidence) = result else {
        terminal(
            run,
            Status::UnableToVerify,
            "The order check could not collect bound evidence.",
        );
        return;
    };
    let ordered_cases = evidence
        .iter()
        .map(|item| item.variation.as_str())
        .eq(qa_checks::ORDER_VARIATIONS);
    let same_run = evidence.first().is_some_and(|first| {
        !first.run_id.is_empty() && evidence.iter().all(|item| item.run_id == first.run_id)
    });
    let (status, detail) = if !ordered_cases
        || !same_run
        || evidence
            .iter()
            .any(|item| !matches!(item.status, OutcomeStatus::Passed | OutcomeStatus::Failed))
    {
        (
            Status::UnableToVerify,
            "The order check produced incomplete evidence.",
        )
    } else if evidence.iter().any(|item| {
        let expected = if item.variation == "wrong_durable_total" {
            OutcomeStatus::Failed
        } else {
            OutcomeStatus::Passed
        };
        item.status != expected
    }) {
        (
            Status::Failed,
            "The synthetic order check did not meet its expected outcomes.",
        )
    } else {
        (
            Status::EvidenceCollected,
            "Synthetic order evidence collected. A release verdict requires additional evidence.",
        )
    };
    run.evidence = evidence;
    terminal(run, status, detail);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, path::PathBuf, sync::Barrier};

    #[derive(Default)]
    struct SyntheticChecks {
        approved: Cell<bool>,
        wrong_fixture: Cell<bool>,
        executions: Cell<usize>,
    }

    impl Checks for SyntheticChecks {
        fn approval(&self) -> Result<(String, String), Pending> {
            self.approved
                .get()
                .then(|| ("ba@1".into(), "rule-hash".into()))
                .ok_or(Pending(CheckpointKind::BaApproval, "BA approval required."))
        }

        fn setup(&self) -> Result<(String, String, String), Pending> {
            let fixture = if self.wrong_fixture.get() {
                "replacement"
            } else {
                "fixture"
            };
            Ok(("commit".into(), "build".into(), fixture.into()))
        }

        fn execute(&self, bindings: &Bindings) -> Result<Vec<CaseEvidence>, String> {
            assert_eq!(bindings.fixture_hash.as_deref(), Some("fixture"));
            assert_eq!(bindings.rule_hash.as_deref(), Some("rule-hash"));
            self.executions.set(self.executions.get() + 1);
            Ok(qa_checks::ORDER_VARIATIONS
                .into_iter()
                .map(|variation| CaseEvidence {
                    variation: variation.into(),
                    status: if variation == "wrong_durable_total" {
                        OutcomeStatus::Failed
                    } else {
                        OutcomeStatus::Passed
                    },
                    run_id: "synthetic-evidence".into(),
                    artifact: format!("{variation}.json"),
                    artifact_sha256: "0".repeat(64),
                })
                .collect())
        }
    }

    struct TempDb(PathBuf);

    impl TempDb {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!(
                "bdqa-orchestration-{}-{}.sqlite",
                std::process::id(),
                RUN_SEQUENCE.fetch_add(1, Ordering::Relaxed)
            )))
        }
        fn open(&self) -> Store {
            Store::open(&self.0).expect("temporary run store")
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn submit(
        db: &mut Store,
        run: &RunContext,
        answer: Option<&str>,
        now: u64,
        checks: &impl Checks,
    ) -> Result<RunContext, String> {
        advance_at(
            db,
            &run.run_id,
            run.revision,
            answer.map(str::to_owned),
            ResponseSource::StudioOperator,
            || now,
            checks,
        )
    }

    #[test]
    fn reopens_and_resumes_exact_stage_without_accepting_a_claimed_approval() -> Result<(), String>
    {
        let temp = TempDb::new();
        let checks = SyntheticChecks::default();
        let waiting = {
            let mut db = temp.open();
            let run = start_at(
                &mut db,
                "reopen".into(),
                EntryPoint::UserStory("details-needed".into()),
                100,
            )?;
            assert!(submit(&mut db, &run, None, 110, &checks).is_err());
            run
        };
        let mut db = temp.open();
        let saved = read_at(&mut db, "reopen", 120)?;
        assert_eq!(saved.stage, Stage::Scope);
        assert_eq!(saved.revision, waiting.revision);
        let requirements = submit(&mut db, &saved, Some(STORY), 120, &checks)?;
        assert_eq!(requirements.stage, Stage::Requirements);
        assert_eq!(
            requirements.responses[0].source,
            ResponseSource::StudioOperator
        );
        assert!(submit(&mut db, &saved, Some(STORY), 121, &checks).is_err());
        let ba_waiting = submit(&mut db, &requirements, None, 130, &checks)?;
        let still_waiting = submit(&mut db, &ba_waiting, Some("Approved"), 140, &checks)?;
        assert_eq!(still_waiting.stage, Stage::Requirements);
        assert_eq!(still_waiting.status, Status::Waiting);
        assert!(still_waiting.bindings.rule_hash.is_none());

        checks.approved.set(true);
        let setup = submit(&mut db, &still_waiting, None, 150, &checks)?;
        let execute = submit(&mut db, &setup, None, 160, &checks)?;
        assert_eq!(execute.stage, Stage::Execute);
        checks.wrong_fixture.set(true);
        let identity = submit(&mut db, &execute, None, 170, &checks)?;
        assert_eq!(identity.stage, Stage::Execute);
        assert_eq!(
            identity.waiting_checkpoint.unwrap().kind,
            CheckpointKind::FixtureIdentity
        );
        assert_eq!(checks.executions.get(), 0);
        checks.wrong_fixture.set(false);
        let reopened = read_at(&mut temp.open(), "reopen", 180)?;
        let complete = submit(&mut db, &reopened, None, 185, &checks)?;
        assert_eq!(complete.status, Status::EvidenceCollected);
        assert_eq!(complete.evidence.len(), 5);
        assert!(
            complete.bindings.graph_revision.is_none() && complete.bindings.test_plan_id.is_none()
        );
        assert!(submit(&mut db, &reopened, None, 190, &checks).is_err());
        assert_eq!(checks.executions.get(), 1);
        Ok(())
    }

    #[test]
    fn unanswered_checkpoint_expires_and_evidence_retry_is_bounded() -> Result<(), String> {
        let temp = TempDb::new();
        let mut db = temp.open();
        let checks = SyntheticChecks::default();
        let run = start_at(
            &mut db,
            "triage".into(),
            EntryPoint::JiraTicket("QA-123".into()),
            100,
        )?;
        let deadline = run.escalation_deadline_ms.unwrap();
        assert!(submit(&mut db, &run, Some("valid_defect"), deadline, &checks).is_err());
        assert_eq!(
            read_at(&mut db, "triage", deadline)?.status,
            Status::Blocked
        );
        let repo = start_at(
            &mut db,
            "repo".into(),
            EntryPoint::Repository(REPOSITORY.into()),
            200,
        )?;
        let pending = submit(&mut db, &repo, None, 210, &checks)?;
        let retry = submit(&mut db, &pending, None, 220, &checks)?;
        assert_eq!(retry.escalation_deadline_ms, pending.escalation_deadline_ms);
        let exhausted = submit(&mut db, &retry, None, 230, &checks)?;
        assert_eq!(exhausted.status, Status::UnableToVerify);
        assert_eq!(
            exhausted.retry_counts[&CheckpointKind::BaApproval],
            MAX_RETRIES
        );
        Ok(())
    }

    #[test]
    fn concurrent_resume_consumes_one_revision_and_jira_baseline_stays_blocked()
    -> Result<(), String> {
        let temp = TempDb::new();
        let mut db = temp.open();
        let run = start_at(
            &mut db,
            "competing".into(),
            EntryPoint::JiraTicket("QA-42".into()),
            100,
        )?;
        let barrier = Barrier::new(2);
        let results = std::thread::scope(|scope| {
            let action = || {
                let mut connection = temp.open();
                barrier.wait();
                submit(
                    &mut connection,
                    &run,
                    Some("valid_defect"),
                    120,
                    &SyntheticChecks::default(),
                )
            };
            let first = scope.spawn(action);
            let second = scope.spawn(action);
            [first.join().unwrap(), second.join().unwrap()]
        });
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        let saved = read_at(&mut db, &run.run_id, 121)?;
        assert_eq!(saved.responses.len(), 1);
        assert_eq!(saved.stage, Stage::Baseline);
        let pending = submit(&mut db, &saved, None, 130, &SyntheticChecks::default())?;
        assert_eq!(
            pending.waiting_checkpoint.as_ref().unwrap().kind,
            CheckpointKind::BaselineReproduction
        );
        let expired = read_at(
            &mut db,
            &run.run_id,
            pending.escalation_deadline_ms.unwrap(),
        )?;
        assert_eq!(expired.status, Status::UnableToVerify);
        assert!(expired.evidence.is_empty());
        Ok(())
    }

    #[test]
    fn interrupted_execution_is_never_replayed() -> Result<(), String> {
        let temp = TempDb::new();
        let mut db = temp.open();
        let run = start_at(
            &mut db,
            "interrupted".into(),
            EntryPoint::Repository(REPOSITORY.into()),
            100,
        )?;
        db.update(&run.run_id, Some(run.revision), |stored| {
            stored.stage = Stage::Execute;
            stored.status = Status::Running;
            stored.escalation_deadline_ms = Some(123);
            Ok(true)
        })?;
        drop(db);
        let mut db = temp.open();
        let recovered = read_at(&mut db, &run.run_id, 123)?;
        assert_eq!(recovered.status, Status::UnableToVerify);
        let checks = SyntheticChecks::default();
        assert!(submit(&mut db, &recovered, None, 124, &checks).is_err());
        assert_eq!(checks.executions.get(), 0);
        Ok(())
    }
}
