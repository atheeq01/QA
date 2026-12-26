use super::is_redirected;
use serde::Serialize;
use std::fs;
use std::path::Path;

const MAX_ENTRIES: usize = 20_000;
const MAX_DEPTH: usize = 12;

#[derive(Default, Serialize)]
pub(super) struct Inventory {
    pub(super) files: usize,
    skipped: usize,
    pub(super) limited: bool,
    pub(super) packages: Vec<Package>,
    #[serde(skip)]
    pub(super) paths: Vec<String>,
}

#[derive(Serialize)]
pub(super) struct Package {
    pub(super) manifest: String,
    pub(super) ecosystem: &'static str,
}

pub(super) fn scan(root: &Path) -> Result<Inventory, String> {
    let mut inventory = Inventory::default();
    let mut directories = vec![(root.to_path_buf(), 0)];
    let mut inspected = 0;
    'scan: while let Some((directory, depth)) = directories.pop() {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(err) if depth == 0 => return Err(format!("Reading workspace folder: {err}")),
            Err(_) => {
                inventory.skipped += 1;
                continue;
            }
        };
        for entry in entries {
            if inspected == MAX_ENTRIES {
                inventory.limited = true;
                break 'scan;
            }
            inspected += 1;
            let Ok(entry) = entry else {
                inventory.skipped += 1;
                continue;
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.')
                || matches!(
                    name.as_ref(),
                    ".git"
                        | ".agents"
                        | ".codex"
                        | ".qa-data"
                        | "node_modules"
                        | "target"
                        | "dist"
                        | "bin"
                        | "obj"
                        | ".venv"
                        | "__pycache__"
                        | "vendor"
                        | "build"
                        | "venv"
                        | "coverage"
                )
            {
                inventory.skipped += 1;
                continue;
            }
            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                inventory.skipped += 1;
                continue;
            };
            if is_redirected(&metadata) {
                inventory.skipped += 1;
            } else if metadata.is_dir() {
                if depth == MAX_DEPTH {
                    inventory.limited = true;
                    inventory.skipped += 1;
                } else {
                    directories.push((path, depth + 1));
                }
            } else if metadata.is_file()
                && let Ok(relative) = path.strip_prefix(root)
            {
                inventory.files += 1;
                let relative = relative.to_string_lossy().replace('\\', "/");
                if let Some(ecosystem) = ecosystem(&name) {
                    inventory.packages.push(Package {
                        manifest: relative.clone(),
                        ecosystem,
                    });
                }
                inventory.paths.push(relative);
            }
        }
    }
    inventory
        .packages
        .sort_by(|a, b| a.manifest.cmp(&b.manifest));
    inventory.paths.sort();
    Ok(inventory)
}

fn ecosystem(name: &str) -> Option<&'static str> {
    match name {
        "Cargo.toml" => Some("Rust"),
        "package.json" => Some("JavaScript / TypeScript"),
        "pyproject.toml" | "requirements.txt" => Some("Python"),
        "go.mod" => Some("Go"),
        "pom.xml" | "build.gradle" | "build.gradle.kts" => Some("JVM"),
        "composer.json" => Some("PHP"),
        "Gemfile" => Some("Ruby"),
        "Package.swift" => Some("Swift"),
        "pubspec.yaml" => Some("Dart"),
        name if [".csproj", ".fsproj", ".vbproj"]
            .iter()
            .any(|suffix| name.ends_with(suffix)) =>
        {
            Some(".NET")
        }
        _ => None,
    }
}
