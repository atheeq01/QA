# Run QA Forge on Linux

Run `sh setup.cmd` from the repository root. Accept the installation prompts for missing tools. The script builds the app and runs checks before opening Studio. Ubuntu and Debian use apt for missing desktop packages. Other distributions need manual installation of system dependencies.

## Manual setup and troubleshooting

On Ubuntu 24.04, install the compiler, Git, WebKitGTK and desktop helpers.

```sh
sudo apt update
sudo apt install git build-essential curl wget file pkg-config libwebkit2gtk-4.1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev zenity xdg-utils
```

For other distributions, follow the [Tauri Linux prerequisites](https://v2.tauri.app/start/prerequisites/#linux) and install Git, pkg-config, Zenity and xdg-utils. Open Folder uses `/usr/bin/zenity`. Reports open with `/usr/bin/xdg-open`. Launch in a graphical desktop session. On headless machines use the CLI or `--build-only`.

Install [Node.js](https://nodejs.org/) 22.6 or newer with npm and [stable Rust](https://rustup.rs/). Reopen your terminal. If you already use rustup, update with `rustup update stable`.

## First run and after a pull

From the cloned repository root, run the first command to check basic tools and the second to launch.

```
sh setup.cmd --check
sh setup.cmd
```

The first build downloads dependencies and can take several minutes. Choose **Open Folder**, select a local Git project and check **Project files**. No API key is required. Close Studio before rebuilding.

To test the build without opening Studio, run `sh setup.cmd --build-only`. If npm dependencies are damaged, run `npm --prefix studio ci` and retry. For optional browser checks, QA Forge looks for Chrome at `/usr/bin/google-chrome`.

See [platform coverage and CLI usage](../../README.md#platform-coverage) and the [user guide](../../doc/USER_GUIDE.md).
