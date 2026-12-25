# Installs PC Drop. Everything it changes, uninstall.ps1 undoes:
#
#  - puts the programs in Program Files\PC Drop
#  - gives the Intel 3168 Wi-Fi card to PC Drop's driver instead of Intel's, so
#    the card can't join Wi-Fi networks meanwhile. Bluetooth isn't affected
#  - makes a certificate for that driver on this PC, and has this PC trust it.
#    Its private key exists only in this script's memory, so nothing else can
#    ever be signed with it
#  - adds a service that runs the radio, and firewall rules for the app: on
#    AirDrop's port for direct neighbours only, and on Fast send's port for the
#    home network only. Fast send doesn't listen until it's switched on
#  - starts the app when people sign in, and adds it to the Start menu
#
# Without that card, or when the PC is on Wi-Fi through it, only Fast send is
# installed: no driver, no certificate, no service, and the card stays as it is.
#
#   install.ps1            installs, after Windows asks for permission
#   install.ps1 -CheckOnly says whether this PC can use it, and changes nothing

[CmdletBinding()]
param(
    [switch]$CheckOnly,
    # Take the card although this PC is online through it.
    [switch]$Force,
    [switch]$Elevated,
    [string]$Log
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')

function Test-Pc {
    $os = [Environment]::OSVersion.Version
    if ($env:PROCESSOR_ARCHITECTURE -ne 'AMD64' -or $os.Build -lt 19041) {
        throw 'PC Drop needs 64-bit Windows 10 (version 2004) or 11, on an Intel or AMD processor.'
    }
    foreach ($f in 'pcdrop.exe', 'pcdrop-service.exe', 'wintun.dll', 'uninstall.ps1', 'driver\pcdrop_regs.inf', 'driver\pcdrop_regs.dll', 'driver\pcdrop_regs.cat') {
        if (-not (Test-Path -LiteralPath (Join-Path $PSScriptRoot $f))) { throw "The file $f is missing from this folder." }
    }
}

# Why this PC can't receive AirDrop itself, or nothing if it can.
function Get-Obstacle {
    if ((Get-Card).Count -eq 0) {
        return 'AirDrop itself needs an Intel Wireless-AC 3168 Wi-Fi card, which this PC does not have.'
    }
    $online = @(Get-NetAdapter -Physical -ErrorAction SilentlyContinue |
        Where-Object { $_.PnPDeviceID -like $CardPattern -and $_.Status -eq 'Up' })
    if ($online.Count -gt 0 -and -not $Force) {
        return 'This PC is on Wi-Fi through the card that AirDrop needs. For AirDrop, connect the PC by cable, turn Wi-Fi off and run this again.'
    }
    $v6 = Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Services\Tcpip6\Parameters' -Name DisabledComponents -ErrorAction SilentlyContinue
    if ($v6 -and ($v6.DisabledComponents -band 0x10)) {
        return 'IPv6 is switched off on this PC, and AirDrop needs it.'
    }
}

# Signs the driver's catalog with a key made for it, which is then gone.
# Returns the certificate without the key.
function New-Signature([string]$Catalog) {
    $key = New-Object Security.Cryptography.RSACng 3072
    try {
        $req = New-Object Security.Cryptography.X509Certificates.CertificateRequest $CertSubject, $key,
            ([Security.Cryptography.HashAlgorithmName]::SHA256), ([Security.Cryptography.RSASignaturePadding]::Pkcs1)
        $use = New-Object Security.Cryptography.OidCollection
        [void]$use.Add((New-Object Security.Cryptography.Oid '1.3.6.1.5.5.7.3.3'))
        # For signing code only, and not for making other certificates.
        $req.CertificateExtensions.Add((New-Object Security.Cryptography.X509Certificates.X509BasicConstraintsExtension $false, $false, 0, $true))
        $req.CertificateExtensions.Add((New-Object Security.Cryptography.X509Certificates.X509KeyUsageExtension 'DigitalSignature', $true))
        $req.CertificateExtensions.Add((New-Object Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension $use, $true))
        $now = [DateTimeOffset]::Now
        $cert = $req.CreateSelfSigned($now.AddDays(-1), $now.AddYears(20))
        Set-AuthenticodeSignature -FilePath $Catalog -Certificate $cert -HashAlgorithm SHA256 | Out-Null
        $public = New-Object Security.Cryptography.X509Certificates.X509Certificate2 (, $cert.RawData)
        $signer = (Get-AuthenticodeSignature $Catalog).SignerCertificate
        if (-not $signer -or $signer.Thumbprint -ne $public.Thumbprint) { throw 'The driver could not be signed.' }
        return $public
    } finally {
        $key.Dispose()
    }
}

# Everything it prints, errors included.
function Invoke-ServiceProgram {
    $ErrorActionPreference = 'Continue'
    ((& (Join-Path $Target 'pcdrop-service.exe') @args 2>&1 | ForEach-Object { "$_" }) -join ' ').Trim()
}

function Install-Files {
    New-Item -ItemType Directory -Force $Target | Out-Null
    $radio = 'pcdrop-service.exe', 'wintun.dll', 'driver'
    foreach ($item in @('pcdrop.exe', 'common.ps1', 'uninstall.ps1', 'licenses') + $radio) {
        $from = Join-Path $PSScriptRoot $item
        $to = Join-Path $Target $item
        if (Test-Path -LiteralPath $to) { Remove-Item -LiteralPath $to -Recurse -Force }
        # The app knows by the service's program whether there's a radio.
        if ($obstacle -and $item -in $radio) { continue }
        Copy-Item -LiteralPath $from -Destination $to -Recurse
    }
    # Only the system and administrators write here: the service logs to it.
    if (Test-Path -LiteralPath $Data) {
        if ((Get-Item -LiteralPath $Data -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "$Data is a link, which it must not be." }
    } else {
        New-Item -ItemType Directory $Data | Out-Null
    }
    $acl = New-Object Security.AccessControl.DirectorySecurity
    $acl.SetSecurityDescriptorSddlForm('O:BAG:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)')
    Set-Acl -LiteralPath $Data -AclObject $acl
}

function Install-Driver {
    $old = Get-DriverPackages
    $inf = Join-Path $Target 'driver\pcdrop_regs.inf'
    $catalog = Join-Path $Target 'driver\pcdrop_regs.cat'
    $cert = New-Signature $catalog
    foreach ($name in 'Root', 'TrustedPublisher') { Use-Store $name { param($store) $store.Add($cert) } }
    for ($i = 0; (Get-AuthenticodeSignature $catalog).Status -ne 'Valid'; $i++) {
        # Windows takes a moment to notice a newly trusted certificate.
        if ($i -ge 10) { throw "Windows doesn't accept the driver's signature." }
        Start-Sleep -Milliseconds 500
    }

    $said = Invoke-ServiceProgram 'bind-driver' $inf
    if ($LASTEXITCODE -ne 0) { throw "Windows didn't take the driver: $said" }
    # From an earlier version.
    foreach ($o in $old) { & pnputil.exe /delete-driver $o | Out-Null }
    Remove-Certificates -Except $cert.Thumbprint
    return ($said -match 'restart')
}

function Install-Service {
    $exe = Join-Path $Target 'pcdrop-service.exe'
    if (-not (Get-Service $ServiceName -ErrorAction SilentlyContinue)) {
        New-Service $ServiceName -BinaryPathName "`"$exe`"" -DisplayName 'PC Drop radio' -StartupType Automatic `
            -Description 'Runs the Wi-Fi card for receiving AirDrop. It never sees the files.' | Out-Null
    }
    & sc.exe failure $ServiceName reset= 3600 actions= restart/5000/restart/30000/restart/60000 | Out-Null
}

function Install-Rules {
    $app = Join-Path $Target 'pcdrop.exe'
    Get-NetFirewallRule -Name "$RulePrefix*" -ErrorAction SilentlyContinue | Remove-NetFirewallRule
    New-NetFirewallRule -Name "$($RulePrefix)Home" -DisplayName 'PC Drop (fast send at home)' -Direction Inbound -Action Allow `
        -Program $app -Protocol TCP -LocalPort $HomePort -RemoteAddress LocalSubnet -Profile Private | Out-Null
    if ($obstacle) { return }
    foreach ($r in @(@('TCP', 8771, 'transfers'), @('UDP', 5353, 'discovery'))) {
        New-NetFirewallRule -Name "$RulePrefix$($r[0])" -DisplayName "PC Drop (AirDrop $($r[2]))" -Direction Inbound -Action Allow `
            -Program $app -Protocol $r[0] -LocalPort $r[1] -RemoteAddress 'fe80::/10' -Profile Any | Out-Null
    }
}

# What an earlier version left, when this PC can't do AirDrop any more.
function Remove-Radio {
    if (Get-Service $ServiceName -ErrorAction SilentlyContinue) { & sc.exe delete $ServiceName | Out-Null }
    foreach ($inf in Get-DriverPackages) { & pnputil.exe /delete-driver $inf /uninstall | Out-Null }
    Remove-Certificates
}

function Install-Entries {
    $app = Join-Path $Target 'pcdrop.exe'
    Set-ItemProperty $RunKey -Name 'PC Drop' -Value "`"$app`" --quiet"
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($Shortcut)
    $link.TargetPath = $app
    $link.Description = 'Receive files from your iPhone on this PC'
    $link.Save()
    New-Item $AppsKey -Force | Out-Null
    $size = [int]((Get-ChildItem -LiteralPath $Target -Recurse -File | Measure-Object Length -Sum).Sum / 1KB)
    $values = @{
        DisplayName     = 'PC Drop'
        DisplayVersion  = (Get-Item -LiteralPath $app).VersionInfo.ProductVersion
        DisplayIcon     = $app
        Publisher       = 'Aadith Kannoth'
        InstallLocation = $Target
        UninstallString = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$(Join-Path $Target 'uninstall.ps1')`""
    }
    foreach ($v in $values.GetEnumerator()) { Set-ItemProperty $AppsKey -Name $v.Key -Value $v.Value }
    foreach ($v in @{ NoModify = 1; NoRepair = 1; EstimatedSize = $size }.GetEnumerator()) {
        New-ItemProperty $AppsKey -Name $v.Key -Value $v.Value -PropertyType DWord -Force | Out-Null
    }
}

try {
    Test-Pc
} catch {
    Write-Step "$($_.Exception.Message)"
    exit 1
}
$obstacle = Get-Obstacle
if (-not $Elevated -or $CheckOnly) {
    if ($obstacle) { Write-Step "This PC can use Fast send. $obstacle" }
    else { Write-Step "This PC can use AirDrop and Fast send, with its $((Get-Card)[0].FriendlyName)." }
}
if ($CheckOnly) { exit 0 }

if (-not (Test-Admin)) {
    $extra = @(); if ($Force) { $extra += '-Force' }
    $code = Invoke-Elevated $PSCommandPath $extra
    if ($code -in 0, 3010) { Start-Process -FilePath (Join-Path $Target 'pcdrop.exe') }
    exit $code
}

$restart = $false
try {
    Stop-Everything
    Write-Step 'Copying the programs...'
    Install-Files
    if ($obstacle) {
        Remove-Radio
    } else {
        Write-Step 'Giving the Wi-Fi card to PC Drop...'
        $restart = Install-Driver
        Write-Step 'Adding the service...'
        Install-Service
    }
    Write-Step 'Adding the firewall rules...'
    Install-Rules
    Install-Entries
    if (-not $obstacle) { Start-Service $ServiceName }
} catch {
    Write-Step "It didn't work: $($_.Exception.Message)"
    Write-Step 'Putting everything back...'
    & (Join-Path $PSScriptRoot 'uninstall.ps1') -Elevated -Log $Log
    exit 1
}

if ($obstacle) {
    Write-Step "Fast send is installed. $obstacle"
    exit 0
}
if ($restart) {
    Write-Step 'Installed. Restart the PC to finish.'
    exit 3010
}
Write-Step 'Starting the radio...'
$state = ''
for ($i = 0; $i -lt 40; $i++) {
    Start-Sleep -Milliseconds 500
    $state = Invoke-ServiceProgram 'status'
    if ($state -match 'On\(|Failed') { break }
}
if ($state -match 'On\(') {
    Write-Step 'Installed, and the radio is on.'
} else {
    Write-Step "Installed, but the radio isn't on yet: $state"
    Write-Step "Details: $Data\service.log"
}
exit 0
