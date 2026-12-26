use crate::types::{
    AggregateStatus, OutcomeStatus, OutcomeSummaryInput, OutcomeSummaryOutput, PolicyError,
    SCHEMA_VERSION, StatusCounts, TestOutcome,
};
use std::collections::HashSet;

/// Parses and strictly validates a versioned outcome JSON string.
///
/// Errors from `serde_json` report syntax/schema location without echoing the full input.
pub fn parse_and_validate_input(raw: &str) -> Result<OutcomeSummaryInput, PolicyError> {
    let input: OutcomeSummaryInput =
        serde_json::from_str(raw).map_err(|err| PolicyError::InvalidJson(err.to_string()))?;
    validate_input(&input)?;
    Ok(input)
}

/// Validates schema version, non-empty test list, non-empty names, and unique test names.
pub fn validate_input(input: &OutcomeSummaryInput) -> Result<(), PolicyError> {
    if input.schema_version != SCHEMA_VERSION {
        return Err(PolicyError::UnsupportedSchemaVersion(input.schema_version));
    }
    if input.tests.is_empty() {
        return Err(PolicyError::EmptyTests);
    }

    let mut seen = HashSet::with_capacity(input.tests.len());
    for test in &input.tests {
        if test.name.trim().is_empty() {
            return Err(PolicyError::EmptyTestName);
        }
        if !seen.insert(test.name.as_str()) {
            return Err(PolicyError::DuplicateTestName(test.name.clone()));
        }
    }

    Ok(())
}

/// Derives the aggregate verdict from a slice of test outcomes.
///
/// Precedence:
/// 1. Any `Error` (required or optional) -> `Error`.
/// 2. Any `Failed` (required or optional) -> `Failed`.
/// 3. Zero tests, zero required tests, or any required `Blocked`, `Unsupported`,
///    `Inconclusive`, or `NotRun` -> `Incomplete` (never `Passed`).
/// 4. Otherwise (at least one required test, all required `Passed`) -> `Passed`.
///
/// Optional `Blocked`, `Unsupported`, `Inconclusive`, and `NotRun` do not block `Passed`,
/// and all optional outcomes remain visible in counts.
pub fn evaluate_aggregate_status(tests: &[TestOutcome]) -> AggregateStatus {
    let mut required_count = 0usize;
    let mut has_error = false;
    let mut has_failed = false;
    let mut has_required_incomplete = false;

    for test in tests {
        if test.required {
            required_count += 1;
        }
        match test.status {
            OutcomeStatus::Passed => {}
            OutcomeStatus::Error => has_error = true,
            OutcomeStatus::Failed => has_failed = true,
            OutcomeStatus::Blocked
            | OutcomeStatus::Unsupported
            | OutcomeStatus::Inconclusive
            | OutcomeStatus::NotRun => {
                if test.required {
                    has_required_incomplete = true;
                }
            }
        }
    }

    if has_error {
        return AggregateStatus::Error;
    }
    if has_failed {
        return AggregateStatus::Failed;
    }
    if required_count == 0 || has_required_incomplete {
        return AggregateStatus::Incomplete;
    }
    AggregateStatus::Passed
}

/// Validates `input` and computes the versioned `OutcomeSummaryOutput`.
pub fn summarize(input: &OutcomeSummaryInput) -> Result<OutcomeSummaryOutput, PolicyError> {
    validate_input(input)?;

    let mut counts = StatusCounts::default();
    let mut required_tests = 0usize;
    let mut optional_tests = 0usize;

    for test in &input.tests {
        counts.increment(test.status);
        if test.required {
            required_tests += 1;
        } else {
            optional_tests += 1;
        }
    }

    let aggregate_status = evaluate_aggregate_status(&input.tests);

    Ok(OutcomeSummaryOutput {
        schema_version: SCHEMA_VERSION,
        aggregate_status,
        total_tests: input.tests.len(),
        required_tests,
        optional_tests,
        counts,
        tests: input.tests.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_case(name: &str, required: bool, status: OutcomeStatus) -> TestOutcome {
        TestOutcome {
            name: name.to_string(),
            required,
            status,
        }
    }

    #[test]
    fn zero_tests_evaluate_to_incomplete() {
        assert_eq!(evaluate_aggregate_status(&[]), AggregateStatus::Incomplete);
    }

    #[test]
    fn zero_tests_input_rejected_by_validation() {
        let raw = r#"{"schema_version": 1, "tests": []}"#;
        let err = parse_and_validate_input(raw).unwrap_err();
        assert_eq!(err, PolicyError::EmptyTests);
    }

    #[test]
    fn optional_only_evaluates_to_incomplete() {
        let input = OutcomeSummaryInput {
            schema_version: 1,
            tests: vec![test_case("opt_1", false, OutcomeStatus::Passed)],
        };
        let summary = summarize(&input).unwrap();
        assert_eq!(summary.aggregate_status, AggregateStatus::Incomplete);
        assert_eq!(summary.required_tests, 0);
        assert_eq!(summary.optional_tests, 1);
        assert_eq!(summary.counts.passed, 1);
    }

    #[test]
    fn required_passed_with_optional_non_gating_statuses_is_passed_and_counts_visible() {
        let input = OutcomeSummaryInput {
            schema_version: 1,
            tests: vec![
                test_case("req_1", true, OutcomeStatus::Passed),
                test_case("opt_blocked", false, OutcomeStatus::Blocked),
                test_case("opt_unsupported", false, OutcomeStatus::Unsupported),
                test_case("opt_inconclusive", false, OutcomeStatus::Inconclusive),
                test_case("opt_skip", false, OutcomeStatus::NotRun),
            ],
        };
        let summary = summarize(&input).unwrap();
        assert_eq!(summary.aggregate_status, AggregateStatus::Passed);
        assert_eq!(summary.total_tests, 5);
        assert_eq!(summary.required_tests, 1);
        assert_eq!(summary.optional_tests, 4);
        assert_eq!(summary.counts.passed, 1);
        assert_eq!(summary.counts.blocked, 1);
        assert_eq!(summary.counts.unsupported, 1);
        assert_eq!(summary.counts.inconclusive, 1);
        assert_eq!(summary.counts.not_run, 1);
    }

    #[test]
    fn optional_failed_prevents_passed_even_when_required_passed() {
        let input = OutcomeSummaryInput {
            schema_version: 1,
            tests: vec![
                test_case("req_1", true, OutcomeStatus::Passed),
                test_case("opt_fail", false, OutcomeStatus::Failed),
            ],
        };
        let summary = summarize(&input).unwrap();
        assert_eq!(summary.aggregate_status, AggregateStatus::Failed);
        assert_eq!(summary.counts.passed, 1);
        assert_eq!(summary.counts.failed, 1);
    }

    #[test]
    fn optional_error_prevents_passed_and_outranks_failed() {
        let input = OutcomeSummaryInput {
            schema_version: 1,
            tests: vec![
                test_case("req_1", true, OutcomeStatus::Passed),
                test_case("opt_fail", false, OutcomeStatus::Failed),
                test_case("opt_err", false, OutcomeStatus::Error),
            ],
        };
        let summary = summarize(&input).unwrap();
        assert_eq!(summary.aggregate_status, AggregateStatus::Error);
        assert_eq!(summary.counts.passed, 1);
        assert_eq!(summary.counts.failed, 1);
        assert_eq!(summary.counts.error, 1);
    }

    #[test]
    fn optional_only_failed_or_error_preserves_failure_verdict() {
        let opt_failed = vec![test_case("opt_fail", false, OutcomeStatus::Failed)];
        assert_eq!(
            evaluate_aggregate_status(&opt_failed),
            AggregateStatus::Failed
        );

        let opt_error = vec![test_case("opt_err", false, OutcomeStatus::Error)];
        assert_eq!(
            evaluate_aggregate_status(&opt_error),
            AggregateStatus::Error
        );
    }

    #[test]
    fn aggregate_precedence_error_over_failed_and_incomplete() {
        let tests = vec![
            test_case("t1", true, OutcomeStatus::Passed),
            test_case("t2", true, OutcomeStatus::Blocked),
            test_case("t3", true, OutcomeStatus::Failed),
            test_case("t4", true, OutcomeStatus::Error),
        ];
        assert_eq!(evaluate_aggregate_status(&tests), AggregateStatus::Error);
    }

    #[test]
    fn aggregate_precedence_failed_over_incomplete() {
        let tests = vec![
            test_case("t1", true, OutcomeStatus::Passed),
            test_case("t2", true, OutcomeStatus::Inconclusive),
            test_case("t3", true, OutcomeStatus::Failed),
        ];
        assert_eq!(evaluate_aggregate_status(&tests), AggregateStatus::Failed);
    }

    #[test]
    fn required_non_passing_incomplete_statuses_yield_incomplete() {
        for status in [
            OutcomeStatus::Blocked,
            OutcomeStatus::Unsupported,
            OutcomeStatus::Inconclusive,
            OutcomeStatus::NotRun,
        ] {
            let tests = vec![
                test_case("t1", true, OutcomeStatus::Passed),
                test_case("t2", true, status),
            ];
            assert_eq!(
                evaluate_aggregate_status(&tests),
                AggregateStatus::Incomplete,
                "status {status:?} should aggregate to Incomplete"
            );
        }
    }

    #[test]
    fn rejects_unsupported_schema_version() {
        let raw = r#"{"schema_version": 2, "tests": [{"name": "a", "required": true, "status": "passed"}]}"#;
        let err = parse_and_validate_input(raw).unwrap_err();
        assert_eq!(err, PolicyError::UnsupportedSchemaVersion(2));
    }

    #[test]
    fn rejects_unknown_status() {
        let raw = r#"{"schema_version": 1, "tests": [{"name": "a", "required": true, "status": "flaky"}]}"#;
        let err = parse_and_validate_input(raw).unwrap_err();
        assert!(matches!(err, PolicyError::InvalidJson(_)));
    }

    #[test]
    fn rejects_unknown_fields_in_root_and_test() {
        let root_extra = r#"{"schema_version": 1, "extra": 1, "tests": [{"name": "a", "required": true, "status": "passed"}]}"#;
        assert!(matches!(
            parse_and_validate_input(root_extra),
            Err(PolicyError::InvalidJson(_))
        ));

        let item_extra = r#"{"schema_version": 1, "tests": [{"name": "a", "required": true, "status": "passed", "note": "x"}]}"#;
        assert!(matches!(
            parse_and_validate_input(item_extra),
            Err(PolicyError::InvalidJson(_))
        ));
    }

    #[test]
    fn rejects_missing_required_fields() {
        let missing_required_flag =
            r#"{"schema_version": 1, "tests": [{"name": "a", "status": "passed"}]}"#;
        assert!(matches!(
            parse_and_validate_input(missing_required_flag),
            Err(PolicyError::InvalidJson(_))
        ));

        let missing_version = r#"{"tests": [{"name": "a", "required": true, "status": "passed"}]}"#;
        assert!(matches!(
            parse_and_validate_input(missing_version),
            Err(PolicyError::InvalidJson(_))
        ));
    }

    #[test]
    fn rejects_duplicate_test_names() {
        let raw = r#"{
            "schema_version": 1,
            "tests": [
                {"name": "login", "required": true, "status": "passed"},
                {"name": "login", "required": false, "status": "failed"}
            ]
        }"#;
        let err = parse_and_validate_input(raw).unwrap_err();
        assert_eq!(err, PolicyError::DuplicateTestName("login".to_string()));
    }

    #[test]
    fn rejects_empty_test_name() {
        let raw = r#"{"schema_version": 1, "tests": [{"name": "  ", "required": true, "status": "passed"}]}"#;
        let err = parse_and_validate_input(raw).unwrap_err();
        assert_eq!(err, PolicyError::EmptyTestName);
    }

    #[test]
    fn rejects_malformed_json_without_echoing_full_input() {
        let secret_marker = "SECRET_MARKER_DO_NOT_ECHO";
        let raw = format!("{{\"schema_version\": 1, \"broken\": {secret_marker}");
        let err = parse_and_validate_input(&raw).unwrap_err();
        let msg = err.to_string();
        assert!(!msg.contains(secret_marker));
    }
}
