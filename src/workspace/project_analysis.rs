use super::{Project, Reference, bounded_file};
use crate::cli;
use serde::Serialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::fs;
use std::path::Path;

#[derive(Clone, Serialize)]
pub(in crate::workspace) struct SurfaceDeclaration {
    pub kind: String,
    pub name: String,
    pub path: String,
    pub line: usize,
}

#[derive(Default, Serialize)]
pub struct ProjectAnalysis {
    pub directory: String,
    pub structure: String,
    pub ba: String,
    pub areas: usize,
    pub surfaces: usize,
    #[serde(skip)]
    pub(in crate::workspace) cases: Vec<WorkflowCase>,
    #[serde(skip)]
    pub(in crate::workspace) surface_list: Vec<SurfaceDeclaration>,
}

#[derive(Serialize)]
pub(in crate::workspace) struct WorkflowCase {
    pub id: String,
    pub title: String,
    pub expected: String,
    pub evidence: String,
    pub status: &'static str,
    story_id: String,
    preconditions: String,
    steps: Vec<String>,
}

#[derive(Default, Serialize)]
struct Area {
    files: usize,
    indexed: usize,
    manifests: Vec<String>,
    entry_files: BTreeSet<String>,
}

fn location(path: &str, line: Option<usize>) -> String {
    let path = path.replace(['`', '\n', '\r'], "_");
    match line {
        Some(line) => format!("`{path}:{line}`"),
        None => format!("`{path}`"),
    }
}

fn area_of(path: &str) -> &str {
    path.split_once('/').map_or(".", |(area, _)| area)
}

pub(super) fn write(
    project: &Project,
    references: &[Reference],
) -> Result<ProjectAnalysis, String> {
    let inventory = crate::workspace::inventory::scan(&project.root)?;
    let mut areas = BTreeMap::<&str, Area>::new();
    let mut directories = BTreeSet::from(["."]);
    let nodes: Vec<_> = inventory
        .paths
        .iter()
        .map(|path| {
            areas.entry(area_of(path)).or_default().files += 1;
            let parent = path.rsplit_once('/').map_or(".", |(parent, _)| parent);
            let mut cursor = parent;
            while directories.insert(cursor) {
                cursor = cursor.rsplit_once('/').map_or(".", |(parent, _)| parent);
            }
            json!({"path": path, "parent": parent, "kind": "file"})
        })
        .collect();
    let folder_nodes = directories.into_iter().map(|path| {
        let parent = (path != ".").then(|| path.rsplit_once('/').map_or(".", |(parent, _)| parent));
        json!({"path": path, "parent": parent, "kind": "directory"})
    });
    for file in &project.files {
        areas.entry(area_of(&file.path)).or_default().indexed += 1;
    }
    for package in &inventory.packages {
        areas
            .entry(area_of(&package.manifest))
            .or_default()
            .manifests
            .push(format!(
                "{} ({})",
                location(&package.manifest, None),
                package.ecosystem
            ));
    }
    for entry in &project.manifests.entries {
        areas
            .entry(area_of(&entry.path))
            .or_default()
            .entry_files
            .insert(location(&entry.path, entry.line));
    }
    let surface_refs: Vec<_> = references
        .iter()
        .filter(|reference| {
            matches!(
                reference.kind.as_str(),
                "ui_route" | "mcp_tool" | "ui_button" | "ui_action"
            )
        })
        .collect();
    let mut stories = String::from(
        "# Draft user stories and acceptance criteria\n\nStories are inferred from named source declarations. Confirm roles and expected outcomes before execution.\n",
    );
    let mut cases = Vec::new();
    let mut covered = BTreeMap::<&str, Vec<String>>::new();
    for (index, reference) in surface_refs.iter().enumerate() {
        let story_id = format!("STORY-{:03}", index + 1);
        let name = &reference.target;
        let (surface, goal, success, rejected) = match reference.kind.as_str() {
            "ui_route" => (
                "Route",
                "reach the expected screen from the project navigation",
                "The requested screen appears for the authorized role.",
                "An unauthorized or expired session is handled by the approved sign-in or access-denied flow.",
            ),
            "ui_button" => (
                "Button",
                "complete the action represented by this control",
                "The enabled control is discoverable by its accessible name and activation produces the approved result.",
                "An unavailable action is disabled or explained and leaves application state consistent.",
            ),
            "ui_action" => (
                "Form action",
                "submit an eligible request and understand its result",
                "The form accepts valid input and provides the approved result or confirmation.",
                "Missing or invalid input is identified and no unintended state change occurs.",
            ),
            _ => (
                "Service operation",
                "complete the operation with the intended access and result",
                "A valid request returns the approved result and only the intended state changes occur.",
                "An invalid or unauthorized request returns the approved error and leaves protected state unchanged.",
            ),
        };
        let evidence = format!("{}:{}", reference.path, reference.line);
        let _ = writeln!(
            stories,
            "\n## {story_id} — {surface} {}\n\nAs an authorized user, I want to {goal}.\n\n- {success}\n- {rejected}\n\nSource {}.",
            location(name, None),
            location(&reference.path, Some(reference.line))
        );
        covered
            .entry(&reference.path)
            .or_default()
            .push(story_id.clone());
        for (case_number, kind, provided, expected) in [
            (
                1,
                "Valid",
                "Use the authorized role and valid test data or an enabled state.",
                success,
            ),
            (
                2,
                "Rejected or unavailable",
                "Use the rejected role, missing required input, or unavailable state applicable to the approved requirement.",
                rejected,
            ),
            (
                3,
                "Boundary",
                "Choose the boundary documented for this action, such as a minimum or maximum value, session expiry, or repeated activation.",
                "The boundary follows the approved rule and repeated requests produce only the intended result.",
            ),
        ] {
            cases.push(WorkflowCase {
                id: format!("WF-{:03}-{case_number}", index + 1),
                title: format!("{kind} · {surface} {name}"),
                story_id: story_id.clone(),
                preconditions:
                    "An approved isolated target, role, dataset, and expected result are available."
                        .into(),
                steps: vec![
                    provided.into(),
                    format!("Exercise {surface} {name}."),
                    "Record the visible result and verify affected state independently.".into(),
                ],
                expected: expected.into(),
                evidence: evidence.clone(),
                status: "draft",
            });
        }
    }
    let directory = project
        .directory
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_owned();
    let name = project
        .root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let mut structure = format!(
        "# Project structure\n\nProject {}\n\n",
        location(&name, None)
    );
    let _ = writeln!(
        structure,
        "{} files inventoried. {} files in the source index. {} call sites and {} declared library dependencies.\n",
        inventory.files,
        project.files.len(),
        project.calls.len(),
        project.manifests.dependencies.len()
    );
    if inventory.limited {
        structure.push_str("The file inventory reached its scan limit.\n\n");
    }
    structure.push_str("## Top-level areas\n\n");
    for (area, details) in areas.iter().take(30) {
        let _ = writeln!(
            structure,
            "- {} contains {} inventoried files and {} indexed file records.",
            location(area, None),
            details.files,
            details.indexed
        );
        if !details.manifests.is_empty() {
            let _ = writeln!(
                structure,
                "  - Package evidence: {}",
                details
                    .manifests
                    .iter()
                    .take(6)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        if !details.entry_files.is_empty() {
            let _ = writeln!(
                structure,
                "  - Entry files: {}",
                details
                    .entry_files
                    .iter()
                    .take(6)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    structure.push_str("\n## Entry files and direct calls\n\n");
    let mut shown = BTreeSet::new();
    for entry in &project.manifests.entries {
        if shown.len() == 20 {
            break;
        }
        if !shown.insert(entry.path.as_str()) {
            continue;
        }
        let evidence = entry
            .manifest
            .as_deref()
            .map(|file| format!(" from {}", location(file, None)))
            .unwrap_or_default();
        let calls: Vec<_> = project
            .calls
            .iter()
            .filter(|call| {
                call.reference.path == entry.path
                    && (call.caller_id.is_some() && call.caller_id == entry.symbol_id
                        || call.reference.caller == "<module>")
            })
            .map(|call| {
                format!(
                    "{} at line {}",
                    location(&call.reference.target, None),
                    call.reference.line
                )
            })
            .take(5)
            .collect();
        let _ = writeln!(
            structure,
            "- {} is a {} entry{evidence}.",
            location(&entry.path, entry.line),
            entry.declaration.replace('_', " ")
        );
        if !calls.is_empty() {
            let _ = writeln!(structure, "  - Direct calls include {}.", calls.join(", "));
        }
    }
    structure.push_str("\n## Source coverage gaps\n\n");
    for file in project
        .files
        .iter()
        .filter(|file| {
            matches!(
                file.status.as_str(),
                "partial_parse" | "parse_error" | "unsupported"
            )
        })
        .take(30)
    {
        let _ = writeln!(
            structure,
            "- {} has status `{}`.",
            location(&file.path, None),
            file.status
        );
    }
    let _ = writeln!(
        structure,
        "\n{} syntax gaps and {} skipped paths. See the knowledge graph for the complete file coverage records.",
        project.summary.parse_error_files, project.skipped
    );

    let mut ba = format!(
        "# Business analysis\n\nProject {}\n\n",
        location(&name, None)
    );
    ba.push_str("## Documented purpose and capabilities\n\n");
    ba.push_str(&documented_purpose(&project.root));
    ba.push_str("\n## Workflow evidence in source\n\n");
    let _ = writeln!(
        ba,
        "{} story candidates and {} test drafts. See `USER-STORIES.md`, `test-cases.json`, and `coverage-matrix.json` for individual requirements, steps, evidence, and file coverage.\n",
        surface_refs.len(),
        cases.len()
    );
    for (kind, label, heading, check) in [
        (
            "ui_route",
            "UI route",
            "Navigation",
            "Confirm eligible roles can open each applicable route and other roles receive the intended access outcome.",
        ),
        (
            "mcp_tool",
            "MCP tool",
            "Service operations",
            "Confirm inputs, role restrictions, expected results, and any state changes against an approved requirement.",
        ),
        (
            "ui_button",
            "Button",
            "Controls",
            "Verify the accessible name, enabled and disabled states, and approved action outcome.",
        ),
        (
            "ui_action",
            "Form action",
            "Forms",
            "Verify valid submission, validation feedback, and the resulting state.",
        ),
    ] {
        let items: Vec<_> = surface_refs
            .iter()
            .filter(|reference| reference.kind == kind)
            .collect();
        if items.is_empty() {
            continue;
        }
        let _ = writeln!(ba, "### {heading}\n");
        for reference in items.iter().take(35) {
            let _ = writeln!(
                ba,
                "- {label} {} is declared at {}.",
                location(&reference.target, None),
                location(&reference.path, Some(reference.line))
            );
        }
        let _ = writeln!(ba, "\nAcceptance question: {check}\n");
    }
    if surface_refs.is_empty() {
        ba.push_str("The source index found no recognized route or MCP tool declarations. Use the documented capabilities and detected entry files to identify workflow candidates.\n\n");
    }
    ba.push_str("## Components and acceptance evidence\n\n");
    for (area, details) in areas
        .iter()
        .filter(|(_, details)| !details.entry_files.is_empty())
        .take(20)
    {
        let _ = writeln!(
            ba,
            "- Review {} using its entry files {}. Confirm inputs, outputs, and expected failure behavior.",
            location(area, None),
            details
                .entry_files
                .iter()
                .take(6)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    ba.push_str("\n## Verification status\n\nThe evidence above comes from local documentation and static source analysis. Workflow outcomes, permissions, and business rules still need approved expectations and execution evidence.\n");
    let graph = json!({
        "schema_version": 1, "limited": inventory.limited,
        "areas": areas, "nodes": folder_nodes.chain(nodes).collect::<Vec<_>>(),
        "workflow_declarations": surface_refs
    });
    cli::write_atomic(
        &project.directory.join("file-structure.json"),
        &serde_json::to_vec(&graph).map_err(|e| e.to_string())?,
    )?;
    cli::write_atomic_bytes(
        &project.directory.join("PROJECT-STRUCTURE.md"),
        structure.as_bytes(),
    )?;
    cli::write_atomic_bytes(&project.directory.join("BA.md"), ba.as_bytes())?;
    cli::write_atomic_bytes(
        &project.directory.join("USER-STORIES.md"),
        stories.as_bytes(),
    )?;
    let indexed: BTreeMap<_, _> = project
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.status.as_str()))
        .collect();
    let coverage: Vec<_> = inventory.paths.iter().map(|path| {
        let stories = covered.get(path.as_str());
        json!({"path": path, "source_status": indexed.get(path.as_str()).copied().unwrap_or("inventory_only"),
            "story_ids": stories.map(Vec::as_slice).unwrap_or(&[]),
            "verification": if stories.is_some() { "drafts_available" } else { "no_detected_workflow" }})
    }).collect();
    cli::write_atomic(
        &project.directory.join("coverage-matrix.json"),
        &serde_json::to_vec(&coverage).map_err(|e| e.to_string())?,
    )?;
    cli::write_atomic(
        &project.directory.join("test-cases.json"),
        &serde_json::to_vec_pretty(&cases).map_err(|e| e.to_string())?,
    )?;
    let surface_list: Vec<SurfaceDeclaration> = surface_refs
        .iter()
        .map(|reference| SurfaceDeclaration {
            kind: reference.kind.clone(),
            name: reference.target.clone(),
            path: reference.path.clone(),
            line: reference.line,
        })
        .collect();
    Ok(ProjectAnalysis {
        directory,
        structure,
        ba,
        areas: areas.len(),
        surfaces: surface_refs.len(),
        cases,
        surface_list,
    })
}

const MAX_README_FILES: usize = 24;
const MAX_README_BYTES: u64 = 128 * 1024;
const MAX_README_LINES: usize = 240;
const MAX_INSTRUCTION_EXCERPTS_PER_FILE: usize = 8;
const MAX_PURPOSE_EXCERPTS_PER_FILE: usize = 6;
const MAX_EXCERPT_CHARS: usize = 460;
const MAX_PURPOSE_REPORT_BYTES: usize = 6500;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadmeSection {
    Other,
    Feature,
    Instruction,
}

struct ReadmeExcerpt {
    rel_path: String,
    line: usize,
    text: String,
}

fn classify_heading(line: &str) -> Option<ReadmeSection> {
    let trimmed = line.trim_start_matches('#').trim();
    if !line.starts_with('#') || trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let instruction_keywords = [
        "start",
        "startup",
        "run",
        "running",
        "launch",
        "dev",
        "development",
        "serve",
        "server",
        "setup",
        "getting started",
        "quick start",
        "quickstart",
        "install",
        "build",
        "test",
        "testing",
        "e2e",
        "smoke",
        "verify",
        "verification",
        "usage",
        "commands",
        "scripts",
        "prerequisites",
        "environment",
        "local",
    ];
    if instruction_keywords.iter().any(|kw| lower.contains(kw)) {
        return Some(ReadmeSection::Instruction);
    }
    if matches!(
        lower.as_str(),
        "what is available"
            | "features"
            | "capabilities"
            | "overview"
            | "architecture"
            | "services"
            | "modules"
    ) {
        return Some(ReadmeSection::Feature);
    }
    Some(ReadmeSection::Other)
}

fn is_numbered_list(line: &str) -> bool {
    let mut digits = 0usize;
    for ch in line.chars() {
        if ch.is_ascii_digit() {
            digits += 1;
        } else {
            return digits > 0 && ch == '.' && line[digits + 1..].starts_with(' ');
        }
    }
    false
}

fn looks_like_startup_or_test_command(line: &str) -> bool {
    if line.len() < 8 || line.starts_with(['<', '!', '#']) {
        return false;
    }
    let lower = line.to_ascii_lowercase();
    [
        "npm run ",
        "npm start",
        "npm test",
        "npm ci",
        "pnpm ",
        "yarn ",
        "cargo run",
        "cargo test",
        "cargo build",
        "pytest",
        "uvicorn",
        "gunicorn",
        "flask run",
        "manage.py runserver",
        "python -m ",
        "dotnet run",
        "dotnet test",
        "dotnet build",
        "node ",
        "vite",
        "next dev",
        "tauri dev",
        "docker compose",
        "docker-compose",
        "http://localhost",
        "http://127.0.0.1",
        "https://localhost",
        "https://127.0.0.1",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

fn sanitize_readme_line(raw: &str) -> String {
    let normalized = raw
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if normalized.is_empty() {
        return String::new();
    }
    let lower = normalized.to_ascii_lowercase();
    if lower.contains("-----begin") && lower.contains("private key") {
        return "[REDACTED_PRIVATE_KEY]".to_string();
    }
    // Drop the entire sensitive line before splitting on punctuation or spaces.
    if [
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "api-key",
        "apikey",
        "private_key",
        "access_key",
        "connection_string",
        "database_url",
        "authorization",
        "bearer ",
        "pwd=",
        "ghp_",
        "sk-",
        "-----end",
        "cookie:",
    ]
    .iter()
    .any(|key| lower.contains(key))
        || lower.contains('@') && lower.contains("://")
    {
        return "[REDACTED]".into();
    }
    let scrubbed = crate::qa_workflow::evidence_bundle::redact_bundle_text(&normalized);
    crate::ai::scrub_secret(&scrubbed, None)
        .trim_start_matches('>')
        .trim()
        .chars()
        .take(MAX_EXCERPT_CHARS)
        .collect()
}

fn extract_readme_excerpts(
    rel_path: &str,
    text: &str,
    instruction_out: &mut Vec<ReadmeExcerpt>,
    purpose_out: &mut Vec<ReadmeExcerpt>,
) {
    let mut section = ReadmeSection::Other;
    let mut in_code_fence = false;
    let mut in_private_key = false;
    let mut file_instructions = 0usize;
    let mut file_purpose = 0usize;

    for (index, raw) in text.lines().enumerate().take(MAX_README_LINES) {
        let line = raw.trim();
        if in_private_key {
            if line.contains("-----END") {
                in_private_key = false;
            }
            continue;
        }
        if line.contains("-----BEGIN") && line.contains("PRIVATE KEY") {
            in_private_key = true;
            instruction_out.push(ReadmeExcerpt {
                rel_path: rel_path.to_owned(),
                line: index + 1,
                text: "[REDACTED_PRIVATE_KEY]".into(),
            });
            continue;
        }
        if line.starts_with("```") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if line.is_empty() {
            continue;
        }
        if !in_code_fence && let Some(next_section) = classify_heading(line) {
            section = next_section;
            continue;
        }

        let is_instruction = if in_code_fence {
            !line.starts_with('#')
                && (section == ReadmeSection::Instruction
                    || looks_like_startup_or_test_command(line))
        } else if section == ReadmeSection::Instruction {
            line.starts_with("- ")
                || line.starts_with("* ")
                || is_numbered_list(line)
                || (line.starts_with('|') && !line.starts_with("| ---"))
                || (!line.starts_with(['#', '<', '!', '[', '`']) && line.len() >= 16)
        } else {
            looks_like_startup_or_test_command(line)
        };

        if is_instruction {
            if file_instructions < MAX_INSTRUCTION_EXCERPTS_PER_FILE {
                let sanitized = sanitize_readme_line(line);
                if !sanitized.is_empty() {
                    instruction_out.push(ReadmeExcerpt {
                        rel_path: rel_path.to_string(),
                        line: index + 1,
                        text: sanitized,
                    });
                    file_instructions += 1;
                }
            }
            continue;
        }

        let is_purpose = !in_code_fence
            && ((index < 7 && !line.starts_with(['#', '<', '!', '[', '`']) && line.len() >= 24)
                || (section == ReadmeSection::Feature
                    && (line.starts_with("- ") || line.starts_with('|'))
                    && !line.starts_with("| ---")));
        if is_purpose && file_purpose < MAX_PURPOSE_EXCERPTS_PER_FILE {
            let sanitized = sanitize_readme_line(line);
            if !sanitized.is_empty() {
                purpose_out.push(ReadmeExcerpt {
                    rel_path: rel_path.to_string(),
                    line: index + 1,
                    text: sanitized,
                });
                file_purpose += 1;
            }
        }
    }
}

fn documented_purpose(root: &Path) -> String {
    let dirs = crate::workspace::profile::nested::collect_candidate_dirs(root);
    let mut instruction_excerpts = Vec::new();
    let mut purpose_excerpts = Vec::new();
    let mut files_read = 0usize;

    for dir in dirs {
        if files_read >= MAX_README_FILES {
            break;
        }
        for name in ["README.md", "README.txt", "README"] {
            let path = dir.join(name);
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() || super::is_redirected(&meta) {
                continue;
            }
            let Ok(bytes) = bounded_file(&path, MAX_README_BYTES) else {
                continue;
            };
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            let rel_path = path
                .strip_prefix(root)
                .ok()
                .and_then(|p| p.to_str())
                .map(|s| s.replace('\\', "/"))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| name.to_string());
            extract_readme_excerpts(
                &rel_path,
                text,
                &mut instruction_excerpts,
                &mut purpose_excerpts,
            );
            files_read += 1;
            break;
        }
    }

    let mut report = String::new();
    for entry in instruction_excerpts.into_iter().chain(purpose_excerpts) {
        if report.len() > MAX_PURPOSE_REPORT_BYTES {
            break;
        }
        let _ = writeln!(
            report,
            "> {}\n\nDocumented at {}.\n",
            entry.text,
            location(&entry.rel_path, Some(entry.line))
        );
    }
    if !report.is_empty() {
        return report;
    }
    "The local README did not supply a project description. The workflow declarations below provide the available source evidence.\n".into()
}

#[cfg(test)]
mod tests {
    use super::documented_purpose;
    use std::fs;
    use std::path::Path;

    fn write_file(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    #[test]
    fn documented_purpose_reads_nested_readmes_and_prioritizes_startup_test_instructions() {
        let dir = crate::gitops::clone::DisposableCloneDir::create(None).unwrap();
        let root = dir.path();

        write_file(
            &root.join("README.md"),
            "# Synthetic Workspace\n\n\
             This synthetic workspace coordinates a web frontend and an API service.\n\n\
             ## Features\n\
             - Inventory tracking across synthetic warehouses\n\n\
             ## Quick Start\n\
             ```bash\n\
             npm run dev\n\
             ```\n",
        );
        write_file(
            &root.join("apps/web/README.md"),
            "# Web App\n\n\
             ## Testing\n\
             - Run `npm test` to verify UI components.\n",
        );
        write_file(
            &root.join("services/api/README.md"),
            "# API Service\n\n\
             ## Run\n\
             - Start locally with `cargo run` on port 8080.\n",
        );
        write_file(
            &root.join("node_modules/ignored/README.md"),
            "# Ignored\n\n\
             ## Quick Start\n\
             - Should never appear from excluded node_modules.\n",
        );

        let result = documented_purpose(root);
        assert!(result.contains("Documented at `README.md:"));
        assert!(result.contains("Documented at `apps/web/README.md:"));
        assert!(result.contains("Documented at `services/api/README.md:"));
        assert!(!result.contains("node_modules"));
        assert!(!result.contains("Should never appear"));

        let dev_pos = result.find("npm run dev").expect("root startup command");
        let test_pos = result.find("npm test").expect("nested web test command");
        let api_pos = result.find("cargo run").expect("nested api run command");
        let feature_pos = result
            .find("Inventory tracking")
            .expect("feature item included after prioritized instructions");
        assert!(dev_pos < feature_pos);
        assert!(test_pos < feature_pos);
        assert!(api_pos < feature_pos);
    }

    #[test]
    fn documented_purpose_redacts_secrets_and_connection_strings() {
        let dir = crate::gitops::clone::DisposableCloneDir::create(None).unwrap();
        let root = dir.path();

        write_file(
            &root.join("README.md"),
            "# Secret Redaction Fixture\n\n\
             ## Setup\n\
             - API_KEY=sk-testsecretvalue123456\n\
             - PASSWORD: my_super_secret_pw\n\
             - DATABASE_URL = postgres://admin:topsecret@localhost:5432/app\n",
        );
        write_file(
            &root.join("services/api/README.md"),
            "# API\n\n\
             ## Run\n\
             - Authorization: Bearer ghp_1234567890abcdef\n\
             - -----BEGIN RSA PRIVATE KEY-----\n",
        );

        let result = documented_purpose(root);
        assert!(result.contains("[REDACTED]"));
        assert!(result.contains("[REDACTED_PRIVATE_KEY]"));
        assert!(!result.contains("sk-testsecretvalue123456"));
        assert!(!result.contains("my_super_secret_pw"));
        assert!(!result.contains("topsecret"));
        assert!(!result.contains("ghp_1234567890abcdef"));
        assert!(!result.contains("BEGIN RSA PRIVATE KEY"));
    }
}
