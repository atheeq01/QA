pub mod dpapi;
pub mod notify;

pub use dpapi::{
    default_secrets_dir, dpapi_decrypt, dpapi_encrypt, has_secret_slot, has_secret_slot_at,
    load_secret_slot, load_secret_slot_at, remove_secret_slot, remove_secret_slot_at,
    save_secret_slot, save_secret_slot_at, validate_secret_slot,
};
pub use notify::{
    APPROVAL_TTL_MS, CONNECTORS_SCHEMA_VERSION, ConnectorConfig, ConnectorKind,
    NOTIFY_TIMEOUT_SECS, NotifyApprovalPreview, NotifyApprovalStore, NotifyDispatchReceipt,
    REFUSED_UNCONFIRMED_ERR, SECRET_GATE_BLOCKED_ERR, confirm_and_send_notification,
    confirm_and_send_with_store, default_connectors_dir, default_connectors_path,
    default_dispatch_audit_path, delete_connector, delete_connector_at, get_connector,
    get_connector_at, last_dispatched_at, list_connectors, list_connectors_at,
    prepare_notification, prepare_notification_with_store, upsert_connector, upsert_connector_at,
    verify_payload_no_secrets,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;
    use std::time::Duration;

    static CONN_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempConnectorEnv {
        dir: PathBuf,
        secrets_dir: PathBuf,
        connectors_json: PathBuf,
        audit_jsonl: PathBuf,
    }

    impl TempConnectorEnv {
        fn new(tag: &str) -> Self {
            let pid = std::process::id();
            let seq = CONN_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("qa_forge_conn_{tag}_{pid}_{seq}"));
            let _ = fs::remove_dir_all(&dir);
            let secrets_dir = dir.join("secrets");
            fs::create_dir_all(&secrets_dir).expect("create temp secrets dir");
            let connectors_json = dir.join("connectors.json");
            let audit_jsonl = dir.join("dispatch_audit.jsonl");
            Self {
                dir,
                secrets_dir,
                connectors_json,
                audit_jsonl,
            }
        }
    }

    impl Drop for TempConnectorEnv {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_dpapi_round_trip_and_corrupted_ciphertext_fails() {
        let env = TempConnectorEnv::new("dpapi");
        let secret = "https://teams.example.test/webhook/secret-guid-token-998877";
        let ciphertext = dpapi_encrypt(secret.as_bytes()).expect("dpapi encrypt");
        assert_ne!(ciphertext, secret.as_bytes());

        let decrypted = dpapi_decrypt(&ciphertext).expect("dpapi decrypt");
        assert_eq!(decrypted, secret.as_bytes());

        let mut corrupted = ciphertext.clone();
        let mid = corrupted.len() / 2;
        corrupted[mid] ^= 0xFF;
        assert!(
            dpapi_decrypt(&corrupted).is_err(),
            "corrupted DPAPI bytes must fail CryptUnprotectData"
        );

        save_secret_slot_at(&env.secrets_dir, "teams_primary", secret).expect("save slot");
        assert!(has_secret_slot_at(&env.secrets_dir, "teams_primary").unwrap());
        let loaded = load_secret_slot_at(&env.secrets_dir, "teams_primary")
            .expect("load slot")
            .expect("slot present");
        assert_eq!(loaded, secret);
        assert!(remove_secret_slot_at(&env.secrets_dir, "teams_primary").unwrap());
        assert!(!has_secret_slot_at(&env.secrets_dir, "teams_primary").unwrap());
    }

    #[test]
    fn planted_secrets_are_hard_blocked_by_outgoing_gate() {
        for planted in [
            "Found leaked token ghp_1234567890abcdefABCDEF in response",
            "AWS key AKIAIOSFODNN7EXAMPLE exposed",
            "Gemini key AIzaSyA1234567890abcdef_XYZ leaked",
            "Anthropic key sk-ant-api03-1234567890abcdef",
            "OpenAI key sk-proj-1234567890abcdefXYZ",
            "-----BEGIN RSA PRIVATE KEY-----",
        ] {
            let err = verify_payload_no_secrets(planted).expect_err("must block planted secret");
            assert_eq!(err, SECRET_GATE_BLOCKED_ERR);
        }

        verify_payload_no_secrets(
            "DEF-0001: High severity discount rounding mismatch in src/business_oracle.rs",
        )
        .expect("clean defect summary passes secret gate");
    }

    #[cfg(windows)]
    #[test]
    fn unconfirmed_dispatch_is_refused_and_approved_loopback_webhook_succeeds() {
        let env = TempConnectorEnv::new("webhook");
        let mut store = NotifyApprovalStore::new();

        // 1. Unconfirmed / bogus token MUST fail with REFUSED_UNCONFIRMED.
        let unconfirmed_err = confirm_and_send_with_store(
            &mut store,
            &env.connectors_json,
            &env.secrets_dir,
            &env.audit_jsonl,
            0,
        )
        .expect_err("token 0 must be refused");
        assert!(unconfirmed_err.starts_with(REFUSED_UNCONFIRMED_ERR));

        let bogus_err = confirm_and_send_with_store(
            &mut store,
            &env.connectors_json,
            &env.secrets_dir,
            &env.audit_jsonl,
            987_654_321,
        )
        .expect_err("unknown token must be refused");
        assert!(bogus_err.starts_with(REFUSED_UNCONFIRMED_ERR));

        // 2. Stand up a real local 127.0.0.1:0 TcpListener mock webhook server.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback mock webhook");
        listener.set_nonblocking(false).expect("blocking listener");
        let addr = listener.local_addr().expect("local addr");
        let webhook_url = format!("http://127.0.0.1:{}/webhook/qa-triage", addr.port());

        let server_handle = thread::spawn(move || -> String {
            let (mut stream, _) = listener.accept().expect("accept webhook post");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            let mut expected_total: Option<usize> = None;
            loop {
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        raw.extend_from_slice(&buf[..n]);
                        if expected_total.is_none()
                            && let Some(sep) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            let head = String::from_utf8_lossy(&raw[..sep]);
                            let cl = head
                                .lines()
                                .find_map(|l| {
                                    let (k, v) = l.split_once(':')?;
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        v.trim().parse::<usize>().ok()
                                    } else {
                                        None
                                    }
                                })
                                .unwrap_or(0);
                            expected_total = Some(sep + 4 + cl);
                        }
                        if let Some(total) = expected_total
                            && raw.len() >= total
                        {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let resp = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}";
            let _ = stream.write_all(resp);
            let _ = stream.flush();
            String::from_utf8_lossy(&raw).into_owned()
        });

        let cfg = ConnectorConfig {
            id: "local-teams-mock".to_string(),
            name: "QA Triage Teams Mock".to_string(),
            kind: ConnectorKind::MsTeamsWebhook,
            channel_label: "#qa-triage".to_string(),
            url_secret_slot: "teams_mock_url".to_string(),
            bearer_secret_slot: None,
            enabled: true,
            created_at_ms: 1_700_000_000_000,
        };
        upsert_connector_at(
            &env.connectors_json,
            &env.secrets_dir,
            cfg,
            Some(&webhook_url),
            None,
        )
        .expect("upsert connector with DPAPI secret");

        // Verify connectors.json never contains the webhook URL in plaintext.
        let raw_metadata = fs::read_to_string(&env.connectors_json).expect("read connectors.json");
        assert!(!raw_metadata.contains(&webhook_url));

        // Verify prepare_notification blocks planted secrets before issuing a ticket.
        let blocked = prepare_notification_with_store(
            &mut store,
            &env.connectors_json,
            &env.secrets_dir,
            "local-teams-mock",
            "Leaked secret test",
            "Contains ghp_1234567890abcdefXYZ token",
            &["DEF-0001".to_string()],
        );
        assert_eq!(blocked.unwrap_err(), SECRET_GATE_BLOCKED_ERR);

        // Prepare valid notification -> get 120s single-use token -> confirm & send!
        let preview = prepare_notification_with_store(
            &mut store,
            &env.connectors_json,
            &env.secrets_dir,
            "local-teams-mock",
            "QA Sprint Gate — 1 Critical Defect",
            "Order discount oracle detected rounding mismatch on synthetic checkout.",
            &["DEF-0001".to_string()],
        )
        .expect("prepare clean notification");
        assert!(preview.token > 0);
        assert_eq!(
            preview.expires_at_ms - preview.issued_at_ms,
            APPROVAL_TTL_MS
        );

        let changed = prepare_notification_with_store(
            &mut store,
            &env.connectors_json,
            &env.secrets_dir,
            "local-teams-mock",
            "QA Sprint Gate",
            "Synthetic defect summary",
            &[],
        )
        .expect("prepare before changing destination");
        save_secret_slot_at(
            &env.secrets_dir,
            "teams_mock_url",
            "http://127.0.0.1:1/changed",
        )
        .expect("change destination");
        let err = confirm_and_send_with_store(
            &mut store,
            &env.connectors_json,
            &env.secrets_dir,
            &env.audit_jsonl,
            changed.token,
        )
        .expect_err("changed destination must be refused");
        assert!(err.contains("destination changed after preview"));
        save_secret_slot_at(&env.secrets_dir, "teams_mock_url", &webhook_url)
            .expect("restore approved destination");

        let receipt = confirm_and_send_with_store(
            &mut store,
            &env.connectors_json,
            &env.secrets_dir,
            &env.audit_jsonl,
            preview.token,
        )
        .expect("confirm and dispatch notification");
        assert_eq!(receipt.http_status, 200);
        assert_eq!(receipt.connector_id, "local-teams-mock");

        let captured_http = server_handle.join().expect("join mock webhook server");
        assert!(captured_http.contains("POST /webhook/qa-triage HTTP/1.1"));
        assert!(captured_http.contains("AdaptiveCard"));
        assert!(captured_http.contains("DEF-0001"));

        // Reusing the same single-use token MUST fail with REFUSED_UNCONFIRMED!
        let replay_err = confirm_and_send_with_store(
            &mut store,
            &env.connectors_json,
            &env.secrets_dir,
            &env.audit_jsonl,
            preview.token,
        )
        .expect_err("single-use token replay must fail");
        assert!(replay_err.starts_with(REFUSED_UNCONFIRMED_ERR));
        assert!(env.audit_jsonl.is_file());
    }
}
