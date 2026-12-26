//! Synthetic 60-page BA + 100 user stories + defect/Jira hybrid RAG benchmark and resilience tests.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
use ui_automation::run_progress::RunProgress;
use ui_automation::workspace;
use ui_automation::workspace::report_knowledge::{
    ReportKind,
    chunker::MAX_CHUNK_TOKENS,
    embedding::embed_batch_for_loopback_test,
    get_coverage, import_report, import_report_with_embedder,
    progressive::{analyze_ba_document_coverage, find_similar_defects_or_jira},
    retrieval::{SearchConfig, SearchStrategy},
    search_with_config, search_with_progress,
};

fn root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn register(name: &str) -> String {
    let dir = root().join("target").join("rag-benchmark-tests").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    workspace::register(&dir).unwrap().id().to_string()
}

#[test]
fn semantic_without_report_vectors_uses_local_keyword_results() {
    let id = register("semantic-keyword-fallback");
    import_report(
        &id,
        "purchase-policy.md",
        ReportKind::BusinessAnalysis,
        "# Purchasing\nBR-42: Reject orders below 100 units.",
        false,
    )
    .unwrap();
    let result = search_with_config(
        &id,
        "orders",
        &SearchConfig {
            strategy: SearchStrategy::Semantic,
            current_only: true,
            ..SearchConfig::default()
        },
        &RunProgress::default(),
    )
    .unwrap();

    assert_eq!(result.mode_used, "keyword_only");
    assert!(
        result
            .fallback_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("No valid report vectors"))
    );
    assert_eq!(result.coverage.valid_vectors, 0);
    assert_eq!(result.coverage.api_requests, 0);
    assert_eq!(result.hits.len(), 1);
    assert!(
        result.hits[0]
            .text
            .contains("Reject orders below 100 units")
    );
    assert_eq!(result.hits[0].cosine_similarity, None);
}

#[test]
fn offline_paraphrases_outrank_lexical_decoys_with_cached_vectors() {
    let id = register("paraphrase-decoy");
    let cases = [
        (
            "Can warehouse staff free up items held for an abandoned basket?",
            "reservation-policy.md",
            "Warehouse policy: Release reserved stock after a shopper leaves checkout inactive for thirty minutes.",
            "basket-training.md",
            "Warehouse staff use empty items held in an abandoned basket for training. Free up the basket rack after each lesson.",
        ),
        (
            "Can billing staff take back a receipt emailed to the wrong customer?",
            "receipt-policy.md",
            "Billing policy: Revoke the payment confirmation link following misdelivery to an unintended recipient.",
            "receipt-training.md",
            "Billing staff rehearse a receipt emailed to the wrong customer. Take back the sample printout afterward.",
        ),
    ];
    // Hand-authored vectors model semantic relevance independently of lexical overlap.
    let vector = |axis| {
        let mut values = vec![0.0_f32; 768];
        values[axis] = 1.0;
        values
    };
    let db_path = root().join(format!(".qa-data/report-knowledge/{id}.sqlite3"));
    for (index, &(query, relevant, policy, decoy, training)) in cases.iter().enumerate() {
        for (name, content, axis) in [(relevant, policy, index), (decoy, training, index + 2)] {
            import_report_with_embedder(&id, name, ReportKind::Other, content, true, |texts| {
                Ok(texts.iter().map(|_| vector(axis)).collect())
            })
            .unwrap();
        }
        use sha2::{Digest, Sha256};
        let digest = format!("{:x}", Sha256::digest(query.as_bytes()));
        let bytes: Vec<u8> = vector(index)
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        rusqlite::Connection::open(&db_path)
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO query_vector(model, query_sha256, vector, dimensions)
                 VALUES ('gemini-embedding-001', ?1, ?2, 768)",
                rusqlite::params![digest, bytes],
            )
            .unwrap();
    }
    let before = get_coverage(&id).unwrap();

    for (query, relevant, _, decoy, _) in cases {
        for (strategy, expected_first, expected_mode) in [
            (SearchStrategy::Keyword, decoy, "keyword_only"),
            (SearchStrategy::Semantic, relevant, "vector_ready"),
            (SearchStrategy::Hybrid, relevant, "vector_ready"),
        ] {
            let result = search_with_config(
                &id,
                query,
                &SearchConfig {
                    strategy,
                    current_only: true,
                    ..SearchConfig::default()
                },
                &RunProgress::default(),
            )
            .unwrap();
            assert_eq!(result.mode_used, expected_mode, "{strategy:?}: {query}");
            assert!(result.fallback_reason.is_none(), "{strategy:?}: {query}");
            let first = result.hits.first().expect("expected a ranked passage");
            assert_eq!(first.name, expected_first, "{strategy:?}: {query}");
            assert_eq!(
                first.cosine_similarity,
                (strategy != SearchStrategy::Keyword).then_some(1.0)
            );
            if strategy == SearchStrategy::Semantic {
                assert_eq!(result.hits.len(), 1);
            }
        }
    }
    let after = get_coverage(&id).unwrap();
    assert_eq!(after.cache_hits, before.cache_hits + 2 * cases.len());
    assert_eq!(after.api_requests, before.api_requests);
}

/// Deterministic 768-dimensional synthetic semantic projection based on domain topic clusters,
/// allowing offline Recall@5, Recall@10, and MRR evaluation without live Gemini calls.
fn synthetic_topic_vector(text: &str) -> Vec<f32> {
    let lower = text.to_ascii_lowercase();
    let mut vec = vec![0.0_f32; 768];
    let topics: &[(&[&str], usize)] = &[
        (
            &[
                "refund",
                "chargeback",
                "return",
                "br-001",
                "err_refund_422",
                "/api/v1/refunds",
            ],
            0,
        ),
        (
            &[
                "invoice",
                "tax",
                "vat",
                "billing",
                "pdf",
                "fr-014",
                "total_amount_cents",
            ],
            32,
        ),
        (
            &[
                "login",
                "mfa",
                "session",
                "oauth",
                "token",
                "nfr-005",
                "auth_session_expired",
            ],
            64,
        ),
        (
            &[
                "inventory",
                "stock",
                "warehouse",
                "reservation",
                "us-042",
                "reserve_stock",
            ],
            96,
        ),
        (
            &[
                "shipping", "carrier", "tracking", "customs", "dispatch", "br-028",
            ],
            128,
        ),
        (
            &["coupon", "promo", "loyalty", "discount", "points", "vr-019"],
            160,
        ),
        (
            &["audit", "compliance", "gdpr", "retention", "pii", "nfr-012"],
            192,
        ),
        (
            &[
                "webhook",
                "retry",
                "idempotency",
                "dlq",
                "timeout",
                "http_429",
            ],
            224,
        ),
        (
            &["jira-901", "duplicate", "timeout", "checkout", "gateway"],
            256,
        ),
    ];
    for (keywords, base) in topics {
        let mut weight = 0.0_f32;
        for kw in *keywords {
            if lower.contains(kw) {
                weight += 1.0;
            }
        }
        if weight > 0.0 {
            for i in 0..8 {
                vec[base + i] += weight;
            }
        }
    }
    // Small baseline component so vectors are always valid non-zero unit-ish vectors.
    vec[760] = 0.05;
    let norm = vec
        .iter()
        .map(|v| (*v as f64) * (*v as f64))
        .sum::<f64>()
        .sqrt();
    if norm > 0.0 {
        for v in &mut vec {
            *v = ((*v as f64) / norm) as f32;
        }
    }
    vec
}

fn build_60_page_ba_report() -> String {
    let mut doc =
        String::from("Document Version: 3.1\n# Enterprise Order & Billing Specification\n\n");
    let domains = [
        (
            "Refunds & Chargebacks",
            "BR-001",
            "FR-001",
            "ERR_REFUND_422",
            "/api/v1/refunds",
            "refund_eligibility_days",
        ),
        (
            "Invoicing & Tax Calculation",
            "BR-014",
            "FR-014",
            "ERR_TAX_409",
            "/api/v1/invoices",
            "total_amount_cents",
        ),
        (
            "Authentication & MFA",
            "BR-025",
            "FR-025",
            "AUTH_SESSION_EXPIRED",
            "/api/v1/auth/mfa",
            "session_ttl_seconds",
        ),
        (
            "Inventory & Reservations",
            "BR-042",
            "FR-042",
            "ERR_STOCK_410",
            "/api/v1/inventory/reserve",
            "reserved_qty",
        ),
        (
            "Shipping & Customs",
            "BR-058",
            "FR-058",
            "ERR_CARRIER_503",
            "/api/v1/shipments",
            "tracking_number",
        ),
        (
            "Coupons & Loyalty",
            "BR-069",
            "FR-069",
            "ERR_COUPON_400",
            "/api/v1/promotions",
            "loyalty_points_balance",
        ),
        (
            "Audit & GDPR Retention",
            "BR-081",
            "FR-081",
            "ERR_AUDIT_500",
            "/api/v1/audit/export",
            "retention_days",
        ),
        (
            "Webhooks & Idempotency",
            "BR-095",
            "FR-095",
            "HTTP_429",
            "/api/v1/webhooks",
            "idempotency_key",
        ),
    ];
    // 60 sections (~1 page each, ~180KB total, ~50-60 pages).
    for page in 1..=60 {
        let (title, br, fr, err_code, endpoint, field) = domains[(page - 1) % domains.len()];
        doc.push_str(&format!(
            "## Section {page}: {title} (Part {page})\n\
             {br}-{page:02}: Business rule for {title} cycle {page}. Cross-reference {fr}-{page:02}.\n\
             Precondition: Caller holds valid workspace scope and `{field}` is positive.\n\
             Postcondition: State transition is persisted atomically in SQLite.\n\
             Validation Rule VR-{page:02}: Reject malformed payloads at `{endpoint}` with `{err_code}`.\n\
             Exception Scenario: If downstream times out, preserve prior state and log `{err_code}`.\n\
             Acceptance Criteria:\n\
             Given a valid {title} request #{page} with `{field}` populated\n\
             When `{endpoint}` processes the transaction\n\
             Then the ledger records `{br}-{page:02}` and returns HTTP 200.\n\n\
             | Rule ID | Endpoint | Field | Error Code |\n\
             | --- | --- | --- | --- |\n\
             | {br}-{page:02} | {endpoint} | {field} | {err_code} |\n\n"
        ));
        for p in 1..=6 {
            doc.push_str(&format!(
                "Detail paragraph {page}.{p}: Operational guidance for {title} ensuring deterministic verification, \
                 auditability, and strict isolation across tenants for {br}-{page:02}.\n"
            ));
        }
        doc.push('\n');
    }
    doc
}

fn build_100_user_stories() -> String {
    let mut doc = String::from("Version: 1.8\n# 100 Synthetic User Stories\n\n");
    for i in 1..=100 {
        let has_ac = i != 99; // Deliberately omit AC on US-099 to test missing-AC detection.
        doc.push_str(&format!(
            "## US-{i:03}: Synthetic Story {i}\n\
             US-{i:03}: As a QA engineer, I want to verify workflow step {i} against BR-{:03} so that regressions are caught.\n",
            ((i - 1) % 60) + 1
        ));
        if has_ac {
            doc.push_str(&format!(
                "Acceptance Criteria:\n\
                 Given story US-{i:03} precondition is met\n\
                 When action_{i} executes\n\
                 Then outcome_{i} is recorded with status PASS.\n\n"
            ));
        } else {
            doc.push_str("Notes: Pending stakeholder clarification.\n\n");
        }
    }
    doc
}

#[test]
fn sixty_page_ba_and_hundred_stories_hybrid_benchmark() {
    let id = register("bench-60p");
    let ba_doc = build_60_page_ba_report();
    let stories_doc = build_100_user_stories();
    let defects_doc = "\
# Historical Defects & Jira Tickets\n\
## JIRA-901: Checkout gateway HTTP_429 retry storm\n\
Similar to webhook idempotency timeout during peak load on /api/v1/webhooks.\n\
## JIRA-902: Unrelated dark theme contrast issue in settings modal\n\
Border color in SettingsView appears dim on 4K displays.\n";

    let embed_calls = AtomicUsize::new(0);
    let t_index = Instant::now();
    let r1 = import_report_with_embedder(
        &id,
        "enterprise-ba-60p.md",
        ReportKind::BusinessAnalysis,
        &ba_doc,
        true,
        |texts| {
            embed_calls.fetch_add(1, Ordering::SeqCst);
            Ok(texts.iter().map(|t| synthetic_topic_vector(t)).collect())
        },
    )
    .unwrap();
    let r2 = import_report_with_embedder(
        &id,
        "user-stories-100.md",
        ReportKind::UserStories,
        &stories_doc,
        true,
        |texts| {
            embed_calls.fetch_add(1, Ordering::SeqCst);
            Ok(texts.iter().map(|t| synthetic_topic_vector(t)).collect())
        },
    )
    .unwrap();
    let _r3 = import_report_with_embedder(
        &id,
        "jira-defects.md",
        ReportKind::Other,
        defects_doc,
        true,
        |texts| {
            embed_calls.fetch_add(1, Ordering::SeqCst);
            Ok(texts.iter().map(|t| synthetic_topic_vector(t)).collect())
        },
    )
    .unwrap();
    let index_ms = t_index.elapsed().as_millis();

    assert!(
        r1.chunks > 64,
        "60-page BA must exceed legacy 64-chunk limit, got {}",
        r1.chunks
    );
    assert!(r2.chunks >= 30);

    // Unchanged re-import must require ZERO new embedding calls.
    let calls_before = embed_calls.load(Ordering::SeqCst);
    let _ = import_report_with_embedder(
        &id,
        "enterprise-ba-60p.md",
        ReportKind::BusinessAnalysis,
        &ba_doc,
        true,
        |_| panic!("Unchanged document must require zero embedding calls"),
    )
    .unwrap();
    assert_eq!(embed_calls.load(Ordering::SeqCst), calls_before);

    // Switching chat provider must NOT trigger reindexing.
    ui_automation::agent::provider::set_studio_provider_override(
        ui_automation::agent::provider::ProviderKind::OpenAi,
        Some("gpt-4o".into()),
        None,
        false,
    );
    let cov_after_switch = get_coverage(&id).unwrap();
    assert_eq!(cov_after_switch.readiness, "Ready");
    assert_eq!(
        cov_after_switch.valid_vectors,
        cov_after_switch.total_chunks
    );

    // Seed query vectors in SQLite so Semantic & Hybrid strategies run offline with 0 live API calls.
    {
        let db_path = root().join(format!(".qa-data/report-knowledge/{id}.sqlite3"));
        let db = rusqlite::Connection::open(&db_path).unwrap();
        use sha2::{Digest, Sha256};
        for q in [
            "BR-001-01 ERR_REFUND_422 /api/v1/refunds",
            "total_amount_cents /api/v1/invoices ERR_TAX_409",
            "AUTH_SESSION_EXPIRED session_ttl_seconds",
            "US-042 action_42 outcome_42",
            "HTTP_429 idempotency_key /api/v1/webhooks",
            "JIRA-901 checkout gateway timeout",
        ] {
            let digest = format!("{:x}", Sha256::digest(q.trim().as_bytes()));
            let vec_bytes: Vec<u8> = synthetic_topic_vector(q)
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            db.execute(
                "INSERT OR REPLACE INTO query_vector(model, query_sha256, vector, dimensions) VALUES ('gemini-embedding-001', ?1, ?2, 768)",
                rusqlite::params![digest, vec_bytes],
            )
            .unwrap();
        }
    }

    // Benchmark queries: (query, expected_substring)
    let queries = [
        ("BR-001-01 ERR_REFUND_422 /api/v1/refunds", "BR-001-01"),
        (
            "total_amount_cents /api/v1/invoices ERR_TAX_409",
            "ERR_TAX_409",
        ),
        (
            "AUTH_SESSION_EXPIRED session_ttl_seconds",
            "AUTH_SESSION_EXPIRED",
        ),
        ("US-042 action_42 outcome_42", "US-042"),
        (
            "HTTP_429 idempotency_key /api/v1/webhooks",
            "idempotency_key",
        ),
        ("JIRA-901 checkout gateway timeout", "JIRA-901"),
    ];

    let eval_strategy = |strategy: SearchStrategy| -> (f64, f64, f64, u128) {
        let mut hits_at_5 = 0usize;
        let mut hits_at_10 = 0usize;
        let mut mrr_sum = 0.0_f64;
        let t0 = Instant::now();
        for (q, expected) in &queries {
            let cfg = SearchConfig {
                strategy,
                keyword_candidates: 20,
                semantic_candidates: 20,
                final_results: 10,
                rrf_k: 60,
                current_only: true,
            };
            let res = search_with_config(&id, q, &cfg, &RunProgress::default()).unwrap();
            if let Some(pos) = res.hits.iter().position(|h| h.text.contains(expected)) {
                if pos < 5 {
                    hits_at_5 += 1;
                }
                if pos < 10 {
                    hits_at_10 += 1;
                }
                mrr_sum += 1.0 / ((pos + 1) as f64);
            }
        }
        let n = queries.len() as f64;
        (
            hits_at_5 as f64 / n,
            hits_at_10 as f64 / n,
            mrr_sum / n,
            t0.elapsed().as_millis(),
        )
    };

    let (r5_kw, r10_kw, mrr_kw, lat_kw) = eval_strategy(SearchStrategy::Keyword);
    let (r5_sem, r10_sem, mrr_sem, lat_sem) = eval_strategy(SearchStrategy::Semantic);
    let (r5_hyb, r10_hyb, mrr_hyb, lat_hyb) = eval_strategy(SearchStrategy::Hybrid);
    assert!(
        r5_kw >= 0.8,
        "Keyword Recall@5 should be >= 0.8, got {r5_kw}"
    );
    assert!(
        r10_kw >= 0.8,
        "Keyword Recall@10 should be >= 0.8, got {r10_kw}"
    );
    assert!(mrr_kw >= 0.7, "Keyword MRR should be >= 0.7, got {mrr_kw}");
    assert!(
        r5_hyb >= 0.8,
        "Hybrid Recall@5 should be >= 0.8, got {r5_hyb}"
    );
    assert!(
        r10_hyb >= 0.8,
        "Hybrid Recall@10 should be >= 0.8, got {r10_hyb}"
    );
    assert!(mrr_hyb >= 0.7, "Hybrid MRR should be >= 0.7, got {mrr_hyb}");

    // Verify query cache hit counter incremented on cached semantic/hybrid queries.
    let cov_cached = get_coverage(&id).unwrap();
    assert!(cov_cached.cache_hits >= queries.len());

    // Check SQLite storage size.
    let db_path = root().join(format!(".qa-data/report-knowledge/{id}.sqlite3"));
    let sqlite_bytes = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
    assert!(sqlite_bytes > 0);

    // Progressive BA coverage must detect missing acceptance criteria on US-099 and unprocessed sections.
    let prog =
        analyze_ba_document_coverage(&id, &["Section 1: Refunds & Chargebacks (Part 1)".into()])
            .unwrap();
    assert!(prog.total_sections >= 60);
    assert!(!prog.unprocessed_sections.is_empty());
    assert!(
        prog.missing_acceptance_criteria
            .iter()
            .any(|s| s.contains("US-099"))
    );

    // Defect/Jira similarity must require human confirmation and never auto-close.
    let sim =
        find_similar_defects_or_jira(&id, "JIRA-901 gateway HTTP_429", SearchStrategy::Hybrid, 5)
            .unwrap();
    assert!(!sim.is_empty());
    assert!(
        sim.iter()
            .all(|s| s.requires_human_confirmation && !s.auto_close_allowed)
    );

    eprintln!(
        "BENCHMARK: index_ms={index_ms}, chunks={}, sqlite_bytes={sqlite_bytes}, api_batches={}, cache_hits={}, kw(R@5={r5_kw:.2},R@10={r10_kw:.2},MRR={mrr_kw:.2},ms={lat_kw}), sem(R@5={r5_sem:.2},R@10={r10_sem:.2},MRR={mrr_sem:.2},ms={lat_sem}), hyb(R@5={r5_hyb:.2},R@10={r10_hyb:.2},MRR={mrr_hyb:.2},ms={lat_hyb})",
        cov_after_switch.total_chunks,
        embed_calls.load(Ordering::SeqCst),
        cov_cached.cache_hits,
    );
}

#[test]
fn handles_http_429_retry_after_and_invalid_key_safely() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let calls = AtomicUsize::new(0);
    let calls_ref = &calls;

    std::thread::scope(|s| {
        s.spawn(move || {
            for stream in listener.incoming().take(3) {
                let mut stream = stream.unwrap();
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let n = calls_ref.fetch_add(1, Ordering::SeqCst);
                let resp = if n == 0 {
                    "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                } else if n == 1 {
                    let vec_json = format!(
                        "{{\"embeddings\":[{{\"values\":{}}}]}}",
                        serde_json::to_string(&vec![0.1_f32; 768]).unwrap()
                    );
                    let full = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        vec_json.len(),
                        vec_json
                    );
                    stream.write_all(full.as_bytes()).unwrap();
                    continue;
                } else {
                    "HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                };
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let base_url = format!("http://{addr}/v1beta");
        let secret_key = "SUPER_SECRET_KEY_DO_NOT_LEAK";
        let (vecs, reqs) = embed_batch_for_loopback_test(
            &base_url,
            secret_key,
            &["Test passage".into()],
            false,
            2,
        )
        .unwrap();
        assert_eq!(vecs.len(), 1);
        assert_eq!(reqs, 2);

        let err = embed_batch_for_loopback_test(
            &base_url,
            secret_key,
            &["Test passage".into()],
            false,
            2,
        )
        .unwrap_err();
        assert!(
            !err.contains(secret_key),
            "API key must never appear in error messages"
        );
        assert!(err.contains("401/403"));
    });
}

#[test]
fn workspace_isolation_and_offline_keyword_preservation() {
    let ws_a = register("iso-ws-a");
    let ws_b = register("iso-ws-b");
    let _ = import_report(
        &ws_a,
        "secret-a.md",
        ReportKind::BusinessAnalysis,
        "# Confidential A\nToken ALPHA_991 belongs only to workspace A.",
        false,
    )
    .unwrap();
    let hits_b = search_with_progress(&ws_b, "ALPHA_991", false, &RunProgress::default()).unwrap();
    assert!(
        hits_b.is_empty(),
        "Workspace B must never see Workspace A reports"
    );
    let hits_a = search_with_progress(&ws_a, "ALPHA_991", false, &RunProgress::default()).unwrap();
    assert_eq!(hits_a.len(), 1);
    const { assert!(MAX_CHUNK_TOKENS < 2_048) };
}
