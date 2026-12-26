# Run QA Forge on macOS

Run `sh setup.cmd` from the repository root. Accept the installation prompts for missing tools. The script builds the app and runs checks before opening Studio. Finish the Apple tools installation and rerun if prompted. The script can install Node.js and Rust without Homebrew.

## Manual setup and troubleshooting

Run `xcode-select --install` in Terminal and finish the Command Line Tools installation. These tools include Git. Confirm that `xcode-select -p` prints a directory. Use native Node and Rust builds for your Mac.

Open Folder uses the macOS folder dialog through `/usr/bin/osascript`. Use a logged-in desktop session and allow access to the selected project if prompted.

Install [Node.js](https://nodejs.org/) 22.6 or newer with npm and [stable Rust](https://rustup.rs/). Reopen your terminal. If you already use rustup, update with `rustup update stable`.

## First run and after a pull

From the cloned repository root, run the first command to check basic tools and the second to launch.

```
sh setup.cmd --check
sh setup.cmd
```

The first build downloads dependencies and can take several minutes. Choose **Open Folder**, select a local Git project and check **Project files**. No API key is required. Close Studio before rebuilding.

To test the build without opening Studio, run `sh setup.cmd --build-only`. If npm dependencies are damaged, run `npm --prefix studio ci` and retry. For optional browser checks, QA Forge looks for Chrome at `/Applications/Google Chrome.app/Contents/MacOS/Google Chrome`.

See [platform coverage and CLI usage](../../README.md#platform-coverage) and the [user guide](../../doc/USER_GUIDE.md).
