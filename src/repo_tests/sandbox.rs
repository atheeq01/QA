use super::{Plan, Verdict, adapter};
use crate::{run_progress::RunProgress, runtime};
use std::{
    env,
    io::Read,
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(crate) fn program(name: &str) -> Result<PathBuf, String> {
    if !matches!(
        name,
        "codex" | "python" | "node" | "dotnet" | "cargo" | "go"
    ) {
        return Err("Unsupported executable.".into());
    }
    for dir in
        env::split_paths(&env::var_os("PATH").unwrap_or_default()).filter(|p| p.is_absolute())
    {
        let exe = dir.join(format!("{name}.exe"));
        if exe.is_file() {
            return Ok(exe);
        }
        if name == "codex" {
            let vendor=dir.join("node_modules/@openai/codex/node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin/codex.exe");
            if vendor.is_file() {
                return Ok(vendor);
            }
        }
    }
    Err(format!("{name}.exe is unavailable on PATH."))
}

fn capture(mut stream: impl Read) -> Result<String, String> {
    let mut bytes = Vec::new();
    stream
        .by_ref()
        .take(1_048_577)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 1_048_576 {
        std::io::copy(&mut stream, &mut std::io::sink()).map_err(|e| e.to_string())?;
        return Err("Runner output exceeded 1 MiB.".into());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub(super) fn execute(plan: Plan, progress: &RunProgress) -> Result<(Verdict, String), String> {
    progress.check()?;
    let mut command = Command::new(program("codex")?);
    runtime::apply_sanitized_env(&mut command);
    runtime::hide_console(&mut command);
    for key in ["APPDATA", "LOCALAPPDATA", "ProgramFiles", "ProgramData"] {
        if let Some(value) = env::var_os(key) {
            command.env(key, value);
        }
    }
    let scratch = env::temp_dir().join(format!("forge-{}", crate::browser::next_browser_run_id()));
    std::fs::create_dir(&scratch).map_err(|e| e.to_string())?;
    let result = (|| {
        // The sandbox write root is the disposable directory. Change to the source
        // directory only inside the restricted child, after policy resolution.
        command
            .current_dir(&scratch)
            .args([
                "sandbox",
                "-c",
                "sandbox_mode=\"workspace-write\"",
                "-c",
                "sandbox_workspace_write.exclude_slash_tmp=true",
                "-c",
                "sandbox_workspace_write.exclude_tmpdir_env_var=true",
                "--",
            ])
            .arg(program("python")?)
            .args([
                "-I",
                "-c",
                "import subprocess,sys; sys.exit(subprocess.call(sys.argv[2:], cwd=sys.argv[1]))",
            ])
            .arg(&plan.cwd)
            .arg(program(&plan.program)?)
            .args(&plan.args)
            .env("TMP", &scratch)
            .env("TEMP", &scratch)
            .env("DOTNET_CLI_HOME", &scratch)
            .env("DOTNET_NOLOGO", "1")
            .env("DOTNET_GENERATE_ASPNET_CERTIFICATE", "false")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("NO_COLOR", "1")
            .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
            .env("DOTNET_CLI_UI_LANGUAGE", "en")
            .env("CARGO_TARGET_DIR", scratch.join("target"))
            .env("GOPROXY", "off")
            .env("GOCACHE", scratch.join("go"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(user) = env::var_os("USERPROFILE").map(PathBuf::from) {
            command
                .env("RUSTUP_HOME", user.join(".rustup"))
                .env("CARGO_HOME", user.join(".cargo"))
                .env("NUGET_PACKAGES", user.join(".nuget/packages"));
        }
        if plan.format == "dotnet" {
            command
                .arg(format!("-p:BaseOutputPath={}/bin/", scratch.display()))
                .arg(format!(
                    "-p:IntermediateOutputPath={}/obj/",
                    scratch.display()
                ));
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("Sandbox startup failed: {e}"))?;
        let pid = child.id();
        let identity = runtime::process_start_identity(pid);
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let out = thread::spawn(move || capture(stdout));
        let err = thread::spawn(move || capture(stderr));
        let deadline = Instant::now()
            + progress
                .remaining()
                .unwrap_or_else(crate::dynamic_runner::runtime_limit);
        let exit = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.code().unwrap_or(-1),
                Ok(None) if progress.check().is_ok() && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(50))
                }
                _ => {
                    let clean = runtime::terminate_owned_tree(&mut child, pid, identity);
                    return Err(format!(
                        "Sandbox stopped or reached deadline. Cleanup confirmed: {clean}."
                    ));
                }
            }
        };
        let stdout = out.join().map_err(|_| "stdout capture failed")??;
        let stderr = err.join().map_err(|_| "stderr capture failed")??;
        if stderr.contains("No module named pytest") {
            return Err("pytest is unavailable in the selected Python environment.".into());
        }
        if stderr.contains("Access is denied") || stdout.contains("UnauthorizedAccessException") {
            return Err("The sandbox denied a filesystem operation during the test run.".into());
        }
        if stderr.contains("sandbox failed") || stderr.contains("error: unexpected argument") {
            return Err("Windows sandbox could not launch this runner.".into());
        }
        if plan.format == "mcp" {
            if exit == 0 && stdout.trim() == "MCP_MISSING" {
                return Ok((
                    Verdict::Failed,
                    "The requested tool was absent from the completed tools/list response.".into(),
                ));
            }
            if exit == 0 && stdout.trim() == "MCP_INCOMPLETE" {
                return Err(
                    "Tool discovery exceeded eight pages. Advertisement remains unverified.".into(),
                );
            }
            if exit == 0
                && let Some(count) = stdout
                    .trim()
                    .strip_prefix("MCP_TOOLS ")
                    .and_then(|s| s.parse::<usize>().ok())
            {
                return Ok((
                    Verdict::Passed,
                    format!("Initialized stdio server and validated {count} tool definitions."),
                ));
            }
            if stdout.contains("MCP_INVALID") {
                return Ok((
                    Verdict::Failed,
                    "Invalid MCP initialize or tools/list response.".into(),
                ));
            }
            return Err("MCP probe could not start the configured server.".into());
        }
        let (status, summary) = adapter::verdict(&plan.format, &stdout, &stderr, exit);
        Ok((status, format!("{} · exit {exit} · {summary}", plan.format)))
    })();
    std::fs::remove_dir_all(&scratch).map_err(|e| format!("Sandbox cleanup failed: {e}"))?;
    result
}
