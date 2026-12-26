use super::{
    OwnedBrowser, next_browser_run_id, remove_profile_dir_with_retry, resolve_browser_data_root,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    fs,
    time::{Duration, Instant},
};

const MAX_BUTTONS: usize = 64;
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Serialize)]
pub(crate) struct Button {
    pub name: String,
    pub disabled: bool,
}

#[derive(Serialize)]
pub(crate) struct ButtonSnapshot {
    pub buttons: Vec<Button>,
    pub total: usize,
    #[serde(skip)]
    pub png: Option<Vec<u8>>,
}

pub(crate) fn inspect_html(html: &str) -> Result<ButtonSnapshot, String> {
    let root = resolve_browser_data_root()?;
    fs::create_dir_all(&root).map_err(|err| err.to_string())?;
    let profile = root.join(next_browser_run_id());
    let deadline = Instant::now() + TIMEOUT;
    let mut browser = OwnedBrowser::launch(&profile, TIMEOUT).inspect_err(|_| {
        remove_profile_dir_with_retry(&profile);
    })?;
    let result = (|| {
        let cdp = browser.cdp_mut().map_err(|err| format!("{err:?}"))?;
        cdp.send_command("Network.enable", json!({}), deadline)?;
        cdp.send_command("Network.setBlockedURLs", json!({"urls": ["*"]}), deadline)?;
        cdp.send_command(
            "Emulation.setScriptExecutionDisabled",
            json!({"value": true}),
            deadline,
        )?;
        let tree = cdp.send_command("Page.getFrameTree", json!({}), deadline)?;
        let frame = tree
            .pointer("/frameTree/frame")
            .ok_or("No browser frame for HTML snapshot.")?;
        if frame["url"].as_str() != Some("about:blank") {
            return Err("The snapshot browser did not open a blank page.".into());
        }
        let frame_id = frame["id"].as_str().ok_or("No browser frame ID.")?;
        // The document is supplied over CDP. Its scripts and external resources may not run.
        let html = format!(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; form-action 'none'; base-uri 'none'\">{html}"
        );
        cdp.send_command(
            "Page.setDocumentContent",
            json!({"frameId": frame_id, "html": html}),
            deadline,
        )?;
        let ax = cdp.send_command(
            "Accessibility.getFullAXTree",
            json!({"frameId": frame_id}),
            deadline,
        )?;
        let mut snapshot = buttons_from_ax(&ax)?;
        snapshot.png = cdp
            .send_command(
                "Page.captureScreenshot",
                json!({
                    "format":"png", "captureBeyondViewport": false, "fromSurface": true
                }),
                deadline,
            )
            .ok()
            .and_then(|result| {
                let data = result["data"].as_str()?;
                if data.len() > 2_000_000 {
                    return None;
                }
                let bytes = STANDARD.decode(data).ok()?;
                bytes.starts_with(b"\x89PNG\r\n\x1a\n").then_some(bytes)
            });
        Ok(snapshot)
    })();
    if !browser.close().is_complete() {
        return Err("The snapshot browser did not close cleanly.".into());
    }
    result
}

fn buttons_from_ax(tree: &Value) -> Result<ButtonSnapshot, String> {
    let nodes = tree
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or("No accessibility tree was returned.")?;
    let buttons = nodes.iter().filter(|node| {
        node["ignored"].as_bool() == Some(false)
            && node
                .pointer("/role/value")
                .and_then(Value::as_str)
                .is_some_and(|role| matches!(role, "button" | "toggleButton"))
    });
    let total = buttons.clone().count();
    let buttons = buttons
        .take(MAX_BUTTONS)
        .map(|node| {
            let name = node
                .pointer("/name/value")
                .and_then(Value::as_str)
                .unwrap_or("");
            let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
            let name = crate::ai::scrub_secret(&name, None)
                .chars()
                .take(128)
                .collect();
            let disabled = node["properties"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|item| {
                    item["name"] == "disabled"
                        && item.pointer("/value/value").and_then(Value::as_bool) == Some(true)
                });
            Button { name, disabled }
        })
        .collect();
    Ok(ButtonSnapshot {
        buttons,
        total,
        png: None,
    })
}

#[cfg(test)]
#[test]
#[ignore = "requires installed Chrome and an isolated interactive Windows process session"]
fn inspect_returned_html_reports_live_chrome_button_names() {
    let result = inspect_html(
        "<button>Save</button><button disabled>Cancel</button><button></button><button hidden>Hidden</button><script>document.write('<button>Injected</button>')</script>",
    ).unwrap();
    assert_eq!(result.total, 3);
    assert_eq!(result.buttons[0].name, "Save");
    assert_eq!(result.buttons[1].name, "Cancel");
    assert!(result.buttons[1].disabled);
    assert!(result.buttons[2].name.is_empty());
}
