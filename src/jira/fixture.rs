use crate::{
    browser::OwnedBrowser,
    business_oracle::{LoopbackOracleServer, loopback_get_json_path},
    gitops::{func_diff, types::GitOid},
    rules::BusinessRule,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    path::Path,
    time::{Duration, Instant},
};

pub(super) const BUILD_PATH: &str = ".qa-forge/jira-build.json";
const UI_IDENTITY: &str = "/__qa/build";
const READBACK: &str = "/__qa/readback";
const TIMEOUT: Duration = Duration::from_secs(12);
const MAX_SCREENSHOT_BYTES: usize = 768 * 1024;
pub(super) const MAX_CAPTURE_BYTES: usize = 1200 * 1024;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BuildData {
    version: u32,
    target: String,
    ticket_key: String,
    story_id: String,
    rule_hash: String,
    defect_case: String,
    cases: Vec<BuildCase>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BuildCase {
    name: String,
    ui_minor: i64,
    api_minor: i64,
    sqlite_minor: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BuildIdentity {
    pub commit: String,
    pub artifact_sha256: String,
    pub run_id: String,
    pub target: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Observations {
    pub identity: BuildIdentity,
    pub values: BTreeMap<String, i64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawEvidence {
    pub identity: BuildIdentity,
    pub fixture_hash: String,
    pub ui: Observations,
    pub api: Observations,
    pub sqlite: Observations,
    pub screenshot_png: String,
    pub cleanup_confirmed: bool,
}

pub(super) struct Build {
    pub commit: GitOid,
    bytes: Vec<u8>,
    data: BuildData,
}

impl Build {
    pub(super) fn load(
        repo: &Path,
        commit: GitOid,
        ticket: &str,
        rule: &BusinessRule,
        rule_hash: &str,
    ) -> Result<Self, String> {
        let args = ["ls-tree", "--full-tree", commit.as_str(), "--", BUILD_PATH].map(str::to_owned);
        let out = func_diff::run_sanitized_git(repo, &args, 1024)?;
        let listing = std::str::from_utf8(&out.stdout).map_err(|err| err.to_string())?;
        if out.exit_code != Some(0)
            || out.stdout_exceeded
            || !listing.starts_with("100644 blob ")
            || !listing.trim_end().ends_with(BUILD_PATH)
        {
            return Err(
                "The pinned commit lacks a registered data-only Jira build artifact.".into(),
            );
        }
        let raw = match func_diff::read_git_blob_text(repo, &commit, BUILD_PATH)? {
            func_diff::BlobReadOutcome::Text(raw) if raw.len() <= 16 * 1024 => raw,
            _ => {
                return Err(
                    "The Jira build artifact is unsupported or exceeds its byte limit.".into(),
                );
            }
        };
        let data: BuildData = serde_json::from_str(&raw).map_err(|err| err.to_string())?;
        let expected: BTreeSet<_> = rule
            .worked_examples
            .iter()
            .map(|example| example.name.as_str())
            .collect();
        let actual: BTreeSet<_> = data.cases.iter().map(|case| case.name.as_str()).collect();
        if data.version != 1
            || data.target != rule.target
            || data.target != "synthetic-order-readback"
            || data.ticket_key != ticket
            || data.rule_hash != rule_hash
            || data.story_id != rule.story_id
            || actual != expected
            || data.cases.len() != expected.len()
            || !actual.contains(data.defect_case.as_str())
            || data.cases.iter().any(|case| {
                !case
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" -_".contains(&b))
            })
        {
            return Err("The Jira build does not match the exact ticket, rule, story and approved fixture cases.".into());
        }
        Ok(Self {
            commit,
            bytes: raw.into_bytes(),
            data,
        })
    }

    pub(super) fn identity(&self, run_id: &str) -> BuildIdentity {
        BuildIdentity {
            commit: self.commit.as_str().into(),
            artifact_sha256: crate::invoice::sha256(&self.bytes),
            run_id: run_id.into(),
            target: self.data.target.clone(),
        }
    }

    pub(super) fn defect_case(&self) -> &str {
        &self.data.defect_case
    }
}

pub(super) fn fixture_hash(rule: &BusinessRule, defect_case: &str) -> Result<String, String> {
    serde_json::to_vec(&(rule.rule_id.as_str(), defect_case, &rule.worked_examples))
        .map(|bytes| crate::invoice::sha256(&bytes))
        .map_err(|err| err.to_string())
}

pub(super) fn capture(
    build: &Build,
    run_id: &str,
    folder: &Path,
    fixture_hash: &str,
) -> Result<RawEvidence, String> {
    let expected = build.identity(run_id);
    let sqlite_path = folder.join(format!("{run_id}.sqlite"));
    seed_db(&sqlite_path, &expected, &build.data.cases)?;
    let server = launch(build, run_id)?;
    let port = server.port();
    let observed: BuildIdentity = loopback_get_json_path(port, UI_IDENTITY)?;
    if observed != expected {
        return Err("The running endpoint does not match the pinned build identity.".into());
    }
    let api: Observations = loopback_get_json_path(port, READBACK)?;
    let sqlite = read_db(&sqlite_path, &expected)?;
    let mut browser = OwnedBrowser::launch(&folder.join(format!("{run_id}-profile")), TIMEOUT)?;
    let url = format!("http://127.0.0.1:{port}/");
    browser
        .attach_and_verify_fixture(&url, TIMEOUT)
        .map_err(|error| format!("{error:?}"))?;
    let deadline = Instant::now() + TIMEOUT;
    let cdp = browser.cdp_mut().map_err(|error| format!("{error:?}"))?;
    let dom = cdp.send_command("Runtime.evaluate", json!({
        "expression": r"(() => { const ready = document.querySelectorAll('#app-ready'); if (ready.length !== 1) return null; const values = {}; for (const row of document.querySelectorAll('[data-qa-case]')) { const key = row.getAttribute('data-qa-case'); const text = row.textContent.trim(); if (Object.hasOwn(values, key) || !/^-?\d+$/.test(text) || !Number.isSafeInteger(Number(text))) return null; values[key] = Number(text); } return { identity: JSON.parse(ready[0].dataset.identity), values }; })()",
        "returnByValue": true
    }), deadline)?;
    let ui: Observations = serde_json::from_value(
        dom.pointer("/result/value")
            .cloned()
            .ok_or("CDP UI observations are missing.")?,
    )
    .map_err(|err| err.to_string())?;
    let screenshot = cdp.send_command(
        "Page.captureScreenshot",
        json!({"format":"png", "fromSurface":true}),
        deadline,
    )?;
    let screenshot_png = screenshot["data"]
        .as_str()
        .filter(|value| value.len() <= MAX_SCREENSHOT_BYTES * 2)
        .ok_or("The required screenshot is missing or oversized.")?
        .to_owned();
    validate_screenshot(&screenshot_png)?;
    let cleanup_confirmed = browser.close().is_complete();
    server.stop();
    Ok(RawEvidence {
        identity: observed,
        fixture_hash: fixture_hash.into(),
        ui,
        api,
        sqlite,
        screenshot_png,
        cleanup_confirmed,
    })
}

pub(super) fn validate_screenshot(data: &str) -> Result<(), String> {
    if data.len() > MAX_SCREENSHOT_BYTES * 2 {
        return Err("Screenshot exceeded its size bound.".into());
    }
    let decoded = STANDARD.decode(data).map_err(|err| err.to_string())?;
    if decoded.len() > MAX_SCREENSHOT_BYTES || !decoded.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("Screenshot is malformed or oversized.".into());
    }
    let mut reader = png::Decoder::new(std::io::Cursor::new(&decoded))
        .read_info()
        .map_err(|_| "Screenshot is not a valid PNG.")?;
    let size = reader.output_buffer_size();
    if !(1..=16 * 1024 * 1024).contains(&size) {
        return Err("Screenshot exceeds its decoded size bound.".into());
    }
    reader
        .next_frame(&mut vec![0; size])
        .map_err(|_| "Screenshot pixels could not be decoded.")?;
    Ok(())
}

fn launch(build: &Build, run_id: &str) -> Result<LoopbackOracleServer, String> {
    // Identity comes from the same immutable data supplied to this runner.
    let identity = build.identity(run_id);
    let identity_json = serde_json::to_string(&identity).map_err(|err| err.to_string())?;
    let api = Observations {
        identity,
        values: build
            .data
            .cases
            .iter()
            .map(|case| (case.name.clone(), case.api_minor))
            .collect(),
    };
    let rows = build
        .data
        .cases
        .iter()
        .map(|case| format!("<li data-qa-case=\"{}\">{}</li>", case.name, case.ui_minor))
        .collect::<String>();
    let mut html = String::from(
        "<!doctype html><meta charset='utf-8'><meta http-equiv='Content-Security-Policy' content=\"default-src 'none'\"><title>QA Forge Jira fixture</title>",
    );
    write!(html, "<main id='app-ready' data-testid='app-ready' data-identity='{}'><h1>Order observations</h1><ul>{rows}</ul></main>", identity_json)
        .map_err(|err| err.to_string())?;
    LoopbackOracleServer::spawn_routes(vec![
        ("/", "text/html; charset=utf-8", html),
        (UI_IDENTITY, "application/json", identity_json),
        (
            READBACK,
            "application/json",
            serde_json::to_string(&api).map_err(|err| err.to_string())?,
        ),
    ])
}

fn seed_db(path: &Path, identity: &BuildIdentity, cases: &[BuildCase]) -> Result<(), String> {
    let mut db = Connection::open(path).map_err(|err| err.to_string())?;
    let tx = db.transaction().map_err(|err| err.to_string())?;
    tx.execute_batch(
        "CREATE TABLE build (identity TEXT NOT NULL);
        CREATE TABLE observations (name TEXT PRIMARY KEY, value INTEGER NOT NULL);",
    )
    .map_err(|err| err.to_string())?;
    tx.execute(
        "INSERT INTO build VALUES (?1)",
        [serde_json::to_string(identity).map_err(|err| err.to_string())?],
    )
    .map_err(|err| err.to_string())?;
    for case in cases {
        tx.execute(
            "INSERT INTO observations VALUES (?1,?2)",
            params![case.name, case.sqlite_minor],
        )
        .map_err(|err| err.to_string())?;
    }
    tx.commit().map_err(|err| err.to_string())
}

fn read_db(path: &Path, expected: &BuildIdentity) -> Result<Observations, String> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|err| err.to_string())?;
    let raw: String = db
        .query_row("SELECT identity FROM build", [], |row| row.get(0))
        .map_err(|err| err.to_string())?;
    let identity: BuildIdentity = serde_json::from_str(&raw).map_err(|err| err.to_string())?;
    if &identity != expected {
        return Err("SQLite readback identity did not match the pinned build.".into());
    }
    let mut query = db
        .prepare("SELECT name,value FROM observations ORDER BY name")
        .map_err(|err| err.to_string())?;
    let values = query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|err| err.to_string())?
        .collect::<rusqlite::Result<_>>()
        .map_err(|err| err.to_string())?;
    Ok(Observations { identity, values })
}
