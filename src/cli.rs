use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{
    agent, ai, backend_logs, browser, business_oracle, design, explorer, gitops, invoice, mcp,
    observability, performance, pilot_report, policy, probe, qa_checks, runtime, scenario,
    source_graph, stories, tauri, types, windows, worker,
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn execute_workspace(args: &[String]) -> Result<bool, String> {
    use crate::{qa_catalog as catalog, qa_reports as reports};
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let value = match args.as_slice() {
        ["report", workspace] | ["report", workspace, "--pdf"] => {
            let summary = if args.len() == 3 {
                reports::export_with_pdf(workspace)?
            } else {
                reports::export(workspace)?
            };
            serde_json::json!({"workspace":workspace,"directory":summary.directory,"verified":summary.verified,"approved":summary.approved})
        }
        ["replay-verdict", path] => {
            use std::io::Read;
            const MAX_REPORT_BYTES: u64 = 16 * 1024 * 1024;
            let file = fs::File::open(path).map_err(|e| format!("Opening QA evidence: {e}"))?;
            let mut bytes = Vec::new();
            file.take(MAX_REPORT_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("Reading QA evidence: {e}"))?;
            if bytes.len() as u64 > MAX_REPORT_BYTES {
                return Err("QA evidence exceeds the replay size limit.".into());
            }
            let report =
                serde_json::from_slice(&bytes).map_err(|e| format!("Parsing QA evidence: {e}"))?;
            let verdict = crate::qa_workflow::replay_universal_verdict(&report)?;
            print_json(&serde_json::json!({"verdict": verdict}))?;
            return Ok(verdict == crate::qa_workflow::evidence_bundle::ExecutionVerdict::Passed);
        }
        ["rules", workspace] => {
            serde_json::to_value(catalog::rules(workspace)?).map_err(|e| e.to_string())?
        }
        ["profile", workspace] => {
            serde_json::to_value(catalog::profile(workspace)?).map_err(|e| e.to_string())?
        }
        ["audit", workspace] => {
            serde_json::json!({"workspace":workspace,"verified_entries":catalog::check_audit(workspace)?})
        }
        ["test-plan", repository, revision, scope, fixture_hash] => {
            let draft =
                crate::test_plan::draft_registered(repository, revision, scope, fixture_hash)?;
            print_json(&draft)?;
            return Ok(true);
        }
        ["checkout-evaluate"] => {
            let report = crate::checkout::evaluate();
            print_json(&report)?;
            return Ok(report.baseline_wrong_outputs == 0
                && report.killed_mutants * 5 >= report.effective_denominator * 4);
        }
        ["checkout-serve", seconds] => {
            crate::checkout::serve(u64::from(parse_u32(seconds)?))?;
            return Ok(true);
        }
        ["checkout-verify"] => {
            let evidence = crate::checkout::live_verify()?;
            print_json(&evidence)?;
            return Ok(evidence.verdict == crate::rules::Verdict::Verified);
        }
        ["checkout-release"] => {
            let report = crate::checkout::controlled_release()?;
            print_json(&report)?;
            return Ok(report.verified);
        }
        ["checkout-repeat"] => {
            let report = crate::checkout::repeat();
            print_json(&report)?;
            return Ok(report.matches_threshold);
        }
        ["checkout-retrieval"] => {
            print_json(&crate::checkout::retrieval_benchmark())?;
            return Ok(true);
        }
        ["draft", workspace, rule, revision, owner, text] => serde_json::to_value(
            catalog::save_draft(workspace, rule, parse_u32(revision)?, text, owner)?,
        )
        .map_err(|e| e.to_string())?,
        ["approve", workspace, rule, revision] => {
            serde_json::to_value(catalog::approve(workspace, rule, parse_u32(revision)?)?)
                .map_err(|e| e.to_string())?
        }
        ["preview-profile", raw] => {
            serde_json::to_value(catalog::preview_profile(raw)?).map_err(|e| e.to_string())?
        }
        ["import-profile", raw] => {
            serde_json::to_value(catalog::install_profile(raw)?).map_err(|e| e.to_string())?
        }
        ["restore-profile", workspace, revision] => {
            serde_json::to_value(catalog::restore_profile(workspace, parse_u32(revision)?)?)
                .map_err(|e| e.to_string())?
        }
        ["trigger", workspace, id] => {
            let result = catalog::run_trigger(workspace, id)?;
            print_json(&result)?;
            return if result.status == "passed" {
                Ok(true)
            } else {
                Err(format!("Trigger ended {}", result.status))
            };
        }
        ["schedule", workspace, name, minutes] => {
            catalog::set_schedule(workspace, name, parse_u32(minutes)?)?;
            serde_json::json!({"workspace":workspace,"schedule":name})
        }
        ["tick", workspace, name] => {
            let result = catalog::tick_schedule(workspace, name)?;
            print_json(&result)?;
            return if result.as_ref().is_none_or(|r| r.status == "passed") {
                Ok(true)
            } else {
                Err("Scheduled check did not pass".into())
            };
        }
        _ => return Err("Unrecognized workspace operation. See --help.".into()),
    };
    print_json(&value)?;
    Ok(true)
}

fn parse_u32(raw: &str) -> Result<u32, String> {
    raw.parse()
        .map_err(|_| "expected a positive integer".into())
}

const USAGE: &str = "\
Usage:
  ui_automation summarize --input <INPUT_JSON> --output <OUTPUT_JSON>
  ui_automation mcp
  ui_automation mcp observability
  ui_automation mcp full|gitops|browser|desktop|qe|security|oracle|knowledge [--scope dev|qa|support]
  ui_automation mcp smoke [--input <INPUT_JSON>] --output <OUTPUT_JSON> [--timeout-ms <MS>]
  ui_automation gitops-func-diff [--repo <REPO>] [--base <REV>] [--head <REV>]
  ui_automation visual-diff --baseline <PNG> --current <PNG>
  ui_automation sec-probe --url <LOOPBACK_URL>
  ui_automation defects list|export
  ui_automation probe --project <PROJECT_DIR>
  ui_automation source-index
  ui_automation source-search <QUERY>
  ui_automation source-impact <RELATIVE_PATH>...
  ui_automation gitops <APPROVED_TARGET> [<BASE_REV> <HEAD_REV>]
  ui_automation story action|feature|project [--live|--context]
  ui_automation invoice <MODE>
  ui_automation qa-check D01|D02|D03
  ui_automation code-quality <APPROVED_TARGET>
  ui_automation inspect-folder <PATH>
  ui_automation workspace report <WORKSPACE> [--pdf]
  ui_automation workspace replay-verdict <mcp-evidence.json>
  ui_automation workspace rules|profile|audit <WORKSPACE>
  ui_automation workspace test-plan <REPOSITORY_ID> <REV> <SOURCE_PATH> <FIXTURE_SHA256>
  ui_automation workspace checkout-evaluate|checkout-verify|checkout-repeat|checkout-retrieval|checkout-release
  ui_automation workspace checkout-serve <SECONDS>
  ui_automation workspace draft <WORKSPACE> <RULE> <REVISION> <OWNER> <TEXT>
  ui_automation workspace approve <WORKSPACE> <RULE> <REVISION>
  ui_automation workspace preview-profile|import-profile <PROFILE_JSON>
  ui_automation workspace restore-profile <WORKSPACE> <REVISION>
  ui_automation workspace trigger <WORKSPACE> <OPERATION_ID>
  ui_automation workspace schedule <WORKSPACE> <SCHEDULE_ID> <MINUTES>
  ui_automation workspace tick <WORKSPACE> <SCHEDULE_ID>
  ui_automation performance
  ui_automation business-oracle
  ui_automation pilot-report
  ui_automation dev build [--profile web-dev] [--timeout-ms <MS>]
  ui_automation dev start [--profile web-dev] [--timeout-ms <MS>]
  ui_automation dev status [--run-id <RUN_ID>]
  ui_automation dev logs [--run-id <RUN_ID>] [--tail <LINES>]
  ui_automation dev stop [--run-id <RUN_ID>]
  ui_automation dev cancel [--run-id <RUN_ID>]
  ui_automation browser smoke [--timeout-ms <MS>]
  ui_automation browser inspect [--timeout-ms <MS>] [--find-testid <ID> | --find-role <ROLE> --find-name <NAME>]
  ui_automation design [--ai disabled|configured] [--dotenv <ENV_FILE>] [--output <OUTPUT_JSON>] [--timeout-ms <MS>]
  ui_automation run [--scenario <SCENARIO_JSON> | --builtin login-search] [--broken-mode <MODE>] [--output <OUTPUT_JSON>] [--report-md <REPORT_MD>]
  ui_automation explore [--profile web-nav] [--max-states <N>] [--max-actions <N>] [--max-depth <N>] [--timeout-ms <MS>] [--ai disabled|configured] [--dotenv <ENV_FILE>] [--output <OUTPUT_JSON>] [--report-md <REPORT_MD>]
  ui_automation incidents [--run-id <RUN_ID>]
  ui_automation windows contracts
  ui_automation windows smoke --target winforms|wpf [--config debug|release] [--timeout-ms <MS>]
  ui_automation windows run --target winforms|wpf [--config debug|release] [--broken-mode <MODE>] [--output <OUTPUT_JSON>] [--timeout-ms <MS>]
  ui_automation chat [--project <FOLDER> | --import <PUBLIC_HTTPS_URL>] [--report <FILE> ...] [--index-only]
                     [--provider opencode|opencode_go|agy_acp|codex_acp|gemini_acp|acp|openai|gemini|anthropic|nvidia] [--model <MODEL>] [--dotenv <ENV_FILE>]
                     [--message <PROMPT>] [--auto-approve-readonly]
  ui_automation backend-logs --path <LOG_FILE> [--framework auto|rust-tracing|fastapi|django|flask] [--request-id <ID>]
  ui_automation audit-verify --path <AUDIT_JSONL> --action <ACTION> --actor <ACTOR> --resource <ID> [--request-id <ID>]
  ui_automation --help";

struct CliArgs {
    input_path: PathBuf,
    output_path: PathBuf,
}

enum ParsedCommand {
    Help,
    Mcp,
    McpObservability,
    McpCustom {
        group: crate::mcp_tools::McpGroup,
        scope: crate::mcp_tools::McpScope,
    },
    McpSmoke(worker::SmokeOptions),
    GitOpsFuncDiff {
        repo: String,
        base: String,
        head: String,
    },
    VisualDiff {
        baseline: PathBuf,
        current: PathBuf,
    },
    SecProbe {
        url: String,
    },
    Defects(String),
    InspectFolder(PathBuf),
    Probe(PathBuf),
    SourceIndex,
    SourceSearch(String),
    SourceImpact(Vec<String>),
    GitOps {
        target: String,
        base: Option<gitops::RevisionSpec>,
        head: gitops::RevisionSpec,
    },
    Story(stories::StoryScope, stories::StoryRunMode),
    StoryContext(stories::StoryScope),
    Invoice(invoice::Mode),
    QaCheck(String),
    CodeQuality(String),
    Workspace(Vec<String>),
    Performance,
    BusinessOracle,
    PilotReport,
    Dev(runtime::DevCommand),
    BrowserSmoke(u64),
    BrowserInspect {
        timeout_ms: u64,
        find_query: Option<browser::dom::FindQuery>,
    },
    Design {
        timeout_ms: u64,
        ai_mode: ai::AiRunMode,
        dotenv_path: Option<PathBuf>,
        output_path: Option<PathBuf>,
    },
    Run {
        scenario_path: Option<PathBuf>,
        builtin_name: Option<String>,
        broken_mode: Option<String>,
        output_path: Option<PathBuf>,
        report_md_path: Option<PathBuf>,
    },
    Explore {
        profile: String,
        bounds: explorer::ExploreBounds,
        ai_mode: ai::AiRunMode,
        dotenv_path: Option<PathBuf>,
        output_path: Option<PathBuf>,
        report_md_path: Option<PathBuf>,
    },
    Incidents {
        run_id: Option<String>,
    },
    WindowsContracts,
    WindowsSmoke {
        target: windows::WinTargetKind,
        config: windows::WinBuildConfig,
        timeout_ms: u64,
    },
    WindowsRun {
        target: windows::WinTargetKind,
        config: windows::WinBuildConfig,
        broken_mode: Option<String>,
        output_path: Option<PathBuf>,
        timeout_ms: u64,
    },
    TauriRun {
        timeout_ms: u64,
    },
    TauriFaultCheck {
        scenario: tauri::TauriFaultScenario,
        timeout_ms: u64,
    },
    TauriPackageSmoke {
        timeout_ms: u64,
    },
    Chat {
        provider: Option<agent::provider::ProviderKind>,
        model: Option<String>,
        dotenv_path: Option<PathBuf>,
        message: Option<String>,
        auto_approve_readonly: bool,
        selection: agent::project_chat::Selection,
        index_only: bool,
    },
    BackendLogs {
        path: PathBuf,
        framework: Option<backend_logs::BackendFramework>,
        request_id: Option<String>,
    },
    AuditVerify {
        path: PathBuf,
        action: String,
        actor: String,
        resource_id: String,
        request_id: Option<String>,
    },
    Summarize(CliArgs),
}

struct FlagScanner<I: Iterator<Item = String>> {
    args: I,
}

impl<I: Iterator<Item = String>> FlagScanner<I> {
    fn new(args: I) -> Self {
        Self { args }
    }

    fn next(&mut self) -> Option<String> {
        self.args.next()
    }

    fn next_flag(&mut self) -> Option<String> {
        self.args.next()
    }

    fn value(&mut self, flag: &str, hint: &str) -> Result<String, String> {
        self.args
            .next()
            .ok_or_else(|| format!("{flag} requires {hint}\n{USAGE}"))
    }

    fn set_str_once(
        &mut self,
        slot: &mut Option<String>,
        flag: &str,
        hint: &str,
    ) -> Result<(), String> {
        let val = self.value(flag, hint)?;
        if slot.is_some() {
            return Err(format!("duplicate {flag} flag\n{USAGE}"));
        }
        *slot = Some(val);
        Ok(())
    }

    fn set_path_once(
        &mut self,
        slot: &mut Option<PathBuf>,
        flag: &str,
        hint: &str,
    ) -> Result<(), String> {
        let val = self.value(flag, hint)?;
        if slot.is_some() {
            return Err(format!("duplicate {flag} flag\n{USAGE}"));
        }
        *slot = Some(PathBuf::from(val));
        Ok(())
    }

    fn set_int_once<T: std::str::FromStr>(
        &mut self,
        slot: &mut Option<T>,
        flag: &str,
    ) -> Result<(), String> {
        let val = self.value(flag, "an integer")?;
        if slot.is_some() {
            return Err(format!("duplicate {flag} flag\n{USAGE}"));
        }
        let parsed = val
            .parse::<T>()
            .map_err(|_| format!("invalid {flag} integer\n{USAGE}"))?;
        *slot = Some(parsed);
        Ok(())
    }

    fn set_int<T: std::str::FromStr>(&mut self, slot: &mut T, flag: &str) -> Result<(), String> {
        let val = self.value(flag, "an integer")?;
        *slot = val
            .parse::<T>()
            .map_err(|_| format!("invalid {flag} integer\n{USAGE}"))?;
        Ok(())
    }

    fn parse_ai_mode(&mut self, slot: &mut Option<ai::AiRunMode>) -> Result<(), String> {
        let val = self.value("--ai", "'disabled' or 'configured'")?;
        if slot.is_some() {
            return Err(format!("duplicate --ai flag\n{USAGE}"));
        }
        *slot = Some(match val.as_str() {
            "disabled" => ai::AiRunMode::Disabled,
            "configured" => ai::AiRunMode::Configured,
            other => {
                return Err(format!(
                    "invalid --ai mode '{other}'; expected 'disabled' or 'configured'\n{USAGE}"
                ));
            }
        });
        Ok(())
    }
}

fn is_help(flag: &str) -> bool {
    flag == "--help" || flag == "-h"
}

fn unknown_arg(flag: &str) -> String {
    format!("unknown argument '{flag}'\n{USAGE}")
}

fn parse_args<I>(args: I) -> Result<ParsedCommand, String>
where
    I: Iterator<Item = String>,
{
    let mut scan = FlagScanner::new(args);
    let _program = scan.next();
    let Some(first) = scan.next() else {
        return Err(format!("missing subcommand\n{USAGE}"));
    };
    if is_help(&first) {
        return Ok(ParsedCommand::Help);
    }

    match first.as_str() {
        "mcp" => parse_mcp_args(scan),
        "inspect-folder" => {
            let path = scan
                .next()
                .ok_or("inspect-folder requires one folder path")?;
            if scan.next().is_some() {
                return Err("inspect-folder accepts one folder path".into());
            }
            Ok(ParsedCommand::InspectFolder(path.into()))
        }
        "gitops-func-diff" => {
            let (mut repo, mut base, mut head) = (
                "workspace".to_string(),
                "HEAD~1".to_string(),
                "HEAD".to_string(),
            );
            while let Some(flag) = scan.next_flag() {
                match flag.as_str() {
                    "--repo" => repo = scan.value("--repo", "a registered repository name")?,
                    "--base" => base = scan.value("--base", "a git rev")?,
                    "--head" => head = scan.value("--head", "a git rev")?,
                    other => return Err(unknown_arg(other)),
                }
            }
            Ok(ParsedCommand::GitOpsFuncDiff { repo, base, head })
        }
        "visual-diff" => {
            let (mut baseline, mut current) = (None, None);
            while let Some(flag) = scan.next_flag() {
                match flag.as_str() {
                    "--baseline" => {
                        scan.set_path_once(&mut baseline, "--baseline", "a PNG path")?
                    }
                    "--current" => scan.set_path_once(&mut current, "--current", "a PNG path")?,
                    other => return Err(unknown_arg(other)),
                }
            }
            Ok(ParsedCommand::VisualDiff {
                baseline: baseline.ok_or("visual-diff requires --baseline")?,
                current: current.ok_or("visual-diff requires --current")?,
            })
        }
        "sec-probe" => {
            let mut url = None;
            while let Some(flag) = scan.next_flag() {
                match flag.as_str() {
                    "--url" => scan.set_str_once(&mut url, "--url", "a loopback URL")?,
                    other => return Err(unknown_arg(other)),
                }
            }
            Ok(ParsedCommand::SecProbe {
                url: url.ok_or("sec-probe requires --url")?,
            })
        }
        "defects" => {
            let sub = scan.next().unwrap_or_else(|| "list".to_string());
            Ok(ParsedCommand::Defects(sub))
        }
        "probe" => parse_probe_args(scan),
        "dev" => parse_dev_args(scan),
        "browser" => parse_browser_args(scan),
        "design" => parse_design_args(scan),
        "run" => parse_run_args(scan),
        "explore" => parse_explore_args(scan),
        "incidents" => parse_incidents_args(scan),
        "windows" => parse_windows_args(scan),
        "tauri" => parse_tauri_args(scan),
        "chat" => parse_chat_args(scan),
        "backend-logs" => parse_backend_logs_args(scan),
        "audit-verify" => parse_audit_verify_args(scan),
        "source-search" => {
            let query = scan.next().ok_or("source-search requires a query")?;
            if scan.next().is_some() {
                return Err("source-search accepts one query".into());
            }
            Ok(ParsedCommand::SourceSearch(query))
        }
        "source-impact" => {
            let mut paths = Vec::new();
            while let Some(path) = scan.next() {
                if paths.len() == 100 {
                    return Err("too many changed paths".into());
                }
                paths.push(path);
            }
            Ok(ParsedCommand::SourceImpact(paths))
        }
        "gitops" => {
            let target = scan.next().ok_or("gitops requires an approved target ID")?;
            let (base, head) = match scan.next() {
                None => (None, gitops::RevisionSpec::parse("HEAD")?),
                Some(base) => {
                    let head = scan.next().ok_or("gitops requires both base and head")?;
                    (
                        Some(gitops::RevisionSpec::parse(&base)?),
                        gitops::RevisionSpec::parse(&head)?,
                    )
                }
            };
            if scan.next().is_some() {
                return Err("unexpected GitOps argument".into());
            }
            Ok(ParsedCommand::GitOps { target, base, head })
        }
        "story" => {
            let scope = match scan.next().as_deref() {
                Some("action") => stories::StoryScope::Action,
                Some("feature") => stories::StoryScope::Feature,
                Some("project") => stories::StoryScope::Project,
                _ => return Err("story requires action, feature or project".into()),
            };
            let mode = match scan.next().as_deref() {
                None => stories::StoryRunMode::OfflineDeterministic,
                Some("--live") if scan.next().is_none() => stories::StoryRunMode::LiveBrowser,
                Some("--context") if scan.next().is_none() => {
                    return Ok(ParsedCommand::StoryContext(scope));
                }
                _ => return Err("story accepts only --live or --context".into()),
            };
            Ok(ParsedCommand::Story(scope, mode))
        }
        "invoice" => {
            let mode = scan.next().ok_or("invoice requires a mode")?;
            if scan.next().is_some() {
                return Err("invoice accepts one mode".into());
            }
            let mode = serde_json::from_value(serde_json::Value::String(mode))
                .map_err(|_| "invalid invoice mode")?;
            Ok(ParsedCommand::Invoice(mode))
        }
        "qa-check" | "code-quality" => {
            let name = scan
                .next()
                .ok_or("a registered check or target is required")?;
            if scan.next().is_some() {
                return Err("expected one argument".into());
            }
            if first == "qa-check" {
                Ok(ParsedCommand::QaCheck(name))
            } else {
                Ok(ParsedCommand::CodeQuality(name))
            }
        }
        "workspace" => Ok(ParsedCommand::Workspace(
            std::iter::from_fn(|| scan.next()).take(8).collect(),
        )),
        "source-index" | "performance" | "business-oracle" | "pilot-report" => {
            match scan.next().as_deref() {
                None => Ok(match first.as_str() {
                    "source-index" => ParsedCommand::SourceIndex,
                    "performance" => ParsedCommand::Performance,
                    "business-oracle" => ParsedCommand::BusinessOracle,
                    _ => ParsedCommand::PilotReport,
                }),
                Some(f) if is_help(f) => Ok(ParsedCommand::Help),
                Some(_) => Err(format!("{first} accepts no arguments")),
            }
        }
        "summarize" => parse_summarize_args(scan),
        _ => Err(format!("unknown command '{first}'\n{USAGE}")),
    }
}

fn parse_mcp_args<I: Iterator<Item = String>>(
    mut scan: FlagScanner<I>,
) -> Result<ParsedCommand, String> {
    let Some(sub) = scan.next() else {
        return Ok(ParsedCommand::Mcp);
    };
    if is_help(&sub) {
        return Ok(ParsedCommand::Help);
    }
    match sub.as_str() {
        "observability" => match scan.next() {
            Some(extra) if is_help(&extra) => Ok(ParsedCommand::Help),
            Some(extra) => Err(format!(
                "unknown argument '{extra}' for mcp observability\n{USAGE}"
            )),
            None => Ok(ParsedCommand::McpObservability),
        },
        "smoke" => {
            let (mut input_path, mut output_path, mut timeout_ms) = (None, None, None);
            while let Some(flag) = scan.next_flag() {
                match flag.as_str() {
                    f if is_help(f) => return Ok(ParsedCommand::Help),
                    "--input" => scan.set_path_once(&mut input_path, "--input", "a path")?,
                    "--output" => scan.set_path_once(&mut output_path, "--output", "a path")?,
                    "--timeout-ms" => scan.set_int_once(&mut timeout_ms, "--timeout-ms")?,
                    other => return Err(unknown_arg(other)),
                }
            }
            let output_path =
                output_path.ok_or_else(|| format!("missing required --output flag\n{USAGE}"))?;
            Ok(ParsedCommand::McpSmoke(worker::SmokeOptions {
                input_path,
                output_path,
                timeout_ms: timeout_ms.unwrap_or(worker::DEFAULT_TIMEOUT_MS),
            }))
        }
        other => {
            let group = crate::mcp_tools::McpGroup::parse(other)?;
            let mut scope = crate::mcp_tools::McpScope::Dev;
            while let Some(flag) = scan.next_flag() {
                match flag.as_str() {
                    f if is_help(f) => return Ok(ParsedCommand::Help),
                    "--scope" => {
                        let raw = scan.value("--scope", "dev|qa|support")?;
                        scope = crate::mcp_tools::McpScope::parse(&raw)?;
                    }
                    bad => return Err(unknown_arg(bad)),
                }
            }
            Ok(ParsedCommand::McpCustom { group, scope })
        }
    }
}

fn parse_summarize_args<I: Iterator<Item = String>>(
    mut scan: FlagScanner<I>,
) -> Result<ParsedCommand, String> {
    let (mut input_path, mut output_path) = (None, None);
    while let Some(flag) = scan.next_flag() {
        match flag.as_str() {
            f if is_help(f) => return Ok(ParsedCommand::Help),
            "--input" => scan.set_path_once(&mut input_path, "--input", "a path")?,
            "--output" => scan.set_path_once(&mut output_path, "--output", "a path")?,
            other => return Err(unknown_arg(other)),
        }
    }
    let input_path = input_path.ok_or_else(|| format!("missing required --input flag\n{USAGE}"))?;
    let output_path =
        output_path.ok_or_else(|| format!("missing required --output flag\n{USAGE}"))?;
    Ok(ParsedCommand::Summarize(CliArgs {
        input_path,
        output_path,
    }))
}

fn parse_probe_args<I: Iterator<Item = String>>(
    mut scan: FlagScanner<I>,
) -> Result<ParsedCommand, String> {
    let mut project_path = None;
    while let Some(flag) = scan.next_flag() {
        match flag.as_str() {
            f if is_help(f) => return Ok(ParsedCommand::Help),
            "--project" => {
                scan.set_path_once(&mut project_path, "--project", "a directory path")?
            }
            other => return Err(unknown_arg(other)),
        }
    }
    let project_path =
        project_path.ok_or_else(|| format!("missing required --project flag\n{USAGE}"))?;
    Ok(ParsedCommand::Probe(project_path))
}

fn parse_dev_args<I: Iterator<Item = String>>(
    mut scan: FlagScanner<I>,
) -> Result<ParsedCommand, String> {
    let Some(sub) = scan.next() else {
        return Err(format!("missing dev subcommand\n{USAGE}"));
    };
    if is_help(&sub) {
        return Ok(ParsedCommand::Help);
    }

    match sub.as_str() {
        "build" | "start" => {
            let (mut profile, mut timeout_ms) = (None, None);
            while let Some(flag) = scan.next_flag() {
                match flag.as_str() {
                    f if is_help(f) => return Ok(ParsedCommand::Help),
                    "--profile" => scan.set_str_once(&mut profile, "--profile", "a value")?,
                    "--timeout-ms" => scan.set_int_once(&mut timeout_ms, "--timeout-ms")?,
                    other => return Err(unknown_arg(other)),
                }
            }
            let profile = profile.unwrap_or_else(|| runtime::APPROVED_PROFILE_ID.to_string());
            if sub == "build" {
                Ok(ParsedCommand::Dev(runtime::DevCommand::Build {
                    profile,
                    timeout_ms: timeout_ms.unwrap_or(runtime::DEFAULT_BUILD_TIMEOUT_MS),
                }))
            } else {
                Ok(ParsedCommand::Dev(runtime::DevCommand::Start {
                    profile,
                    timeout_ms: timeout_ms.unwrap_or(runtime::DEFAULT_START_TIMEOUT_MS),
                }))
            }
        }
        "status" | "stop" | "cancel" => {
            let mut run_id = None;
            while let Some(flag) = scan.next_flag() {
                match flag.as_str() {
                    f if is_help(f) => return Ok(ParsedCommand::Help),
                    "--run-id" => scan.set_str_once(&mut run_id, "--run-id", "a value")?,
                    other => return Err(unknown_arg(other)),
                }
            }
            Ok(ParsedCommand::Dev(match sub.as_str() {
                "status" => runtime::DevCommand::Status { run_id },
                "stop" => runtime::DevCommand::Stop { run_id },
                _ => runtime::DevCommand::Cancel { run_id },
            }))
        }
        "logs" => {
            let (mut run_id, mut tail) = (None, None);
            while let Some(flag) = scan.next_flag() {
                match flag.as_str() {
                    f if is_help(f) => return Ok(ParsedCommand::Help),
                    "--run-id" => scan.set_str_once(&mut run_id, "--run-id", "a value")?,
                    "--tail" => scan.set_int_once(&mut tail, "--tail")?,
                    other => return Err(unknown_arg(other)),
                }
            }
            Ok(ParsedCommand::Dev(runtime::DevCommand::Logs {
                run_id,
                tail: tail.unwrap_or(runtime::DEFAULT_LOG_TAIL_LINES),
            }))
        }
        other => Err(format!("unknown dev subcommand '{other}'\n{USAGE}")),
    }
}

fn parse_browser_args<I: Iterator<Item = String>>(
    mut scan: FlagScanner<I>,
) -> Result<ParsedCommand, String> {
    let Some(sub) = scan.next() else {
        return Err(format!("missing browser subcommand\n{USAGE}"));
    };
    if is_help(&sub) {
        return Ok(ParsedCommand::Help);
    }
    if sub != "smoke" && sub != "inspect" {
        return Err(format!("unknown browser subcommand '{sub}'\n{USAGE}"));
    }

    let (mut timeout_ms, mut find_testid, mut find_role, mut find_name) = (None, None, None, None);
    while let Some(flag) = scan.next_flag() {
        match flag.as_str() {
            f if is_help(f) => return Ok(ParsedCommand::Help),
            "--timeout-ms" => scan.set_int_once(&mut timeout_ms, "--timeout-ms")?,
            "--find-testid" if sub == "inspect" => {
                scan.set_str_once(&mut find_testid, "--find-testid", "a value")?
            }
            "--find-role" if sub == "inspect" => {
                scan.set_str_once(&mut find_role, "--find-role", "a value")?
            }
            "--find-name" if sub == "inspect" => {
                scan.set_str_once(&mut find_name, "--find-name", "a value")?
            }
            other => return Err(unknown_arg(other)),
        }
    }

    let resolved_timeout = timeout_ms.unwrap_or(browser::DEFAULT_BROWSER_TIMEOUT_MS);
    if sub == "smoke" {
        return Ok(ParsedCommand::BrowserSmoke(resolved_timeout));
    }

    let find_query = match (find_testid, find_role, find_name) {
        (Some(test_id), None, None) => Some(browser::dom::FindQuery::TestId { test_id }),
        (None, Some(role), Some(name)) => Some(browser::dom::FindQuery::RoleAndName { role, name }),
        (None, None, None) => None,
        _ => {
            return Err(format!(
                "use either --find-testid <ID> or both --find-role <ROLE> --find-name <NAME>\n{USAGE}"
            ));
        }
    };
    Ok(ParsedCommand::BrowserInspect {
        timeout_ms: resolved_timeout,
        find_query,
    })
}

fn parse_design_args<I: Iterator<Item = String>>(
    mut scan: FlagScanner<I>,
) -> Result<ParsedCommand, String> {
    let (mut timeout_ms, mut ai_mode, mut dotenv_path, mut output_path) = (None, None, None, None);
    while let Some(flag) = scan.next_flag() {
        match flag.as_str() {
            f if is_help(f) => return Ok(ParsedCommand::Help),
            "--timeout-ms" => scan.set_int_once(&mut timeout_ms, "--timeout-ms")?,
            "--ai" => scan.parse_ai_mode(&mut ai_mode)?,
            "--dotenv" => scan.set_path_once(&mut dotenv_path, "--dotenv", "a file path")?,
            "--output" => scan.set_path_once(&mut output_path, "--output", "a file path")?,
            other => return Err(unknown_arg(other)),
        }
    }
    let resolved_timeout = timeout_ms.unwrap_or(browser::DEFAULT_BROWSER_TIMEOUT_MS);
    browser::validate_browser_timeout_ms(resolved_timeout)?;
    Ok(ParsedCommand::Design {
        timeout_ms: resolved_timeout,
        ai_mode: ai_mode.unwrap_or(ai::AiRunMode::Configured),
        dotenv_path,
        output_path,
    })
}

fn parse_run_args<I: Iterator<Item = String>>(
    mut scan: FlagScanner<I>,
) -> Result<ParsedCommand, String> {
    let (mut scenario_path, mut builtin_name, mut broken_mode, mut output_path, mut report_md_path) =
        (None, None, None, None, None);
    while let Some(flag) = scan.next_flag() {
        match flag.as_str() {
            f if is_help(f) => return Ok(ParsedCommand::Help),
            "--scenario" => scan.set_path_once(&mut scenario_path, "--scenario", "a file path")?,
            "--builtin" => scan.set_str_once(&mut builtin_name, "--builtin", "a scenario name")?,
            "--broken-mode" => {
                scan.set_str_once(&mut broken_mode, "--broken-mode", "a mode name")?
            }
            "--output" => scan.set_path_once(&mut output_path, "--output", "a file path")?,
            "--report-md" => {
                scan.set_path_once(&mut report_md_path, "--report-md", "a file path")?
            }
            other => return Err(unknown_arg(other)),
        }
    }
    if scenario_path.is_some() && builtin_name.is_some() {
        return Err(format!(
            "specify either --scenario <FILE> or --builtin <NAME>, not both\n{USAGE}"
        ));
    }
    if scenario_path.is_none() && builtin_name.is_none() {
        builtin_name = Some("login-search".to_string());
    }
    Ok(ParsedCommand::Run {
        scenario_path,
        builtin_name,
        broken_mode,
        output_path,
        report_md_path,
    })
}

fn parse_explore_args<I: Iterator<Item = String>>(
    mut scan: FlagScanner<I>,
) -> Result<ParsedCommand, String> {
    let mut profile = None;
    let mut bounds = explorer::ExploreBounds::default();
    let (mut ai_mode, mut dotenv_path, mut output_path, mut report_md_path) =
        (None, None, None, None);
    while let Some(flag) = scan.next_flag() {
        match flag.as_str() {
            f if is_help(f) => return Ok(ParsedCommand::Help),
            "--profile" => scan.set_str_once(&mut profile, "--profile", "a value")?,
            "--max-states" => scan.set_int(&mut bounds.max_states, "--max-states")?,
            "--max-actions" => scan.set_int(&mut bounds.max_actions, "--max-actions")?,
            "--max-depth" => scan.set_int(&mut bounds.max_depth, "--max-depth")?,
            "--timeout-ms" => scan.set_int(&mut bounds.timeout_ms, "--timeout-ms")?,
            "--ai" => scan.parse_ai_mode(&mut ai_mode)?,
            "--dotenv" => scan.set_path_once(&mut dotenv_path, "--dotenv", "a file path")?,
            "--output" => scan.set_path_once(&mut output_path, "--output", "a file path")?,
            "--report-md" => {
                scan.set_path_once(&mut report_md_path, "--report-md", "a file path")?
            }
            other => return Err(unknown_arg(other)),
        }
    }
    let resolved_profile =
        profile.unwrap_or_else(|| explorer::APPROVED_EXPLORE_PROFILE_ID.to_string());
    explorer::validate_explore_bounds(&resolved_profile, &bounds)?;
    Ok(ParsedCommand::Explore {
        profile: resolved_profile,
        bounds,
        ai_mode: ai_mode.unwrap_or(ai::AiRunMode::Disabled),
        dotenv_path,
        output_path,
        report_md_path,
    })
}

fn parse_incidents_args<I: Iterator<Item = String>>(
    mut scan: FlagScanner<I>,
) -> Result<ParsedCommand, String> {
    let mut run_id = None;
    while let Some(flag) = scan.next_flag() {
        match flag.as_str() {
            f if is_help(f) => return Ok(ParsedCommand::Help),
            "--run-id" => scan.set_str_once(&mut run_id, "--run-id", "a value")?,
            other => return Err(unknown_arg(other)),
        }
    }
    Ok(ParsedCommand::Incidents { run_id })
}

fn parse_tauri_args<I: Iterator<Item = String>>(
    mut scan: FlagScanner<I>,
) -> Result<ParsedCommand, String> {
    let Some(sub) = scan.next() else {
        return Err(format!("missing tauri subcommand\n{USAGE}"));
    };
    let mut timeout_ms = 30_000u64;
    let mut scenario = None;
    while let Some(arg) = scan.next_flag() {
        if arg == "--timeout-ms" {
            let val = scan
                .next()
                .ok_or_else(|| format!("missing value for --timeout-ms\n{USAGE}"))?;
            timeout_ms = val
                .parse::<u64>()
                .map_err(|_| format!("invalid integer for --timeout-ms: '{val}'"))?;
        } else if arg == "--mode" && sub == "fault-check" {
            let val = scan
                .next()
                .ok_or_else(|| format!("missing value for --mode\n{USAGE}"))?;
            scenario = Some(match val.as_str() {
                "wrong_total" => tauri::TauriFaultScenario::WrongTotal,
                "malformed" => tauri::TauriFaultScenario::Malformed,
                "crash" => tauri::TauriFaultScenario::Crash,
                other => return Err(format!("unknown tauri fault-check mode '{other}'")),
            });
        } else {
            return Err(format!("unknown argument '{arg}' for tauri {sub}\n{USAGE}"));
        }
    }

    match sub.as_str() {
        "run" => Ok(ParsedCommand::TauriRun { timeout_ms }),
        "fault-check" => Ok(ParsedCommand::TauriFaultCheck {
            scenario: scenario.ok_or_else(|| "tauri fault-check requires --mode".to_string())?,
            timeout_ms,
        }),
        "package-smoke" => Ok(ParsedCommand::TauriPackageSmoke { timeout_ms }),
        _ => Err(format!("unknown tauri subcommand '{sub}'\n{USAGE}")),
    }
}

fn parse_windows_args<I: Iterator<Item = String>>(
    mut scan: FlagScanner<I>,
) -> Result<ParsedCommand, String> {
    let Some(sub) = scan.next() else {
        return Err(format!("missing windows subcommand\n{USAGE}"));
    };
    if is_help(&sub) {
        return Ok(ParsedCommand::Help);
    }
    if sub == "contracts" {
        if let Some(extra) = scan.next() {
            return Err(format!(
                "unknown argument '{extra}' for windows contracts\n{USAGE}"
            ));
        }
        return Ok(ParsedCommand::WindowsContracts);
    }
    if sub != "smoke" && sub != "run" {
        return Err(format!("unknown windows subcommand '{sub}'\n{USAGE}"));
    }

    let (mut target, mut config, mut broken_mode, mut output_path, mut timeout_ms) =
        (None, None, None, None, None);
    while let Some(flag) = scan.next_flag() {
        match flag.as_str() {
            f if is_help(f) => return Ok(ParsedCommand::Help),
            "--target" => {
                let val = scan.value("--target", "'winforms' or 'wpf'")?;
                target = Some(match val.as_str() {
                    "winforms" => windows::WinTargetKind::Winforms,
                    "wpf" => windows::WinTargetKind::Wpf,
                    other => {
                        return Err(format!(
                            "invalid --target '{other}'; expected 'winforms' or 'wpf'\n{USAGE}"
                        ));
                    }
                });
            }
            "--config" => {
                let val = scan.value("--config", "'debug' or 'release'")?;
                config = Some(match val.as_str() {
                    "debug" => windows::WinBuildConfig::Debug,
                    "release" => windows::WinBuildConfig::Release,
                    other => {
                        return Err(format!(
                            "invalid --config '{other}'; expected 'debug' or 'release'\n{USAGE}"
                        ));
                    }
                });
            }
            "--broken-mode" if sub == "run" => {
                broken_mode = Some(scan.value("--broken-mode", "a mode")?);
            }
            "--output" if sub == "run" => {
                output_path = Some(PathBuf::from(scan.value("--output", "a path")?));
            }
            "--timeout-ms" => {
                let val = scan.value("--timeout-ms", "an integer")?;
                timeout_ms = Some(
                    val.parse()
                        .map_err(|_| format!("invalid --timeout-ms integer\n{USAGE}"))?,
                );
            }
            other => return Err(unknown_arg(other)),
        }
    }

    let resolved_target = target.ok_or_else(|| format!("missing required --target\n{USAGE}"))?;
    let resolved_config = config.unwrap_or(windows::WinBuildConfig::Debug);
    let resolved_timeout = timeout_ms.unwrap_or(windows::DEFAULT_WINDOWS_TIMEOUT_MS);

    if sub == "smoke" {
        Ok(ParsedCommand::WindowsSmoke {
            target: resolved_target,
            config: resolved_config,
            timeout_ms: resolved_timeout,
        })
    } else {
        Ok(ParsedCommand::WindowsRun {
            target: resolved_target,
            config: resolved_config,
            broken_mode,
            output_path,
            timeout_ms: resolved_timeout,
        })
    }
}

fn parse_chat_args<I: Iterator<Item = String>>(
    mut scan: FlagScanner<I>,
) -> Result<ParsedCommand, String> {
    let (mut provider, mut model, mut dotenv_path, mut message) = (None, None, None, None);
    let mut auto_approve_readonly = false;
    let mut selection = agent::project_chat::Selection::default();
    let mut index_only = false;
    while let Some(flag) = scan.next_flag() {
        match flag.as_str() {
            f if is_help(f) => return Ok(ParsedCommand::Help),
            "--provider" => {
                let val = scan.value(
                    "--provider",
                    "opencode|opencode_go|agy_acp|codex_acp|gemini_acp|acp|openai|gemini|anthropic|nvidia",
                )?;
                if provider.is_some() {
                    return Err(format!("duplicate --provider flag\n{USAGE}"));
                }
                provider = Some(agent::provider::ProviderKind::parse(&val)?);
            }
            "--model" => scan.set_str_once(&mut model, "--model", "a model name")?,
            "--dotenv" => scan.set_path_once(&mut dotenv_path, "--dotenv", "a file path")?,
            "--message" => scan.set_str_once(&mut message, "--message", "a prompt string")?,
            "--auto-approve-readonly" => auto_approve_readonly = true,
            "--project" => {
                scan.set_path_once(&mut selection.folder, "--project", "a folder path")?
            }
            "--import" => {
                scan.set_str_once(&mut selection.import, "--import", "a public HTTPS URL")?
            }
            "--report" => selection
                .reports
                .push(scan.value("--report", "a file path")?.into()),
            "--index-only" => index_only = true,
            other => return Err(unknown_arg(other)),
        }
    }
    Ok(ParsedCommand::Chat {
        provider,
        model,
        dotenv_path,
        message,
        auto_approve_readonly,
        selection,
        index_only,
    })
}

fn parse_backend_logs_args<I: Iterator<Item = String>>(
    mut scan: FlagScanner<I>,
) -> Result<ParsedCommand, String> {
    let (mut path, mut framework, mut request_id) = (None, None, None);
    while let Some(flag) = scan.next_flag() {
        match flag.as_str() {
            f if is_help(f) => return Ok(ParsedCommand::Help),
            "--path" => scan.set_path_once(&mut path, "--path", "a log file path")?,
            "--framework" => {
                let val = scan.value("--framework", "auto|rust-tracing|fastapi|django|flask")?;
                framework = backend_logs::BackendFramework::parse_hint(&val)?;
            }
            "--request-id" => scan.set_str_once(&mut request_id, "--request-id", "an ID")?,
            other => return Err(unknown_arg(other)),
        }
    }
    let path = path.ok_or_else(|| format!("missing required --path flag\n{USAGE}"))?;
    Ok(ParsedCommand::BackendLogs {
        path,
        framework,
        request_id,
    })
}

fn parse_audit_verify_args<I: Iterator<Item = String>>(
    mut scan: FlagScanner<I>,
) -> Result<ParsedCommand, String> {
    let (mut path, mut action, mut actor, mut resource_id, mut request_id) =
        (None, None, None, None, None);
    while let Some(flag) = scan.next_flag() {
        match flag.as_str() {
            f if is_help(f) => return Ok(ParsedCommand::Help),
            "--path" => scan.set_path_once(&mut path, "--path", "an audit JSONL path")?,
            "--action" => scan.set_str_once(&mut action, "--action", "an action name")?,
            "--actor" => scan.set_str_once(&mut actor, "--actor", "an actor id")?,
            "--resource" => scan.set_str_once(&mut resource_id, "--resource", "a resource id")?,
            "--request-id" => scan.set_str_once(&mut request_id, "--request-id", "an ID")?,
            other => return Err(unknown_arg(other)),
        }
    }
    Ok(ParsedCommand::AuditVerify {
        path: path.ok_or_else(|| format!("missing required --path flag\n{USAGE}"))?,
        action: action.ok_or_else(|| format!("missing required --action flag\n{USAGE}"))?,
        actor: actor.ok_or_else(|| format!("missing required --actor flag\n{USAGE}"))?,
        resource_id: resource_id
            .ok_or_else(|| format!("missing required --resource flag\n{USAGE}"))?,
        request_id,
    })
}

fn normalize_for_comparison(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if cfg!(windows) {
        raw.to_ascii_lowercase()
    } else {
        raw.into_owned()
    }
}

fn ensure_distinct_paths(input_path: &Path, output_path: &Path) -> Result<(), String> {
    let canonical_input = fs::canonicalize(input_path)
        .map_err(|err| format!("failed to access input '{}': {err}", input_path.display()))?;

    let resolved_output = if output_path.exists() {
        fs::canonicalize(output_path)
            .map_err(|err| format!("failed to access output '{}': {err}", output_path.display()))?
    } else {
        let file_name = output_path.file_name().ok_or_else(|| {
            format!(
                "output path '{}' must include a file name",
                output_path.display()
            )
        })?;
        let parent = match output_path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        let canonical_parent = fs::canonicalize(parent).map_err(|err| {
            format!(
                "output parent directory '{}' is not accessible: {err}",
                parent.display()
            )
        })?;
        canonical_parent.join(file_name)
    };

    if normalize_for_comparison(&canonical_input) == normalize_for_comparison(&resolved_output) {
        return Err("input and output paths must be distinct".to_string());
    }

    Ok(())
}

pub(crate) fn write_atomic(output_path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_atomic_output(output_path, bytes, true)
}

pub(crate) fn write_atomic_bytes(output_path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_atomic_output(output_path, bytes, false)
}

fn write_atomic_output(
    output_path: &Path,
    bytes: &[u8],
    trailing_newline: bool,
) -> Result<(), String> {
    let file_name = output_path.file_name().ok_or_else(|| {
        format!(
            "output path '{}' must include a file name",
            output_path.display()
        )
    })?;
    let parent = match output_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    if !parent.is_dir() {
        return Err(format!(
            "output directory '{}' does not exist",
            parent.display()
        ));
    }

    let pid = std::process::id();
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".{}.tmp.{pid}.{seq}", file_name.to_string_lossy());
    let tmp_path = parent.join(tmp_name);

    let write_result = (|| -> Result<(), std::io::Error> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(bytes)?;
        if trailing_newline {
            file.write_all(b"\n")?;
        }
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, output_path)?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to write output '{}': {err}",
            output_path.display()
        ));
    }

    Ok(())
}

fn run<I>(args: I) -> Result<bool, String>
where
    I: Iterator<Item = String>,
{
    match parse_args(args)? {
        ParsedCommand::Help => {
            println!("{USAGE}");
            Ok(false)
        }
        ParsedCommand::Mcp => {
            mcp::serve_stdio()?;
            Ok(true)
        }
        ParsedCommand::McpObservability => {
            mcp::serve_observability_stdio()?;
            Ok(true)
        }
        ParsedCommand::McpCustom { group, scope } => {
            mcp::serve_custom_stdio(group, scope)?;
            Ok(true)
        }
        ParsedCommand::GitOpsFuncDiff { repo, base, head } => {
            let (_, dir) = crate::mcp_tools::resolve_named_repo_dir(Some(&repo))?;
            let diff = gitops::func_diff::compare_repo_functions(&dir, &base, &head)?;
            let impact = gitops::func_diff::plan_impacted_qa(&dir, &diff)?;
            print_json(&serde_json::json!({ "diff": diff, "impact": impact }))?;
            Ok(true)
        }
        ParsedCommand::InspectFolder(path) => {
            let (workspace, quality, architecture) = crate::workspace::analyze_folder(&path)?;
            print_json(&serde_json::json!({
                "workspace": workspace,
                "quality": quality,
                "architecture": architecture,
            }))?;
            Ok(true)
        }
        ParsedCommand::VisualDiff { baseline, current } => {
            let rep = crate::visual_diff::compare_png_files(
                &baseline,
                &current,
                &crate::visual_diff::VisualDiffOptions::default(),
            )?;
            print_json(&rep)?;
            Ok(rep.passed)
        }
        ParsedCommand::SecProbe { url } => {
            let rep = crate::sec_api::audit_http_security_headers(&url)?;
            print_json(&rep)?;
            Ok(rep.verdict != "FAIL")
        }
        ParsedCommand::Defects(sub) => {
            let filter = crate::defects::DefectFilter::default();
            if sub == "export" {
                print_json(&crate::defects::build_bug_sheet(&filter)?)?;
            } else {
                print_json(&crate::defects::list_defects(&filter)?)?;
            }
            Ok(true)
        }
        ParsedCommand::McpSmoke(opts) => {
            if let Some(ref input_path) = opts.input_path {
                ensure_distinct_paths(input_path, &opts.output_path)?;
            }
            let report = worker::run_smoke(&opts)?;
            println!(
                "mcp smoke: child_pid={} aggregate_status={:?} total_tests={} cleanup=confirmed",
                report.cleanup.pid, report.output.aggregate_status, report.output.total_tests
            );
            Ok(true)
        }
        ParsedCommand::Probe(project_dir) => {
            let result = probe::probe_project(&project_dir)?;
            print_json(&result)?;
            Ok(true)
        }
        ParsedCommand::SourceIndex => run_source_index(),
        ParsedCommand::SourceSearch(query) => {
            print_json(&source_graph::query_fts(
                &existing_source_index_db()?,
                &query,
                25,
            )?)?;
            Ok(true)
        }
        ParsedCommand::SourceImpact(paths) => {
            print_json(&source_graph::impact_from_paths(
                &existing_source_index_db()?,
                &paths,
                2,
            )?)?;
            Ok(true)
        }
        ParsedCommand::GitOps { target, base, head } => {
            let registry = gitops::GitTargetRegistry::default_approved();
            let bounds = gitops::CloneBounds {
                depth: Some(if base.is_some() { 20 } else { 1 }),
                ..Default::default()
            };
            let result = registry.resolve(&target).and_then(|entry| {
                gitops::inspect_target_diff(entry, base.as_ref(), &head, bounds, None)
            });
            let available = result.is_ok();
            print_json(&gitops::GitOpsOutcome::from(result))?;
            available
                .then_some(true)
                .ok_or_else(|| "GitOps evidence unavailable".into())
        }
        ParsedCommand::StoryContext(scope) => {
            let repo = fs::canonicalize(env!("CARGO_MANIFEST_DIR")).map_err(|e| e.to_string())?;
            let story = stories::parse_story_markdown(stories::builtin_story_markdown(scope))
                .map_err(|e| e.to_string())?;
            let (context, metrics) =
                stories::build_scoped_context(&story, &repo).map_err(|e| e.to_string())?;
            print_json(&serde_json::json!({ "context": context, "metrics": metrics }))?;
            Ok(true)
        }
        ParsedCommand::Story(scope, mode) => {
            let repo = fs::canonicalize(env!("CARGO_MANIFEST_DIR")).map_err(|e| e.to_string())?;
            let data = repo.join(".qa-data");
            match fs::create_dir(&data) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(format!("creating story evidence directory: {e}")),
            }
            if !data.is_dir() || fs::canonicalize(&data).ok().as_deref() != Some(data.as_path()) {
                return Err("story evidence directory is redirected or unavailable".into());
            }
            let replay = stories::execute_story_with_reuse(
                stories::builtin_story_markdown(scope),
                None,
                mode,
                &repo,
                &data,
            )
            .map_err(|e| e.to_string())?;
            print_json(
                &serde_json::json!({ "status": replay.status, "markdown": replay.markdown_evidence }),
            )?;
            if replay.status.aggregate_status == types::AggregateStatus::Passed {
                Ok(true)
            } else {
                Err("story evidence did not meet its required checks".into())
            }
        }
        ParsedCommand::Invoice(mode) => {
            let report = invoice::run(mode, &invoice::current_build()?, None, &Default::default())?;
            print_json(&report)?;
            if report.status == types::OutcomeStatus::Passed {
                Ok(true)
            } else {
                Err(format!(
                    "Invoice run {} ended {:?}",
                    report.scope.run_id, report.status
                ))
            }
        }
        ParsedCommand::QaCheck(case) => {
            let results = qa_checks::execute(&case)?;
            print_json(&results)?;
            if results.iter().all(|r| {
                r.status
                    == if r.seeded {
                        types::OutcomeStatus::Failed
                    } else {
                        types::OutcomeStatus::Passed
                    }
            }) {
                Ok(true)
            } else {
                Err("Registered check outcomes did not match the acceptance sequence".into())
            }
        }
        ParsedCommand::CodeQuality(target) => {
            print_json(&qa_checks::quality(&target)?)?;
            Ok(true)
        }
        ParsedCommand::Workspace(args) => execute_workspace(&args),
        ParsedCommand::Performance => {
            let report = performance::measure()?;
            print_json(&report)?;
            if report.cleanup_confirmed
                && report.comparison.slow_search_regression_observed
                && report.baseline.all_scenarios_passed
                && report.slow_fixture.all_scenarios_passed
            {
                Ok(true)
            } else {
                Err("performance workload or cleanup did not meet its acceptance criteria".into())
            }
        }
        ParsedCommand::BusinessOracle => {
            print_json(&business_oracle::verify()?)?;
            Ok(true)
        }
        ParsedCommand::PilotReport => {
            print_json(&pilot_report::render()?)?;
            Ok(true)
        }
        ParsedCommand::Dev(dev_cmd) => match runtime::execute_dev_command(dev_cmd) {
            Ok(json) => {
                println!("{json}");
                Ok(true)
            }
            Err((maybe_json, err)) => {
                if let Some(json) = maybe_json {
                    println!("{json}");
                }
                Err(err)
            }
        },
        ParsedCommand::BrowserSmoke(timeout_ms) => {
            let report = browser::run_browser_smoke(timeout_ms)?;
            print_json(&report)?;
            if report.status == browser::BrowserSmokeStatus::Ready && report.cleanup_confirmed {
                Ok(true)
            } else {
                Err(report
                    .error
                    .unwrap_or_else(|| "browser smoke failed".to_string()))
            }
        }
        ParsedCommand::BrowserInspect {
            timeout_ms,
            find_query,
        } => {
            let report = browser::dom::run_browser_inspect(timeout_ms, find_query)?;
            print_json(&report)?;
            if report.status == browser::BrowserSmokeStatus::Ready && report.cleanup_confirmed {
                Ok(true)
            } else {
                Err(report
                    .error
                    .unwrap_or_else(|| "browser inspect failed".to_string()))
            }
        }
        ParsedCommand::Design {
            timeout_ms,
            ai_mode,
            dotenv_path,
            output_path,
        } => {
            if let (Some(env_file), Some(out_file)) =
                (dotenv_path.as_deref(), output_path.as_deref())
                && env_file.exists()
            {
                ensure_distinct_paths(env_file, out_file)?;
            }
            let report =
                design::run_browser_design_review(timeout_ms, ai_mode, dotenv_path.as_deref())?;
            let serialized = serde_json::to_string_pretty(&report)
                .map_err(|err| format!("failed to serialize design review output: {err}"))?;
            if let Some(ref out_file) = output_path
                && report.status == browser::BrowserSmokeStatus::Ready
                && report.cleanup_confirmed
            {
                write_atomic(out_file, serialized.as_bytes())?;
            }
            println!("{serialized}");
            if report.status == browser::BrowserSmokeStatus::Ready && report.cleanup_confirmed {
                Ok(true)
            } else {
                Err(report
                    .error
                    .unwrap_or_else(|| "browser design review failed".to_string()))
            }
        }
        ParsedCommand::Run {
            scenario_path,
            builtin_name,
            broken_mode,
            output_path,
            report_md_path,
        } => {
            if let (Some(in_p), Some(out_p)) = (scenario_path.as_deref(), output_path.as_deref()) {
                ensure_distinct_paths(in_p, out_p)?;
            }
            let scenario_def = if let Some(ref path) = scenario_path {
                let mut def = scenario::load_and_validate_scenario(path)?;
                if let Some(ref mode) = broken_mode {
                    for st in &mut def.steps {
                        if let scenario::ScenarioOp::Reset {
                            broken_mode: ref mut bm,
                        } = st.op
                        {
                            *bm = Some(mode.clone());
                        }
                    }
                }
                def
            } else {
                match builtin_name.as_deref() {
                    Some("login-search") | None => {
                        scenario::builtin_login_search_scenario(broken_mode.as_deref())
                    }
                    Some(other) => {
                        return Err(format!(
                            "unknown --builtin scenario '{other}'; supported: 'login-search'"
                        ));
                    }
                }
            };

            let secrets = browser::act::SecretStore::with_synthetic_defaults();
            let report = scenario::execute_approved_scenario(&scenario_def, &secrets)?;
            let serialized = serde_json::to_string_pretty(&report)
                .map_err(|err| format!("failed to serialize scenario run report: {err}"))?;
            if let Some(ref out_p) = output_path {
                write_atomic(out_p, serialized.as_bytes())?;
            }
            if let Some(ref md_p) = report_md_path {
                let md = explorer::format_concise_markdown_report(None, Some(&report));
                write_atomic(md_p, md.as_bytes())?;
            }
            println!("{serialized}");
            if report.aggregate_status == types::AggregateStatus::Passed && report.cleanup_confirmed
            {
                Ok(true)
            } else {
                Err(format!(
                    "scenario '{}' finished with verdict {:?} (cleanup_confirmed={})",
                    report.scenario_id, report.aggregate_status, report.cleanup_confirmed
                ))
            }
        }
        ParsedCommand::Explore {
            profile,
            bounds,
            ai_mode,
            dotenv_path,
            output_path,
            report_md_path,
        } => {
            if let (Some(env_p), Some(out_p)) = (dotenv_path.as_deref(), output_path.as_deref())
                && env_p.exists()
            {
                ensure_distinct_paths(env_p, out_p)?;
            }
            let report =
                explorer::run_bounded_explore(&profile, bounds, ai_mode, dotenv_path.as_deref())?;
            let serialized = serde_json::to_string_pretty(&report)
                .map_err(|err| format!("failed to serialize explore report: {err}"))?;
            if let Some(ref out_p) = output_path {
                write_atomic(out_p, serialized.as_bytes())?;
            }
            if let Some(ref md_p) = report_md_path {
                let md = explorer::format_concise_markdown_report(Some(&report), None);
                write_atomic(md_p, md.as_bytes())?;
            }
            println!("{serialized}");
            if report.stop_reason != explorer::ExploreStopReason::NavigationFailed
                && report.cleanup_confirmed
            {
                Ok(true)
            } else {
                Err(report.error.unwrap_or_else(|| {
                    format!(
                        "bounded exploration failed with stop_reason={:?}",
                        report.stop_reason
                    )
                }))
            }
        }
        ParsedCommand::Incidents { run_id } => {
            let report = observability::incidents_read(run_id.as_deref())?;
            print_json(&report)?;
            Ok(true)
        }
        ParsedCommand::WindowsContracts => {
            let summary = windows::validate_bidirectional_contracts()?;
            print_json(&summary)?;
            Ok(true)
        }
        ParsedCommand::WindowsSmoke {
            target,
            config,
            timeout_ms,
        } => {
            let report = windows::run_windows_smoke(target, config, timeout_ms)?;
            print_json(&report)?;
            if report.fixture_cleanup_confirmed && report.worker_cleanup_confirmed {
                Ok(true)
            } else {
                Err("windows smoke cleanup could not be confirmed".to_string())
            }
        }
        ParsedCommand::WindowsRun {
            target,
            config,
            broken_mode,
            output_path,
            timeout_ms,
        } => {
            let report = windows::run_windows_login_search(
                target,
                config,
                broken_mode.as_deref(),
                timeout_ms,
            )?;
            let serialized = serde_json::to_string_pretty(&report)
                .map_err(|err| format!("failed serializing windows workflow report: {err}"))?;
            if let Some(ref out_p) = output_path {
                write_atomic(out_p, serialized.as_bytes())?;
            }
            println!("{serialized}");
            if report.status == "passed"
                && report.fixture_cleanup_confirmed
                && report.worker_cleanup_confirmed
            {
                Ok(true)
            } else {
                Err(report.error.unwrap_or_else(|| {
                    format!("windows workflow finished with status '{}'", report.status)
                }))
            }
        }
        ParsedCommand::TauriRun { timeout_ms } => {
            let report = tauri::run_tauri_e2e_workflow(timeout_ms)?;
            print_json(&report)?;
            if report.fixture_cleanup_confirmed && report.worker_cleanup_confirmed {
                Ok(true)
            } else {
                Err("tauri workflow cleanup could not be confirmed".to_string())
            }
        }
        ParsedCommand::TauriFaultCheck {
            scenario,
            timeout_ms,
        } => {
            let report = tauri::run_tauri_fault_scenario(scenario, timeout_ms)?;
            print_json(&report)?;
            tauri::validate_fault_report_verdict(&report)?;
            Ok(true)
        }
        ParsedCommand::TauriPackageSmoke { timeout_ms } => {
            let report = tauri::run_tauri_packaged_release_smoke(timeout_ms)?;
            print_json(&report)?;
            if report.release_alive
                && report.sidecar_handshake_verified
                && report.fault_hook_absent
                && report.debug_cdp_closed
                && report.cleanup_confirmed
            {
                Ok(true)
            } else {
                Err("tauri packaged release smoke failed".to_string())
            }
        }
        ParsedCommand::Chat {
            provider,
            model,
            dotenv_path,
            message,
            auto_approve_readonly,
            selection,
            index_only,
        } => {
            if index_only && message.is_some() {
                return Err("Choose either --index-only or --message".into());
            }
            let project = selection.prepare()?;
            if index_only {
                let project = project.ok_or("--index-only requires --project or --import")?;
                print_json(&agent::project_chat::describe(&project))?;
                return Ok(true);
            }
            run_chat_command(
                provider,
                model.as_deref(),
                dotenv_path.as_deref(),
                message.as_deref(),
                auto_approve_readonly,
                project,
            )
        }
        ParsedCommand::BackendLogs {
            path,
            framework,
            request_id,
        } => {
            let summary = backend_logs::scan_backend_logs(&path, framework, request_id.as_deref())?;
            print_json(&summary)?;
            Ok(true)
        }
        ParsedCommand::AuditVerify {
            path,
            action,
            actor,
            resource_id,
            request_id,
        } => {
            let exp = backend_logs::audit::AuditExpectation {
                action,
                actor,
                resource_id,
                request_id,
                allowed_statuses: Vec::new(),
            };
            let report = backend_logs::audit::verify_audit_log(&path, &[exp])?;
            print_json(&report)?;
            if report.passed {
                Ok(true)
            } else {
                Err("target audit log verification failed".to_string())
            }
        }
        ParsedCommand::Summarize(cli) => {
            ensure_distinct_paths(&cli.input_path, &cli.output_path)?;
            const MAX_INPUT_BYTES: u64 = 16 * 1024 * 1024;
            let file = fs::File::open(&cli.input_path).map_err(|err| {
                format!("failed to read input '{}': {err}", cli.input_path.display())
            })?;
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(
                &mut std::io::Read::take(file, MAX_INPUT_BYTES + 1),
                &mut bytes,
            )
            .map_err(|err| format!("failed to read input '{}': {err}", cli.input_path.display()))?;
            if bytes.len() as u64 > MAX_INPUT_BYTES {
                return Err(format!(
                    "input '{}' exceeds {MAX_INPUT_BYTES} byte limit",
                    cli.input_path.display()
                ));
            }
            let raw = String::from_utf8(bytes).map_err(|err| {
                format!(
                    "input '{}' is not valid UTF-8: {err}",
                    cli.input_path.display()
                )
            })?;
            let parsed = policy::parse_and_validate_input(&raw).map_err(|err| err.to_string())?;
            let summary = policy::summarize(&parsed).map_err(|err| err.to_string())?;
            let serialized = serde_json::to_vec_pretty(&summary)
                .map_err(|err| format!("failed to serialize summary output: {err}"))?;
            write_atomic(&cli.output_path, &serialized)?;
            Ok(true)
        }
    }
}

fn print_json(value: &impl serde::Serialize) -> Result<(), String> {
    let json =
        serde_json::to_string_pretty(value).map_err(|e| format!("serializing report: {e}"))?;
    println!("{json}");
    Ok(())
}

fn print_chat_command(value: &serde_json::Value) -> Result<(), String> {
    if let Some(text) = value.as_str() {
        println!("{}", text.trim_end());
        Ok(())
    } else {
        print_json(value)
    }
}

fn existing_source_index_db() -> Result<PathBuf, String> {
    let repo = fs::canonicalize(env!("CARGO_MANIFEST_DIR")).map_err(|e| e.to_string())?;
    let db = repo.join(".qa-data/source-index/tauri.sqlite3");
    if !db.is_file() || fs::canonicalize(&db).ok().as_deref() != Some(db.as_path()) {
        return Err("run source-index to create the approved source graph first".into());
    }
    Ok(db)
}

fn run_source_index() -> Result<bool, String> {
    let repository = fs::canonicalize(env!("CARGO_MANIFEST_DIR"))
        .map_err(|e| format!("locating repository: {e}"))?;
    let fixture = repository.join("fixtures").join("tauri");
    if fs::canonicalize(&fixture).ok().as_deref() != Some(fixture.as_path()) {
        return Err("approved Tauri source fixture is missing or redirected".to_string());
    }
    let data = repository.join(".qa-data");
    let cache = data.join("source-index");
    for dir in [&data, &cache] {
        match fs::create_dir(dir) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(format!("creating source index directory: {e}")),
        }
        if !dir.is_dir() || fs::canonicalize(dir).ok().as_ref() != Some(dir) {
            return Err("source index directory is redirected or unavailable".to_string());
        }
    }
    let result = source_graph::index(&fixture, &cache.join("tauri.sqlite3"), "working-tree")?;
    print_json(&result)?;
    Ok(true)
}

fn run_chat_command(
    provider: Option<agent::provider::ProviderKind>,
    model: Option<&str>,
    dotenv_path: Option<&Path>,
    message: Option<&str>,
    auto_approve_readonly: bool,
    mut project: Option<crate::workspace::project_graph::Project>,
) -> Result<bool, String> {
    use agent::project_chat;
    use agent::provider::{MultiProviderClient, ProviderConfig};
    use std::io::BufRead;
    if let (Some(project), Some(prompt)) = (&project, message)
        && let Some(result) = project_chat::command(project, prompt.trim())
    {
        print_chat_command(&result?)?;
        return Ok(true);
    }
    let ask = |project: &crate::workspace::project_graph::Project, prompt: &str| {
        let config = ProviderConfig::from_env_and_dotenv(provider, model, dotenv_path)?;
        crate::workspace::ask_prepared_project(project, prompt, &[], config, &Default::default())
    };

    if let Some(prompt) = message {
        if let Some(project) = &project {
            if agent::chat_intent(prompt) == agent::ChatIntent::Execution {
                let progress = crate::run_progress::RunProgress::default();
                let ws = crate::workspace::register(&project.directory)?;
                let wf = crate::qa_workflow::run_shared_qa(&ws.id, prompt, None, &progress)?;
                print_json(&wf)?;
                return Ok(true);
            }
            print_json(&serde_json::json!({"reply": ask(project, prompt)?}))?;
            return Ok(true);
        }
        let cfg = ProviderConfig::from_env_and_dotenv(provider, model, dotenv_path)?;
        let local = cfg.provider.is_local();
        let session = agent::AgentSession::new(MultiProviderClient::new(cfg), local);
        let mut session = session.with_headless_tools(auto_approve_readonly);
        let turn = if auto_approve_readonly {
            let mut approver = agent::AutoApproveReadOnly;
            session.run_turn(prompt, &mut approver)?
        } else {
            let mut approver = agent::AutoDenyAll;
            session.run_turn(prompt, &mut approver)?
        };
        print_json(&turn)?;
        return Ok(true);
    }

    let stdin = std::io::stdin();
    let mut line = String::new();
    eprintln!(
        "Use /open <folder> or /attach <report>. Inspect the project with /structure, /ba, /overview, /find, /trace, or /evidence."
    );
    if let Some(project) = &project {
        eprintln!("Project graph ready at {}", project.directory.display());
    }
    loop {
        eprint!("qa> ");
        let _ = std::io::stderr().flush();
        line.clear();
        let n = stdin
            .lock()
            .read_line(&mut line)
            .map_err(|e| format!("reading chat input: {e}"))?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if matches!(trimmed, "/exit" | "/quit" | "exit" | "quit") {
            break;
        }
        let (command, arg) = trimmed.split_once(' ').unwrap_or((trimmed, ""));
        if matches!(command, "/open" | "/attach") {
            let selected = if command == "/open" {
                project_chat::select_folder(arg)
            } else {
                project
                    .as_ref()
                    .ok_or_else(|| "Open a project before attaching a report".to_string())
                    .and_then(|project| project.attach(project_chat::command_path(arg)?))
            };
            match selected {
                Ok(selected) => {
                    eprintln!("Project graph ready at {}", selected.directory.display());
                    project = Some(selected);
                }
                Err(err) => eprintln!("error: {err}"),
            }
            continue;
        }
        let turn = if let Some(project) = &project {
            if let Some(result) = project_chat::command(project, trimmed) {
                if let Err(err) = result.and_then(|value| print_chat_command(&value)) {
                    eprintln!("error: {err}");
                }
                continue;
            }
            ask(project, trimmed)
        } else {
            eprintln!("Open a project with /open <folder> before asking a question.");
            continue;
        };
        match turn {
            Ok(reply) => println!("{reply}"),
            Err(err) => eprintln!("error: {err}"),
        }
    }
    Ok(true)
}

pub fn main() -> ExitCode {
    match run(env::args()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
