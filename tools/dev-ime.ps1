[CmdletBinding(SupportsShouldProcess)]
param(
    [Parameter(Mandatory)]
    [ValidateSet('Install', 'Uninstall', 'Status')]
    [string] $Action,
    [switch] $IncludeX86
)

$ErrorActionPreference = 'Stop'
if (-not [Environment]::Is64BitProcess) { throw 'Use a 64-bit PowerShell on x64 Windows.' }
$root = Split-Path -Parent $PSScriptRoot
$base = Join-Path $env:ProgramFiles 'Graver-Dev'
$clsid = '{91A1DA98-CDFB-4D2E-8B83-4A2C18E65ADF}'
$packages = @(
    @{ Arch='x64'; Source='target\release'; System='System32'; View='Registry64' }
    @{ Arch='x86'; Source='target\i686-pc-windows-msvc\release'; System='SysWOW64'; View='Registry32' }
)
if (Test-Path -LiteralPath (Join-Path $root 'tsf') -PathType Container) {
    foreach ($p in $packages) { $p.Source = "tsf\$($p.Arch)" }
}

function Get-Server($package) {
    $view = [Microsoft.Win32.RegistryKey]::OpenBaseKey('LocalMachine', $package.View)
    try {
        $key = $view.OpenSubKey("Software\Classes\CLSID\$clsid\InprocServer32")
        if ($key) {
            try { $key.GetValue('') } finally { $key.Dispose() }
        }
    } finally { $view.Dispose() }
}

function Invoke-Registration($package, [bool] $remove) {
    $dll = Join-Path $base "$($package.Arch)\graver_tsf.dll"
    $program = Join-Path $env:windir "$($package.System)\regsvr32.exe"
    $flags = if ($remove) { '/s /u' } else { '/s' }
    $process = Start-Process -FilePath $program -ArgumentList "$flags `"$dll`"" -PassThru -Wait
    if ($process.ExitCode) { throw "$program $flags failed: $($process.ExitCode) ($dll)" }
}

if ($Action -eq 'Status') {
    foreach ($p in $packages) {
        [pscustomobject]@{ Architecture=$p.Arch; Server=(Get-Server $p); Clsid=$clsid }
    }
    return
}
if (-not $IncludeX86) { $packages = @($packages[0]) }
foreach ($p in $packages) {
    $dst = Join-Path $base "$($p.Arch)\graver_tsf.dll"
    $current = Get-Server $p
    if ($Action -eq 'Install') {
        if ($current) { throw "Existing registration: $current. Unregister it first." }
        $src = Join-Path $root "$($p.Source)\graver_tsf.dll"
        if (-not (Test-Path -LiteralPath $src -PathType Leaf)) { throw "Build first: $src" }
    } elseif ($current -ne $dst) {
        throw "Refusing to unregister: $current (expected $dst)"
    }
}
if (-not $PSCmdlet.ShouldProcess("$base ($($packages.Arch -join ', '))", "$Action Graver COM and zh-CN TSF profile")) { return }
$principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Registration requires an elevated PowerShell. Run the service separately as a normal user.'
}
if ($Action -eq 'Uninstall') {
    [array]::Reverse($packages)
    foreach ($p in $packages) { Invoke-Registration $p $true }
    Write-Host "Unregistered. Retained files in $base and user data. Sign out to release loaded DLLs."
    return
}

$installed = @()
try {
    foreach ($p in $packages) {
        $folder = Join-Path $base $p.Arch
        $src = Join-Path $root "$($p.Source)\graver_tsf.dll"
        $dst = Join-Path $folder 'graver_tsf.dll'
        [IO.Directory]::CreateDirectory($folder) | Out-Null
        if (Test-Path -LiteralPath $dst) {
            if ((Get-FileHash $src).Hash -ne (Get-FileHash $dst).Hash) {
                throw "Refusing to replace a different DLL at $dst. Move the old build after signing out."
            }
        } else {
            [IO.File]::Copy($src, $dst, $false)
        }
        Invoke-Registration $p $false
        $installed += $p
        if ((Get-Server $p) -ne $dst) { throw "COM registration mismatch: $dst" }
    }
} catch {
    [array]::Reverse($installed)
    foreach ($p in $installed) { Invoke-Registration $p $true }
    throw
}
Write-Host 'Start graver-service as a normal user, then choose Graver in Chinese (Simplified) keyboard settings.'
