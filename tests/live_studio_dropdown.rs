use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};
use ui_automation::{
    qa_workflow::{self, QaRequest},
    run_progress::RunProgress,
    runtime, workspace,
};

#[test]
#[ignore = "requires Chrome and a configured model with runtime, screenshot and source permissions"]
fn project_context_and_custom_dropdown() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!("studio-choice-{}", std::process::id()));
    let project = root.join("site");
    fs::create_dir_all(&project).unwrap();
    runtime::set_host_data_root(&root.join("data"))?;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let html = r#"<!doctype html><title>Dispatch</title><style>body,button{font:24px sans-serif}button{display:block;margin:12px}</style>
<h1>Dispatch</h1>
<button role="combobox" aria-label="Region" aria-expanded="false">All regions</button>
<button role="combobox" aria-label="Carrier" aria-expanded="false" aria-controls="choices" id="carrier" onclick="toggle()">All carriers</button>
<div id="choices" role="listbox" hidden>
<button role="option" onclick="choose(this)">Rail</button>
<button role="option" onclick="choose(this)">Barge</button>
</div><script>
function toggle(){choices.hidden=!choices.hidden;carrier.setAttribute('aria-expanded',String(!choices.hidden))}
function choose(el){carrier.textContent=el.textContent;toggle();fetch('/selected/'+el.textContent)}
</script>"#;
    fs::write(project.join("index.html"), html).unwrap();
    fs::write(
        project.join("README.md"),
        "# Quayside dispatch\nThis project lets dispatchers choose a freight carrier.",
    )
    .unwrap();
    fs::write(project.join("selector.tsx"),"export function Selector() {\n return <button role='combobox' aria-label='Carrier'>All carriers</button>;\n}").unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut buf = [0; 4096];
            if s.read(&mut buf).unwrap_or(0) == 0 {
                continue;
            }
            if buf.starts_with(b"GET /selected/Barge ") {
                let _ = tx.send(());
            }
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                html.len(),
                html
            );
        }
    });
    let id = workspace::register(&project)?.id().to_owned();
    let answer = workspace::ask_project_with_history(
        &id,
        "what this codebase does",
        &[],
        &RunProgress::default(),
    )?;
    eprintln!(
        "Project response: {}",
        answer.chars().take(160).collect::<String>()
    );
    let req=QaRequest{
        workspace_id:id, prompt:"Check the Carrier dropdown. Verify that it opens with options, choose Barge and verify the selection.".into(),
        web:Some(json!({"engine":"react","url":url,"allow_writes":true})),base:None,head:None,history:vec![]
    };
    let run = serde_json::to_value(qa_workflow::run(req, &RunProgress::default())?).unwrap();
    eprintln!("{} {}", run["directory"], run["steps"][0]["summary"]);
    assert!(answer.to_lowercase().contains("carrier"));
    assert_eq!(run["capabilities"]["web"]["supported"], true);
    assert!(run["graph_summary"]["source_matches"].as_u64().unwrap_or(0) > 0);
    assert!(
        rx.try_recv().is_ok(),
        "The selected option did not reach the server"
    );
    let paths = run["steps"][1]["artifacts"].as_array().unwrap();
    let trace = paths
        .iter()
        .filter_map(Value::as_str)
        .find(|s| s.ends_with("browser-agent-evidence.json"))
        .unwrap();
    let result: Value = serde_json::from_slice(&fs::read(trace).unwrap()).unwrap();
    eprintln!("Browser result: {}", result["detail"]);
    assert!(
        result["trace"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["action"] == "image" && x["status"] == "observed")
    );
    assert!(
        result["verified"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["changes"][0]["display_after"] == "Barge")
    );
    assert_eq!(result["verdict"], "passed");
    Ok(())
}
