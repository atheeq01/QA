//! Read-only full-codebase startup analyzer ("How to start this project").
use super::is_redirected;
use super::profile::{
    AppKind, ProcessCommand, discover_tauri_executables, nested, validate_command,
    validate_loopback_http_url, vite_config,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

pub const STARTUP_PLAN_SCHEMA_VERSION: u32 = 1;
const MAX_MANIFEST_BYTES: usize = 65_536;
const MAX_README_BYTES: usize = 32_768;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceRole {
    Backend,
    Frontend,
    Worker,
    Desktop,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupService {
    pub id: String,
    pub name: String,
    pub role: ServiceRole,
    pub framework: String,
    pub cwd: String,
    pub command: Option<ProcessCommand>,
    pub url: Option<String>,
    pub ready_url: Option<String>,
    pub port: Option<u16>,
    pub env_hints: Vec<String>,
    pub missing_deps: Option<String>,
    pub evidence: Vec<String>,
    pub can_auto_start: bool,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectStartupPlan {
    pub schema_version: u32,
    pub workspace_id: String,
    pub app_kind: AppKind,
    pub services: Vec<StartupService>,
    pub primary_frontend_url: Option<String>,
    pub primary_backend_url: Option<String>,
    pub prerequisites: Vec<String>,
    pub readme_hints: Vec<String>,
    pub summary: String,
}

pub fn analyze_project_startup(workspace_id: &str, root: &Path) -> ProjectStartupPlan {
    let candidate_dirs = nested::collect_candidate_dirs(root);
    let mut services = Vec::new();
    let mut prerequisites = Vec::new();
    let mut has_web = false;
    let mut has_api = false;
    let mut has_tauri = false;
    let mut has_python_desktop = false;

    let env_hints = collect_env_hints(root, &mut prerequisites);
    collect_docker_prerequisites(root, &mut prerequisites);
    let readme_hints = collect_readme_hints(root);

    // Collect Vite proxy port if a frontend vite.config.* declares one, to help Node APIs.
    let mut vite_proxy_port: Option<u16> = None;
    for dir in &candidate_dirs {
        for ext in ["ts", "js", "mts", "mjs", "cts", "cjs"] {
            let cfg = dir.join(format!("vite.config.{ext}"));
            if let Some(raw) = read_bounded(&cfg, MAX_MANIFEST_BYTES)
                && let Some(port) = vite_config::proxy_port(&raw)
            {
                vite_proxy_port = Some(port);
                break;
            }
        }
        if vite_proxy_port.is_some() {
            break;
        }
    }

    for dir in &candidate_dirs {
        let rel_cwd = nested::relative_slash_path(root, dir).unwrap_or_default();

        // 1. Node / JS / TS (Frontend or Backend)
        if let Some(pkg_raw) = read_bounded(&dir.join("package.json"), MAX_MANIFEST_BYTES)
            && let Ok(pkg) = serde_json::from_str::<Value>(&pkg_raw)
            && let Some(svc) =
                analyze_node_package(root, dir, &rel_cwd, &pkg, &env_hints, vite_proxy_port)
        {
            match svc.role {
                ServiceRole::Frontend => has_web = true,
                ServiceRole::Backend => has_api = true,
                _ => {}
            }
            services.push(svc);
        }

        // 2. Python (FastAPI / Django / Flask / Tkinter)
        let py_raw = read_bounded(&dir.join("pyproject.toml"), MAX_MANIFEST_BYTES);
        let req_raw = read_bounded(&dir.join("requirements.txt"), MAX_MANIFEST_BYTES);
        let manage_py = dir.join("manage.py").is_file();
        if py_raw.is_some() || req_raw.is_some() || manage_py {
            let py_text = format!(
                "{}\n{}",
                py_raw.unwrap_or_default(),
                req_raw.unwrap_or_default()
            )
            .to_ascii_lowercase();
            if let Some(svc) = analyze_python_dir(root, dir, &rel_cwd, &py_text, &env_hints) {
                match svc.role {
                    ServiceRole::Backend => has_api = true,
                    ServiceRole::Desktop => has_python_desktop = true,
                    _ => {}
                }
                services.push(svc);
            }
        }

        // 3. Rust (Tauri or Axum/Actix/Rocket/Warp)
        if let Some(cargo_raw) = read_bounded(&dir.join("Cargo.toml"), MAX_MANIFEST_BYTES) {
            let lower = cargo_raw.to_ascii_lowercase();
            if lower.contains("tauri") {
                has_tauri = true;
            } else if lower.contains("axum")
                || lower.contains("actix-web")
                || lower.contains("rocket")
                || lower.contains("warp")
            {
                has_api = true;
                let mut svc = StartupService {
                    id: make_service_id("rust-api", &rel_cwd),
                    name: if rel_cwd.is_empty() {
                        "Rust API".into()
                    } else {
                        format!("Rust API ({rel_cwd})")
                    },
                    role: ServiceRole::Backend,
                    framework: "rust".into(),
                    cwd: rel_cwd.clone(),
                    command: Some(ProcessCommand {
                        command: "cargo".into(),
                        args: vec!["run".into()],
                        cwd: rel_cwd.clone(),
                        timeout_secs: 60,
                    }),
                    url: None,
                    ready_url: None,
                    port: None,
                    env_hints: env_hints.clone(),
                    missing_deps: None,
                    evidence: vec![rel_file(&rel_cwd, "Cargo.toml")],
                    can_auto_start: false,
                    notes: vec!["Rust API detected via Cargo.toml.".into()],
                };
                finalize_service(root, &mut svc);
                services.push(svc);
            }
        }

        // 4. .NET Web/API (.csproj)
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.filter_map(Result::ok) {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if name.to_ascii_lowercase().ends_with(".csproj")
                    && let Some(csproj) = read_bounded(&path, MAX_MANIFEST_BYTES)
                    && csproj.contains("Microsoft.NET.Sdk.Web")
                    && !csproj.contains("<IsTestProject>true</IsTestProject>")
                {
                    has_api = true;
                    let rel_proj = rel_file(&rel_cwd, &name);
                    let port = read_dotnet_launch_port(dir);
                    let url = port.map(|p| format!("http://127.0.0.1:{p}/"));
                    let mut svc = StartupService {
                        id: make_service_id("dotnet-api", &rel_cwd),
                        name: name.trim_end_matches(".csproj").to_owned(),
                        role: ServiceRole::Backend,
                        framework: "dotnet".into(),
                        cwd: rel_cwd.clone(),
                        command: Some(ProcessCommand {
                            command: "dotnet".into(),
                            args: vec!["run".into(), "--project".into(), rel_proj.clone()],
                            cwd: rel_cwd.clone(),
                            timeout_secs: 60,
                        }),
                        url: url.clone(),
                        ready_url: url,
                        port,
                        env_hints: env_hints.clone(),
                        missing_deps: None,
                        evidence: vec![rel_proj],
                        can_auto_start: false,
                        notes: if port.is_none() {
                            vec!["No loopback port found in Properties/launchSettings.json.".into()]
                        } else {
                            Vec::new()
                        },
                    };
                    finalize_service(root, &mut svc);
                    services.push(svc);
                }
            }
        }

        // 5. Tauri Desktop (tauri.conf.json)
        if dir.join("tauri.conf.json").is_file() {
            has_tauri = true;
            let exes = discover_tauri_executables(root);
            let mut notes = vec![
                "Tauri desktop apps require an approved standalone .exe in Runtime Profile.".into(),
            ];
            if !exes.is_empty() {
                notes.push(format!("Found {} candidate build(s).", exes.len()));
            }
            services.push(StartupService {
                id: make_service_id("tauri-desktop", &rel_cwd),
                name: "Tauri Desktop App".into(),
                role: ServiceRole::Desktop,
                framework: "tauri".into(),
                cwd: rel_cwd.clone(),
                command: None,
                url: None,
                ready_url: None,
                port: None,
                env_hints: Vec::new(),
                missing_deps: None,
                evidence: vec![rel_file(&rel_cwd, "tauri.conf.json")],
                can_auto_start: false,
                notes,
            });
        }
    }

    // Sort: Backend -> Frontend -> Worker -> Desktop, then by name.
    services.sort_by(|a, b| a.role.cmp(&b.role).then_with(|| a.name.cmp(&b.name)));

    let app_kind = if has_tauri {
        AppKind::Tauri
    } else if has_web && has_api {
        AppKind::Fullstack
    } else if has_api && !has_web {
        AppKind::Api
    } else if !has_web && has_python_desktop {
        AppKind::PythonDesktop
    } else {
        AppKind::Web
    };

    let primary_frontend_url = services
        .iter()
        .find(|s| s.role == ServiceRole::Frontend)
        .and_then(|s| s.url.clone());
    let primary_backend_url = services
        .iter()
        .find(|s| s.role == ServiceRole::Backend)
        .and_then(|s| s.url.clone());

    let auto_count = services.iter().filter(|s| s.can_auto_start).count();
    let summary = if services.is_empty() {
        "No runnable frontend, backend, or desktop services were detected.".into()
    } else {
        format!(
            "Detected {} service(s) ({} auto-startable).",
            services.len(),
            auto_count
        )
    };

    ProjectStartupPlan {
        schema_version: STARTUP_PLAN_SCHEMA_VERSION,
        workspace_id: workspace_id.to_owned(),
        app_kind,
        services,
        primary_frontend_url,
        primary_backend_url,
        prerequisites,
        readme_hints,
        summary,
    }
}

fn finalize_service(root: &Path, svc: &mut StartupService) {
    let cmd_ok = svc
        .command
        .as_ref()
        .is_some_and(|cmd| validate_command(cmd, root).is_ok());
    let url_ok = svc
        .ready_url
        .as_deref()
        .is_none_or(|url| validate_loopback_http_url(url).is_ok());
    svc.can_auto_start = cmd_ok && url_ok && svc.role != ServiceRole::Desktop;
}

fn detect_js_package_manager(dir: &Path) -> (&'static str, &'static str) {
    if dir.join("pnpm-lock.yaml").is_file() {
        (if cfg!(windows) { "pnpm.cmd" } else { "pnpm" }, "pnpm")
    } else if dir.join("yarn.lock").is_file() {
        (if cfg!(windows) { "yarn.cmd" } else { "yarn" }, "yarn")
    } else {
        (if cfg!(windows) { "npm.cmd" } else { "npm" }, "npm")
    }
}

fn has_dep(pkg: &Value, deps: &[&str]) -> bool {
    deps.iter().any(|dep| {
        ["dependencies", "devDependencies"]
            .iter()
            .any(|sec| pkg.get(*sec).and_then(|o| o.get(*dep)).is_some())
    })
}

fn analyze_node_package(
    root: &Path,
    dir: &Path,
    rel_cwd: &str,
    pkg: &Value,
    env_hints: &[String],
    vite_proxy_port: Option<u16>,
) -> Option<StartupService> {
    let scripts = pkg.get("scripts")?.as_object()?;
    let (script_name, script) = ["dev", "start"]
        .into_iter()
        .find_map(|k| scripts.get(k)?.as_str().map(|s| (k, s)))?;

    let is_web = has_dep(
        pkg,
        &[
            "vite",
            "react",
            "next",
            "vue",
            "svelte",
            "@angular/core",
            "nuxt",
            "astro",
        ],
    ) || script.contains("vite")
        || script.contains("next dev")
        || script.contains("ng serve");

    let is_api = !is_web
        && has_dep(
            pkg,
            &[
                "express",
                "fastify",
                "koa",
                "hono",
                "@nestjs/core",
                "restify",
            ],
        );

    if !is_web && !is_api {
        return None;
    }

    let (pm_bin, pm_label) = detect_js_package_manager(dir);
    let missing_deps = (!dir.join("node_modules").is_dir()).then(|| {
        format!(
            "Missing node_modules in '{}'. Run `{pm_label} install` first.",
            if rel_cwd.is_empty() { "." } else { rel_cwd }
        )
    });

    let mut args = vec!["run".into(), script_name.into()];
    let mut port = infer_port_from_script(script);
    let mut framework = if is_web { "web" } else { "node-api" }.to_owned();
    let mut evidence = vec![rel_file(rel_cwd, "package.json")];

    if is_web {
        if script.contains("vite") {
            framework = "vite".into();
            if port.is_none() {
                for ext in ["ts", "js", "mts", "mjs", "cts", "cjs"] {
                    let cfg = dir.join(format!("vite.config.{ext}"));
                    if let Some(raw) = read_bounded(&cfg, MAX_MANIFEST_BYTES) {
                        evidence.push(rel_file(rel_cwd, &format!("vite.config.{ext}")));
                        port = vite_config::server_port(&raw);
                        break;
                    }
                }
            }
            port = port.or(Some(5173));
            if pm_label == "npm" {
                args.push("--".into());
            }
            args.extend([
                "--host".into(),
                "127.0.0.1".into(),
                "--port".into(),
                port.unwrap_or(5173).to_string(),
                "--strictPort".into(),
            ]);
        } else if script.contains("next") {
            framework = "nextjs".into();
            port = port.or(Some(3000));
        } else if script.contains("ng serve") {
            framework = "angular".into();
            port = port.or(Some(4200));
        } else if script.contains("nuxt") {
            framework = "nuxt".into();
            port = port.or(Some(3000));
        } else if script.contains("astro") {
            framework = "astro".into();
            port = port.or(Some(4321));
        } else {
            port = port.or(Some(3000));
        }
    } else {
        port = port.or(vite_proxy_port).or(Some(3001));
    }

    let url = port.map(|p| format!("http://127.0.0.1:{p}/"));
    let pkg_name = pkg
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if is_web {
                "Frontend".into()
            } else {
                "Backend API".into()
            }
        });

    let mut svc = StartupService {
        id: make_service_id(if is_web { "frontend" } else { "node-api" }, rel_cwd),
        name: pkg_name,
        role: if is_web {
            ServiceRole::Frontend
        } else {
            ServiceRole::Backend
        },
        framework,
        cwd: rel_cwd.to_owned(),
        command: Some(ProcessCommand {
            command: pm_bin.into(),
            args,
            cwd: rel_cwd.to_owned(),
            timeout_secs: 60,
        }),
        url: url.clone(),
        ready_url: url,
        port,
        env_hints: env_hints.to_vec(),
        missing_deps,
        evidence,
        can_auto_start: false,
        notes: Vec::new(),
    };
    finalize_service(root, &mut svc);
    Some(svc)
}

fn analyze_python_dir(
    root: &Path,
    dir: &Path,
    rel_cwd: &str,
    py_text: &str,
    env_hints: &[String],
) -> Option<StartupService> {
    let py_bin = "python";

    if dir.join("manage.py").is_file() {
        let port = 8000;
        let url = format!("http://127.0.0.1:{port}/");
        let mut svc = StartupService {
            id: make_service_id("django", rel_cwd),
            name: "Django Backend".into(),
            role: ServiceRole::Backend,
            framework: "django".into(),
            cwd: rel_cwd.to_owned(),
            command: Some(ProcessCommand {
                command: py_bin.into(),
                args: vec![
                    "manage.py".into(),
                    "runserver".into(),
                    format!("127.0.0.1:{port}"),
                ],
                cwd: rel_cwd.to_owned(),
                timeout_secs: 45,
            }),
            url: Some(url.clone()),
            ready_url: Some(url),
            port: Some(port),
            env_hints: env_hints.to_vec(),
            missing_deps: None,
            evidence: vec![rel_file(rel_cwd, "manage.py")],
            can_auto_start: false,
            notes: Vec::new(),
        };
        finalize_service(root, &mut svc);
        return Some(svc);
    }

    if py_text.contains("fastapi") || py_text.contains("uvicorn") {
        let module = ["main.py", "app.py", "app/main.py"]
            .into_iter()
            .find(|rel| {
                read_bounded(&dir.join(rel), MAX_MANIFEST_BYTES)
                    .is_some_and(|src| src.contains("FastAPI("))
            })
            .map(|rel| rel.trim_end_matches(".py").replace('/', "."));
        if let Some(mod_name) = module {
            let port = 8000;
            let url = format!("http://127.0.0.1:{port}/");
            let mut svc = StartupService {
                id: make_service_id("fastapi", rel_cwd),
                name: "FastAPI Backend".into(),
                role: ServiceRole::Backend,
                framework: "fastapi".into(),
                cwd: rel_cwd.to_owned(),
                command: Some(ProcessCommand {
                    command: py_bin.into(),
                    args: vec![
                        "-m".into(),
                        "uvicorn".into(),
                        format!("{mod_name}:app"),
                        "--host".into(),
                        "127.0.0.1".into(),
                        "--port".into(),
                        port.to_string(),
                    ],
                    cwd: rel_cwd.to_owned(),
                    timeout_secs: 45,
                }),
                url: Some(url.clone()),
                ready_url: Some(url),
                port: Some(port),
                env_hints: env_hints.to_vec(),
                missing_deps: None,
                evidence: vec![rel_file(rel_cwd, "requirements.txt")],
                can_auto_start: false,
                notes: Vec::new(),
            };
            finalize_service(root, &mut svc);
            return Some(svc);
        }
    }

    if py_text.contains("flask") {
        let has_flask_entry = ["app.py", "wsgi.py", "main.py"].into_iter().any(|rel| {
            read_bounded(&dir.join(rel), MAX_MANIFEST_BYTES)
                .is_some_and(|src| src.contains("Flask("))
        });
        if has_flask_entry {
            let port = 5000;
            let url = format!("http://127.0.0.1:{port}/");
            let mut svc = StartupService {
                id: make_service_id("flask", rel_cwd),
                name: "Flask Backend".into(),
                role: ServiceRole::Backend,
                framework: "flask".into(),
                cwd: rel_cwd.to_owned(),
                command: Some(ProcessCommand {
                    command: py_bin.into(),
                    args: vec![
                        "-m".into(),
                        "flask".into(),
                        "run".into(),
                        "--host".into(),
                        "127.0.0.1".into(),
                        "--port".into(),
                        port.to_string(),
                    ],
                    cwd: rel_cwd.to_owned(),
                    timeout_secs: 45,
                }),
                url: Some(url.clone()),
                ready_url: Some(url),
                port: Some(port),
                env_hints: env_hints.to_vec(),
                missing_deps: None,
                evidence: vec![rel_file(rel_cwd, "requirements.txt")],
                can_auto_start: false,
                notes: Vec::new(),
            };
            finalize_service(root, &mut svc);
            return Some(svc);
        }
    }

    None
}

fn read_dotnet_launch_port(dir: &Path) -> Option<u16> {
    let raw = read_bounded(
        &dir.join("Properties").join("launchSettings.json"),
        MAX_MANIFEST_BYTES,
    )?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    let profiles = val.get("profiles")?.as_object()?;
    for profile in profiles.values() {
        let Some(urls) = profile.get("applicationUrl").and_then(Value::as_str) else {
            continue;
        };
        for part in urls.split(';') {
            let trimmed = part.trim();
            if let Ok((_, port, _)) = validate_loopback_http_url(trimmed) {
                return Some(port);
            }
        }
    }
    None
}

fn infer_port_from_script(script: &str) -> Option<u16> {
    let tokens: Vec<&str> = script.split_whitespace().collect();
    for (idx, tok) in tokens.iter().enumerate() {
        if let Some(val) = tok
            .strip_prefix("--port=")
            .or_else(|| tok.strip_prefix("-p="))
        {
            if let Ok(port) = val.parse::<u16>()
                && port >= 1024
            {
                return Some(port);
            }
        } else if matches!(*tok, "--port" | "-p")
            && let Some(next) = tokens.get(idx + 1)
            && let Ok(port) = next.parse::<u16>()
            && port >= 1024
        {
            return Some(port);
        }
    }
    None
}

fn collect_env_hints(root: &Path, prerequisites: &mut Vec<String>) -> Vec<String> {
    let mut keys = BTreeSet::new();
    for name in [".env.example", ".env.sample"] {
        if let Some(raw) = read_bounded(&root.join(name), MAX_MANIFEST_BYTES) {
            for line in raw.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                if let Some((key, _)) = trimmed.split_once('=') {
                    let k = key.trim();
                    if !k.is_empty() && k.len() <= 64 {
                        keys.insert(k.to_owned());
                    }
                }
            }
        }
    }
    let list: Vec<String> = keys.into_iter().take(24).collect();
    if !list.is_empty() && !root.join(".env").is_file() {
        prerequisites.push(format!(
            "Missing .env file (example defines {} variable(s): {}).",
            list.len(),
            list.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    list
}

fn collect_docker_prerequisites(root: &Path, prerequisites: &mut Vec<String>) {
    for name in ["docker-compose.yml", "docker-compose.yaml", "compose.yml"] {
        if let Some(raw) = read_bounded(&root.join(name), MAX_MANIFEST_BYTES) {
            let lower = raw.to_ascii_lowercase();
            let mut deps = Vec::new();
            for svc in ["postgres", "mysql", "redis", "mongo", "rabbitmq", "kafka"] {
                if lower.contains(svc) {
                    deps.push(svc);
                }
            }
            if !deps.is_empty() {
                prerequisites.push(format!(
                    "{name} references external services: {}.",
                    deps.join(", ")
                ));
            }
            break;
        }
    }
}

fn collect_readme_hints(root: &Path) -> Vec<String> {
    let Some(raw) = read_bounded(&root.join("README.md"), MAX_README_BYTES) else {
        return Vec::new();
    };
    let mut hints = Vec::new();
    let mut in_fence = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence || trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if [
            "npm ", "pnpm ", "yarn ", "uvicorn ", "python ", "dotnet ", "cargo ", "docker ",
        ]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
        {
            hints.push(trimmed.chars().take(120).collect());
            if hints.len() >= 5 {
                break;
            }
        }
    }
    hints
}

fn read_bounded(path: &Path, max_bytes: usize) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || is_redirected(&meta) || meta.len() as usize > max_bytes {
        return None;
    }
    fs::read_to_string(path).ok()
}

fn rel_file(rel_cwd: &str, name: &str) -> String {
    if rel_cwd.is_empty() {
        name.to_owned()
    } else {
        format!("{rel_cwd}/{name}")
    }
}

fn make_service_id(prefix: &str, rel_cwd: &str) -> String {
    if rel_cwd.is_empty() {
        prefix.to_owned()
    } else {
        format!("{prefix}:{}", rel_cwd.replace(['/', '\\', ' '], "-"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("qaforge-startup-{name}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn analyzes_fullstack_vite_and_node_api() {
        let root = temp_dir("fullstack");
        fs::create_dir_all(root.join("frontend")).unwrap();
        fs::create_dir_all(root.join("backend")).unwrap();
        fs::write(
            root.join("frontend/package.json"),
            r#"{"name":"web-ui","dependencies":{"react":"^18.0.0","vite":"^5.0.0"},"scripts":{"dev":"vite"}}"#,
        )
        .unwrap();
        fs::write(
            root.join("frontend/vite.config.ts"),
            r#"export default { server: { port: 5175, proxy: { '/api': 'http://127.0.0.1:4005' } } }"#,
        )
        .unwrap();
        fs::write(
            root.join("backend/package.json"),
            r#"{"name":"api-srv","dependencies":{"express":"^4.18.0"},"scripts":{"dev":"node server.js"}}"#,
        )
        .unwrap();

        let plan = analyze_project_startup("ws-1", &root);
        assert_eq!(plan.app_kind, AppKind::Fullstack);
        assert_eq!(plan.services.len(), 2);
        assert_eq!(plan.services[0].role, ServiceRole::Backend);
        assert_eq!(plan.services[0].port, Some(4005));
        assert!(plan.services[0].can_auto_start);
        assert!(plan.services[0].missing_deps.is_some());
        assert_eq!(plan.services[1].role, ServiceRole::Frontend);
        assert_eq!(plan.services[1].port, Some(5175));
        assert!(plan.services[1].can_auto_start);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn analyzes_fastapi_and_nextjs() {
        let root = temp_dir("py-next");
        fs::create_dir_all(root.join("api")).unwrap();
        fs::create_dir_all(root.join("web")).unwrap();
        fs::write(root.join("api/requirements.txt"), "fastapi\nuvicorn\n").unwrap();
        fs::write(
            root.join("api/main.py"),
            "from fastapi import FastAPI\napp = FastAPI()\n",
        )
        .unwrap();
        fs::write(
            root.join("web/package.json"),
            r#"{"name":"next-app","dependencies":{"next":"14.0.0"},"scripts":{"dev":"next dev"}}"#,
        )
        .unwrap();

        let plan = analyze_project_startup("ws-2", &root);
        assert_eq!(plan.app_kind, AppKind::Fullstack);
        assert_eq!(plan.services.len(), 2);
        assert_eq!(plan.services[0].framework, "fastapi");
        assert_eq!(
            plan.services[0].url.as_deref(),
            Some("http://127.0.0.1:8000/")
        );
        assert_eq!(plan.services[1].framework, "nextjs");
        assert_eq!(
            plan.services[1].url.as_deref(),
            Some("http://127.0.0.1:3000/")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn analyzes_dotnet_launch_settings() {
        let root = temp_dir("dotnet");
        fs::create_dir_all(root.join("Properties")).unwrap();
        fs::write(
            root.join("MyApi.csproj"),
            r#"<Project Sdk="Microsoft.NET.Sdk.Web"></Project>"#,
        )
        .unwrap();
        fs::write(
            root.join("Properties/launchSettings.json"),
            r#"{"profiles":{"http":{"applicationUrl":"http://127.0.0.1:5055"}}}"#,
        )
        .unwrap();

        let plan = analyze_project_startup("ws-3", &root);
        assert_eq!(plan.app_kind, AppKind::Api);
        assert_eq!(plan.services.len(), 1);
        assert_eq!(plan.services[0].framework, "dotnet");
        assert_eq!(plan.services[0].port, Some(5055));
        assert!(plan.services[0].can_auto_start);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn readme_and_env_stay_readonly_hints() {
        let root = temp_dir("security");
        fs::write(
            root.join("README.md"),
            "# App\n```bash\nnpm run dev\nrm -rf /\n```\n",
        )
        .unwrap();
        fs::write(
            root.join(".env.example"),
            "SECRET_KEY=super_secret_value\nPORT=3000\n",
        )
        .unwrap();

        let plan = analyze_project_startup("ws-4", &root);
        assert!(plan.services.is_empty());
        assert_eq!(plan.readme_hints, vec!["npm run dev"]);
        assert!(plan.prerequisites.iter().any(|p| p.contains("SECRET_KEY")));
        assert!(
            !plan
                .prerequisites
                .iter()
                .any(|p| p.contains("super_secret_value"))
        );

        let _ = fs::remove_dir_all(&root);
    }
}
