# QA Forge

Review local Git changes, inspect source, search PDF and text requirements, discover tests and export QA reports with Studio or the Rust CLI.

## Quick start

Clone or pull the full repository. In a terminal at its root, run **one file**.

| Operating system | Command | Troubleshooting |
| --- | --- | --- |
| Windows | `.\setup.cmd` | [Windows](setup/windows/README.md) |
| macOS | `sh setup.cmd` | [macOS](setup/macos/README.md) |
| Linux | `sh setup.cmd` | [Linux](setup/linux/README.md) |

[setup.cmd](setup.cmd) checks the host, offers to install missing tools, installs locked app dependencies, builds Studio and the CLI, runs TypeScript checks, frontend tests, selected Rust tests and a local CLI probe. It opens Studio only after those steps succeed. Use the same command after each pull. The older OS launchers are shortcuts to this file.

- **Inspect only** by appending `--check`. This checks host tools without installing packages or building.
- **Verify without launching** by appending `--build-only`. This includes setup, compilation, tests and the CLI probe.
- **First run** requires internet access. Run as a regular user and review installer prompts. Windows uses WinGet. On macOS complete the Apple Command Line Tools dialog if requested and rerun. Ubuntu and Debian use apt and sudo. Other Linux distributions need their native Tauri packages installed manually.
- On macOS and Linux, missing or outdated Node.js is installed privately under `~/.local/share/qa-forge/node` from the [official Node.js 22 archives](https://nodejs.org/dist/latest-v22.x/) after SHA-256 verification. Missing Rust uses [rustup](https://rustup.rs/). The installer supports x64 and ARM64 Node archives.
- The script expects a complete checkout. It uses the Studio npm scripts and Rust manifests. The [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) and the OS guides cover manual installation.
- No global Tauri CLI, .NET SDK, AI key or `.env` is required for local review. Optional provider settings are in [.env.example](.env.example). Keep credentials private.
- For a CLI-only first run with Git, stable Rust and a native C/C++ toolchain, run `cargo run --locked -- probe --project .`.
- For a walkthrough, see the [user guide](doc/USER_GUIDE.md).

## Platform coverage

The three launchers target local source review and reporting. Windows UI Automation, WinForms/WPF workers, LocalDB, native approval prompts, DPAPI secret storage and WinHTTP cloud connections require Windows. Managed process tracking and Windows desktop replay also depend on Windows. Treat unavailable checks as unverified. Chrome is optional for browser checks. The expected installation paths are listed in the OS guides.

The [CI workflow](.github/workflows/portable.yml) builds from source on Windows, macOS and Ubuntu. It checks compilation, a CLI probe and selected tests. Verify interactive behavior by opening a local repository in Studio and checking its file list.

## Development and Windows packaging

For hot reload, install the Tauri 2 CLI (`cargo install tauri-cli --version 2.12.4 --locked`) and run `npm --prefix studio run tauri -- dev` after initial setup. Vite uses port 4175.

To build the Windows x64 NSIS installer, use an x64 Windows host with Node.js, Rust and MSVC build tools, the .NET 9 SDK and Tauri CLI. Run these commands from the repository root.

```powershell
npm --prefix studio ci
npm --prefix studio run installer:windows
```

The npm prebuild compiles the release CLI and publishes both MCP workers with their own .NET runtimes. Tauri packages them with Studio, skills, prompts, contracts and the offline WebView2 installer. The first build needs internet access for missing packages and Microsoft downloads. Find the setup executable under studio/src-tauri/target/release/bundle/nsis. Keep provider credentials out of the package. Users configure their own provider and install any tools required by their test projects.

## Run Your First QA Review

1. Choose **Open Folder** for a trusted test project or **Import repository** for a public GitHub or Azure DevOps URL.
2. In **Chat**, choose **Start and check this project** and press **Send**. Studio reads supported source and README files, builds the graphs and looks for a local app and API.
3. On Windows, approve the dependency prompt if you trust the selected npm projects. Studio can restore missing packages from supported lockfiles, launch the services, inspect up to 12 pages and stop the processes it started.
4. Open **Tests** for evidence or **Files** for the project structure. Ask **Check the login button** for a separate sign-in test. Use a disposable test account in **Run options**.

The example configuration enables cloud planning through a signed-in AGY adapter. Use it only for approved projects. Manage provider access in **Settings**. Local discovery and page checks work without an AI key. Imported requirements are optional. Git history is needed for revision comparisons.

---

## Run the CLI & Verification Checks

From the repository root:

```powershell
# Show all CLI subcommands
cargo run --locked -- --help

# Probe a local project
cargo run --locked -- probe --project .

# Run a portable subset of Rust tests
cargo test --locked --lib agent::skills::tests

# Run Studio frontend typecheck, unit tests, and build
npm --prefix studio run typecheck
npm --prefix studio test
npm --prefix studio run build
```

The wider Rust suites include live checks that need Windows, Chrome, fixture projects or provider setup. Some checks are ignored by default.

---

## Documentation

- [Plain-language user guide](doc/USER_GUIDE.md)
- [Studio usage, providers, and troubleshooting](studio/README.md)
- [Agent architecture, evidence flow, and MCP](doc/AGENT_AND_MCP_DOCUMENTATION.md)
- [Prompts overview](prompts/README.md)
- [Synthetic checkout setup and verification](fixtures/checkout/README.md)
- [Development and verification history](PROGRESS.md)
