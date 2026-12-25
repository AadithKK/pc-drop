# Removes PC Drop and gives the Wi-Fi card back to Intel's driver. Received
# files stay where they are.

[CmdletBinding()]
param(
    [switch]$Elevated,
    [string]$Log
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')

if (-not (Test-Admin)) {
    $code = Invoke-Elevated $PSCommandPath @()
    if ($code -eq 0) {
        # This person's settings and log.
        Remove-Item -LiteralPath (Join-Path $env:LOCALAPPDATA 'PC Drop') -Recurse -Force -ErrorAction SilentlyContinue
    }
    exit $code
}

# Each step on its own: one that fails mustn't keep the card from going back.
$failed = $false
function Step([string]$What, [scriptblock]$Do) {
    try { & $Do } catch {
        $script:failed = $true
        Write-Step "Couldn't $What`: $($_.Exception.Message)"
    }
}

Step 'stop the programs' { Stop-Everything }
Step 'remove the service' {
    if (Get-Service $ServiceName -ErrorAction SilentlyContinue) {
        & sc.exe delete $ServiceName | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "error $LASTEXITCODE" }
    }
}
$restart = $false
Step 'remove the driver' {
    foreach ($inf in Get-DriverPackages) {
        $said = & pnputil.exe /delete-driver $inf /uninstall | Out-String
        if ($LASTEXITCODE -eq 3010) { $script:restart = $true }
        elseif ($LASTEXITCODE -ne 0) { throw $said.Trim() }
    }
    & pnputil.exe /scan-devices | Out-Null
}
Step 'remove the certificate' { Remove-Certificates }
Step 'remove the firewall rules' {
    Get-NetFirewallRule -Name "$RulePrefix*" -ErrorAction SilentlyContinue | Remove-NetFirewallRule
}
Step 'remove the Start menu entries' {
    Remove-ItemProperty $RunKey -Name 'PC Drop' -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $Shortcut -Force -ErrorAction SilentlyContinue
    Remove-Item $AppsKey -Recurse -Force -ErrorAction SilentlyContinue
}
Step 'remove the program folder' {
    Set-Location $env:windir
    foreach ($dir in $Target, $Data) {
        if (Test-Path -LiteralPath $dir) { Remove-Item -LiteralPath $dir -Recurse -Force }
    }
}

# Windows takes a moment to start Intel's driver again.
$card = $null
for ($i = 0; $i -lt 30; $i++) {
    $card = Get-Card | Select-Object -First 1
    if (-not $card -or ($card.Class -eq 'Net' -and $card.Status -eq 'OK')) { break }
    Start-Sleep -Milliseconds 500
}
if ($card -and -not ($card.Class -eq 'Net' -and $card.Status -eq 'OK')) {
    Write-Step "The Wi-Fi card isn't back with its own driver yet. Restart the PC; if that doesn't help, run Windows Update."
} elseif ($card) {
    Write-Step "The Wi-Fi card is back with its own driver: $($card.FriendlyName)."
}
if ($restart) { Write-Step 'Restart the PC to finish.' }
if ($failed) { exit 1 }
Write-Step 'PC Drop is removed.'
exit 0
