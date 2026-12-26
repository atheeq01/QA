use super::{Plan, Verdict};
use crate::workspace::test_catalog::ExistingRepoTest;
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy)]
enum SelectorKind {
    Rust,
    Python,
    Go,
    Dotnet,
    JsTitle,
}

pub(super) fn plan(root: &Path, test: &ExistingRepoTest) -> Result<Plan, String> {
    let canon_root = fs::canonicalize(root).map_err(|e| format!("invalid workspace root: {e}"))?;
    let rel_path = validate_relative_path(&test.path)?;
    let joined = canon_root.join(&rel_path);
    if joined.exists() {
        let canon_target =
            fs::canonicalize(&joined).map_err(|e| format!("invalid test path: {e}"))?;
        if !canon_target.starts_with(&canon_root) {
            return Err("test path escapes workspace root".into());
        }
    }

    let fw = test.framework.trim().to_ascii_lowercase();
    match fw.as_str() {
        "node.js script" | "python script" => {
            let target = rel_to_cwd(&canon_root, &canon_root, &rel_path)?;
            Ok(Plan {
                program: if fw == "node.js script" {
                    "node"
                } else {
                    "python"
                }
                .into(),
                args: vec![target],
                cwd: canon_root,
                format: "tap".into(),
            })
        }
        "cargo test" | "cargo" | "rust" => {
            let selector = validate_selector(&test.name, SelectorKind::Rust)?;
            let cwd = resolve_cwd(&canon_root, &joined, &["Cargo.toml"])?;
            let mut args = vec!["test".into(), "--locked".into(), "--offline".into()];
            if joined.parent().is_some_and(|dir| dir == cwd.join("tests")) {
                let name = joined
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .ok_or("Invalid Rust test target")?;
                args.extend([
                    "--test".into(),
                    validate_selector(name, SelectorKind::Rust)?,
                ]);
            }
            args.extend([selector, "--".into(), "--exact".into()]);
            Ok(Plan {
                program: "cargo".into(),
                args,
                cwd,
                format: "cargo".into(),
            })
        }
        "pytest" => {
            let selector = validate_selector(&test.name, SelectorKind::Python)?;
            let cwd = resolve_cwd(&canon_root, &joined, &["pytest.ini", "pyproject.toml"])?;
            let target = rel_to_cwd(&canon_root, &cwd, &rel_path)?;
            Ok(Plan {
                program: "python".into(),
                args: vec![
                    "-m".into(),
                    "pytest".into(),
                    "-p".into(),
                    "no:cacheprovider".into(),
                    format!("{target}::{selector}"),
                ],
                cwd,
                format: "pytest".into(),
            })
        }
        "unittest" | "python-unittest" => {
            let selector = validate_selector(&test.name, SelectorKind::Python)?;
            let cwd = verify_cwd(
                &canon_root,
                joined.parent().ok_or("Missing unittest directory")?,
            )?;
            let target = rel_to_cwd(&canon_root, &cwd, &rel_path)?;
            Ok(Plan {
                program: "python".into(),
                args: vec![
                    "-m".into(),
                    "unittest".into(),
                    target,
                    "-k".into(),
                    format!("*.{selector}"),
                    "-v".into(),
                ],
                cwd,
                format: "unittest".into(),
            })
        }
        "node" | "node --test" | "node:test" | "node-test" => {
            let selector = validate_selector(&test.name, SelectorKind::JsTitle)?;
            let cwd = resolve_cwd(&canon_root, &joined, &["package.json"])?;
            let target = rel_to_cwd(&canon_root, &cwd, &rel_path)?;
            let mut args = vec!["--test".into(), "--test-reporter=tap".into()];
            if is_typescript_path(&rel_path) {
                args.push("--experimental-strip-types".into());
            }
            args.push("--test-name-pattern".into());
            args.push(format!("^{}$", escape_regex(&selector)));
            args.push(target);
            Ok(Plan {
                program: "node".into(),
                args,
                cwd,
                format: "tap".into(),
            })
        }
        "vitest/jest" | "vitest" | "jest" => {
            let selector = validate_selector(&test.name, SelectorKind::JsTitle)?;
            let cwd = resolve_cwd(&canon_root, &joined, &["package.json"])?;
            let target = rel_to_cwd(&canon_root, &cwd, &rel_path)?;
            let preferred = (fw != "vitest/jest").then_some(fw.as_str());
            let (format, program, mut args) = find_local_js_runner(&cwd, preferred)
                .ok_or_else(|| "local vitest/jest runner not found".to_string())?;
            let pattern = format!("^{}$", escape_regex(&selector));
            if format == "vitest" {
                args.extend(["run".into(), target, "-t".into(), pattern]);
            } else {
                args.extend([target, "-t".into(), pattern, "--runInBand".into()]);
            }
            Ok(Plan {
                program,
                args,
                cwd,
                format: format.into(),
            })
        }
        "dotnet test" | "dotnet" | "xunit" | "nunit" | "mstest" => {
            let selector = validate_selector(&test.name, SelectorKind::Dotnet)?;
            let cwd = resolve_cwd_by_ext(&canon_root, &joined, &["sln", "csproj"])?;
            Ok(Plan {
                program: "dotnet".into(),
                args: vec![
                    "test".into(),
                    "--no-restore".into(),
                    "--filter".into(),
                    format!("Name={selector}"),
                    "--verbosity".into(),
                    "minimal".into(),
                ],
                cwd,
                format: "dotnet".into(),
            })
        }
        "go test" | "go" => {
            let selector = validate_selector(&test.name, SelectorKind::Go)?;
            let cwd = resolve_cwd(&canon_root, &joined, &["go.mod"])?;
            let target = rel_to_cwd(&canon_root, &cwd, &rel_path)?;
            let pkg = go_package_arg(&target);
            Ok(Plan {
                program: "go".into(),
                args: vec![
                    "test".into(),
                    "-v".into(),
                    "-count=1".into(),
                    "-run".into(),
                    format!("^{selector}$"),
                    pkg,
                ],
                cwd,
                format: "go".into(),
            })
        }
        _ => Err(format!("unsupported test framework: {}", test.framework)),
    }
}

pub(super) fn verdict(format: &str, stdout: &str, stderr: &str, exit: i32) -> (Verdict, String) {
    match format {
        "cargo" => parse_cargo(stdout, stderr, exit),
        "pytest" => parse_pytest(stdout, stderr, exit),
        "unittest" => parse_unittest(stdout, stderr, exit),
        "tap" => parse_tap(stdout, stderr, exit),
        "vitest" => parse_vitest(stdout, stderr, exit),
        "jest" => parse_jest(stdout, stderr, exit),
        "dotnet" => parse_dotnet(stdout, stderr, exit),
        "go" => parse_go(stdout, stderr, exit),
        _ => (
            Verdict::Blocked,
            "blocked: unsupported output format".into(),
        ),
    }
}

fn validate_relative_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 {
        return Err("invalid test path length".into());
    }
    if trimmed.bytes().any(|b| b == 0 || b < 0x20) {
        return Err("invalid control character in test path".into());
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return Err("test path must be relative".into());
    }
    let normalized = trimmed.replace('\\', "/");
    let mut out = PathBuf::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(part) => {
                let s = part.to_string_lossy();
                if s.contains(':') || s.starts_with(['-', '@']) {
                    return Err("invalid drive or colon in test path".into());
                }
                out.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("test path must be relative without traversal".into());
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err("empty test path".into());
    }
    Ok(out)
}

fn validate_selector(raw: &str, kind: SelectorKind) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 256 {
        return Err("invalid test selector length".into());
    }
    if s.starts_with('-') {
        return Err("test selector must not start with '-'".into());
    }
    if s.chars().any(|c| c.is_control() || c == '\0') {
        return Err("invalid control character in test selector".into());
    }
    let valid = match kind {
        SelectorKind::Rust => {
            !s.starts_with(':')
                && !s.ends_with(':')
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':')
        }
        SelectorKind::Python => {
            !s.starts_with('.')
                && !s.ends_with('.')
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        }
        SelectorKind::Go => {
            !s.starts_with('/')
                && !s.ends_with('/')
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '/')
        }
        SelectorKind::Dotnet => {
            !s.starts_with('.')
                && !s.ends_with('.')
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        }
        SelectorKind::JsTitle => true,
    };
    if !valid {
        return Err("invalid characters in test selector".into());
    }
    Ok(s.to_owned())
}

fn resolve_cwd(canon_root: &Path, target: &Path, markers: &[&str]) -> Result<PathBuf, String> {
    let start = target.parent().unwrap_or(canon_root);
    let mut cur = if start.starts_with(canon_root) {
        start.to_path_buf()
    } else {
        canon_root.to_path_buf()
    };
    loop {
        if markers.iter().any(|m| cur.join(m).is_file()) {
            return verify_cwd(canon_root, &cur);
        }
        if cur == canon_root || !cur.pop() || !cur.starts_with(canon_root) {
            break;
        }
    }
    verify_cwd(canon_root, canon_root)
}

fn resolve_cwd_by_ext(canon_root: &Path, target: &Path, exts: &[&str]) -> Result<PathBuf, String> {
    let mut cur = target.parent().unwrap_or(canon_root).to_path_buf();
    if !cur.starts_with(canon_root) {
        cur = canon_root.to_path_buf();
    }
    loop {
        if let Ok(entries) = fs::read_dir(&cur) {
            let found = entries.filter_map(Result::ok).any(|e| {
                e.path()
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| exts.iter().any(|ext| x.eq_ignore_ascii_case(ext)))
            });
            if found {
                return verify_cwd(canon_root, &cur);
            }
        }
        if cur == canon_root || !cur.pop() || !cur.starts_with(canon_root) {
            break;
        }
    }
    verify_cwd(canon_root, canon_root)
}

fn verify_cwd(canon_root: &Path, dir: &Path) -> Result<PathBuf, String> {
    let canon_cwd = fs::canonicalize(dir).map_err(|e| format!("invalid cwd: {e}"))?;
    if !canon_cwd.starts_with(canon_root) {
        return Err("cwd escapes workspace root".into());
    }
    Ok(canon_cwd)
}

fn rel_to_cwd(canon_root: &Path, canon_cwd: &Path, rel_from_root: &Path) -> Result<String, String> {
    let abs = canon_root.join(rel_from_root);
    let rel = abs
        .strip_prefix(canon_cwd)
        .map_err(|_| "test path outside resolved cwd".to_string())?;
    Ok(rel.to_string_lossy().replace('\\', "/"))
}

fn is_typescript_path(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "ts" | "mts" | "cts" | "tsx"
        )
    })
}

fn find_local_js_runner(
    cwd: &Path,
    preferred: Option<&str>,
) -> Option<(&'static str, String, Vec<String>)> {
    let try_vitest = preferred.is_none_or(|p| p == "vitest");
    let try_jest = preferred.is_none_or(|p| p == "jest");

    if try_vitest && cwd.join("node_modules/vitest/vitest.mjs").is_file() {
        return Some((
            "vitest",
            "node".into(),
            vec!["node_modules/vitest/vitest.mjs".into()],
        ));
    }
    if try_jest && cwd.join("node_modules/jest/bin/jest.js").is_file() {
        return Some((
            "jest",
            "node".into(),
            vec!["node_modules/jest/bin/jest.js".into()],
        ));
    }
    None
}

fn go_package_arg(rel_to_cwd: &str) -> String {
    match Path::new(rel_to_cwd).parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            format!("./{}", p.to_string_lossy().replace('\\', "/"))
        }
        _ => ".".into(),
    }
}

fn escape_regex(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(
            c,
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn finalize_counts(
    passed: usize,
    failed: usize,
    skipped: usize,
    errors: usize,
    exit: i32,
) -> (Verdict, String) {
    if failed > 0 {
        return (
            Verdict::Failed,
            format!("failed: {passed} passed, {failed} failed, {skipped} skipped"),
        );
    }
    if errors > 0 {
        return (
            Verdict::Blocked,
            format!("blocked: runner or build error ({errors} errors, exit {exit})"),
        );
    }
    if skipped > 0 {
        return (
            Verdict::Blocked,
            format!("blocked: skipped tests ({passed} passed, {skipped} skipped)"),
        );
    }
    if passed == 0 {
        return (
            Verdict::Blocked,
            format!("blocked: zero tests executed (exit {exit})"),
        );
    }
    if exit != 0 {
        return (
            Verdict::Blocked,
            format!("blocked: non-zero exit without test failure (exit {exit})"),
        );
    }
    (
        Verdict::Passed,
        format!("passed: {passed} passed, 0 failed"),
    )
}

fn extract_prev_number(line: &str, keyword: &str) -> Option<usize> {
    let tokens: Vec<&str> = line
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    let mut total = 0usize;
    let mut matched = false;
    for w in tokens.windows(2) {
        if w[1].eq_ignore_ascii_case(keyword)
            && let Ok(n) = w[0].parse::<usize>()
        {
            total += n;
            matched = true;
        }
    }
    matched.then_some(total)
}

fn extract_after_label(line: &str, label: &str) -> Option<usize> {
    let idx = line.find(label)?;
    let rest = line[idx + label.len()..].trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<usize>().ok()
}

fn parse_cargo(stdout: &str, stderr: &str, exit: i32) -> (Verdict, String) {
    let (mut passed, mut failed, mut skipped, mut errors) = (0, 0, 0, 0);
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("test result:") {
            passed += extract_prev_number(trimmed, "passed").unwrap_or(0);
            failed += extract_prev_number(trimmed, "failed").unwrap_or(0);
            skipped += extract_prev_number(trimmed, "ignored").unwrap_or(0);
        }
    }
    if passed == 0
        && failed == 0
        && (stderr.contains("could not compile") || stderr.contains("error[E"))
    {
        errors += 1;
    }
    finalize_counts(passed, failed, skipped, errors, exit)
}

fn parse_pytest(stdout: &str, stderr: &str, exit: i32) -> (Verdict, String) {
    let (mut passed, mut failed, mut skipped, mut errors) = (0, 0, 0, 0);
    for line in stdout.lines().chain(stderr.lines()) {
        let trimmed = line.trim();
        if trimmed.contains("passed")
            || trimmed.contains("failed")
            || trimmed.contains("skipped")
            || trimmed.contains("error")
        {
            if let Some(n) = extract_prev_number(trimmed, "passed") {
                passed = passed.max(n);
            }
            if let Some(n) = extract_prev_number(trimmed, "failed") {
                failed = failed.max(n);
            }
            if let Some(n) = extract_prev_number(trimmed, "skipped") {
                skipped = skipped.max(n);
            }
            if let Some(n) = extract_prev_number(trimmed, "error")
                .or_else(|| extract_prev_number(trimmed, "errors"))
            {
                errors = errors.max(n);
            }
        }
    }
    if exit == 2 || exit == 3 || exit == 4 {
        errors = errors.max(1);
    }
    finalize_counts(passed, failed, skipped, errors, exit)
}

fn parse_unittest(stdout: &str, stderr: &str, exit: i32) -> (Verdict, String) {
    let mut ran = 0usize;
    let mut failures = 0usize;
    let mut errors = 0usize;
    let mut skipped = 0usize;
    let mut saw_ok = false;

    for line in stdout.lines().chain(stderr.lines()) {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Ran ") {
            if let Some(n) = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<usize>().ok())
            {
                ran = n;
            }
        } else if t == "OK" || t.starts_with("OK (") {
            saw_ok = true;
            skipped = extract_after_label(t, "skipped=").unwrap_or(0);
        } else if t.starts_with("FAILED (") {
            failures = extract_after_label(t, "failures=").unwrap_or(0);
            errors = extract_after_label(t, "errors=").unwrap_or(0);
            skipped = extract_after_label(t, "skipped=").unwrap_or(0);
        }
    }
    let passed = if saw_ok {
        ran.saturating_sub(skipped)
    } else {
        ran.saturating_sub(failures + errors + skipped)
    };
    finalize_counts(passed, failures, skipped, errors, exit)
}

fn parse_tap(stdout: &str, stderr: &str, exit: i32) -> (Verdict, String) {
    let (mut tests, mut passed, mut failed, mut skipped, mut errors) = (0, 0, 0, 0, 0);
    let mut has_summary = false;

    for line in stdout.lines() {
        let t = line.trim();
        if let Some(n) = t
            .strip_prefix("# tests ")
            .and_then(|v| v.trim().parse::<usize>().ok())
        {
            tests = n;
            has_summary = true;
        } else if let Some(n) = t
            .strip_prefix("# pass ")
            .and_then(|v| v.trim().parse::<usize>().ok())
        {
            passed = n;
            has_summary = true;
        } else if let Some(n) = t
            .strip_prefix("# fail ")
            .and_then(|v| v.trim().parse::<usize>().ok())
        {
            failed = n;
            has_summary = true;
        } else if let Some(n) = t
            .strip_prefix("# skipped ")
            .and_then(|v| v.trim().parse::<usize>().ok())
        {
            skipped += n;
            has_summary = true;
        } else if let Some(n) = t
            .strip_prefix("# todo ")
            .and_then(|v| v.trim().parse::<usize>().ok())
        {
            skipped += n;
            has_summary = true;
        } else if let Some(n) = t
            .strip_prefix("# cancelled ")
            .and_then(|v| v.trim().parse::<usize>().ok())
        {
            failed += n;
            has_summary = true;
        }
    }

    if !has_summary && stdout.lines().any(|line| line.starts_with("1..")) {
        for line in stdout.lines() {
            let t = line.trim();
            if t.starts_with("ok ") {
                if t.contains("# SKIP") || t.contains("# TODO") {
                    skipped += 1;
                } else {
                    passed += 1;
                }
                tests += 1;
            } else if t.starts_with("not ok ") {
                failed += 1;
                tests += 1;
            }
        }
    }

    if tests == 0 && (stderr.contains("SyntaxError") || stderr.contains("ERR_MODULE_NOT_FOUND")) {
        errors += 1;
    }
    finalize_counts(passed, failed, skipped, errors, exit)
}

fn parse_vitest(stdout: &str, stderr: &str, exit: i32) -> (Verdict, String) {
    let (mut passed, mut failed, mut skipped, mut errors) = (0, 0, 0, 0);
    for line in stdout.lines().chain(stderr.lines()) {
        let t = line.trim();
        if t.starts_with("Tests ") {
            passed = extract_prev_number(t, "passed").unwrap_or(0);
            failed = extract_prev_number(t, "failed").unwrap_or(0);
            skipped = extract_prev_number(t, "skipped").unwrap_or(0);
        } else if t.starts_with("Errors ") {
            errors += extract_prev_number(t, "errors").unwrap_or(1);
        }
    }
    finalize_counts(passed, failed, skipped, errors, exit)
}

fn parse_jest(stdout: &str, stderr: &str, exit: i32) -> (Verdict, String) {
    let (mut passed, mut failed, mut skipped, errors) = (0, 0, 0, 0);
    for line in stdout.lines().chain(stderr.lines()) {
        let t = line.trim();
        if t.starts_with("Tests:") {
            passed = extract_prev_number(t, "passed").unwrap_or(0);
            failed = extract_prev_number(t, "failed").unwrap_or(0);
            skipped = extract_prev_number(t, "skipped").unwrap_or(0);
        }
    }
    finalize_counts(passed, failed, skipped, errors, exit)
}

fn parse_dotnet(stdout: &str, stderr: &str, exit: i32) -> (Verdict, String) {
    let (mut passed, mut failed, mut skipped, mut errors) = (0, 0, 0, 0);
    for line in stdout.lines().chain(stderr.lines()) {
        let t = line.trim();
        if (t.starts_with("Passed!") || t.starts_with("Failed!")) && t.contains("Total:") {
            passed += extract_after_label(t, "Passed:").unwrap_or(0);
            failed += extract_after_label(t, "Failed:").unwrap_or(0);
            skipped += extract_after_label(t, "Skipped:").unwrap_or(0);
        } else if t.contains("Build FAILED") {
            errors += 1;
        }
    }
    finalize_counts(passed, failed, skipped, errors, exit)
}

fn parse_go(stdout: &str, stderr: &str, exit: i32) -> (Verdict, String) {
    let (mut passed, mut failed, mut skipped, mut errors) = (0, 0, 0, 0);
    for line in stdout.lines().chain(stderr.lines()) {
        let t = line.trim();
        if t.starts_with("--- PASS:") {
            passed += 1;
        } else if t.starts_with("--- FAIL:") {
            failed += 1;
        } else if t.starts_with("--- SKIP:") {
            skipped += 1;
        } else if t.contains("[build failed]") || t.contains("[setup failed]") {
            errors += 1;
        }
    }
    finalize_counts(passed, failed, skipped, errors, exit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("qa_forge_adapter_{name}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_test(framework: &str, name: &str, path: &str) -> ExistingRepoTest {
        ExistingRepoTest {
            id: "T-1".into(),
            name: name.into(),
            framework: framework.into(),
            path: path.into(),
            line: 1,
        }
    }

    #[test]
    fn plans_rust_and_resolves_crate_cwd() {
        let root = make_temp_dir("rust");
        let crate_dir = root.join("crates/core");
        fs::create_dir_all(crate_dir.join("src")).unwrap();
        fs::write(crate_dir.join("Cargo.toml"), "[package]\nname=\"core\"\n").unwrap();
        fs::write(crate_dir.join("src/lib.rs"), "#[test] fn adds() {}\n").unwrap();

        let p = plan(
            &root,
            &make_test("cargo test", "adds", "crates/core/src/lib.rs"),
        )
        .unwrap();
        assert_eq!(p.program, "cargo");
        assert_eq!(
            p.args,
            vec!["test", "--locked", "--offline", "adds", "--", "--exact"]
        );
        assert_eq!(p.cwd, fs::canonicalize(&crate_dir).unwrap());
        assert_eq!(p.format, "cargo");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn plans_node_tap_ts_and_local_vitest() {
        let root = make_temp_dir("js");
        fs::create_dir_all(root.join("tests")).unwrap();
        fs::write(root.join("package.json"), "{}").unwrap();
        fs::write(root.join("tests/a.test.ts"), "").unwrap();

        let tap_plan = plan(
            &root,
            &make_test("node --test", "adds 1+1", "tests/a.test.ts"),
        )
        .unwrap();
        assert_eq!(tap_plan.program, "node");
        assert!(tap_plan.args.contains(&"--experimental-strip-types".into()));
        assert!(tap_plan.args.contains(&"--test-reporter=tap".into()));
        assert!(tap_plan.args.contains(&"^adds 1\\+1$".into()));
        assert_eq!(tap_plan.format, "tap");

        assert!(plan(&root, &make_test("vitest/jest", "adds", "tests/a.test.ts")).is_err());

        fs::create_dir_all(root.join("node_modules/vitest")).unwrap();
        fs::write(root.join("node_modules/vitest/vitest.mjs"), "").unwrap();
        let vitest_plan =
            plan(&root, &make_test("vitest/jest", "adds", "tests/a.test.ts")).unwrap();
        assert_eq!(vitest_plan.program, "node");
        assert_eq!(vitest_plan.format, "vitest");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn plans_python_dotnet_go_and_rejects_bad_inputs() {
        let root = make_temp_dir("multi");
        fs::create_dir_all(root.join("tests")).unwrap();
        fs::create_dir_all(root.join("pkg")).unwrap();
        fs::write(root.join("go.mod"), "module example.com/m\n").unwrap();
        fs::write(root.join("app.csproj"), "<Project/>").unwrap();

        let py = plan(&root, &make_test("pytest", "test_ok", "tests/test_app.py")).unwrap();
        assert_eq!(
            py.args,
            vec![
                "-m",
                "pytest",
                "-p",
                "no:cacheprovider",
                "tests/test_app.py::test_ok"
            ]
        );

        let uni = plan(
            &root,
            &make_test("unittest", "test_ok", "tests/test_app.py"),
        )
        .unwrap();
        assert_eq!(
            uni.args,
            vec!["-m", "unittest", "test_app.py", "-k", "*.test_ok", "-v"]
        );

        let dn = plan(&root, &make_test("dotnet test", "Validates", "Tests.cs")).unwrap();
        assert_eq!(dn.args[1], "--no-restore");
        assert_eq!(dn.args[3], "Name=Validates");

        let go = plan(&root, &make_test("go test", "TestAdd", "pkg/math_test.go")).unwrap();
        assert_eq!(
            go.args,
            vec!["test", "-v", "-count=1", "-run", "^TestAdd$", "./pkg"]
        );

        assert!(plan(&root, &make_test("pytest", "test_ok", "../escape.py")).is_err());
        assert!(plan(&root, &make_test("pytest", "test_ok", "/abs/test.py")).is_err());
        assert!(plan(&root, &make_test("cargo test", "--help", "src/lib.rs")).is_err());
        assert!(plan(&root, &make_test("go test", "Test.*", "pkg/math_test.go")).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn verdicts_enforce_nonzero_passed_and_safe_reasons() {
        let (v, msg) = verdict(
            "cargo",
            "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
            "",
            0,
        );
        assert!(matches!(v, Verdict::Passed));
        assert_eq!(msg, "passed: 1 passed, 0 failed");

        let (v, _) = verdict(
            "tap",
            "TAP version 13\n# tests 1\n# pass 0\n# fail 1\n",
            "",
            1,
        );
        assert!(matches!(v, Verdict::Failed));

        let (v, _) = verdict("go", "testing: warning: no tests to run\nPASS\n", "", 0);
        assert!(matches!(v, Verdict::Blocked));

        let (v, _) = verdict(
            "dotnet",
            "Passed!  - Failed:     0, Passed:     0, Skipped:     1, Total:     1",
            "",
            0,
        );
        assert!(matches!(v, Verdict::Blocked));

        let (v, msg) = verdict("pytest", "SECRET_TOKEN_LEAK", "SyntaxError: bad", 2);
        assert!(matches!(v, Verdict::Blocked));
        assert!(!msg.contains("SECRET_TOKEN_LEAK"));
    }
}
