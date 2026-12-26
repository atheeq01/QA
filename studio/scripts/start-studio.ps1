[CmdletBinding()]
param(
    [string] $Project,
    [string] $Import,
    [string[]] $Report,
    [string] $Model,
    [switch] $IndexOnly,
    [switch] $Desktop,
    [switch] $Gemini,
    [string] $ErpTestProject,
    [switch] $Detach
)

$ErrorActionPreference = 'Stop'
$studioRoot = Split-Path -Parent $PSScriptRoot
$repoRoot = Split-Path -Parent $studioRoot
if ($Desktop) {
    if ($Project -or $Import -or $Report -or $Model -or $IndexOnly) {
        throw 'Open or import the project from the desktop interface. The other options are for terminal chat.'
    }
    $candidates = @(
        (Join-Path $studioRoot 'src-tauri/target/debug/qa-forge-studio-live.exe'),
        (Join-Path $studioRoot 'src-tauri/target/debug/qa-forge-studio.exe')
    ) | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | ForEach-Object { Get-Item -LiteralPath $_ } | Sort-Object LastWriteTime -Descending
    $exe = $candidates | Select-Object -First 1 -ExpandProperty FullName
    if (-not $exe) {
        throw "The Studio executable is missing under src-tauri/target/debug. Build it with: cargo build --locked --offline --manifest-path studio/src-tauri/Cargo.toml --features tauri/custom-protocol"
    }
    $logFile = Join-Path $repoRoot '.qa-data/studio-live.log'
    $previousCloudSetting = $env:QA_AI_ALLOW_CLOUD
    $previousErpProject = $env:QA_ERP_TEST_PROJECT
    $previousLogsSetting = $env:QA_STUDIO_LOGS
    $previousLogFile = $env:QA_STUDIO_LOG_FILE
    $previousErrorPref = $ErrorActionPreference
    try {
        if ($Gemini) { $env:QA_AI_ALLOW_CLOUD = 'true' }
        if ($ErpTestProject) { $env:QA_ERP_TEST_PROJECT = (Resolve-Path -LiteralPath $ErpTestProject).Path }
        $env:QA_STUDIO_LOGS = '1'
        $env:QA_STUDIO_LOG_FILE = $logFile

        Write-Host "Starting QA Forge Studio: $exe"
        Write-Host "  QA_AI_ALLOW_CLOUD=$($env:QA_AI_ALLOW_CLOUD)"
        Write-Host "  QA_ERP_TEST_PROJECT=$($env:QA_ERP_TEST_PROJECT)"
        Write-Host "  Live log file: $logFile"
        if ($Detach) {
            Start-Process -FilePath $exe -WorkingDirectory $repoRoot
        } else {
            Write-Host 'Streaming live worker/model/tool logs below (close Studio or press Ctrl+C to stop)...'
            Push-Location $repoRoot
            try {
                $ErrorActionPreference = 'Continue'
                & $exe
                exit $LASTEXITCODE
            } finally {
                Pop-Location
            }
        }
    } finally {
        $ErrorActionPreference = $previousErrorPref
        $env:QA_AI_ALLOW_CLOUD = $previousCloudSetting
        $env:QA_ERP_TEST_PROJECT = $previousErpProject
        $env:QA_STUDIO_LOGS = $previousLogsSetting
        $env:QA_STUDIO_LOG_FILE = $previousLogFile
    }
    return
}
if ($Gemini) { throw 'Use -Desktop -Gemini to enable Gemini drafting for that Studio process.' }
if ($ErpTestProject) { throw 'Use -Desktop -ErpTestProject to enable the isolated ERP profile.' }
$chatArgs = @('run', '--locked', '--offline', '--manifest-path', (Join-Path $repoRoot 'Cargo.toml'), '--', 'chat')
if ($Project) { $chatArgs += @('--project', $Project) }
if ($Import) { $chatArgs += @('--import', $Import) }
foreach ($file in $Report) { $chatArgs += @('--report', $file) }
if ($Model) { $chatArgs += @('--model', $Model) }
if ($IndexOnly) { $chatArgs += '--index-only' }

& cargo @chatArgs
exit $LASTEXITCODE
