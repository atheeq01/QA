//! Dynamic, fingerprinted capability discovery and caching for any project.
use crate::workspace::profile::{ProcessCommand, ProjectRuntimeProfile};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub const CAPABILITIES_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredRoute {
    pub method: String,
    pub path: String,
    pub source_file: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DiscoveredMcpTool {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub input_schema: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredTable {
    pub name: String,
    pub columns: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequirementsSummary {
    pub total_requirements: usize,
    pub requirement_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectCapabilities {
    pub schema_version: u32,
    pub workspace_id: String,
    pub fingerprint: String,
    pub languages: Vec<String>,
    pub test_runners: Vec<String>,
    pub source_symbols_count: usize,
    pub routes: Vec<DiscoveredRoute>,
    pub mcp_tools: Vec<DiscoveredMcpTool>,
    pub database_tables: Vec<DiscoveredTable>,
    pub requirements_summary: RequirementsSummary,
    pub live_ui_surfaces: Vec<String>,
    #[serde(default)]
    pub from_cache: bool,
}

fn cache_path(workspace_id: &str) -> PathBuf {
    PathBuf::from(".qa-data")
        .join("workspaces")
        .join(workspace_id)
        .join("capabilities_cache.json")
}

pub fn compute_workspace_fingerprint(
    root: &Path,
    profile: Option<&ProjectRuntimeProfile>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(CAPABILITIES_SCHEMA_VERSION.to_le_bytes());
    if let Some(p) = profile
        && let Ok(json) = serde_json::to_string(p)
    {
        hasher.update(json.as_bytes());
    }
    let mut entries = Vec::new();
    collect_fingerprint_entries(root, root, 0, &mut entries);
    entries.sort();
    for entry in entries {
        hasher.update(entry.as_bytes());
        hasher.update(b"\n");
    }
    format!("{:x}", hasher.finalize())
}

fn collect_fingerprint_entries(root: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
    if depth > 4 || out.len() >= 512 {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(
            name_str.as_ref(),
            ".git"
                | "target"
                | "node_modules"
                | ".qa-data"
                | "bin"
                | "obj"
                | "__pycache__"
                | ".venv"
        ) {
            continue;
        }
        if path.is_dir() {
            collect_fingerprint_entries(root, &path, depth + 1, out);
        } else if let Ok(meta) = entry.metadata() {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            out.push(format!("{}:{}:{}", rel.display(), meta.len(), mtime));
        }
    }
}

pub fn discover_and_cache_capabilities(
    workspace_id: &str,
    root: &Path,
    profile: Option<&ProjectRuntimeProfile>,
) -> Result<ProjectCapabilities, String> {
    let fingerprint = compute_workspace_fingerprint(root, profile);
    let path = cache_path(workspace_id);
    if let Ok(raw) = fs::read_to_string(&path)
        && let Ok(mut cached) = serde_json::from_str::<ProjectCapabilities>(&raw)
        && cached.schema_version == CAPABILITIES_SCHEMA_VERSION
        && cached.fingerprint == fingerprint
    {
        cached.from_cache = true;
        return Ok(cached);
    }

    let mut languages = BTreeSet::new();
    let mut test_runners = BTreeSet::new();
    let mut routes = Vec::new();
    let mut db_paths = Vec::new();

    scan_directory(
        root,
        root,
        0,
        &mut languages,
        &mut test_runners,
        &mut routes,
        &mut db_paths,
    );

    let mut database_tables = Vec::new();
    if let Some(p) = profile
        && let Some(db) = &p.database
        && db.kind == "sqlite"
        && !db.target.trim().is_empty()
    {
        let db_path = root.join(&db.target);
        if db_path.is_file() {
            database_tables.extend(introspect_sqlite(&db_path));
        }
    }
    for db_path in db_paths.into_iter().take(3) {
        if database_tables.is_empty() {
            database_tables.extend(introspect_sqlite(&db_path));
        }
    }

    let mcp_tools = profile
        .and_then(|p| p.mcp_server.as_ref())
        .map(|cmd| discover_mcp_tools(root, cmd))
        .transpose()?
        .unwrap_or_default();

    let caps = ProjectCapabilities {
        schema_version: CAPABILITIES_SCHEMA_VERSION,
        workspace_id: workspace_id.to_owned(),
        fingerprint,
        languages: languages.into_iter().collect(),
        test_runners: test_runners.into_iter().collect(),
        source_symbols_count: 0,
        routes,
        mcp_tools,
        database_tables,
        requirements_summary: RequirementsSummary::default(),
        live_ui_surfaces: Vec::new(),
        from_cache: false,
    };

    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&caps) {
        let _ = fs::write(&path, json);
    }
    Ok(caps)
}

fn scan_directory(
    root: &Path,
    dir: &Path,
    depth: usize,
    languages: &mut BTreeSet<String>,
    test_runners: &mut BTreeSet<String>,
    routes: &mut Vec<DiscoveredRoute>,
    db_paths: &mut Vec<PathBuf>,
) {
    if depth > 4 || routes.len() >= 128 {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(
            name_str.as_ref(),
            ".git"
                | "target"
                | "node_modules"
                | ".qa-data"
                | "bin"
                | "obj"
                | "__pycache__"
                | ".venv"
        ) {
            continue;
        }
        if path.is_dir() {
            scan_directory(
                root,
                &path,
                depth + 1,
                languages,
                test_runners,
                routes,
                db_paths,
            );
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        match name_str.as_ref() {
            "Cargo.toml" => {
                languages.insert("rust".into());
                test_runners.insert("cargo test".into());
            }
            "package.json" => {
                languages.insert("javascript".into());
                test_runners.insert("npm test".into());
            }
            "tsconfig.json" => {
                languages.insert("typescript".into());
            }
            "pyproject.toml" | "pytest.ini" | "requirements.txt" => {
                languages.insert("python".into());
                test_runners.insert("pytest".into());
            }
            _ if name_str.ends_with(".csproj") || name_str.ends_with(".sln") => {
                languages.insert("dotnet".into());
                test_runners.insert("dotnet test".into());
            }
            _ if name_str.ends_with(".sqlite") || name_str.ends_with(".db") => {
                db_paths.push(path.clone());
            }
            _ if name_str.eq_ignore_ascii_case("openapi.json")
                || name_str.eq_ignore_ascii_case("swagger.json") =>
            {
                if let Ok(raw) = fs::read_to_string(&path)
                    && let Ok(val) = serde_json::from_str::<Value>(&raw)
                    && let Some(paths) = val.get("paths").and_then(Value::as_object)
                {
                    for (route_path, methods) in paths {
                        if let Some(m_obj) = methods.as_object() {
                            for method in m_obj.keys() {
                                routes.push(DiscoveredRoute {
                                    method: method.to_ascii_uppercase(),
                                    path: route_path.clone(),
                                    source_file: rel.clone(),
                                });
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if matches!(ext, "py" | "js" | "ts" | "cs" | "rs")
            && let Ok(raw) = fs::read_to_string(&path)
        {
            extract_routes_from_source(&raw, &rel, routes);
        }
    }
}

fn extract_routes_from_source(source: &str, rel: &str, routes: &mut Vec<DiscoveredRoute>) {
    for line in source.lines() {
        let trimmed = line.trim();
        for method in ["get", "post", "put", "delete", "patch"] {
            let patterns = [
                format!(".{method}("),
                format!("app.{method}("),
                format!("router.{method}("),
                format!("[Http{}]", capitalize(method)),
            ];
            if patterns.iter().any(|p| trimmed.contains(p))
                && let Some(route_path) = extract_first_quoted_path(trimmed)
            {
                routes.push(DiscoveredRoute {
                    method: method.to_ascii_uppercase(),
                    path: route_path,
                    source_file: rel.to_owned(),
                });
            }
        }
    }
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

fn extract_first_quoted_path(line: &str) -> Option<String> {
    for quote in ['"', '\''] {
        if let Some(start) = line.find(quote) {
            let rest = &line[start + 1..];
            if let Some(end) = rest.find(quote) {
                let candidate = &rest[..end];
                if candidate.starts_with('/') {
                    return Some(candidate.to_owned());
                }
            }
        }
    }
    None
}

pub fn introspect_sqlite(db_path: &Path) -> Vec<DiscoveredTable> {
    let Ok(conn) = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    ) else {
        return Vec::new();
    };
    let table_names: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .ok()
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default();

    table_names
        .into_iter()
        .map(|name| {
            let pragma = format!("PRAGMA table_info(\"{}\")", name.replace('"', "\"\""));
            let columns = conn
                .prepare(&pragma)
                .ok()
                .and_then(|mut s| {
                    s.query_map([], |r| r.get::<_, String>(1))
                        .ok()
                        .map(|rows| rows.flatten().collect())
                })
                .unwrap_or_default();
            DiscoveredTable { name, columns }
        })
        .collect()
}

pub fn discover_mcp_tools(
    root: &Path,
    cmd_spec: &ProcessCommand,
) -> Result<Vec<DiscoveredMcpTool>, String> {
    let root_canon = root
        .canonicalize()
        .map_err(|e| format!("Invalid workspace root '{}': {e}", root.display()))?;
    let cwd = if cmd_spec.cwd.trim().is_empty() {
        root_canon.clone()
    } else {
        let candidate = root.join(&cmd_spec.cwd);
        let canon = candidate
            .canonicalize()
            .map_err(|e| format!("Invalid MCP cwd '{}': {e}", cmd_spec.cwd))?;
        if !canon.starts_with(&root_canon) {
            return Err(format!("MCP cwd '{}' escapes workspace root", cmd_spec.cwd));
        }
        canon
    };
    let args: Vec<_> = cmd_spec.args.iter().map(String::as_str).collect();
    Ok(
        crate::mcp::discover_stdio_tools(&cmd_spec.command, &args, &cwd)?
            .into_iter()
            .map(|tool| DiscoveredMcpTool {
                name: tool.name,
                description: tool.description,
                input_schema: tool.input_schema,
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("qa_forge_caps_{label}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn discovers_routes_sqlite_and_caches_by_fingerprint() {
        let dir = temp_dir("cache");
        fs::write(dir.join("pyproject.toml"), "[project]\nname='demo'\n").unwrap();
        fs::write(
            dir.join("app.py"),
            "@app.get('/health')\ndef health(): return {'ok': True}\n",
        )
        .unwrap();
        let db_path = dir.join("app.sqlite");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "CREATE TABLE items (id INTEGER PRIMARY KEY, title TEXT)",
            [],
        )
        .unwrap();
        drop(conn);

        let ws = format!(
            "test-caps-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let first = discover_and_cache_capabilities(&ws, &dir, None).unwrap();
        assert!(!first.from_cache);
        assert!(first.languages.contains(&"python".to_owned()));
        assert!(first.routes.iter().any(|r| r.path == "/health"));
        assert!(first.database_tables.iter().any(|t| t.name == "items"));

        let second = discover_and_cache_capabilities(&ws, &dir, None).unwrap();
        assert!(second.from_cache);
        assert_eq!(first.fingerprint, second.fingerprint);

        fs::write(
            dir.join("app.py"),
            "@app.get('/health')\ndef health(): return {'ok': True}\n@app.post('/items')\ndef create(): pass\n",
        )
        .unwrap();
        let third = discover_and_cache_capabilities(&ws, &dir, None).unwrap();
        assert!(!third.from_cache);
        assert_ne!(first.fingerprint, third.fingerprint);
        assert!(third.routes.iter().any(|r| r.path == "/items"));

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(PathBuf::from(".qa-data").join("workspaces").join(&ws));
    }
}
