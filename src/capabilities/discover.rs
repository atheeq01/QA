//! Multi-source capability discovery (manifests, MCP tools/list, OpenAPI, SQLite, tests).
use super::{
    CAPABILITIES_SCHEMA_VERSION, DiscoveredApiEndpoint, DiscoveredDbTable, DiscoveredMcpTool,
    ProjectCapabilities, RequirementSummary, SourceSurface,
};
use crate::workspace::profile::ProjectRuntimeProfile;
use crate::workspace::profile::nested::collect_candidate_dirs;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_SOURCE_SURFACES: usize = 256;
const MAX_UI_SURFACES: usize = 64;
const MAX_API_ENDPOINTS: usize = 256;
pub(super) const MAX_SPEC_BYTES: u64 = 2 * 1024 * 1024;

pub(super) const FIXED_MANIFESTS: &[(&str, &str)] = &[
    ("Cargo.toml", "rust_manifest"),
    ("package.json", "node_manifest"),
    ("tsconfig.json", "typescript_config"),
    ("pyproject.toml", "python_manifest"),
    ("requirements.txt", "python_requirements"),
    ("openapi.json", "openapi_spec"),
    ("swagger.json", "openapi_spec"),
];

pub(super) fn is_redirected(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_type().is_symlink() || (metadata.file_attributes() & 0x400 != 0)
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

pub(super) fn is_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && !is_redirected(&meta))
}

pub(super) fn is_regular_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !is_redirected(&meta))
}

pub(super) fn rel_slash_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

pub(super) fn sorted_regular_files(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut files: Vec<(String, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            if !is_regular_file(&path) {
                return None;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            Some((name, path))
        })
        .collect();
    files.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then_with(|| a.0.cmp(&b.0))
    });
    files
}

pub(super) fn is_dotnet_project_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".sln") || lower.ends_with(".csproj")
}

pub(super) fn is_readme_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "readme" || lower.starts_with("readme.")
}

pub(super) fn is_ui_surface_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        Path::new(&lower).extension().and_then(|ext| ext.to_str()),
        Some("html" | "htm" | "vue" | "svelte" | "razor" | "xaml" | "tsx" | "jsx")
    )
}

pub fn discover_capabilities(
    workspace_id: &str,
    root: &Path,
    profile: Option<&ProjectRuntimeProfile>,
    workspace_fingerprint: String,
) -> Result<ProjectCapabilities, String> {
    let dirs = collect_candidate_dirs(root);
    let source_surfaces = discover_source_surfaces(root, &dirs);
    let api_endpoints = discover_api_endpoints_in_dirs(root, &dirs, profile);
    let database_schemas = discover_sqlite_schemas(root, profile);
    let test_runners = discover_test_runners(&dirs);
    let mcp_tools = discover_mcp_tools(root, profile);
    let requirements = discover_requirements(workspace_id);
    let ui_surfaces = discover_ui_surfaces(root, &dirs, profile);

    Ok(ProjectCapabilities {
        schema_version: CAPABILITIES_SCHEMA_VERSION,
        workspace_id: workspace_id.to_owned(),
        workspace_fingerprint,
        source_surfaces,
        mcp_tools,
        api_endpoints,
        database_schemas,
        ui_surfaces,
        requirements,
        test_runners,
    })
}

fn discover_source_surfaces(root: &Path, dirs: &[PathBuf]) -> Vec<SourceSurface> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for dir in dirs {
        for (file, kind) in FIXED_MANIFESTS {
            if out.len() >= MAX_SOURCE_SURFACES {
                return out;
            }
            let path = dir.join(file);
            if is_regular_file(&path) {
                let rel = rel_slash_path(root, &path);
                if seen.insert(rel.clone()) {
                    out.push(SourceSurface {
                        path: rel,
                        kind: (*kind).to_owned(),
                    });
                }
            }
        }
        for (name, path) in sorted_regular_files(dir) {
            if out.len() >= MAX_SOURCE_SURFACES {
                return out;
            }
            let kind = if is_dotnet_project_name(&name) {
                "dotnet_project"
            } else if is_readme_name(&name) {
                "readme"
            } else {
                continue;
            };
            let rel = rel_slash_path(root, &path);
            if seen.insert(rel.clone()) {
                out.push(SourceSurface {
                    path: rel,
                    kind: kind.to_owned(),
                });
            }
        }
    }
    out
}

pub(crate) fn discover_api_endpoints(
    root: &Path,
    profile: Option<&ProjectRuntimeProfile>,
) -> Vec<DiscoveredApiEndpoint> {
    let dirs = collect_candidate_dirs(root);
    discover_api_endpoints_in_dirs(root, &dirs, profile)
}

fn discover_api_endpoints_in_dirs(
    root: &Path,
    dirs: &[PathBuf],
    profile: Option<&ProjectRuntimeProfile>,
) -> Vec<DiscoveredApiEndpoint> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for dir in dirs {
        for spec_name in ["openapi.json", "swagger.json"] {
            if out.len() >= MAX_API_ENDPOINTS {
                return out;
            }
            let path = dir.join(spec_name);
            if !is_regular_file(&path) {
                continue;
            }
            let Ok(file) = fs::File::open(&path) else {
                continue;
            };
            let mut buf = Vec::new();
            if std::io::Read::read_to_end(
                &mut std::io::Read::take(file, MAX_SPEC_BYTES + 1),
                &mut buf,
            )
            .is_err()
                || buf.len() as u64 > MAX_SPEC_BYTES
            {
                continue;
            }
            if let Ok(val) = serde_json::from_slice::<Value>(&buf)
                && let Some(paths) = val.get("paths").and_then(Value::as_object)
            {
                for (route, methods_val) in paths.iter().take(64) {
                    if let Some(methods) = methods_val.as_object() {
                        for method in methods.keys() {
                            if out.len() >= MAX_API_ENDPOINTS {
                                return out;
                            }
                            let upper = method.to_ascii_uppercase();
                            if matches!(
                                upper.as_str(),
                                "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD"
                            ) && seen.insert((
                                upper.clone(),
                                route.clone(),
                                rel_slash_path(root, &path),
                            )) {
                                out.push(DiscoveredApiEndpoint {
                                    method: upper,
                                    path: route.clone(),
                                    source: rel_slash_path(root, &path),
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(p) = profile {
        for probe in &p.api_checks {
            if out.len() >= MAX_API_ENDPOINTS {
                break;
            }
            let method = probe.method.to_ascii_uppercase();
            if seen.insert((
                method.clone(),
                probe.path.clone(),
                "runtime_profile".to_owned(),
            )) {
                out.push(DiscoveredApiEndpoint {
                    method,
                    path: probe.path.clone(),
                    source: "runtime_profile".to_owned(),
                });
            }
        }
    }
    out
}

fn discover_ui_surfaces(
    root: &Path,
    dirs: &[PathBuf],
    profile: Option<&ProjectRuntimeProfile>,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    if let Some(p) = profile {
        for route in &p.routes {
            if out.len() >= MAX_UI_SURFACES {
                return out;
            }
            let trimmed = route.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
                out.push(trimmed.to_owned());
            }
        }
    }
    for dir in dirs {
        for (name, path) in sorted_regular_files(dir) {
            if out.len() >= MAX_UI_SURFACES {
                return out;
            }
            if is_ui_surface_name(&name) {
                let rel = rel_slash_path(root, &path);
                if seen.insert(rel.clone()) {
                    out.push(rel);
                }
            }
        }
    }
    out
}

pub(super) fn discover_sqlite_schemas(
    root: &Path,
    profile: Option<&ProjectRuntimeProfile>,
) -> Vec<DiscoveredDbTable> {
    let mut tables = Vec::new();
    let Some(db) = profile.and_then(|p| p.database.as_ref()) else {
        return tables;
    };
    if db.kind != "sqlite" || db.target.trim().is_empty() {
        return tables;
    }
    let Ok(root_canon) = root.canonicalize() else {
        return tables;
    };
    let Ok(db_path) = root.join(&db.target).canonicalize() else {
        return tables;
    };
    if !db_path.starts_with(&root_canon) || !is_regular_file(&db_path) {
        return tables;
    }
    let Ok(conn) = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return tables;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name LIMIT 64",
    ) else {
        return tables;
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
        return tables;
    };
    for table in rows.flatten() {
        let mut columns = Vec::new();
        let safe_table = table.replace('"', "\"\"");
        if let Ok(mut col_stmt) = conn.prepare(&format!("PRAGMA table_info(\"{safe_table}\")"))
            && let Ok(col_rows) = col_stmt.query_map([], |r| r.get::<_, String>(1))
        {
            columns.extend(col_rows.flatten());
        }
        tables.push(DiscoveredDbTable { table, columns });
    }
    tables
}

fn discover_test_runners(dirs: &[PathBuf]) -> Vec<String> {
    let mut runners = BTreeSet::new();
    for dir in dirs {
        if is_regular_file(&dir.join("Cargo.toml")) {
            runners.insert("cargo_test".to_owned());
        }
        if is_regular_file(&dir.join("package.json")) {
            runners.insert("node_test".to_owned());
        }
        if is_regular_file(&dir.join("pyproject.toml"))
            || is_regular_file(&dir.join("requirements.txt"))
            || is_regular_dir(&dir.join("tests"))
        {
            runners.insert("python_unittest".to_owned());
        }
        if sorted_regular_files(dir)
            .iter()
            .any(|(name, _)| is_dotnet_project_name(name))
        {
            runners.insert("dotnet_test".to_owned());
        }
    }
    runners.into_iter().collect()
}

pub(super) fn discover_mcp_tools(
    root: &Path,
    profile: Option<&ProjectRuntimeProfile>,
) -> Vec<DiscoveredMcpTool> {
    let mut discovered = Vec::new();
    let Some(p) = profile else {
        return discovered;
    };
    for server in &p.mcp_servers {
        let cwd = if server.cwd.trim().is_empty() {
            root.to_path_buf()
        } else {
            root.join(&server.cwd)
        };
        if !is_regular_dir(&cwd)
            || !cwd
                .canonicalize()
                .is_ok_and(|dir| root.canonicalize().is_ok_and(|base| dir.starts_with(base)))
        {
            continue;
        }
        let args: Vec<&str> = server.args.iter().map(String::as_str).collect();
        if let Ok(tools) = crate::mcp::discover_stdio_tools(&server.command, &args, &cwd) {
            for tool in tools {
                discovered.push(DiscoveredMcpTool {
                    server: server.name.clone(),
                    name: tool.name,
                    description: tool.description,
                    input_schema: tool.input_schema,
                });
            }
        }
    }
    discovered
}

pub(super) fn discover_requirements(workspace_id: &str) -> Vec<RequirementSummary> {
    crate::workspace::report_knowledge::requirements_catalog::extract_requirements_catalog(
        workspace_id,
    )
    .map(|cat| {
        cat.records
            .into_iter()
            .take(64)
            .map(|req| RequirementSummary {
                id: req.requirement_id,
                title: req.section,
            })
            .collect()
    })
    .unwrap_or_default()
}
