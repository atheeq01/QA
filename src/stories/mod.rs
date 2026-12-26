use crate::ai::scrub_secret;
use crate::business_oracle;
use crate::policy;
use crate::probe;
use crate::runtime;
use crate::scenario;
use crate::source_graph;
use crate::types::{
    AggregateStatus, OutcomeStatus, OutcomeSummaryInput, OutcomeSummaryOutput, SCHEMA_VERSION,
    TestOutcome,
};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub const STORY_SCHEMA_VERSION: u32 = 1;
pub const CONTEXT_SIZE_UNIT_LABEL: &str = "utf8_bytes_and_unicode_chars";

const MAX_STORY_BYTES: usize = 64 * 1024;
const MAX_STORY_LINES: usize = 512;
const MAX_CLAUSES_PER_SECTION: usize = 32;
const MAX_OPERATIONS: usize = 16;
const MAX_EVIDENCE_REFS: usize = 16;
const MAX_TARGET_CONTROLS: usize = 32;
const MAX_REPORT_MD_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoryScope {
    Action,
    Feature,
    Project,
}

impl StoryScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Action => "action",
            Self::Feature => "feature",
            Self::Project => "project",
        }
    }

    fn parse(raw: &str) -> Result<Self, StoryError> {
        match raw.trim() {
            "action" => Ok(Self::Action),
            "feature" => Ok(Self::Feature),
            "project" => Ok(Self::Project),
            other => Err(StoryError::InvalidFrontMatter(format!(
                "unsupported scope '{other}'"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovedStoryFixture {
    Web,
    Tauri,
    Winforms,
    Wpf,
}

impl ApprovedStoryFixture {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Tauri => "tauri",
            Self::Winforms => "winforms",
            Self::Wpf => "wpf",
        }
    }

    pub fn fixture_dir(self) -> &'static str {
        match self {
            Self::Web => "fixtures/web",
            Self::Tauri => "fixtures/tauri",
            Self::Winforms => "fixtures/winforms",
            Self::Wpf => "fixtures/wpf",
        }
    }

    pub fn lifecycle_profile(self) -> Option<&'static str> {
        match self {
            Self::Web => Some("web-dev"),
            Self::Tauri | Self::Winforms | Self::Wpf => None,
        }
    }

    fn parse(raw: &str) -> Result<Self, StoryError> {
        match raw.trim() {
            "web" => Ok(Self::Web),
            "tauri" => Ok(Self::Tauri),
            "winforms" => Ok(Self::Winforms),
            "wpf" => Ok(Self::Wpf),
            other => Err(StoryError::InvalidFrontMatter(format!(
                "unapproved fixture '{other}'"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegisteredStoryOp {
    ProbeFixture,
    VerifySourceScope,
    ValidateScenario,
    VerifyLifecycle,
    VerifyBusinessOracle,
    VerifyEvidenceRefs,
    VerifyPolicyOutcome,
    ReplayBrowserScenario,
}

impl RegisteredStoryOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ProbeFixture => "probe_fixture",
            Self::VerifySourceScope => "verify_source_scope",
            Self::ValidateScenario => "validate_scenario",
            Self::VerifyLifecycle => "verify_lifecycle",
            Self::VerifyBusinessOracle => "verify_business_oracle",
            Self::VerifyEvidenceRefs => "verify_evidence_refs",
            Self::VerifyPolicyOutcome => "verify_policy_outcome",
            Self::ReplayBrowserScenario => "replay_browser_scenario",
        }
    }

    fn parse(raw: &str) -> Result<Self, StoryError> {
        match raw.trim() {
            "probe_fixture" => Ok(Self::ProbeFixture),
            "verify_source_scope" => Ok(Self::VerifySourceScope),
            "validate_scenario" => Ok(Self::ValidateScenario),
            "verify_lifecycle" => Ok(Self::VerifyLifecycle),
            "verify_business_oracle" => Ok(Self::VerifyBusinessOracle),
            "verify_evidence_refs" => Ok(Self::VerifyEvidenceRefs),
            "verify_policy_outcome" => Ok(Self::VerifyPolicyOutcome),
            "replay_browser_scenario" => Ok(Self::ReplayBrowserScenario),
            other => Err(StoryError::UnregisteredOperation(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryFrontMatter {
    pub schema_version: u32,
    pub story_id: String,
    pub version: u32,
    pub scope: StoryScope,
    pub fixture: ApprovedStoryFixture,
    pub approved: bool,
    pub target_controls: Vec<String>,
    pub operations: Vec<RegisteredStoryOp>,
    pub evidence_refs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GivenWhenThen {
    pub given: Vec<String>,
    pub when: Vec<String>,
    pub then: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParsedStory {
    pub front_matter: StoryFrontMatter,
    pub title: String,
    pub gwt: GivenWhenThen,
    pub body_evidence_refs: Vec<String>,
    pub digest_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScopeContextMetrics {
    pub scope: StoryScope,
    pub bytes: usize,
    pub chars: usize,
    pub lines: usize,
    pub control_count: usize,
    pub unit_label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceRefKind {
    RegisteredSynthetic,
    LocalQaArtifact,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValidatedEvidenceRef {
    pub reference: String,
    pub kind: EvidenceRefKind,
    pub accepted: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoryRunMode {
    OfflineDeterministic,
    LiveBrowser,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryStatusReport {
    pub schema_version: u32,
    pub story_id: String,
    pub story_version: u32,
    pub scope: StoryScope,
    pub fixture: ApprovedStoryFixture,
    pub story_digest_sha256: String,
    pub reused_from_digest: Option<String>,
    pub replay_deterministic: bool,
    pub observed_browser_run_id: Option<String>,
    pub context_metrics: ScopeContextMetrics,
    pub registered_operations: Vec<RegisteredStoryOp>,
    pub evidence_refs: Vec<ValidatedEvidenceRef>,
    pub outcome: OutcomeSummaryOutput,
    pub aggregate_status: AggregateStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryExecutionArtifacts {
    pub status: StoryStatusReport,
    pub markdown_evidence: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoryError {
    InputTooLarge(usize),
    InvalidControlChars,
    MissingFrontMatter,
    InvalidFrontMatter(String),
    UnsupportedSchemaVersion(u32),
    UnapprovedStory,
    UnregisteredOperation(String),
    MissingGivenWhenThen(String),
    InvalidEvidenceRef(String),
    WorkspaceError(String),
}

impl fmt::Display for StoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge(n) => {
                write!(
                    f,
                    "story input ({n} bytes) exceeds max {MAX_STORY_BYTES} bytes"
                )
            }
            Self::InvalidControlChars => {
                write!(f, "story input contains disallowed control characters")
            }
            Self::MissingFrontMatter => {
                write!(f, "story must start with delimited YAML front matter (---)")
            }
            Self::InvalidFrontMatter(msg) => write!(f, "invalid story front matter: {msg}"),
            Self::UnsupportedSchemaVersion(v) => write!(
                f,
                "unsupported story schema_version {v}; expected {STORY_SCHEMA_VERSION}"
            ),
            Self::UnapprovedStory => write!(f, "story is not marked approved: true"),
            Self::UnregisteredOperation(op) => {
                write!(f, "unregistered story operation '{op}'")
            }
            Self::MissingGivenWhenThen(sec) => {
                write!(f, "story missing required '{sec}' clauses")
            }
            Self::InvalidEvidenceRef(msg) => write!(f, "invalid evidence reference: {msg}"),
            Self::WorkspaceError(msg) => write!(f, "story execution error: {msg}"),
        }
    }
}

impl std::error::Error for StoryError {}

pub fn builtin_story_markdown(scope: StoryScope) -> &'static str {
    match scope {
        StoryScope::Action => {
            r#"---
schema_version: 1
story_id: STORY-ACTION-SEARCH-001
version: 1
scope: action
fixture: web
approved: true
target_controls:
  - search-input
  - search-submit
  - search-results
operations:
  - probe_fixture
  - verify_source_scope
  - replay_browser_scenario
  - verify_evidence_refs
  - verify_policy_outcome
evidence_refs:
  - evidence://qa-forge/web/action-search-submit
---
# Action Story: Web Search Submit

## Given
- The approved synthetic web fixture is indexed and ready on the dashboard search form.

## When
- The user enters a query in search-input and activates search-submit.

## Then
- search-results renders deterministic matching customer rows.

## Evidence
- [Action search evidence](evidence://qa-forge/web/action-search-submit)
"#
        }
        StoryScope::Feature => {
            r#"---
schema_version: 1
story_id: STORY-FEATURE-LOGIN-SEARCH-001
version: 1
scope: feature
fixture: web
approved: true
target_controls:
  - login-page
  - username
  - synthetic-secret
  - sign-in
  - dashboard-page
  - signed-in-banner
  - search-input
  - search-submit
  - search-results
operations:
  - probe_fixture
  - verify_source_scope
  - validate_scenario
  - verify_lifecycle
  - replay_browser_scenario
  - verify_evidence_refs
  - verify_policy_outcome
evidence_refs:
  - evidence://qa-forge/web/feature-login-search
---
# Feature Story: Web Login and Customer Search

## Given
- The approved synthetic web fixture is built and served under the web-dev lifecycle profile.
- The builtin login-search scenario is validated against the approved scenario schema.

## When
- A synthetic user signs in via username, synthetic-secret, and sign-in, then queries search-input and clicks search-submit.

## Then
- dashboard-page and signed-in-banner appear, and search-results displays the expected synthetic customer records.

## Evidence
- [Feature login-search evidence](evidence://qa-forge/web/feature-login-search)
"#
        }
        StoryScope::Project => {
            r#"---
schema_version: 1
story_id: STORY-PROJECT-WEB-BA-001
version: 1
scope: project
fixture: web
approved: true
target_controls:
  - app-ready
  - login-page
  - username
  - synthetic-secret
  - department-select
  - remember-me
  - sign-in
  - open-dashboard
  - dashboard-page
  - signed-in-banner
  - search-input
  - search-submit
  - search-results
  - customers-nav
  - customers-page
  - settings-nav
  - settings-page
  - back-to-login
operations:
  - probe_fixture
  - verify_source_scope
  - validate_scenario
  - verify_lifecycle
  - verify_business_oracle
  - replay_browser_scenario
  - verify_evidence_refs
  - verify_policy_outcome
evidence_refs:
  - evidence://qa-forge/web/project-ba-summary
  - evidence://qa-forge/web/business-oracle-order
---
# Project BA Story: Full Synthetic Web Fixture Verification

## Given
- The approved synthetic web fixture passes project probe, source-graph indexing, and web-dev lifecycle validation.
- The synthetic business oracle and login-search scenario contracts are registered and approved.

## When
- The login and search replay and the separate synthetic HTTP and SQLite business oracle execute. The source index checks that the customers and settings controls are declared.

## Then
- Every required control exists in source, scenario and oracle contracts pass, and strict policy produces a Passing verdict.

## Evidence
- [Project BA summary evidence](evidence://qa-forge/web/project-ba-summary)
- [Synthetic business oracle evidence](evidence://qa-forge/web/business-oracle-order)
"#
        }
    }
}

fn validate_identifier(raw: &str, field: &str) -> Result<String, StoryError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(StoryError::InvalidFrontMatter(format!(
            "{field} must be 1..=64 characters"
        )));
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(StoryError::InvalidFrontMatter(format!(
            "{field} contains invalid characters"
        )));
    }
    Ok(trimmed.to_string())
}

fn strip_quotes(raw: &str) -> &str {
    let t = raw.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        &t[1..t.len() - 1]
    } else {
        t
    }
}

fn validate_evidence_ref_syntax(raw: &str) -> Result<EvidenceRefKind, StoryError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 {
        return Err(StoryError::InvalidEvidenceRef(
            "reference must be 1..=256 characters".to_string(),
        ));
    }
    if trimmed.contains("..") || trimmed.contains('\\') || trimmed.contains('\0') {
        return Err(StoryError::InvalidEvidenceRef(format!(
            "disallowed path characters in '{trimmed}'"
        )));
    }
    if let Some(rest) = trimmed.strip_prefix("evidence://qa-forge/") {
        if rest.is_empty()
            || !rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'/' | b'.'))
        {
            return Err(StoryError::InvalidEvidenceRef(format!(
                "invalid synthetic evidence URI '{trimmed}'"
            )));
        }
        return Ok(EvidenceRefKind::RegisteredSynthetic);
    }
    if let Some(rest) = trimmed.strip_prefix(".qa-data/") {
        if rest.is_empty()
            || !rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'/' | b'.'))
        {
            return Err(StoryError::InvalidEvidenceRef(format!(
                "invalid local artifact path '{trimmed}'"
            )));
        }
        return Ok(EvidenceRefKind::LocalQaArtifact);
    }
    Err(StoryError::InvalidEvidenceRef(format!(
        "unaccepted evidence scheme or root '{trimmed}'"
    )))
}

fn extract_markdown_links(line: &str) -> Vec<String> {
    let mut links = Vec::new();
    let mut rest = line;
    while let Some(open_bracket) = rest.find('[') {
        let after_bracket = &rest[open_bracket + 1..];
        let Some(close_bracket) = after_bracket.find("](") else {
            break;
        };
        let after_paren = &after_bracket[close_bracket + 2..];
        let Some(close_paren) = after_paren.find(')') else {
            break;
        };
        let target = after_paren[..close_paren].trim();
        if !target.is_empty() {
            links.push(target.to_string());
        }
        rest = &after_paren[close_paren + 1..];
    }
    links
}

fn compute_sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

pub fn parse_story_markdown(raw: &str) -> Result<ParsedStory, StoryError> {
    if raw.len() > MAX_STORY_BYTES {
        return Err(StoryError::InputTooLarge(raw.len()));
    }
    if raw
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(StoryError::InvalidControlChars);
    }

    let lines: Vec<&str> = raw.lines().collect();
    if lines.len() > MAX_STORY_LINES {
        return Err(StoryError::InputTooLarge(raw.len()));
    }
    if lines.first().map(|l| l.trim()) != Some("---") {
        return Err(StoryError::MissingFrontMatter);
    }

    let Some(end_idx) = lines[1..].iter().position(|l| l.trim() == "---") else {
        return Err(StoryError::InvalidFrontMatter(
            "unclosed YAML front matter".to_string(),
        ));
    };
    let fm_lines = &lines[1..1 + end_idx];
    let body_lines = &lines[2 + end_idx..];

    let front_matter = parse_front_matter(fm_lines)?;
    let (title, gwt, body_evidence_refs) = parse_markdown_body(body_lines)?;

    Ok(ParsedStory {
        front_matter,
        title,
        gwt,
        body_evidence_refs,
        digest_sha256: compute_sha256_hex(raw),
    })
}

fn parse_front_matter(lines: &[&str]) -> Result<StoryFrontMatter, StoryError> {
    let mut schema_version: Option<u32> = None;
    let mut story_id: Option<String> = None;
    let mut version: Option<u32> = None;
    let mut scope: Option<StoryScope> = None;
    let mut fixture: Option<ApprovedStoryFixture> = None;
    let mut approved: Option<bool> = None;
    let mut target_controls: Option<Vec<String>> = None;
    let mut operations: Option<Vec<RegisteredStoryOp>> = None;
    let mut evidence_refs: Option<Vec<String>> = None;

    let mut active_list: Option<&str> = None;
    let mut seen_keys = BTreeSet::new();

    for line in lines {
        if line.contains('\t') {
            return Err(StoryError::InvalidFrontMatter(
                "tabs are not permitted in front matter".to_string(),
            ));
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('&') || trimmed.starts_with('*') {
            return Err(StoryError::InvalidFrontMatter(
                "YAML anchors and aliases are not permitted".to_string(),
            ));
        }
        if let Some(item_raw) = trimmed.strip_prefix("- ") {
            let item = strip_quotes(item_raw);
            let Some(list_key) = active_list else {
                return Err(StoryError::InvalidFrontMatter(
                    "list item without preceding key".to_string(),
                ));
            };
            match list_key {
                "target_controls" => {
                    let list = target_controls.get_or_insert_with(Vec::new);
                    if list.len() >= MAX_TARGET_CONTROLS {
                        return Err(StoryError::InvalidFrontMatter(
                            "too many target_controls".to_string(),
                        ));
                    }
                    list.push(validate_identifier(item, "target_controls")?);
                }
                "operations" => {
                    let list = operations.get_or_insert_with(Vec::new);
                    if list.len() >= MAX_OPERATIONS {
                        return Err(StoryError::InvalidFrontMatter(
                            "too many operations".to_string(),
                        ));
                    }
                    list.push(RegisteredStoryOp::parse(item)?);
                }
                "evidence_refs" => {
                    let list = evidence_refs.get_or_insert_with(Vec::new);
                    if list.len() >= MAX_EVIDENCE_REFS {
                        return Err(StoryError::InvalidFrontMatter(
                            "too many evidence_refs".to_string(),
                        ));
                    }
                    validate_evidence_ref_syntax(item)?;
                    list.push(item.to_string());
                }
                _ => {
                    return Err(StoryError::InvalidFrontMatter(format!(
                        "key '{list_key}' does not accept list items"
                    )));
                }
            }
            continue;
        }

        active_list = None;
        let Some((raw_key, raw_val)) = trimmed.split_once(':') else {
            return Err(StoryError::InvalidFrontMatter(format!(
                "expected 'key: value', got '{trimmed}'"
            )));
        };
        let key = raw_key.trim();
        let val = strip_quotes(raw_val);
        if !seen_keys.insert(key.to_string()) {
            return Err(StoryError::InvalidFrontMatter(format!(
                "duplicate front matter key '{key}'"
            )));
        }

        match key {
            "schema_version" => {
                let v = val.parse::<u32>().map_err(|_| {
                    StoryError::InvalidFrontMatter("invalid schema_version".to_string())
                })?;
                if v != STORY_SCHEMA_VERSION {
                    return Err(StoryError::UnsupportedSchemaVersion(v));
                }
                schema_version = Some(v);
            }
            "story_id" => story_id = Some(validate_identifier(val, "story_id")?),
            "version" => {
                let v = val
                    .parse::<u32>()
                    .map_err(|_| StoryError::InvalidFrontMatter("invalid version".to_string()))?;
                if v == 0 {
                    return Err(StoryError::InvalidFrontMatter(
                        "version must be >= 1".to_string(),
                    ));
                }
                version = Some(v);
            }
            "scope" => scope = Some(StoryScope::parse(val)?),
            "fixture" => fixture = Some(ApprovedStoryFixture::parse(val)?),
            "approved" => match val {
                "true" => approved = Some(true),
                "false" => return Err(StoryError::UnapprovedStory),
                _ => {
                    return Err(StoryError::InvalidFrontMatter(
                        "approved must be true or false".to_string(),
                    ));
                }
            },
            "target_controls" => {
                if !val.is_empty() {
                    return Err(StoryError::InvalidFrontMatter(
                        "target_controls must be a YAML list".to_string(),
                    ));
                }
                active_list = Some("target_controls");
                target_controls = Some(Vec::new());
            }
            "operations" => {
                if !val.is_empty() {
                    return Err(StoryError::InvalidFrontMatter(
                        "operations must be a YAML list".to_string(),
                    ));
                }
                active_list = Some("operations");
                operations = Some(Vec::new());
            }
            "evidence_refs" => {
                if !val.is_empty() {
                    return Err(StoryError::InvalidFrontMatter(
                        "evidence_refs must be a YAML list".to_string(),
                    ));
                }
                active_list = Some("evidence_refs");
                evidence_refs = Some(Vec::new());
            }
            unknown => {
                return Err(StoryError::InvalidFrontMatter(format!(
                    "unknown front matter key '{unknown}'"
                )));
            }
        }
    }

    let target_controls = target_controls.unwrap_or_default();
    if target_controls.is_empty() {
        return Err(StoryError::InvalidFrontMatter(
            "target_controls must not be empty".to_string(),
        ));
    }
    let operations = operations.unwrap_or_default();
    if operations.is_empty() {
        return Err(StoryError::InvalidFrontMatter(
            "operations must not be empty".to_string(),
        ));
    }
    let evidence_refs = evidence_refs.unwrap_or_default();
    if evidence_refs.is_empty() {
        return Err(StoryError::InvalidFrontMatter(
            "evidence_refs must not be empty".to_string(),
        ));
    }
    if approved != Some(true) {
        return Err(StoryError::UnapprovedStory);
    }

    Ok(StoryFrontMatter {
        schema_version: schema_version
            .ok_or_else(|| StoryError::InvalidFrontMatter("missing schema_version".to_string()))?,
        story_id: story_id
            .ok_or_else(|| StoryError::InvalidFrontMatter("missing story_id".to_string()))?,
        version: version
            .ok_or_else(|| StoryError::InvalidFrontMatter("missing version".to_string()))?,
        scope: scope.ok_or_else(|| StoryError::InvalidFrontMatter("missing scope".to_string()))?,
        fixture: fixture
            .ok_or_else(|| StoryError::InvalidFrontMatter("missing fixture".to_string()))?,
        approved: true,
        target_controls,
        operations,
        evidence_refs,
    })
}

fn parse_markdown_body(lines: &[&str]) -> Result<(String, GivenWhenThen, Vec<String>), StoryError> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        None,
        Given,
        When,
        Then,
        Evidence,
    }

    let mut title = String::new();
    let mut section = Section::None;
    let mut given = Vec::new();
    let mut when = Vec::new();
    let mut then = Vec::new();
    let mut body_evidence_refs = Vec::new();

    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(h1) = trimmed.strip_prefix("# ") {
            if title.is_empty() {
                title = h1.trim().to_string();
            }
            continue;
        }
        if let Some(h2) = trimmed.strip_prefix("## ") {
            let norm = h2.trim().to_ascii_lowercase();
            section = match norm.as_str() {
                "given" => Section::Given,
                "when" => Section::When,
                "then" => Section::Then,
                "evidence" => Section::Evidence,
                _ => Section::None,
            };
            continue;
        }

        let item = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .unwrap_or(trimmed)
            .trim();

        match section {
            Section::Given => {
                if given.len() < MAX_CLAUSES_PER_SECTION && !item.is_empty() {
                    given.push(item.to_string());
                }
            }
            Section::When => {
                if when.len() < MAX_CLAUSES_PER_SECTION && !item.is_empty() {
                    when.push(item.to_string());
                }
            }
            Section::Then => {
                if then.len() < MAX_CLAUSES_PER_SECTION && !item.is_empty() {
                    then.push(item.to_string());
                }
            }
            Section::Evidence => {
                for link in extract_markdown_links(trimmed) {
                    validate_evidence_ref_syntax(&link)?;
                    if body_evidence_refs.len() < MAX_EVIDENCE_REFS {
                        body_evidence_refs.push(link);
                    }
                }
            }
            Section::None => {}
        }
    }

    if given.is_empty() {
        return Err(StoryError::MissingGivenWhenThen("Given".to_string()));
    }
    if when.is_empty() {
        return Err(StoryError::MissingGivenWhenThen("When".to_string()));
    }
    if then.is_empty() {
        return Err(StoryError::MissingGivenWhenThen("Then".to_string()));
    }
    if title.is_empty() {
        title = "Untitled QA Story".to_string();
    }

    Ok((
        title,
        GivenWhenThen { given, when, then },
        body_evidence_refs,
    ))
}

pub fn build_scoped_context(
    story: &ParsedStory,
    workspace_root: &Path,
) -> Result<(String, ScopeContextMetrics), StoryError> {
    let canonical_workspace =
        fs::canonicalize(workspace_root).map_err(|e| StoryError::WorkspaceError(e.to_string()))?;
    let fixture_root = canonical_workspace.join(story.front_matter.fixture.fixture_dir());
    if fs::canonicalize(&fixture_root).ok().as_deref() != Some(fixture_root.as_path()) {
        return Err(StoryError::WorkspaceError(
            "approved fixture is missing or redirected".into(),
        ));
    }
    let mut ctx = String::new();
    ctx.push_str(&format!(
        "story_id={} scope={} fixture={}\n",
        story.front_matter.story_id,
        story.front_matter.scope.as_str(),
        story.front_matter.fixture.as_str()
    ));
    for g in &story.gwt.given {
        ctx.push_str(&format!("GIVEN: {g}\n"));
    }
    for w in &story.gwt.when {
        ctx.push_str(&format!("WHEN: {w}\n"));
    }
    for t in &story.gwt.then {
        ctx.push_str(&format!("THEN: {t}\n"));
    }
    ctx.push_str(&format!(
        "CONTROLS: {}\n",
        story.front_matter.target_controls.join(", ")
    ));

    if matches!(
        story.front_matter.scope,
        StoryScope::Feature | StoryScope::Project
    ) {
        let scen = scenario::builtin_login_search_scenario(None);
        ctx.push_str(&format!(
            "SCENARIO: id={} steps={} deadline_ms={}\n",
            scen.id,
            scen.steps.len(),
            scen.deadline_ms
        ));
    }

    if story.front_matter.scope == StoryScope::Project {
        if let Ok(probe_res) = probe::probe_project(&fixture_root) {
            ctx.push_str(&format!(
                "PROBE: profile={} manifests={} components={}\n",
                probe_res
                    .reviewed_profile
                    .as_ref()
                    .map_or("unknown", |value| value.id.as_str()),
                probe_res.manifests_inspected.len(),
                probe_res.candidate_components.len()
            ));
        }
        let app_tsx = fixture_root.join("src").join("App.tsx");
        if fs::canonicalize(&app_tsx).ok().as_deref() == Some(app_tsx.as_path()) {
            let mut src = String::new();
            fs::File::open(&app_tsx)
                .and_then(|file| {
                    file.take((MAX_STORY_BYTES + 1) as u64)
                        .read_to_string(&mut src)
                })
                .map_err(|e| StoryError::WorkspaceError(e.to_string()))?;
            if src.len() > MAX_STORY_BYTES {
                return Err(StoryError::InputTooLarge(src.len()));
            }
            for line in src.lines().filter(|l| l.contains("data-testid")) {
                ctx.push_str("SOURCE_CONTROL: ");
                ctx.push_str(line.trim());
                ctx.push('\n');
            }
        }
    }

    let metrics = ScopeContextMetrics {
        scope: story.front_matter.scope,
        bytes: ctx.len(),
        chars: ctx.chars().count(),
        lines: ctx.lines().count(),
        control_count: story.front_matter.target_controls.len(),
        unit_label: CONTEXT_SIZE_UNIT_LABEL.to_string(),
    };
    Ok((ctx, metrics))
}

fn validate_evidence_refs(story: &ParsedStory, qa_data_root: &Path) -> Vec<ValidatedEvidenceRef> {
    let mut all_refs: BTreeSet<String> = story.front_matter.evidence_refs.iter().cloned().collect();
    for r in &story.body_evidence_refs {
        all_refs.insert(r.clone());
    }

    all_refs
        .into_iter()
        .map(|reference| match validate_evidence_ref_syntax(&reference) {
            Ok(EvidenceRefKind::RegisteredSynthetic) => ValidatedEvidenceRef {
                reference,
                kind: EvidenceRefKind::RegisteredSynthetic,
                accepted: false,
                reason: "awaiting fresh registered check evidence".into(),
            },
            Ok(EvidenceRefKind::LocalQaArtifact) => {
                let rel = reference.strip_prefix(".qa-data/").unwrap_or("");
                let mut safe = true;
                for comp in Path::new(rel).components() {
                    if !matches!(comp, Component::Normal(_)) {
                        safe = false;
                        break;
                    }
                }
                let candidate = qa_data_root.join(rel);
                let exists = safe
                    && candidate.is_file()
                    && fs::canonicalize(&candidate).ok().as_deref() == Some(candidate.as_path());
                ValidatedEvidenceRef {
                    reference,
                    kind: EvidenceRefKind::LocalQaArtifact,
                    accepted: false,
                    reason: if exists {
                        "local reference is present; it has no fresh run binding".to_string()
                    } else {
                        "missing or invalid local .qa-data artifact".to_string()
                    },
                }
            }
            Err(err) => ValidatedEvidenceRef {
                reference,
                kind: EvidenceRefKind::LocalQaArtifact,
                accepted: false,
                reason: err.to_string(),
            },
        })
        .collect()
}

fn execute_owned_browser_replay(scope: StoryScope) -> Result<String, String> {
    let raw = runtime::execute_dev_command(runtime::DevCommand::Start {
        profile: runtime::APPROVED_PROFILE_ID.into(),
        timeout_ms: runtime::DEFAULT_START_TIMEOUT_MS,
    })
    .map_err(|(_, err)| err)?;
    let ready: runtime::RunState = serde_json::from_str(&raw).map_err(|err| err.to_string())?;
    let mut scenario = scenario::builtin_login_search_scenario(None);
    if scope == StoryScope::Action {
        scenario
            .steps
            .retain(|step| step.id != "s13_assert_keydowns_fired");
        let step = scenario
            .steps
            .iter_mut()
            .find(|step| step.id == "s11_press_enter_search");
        if let Some(step) = step {
            step.id = "story_click_search_submit".into();
            step.op = scenario::ScenarioOp::Click {
                locator: crate::browser::dom::FindQuery::TestId {
                    test_id: "search-submit".into(),
                },
            };
        }
    }
    let secrets = crate::browser::act::SecretStore::with_synthetic_defaults();
    let result = scenario::execute_approved_scenario(&scenario, &secrets);
    let stop = runtime::execute_dev_command(runtime::DevCommand::Stop {
        run_id: Some(ready.run_id),
    })
    .map_err(|(_, err)| err)?;
    let stopped: runtime::RunState = serde_json::from_str(&stop).map_err(|err| err.to_string())?;
    let replay = result?;
    if stopped.cleanup_confirmed
        && replay.cleanup_confirmed
        && replay.zero_ai_calls
        && replay.aggregate_status == AggregateStatus::Passed
    {
        Ok(replay.run_id)
    } else {
        Err("approved browser replay or owned cleanup did not pass".into())
    }
}

fn verify_controls_in_source_graph(
    fixture_root: &Path,
    db_path: &Path,
    target_controls: &[String],
) -> Result<(), String> {
    let _report = source_graph::index(fixture_root, db_path, "s14-story-verify")?;
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("failed opening source graph db: {e}"))?;
    let mut stmt = conn
        .prepare("SELECT COUNT(*) FROM controls WHERE test_id = ?1")
        .map_err(|e| format!("failed preparing control lookup: {e}"))?;

    let mut missing = Vec::new();
    for ctrl in target_controls {
        let count: i64 = stmt
            .query_row([ctrl.as_str()], |row| row.get(0))
            .map_err(|e| format!("control lookup failed for '{ctrl}': {e}"))?;
        if count == 0 {
            missing.push(ctrl.as_str());
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "target controls missing from source graph: {}",
            missing.join(", ")
        ))
    }
}

pub fn execute_story_with_reuse(
    raw_markdown: &str,
    previous_digest: Option<&str>,
    mode: StoryRunMode,
    workspace_root: &Path,
    qa_data_root: &Path,
) -> Result<StoryExecutionArtifacts, StoryError> {
    let parsed = parse_story_markdown(raw_markdown)?;
    let (_ctx, context_metrics) = build_scoped_context(&parsed, workspace_root)?;
    let mut evidence_refs = validate_evidence_refs(&parsed, qa_data_root);

    let fixture_root = workspace_root.join(parsed.front_matter.fixture.fixture_dir());
    let db_path = qa_data_root.join("stories_source_graph.sqlite");
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| StoryError::WorkspaceError(format!("failed creating qa_data dir: {e}")))?;
    }

    let mut outcomes: Vec<TestOutcome> = Vec::new();
    let mut observed_browser_run_id = None;
    let mut business_passed = false;
    for op in &parsed.front_matter.operations {
        let status = match op {
            RegisteredStoryOp::ProbeFixture => match probe::probe_project(&fixture_root) {
                Ok(_) => OutcomeStatus::Passed,
                Err(_) => OutcomeStatus::Failed,
            },
            RegisteredStoryOp::VerifySourceScope => {
                match verify_controls_in_source_graph(
                    &fixture_root,
                    &db_path,
                    &parsed.front_matter.target_controls,
                ) {
                    Ok(()) => OutcomeStatus::Passed,
                    Err(_) => OutcomeStatus::Failed,
                }
            }
            RegisteredStoryOp::ValidateScenario => {
                let scen = scenario::builtin_login_search_scenario(None);
                if parsed.front_matter.fixture == ApprovedStoryFixture::Web
                    && scenario::validate_scenario(&scen).is_ok()
                {
                    OutcomeStatus::Passed
                } else {
                    OutcomeStatus::Failed
                }
            }
            RegisteredStoryOp::VerifyLifecycle => {
                match parsed.front_matter.fixture.lifecycle_profile() {
                    Some(profile) if runtime::validate_profile_id(profile).is_ok() => {
                        OutcomeStatus::Passed
                    }
                    _ => OutcomeStatus::Unsupported,
                }
            }
            RegisteredStoryOp::VerifyBusinessOracle => match business_oracle::verify() {
                Ok(rep) if rep.verdict == business_oracle::OracleVerdict::Passed => {
                    business_passed = true;
                    OutcomeStatus::Passed
                }
                Ok(_) | Err(_) => OutcomeStatus::Failed,
            },
            RegisteredStoryOp::VerifyEvidenceRefs => {
                let expected = match parsed.front_matter.scope {
                    StoryScope::Action => "evidence://qa-forge/web/action-search-submit",
                    StoryScope::Feature => "evidence://qa-forge/web/feature-login-search",
                    StoryScope::Project => "evidence://qa-forge/web/project-ba-summary",
                };
                for evidence in &mut evidence_refs {
                    if evidence.kind == EvidenceRefKind::RegisteredSynthetic
                        && ((evidence.reference == expected && observed_browser_run_id.is_some())
                            || (parsed.front_matter.scope == StoryScope::Project
                                && business_passed
                                && evidence.reference
                                    == "evidence://qa-forge/web/business-oracle-order"))
                    {
                        evidence.accepted = true;
                        evidence.reason = "fresh registered check observed".into();
                    }
                }
                if !evidence_refs.is_empty() && evidence_refs.iter().all(|e| e.accepted) {
                    OutcomeStatus::Passed
                } else if mode == StoryRunMode::OfflineDeterministic
                    && !evidence_refs.is_empty()
                    && evidence_refs
                        .iter()
                        .all(|item| item.accepted || item.reference == expected)
                {
                    OutcomeStatus::NotRun
                } else {
                    OutcomeStatus::Failed
                }
            }
            RegisteredStoryOp::VerifyPolicyOutcome => {
                if outcomes.is_empty() {
                    OutcomeStatus::Inconclusive
                } else {
                    match policy::evaluate_aggregate_status(&outcomes) {
                        AggregateStatus::Passed => OutcomeStatus::Passed,
                        AggregateStatus::Failed => OutcomeStatus::Failed,
                        _ => OutcomeStatus::Inconclusive,
                    }
                }
            }
            RegisteredStoryOp::ReplayBrowserScenario => match mode {
                StoryRunMode::OfflineDeterministic => OutcomeStatus::NotRun,
                StoryRunMode::LiveBrowser => {
                    match execute_owned_browser_replay(parsed.front_matter.scope) {
                        Ok(run_id) => {
                            observed_browser_run_id = Some(run_id);
                            OutcomeStatus::Passed
                        }
                        Err(_) => OutcomeStatus::Failed,
                    }
                }
            },
        };
        outcomes.push(TestOutcome {
            name: op.as_str().to_string(),
            required: true,
            status,
        });
    }

    let summary_input = OutcomeSummaryInput {
        schema_version: SCHEMA_VERSION,
        tests: outcomes,
    };
    let outcome = policy::summarize(&summary_input)
        .map_err(|e| StoryError::WorkspaceError(format!("policy summarize failed: {e}")))?;
    let aggregate_status = outcome.aggregate_status;

    let reused_from_digest = previous_digest
        .filter(|prev| *prev == parsed.digest_sha256)
        .map(|s| s.to_string());
    // This API accepts a recipe digest only. Outcome equivalence needs two bound run records.
    let replay_deterministic = false;

    let status = StoryStatusReport {
        schema_version: STORY_SCHEMA_VERSION,
        story_id: parsed.front_matter.story_id.clone(),
        story_version: parsed.front_matter.version,
        scope: parsed.front_matter.scope,
        fixture: parsed.front_matter.fixture,
        story_digest_sha256: parsed.digest_sha256.clone(),
        reused_from_digest,
        replay_deterministic,
        observed_browser_run_id,
        context_metrics,
        registered_operations: parsed.front_matter.operations.clone(),
        evidence_refs,
        outcome,
        aggregate_status,
    };

    let markdown_evidence = render_sanitized_markdown_evidence(&parsed, &status, workspace_root);
    Ok(StoryExecutionArtifacts {
        status,
        markdown_evidence,
    })
}

pub fn sanitize_story_text(raw: &str, workspace_root: &Path) -> String {
    let mut cleaned = String::with_capacity(raw.len().min(MAX_REPORT_MD_BYTES));
    for ch in raw.chars() {
        if ch.is_control() && !matches!(ch, '\n' | '\r' | '\t') {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }

    let root_str = workspace_root.to_string_lossy();
    if !root_str.is_empty() {
        cleaned = cleaned.replace(root_str.as_ref(), "<repo>");
    }
    if let Ok(canon) = fs::canonicalize(workspace_root) {
        let canon_str = canon.to_string_lossy();
        if !canon_str.is_empty() {
            cleaned = cleaned.replace(canon_str.as_ref(), "<repo>");
        }
        if let Some(stripped) = canon_str.strip_prefix(r"\\?\") {
            cleaned = cleaned.replace(stripped, "<repo>");
        }
    }

    for env_key in [
        "GEMINI_API_KEY",
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "QA_AI_API_KEY",
    ] {
        if let Ok(secret) = std::env::var(env_key) {
            cleaned = scrub_secret(&cleaned, Some(&secret));
        }
    }

    if cleaned.len() > MAX_REPORT_MD_BYTES {
        let mut end = MAX_REPORT_MD_BYTES;
        while end > 0 && !cleaned.is_char_boundary(end) {
            end -= 1;
        }
        cleaned.truncate(end);
    }
    cleaned
}

fn render_sanitized_markdown_evidence(
    parsed: &ParsedStory,
    status: &StoryStatusReport,
    workspace_root: &Path,
) -> String {
    let mut md = String::new();
    md.push_str("---\n");
    md.push_str(&format!("schema_version: {}\n", status.schema_version));
    md.push_str(&format!("story_id: {}\n", status.story_id));
    md.push_str(&format!("version: {}\n", status.story_version));
    md.push_str(&format!("scope: {}\n", status.scope.as_str()));
    md.push_str(&format!("fixture: {}\n", status.fixture.as_str()));
    md.push_str(&format!(
        "story_digest_sha256: {}\n",
        status.story_digest_sha256
    ));
    md.push_str(&format!(
        "aggregate_status: {:?}\n",
        status.aggregate_status
    ));
    md.push_str("---\n\n");
    md.push_str(&format!("# {}\n\n", parsed.title));

    md.push_str("## Given\n");
    for item in &parsed.gwt.given {
        md.push_str(&format!("- {item}\n"));
    }
    md.push_str("\n## When\n");
    for item in &parsed.gwt.when {
        md.push_str(&format!("- {item}\n"));
    }
    md.push_str("\n## Then\n");
    for item in &parsed.gwt.then {
        md.push_str(&format!("- {item}\n"));
    }

    md.push_str("\n## Scoped Context Size\n");
    md.push_str(&format!(
        "- Unit: `{}` (not measured model tokens)\n",
        status.context_metrics.unit_label
    ));
    md.push_str(&format!(
        "- UTF-8 bytes: {}\n",
        status.context_metrics.bytes
    ));
    md.push_str(&format!(
        "- Unicode chars: {}\n",
        status.context_metrics.chars
    ));
    md.push_str(&format!("- Lines: {}\n", status.context_metrics.lines));
    md.push_str(&format!(
        "- Target controls: {}\n",
        status.context_metrics.control_count
    ));

    md.push_str("\n## Registered Checks & Outcome\n");
    for t in &status.outcome.tests {
        md.push_str(&format!("- `{}`: {:?}\n", t.name, t.status));
    }
    md.push_str(&format!(
        "- Replay reused from digest: {}\n",
        status.replay_deterministic
    ));
    md.push_str(&format!(
        "- Strict aggregate verdict: `{:?}`\n",
        status.aggregate_status
    ));

    md.push_str("\n## Accepted Evidence References\n");
    for ev in &status.evidence_refs {
        md.push_str(&format!(
            "- `{}` (accepted: {}, {})\n",
            ev.reference, ev.accepted, ev.reason
        ));
    }

    sanitize_story_text(&md, workspace_root)
}

pub fn workspace_root_from_manifest() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[cfg(test)]
mod tests;
