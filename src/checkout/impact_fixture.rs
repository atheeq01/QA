use super::{release::git, run_dir};
use crate::{
    blast_radius,
    gitops::func_diff::{compare_repo_functions, resolve_commit_oid_local},
    invoice::sha256,
    source_graph::knowledge::{self, RuleBinding},
};
use std::collections::BTreeSet;

const CHANGES: usize = 30;
const UNAFFECTED: usize = 5;

#[test]
fn real_checkout_impact_compares_thirty_annotated_changes_and_five_controls() {
    let dir = run_dir().unwrap();
    git(&dir, &["init", "--quiet"]).unwrap();
    let path = |i: usize| format!("price_{i}.rs");
    let name = |i: usize| format!("price_{i}");
    let rule_id = |i: usize| format!("CHECKOUT-PRICE-{i}");
    let write_price = |i: usize, value: usize| {
        std::fs::write(
            dir.join(path(i)),
            format!("pub fn {}() -> usize {{\n    {value}\n}}\n", name(i)),
        )
        .unwrap();
    };
    let commit = |label| {
        git(&dir, &["add", "--", "."]).unwrap();
        git(
            &dir,
            &[
                "-c",
                "user.name=QA Forge Fixture",
                "-c",
                "user.email=fixture@example.test",
                "-c",
                "core.hooksPath=NUL",
                "-c",
                "commit.gpgSign=false",
                "commit",
                "--quiet",
                "-m",
                label,
            ],
        )
        .unwrap();
        resolve_commit_oid_local(&dir, "HEAD").unwrap()
    };
    // The annotated set is fixed before extraction. The last five unchanged files
    // include valid rule mappings and serve as negative controls.
    let expected_paths: BTreeSet<_> = (0..CHANGES).map(path).collect();
    let expected_symbols: BTreeSet<_> = (0..CHANGES).map(name).collect();
    let expected_business: BTreeSet<_> = (0..CHANGES).map(rule_id).collect();
    for i in 0..CHANGES + UNAFFECTED {
        write_price(i, i);
    }
    let base = commit("Independent seeded checkout pricing baseline");
    for i in 0..CHANGES {
        write_price(i, i + 100);
    }
    let head = commit("Thirty scoped checkout pricing changes");
    let annotate = |oid| {
        let graph = knowledge::snapshot(&dir, oid).unwrap();
        knowledge::evaluation_rules(
            graph,
            (0..CHANGES + UNAFFECTED).map(|i| {
                let id = rule_id(i);
                RuleBinding {
                    hash: sha256(id.as_bytes()),
                    id,
                    story: format!("checkout/price-{i}"),
                    ba_version: "fixture-only".into(),
                    approved: true,
                    locator: format!("{}#{}", path(i), name(i)),
                    cases: vec![],
                    jira: None,
                }
            }),
        )
    };
    let diff = compare_repo_functions(&dir, base.as_str(), head.as_str()).unwrap();
    assert_eq!(diff.base_oid, base.as_str());
    assert_eq!(diff.head_oid, head.as_str());
    assert_eq!(
        diff.changed_paths.iter().cloned().collect::<BTreeSet<_>>(),
        expected_paths
    );
    for entry in &diff.entries {
        assert_eq!(entry.start_line_before, Some(1));
        assert_eq!(entry.start_line_after, Some(1));
        assert!(entry.body_changed);
    }
    let measured = blast_radius::plan(&diff, &annotate(&base), &annotate(&head), &[], &[]);
    let technical: BTreeSet<_> = measured
        .l1_code
        .iter()
        .filter(|entry| {
            entry.commit == head.as_str() && entry.source.starts_with("Git function diff")
        })
        .map(|entry| entry.label.clone())
        .collect();
    let business: BTreeSet<_> = measured
        .l4_business
        .iter()
        .map(|entry| entry.label.clone())
        .collect();
    eprintln!(
        "Pinned checkout impact: technical TP={}, FP={}, FN={}; business TP={}, FP={}, FN={}; unknowns={}",
        technical.intersection(&expected_symbols).count(),
        technical.difference(&expected_symbols).count(),
        expected_symbols.difference(&technical).count(),
        business.intersection(&expected_business).count(),
        business.difference(&expected_business).count(),
        expected_business.difference(&business).count(),
        measured.unknowns.len()
    );
    assert_eq!(technical, expected_symbols);
    assert_eq!(business, expected_business);
}
