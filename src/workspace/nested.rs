//! Deterministic, bounded recursive discovery for nested workspace runtimes.
use super::is_redirected;
use std::collections::{BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

pub(super) const MAX_DISCOVERY_DEPTH: usize = 6;
pub(super) const MAX_DISCOVERY_DIRS: usize = 512;

const EXCLUDED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".qa-data",
    "dist",
    "build",
    "out",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".vite",
    ".turbo",
    ".cache",
    "vendor",
    "venv",
    ".venv",
    "__pycache__",
    ".pytest_cache",
    "bin",
    "obj",
    "coverage",
    "pkg",
    "tmp",
    "temp",
    ".idea",
    ".vscode",
];

pub(super) fn is_excluded_dir_name(name: &str) -> bool {
    if name.starts_with('.') {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    EXCLUDED_DIRS.contains(&lower.as_str())
}

pub(crate) fn relative_slash_path(root: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(root)
        .ok()
        .and_then(|p| p.to_str())
        .map(|s| s.replace('\\', "/"))
}

/// Collects non-redirected, non-excluded directories under `root` in deterministic
/// breadth-first order, bounded by `MAX_DISCOVERY_DEPTH` and `MAX_DISCOVERY_DIRS`.
pub(crate) fn collect_candidate_dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let Ok(root_meta) = fs::symlink_metadata(root) else {
        return dirs;
    };
    if !root_meta.is_dir() || is_redirected(&root_meta) {
        return dirs;
    }

    let mut seen_canonical = BTreeSet::new();
    if let Ok(canon) = root.canonicalize() {
        seen_canonical.insert(canon);
    }

    let mut queue = VecDeque::new();
    queue.push_back((root.to_path_buf(), 0usize));

    while let Some((dir, depth)) = queue.pop_front() {
        dirs.push(dir.clone());
        if dirs.len() >= MAX_DISCOVERY_DIRS || depth >= MAX_DISCOVERY_DEPTH {
            continue;
        }

        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<(String, PathBuf)> = Vec::new();
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_dir() || is_redirected(&meta) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if is_excluded_dir_name(&name) {
                continue;
            }
            if let Ok(canon) = path.canonicalize()
                && !seen_canonical.insert(canon)
            {
                continue;
            }
            children.push((name, path));
        }
        children.sort_by(|a, b| {
            a.0.to_ascii_lowercase()
                .cmp(&b.0.to_ascii_lowercase())
                .then_with(|| a.0.cmp(&b.0))
        });
        for (_, child_path) in children {
            if dirs.len() + queue.len() >= MAX_DISCOVERY_DIRS {
                break;
            }
            queue.push_back((child_path, depth + 1));
        }
    }

    dirs
}

/// Discovers `src-tauri/target` directories across bounded nested workspace paths
/// without recursing into `target` or excluded/redirected directories.
pub(super) fn discover_tauri_target_dirs(root: &Path) -> Vec<PathBuf> {
    let mut targets = Vec::new();
    for dir in collect_candidate_dirs(root) {
        if dir.file_name().and_then(|n| n.to_str()) == Some("src-tauri") {
            let target = dir.join("target");
            if let Ok(meta) = fs::symlink_metadata(&target)
                && meta.is_dir()
                && !is_redirected(&meta)
            {
                targets.push(target);
            }
        }
    }
    targets
}
