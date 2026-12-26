use std::collections::HashSet;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

const ALLOWED_SUBDIRS: [&str; 3] = ["bin", "resources", "runtimes"];
const BLOCKED_DIR_NAMES: [&str; 8] = [
    ".git",
    ".idea",
    ".vs",
    "data",
    "logs",
    "node_modules",
    "obj",
    "target",
];

#[derive(Clone, Copy)]
struct Limits {
    max_depth: usize,
    max_files: usize,
    max_dir_entries: usize,
    max_file_bytes: u64,
    max_total_bytes: u64,
}

impl Limits {
    const DEFAULT: Self = Self {
        max_depth: 8,
        max_files: 512,
        max_dir_entries: 4096,
        max_file_bytes: 128 * 1024 * 1024,
        max_total_bytes: 256 * 1024 * 1024,
    };
}

struct StageState {
    limits: Limits,
    files_copied: usize,
    dir_entries_seen: usize,
    total_bytes: u64,
    created_dirs: HashSet<PathBuf>,
}

impl StageState {
    fn new(limits: Limits) -> Self {
        Self {
            limits,
            files_copied: 0,
            dir_entries_seen: 0,
            total_bytes: 0,
            created_dirs: HashSet::new(),
        }
    }
}

/// Stages an approved standalone Tauri executable and its packaged dependencies into a new `dest`
/// directory, preserving relative paths and failing closed on links, reparse points, or bounds.
pub(super) fn stage(exe: &Path, dest: &Path) -> Result<PathBuf, String> {
    stage_with_limits(exe, dest, Limits::DEFAULT)
}

fn stage_with_limits(exe: &Path, dest: &Path, limits: Limits) -> Result<PathBuf, String> {
    let exe_name = exe
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Desktop executable path must include a valid file name.".to_string())?;
    validate_component(exe_name)?;
    if !has_suffix_ci(exe_name, ".exe") {
        return Err(format!(
            "Desktop target '{exe_name}' must be a .exe executable."
        ));
    }

    let src_dir = exe
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| "Desktop executable path must have a parent directory.".to_string())?;

    let src_meta = fs::symlink_metadata(src_dir)
        .map_err(|e| format!("Unable to inspect desktop source directory: {e}"))?;
    if is_reparse_point(&src_meta) || !src_meta.file_type().is_dir() {
        return Err("Desktop source directory must be a real directory without links.".into());
    }

    let exe_meta = fs::symlink_metadata(exe)
        .map_err(|e| format!("Unable to inspect desktop executable: {e}"))?;
    if is_reparse_point(&exe_meta) || !exe_meta.file_type().is_file() {
        return Err("Desktop executable must be a regular file without links.".into());
    }
    if exe_meta.len() > limits.max_file_bytes {
        return Err(format!(
            "Desktop executable exceeds max file size ({} bytes).",
            limits.max_file_bytes
        ));
    }

    validate_new_dest(src_dir, dest)?;
    fs::create_dir(dest).map_err(|e| format!("Unable to create staging directory: {e}"))?;

    let mut state = StageState::new(limits);
    state.created_dirs.insert(dest.to_path_buf());

    let result = (|| {
        walk_dir(src_dir, dest, Path::new(""), 0, &mut state)?;
        let staged_exe = dest.join(exe_name);
        let staged_meta = fs::symlink_metadata(&staged_exe)
            .map_err(|_| "Staged desktop executable is missing after copy.".to_string())?;
        if is_reparse_point(&staged_meta) || !staged_meta.file_type().is_file() {
            return Err("Staged desktop executable failed validation.".into());
        }
        Ok(staged_exe)
    })();

    if result.is_err() {
        let _ = fs::remove_dir_all(dest);
    }
    result
}

fn validate_new_dest(src_dir: &Path, dest: &Path) -> Result<(), String> {
    if dest.as_os_str().is_empty() {
        return Err("Staging destination path must not be empty.".into());
    }
    if fs::symlink_metadata(dest).is_ok() {
        return Err("Staging destination already exists; refusing to overwrite.".into());
    }
    let dest_parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| "Staging destination must have an existing parent directory.".to_string())?;
    let parent_meta = fs::symlink_metadata(dest_parent)
        .map_err(|e| format!("Unable to inspect staging parent directory: {e}"))?;
    if is_reparse_point(&parent_meta) || !parent_meta.file_type().is_dir() {
        return Err("Staging parent must be a real directory without links.".into());
    }

    let src_canon = fs::canonicalize(src_dir)
        .map_err(|e| format!("Unable to resolve desktop source directory: {e}"))?;
    let parent_canon = fs::canonicalize(dest_parent)
        .map_err(|e| format!("Unable to resolve staging parent directory: {e}"))?;
    if parent_canon.starts_with(&src_canon) {
        return Err("Staging destination must be outside the source directory.".into());
    }
    Ok(())
}

fn walk_dir(
    src_root: &Path,
    dest_root: &Path,
    rel_dir: &Path,
    depth: usize,
    state: &mut StageState,
) -> Result<(), String> {
    if depth > state.limits.max_depth {
        return Err(format!(
            "Package directory depth exceeded limit ({}).",
            state.limits.max_depth
        ));
    }

    let current_src = if rel_dir.as_os_str().is_empty() {
        src_root.to_path_buf()
    } else {
        src_root.join(rel_dir)
    };

    let entries =
        fs::read_dir(&current_src).map_err(|e| format!("Unable to read package directory: {e}"))?;

    for entry_res in entries {
        state.dir_entries_seen += 1;
        if state.dir_entries_seen > state.limits.max_dir_entries {
            return Err(format!(
                "Package directory entry count exceeded limit ({}).",
                state.limits.max_dir_entries
            ));
        }

        let entry = entry_res.map_err(|e| format!("Unable to read directory entry: {e}"))?;
        let name_os = entry.file_name();
        let name = name_os
            .to_str()
            .ok_or_else(|| "Package contains a non-UTF-8 file name.".to_string())?;
        validate_component(name)?;

        let entry_path = entry.path();
        let meta = fs::symlink_metadata(&entry_path)
            .map_err(|e| format!("Unable to inspect package entry '{name}': {e}"))?;
        if is_reparse_point(&meta) {
            return Err(format!(
                "Refusing link or reparse point in package: '{name}'."
            ));
        }

        let rel_path = if rel_dir.as_os_str().is_empty() {
            PathBuf::from(name)
        } else {
            rel_dir.join(name)
        };

        let file_type = meta.file_type();
        if file_type.is_dir() {
            let should_descend = if depth == 0 {
                is_allowed_root_subdir(name)
            } else {
                !is_blocked_dir_name(name)
            };
            if should_descend {
                walk_dir(src_root, dest_root, &rel_path, depth + 1, state)?;
            }
        } else if file_type.is_file() {
            if is_allowed_package_file(name) {
                copy_new_file(&entry_path, dest_root, &rel_path, &meta, state)?;
            }
        } else {
            return Err(format!("Unsupported file type in package: '{name}'."));
        }
    }

    Ok(())
}

fn copy_new_file(
    src_path: &Path,
    dest_root: &Path,
    rel_path: &Path,
    meta: &fs::Metadata,
    state: &mut StageState,
) -> Result<(), String> {
    if state.files_copied >= state.limits.max_files {
        return Err(format!(
            "Package file count exceeded limit ({}).",
            state.limits.max_files
        ));
    }
    if meta.len() > state.limits.max_file_bytes {
        return Err(format!(
            "Package file '{}' exceeds max file size ({} bytes).",
            rel_path.display(),
            state.limits.max_file_bytes
        ));
    }
    if state.total_bytes.saturating_add(meta.len()) > state.limits.max_total_bytes {
        return Err(format!(
            "Package total size exceeded limit ({} bytes).",
            state.limits.max_total_bytes
        ));
    }

    let dst_path = dest_root.join(rel_path);
    if let Some(dst_parent) = dst_path.parent() {
        ensure_new_dir_chain(dest_root, dst_parent, &mut state.created_dirs)?;
    }

    let src_file = fs::File::open(src_path)
        .map_err(|e| format!("Unable to open package file '{}': {e}", rel_path.display()))?;
    let mut dst_file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&dst_path)
        .map_err(|e| format!("Unable to create staged file '{}': {e}", rel_path.display()))?;

    let max_read = state.limits.max_file_bytes.saturating_add(1);
    let copied = io::copy(&mut src_file.take(max_read), &mut dst_file)
        .map_err(|e| format!("Unable to copy package file '{}': {e}", rel_path.display()))?;
    if copied > state.limits.max_file_bytes {
        return Err(format!(
            "Package file '{}' grew beyond max file size ({} bytes).",
            rel_path.display(),
            state.limits.max_file_bytes
        ));
    }

    state.files_copied += 1;
    state.total_bytes = state
        .total_bytes
        .checked_add(copied)
        .ok_or_else(|| "Package total size overflow.".to_string())?;
    if state.total_bytes > state.limits.max_total_bytes {
        return Err(format!(
            "Package total size exceeded limit ({} bytes).",
            state.limits.max_total_bytes
        ));
    }

    Ok(())
}

fn ensure_new_dir_chain(
    dest_root: &Path,
    target_dir: &Path,
    created_dirs: &mut HashSet<PathBuf>,
) -> Result<(), String> {
    if created_dirs.contains(target_dir) {
        return Ok(());
    }
    let rel = target_dir
        .strip_prefix(dest_root)
        .map_err(|_| "Staged directory escaped destination root.".to_string())?;
    let mut current = dest_root.to_path_buf();
    for component in rel.components() {
        match component {
            Component::Normal(part) => {
                current.push(part);
                if !created_dirs.contains(&current) {
                    fs::create_dir(&current).map_err(|e| {
                        format!(
                            "Unable to create staged directory '{}': {e}",
                            current.display()
                        )
                    })?;
                    created_dirs.insert(current.clone());
                }
            }
            _ => return Err("Invalid path component in staged directory.".into()),
        }
    }
    Ok(())
}

fn validate_component(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        return Err(format!("Unsafe path component in package: '{name}'."));
    }
    Ok(())
}

fn is_allowed_root_subdir(name: &str) -> bool {
    ALLOWED_SUBDIRS
        .iter()
        .any(|allowed| name.eq_ignore_ascii_case(allowed))
}

fn is_blocked_dir_name(name: &str) -> bool {
    BLOCKED_DIR_NAMES
        .iter()
        .any(|blocked| name.eq_ignore_ascii_case(blocked))
}

fn is_allowed_package_file(name: &str) -> bool {
    has_suffix_ci(name, ".exe")
        || has_suffix_ci(name, ".dll")
        || has_suffix_ci(name, ".runtimeconfig.json")
        || has_suffix_ci(name, ".deps.json")
}

fn has_suffix_ci(name: &str, suffix: &str) -> bool {
    name.len() > suffix.len()
        && name.as_bytes()[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
}

fn is_reparse_point(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(1);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "qa-forge-desktop-package-{label}-{}-{id}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create temp test dir");
            Self { path: dir }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn write_bytes(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(path, bytes).expect("write test fixture file");
    }

    #[test]
    fn stages_allowed_dependencies_and_excludes_sensitive_or_build_files() {
        let root = TempDir::new("happy");
        let src = root.path().join("release");
        let dest = root.path().join("staged");

        let exe = src.join("studio-app.exe");
        write_bytes(&exe, b"exe-bytes");
        write_bytes(&src.join("sidecar.exe"), b"sidecar-exe");
        write_bytes(&src.join("WebView2Loader.dll"), b"wv2-dll");
        write_bytes(&src.join("sidecar.runtimeconfig.json"), b"{\"runtime\":1}");
        write_bytes(&src.join("sidecar.deps.json"), b"{\"deps\":1}");
        write_bytes(&src.join("bin/worker.dll"), b"bin-dll");
        write_bytes(&src.join("resources/helper.exe"), b"res-exe");
        write_bytes(
            &src.join("runtimes/win-x64/native/native.dll"),
            b"runtime-dll",
        );

        // Excluded sibling files and subtrees
        write_bytes(&src.join(".qa-forge.json"), b"{}");
        write_bytes(&src.join("appsettings.json"), b"{}");
        write_bytes(&src.join("app.db"), b"sqlite");
        write_bytes(&src.join("app.log"), b"log");
        write_bytes(&src.join(".env"), b"API_KEY=secret");
        write_bytes(&src.join("secret.key"), b"private");
        write_bytes(&src.join("target/debug/ignored.exe"), b"ignored");
        write_bytes(&src.join("node_modules/pkg/ignored.dll"), b"ignored");
        write_bytes(&src.join("logs/run.log"), b"ignored");
        write_bytes(&src.join("bin/config.json"), b"ignored");
        write_bytes(&src.join("resources/.env"), b"ignored");
        write_bytes(&src.join("runtimes/win-x64/native/notes.txt"), b"ignored");

        let staged_exe = stage(&exe, &dest).expect("stage should succeed");
        assert_eq!(staged_exe, dest.join("studio-app.exe"));
        assert_eq!(fs::read(&staged_exe).unwrap(), b"exe-bytes");
        assert_eq!(fs::read(dest.join("sidecar.exe")).unwrap(), b"sidecar-exe");
        assert_eq!(
            fs::read(dest.join("WebView2Loader.dll")).unwrap(),
            b"wv2-dll"
        );
        assert_eq!(
            fs::read(dest.join("sidecar.runtimeconfig.json")).unwrap(),
            b"{\"runtime\":1}"
        );
        assert_eq!(
            fs::read(dest.join("sidecar.deps.json")).unwrap(),
            b"{\"deps\":1}"
        );
        assert_eq!(fs::read(dest.join("bin/worker.dll")).unwrap(), b"bin-dll");
        assert_eq!(
            fs::read(dest.join("resources/helper.exe")).unwrap(),
            b"res-exe"
        );
        assert_eq!(
            fs::read(dest.join("runtimes/win-x64/native/native.dll")).unwrap(),
            b"runtime-dll"
        );

        assert!(!dest.join(".qa-forge.json").exists());
        assert!(!dest.join("appsettings.json").exists());
        assert!(!dest.join("app.db").exists());
        assert!(!dest.join("app.log").exists());
        assert!(!dest.join(".env").exists());
        assert!(!dest.join("secret.key").exists());
        assert!(!dest.join("target").exists());
        assert!(!dest.join("node_modules").exists());
        assert!(!dest.join("logs").exists());
        assert!(!dest.join("bin/config.json").exists());
        assert!(!dest.join("resources/.env").exists());
        assert!(!dest.join("runtimes/win-x64/native/notes.txt").exists());
    }

    #[test]
    fn fails_closed_when_dest_already_exists_or_is_inside_src() {
        let root = TempDir::new("dest-exists");
        let src = root.path().join("release");
        let exe = src.join("app.exe");
        write_bytes(&exe, b"exe");

        let existing_dir = root.path().join("existing");
        fs::create_dir_all(&existing_dir).unwrap();
        assert!(stage(&exe, &existing_dir).is_err());

        let existing_file = root.path().join("existing_file");
        write_bytes(&existing_file, b"keep");
        assert!(stage(&exe, &existing_file).is_err());
        assert_eq!(fs::read(&existing_file).unwrap(), b"keep");

        let inside_src = src.join("staged");
        assert!(stage(&exe, &inside_src).is_err());
    }

    #[test]
    fn fails_closed_on_bounds_and_cleans_up_dest() {
        let root = TempDir::new("bounds");
        let src = root.path().join("release");
        let exe = src.join("app.exe");
        write_bytes(&exe, b"12345");
        write_bytes(&src.join("extra.dll"), b"123456");

        let dest_size = root.path().join("dest-size");
        let tight_total = Limits {
            max_total_bytes: 8,
            ..Limits::DEFAULT
        };
        assert!(stage_with_limits(&exe, &dest_size, tight_total).is_err());
        assert!(!dest_size.exists());

        let dest_count = root.path().join("dest-count");
        let tight_count = Limits {
            max_files: 1,
            ..Limits::DEFAULT
        };
        assert!(stage_with_limits(&exe, &dest_count, tight_count).is_err());
        assert!(!dest_count.exists());

        write_bytes(&src.join("bin/a/b/deep.dll"), b"deep");
        let dest_depth = root.path().join("dest-depth");
        let tight_depth = Limits {
            max_depth: 2,
            ..Limits::DEFAULT
        };
        assert!(stage_with_limits(&exe, &dest_depth, tight_depth).is_err());
        assert!(!dest_depth.exists());
    }

    #[cfg(windows)]
    #[test]
    fn fails_closed_on_reparse_point() {
        let root = TempDir::new("reparse");
        let src = root.path().join("release");
        let target = root.path().join("outside");
        let exe = src.join("app.exe");
        write_bytes(&exe, b"exe");
        write_bytes(&target.join("evil.dll"), b"evil");

        let junction = src.join("bin");
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction.to_string_lossy(),
                &target.to_string_lossy(),
            ])
            .status()
            .expect("invoke mklink /J");
        assert!(status.success(), "mklink /J should create a junction");

        let dest = root.path().join("dest");
        let err = stage(&exe, &dest).expect_err("junction must be rejected");
        assert!(err.contains("reparse") || err.contains("link"));
        assert!(!dest.exists());
    }
}
