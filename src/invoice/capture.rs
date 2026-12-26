use super::{Artifact, MAX_PDF, Mode, Run, SUBJECT, read_limited, sha256, verify};
use crate::browser::{
    self, OwnedBrowser,
    act::{ActionStatus, SecretStore, WebAction},
    dom::FindQuery,
};
use crate::types::OutcomeStatus;
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const STEP: Duration = Duration::from_secs(8);
type RunError = (OutcomeStatus, String);

fn error(message: impl ToString) -> RunError {
    (OutcomeStatus::Error, message.to_string())
}
fn blocked(message: impl ToString) -> RunError {
    (OutcomeStatus::Blocked, message.to_string())
}

struct Fixture {
    url: String,
    shutdown: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Fixture {
    fn start(assets: Vec<Vec<u8>>, config: &Value) -> Result<Self, RunError> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(error)?;
        let port = listener.local_addr().map_err(error)?.port();
        listener.set_nonblocking(true).map_err(error)?;
        let config = serde_json::to_vec(config).map_err(error)?;
        let shutdown = Arc::new(AtomicBool::new(false));
        let stop = shutdown.clone();
        let thread = thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((conn, _)) => serve(conn, &assets, &config),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(15))
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self {
            url: format!("http://127.0.0.1:{port}/"),
            shutdown,
            thread: Some(thread),
        })
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(mut conn: TcpStream, assets: &[Vec<u8>], config: &[u8]) {
    if conn.set_nonblocking(false).is_err() {
        return;
    }
    let timeout = Some(Duration::from_millis(350));
    let _ = conn.set_read_timeout(timeout);
    let _ = conn.set_write_timeout(timeout);
    let mut request = [0; 4096];
    let mut length = 0;
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline
        && length < request.len()
        && !request[..length].windows(4).any(|w| w == b"\r\n\r\n")
    {
        let Ok(n) = conn.read(&mut request[length..]) else {
            return;
        };
        if n == 0 {
            return;
        }
        length += n;
    }
    if !request[..length].windows(4).any(|w| w == b"\r\n\r\n") {
        return;
    }
    let request = String::from_utf8_lossy(&request[..length]);
    let path = request
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("GET "))
        .and_then(|line| line.split_once(" HTTP/"))
        .map(|(path, _)| path);
    let (status, mime, bytes): (&str, &str, &[u8]) = match path {
        Some("/") => ("200 OK", "text/html; charset=utf-8", &assets[0]),
        Some("/invoice.js") => ("200 OK", "application/javascript", &assets[1]),
        Some("/invoice.css") => ("200 OK", "text/css", &assets[2]),
        Some("/config.json") => ("200 OK", "application/json", config),
        Some("/corrupt.pdf") => (
            "200 OK",
            "application/pdf",
            b"%PDF-1.4\n%CORRUPT-QA-FIXTURE\n1 0 obj\n<< /Type /Catalog >>\n",
        ),
        _ => ("404 Not Found", "text/plain", b"Not found"),
    };
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    if conn.write_all(header.as_bytes()).is_ok() {
        let _ = conn.write_all(bytes);
    }
}

fn click(browser: &mut OwnedBrowser, test_id: &str) -> Result<(), RunError> {
    let outcome = browser.perform_action(
        &WebAction::Click {
            locator: FindQuery::TestId {
                test_id: test_id.into(),
            },
        },
        Some(browser.observation_revision()),
        &SecretStore::default(),
        STEP,
    );
    if outcome.status != ActionStatus::Performed {
        return Err(blocked(format!(
            "Click on {test_id} did not complete: {:?} {}",
            outcome.status,
            outcome.detail.unwrap_or_default()
        )));
    }
    Ok(())
}

fn evaluate(browser: &mut OwnedBrowser, expression: &str) -> Result<Value, RunError> {
    browser
        .cdp_mut()
        .map_err(|e| blocked(format!("{e:?}")))?
        .send_command(
            "Runtime.evaluate",
            json!({"expression": expression, "returnByValue": true}),
            Instant::now() + STEP,
        )
        .map(|v| v.pointer("/result/value").cloned().unwrap_or(Value::Null))
        .map_err(blocked)
}

fn cancelled(cancel: &AtomicBool, report: &mut Run) -> bool {
    if cancel.load(Ordering::Acquire) {
        report.cancelled = true;
        report.status = OutcomeStatus::NotRun;
        report.timeline.push("Cancelled by the operator".into());
    }
    report.cancelled
}

pub(super) fn run(
    dir: &Path,
    assets: Vec<Vec<u8>>,
    cancel: &AtomicBool,
    report: &mut Run,
) -> Result<(), RunError> {
    if cancelled(cancel, report) {
        return Ok(());
    }
    let profile = dir.join("profile");
    let fixture = Fixture::start(
        assets,
        &json!({
            "mode": report.mode,
            "transaction": report.scope.transaction,
            "build": report.scope.build,
        }),
    )?;
    let output = dir.join("capture");
    fs::create_dir(&output).map_err(error)?;
    let mut browser = OwnedBrowser::launch_print_preview(&profile, STEP).map_err(|e| {
        browser::remove_profile_dir_with_retry(&profile);
        blocked(e)
    })?;
    let result = record_delivery(&mut browser, &fixture, &output, cancel, report);
    let cleanup = browser.close();
    report.cleanup = cleanup.is_complete();
    drop(fixture);
    let Some(bytes) = result? else {
        return Ok(());
    };
    if report.cancelled {
        return Ok(());
    }
    let final_path = dir.join("delivered.pdf");
    crate::cli::write_atomic_bytes(&final_path, &bytes).map_err(error)?;
    if read_limited(&final_path, MAX_PDF).map_err(error)? != bytes {
        return Err(error(
            "The finalized PDF differs from the bytes delivered by Chrome.",
        ));
    }
    report.pdf = Some(Artifact {
        file: "delivered.pdf".into(),
        sha256: sha256(&bytes),
        bytes: bytes.len(),
    });
    report
        .timeline
        .push("Exact delivered PDF captured and hashed".into());
    if cancelled(cancel, report) {
        return Ok(());
    }
    let inspection = super::pdf::inspect(dir, cancel);
    if cancelled(cancel, report) {
        return Ok(());
    }
    let pdf = inspection.map_err(error)?;
    for n in 1..=pdf.pages.len() {
        let file = format!("page-{n}.png");
        let bytes = read_limited(&dir.join(&file), MAX_PDF).map_err(error)?;
        if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err(error("Inspector produced an invalid preview"));
        }
        report.previews.push(Artifact {
            file,
            sha256: sha256(&bytes),
            bytes: bytes.len(),
        });
    }
    verify::verify(report, pdf);
    report
        .timeline
        .push("PDF compared with the independent invoice manifest".into());
    if !report.cleanup {
        return Err(blocked(format!(
            "Chrome cleanup was not confirmed (process={}, port={}, profile={}).",
            cleanup.process_terminated, cleanup.debug_port_closed, cleanup.profile_removed
        )));
    }
    Ok(())
}

fn record_delivery(
    browser: &mut OwnedBrowser,
    fixture: &Fixture,
    output: &Path,
    cancel: &AtomicBool,
    report: &mut Run,
) -> Result<Option<Vec<u8>>, RunError> {
    if let Err(first) = browser.attach_and_verify_fixture(&fixture.url, STEP) {
        if !matches!(first, browser::BrowserAttachError::WrongTarget(ref detail)
            if detail.contains("net::ERR_SOCKET_NOT_CONNECTED") || detail.contains("net::ERR_CONNECTION_RESET"))
        {
            return Err(blocked(format!("{first:?}")));
        }
        report
            .timeline
            .push("Retried transient loopback navigation before Print".into());
        browser
            .attach_and_verify_fixture(&fixture.url, STEP)
            .map_err(|e| blocked(format!("{e:?}")))?;
    }
    let identity = evaluate(
        browser,
        "Array.from(document.querySelectorAll('[data-testid=invoice-identity]'), n => n.textContent)",
    )?;
    let expected = format!(
        "{SUBJECT} {} {}",
        report.scope.transaction, report.scope.build
    );
    if identity != json!([expected]) {
        return Err(blocked(
            "Invoice target identity does not match the approved transaction",
        ));
    }
    report.browser = browser
        .cdp_mut()
        .ok()
        .and_then(|cdp| {
            cdp.send_command("Browser.getVersion", json!({}), Instant::now() + STEP)
                .ok()
        })
        .and_then(|v| v.get("product").and_then(Value::as_str).map(str::to_owned));
    report
        .timeline
        .push("Owned Chrome and invoice transaction verified".into());
    if cancelled(cancel, report) {
        return Ok(None);
    }
    if report.mode == Mode::Corrupt {
        let path = output
            .to_str()
            .ok_or_else(|| blocked("Non-UTF-8 download path"))?;
        let path = path.strip_prefix(r"\\?\").unwrap_or(path);
        browser
            .cdp_mut()
            .map_err(|e| blocked(format!("{e:?}")))?
            .send_command(
                "Browser.setDownloadBehavior",
                json!({"behavior": "allow", "downloadPath": path}),
                Instant::now() + STEP,
            )
            .map_err(blocked)?;
        click(browser, "invoice-print")?;
        report
            .timeline
            .push("Actual Print control emitted the corrupt download seed".into());
    } else {
        click(browser, "invoice-print")?;
        report
            .timeline
            .push("Actual Print control activated".into());
        if report.mode == Mode::Cancel {
            click(browser, "invoice-print-cancel")?;
            let after = evaluate(
                browser,
                "[document.querySelector('[data-testid=invoice-identity]').textContent, document.querySelector('[data-testid=print-status]').textContent, document.querySelectorAll('.invoice-line').length, document.querySelector('.invoice-total').textContent]",
            )?;
            if after != json!([expected, "cancelled", 48, "TOTAL USD 4800"])
                || fs::read_dir(output).map_err(error)?.next().is_some()
            {
                return Err(error(
                    "Cancellation did not preserve the fixture invoice and empty output directory",
                ));
            }
            report.cancelled = true;
            report
                .timeline
                .push("Fixture save confirmation cancelled with invoice unchanged".into());
            return Ok(None);
        }
        let save = native_save(browser, &output.join("saved.pdf"), cancel);
        if cancelled(cancel, report) {
            return Ok(None);
        }
        save?;
        report
            .timeline
            .push("Chrome Save as PDF and Windows Save As completed".into());
    }
    let filename = if report.mode == Mode::Corrupt {
        "invoice-corrupt.pdf"
    } else {
        "saved.pdf"
    };
    let deadline = Instant::now() + STEP;
    while Instant::now() < deadline {
        if cancelled(cancel, report) {
            return Ok(None);
        }
        if let Ok(bytes) = read_limited(&output.join(filename), MAX_PDF)
            && (report.mode == Mode::Corrupt
                || bytes.ends_with(b"%%EOF\n")
                || bytes.ends_with(b"%%EOF\r\n"))
        {
            return Ok(Some(bytes));
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err(blocked(
        "Chrome did not deliver a complete PDF to the fresh run directory.",
    ))
}

fn native_save(browser: &OwnedBrowser, path: &Path, cancel: &AtomicBool) -> Result<(), RunError> {
    #[cfg(windows)]
    {
        super::native_save::save(browser.pid(), path, cancel).map_err(blocked)
    }
    #[cfg(not(windows))]
    {
        let _ = (browser, path, cancel);
        Err(blocked("Invoice PDF capture requires Windows."))
    }
}
