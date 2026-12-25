# Shared by install.ps1 and uninstall.ps1.

$Target       = Join-Path $env:ProgramFiles 'PC Drop'
$Data         = Join-Path $env:ProgramData 'PC Drop'
$ServiceName  = 'PCDrop'
$CertSubject  = 'CN=PC Drop driver signing (made on this PC)'
$HomePort     = 8772
$CardPattern  = 'PCI\VEN_8086&DEV_24FB*'
$RulePrefix   = 'PCDrop-'
$RunKey       = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Run'
$AppsKey      = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PC Drop'
$Shortcut     = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\PC Drop.lnk'

function Test-Admin {
    $me = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
    $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

# Runs a script again as administrator, shows what it printed, and returns its
# exit code.
function Invoke-Elevated([string]$Script, [string[]]$Arguments) {
    $log = Join-Path ([IO.Path]::GetTempPath()) ('pcdrop-' + [Guid]::NewGuid().ToString('N') + '.log')
    $line = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$Script`"", '-Elevated', '-Log', "`"$log`"") + $Arguments
    try {
        $p = Start-Process powershell.exe -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ArgumentList $line
    } catch {
        Write-Host 'Nothing was changed: Windows was not given permission to go on.'
        return 1
    }
    if (Test-Path -LiteralPath $log) {
        Get-Content -LiteralPath $log | ForEach-Object { Write-Host $_ }
        Remove-Item -LiteralPath $log -Force -ErrorAction SilentlyContinue
    }
    return $p.ExitCode
}

function Write-Step([string]$Text) {
    Write-Host $Text
    if ($Log) { Add-Content -LiteralPath $Log -Value $Text -Encoding UTF8 }
}

function Get-Card {
    @(Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.InstanceId -like $CardPattern })
}

# The names Windows gave to our driver package: oem<number>.inf.
function Get-DriverPackages {
    @(Get-ChildItem (Join-Path $env:windir 'INF\oem*.inf') |
        Where-Object { Select-String -LiteralPath $_.FullName -SimpleMatch 'pcdrop_regs.cat' -Quiet } |
        ForEach-Object { $_.Name })
}

function Use-Store([string]$Name, [scriptblock]$Do) {
    $store = New-Object Security.Cryptography.X509Certificates.X509Store $Name, 'LocalMachine'
    $store.Open('ReadWrite')
    try { & $Do $store } finally { $store.Close() }
}

# Takes our certificates out of the PC's trusted ones, all but one if given.
function Remove-Certificates([string]$Except) {
    foreach ($name in 'Root', 'TrustedPublisher') {
        Use-Store $name {
            param($store)
            foreach ($c in @($store.Certificates | Where-Object { $_.Subject -eq $CertSubject -and $_.Thumbprint -ne $Except })) {
                $store.Remove($c)
            }
        }
    }
}

function Stop-Everything {
    $s = Get-Service $ServiceName -ErrorAction SilentlyContinue
    if ($s -and $s.Status -ne 'Stopped') {
        Stop-Service $ServiceName -Force
        $s.WaitForStatus('Stopped', [TimeSpan]::FromSeconds(30))
    }
    Get-Process pcdrop, pcdrop-service -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and $_.Path.StartsWith($Target + '\', 'OrdinalIgnoreCase') } |
        ForEach-Object { $_ | Stop-Process -Force; $_.WaitForExit(5000) | Out-Null }
}
