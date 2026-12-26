use super::{IndexedFile, Symbol, indexed_bytes};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Default)]
pub(super) struct Metadata {
    pub(super) entries: BTreeSet<Entry>,
    pub(super) dependencies: BTreeSet<Dependency>,
    pub(super) warnings: Vec<String>,
    pub(super) rust_packages: Vec<(String, String)>,
}

#[derive(Serialize, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Entry {
    pub(super) path: String,
    pub(super) line: Option<usize>,
    pub(super) declaration: String,
    pub(super) manifest: Option<String>,
    pub(super) symbol_id: Option<i64>,
}

#[derive(Serialize, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Dependency {
    pub(super) name: String,
    manifest: String,
    kind: String,
    line: Option<usize>,
}

pub(crate) fn is_manifest(name: &str) -> bool {
    matches!(
        name,
        "Cargo.toml" | "package.json" | "pyproject.toml" | "requirements.txt" | "index.html"
    ) || name.ends_with(".csproj")
}

pub(super) fn extract(
    root: &Path,
    files: &[IndexedFile],
    symbols: &[Symbol],
) -> Result<Metadata, String> {
    let mut metadata = Metadata::default();
    let known: BTreeSet<_> = files.iter().map(|file| file.path.as_str()).collect();
    for symbol in symbols {
        let conventional_rust = symbol.name == "main"
            && symbol.path.ends_with(".rs")
            && (symbol.path == "main.rs"
                || symbol.path.ends_with("/main.rs")
                || symbol.path.starts_with("src/bin/")
                || symbol.path.contains("/src/bin/"));
        let csharp =
            symbol.name == "Main" && symbol.kind == "method" && symbol.path.ends_with(".cs");
        if conventional_rust || csharp || symbol.kind == "entry_point" {
            metadata.entries.insert(Entry {
                path: symbol.path.clone(),
                line: Some(symbol.start_line),
                symbol_id: Some(symbol.id),
                declaration: if csharp {
                    "csharp_main_candidate"
                } else if conventional_rust {
                    "rust_main_candidate"
                } else {
                    "syntactic_entry_point"
                }
                .into(),
                manifest: None,
            });
        }
    }
    for file in files {
        let name = file.path.rsplit('/').next().unwrap_or(&file.path);
        if !is_manifest(name) {
            continue;
        }
        let raw = indexed_bytes(root, file)?;
        let Ok(text) = std::str::from_utf8(&raw) else {
            metadata
                .warnings
                .push(format!("{} is not UTF-8", file.path));
            continue;
        };
        let mut manifest = Manifest {
            path: &file.path,
            known: &known,
            symbols,
            metadata: &mut metadata,
        };
        match name {
            "package.json" => manifest.javascript(text),
            "index.html" => manifest.html(text),
            "Cargo.toml" | "pyproject.toml" => manifest.toml(text, name == "Cargo.toml"),
            "requirements.txt" => {
                for (index, line) in text.lines().enumerate() {
                    if let Some(name) = requirement_name(line) {
                        manifest.dependency(name, "requirement", Some(index + 1));
                    }
                }
            }
            _ => manifest.dotnet(text),
        }
    }
    Ok(metadata)
}

struct Manifest<'a> {
    path: &'a str,
    known: &'a BTreeSet<&'a str>,
    symbols: &'a [Symbol],
    metadata: &'a mut Metadata,
}

impl Manifest<'_> {
    fn dependency(&mut self, name: &str, kind: &str, line: Option<usize>) {
        if !name.is_empty()
            && name.len() <= 180
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '@' | '/' | '.' | '_' | '-'))
        {
            self.metadata.dependencies.insert(Dependency {
                name: name.into(),
                manifest: self.path.into(),
                kind: kind.into(),
                line,
            });
        }
    }

    fn entry(&mut self, target: &str, kind: &str, name: Option<&str>) -> bool {
        let parent = self.path.rsplit_once('/').map_or("", |(parent, _)| parent);
        let target = target.strip_prefix("./").unwrap_or(target);
        if target.is_empty()
            || target
                .split('/')
                .any(|part| part.is_empty() || matches!(part, "." | ".."))
        {
            return false;
        }
        let path = if parent.is_empty() {
            target.to_string()
        } else {
            format!("{parent}/{target}")
        };
        if !self.known.contains(path.as_str()) {
            return false;
        }
        let matches: Vec<_> = self
            .symbols
            .iter()
            .filter(|symbol| {
                symbol.path == path
                    && symbol.is_function()
                    && name.is_some_and(|name| symbol.name == name)
            })
            .take(2)
            .collect();
        let (line, symbol_id) = match matches.as_slice() {
            [symbol] => (Some(symbol.start_line), Some(symbol.id)),
            _ => (None, None),
        };
        self.metadata.entries.insert(Entry {
            path,
            line,
            symbol_id,
            declaration: kind.into(),
            manifest: Some(self.path.into()),
        });
        true
    }

    fn javascript(&mut self, text: &str) {
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            self.metadata
                .warnings
                .push(format!("{} is invalid JSON", self.path));
            return;
        };
        for kind in [
            "dependencies",
            "devDependencies",
            "peerDependencies",
            "optionalDependencies",
        ] {
            if let Some(items) = value[kind].as_object() {
                for name in items.keys() {
                    self.dependency(name, kind, None);
                }
            }
        }
        for key in ["main", "module", "bin"] {
            if let Some(target) = value[key].as_str() {
                self.entry(target, key, None);
            } else if key == "bin"
                && let Some(bins) = value[key].as_object()
            {
                for target in bins.values().filter_map(Value::as_str) {
                    self.entry(target, key, None);
                }
            }
        }
        if let Some(exports) = value.get("exports") {
            let mut entries = vec![exports];
            while let Some(export) = entries.pop() {
                match export {
                    Value::String(target) => {
                        self.entry(target, "exports", None);
                    }
                    Value::Object(map) => entries.extend(map.values()),
                    Value::Array(array) => entries.extend(array),
                    _ => {}
                }
            }
        }
        if value["main"].is_null() {
            self.entry("index.js", "node_default_candidate", None);
        }
    }

    fn html(&mut self, text: &str) {
        for (tag, _) in text
            .split("<script")
            .skip(1)
            .filter_map(|part| part.split_once('>'))
        {
            if let Some((_, value)) = tag.split_once(" src=")
                && let Some(target) = quoted_value(value.trim_start())
            {
                self.entry(
                    target.trim_start_matches('/'),
                    "html_script_source_candidate",
                    None,
                );
            }
        }
    }

    fn toml(&mut self, text: &str, cargo: bool) {
        let mut table = "";
        let mut python_dependencies = false;
        for (index, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.starts_with('#') {
                continue;
            }
            if python_dependencies {
                self.python_dependency_list(line, index + 1);
                python_dependencies = !line.trim_end_matches(',').ends_with(']');
                continue;
            }
            if line.starts_with('[') {
                table = line
                    .split('#')
                    .next()
                    .unwrap_or(line)
                    .trim()
                    .trim_matches(['[', ']']);
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim().trim_matches(['"', '\'']);
            let value = value.trim();
            let dependency_table = table.rsplit('.').next().unwrap_or(table);
            if cargo
                && table == "package"
                && key == "name"
                && let Some(package) = quoted_value(value)
            {
                let parent = self
                    .path
                    .rsplit_once('/')
                    .map_or("", |(directory, _)| directory);
                self.metadata
                    .rust_packages
                    .push((parent.into(), package.replace('-', "_")));
            } else if cargo
                && matches!(
                    dependency_table,
                    "dependencies" | "dev-dependencies" | "build-dependencies"
                )
            {
                self.dependency(key, dependency_table, Some(index + 1));
            } else if cargo
                && key == "path"
                && matches!(table, "bin" | "lib" | "example" | "test" | "bench")
                && let Some(path) = quoted_value(value)
            {
                self.entry(path, table, (table == "bin").then_some("main"));
            } else if !cargo
                && table == "project"
                && key == "dependencies"
                && value.starts_with('[')
            {
                self.python_dependency_list(value, index + 1);
                python_dependencies = !value.ends_with(']');
            } else if !cargo
                && matches!(table, "project.scripts" | "project.gui-scripts")
                && let Some((module, symbol)) =
                    quoted_value(value).and_then(|value| value.split_once(':'))
            {
                let module = module.replace('.', "/");
                for prefix in ["", "src/"] {
                    if self.entry(&format!("{prefix}{module}.py"), table, Some(symbol)) {
                        break;
                    }
                }
            }
        }
        if cargo {
            self.entry(
                "src/main.rs",
                "cargo_default_binary_candidate",
                Some("main"),
            );
            self.entry("src/lib.rs", "cargo_default_library_candidate", None);
        }
    }

    fn python_dependency_list(&mut self, line: &str, number: usize) {
        let mut rest = line;
        while let Some(index) = rest.find(['"', '\'']) {
            let quote = rest.as_bytes()[index] as char;
            rest = &rest[index + 1..];
            let Some(end) = rest.find(quote) else { break };
            if let Some(name) = requirement_name(&rest[..end]) {
                self.dependency(name, "project.dependencies", Some(number));
            }
            rest = &rest[end + 1..];
            if rest.trim_start().starts_with('#') {
                break;
            }
        }
    }

    fn dotnet(&mut self, text: &str) {
        let mut line = 1;
        let mut rest = text;
        while let Some((before, element)) = rest.split_once('<') {
            line += before.bytes().filter(|c| *c == b'\n').count();
            if let Some(comment) = element.strip_prefix("!--") {
                let Some((comment, next)) = comment.split_once("-->") else {
                    break;
                };
                line += comment.bytes().filter(|c| *c == b'\n').count();
                rest = next;
                continue;
            }
            let Some((tag, next)) = element.split_once('>') else {
                break;
            };
            if let Some(attributes) = tag
                .strip_prefix("PackageReference")
                .filter(|rest| rest.starts_with(char::is_whitespace))
                && let Some((_, value)) = attributes.split_once("Include")
                && let Some(value) = value
                    .trim_start()
                    .strip_prefix('=')
                    .and_then(|value| quoted_value(value.trim_start()))
            {
                self.dependency(value, "PackageReference", Some(line));
            }
            line += tag.bytes().filter(|c| *c == b'\n').count();
            rest = next;
        }
    }
}

fn quoted_value(value: &str) -> Option<&str> {
    let first = value.chars().next()?;
    matches!(first, '"' | '\'')
        .then(|| value[1..].split_once(first).map(|(value, _)| value))
        .flatten()
}

fn requirement_name(raw: &str) -> Option<&str> {
    let name = raw
        .trim_start()
        .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '.' | '_' | '-'))
        .next()?;
    (!name.is_empty() && name.starts_with(|c: char| c.is_ascii_alphanumeric())).then_some(name)
}
