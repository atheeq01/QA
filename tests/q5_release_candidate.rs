use serde_json::Value;
use std::fs;
use std::path::Path;
use ui_automation::agent::skills;
use ui_automation::qa_workflow::evidence_bundle::EVIDENCE_BUNDLE_SCHEMA_VERSION;

#[test]
fn r1_r2_version_alignment_webview2_mode_and_release_inputs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));

    let root_cargo = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let tauri_cargo = fs::read_to_string(root.join("studio/src-tauri/Cargo.toml")).unwrap();
    let pkg_json: Value =
        serde_json::from_str(&fs::read_to_string(root.join("studio/package.json")).unwrap())
            .unwrap();
    let tauri_conf: Value = serde_json::from_str(
        &fs::read_to_string(root.join("studio/src-tauri/tauri.conf.json")).unwrap(),
    )
    .unwrap();

    let expected_version = env!("CARGO_PKG_VERSION");
    assert_eq!(expected_version, "0.3.0");
    assert!(root_cargo.contains("version = \"0.3.0\""));
    assert!(tauri_cargo.contains("version = \"0.3.0\""));
    assert_eq!(pkg_json["version"], expected_version);
    assert_eq!(tauri_conf["version"], expected_version);

    let webview_mode = tauri_conf["bundle"]["windows"]["webviewInstallMode"]["type"]
        .as_str()
        .unwrap_or("");
    assert_ne!(
        webview_mode, "skip",
        "installer must not skip WebView2 handling"
    );
    let resources = &tauri_conf["bundle"]["resources"];
    let has_resource = |needle: &str| {
        resources.as_array().is_some_and(|arr| {
            arr.iter()
                .any(|r| r.as_str().is_some_and(|s| s.contains(needle)))
        }) || resources.as_object().is_some_and(|obj| {
            obj.iter()
                .any(|(k, v)| k.contains(needle) || v.as_str().is_some_and(|s| s.contains(needle)))
        })
    };
    for required in [
        "skills",
        "contracts",
        "prompts",
        "ui_automation.exe",
        "workers/windows-mcp",
        "workers/target-mcp",
    ] {
        assert!(
            has_resource(required),
            "bundled resource '{required}' must be included in installer resources"
        );
    }

    for rel in [
        "docs/evidence/INV-QA-004.csv",
        "fixtures/pdf/release-requirements.pdf",
        "fixtures/pdf/synthetic-returns.pdf",
    ] {
        assert!(
            root.join(rel).is_file(),
            "missing required release input {rel}"
        );
    }
    assert_eq!(EVIDENCE_BUNDLE_SCHEMA_VERSION, 1);
}

#[test]
fn r3_bundled_skills_and_builtin_catalog_available() {
    let skills_dir = skills::builtin_skills_dir().unwrap();
    assert!(skills_dir.is_dir(), "skills dir missing: {skills_dir:?}");
    let list = skills::list_skills(None).unwrap();
    assert!(
        !list.is_empty(),
        "built-in skills catalog must be populated"
    );
}
