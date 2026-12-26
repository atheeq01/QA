use super::inspect_registered;
use crate::browser::snapshot_buttons::{ButtonSnapshot, inspect_html};
use crate::qe::boundaries::scan_repo_code_quality_with_progress;
use crate::run_progress::RunProgress;
use crate::sec_api::{
    HttpMethod, LoopbackHttpRequest, LoopbackTarget, parse_loopback_base_url, send_loopback_request,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    fmt::Write as _,
    fs,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static RUN_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Deserialize)]
pub struct WebExpectation {
    url: String,
    status: u16,
    text: String,
    #[serde(default)]
    inspect_buttons: bool,
}

#[derive(Serialize)]
struct Case {
    id: String,
    title: String,
    expected: String,
    observed: String,
    status: &'static str,
}

#[derive(Serialize)]
pub struct ProjectReview {
    workspace: String,
    directory: String,
    ba: String,
    cases: Vec<Case>,
    test_file: Option<String>,
    buttons_file: Option<&'static str>,
    graph_directory: String,
    qa: String,
    screenshot: Option<String>,
}

fn prepare_web(expectation: &WebExpectation) -> Result<(LoopbackTarget, String), String> {
    let url = expectation.url.trim();
    let target = parse_loopback_base_url(url)
        .map_err(|_| "Enter a local HTTP address, such as http://127.0.0.1:3000/health.")?;
    if url.len() > 512
        || crate::ai::scrub_secret(url, None) != url
        || !target
            .path_and_query
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~'))
        || !(200..=599).contains(&expectation.status)
    {
        return Err(
            "Use a local URL with a plain path and an expected HTTP status from 200 to 599.".into(),
        );
    }
    let expected_text = expectation.text.trim();
    if expected_text.len() > 160
        || expected_text.contains(['"', '\\', '{', '}'])
        || expected_text.chars().any(char::is_control)
        || crate::ai::scrub_secret(expected_text, None) != expected_text
    {
        return Err(
            "Use a short, non-sensitive response phrase without quotes, braces, or line breaks."
                .into(),
        );
    }
    let mut test = format!("GET {}\nHTTP {}\n", target.full_url(), expectation.status);
    if !expected_text.is_empty() {
        let _ = writeln!(test, "[Asserts]\nbody contains \"{expected_text}\"");
    }
    Ok((target, test))
}

pub fn review_project(
    id: &str,
    goal: &str,
    web: Option<WebExpectation>,
) -> Result<ProjectReview, String> {
    review_project_with_progress(id, goal, web, &Default::default())
}

pub fn review_project_with_progress(
    id: &str,
    goal: &str,
    web: Option<WebExpectation>,
    progress: &RunProgress,
) -> Result<ProjectReview, String> {
    progress.phase("Loading the selected project")?;
    let workspace = inspect_registered(id)?;
    let root = super::resolve_registered(id)?;
    let report_parent = crate::runtime::resolve_qa_data_subdir("project-reports")?;
    review_folder(workspace, &root, &report_parent, goal, web, progress)
}

fn review_folder(
    workspace: super::Workspace,
    root: &Path,
    report_parent: &Path,
    goal: &str,
    web: Option<WebExpectation>,
    progress: &RunProgress,
) -> Result<ProjectReview, String> {
    let goal = goal.trim();
    if goal.len() > 1200
        || goal
            .chars()
            .any(|ch| ch.is_control() && ch != '\n' && ch != '\r')
    {
        return Err("Describe the expected behavior in 1,200 bytes or fewer.".into());
    }
    let goal = crate::ai::scrub_secret(goal, None);
    let web_test = web.as_ref().map(prepare_web).transpose()?;
    let project = super::project_graph::prepare_with_progress(root, &[], progress)?;
    let scan = scan_repo_code_quality_with_progress(root, progress)?;
    let mut cases = vec![Case {
        id: "SRC-01".into(),
        title: "Parse supported source files".into(),
        expected: "At least one supported source file and no parser errors.".into(),
        observed: format!(
            "{} scanned, {} parse errors, {} skipped, limit reached: {}.",
            scan.files_scanned,
            scan.parse_error_files.len(),
            scan.skipped_files.len() + scan.skipped_symlinks,
            scan.truncated,
        ),
        status: if !scan.parse_error_files.is_empty() {
            "failed"
        } else if scan.files_scanned == 0 {
            "not run"
        } else if scan.truncated || !scan.skipped_files.is_empty() || scan.skipped_symlinks > 0 {
            "partial"
        } else {
            "passed"
        },
    }];

    let mut buttons = None;
    if let (Some(web), Some((target, _))) = (&web, &web_test) {
        progress.phase("Checking the supplied local page")?;
        buttons = check_web(web, target, &mut cases, progress);
    }
    progress.phase("Preparing findings and test cases")?;
    if !goal.is_empty() {
        cases.push(Case {
            id: "BA-01".into(),
            title: "Verify expected user behavior".into(),
            expected: goal.clone(),
            observed: "No workflow evidence recorded.".into(),
            status: "not run",
        });
    }
    let terms: Vec<_> = goal
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| {
            word.len() >= 4
                && !matches!(
                    word.to_ascii_lowercase().as_str(),
                    "check" | "test" | "verify" | "with" | "should" | "confirm" | "work" | "report"
                )
        })
        .map(str::to_ascii_lowercase)
        .take(12)
        .collect();
    let drafts = &project.analysis.cases;
    let matching = |title: &str| {
        let title = title.to_ascii_lowercase();
        terms.iter().any(|term| title.contains(term))
    };
    let selected: Vec<_> = if drafts.iter().any(|test| matching(&test.title)) {
        drafts
            .iter()
            .filter(|test| matching(&test.title))
            .take(12)
            .collect()
    } else if goal.is_empty() {
        drafts.iter().take(12).collect()
    } else {
        Vec::new()
    };
    cases.extend(selected.into_iter().map(|test| Case {
        id: test.id.clone(),
        title: test.title.clone(),
        expected: test.expected.clone(),
        observed: format!(
            "Declared at {}. Execution needs a reviewed target and expected result.",
            test.evidence
        ),
        status: "not run",
    }));

    let mut ba = project.analysis.ba;
    ba.push_str("\n## Requested behavior\n\n");
    if goal.is_empty() {
        ba.push_str("This review covers the workflow candidates above. No additional expected behavior was supplied.\n");
    } else {
        for line in goal.lines() {
            let _ = writeln!(ba, "> {line}");
        }
    }
    let _ = writeln!(
        ba,
        "\n## Project reviewed\n\nFolder: {}\n\n{} files in inventory.\n\nSource graphs and structure report: {}\n\n## Test cases and results\n",
        workspace.path, workspace.inventory.files, project.analysis.directory,
    );
    for case in &cases {
        let _ = writeln!(
            ba,
            "### {} — {}\n\nExpected: {}\n\nObserved: {}\n\nResult: {}\n",
            case.id, case.title, case.expected, case.observed, case.status
        );
    }
    ba.push_str("## Verification still needed\n\nBusiness workflows, authenticated pages, and interactive UI actions need their own expected outcomes and run evidence.\n");
    if web
        .as_ref()
        .is_some_and(|expectation| expectation.inspect_buttons)
    {
        ba.push_str("\nButton coverage is limited to accessible buttons in the returned HTML. Page scripts are disabled.\n");
    }
    if web_test.is_none() {
        ba.push_str("\nNo running application was tested.\n");
    }

    progress.phase("Saving QA artifacts")?;
    fs::create_dir_all(report_parent).map_err(|e| format!("Creating reports folder: {e}"))?;
    if super::canonical_directory(report_parent)? != report_parent {
        return Err("The reports folder is redirected.".into());
    }
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis();
    let seq = RUN_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let dir = report_parent.join(format!("{time}-{}-{seq}", std::process::id()));
    fs::create_dir(&dir).map_err(|e| format!("Creating report: {e}"))?;
    let test_file = web_test.as_ref().map(|_| "app-check.hurl".to_string());
    if let Some((_, script)) = web_test {
        write(&dir, "app-check.hurl", script.as_bytes())?;
    }
    if let Some(snapshot) = &buttons {
        write(
            &dir,
            "buttons.json",
            &serde_json::to_vec_pretty(snapshot).map_err(|error| error.to_string())?,
        )?;
    }
    let screenshot = buttons.as_ref().and_then(|snapshot| snapshot.png.as_ref());
    if let Some(png) = screenshot {
        write(&dir, "page.png", png)?;
    }
    let qa = qa_report(&goal, &cases, screenshot.is_some());
    write(&dir, "QA.md", qa.as_bytes())?;
    write(&dir, "BA.md", ba.as_bytes())?;
    write(
        &dir,
        "source-results.json",
        &serde_json::to_vec_pretty(&scan).map_err(|e| e.to_string())?,
    )?;
    write(
        &dir,
        "test-cases.json",
        &serde_json::to_vec_pretty(&cases).map_err(|e| e.to_string())?,
    )?;
    let display = dir.to_string_lossy();
    Ok(ProjectReview {
        workspace: workspace.path,
        directory: display.trim_start_matches(r"\\?\").to_owned(),
        ba,
        cases,
        test_file,
        buttons_file: buttons.as_ref().map(|_| "buttons.json"),
        graph_directory: project.analysis.directory,
        qa,
        screenshot: screenshot.map(|png| format!("data:image/png;base64,{}", STANDARD.encode(png))),
    })
}

fn check_web(
    web: &WebExpectation,
    target: &LoopbackTarget,
    cases: &mut Vec<Case>,
    progress: &RunProgress,
) -> Option<ButtonSnapshot> {
    let response = send_loopback_request(&LoopbackHttpRequest {
        method: HttpMethod::Get,
        target: target.clone(),
        headers: Vec::new(),
        body: Vec::new(),
        timeout_ms: crate::sec_api::MAX_LOOPBACK_TIMEOUT_MS,
    })
    .ok();
    let (observed, status) = match &response {
        Some(response) => (
            format!("HTTP {} in {} ms.", response.status, response.duration_ms),
            if response.status == web.status {
                "passed"
            } else {
                "failed"
            },
        ),
        None => (
            "No complete response. Check that your app is running at this address.".into(),
            "blocked",
        ),
    };
    cases.push(Case {
        id: "HTTP-01".into(),
        title: "Check HTTP status".into(),
        expected: format!("GET {} returns HTTP {}.", target.full_url(), web.status),
        observed,
        status,
    });

    let expected_text = web.text.trim();
    if !expected_text.is_empty() {
        let (observed, status) = match &response {
            Some(response)
                if !response.truncated && response.body_text().contains(expected_text) =>
            {
                ("Found expected text.", "passed")
            }
            Some(response) if !response.truncated => ("Expected text was absent.", "failed"),
            _ => ("No complete response body to check.", "blocked"),
        };
        cases.push(Case {
            id: "HTTP-02".into(),
            title: "Check response text".into(),
            expected: format!("Response contains \"{expected_text}\"."),
            observed: observed.into(),
            status,
        });
    }
    if !web.inspect_buttons {
        return None;
    }
    progress
        .phase("Rendering the page and checking accessible names")
        .ok()?;
    let snapshot = response
        .filter(|r| {
            !r.truncated
                && r.header("content-type").is_some_and(|kind| {
                    kind.split(';')
                        .next()
                        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/html"))
                })
        })
        .ok_or("Use a page that returns complete HTML.".to_string())
        .and_then(|response| inspect_html(&response.body_text()));
    let (observed, status) = match &snapshot {
        Err(error) => (error.clone(), "blocked"),
        Ok(snapshot) if snapshot.total == 0 => (
            "No accessible buttons in the returned HTML.".into(),
            "not run",
        ),
        Ok(snapshot) => {
            let unnamed = snapshot
                .buttons
                .iter()
                .filter(|button| button.name.is_empty())
                .count();
            let status = if unnamed > 0 {
                "failed"
            } else if snapshot.total > snapshot.buttons.len() {
                "partial"
            } else {
                "passed"
            };
            (
                format!(
                    "{} of {} buttons inspected. {unnamed} without an accessible name.",
                    snapshot.buttons.len(),
                    snapshot.total
                ),
                status,
            )
        }
    };
    cases.push(Case {
        id: "UI-01".into(),
        title: "Check accessible button names".into(),
        expected: "Each accessible button has a name.".into(),
        observed,
        status,
    });
    let snapshot = snapshot.ok()?;
    for (index, button) in snapshot.buttons.iter().enumerate() {
        let name = if button.name.is_empty() {
            "Unnamed button"
        } else {
            &button.name
        };
        cases.push(Case {
            id: format!("BTN-{:03}", index + 1),
            title: "Check button action".into(),
            expected: format!("Define what should happen when \"{name}\" is activated."),
            observed: if button.disabled {
                "Disabled in the HTML snapshot."
            } else {
                "Enabled in the HTML snapshot."
            }
            .into(),
            status: "not run",
        });
    }
    Some(snapshot)
}

fn qa_report(goal: &str, cases: &[Case], screenshot: bool) -> String {
    let count = |status| cases.iter().filter(|case| case.status == status).count();
    let mut report = format!(
        "# QA report\n\n{} passed, {} failed, {} blocked or partial, {} not run.\n\n",
        count("passed"),
        count("failed"),
        count("blocked") + count("partial"),
        count("not run")
    );
    if !goal.is_empty() {
        let _ = writeln!(report, "Request\n\n{goal}\n");
    }
    for case in cases {
        let fix = match (case.id.as_str(), case.status) {
            ("SRC-01", "failed") => {
                "Inspect the parser findings in source-results.json and check the listed files with their language toolchain."
            }
            ("HTTP-01", "failed") => {
                "Check the selected route, application logs, and status handling against the expected response."
            }
            ("HTTP-02", "failed") => {
                "Check whether the route renders the expected content for this test dataset."
            }
            ("UI-01", "failed") => {
                "Add a programmatic label to every unnamed button and rerun the check."
            }
            (_, "blocked" | "partial") => "Resolve the stated evidence gap and rerun this check.",
            (_, "not run") => {
                "Define the expected outcome and run the case against an approved test target."
            }
            _ => "",
        };
        let _ = writeln!(
            report,
            "## {} — {}\n\n{}\n\nExpected: {}\n\nObserved: {}\n",
            case.id, case.title, case.status, case.expected, case.observed
        );
        if !fix.is_empty() {
            let _ = writeln!(report, "Next action: {fix}\n");
        }
    }
    if screenshot {
        report.push_str("## Screenshot\n\nThe PNG shows the returned HTML rendered in an isolated browser with scripts and external resources disabled.\n\n![Returned HTML](page.png)\n");
    }
    report
}

fn write(dir: &Path, name: &str, contents: &[u8]) -> Result<(), String> {
    crate::cli::write_atomic_bytes(&dir.join(name), contents)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitops::DisposableCloneDir;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    #[test]
    fn checks_selected_source_and_records_real_http_outcomes() {
        let temp = DisposableCloneDir::create(None).unwrap();
        let directory = temp.path().canonicalize().unwrap();
        let source = directory.join("project");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("main.rs"), "fn main() {}\n").unwrap();
        let workspace =
            crate::workspace::register_at(&directory.join("registry"), &source).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut bytes = Vec::new();
            while !bytes.ends_with(b"\r\n\r\n") && bytes.len() < 2048 {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                bytes.push(byte[0]);
            }
            assert!(bytes.starts_with(b"GET /health HTTP/1.1\r\n"));
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nready",
                )
                .unwrap();
        });
        let parent = directory.join("reports");
        let review = review_folder(
            workspace,
            &source,
            &parent,
            "Show health when the app is ready.",
            Some(WebExpectation {
                url: format!("http://{addr}/health"),
                status: 200,
                text: "unhealthy".into(),
                inspect_buttons: false,
            }),
            &Default::default(),
        )
        .unwrap();
        server.join().unwrap();
        let statuses: Vec<_> = review.cases.iter().map(|case| case.status).collect();
        assert_eq!(statuses, ["passed", "passed", "failed", "not run"]);
        let output = Path::new(&review.directory);
        assert_eq!(fs::read_to_string(output.join("BA.md")).unwrap(), review.ba);
        assert!(review.ba.contains("Show health when the app is ready."));
        assert!(
            fs::read_to_string(output.join("app-check.hurl"))
                .unwrap()
                .contains("GET")
        );
        assert!(output.join("test-cases.json").is_file());
        assert!(output.join("source-results.json").is_file());
        assert_eq!(fs::read_dir(&source).unwrap().count(), 1);
    }

    #[test]
    fn refuses_external_request_and_script_input() {
        for url in [
            "https://github.com/",
            "http://localhost:3000/test?token=x",
            "http://127.0.0.1:3000/{x}",
        ] {
            assert!(
                prepare_web(&WebExpectation {
                    url: url.into(),
                    status: 200,
                    text: String::new(),
                    inspect_buttons: false
                })
                .is_err()
            );
        }
        assert!(
            prepare_web(&WebExpectation {
                url: "http://127.0.0.1:3000/".into(),
                status: 200,
                text: "ok\nPOST /x".into(),
                inspect_buttons: false,
            })
            .is_err()
        );
    }
}
