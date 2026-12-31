# Build an unsigned test bundle. Does not register a keyboard or change login settings.
$ErrorActionPreference = 'Stop'
if (![Environment]::Is64BitProcess -or $env:PROCESSOR_ARCHITECTURE -ne 'AMD64') {
    throw 'Build on x64 Windows with 64-bit PowerShell.'
}
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    cargo build --locked --release -p graver-service -p graver-tsf
    if ($LASTEXITCODE) { throw 'x64 build failed' }
    cargo build --locked --release -p graver-tsf --target i686-pc-windows-msvc
    if ($LASTEXITCODE) { throw 'x86 build failed; check rustup target add i686-pc-windows-msvc' }

    $name = 'Graver-dev-' + (Get-Date -Format 'yyyyMMdd-HHmmss')
    $stage = Join-Path $root "target\$name"
    if (Test-Path -LiteralPath "$stage.zip") { throw "Archive already exists: $stage.zip" }
    New-Item -ItemType Directory -Path $stage | Out-Null
    dotnet publish .\Graver.UI\Graver.UI.fsproj -c Release -r win-x64 --self-contained true `
        -p:DebugType=None -o "$stage\app" --nologo
    if ($LASTEXITCODE) { throw 'Settings publish failed' }
    foreach ($dir in 'tsf\x64','tsf\x86','tools') {
        New-Item -ItemType Directory -Path (Join-Path $stage $dir) | Out-Null
    }
    Copy-Item -LiteralPath .\target\release\graver-service.exe -Destination "$stage\app"
    Copy-Item -LiteralPath .\target\release\graver_tsf.dll -Destination "$stage\tsf\x64"
    Copy-Item -LiteralPath .\target\i686-pc-windows-msvc\release\graver_tsf.dll -Destination "$stage\tsf\x86"
    Copy-Item -LiteralPath .\tools\dev-ime.ps1 -Destination "$stage\tools"
    Copy-Item -LiteralPath .\crates\graver-engine\data\NOTICE.txt -Destination "$stage\NOTICE.txt"
    Copy-Item -LiteralPath .\crates\graver-engine\data\NOTICE.txt -Destination "$stage\DICTIONARY-NOTICE.txt"
    Copy-Item -LiteralPath .\tools\package-readme.md -Destination "$stage\README.md"
    foreach ($file in 'app\Graver.UI.exe','app\coreclr.dll','app\graver-service.exe','tsf\x64\graver_tsf.dll','tsf\x86\graver_tsf.dll') {
        if (!(Test-Path -LiteralPath (Join-Path $stage $file) -PathType Leaf)) { throw "Missing $file" }
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::CreateFromDirectory($stage, "$stage.zip")
    Get-FileHash -LiteralPath "$stage.zip" -Algorithm SHA256 | Format-List Path, Hash
} finally {
    Pop-Location
}
