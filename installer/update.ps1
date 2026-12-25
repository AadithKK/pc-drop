# For development: puts newly built programs in place of the installed ones.
# The driver, certificate, firewall rules and settings stay as they are.

[CmdletBinding()]
param([switch]$Elevated, [string]$Log)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
if (-not (Test-Admin)) { exit (Invoke-Elevated $PSCommandPath @()) }
try {
    if (-not (Get-Service $ServiceName -ErrorAction SilentlyContinue)) { throw "PC Drop isn't installed." }
    Stop-Everything
    foreach ($f in 'pcdrop.exe', 'pcdrop-service.exe') {
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot $f) -Destination (Join-Path $Target $f) -Force
    }
    # Signing in starts the app without its window.
    Set-ItemProperty $RunKey -Name 'PC Drop' -Value "`"$(Join-Path $Target 'pcdrop.exe')`" --quiet"
    # Left by this project's own network tests.
    Get-NetFirewallApplicationFilter -ErrorAction SilentlyContinue |
        Where-Object { $_.Program -like '*\scratchpad\t\*\loopback-*.exe' } |
        Get-NetFirewallRule | Remove-NetFirewallRule
    Start-Service $ServiceName
    Write-Step 'Updated.'
} catch {
    Write-Step "It didn't work: $($_.Exception.Message)"
    exit 1
}
exit 0
