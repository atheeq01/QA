use crate::gitops::registry::{ApprovedGitTarget, git_path};
use crate::gitops::types::{
    DiffChangeKind, DiffFileChange, DiffInventory, GITOPS_SCHEMA_VERSION, GitOid, RevisionSpec,
    UnavailableReason, UnavailableReport,
};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Execution bounds for disposable read-only Git operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloneBounds {
    pub timeout: Duration,
    pub max_repo_bytes: u64,
    pub max_diff_files: usize,
    pub max_output_bytes: usize,
    pub depth: Option<u32>,
}

impl Default for CloneBounds {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            max_repo_bytes: 64 * 1024 * 1024, // 64 MiB
            max_diff_files: 1_000,
            max_output_bytes: 2 * 1024 * 1024, // 2 MiB
            depth: Some(1),
        }
    }
}

/// RAII guard for a disposable temporary clone directory.
#[derive(Debug)]
pub struct DisposableCloneDir {
    path: PathBuf,
    cleaned: bool,
}

impl DisposableCloneDir {
    /// Creates a unique owned directory under `base_parent` (or system temp dir if `None`).
    pub fn create(base_parent: Option<&Path>) -> std::io::Result<Self> {
        let parent = base_parent
            .map(Path::to_path_buf)
            .unwrap_or_else(std::env::temp_dir);
        fs::create_dir_all(&parent)?;
        let parent = fs::canonicalize(parent)?;
        let seq = TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("qa_forge_gitops_{}_{}", std::process::id(), seq));
        fs::create_dir(&path)?;
        Ok(Self {
            path,
            cleaned: false,
        })
    }

    /// Returns the path to the disposable directory.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Explicitly removes the disposable directory and returns any I/O error.
    pub fn cleanup(mut self) -> std::io::Result<()> {
        self.cleaned = true;
        if self.path.exists() {
            remove_dir_all_force(&self.path)?;
        }
        Ok(())
    }
}

impl Drop for DisposableCloneDir {
    fn drop(&mut self) {
        if !self.cleaned && self.path.exists() {
            let _ = remove_dir_all_force(&self.path);
        }
    }
}

pub(crate) fn import_public_checkout(
    source: &str,
    parent: &Path,
) -> Result<crate::workspace::Workspace, String> {
    let workspace = DisposableCloneDir::create(Some(parent)).map_err(|e| e.to_string())?;
    let name = source
        .rsplit('/')
        .next()
        .unwrap_or("repo")
        .trim_end_matches(".git");
    let path = workspace.path().join(format!("repository-{name}"));
    let bounds = CloneBounds {
        timeout: Duration::from_secs(60),
        depth: Some(20),
        ..CloneBounds::default()
    };
    clone_into(source, "https", &path, bounds, "studio-import").map_err(|e| e.to_string())?;
    let args = [
        "-c",
        "core.hooksPath=NUL",
        "-c",
        "submodule.recurse=false",
        "-c",
        "core.symlinks=false",
        "-c",
        "core.protectNTFS=true",
        "checkout",
        "--detach",
        "HEAD",
    ]
    .map(str::to_owned);
    let output = run_git_bounded(
        &args,
        Some(&path),
        "https",
        bounds.timeout,
        bounds.max_output_bytes,
        "studio-import",
        Some((&path, bounds.max_repo_bytes)),
    )
    .map_err(|e| e.to_string())?;
    if output.exit_code != Some(0) {
        return Err("The imported repository could not be checked out.".into());
    }
    if dir_size_bytes(&path).map_err(|e| e.to_string())? > bounds.max_repo_bytes {
        return Err("The imported working tree exceeds the size limit.".into());
    }
    let registered = crate::workspace::register(&path)?;
    let mut workspace = workspace;
    workspace.cleaned = true;
    Ok(registered)
}

fn clone_into(
    source: &str,
    protocol: &str,
    repo_dir: &Path,
    bounds: CloneBounds,
    target_id: &str,
) -> Result<(), UnavailableReport> {
    let mut clone_args: Vec<String> = vec![
        "-c".into(),
        "core.hooksPath=NUL".into(),
        "-c".into(),
        "credential.helper=".into(),
        "-c".into(),
        "submodule.recurse=false".into(),
        "-c".into(),
        "protocol.ext.allow=never".into(),
        "-c".into(),
        "http.followRedirects=false".into(),
        "-c".into(),
        "core.autocrlf=false".into(),
        "clone".into(),
        "--no-checkout".into(),
        "--no-hardlinks".into(),
        "--no-tags".into(),
    ];
    if let Some(depth) = bounds.depth
        && depth > 0
    {
        clone_args.push(format!("--depth={depth}"));
    }
    clone_args.push("--".into());
    clone_args.push(source.to_owned());
    clone_args.push(git_path(repo_dir));

    let clone_out = run_git_bounded(
        &clone_args,
        None,
        protocol,
        bounds.timeout,
        bounds.max_output_bytes,
        target_id,
        Some((repo_dir, bounds.max_repo_bytes)),
    )?;

    if clone_out.exit_code != Some(0) {
        let stderr = String::from_utf8_lossy(&clone_out.stderr);
        let reason = classify_git_stderr(&stderr);
        return Err(UnavailableReport::new(
            target_id,
            reason,
            format_git_failure("clone", &stderr),
        )
        .with_exit_code(clone_out.exit_code));
    }

    let repo_bytes = dir_size_bytes(repo_dir).map_err(|err| {
        UnavailableReport::new(
            target_id,
            UnavailableReason::Unknown,
            format!("failed to measure cloned repository size: {err}"),
        )
    })?;
    if repo_bytes > bounds.max_repo_bytes {
        return Err(UnavailableReport::new(
            target_id,
            UnavailableReason::TooLarge,
            format!(
                "cloned repository size ({repo_bytes} bytes) exceeded cap ({} bytes)",
                bounds.max_repo_bytes
            ),
        )
        .with_observed_bytes(Some(repo_bytes)));
    }

    Ok(())
}

/// Performs a disposable, read-only, bounded `--no-checkout` clone of an approved target
/// and returns the exact commit/ref diff stat and affected-path inventory.
pub fn inspect_target_diff(
    target: &ApprovedGitTarget,
    base: Option<&RevisionSpec>,
    head: &RevisionSpec,
    bounds: CloneBounds,
    work_parent: Option<&Path>,
) -> Result<DiffInventory, UnavailableReport> {
    let target_id = target.id.as_str();
    let workspace = DisposableCloneDir::create(work_parent).map_err(|err| {
        UnavailableReport::new(
            target_id,
            UnavailableReason::Unknown,
            format!("failed to create disposable clone directory: {err}"),
        )
    })?;
    let repo_dir = workspace.path().join("repo");

    clone_into(
        &target.clone_source(),
        target.allowed_protocol(),
        &repo_dir,
        bounds,
        target_id,
    )?;

    // Detect empty repositories (unborn HEAD) before revision resolution.
    if has_no_commits(&repo_dir, target.allowed_protocol(), bounds, target_id)? {
        return Err(UnavailableReport::new(
            target_id,
            UnavailableReason::Empty,
            "repository has no commits (empty / unborn HEAD)",
        ));
    }

    let head_oid = resolve_commit_oid(
        &repo_dir,
        head,
        target.allowed_protocol(),
        bounds,
        target_id,
    )?;
    let base_oid = match base {
        Some(spec) => Some(resolve_commit_oid(
            &repo_dir,
            spec,
            target.allowed_protocol(),
            bounds,
            target_id,
        )?),
        None => None,
    };

    let name_status_bytes = run_diff_command(
        &repo_dir,
        base_oid.as_ref(),
        &head_oid,
        "--name-status",
        target.allowed_protocol(),
        bounds,
        target_id,
    )?;
    let numstat_bytes = run_diff_command(
        &repo_dir,
        base_oid.as_ref(),
        &head_oid,
        "--numstat",
        target.allowed_protocol(),
        bounds,
        target_id,
    )?;

    let inventory = build_diff_inventory(
        target_id,
        base_oid.as_ref().map(|o| o.as_str().to_string()),
        head_oid.as_str().to_string(),
        &name_status_bytes,
        &numstat_bytes,
        bounds.max_diff_files,
    )?;

    if let Err(err) = workspace.cleanup() {
        return Err(UnavailableReport::new(
            target_id,
            UnavailableReason::Unknown,
            format!("failed to clean up disposable clone directory: {err}"),
        ));
    }

    Ok(inventory)
}

fn has_no_commits(
    repo_dir: &Path,
    allowed_protocol: &str,
    bounds: CloneBounds,
    target_id: &str,
) -> Result<bool, UnavailableReport> {
    let args = vec!["rev-list".into(), "--all".into(), "--max-count=1".into()];
    let out = run_git_bounded(
        &args,
        Some(repo_dir),
        allowed_protocol,
        bounds.timeout,
        bounds.max_output_bytes,
        target_id,
        None,
    )?;
    if out.exit_code != Some(0) {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(UnavailableReport::new(
            target_id,
            classify_git_stderr(&stderr),
            format_git_failure("rev-list", &stderr),
        )
        .with_exit_code(out.exit_code));
    }
    Ok(out.stdout.iter().all(|b| b.is_ascii_whitespace()))
}

fn resolve_commit_oid(
    repo_dir: &Path,
    spec: &RevisionSpec,
    allowed_protocol: &str,
    bounds: CloneBounds,
    target_id: &str,
) -> Result<GitOid, UnavailableReport> {
    let rev_arg = format!("{}^{{commit}}", spec.as_str());
    let args = vec![
        "rev-parse".into(),
        "--verify".into(),
        "--end-of-options".into(),
        rev_arg,
    ];
    let out = run_git_bounded(
        &args,
        Some(repo_dir),
        allowed_protocol,
        bounds.timeout,
        bounds.max_output_bytes,
        target_id,
        None,
    )?;
    if out.exit_code != Some(0) {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let reason = classify_git_stderr(&stderr);
        return Err(UnavailableReport::new(
            target_id,
            reason,
            format_git_failure("rev-parse", &stderr),
        )
        .with_exit_code(out.exit_code));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    GitOid::parse(&stdout).map_err(|err| {
        UnavailableReport::new(
            target_id,
            UnavailableReason::Unknown,
            format!("git rev-parse returned invalid OID: {err}"),
        )
    })
}

fn run_diff_command(
    repo_dir: &Path,
    base_oid: Option<&GitOid>,
    head_oid: &GitOid,
    format_flag: &str,
    allowed_protocol: &str,
    bounds: CloneBounds,
    target_id: &str,
) -> Result<Vec<u8>, UnavailableReport> {
    let mut args = match base_oid {
        Some(base) => vec![
            "diff".into(),
            "--no-renames".into(),
            format_flag.into(),
            "-z".into(),
            base.as_str().to_string(),
            head_oid.as_str().to_string(),
            "--".into(),
        ],
        None => vec![
            "diff-tree".into(),
            "--root".into(),
            "--no-commit-id".into(),
            "--no-renames".into(),
            "-r".into(),
            format_flag.into(),
            "-z".into(),
            head_oid.as_str().to_string(),
            "--".into(),
        ],
    };
    // Ensure hooks/submodules stay disabled even during local inspection.
    args.splice(
        0..0,
        [
            "-c".to_string(),
            "core.hooksPath=NUL".to_string(),
            "-c".to_string(),
            "submodule.recurse=false".to_string(),
        ],
    );

    let out = run_git_bounded(
        &args,
        Some(repo_dir),
        allowed_protocol,
        bounds.timeout,
        bounds.max_output_bytes,
        target_id,
        None,
    )?;
    if out.exit_code != Some(0) {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(UnavailableReport::new(
            target_id,
            classify_git_stderr(&stderr),
            format_git_failure(format_flag, &stderr),
        )
        .with_exit_code(out.exit_code));
    }
    Ok(out.stdout)
}

fn build_diff_inventory(
    target_id: &str,
    base_oid: Option<String>,
    head_oid: String,
    name_status_raw: &[u8],
    numstat_raw: &[u8],
    max_diff_files: usize,
) -> Result<DiffInventory, UnavailableReport> {
    let mut stats_by_path: HashMap<String, (Option<u64>, Option<u64>, bool)> = HashMap::new();
    for token in numstat_raw.split(|&b| b == 0) {
        if token.is_empty() {
            continue;
        }
        let line = String::from_utf8_lossy(token);
        let mut parts = line.splitn(3, '\t');
        let (Some(add_s), Some(del_s), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let is_binary = add_s == "-" || del_s == "-";
        let additions = if is_binary {
            None
        } else {
            add_s.parse::<u64>().ok()
        };
        let deletions = if is_binary {
            None
        } else {
            del_s.parse::<u64>().ok()
        };
        stats_by_path.insert(path.to_string(), (additions, deletions, is_binary));
    }

    let tokens: Vec<String> = name_status_raw
        .split(|&b| b == 0)
        .filter(|t| !t.is_empty())
        .map(|t| String::from_utf8_lossy(t).into_owned())
        .collect();

    let mut files = Vec::new();
    let mut total_additions = 0u64;
    let mut total_deletions = 0u64;
    let mut total_files = 0usize;
    let mut truncated = false;

    let mut idx = 0usize;
    while idx + 1 < tokens.len() {
        let code = &tokens[idx];
        let kind = parse_status_kind(code);
        let path = tokens[idx + 1].clone();
        idx += 2;

        total_files += 1;
        let (additions, deletions, is_binary) = stats_by_path
            .get(&path)
            .copied()
            .unwrap_or((None, None, false));
        total_additions = total_additions.saturating_add(additions.unwrap_or(0));
        total_deletions = total_deletions.saturating_add(deletions.unwrap_or(0));

        if files.len() < max_diff_files {
            files.push(DiffFileChange {
                path,
                old_path: None,
                status: kind,
                additions,
                deletions,
                is_binary,
            });
        } else {
            truncated = true;
        }
    }

    Ok(DiffInventory {
        schema_version: GITOPS_SCHEMA_VERSION,
        target_id: target_id.to_string(),
        base_oid,
        head_oid,
        total_files,
        total_additions,
        total_deletions,
        truncated,
        files,
    })
}

fn parse_status_kind(code: &str) -> DiffChangeKind {
    match code.chars().next() {
        Some('A') => DiffChangeKind::Added,
        Some('M') => DiffChangeKind::Modified,
        Some('D') => DiffChangeKind::Deleted,
        Some('R') => DiffChangeKind::Renamed,
        Some('C') => DiffChangeKind::Copied,
        Some('T') => DiffChangeKind::TypeChanged,
        _ => DiffChangeKind::Unknown,
    }
}

struct GitOutput {
    exit_code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn run_git_bounded(
    args: &[String],
    cwd: Option<&Path>,
    allowed_protocol: &str,
    timeout: Duration,
    max_output_bytes: usize,
    target_id: &str,
    clone_limit: Option<(&Path, u64)>,
) -> Result<GitOutput, UnavailableReport> {
    let mut cmd = Command::new("git");
    crate::runtime::apply_sanitized_env(&mut cmd);
    crate::runtime::hide_console(&mut cmd);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "NUL")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_SSH_COMMAND", "false")
        .env("GIT_ALLOW_PROTOCOL", allowed_protocol);

    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }

    let mut child = cmd.spawn().map_err(|err| {
        UnavailableReport::new(
            target_id,
            UnavailableReason::Unsupported,
            format!("failed to spawn git executable: {err}"),
        )
    })?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_handle = thread::spawn(move || read_bounded(stdout_pipe, max_output_bytes));
    let stderr_handle = thread::spawn(move || read_bounded(stderr_pipe, max_output_bytes));

    let deadline = Instant::now() + timeout;
    let mut exceeded_clone_size = None;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {
                if let Some((path, limit)) = clone_limit
                    && let Ok(bytes) = dir_size_bytes(path)
                    && bytes > limit
                {
                    exceeded_clone_size = Some(bytes);
                    kill_process_tree(&mut child);
                    break Err(());
                }
                if Instant::now() >= deadline {
                    kill_process_tree(&mut child);
                    break Err(());
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(err) => {
                kill_process_tree(&mut child);
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(UnavailableReport::new(
                    target_id,
                    UnavailableReason::Unknown,
                    format!("error waiting for git subprocess: {err}"),
                ));
            }
        }
    };

    let (stdout, stdout_exceeded) = stdout_handle.join().unwrap_or_else(|_| (Vec::new(), false));
    let (stderr, stderr_exceeded) = stderr_handle.join().unwrap_or_else(|_| (Vec::new(), false));

    if let Some(bytes) = exceeded_clone_size {
        return Err(UnavailableReport::new(
            target_id,
            UnavailableReason::TooLarge,
            "clone exceeded the workspace byte limit",
        )
        .with_observed_bytes(Some(bytes)));
    }
    let Ok(exit_status) = status else {
        return Err(UnavailableReport::new(
            target_id,
            UnavailableReason::TooLarge,
            format!(
                "git subprocess exceeded timeout of {} ms",
                timeout.as_millis()
            ),
        )
        .with_timed_out(true));
    };

    if stdout_exceeded || stderr_exceeded {
        return Err(UnavailableReport::new(
            target_id,
            UnavailableReason::TooLarge,
            format!("git subprocess output exceeded cap of {max_output_bytes} bytes"),
        )
        .with_exit_code(exit_status.code())
        .with_observed_bytes(Some((stdout.len() + stderr.len()) as u64)));
    }

    Ok(GitOutput {
        exit_code: exit_status.code(),
        stdout,
        stderr,
    })
}

fn read_bounded<R: Read>(pipe: Option<R>, max_bytes: usize) -> (Vec<u8>, bool) {
    let Some(mut reader) = pipe else {
        return (Vec::new(), false);
    };
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut exceeded = false;
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(buf.len());
                if remaining > 0 {
                    let take = remaining.min(n);
                    buf.extend_from_slice(&chunk[..take]);
                }
                if n > remaining {
                    exceeded = true;
                }
            }
            Err(_) => break,
        }
    }
    (buf, exceeded)
}

fn kill_process_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        let pid = child.id();
        let _ = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Classifies `git` stderr honestly into typed `UnavailableReason`, preserving `Unknown` when ambiguous.
pub(crate) fn classify_git_stderr(stderr: &str) -> UnavailableReason {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("empty repository") || lower.contains("you appear to have cloned an empty") {
        UnavailableReason::Empty
    } else if lower.contains("exceeds maximum allowed size")
        || lower.contains("too large")
        || lower.contains("pack-objects died")
    {
        UnavailableReason::TooLarge
    } else if lower.contains("repository not found")
        || lower.contains("repository '") && lower.contains("' not found")
        || lower.contains("does not appear to be a git repository")
        || lower.contains("could not read from remote repository") && lower.contains("not found")
        || lower.contains("not a valid object name")
        || lower.contains("unknown revision")
        || lower.contains("needed a single revision")
        || lower.contains("couldn't find remote ref")
        || lower.contains("does not exist")
    {
        UnavailableReason::NotFound
    } else if lower.contains("authentication failed")
        || lower.contains("could not read username")
        || lower.contains("terminal prompts disabled")
        || lower.contains("permission denied")
        || lower.contains("access denied")
        || lower.contains("returned error: 401")
        || lower.contains("returned error: 403")
    {
        UnavailableReason::DeniedOrPrivate
    } else if lower.contains("could not resolve host")
        || lower.contains("failed to connect")
        || lower.contains("connection timed out")
        || lower.contains("timed out")
        || lower.contains("could not resolve proxy")
        || lower.contains("ssl")
        || lower.contains("tls")
        || lower.contains("unable to access")
    {
        UnavailableReason::Network
    } else if lower.contains("protocol") && lower.contains("not supported")
        || lower.contains("disabled") && lower.contains("protocol")
    {
        UnavailableReason::Unsupported
    } else {
        UnavailableReason::Unknown
    }
}

fn format_git_failure(stage: &str, stderr: &str) -> String {
    let trimmed = stderr.trim();
    if trimmed.is_empty() {
        format!("git {stage} failed with no stderr output")
    } else {
        format!("git {stage} failed ({:?})", classify_git_stderr(trimmed))
    }
}

fn dir_size_bytes(path: &Path) -> std::io::Result<u64> {
    let mut total = 0u64;
    if !path.exists() {
        return Ok(0);
    }
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let meta = fs::symlink_metadata(entry.path())?;
        if meta.file_type().is_symlink() {
            continue;
        } else if meta.is_dir() {
            total = total.saturating_add(dir_size_bytes(&entry.path())?);
        } else {
            total = total.saturating_add(meta.len());
        }
    }
    Ok(total)
}

fn remove_dir_all_force(path: &Path) -> std::io::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    if fs::canonicalize(path)? != path {
        return Err(std::io::Error::other("refusing redirected clone cleanup"));
    }
    fs::remove_dir_all(path)
}
