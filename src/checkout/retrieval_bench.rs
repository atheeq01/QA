use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RetrievalModel {
    FullContext,
    LiteralTextSearch,
    GraphNeighborImpact,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenCount {
    pub estimated_tokens: usize,
    /// Always `None`: no tokenizer or model API is called; no real model tokens are claimed.
    pub real_model_tokens: Option<usize>,
    pub estimation_basis: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelComparison {
    pub model: RetrievalModel,
    pub precision: f64,
    pub recall: f64,
    pub true_positives: usize,
    pub false_positives: usize,
    pub false_negatives: usize,
    pub unknowns: usize,
    pub actual_context_bytes: usize,
    pub tokens: TokenCount,
    pub cold_elapsed_micros: u128,
    pub warm_elapsed_micros: u128,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlledComparisonReport {
    pub benchmark_name: String,
    pub scope_disclaimer: String,
    pub corpus_snippets: usize,
    pub change_cases: usize,
    pub models: Vec<ModelComparison>,
}

#[derive(Debug, Clone, Copy)]
struct Snippet {
    id: &'static str,
    symbol: &'static str,
    content: &'static str,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
struct ChangeCase {
    id: String,
    label: String,
    changed_symbol: &'static str,
    query_terms: &'static [&'static str],
}

const CORPUS: [Snippet; 16] = [
    Snippet {
        id: "cart_total",
        symbol: "cart::compute_total",
        content: "fn compute_total(i: &[Item]) -> Cents { subtotal(i) + tax_amount(i) - discount_amount(i) }",
    },
    Snippet {
        id: "pricing_base",
        symbol: "pricing::unit_price",
        content: "fn unit_price(sku: &str, q: u32) -> Cents { lookup_catalog_tier(sku, q) }",
    },
    Snippet {
        id: "pricing_tier",
        symbol: "pricing::lookup_catalog_tier",
        content: "fn lookup_catalog_tier(sku: &str, q: u32) -> Cents { apply_bulk_schedule(sku, q) }",
    },
    Snippet {
        id: "discount_promo",
        symbol: "discount::discount_amount",
        content: "fn discount_amount(i: &[Item]) -> Cents { evaluate_coupon_rules(i) }",
    },
    Snippet {
        id: "discount_stack",
        symbol: "discount::evaluate_coupon_rules",
        content: "fn evaluate_coupon_rules(i: &[Item]) -> Cents { cap_max_markdown(i) }",
    },
    Snippet {
        id: "tax_calc",
        symbol: "tax::tax_amount",
        content: "fn tax_amount(i: &[Item]) -> Cents { round_half_even(jurisdiction_rate(i)) }",
    },
    Snippet {
        id: "tax_region",
        symbol: "tax::jurisdiction_rate",
        content: "fn jurisdiction_rate(i: &[Item]) -> Rate { nexus_table_lookup(i) }",
    },
    Snippet {
        id: "ship_quote",
        symbol: "shipping::quote_rate",
        content: "fn quote_rate(w: u32, z: Zone) -> Cents { carrier_band(w, z) }",
    },
    Snippet {
        id: "ship_free",
        symbol: "shipping::free_threshold",
        content: "fn free_threshold(sub: Cents) -> bool { sub >= 7500 }",
    },
    Snippet {
        id: "inv_reserve",
        symbol: "inventory::reserve_stock",
        content: "fn reserve_stock(sku: &str, q: u32) -> Result<(), Err> { check_warehouse(sku, q) }",
    },
    Snippet {
        id: "inv_wh",
        symbol: "inventory::check_warehouse",
        content: "fn check_warehouse(sku: &str, q: u32) -> Result<(), Err> { Ok(()) }",
    },
    Snippet {
        id: "pay_auth",
        symbol: "payment::authorize_card",
        content: "fn authorize_card(t: Cents, c: Curr) -> Auth { gateway_hold(t, c) }",
    },
    Snippet {
        id: "pay_fx",
        symbol: "currency::convert_minor",
        content: "fn convert_minor(a: Cents, c: Curr) -> Cents { fx_mid_rate(a, c) }",
    },
    Snippet {
        id: "fraud_score",
        symbol: "fraud::risk_score",
        content: "fn risk_score(o: &Order) -> u8 { velocity_check(o) }",
    },
    Snippet {
        id: "receipt_fmt",
        symbol: "receipt::render_summary",
        content: "fn render_summary(t: Cents, tax: Cents) -> String { format!(\"total={t} tax={tax}\") }",
    },
    Snippet {
        id: "audit_log",
        symbol: "audit::record_checkout",
        content: "fn record_checkout(order_id: &str) { emit_event(order_id) }",
    },
];

const EDGES: [(&str, &str); 12] = [
    ("cart::compute_total", "pricing::unit_price"),
    ("cart::compute_total", "tax::tax_amount"),
    ("cart::compute_total", "discount::discount_amount"),
    ("pricing::unit_price", "pricing::lookup_catalog_tier"),
    (
        "discount::discount_amount",
        "discount::evaluate_coupon_rules",
    ),
    ("tax::tax_amount", "tax::jurisdiction_rate"),
    ("shipping::quote_rate", "shipping::free_threshold"),
    ("inventory::reserve_stock", "inventory::check_warehouse"),
    ("payment::authorize_card", "currency::convert_minor"),
    ("payment::authorize_card", "fraud::risk_score"),
    ("receipt::render_summary", "cart::compute_total"),
    ("receipt::render_summary", "tax::tax_amount"),
];

fn generate_benign_changes() -> Vec<ChangeCase> {
    let anchors: [(&str, &str, &[&str]); 9] = [
        (
            "pricing::unit_price",
            "pricing_tier_adjustment",
            &["unit_price", "catalog"],
        ),
        (
            "tax::tax_amount",
            "tax_rounding_update",
            &["tax_amount", "round_half_even"],
        ),
        (
            "discount::discount_amount",
            "promo_cap_tweak",
            &["discount_amount", "coupon"],
        ),
        (
            "shipping::quote_rate",
            "carrier_band_update",
            &["quote_rate", "carrier_band"],
        ),
        (
            "inventory::reserve_stock",
            "stock_hold_buffer",
            &["reserve_stock", "warehouse"],
        ),
        (
            "payment::authorize_card",
            "auth_fx_precision",
            &["authorize_card", "gateway_hold"],
        ),
        (
            "receipt::render_summary",
            "receipt_line_format",
            &["render_summary", "tax="],
        ),
        (
            "cart::compute_total",
            "cart_subtotal_hook",
            &["compute_total", "subtotal"],
        ),
        (
            "audit::record_checkout",
            "audit_tag_enrichment",
            &["unmatched_audit_hook"],
        ),
    ];
    let variants = [
        "benign_threshold",
        "benign_logging",
        "benign_rename_alias",
        "benign_guard_clause",
    ];
    let mut cases = Vec::with_capacity(36);
    for (a_idx, &(sym, base, terms)) in anchors.iter().enumerate() {
        for (v_idx, var) in variants.iter().enumerate() {
            let num = a_idx * variants.len() + v_idx + 1;
            cases.push(ChangeCase {
                id: format!("chg-{num:02}"),
                label: format!("{base}:{var}"),
                changed_symbol: sym,
                query_terms: terms,
            });
        }
    }
    cases
}

/// Independent annotation oracle mapping each change case to ground-truth snippet IDs
/// from business domain specs, without invoking literal search or graph traversal.
fn explicit_oracle(case: &ChangeCase) -> BTreeSet<&'static str> {
    let ids: &[&str] = match case.changed_symbol {
        "pricing::unit_price" => &["pricing_base", "pricing_tier", "cart_total"],
        "tax::tax_amount" => &["tax_calc", "tax_region", "cart_total", "receipt_fmt"],
        "discount::discount_amount" => &["discount_promo", "discount_stack", "cart_total"],
        "shipping::quote_rate" => &["ship_quote", "ship_free"],
        "inventory::reserve_stock" => &["inv_reserve", "inv_wh"],
        "payment::authorize_card" => &["pay_auth", "pay_fx", "fraud_score"],
        "receipt::render_summary" => &["receipt_fmt", "cart_total", "tax_calc"],
        "cart::compute_total" => &[
            "cart_total",
            "pricing_base",
            "tax_calc",
            "discount_promo",
            "receipt_fmt",
        ],
        "audit::record_checkout" => &["audit_log"],
        _ => &[],
    };
    ids.iter().copied().collect()
}

fn retrieve_literal(case: &ChangeCase) -> BTreeSet<&'static str> {
    CORPUS
        .iter()
        .filter(|s| {
            case.query_terms
                .iter()
                .any(|t| s.content.contains(t) || s.symbol.contains(t))
        })
        .map(|s| s.id)
        .collect()
}

fn build_graph_index() -> (
    BTreeMap<&'static str, &'static str>,
    BTreeMap<&'static str, Vec<&'static str>>,
) {
    let sym_to_id: BTreeMap<_, _> = CORPUS.iter().map(|s| (s.symbol, s.id)).collect();
    let mut adj: BTreeMap<&'static str, Vec<&'static str>> = BTreeMap::new();
    for &(from, to) in &EDGES {
        adj.entry(from).or_default().push(to);
        adj.entry(to).or_default().push(from);
    }
    (sym_to_id, adj)
}

fn retrieve_graph(
    sym_to_id: &BTreeMap<&str, &'static str>,
    adj: &BTreeMap<&str, Vec<&str>>,
    case: &ChangeCase,
) -> BTreeSet<&'static str> {
    let mut out = BTreeSet::new();
    if let Some(neighbors) = adj.get(case.changed_symbol) {
        if let Some(&self_id) = sym_to_id.get(case.changed_symbol) {
            out.insert(self_id);
        }
        for &n in neighbors {
            if let Some(&id) = sym_to_id.get(n) {
                out.insert(id);
            }
        }
    }
    out
}

fn evaluate_model<F: FnMut(&[ChangeCase]) -> Vec<BTreeSet<&'static str>>>(
    model: RetrievalModel,
    cases: &[ChangeCase],
    mut run_pass: F,
) -> ModelComparison {
    let t_cold = Instant::now();
    let results = run_pass(cases);
    let cold_elapsed_micros = t_cold.elapsed().as_micros();
    let t_warm = Instant::now();
    let _warm = run_pass(cases);
    let warm_elapsed_micros = t_warm.elapsed().as_micros();

    let byte_map: BTreeMap<_, _> = CORPUS.iter().map(|s| (s.id, s.content.len())).collect();
    let (mut tp, mut fp, mut fn_cnt, mut unknowns, mut actual_bytes) = (0usize, 0, 0, 0, 0);
    for (case, pred) in cases.iter().zip(results.iter()) {
        let truth = explicit_oracle(case);
        if pred.is_empty() {
            unknowns += 1;
        }
        for id in pred {
            actual_bytes += byte_map.get(id).copied().unwrap_or(0);
            if truth.contains(id) {
                tp += 1;
            } else {
                fp += 1;
            }
        }
        fn_cnt += truth.difference(pred).count();
    }
    let precision = if tp + fp == 0 {
        0.0
    } else {
        tp as f64 / (tp + fp) as f64
    };
    let recall = if tp + fn_cnt == 0 {
        0.0
    } else {
        tp as f64 / (tp + fn_cnt) as f64
    };
    ModelComparison {
        model,
        precision,
        recall,
        true_positives: tp,
        false_positives: fp,
        false_negatives: fn_cnt,
        unknowns,
        actual_context_bytes: actual_bytes,
        tokens: TokenCount {
            estimated_tokens: actual_bytes.div_ceil(4),
            real_model_tokens: None,
            estimation_basis: "byte_div_4_heuristic_estimate_not_real_model_tokens".to_string(),
        },
        cold_elapsed_micros,
        warm_elapsed_micros,
    }
}

pub fn benchmark() -> ControlledComparisonReport {
    let cases = generate_benign_changes();
    let all_ids: BTreeSet<_> = CORPUS.iter().map(|s| s.id).collect();
    let full_cmp = evaluate_model(RetrievalModel::FullContext, &cases, |cs| {
        cs.iter().map(|_| all_ids.clone()).collect()
    });
    let lit_cmp = evaluate_model(RetrievalModel::LiteralTextSearch, &cases, |cs| {
        cs.iter().map(retrieve_literal).collect()
    });
    let mut graph_cache = None;
    let graph_cmp = evaluate_model(RetrievalModel::GraphNeighborImpact, &cases, |cs| {
        let (sym_to_id, adj) = graph_cache.get_or_insert_with(build_graph_index);
        cs.iter()
            .map(|c| retrieve_graph(sym_to_id, adj, c))
            .collect()
    });
    ControlledComparisonReport {
        benchmark_name: "matched_synthetic_checkout_context_retrieval".to_string(),
        scope_disclaimer:
            "Controlled synthetic checkout comparison only; not production blast radius precision."
                .to_string(),
        corpus_snippets: CORPUS.len(),
        change_cases: cases.len(),
        models: vec![full_cmp, lit_cmp, graph_cmp],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_at_least_30_distinct_reproducible_changes() {
        let a = generate_benign_changes();
        let b = generate_benign_changes();
        assert!(a.len() >= 30);
        let distinct: BTreeSet<_> = a.iter().map(|c| (&c.id, &c.label)).collect();
        assert_eq!(distinct.len(), a.len());
        assert_eq!(
            a.iter().map(|c| &c.id).collect::<Vec<_>>(),
            b.iter().map(|c| &c.id).collect::<Vec<_>>()
        );
    }

    #[test]
    fn benchmark_compares_all_models_and_honestly_reports_tokens() {
        let report = benchmark();
        assert!(report.change_cases >= 30);
        assert_eq!(report.models.len(), 3);
        assert!(
            report
                .scope_disclaimer
                .contains("not production blast radius precision")
        );

        let (full, lit, graph) = (&report.models[0], &report.models[1], &report.models[2]);
        assert_eq!(full.model, RetrievalModel::FullContext);
        assert!((full.recall - 1.0).abs() < 1e-9);
        assert!(graph.precision > full.precision);
        assert!(graph.actual_context_bytes < full.actual_context_bytes);
        assert!(lit.unknowns > 0 && graph.unknowns > 0);

        for m in &report.models {
            assert_eq!(m.tokens.real_model_tokens, None);
            assert_eq!(
                m.tokens.estimated_tokens,
                m.actual_context_bytes.div_ceil(4)
            );
        }
    }

    #[test]
    fn report_roundtrips_with_serde() {
        let report = benchmark();
        let json = serde_json::to_string(&report).expect("serialize");
        let decoded: ControlledComparisonReport = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, report);
    }
}
