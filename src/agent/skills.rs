use crate::cli::write_atomic;
use crate::runtime::resolve_qa_data_subdir;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_SKILL_FILE_BYTES: usize = 64 * 1024;
pub const ALLOWED_SKILL_CATEGORIES: &[&str] = &["qa", "qe", "security", "core"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillSource {
    Builtin,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSummary {
    pub name: String,
    pub category: String,
    pub description: String,
    pub source: SkillSource,
    pub byte_len: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillDocument {
    pub name: String,
    pub category: String,
    pub description: String,
    pub body: String,
    pub source: SkillSource,
    pub path: String,
    pub byte_len: usize,
}

impl SkillDocument {
    pub fn summary(&self) -> SkillSummary {
        SkillSummary {
            name: self.name.clone(),
            category: self.category.clone(),
            description: self.description.clone(),
            source: self.source,
            byte_len: self.byte_len,
        }
    }
}

pub fn builtin_skills_dir() -> Result<PathBuf, String> {
    if let Some(path) = BUILTIN_SKILLS_DIR.get() {
        return Ok(path.clone());
    }
    let manifest_skills = Path::new(env!("CARGO_MANIFEST_DIR")).join("skills");
    if manifest_skills.is_dir() {
        return Ok(fs::canonicalize(&manifest_skills).unwrap_or(manifest_skills));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        for candidate in [
            exe_dir.join("skills"),
            exe_dir.join("resources").join("skills"),
            exe_dir.join("_up_").join("_up_").join("skills"),
        ] {
            if candidate.is_dir() {
                return Ok(fs::canonicalize(&candidate).unwrap_or(candidate));
            }
        }
    }
    Ok(manifest_skills)
}

static BUILTIN_SKILLS_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

pub fn set_builtin_skills_dir(path: &Path) -> Result<(), String> {
    let canonical = fs::canonicalize(path).map_err(|e| format!("Opening bundled skills: {e}"))?;
    if !canonical.is_dir() {
        return Err("Bundled skills path must be a directory".into());
    }
    BUILTIN_SKILLS_DIR
        .set(canonical)
        .map_err(|_| "Built-in skills directory is already configured".into())
}

pub fn custom_skills_dir() -> Result<PathBuf, String> {
    let dir = resolve_qa_data_subdir("skills")?;
    fs::create_dir_all(&dir).map_err(|e| format!("failed creating .qa-data/skills: {e}"))?;
    if fs::canonicalize(&dir).map_err(|e| e.to_string())? != dir {
        return Err("custom skills directory is redirected".to_string());
    }
    Ok(dir)
}

pub fn validate_skill_slug(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err("skill name must be 1..=64 characters".to_string());
    }
    if trimmed.starts_with('-') || trimmed.ends_with('-') || trimmed.contains("--") {
        return Err(
            "skill name must not have leading, trailing, or consecutive hyphens".to_string(),
        );
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err("skill name must match slug pattern [a-z0-9-]+".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn validate_skill_category(category: &str) -> Result<String, String> {
    let normalized = category.trim().to_ascii_lowercase();
    if ALLOWED_SKILL_CATEGORIES.contains(&normalized.as_str()) {
        Ok(normalized)
    } else {
        Err(format!(
            "invalid skill category '{category}'; expected one of {}",
            ALLOWED_SKILL_CATEGORIES.join(", ")
        ))
    }
}

fn unquote_yaml_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn parse_skill_markdown(
    raw: &str,
    source: SkillSource,
    path: &Path,
) -> Result<SkillDocument, String> {
    if raw.len() > MAX_SKILL_FILE_BYTES {
        return Err(format!(
            "skill file '{}' exceeds {} bytes",
            path.display(),
            MAX_SKILL_FILE_BYTES
        ));
    }

    let normalized = raw.replace("\r\n", "\n");
    let rest = normalized.strip_prefix("---\n").ok_or_else(|| {
        format!(
            "skill '{}' missing YAML frontmatter opening '---'",
            path.display()
        )
    })?;

    let (frontmatter, body_raw) = rest
        .split_once("\n---\n")
        .or_else(|| rest.strip_suffix("\n---").map(|fm| (fm, "")))
        .ok_or_else(|| {
            format!(
                "skill '{}' missing YAML frontmatter closing '---'",
                path.display()
            )
        })?;

    let mut name: Option<String> = None;
    let mut category: Option<String> = None;
    let mut description: Option<String> = None;

    for line in frontmatter.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((key, val)) = trimmed.split_once(':') else {
            return Err(format!(
                "invalid frontmatter line in '{}': '{trimmed}'",
                path.display()
            ));
        };
        let scalar = unquote_yaml_scalar(val);
        match key.trim() {
            "name" => name = Some(validate_skill_slug(&scalar)?),
            "category" => category = Some(validate_skill_category(&scalar)?),
            "description" => {
                if scalar.is_empty() || scalar.len() > 512 {
                    return Err(format!(
                        "skill '{}' description must be 1..=512 bytes",
                        path.display()
                    ));
                }
                description = Some(scalar);
            }
            _ => {}
        }
    }

    let name =
        name.ok_or_else(|| format!("skill '{}' missing 'name' in frontmatter", path.display()))?;
    let category = category.ok_or_else(|| {
        format!(
            "skill '{}' missing 'category' in frontmatter",
            path.display()
        )
    })?;
    let description = description.ok_or_else(|| {
        format!(
            "skill '{}' missing 'description' in frontmatter",
            path.display()
        )
    })?;
    let body = body_raw.trim().to_string();
    if body.is_empty() {
        return Err(format!(
            "skill '{}' markdown body must not be empty",
            path.display()
        ));
    }

    Ok(SkillDocument {
        name,
        category,
        description,
        body,
        source,
        path: path.display().to_string(),
        byte_len: raw.len(),
    })
}

fn read_skill_file_safe(path: &Path, source: SkillSource) -> Result<SkillDocument, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("reading metadata for '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "skill file '{}' must not be a symlink",
            path.display()
        ));
    }
    if meta.len() > MAX_SKILL_FILE_BYTES as u64 {
        return Err(format!(
            "skill file '{}' exceeds {} bytes",
            path.display(),
            MAX_SKILL_FILE_BYTES
        ));
    }
    let raw =
        fs::read_to_string(path).map_err(|e| format!("reading skill '{}': {e}", path.display()))?;
    parse_skill_markdown(&raw, source, path)
}

fn collect_skills_from_dir(
    dir: &Path,
    source: SkillSource,
    into: &mut BTreeMap<String, SkillDocument>,
) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("reading skills directory '{}': {e}", dir.display()))?;
    let mut candidate_paths: Vec<PathBuf> = Vec::new();
    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("iterating skills directory: {e}"))?;
        let ftype = entry
            .file_type()
            .map_err(|e| format!("inspecting skill entry type: {e}"))?;
        if ftype.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ftype.is_file() && path.extension().and_then(|s| s.to_str()) == Some("md") {
            candidate_paths.push(path);
        } else if ftype.is_dir() {
            let nested = path.join("SKILL.md");
            if nested.is_file() {
                candidate_paths.push(nested);
            }
        }
    }
    candidate_paths.sort();

    for path in candidate_paths {
        let doc = read_skill_file_safe(&path, source)?;
        if source == SkillSource::Custom
            && let Some(existing) = into.get(&doc.name)
            && existing.source == SkillSource::Builtin
        {
            // Builtin playbooks cannot be shadowed by custom files on disk.
            continue;
        }
        into.insert(doc.name.clone(), doc);
    }
    Ok(())
}

pub fn list_skills(category: Option<&str>) -> Result<Vec<SkillSummary>, String> {
    let builtin_dir = builtin_skills_dir()?;
    let custom_dir = custom_skills_dir()?;
    list_skills_at(&builtin_dir, &custom_dir, category)
}

pub fn list_skills_at(
    builtin_dir: &Path,
    custom_dir: &Path,
    category: Option<&str>,
) -> Result<Vec<SkillSummary>, String> {
    let cat_filter = match category.map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => Some(validate_skill_category(c)?),
        None => None,
    };

    let mut map = BTreeMap::new();
    collect_skills_from_dir(builtin_dir, SkillSource::Builtin, &mut map)?;
    collect_skills_from_dir(custom_dir, SkillSource::Custom, &mut map)?;

    let summaries = map
        .values()
        .filter(|doc| {
            cat_filter
                .as_deref()
                .is_none_or(|cat| doc.category.eq_ignore_ascii_case(cat))
        })
        .map(SkillDocument::summary)
        .collect();
    Ok(summaries)
}

pub fn get_skill(name: &str) -> Result<Option<SkillDocument>, String> {
    let builtin_dir = builtin_skills_dir()?;
    let custom_dir = custom_skills_dir()?;
    get_skill_at(&builtin_dir, &custom_dir, name)
}

pub fn get_skill_at(
    builtin_dir: &Path,
    custom_dir: &Path,
    name: &str,
) -> Result<Option<SkillDocument>, String> {
    let slug = validate_skill_slug(name)?;
    let mut map = BTreeMap::new();
    collect_skills_from_dir(builtin_dir, SkillSource::Builtin, &mut map)?;
    collect_skills_from_dir(custom_dir, SkillSource::Custom, &mut map)?;
    Ok(map.remove(&slug))
}

pub fn save_custom_skill(
    name: &str,
    category: &str,
    description: &str,
    body: &str,
) -> Result<SkillDocument, String> {
    let builtin_dir = builtin_skills_dir()?;
    let custom_dir = custom_skills_dir()?;
    save_custom_skill_at(&builtin_dir, &custom_dir, name, category, description, body)
}

pub fn save_custom_skill_at(
    builtin_dir: &Path,
    custom_dir: &Path,
    name: &str,
    category: &str,
    description: &str,
    body: &str,
) -> Result<SkillDocument, String> {
    let slug = validate_skill_slug(name)?;
    let cat = validate_skill_category(category)?;

    if builtin_dir.join(format!("{slug}.md")).is_file()
        || builtin_dir.join(&slug).join("SKILL.md").is_file()
    {
        return Err(format!(
            "cannot overwrite builtin system skill '{slug}'; choose a distinct custom slug"
        ));
    }

    let clean_desc: String = description
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string();
    if clean_desc.is_empty() || clean_desc.len() > 512 {
        return Err("skill description must be 1..=512 characters".to_string());
    }

    let clean_body = body.replace("\r\n", "\n").trim().to_string();
    if clean_body.is_empty() {
        return Err("skill markdown body must not be empty".to_string());
    }

    let escaped_desc = clean_desc.replace('\\', "\\\\").replace('"', "\\\"");
    let rendered = format!(
        "---\nname: {slug}\ncategory: {cat}\ndescription: \"{escaped_desc}\"\n---\n{clean_body}\n"
    );
    if rendered.len() > MAX_SKILL_FILE_BYTES {
        return Err(format!(
            "custom skill exceeds maximum size of {} bytes",
            MAX_SKILL_FILE_BYTES
        ));
    }

    fs::create_dir_all(custom_dir)
        .map_err(|e| format!("failed creating custom skills dir: {e}"))?;
    let out_path = custom_dir.join(format!("{slug}.md"));
    write_atomic(&out_path, rendered.trim_end_matches('\n').as_bytes())?;
    read_skill_file_safe(&out_path, SkillSource::Custom)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SKILL_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempSkillDir {
        path: PathBuf,
    }

    impl TempSkillDir {
        fn new(tag: &str) -> Self {
            let pid = std::process::id();
            let seq = SKILL_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("qa_forge_skills_{tag}_{pid}_{seq}"));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp skill dir");
            Self { path }
        }
    }

    impl Drop for TempSkillDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn loads_builtin_skills_and_filters_by_category() {
        let builtin = builtin_skills_dir().expect("builtin skills dir");
        let custom = TempSkillDir::new("empty_custom");

        let all = list_skills_at(&builtin, &custom.path, None).expect("list all skills");
        assert_eq!(all.len(), 12, "expected all builtin SKILL playbooks");
        assert!(all.iter().any(|s| s.name == "qa-scenario-evidence"));

        let sec =
            list_skills_at(&builtin, &custom.path, Some("security")).expect("list security skills");
        assert_eq!(sec.len(), 2);
        assert!(sec.iter().all(|s| s.category == "security"));

        let doc = get_skill_at(&builtin, &custom.path, "qe-code-quality-evidence")
            .expect("get skill")
            .expect("qe-function-diff exists");
        assert_eq!(doc.category, "qe");
        assert!(doc.body.contains("approved rule ID"));
    }

    #[test]
    fn saves_custom_skill_and_rejects_traversal_or_oversized_payloads() {
        let builtin = builtin_skills_dir().expect("builtin skills dir");
        let custom = TempSkillDir::new("custom_crud");

        assert!(
            save_custom_skill_at(
                &builtin,
                &custom.path,
                "../evil",
                "qa",
                "Traversal attempt",
                "# Bad"
            )
            .is_err()
        );
        assert!(
            save_custom_skill_at(
                &builtin,
                &custom.path,
                "Upper_Slug",
                "qa",
                "Invalid slug",
                "# Bad"
            )
            .is_err()
        );
        assert!(
            save_custom_skill_at(
                &builtin,
                &custom.path,
                "qa-cdp-verification",
                "qa",
                "Attempt to shadow builtin",
                "# Shadow"
            )
            .is_err()
        );

        let oversized_body = "x".repeat(MAX_SKILL_FILE_BYTES + 128);
        assert!(
            save_custom_skill_at(
                &builtin,
                &custom.path,
                "huge-skill",
                "core",
                "Too big",
                &oversized_body
            )
            .is_err()
        );

        let created = save_custom_skill_at(
            &builtin,
            &custom.path,
            "invoice-tax-check",
            "qa",
            "Verify multi-jurisdiction tax rounding invariants",
            "# Tax Check\n1. Assert minor-unit rounding.",
        )
        .expect("save valid custom skill");
        assert_eq!(created.source, SkillSource::Custom);
        assert_eq!(created.name, "invoice-tax-check");

        let loaded = get_skill_at(&builtin, &custom.path, "invoice-tax-check")
            .expect("get custom")
            .expect("custom exists");
        assert!(loaded.body.contains("minor-unit rounding"));
    }
}
