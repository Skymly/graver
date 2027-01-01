#Requires -Version 7.3
# Verify a local package-dev build without loading TSF or running the registration script.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Archive,
    [string] $Python = 'python'
)

$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess -or $env:PROCESSOR_ARCHITECTURE -ne 'AMD64') {
    throw 'Verify on x64 Windows with 64-bit PowerShell.'
}
$root = Split-Path -Parent $PSScriptRoot
$zip = (Resolve-Path -LiteralPath $Archive).ProviderPath
if (!(Test-Path -LiteralPath "$root\Graver.UI\bin\Debug\net10.0\Graver.UI.dll" -PathType Leaf)) {
    throw 'Run dotnet build Graver.slnx before verifying the package.'
}

$verify = @'
import filecmp, hashlib, re, shutil, stat, struct, sys, zipfile
from pathlib import Path

def require(condition, message):
    if not condition:
        raise SystemExit(message)

def verify_dll(path, arch, machine, magic):
    image = path.read_bytes()
    def read(fmt, offset):
        return struct.unpack_from('<' + fmt, image, offset)

    pe, = read('I', 0x3c)
    signature, actual, count, size, flags = read('4sHH12xHH', pe)
    opt = pe + 24
    directory = 112 if magic == 0x20b else 96
    require(image[:2] == b'MZ' and signature == b'PE\0\0' and flags & 0x2000 and
            actual == machine and read('H', opt)[0] == magic and size >= directory + 8 and
            read('I', opt + directory - 4)[0] > 0, f'Expected an {arch} PE DLL: {path}')
    # RVA, SizeOfRawData and PointerToRawData from each IMAGE_SECTION_HEADER.
    sections = [read('III', opt + size + 40 * i + 12) for i in range(count)]
    def offset(rva, length):
        for start, length_on_disk, raw in sections:
            if start <= rva and rva + length <= start + length_on_disk and raw + length_on_disk <= len(image):
                return raw + rva - start
        raise SystemExit(f'Invalid export RVA in {path}: {rva:#x}')

    export, length = read('II', opt + directory)
    require(export and length >= 40, f'Missing export directory in {path}')
    nfunc, nname, functions, names, ordinals = read('5I', offset(export, 40) + 20)
    functions = offset(functions, 4 * nfunc)
    names = offset(names, 4 * nname)
    ordinals = offset(ordinals, 2 * nname)
    required = {'DllCanUnloadNow', 'DllGetClassObject', 'DllRegisterServer', 'DllUnregisterServer'}
    found = set()
    for i in range(nname):
        pos = offset(read('I', names + 4 * i)[0], 1)
        name = image[pos:image.index(b'\0', pos)].decode('ascii')
        if name in required:
            index, = read('H', ordinals + 2 * i)
            require(index < nfunc, f'Invalid ordinal for {name} in {path}')
            address, = read('I', functions + 4 * index)
            require(address and not export <= address < export + length, f'Null or forwarded {name} in {path}')
            offset(address, 1)
            found.add(name)
    require(found == required, f'Missing exports in {path}: {sorted(required - found)}')
    print(f'{arch} ({actual:#06x}): {", ".join(sorted(found))}')

require(sys.version_info[:2] == (3, 12), 'Specify a Python 3.12 interpreter with -Python.')
root, archive, output = map(Path, sys.argv[1:])
require(re.fullmatch(r'Graver-dev-[0-9]{8}-[0-9]{6}\.zip', archive.name), 'Expected the original package-dev ZIP name.')
stage = root / 'target' / archive.stem
require(stage.is_dir() and not stage.is_symlink() and not stage.is_junction(), f'Missing or linked staging directory: {stage}')

# Only the matching repository stage supplies destination paths. CreateFromDirectory also stores empty directories.
staged = {}
for file in stage.rglob('*'):
    require(not file.lstat().st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT, f'Linked staged item: {file}')
    if not file.is_dir() or not any(file.iterdir()):
        staged[file.relative_to(stage).as_posix() + ('/' if file.is_dir() else '')] = file

with archive.open('rb') as stream:
    digest = hashlib.file_digest(stream, 'sha256').hexdigest().upper()
    stream.seek(0)
    with zipfile.ZipFile(stream) as package:
        items = package.infolist()
        seen = set()
        for item in items:
            name = item.orig_filename
            require(name == item.filename and name in staged and '\\' not in name and ':' not in name and
                    all(part and not part.endswith(('.', ' ')) for part in name.removesuffix('/').split('/')),
                    f'Unsafe or unexpected ZIP entry: {name!r}')
            key = name.casefold()
            require(key not in seen, f'Duplicate ZIP entry: {name!r}')
            seen.add(key)
            mode = stat.S_IFMT(item.external_attr >> 16)
            require(mode in (0, stat.S_IFDIR if item.is_dir() else stat.S_IFREG) and
                    not item.external_attr & stat.FILE_ATTRIBUTE_REPARSE_POINT, f'Linked or special entry: {name!r}')
            expected = 0 if item.is_dir() else staged[name].stat().st_size
            require(item.file_size == expected, f'Uncompressed size differs from stage: {name}')
        require(len(items) == len(staged), 'ZIP is missing staged entries.')
        bad = package.testzip()
        require(bad is None, f'CRC failed: {bad!r}')
        for item in items:
            file = staged[item.filename]
            dest = output / file.relative_to(stage)
            if item.is_dir():
                dest.mkdir(parents=True)
                continue
            dest.parent.mkdir(parents=True, exist_ok=True)
            with package.open(item) as src, dest.open('xb') as dst:
                shutil.copyfileobj(src, dst)
            require(filecmp.cmp(file, dest, shallow=False), f'Content differs from stage: {file}')

print(f'ZIP: {archive} ({len(items)} entries; CRC and stage match)\nSHA256: {digest}')
for name in ('Graver.UI.exe', 'Graver.UI.dll', 'Graver.UI.runtimeconfig.json', 'Graver.UI.deps.json', 'coreclr.dll'):
    require((output / 'app' / name).stat().st_size, f'Missing or empty UI file: {name}')
notice = root / 'crates/graver-engine/data/NOTICE.txt'
references = {
    'NOTICE.txt': notice, 'DICTIONARY-NOTICE.txt': notice,
    'README.md': root / 'tools/package-readme.md', 'tools/dev-ime.ps1': root / 'tools/dev-ime.ps1',
    'app/graver-service.exe': root / 'target/release/graver-service.exe',
    'tsf/x64/graver_tsf.dll': root / 'target/release/graver_tsf.dll',
    'tsf/x86/graver_tsf.dll': root / 'target/i686-pc-windows-msvc/release/graver_tsf.dll',
}
for name, reference in references.items():
    require(reference.stat().st_size and filecmp.cmp(output / name, reference, shallow=False), f'Build mismatch: {name}')
print('UI present; both notices, README, tool, service and TSF match repository files.')
verify_dll(output / 'tsf/x64/graver_tsf.dll', 'x64', 0x8664, 0x20b)
verify_dll(output / 'tsf/x86/graver_tsf.dll', 'x86', 0x014c, 0x10b)
'@

$work = [IO.Directory]::CreateTempSubdirectory('Graver verify ')
try {
    $bundle = Join-Path $work.FullName 'bundle'
    Write-Host "Extraction: $bundle"
    $verify | & $Python -I -S -B -X utf8 - $root $zip $bundle
    if ($LASTEXITCODE) { throw "Package verification failed ($LASTEXITCODE); replay skipped." }

    $service = Join-Path $bundle 'app\graver-service.exe'
    $dotnet = Get-Command dotnet.exe -CommandType Application -TotalCount 1
    $start = [Diagnostics.ProcessStartInfo]::new($dotnet.Source)
    $start.UseShellExecute = $false
    $start.WorkingDirectory = $root
    foreach ($arg in 'fsi', 'tools/settings-test.fsx', '--', $service) { $start.ArgumentList.Add($arg) }
    $profileDir = $work.CreateSubdirectory('test data').FullName
    foreach ($key in 'TEMP', 'TMP', 'HOME', 'USERPROFILE', 'LOCALAPPDATA', 'APPDATA', 'DOTNET_CLI_HOME') {
        $start.Environment[$key] = $profileDir
    }
    $start.Environment['NUGET_PACKAGES'] = Join-Path $profileDir 'packages'
    $start.Environment['DOTNET_CLI_TELEMETRY_OPTOUT'] = '1'
    $start.Environment['DOTNET_CLI_WORKLOAD_UPDATE_NOTIFY_DISABLE'] = '1'
    $start.Environment['DOTNET_GENERATE_ASPNET_CERTIFICATE'] = 'false'
    $start.Environment['DOTNET_ADD_GLOBAL_TOOLS_TO_PATH'] = 'false'
    $process = [Diagnostics.Process]::Start($start)
    try {
        $process.WaitForExit()
        if ($process.ExitCode) { throw "Settings replay failed ($($process.ExitCode))." }
        Write-Host "Replay passed: $service"
    } finally { $process.Dispose() }
} finally {
    $work.Delete($true)
    if (Test-Path -LiteralPath $work.FullName) { throw "Cleanup failed: $($work.FullName)" }
    Write-Host "Cleanup passed: removed $($work.FullName)"
}
