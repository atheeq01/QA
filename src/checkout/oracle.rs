use super::pricing::{Cart, MUTATIONS, Quote, price};
use serde::Serialize;
use std::time::Instant;

fn cart(s: i64, q: u32, member: bool, coupon: bool, express: bool, zone: u8) -> Cart {
    Cart {
        subtotal_minor: s,
        quantity: q,
        member,
        coupon,
        express,
        zone,
    }
}

fn same_result(a: &Result<Quote, String>, b: &Result<Quote, String>) -> bool {
    match (a, b) {
        (Ok(x), Ok(y)) => {
            x.discount_minor == y.discount_minor
                && x.shipping_minor == y.shipping_minor
                && x.tax_minor == y.tax_minor
                && x.total_minor == y.total_minor
        }
        (Err(_), Err(_)) => true,
        _ => false,
    }
}

/// Independent specification oracle for checkout pricing (`requirements.md`).
pub fn oracle(c: &Cart) -> Result<Quote, String> {
    if !(1..=10_000_000).contains(&c.subtotal_minor) {
        return Err(format!("invalid subtotal_minor: {}", c.subtotal_minor));
    }
    if !(1..=1_000).contains(&c.quantity) {
        return Err(format!("invalid quantity: {}", c.quantity));
    }
    let (base_shipping, tax_rate) = match c.zone {
        1 => (500_i64, 8_i64),
        2 => (1_200_i64, 10_i64),
        3 => (2_500_i64, 12_i64),
        z => return Err(format!("invalid zone: {z}")),
    };
    let bulk_pct = if c.quantity >= 10 {
        5
    } else if c.quantity >= 5 {
        2
    } else {
        0
    };
    let member_pct = if c.member { 5 } else { 0 };
    let coupon_pct = if c.coupon && c.subtotal_minor >= 2_000 {
        10
    } else {
        0
    };
    let capped_rate = (bulk_pct + member_pct + coupon_pct).min(15);
    let discount_minor = (c.subtotal_minor * capped_rate) / 100;
    let discounted_subtotal = c.subtotal_minor - discount_minor;
    let shipping_minor = if discounted_subtotal >= 10_000 && !c.express && c.zone != 3 {
        0
    } else {
        base_shipping + if c.express { 1_000 } else { 0 }
    };
    let tax_minor = ((discounted_subtotal + shipping_minor) * tax_rate) / 100;
    let total_minor = discounted_subtotal + shipping_minor + tax_minor;
    Ok(Quote {
        discount_minor,
        shipping_minor,
        tax_minor,
        total_minor,
    })
}

fn smoke_cases() -> [(Cart, (i64, i64, i64, i64)); 5] {
    [
        (cart(1_000, 1, false, false, false, 1), (0, 500, 120, 1_620)),
        (
            cart(12_000, 10, true, true, false, 1),
            (1_800, 0, 816, 11_016),
        ),
        (
            cart(2_000, 5, false, true, true, 2),
            (240, 2_200, 396, 4_356),
        ),
        (
            cart(20_000, 1, false, false, false, 3),
            (0, 2_500, 2_700, 25_200),
        ),
        (cart(105, 5, false, false, false, 1), (2, 500, 48, 651)),
    ]
}

/// Deterministic boundary corpus with size strictly less than 1000.
pub fn boundary_corpus() -> Vec<Cart> {
    let mut out: Vec<Cart> = smoke_cases().into_iter().map(|(c, _)| c).collect();
    for (s, q, m, cp, e, z) in [
        (10_000, 1, true, false, false, 1),
        (10_000, 1, false, false, false, 1),
        (1_999, 1, false, true, false, 1),
        (2_000, 1, false, true, false, 1),
        (10_000, 1, false, false, true, 1),
        (2_000, 10, true, true, false, 1),
        (10_526, 1, true, false, false, 1),
        (11_765, 10, true, true, false, 1),
        (0, 1, false, false, false, 1),
        (-1, 1, false, false, false, 1),
        (10_000_001, 1, false, false, false, 1),
        (1_000, 0, false, false, false, 1),
        (1_000, 1_001, false, false, false, 1),
        (1_000, 1, false, false, false, 0),
        (1_000, 1, false, false, false, 4),
        (1_000, 1, false, false, false, 255),
    ] {
        out.push(cart(s, q, m, cp, e, z));
    }
    for s in [105, 1_999, 2_000, 10_000, 10_527] {
        for q in [1, 4, 5, 9, 10] {
            for z in [1, 2, 3] {
                for b in 0..8_u8 {
                    out.push(cart(s, q, b & 1 != 0, b & 2 != 0, b & 4 != 0, z));
                }
            }
        }
    }
    for s in [1, 10_000_000] {
        for q in [1, 1_000] {
            for z in [1, 3] {
                for b in [false, true] {
                    out.push(cart(s, q, b, b, b, z));
                }
            }
        }
    }
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct Exclusion {
    pub mutant: String,
    pub equivalence_reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WrongOutput {
    pub index: usize,
    pub cart: String,
    pub expected: String,
    pub actual: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct EvaluationReport {
    pub corpus_size: usize,
    pub total_mutants: usize,
    pub exclusions: Vec<Exclusion>,
    pub effective_denominator: usize,
    pub killed_mutants: usize,
    pub survived_mutants: Vec<String>,
    pub elapsed_ms: u128,
    pub smoke_cases_label: &'static str,
    pub smoke_cases_total: usize,
    pub smoke_cases_passed: usize,
    pub smoke_mutants_killed: usize,
    pub baseline_wrong_outputs: usize,
    pub baseline_failures: Vec<WrongOutput>,
}

/// Evaluates baseline implementation and all mutants against the oracle and boundary corpus.
pub fn evaluate() -> EvaluationReport {
    let start = Instant::now();
    let corpus = boundary_corpus();
    let smoke = smoke_cases();
    let smoke_cases_total = smoke.len();
    let smoke_expected = |(d, s, t, total)| {
        Ok(Quote {
            discount_minor: d,
            shipping_minor: s,
            tax_minor: t,
            total_minor: total,
        })
    };
    let smoke_cases_passed = smoke
        .iter()
        .filter(|(cart, expected)| same_result(&price(cart, None), &smoke_expected(*expected)))
        .count();
    let smoke_mutants_killed = MUTATIONS
        .iter()
        .filter(|mutation| {
            smoke.iter().any(|(cart, expected)| {
                !same_result(&price(cart, Some(**mutation)), &smoke_expected(*expected))
            })
        })
        .count();

    let mut baseline_failures = Vec::new();
    for (index, c) in corpus.iter().enumerate() {
        let (expected, actual) = (oracle(c), price(c, None));
        if !same_result(&expected, &actual) {
            baseline_failures.push(WrongOutput {
                index,
                cart: format!("{c:?}"),
                expected: format!("{expected:?}"),
                actual: format!("{actual:?}"),
            });
        }
    }

    let total_mutants = MUTATIONS.len();
    let exclusions = Vec::new(); // Never exclude merely undetected; only proven equivalent.
    let effective_denominator = total_mutants - exclusions.len();
    let mut killed_mutants = 0;
    let mut survived_mutants = Vec::new();
    for m in MUTATIONS.iter() {
        if corpus
            .iter()
            .any(|c| !same_result(&oracle(c), &price(c, Some(*m))))
        {
            killed_mutants += 1;
        } else {
            survived_mutants.push(format!("{m:?}"));
        }
    }

    EvaluationReport {
        corpus_size: corpus.len(),
        total_mutants,
        exclusions,
        effective_denominator,
        killed_mutants,
        survived_mutants,
        elapsed_ms: start.elapsed().as_millis(),
        smoke_cases_label: "five_hand_authored_checkout_smoke_cases",
        smoke_cases_total,
        smoke_cases_passed,
        smoke_mutants_killed,
        baseline_wrong_outputs: baseline_failures.len(),
        baseline_failures,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quote((d, s, t, tot): (i64, i64, i64, i64)) -> Result<Quote, String> {
        Ok(Quote {
            discount_minor: d,
            shipping_minor: s,
            tax_minor: t,
            total_minor: tot,
        })
    }

    #[test]
    fn concrete_examples_match_oracle_and_baseline() {
        for (c, q) in smoke_cases() {
            let exp = quote(q);
            assert!(same_result(&oracle(&c), &exp), "oracle mismatch for {c:?}");
            assert!(
                same_result(&price(&c, None), &exp),
                "baseline mismatch for {c:?}"
            );
        }
    }

    #[test]
    fn distinguishing_boundaries_match_oracle() {
        let cases = [
            (
                cart(10_000, 1, true, false, false, 1),
                (500, 500, 800, 10_800),
            ),
            (cart(10_000, 1, false, false, false, 1), (0, 0, 800, 10_800)),
            (cart(1_999, 1, false, true, false, 1), (0, 500, 199, 2_698)),
            (
                cart(2_000, 1, false, true, false, 1),
                (200, 500, 184, 2_484),
            ),
            (
                cart(10_000, 1, false, false, true, 1),
                (0, 1_500, 920, 12_420),
            ),
            (
                cart(2_000, 10, true, true, false, 1),
                (300, 500, 176, 2_376),
            ),
        ];
        for (c, q) in cases {
            assert!(
                same_result(&oracle(&c), &quote(q)),
                "oracle boundary mismatch for {c:?}"
            );
        }
    }

    #[test]
    fn corpus_properties_and_evaluation() {
        let c1 = boundary_corpus();
        let c2 = boundary_corpus();
        assert!(
            !c1.is_empty() && c1.len() < 1000,
            "corpus size {} out of bounds",
            c1.len()
        );
        assert_eq!(c1.len(), c2.len());
        let report = evaluate();
        assert_eq!(report.corpus_size, c1.len());
        assert_eq!(
            report.effective_denominator,
            report.total_mutants - report.exclusions.len()
        );
        assert_eq!(
            report.baseline_wrong_outputs, 0,
            "baseline wrong outputs: {:?}",
            report.baseline_failures
        );
        assert_eq!(
            report.killed_mutants, report.effective_denominator,
            "survived: {:?}",
            report.survived_mutants
        );
    }
}
