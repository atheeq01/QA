//! Pure, deterministic npm dependency install planner for selected workspace launches.
use crate::workspace::profile::{ProcessCommand, validate_relative_path};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_MANIFEST_BYTES: u64 = 512 * 1024;
const MAX_LOCKFILE_BYTES: u64 = 32 * 1024 * 1024;
const OTHER_LOCKFILES: &[&str] = &["pnpm-lock.yaml", "yarn.lock", "bun.lock", "bun.lockb"];

/// Plans deterministic `npm ci` commands for selected `npm run dev/start` launches
/// that declare dependencies in `package.json` without an existing `node_modules`.
pub(super) fn plan(
    root: &Path,
    launches: &[&ProcessCommand],
) -> Result<Vec<ProcessCommand>, String> {
    let canon_root = canonical_non_redirected_dir(root, "workspace root")?;
    let mut seen_install_dirs = BTreeSet::new();
    let mut planned = Vec::new();

    for launch in launches {
        if !is_selected_npm_launch(launch) {
            continue;
        }
        let launch_dir = resolve_safe_cwd(&canon_root, &launch.cwd)?;
        let Some(pkg) = read_package_json(&launch_dir)? else {
            continue;
        };
        if !has_declared_dependencies(&pkg) {
            continue;
        }
        if has_existing_node_modules(&launch_dir)? {
            continue;
        }

        let install_dir = resolve_npm_install_dir(&canon_root, &launch_dir)?;
        if has_existing_node_modules(&install_dir)? {
            continue;
        }
        if !seen_install_dirs.insert(install_dir.clone()) {
            continue;
        }

        planned.push(ProcessCommand {
            command: npm_executable().into(),
            args: vec![
                "ci".into(),
                "--ignore-scripts".into(),
                "--no-audit".into(),
                "--no-fund".into(),
            ],
            cwd: relative_slash_path(&canon_root, &install_dir)?,
            timeout_secs: 180,
        });
    }

    Ok(planned)
}

fn npm_executable() -> &'static str {
    if cfg!(windows) { "npm.cmd" } else { "npm" }
}

fn is_selected_npm_launch(cmd: &ProcessCommand) -> bool {
    let exe = cmd.command.trim().to_ascii_lowercase();
    if !matches!(exe.as_str(), "npm" | "npm.cmd") {
        return false;
    }
    match cmd.args.first().map(|arg| arg.trim()) {
        Some("run") => matches!(cmd.args.get(1).map(|arg| arg.trim()), Some("dev" | "start")),
        Some("start") => true,
        _ => false,
    }
}

fn is_redirected(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn canonical_non_redirected_dir(path: &Path, label: &str) -> Result<PathBuf, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("Failed to inspect {label} '{}': {e}", path.display()))?;
    if is_redirected(&meta) {
        return Err(format!(
            "Redirected {label} '{}' is not allowed.",
            path.display()
        ));
    }
    if !meta.is_dir() {
        return Err(format!("{label} '{}' must be a directory.", path.display()));
    }
    let canon = fs::canonicalize(path)
        .map_err(|e| format!("Failed to canonicalize {label} '{}': {e}", path.display()))?;
    if !canon.is_dir() {
        return Err(format!("{label} '{}' must be a directory.", path.display()));
    }
    Ok(canon)
}

fn resolve_safe_cwd(canon_root: &Path, raw_cwd: &str) -> Result<PathBuf, String> {
    let rel = validate_relative_path(raw_cwd)?;
    let mut cur = canon_root.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        let meta = fs::symlink_metadata(&cur).map_err(|e| {
            format!(
                "Launch working directory '{}' is unavailable: {e}",
                cur.display()
            )
        })?;
        if is_redirected(&meta) {
            return Err(format!(
                "Redirected working directory '{}' is not allowed.",
                cur.display()
            ));
        }
        if !meta.is_dir() {
            return Err(format!(
                "Launch working directory '{}' must be a directory.",
                cur.display()
            ));
        }
    }
    let canon_cwd = canonical_non_redirected_dir(&cur, "launch working directory")?;
    if !canon_cwd.starts_with(canon_root) {
        return Err("Launch working directory must remain inside the workspace root.".into());
    }
    Ok(canon_cwd)
}

fn read_bounded_json(path: &Path, max_bytes: u64, label: &str) -> Result<Option<Value>, String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(format!(
                "Failed to inspect {label} '{}': {err}",
                path.display()
            ));
        }
    };
    if is_redirected(&meta) {
        return Err(format!(
            "Redirected {label} '{}' is not allowed.",
            path.display()
        ));
    }
    if !meta.is_file() {
        return Err(format!(
            "{label} '{}' must be a regular file.",
            path.display()
        ));
    }
    if meta.len() > max_bytes {
        return Err(format!(
            "{label} '{}' exceeds maximum size ({max_bytes} bytes).",
            path.display()
        ));
    }
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read {label} '{}': {e}", path.display()))?;
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Invalid JSON in {label} '{}': {e}", path.display()))?;
    Ok(Some(parsed))
}

fn read_package_json(dir: &Path) -> Result<Option<Value>, String> {
    read_bounded_json(
        &dir.join("package.json"),
        MAX_MANIFEST_BYTES,
        "package.json",
    )
}

fn has_declared_dependencies(pkg: &Value) -> bool {
    [
        "dependencies",
        "devDependencies",
        "optionalDependencies",
        "peerDependencies",
    ]
    .iter()
    .any(|key| {
        pkg.get(*key)
            .and_then(Value::as_object)
            .is_some_and(|deps| !deps.is_empty())
    })
}

fn has_existing_node_modules(dir: &Path) -> Result<bool, String> {
    let nm = dir.join("node_modules");
    let meta = match fs::symlink_metadata(&nm) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => {
            return Err(format!(
                "Failed to inspect node_modules '{}': {err}",
                nm.display()
            ));
        }
    };
    if is_redirected(&meta) {
        return Err(format!(
            "Redirected node_modules '{}' is not allowed.",
            nm.display()
        ));
    }
    if !meta.is_dir() {
        return Err(format!(
            "Existing '{}' is not a directory; refusing to overwrite.",
            nm.display()
        ));
    }
    Ok(true)
}

fn check_lockfile_state(dir: &Path) -> Result<bool, String> {
    let npm_lock = dir.join("package-lock.json");
    let has_npm_lock = match fs::symlink_metadata(&npm_lock) {
        Ok(meta) => {
            if is_redirected(&meta) {
                return Err(format!(
                    "Redirected lockfile '{}' is not allowed.",
                    npm_lock.display()
                ));
            }
            if !meta.is_file() {
                return Err(format!(
                    "Lockfile '{}' must be a regular file.",
                    npm_lock.display()
                ));
            }
            true
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => {
            return Err(format!(
                "Failed to inspect lockfile '{}': {err}",
                npm_lock.display()
            ));
        }
    };

    let mut other_found = Vec::new();
    for name in OTHER_LOCKFILES {
        let candidate = dir.join(name);
        match fs::symlink_metadata(&candidate) {
            Ok(meta) => {
                if is_redirected(&meta) {
                    return Err(format!(
                        "Redirected lockfile '{}' is not allowed.",
                        candidate.display()
                    ));
                }
                other_found.push(*name);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(format!(
                    "Failed to inspect lockfile '{}': {err}",
                    candidate.display()
                ));
            }
        }
    }

    if has_npm_lock && !other_found.is_empty() {
        return Err(format!(
            "Mixed lockfiles in '{}': found package-lock.json alongside {}. Keep only package-lock.json for npm.",
            dir.display(),
            other_found.join(", ")
        ));
    }
    if !has_npm_lock && !other_found.is_empty() {
        return Err(format!(
            "Unsupported lockfile(s) in '{}': found {}, but only npm package-lock.json is supported.",
            dir.display(),
            other_found.join(", ")
        ));
    }

    Ok(has_npm_lock)
}

fn resolve_npm_install_dir(canon_root: &Path, launch_dir: &Path) -> Result<PathBuf, String> {
    if check_lockfile_state(launch_dir)? {
        return Ok(launch_dir.to_path_buf());
    }

    let mut cur = launch_dir.parent();
    while let Some(ancestor) = cur {
        if !ancestor.starts_with(canon_root) {
            break;
        }
        let canon_anc = canonical_non_redirected_dir(ancestor, "workspace ancestor")?;
        if check_lockfile_state(&canon_anc)? {
            let rel_member = relative_slash_path(&canon_anc, launch_dir)?;
            let lock_path = canon_anc.join("package-lock.json");
            let lock_json = read_bounded_json(&lock_path, MAX_LOCKFILE_BYTES, "package-lock.json")?
                .ok_or_else(|| format!("Missing lockfile '{}'.", lock_path.display()))?;
            let has_workspace_key = lock_json
                .get("packages")
                .and_then(Value::as_object)
                .is_some_and(|pkgs| pkgs.contains_key(&rel_member));
            if has_workspace_key {
                return Ok(canon_anc);
            }
        }
        if canon_anc == canon_root {
            break;
        }
        cur = ancestor.parent();
    }

    let rel_launch = relative_slash_path(canon_root, launch_dir)?;
    let display_target = if rel_launch.is_empty() {
        ".".to_string()
    } else {
        rel_launch
    };
    Err(format!(
        "No package-lock.json found for '{display_target}' (and no matching workspace entry in an ancestor package-lock.json). Generate package-lock.json with `npm install --package-lock-only` before running QA."
    ))
}

fn relative_slash_path(base: &Path, target: &Path) -> Result<String, String> {
    let rel = target.strip_prefix(base).map_err(|_| {
        format!(
            "Path '{}' is outside base '{}'.",
            target.display(),
            base.display()
        )
    })?;
    let parts: Vec<String> = rel
        .components()
        .filter_map(|comp| match comp {
            std::path::Component::Normal(os) => Some(os.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    Ok(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let dir = std::env::temp_dir().join(format!("qa_forge_deps_{name}_{nonce}"));
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn npm_cmd(args: &[&str], cwd: &str) -> ProcessCommand {
        ProcessCommand {
            command: npm_executable().into(),
            args: args.iter().map(|s| (*s).into()).collect(),
            cwd: cwd.into(),
            timeout_secs: 60,
        }
    }

    fn write_file(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, content).expect("write file");
    }

    #[test]
    fn plans_npm_ci_for_dev_and_start_and_deduplicates() {
        let tmp = TempDir::new("basic_dedup");
        write_file(
            &tmp.path().join("package.json"),
            r#"{"name":"app","dependencies":{"react":"^18.0.0"}}"#,
        );
        write_file(
            &tmp.path().join("package-lock.json"),
            r#"{"name":"app","lockfileVersion":3,"packages":{"":{}}}"#,
        );

        let dev = npm_cmd(&["run", "dev"], "");
        let start = npm_cmd(&["run", "start"], ".");
        let build = npm_cmd(&["run", "build"], "");
        let cargo = ProcessCommand {
            command: "cargo".into(),
            args: vec!["run".into()],
            cwd: String::new(),
            timeout_secs: 60,
        };

        let result = plan(tmp.path(), &[&build, &cargo, &dev, &start]).expect("plan succeeds");
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].command, npm_executable());
        assert_eq!(
            result[0].args,
            vec!["ci", "--ignore-scripts", "--no-audit", "--no-fund"]
        );
        assert_eq!(result[0].cwd, "");
    }

    #[test]
    fn skips_when_node_modules_exists_or_no_deps() {
        let tmp = TempDir::new("skip_complete");
        write_file(
            &tmp.path().join("app/package.json"),
            r#"{"name":"app","dependencies":{"vite":"^5.0.0"}}"#,
        );
        write_file(
            &tmp.path().join("app/package-lock.json"),
            r#"{"name":"app","lockfileVersion":3}"#,
        );
        fs::create_dir_all(tmp.path().join("app/node_modules")).expect("create node_modules");

        write_file(
            &tmp.path().join("nodeps/package.json"),
            r#"{"name":"nodeps","dependencies":{}}"#,
        );

        let app_dev = npm_cmd(&["run", "dev"], "app");
        let nodeps_start = npm_cmd(&["start"], "nodeps");
        let result = plan(tmp.path(), &[&app_dev, &nodeps_start]).expect("plan succeeds");
        assert!(result.is_empty());
    }

    #[test]
    fn supports_npm_workspaces_with_ancestor_lock() {
        let tmp = TempDir::new("workspaces");
        write_file(
            &tmp.path().join("package-lock.json"),
            r#"{"name":"mono","lockfileVersion":3,"packages":{"":{},"apps/web":{"version":"1.0.0"},"apps/api":{"version":"1.0.0"}}}"#,
        );
        write_file(
            &tmp.path().join("apps/web/package.json"),
            r#"{"name":"web","dependencies":{"react":"^18.0.0"}}"#,
        );
        write_file(
            &tmp.path().join("apps/api/package.json"),
            r#"{"name":"api","devDependencies":{"tsx":"^4.0.0"}}"#,
        );

        let web = npm_cmd(&["run", "dev"], "apps/web");
        let api = npm_cmd(&["run", "start"], "apps/api");
        let result = plan(tmp.path(), &[&web, &api]).expect("workspace plan succeeds");
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].cwd, "");
    }

    #[test]
    fn errors_when_no_lock_or_no_workspace_match() {
        let tmp = TempDir::new("nolock");
        write_file(
            &tmp.path().join("package-lock.json"),
            r#"{"name":"mono","lockfileVersion":3,"packages":{"":{}}}"#,
        );
        write_file(
            &tmp.path().join("apps/web/package.json"),
            r#"{"name":"web","dependencies":{"react":"^18.0.0"}}"#,
        );

        let web = npm_cmd(&["run", "dev"], "apps/web");
        let err = plan(tmp.path(), &[&web]).expect_err("missing workspace key must fail");
        assert!(err.contains("package-lock.json"));
        assert!(err.contains("apps/web"));
    }

    #[test]
    fn rejects_mixed_lockfiles_and_unsafe_cwd() {
        let tmp = TempDir::new("mixed_and_unsafe");
        write_file(
            &tmp.path().join("package.json"),
            r#"{"name":"app","dependencies":{"react":"^18.0.0"}}"#,
        );
        write_file(
            &tmp.path().join("package-lock.json"),
            r#"{"name":"app","lockfileVersion":3}"#,
        );
        write_file(&tmp.path().join("yarn.lock"), "");

        let dev = npm_cmd(&["run", "dev"], "");
        let mixed_err = plan(tmp.path(), &[&dev]).expect_err("mixed lockfiles must fail");
        assert!(mixed_err.contains("Mixed lockfiles"));

        let unsafe_cmd = npm_cmd(&["run", "dev"], "../outside");
        let cwd_err = plan(tmp.path(), &[&unsafe_cmd]).expect_err("unsafe cwd must fail");
        assert!(cwd_err.contains("disallowed traversal"));
    }
}
