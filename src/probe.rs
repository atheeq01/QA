use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::Path;

/// Current supported JSON schema version for probe output and qa-profile.json.
pub const PROBE_SCHEMA_VERSION: u32 = 1;

/// Maximum allowed size in bytes for a single root manifest file (64 KiB).
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;

const PROVENANCE_DECLARED: &str = "declared";

/// Descriptive versioned profile file (`qa-profile.json`).
/// This is a candidate configuration only and never grants execution on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QaProfileFile {
    pub schema_version: u32,
    pub id: String,
    pub environment: String,
    pub profiles: Vec<ProfileDefinition>,
    pub registered_jobs: Vec<RegisteredJob>,
    pub allowed_http_origins: Vec<String>,
    pub ai: AiPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileDefinition {
    pub id: String,
    pub platform: String,
    pub working_dir: String,
    pub build_job: Option<String>,
    pub launch_job: String,
    pub readiness: ReadinessSpec,
    pub owned_process: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadinessSpec {
    pub url: String,
    pub test_id: String,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisteredJob {
    pub id: String,
    pub program: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiPolicy {
    pub mode: String,
    pub allow_cloud: bool,
}

/// Top-level output of `ui_automation probe --project <path>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectProbeResult {
    pub schema_version: u32,
    pub project_root: String,
    pub execution_granted: bool,
    pub manifests_inspected: Vec<InspectedManifest>,
    pub candidate_components: Vec<CandidateComponent>,
    pub reviewed_profile: Option<ReviewedProfileSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspectedManifest {
    pub file: String,
    pub kind: String,
    pub provenance: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateComponent {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub runtime: String,
    pub role: String,
    pub manifest_path: String,
    pub provenance: String,
    pub scripts: Vec<CandidateScript>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateScript {
    pub name: String,
    pub reviewed_job_id: Option<String>,
    pub provenance: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewedProfileSummary {
    pub schema_version: u32,
    pub id: String,
    pub environment: String,
    pub manifest_path: String,
    pub provenance: String,
    pub execution_granted: bool,
    pub profiles: Vec<ProfileEntrySummary>,
    pub registered_jobs: Vec<RegisteredJobSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisteredJobSummary {
    pub id: String,
    pub provenance: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileEntrySummary {
    pub id: String,
    pub platform: String,
    pub working_dir: String,
    pub build_job: Option<String>,
    pub launch_job: String,
    pub readiness_url: String,
    pub readiness_timeout_ms: u64,
    pub owned_process: bool,
}

/// Reads only root manifests in `project_dir` without executing any commands or scanning subdirectories.
pub fn probe_project(project_dir: &Path) -> Result<ProjectProbeResult, String> {
    let canonical_root = fs::canonicalize(project_dir).map_err(|err| {
        format!(
            "failed to access project path '{}': {err}",
            project_dir.display()
        )
    })?;
    if !canonical_root.is_dir() {
        return Err(format!(
            "project path '{}' is not a directory",
            project_dir.display()
        ));
    }

    let mut manifests_inspected = Vec::new();
    let mut candidate_components = Vec::new();

    let reviewed_profile =
        if let Some(raw_profile) = read_bounded_manifest(&canonical_root, "qa-profile.json")? {
            let parsed = parse_and_validate_profile(&raw_profile)?;
            manifests_inspected.push(InspectedManifest {
                file: "qa-profile.json".to_string(),
                kind: "qa_profile".to_string(),
                provenance: PROVENANCE_DECLARED.to_string(),
            });
            Some(parsed)
        } else {
            None
        };

    if let Some(raw_pkg) = read_bounded_manifest(&canonical_root, "package.json")? {
        let component = parse_package_json(&raw_pkg, reviewed_profile.as_ref())?;
        manifests_inspected.push(InspectedManifest {
            file: "package.json".to_string(),
            kind: "node_package".to_string(),
            provenance: PROVENANCE_DECLARED.to_string(),
        });
        candidate_components.push(component);
    }

    if let Some(raw_cargo) = read_bounded_manifest(&canonical_root, "Cargo.toml")? {
        let component = parse_cargo_toml(&raw_cargo)?;
        manifests_inspected.push(InspectedManifest {
            file: "Cargo.toml".to_string(),
            kind: "cargo_manifest".to_string(),
            provenance: PROVENANCE_DECLARED.to_string(),
        });
        candidate_components.push(component);
    }

    if candidate_components.is_empty() {
        return Err(format!(
            "no supported root manifest (package.json or Cargo.toml) found in '{}'",
            canonical_root.display()
        ));
    }

    let profile_summary = reviewed_profile.map(|p| ReviewedProfileSummary {
        schema_version: p.schema_version,
        id: p.id,
        environment: p.environment,
        manifest_path: "qa-profile.json".to_string(),
        provenance: PROVENANCE_DECLARED.to_string(),
        execution_granted: false,
        profiles: p
            .profiles
            .into_iter()
            .map(|entry| ProfileEntrySummary {
                id: entry.id,
                platform: entry.platform,
                working_dir: entry.working_dir,
                build_job: entry.build_job,
                launch_job: entry.launch_job,
                readiness_url: entry.readiness.url,
                readiness_timeout_ms: entry.readiness.timeout_ms,
                owned_process: entry.owned_process,
            })
            .collect(),
        registered_jobs: p
            .registered_jobs
            .into_iter()
            .map(|job| RegisteredJobSummary {
                id: job.id,
                provenance: PROVENANCE_DECLARED.to_string(),
            })
            .collect(),
    });

    Ok(ProjectProbeResult {
        schema_version: PROBE_SCHEMA_VERSION,
        project_root: canonical_root.display().to_string(),
        execution_granted: false,
        manifests_inspected,
        candidate_components,
        reviewed_profile: profile_summary,
    })
}

fn read_bounded_manifest(canonical_root: &Path, file_name: &str) -> Result<Option<String>, String> {
    let candidate = canonical_root.join(file_name);
    let meta = match fs::symlink_metadata(&candidate) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(format!("failed to inspect manifest '{file_name}': {err}"));
        }
    };

    if meta.is_dir() {
        return Err(format!(
            "manifest '{file_name}' is a directory, expected a regular file"
        ));
    }

    let canonical_file = fs::canonicalize(&candidate)
        .map_err(|err| format!("failed to resolve manifest '{file_name}': {err}"))?;
    if !canonical_file.starts_with(canonical_root) {
        return Err(format!(
            "manifest '{file_name}' resolves outside project root"
        ));
    }

    let file = File::open(&canonical_file)
        .map_err(|err| format!("failed to open manifest '{file_name}': {err}"))?;
    let file_meta = file
        .metadata()
        .map_err(|err| format!("failed to read metadata for '{file_name}': {err}"))?;
    if file_meta.len() > MAX_MANIFEST_BYTES as u64 {
        return Err(format!(
            "manifest '{file_name}' exceeds maximum size of {MAX_MANIFEST_BYTES} bytes"
        ));
    }

    let mut buf = Vec::new();
    file.take((MAX_MANIFEST_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|err| format!("failed to read manifest '{file_name}': {err}"))?;

    if buf.len() > MAX_MANIFEST_BYTES {
        return Err(format!(
            "manifest '{file_name}' exceeds maximum size of {MAX_MANIFEST_BYTES} bytes"
        ));
    }

    String::from_utf8(buf)
        .map(Some)
        .map_err(|err| format!("manifest '{file_name}' is not valid UTF-8: {err}"))
}

fn parse_and_validate_profile(raw: &str) -> Result<QaProfileFile, String> {
    let profile: QaProfileFile =
        serde_json::from_str(raw).map_err(|err| format!("malformed qa-profile.json: {err}"))?;

    if profile.schema_version != PROBE_SCHEMA_VERSION {
        return Err(format!(
            "unsupported qa-profile.json schema_version {}; expected {PROBE_SCHEMA_VERSION}",
            profile.schema_version
        ));
    }
    if profile.id.trim().is_empty() {
        return Err("qa-profile.json 'id' must not be empty".to_string());
    }
    if profile.environment.trim().is_empty() {
        return Err("qa-profile.json 'environment' must not be empty".to_string());
    }
    if profile.profiles.is_empty() {
        return Err("qa-profile.json 'profiles' must not be empty".to_string());
    }
    if profile.registered_jobs.is_empty() {
        return Err("qa-profile.json 'registered_jobs' must not be empty".to_string());
    }

    let mut job_ids = HashSet::new();
    for job in &profile.registered_jobs {
        if job.id.trim().is_empty() {
            return Err("qa-profile.json registered_job 'id' must not be empty".to_string());
        }
        if job.program.trim().is_empty() {
            return Err(format!(
                "qa-profile.json registered_job '{}' 'program' must not be empty",
                job.id
            ));
        }
        if !job_ids.insert(job.id.as_str()) {
            return Err(format!(
                "qa-profile.json contains duplicate registered_job id '{}'",
                job.id
            ));
        }
    }

    for entry in &profile.profiles {
        if entry.id.trim().is_empty() {
            return Err("qa-profile.json profile 'id' must not be empty".to_string());
        }
        if entry.platform.trim().is_empty() {
            return Err(format!(
                "qa-profile.json profile '{}' 'platform' must not be empty",
                entry.id
            ));
        }
        if entry.working_dir.trim().is_empty() {
            return Err(format!(
                "qa-profile.json profile '{}' 'working_dir' must not be empty",
                entry.id
            ));
        }
        if entry.readiness.url.trim().is_empty() {
            return Err(format!(
                "qa-profile.json profile '{}' readiness.url must not be empty",
                entry.id
            ));
        }
        if entry.readiness.timeout_ms == 0 {
            return Err(format!(
                "qa-profile.json profile '{}' readiness.timeout_ms must be greater than 0",
                entry.id
            ));
        }
        if !job_ids.contains(entry.launch_job.as_str()) {
            return Err(format!(
                "qa-profile.json profile '{}' references unknown launch_job '{}'",
                entry.id, entry.launch_job
            ));
        }
        if let Some(ref build_job) = entry.build_job
            && !job_ids.contains(build_job.as_str())
        {
            return Err(format!(
                "qa-profile.json profile '{}' references unknown build_job '{}'",
                entry.id, build_job
            ));
        }
    }

    Ok(profile)
}

fn parse_package_json(
    raw: &str,
    profile: Option<&QaProfileFile>,
) -> Result<CandidateComponent, String> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|err| format!("malformed package.json: {err}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "malformed package.json: root must be a JSON object".to_string())?;

    let name = obj
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "malformed package.json: missing non-empty string 'name'".to_string())?
        .to_string();

    let version = match obj.get("version") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .ok_or_else(|| "malformed package.json: 'version' must be a string".to_string())?
                .to_string(),
        ),
    };

    let mut script_names = BTreeSet::new();
    if let Some(scripts_val) = obj.get("scripts") {
        let scripts_obj = scripts_val
            .as_object()
            .ok_or_else(|| "malformed package.json: 'scripts' must be an object".to_string())?;
        for (k, v) in scripts_obj {
            if !v.is_string() {
                return Err(format!(
                    "malformed package.json: script '{k}' value must be a string"
                ));
            }
            script_names.insert(k.clone());
        }
    }

    let scripts = script_names
        .into_iter()
        .map(|script_name| {
            let reviewed_job_id = profile.and_then(|p| find_matching_npm_job_id(p, &script_name));
            CandidateScript {
                name: script_name,
                reviewed_job_id,
                provenance: PROVENANCE_DECLARED.to_string(),
            }
        })
        .collect();

    Ok(CandidateComponent {
        id: name.clone(),
        name,
        version,
        runtime: "node".to_string(),
        role: "frontend".to_string(),
        manifest_path: "package.json".to_string(),
        provenance: PROVENANCE_DECLARED.to_string(),
        scripts,
    })
}

fn find_matching_npm_job_id(profile: &QaProfileFile, script_name: &str) -> Option<String> {
    profile.registered_jobs.iter().find_map(|job| {
        if job.program == "npm"
            && job.args.len() >= 2
            && job.args[0] == "run"
            && job.args[1] == script_name
        {
            Some(job.id.clone())
        } else {
            None
        }
    })
}

fn parse_cargo_toml(raw: &str) -> Result<CandidateComponent, String> {
    let mut current_section = String::new();
    let mut has_workspace = false;
    let mut package_name: Option<String> = None;
    let mut package_version: Option<String> = None;

    for (idx, raw_line) in raw.lines().enumerate() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }

        if line.starts_with('[') {
            if !line.ends_with(']') {
                return Err(format!(
                    "malformed Cargo.toml: unclosed section header on line {}",
                    idx + 1
                ));
            }
            let header = line.trim_start_matches('[').trim_end_matches(']').trim();
            if header.is_empty() {
                return Err(format!(
                    "malformed Cargo.toml: empty section header on line {}",
                    idx + 1
                ));
            }
            current_section = header.to_string();
            if current_section == "workspace" {
                has_workspace = true;
            }
            continue;
        }

        if current_section == "package"
            && let Some((key, val)) = line.split_once('=')
        {
            let key = key.trim();
            let val = val.trim();
            if key == "name" {
                let parsed = parse_toml_string(val).ok_or_else(|| {
                    format!(
                        "malformed Cargo.toml: invalid package name on line {}",
                        idx + 1
                    )
                })?;
                if parsed.trim().is_empty() {
                    return Err("malformed Cargo.toml: package name must not be empty".to_string());
                }
                package_name = Some(parsed);
            } else if key == "version" {
                let parsed = parse_toml_string(val).ok_or_else(|| {
                    format!(
                        "malformed Cargo.toml: invalid package version on line {}",
                        idx + 1
                    )
                })?;
                package_version = Some(parsed);
            }
        }
    }

    let (name, role) = match (package_name, has_workspace) {
        (Some(name), true) => (name, "rust_workspace_package".to_string()),
        (Some(name), false) => (name, "rust_package".to_string()),
        (None, true) => ("workspace".to_string(), "rust_workspace".to_string()),
        (None, false) => {
            return Err(
                "malformed Cargo.toml: missing [package] name or [workspace] section".to_string(),
            );
        }
    };

    Ok(CandidateComponent {
        id: name.clone(),
        name,
        version: package_version,
        runtime: "rust".to_string(),
        role,
        manifest_path: "Cargo.toml".to_string(),
        provenance: PROVENANCE_DECLARED.to_string(),
        scripts: Vec::new(),
    })
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    for (i, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_double && !in_single => return &line[..i],
            _ => {}
        }
    }
    line
}

fn parse_toml_string(val: &str) -> Option<String> {
    let trimmed = val.trim();
    let double_quoted = trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"');
    let single_quoted = trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'');
    if double_quoted || single_quoted {
        Some(trimmed[1..trimmed.len() - 1].to_string())
    } else {
        None
    }
}
