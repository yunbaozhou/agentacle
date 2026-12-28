# dev-setup.ps1 — Agentacle CLI dev environment setup
#
# Usage (must be dot-sourced, otherwise PATH changes won't persist):
#   . .\scripts\dev-setup.ps1
#
# What it does:
#   1. Incremental build of agt CLI (~30s first time, <2s after)
#   2. Adds target/debug to current session PATH
#   3. Suggests alias install for claude/codex/gemini shims

# -- Dot-source check --
if ($MyInvocation.CommandOrigin -ne 'Internal') {
    Write-Host ""
    Write-Host "  [!] Please dot-source this script, otherwise PATH won't update:" -ForegroundColor Yellow
    Write-Host "      . .\scripts\dev-setup.ps1" -ForegroundColor White
    Write-Host ""
    return
}

# -- Locate workspace root --
$wsRoot = Split-Path -Parent $PSScriptRoot
$cliManifest = "$wsRoot\apps\cli\Cargo.toml"
if (-not (Test-Path $cliManifest)) {
    Write-Host "  [x] apps/cli/Cargo.toml not found. Is this script in scripts/ at workspace root?" -ForegroundColor Red
    return
}

# -- Build agt --
Write-Host ""
Write-Host "  [1/3] Building agt CLI ..." -ForegroundColor Cyan

Push-Location $wsRoot
try {
    $buildOutput = & cargo build -p agentacle-cli 2>&1
    $buildCode = $LASTEXITCODE
    # Show only key lines
    $buildOutput | ForEach-Object {
        $line = if ($_ -is [System.Management.Automation.ErrorRecord]) { $_.Exception.Message } else { "$_" }
        if ($line -match 'Compiling|Finished|error') {
            Write-Host "        $line" -ForegroundColor DarkGray
        }
    }
}
finally {
    Pop-Location
}

if ($buildCode -ne 0) {
    Write-Host "  [x] Build failed (exit code: $buildCode)" -ForegroundColor Red
    return
}

# -- Setup PATH --
Write-Host "  [2/3] Setting up PATH ..." -ForegroundColor Cyan

$targetDebug = "$wsRoot\target\debug"
$rtdExe = "$targetDebug\agt.exe"

if (-not (Test-Path $rtdExe)) {
    Write-Host "  [x] Build artifact not found: $rtdExe" -ForegroundColor Red
    return
}

$normalized = $targetDebug.TrimEnd('\', '/').ToLower()
$pathParts = $env:PATH -split ';' | Where-Object { $_ }
$inPath = $pathParts | Where-Object { $_.TrimEnd('\', '/').ToLower() -eq $normalized }

if ($inPath) {
    Write-Host "        target/debug already in PATH, skipping" -ForegroundColor DarkGray
}
else {
    $env:PATH = "$targetDebug;$env:PATH"
    Write-Host "        + $targetDebug" -ForegroundColor Green
}

# -- Verify --
Write-Host "  [3/3] Verifying ..." -ForegroundColor Cyan

$resolved = Get-Command agt.exe -ErrorAction SilentlyContinue

if ($resolved) {
    $ver = & $rtdExe --version 2>&1
    Write-Host ""
    Write-Host "  [ok] agt ready  ->  $rtdExe" -ForegroundColor Green
    Write-Host "       version: $ver" -ForegroundColor DarkGray
}
else {
    Write-Host "  [!] agt still not found. Check build output above." -ForegroundColor Yellow
    return
}

# -- Alias guidance --
$shimDir = "$env:USERPROFILE\.agentacle\bin"
$hasClaude = Test-Path "$shimDir\claude.cmd"

if (-not $hasClaude) {
    Write-Host ""
    Write-Host "  [i] claude/codex/gemini aliases not installed yet" -ForegroundColor Yellow
    Write-Host "      Run the following to install (modifies PATH + creates shims):" -ForegroundColor Yellow
    Write-Host "      agt.exe install-alias" -ForegroundColor White
}

Write-Host ""
