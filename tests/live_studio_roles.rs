use serde_json::json;
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use ui_automation::{
    qa_workflow::{self, QaRequest},
    run_progress::{RunProgress, TestAccount},
    runtime, workspace,
};

#[test]
#[ignore = "uses Chrome and the configured live QA provider with synthetic data"]
fn live_studio_role_switch() -> Result<(), String> {
    let root = std::env::temp_dir().join(format!("studio-role-{}", std::process::id()));
    let project = root.join("site");
    fs::create_dir_all(&project).unwrap();
    runtime::set_host_data_root(&root.join("data"))?;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let html = r#"<!doctype html><title>Parcel desk</title><main id="panel"></main>
<script>
async function queue(button) {
 const response=await fetch('/parcel',{method:'POST'});
 button.outerHTML='<p>'+await response.text()+'</p>';
}
function login(){
 panel.innerHTML='<h1>Parcel desk</h1><form><label>Email<input type=email required></label><label>Password<input type=password required></label><button>Sign in</button></form><span id=msg></span>';
 document.querySelector('form').onsubmit=async e=>{
 e.preventDefault();let [u,p]=e.target.elements;
 let who=u.value.split('@')[0];
 if(!['sender','clerk'].includes(who)||p.value!==who+'-sample-49'){msg.textContent='Identity rejected';return}
 panel.innerHTML='<h1>'+who+' workspace</h1><button onclick="login()">Sign out</button>';
 if(who==='sender') panel.innerHTML+='<button onclick="queue(this)">Queue parcel</button>';
 else {
    const response=await fetch('/parcel');
    panel.innerHTML+='<p>'+await response.text()+'</p>';
 }
 }}
login()
</script>"#;
    fs::write(project.join("index.html"), html).unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut writes = 0;
        for mut socket in listener.incoming().flatten() {
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut buf = [0; 4096];
            if socket.read(&mut buf).unwrap_or(0) == 0 {
                continue;
            }
            let body = if buf.starts_with(b"POST /parcel ") {
                writes += 1;
                "Parcel 795 queued"
            } else if buf.starts_with(b"GET /parcel ") {
                let _ = tx.send(writes);
                if writes > 0 {
                    "Parcel 795 ready"
                } else {
                    "Empty"
                }
            } else {
                html
            };
            let _ = write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
        }
    });
    let progress = RunProgress::default();
    progress.set_test_accounts(
        ["Clerk", "Sender"]
            .into_iter()
            .map(|role| TestAccount {
                role: role.into(),
                username: format!("{}@example.test", role.to_lowercase()),
                password: format!("{}-sample-49", role.to_lowercase()),
            })
            .collect(),
    )?;
    let req = QaRequest {
        workspace_id: workspace::register(&project)?.id().into(),
        prompt: "Sign in as Sender and queue one parcel. Verify the queue receipt and its number before signing out. Sign in as Clerk and verify that same parcel number is ready. Both users already exist.".into(),
        web: Some(json!({"engine":"react","url":url,"allow_writes":true})),
        base: None,
        head: None,
        history: vec![],
    };
    let start = Instant::now();
    let result = serde_json::to_value(qa_workflow::run(req, &progress)?).unwrap();
    eprintln!(
        "elapsed={:?} report={} verdict={}",
        start.elapsed(),
        result["directory"],
        result["verdict"]
    );
    for step in result["steps"].as_array().unwrap() {
        eprintln!("{} {}", step["title"], step["status"]);
    }
    assert!(
        rx.try_recv() == Ok(1),
        "second role never observed queued parcel"
    );
    assert!(result["steps"].as_array().unwrap().iter().any(|step| {
        step["checks"].as_array().is_some_and(|checks| {
            checks
                .iter()
                .any(|c| c["title"] == "browser-objective" && c["status"] == "passed")
        })
    }));
    Ok(())
}
