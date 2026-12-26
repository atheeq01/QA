//! Registered-project test execution. Only catalog entries and fixed runner arguments reach the sandbox.
mod adapter;
mod sandbox;
#[cfg(test)]
mod tests;

use crate::{
    run_progress::RunProgress,
    workspace::{
        profile,
        test_catalog::{ExistingRepoTest, bounded_tests},
    },
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

struct Plan {
    program: String,
    args: Vec<String>,
    cwd: PathBuf,
    format: String,
}

#[derive(Debug, PartialEq)]
enum Verdict {
    Passed,
    Failed,
    Blocked,
}

fn target(goal: &str) -> Option<&str> {
    let goal = goal.trim().trim_end_matches(['.', '?', '!']);
    let goal = goal.strip_prefix("please ").unwrap_or(goal);
    let (verb, rest) = goal.split_once(' ')?;
    match verb.to_ascii_lowercase().as_str() {
        "crawl" | "list" | "discover"
            if matches!(
                rest.trim().to_ascii_lowercase().as_str(),
                "mcp tools" | "the mcp tools" | "mcp servers"
            ) =>
        {
            Some("mcp inventory")
        }
        "run" | "execute" | "test" | "check" | "verify" => Some(rest.trim()),
        "inspect" => rest
            .strip_suffix(" test this")
            .filter(|s| s.starts_with("test case ")),
        _ => None,
    }
}

pub(crate) fn mcp_request(goal: &str) -> bool {
    requested_mcp_tool(goal).is_some()
        || target(goal).is_some_and(|s| {
            matches!(
                s.to_ascii_lowercase().as_str(),
                "mcp inventory"
                    | "mcp tools"
                    | "mcp server"
                    | "the mcp server"
                    | "mcp server tests"
                    | "mcp server smoke test"
                    | "mcp servers"
            )
        })
}

fn requested_mcp_tool(goal: &str) -> Option<(Option<&str>, &str)> {
    let (prefix, name) = target(goal)?.split_at_checked("mcp tool ".len())?;
    if !prefix.eq_ignore_ascii_case("mcp tool ") {
        return None;
    }
    let (server, tool) = name
        .split_once('/')
        .map_or((None, name), |(server, tool)| (Some(server), tool));
    fn valid(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= 128
            && name
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'.' | b'_' | b'-'))
    }
    (valid(tool) && server.is_none_or(valid)).then_some((server, tool))
}

fn suite(s: &str) -> Option<&'static str> {
    let lower = s.trim_end_matches(['?', '!', '.']).to_ascii_lowercase();
    Some(match lower.strip_prefix("all ").unwrap_or(&lower) {
        "rust" | "rust tests" | "cargo test" => "rs",
        "python" | "python tests" => "py",
        "pytest" => "pytest",
        "unittest" => "unittest",
        "javascript" | "js" | "javascript tests" | "js tests" => "js",
        "typescript" | "ts" | "typescript tests" | "ts tests" => "ts",
        ".net" | "dotnet" | "dotnet tests" | "dotnet test" | ".net tests" | "c# tests" => "cs",
        "go tests" | "go test" => "go",
        "repository tests" | "tests" | "project tests" => "all",
        _ => return None,
    })
}

fn case_id(s: &str) -> bool {
    s.split_once('-').is_some_and(|(kind, n)| {
        matches!(
            kind.to_ascii_uppercase().as_str(),
            "RUST" | "PY" | "JS" | "DOTNET" | "GO" | "SCRIPT"
        ) && n.parse::<usize>().is_ok()
    })
}

fn selection(s: &str) -> &str {
    for prefix in ["test case ", "test "] {
        if s.get(..prefix.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
        {
            return s[prefix.len()..].trim();
        }
    }
    s
}

pub(crate) fn requested(goal: &str) -> bool {
    let Some(s) = target(goal) else { return false };
    let name = selection(s);
    mcp_request(goal)
        || suite(s).is_some()
        || case_id(name.split(':').next().unwrap_or_default())
        || (name.starts_with("test_") && !name.contains(char::is_whitespace))
        || (s.starts_with("test case ") && !name.contains(' ') && !name.contains('-'))
}

fn select(root: &Path, s: &str) -> Result<(Vec<ExistingRepoTest>, bool), String> {
    let filter = suite(s);
    let name = selection(s);
    let (id, title) = name
        .split_once(':')
        .map_or((name, None), |(id, t)| (id, Some(t.trim())));
    let (tests, truncated) = bounded_tests(root);
    let found: Vec<_> = tests
        .into_iter()
        .filter(|test| {
            if let Some(lang) = filter {
                let ext = test.path.rsplit('.').next().unwrap_or("");
                return match lang {
                    "all" => true,
                    "pytest" | "unittest" => lang == test.framework,
                    "js" => matches!(ext, "js" | "jsx" | "mjs" | "cjs"),
                    "ts" => matches!(ext, "ts" | "tsx" | "mts" | "cts"),
                    other => other == ext,
                };
            }
            if case_id(id) {
                test.id.eq_ignore_ascii_case(id) && title.is_none_or(|t| t == test.name)
            } else {
                test.name == name
            }
        })
        .collect();
    if found.is_empty() {
        return Err(
            "No matching discovered tests. Refresh the project catalog and check the ID and name."
                .into(),
        );
    }
    if filter.is_none() && found.len() != 1 {
        return Err("Multiple tests match. Select a catalog ID.".into());
    }
    Ok((found, filter.is_some() && truncated))
}

fn check(label: &str, outcome: Result<(Verdict, String), String>) -> Value {
    let (verdict, detail) = outcome.unwrap_or_else(|e| (Verdict::Blocked, e));
    let status = match verdict {
        Verdict::Passed => "passed",
        Verdict::Failed => "failed",
        Verdict::Blocked => "blocked",
    };
    json!({"step_id":label,"status":status,"detail":detail,"kind":"contract"})
}

fn mcp_inventory(names: &[String], live: bool) -> Value {
    let names = names
        .iter()
        .map(String::as_str)
        .collect::<std::collections::BTreeSet<_>>();
    let shown = names
        .iter()
        .copied()
        .take(20)
        .collect::<Vec<_>>()
        .join(", ");
    let detail = if names.is_empty() {
        "No MCP tool declarations identified in indexed source.".to_owned()
    } else {
        format!(
            "{} distinct MCP tool names in indexed source (up to 20 shown): {shown}.",
            names.len()
        )
    };
    let mut result = check(
        "Source MCP inventory",
        Ok((
            Verdict::Passed,
            format!("{detail} Source declarations do not verify runtime availability."),
        )),
    );
    if live {
        result["kind"] = json!("supporting");
    } else if names.is_empty() {
        result["status"] = json!("inconclusive");
    }
    result
}

pub(crate) fn run(
    workspace_id: &str,
    root: &Path,
    goal: &str,
    mcp_tools: &[String],
    progress: &RunProgress,
) -> Result<Value, String> {
    let mut steps = Vec::new();
    if mcp_request(goal) {
        progress.phase("Reviewing MCP declarations and available servers")?;
        let requested = requested_mcp_tool(goal);
        let label = requested.map_or_else(
            || "MCP initialize and tools/list".to_owned(),
            |(_, tool)| format!("MCP advertises {tool}"),
        );
        let profile = profile::load_or_discover(workspace_id)?;
        let live = target(goal) != Some("mcp inventory") || !profile.mcp_servers.is_empty();
        steps.push(mcp_inventory(mcp_tools, live));
        if !live {
            let status = crate::dynamic_runner::aggregate_runtime_status(&steps);
            return Ok(json!({"steps":steps,"aggregate_status":status,"artifacts":[]}));
        }
        if requested.is_none() && !profile.mcp_servers.is_empty() {
            for server in &profile.mcp_servers {
                progress.check()?;
                steps.push(check(
                    &format!("{label} ({})", server.name),
                    mcp_plan(&profile, root, Some(&server.name), "")
                        .and_then(|plan| sandbox::execute(plan, progress)),
                ));
            }
        } else {
            let (server, tool) = requested.unwrap_or((None, ""));
            steps.push(check(
                &label,
                mcp_plan(&profile, root, server, tool)
                    .and_then(|plan| sandbox::execute(plan, progress)),
            ));
        }
    } else {
        let selection = target(goal).ok_or("Missing test selection")?;
        let (tests, truncated) = select(root, selection)?;
        let grouped = suite(selection).is_some();
        let mut projects = std::collections::BTreeSet::new();
        for test in tests {
            let mut label = format!("{} {} · {}:{}", test.id, test.name, test.path, test.line);
            if let Err(error) = progress.phase("Running a discovered repository test") {
                steps.push(check("Remaining catalog tests", Err(error)));
                break;
            }
            let mut plan = match adapter::plan(root, &test) {
                Ok(p) => p,
                Err(reason) => {
                    steps.push(check(&label, Err(reason)));
                    continue;
                }
            };
            // A suite request builds each crate or .NET project once. Individual
            // catalog selections retain their test and target filters.
            if grouped && matches!(plan.format.as_str(), "cargo" | "dotnet") {
                if !projects.insert((plan.format.clone(), plan.cwd.clone())) {
                    continue;
                }
                let relative = plan
                    .cwd
                    .strip_prefix(root)
                    .map_err(|_| "Test project outside workspace")?;
                label = format!("{} suite · ./{}", plan.program, relative.display());
                plan.args = if plan.format == "cargo" {
                    vec![
                        "test".into(),
                        "--offline".into(),
                        "--locked".into(),
                        "--no-fail-fast".into(),
                    ]
                } else {
                    vec![
                        "test".into(),
                        "--no-restore".into(),
                        "--verbosity".into(),
                        "minimal".into(),
                    ]
                };
            }
            steps.push(check(&label, sandbox::execute(plan, progress)));
        }
        if truncated {
            steps.push(check("Catalog coverage",Err("The catalog exceeded 300 entries. Coverage beyond the discovered selection is unverified.".into())));
        }
    }
    let status = if progress.is_cancelled() {
        "cancelled"
    } else {
        crate::dynamic_runner::aggregate_runtime_status(&steps)
    };
    Ok(json!({"steps":steps,"aggregate_status":status,"artifacts":[]}))
}

fn mcp_plan(
    profile: &profile::ProjectRuntimeProfile,
    root: &Path,
    server_name: Option<&str>,
    expected_tool: &str,
) -> Result<Plan, String> {
    let selected = match server_name {
        Some(name) => Some(
            profile
                .mcp_servers
                .iter()
                .find(|server| server.name == name)
                .ok_or("The requested MCP server is absent from the runtime profile.")?,
        ),
        None => match profile.mcp_servers.as_slice() {
            [server] => Some(server),
            [] => None,
            _ => {
                return Err(
                    "Multiple MCP servers are configured. Use check MCP tool server/tool.".into(),
                );
            }
        },
    };
    let (command, arguments, working_dir) = if let Some(server) = selected {
        (&server.command, &server.args, &server.cwd)
    } else if let Some(start) = profile.mcp_server.as_ref().or_else(|| {
        profile
            .start
            .as_ref()
            .filter(|_| profile.base_url.is_none())
    }) {
        (&start.command, &start.args, &start.cwd)
    } else {
        return Err("Configure the stdio MCP server in Runtime Profile.".into());
    };
    let executable = if command.ends_with(".exe") {
        let path = root
            .join(command)
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if !path.starts_with(root) || !path.is_file() {
            return Err("Invalid project MCP executable.".into());
        }
        path
    } else if matches!(command.as_str(), "python" | "node" | "dotnet" | "cargo") {
        sandbox::program(command)?
    } else {
        return Err(
            "Configure a stdio server using Python, Node, dotnet, Cargo or a project executable."
                .into(),
        );
    };
    let cwd = root
        .join(working_dir)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !cwd.starts_with(root) {
        return Err("Invalid MCP working directory.".into());
    }
    let mut args = vec![
        "-I".into(),
        "-c".into(),
        include_str!("repo_tests/probe.py").into(),
        crate::mcp::MCP_PROTOCOL_VERSION.into(),
        expected_tool.into(),
        executable.display().to_string(),
    ];
    args.extend(arguments.iter().cloned());
    Ok(Plan {
        program: "python".into(),
        args,
        cwd,
        format: "mcp".into(),
    })
}
