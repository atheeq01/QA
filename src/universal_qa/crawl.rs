use super::*;
use std::collections::{BTreeSet, VecDeque};

const PAGE_LIMIT: usize = 12;

pub(crate) fn requested(goal: &str) -> bool {
    let lower = goal
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .to_ascii_lowercase();
    let goal = lower.strip_prefix("please ").unwrap_or(&lower);
    matches!(
        goal,
        "start and check this project"
            | "set up and test this project"
            | "start the app and check the pages"
            | "crawl"
            | "crawl this app"
            | "crawl the app"
            | "crawl the website"
            | "crawl the project"
            | "crawl this project"
            | "crawl project"
            | "crawl the ui"
            | "crawl ui"
            | "crawl all pages"
            | "explore the app"
            | "explore this app"
            | "crawl the full system"
            | "crawl full system"
    )
}

// Never let page content or a graph declaration supply an origin, query,
// arbitrary identifier or action. Inspect only static page paths.
fn page(path: &str) -> bool {
    if path == "/" {
        return true;
    }
    path.len() <= 160
        && path.starts_with('/')
        && !path.contains("//")
        && path.trim_end_matches('/')[1..].split('/').all(|part| {
            !part.is_empty()
                && part.len() <= 40
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphabetic() || matches!(c, b'-' | b'_'))
                && !part.to_ascii_lowercase().split(['-', '_']).any(|word| {
                    matches!(
                        word,
                        "api"
                            | "adminaction"
                            | "logout"
                            | "signout"
                            | "out"
                            | "delete"
                            | "remove"
                            | "destroy"
                            | "clear"
                            | "reset"
                            | "confirm"
                            | "activate"
                            | "callback"
                            | "oauth"
                            | "token"
                            | "download"
                            | "export"
                            | "payment"
                            | "pay"
                            | "unsubscribe"
                            | "execute"
                            | "send"
                            | "save"
                            | "submit"
                            | "revoke"
                            | "disable"
                            | "enable"
                            | "accept"
                            | "reject"
                            | "update"
                            | "new"
                            | "create"
                            | "edit"
                    )
                })
        })
}

pub(super) fn inspect(
    url: &str,
    api: Option<&str>,
    analysis: &PreparedQa,
    progress: &RunProgress,
    results: &mut Vec<Value>,
) -> Result<(), String> {
    let (_, port, path) = validate_loopback_http_url(url)?;
    if !page(&path) {
        return Err("Choose a static local page without a query for the crawl.".into());
    }
    let origin = url.split('/').take(3).collect::<Vec<_>>().join("/");
    let mut ports = vec![port];
    if let Some(api) = api {
        ports.push(validate_loopback_http_url(api)?.1);
    }
    let mut queue = VecDeque::from([path.clone()]);
    let mut known = BTreeSet::from([path]);
    let mut excluded = 0;
    let mut enqueue = |p: &str, queue: &mut VecDeque<String>| {
        if !page(p) {
            excluded += 1;
            return;
        }
        let normalized = if p == "/" { p } else { p.trim_end_matches('/') };
        if known.len() < 256 && known.insert(normalized.to_owned()) {
            queue.push_back(normalized.into());
        }
    };
    for route in &analysis.routes {
        enqueue(route, &mut queue);
    }
    let dir = crate::browser::resolve_browser_data_root()?.join(next_browser_run_id());
    let mut browser = OwnedBrowser::launch_private_web(&dir, &ports)?;
    let result: Result<(), String> = (|| {
        let until = Instant::now() + Duration::from_secs(45);
        let mut visited = 0;
        while visited < PAGE_LIMIT && !queue.is_empty() && Instant::now() < until {
            progress.check()?;
            let path = queue.pop_front().unwrap();
            visited += 1;
            progress.phase("Checking local routes and visible navigation links")?;
            let target = format!("{origin}{path}");
            let title = format!("Inspect page {path}");
            let Ok((status, _)) = probe_loopback_http("GET", &target, None, "crawl") else {
                results.push(case(
                    &title,
                    "inconclusive",
                    "No HTTP response was observed.",
                ));
                continue;
            };
            if !(200..300).contains(&status) {
                let mut check = case(
                    &title,
                    if status == 404 || status >= 500 {
                        "failed"
                    } else {
                        "inconclusive"
                    },
                    &format!("HTTP {status}. The page was not opened."),
                );
                check["kind"] = json!("http");
                results.push(check);
                continue;
            }
            if browser
                .navigate_loopback(&target, Duration::from_secs(6))
                .is_err()
            {
                results.push(case(
                    &title,
                    "inconclusive",
                    "The browser could not verify this local page.",
                ));
                continue;
            }
            let mut driver = UniversalDriver {
                cdp: browser.cdp_mut().map_err(|_| "Browser unavailable.")?,
                origin: format!("{origin}/"),
                progress,
                login: None,
                localdb: None,
                run_account: None,
                sqlite: None,
            };
            let script = format!(
                r#"(()=>{{
                if(location.origin!=={} || location.pathname.replace(/\/$/,'')!=={}.replace(/\/$/,'') || location.search || location.hash)return null;
                if(!document.body?.innerText.trim() && !document.querySelector('input,button'))return null;
                const links=[...document.querySelectorAll('a[href]')].filter(a=>a.origin===location.origin && !a.search && !a.hash && !a.hasAttribute('download') && a.getClientRects().length).slice(0,64).map(a=>a.pathname.slice(0,161));
                return {{links,forms:document.forms.length,buttons:document.querySelectorAll('button,[role=button]').length}};
            }})()"#,
                json!(origin),
                json!(path)
            );
            let mut snapshot = Value::Null;
            for _ in 0..8 {
                progress.check()?;
                thread::sleep(Duration::from_millis(150));
                snapshot = driver
                    .eval_raw(&script, Duration::from_secs(1))
                    .unwrap_or(Value::Null);
                if snapshot.is_object() {
                    break;
                }
            }
            let Some(links) = snapshot["links"].as_array() else {
                results.push(case(
                    &title,
                    "inconclusive",
                    "The page redirected or no rendered content was observed.",
                ));
                continue;
            };
            for link in links.iter().filter_map(Value::as_str) {
                enqueue(link, &mut queue);
            }
            let mut check = case(
                &title,
                "passed",
                &format!(
                    "HTTP {status} and rendered content. Found {} forms, {} buttons and {} local links.",
                    snapshot["forms"],
                    snapshot["buttons"],
                    links.len()
                ),
            );
            check["kind"] = json!("http");
            results.push(check);
        }
        Ok(())
    })();
    let _ = browser.close();
    result?;
    let note = format!(
        "{} pending paths and {excluded} excluded path candidates. No forms were submitted.",
        queue.len()
    );
    results.push(if queue.is_empty() {
        supporting_case("Page discovery", "passed", &note)
    } else {
        case("Page discovery", "inconclusive", &note)
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restricts_crawl_to_static_pages() {
        for p in ["/", "/staff/login", "/help/about-us/"] {
            assert!(page(p));
        }
        for p in [
            "//host/path",
            "/../other",
            "/api/login",
            "/items/123",
            "/logout",
            "/sign-out",
            "/reset-password",
            "/a?token=x",
            "/delete",
            "/a%2Fb",
            "/foo#new",
        ] {
            assert!(!page(p), "{p}");
        }
        assert!(requested("crawl this project"));
        assert!(!requested("do not crawl this project"));
    }
}
