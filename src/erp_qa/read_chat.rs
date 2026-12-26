use super::{Ui, case, sql};
use crate::run_progress::RunProgress;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Probe {
    InventoryList,
    InventoryDetail,
    Stop,
}

impl Probe {
    fn id(self) -> &'static str {
        match self {
            Self::InventoryList => "inventory_list",
            Self::InventoryDetail => "inventory_detail",
            Self::Stop => "stop",
        }
    }

    fn prompt(self) -> &'static str {
        match self {
            Self::InventoryList => "show inventory",
            Self::InventoryDetail => "is this have \"QA Relay Module\"",
            Self::Stop => unreachable!(),
        }
    }
}

fn supports_read_only_chat_probe(prompt: &str, grounded: bool) -> bool {
    let normalized = prompt.to_ascii_lowercase();
    let words: Vec<_> = normalized
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let mentions_inventory = words
        .iter()
        .any(|word| matches!(*word, "inventory" | "stock" | "availability" | "catalog"));
    let asks_assistant_health = words.iter().any(|word| {
        matches!(
            *word,
            "working"
                | "work"
                | "alive"
                | "respond"
                | "reply"
                | "responding"
                | "available"
                | "ready"
                | "functioning"
                | "health"
                | "status"
        )
    });
    let writes = [
        "delete",
        "remove",
        "edit",
        "update",
        "change",
        "add",
        "create",
        "deactivate",
        "reserve",
        "restock",
    ]
    .iter()
    .any(|word| words.contains(word));
    grounded && (mentions_inventory || asks_assistant_health) && !writes
}

pub(super) fn plan(prompt: &str, grounded: bool, progress: &RunProgress) -> Result<Probe, String> {
    if !supports_read_only_chat_probe(prompt, grounded) {
        return Err("No read-only chat capability with a verified outcome matches this request in the current runtime profile.".into());
    }
    let probe = match choose(
        prompt,
        "BA and the code index identify the read-only inventory capability. No probe has run yet.",
        progress,
    ) {
        Ok(probe) => probe,
        Err(_) => Probe::InventoryList,
    };
    if probe == Probe::Stop {
        return Err(
            "The agent did not find a matching supported chat check for this request.".into(),
        );
    }
    Ok(probe)
}

fn choose(request: &str, evidence: &str, progress: &RunProgress) -> Result<Probe, String> {
    let (_, output) = crate::workspace::gemini_qa_request(
        &format!("Request: {request}\nVerified observation: {evidence}"),
        "You are choosing a read-only QA action. Respond with exactly one JSON string: \"inventory_list\" to verify the chatbot's inventory table, \"inventory_detail\" to verify one product's stock and price, or \"stop\" when out of scope or enough evidence exists. The runtime uses synthetic records and independent database checks. Never repeat an attempted action. If a compatible first probe didn't match, choose the other probe once. Do not request mutations, credentials, raw selectors, commands, or a shortcut around the UI.",
        "Waiting for AI planner to select the next evidence-backed chat check",
        progress,
    )?;
    let output = output
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    serde_json::from_str(output)
        .map_err(|_| "Gemini did not return a supported read-only chat action.".into())
}

pub(super) fn execute(
    ui: &mut Ui<'_>,
    db: &str,
    evidence: &Path,
    request: &str,
    first: Probe,
    results: &mut Vec<Value>,
    artifacts: &mut Vec<PathBuf>,
) -> Result<(), String> {
    sql(
        db,
        "INSERT INTO dbo.Inventory (SKU, Name, QuantityAvailable, UnitPrice, IsActive) VALUES (N'QA-READ-001', N'QA Relay Module', 13, 7.25, 1)",
    )?;
    let baseline = sql(
        db,
        "SELECT CONCAT(SKU,'|',Name,'|',QuantityAvailable,'|',UnitPrice) FROM dbo.Inventory WHERE SKU=N'QA-READ-001' AND IsActive=1",
    )?;
    let fields: Vec<_> = baseline.split('|').collect();
    let [sku, name, qty, price] = fields.as_slice() else {
        return Err("Could not read the synthetic inventory baseline from LocalDB.".into());
    };
    ui.open_chat()?;
    let mut probe = first;
    for attempt in 0..2 {
        ui.progress
            .phase("Checking the ERP assistant response against the test database")?;
        ui.ask_chat(probe.prompt())?;
        let check = match probe {
            Probe::InventoryList => format!(
                "Array.from(document.querySelectorAll('tbody tr')).some(row => {{const cells = Array.from(row.cells).map(c => c.innerText.trim()); return cells[0] === {} && cells[1]?.includes({}) && cells[2] === {} && cells[3] === {};}})",
                json!(sku),
                json!(name),
                json!(format!("{qty} units")),
                json!(format!("${price}"))
            ),
            Probe::InventoryDetail => format!(
                "Array.from(document.querySelectorAll('span')).some(title => {{if(title.textContent.trim() !== 'Exact Product Found in Inventory') return false; const card = title.closest('.rounded-xs')?.innerText ?? ''; return [{},{},{},{}].every(value => card.includes(value));}})",
                json!(sku),
                json!(name),
                json!(format!("{qty} in stock")),
                json!(format!("${price}"))
            ),
            Probe::Stop => unreachable!(),
        };
        let matched = ui
            .wait(&format!("location.pathname === '/chat' && ({check})"))
            .is_ok();
        ui.progress.check()?;
        ui.capture(evidence, probe.id(), artifacts)?;
        let title = match probe {
            Probe::InventoryList => "Read inventory in the assistant",
            Probe::InventoryDetail => "Read product details in the assistant",
            Probe::Stop => unreachable!(),
        };
        results.push(case(title, if matched { "passed" } else { "failed" }, &format!("Sent '{}' in the assistant. {} LocalDB expected {sku}, {name}, stock {qty}, unit price {price}.", probe.prompt(), if matched { "The chat result matched all four values." } else { "The expected values did not appear together in the chat result." })));
        if attempt != 0 {
            break;
        }
        let observation = format!(
            "{} was attempted and {} the independent database check. If more evidence is needed choose a different probe, otherwise stop.",
            probe.id(),
            if matched { "matched" } else { "did not match" }
        );
        match choose(request, &observation, ui.progress) {
            Ok(next) if next != Probe::Stop && next != probe => probe = next,
            _ => break,
        }
    }
    let after = sql(
        db,
        "SELECT CONCAT(SKU,'|',Name,'|',QuantityAvailable,'|',UnitPrice) FROM dbo.Inventory WHERE SKU=N'QA-READ-001' AND IsActive=1",
    )?;
    if after != baseline || sql(db, "SELECT COUNT(*) FROM dbo.Orders")? != "0" {
        return Err(
            "A read-only conversation changed the test product or created an order.".into(),
        );
    }
    results.push(case("Verify inventory was unchanged", "passed", "LocalDB confirmed the synthetic inventory values stayed intact and the conversation created zero orders."));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::supports_read_only_chat_probe;

    #[test]
    fn health_and_inventory_questions_use_read_only_chat_probe_while_mutations_do_not() {
        assert!(supports_read_only_chat_probe(
            "check the ai assitent is working or not",
            true
        ));
        assert!(supports_read_only_chat_probe(
            "check stock in the assistant chat",
            true
        ));
        assert!(!supports_read_only_chat_probe(
            "delete inventory item in chat",
            true
        ));
        assert!(!supports_read_only_chat_probe(
            "check the ai assitent is working or not",
            false
        ));
    }
}
