//! QA Brain: technique-driven business test generation and missing-decision analysis.

use crate::workspace::report_knowledge::requirements_catalog::RequirementRecord;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TestingTechnique {
    Positive,
    Negative,
    BoundaryValueAnalysis,
    EquivalencePartitioning,
    DecisionTable,
    StateTransition,
    RoleBasedAccess,
    CalculationVerification,
    TransactionIntegrity,
    Concurrency,
    DuplicateSubmission,
    Regression,
}

impl TestingTechnique {
    pub fn label(self) -> &'static str {
        match self {
            Self::Positive => "Positive testing",
            Self::Negative => "Negative testing",
            Self::BoundaryValueAnalysis => "Boundary value analysis",
            Self::EquivalencePartitioning => "Equivalence partitioning",
            Self::DecisionTable => "Decision table",
            Self::StateTransition => "State transition",
            Self::RoleBasedAccess => "Role-based testing",
            Self::CalculationVerification => "Calculation verification",
            Self::TransactionIntegrity => "Transaction integrity",
            Self::Concurrency => "Concurrency testing",
            Self::DuplicateSubmission => "Duplicate submission",
            Self::Regression => "Regression testing",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MissingBusinessDecision {
    pub requirement_id: String,
    pub topic: String,
    pub question: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BrainTestCase {
    pub id: String,
    pub requirement_id: String,
    pub technique: TestingTechnique,
    pub title: String,
    pub expected: String,
    pub steps: Vec<String>,
    pub source_of_truth: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BrainAnalysis {
    pub requirement_id: String,
    pub techniques: Vec<TestingTechnique>,
    pub missing_decisions: Vec<MissingBusinessDecision>,
    pub cases: Vec<BrainTestCase>,
}

fn is_reference_label(word: &str) -> bool {
    let trimmed = word
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '#')
        .to_ascii_lowercase();
    matches!(
        trimmed.as_str(),
        "id" | "req"
            | "requirement"
            | "requirements"
            | "story"
            | "case"
            | "tc"
            | "us"
            | "br"
            | "page"
            | "p"
            | "line"
            | "section"
            | "sec"
            | "version"
            | "ver"
            | "step"
            | "item"
            | "row"
            | "col"
            | "column"
            | "code"
            | "no"
            | "num"
            | "number"
            | "#"
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Comparison {
    Below,
    AtMost,
    AtLeast,
    Above,
}

impl Comparison {
    fn expected(self, ordering: std::cmp::Ordering) -> &'static str {
        use std::cmp::Ordering::{Equal, Greater, Less};
        match (self, ordering) {
            (Self::Below | Self::AtMost, Less)
            | (Self::AtMost | Self::AtLeast, Equal)
            | (Self::Above | Self::AtLeast, Greater) => "The documented rule is triggered.",
            _ => "The documented rule is not triggered.",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Threshold {
    value: i64,
    money: bool,
    comparison: Option<Comparison>,
}

impl Threshold {
    fn format(self, value: i64) -> String {
        if self.money {
            let sign = if value < 0 { "-" } else { "" };
            let magnitude = value.unsigned_abs();
            format!("{sign}{}.{:02}", magnitude / 100, magnitude % 100)
        } else {
            value.to_string()
        }
    }
}

fn prefix_comparison(words: &[&str]) -> Option<Comparison> {
    use Comparison::{Above, AtLeast, AtMost, Below};
    [
        (AtLeast, &["greater", "than", "or", "equal", "to"][..]),
        (AtMost, &["less", "than", "or", "equal", "to"][..]),
        (AtLeast, &["no", "less", "than"][..]),
        (AtMost, &["no", "more", "than"][..]),
        (AtLeast, &["not", "less", "than"][..]),
        (AtMost, &["not", "more", "than"][..]),
        (AtMost, &["not", "exceed"][..]),
        (AtLeast, &["at", "least"][..]),
        (AtMost, &["at", "most"][..]),
        (AtMost, &["up", "to"][..]),
        (Below, &["less", "than"][..]),
        (Above, &["greater", "than"][..]),
        (Above, &["more", "than"][..]),
        (Below, &["fewer", "than"][..]),
        (AtLeast, &[">="][..]),
        (AtMost, &["<="][..]),
        (Above, &[">"][..]),
        (Below, &["<"][..]),
        (Below, &["below"][..]),
        (Below, &["under"][..]),
        (Above, &["above"][..]),
        (Above, &["over"][..]),
        (Above, &["exceeding"][..]),
        (Above, &["exceeds"][..]),
    ]
    .into_iter()
    .find_map(|(comparison, phrase)| {
        let preceding = words.strip_suffix(phrase)?;
        (!matches!(preceding.last(), Some(&("not" | "no")))).then_some(comparison)
    })
}

fn threshold_candidates(text: &str) -> impl Iterator<Item = Threshold> {
    let normalized = text
        .to_ascii_lowercase()
        .replace(['(', ')', '[', ']', ';'], " ")
        .replace("<=", "\u{2264}")
        .replace(">=", "\u{2265}")
        .replace('<', " < ")
        .replace('>', " > ")
        .replace('\u{2264}', " <= ")
        .replace('\u{2265}', " >= ");
    let words: Vec<_> = normalized
        .split_whitespace()
        .map(|word| word.trim_end_matches(['.', ',', '!', '?', ':']))
        .collect();
    let mut candidates = Vec::new();
    for (index, raw) in words.iter().enumerate() {
        let before = &words[..index];
        let after = &words[index + 1..];
        let previous = before.last().copied().unwrap_or_default();
        let next = after
            .first()
            .copied()
            .unwrap_or_default()
            .trim_end_matches(['.', ',']);
        if is_reference_label(previous) || matches!(next, "percent" | "percentage" | "%") {
            continue;
        }
        let raw = raw.trim_matches(['.', ',', '"', '\'']);
        let numeric = raw.trim_start_matches(['$', '\u{20ac}', '\u{a3}', '\u{20b9}']);
        let currency = |word| {
            matches!(
                word,
                "usd" | "eur" | "gbp" | "inr" | "lkr" | "dollars" | "euros" | "pounds" | "rupees"
            )
        };
        let currency_prefix = currency(previous);
        let money = numeric != raw || currency_prefix || currency(next);
        let cleaned = numeric.replace(',', "");
        let (whole, fraction) = cleaned.split_once('.').unwrap_or((&cleaned, ""));
        let Ok(whole_value) = whole.parse::<i64>() else {
            continue;
        };
        if !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let minor = match fraction.len() {
            0 => Some(0),
            1 if money => fraction.parse::<i64>().ok().map(|digit| digit * 10),
            2 if money => fraction.parse::<i64>().ok(),
            _ => None,
        };
        let discrete = matches!(
            next,
            "unit"
                | "units"
                | "item"
                | "items"
                | "order"
                | "orders"
                | "piece"
                | "pieces"
                | "day"
                | "days"
                | "attempt"
                | "attempts"
        );
        let prefix = prefix_comparison(if currency_prefix {
            &before[..before.len() - 1]
        } else {
            before
        });
        let suffix_words = if discrete || currency(next) {
            &after[1..]
        } else {
            after
        };
        let suffix = match suffix_words {
            ["or", "more" | "higher" | "above", ..] => Some(Comparison::AtLeast),
            ["or", "less" | "lower" | "below" | "fewer", ..] => Some(Comparison::AtMost),
            _ => None,
        };
        let comparison = match (prefix, suffix) {
            (Some(first), Some(second)) if first != second => None,
            _ => prefix.or(suffix),
        };
        let value = if money {
            whole_value.checked_mul(100).and_then(|base| {
                let minor = minor?;
                if whole.starts_with('-') {
                    base.checked_sub(minor)
                } else {
                    base.checked_add(minor)
                }
            })
        } else {
            minor.map(|_| whole_value)
        };
        candidates.push(Threshold {
            value: value.unwrap_or(whole_value),
            money,
            comparison: comparison.filter(|_| value.is_some() && (money ^ discrete)),
        });
    }
    candidates.into_iter()
}

pub fn analyze_requirement(req: &RequirementRecord) -> BrainAnalysis {
    let combined = format!(
        "{} {} {} {}",
        req.preconditions, req.business_condition, req.expected_result, req.full_text
    );
    let lower = combined.to_ascii_lowercase();

    let mut techniques = vec![TestingTechnique::Positive];
    let mut missing_decisions = Vec::new();
    let mut cases = Vec::new();
    let mut seq = 1usize;

    let mut push_case =
        |tech: TestingTechnique, title: String, expected: String, steps: Vec<String>| {
            cases.push(BrainTestCase {
                id: format!("TC-{}-{:02}", req.requirement_id, seq),
                requirement_id: req.requirement_id.clone(),
                technique: tech,
                title,
                expected,
                steps,
                source_of_truth: format!("Requirement {} ({})", req.requirement_id, req.source_ref),
            });
            seq += 1;
        };

    // Positive case grounded in the requirement's expected result.
    let expected_summary = if req.expected_result.is_empty() {
        "System satisfies the documented business expectation.".to_string()
    } else {
        req.expected_result.clone()
    };
    push_case(
        TestingTechnique::Positive,
        format!("[{}] Positive: satisfy {}", req.requirement_id, req.module),
        expected_summary.clone(),
        vec![
            format!(
                "Arrange preconditions: {}",
                if req.preconditions.is_empty() {
                    "valid authorized input"
                } else {
                    &req.preconditions
                }
            ),
            format!(
                "Trigger condition: {}",
                if req.business_condition.is_empty() {
                    "execute primary flow"
                } else {
                    &req.business_condition
                }
            ),
            format!("Verify expected business result and persisted state: {expected_summary}"),
        ],
    );

    // Negative testing for validation, rejection, or mandatory constraints.
    if lower.contains("reject")
        || lower.contains("invalid")
        || lower.contains("mandatory")
        || lower.contains("required")
        || lower.contains("missing")
        || lower.contains("exceed")
        || lower.contains("insufficient")
        || lower.contains("must not")
    {
        techniques.push(TestingTechnique::Negative);
        push_case(
            TestingTechnique::Negative,
            format!("[{}] Negative: reject invalid or missing preconditions", req.requirement_id),
            "Operation is rejected with an explicit validation error and no unintended state mutation.".into(),
            vec![
                "Supply missing mandatory field or violate the documented precondition.".into(),
                "Submit the operation.".into(),
                "Verify rejection status, error feedback, and unchanged backend/database state.".into(),
            ],
        );
    }

    // Treat repeated copies of the same threshold in the requirement fields as one rule.
    let mut thresholds = threshold_candidates(&combined);
    if let Some(threshold) = thresholds.next() {
        let same_threshold = thresholds.all(|candidate| candidate == threshold);
        if let Some(comparison) = threshold.comparison
            && same_threshold
            && let Some(below) = threshold.value.checked_sub(1)
            && let Some(above) = threshold.value.checked_add(1)
        {
            use std::cmp::Ordering::{Equal, Greater, Less};
            techniques.push(TestingTechnique::BoundaryValueAnalysis);
            let boundary = threshold.format(threshold.value);
            for (position, value, ordering) in [
                ("below threshold", below, Less),
                ("exact boundary", threshold.value, Equal),
                ("above threshold", above, Greater),
            ] {
                let value = threshold.format(value);
                push_case(
                    TestingTechnique::BoundaryValueAnalysis,
                    format!("[{}] BVA {position} ({value})", req.requirement_id),
                    comparison.expected(ordering).into(),
                    vec![
                        format!("Enter {value} for the {position} case at {boundary}."),
                        "Verify the documented rule and persisted result.".into(),
                    ],
                );
            }

            let distance = (threshold.value / 2).unsigned_abs().max(2) as i64;
            let (interior, ordering) = match comparison {
                Comparison::Below | Comparison::AtMost => {
                    (threshold.value.checked_sub(distance), Less)
                }
                Comparison::Above | Comparison::AtLeast => {
                    (threshold.value.checked_add(distance), Greater)
                }
            };
            if let Some(interior) = interior {
                techniques.push(TestingTechnique::EquivalencePartitioning);
                let value = threshold.format(interior);
                push_case(
                    TestingTechnique::EquivalencePartitioning,
                    format!(
                        "[{}] EP rule-triggering partition ({value})",
                        req.requirement_id
                    ),
                    comparison.expected(ordering).into(),
                    vec![
                        format!("Enter interior value {value}."),
                        "Verify the documented rule and persisted result.".into(),
                    ],
                );
            }

            if !lower.contains("negative") && !lower.contains("< 0") {
                missing_decisions.push(MissingBusinessDecision {
                    requirement_id: req.requirement_id.clone(),
                    topic: "Negative-value handling".into(),
                    question: format!(
                        "{} specifies a threshold ({boundary}) without stating how negative or zero values must be handled.",
                        req.requirement_id
                    ),
                });
            }
        } else {
            missing_decisions.push(MissingBusinessDecision {
                requirement_id: req.requirement_id.clone(),
                topic: "Numeric boundary rule".into(),
                question: format!(
                    "What comparison, inclusivity, and input precision apply to the numeric boundary in {}?",
                    req.requirement_id
                ),
            });
        }
    }

    // Calculation verification & missing rounding policy check.
    if lower.contains('%')
        || lower.contains("discount")
        || lower.contains("tax")
        || lower.contains("total")
        || lower.contains("calculat")
    {
        techniques.push(TestingTechnique::CalculationVerification);
        if lower.contains('%') && !lower.contains("round") {
            missing_decisions.push(MissingBusinessDecision {
                requirement_id: req.requirement_id.clone(),
                topic: "Rounding policy".into(),
                question: format!(
                    "{} specifies a percentage calculation without defining the rounding rule (e.g. half-up vs floor to 2 decimals).",
                    req.requirement_id
                ),
            });
        }
    }

    // Decision tables for multi-condition eligibility.
    if (lower.contains(" and ")
        && (lower.contains(" if ") || lower.contains(" when ") || lower.contains("eligible")))
        || lower.contains("tier")
        || lower.contains("combination")
    {
        techniques.push(TestingTechnique::DecisionTable);
    }

    // State transition testing.
    if lower.contains("->")
        || lower.contains("→")
        || (lower.contains("draft") && lower.contains("approved"))
        || lower.contains("status")
        || lower.contains("state")
    {
        techniques.push(TestingTechnique::StateTransition);
        push_case(
            TestingTechnique::StateTransition,
            format!(
                "[{}] State transition: valid and invalid lifecycle transitions",
                req.requirement_id
            ),
            "Only authorized state transitions succeed; invalid jumps are rejected.".into(),
            vec![
                "Verify valid forward transition from initial state.".into(),
                "Attempt an invalid/out-of-order state transition and verify rejection.".into(),
            ],
        );
    }

    // Role-based access control.
    if lower.contains("admin")
        || lower.contains("manager")
        || lower.contains("officer")
        || lower.contains("role")
        || lower.contains("permission")
        || lower.contains("authorized")
    {
        techniques.push(TestingTechnique::RoleBasedAccess);
        push_case(
            TestingTechnique::RoleBasedAccess,
            format!(
                "[{}] Role-based access: authorized vs unauthorized role",
                req.requirement_id
            ),
            "Authorized role succeeds; unauthorized role is denied with no state change.".into(),
            vec![
                "Execute operation as an authorized role and verify success.".into(),
                "Execute the same operation as an unauthorized role and verify access denial."
                    .into(),
            ],
        );
    }

    // Transaction integrity.
    if lower.contains("stock")
        || lower.contains("inventory")
        || lower.contains("balance")
        || lower.contains("rollback")
        || lower.contains("transaction")
    {
        techniques.push(TestingTechnique::TransactionIntegrity);
        push_case(
            TestingTechnique::TransactionIntegrity,
            format!(
                "[{}] Transaction integrity: failed operation preserves stock/balance",
                req.requirement_id
            ),
            "Failed or rejected operation leaves stock/balance unchanged in the database.".into(),
            vec![
                "Record initial stock/balance in backend/DB.".into(),
                "Trigger a failing or rejected operation.".into(),
                "Verify stock/balance in DB equals initial value.".into(),
            ],
        );
    }

    // Concurrency & duplicate submission.
    if lower.contains("concurrent")
        || lower.contains("simultaneous")
        || lower.contains("final item")
    {
        techniques.push(TestingTechnique::Concurrency);
    }
    if lower.contains("duplicate") || lower.contains("repeated") || lower.contains("idempoten") {
        techniques.push(TestingTechnique::DuplicateSubmission);
    }

    BrainAnalysis {
        requirement_id: req.requirement_id.clone(),
        techniques,
        missing_decisions,
        cases,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_req(id: &str, text: &str) -> RequirementRecord {
        RequirementRecord {
            requirement_id: id.into(),
            module: "Orders".into(),
            source_document: "Sales_BRD.pdf".into(),
            page: Some(12),
            section: "3.1 Discounts".into(),
            actor: "Sales Officer".into(),
            preconditions: String::new(),
            business_condition: text.into(),
            expected_result: text.into(),
            related_story: None,
            related_cases: Vec::new(),
            approval_status: "Approved".into(),
            version: "1.0".into(),
            source_ref: "Sales_BRD.pdf p.12:10-14".into(),
            full_text: text.into(),
        }
    }

    #[test]
    fn derives_bva_and_missing_decisions_for_discount_threshold() {
        let req = sample_req("BR-ORD-014", "Orders above $10,000 receive a 10% discount.");
        let analysis = analyze_requirement(&req);
        assert!(
            analysis
                .techniques
                .contains(&TestingTechnique::BoundaryValueAnalysis)
        );
        assert!(
            analysis
                .techniques
                .contains(&TestingTechnique::CalculationVerification)
        );
        assert!(!analysis.techniques.contains(&TestingTechnique::Concurrency));
        assert!(analysis.cases.iter().any(|c| c.title.contains("9999.99")));
        assert!(analysis.cases.iter().any(|c| c.title.contains("10000.00")));
        assert!(analysis.cases.iter().any(|c| c.title.contains("10000.01")));
        assert!(analysis.cases.iter().any(|c| c.title.contains("15000.00")));
        assert!(
            analysis
                .missing_decisions
                .iter()
                .any(|d| d.topic == "Rounding policy")
        );
        assert!(
            analysis
                .missing_decisions
                .iter()
                .any(|d| d.topic == "Negative-value handling")
        );
    }

    #[test]
    fn derives_negative_and_transaction_integrity_for_inventory_rule() {
        let req = sample_req(
            "BR-INV-014",
            "Orders exceeding available inventory must be rejected without modifying stock.",
        );
        let analysis = analyze_requirement(&req);
        assert!(analysis.techniques.contains(&TestingTechnique::Negative));
        assert!(
            analysis
                .techniques
                .contains(&TestingTechnique::TransactionIntegrity)
        );
    }

    #[test]
    fn ignores_numeric_segments_inside_ids_and_references() {
        let req = sample_req(
            "BR-ORD-014",
            "Per BR-ORD-014, US-101, TC-25, Story 101, Requirement 14, Section 3.1, and p.12:10-14, orders must require manager approval.",
        );
        let analysis = analyze_requirement(&req);
        assert!(
            !analysis
                .techniques
                .contains(&TestingTechnique::BoundaryValueAnalysis)
        );
        assert!(analysis.missing_decisions.is_empty());
    }

    #[test]
    fn extracts_real_threshold_after_ids_and_references() {
        let req = sample_req(
            "BR-ORD-014",
            "Per BR-ORD-014 and Story 101, orders above $10,000 receive a 10% discount.",
        );
        let analysis = analyze_requirement(&req);
        assert!(
            analysis
                .techniques
                .contains(&TestingTechnique::BoundaryValueAnalysis)
        );
        assert!(analysis.cases.iter().any(|c| c.title.contains("10000.00")));
        assert!(!analysis.cases.iter().any(|c| c.title.contains("14.00")));
        assert!(!analysis.cases.iter().any(|c| c.title.contains("101.00")));
    }

    #[test]
    fn derives_boundary_outcomes_in_both_directions() {
        for (rule, values, triggered, interior) in [
            (
                "Reject orders below 100 units.",
                ["99", "100", "101"],
                [true, false, false],
                "50",
            ),
            (
                "Reject orders over 100 units.",
                ["99", "100", "101"],
                [false, false, true],
                "150",
            ),
            (
                "Reject orders at most 100 units.",
                ["99", "100", "101"],
                [true, true, false],
                "50",
            ),
            (
                "Reject orders of 100 units or more.",
                ["99", "100", "101"],
                [false, true, true],
                "150",
            ),
            (
                "Hold orders with total<$9.50.",
                ["9.49", "9.50", "9.51"],
                [true, false, false],
                "4.75",
            ),
            (
                "Hold orders with total <= USD 9.50.",
                ["9.49", "9.50", "9.51"],
                [true, true, false],
                "4.75",
            ),
            (
                "Hold orders above $9.50.",
                ["9.49", "9.50", "9.51"],
                [false, false, true],
                "14.25",
            ),
            (
                "Hold orders with total >= $9.50.",
                ["9.49", "9.50", "9.51"],
                [false, true, true],
                "14.25",
            ),
        ] {
            let analysis = analyze_requirement(&sample_req("BR-42", rule));
            let cases: Vec<_> = analysis
                .cases
                .iter()
                .filter(|case| case.technique == TestingTechnique::BoundaryValueAnalysis)
                .collect();
            assert_eq!(cases.len(), 3, "{rule}");
            for ((case, value), triggered) in cases.into_iter().zip(values).zip(triggered) {
                assert!(
                    case.title.ends_with(&format!("({value})")),
                    "{rule}: {}",
                    case.title
                );
                let expected = if triggered {
                    "The documented rule is triggered."
                } else {
                    "The documented rule is not triggered."
                };
                assert_eq!(case.expected, expected, "{rule}: {value}");
            }
            assert!(
                analysis.cases.iter().any(|case| {
                    case.technique == TestingTechnique::EquivalencePartitioning
                        && case.title.ends_with(&format!("({interior})"))
                        && case.expected == "The documented rule is triggered."
                }),
                "{rule}"
            );
        }
    }

    #[test]
    fn withholds_boundary_expectations_for_ambiguous_rules() {
        for rule in [
            "Review orders around 100 units.",
            "Review orders above 100.",
            "Review orders above 100 units and below 200 units.",
            "Review orders above $1.005.",
            "Review orders above 100 units or less.",
        ] {
            let analysis = analyze_requirement(&sample_req("BR-42", rule));
            assert!(
                !analysis.cases.iter().any(|case| matches!(
                    case.technique,
                    TestingTechnique::BoundaryValueAnalysis
                        | TestingTechnique::EquivalencePartitioning
                )),
                "{rule}"
            );
            assert!(
                analysis
                    .missing_decisions
                    .iter()
                    .any(|decision| { decision.topic == "Numeric boundary rule" }),
                "{rule}"
            );
        }
    }
}
