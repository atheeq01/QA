use super::*;
use std::net::TcpListener;

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempRuntimeDir {
    root: PathBuf,
    paths: RuntimePaths,
}

impl TempRuntimeDir {
    fn new(prefix: &str) -> Self {
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let root = std::env::temp_dir().join(format!("qa_forge_rt_{prefix}_{pid}_{seq}"));
        let _ = fs::remove_dir_all(&root);
        let fixture_dir = root.join("fixtures").join("web");
        let data_root = root.join(".qa-data").join("dev");
        fs::create_dir_all(&fixture_dir).expect("create fixture dir");
        fs::create_dir_all(&data_root).expect("create data dir");
        Self {
            root,
            paths: RuntimePaths {
                fixture_dir,
                data_root,
            },
        }
    }
}

impl Drop for TempRuntimeDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn node_eval_spec(working_dir: &Path, script: &str) -> FixedProgramSpec {
    FixedProgramSpec {
        program: PathBuf::from("node"),
        args: vec!["-e".to_string(), script.to_string()],
        working_dir: working_dir.to_path_buf(),
    }
}

#[test]
fn rejects_unapproved_profile_and_invalid_inputs() {
    assert!(validate_profile_id("web-dev").is_ok());
    assert!(validate_profile_id("custom-profile").is_err());
    assert!(validate_timeout_ms(0).is_err());
    assert!(validate_timeout_ms(MAX_TIMEOUT_MS + 1).is_err());
    assert!(validate_tail_lines(0).is_err());
    assert!(validate_tail_lines(MAX_LOG_TAIL_LINES + 1).is_err());
    assert!(validate_run_id("../escape").is_err());
    assert!(validate_run_id("web-dev-123_ok").is_ok());
}

#[test]
fn build_failure_records_non_pass_state_and_stderr_logs() {
    let env = TempRuntimeDir::new("build_fail");
    let steps = vec![node_eval_spec(
        &env.paths.fixture_dir,
        "console.error('simulated-tsc-error'); process.exit(2);",
    )];
    let state = run_build_steps(&env.paths, &steps, Duration::from_secs(5))
        .expect("build step should return state");

    assert_eq!(state.status, LifecycleStatus::BuildFailed);
    assert!(!state.status.is_pass());
    assert_eq!(state.exit_code, Some(2));
    assert!(state.cleanup_confirmed);

    let logs = read_logs(&env.paths, Some(&state.run_id), 50).expect("read logs");
    assert!(
        logs.stderr_lines
            .iter()
            .any(|l| l.contains("simulated-tsc-error"))
    );
}

#[test]
fn wrong_port_causes_timeout_and_cleans_up_owned_tree() {
    let env = TempRuntimeDir::new("wrong_port");
    let probe_listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let unused_port = probe_listener.local_addr().unwrap().port();
    drop(probe_listener);

    // Server listens on ephemeral port 0, while readiness polls `unused_port`.
    let spec = node_eval_spec(
        &env.paths.fixture_dir,
        "const http=require('http'); http.createServer((q,s)=>s.end('ok')).listen(0,'127.0.0.1'); setInterval(()=>{},1000);",
    );

    let state = run_start(
        &env.paths,
        Duration::from_millis(350),
        unused_port,
        Some(spec),
        None,
    )
    .expect("run_start should return timeout state");

    assert_eq!(state.status, LifecycleStatus::StartupTimeout);
    assert!(!state.status.is_pass());
    assert!(state.cleanup_confirmed);
    let pid = state.pid.expect("pid recorded");
    assert!(!is_owned_process_alive(pid, state.process_start_time_100ns));
}

#[test]
fn cancellation_during_startup_terminates_owned_tree() {
    let env = TempRuntimeDir::new("cancel");
    let probe_listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let unused_port = probe_listener.local_addr().unwrap().port();
    drop(probe_listener);

    let cancel_flag = Arc::new(AtomicBool::new(false));
    let trigger = Arc::clone(&cancel_flag);
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(120));
        trigger.store(true, Ordering::Relaxed);
    });

    let spec = node_eval_spec(
        &env.paths.fixture_dir,
        "console.log('starting'); setInterval(()=>{},1000);",
    );

    let state = run_start(
        &env.paths,
        Duration::from_secs(5),
        unused_port,
        Some(spec),
        Some(cancel_flag),
    )
    .expect("run_start should return cancelled state");

    assert_eq!(state.status, LifecycleStatus::Cancelled);
    assert!(!state.status.is_pass());
    assert!(state.cleanup_confirmed);
    let pid = state.pid.expect("pid recorded");
    assert!(!is_owned_process_alive(pid, state.process_start_time_100ns));
}

#[test]
fn unexpected_exit_before_readiness_and_during_status_check() {
    let env = TempRuntimeDir::new("unexpected_exit");
    let probe_listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let unused_port = probe_listener.local_addr().unwrap().port();
    drop(probe_listener);

    let spec = node_eval_spec(
        &env.paths.fixture_dir,
        "console.error('fatal-boot-crash'); process.exit(7);",
    );

    let state = run_start(
        &env.paths,
        Duration::from_secs(5),
        unused_port,
        Some(spec),
        None,
    )
    .expect("run_start should return unexpected_exit");

    assert_eq!(state.status, LifecycleStatus::UnexpectedExit);
    assert!(!state.status.is_pass());
    assert_eq!(state.exit_code, Some(7));
    assert!(!state.cleanup_confirmed);
    assert!(
        state
            .error
            .as_deref()
            .is_some_and(|err| err.contains("exited prematurely"))
    );

    let status = get_status(&env.paths, Some(&state.run_id)).expect("get_status");
    assert_eq!(status.status, LifecycleStatus::UnexpectedExit);
    assert!(!status.status.is_pass());
    assert!(!status.cleanup_confirmed);
    assert!(
        status
            .error
            .as_deref()
            .is_some_and(|err| err.contains("exited prematurely"))
    );
}

#[test]
fn get_status_after_ready_root_exit_reports_unexpected_exit_and_unconfirmed_cleanup() {
    let env = TempRuntimeDir::new("status_after_exit");
    let probe_listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let port = probe_listener.local_addr().unwrap().port();
    drop(probe_listener);

    let spec = node_eval_spec(
        &env.paths.fixture_dir,
        &format!(
            "const http=require('http'); http.createServer((q,s)=>{{s.writeHead(200,{{'Content-Type':'application/json'}});s.end(JSON.stringify({{status:'ok',run_nonce:process.env.QA_FORGE_RUN_NONCE||null}}));}}).listen({port},'127.0.0.1');"
        ),
    );

    let state = run_start(&env.paths, Duration::from_secs(5), port, Some(spec), None)
        .expect("run_start should reach ready");
    assert_eq!(state.status, LifecycleStatus::Ready);
    let pid = state.pid.expect("pid recorded");
    let start_id = state.process_start_time_100ns;

    assert!(terminate_pid_tree_with_identity(pid, start_id));
    assert!(!is_owned_process_alive(pid, start_id));

    let status = get_status(&env.paths, Some(&state.run_id)).expect("get_status");
    assert_eq!(status.status, LifecycleStatus::UnexpectedExit);
    assert!(!status.status.is_pass());
    assert!(!status.cleanup_confirmed);
    assert!(
        status
            .error
            .as_deref()
            .is_some_and(|err| err.contains("is no longer running"))
    );
}

#[test]
fn ready_server_status_bounded_logs_and_process_identity_stop() {
    let env = TempRuntimeDir::new("ready_stop");
    let probe_listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let port = probe_listener.local_addr().unwrap().port();
    drop(probe_listener);

    let spec = node_eval_spec(
        &env.paths.fixture_dir,
        &format!(
            "const http=require('http'); for(let i=0;i<20;i++) console.log('line-'+i); http.createServer((q,s)=>{{s.writeHead(200,{{'Content-Type':'application/json'}});s.end(JSON.stringify({{status:'ok',run_nonce:process.env.QA_FORGE_RUN_NONCE||null}}));}}).listen({port},'127.0.0.1');"
        ),
    );

    let state = run_start(&env.paths, Duration::from_secs(5), port, Some(spec), None)
        .expect("run_start should succeed");
    assert_eq!(state.status, LifecycleStatus::Ready);
    let pid = state.pid.expect("pid recorded");
    let start_id = state.process_start_time_100ns;
    assert!(start_id.is_some());
    assert!(is_owned_process_alive(pid, start_id));
    // Wrong start identity must not match the live process.
    assert!(!is_owned_process_alive(pid, start_id.map(|v| v + 1)));

    let logs = read_logs(&env.paths, Some(&state.run_id), 5).expect("bounded tail logs");
    assert_eq!(logs.stdout_lines.len(), 5);
    assert!(logs.truncated);

    let stopped = stop_run(&env.paths, Some(&state.run_id), false).expect("stop_run");
    assert_eq!(stopped.status, LifecycleStatus::Stopped);
    assert!(stopped.cleanup_confirmed);
    assert!(!is_owned_process_alive(pid, start_id));
}

#[cfg(windows)]
#[test]
fn terminate_pid_tree_kills_real_descendant_tree_and_verifies_cleanup() {
    let env = TempRuntimeDir::new("real_child_tree");
    let child_pid_file = env.root.join("child_pid.txt");
    let grandchild_pid_file = env.root.join("grandchild_pid.txt");

    let child_file_js = serde_json::to_string(&child_pid_file.to_string_lossy().into_owned())
        .expect("serialize child_pid_file");
    let grandchild_file_js =
        serde_json::to_string(&grandchild_pid_file.to_string_lossy().into_owned())
            .expect("serialize grandchild_pid_file");

    let grandchild_script = format!(
        "require('fs').writeFileSync({grandchild_file_js}, String(process.pid)); setInterval(()=>{{}}, 1000);"
    );
    let grandchild_script_js =
        serde_json::to_string(&grandchild_script).expect("serialize grandchild_script");
    let child_script = format!(
        "const fs = require('fs'); const {{ spawn }} = require('child_process'); fs.writeFileSync({child_file_js}, String(process.pid)); spawn(process.execPath, ['-e', {grandchild_script_js}], {{ stdio: 'ignore' }}); setInterval(()=>{{}}, 1000);"
    );
    let child_script_js = serde_json::to_string(&child_script).expect("serialize child_script");
    let root_script = format!(
        "const {{ spawn }} = require('child_process'); spawn(process.execPath, ['-e', {child_script_js}], {{ stdio: 'ignore' }}); setInterval(()=>{{}}, 1000);"
    );

    let mut cmd = build_sanitized_command(&node_eval_spec(&env.paths.fixture_dir, &root_script));
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure_detached_stdio_and_flags(&mut cmd);

    let root_child = cmd.spawn().expect("spawn root node process");
    let root_pid = root_child.id();
    let root_start = process_start_identity(root_pid);
    assert!(root_start.is_some());

    struct TreeGuard {
        pids: Vec<(u32, Option<u64>)>,
        root: Child,
    }
    impl Drop for TreeGuard {
        fn drop(&mut self) {
            let _ = terminate_pid_tree_with_identity(
                self.root.id(),
                process_start_identity(self.root.id()),
            );
            let _ = self.root.kill();
            let _ = self.root.wait();
            for &(pid, start) in &self.pids {
                let _ = terminate_pid_tree_with_identity(pid, start);
            }
        }
    }

    let mut guard = TreeGuard {
        pids: Vec::new(),
        root: root_child,
    };

    let deadline = Instant::now() + Duration::from_secs(5);
    let (child_pid, grandchild_pid) = loop {
        if let (Ok(c_str), Ok(g_str)) = (
            fs::read_to_string(&child_pid_file),
            fs::read_to_string(&grandchild_pid_file),
        ) && let (Ok(c_pid), Ok(g_pid)) =
            (c_str.trim().parse::<u32>(), g_str.trim().parse::<u32>())
        {
            break (c_pid, g_pid);
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for child and grandchild PIDs"
        );
        thread::sleep(Duration::from_millis(25));
    };

    let child_start = process_start_identity(child_pid);
    let grandchild_start = process_start_identity(grandchild_pid);
    guard.pids.push((child_pid, child_start));
    guard.pids.push((grandchild_pid, grandchild_start));

    assert!(child_start.is_some());
    assert!(grandchild_start.is_some());
    assert!(is_owned_process_alive(root_pid, root_start));
    assert!(is_owned_process_alive(child_pid, child_start));
    assert!(is_owned_process_alive(grandchild_pid, grandchild_start));

    assert!(
        terminate_pid_tree_with_identity(root_pid, root_start),
        "expected whole real child tree termination to be confirmed"
    );
    let _ = guard.root.wait();

    assert!(!is_owned_process_alive(root_pid, root_start));
    assert!(!is_owned_process_alive(child_pid, child_start));
    assert!(!is_owned_process_alive(grandchild_pid, grandchild_start));
}

#[cfg(windows)]
#[test]
fn terminate_pid_tree_reports_unconfirmed_for_absent_or_mismatched_identity() {
    let env = TempRuntimeDir::new("uncertain_cleanup");

    // 1. Already-exited root must report cleanup unconfirmed (never true).
    let mut short_cmd =
        build_sanitized_command(&node_eval_spec(&env.paths.fixture_dir, "process.exit(0);"));
    short_cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure_detached_stdio_and_flags(&mut short_cmd);

    let mut exited_child = short_cmd.spawn().expect("spawn short-lived process");
    let exited_pid = exited_child.id();
    let exited_start = process_start_identity(exited_pid);
    let wait_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match exited_child.try_wait().expect("try_wait") {
            Some(_) => break,
            None => {
                assert!(
                    Instant::now() < wait_deadline,
                    "timed out waiting for short-lived process to exit"
                );
                thread::sleep(Duration::from_millis(15));
            }
        }
    }
    assert!(
        !terminate_pid_tree_with_identity(exited_pid, exited_start),
        "absent root must report cleanup unconfirmed"
    );

    // 2. Live process with missing or mismatched start identity must not be killed.
    let mut live_cmd = build_sanitized_command(&node_eval_spec(
        &env.paths.fixture_dir,
        "setInterval(()=>{}, 1000);",
    ));
    live_cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure_detached_stdio_and_flags(&mut live_cmd);

    let live_child = live_cmd.spawn().expect("spawn live process");
    let live_pid = live_child.id();
    let live_start = process_start_identity(live_pid);
    assert!(live_start.is_some());

    struct LiveGuard {
        child: Child,
        start: Option<u64>,
    }
    impl Drop for LiveGuard {
        fn drop(&mut self) {
            let _ = terminate_pid_tree_with_identity(self.child.id(), self.start);
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
    let mut live_guard = LiveGuard {
        child: live_child,
        start: live_start,
    };

    assert!(!terminate_pid_tree_with_identity(live_pid, None));
    assert!(is_owned_process_alive(live_pid, live_start));

    assert!(!terminate_pid_tree_with_identity(
        live_pid,
        live_start.map(|t| t + 1)
    ));
    assert!(is_owned_process_alive(live_pid, live_start));

    // Cleanup with real identity succeeds.
    assert!(terminate_pid_tree_with_identity(live_pid, live_start));
    let _ = live_guard.child.wait();
    assert!(!is_owned_process_alive(live_pid, live_start));
}

#[test]
fn check_health_identity_requires_matching_run_nonce_and_bounded_response() {
    fn serve_once(body: String, status_line: &str) -> (u16, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock health listener");
        let port = listener.local_addr().unwrap().port();
        let status_line = status_line.to_string();
        let handle = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req_buf = [0_u8; 512];
                let _ = stream.read(&mut req_buf);
                let resp = format!(
                    "{status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        (port, handle)
    }

    let expected = "qa-nonce-test-123";
    let timeout = Duration::from_secs(2);

    // 1. Matching nonce succeeds.
    let (p_ok, h_ok) = serve_once(
        format!(r#"{{"status":"ok","run_nonce":"{expected}"}}"#),
        "HTTP/1.1 200 OK",
    );
    let addr_ok: SocketAddr = format!("127.0.0.1:{p_ok}").parse().unwrap();
    assert!(check_health_identity(addr_ok, p_ok, expected, timeout));
    h_ok.join().unwrap();

    // 2. Missing/null nonce fails closed.
    let (p_null, h_null) = serve_once(
        r#"{"status":"ok","run_nonce":null}"#.to_string(),
        "HTTP/1.1 200 OK",
    );
    let addr_null: SocketAddr = format!("127.0.0.1:{p_null}").parse().unwrap();
    assert!(!check_health_identity(addr_null, p_null, expected, timeout));
    h_null.join().unwrap();

    // 3. Mismatched nonce fails closed.
    let (p_bad, h_bad) = serve_once(
        r#"{"status":"ok","run_nonce":"qa-nonce-other-999"}"#.to_string(),
        "HTTP/1.1 200 OK",
    );
    let addr_bad: SocketAddr = format!("127.0.0.1:{p_bad}").parse().unwrap();
    assert!(!check_health_identity(addr_bad, p_bad, expected, timeout));
    h_bad.join().unwrap();

    // 4. Oversized response (> MAX_HEALTH_RESPONSE_BYTES) fails closed.
    let pad = "x".repeat(MAX_HEALTH_RESPONSE_BYTES + 128);
    let (p_big, h_big) = serve_once(
        format!(r#"{{"status":"ok","run_nonce":"{expected}","pad":"{pad}"}}"#),
        "HTTP/1.1 200 OK",
    );
    let addr_big: SocketAddr = format!("127.0.0.1:{p_big}").parse().unwrap();
    assert!(!check_health_identity(addr_big, p_big, expected, timeout));
    h_big.join().unwrap();
}
