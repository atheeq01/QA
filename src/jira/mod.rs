//! Fixture-based Jira triage, pinned build replay and independent verification.
mod fixture;
mod intake;
#[cfg(test)]
mod tests;
mod verifier;

pub use fixture::BuildIdentity;
pub use intake::{Disposition, Ticket, Triaged, parse_ticket, suggest};
pub use verifier::{CaseFinding, SideReport, Verification};

use crate::{
    gitops::{func_diff, types::GitOid},
    qa_catalog::{self, OrderRuleReview},
    qa_workflow::durable::{
        self, Checkpoint, CheckpointKind, CheckpointResponse, ResponseSource, RunContext, Stage,
        Status,
    },
    rules::Verdict,
    runtime,
};
use fixture::{Build, RawEvidence};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const RESPONSE_MS: u64 = 15 * 60 * 1_000;
const RUN_MS: u64 = 120_000;
const RETRIES: u8 = 2;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BuildPair {
    pub repository_id: String,
    pub baseline_commit: String,
    pub candidate_commit: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct JiraRun {
    pub ticket: Ticket,
    pub triage: Triaged,
    pub confirmed: Option<Disposition>,
    pub pair: Option<BuildPair>,
    pub approved_story: Option<String>,
    pub draft_story: Option<String>,
    pub report: Option<Verification>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyRequest {
    pub repository_id: String,
    pub baseline: String,
    pub candidate: String,
    pub reporter_note: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct FixtureContract {
    pub artifact_path: &'static str,
    pub target: String,
    pub story_id: String,
    pub rule_hash: String,
    pub cases: Vec<String>,
}

pub fn intake(raw: &str) -> Result<RunContext, String> {
    let ticket = parse_ticket(raw)?;
    let triage = suggest(&ticket);
    durable::start_jira(JiraRun {
        ticket,
        triage,
        confirmed: None,
        pair: None,
        approved_story: None,
        draft_story: None,
        report: None,
    })
}

pub fn list() -> Result<Vec<RunContext>, String> {
    durable::list_kind(true)
}

pub fn fixture_contract(id: &str, revision: u32) -> Result<FixtureContract, String> {
    let run = durable::read_jira(id, revision)?;
    if run.jira.and_then(|jira| jira.confirmed) != Some(Disposition::ValidDefect) {
        return Err("Confirm defect triage before reading the fixture contract.".into());
    }
    let review = qa_catalog::jira_rule_review()?;
    Ok(FixtureContract {
        artifact_path: fixture::BUILD_PATH,
        target: review.rule.target,
        story_id: review.rule.story_id,
        rule_hash: review.rule_hash,
        cases: review
            .rule
            .worked_examples
            .into_iter()
            .map(|example| example.name)
            .collect(),
    })
}

pub fn rule_for_review(id: &str, revision: u32) -> Result<OrderRuleReview, String> {
    let run = durable::read_jira(id, revision)?;
    if run.status != Status::Waiting
        || run.waiting_checkpoint.as_ref().map(|point| point.kind)
            != Some(CheckpointKind::BaApproval)
        || run.jira.as_ref().and_then(|jira| jira.confirmed) != Some(Disposition::ValidDefect)
    {
        return Err("A confirmed Jira defect must be waiting at the approval checkpoint.".into());
    }
    qa_catalog::jira_rule_review()
}

pub fn confirm_triage(
    id: &str,
    revision: u32,
    disposition: Disposition,
) -> Result<RunContext, String> {
    durable::update_jira(id, revision, |run| {
        if run.stage != Stage::Triage || run.status != Status::Waiting {
            return Err("This run is not waiting for a triage decision.".into());
        }
        let jira = run.jira.as_mut().ok_or("This is not a Jira run.")?;
        if matches!(
            disposition,
            Disposition::ValidDefect | Disposition::Duplicate
        ) && disposition != jira.triage.suggestion
        {
            return Err("The ticket record lacks support for that triage disposition.".into());
        }
        jira.confirmed = Some(disposition);
        add_response(
            run,
            CheckpointKind::TriageConfirmation,
            format!("{disposition:?}"),
        );
        if disposition == Disposition::ValidDefect {
            run.stage = Stage::Requirements;
            set_status(
                run,
                Status::Ready,
                "Defect confirmed. Select a registered synthetic build pair.",
            );
        } else {
            set_status(
                run,
                Status::Blocked,
                "This disposition requires human triage outside fix verification.",
            );
        }
        Ok(())
    })
}

pub fn verify(id: &str, revision: u32, request: VerifyRequest) -> Result<RunContext, String> {
    let previous = durable::read_jira(id, revision)?;
    let note = request
        .reporter_note
        .as_ref()
        .map(|note| crate::defects::scrub_defect_text(note))
        .filter(|note| !note.trim().is_empty());
    if note
        .as_ref()
        .is_some_and(|note| note.len() > 500 || note.chars().any(char::is_control))
    {
        return Err("Enter one sanitized line of at most 500 bytes.".into());
    }
    let claimed = durable::update_jira(id, revision, |run| {
        let jira = run.jira.as_ref().ok_or("This is not a Jira run.")?;
        if jira.confirmed != Some(Disposition::ValidDefect)
            || !matches!(run.status, Status::Ready | Status::Waiting)
        {
            return Err("Confirm a supported defect before attempting verification.".into());
        }
        if let Some(checkpoint) = &run.waiting_checkpoint {
            let kind = checkpoint.kind;
            if checkpoint.requires_answer && note.is_none() {
                return Err("Record the reporter response before retrying reproduction.".into());
            }
            let attempts = run.retry_counts.entry(kind).or_default();
            if *attempts >= RETRIES {
                set_status(
                    run,
                    Status::UnableToVerify,
                    "The checkpoint retry budget is exhausted.",
                );
                return Ok(());
            }
            *attempts += 1;
            if let Some(note) = &note {
                add_response(run, kind, note.clone());
            }
        }
        run.stage = Stage::Baseline;
        set_status(
            run,
            Status::Running,
            "Verifying the approved rule and pinned baseline build.",
        );
        run.escalation_deadline_ms = Some(runtime::epoch_ms_now().saturating_add(RUN_MS));
        Ok(())
    })?;
    if claimed.status != Status::Running {
        return Ok(claimed);
    }

    let mut result = execute(&claimed, request);
    durable::update_jira(id, claimed.revision, |run| {
        let jira = run.jira.as_mut().ok_or("This is not a Jira run.")?;
        jira.pair = result.pair.take().or_else(|| jira.pair.take());
        jira.approved_story = result.approved_story.take();
        jira.draft_story = result.draft_story.take();
        let verdict = result.report.verdict;
        let detail = result.report.detail.clone();
        jira.report = Some(result.report);
        if let Some(rule_hash) = result.rule_hash {
            run.bindings.rule_hash = Some(rule_hash);
            run.bindings.ba_version = result.ba_version;
        }
        run.bindings.fixture_hash = result.fixture_hash;
        match result.wait {
            Some(kind) => {
                run.stage = if kind == CheckpointKind::BaApproval {
                    Stage::Requirements
                } else {
                    Stage::Baseline
                };
                if run.retry_counts.get(&kind).copied().unwrap_or(0) >= RETRIES {
                    set_status(run, Status::UnableToVerify, &detail);
                } else {
                    set_status(run, Status::Waiting, &detail);
                    let requires_answer = kind == CheckpointKind::BaselineReproduction;
                    run.waiting_checkpoint = Some(Checkpoint {
                        kind,
                        question: detail,
                        owner: if requires_answer {
                            "Reporter"
                        } else if kind == CheckpointKind::BaApproval {
                            "Business analyst"
                        } else {
                            "QA operator"
                        }
                        .into(),
                        requires_answer,
                    });
                    run.escalation_deadline_ms = if previous
                        .waiting_checkpoint
                        .as_ref()
                        .is_some_and(|point| point.kind == kind)
                    {
                        previous.escalation_deadline_ms
                    } else {
                        Some(runtime::epoch_ms_now().saturating_add(RESPONSE_MS))
                    };
                }
            }
            None => {
                run.stage = Stage::Complete;
                let status = match verdict {
                    Verdict::Verified => Status::EvidenceCollected,
                    Verdict::Failed => Status::Failed,
                    Verdict::UnableToVerify => Status::UnableToVerify,
                };
                set_status(run, status, &detail);
            }
        }
        Ok(())
    })
}

fn add_response(run: &mut RunContext, checkpoint: CheckpointKind, answer: String) {
    run.responses.push(CheckpointResponse {
        checkpoint,
        answer,
        source: ResponseSource::StudioOperator,
        reviewed_revision: run.revision,
        recorded_at_ms: runtime::epoch_ms_now(),
    });
}

fn set_status(run: &mut RunContext, status: Status, detail: &str) {
    run.status = status;
    run.detail = detail.into();
    run.waiting_checkpoint = None;
    run.escalation_deadline_ms = None;
}

struct Attempt {
    pair: Option<BuildPair>,
    approved_story: Option<String>,
    draft_story: Option<String>,
    rule_hash: Option<String>,
    ba_version: Option<String>,
    fixture_hash: Option<String>,
    report: Verification,
    wait: Option<CheckpointKind>,
}

fn execute(run: &RunContext, request: VerifyRequest) -> Attempt {
    let mut attempt = Attempt {
        pair: None,
        approved_story: None,
        draft_story: None,
        rule_hash: None,
        ba_version: None,
        fixture_hash: None,
        report: Verification::unable("Verification prerequisites are unresolved."),
        wait: None,
    };
    let result = try_execute(run, request, &mut attempt);
    if let Err((kind, reason)) = result {
        attempt.wait = Some(kind);
        attempt.report.detail = reason;
    }
    attempt
}

type Block = (CheckpointKind, String);

fn try_execute(
    run: &RunContext,
    request: VerifyRequest,
    attempt: &mut Attempt,
) -> Result<(), Block> {
    let jira = run.jira.as_ref().ok_or((
        CheckpointKind::Clarification,
        "Jira intake required.".into(),
    ))?;
    let review =
        qa_catalog::jira_rule_review().map_err(|error| (CheckpointKind::BaApproval, error))?;
    let base_request =
        resolve_pair(jira, request).map_err(|error| (CheckpointKind::BuildIdentity, error))?;
    let (repo, pair) = base_request;
    attempt.pair = Some(pair.clone());
    let baseline = load_build(&repo, &pair.baseline_commit, &jira.ticket.key, &review);
    let baseline = match baseline {
        Ok(build) => build,
        Err(reason) => {
            attempt.draft_story = Some(format!(
                "As a fixture user affected by {}, I need the reported behavior checked against an approved expectation and repeatable scenario.",
                jira.ticket.key
            ));
            return Err((CheckpointKind::FixtureIdentity, reason));
        }
    };
    if !review.approved {
        return Err((
            CheckpointKind::BaApproval,
            "Approve the exact Jira fixture rule, then recheck the pinned pair.".into(),
        ));
    }
    attempt.approved_story = Some(review.rule.story_id.clone());
    attempt.rule_hash = Some(review.rule_hash.clone());
    attempt.ba_version = Some(review.rule.ba_version.clone());
    let fixture_hash = fixture::fixture_hash(&review.rule, baseline.defect_case())
        .map_err(|error| (CheckpointKind::FixtureIdentity, error))?;
    attempt.fixture_hash = Some(fixture_hash.clone());

    let folder = evidence_folder(&run.run_id, run.revision)
        .map_err(|error| (CheckpointKind::FixtureIdentity, error))?;
    let (result, waiting) = replay(
        &review,
        &fixture_hash,
        &baseline,
        || load_build(&repo, &pair.candidate_commit, &jira.ticket.key, &review),
        &folder,
        &format!("{}-{}", run.run_id, run.revision),
        fixture::capture,
        || revalidate(&review),
    );
    attempt.report = result;
    attempt.wait = waiting;
    Ok(())
}

fn resolve_pair(jira: &JiraRun, request: VerifyRequest) -> Result<(PathBuf, BuildPair), String> {
    let repo = crate::workspace::resolve_registered(&request.repository_id)?;
    if !crate::workspace::has_git_directory(&repo) {
        return Err("The selected fixture must have a local Git repository.".into());
    }
    let baseline = func_diff::resolve_commit_oid_local(&repo, &request.baseline)?;
    let candidate = func_diff::resolve_commit_oid_local(&repo, &request.candidate)?;
    if baseline == candidate {
        return Err("Select distinct baseline and candidate commits.".into());
    }
    let pair = BuildPair {
        repository_id: request.repository_id,
        baseline_commit: baseline.as_str().into(),
        candidate_commit: candidate.as_str().into(),
    };
    if jira.pair.as_ref().is_some_and(|old| old != &pair) {
        return Err(
            "A pinned build pair changed. Start a new Jira run for different commits.".into(),
        );
    }
    Ok((repo, pair))
}

fn load_build(
    repo: &Path,
    commit: &str,
    ticket: &str,
    review: &OrderRuleReview,
) -> Result<Build, String> {
    Build::load(
        repo,
        GitOid::parse(commit)?,
        ticket,
        &review.rule,
        &review.rule_hash,
    )
}

fn revalidate(review: &OrderRuleReview) -> Result<(), String> {
    let current = qa_catalog::jira_rule_review()?;
    if !current.approved || current.rule_hash != review.rule_hash {
        return Err("Jira fixture approval changed during verification.".into());
    }
    Ok(())
}

fn evidence_folder(run_id: &str, revision: u32) -> Result<PathBuf, String> {
    runtime::validate_run_id(run_id)?;
    let root = runtime::resolve_qa_data_subdir("jira-verification")?;
    fs::create_dir_all(&root).map_err(|err| err.to_string())?;
    if fs::canonicalize(&root).map_err(|err| err.to_string())? != root {
        return Err("Jira evidence directory is redirected.".into());
    }
    let dir = root.join(format!("{run_id}-{revision}"));
    fs::create_dir(&dir).map_err(|err| err.to_string())?;
    Ok(dir)
}

fn persist_and_review(
    review: &OrderRuleReview,
    fixture_hash: &str,
    identity: &BuildIdentity,
    raw: &RawEvidence,
    path: &Path,
) -> Result<SideReport, String> {
    let bytes = serde_json::to_vec(raw).map_err(|err| err.to_string())?;
    if bytes.len() > fixture::MAX_CAPTURE_BYTES {
        return Err("Raw Jira evidence exceeds its byte limit.".into());
    }
    let hash = crate::invoice::sha256(&bytes);
    crate::cli::write_atomic_bytes(path, &bytes)?;
    let mut recorded = Vec::new();
    fs::File::open(path)
        .map_err(|err| err.to_string())?
        .take(fixture::MAX_CAPTURE_BYTES as u64 + 1)
        .read_to_end(&mut recorded)
        .map_err(|err| err.to_string())?;
    if crate::invoice::sha256(&recorded) != hash {
        return Err("Raw Jira evidence changed after capture.".into());
    }
    let raw = serde_json::from_slice(&recorded).map_err(|err| err.to_string())?;
    verifier::verify_side(
        &review.rule,
        &review.rule_hash,
        fixture_hash,
        identity,
        &raw,
        path.to_string_lossy().into_owned(),
        hash,
    )
}

#[allow(clippy::too_many_arguments)]
fn replay(
    review: &OrderRuleReview,
    fixture_hash: &str,
    baseline: &Build,
    candidate: impl FnOnce() -> Result<Build, String>,
    folder: &Path,
    run: &str,
    mut capture: impl FnMut(&Build, &str, &Path, &str) -> Result<RawEvidence, String>,
    check_approval: impl Fn() -> Result<(), String>,
) -> (Verification, Option<CheckpointKind>) {
    let mut result = Verification::unable("Required evidence was unavailable.");
    let mut side = |build: &Build, name: &str| {
        let run_id = format!("{run}-{name}");
        let identity = build.identity(&run_id);
        let raw = capture(build, &run_id, folder, fixture_hash)?;
        persist_and_review(
            review,
            fixture_hash,
            &identity,
            &raw,
            &folder.join(format!("{name}.json")),
        )
    };
    let outcome = (|| -> Result<(SideReport, SideReport), Block> {
        check_approval().map_err(|error| (CheckpointKind::BaApproval, error))?;
        let base =
            side(baseline, "baseline").map_err(|error| (CheckpointKind::BuildIdentity, error))?;
        result.baseline = Some(base.clone());
        if !verifier::reproduced(&base, baseline.defect_case()) {
            return Err((CheckpointKind::BaselineReproduction,
                "The baseline did not reproduce the linked case. Ask the reporter for sanitized steps, role, fixture and version, then retry.".into()));
        }
        check_approval().map_err(|error| (CheckpointKind::BaApproval, error))?;
        let candidate = candidate().map_err(|error| (CheckpointKind::BuildIdentity, error))?;
        if candidate.defect_case() != baseline.defect_case()
            || candidate.commit == baseline.commit
            || candidate.identity("candidate").artifact_sha256
                == baseline.identity("baseline").artifact_sha256
        {
            return Err((
                CheckpointKind::BuildIdentity,
                "Candidate artifact must be distinct and use the same defect scenario.".into(),
            ));
        }
        let observed = side(&candidate, "candidate")
            .map_err(|error| (CheckpointKind::BuildIdentity, error))?;
        result.candidate = Some(observed.clone());
        check_approval().map_err(|error| (CheckpointKind::BaApproval, error))?;
        Ok((base, observed))
    })();
    match outcome {
        Ok((base, candidate)) => (
            verifier::compare_pair(base, candidate, baseline.defect_case()),
            None,
        ),
        Err((kind, reason)) => {
            result.detail = reason;
            (result, Some(kind))
        }
    }
}
