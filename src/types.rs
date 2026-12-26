use serde::{Deserialize, Serialize};
use std::fmt;

/// Current supported JSON schema version for outcome inputs and outputs.
pub const SCHEMA_VERSION: u32 = 1;

/// Individual test outcome status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeStatus {
    Passed,
    Failed,
    Error,
    Blocked,
    Unsupported,
    Inconclusive,
    NotRun,
}

/// Aggregate verdict derived from a collection of test outcomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AggregateStatus {
    Passed,
    Failed,
    Error,
    Incomplete,
}

/// A single named test outcome entry in the versioned input/output payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestOutcome {
    pub name: String,
    pub required: bool,
    pub status: OutcomeStatus,
}

/// Versioned local JSON input containing named test outcomes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutcomeSummaryInput {
    pub schema_version: u32,
    pub tests: Vec<TestOutcome>,
}

/// Per-status counts across all recorded test outcomes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusCounts {
    pub passed: usize,
    pub failed: usize,
    pub error: usize,
    pub blocked: usize,
    pub unsupported: usize,
    pub inconclusive: usize,
    pub not_run: usize,
}

impl StatusCounts {
    /// Increments the counter corresponding to `status`.
    pub fn increment(&mut self, status: OutcomeStatus) {
        match status {
            OutcomeStatus::Passed => self.passed += 1,
            OutcomeStatus::Failed => self.failed += 1,
            OutcomeStatus::Error => self.error += 1,
            OutcomeStatus::Blocked => self.blocked += 1,
            OutcomeStatus::Unsupported => self.unsupported += 1,
            OutcomeStatus::Inconclusive => self.inconclusive += 1,
            OutcomeStatus::NotRun => self.not_run += 1,
        }
    }
}

/// Versioned JSON result written by the outcome summary CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutcomeSummaryOutput {
    pub schema_version: u32,
    pub aggregate_status: AggregateStatus,
    pub total_tests: usize,
    pub required_tests: usize,
    pub optional_tests: usize,
    pub counts: StatusCounts,
    pub tests: Vec<TestOutcome>,
}

/// Errors produced when parsing or validating outcome inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyError {
    InvalidJson(String),
    UnsupportedSchemaVersion(u32),
    EmptyTests,
    EmptyTestName,
    DuplicateTestName(String),
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson(_) => {
                write!(
                    f,
                    "malformed or invalid outcome JSON: schema or syntax validation failed"
                )
            }
            Self::UnsupportedSchemaVersion(v) => {
                write!(
                    f,
                    "unsupported schema_version {v}; expected {SCHEMA_VERSION}"
                )
            }
            Self::EmptyTests => write!(f, "tests collection must not be empty"),
            Self::EmptyTestName => write!(f, "test name must not be empty"),
            Self::DuplicateTestName(_) => write!(f, "duplicate test name"),
        }
    }
}

impl std::error::Error for PolicyError {}
