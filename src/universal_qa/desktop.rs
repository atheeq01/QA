//! Desktop QA always uses an operator-pinned build and disposable local state under the current Windows account.
pub(super) mod localdb;
mod package;
mod setup;
use super::*;
use crate::browser::{attach_webview2_cdp, cdp::CdpClient};

const ORIGIN: &str = "http://tauri.localhost/";

pub(super) fn blocked(reason: &str) -> Value {
    json!({"aggregate_status":"blocked","steps":[{"step_id":"Prepare desktop target","kind":"preflight","status":"blocked","detail":reason}],"artifacts":[]})
}

pub(super) fn redact(value: &mut Value, user: &str, pass: &str) {
    match value {
        Value::String(s) => *s = s.replace(pass, "[private]").replace(user, "[account]"),
        Value::Array(items) => {
            for item in items {
                redact(item, user, pass)
            }
        }
        Value::Object(items) => {
            for item in items.values_mut() {
                redact(item, user, pass)
            }
        }
        _ => (),
    }
}

struct Scratch(PathBuf);
impl Scratch {
    fn remove(&self) -> bool {
        let Ok(path) = self.0.canonicalize() else {
            return false;
        };
        let Ok(temp) = std::env::temp_dir().canonicalize() else {
            return false;
        };
        if path.parent() != Some(temp.as_path()) || path.file_name() != self.0.file_name() {
            return false;
        }
        for _ in 0..10 {
            if fs::remove_dir_all(&path).is_ok() {
                return true;
            }
            thread::sleep(Duration::from_millis(100));
        }
        false
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = self.remove();
    }
}

fn redirect_profile(cmd: &mut Command, scratch: &Path) -> Result<(), String> {
    // WebView2 requires the real Windows USERPROFILE to initialize its renderer.
    let home = scratch.join("home");
    for (key, dir) in [
        ("HOME", ""),
        ("APPDATA", "Roaming"),
        ("LOCALAPPDATA", "Local"),
        ("DOTNET_CLI_HOME", "dotnet"),
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
    ] {
        let path = home.join(dir);
        fs::create_dir_all(&path).map_err(|e| e.to_string())?;
        cmd.env(key, path);
    }
    cmd.env_remove("HOMEDRIVE").env_remove("HOMEPATH");
    let windows =
        PathBuf::from(std::env::var_os("SystemRoot").ok_or("Windows directory unavailable.")?);
    cmd.env(
        "PATH",
        std::env::join_paths([windows.join("System32"), windows]).map_err(|e| e.to_string())?,
    );
    Ok(())
}

fn configure_target(cmd: &mut Command, scratch: &Path, database: &localdb::Database) {
    cmd.env(
        "ConnectionStrings__DefaultConnection",
        database.connection(),
    )
    .env("TMP", scratch)
    .env("TEMP", scratch)
    .env("QA_TARGET_STATE_PATH", scratch.join("state.json"));
}

struct DesktopHost {
    child: Child,
    identity: Option<u64>,
    database: localdb::Database,
    scratch: Scratch,
    port: Option<u16>,
    stderr_log: PathBuf,
}

impl DesktopHost {
    fn launch(exe: &Path, evidence: &Path, approved: &str) -> Result<Self, String> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("Unable to allocate a local WebView2 debugging port: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("Unable to read local WebView2 debugging port: {e}"))?
            .port();

        let scratch = std::env::temp_dir().join(format!("forge-desktop-{}", next_browser_run_id()));
        fs::create_dir(&scratch).map_err(|e| e.to_string())?;
        let guard = Scratch(scratch.clone());
        let app = scratch.join("app");
        let staged = package::stage(exe, &app)?;
        if crate::workspace::profile::desktop_fingerprint(&staged)? != approved {
            return Err("Desktop build changed while staging. Review and approve it again.".into());
        }
        let stdout_log = evidence.join("desktop-stdout.log");
        let stderr_log = evidence.join("desktop-stderr.log");
        let stdout_file = fs::File::create(&stdout_log)
            .map_err(|e| format!("Unable to create desktop stdout log: {e}"))?;
        let stderr_file = fs::File::create(&stderr_log)
            .map_err(|e| format!("Unable to create desktop stderr log: {e}"))?;

        let mut cmd = Command::new(staged);
        runtime::apply_sanitized_env(&mut cmd);
        runtime::configure_detached_stdio_and_flags(&mut cmd);
        redirect_profile(&mut cmd, &scratch)?;
        let database = localdb::Database::create(&scratch)?;
        configure_target(&mut cmd, &scratch, &database);
        drop(listener);
        let child = cmd
            .current_dir(&app)
            .env("WEBVIEW2_USER_DATA_FOLDER", scratch.join("webview"))
            .env(
                "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
                format!(
                    "--remote-debugging-address=127.0.0.1 --remote-debugging-port={port} --disable-extensions --disable-background-networking"
                ),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout_file))
            .stderr(Stdio::from(stderr_file))
            .spawn()
            .map_err(|e| format!("Unable to launch the isolated desktop target: {e}"))?;
        let identity = runtime::process_start_identity(child.id());
        Ok(Self {
            child,
            identity,
            database,
            scratch: guard,
            port: Some(port),
            stderr_log,
        })
    }

    fn stderr_tail(&self) -> String {
        let Ok(raw) = fs::read_to_string(&self.stderr_log) else {
            return String::new();
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        let tail_start = trimmed.len().saturating_sub(2048);
        let tail = &trimmed[trimmed.floor_char_boundary(tail_start)..];
        crate::studio_log::scrub_log_text(tail)
    }

    fn attach(&mut self, progress: &RunProgress) -> Result<(CdpClient, String), String> {
        let deadline = Instant::now() + Duration::from_secs(25);
        let marker = self.scratch.0.join("webview/EBWebView/DevToolsActivePort");
        loop {
            progress.check()?;
            let status = self.child.try_wait().map_err(|e| e.to_string())?;
            if status.is_some() || self.identity.is_none() {
                let tail = self.stderr_tail();
                return Err(if tail.is_empty() {
                    "Desktop target exited before WebView2 was ready. Check the standalone test build and its packaged dependencies.".into()
                } else {
                    format!("Desktop target exited before WebView2 was ready. Stderr tail: {tail}")
                });
            }
            if Instant::now() >= deadline {
                if self
                    .scratch
                    .0
                    .join("webview/EBWebView/Crashpad/reports")
                    .read_dir()
                    .ok()
                    .is_some_and(|mut d| d.next().is_some())
                {
                    return Err(
                        "WebView2 exited during isolated startup. No login was attempted.".into(),
                    );
                }

                return Err("The isolated desktop build did not expose a ready local WebView2 with Tauri IPC. Use a standalone build with bundled frontend assets.".into());
            }
            let marker_port = fs::read_to_string(&marker).ok().and_then(|raw| {
                raw.lines()
                    .next()
                    .and_then(|s| s.parse::<u16>().ok())
                    .filter(|p| *p > 0)
            });
            let candidate_port = marker_port.or(self.port);
            if let Some(port) = candidate_port {
                self.port = Some(port);
                let try_deadline = deadline.min(Instant::now() + Duration::from_millis(800));
                let attached = attach_webview2_cdp(port, ORIGIN, "", try_deadline).or_else(|_| {
                    let retry = deadline.min(Instant::now() + Duration::from_millis(800));
                    attach_webview2_cdp(port, "https://tauri.localhost/", "", retry)
                });
                if let Ok(mut cdp) = attached {
                    let bridge = cdp.send_command(
                        "Runtime.evaluate",
                        json!({"expression":"(location.origin === 'http://tauri.localhost' || location.origin === 'https://tauri.localhost') && typeof window.__TAURI_INTERNALS__?.invoke === 'function' && document.readyState === 'complete' ? location.origin + '/' : null","returnByValue":true}),
                        deadline,
                    )?;
                    if let Some(origin) = bridge.pointer("/result/value").and_then(Value::as_str) {
                        return Ok((cdp, origin.to_owned()));
                    }
                }
            }
            thread::sleep(Duration::from_millis(125));
        }
    }

    fn cleanup(&mut self) -> bool {
        let pid = self.child.id();
        if !runtime::terminate_owned_tree(&mut self.child, pid, self.identity) {
            return false;
        }
        if self
            .port
            .is_some_and(|port| TcpStream::connect(("127.0.0.1", port)).is_ok())
        {
            return false;
        }
        let database_removed = self.database.cleanup();
        self.scratch.remove() && database_removed
    }
}

// The form is selected locally. Neither the planner nor a page-provided
// instruction chooses where to put the username or password.
// React forms frequently disable submit until both controlled inputs are populated.
// Re-resolve the entire form on each observation, including after a React render.
pub(super) const LOGIN_FORM: &str = r#"(origin, credentials, fill, setup=false, web=false, page=null) => {
    if (location.origin + '/' !== origin || (page!==null && location.href!==page) ||
        (!web && typeof window.__TAURI_INTERNALS__?.invoke !== 'function'))
        return 'target';
    const visible = el => {
        if (el.closest('[inert],[hidden]') || getComputedStyle(el).visibility !== 'visible') return false;
        const r = el.getBoundingClientRect();
        if (r.width < 2 || r.height < 2 || r.right <= 0 || r.left >= document.documentElement.scrollWidth) return false;
        for (let p=el; p; p=p.parentElement) if (getComputedStyle(p).opacity === '0') return false;
        return true;
    };
    const matches = [...document.querySelectorAll('input[type=password]')].filter(visible);
    if (!matches.length) return 'missing';
    const password = matches[0], form = password.form;
    if (!form || new URL(form.action).origin !== location.origin || form.target && form.target !== '_self')
        return 'unsafe';
    const fresh = matches.every(e=>e.form===form && e.autocomplete.split(/\s+/).includes('new-password'));
    if (fresh && !setup) return 'setup';
    if (setup && (!fresh || matches.length!==2)) return 'unsafe';
    if (!setup && matches.length > 1) return 'passwords';
    const fields = [...form.elements].filter(e=>form.contains(e) && visible(e));
    const accounts = fields.filter(e => e instanceof HTMLInputElement && ['text','email'].includes(e.type));
    const named = accounts.filter(e=>e.autocomplete.split(/\s+/).includes('username'));
    const users = named.length ? named : accounts;
    const buttons = fields.filter(e => e.type === 'submit');
    if (users.length > 1) return 'accounts';
    if (buttons.length > 1) return 'submits';
    if (!users.length || !buttons.length) return 'missing';
    const user = users[0], button = buttons[0];
    if (web && (setup || accounts.length!==1 || button.hasAttribute('formmethod') ||
        (form.method!=='post' && (password.name || user.name)) ||
        !/^(?:staff |user |admin )?(?:log\s*in|sign\s*in)(?: to [\p{L}\d ._-]{1,60})?$/iu.test((button.innerText||button.value||button.getAttribute('aria-label')||'').trim())))
        return 'unsafe';
    if (button.hasAttribute('formaction') || button.hasAttribute('formtarget') ||
        !form.contains(user) || !form.contains(password) || !form.contains(button)) return 'unsafe';
    if ([user,password].some(e => e.matches(':disabled') || e.readOnly)) return 'locked';
    if (setup) {
        const headings=[...document.querySelectorAll('h1,h2,h3,[role=heading]')].filter(visible);
        if (named.length!==1 || accounts.length!==1 || matches.some(e=>e.readOnly || e.disabled || !form.contains(e)) ||
            !headings.some(h=>/^(create|set up|initialize) (an? )?(initial |first |master )?admin(istrator)?( account)?$/i.test(h.innerText.trim())) ||
            !/^(complete setup|create (admin|administrator)( account)?|initialize)(\s*(&|and)\s*sign in)?$/i.test((button.innerText||button.value||'').trim()) ||
            (fill && (matches.some(e=>e.value) || user.value!==user.defaultValue))) return 'unsafe';
    }
    if (!credentials) return 'ready';
    if (fill) {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set;
        for (const [field,value] of [[user,credentials[0]],...matches.map(e=>[e,credentials[1]])]) {
            if (!field.isConnected || field.form !== form) return 'changed';
            setter.call(field,value);
            field.dispatchEvent(new Event('input',{bubbles:true}));
        }
        return 'filled';
    }
    if (user.value !== credentials[0] || matches.some(e=>e.value !== credentials[1])) return 'changed';
    if (button.matches(':disabled') || button.closest('[aria-disabled=true]')) return 'disabled';
    if (!user.validity.valid || matches.some(e=>!e.validity.valid)) return 'invalid';
    button.scrollIntoView({block:'center',behavior:'instant'});
    const r = button.getBoundingClientRect(), x = r.x+r.width/2, y = r.y+r.height/2;
    return button.contains(document.elementFromPoint(x,y)) ? [x,y] : 'obscured';
}"#;

fn login_state(driver: &mut UniversalDriver<'_>) -> Result<String, String> {
    let probe = format!("({LOGIN_FORM})({},null,false)", json!(driver.origin));
    let value = driver.eval_raw(&probe, Duration::from_secs(2))?;
    Ok(value
        .as_str()
        .ok_or("Could not identify the current desktop screen.")?
        .to_owned())
}

fn form_problem(state: &str) -> String {
    match state {
        "passwords" => "More than one visible password field. No login was submitted.",
        "accounts" => {
            "More than one account field without a unique username. No login was submitted."
        }
        "submits" => "The sign-in form has multiple visible submit buttons. No click was sent.",
        "setup" => "The app switched to account setup. No login was submitted.",
        "missing" => {
            "No sign-in form appeared. Review the screenshot for setup or an existing session."
        }
        "locked" => "The sign-in fields remained disabled or read-only.",
        _ => "The current form or desktop origin could not be verified. No login was submitted.",
    }
    .into()
}

fn observe_landing(
    driver: &mut UniversalDriver<'_>,
    evidence: &Path,
    artifacts: &mut Vec<PathBuf>,
    expect_login: bool,
) -> Result<bool, String> {
    let until = Instant::now() + Duration::from_secs(if expect_login { 6 } else { 2 });
    let mut previous = String::new();
    let mut since = Instant::now();
    let state = loop {
        driver.progress.check()?;
        let state = login_state(driver)?;
        if state != previous {
            previous = state.clone();
            since = Instant::now();
        }
        if Instant::now() >= until
            || (!matches!(state.as_str(), "missing" | "locked")
                && since.elapsed() >= Duration::from_millis(650))
        {
            break state;
        }
        thread::sleep(Duration::from_millis(125));
    };
    driver
        .progress
        .phase("Capturing the application screen before entering private data")?;
    driver.capture_png(evidence, "landing", artifacts)?;
    match state.as_str() {
        "ready" | "setup" => Ok(true),
        "missing" if !expect_login => Ok(false),
        _ => Err(form_problem(&state)),
    }
}

fn resolve_login(
    driver: &mut UniversalDriver<'_>,
    supplied: Option<(String, String)>,
    login_check: bool,
    evidence: &Path,
    artifacts: &mut Vec<PathBuf>,
    results: &mut Vec<Value>,
) -> Result<Option<(String, String)>, String> {
    let progress = driver.progress;
    let mut login = supplied;
    let mut setup = false;
    let mut attempted = false;
    let mut since = Instant::now();
    let until = Instant::now() + Duration::from_secs(120);
    loop {
        progress.check()?;
        if Instant::now() >= until {
            return Err("Timed out waiting for setup or sign-in. No login was submitted.".into());
        }
        let state = login_state(driver)?;
        match state.as_str() {
            "setup" => {
                if !setup {
                    if artifacts.len() == 1
                        && crate::browser::capture_cdp_png(
                            driver.cdp,
                            &evidence.join("account-setup.png"),
                            Duration::from_secs(3),
                        )?
                    {
                        artifacts.push(evidence.join("account-setup.png"));
                    }
                    setup = true;
                    login = None;
                    let instruction = if !attempted {
                        attempted = true;
                        match setup::attempt(driver, login_check)? {
                            setup::Outcome::SignedIn(pair) => {
                                driver.run_account = Some(pair);
                                results.push(supporting_case("Initialize test account","passed","Verified one new active administrator in the run database and a signed-in session."));
                                return Ok(None);
                            }
                            setup::Outcome::SignIn(pair) => {
                                driver.run_account = Some(pair.clone());
                                results.push(supporting_case("Initialize test account","passed","Verified one new active administrator in the run database. Sign-in is checked separately."));
                                login = Some(pair);
                                continue;
                            }
                            setup::Outcome::Manual(reason) => {
                                results.push(supporting_case(
                                    "Request setup assistance",
                                    "observed",
                                    reason,
                                ));
                                reason
                            }
                        }
                    } else {
                        "The setup form returned. Check the application and finish setup manually."
                    };
                    progress.account_setup(Some(instruction));
                    progress.phase(if login_check {"Complete test account setup in the app, then sign out. The login check will resume automatically."}else{"Complete test account setup in the app. Testing will resume automatically."})?;
                }
                since = Instant::now();
            }
            "ready" => {
                // Give the backend time to redirect a transient login page to initial setup.
                if !attempted && since.elapsed() < Duration::from_secs(3) {
                    thread::sleep(Duration::from_millis(150));
                    continue;
                }
                progress.account_setup(None);
                setup = false;
                if let Some(pair) = login.take() {
                    return Ok(Some(pair));
                }
                login = progress.request_login_while(|| Ok(login_state(driver)? == "ready"))?;
                since = Instant::now();
                continue;
            }
            "missing"
                if !login_check && login.is_none() && since.elapsed() > Duration::from_secs(1) =>
            {
                let active=driver.eval_raw(&format!("location.origin + '/' === {} && !!document.body.innerText.trim() && !document.querySelector('input[type=password]')",json!(driver.origin)),Duration::from_secs(1))?;
                if active == true {
                    return Ok(None);
                }
            }
            "missing" | "locked" => (),
            _ => return Err(form_problem(&state)),
        }
        thread::sleep(Duration::from_millis(220));
    }
}

fn sign_in(driver: &mut UniversalDriver<'_>, user: &str, pass: &str) -> Result<(), String> {
    submit_credentials(driver, user, pass, false)
}

fn submit_credentials(
    driver: &mut UniversalDriver<'_>,
    user: &str,
    pass: &str,
    setup: bool,
) -> Result<(), String> {
    submit_form(driver, user, pass, setup, None)
}

pub(super) fn submit_form(
    driver: &mut UniversalDriver<'_>,
    user: &str,
    pass: &str,
    setup: bool,
    web_page: Option<&str>,
) -> Result<(), String> {
    let web = web_page.is_some();
    let mut fill = true;
    let mut previous = Value::Null;
    let mut deadline = Instant::now() + Duration::from_secs(6);
    loop {
        driver.progress.check()?;
        let script = format!(
            "({LOGIN_FORM})({},{},{fill},{setup},{web},{})",
            json!(driver.origin),
            json!([user, pass]),
            json!(web_page),
        );
        // Only fixed state codes and coordinates leave the page, never field values.
        let reply = driver
            .cdp
            .send_command(
                "Runtime.evaluate",
                json!({"expression":script,"returnByValue":true}),
                deadline,
            )
            .map_err(|_| "Could not inspect the sign-in form.")?;
        let state = reply
            .pointer("/result/value")
            .ok_or("Sign-in form inspection failed.")?;
        let reason = match state.as_str() {
            Some("filled") if fill => {
                fill = false;
                deadline = Instant::now() + Duration::from_secs(5);
                continue;
            }
            Some("missing") => {
                "No visible sign-in form appeared. Check whether the application is on setup or already signed in."
            }
            Some("locked") => "The sign-in fields remained disabled or read-only.",
            Some("disabled") => {
                "The sign-in button remained disabled after both fields were filled."
            }
            Some("obscured") => "The sign-in button remained covered by another element.",
            Some(problem @ ("passwords" | "accounts" | "submits" | "setup")) => {
                return Err(form_problem(problem));
            }
            Some("invalid") => {
                return Err(
                    "The sign-in fields failed local validation. No click was sent.".into(),
                );
            }
            Some("changed") => {
                return Err(
                    "The form changed or did not retain the test login. No click was sent.".into(),
                );
            }
            None if !fill && state.is_array() => {
                if previous == *state
                    && let (Some(x), Some(y)) = (state[0].as_f64(), state[1].as_f64())
                {
                    driver.progress.check()?;
                    if web {
                        driver.cdp.drain_events(Duration::ZERO);
                    }
                    return driver.click_point(x, y);
                }
                "The sign-in button did not settle."
            }
            _ => return Err(
                "The selected local page or login form could not be verified. No click was sent."
                    .into(),
            ),
        };
        previous = state.clone();
        if Instant::now() + Duration::from_millis(100) >= deadline {
            return Err(reason.into());
        }
        thread::sleep(Duration::from_millis(80));
    }
}

#[derive(Debug, PartialEq, Eq)]
enum LoginGoal {
    Button,
    Dashboard,
    Other,
}

fn login_goal(goal: &str) -> LoginGoal {
    let lower = goal.to_ascii_lowercase();
    let mut words = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .peekable();
    words.next_if_eq(&"please");
    if !matches!(words.next(), Some("check" | "test" | "verify")) {
        return LoginGoal::Other;
    }
    words.next_if_eq(&"again");
    words.next_if_eq(&"if");
    words.next_if_eq(&"the");
    match words.next() {
        Some("login") => (),
        Some("sign" | "log") if words.next() == Some("in") => (),
        _ => return LoginGoal::Other,
    }
    let _login_noun = words
        .next_if(|w| {
            matches!(
                *w,
                "button"
                    | "buttun"
                    | "buton"
                    | "btn"
                    | "form"
                    | "page"
                    | "screen"
                    | "section"
                    | "flow"
            )
        })
        .is_some();
    let rest: Vec<_> = words.collect();
    let rest = rest.strip_suffix(&["or", "not"]).unwrap_or(&rest);
    if matches!(rest, [] | ["works"] | ["is", "working"] | ["working"]) {
        return LoginGoal::Button;
    }
    // Keep follow-on actions outside this narrow, locally verified check.
    let Some(rest) = rest.strip_suffix(&["dashboard"]) else {
        return LoginGoal::Other;
    };
    let rest = rest.strip_suffix(&["the"]).unwrap_or(rest);
    let rest = rest.strip_prefix(&["and"]).unwrap_or(rest);
    if matches!(
        rest,
        [] | ["can", "see"]
            | ["i" | "we", "can", "see"]
            | ["can", "i" | "we", "see"]
            | ["see" | "opens" | "shows" | "displays" | "verify" | "check"]
            | ["navigate" | "navigates" | "redirects" | "goes", "to"]
            | ["verify" | "check", "that", "i" | "we", "can", "see"]
    ) {
        LoginGoal::Dashboard
    } else {
        LoginGoal::Other
    }
}

pub(crate) fn login_button_only(goal: &str) -> bool {
    login_goal(goal) != LoginGoal::Other
}

pub(super) const SESSION_CONTROL: &str = r#"[...document.querySelectorAll('button,a,[role=button],[role=menuitem]')].some(e=>e.getClientRects().length && getComputedStyle(e).visibility==='visible' && !e.matches(':disabled') && /^(log\s*out|sign\s*out)$/i.test((e.innerText||e.getAttribute('aria-label')||e.title||'').trim()))"#;

pub(super) fn dashboard_visible(driver: &mut UniversalDriver<'_>) -> Result<bool, String> {
    let script = format!(
        r#"location.origin+'/'==={} && ({SESSION_CONTROL}) &&
        ![...document.querySelectorAll('input[type=password]')].some(e=>e.getClientRects().length) &&
        [...document.querySelectorAll('h1,h2,[role=heading]')].some(e=>{{
            const r=e.getBoundingClientRect();
            return !e.closest('nav,aside,a,button,[hidden],[inert]') && r.width>0 && r.height>0 &&
                r.bottom>0 && r.top<innerHeight && r.right>0 && r.left<innerWidth &&
                getComputedStyle(e).visibility==='visible' && /\bdashboard\b/i.test(e.innerText)
        }})"#,
        json!(driver.origin)
    );
    Ok(driver.eval_raw(&script, Duration::from_secs(2))? == true)
}

fn wait_for_session(driver: &mut UniversalDriver<'_>, dashboard: bool) -> Result<bool, String> {
    let until = Instant::now() + Duration::from_secs(8);
    let mut stable = false;
    loop {
        driver.progress.check()?;
        let ready = if dashboard {
            dashboard_visible(driver)?
        } else {
            login_state(driver)? == "missing"
                && driver.eval_raw(SESSION_CONTROL, Duration::from_secs(2))? == true
        };
        if ready && stable {
            return Ok(true);
        }
        if Instant::now() >= until {
            return Ok(false);
        }
        stable = ready;
        thread::sleep(Duration::from_millis(150));
    }
}

// Only the locally verified, disposable account is eligible for automatic
// recovery. A private one-run password is never replayed by the planner.
pub(super) fn restore_session(driver: &mut UniversalDriver<'_>) -> Result<bool, String> {
    if login_state(driver)? != "ready" {
        return Ok(false);
    }
    // An editable password by itself could also be a settings or confirmation form.
    if driver.eval_raw(r#"[...document.querySelectorAll('input[type=password]')].some(e=>e.getClientRects().length && e.autocomplete==='current-password' && !e.value && e.form?.querySelector('input[autocomplete=username]'))"#,Duration::from_secs(2))?!=true {
        return Err("The current form could not be verified as a sign-in prompt. No saved credentials were entered.".into())
    }
    let Some(pair) = driver.run_account.take() else {
        return Err(
            "The app requested sign-in again. The private one-run login was not replayed.".into(),
        );
    };
    driver
        .progress
        .phase("Restoring the current disposable account locally")?;
    let result = sign_in(driver, &pair.0, &pair.1);
    driver.run_account = Some(pair);
    result?;
    if !wait_for_session(driver, false)? {
        return Err(
            "Could not confirm the restored test session. No further login attempts were made."
                .into(),
        );
    }
    Ok(true)
}

pub(super) fn run(
    root: &Path,
    profile: &ProjectRuntimeProfile,
    goal: &str,
    brief: &str,
    history: &str,
    progress: &RunProgress,
) -> Result<Value, String> {
    let login = progress.take_test_login();
    let exe = match crate::workspace::profile::approved_desktop(root, profile) {
        Ok(path) => path,
        Err(reason) => {
            return Ok(blocked(&format!(
                "Tauri uses WebView2 in the desktop sandbox. {reason}"
            )));
        }
    };
    if !profile.api_checks.is_empty()
        || profile
            .database
            .as_ref()
            .is_some_and(|db| !db.read_only_checks.is_empty())
    {
        return Ok(blocked(
            "This desktop sandbox cannot run host API or database assertions. Select an isolated desktop-only test profile.",
        ));
    }
    let login_check = login_button_only(goal);
    progress.phase("Preparing a private app copy and fresh SQL Server LocalDB database")?;
    let id = next_browser_run_id();
    let evidence = runtime::resolve_qa_data_subdir("visual")?.join(format!("universal-{id}"));
    fs::create_dir_all(&evidence).map_err(|e| e.to_string())?;
    let mut host = match DesktopHost::launch(
        &exe,
        &evidence,
        profile.profile_id.as_deref().unwrap_or_default(),
    ) {
        Ok(host) => host,
        Err(reason) => return Ok(blocked(&reason)),
    };
    let mut results = Vec::new();
    let mut artifacts = Vec::new();
    let mut interacted = false;
    let outcome = (|| -> Result<(), String> {
        let (mut cdp, origin) = host.attach(progress)?;
        results.push(supporting_case(
            "Start isolated desktop target",
            "passed",
            "Verified WebView2 and Tauri in a staged build. Prepared fresh LocalDB and supplied DefaultConnection. App database use is unverified.",
        ));
        let mut driver = UniversalDriver {
            localdb: Some(&host.database),
            cdp: &mut cdp,
            origin,
            sqlite: None,
            progress,
            run_account: None,
            login: None,
        };
        let needs_login = match observe_landing(&mut driver, &evidence, &mut artifacts, login_check)
        {
            Ok(found) => found,
            Err(reason) => {
                if let Some(path) = artifacts.last()
                    && progress.check().is_ok()
                {
                    let mut assessment =
                        crate::dynamic_runner::screenshot_assessment(path, &reason, progress);
                    assessment["kind"] = json!("supporting");
                    results.push(assessment);
                }
                return Err(reason);
            }
        };
        if !login_check && progress.navigation_expectations().is_empty() {
            crate::workspace::check_qa_model_ready(progress)?;
        }
        let credentials = if needs_login {
            let result = resolve_login(
                &mut driver,
                login,
                login_check,
                &evidence,
                &mut artifacts,
                &mut results,
            );
            progress.account_setup(None);
            result?
        } else {
            None
        };
        if driver.run_account.is_none() {
            driver.login = credentials.as_ref();
        }
        if let Some((user, pass)) = &credentials {
            progress.phase("Submitting the private test login locally")?;
            interacted = true;
            let feedback = "(() => {const f=[...document.querySelectorAll('input[type=password]')].find(e=>e.getClientRects().length)?.form;return f?.parentElement?.innerText?.trim() ?? null})()";
            let session_control = SESSION_CONTROL;
            let had_session_control =
                driver.eval_raw(session_control, Duration::from_secs(2))? == true;
            let before = driver.eval_raw(feedback, Duration::from_secs(2))?;
            sign_in(&mut driver, user, pass)?;
            results.push(supporting_case(
                "Submit test login",
                "observed",
                "Submitted once in the isolated desktop target.",
            ));
            let until = Instant::now() + Duration::from_secs(8);
            let after_login = format!(
                "location.origin + '/' === {} && document.readyState === 'complete' && !!document.body?.innerText.trim() && ![...document.querySelectorAll('input[type=password]')].some(e=>e.getClientRects().length)",
                json!(driver.origin)
            );
            let mut stable = false;
            loop {
                progress.check()?;
                let left_form = driver.eval_raw(&after_login, Duration::from_secs(1))? == true;
                if left_form && stable {
                    break;
                }
                stable = left_form;
                if Instant::now() >= until {
                    let after = driver.eval_raw(feedback, Duration::from_secs(2))?;
                    let detail = if after.is_string() && after != before {
                        "The form displayed changed text after the click. Sign-in was not confirmed. Check that the test backend seeds this account in the fresh LocalDB database."
                    } else {
                        "The button was clicked once. No sign-in transition was observed. Check backend startup and test account seeding in the fresh database."
                    };
                    return Err(detail.into());
                }
                thread::sleep(Duration::from_millis(150));
            }
            let authenticated = !had_session_control && wait_for_session(&mut driver, false)?;
            if authenticated && login_goal(goal) == LoginGoal::Dashboard {
                progress.phase("Checking the visible dashboard after sign-in")?;
                let visible = wait_for_session(&mut driver, true)?;
                results.push(supporting_case("Check login button","passed","The form closed and a new sign-out control appeared after a single submission."));
                if driver.login.is_none() {
                    let _ = driver.capture_png(&evidence, "after-login", &mut artifacts);
                }
                results.push(if visible {
                    case("Verify dashboard after sign-in","passed","Confirmed the signed-in session and a visible dashboard heading outside navigation.")
                }else{
                    case("Verify dashboard after sign-in","inconclusive","Sign-in was confirmed, but the dashboard content could not be verified.")
                });
                return Ok(());
            }
            if authenticated && !login_check {
                results.push(supporting_case("Confirm sign-in", "passed", "A sign-out control appeared after the form closed. Continuing the requested workflow."));
            }
            if login_check {
                if authenticated {
                    results.push(case("Check login button","passed","The sign-in form closed after one click and a new sign-out control appeared."));
                } else {
                    results.push(case("Check login button","inconclusive","The form closed after one click. No new sign-out control confirmed authentication."));
                }
                return Ok(());
            }
        }
        interacted = true;
        crate::dynamic_runner::run_scenario(
            &mut driver,
            ScenarioConfig {
                goal,
                qa_brief: brief,
                history_context: history,
                db_schema_hint: "",
                synthetic_seed_id: &id,
                admin_username: None,
                admin_password: None,
            },
            &evidence,
            &mut results,
            &mut artifacts,
        )
    })();
    let cleaned = host.cleanup();
    if let Err(reason) = outcome {
        let mut item = case(
            "Run desktop scenario",
            if progress.is_cancelled() {
                "cancelled"
            } else {
                "blocked"
            },
            &reason,
        );
        if !interacted
            && !results.iter().any(|item| {
                item["step_id"] == "Initialize test account"
                    || item["step_id"] == "Request setup assistance"
            })
        {
            item["kind"] = json!("preflight");
        }
        results.push(item);
    }
    results.push(json!({"step_id":"Clean up desktop target","kind":"cleanup","status":if cleaned{"passed"}else{"blocked"},"detail":if cleaned{"Closed desktop target and removed the run files and LocalDB instance."}else{"Could not confirm desktop target cleanup."}}));
    Ok(
        json!({"aggregate_status":crate::dynamic_runner::aggregate_runtime_status(&results),"steps":results,"artifacts":artifacts,"application_binary":profile.start.as_ref().map(|s|&s.command)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    // Exercise the same environment contract as a packaged .NET sidecar.
    fn verify_database(host: &DesktopHost) -> Result<(), String> {
        let shell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let mut cmd = Command::new(shell);
        runtime::apply_sanitized_env(&mut cmd);
        runtime::configure_detached_stdio_and_flags(&mut cmd);
        redirect_profile(&mut cmd, &host.scratch.0)?;
        configure_target(&mut cmd, &host.scratch.0, &host.database);
        let status=cmd.current_dir(host.scratch.0.join("app")).args(["-NoProfile","-NonInteractive","-Command",r#"
            $ErrorActionPreference = 'Stop'
            $db = New-Object System.Data.SqlClient.SqlConnection($env:ConnectionStrings__DefaultConnection)
            if ($db.DataSource -notmatch '^\(localdb\)\\Forge_[0-9a-f]{16}$' -or $db.Database -ne 'ForgeTest') { exit 2 }
            $db.Open()
            try {
                $q = $db.CreateCommand()
                $q.CommandText = 'CREATE TABLE Orders (CustomerName nvarchar(128)); INSERT INTO Orders VALUES (N''QAFixture''); SELECT COUNT(*) FROM Orders'
                if ($q.ExecuteScalar() -ne 1) { exit 3 }
            } finally { $db.Dispose() }
        "#]).status().map_err(|e|e.to_string())?;
        if !status.success() {
            return Err(format!("Synthetic .NET database check failed ({status})"));
        }
        Ok(())
    }

    #[test]
    fn login_button_scope_excludes_follow_on_actions() {
        assert_eq!(
            login_goal("check the login button and can see the dashboard or not"),
            LoginGoal::Dashboard
        );
        assert_eq!(
            login_goal("Verify sign-in button opens the dashboard"),
            LoginGoal::Dashboard
        );
        assert_eq!(
            login_goal("login and create an order with the assistant"),
            LoginGoal::Other
        );
        assert_eq!(
            login_goal("check the login button and can see the dashboard and create an order"),
            LoginGoal::Other
        );
        assert!(login_button_only(
            "check again the login button is working or not"
        ));
        assert!(login_button_only(
            "check the login button is working or not"
        ));
        assert!(login_button_only(
            "check the login buttun is working or not"
        ));
        assert!(login_button_only(
            "check the login section is working or not"
        ));
        assert!(login_button_only("check login is working or not"));
        assert!(!login_button_only(
            "check the login button and create an item"
        ));
    }

    #[test]
    #[ignore = "launches the synthetic Tauri desktop build with a disposable profile"]
    fn desktop_sandbox_native_login() -> Result<(), String> {
        let exe = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures/tauri/src-tauri/target/release/qa-forge-tauri-fixture.exe");
        assert!(exe.is_file());
        let evidence =
            std::env::temp_dir().join(format!("forge-desktop-test-{}", next_browser_run_id()));
        fs::create_dir_all(&evidence).map_err(|e| e.to_string())?;
        let mut host = DesktopHost::launch(
            &exe,
            &evidence,
            &crate::workspace::profile::desktop_fingerprint(&exe)?,
        )?;
        let scratch = host.scratch.0.clone();
        assert!(scratch.join("app").join(exe.file_name().unwrap()).is_file());
        assert!(scratch.join("test.mdf").is_file());
        let progress = RunProgress::with_listener(|_| {});
        progress.bind_turn_scope(Some("fixture".into()), Some(1));
        let result = (|| -> Result<(), String> {
            verify_database(&host)?;
            assert_eq!(host.database.record_count("order", "QAFixture"), Some(1));
            assert_eq!(host.database.record_count("order", "QAAbsent"), Some(0));
            assert_eq!(host.database.record_count("other", "QAAbsent"), None);
            let (mut cdp, origin) = host.attach(&progress)?;
            let mut driver = UniversalDriver {
                localdb: Some(&host.database),
                cdp: &mut cdp,
                origin,
                sqlite: None,
                progress: &progress,
                run_account: None,
                login: None,
            };
            // Reproduce an initially disabled React submit and a hidden duplicate form.
            let prepared = driver.eval_raw(
                r#"(() => {
                const submit=document.querySelector('[data-testid=login-submit]');
                if(!submit) return false;
                const decoy=submit.form.cloneNode(true);
                decoy.style.opacity='0';
                decoy.style.position='absolute';
                decoy.style.pointerEvents='none';
                submit.form.querySelector('input:not([type=password])').autocomplete='username';
                const eye=document.createElement('button');
                eye.type='button';
                eye.setAttribute('aria-label','Show password');
                submit.before(eye);
                document.body.prepend(decoy);
                submit.disabled=true;
                submit.form.addEventListener('input',()=>{
                    if(submit.form.querySelector('input[type=password]').value)
                        setTimeout(()=>submit.disabled=false,250);
                });
                return submit.disabled;
            })()"#,
                Duration::from_secs(2),
            )?;
            assert_eq!(prepared, true);
            let mut artifacts = Vec::new();
            assert!(observe_landing(
                &mut driver,
                &evidence,
                &mut artifacts,
                true
            )?);
            assert!(artifacts[0].is_file());
            // A delayed setup redirect must invalidate the first private prompt.
            driver.eval_raw(r#"(() => {
                const original=document.querySelector('[data-testid=login-status]').previousElementSibling.closest('form') || [...document.forms].find(f=>f.style.opacity!=='0' && f.querySelector('input[type=password]'));
                const setup=original.cloneNode(true);
                const pw=setup.querySelector('input[type=password]');
                pw.autocomplete='new-password';
                pw.after(pw.cloneNode(true));
                setTimeout(()=>{original.hidden=true;document.body.append(setup)},3300);
                setTimeout(()=>{setup.remove();original.hidden=false},4900);
            })()"#,Duration::from_secs(2))?;
            let reply = thread::scope(|scope| {
                scope.spawn(|| {
                    let deadline = Instant::now() + Duration::from_secs(9);
                    while (!progress.snapshot().awaiting_login
                        || !progress
                            .snapshot()
                            .phases
                            .iter()
                            .any(|p| p.contains("setup in the app")))
                        && Instant::now() < deadline
                    {
                        thread::sleep(Duration::from_millis(10));
                    }
                    progress
                        .answer_login(
                            "fixture",
                            1,
                            "qa_user".into(),
                            "SYNTHETIC_VALID_PASS_2026".into(),
                        )
                        .unwrap();
                });
                resolve_login(
                    &mut driver,
                    None,
                    true,
                    &evidence,
                    &mut artifacts,
                    &mut Vec::new(),
                )
            })?
            .ok_or("Expected a private reply")?;
            assert!(
                artifacts
                    .iter()
                    .any(|path| path.ends_with("account-setup.png"))
            );
            assert!(progress.snapshot().account_setup.is_none());
            sign_in(&mut driver, &reply.0, &reply.1)?;
            let deadline = Instant::now() + Duration::from_secs(8);
            while Instant::now() < deadline {
                if driver.eval_raw(
                    "document.querySelector('[data-testid=login-status]')?.innerText",
                    Duration::from_secs(1),
                )? == "authenticated:qa_user"
                {
                    driver.eval_raw(
                        include_str!("desktop/assistant_fixture.js"),
                        Duration::from_secs(2),
                    )?;
                    crate::dynamic_runner::exercise_reply(&mut driver)?;
                    let state: Value = serde_json::from_slice(
                        &fs::read(scratch.join("state.json")).map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?;
                    assert_eq!(state["Orders"].as_array().unwrap().len(), 1);
                    assert_eq!(state["Orders"][0]["CustomerName"], "QAtest243");
                    return setup::exercise(&mut driver, &host);
                }
                thread::sleep(Duration::from_millis(125));
            }
            Err("No independent fixture login confirmation.".into())
        })();
        let cleaned = host.cleanup();
        let _ = fs::remove_dir_all(&evidence);
        result?;
        assert!(cleaned);
        assert!(!scratch.exists());
        Ok(())
    }
}
