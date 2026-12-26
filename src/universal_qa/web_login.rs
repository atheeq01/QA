use super::*;
use desktop::{LOGIN_FORM, SESSION_CONTROL};

pub(crate) fn login_route(path: &str) -> bool {
    path.starts_with('/')
        && !path.contains("//")
        && path.len() <= 200
        && path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'-' | b'_'))
        && matches!(
            path.trim_end_matches('/').rsplit('/').next(),
            Some("login" | "sign-in" | "signin" | "log-in" | "staff-login")
        )
}

pub(super) fn login_url(base: &str, route: Option<&str>) -> String {
    if let Some(route) = route.filter(|route| login_route(route))
        && base.split('/').skip(3).all(str::is_empty)
    {
        return format!("{}{route}", base.trim_end_matches('/'));
    }
    base.into()
}

// Allow a transposition plus a stray letter only in an optional project noun.
// Never fuzzy-match actions, roles, passwords or submit controls.
fn project_noun(noun: &str) -> bool {
    use crate::agent::project_chat::near_word;
    near_word(noun, "project")
        || (noun.is_ascii()
            && noun.len() == 8
            && (0..noun.len()).any(|i| {
                let mut candidate = noun.to_owned();
                candidate.remove(i);
                near_word(&candidate, "project")
            }))
}

pub(crate) fn requested(goal: &str) -> bool {
    if crate::agent::forbids_chat_execution(goal) {
        return false;
    }
    if login_button_only(goal) {
        return true;
    }
    let lower = goal.to_ascii_lowercase();
    let words: Vec<_> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    // A project qualifier can precede either a single or a compound request.
    let words = words.strip_prefix(&["please"]).unwrap_or(&words);
    let words = match words {
        ["can" | "could", "you", rest @ ..] => rest,
        _ => words,
    };
    let words = words
        .strip_prefix(&["check", "this", "project", "and"])
        .unwrap_or(words);
    if let Some(i) = words.iter().position(|w| *w == "and") {
        let second = &words[i + 1..];
        let second = second.strip_prefix(&["the"]).unwrap_or(second);
        if matches!(
            second,
            ["login", "button", ..] | ["log" | "sign", "in", "button", ..]
        ) {
            return login_clause(&words[..i]) && login_clause(second);
        }
    }
    login_clause(words)
}

fn login_clause(words: &[&str]) -> bool {
    let words = words.strip_suffix(&["or", "not"]).unwrap_or(words);
    let words = match words {
        ["check" | "verify" | "test", tail @ ..] => tail,
        _ => words,
    };
    let words = match words {
        ["this" | "the", "page", tail @ ..] => tail,
        ["this" | "if" | "whether", tail @ ..] => tail,
        _ => words,
    };
    let words = match words {
        ["can", "i" | "we", tail @ ..] | ["i" | "we", "can", tail @ ..] => tail,
        ["try", "logging" | "signing", "in"] => return true,
        ["does" | "is", tail @ ..] => tail,
        _ => words,
    };
    let words = words.strip_prefix(&["the"]).unwrap_or(words);
    let tail = match words {
        ["login", tail @ ..] | ["log" | "sign", "in", tail @ ..] => tail,
        _ => return false,
    };
    let tail = tail.strip_prefix(&["button"]).unwrap_or(tail);
    // Accept a project qualifier only in the subject position. Keep negations
    // and follow-up actions out of the dedicated local sign-in path.
    let tail = match tail {
        ["in" | "on" | "for", "this" | "the" | "my", noun, rest @ ..]
            if matches!(*noun, "app" | "application" | "site" | "website")
                || project_noun(noun) =>
        {
            rest
        }
        _ => tail,
    };
    let working = |word: &str| {
        let word = word.as_bytes();
        let expected = b"working";
        word == expected
            || word.len() == expected.len()
                && word.windows(2).enumerate().any(|(i, pair)| {
                    pair == [expected[i + 1], expected[i]]
                        && word[..i] == expected[..i]
                        && word[i + 2..] == expected[i + 2..]
                })
    };
    match tail {
        [] | ["work" | "works"] => true,
        [word] | ["is", word] => working(word),
        _ => false,
    }
}

pub(super) fn verify(
    url: &str,
    api: Option<&str>,
    goal: &str,
    supplied: Option<(String, String)>,
    progress: &RunProgress,
) -> Result<Value, String> {
    let (_, port, _) = validate_loopback_http_url(url)?;
    let mut ports = vec![port];
    if let Some(api) = api {
        ports.push(validate_loopback_http_url(api)?.1);
    }
    let origin = format!("{}/", url.split('/').take(3).collect::<Vec<_>>().join("/"));
    let registration = registration_request(goal);
    progress.phase(if registration {
        "Locating the local registration page or tab"
    } else {
        "Looking for a unique sign-in form on the local web target"
    })?;
    let dir = crate::browser::resolve_browser_data_root()?.join(next_browser_run_id());
    let mut browser = OwnedBrowser::launch_private_web(&dir, &ports)?;
    let result = (|| {
        browser
            .navigate_loopback(url, Duration::from_secs(15))
            .map_err(|_| "Could not open the selected local test site.")?;
        let mut driver = UniversalDriver {
            cdp: browser.cdp_mut().map_err(|_| "Browser unavailable.")?,
            origin,
            progress,
            login: None,
            localdb: None,
            run_account: None,
            sqlite: None,
        };
        if registration {
            return registration::inspect(&mut driver);
        }
        let probe = format!(
            "({LOGIN_FORM})({},null,false,false,true)",
            json!(driver.origin)
        );
        let until = Instant::now() + Duration::from_secs(8);
        let mut followed = false;
        loop {
            progress.check()?;
            let state = driver.eval_raw(&probe, Duration::from_secs(2))?;
            if state == "ready" {
                break;
            }
            if state == "missing" && !followed {
                let link = format!(
                    r#"(() => {{
                    if(location.origin+'/'!=={} || document.querySelector('input[type=password]'))return false;
                    const links=[...document.querySelectorAll('a[href]')].filter(a=>a.origin===location.origin && !a.target && !a.download &&
                        a.getClientRects().length && getComputedStyle(a).visibility==='visible' && /^(?:log\s*in|sign\s*in)$/i.test(a.innerText.trim()));
                    if(links.length!==1)return false;
                    links[0].click();return true;
                }})()"#,
                    json!(driver.origin)
                );
                followed = driver.eval_raw(&link, Duration::from_secs(2))? == true;
            }
            if Instant::now() >= until {
                return Err("No unique safe login form appeared. Select the local sign-in page with one account field, password and login button. No credentials were submitted.".into());
            }
            thread::sleep(Duration::from_millis(150));
        }
        let page = driver.eval_raw("location.href", Duration::from_secs(2))?;
        let page = page
            .as_str()
            .ok_or("Could not identify the current login page.")?;
        let pinned_probe = format!(
            "({LOGIN_FORM})({},null,false,false,true,{})",
            json!(driver.origin),
            json!(page),
        );
        if driver.eval_raw(&pinned_probe, Duration::from_secs(2))? != "ready" {
            return Err("The sign-in screen changed. No credentials were submitted.".into());
        }
        let (user, pass) = match supplied {
            Some(pair) => pair,
            None => progress
                .request_web_login(page, || {
                    Ok(driver.eval_raw(&pinned_probe, Duration::from_secs(2))? == "ready")
                })?
                .ok_or("The login screen changed. No credentials were submitted.")?,
        };
        if driver.eval_raw(SESSION_CONTROL, Duration::from_secs(2))? == true {
            return Err("A session was already visible. No credentials were submitted.".into());
        }
        progress.phase("Verifying the local sign-in and signed-in state")?;
        driver
            .cdp
            .send_command(
                "Network.enable",
                json!({"maxPostDataSize":0}),
                Instant::now() + Duration::from_secs(2),
            )
            .map_err(|_| "Could not observe local sign-in requests.")?;
        desktop::submit_form(&mut driver, &user, &pass, false, Some(page)).map_err(
            |_| "Could not confirm a safe, stable sign-in submission. No retry was attempted.",
        )?;
        let confirmed = format!(
            r#"location.origin+'/'==={} && document.readyState==='complete' &&
            ![...document.querySelectorAll('input[type=password]')].some(e=>e.getClientRects().length) && ({SESSION_CONTROL})"#,
            json!(driver.origin)
        );
        let dashboard = goal.to_ascii_lowercase().contains("dashboard");
        let until = Instant::now() + Duration::from_secs(8);
        let mut stable = false;
        let mut saw_session = false;
        let mut response = LoginResponse::default();
        while Instant::now() < until {
            progress.check()?;
            let ok = driver
                .eval_raw(&confirmed, Duration::from_secs(1))
                .is_ok_and(|v| v == true)
                && (!dashboard || desktop::dashboard_visible(&mut driver).unwrap_or(false));
            for event in driver.cdp.drain_events(Duration::from_millis(30)) {
                response.observe(&event.method, &event.params, &ports);
            }
            if stable && ok && response.confirmed() {
                let mut passed = case(
                    "Verify web sign-in",
                    "passed",
                    if dashboard {
                        "The sign-in button submitted once, the local POST succeeded, and a sign-out control and dashboard heading appeared."
                    } else {
                        "The sign-in button submitted once, the local POST succeeded, and a sign-out control appeared."
                    },
                );
                passed["kind"] = json!("http");
                passed["assertion"] = json!({"type":"http","login_post_status":response.status});
                return Ok(passed);
            }
            saw_session |= ok;
            stable = ok;
            thread::sleep(Duration::from_millis(150));
        }
        if !saw_session && let Some(status @ (401 | 403)) = response.unambiguous_status() {
            let mut rejected = case(
                "Verify web sign-in",
                "failed",
                "Clicked the sign-in button once. The local POST returned an authorization error and no successful sign-in was confirmed.",
            );
            rejected["kind"] = json!("http");
            rejected["assertion"] = json!({"type":"http","login_post_status":status});
            return Ok(rejected);
        }
        Ok(case(
            "Verify web sign-in",
            "inconclusive",
            "Submitted once. Could not confirm both a successful local login POST and the requested signed-in screen.",
        ))
    })();
    let _ = browser.close();
    result
}

// Retain no request body, headers, URL, console output or response text.
#[derive(Default)]
struct LoginResponse {
    id: Option<String>,
    status: Option<u64>,
    ambiguous: bool,
}
impl LoginResponse {
    fn observe(&mut self, method: &str, data: &Value, ports: &[u16]) {
        let Some(id) = data["requestId"].as_str() else {
            return;
        };
        if method == "Network.requestWillBeSent" {
            if self.id.as_deref() == Some(id) {
                // CDP can reuse a request ID across redirects.
                self.ambiguous = true;
            }
            if data["request"]["method"] != "POST"
                || !matches!(data["type"].as_str(), Some("Fetch" | "XHR" | "Document"))
            {
                return;
            }
            let Some(url) = data["request"]["url"].as_str() else {
                return;
            };
            let Ok((_, port, _)) = validate_loopback_http_url(url) else {
                return;
            };
            if ports.contains(&port) {
                self.ambiguous |= self.id.is_some();
                self.id = Some(id.to_owned());
                self.status = None;
            }
        } else if self.id.as_deref() == Some(id) && method == "Network.responseReceived" {
            let res = &data["response"];
            if res["fromServiceWorker"] != true && res["fromDiskCache"] != true {
                self.status = res["status"].as_u64();
            }
        }
    }
    fn confirmed(&self) -> bool {
        matches!(self.unambiguous_status(), Some(200..=299))
    }

    fn unambiguous_status(&self) -> Option<u64> {
        self.status.filter(|_| !self.ambiguous)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    #[test]
    fn requires_correlated_login_response() {
        let mut response = LoginResponse::default();
        let request = json!({"requestId":"r","type":"Fetch","request":{"method":"POST","url":"http://127.0.0.1:8000/accounts/verify"}});
        let reply = json!({"requestId":"r","response":{"status":200}});
        response.observe("Network.requestWillBeSent", &request, &[9000]);
        response.observe("Network.responseReceived", &reply, &[9000]);
        assert!(!response.confirmed());
        response.observe("Network.requestWillBeSent", &request, &[8000]);
        response.observe(
            "Network.responseReceived",
            &json!({"requestId":"other","response":{"status":200}}),
            &[8000],
        );
        assert!(!response.confirmed());
        response.observe("Network.responseReceived", &reply, &[8000]);
        assert!(response.confirmed());
        response.observe("Network.requestWillBeSent", &request, &[8000]);
        response.observe("Network.responseReceived", &reply, &[8000]);
        assert!(!response.confirmed());
    }
    #[test]
    fn routes_stay_on_target_and_preserve_explicit_pages() {
        let base = "http://127.0.0.1:8090/";
        assert_eq!(
            login_url(base, Some("/staff/login")),
            "http://127.0.0.1:8090/staff/login"
        );
        for route in [
            "//other/login",
            "/../login",
            "/:tenant/login",
            "/logout",
            "/login?token",
        ] {
            assert_eq!(login_url(base, Some(route)), base);
        }
        assert_eq!(
            login_url("http://localhost:1234/app", Some("/login")),
            "http://localhost:1234/app"
        );
    }
    #[test]
    fn dedicated_login_goals() {
        for goal in [
            "check this can i login or not",
            "check this can i login or not, and login button is working or not",
            "check this page login button is wroking or not",
            "Check the page sign in button works",
            "can you check this project and check the login button is working or not",
            "Can I sign in?",
            "verify login",
            "check the login button in this poreject working or not",
            "Please check the login button in my project is working or not",
            "Could you verify sign in on this site works?",
        ] {
            assert!(requested(goal), "{goal}");
        }
        for goal in [
            "do not login",
            "do not login and login button is working or not",
            "check this page login button is not working",
            "check this can i login or not and login button works and delete a user",
            "do not check the login button in this project",
            "check the login button in this project and delete a user",
            "check the login button in this project without submitting",
            "explain login",
            "login and delete an order",
            "test login validation",
            "check the login page layout",
        ] {
            assert!(!requested(goal), "{goal}");
        }
    }
    #[test]
    #[ignore = "requires Chrome and a local synthetic HTTP fixture"]
    fn private_web_login_live() -> Result<(), String> {
        let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}/", server.local_addr().unwrap());
        server.set_nonblocking(true).unwrap();
        let outside = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        outside.set_nonblocking(true).unwrap();
        let outside_port = outside.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = thread::spawn(move || {
            while rx.try_recv().is_err() {
                let Ok((mut client, _)) = server.accept() else {
                    thread::sleep(Duration::from_millis(20));
                    continue;
                };
                client
                    .set_read_timeout(Some(Duration::from_millis(300)))
                    .unwrap();
                let mut buf = [0; 2048];
                let Ok(n) = client.read(&mut buf) else {
                    continue;
                };
                let body = if buf[..n].starts_with(b"GET /login ") {
                    r#"<form method="post" onsubmit="event.preventDefault();if(this.elements[0].value==='fixture' && this.elements[1].value==='test-only')fetch('/api/auth/login',{method:'POST'}).then(()=>document.body.innerHTML='<button>Log out</button><h1>Dashboard</h1>')"><input autocomplete="username"><input type="password" oninput="this.form.lastElementChild.disabled=false"><button disabled>Sign in</button></form>"#
                } else {
                    r#"<img src="http://127.0.0.1:OTHER/test"><a href="/login">Login</a>"#
                };
                let body = body.replace("OTHER", &outside_port.to_string());
                let _ = write!(
                    client,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let result = verify(
            &url,
            None,
            "check login and see dashboard",
            Some(("fixture".into(), "test-only".into())),
            &RunProgress::default(),
        );
        tx.send(()).unwrap();
        handle.join().unwrap();
        assert_eq!(
            outside.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        let value = result?;
        assert_eq!(value["status"], "passed", "{value}");
        assert!(!value.to_string().contains("test-only"));
        Ok(())
    }
    #[test]
    #[ignore = "launches two synthetic local npm services and Chrome"]
    fn analysis_first_live_workflow() -> Result<(), String> {
        let studio = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("studio")
            .canonicalize()
            .unwrap();
        let dir = studio.join(format!(".qa-{}", next_browser_run_id()));
        fs::create_dir(&dir).unwrap();
        let web = dir.join("apps/public/web");
        let api = dir.join("services/api");
        fs::create_dir_all(&web).unwrap();
        fs::create_dir_all(&api).unwrap();
        let port = || {
            std::net::TcpListener::bind(("127.0.0.1", 0))
                .unwrap()
                .local_addr()
                .unwrap()
                .port()
        };
        let front = port();
        let back = port();
        fs::write(
            web.join("package.json"),
            format!(
                r#"{{"scripts":{{"dev":"vite --port {front}"}},"dependencies":{{"vite":"6"}}}}"#
            ),
        )
        .unwrap();
        fs::write(
            web.join("App.tsx"),
            r#"export function App(){return <><Route path="/account/sign-in" /><Route path="/staff/login" /></>;}"#,
        )
        .unwrap();
        fs::write(web.join("vite.config.mjs"), format!("export default {{server:{{proxy:{{'/api':{{target:'http://127.0.0.1:{back}'}}}}}}}}")).unwrap();
        fs::write(web.join("index.html"),r#"<h1>Test site</h1><a href="/help">Help</a><a href="/logout">Leave</a><form hidden method="post"><input autocomplete="username"><input type="password"><button>Sign in to Example</button></form>
        <button hidden id="join" type="button">Register</button>
        <script>
        const form=document.querySelector('form');
        if(location.pathname==='/account/sign-in'){
            form.hidden=false;
            const join=document.querySelector('#join');
            join.hidden=false;
            join.onclick=()=>{form.innerHTML='<input type="email"><input type="password"><input type="password"><button type="submit">Create Member Account</button>';};
        }
        form.onsubmit=async event=>{
            event.preventDefault();
            if(form.elements[0].value==='fixture' && form.elements[1].value==='only-this-run'){
                const response=await fetch('http://127.0.0.1:PORT/accounts/verify',{method:'POST'});
                if(response.ok)document.body.innerHTML='<button>Sign out</button>';
            }
        }
        </script>"#.replace("PORT",&back.to_string())).unwrap();
        fs::write(
            api.join("package.json"),
            r#"{"scripts":{"start":"node server.js"},"dependencies":{"express":"4"}}"#,
        )
        .unwrap();
        fs::write(
            api.join("server.js"),
            format!(
                r#"const app=require('node:http').createServer((req,res)=>{{
            res.setHeader('Access-Control-Allow-Origin','http://127.0.0.1:{front}');
            res.end('ready');
        }});
        app.listen({{port:process.env.PORT,host:process.env.API_HOST}});"#
            ),
        )
        .unwrap();
        fs::write(
            web.join("README.md"),
            "# Test site\n\n## Development\nStart the synthetic frontend with npm run dev.\n",
        )
        .unwrap();
        fs::write(api.join("tools.py"),"@mcp.tool(name='list_items')\ndef items(): return []\n@mcp.tool()\ndef health(): return True\n").unwrap();
        fs::write(
            api.join("tools.ts"),
            "server.registerTool('list_orders', {}, async () => []);",
        )
        .unwrap();
        let workspace = crate::workspace::register(&dir)?;
        let call = |name: &str, args: Value| {
            crate::mcp_tools::call_tool(
                crate::mcp_tools::McpGroup::Full,
                crate::mcp_tools::McpScope::Qa,
                name,
                &args,
            )
        };
        let source = call("project_crawl", json!({"workspace_id":workspace.id}));
        let inventory = call(
            "project_run_universal_qa",
            json!({"workspace_id":workspace.id,"confirmed":true,"goal":"crawl MCP tools"}),
        );
        let refused = call(
            "project_crawl_ui",
            json!({"workspace_id":workspace.id,"confirmed":false}),
        );
        // Local-only packages exercise npm ci without registry access or downloads.
        for (folder, name) in [(&api, "express"), (&web, "react")] {
            fs::create_dir(folder.join("local-dep")).unwrap();
            fs::write(folder.join(".npmrc"), "offline=true\n").unwrap();
            fs::write(
                folder.join("local-dep/package.json"),
                json!({"name":name,"version":"1.0.0","scripts":{"postinstall":"exit 1"}})
                    .to_string(),
            )
            .unwrap();
            let lock = json!({"lockfileVersion":3,"packages":{"":{"dependencies":{(name):"file:local-dep"}},
                "local-dep":{"name":name,"version":"1.0.0"},(format!("node_modules/{name}")):{"resolved":"local-dep","link":true}}});
            let mut package: Value =
                serde_json::from_slice(&fs::read(folder.join("package.json")).unwrap()).unwrap();
            package["dependencies"] = lock["packages"][""]["dependencies"].clone();
            fs::write(folder.join("package.json"), package.to_string()).unwrap();
            fs::write(folder.join("package-lock.json"), lock.to_string()).unwrap();
        }
        fn progress_for_dependencies(message: &str) -> bool {
            eprintln!("Synthetic setup proposal {message}");
            message.contains("services")
                && message.contains("public")
                && message.contains("--ignore-scripts")
        }
        for (index, prompt) in [
            "check this can i login or not, and login button is working or not",
            "check this page login button is wroking or not",
        ]
        .into_iter()
        .enumerate()
        {
            let progress = Arc::new_cyclic(|progress: &std::sync::Weak<RunProgress>| {
                let progress = progress.clone();
                RunProgress::with_listener(move |snapshot| {
                    if snapshot.awaiting_login {
                        let progress = progress.upgrade().unwrap();
                        let workspace = snapshot.workspace_id.as_deref().unwrap();
                        let sequence = snapshot.turn_sequence.unwrap();
                        if index == 0 || !cfg!(windows) {
                            assert!(!snapshot.saved_login_available);
                            progress
                                .answer_login(
                                    workspace,
                                    sequence,
                                    "fixture".into(),
                                    "only-this-run".into(),
                                )
                                .unwrap();
                        } else {
                            assert!(snapshot.saved_login_available);
                            progress.answer_saved_login(workspace, sequence).unwrap();
                        }
                    }
                })
            });
            progress.bind_turn_scope(Some(workspace.id.clone()), Some(1));
            progress.set_dependency_prompt(progress_for_dependencies);
            let response = crate::qa_workflow::run(
                crate::qa_workflow::QaRequest {
                    workspace_id: workspace.id.clone(),
                    prompt: prompt.into(),
                    web: None,
                    base: None,
                    head: None,
                    history: vec![],
                },
                &progress,
            )?;
            let result = serde_json::to_value(response).unwrap();
            assert!(!result.to_string().contains("only-this-run"));
            assert_eq!(result["planner"], "Local login verification", "{result}");
            assert_eq!(result["graph_summary"]["login_route"], "/account/sign-in");
            assert!(Path::new(result["graph_snapshot"].as_str().unwrap()).is_file());
            assert_eq!(result["verdict"], "Passed", "{}", result["steps"]);
        }
        let crawl = call(
            "project_crawl_ui",
            json!({"workspace_id":workspace.id,"confirmed":true}),
        );
        let signup = crate::qa_workflow::run(
            crate::qa_workflow::QaRequest {
                workspace_id: workspace.id.clone(),
                prompt: "can you check the register new user is working or nto".into(),
                web: None,
                base: None,
                head: None,
                history: vec![],
            },
            &RunProgress::default(),
        );
        let installed = api.join("node_modules/express/package.json").is_file()
            && web.join("node_modules/react/package.json").is_file();
        let registry = runtime::resolve_qa_data_subdir("workspaces")?.join(&workspace.id);
        if crate::workspace::resolve_registered(&workspace.id)? == dir {
            fs::remove_file(registry).unwrap();
        }
        assert_eq!(dir.canonicalize().unwrap(), dir);
        assert_eq!(dir.parent(), Some(studio.as_path()));
        fs::remove_dir_all(dir).unwrap();
        assert!(refused.is_err());
        let signup = serde_json::to_value(signup?).unwrap();
        assert!(
            signup["steps"]
                .to_string()
                .contains("Registration form opened with 3 visible inputs"),
            "{}",
            signup["steps"]
        );
        assert_ne!(signup["verdict"], "Passed");
        let inventory = inventory.map_err(|(_, reason)| reason)?;
        assert_eq!(inventory["aggregate_status"], "passed", "{inventory}");
        assert!(
            inventory["steps"][0]["detail"]
                .as_str()
                .unwrap()
                .contains("list_items")
        );
        let source = source.map_err(|(_, reason)| reason)?;
        assert_eq!(source["graph_summary"]["login_route"], "/account/sign-in");
        assert!(
            source["graph_summary"]["readme_evidence"]
                .to_string()
                .contains("npm run dev"),
            "{}",
            source["graph_summary"]["readme_evidence"]
        );
        assert_eq!(
            source["graph_summary"]["mcp_tool_count"], 3,
            "{}",
            source["graph_summary"]["mcp_tools"]
        );
        let crawl = crawl.map_err(|(_, reason)| reason)?;
        assert_eq!(crawl["aggregate_status"], "passed", "{crawl}");
        let steps = crawl["steps"].as_array().unwrap();
        for path in ["/", "/help", "/staff/login"] {
            assert_eq!(
                steps
                    .iter()
                    .filter(|s| s["step_id"] == format!("Inspect page {path}"))
                    .count(),
                1,
                "{crawl}"
            );
        }
        assert!(!steps.iter().any(|s| s["step_id"] == "Inspect page /logout"));
        assert!(
            installed,
            "Both local dependencies should have been installed"
        );
        for port in [front, back] {
            assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
        }
        Ok(())
    }
}
