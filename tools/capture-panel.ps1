# Capture only the popup created by the opt-in integration test, never the desktop.
param([Parameter(Mandatory)][string]$OutputPath, [switch]$VerticalNine)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class PanelImage {
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hwnd, out System.Drawing.Rectangle size);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr dc, uint flags);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hwnd);
}
'@ -ReferencedAssemblies System.Drawing.Primitives

$previous = $env:GRAVER_INSPECT_PANEL
$env:GRAVER_INSPECT_PANEL = if ($VerticalNine) { 'vertical-nine' } else { 'horizontal' }
try {
    cargo test -p graver-tsf rich_edit_from_com_sink -- --ignored --nocapture | ForEach-Object {
        if ($_ -notmatch '^PID=(\d+) HWND=(\d+)$') { Write-Host $_; return }
        $hwnd = [IntPtr]([int64]$Matches[2])
        $owner = [uint32]0
        [void][PanelImage]::GetWindowThreadProcessId($hwnd, [ref]$owner)
        if ($owner -ne [uint32]$Matches[1]) { throw 'Unexpected window owner' }
        $rect = [Drawing.Rectangle]::Empty
        if (![PanelImage]::GetClientRect($hwnd, [ref]$rect)) { throw 'No client area' }
        $bitmap = [Drawing.Bitmap]::new($rect.Width, $rect.Height)
        $graphics = [Drawing.Graphics]::FromImage($bitmap)
        try {
            $dc = $graphics.GetHdc()
            try {
                if (![PanelImage]::PrintWindow($hwnd, $dc, 3)) { throw 'PrintWindow failed' }
            } finally { $graphics.ReleaseHdc($dc) }
            $out = [IO.File]::Open($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputPath), 'CreateNew')
            try { $bitmap.Save($out, [Drawing.Imaging.ImageFormat]::Png) } finally { $out.Dispose() }
            Write-Host "$($rect.Width)x$($rect.Height) $([PanelImage]::GetDpiForWindow($hwnd)) DPI"
        } finally {
            $graphics.Dispose()
            $bitmap.Dispose()
        }
    }
    if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $OutputPath)) { throw 'Panel capture failed' }
} finally { $env:GRAVER_INSPECT_PANEL = $previous }
