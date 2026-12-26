//! Fingerprint-keyed local cache for discovered project capabilities.
use super::{CAPABILITIES_SCHEMA_VERSION, ProjectCapabilities, discover};
use crate::workspace::profile::ProjectRuntimeProfile;
use crate::workspace::profile::nested::collect_candidate_dirs;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::Path;

const MAX_FINGERPRINT_FILE_BYTES: usize = 512 * 1024;
const MAX_FINGERPRINT_TOTAL_BYTES: usize = 8 * 1024 * 1024;

fn cache_path(workspace_id: &str) -> std::path::PathBuf {
    let safe: String = workspace_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    std::path::PathBuf::from(".qa-data")
        .join("capabilities")
        .join(format!("{safe}.json"))
}

fn hash_bounded_file(
    hasher: &mut Sha256,
    root: &Path,
    path: &Path,
    per_file_cap: usize,
    remaining_bytes: &mut usize,
) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if !meta.is_file() || discover::is_redirected(&meta) {
        return;
    }
    let rel = discover::rel_slash_path(root, path);
    hasher.update(rel.len().to_le_bytes());
    hasher.update(rel.as_bytes());
    hasher.update(meta.len().to_le_bytes());

    let to_read = per_file_cap.min(*remaining_bytes);
    if meta.len() > to_read as u64
        && let Ok(modified) = meta.modified()
        && let Ok(time) = modified.duration_since(std::time::UNIX_EPOCH)
    {
        hasher.update(time.as_nanos().to_le_bytes());
    }
    if to_read == 0 {
        return;
    }
    let Ok(file) = fs::File::open(path) else {
        return;
    };
    let mut buf = Vec::new();
    if file.take(to_read as u64).read_to_end(&mut buf).is_ok() {
        *remaining_bytes = remaining_bytes.saturating_sub(buf.len());
        hasher.update(buf.len().to_le_bytes());
        hasher.update(&buf);
    }
}

pub fn compute_workspace_fingerprint(
    root: &Path,
    profile: Option<&ProjectRuntimeProfile>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(CAPABILITIES_SCHEMA_VERSION.to_le_bytes());
    hasher.update(root.to_string_lossy().as_bytes());
    if let Some(p) = profile
        && let Ok(json) = serde_json::to_vec(p)
    {
        hasher.update(json.len().to_le_bytes());
        hasher.update(&json);
    }

    let dirs = collect_candidate_dirs(root);
    hasher.update(dirs.len().to_le_bytes());
    let mut remaining_bytes = MAX_FINGERPRINT_TOTAL_BYTES;

    for dir in &dirs {
        let rel_dir = discover::rel_slash_path(root, dir);
        hasher.update(rel_dir.len().to_le_bytes());
        hasher.update(rel_dir.as_bytes());
        hasher.update([u8::from(discover::is_regular_dir(&dir.join("tests")))]);

        for (file, _) in discover::FIXED_MANIFESTS {
            let cap = if *file == "openapi.json" || *file == "swagger.json" {
                discover::MAX_SPEC_BYTES as usize
            } else {
                MAX_FINGERPRINT_FILE_BYTES
            };
            hash_bounded_file(
                &mut hasher,
                root,
                &dir.join(file),
                cap,
                &mut remaining_bytes,
            );
        }

        for (name, path) in discover::sorted_regular_files(dir) {
            if discover::is_dotnet_project_name(&name)
                || discover::is_readme_name(&name)
                || discover::is_ui_surface_name(&name)
            {
                hash_bounded_file(
                    &mut hasher,
                    root,
                    &path,
                    MAX_FINGERPRINT_FILE_BYTES,
                    &mut remaining_bytes,
                );
            }
        }
    }

    format!("{:x}", hasher.finalize())
}

/// Loads cached capabilities when the workspace fingerprint matches, or discovers and caches them.
pub fn load_or_discover_capabilities(
    workspace_id: &str,
    root: &Path,
    profile: Option<&ProjectRuntimeProfile>,
) -> Result<(ProjectCapabilities, bool), String> {
    if let Some(profile) = profile {
        profile.validate(root)?;
    }
    let fingerprint = compute_workspace_fingerprint(root, profile);
    let path = cache_path(workspace_id);
    if let Ok(raw) = fs::read_to_string(&path)
        && let Ok(mut cached) = serde_json::from_str::<ProjectCapabilities>(&raw)
        && cached.schema_version == CAPABILITIES_SCHEMA_VERSION
        && cached.workspace_id == workspace_id
        && cached.workspace_fingerprint == fingerprint
    {
        // These sources can change independently of workspace manifests.
        cached.database_schemas = discover::discover_sqlite_schemas(root, profile);
        cached.requirements = discover::discover_requirements(workspace_id);
        cached.mcp_tools = discover::discover_mcp_tools(root, profile);
        return Ok((cached, true));
    }

    let caps = discover::discover_capabilities(workspace_id, root, profile, fingerprint)?;
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&caps) {
        let _ = fs::write(&path, json);
    }
    Ok((caps, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::DiscoveredMcpTool;
    use serde_json::json;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("qa_forge_caps_unit_{label}_{nanos}"));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn discovers_nested_manifests_readmes_openapi_ui_surfaces_and_runners() {
        let root = temp_dir("nested");
        fs::create_dir_all(root.join("apps/web/src/pages")).unwrap();
        fs::create_dir_all(root.join("services/api")).unwrap();
        fs::create_dir_all(root.join("services/py/tests")).unwrap();
        fs::create_dir_all(root.join("desktop")).unwrap();
        fs::create_dir_all(root.join("docs")).unwrap();

        fs::write(root.join("apps/web/package.json"), "{\"name\":\"web\"}").unwrap();
        fs::write(root.join("apps/web/index.html"), "<html></html>").unwrap();
        fs::write(
            root.join("apps/web/src/pages/Login.tsx"),
            "export function Login() { return null; }",
        )
        .unwrap();
        fs::write(
            root.join("services/api/Cargo.toml"),
            "[package]\nname=\"api\"\nversion=\"0.1.0\"\n",
        )
        .unwrap();
        fs::write(
            root.join("services/api/openapi.json"),
            json!({
                "openapi": "3.0.0",
                "paths": { "/v1/orders": { "get": {}, "post": {} } }
            })
            .to_string(),
        )
        .unwrap();
        fs::write(root.join("desktop/App.csproj"), "<Project></Project>").unwrap();
        fs::write(root.join("docs/README.md"), "# Guide\n").unwrap();

        let fp1 = compute_workspace_fingerprint(&root, None);
        let caps = discover::discover_capabilities("nested-ws", &root, None, fp1.clone())
            .expect("discover nested capabilities");

        assert!(
            caps.source_surfaces
                .iter()
                .any(|s| s.path == "apps/web/package.json" && s.kind == "node_manifest")
        );
        assert!(
            caps.source_surfaces
                .iter()
                .any(|s| s.path == "services/api/Cargo.toml" && s.kind == "rust_manifest")
        );
        assert!(
            caps.source_surfaces
                .iter()
                .any(|s| s.path == "services/api/openapi.json" && s.kind == "openapi_spec")
        );
        assert!(
            caps.source_surfaces
                .iter()
                .any(|s| s.path == "desktop/App.csproj" && s.kind == "dotnet_project")
        );
        assert!(
            caps.source_surfaces
                .iter()
                .any(|s| s.path == "docs/README.md" && s.kind == "readme")
        );
        assert!(caps.api_endpoints.iter().any(|e| e.method == "POST"
            && e.path == "/v1/orders"
            && e.source == "services/api/openapi.json"));
        assert!(caps.ui_surfaces.contains(&"apps/web/index.html".to_owned()));
        assert!(
            caps.ui_surfaces
                .contains(&"apps/web/src/pages/Login.tsx".to_owned())
        );
        for runner in ["cargo_test", "node_test", "dotnet_test", "python_unittest"] {
            assert!(
                caps.test_runners.contains(&runner.to_owned()),
                "missing runner {runner}"
            );
        }

        // Same-length edit to nested manifest must invalidate the fingerprint.
        fs::write(root.join("apps/web/package.json"), "{\"name\":\"app\"}").unwrap();
        let fp2 = compute_workspace_fingerprint(&root, None);
        assert_ne!(fp1, fp2);

        // Same-length edit to nested README must invalidate the fingerprint.
        fs::write(root.join("docs/README.md"), "# Notes\n").unwrap();
        let fp3 = compute_workspace_fingerprint(&root, None);
        assert_ne!(fp2, fp3);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn skips_redirected_files_and_refreshes_mcp_inventory_on_cache_hit() {
        let root = temp_dir("redirect_refresh");
        let outside = temp_dir("outside");
        let outside_spec = outside.join("openapi.json");
        fs::write(
            &outside_spec,
            json!({ "openapi": "3.0.0", "paths": { "/secret": { "get": {} } } }).to_string(),
        )
        .unwrap();

        #[cfg(windows)]
        let symlink_ok =
            std::os::windows::fs::symlink_file(&outside_spec, root.join("openapi.json")).is_ok();
        #[cfg(not(windows))]
        let symlink_ok =
            std::os::unix::fs::symlink(&outside_spec, root.join("openapi.json")).is_ok();

        if symlink_ok {
            let caps = discover::discover_capabilities(
                "redirect-ws",
                &root,
                None,
                compute_workspace_fingerprint(&root, None),
            )
            .unwrap();
            assert!(
                !caps.api_endpoints.iter().any(|e| e.path == "/secret"),
                "redirected OpenAPI spec must be skipped"
            );
        }

        let ws_id = format!(
            "unit_refresh_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let (_, cached_first) = load_or_discover_capabilities(&ws_id, &root, None).unwrap();
        assert!(!cached_first);

        let cp = cache_path(&ws_id);
        let mut stale: ProjectCapabilities =
            serde_json::from_str(&fs::read_to_string(&cp).unwrap()).unwrap();
        stale.mcp_tools.push(DiscoveredMcpTool {
            server: "stale".into(),
            name: "stale_tool".into(),
            description: String::new(),
            input_schema: json!({}),
        });
        fs::write(&cp, serde_json::to_string(&stale).unwrap()).unwrap();

        let (refreshed, cached_hit) = load_or_discover_capabilities(&ws_id, &root, None).unwrap();
        assert!(cached_hit);
        assert!(
            refreshed.mcp_tools.is_empty(),
            "cache hit must refresh configured server inventories"
        );

        let _ = fs::remove_file(&cp);
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }
}
