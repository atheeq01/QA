use crate::dynamic_runner::ScenarioDriver;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const INVENTORY: &str = r#"
const normalize = text => String(text || '').replace(/\s+/g, ' ').trim();
const visible = el => el.getClientRects().length > 0 && getComputedStyle(el).visibility === 'visible' && !el.closest('[inert],[aria-hidden=true]');
const fieldLabel = el => {
    if (!/^(INPUT|SELECT|TEXTAREA)$/.test(el.tagName)) return '';
    const prev = el.previousElementSibling?.tagName === 'LABEL' ? el.previousElementSibling.innerText.trim() : '';
    if (prev) return prev;
    const parent = el.parentElement;
    if (parent) {
        if (parent.previousElementSibling?.tagName === 'LABEL') {
            const pPrev = parent.previousElementSibling.innerText.trim();
            if (pPrev) return pPrev;
        }
        const ctrlSel = 'input:not([type=hidden]), select, textarea';
        if (parent.querySelectorAll(ctrlSel).length === 1) {
            const pLbl = parent.querySelector('label')?.innerText.trim() || '';
            if (pLbl) return pLbl;
        } else if (parent.parentElement && parent.parentElement.querySelectorAll(ctrlSel).length === 1) {
            const gpLbl = parent.parentElement.querySelector('label')?.innerText.trim() || '';
            if (gpLbl) return gpLbl;
        }
    }
    if (el.tagName === 'SELECT' && el.options?.length > 0) {
        return (el.options[0]?.textContent || '').trim();
    }
    return '';
};
const name = el => normalize(
    (el.getAttribute('aria-labelledby') || '').split(/\s+/).filter(Boolean)
        .map(id => document.getElementById(id)?.textContent || '').join(' ').trim()
    || el.getAttribute('aria-label') || [...(el.labels || [])].map(label => label.innerText).join(' ')
    || el.closest('label')?.innerText || fieldLabel(el)
    || el.placeholder || el.innerText || el.alt || el.title || el.name || el.id);
const controls = () => [...document.querySelectorAll('a[href],button,input:not([type=hidden]),textarea,select,summary,[role=button],[role=tab],[role=menuitem],[role=switch],[role=checkbox],[role=radio],[role=combobox],[role=option]')].filter(visible);
const fixedIdentity = el => JSON.stringify([el.tagName, el.getAttribute('role'), el.id, el.getAttribute('name'), el.getAttribute('href'), el.closest('form')?.id, el.matches('[role=combobox],[aria-haspopup=listbox]') ? el.getAttribute('aria-label') : null]);
const key = el => JSON.stringify([el.tagName, el.getAttribute('role'), name(el), el.id, el.getAttribute('name'), el.getAttribute('href'), el.getAttribute('type')]);
const actionable = el => !el.matches(':disabled') && !el.closest('[aria-disabled=true]');
// A modal listbox can hide the trigger from the accessibility tree while open.
const comboStates = () => [...document.querySelectorAll('[role=combobox],[aria-haspopup=listbox]')]
    .filter(el=>el.getClientRects().length && getComputedStyle(el).visibility!=='hidden')
    .slice(0,20).map(el=>{
        const popup=document.getElementById(el.getAttribute('aria-controls') || '');
        const options=popup && visible(popup) ? [...popup.querySelectorAll('[role=option]')].filter(visible) : [];
        return {identity:fixedIdentity(el),name:name(el).slice(0,120),expanded:el.getAttribute('aria-expanded'),
            display:el.matches('button,[role=button]') ? normalize(el.innerText).slice(0,120) : null,
            choices:options.slice(0,20).map(opt=>name(opt).slice(0,100))};
    });
const path = () => location.pathname + (location.hash.startsWith('#/') ? location.hash.split('?')[0] : '');
const scene = () => JSON.stringify([location.href, performance.timeOrigin, scrollX, scrollY, innerWidth, innerHeight, visualViewport?.scale, visualViewport?.offsetLeft, visualViewport?.offsetTop]);
"#;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    reason: String,
    action: Action,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Click {
        target: Option<usize>,
        region: Option<usize>,
        expect: Expected,
    },
    Fill {
        target: usize,
        value: String,
        expect: Expected,
    },
    Scroll {
        direction: Direction,
    },
    Search {
        query: String,
    },
    Wait {},
    Image {},
    Finish {},
    Inconclusive {},
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Direction {
    Up,
    Down,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Expected {
    kind: Predicate,
    value: String,
    target: Option<usize>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Predicate {
    Route,
    Text,
    Absent,
    Control,
    State,
    Value,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Region {
    text: String,
    #[serde(rename = "box")]
    bounds: Bounds,
    confidence: f64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Bounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Region {
    fn valid(&self) -> bool {
        let Bounds {
            x,
            y,
            width,
            height,
        } = self.bounds;
        !self.text.trim().is_empty()
            && self.text.len() <= 160
            && (0.75..=1.0).contains(&self.confidence)
            && x.is_finite()
            && y.is_finite()
            && width.is_finite()
            && height.is_finite()
            && x >= 0.0
            && y >= 0.0
            && width > 0.0
            && height > 0.0
            && x + width <= 1.0
            && y + height <= 1.0
    }
}

struct ImageEvidence {
    scene: String,
    file: PathBuf,
    regions: Vec<Region>,
}

fn limit(key: &str, default: usize, maximum: usize) -> usize {
    std::env::var(key)
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(default)
        .clamp(1, maximum)
}

pub(super) fn turn_limit() -> usize {
    limit("QA_WEB_AGENT_TURNS", 36, 60)
}

fn eval(driver: &mut dyn ScenarioDriver, code: &str, data: &Value) -> Result<Value, String> {
    let expression = format!(
        r#"(() => {{
        const _norm = u => {{ const p = new URL(u); return p.protocol + '//' + (p.hostname === 'localhost' ? '127.0.0.1' : p.hostname) + ':' + p.port; }};
        if (_norm(location.origin) !== _norm({})) return null;
        const data = {};
        {INVENTORY}
        {code}
    }})()"#,
        json!(driver.origin()),
        data
    );
    let value = driver.eval_raw(&expression, Duration::from_secs(3))?;
    if value.is_null() {
        return Err("The approved browser origin is no longer active.".into());
    }
    Ok(value)
}

fn observe(driver: &mut dyn ScenarioDriver, query: &str) -> Result<Value, String> {
    eval(
        driver,
        r#"
        const all = controls().filter(el => !data || name(el).toLowerCase().includes(data));
        // Keep candidates local. Only newly visible messages after a same-page
        // action can enter the next observation, after credential filtering.
        const scopes = [...document.forms].filter(visible).map(form=>form.parentElement || form);
        const inputs = [...document.querySelectorAll('input,textarea')].map(el=>el.value).filter(Boolean);
        const candidates = [...document.querySelectorAll('[role=alert],[role=status],[aria-live],[aria-errormessage]')]
            .map(el=>document.getElementById(el.getAttribute('aria-errormessage')) || el);
        for (const scope of scopes) {
            for (const el of scope.querySelectorAll('p,span,div,small,output')) {
                if (!el.childElementCount && !el.closest('button,a,label,select,[contenteditable]')) candidates.push(el);
            }
        }
        const localMessages = [...new Set(candidates.filter(visible)
            .map(el=>normalize(el.innerText)).filter(line=>line && line.length<=200 &&
                !inputs.some(value=>line.includes(normalize(value)))))].slice(0,60);
        return {scene:scene(), path:path(), title:document.title, localMessages, combos:comboStates(),
            visibleTextMatch:data ? normalize(document.body?.innerText).toLowerCase().includes(normalize(data)) : null,
            protectedInputFilled:!![...document.querySelectorAll('input[type=password],input[autocomplete*=password],input[autocomplete=one-time-code]')].some(el=>el.value),
            headings:[...document.querySelectorAll('h1,h2,h3,[role=heading]')].filter(visible).slice(0,12)
                .map(el => normalize(el.innerText).slice(0,160)),
            omitted:Math.max(0, all.length - 60),
            controls:all.slice(0,60).map((el,i)=>({id:i+1,name:name(el).slice(0,160),key:key(el),identity:fixedIdentity(el),tag:el.tagName,
                role:el.getAttribute('role'),type:el.getAttribute('type'),
                placeholder:el.getAttribute('placeholder'),
                filled:!!el.value,invalid:el.validity?.valid===false || el.getAttribute('aria-invalid')==='true',enabled:actionable(el),
                href:el instanceof HTMLAnchorElement && el.origin===location.origin ? el.pathname + el.hash.split('?')[0] : null,
                expanded:el.getAttribute('aria-expanded'),selected:el.getAttribute('aria-selected'),
                pressed:el.getAttribute('aria-pressed'),checked:el.getAttribute('aria-checked') || (el.matches('input[type=checkbox],input[type=radio]') ? String(el.checked) : null),
                readonly:!!el.readOnly,
                options:el instanceof HTMLSelectElement ? [...el.options].slice(0,20).map(o=>({value:o.value,label:normalize(o.text)})) : null,
                required:!!el.required}))};
    "#,
        &json!(query.to_lowercase()),
    )
}

fn changed_messages(
    before: &Value,
    after: &Value,
    accounts: &std::collections::HashMap<String, (String, bool)>,
) -> Vec<String> {
    if before["scene"] != after["scene"] || before["path"] != after["path"] {
        return Vec::new();
    }
    let Some(previous) = before["localMessages"].as_array() else {
        return Vec::new();
    };
    after["localMessages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|line| !previous.contains(line))
        .filter_map(Value::as_str)
        .filter(|line| {
            !line.contains('@') && !accounts.values().any(|(secret, _)| line.contains(secret))
        })
        .take(3)
        .map(|line| bounded_scrubbed(&disallow_page_secrets(line), 240))
        .collect()
}

fn model_observation(snapshot: &Value) -> Value {
    let mut observation = snapshot.clone();
    if let Some(fields) = observation.as_object_mut() {
        fields.remove("scene");
        fields.remove("localMessages");
    }
    if let Some(combos) = observation["combos"].as_array_mut() {
        for combo in combos {
            if let Some(fields) = combo.as_object_mut() {
                fields.remove("identity");
            }
        }
    }
    if let Some(controls) = observation["controls"].as_array_mut() {
        for control in controls {
            if let Some(fields) = control.as_object_mut() {
                fields.remove("key");
                fields.remove("identity");
                fields.retain(|_, v| !v.is_null());
            }
        }
    }
    observation
}

fn unique_key(snapshot: &Value, id: usize) -> Result<String, String> {
    snapshot["controls"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|item| item["id"] == id && item["enabled"] == true)
        .and_then(|item| item["key"].as_str())
        .map(str::to_owned)
        .ok_or_else(|| "The target is absent or disabled in the current observation.".into())
}

fn expected_key(snapshot: &Value, expected: &Expected) -> Result<Option<String>, String> {
    let Some(id) = expected.target else {
        return Ok(None);
    };
    if !matches!(expected.kind, Predicate::State) {
        return unique_key(snapshot, id).map(Some);
    }
    snapshot["controls"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|item| item["id"] == id)
        .and_then(|item| item["identity"].as_str())
        .map(|value| Some(value.to_owned()))
        .ok_or_else(|| "The state assertion target is absent.".into())
}

fn condition(
    driver: &mut dyn ScenarioDriver,
    expected: &Expected,
    target: Option<&str>,
) -> Result<bool, String> {
    check_condition(driver, expected, target, false)
}

fn check_condition(
    driver: &mut dyn ScenarioDriver,
    expected: &Expected,
    target: Option<&str>,
    protected_fill: bool,
) -> Result<bool, String> {
    if expected.value.trim().is_empty() || expected.value.len() > 300 {
        return Err("The expected outcome is empty or oversized.".into());
    }
    if matches!(expected.kind, Predicate::Value | Predicate::State) && target.is_none() {
        return Err("A value or state check requires an observed control.".into());
    }
    if matches!(expected.kind, Predicate::State)
        && !expected
            .value
            .split_once('=')
            .is_some_and(|(name, value)| match name {
                "type" => {
                    !value.is_empty()
                        && value
                            .bytes()
                            .all(|byte| byte.is_ascii_lowercase() || byte == b'-')
                }
                "expanded" | "selected" | "pressed" | "checked" => {
                    matches!(value, "true" | "false" | "mixed")
                }
                _ => false,
            })
    {
        return Err("The requested control state is unsupported.".into());
    }
    let actual = eval(
        driver,
        r#"
        const expected = data.expected;
        if (expected.kind === 'route') return path() === expected.value;
        if (expected.kind === 'control') return controls().some(el => name(el)===expected.value);
        if (expected.kind === 'state') {
            const [attribute, expectedValue] = expected.value.split('=');
            const el = controls().filter(el => fixedIdentity(el)===data.target);
            if (!el.length && attribute==='expanded') {
                const combos = comboStates().filter(c=>c.identity===data.target);
                return combos.length===1 && combos[0].expanded===expectedValue;
            }
            if (el.length!==1) return false;
            if (attribute==='type') return el[0].getAttribute('type')===expectedValue;
            if (!['expanded','selected','pressed','checked'].includes(attribute)) return false;
            return (el[0].getAttribute('aria-' + attribute) ?? (attribute==='checked' && el[0].matches('input[type=checkbox],input[type=radio]') ? String(el[0].checked) : null)) === expectedValue;
        }
        if (expected.kind === 'value') {
            const fields = controls().filter(el => key(el)===data.target
                && !el.matches('input[autocomplete=one-time-code]')
                && (data.protectedFill || !el.matches('input[type=password],input[autocomplete*=password]')));
            if (fields.length!==1) return false;
            const f = fields[0];
            if (f instanceof HTMLSelectElement) {
                return f.value===expected.value || normalize(f.selectedOptions[0]?.text || '')===normalize(expected.value);
            }
            return f.value===expected.value;
        }
        const found = [...document.querySelectorAll('body *')].some(el =>
            !['SCRIPT','STYLE','INPUT','TEXTAREA','SELECT'].includes(el.tagName) &&
            visible(el) && normalize(el.innerText).replace(/\s*\*+$/, '').toLowerCase() === normalize(expected.value).toLowerCase());
        return expected.kind === 'absent' ? !found : found;
    "#,
        &json!({"expected":expected,"target":target,"protectedFill":protected_fill}),
    )?;
    Ok(actual == true)
}

fn screenshot(driver: &mut dyn ScenarioDriver, dir: &Path, stem: &str) -> Result<PathBuf, String> {
    if eval(
        driver,
        "return ![...document.querySelectorAll('input[type=password],input[autocomplete*=password],input[autocomplete=one-time-code]')].some(e=>!!e.value);",
        &Value::Null,
    )? != true
    {
        return Err("Screenshot withheld because a protected input is filled.".into());
    }
    let mut paths = Vec::new();
    driver.capture_png(dir, stem, &mut paths)?;
    paths
        .pop()
        .ok_or_else(|| "The browser returned no screenshot artifact.".into())
}

fn hit_point(
    driver: &mut dyn ScenarioDriver,
    snapshot: &Value,
    key: Option<&str>,
    sample: Option<(&str, f64, f64)>,
    allow_writes: bool,
) -> Result<Value, String> {
    let point = eval(
        driver,
        r#"
        if (scene() !== data.scene) return {error:'The viewport changed since observation.'};
        let el, x, y;
        if (data.sample) {
            if (visualViewport && (visualViewport.scale!==1 || visualViewport.offsetLeft!==0 || visualViewport.offsetTop!==0))
                return {error:'The screenshot viewport cannot be mapped exactly.'};
            const [text, nx, ny] = data.sample;
            x=nx*innerWidth; y=ny*innerHeight;
            const hit = document.elementFromPoint(x,y);
            const matches=controls().filter(item=>name(item).toLowerCase()===normalize(text).toLowerCase());
            if (matches.length!==1 || !hit || !matches[0].contains(hit))
                return {error:'The image text and hit point did not match one live control.'};
            el=matches[0];
        } else {
            const matches=controls().filter(item=>key(item)===data.key);
            if (matches.length!==1) return {error:'The current page does not contain a unique target.'};
            el=matches[0];
            el.scrollIntoView({block:'center',behavior:'instant'});
            let rect=el.getBoundingClientRect();
            const isCheckOrRadio = el.matches('input[type=checkbox],input[type=radio]');
            if (isCheckOrRadio && (rect.width < 2 || rect.height < 2)) {
                const lbl = el.labels?.[0] || el.closest('label');
                if (lbl && visible(lbl)) {
                    lbl.scrollIntoView({block:'center',behavior:'instant'});
                    rect = lbl.getBoundingClientRect();
                }
            }
            x=rect.x+rect.width/2; y=rect.y+rect.height/2;
            const hit=document.elementFromPoint(x,y);
            const labelOk = isCheckOrRadio && hit && ((el.labels && [...el.labels].some(l => l.contains(hit))) || (hit.closest('label') && hit.closest('label').contains(el)));
            if (!hit || (!el.contains(hit) && !hit.contains(el) && !labelOk)) return {error:'The control is obstructed.'};
        }
        if (!actionable(el)) return {error:'The control is disabled.'};
        if (el instanceof HTMLAnchorElement && (el.origin!==location.origin || (el.target && el.target!=='_self') || el.hasAttribute('download')))
            return {error:'The link leaves the approved browser target.'};
        if (!data.writes && (el.matches('input') || ((el.form || el.closest('form')) && !el.matches('button[type=button]'))))
            return {error:'The form interaction requires write permission.'};
        if (el.matches('input:not([type=submit]):not([type=button]):not([type=checkbox]):not([type=radio]):not([readonly]),textarea,select')) return {error:'Use a typed input action for fields.'};
        return {x,y,identity:el.id || el.getAttribute('name') ? fixedIdentity(el) : key(el),state:el.getAttribute('aria-pressed') ?? el.getAttribute('aria-expanded') ?? el.getAttribute('aria-selected'),name:name(el),repeatable:el.matches('a[href],summary,[role=tab],button[type=button][aria-pressed],button[type=button][aria-expanded]')};
    "#,
        &json!({"scene":snapshot["scene"],"key":key,"sample":sample,"writes":allow_writes}),
    )?;
    if let Some(error) = point["error"].as_str() {
        return Err(error.into());
    }
    Ok(point)
}

fn disallow_page_secrets(value: &str) -> String {
    crate::run_progress::public_message(value)
}

pub(super) struct RunContext<'a> {
    pub brief: &'a str,
    pub history: &'a str,
    pub requirements: &'a str,
}

fn bounded_scrubbed(raw: &str, max_bytes: usize) -> String {
    let scrubbed = crate::ai::scrub_secret(raw.trim(), None);
    let end = scrubbed.floor_char_boundary(max_bytes);
    scrubbed[..end].to_owned()
}

#[allow(clippy::too_many_arguments)]
fn build_turn_prompt(
    goal: &str,
    allow_writes: bool,
    snapshot: &Value,
    regions: Option<&Vec<Region>>,
    evidence: &[Value],
    trace: &[Value],
    ctx: &RunContext<'_>,
    progress: &crate::run_progress::RunProgress,
) -> String {
    let mut page = model_observation(snapshot);
    let mut prompt = format!(
        "Objective: {}\nWrites authorized: {allow_writes}\nLive page: {}\nVisual regions by zero-based index: {}\nVerified evidence: {}\nRecent trace: {}",
        goal,
        page,
        json!(regions),
        json!(&evidence[evidence.len().saturating_sub(12)..]),
        json!(trace.iter().rev().take(5).collect::<Vec<_>>())
    );
    if crate::workspace::qa_context_allowed(progress, "conversation")
        && !ctx.history.trim().is_empty()
    {
        prompt.push_str("\nConversation history:\n");
        prompt.push_str(&bounded_scrubbed(ctx.history, 1600));
    }
    if crate::workspace::qa_context_allowed(progress, "qa_source")
        && !ctx.requirements.trim().is_empty()
    {
        prompt.push_str("\nBusiness requirements:\n");
        prompt.push_str(&bounded_scrubbed(ctx.requirements, 2000));
    }
    if crate::workspace::qa_context_allowed(progress, "qa_source") && !ctx.brief.is_empty() {
        prompt.push_str("\nProject evidence:\n");
        prompt.push_str(&ctx.brief[..ctx.brief.floor_char_boundary(2600)]);
    }
    // Leave room for role tokens in the workspace provider's 16 KB request.
    // Drop old context first. Keep complete controls and their original IDs.
    if prompt.len() > 14_000 {
        let mut recent = &evidence[evidence.len().saturating_sub(6)..];
        loop {
            prompt = format!(
                "Objective: {goal}\nWrites authorized: {allow_writes}\nLive page: {page}\nVerified evidence: {}\nLast step: {}\nContext shortened. Search for omitted controls.",
                json!(recent),
                json!(trace.last())
            );
            if prompt.len() <= 14_000 {
                break;
            }
            if let Some(controls) = page["controls"].as_array_mut()
                && controls.len() > 1
            {
                let dropped = controls.len().div_ceil(3);
                controls.truncate(controls.len() - dropped);
                page["omitted"] = json!(page["omitted"].as_u64().unwrap_or(0) + dropped as u64);
            } else if !recent.is_empty() {
                recent = &recent[1..];
            } else {
                break;
            }
        }
    }
    if !prompt.contains("\nProject evidence:")
        && !ctx.brief.is_empty()
        && crate::workspace::qa_context_allowed(progress, "qa_source")
    {
        prompt.push_str("\nProject evidence (partial):\n");
        prompt.push_str(&bounded_scrubbed(ctx.brief, 480));
    }
    prompt
}

fn inspect_visual(
    driver: &mut dyn ScenarioDriver,
    directory: &Path,
    turn: usize,
    snapshot: &Value,
    role_placeholders: &std::collections::HashMap<String, (String, bool)>,
    evidence: &mut Vec<Value>,
    artifacts: &mut Vec<PathBuf>,
) -> Result<ImageEvidence, String> {
    let file = screenshot(driver, directory, &format!("visual-{turn}"))?;
    artifacts.push(file.clone());
    let raw = crate::workspace::read_qa_image_regions(&file, driver.progress())?;
    let mut regions: Vec<Region> =
        serde_json::from_str(crate::workspace::extract_json_payload(&raw))
            .map_err(|_| "The vision model did not return valid text regions.")?;
    regions.retain(Region::valid);
    regions.truncate(20);
    if regions.is_empty() {
        return Err("No trustworthy regions were extracted.".into());
    }
    // Vision proposes text. Only the live DOM can corroborate it.
    let texts: Vec<_> = regions.iter().map(|region| &region.text).collect();
    let matches = eval(
        driver,
        r#"
                        if (scene() !== data.scene) return [];
                        const lines = new Set(document.body.innerText.split(/\r?\n/).map(normalize));
                        return data.texts.map(text => lines.has(normalize(text)));
                        "#,
        &json!({"texts":texts,"scene":snapshot["scene"]}),
    )?;
    let confirmed: Vec<_> = texts
        .iter()
        .enumerate()
        .filter(|(index, text)| {
            matches[*index] == true
                && !text.contains('@')
                && !role_placeholders
                    .values()
                    .any(|(secret, _)| text.contains(secret))
        })
        .map(|(_, text)| disallow_page_secrets(text))
        .collect();
    if !confirmed.is_empty() {
        evidence.push(json!({"turn":turn,"action":"read","path":snapshot["path"],
                            "visible_lines_confirmed_by_dom":confirmed}));
    }
    let region_file = directory.join(format!("visual-{turn}.json"));
    fs::write(
        &region_file,
        serde_json::to_vec_pretty(&regions).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    artifacts.push(region_file);
    Ok(ImageEvidence {
        scene: snapshot["scene"].as_str().unwrap_or_default().into(),
        file,
        regions,
    })
}

fn combo_changes(before: &Value, after: &Value) -> Vec<Value> {
    let Some(old) = before["combos"].as_array() else {
        return vec![];
    };
    let Some(new) = after["combos"].as_array() else {
        return vec![];
    };
    if before["path"] != after["path"] {
        return vec![];
    }
    let mut changes = Vec::new();
    for item in old {
        let same = |v: &&Value| v["identity"] == item["identity"];
        if old.iter().filter(same).count() != 1 {
            continue;
        }
        let mut matches = new.iter().filter(same);
        let Some(next) = matches.next() else { continue };
        if matches.next().is_some()
            || (item["expanded"] == next["expanded"] && item["display"] == next["display"])
        {
            continue;
        }
        changes.push(json!({"control":item["name"],"expanded_before":item["expanded"],"expanded_after":next["expanded"],
            "display_before":item["display"],"display_after":next["display"],"visible_choices":next["choices"]}));
    }
    changes
}

pub(super) fn run(
    driver: &mut dyn ScenarioDriver,
    goal: &str,
    ctx: RunContext<'_>,
    allow_writes: bool,
    directory: &Path,
    results: &mut Vec<Value>,
    artifacts: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let turns = turn_limit();
    let allowed_failures = limit("QA_WEB_AGENT_RETRIES", 6, 12);
    let mut failures = 0;
    let mut review_recovery_used = false;
    let mut dispatched = HashSet::new();
    let mut uncertain_clicks = Vec::new();
    let mut fill_epoch: usize = 0;
    let mut evidence = Vec::<Value>::new();
    let mut trace = Vec::<Value>::new();
    let mut query = String::new();
    let mut temporal = std::collections::BTreeMap::<String, String>::new();
    let mut last_search = None;
    let mut visual = None::<ImageEvidence>;
    let mut auto_scans = 0;
    let mut verdict = "inconclusive";
    let mut detail = "The browser action budget was exhausted.".to_owned();
    let synthetic_password = format!("QaForge#{}!Test", std::process::id());
    let mut role_placeholders: std::collections::HashMap<String, (String, bool)> =
        std::collections::HashMap::new();
    role_placeholders.insert("{{synthetic_password}}".into(), (synthetic_password, true));
    let epoch_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let unique_email = format!(
        "qa_{}_{}@example.test",
        epoch_ms % 1_000_000,
        std::process::id()
    );
    role_placeholders.insert("{{synthetic_email}}".into(), (unique_email, false));
    let mut role_hint_lines = Vec::new();
    let role_accounts = driver.progress().clone_test_accounts();
    for acc in &role_accounts {
        let slug: String = acc
            .role
            .trim()
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let slug = slug.trim_matches('_');
        let slug = if slug.is_empty() { "user" } else { slug };
        let email_ph = format!("{{{{{slug}_email}}}}");
        let user_ph = format!("{{{{{slug}_username}}}}");
        let pass_ph = format!("{{{{{slug}_password}}}}");
        if role_placeholders.contains_key(&email_ph) {
            return Err("Configured account roles must have distinct names and cannot use the reserved synthetic role.".into());
        }
        role_placeholders.insert(email_ph.clone(), (acc.username.clone(), false));
        role_placeholders.insert(user_ph, (acc.username.clone(), false));
        role_placeholders.insert(pass_ph.clone(), (acc.password.clone(), true));
        if role_accounts.len() == 1 {
            role_placeholders.insert("{{test_email}}".into(), (acc.username.clone(), false));
            role_placeholders.insert("{{test_username}}".into(), (acc.username.clone(), false));
            role_placeholders.insert("{{test_password}}".into(), (acc.password.clone(), true));
        }
        role_hint_lines.push(format!("{}: {email_ph} / {pass_ph}", acc.role.trim()));
    }
    let mut before_action: Option<Value> = None;
    for turn in 1..=turns {
        if let Err(error) = driver.progress().check() {
            detail = error;
            break;
        }
        driver
            .progress()
            .phase("Inspecting live DOM controls and form state")?;
        let mut snapshot = match observe(driver, &query) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                detail = disallow_page_secrets(&error);
                trace.push(json!({"turn": turn, "action": "observe", "status": "unverified", "detail": detail}));
                break;
            }
        };
        if let Some(previous) = before_action.take() {
            snapshot["feedback"] =
                json!(changed_messages(&previous, &snapshot, &role_placeholders));
        }
        if let Some(result) = last_search.take() {
            snapshot["lastSearch"] = result;
        }
        query.clear();
        let regions = visual
            .as_ref()
            .filter(|image| snapshot["scene"] == image.scene)
            .map(|image| &image.regions);
        let mut prompt = build_turn_prompt(
            goal,
            allow_writes,
            &snapshot,
            regions,
            &evidence,
            &trace,
            &ctx,
            driver.progress(),
        );
        if !role_hint_lines.is_empty() {
            prompt.push_str("\nConfigured test account placeholders (use these exact placeholders in fill/expect; host substitutes locally): ");
            prompt.push_str(&role_hint_lines.join(", "));
        }
        if !crate::workspace::qa_context_allowed(driver.progress(), "qa_runtime") {
            detail = "The provider needs permission to receive a live browser observation.".into();
            break;
        }
        let response = crate::workspace::gemini_qa_request(
            &prompt,
            include_str!("../../prompts/agent/browser_react.md"),
            "Choosing one browser action from fresh observations",
            driver.progress(),
        );
        let raw = match response {
            Ok((_, raw)) => raw,
            Err(error) => {
                detail = disallow_page_secrets(&error);
                trace.push(
                    json!({"turn":turn,"action":"provider","status":"unavailable","detail":detail}),
                );
                break;
            }
        };
        let decision =
            serde_json::from_str::<Decision>(crate::workspace::extract_json_payload(&raw))
                .map_err(|_| "The model returned an invalid one-action plan.".to_owned());
        let mut attempted = "decode";
        let step = (|| -> Result<&str, String> {
            let Decision { reason, action } = decision?;
            detail = disallow_page_secrets(&reason);
            let limit = if matches!(action, Action::Inconclusive {}) {
                900
            } else {
                300
            };
            if detail.chars().count() > limit {
                detail = detail.chars().take(limit - 1).collect();
                detail.push('…');
            }
            attempted = match &action {
                Action::Click { .. } => "click",
                Action::Fill { .. } => "fill",
                Action::Scroll { .. } => "scroll",
                Action::Search { .. } => "search",
                Action::Wait {} => "wait",
                Action::Image {} => "image",
                Action::Finish {} => "finish",
                Action::Inconclusive {} => "inconclusive",
            };
            match action {
                Action::Inconclusive {} => return Ok("stop"),
                Action::Finish {} => {
                    if !evidence
                        .iter()
                        .any(|item| item["observed_after_action"] == true)
                    {
                        return Err("Finish requires independent verified evidence.".into());
                    }
                    let result = review_coverage(driver, goal, &evidence, &uncertain_clicks)?;
                    detail = result.reason;
                    if result.covered {
                        verdict = "passed";
                    } else if !review_recovery_used && turn < turns {
                        review_recovery_used = true;
                        return Err(format!(
                            "Coverage missing. Gather read-only evidence without repeating writes. {detail}"
                        ));
                    }
                    return Ok("stop");
                }
                Action::Search { query: sought } => {
                    let sought = sought.trim();
                    if sought.is_empty() || sought.len() > 120 || sought.contains("{{") {
                        return Err(
                            "Search requires a short visible phrase without account placeholders."
                                .into(),
                        );
                    }
                    let matched = eval(
                        driver,
                        include_str!("record_search.js"),
                        &json!({"scene":snapshot["scene"],"query":sought,
                            "values":temporal.values().collect::<Vec<_>>()}),
                    )?;
                    if matched["stale"] == true {
                        return Err("Page changed before search. Observe again.".into());
                    }
                    if matched["found"] == true {
                        evidence.push(json!({"turn":turn,"action":"search","path":snapshot["path"],
                            "visible_phrase":disallow_page_secrets(sought),
                            "matching_records":matched["records"],"truncated":matched["truncated"]}));
                    }
                    if matched["controlMatch"] == true {
                        query = sought.into();
                    }
                    last_search = Some(matched);
                }
                Action::Scroll { direction } => {
                    eval(
                        driver,
                        "if(scene()!==data.scene)return false; scrollBy(0,innerHeight*data.direction*0.7);return true;",
                        &json!({"scene":snapshot["scene"],"direction":match direction { Direction::Up => -1, Direction::Down => 1 }}),
                    )?;
                }
                Action::Wait {} => {
                    thread::sleep(Duration::from_millis(400));
                    query.clear();
                }
                Action::Image {} => {
                    visual = Some(inspect_visual(
                        driver,
                        directory,
                        turn,
                        &snapshot,
                        &role_placeholders,
                        &mut evidence,
                        artifacts,
                    )?);
                }
                Action::Click {
                    target,
                    region,
                    expect,
                } => {
                    if review_recovery_used {
                        return Err(
                            "Only read-only observations are allowed after coverage review.".into(),
                        );
                    }
                    let key = target.map(|id| unique_key(&snapshot, id)).transpose()?;
                    if key.is_some() == region.is_some() {
                        return Err("Select exactly one control or image region.".into());
                    }
                    let expected_key = expected_key(&snapshot, &expect)?;
                    if condition(driver, &expect, expected_key.as_deref())? {
                        return Err(
                            "The expected outcome was already present before the action.".into(),
                        );
                    }
                    let sample = if let Some(index) = region {
                        let image = visual
                            .as_ref()
                            .filter(|image| snapshot["scene"] == image.scene)
                            .ok_or("The image is stale.")?;
                        let selected = image.regions.get(index).ok_or("Unknown image region.")?;
                        let fresh =
                            screenshot(driver, directory, &format!("visual-recheck-{turn}"))?;
                        let comparison = fs::read(&fresh);
                        let _ = fs::remove_file(&fresh);
                        if comparison.map_err(|e| e.to_string())?
                            != fs::read(&image.file).map_err(|e| e.to_string())?
                        {
                            return Err("The image changed before the click.".into());
                        }
                        Some((
                            selected.text.as_str(),
                            selected.bounds.x + selected.bounds.width / 2.0,
                            selected.bounds.y + selected.bounds.height / 2.0,
                        ))
                    } else {
                        None
                    };
                    let point = hit_point(driver, &snapshot, key.as_deref(), sample, allow_writes)?;
                    driver.progress().check()?;
                    let (Some(x), Some(y), Some(identity)) = (
                        point["x"].as_f64(),
                        point["y"].as_f64(),
                        point["identity"].as_str(),
                    ) else {
                        return Err("The driver could not establish a current click target.".into());
                    };
                    let mut dispatch_key =
                        format!("{}:e{}:{identity}", snapshot["path"], fill_epoch);
                    if !allow_writes && point["repeatable"] == true {
                        dispatch_key.push_str(&format!(":{}", point["state"]));
                    }
                    if !dispatched.insert(dispatch_key) {
                        return Err("That control was already dispatched. Inspect the resulting state before another action.".into());
                    }
                    driver.click_point(x, y)?;
                    visual = None;
                    let verification = verify(driver, &expect, expected_key.as_deref(), false);
                    driver.progress().check()?;
                    let after = observe(driver, "")?;
                    let changes = combo_changes(&snapshot, &after);
                    let opened = changes.iter().any(|item| item["expanded_after"] == "true");
                    if !changes.is_empty() {
                        evidence.push(json!({"action":"control_change","turn":turn,"path":after["path"],
                            "clicked":point["name"],"changes":changes,"observed_after_action":true}));
                    }
                    if (opened || verification.is_err())
                        && auto_scans < 2
                        && after["protectedInputFilled"] == false
                        && crate::workspace::qa_context_allowed(driver.progress(), "qa_screenshot")
                    {
                        auto_scans += 1;
                        match inspect_visual(driver,directory,turn,&after,&role_placeholders,&mut evidence,artifacts) {
                            Ok(image) => {
                                trace.push(json!({"turn":turn,"action":"image","status":"observed","regions":image.regions.len()}));
                                visual = Some(image);
                            }
                            Err(error) => trace.push(json!({"turn":turn,"action":"image","status":"unavailable","detail":disallow_page_secrets(&error)})),
                        }
                    }
                    if let Err(error) = verification {
                        uncertain_clicks.push(
                            json!({"turn":turn,"target":point["name"],"path":snapshot["path"]}),
                        );
                        return Err(error);
                    }
                    if after["path"] != snapshot["path"] {
                        fill_epoch += 1;
                    }
                    let input = match region {
                        Some(index) => {
                            json!({"source":"validated_screenshot_text_region","index":index})
                        }
                        None => json!({"source":"unique_live_dom_control"}),
                    };
                    evidence.push(json!({"turn":turn,"action":"click","target":point["name"],"before":snapshot["path"],
                        "after":after["path"],"expected":expect,"input":input,"observed_after_action":true}));
                    query.clear();
                }
                Action::Fill {
                    target,
                    value,
                    mut expect,
                } => {
                    if review_recovery_used || !allow_writes || value.len() > 300 {
                        return Err(
                            "Field input requires write permission and a bounded value.".into()
                        );
                    }
                    let key = unique_key(&snapshot, target)?;
                    let expected_key = expected_key(&snapshot, &expect)?;
                    let (resolved_value, is_password_placeholder) = role_placeholders
                        .get(value.trim())
                        .map(|(v, is_pw)| (v.as_str(), *is_pw))
                        .unwrap_or((value.as_str(), false));
                    if value.trim().starts_with("{{") {
                        if !role_placeholders.contains_key(value.trim()) {
                            return Err("Unknown account placeholder. Use a configured role or synthetic account.".into());
                        }
                        resolve_fill_expectation(&mut expect, target, &value, resolved_value)?;
                    }
                    if check_condition(
                        driver,
                        &expect,
                        expected_key.as_deref(),
                        is_password_placeholder,
                    )? {
                        return Err("The expected value or state was already present.".into());
                    }
                    if !dispatched.insert(format!(
                        "{}:fill:{fill_epoch}:{key}:{value}",
                        snapshot["path"]
                    )) {
                        return Err("This field already received that exact input.".into());
                    }
                    let filled = eval(
                        driver,
                        r#"
                        if (scene() !== data.scene) return {error:'The viewport changed since observation.'};
                        const fields=controls().filter(el=>key(el)===data.key && actionable(el) && !el.readOnly
                            && !el.matches('input[type=file],input[autocomplete=one-time-code]')
                            && (data.allowPassword === el.matches('input[type=password],input[autocomplete*=password]'))
                            && (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement));
                        if(fields.length!==1) return {error:'The field was absent, ambiguous, stale or protected.'};
                        const el=fields[0];
                        el.scrollIntoView({block:'center',behavior:'instant'});
                        el.focus();
                        if (el instanceof HTMLSelectElement) {
                            const wanted = normalize(data.value);
                            const opt = [...el.options].find(o => o.value === data.value)
                                || [...el.options].find(o => normalize(o.text) === wanted)
                                || [...el.options].find(o => normalize(o.text).toLowerCase() === wanted.toLowerCase());
                            if (!opt) return {error:'No matching option in select dropdown.'};
                            const prev = el.value;
                            el.value = opt.value;
                            if (el._valueTracker) el._valueTracker.setValue(prev);
                            el.dispatchEvent(new Event('input',{bubbles:true}));
                            el.dispatchEvent(new Event('change',{bubbles:true}));
                            el.blur();
                            return {ok:true};
                        }
                        const proto=el instanceof HTMLInputElement ? HTMLInputElement.prototype : HTMLTextAreaElement.prototype;
                        const prev = el.value;
                        Object.getOwnPropertyDescriptor(proto,'value').set.call(el,data.value);
                        if (el._valueTracker) el._valueTracker.setValue(prev);
                        if (el instanceof HTMLInputElement && ['date','time','datetime-local'].includes(el.type) && data.value && !el.value) {
                            return {error:'Invalid date/time format. Use YYYY-MM-DD for date, HH:MM for time, or YYYY-MM-DDTHH:MM for datetime-local.'};
                        }
                        el.dispatchEvent(new Event('input',{bubbles:true}));
                        el.dispatchEvent(new Event('change',{bubbles:true}));
                        el.blur();
                        return {ok:true};
                    "#,
                        &json!({"scene":snapshot["scene"],"key":key,"value":resolved_value,"allowPassword":is_password_placeholder}),
                    )?;
                    if filled["ok"] != true {
                        let msg = filled["error"]
                            .as_str()
                            .unwrap_or("The field was absent, ambiguous, stale or protected.");
                        return Err(msg.into());
                    }
                    verify(
                        driver,
                        &expect,
                        expected_key.as_deref(),
                        is_password_placeholder,
                    )?;
                    fill_epoch += 1;
                    let time_value = (!role_placeholders.contains_key(value.trim())
                        && matches!(expect.kind, Predicate::Value)
                        && expect.target == Some(target)
                        && valid_temporal_value(&value))
                    .then_some(value.as_str());
                    temporal.remove(&key);
                    if let Some(value) = time_value {
                        temporal.insert(key, value.to_owned());
                    }
                    let after = observe(driver, "")?;
                    evidence.push(
                        json!({"turn":turn,"action":"fill","target":target,"after":after["path"],
                        "observed_after_action":true,"predicate":expect.kind,
                        "temporal_value":time_value,
                        "account_token":role_placeholders.contains_key(value.trim()).then_some(value.trim())}),
                    );
                }
            }
            Ok("continue")
        })();
        if matches!(attempted, "click" | "fill") {
            before_action = Some(snapshot);
        }
        match step {
            Ok("stop") => {
                trace.push(
                    json!({"turn":turn,"action":attempted,"status":"stopped","reason":detail}),
                );
                break;
            }
            Ok(_) => trace
                .push(json!({"turn":turn,"action":attempted,"status":"observed","reason":detail})),
            Err(error) => {
                if let Err(limit) = driver.progress().check() {
                    detail = limit;
                    break;
                }
                failures += 1;
                trace.push(json!({"turn":turn,"action":attempted,"status":"unverified","detail":disallow_page_secrets(&error)}));
                if failures >= allowed_failures {
                    detail = format!(
                        "Retry budget exhausted after {failures} unverified steps. {}",
                        disallow_page_secrets(&error)
                    );
                    break;
                }
            }
        }
        if turn == turns {
            detail = format!(
                "Browser action limit reached ({turns} turns). No complete verification of the objective."
            );
            if attempted != "finish"
                && evidence
                    .iter()
                    .any(|item| item["observed_after_action"] == true)
            {
                match review_coverage(driver, goal, &evidence, &uncertain_clicks) {
                    Ok(result) if result.covered => {
                        verdict = "passed";
                        detail = result.reason;
                    }
                    Ok(result) => {
                        detail = format!(
                            "Browser action limit reached ({turns} turns). {}",
                            result.reason
                        )
                    }
                    Err(error) => detail.push_str(&format!(
                        " Final review unavailable. {}",
                        disallow_page_secrets(&error)
                    )),
                }
            }
            trace.push(json!({"turn":turn,"action":"coverage","status":verdict,"detail":detail}));
        }
    }
    if driver.progress().check().is_ok()
        && !artifacts
            .iter()
            .any(|p| p.extension().and_then(|e| e.to_str()) == Some("png"))
        && let Ok(file) = screenshot(driver, directory, "final-page")
    {
        artifacts.push(file);
    }
    let artifact = directory.join("browser-agent-evidence.json");
    fs::write(
        &artifact,
        serde_json::to_vec_pretty(
            &json!({"verdict":verdict,"detail":detail,"verified":evidence,"trace":trace,"uncertain_clicks":uncertain_clicks}),
        )
        .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    artifacts.push(artifact);
    if driver.progress().is_cancelled() {
        return Err("Request stopped.".into());
    }
    results.push(objective_check(verdict, &detail, &evidence));
    Ok(())
}

pub(crate) fn objective_check(verdict: &str, detail: &str, evidence: &[Value]) -> Value {
    json!({"step_id":"browser-objective","status":verdict,"kind":"ui_agent","detail":detail,"assertion":{"type":"ui_agent","judged_by":"llm","verified":evidence}})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    covered: bool,
    reason: String,
}

fn review_coverage(
    driver: &mut dyn ScenarioDriver,
    goal: &str,
    evidence: &[Value],
    uncertain: &[Value],
) -> Result<Review, String> {
    let review = format!(
        "Requested objective: {goal}\nHost verified observations: {}\nClicks with unmet predictions (dispatch only, require separate outcome evidence): {}",
        json!(evidence),
        json!(uncertain)
    );
    let (_, raw) = crate::workspace::gemini_qa_request(
        &review,
        r#"Review the objective against verified observations only. Return JSON {"covered":false,"reason":"..."}. Use true only when every explicit requirement is established. An action dispatch, unrelated transition or toast alone never proves a mutation. For record readback require distinguishing details together in a single record. Never combine separate matches. Explain missing evidence concisely."#,
        "Checking coverage of the requested objective",
        driver.progress(),
    )?;
    let mut result: Review = serde_json::from_str(crate::workspace::extract_json_payload(&raw))
        .map_err(|_| "The coverage reviewer returned no valid result.")?;
    result.reason = bounded_scrubbed(&disallow_page_secrets(&result.reason), 900);
    Ok(result)
}

fn valid_temporal_value(value: &str) -> bool {
    let pattern = match value.len() {
        5 => "00:00",
        10 => "0000-00-00",
        _ => return false,
    };
    value.bytes().zip(pattern.bytes()).all(|(b, p)| {
        if p == b'0' {
            b.is_ascii_digit()
        } else {
            b == p
        }
    })
}

fn resolve_fill_expectation(
    expected: &mut Expected,
    target: usize,
    token: &str,
    resolved: &str,
) -> Result<(), String> {
    if !matches!(expected.kind, Predicate::Value)
        || expected.target != Some(target)
        || expected.value.trim() != token.trim()
    {
        return Err(
            "Account fills require a value expectation with the same target and placeholder."
                .into(),
        );
    }
    // Only the local DOM comparison sees this value. Fill evidence stores the predicate kind.
    expected.value = resolved.to_owned();
    Ok(())
}

fn verify(
    driver: &mut dyn ScenarioDriver,
    expected: &Expected,
    target: Option<&str>,
    protected_fill: bool,
) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        driver.progress().check()?;
        if check_condition(driver, expected, target, protected_fill)? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("The expected outcome did not follow the action. Delivery is uncertain; do not repeat it.".into());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_search_keeps_offscreen_records_separate() -> Result<(), String> {
        use crate::browser::{OwnedBrowser, next_browser_run_id, resolve_browser_data_root};
        let path = resolve_browser_data_root()?.join(next_browser_run_id());
        let mut browser = OwnedBrowser::launch(&path, Duration::from_secs(25))?;
        let expression = [
            "(() => {",
            INVENTORY,
            r#"
            document.body.innerHTML = '<div style="height:2500px"></div><section></section>';
            const card = (label,date,time) => '<div><div><span>'+time+'</span><div>'+date+
                '</div></div><div><strong>'+label+'</strong></div></div>';
            document.querySelector('section').innerHTML =
                card('Record A','Nov 16, 2030','2:45 PM') +
                card('Record A','Nov 17, 2030','3:45 PM') +
                card('Record B','Nov 16, 2030','3:45 PM') +
                card('Record A','Nov 16, 2030','3:45 PM');
            const data = {scene:scene(),query:'Record A',values:['2030-11-16','15:45']};
            "#,
            include_str!("record_search.js"),
            "})()",
        ]
        .join("\n");
        let result = browser
            .cdp_mut()
            .map_err(|e| e.message().to_owned())?
            .send_command(
                "Runtime.evaluate",
                json!({"expression":expression,"returnByValue":true}),
                Instant::now() + Duration::from_secs(5),
            )?;
        assert_eq!(
            result["result"]["value"]["records"],
            json!([
                {"matched_values":["2030-11-16"]},
                {"matched_values":["15:45"]},
                {"matched_values":["2030-11-16","15:45"]}
            ])
        );
        Ok(())
    }

    #[test]
    fn large_page_preserves_searchable_ids_and_request_room() {
        let controls: Vec<_> = (1..=60)
            .map(|id| json!({"id":id,"name":"?".repeat(150)}))
            .collect();
        let page = json!({"controls":controls,"omitted":3});
        let ctx = RunContext {
            brief: "",
            history: "",
            requirements: "",
        };
        let prompt = build_turn_prompt(
            "find item",
            false,
            &page,
            None,
            &[],
            &[],
            &ctx,
            &crate::run_progress::RunProgress::default(),
        );
        assert!(prompt.len() <= 14_000);
        let live = prompt
            .lines()
            .find_map(|line| line.strip_prefix("Live page: "))
            .unwrap();
        let shown: Value = serde_json::from_str(live).unwrap();
        assert_eq!(shown["controls"][0]["id"], 1);
        assert_eq!(
            shown["controls"].as_array().unwrap().len()
                + shown["omitted"].as_u64().unwrap() as usize,
            63
        );
    }

    #[test]
    fn feedback_is_new_local_and_excludes_account_values() {
        let before = json!({"scene":"a","path":"/","localMessages":["old"]});
        let mut after = json!({"scene":"a","path":"/","localMessages":["old","Valeur incorrecte","example secret123","a@example.test"]});
        let accounts =
            std::collections::HashMap::from([("role".into(), ("secret123".into(), true))]);
        assert_eq!(
            changed_messages(&before, &after, &accounts),
            ["Valeur incorrecte"]
        );
        assert!(model_observation(&after).get("localMessages").is_none());
        after["scene"] = json!("b");
        assert!(changed_messages(&before, &after, &accounts).is_empty());
    }

    #[test]
    fn account_fill_requires_matching_target_and_token() {
        let mut expected = Expected {
            kind: Predicate::Value,
            value: "{{doctor_email}}".into(),
            target: Some(2),
        };
        assert!(resolve_fill_expectation(&mut expected, 1, "{{doctor_email}}", "example").is_err());
        assert!(
            resolve_fill_expectation(&mut expected, 2, "{{synthetic_email}}", "example").is_err()
        );
        resolve_fill_expectation(&mut expected, 2, "{{doctor_email}}", "example").unwrap();
        assert_eq!(expected.value, "example");
    }

    #[test]
    fn build_turn_prompt_includes_history_and_requirements_when_present() {
        let progress = crate::run_progress::RunProgress::default();
        let snapshot = json!({"scene": "s1", "path": "/", "controls": []});
        let ctx = RunContext {
            brief: "Route /orders",
            history: "- Prior prompt: check login (outcome: passed)",
            requirements: "REQ-1: Order total must equal quantity * unit_price.",
        };
        let prompt = build_turn_prompt(
            "verify order",
            false,
            &snapshot,
            None,
            &[],
            &[],
            &ctx,
            &progress,
        );
        assert!(prompt.contains("Conversation history:\n- Prior prompt: check login"));
        assert!(prompt.contains("Business requirements:\nREQ-1: Order total"));
        assert!(prompt.contains("Project evidence:\nRoute /orders"));
    }
}
