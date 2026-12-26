use std::time::Instant;

use serde::Serialize;

use crate::rules::Verdict;

use super::{Action, Draft, TestCase, TestStep};

const MAX_ACTOR_LEN: usize = 128;

/// Outcome reported by the host runtime for each executed test step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StepObservation {
    Observed,
    Oracle(Verdict),
}

/// Serializable audit record returned after strict, verified plan execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ExecutionAudit {
    pub actor: String,
    pub digest: String,
    pub step_count: usize,
}

/// An approved, immutable test plan bound to its verified digest and approving actor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReviewedPlan {
    case: TestCase,
    digest: String,
    actor: String,
}

impl ReviewedPlan {
    /// Approves `draft` after verifying integrity, unchanged `current` plan,
    /// terminal oracle placement, and a valid confirming actor.
    pub(crate) fn approve(
        draft: &Draft,
        current: &Draft,
        confirm: impl FnOnce(&Draft) -> Result<String, String>,
    ) -> Result<Self, String> {
        approve(draft, current, confirm)
    }

    /// Replays the exact approved plan against `current` before `deadline`.
    pub(crate) fn execute(
        &self,
        current: &Draft,
        deadline: Instant,
        mut run_step: impl FnMut(&TestStep) -> Result<StepObservation, String>,
    ) -> Result<ExecutionAudit, String> {
        ensure_within_deadline(deadline, "before execution")?;

        let current_digest = verify_draft_integrity(current)?;
        if current_digest != self.digest || current.case != self.case {
            return Err("current plan does not match approved plan".to_string());
        }
        validate_terminal_oracle(&self.case)?;

        let total_steps = self.case.steps.len();
        let mut executed_steps = 0usize;
        let mut terminal_verified = false;

        for (idx, step) in self.case.steps.iter().enumerate() {
            ensure_within_deadline(deadline, &format!("before step {}", step.id))?;
            let observation = run_step(step)?;
            ensure_within_deadline(deadline, &format!("after step {}", step.id))?;

            let is_terminal = idx + 1 == total_steps;
            match (is_terminal, observation) {
                (false, StepObservation::Observed) => {
                    executed_steps += 1;
                }
                (false, StepObservation::Oracle(_)) => {
                    return Err(format!(
                        "nonterminal oracle observation at step {}",
                        step.id
                    ));
                }
                (true, StepObservation::Observed) => {
                    return Err(format!(
                        "missing terminal oracle observation at step {}",
                        step.id
                    ));
                }
                (true, StepObservation::Oracle(verdict)) => {
                    if !matches!(verdict, Verdict::Verified) {
                        return Err(format!("terminal oracle not verified at step {}", step.id));
                    }
                    executed_steps += 1;
                    terminal_verified = true;
                }
            }
        }

        if executed_steps != total_steps || !terminal_verified {
            return Err("incomplete plan execution".to_string());
        }

        Ok(ExecutionAudit {
            actor: self.actor.clone(),
            digest: self.digest.clone(),
            step_count: executed_steps,
        })
    }
}

/// Validates and approves `draft` against `current` using `confirm`.
pub(crate) fn approve(
    draft: &Draft,
    current: &Draft,
    confirm: impl FnOnce(&Draft) -> Result<String, String>,
) -> Result<ReviewedPlan, String> {
    let draft_digest = verify_draft_integrity(draft)?;
    let current_digest = verify_draft_integrity(current)?;
    if current_digest != draft_digest || current.case != draft.case {
        return Err("current plan changed since draft".to_string());
    }

    validate_terminal_oracle(&draft.case)?;

    let actor = confirm(draft)?;
    validate_actor(&actor)?;

    Ok(ReviewedPlan {
        case: draft.case.clone(),
        digest: draft_digest,
        actor,
    })
}

fn verify_draft_integrity(draft: &Draft) -> Result<String, String> {
    if draft.blocked {
        return Err("blocked plan cannot be approved or executed".to_string());
    }
    let expected = draft.case.digest()?;
    if draft.sha256 != expected {
        return Err("draft sha256 does not match canonical case digest".to_string());
    }
    Ok(expected)
}

fn validate_terminal_oracle(case: &TestCase) -> Result<(), String> {
    let last_idx = case
        .steps
        .len()
        .checked_sub(1)
        .ok_or_else(|| "test case has no steps".to_string())?;

    let mut oracle_count = 0usize;
    for (idx, step) in case.steps.iter().enumerate() {
        if matches!(step.action, Action::RuleEvaluate { .. }) {
            oracle_count += 1;
            if oracle_count > 1 {
                return Err(format!("repeated oracle step at {}", step.id));
            }
            if idx != last_idx {
                return Err(format!("nonterminal oracle step at {}", step.id));
            }
        }
    }

    if oracle_count == 0 {
        return Err("test case is missing a terminal oracle step".to_string());
    }
    Ok(())
}

fn validate_actor(actor: &str) -> Result<(), String> {
    if actor.is_empty() || actor.len() > MAX_ACTOR_LEN {
        return Err(format!("invalid actor: length must be 1..={MAX_ACTOR_LEN}"));
    }
    if actor.contains("..")
        || !actor
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-' | b'@'))
    {
        return Err("invalid actor: contains disallowed characters".to_string());
    }
    Ok(())
}

fn ensure_within_deadline(deadline: Instant, phase: &str) -> Result<(), String> {
    if Instant::now() >= deadline {
        return Err(format!("execution timed out {phase}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn hex(ch: char, len: usize) -> String {
        std::iter::repeat_n(ch, len).collect()
    }

    fn sample_case(with_terminal_oracle: bool) -> TestCase {
        let h40 = hex('a', 40);
        let h64_b = hex('b', 64);
        let h64_c = hex('c', 64);
        let h64_d = hex('d', 64);
        let h64_e = hex('e', 64);
        let last_step = if with_terminal_oracle {
            format!(
                r#"{{"id":"step-2","evidence_node_id":"{h64_e}","action":{{"op":"rule.evaluate","rule_id":"RULE:1"}}}}"#
            )
        } else {
            format!(
                r#"{{"id":"step-2","evidence_node_id":"{h64_e}","action":{{"op":"ui.click","target":"submit.btn"}}}}"#
            )
        };
        let json = format!(
            r#"{{
                "schema_version":"1.0",
                "id":"tc-exec-1",
                "revision":"1",
                "bindings":{{
                    "source_revision":"{h40}",
                    "graph_revision":"{h64_b}",
                    "story_id":"checkout/STORY-1",
                    "rule_id":"RULE:1",
                    "ba_version":"ba-1",
                    "approved_rule_hash":"{h64_c}",
                    "fixture_hash":"{h64_d}",
                    "environment":"staging"
                }},
                "steps":[
                    {{"id":"step-1","evidence_node_id":"{h64_e}","action":{{"op":"ui.inspect","target":"checkout.form"}}}},
                    {last_step}
                ]
            }}"#
        );
        TestCase::from_json(&json).expect("valid sample test case")
    }

    fn make_draft(case: TestCase) -> Draft {
        let sha256 = case.digest().expect("digest");
        Draft {
            case,
            sha256,
            discovery: Vec::new(),
            gaps: Vec::new(),
            blocked: false,
        }
    }

    #[test]
    fn approve_and_execute_verified_plan() {
        let draft = make_draft(sample_case(true));
        let plan = approve(&draft, &draft, |_| Ok("alice@example.com".to_string()))
            .expect("approval should succeed");

        let audit = plan
            .execute(&draft, Instant::now() + Duration::from_secs(5), |step| {
                if matches!(step.action, Action::RuleEvaluate { .. }) {
                    Ok(StepObservation::Oracle(Verdict::Verified))
                } else {
                    Ok(StepObservation::Observed)
                }
            })
            .expect("execution should succeed");

        assert_eq!(audit.actor, "alice@example.com");
        assert_eq!(audit.digest, draft.sha256);
        assert_eq!(audit.step_count, 2);
    }

    #[test]
    fn approve_rejects_blocked_forged_changed_and_invalid_actor() {
        let mut blocked = make_draft(sample_case(true));
        blocked.blocked = true;
        assert!(approve(&blocked, &blocked, |_| Ok("alice".into())).is_err());

        let mut forged = make_draft(sample_case(true));
        forged.sha256 = hex('0', 64);
        assert!(approve(&forged, &forged, |_| Ok("alice".into())).is_err());

        let draft = make_draft(sample_case(true));
        let mut changed = make_draft(sample_case(true));
        changed.case.revision = "2".into();
        changed.sha256 = changed.case.digest().unwrap();
        assert!(approve(&draft, &changed, |_| Ok("alice".into())).is_err());

        assert!(approve(&draft, &draft, |_| Ok("".into())).is_err());
        assert!(approve(&draft, &draft, |_| Ok("bad actor".into())).is_err());
        assert!(approve(&draft, &draft, |_| Ok("a..b".into())).is_err());
    }

    #[test]
    fn approve_rejects_missing_nonterminal_and_repeated_oracle() {
        let no_oracle = make_draft(sample_case(false));
        assert!(approve(&no_oracle, &no_oracle, |_| Ok("alice".into())).is_err());

        let mut nonterminal = sample_case(false);
        nonterminal.steps[0].action = Action::RuleEvaluate {
            rule_id: "RULE:1".into(),
            input_alias: None,
        };
        let nonterminal_draft = make_draft(nonterminal);
        assert!(
            approve(&nonterminal_draft, &nonterminal_draft, |_| Ok(
                "alice".into()
            ))
            .is_err()
        );

        let mut repeated = sample_case(true);
        repeated.steps[0].action = Action::RuleEvaluate {
            rule_id: "RULE:1".into(),
            input_alias: None,
        };
        let repeated_draft = make_draft(repeated);
        assert!(approve(&repeated_draft, &repeated_draft, |_| Ok("alice".into())).is_err());
    }

    #[test]
    fn execute_rejects_timeout_changed_plan_and_invalid_observations() {
        let draft = make_draft(sample_case(true));
        let plan = approve(&draft, &draft, |_| Ok("alice".into())).unwrap();

        assert!(
            plan.execute(&draft, Instant::now(), |_| Ok(StepObservation::Observed))
                .is_err()
        );

        let mut changed = make_draft(sample_case(true));
        changed.case.id = "tc-other".into();
        changed.sha256 = changed.case.digest().unwrap();
        assert!(
            plan.execute(&changed, Instant::now() + Duration::from_secs(5), |_| Ok(
                StepObservation::Observed
            ))
            .is_err()
        );

        assert!(
            plan.execute(&draft, Instant::now() + Duration::from_secs(5), |_| {
                Ok(StepObservation::Oracle(Verdict::Verified))
            })
            .is_err()
        );

        assert!(
            plan.execute(&draft, Instant::now() + Duration::from_secs(5), |_| {
                Ok(StepObservation::Observed)
            })
            .is_err()
        );
    }
}
