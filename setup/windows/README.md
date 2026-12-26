# Run QA Forge on Windows

Run `.\setup.cmd` from the repository root. Accept the installation prompts for missing tools. The script builds the app and runs checks before opening Studio. If WinGet is missing, install Microsoft App Installer. If an existing Visual Studio installation lacks C++ or the Windows SDK, select Modify in Visual Studio Installer and add those components.

## Manual setup and troubleshooting

Install [Git for Windows](https://git-scm.com/download/win), Visual Studio Build Tools with **Desktop development with C++** and a Windows SDK, and the Microsoft Edge WebView2 Runtime. Choose the MSVC toolchain when setting up Rust. See the [Tauri Windows instructions](https://v2.tauri.app/start/prerequisites/#windows).

Use PowerShell or Command Prompt. If the linker is missing, check the C++ workload and reopen the terminal.

Install [Node.js](https://nodejs.org/) 22.6 or newer with npm and [stable Rust](https://rustup.rs/). Reopen your terminal. If you already use rustup, update with `rustup update stable`.

## First run and after a pull

From the cloned repository root, run the first command to check basic tools and the second to launch.

```
.\setup.cmd --check
.\setup.cmd
```

The first build downloads dependencies and can take several minutes. Choose **Open Folder**, select a local Git project and check **Project files**. No API key is required. Close Studio before rebuilding.

To test the build without opening Studio, run `.\setup.cmd --build-only`. If npm dependencies are damaged, run `npm --prefix studio ci` and retry. For optional browser checks, QA Forge looks for Chrome at `C:\Program Files\Google\Chrome\Application\chrome.exe`.

See [platform coverage and CLI usage](../../README.md#platform-coverage) and the [user guide](../../doc/USER_GUIDE.md).
