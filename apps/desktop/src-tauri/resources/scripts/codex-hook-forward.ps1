# codex-hook-forward.ps1
# Reads JSON from stdin and POSTs it to the Agentacle Gateway endpoint.
# Installed by Agentacle as a Codex hook command.
#
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File codex-hook-forward.ps1 "http://127.0.0.1:8788/_agentacle/codex-hook"
#
# Design constraints:
#   - 1 second timeout: never block Codex execution
#   - SilentlyContinue: if Gateway is unreachable, fail silently
#   - No stdout output: Codex interprets stdout as hook response

param([string]$Endpoint)
$ErrorActionPreference = 'SilentlyContinue'
if (-not $Endpoint) { exit 0 }
$body = $input | Out-String
if ($body -and $body.Trim()) {
    try {
        Invoke-RestMethod -Uri $Endpoint -Method POST -Body $body `
            -ContentType 'application/json' -TimeoutSec 1 2>$null | Out-Null
    } catch {}
}
