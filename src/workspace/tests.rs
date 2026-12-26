use super::*;

#[test]
fn imports_only_public_https_repository_locations() {
    assert_eq!(
        public_repository_url("https://github.com/octocat/Hello-World").unwrap(),
        "https://github.com/octocat/Hello-World.git"
    );
    assert_eq!(
        public_repository_url("https://dev.azure.com/Org/Project/_git/Repo").unwrap(),
        "https://dev.azure.com/Org/Project/_git/Repo"
    );
    assert_eq!(
        public_repository_url("https://Org@dev.azure.com/Org/My%20Project/_git/Repo").unwrap(),
        "https://dev.azure.com/Org/My%20Project/_git/Repo"
    );
    assert!(public_repository_url("https://dev.azure.com/Org/_git/Repo").is_ok());
    for location in [
        "file:///tmp/local",
        "https://github.com.evil.invalid/org/repo",
        "https://github.com/a/../b",
        "https://github.com/a/b?token=secret",
        "https://dev.azure.com/org/proj/_git/repo#branch",
        "https://dev.azure.com@local/org/proj/_git/repo",
        "https://user:token@dev.azure.com/org/proj/_git/repo",
        "https://dev.azure.com/org/proj/_git/repo%2Felsewhere",
    ] {
        assert!(public_repository_url(location).is_err(), "{location}");
    }
}

#[test]
fn registers_mixed_non_git_folder_and_revalidates_its_identity() {
    let temp = std::env::temp_dir().join(format!("qa-workspace-{}", std::process::id()));
    fs::create_dir(&temp).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(temp.clone());
    let parent = temp.canonicalize().unwrap();
    let source = parent.join("selected folder");
    let nested = source.join("web");
    let skipped = source.join("node_modules");
    for dir in [&nested, &skipped] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("package.json"), "{}").unwrap();
    }
    fs::write(source.join("Cargo.toml"), "").unwrap();
    let registry = parent.join("registry");
    let workspace = register_at(&registry, &source).unwrap();
    let stored = serde_json::to_value(&workspace).unwrap();
    assert_eq!(stored["inventory"]["files"], 2);
    assert_eq!(stored["inventory"]["packages"][0]["ecosystem"], "Rust");
    assert_eq!(
        stored["inventory"]["packages"][1]["ecosystem"],
        "JavaScript / TypeScript"
    );
    assert!(!workspace.git);
    assert_eq!(resolve_at(&registry, &workspace.id).unwrap(), source);
    assert_eq!(register_at(&registry, &source).unwrap().id, workspace.id);
    assert!(resolve_at(&registry, "../selected folder").is_err());
    fs::rename(&source, parent.join("moved")).unwrap();
    assert!(resolve_at(&registry, &workspace.id).is_err());
}

#[test]
fn clear_cache_removes_selected_indexes_and_preserves_evidence() {
    let temp = std::env::temp_dir().join(format!("qa-clear-cache-{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp);
    let data = temp.join(".qa-data");
    let ws_id = "folder-0123456789abcdef0123456789abcdef";
    let other_id = "folder-fedcba9876543210fedcba9876543210";
    fs::create_dir_all(data.join("workspaces")).unwrap();
    fs::write(data.join("workspaces").join(ws_id), "E:/fake/ws").unwrap();
    fs::create_dir_all(data.join("workspace-profiles")).unwrap();
    fs::write(
        data.join("workspace-profiles")
            .join(format!("{ws_id}.json")),
        "{}",
    )
    .unwrap();
    fs::create_dir_all(data.join("project-graphs").join(ws_id)).unwrap();
    fs::write(
        data.join("project-graphs")
            .join(ws_id)
            .join("source.sqlite3"),
        "abc",
    )
    .unwrap();
    fs::create_dir_all(data.join("project-graphs").join(other_id)).unwrap();
    fs::create_dir_all(data.join("visual").join("run-1")).unwrap();
    fs::write(data.join("visual").join("run-1").join("shot.png"), "12345").unwrap();

    assert!(clear_cache_at(&data, Some("../bad"), false).is_err());

    let report = clear_cache_at(&data, Some(ws_id), false).unwrap();
    assert_eq!(report.removed_entries, 2);
    assert_eq!(report.freed_bytes, 3);
    assert!(!data.join("project-graphs").join(ws_id).exists());
    assert!(data.join("project-graphs").join(other_id).exists());
    assert!(data.join("visual").join("run-1").join("shot.png").exists());
    assert!(data.join("workspaces").join(ws_id).exists());
    assert!(
        data.join("workspace-profiles")
            .join(format!("{ws_id}.json"))
            .exists()
    );

    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn collect_git_qa_context_extracts_last_two_diffs_including_markdown() {
    let temp = std::env::temp_dir().join(format!("qa-git-ask-{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp);
    fs::create_dir_all(temp.join("frontend")).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(temp.clone());

    let run_git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(&temp)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    run_git(&["init"]);
    run_git(&["config", "user.name", "QA Synthetic"]);
    run_git(&["config", "user.email", "qa-synthetic@example.invalid"]);

    fs::write(temp.join("README.md"), "# ERP\ninitial line\n").unwrap();
    fs::write(temp.join("frontend/README.md"), "# Web\ninitial web\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "chore: baseline docs"]);

    fs::write(temp.join("README.md"), "# ERP\nadded setup instructions\n").unwrap();
    run_git(&["add", "README.md"]);
    run_git(&["commit", "-m", "docs: update root readme"]);

    fs::write(
        temp.join("frontend/README.md"),
        "# Web\nadded vite dev steps\n",
    )
    .unwrap();
    run_git(&["add", "frontend/README.md"]);
    run_git(&["commit", "-m", "feat: update frontend readme"]);

    assert!(collect_git_qa_context(&temp, "what routes exist in the app?", false).is_none());

    let ctx = collect_git_qa_context(&temp, "what is difference in last two git diffs", true)
        .expect("git context for last two diffs")
        .evidence;
    assert!(ctx.contains("HEAD~2 -> HEAD~1"), "{ctx}");
    assert!(ctx.contains("HEAD~1 -> HEAD"), "{ctx}");
    assert!(ctx.contains("docs: update root readme"), "{ctx}");
    assert!(ctx.contains("feat: update frontend readme"), "{ctx}");
    assert!(ctx.contains("added setup instructions"), "{ctx}");
    assert!(ctx.contains("added vite dev steps"), "{ctx}");

    let request = "can explain last diffs differents";
    assert_eq!(
        crate::agent::chat_intent(request),
        crate::agent::ChatIntent::Project
    );
    let local = collect_git_qa_context(&temp, request, false).expect("local Git summary");
    assert!(local.summary.contains("Documentation only"));
    assert!(local.summary.contains("update frontend readme"));
    assert!(!local.summary.contains("diff --git"));
    assert!(!local.evidence.contains("added vite dev steps"));
}

#[test]
fn format_history_and_compose_prompt_preserve_prior_responses() {
    let history = vec![crate::qa_workflow::QaTurnContext {
        prompt: "Make order using sales_user".into(),
        verdict: "3 failed · 22 passed".into(),
        response: "Place order failed because customer full name input was disabled.".into(),
        blocker: None,
        focus: vec![SourceFocus {
            name: "ChatPanel".into(),
            path: "frontend/src/components/ChatPanel.jsx".into(),
            line: Some(42),
        }],
    }];
    let formatted = format_history_context(&history);
    assert!(
        formatted.contains("Place order failed because customer full name input was disabled.")
    );
    assert!(formatted.contains("frontend/src/components/ChatPanel.jsx"));

    let composed = compose_ask_prompt(
        "why did that previous response fail?",
        &formatted,
        None,
        Some("Routes: /orders, /inventory"),
    );
    assert!(composed.contains("why did that previous response fail?"));
    assert!(composed.contains("Prior conversation turns:"));
    assert!(composed.contains("Routes: /orders, /inventory"));
}

#[test]
fn balanced_patch_excerpt_prevents_large_files_and_lockfiles_from_starving_other_files() {
    let huge_readme = (0..180)
        .map(|i| format!("+README line number {i} with enough text to exceed the budget\n"))
        .collect::<String>();
    let huge_lock = (0..180)
        .map(|i| format!("+name = \"crate-{i}\"\n"))
        .collect::<String>();
    let patch = format!(
        "diff --git a/Cargo.lock b/Cargo.lock\n\
         --- a/Cargo.lock\n\
         +++ b/Cargo.lock\n\
         @@ -1,1 +1,180 @@\n\
         {huge_lock}\
         diff --git a/README.md b/README.md\n\
         --- a/README.md\n\
         +++ b/README.md\n\
         @@ -1,1 +1,180 @@\n\
         {huge_readme}\
         diff --git a/frontend/README.md b/frontend/README.md\n\
         --- a/frontend/README.md\n\
         +++ b/frontend/README.md\n\
         @@ -1,1 +1,2 @@\n\
         +Frontend vite quickstart step\n"
    );

    let (excerpt, truncated) = format_balanced_patch_excerpt(&patch, 2_400);
    assert!(truncated);
    assert!(excerpt.contains("[lockfile diff omitted (+180/-0 lines)]"));
    assert!(excerpt.contains("diff --git a/README.md b/README.md"));
    assert!(excerpt.contains("... [file diff truncated]"));
    assert!(excerpt.contains("diff --git a/frontend/README.md b/frontend/README.md"));
    assert!(excerpt.contains("+Frontend vite quickstart step"));
}
#[test]
fn standalone_greeting_replies_without_cloud_or_project_search() {
    let progress = RunProgress::default();
    assert!(is_standalone_greeting("  Hello!  "));
    assert!(!is_standalone_greeting("Find the hello function"));
    assert!(!is_standalone_greeting("Hello, check the login button"));
    assert_eq!(
        ask_project_with_history("no-project-selected", "Hello!", &[], &progress).unwrap(),
        "Hi! How can I help?"
    );
    assert_eq!(progress.snapshot().model_requests, 0);
    assert!(progress.snapshot().phases.is_empty());
}

#[test]
fn model_driven_qa_requires_explicit_prompt_permission() {
    use crate::agent::provider::{ProviderConfig, ProviderKind};

    for provider in [ProviderKind::CodexAcp, ProviderKind::Gemini] {
        let mut config =
            ProviderConfig::with_test_endpoint(provider, "default", "unused", false, None);
        let error = prepare_qa_model_config(config.clone()).unwrap_err();
        assert!(error.contains("Cloud prompts are off"), "{error}");
        assert!(error.contains("Save privacy settings"), "{error}");
        config.allow_cloud = true;
        let config = prepare_qa_model_config(config).unwrap();
        assert!(
            !config
                .allowed_data_classes
                .iter()
                .any(|class| class == "qa_prompt")
        );
        let mut config = config;
        config.allowed_data_classes.push("qa_prompt".into());
        assert!(
            config
                .allowed_data_classes
                .iter()
                .any(|class| class == "qa_prompt")
        );
    }
}

#[test]
fn parse_require_remote_defaults_true_and_respects_false_values() {
    assert!(super::parse_require_remote(None));
    assert!(super::parse_require_remote(Some("")));
    assert!(super::parse_require_remote(Some("true")));
    assert!(super::parse_require_remote(Some("1")));
    assert!(!super::parse_require_remote(Some("false")));
    assert!(!super::parse_require_remote(Some("0")));
    assert!(!super::parse_require_remote(Some("no")));
    assert!(!super::parse_require_remote(Some("OFF")));
}
