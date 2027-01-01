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
        $class = $view.OpenSubKey("Software\Classes\CLSID\$clsid")
        if ($null -eq $class) { return }
        try {
            $key = $class.OpenSubKey('InprocServer32')
            if ($null -eq $key) { throw "Missing $($package.Arch) InprocServer32 for $clsid" }
            try {
                if ($key.GetValueKind('') -ne [Microsoft.Win32.RegistryValueKind]::String) {
                    throw "Expected a REG_SZ server in $($package.View)"
                }
                $value = $key.GetValue('', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
                if ([string]::IsNullOrWhiteSpace($value)) { throw "Empty server in $($package.View)" }
                return $value
            } finally { $key.Dispose() }
        } finally { $class.Dispose() }
    } finally { $view.Dispose() }
}

function Test-ServerPath([string] $registered, [string] $expected) {
    # The dev package only installs on a local, fully qualified Program Files path.
    if ($registered.StartsWith('\\?\', [StringComparison]::Ordinal)) {
        $registered = $registered.Substring(4)
        if ($registered.Contains('/') -or $registered -match '\\\.{1,2}\\') { return $false }
    }
    if ($registered -cnotmatch '^[a-zA-Z]:[\\/]' -or $registered.Contains([char]0)) { return $false }
    return [string]::Equals([IO.Path]::GetFullPath($registered), [IO.Path]::GetFullPath($expected), [StringComparison]::OrdinalIgnoreCase)
}

function Invoke-Registration($package, [bool] $remove) {
    $dll = Join-Path $base "$($package.Arch)\graver_tsf.dll"
    $program = Join-Path $env:windir "$($package.System)\regsvr32.exe"
    $flags = if ($remove) { '/s /u' } else { '/s' }
    $process = Start-Process -FilePath $program -ArgumentList "$flags `"$dll`"" -PassThru -Wait
    if ($process.ExitCode) { throw "$program $flags failed: $($process.ExitCode) ($dll)" }
}

function Remove-Servers([array] $targets) {
    # x86 first. Each DLL rechecks the other view before touching shared TSF state.
    $failures = @()
    for ($i = $targets.Count - 1; $i -ge 0; $i--) {
        $target = $targets[$i]
        try {
            $dst = Join-Path $base "$($target.Arch)\graver_tsf.dll"
            $current = Get-Server $target
            if ($null -eq $current) { throw "COM registration disappeared before removal: $dst" }
            if (-not (Test-ServerPath $current $dst)) { throw "Server changed: $current (expected $dst)" }
            Invoke-Registration $target $true
            if ($null -ne (Get-Server $target)) { throw "COM server still registered: $dst" }
        } catch {
            $failures += "$($target.Arch): $_"
        }
    }
    if ($failures.Count) { throw ($failures -join [Environment]::NewLine) }
}

if ($Action -eq 'Status') {
    foreach ($p in $packages) {
        [pscustomobject]@{ Architecture=$p.Arch; Server=(Get-Server $p); Clsid=$clsid }
    }
    return
}
$targets = @()
foreach ($p in $packages) {
    $dst = Join-Path $base "$($p.Arch)\graver_tsf.dll"
    $current = Get-Server $p
    if ($p.Arch -eq 'x86' -and -not $IncludeX86) {
        if ($null -ne $current) { throw "Found x86 registration: $current. Check both views and use -IncludeX86." }
        continue
    }
    if ($Action -eq 'Install') {
        if ($null -ne $current) { throw "Existing registration: $current. Unregister it first." }
        $src = Join-Path $root "$($p.Source)\graver_tsf.dll"
        if (-not (Test-Path -LiteralPath $src -PathType Leaf)) { throw "Build first: $src" }
    } else {
        if ($null -eq $current) { continue }
        if (-not (Test-ServerPath $current $dst)) { throw "Refusing to unregister: $current (expected $dst)" }
        if (-not (Test-Path -LiteralPath $dst -PathType Leaf)) { throw "Missing registered DLL: $dst" }
    }
    $targets += $p
}
if (-not $targets.Count) {
    Write-Host 'No COM registration found. No TSF changes made.'
    return
}
if (-not $PSCmdlet.ShouldProcess("$base ($($targets.Arch -join ', '))", "$Action Graver COM and zh-CN TSF profile")) { return }
$principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Registration requires an elevated PowerShell. Run the service separately as a normal user.'
}
if ($Action -eq 'Uninstall') {
    Remove-Servers $targets
    Write-Host "Unregistered. Retained files in $base and user data. Sign out to release loaded DLLs."
    return
}

$installed = @()
try {
    foreach ($p in $targets) {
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
        if (-not (Test-ServerPath (Get-Server $p) $dst)) { throw "COM registration mismatch: $dst" }
    }
} catch {
    $failure = $_
    try { Remove-Servers $installed } catch { throw "Install failed: $failure. Rollback failed: $_" }
    throw
}
Write-Host 'Start graver-service as a normal user, then choose Graver in Chinese (Simplified) keyboard settings.'
