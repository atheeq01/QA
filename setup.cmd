: <<'END_WINDOWS'
@echo off
setlocal
cd /d "%~dp0" || exit /b 1
set "FORGE_SETUP=%~f0"
set "FORGE_MODE=%~1"
if not "%~2"=="" exit /b 2
powershell.exe -NoProfile -Command "$body = [IO.File]::ReadAllText($env:FORGE_SETUP) -split '(?m)^# POWERSHELL_BOUNDARY\r?$'; & ([scriptblock]::Create($body[1]))"
exit /b %errorlevel%
# POWERSHELL_BOUNDARY
$ErrorActionPreference = 'Stop'
$mode = $env:FORGE_MODE
if ($mode -and $mode -notin '--check','--build-only') { throw 'Usage: setup.cmd [--check | --build-only]' }
if (!(Test-Path studio/package-lock.json) -or !(Test-Path Cargo.lock)) { throw 'Run from the complete QA Forge checkout.' }
$checking = $mode -eq '--check'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
function Test-ForgeCommand($name) {
    [bool](Get-Command $name -CommandType Application -ErrorAction SilentlyContinue)
}
function Get-ForgeMissing {
    if (!(Test-ForgeCommand git.exe)) { 'Git.Git' }
    if (!(Test-ForgeCommand node.exe) -or !(Test-ForgeCommand npm.cmd) -or
        [version](node.exe -p 'process.versions.node') -lt [version]'22.6.0') { 'OpenJS.NodeJS.LTS' }
    $pf = ${env:ProgramFiles(x86)}
    $vs = "$pf\Microsoft Visual Studio\Installer\vswhere.exe"
    if (!(Test-Path $vs) -or !(& $vs -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath) -or
        !(Test-Path "$pf\Windows Kits\10\Lib\*\um\x64\kernel32.lib")) { 'Microsoft.VisualStudio.2022.BuildTools' }
    if (!(Test-Path "$pf\Microsoft\EdgeWebView\Application\*\msedgewebview2.exe") -and
        !(Test-Path "$env:LOCALAPPDATA\Microsoft\EdgeWebView\Application\*\msedgewebview2.exe")) { 'Microsoft.EdgeWebView2Runtime' }
    if (!(Test-ForgeCommand rustc.exe) -or !(Test-ForgeCommand cargo.exe)) { 'Rustlang.Rustup' }
}
$missing = @(Get-ForgeMissing)
if ($missing.Count) {
    Write-Host "Missing prerequisites: $missing"
    if ($checking) { exit 1 }
    if (!(Test-ForgeCommand winget.exe)) { throw 'Install Windows App Installer for winget and rerun setup.cmd.' }
    if ((Read-Host 'Install these packages with winget? [y/N]') -ne 'y') { exit 1 }
    foreach ($package in $missing) {
        $flags = @('install','--exact','--id',$package,'--source','winget')
        if ($package -eq 'Microsoft.VisualStudio.2022.BuildTools') {
            $flags += @('--override','--wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended')
        }
        & winget.exe @flags
        if ($LASTEXITCODE) { throw "Installation failed for $package. See setup/windows/README.md." }
    }
    $env:Path = [Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [Environment]::GetEnvironmentVariable('Path','User') + ';' + $env:Path
    $missing = @(Get-ForgeMissing)
    if ($missing.Count) { throw "Restart your terminal and rerun setup.cmd. Still missing: $missing" }
}
function Invoke-ForgeStep {
    $exe = $args[0]
    $arguments = $args[1..($args.Length - 1)]
    Write-Host "> $exe $arguments"
    & $exe @arguments
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
}
Invoke-ForgeStep npm.cmd --version
Invoke-ForgeStep npm.cmd --prefix studio start '--' --check
if ($checking) { exit 0 }
Invoke-ForgeStep npm.cmd --prefix studio start '--' --build-only
Invoke-ForgeStep npm.cmd --prefix studio run typecheck
Invoke-ForgeStep npm.cmd --prefix studio test
Invoke-ForgeStep cargo.exe test --locked --lib agent::skills::tests
Invoke-ForgeStep cargo.exe run --locked '--' probe --project .
if ($mode -ne '--build-only') {
    Invoke-ForgeStep cargo.exe run --locked --manifest-path studio/src-tauri/Cargo.toml --features tauri/custom-protocol
}
# POWERSHELL_BOUNDARY
END_WINDOWS
set -eu
cd "$(dirname "$0")"
die() { echo "$*" >&2; exit 1; }
confirm() {
  printf '%s [y/N] ' "$1"
  read -r answer || exit 1
  case "$answer" in y|Y) ;; *) exit 1 ;; esac
}
mode=${1:-}
[ "$#" -le 1 ] || die "Expected one option at most."
case "$mode" in ''|--check|--build-only) ;; *) die "Usage: sh setup.cmd [--check | --build-only]" ;; esac
[ -f studio/package-lock.json ] && [ -f Cargo.lock ] || die "Use the complete QA Forge checkout."
tools="$HOME/.local/share/qa-forge"
export PATH="$tools/node/bin:${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
os=$(uname -s)
missing=''
case "$os" in
  Darwin)
    if ! xcode-select -p >/dev/null 2>&1 || ! xcrun --find clang >/dev/null 2>&1; then
      [ "$mode" != --check ] || die "Missing Xcode Command Line Tools."
      xcode-select --install
      die "Finish the Apple installation dialog, then rerun sh setup.cmd."
    fi
    target=darwin ;;
  Linux)
    target=linux
    if command -v apt-get >/dev/null; then
      for pkg in git build-essential curl ca-certificates file pkg-config libwebkit2gtk-4.1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev zenity xdg-utils; do
        if [ "$(dpkg-query -W -f='${Status}' "$pkg" 2>/dev/null || :)" != "install ok installed" ]; then
          missing="$missing $pkg"
        fi
      done
      if [ -n "$missing" ]; then
        echo "Missing Ubuntu/Debian packages:$missing"
        [ "$mode" != --check ] || exit 1
        confirm "Install these packages with apt?"
        sudo apt-get update
        sudo apt-get install $missing
      fi
    else
      pkg-config --exists webkit2gtk-4.1 && command -v cc >/dev/null && command -v c++ >/dev/null ||
        die "Install your distribution's Tauri dependencies. See setup/linux/README.md."
    fi ;;
  *) die "Use setup.cmd directly on Windows, or sh setup.cmd on macOS or Linux." ;;
esac

node_ready() {
  command -v npm >/dev/null && command -v node >/dev/null &&
    node -e 'const [major,minor]=process.versions.node.split(".").map(Number);process.exit(major>22 || (major===22 && minor>=6) ? 0 : 1)'
}
rust_ready() { command -v rustc >/dev/null && command -v cargo >/dev/null; }
install_node() (
  case "$(uname -m)" in x86_64) arch=x64 ;; arm64|aarch64) arch=arm64 ;; *) die "Install Node.js 22.6+ manually on this CPU." ;; esac
  mkdir -p "$tools"
  [ ! -e "$tools/node" ] || die "Existing private Node installation is incomplete. Check $tools/node."
  tmp=$(mktemp -d "$tools/download.XXXXXXXX")
  cd "$tmp"
  base=https://nodejs.org/dist/latest-v22.x
  curl -fsSL "$base/SHASUMS256.txt" -o sums
  awk -v suffix="-$target-$arch.tar.gz" '$2 ~ /^node-v22\.[0-9]+\.[0-9]+-(linux|darwin)-(arm64|x64)\.tar\.gz$/ && substr($2,length($2)-length(suffix)+1)==suffix {print}' sums > selected
  archive=$(awk '{print $2}' selected)
  [ -n "$archive" ] && [ "$(wc -l < selected)" -eq 1 ] || die "No unique Node archive found."
  curl -fsSL "$base/$archive" -o "$archive"
  if [ "$os" = Darwin ]; then shasum -a 256 -c selected; else sha256sum -c selected; fi
  mkdir extracted
  tar -xzf "$archive" -C extracted --strip-components=1
  mv extracted "$tools/node"
  rm -f "$archive" sums selected
  cd "$tools"
  rmdir "$tmp"
)
if [ "$mode" = --check ]; then
  node_ready || die "Missing Node.js 22.6+ and npm."
  rust_ready || die "Missing Rust and Cargo."
else
  if ! node_ready; then
    confirm "Download and verify Node.js 22 from nodejs.org into $tools/node?"
    install_node
    hash -r
  fi
  if ! rust_ready; then
    confirm "Start the official rustup installer for this user?"
    installer=$(mktemp)
    curl -fsSL https://sh.rustup.rs -o "$installer"
    sh "$installer" --profile minimal --default-toolchain stable
    rm -f "$installer"
  fi
fi
npm --version
npm --prefix studio start -- --check
[ "$mode" != --check ] || exit 0
npm --prefix studio start -- --build-only
npm --prefix studio run typecheck
npm --prefix studio test
cargo test --locked --lib agent::skills::tests
cargo run --locked -- probe --project .
[ "$mode" != --build-only ] || exit 0
exec cargo run --locked --manifest-path studio/src-tauri/Cargo.toml --features tauri/custom-protocol
