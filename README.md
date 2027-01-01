# Graver

**English** | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md) | [日本語](README.ja.md)

[![CI](https://github.com/Skymly/graver/actions/workflows/check.yml/badge.svg)](https://github.com/Skymly/graver/actions/workflows/check.yml)

Offline Pinyin IME for Windows, in development. Rust provides the TSF front end and composition engine. Settings use F# and Avalonia.

**Not ready for everyday use.** The native RichEdit check passes from the COM key sink through candidate selection and editing. With a thread-local profile the system keystroke manager still rejects the first key. System registration and physical typing in Notepad are unverified. [Evidence and limitations](docs/testing/acceptance.md).

## Layout

| Path | Role |
| --- | --- |
| `crates/graver-engine` | Composition sessions, Windows-independent |
| `crates/graver-ipc` | Length-prefixed framing and JSON protocol |
| `crates/graver-service` | Per-user resident session process (not a Windows service) |
| `crates/graver-tsf` | TSF DLL loaded by host applications (not yet registered) |
| `Graver.UI` | Settings window |

The text service CLSID is fixed in `crates/graver-tsf`. Do not change it before registration is complete. The per-user pipe is `\\.\pipe\Graver.<SID>`. Test instances append `.Test.<id>`.

## Build

Requires Rust 1.98 and .NET 10.

```powershell
cargo test --workspace
dotnet build Graver.slnx
```

## Smoke Run

Use separate non-elevated terminals. Settings load automatically. This does not install a keyboard.

```powershell
cargo run -p graver-service
dotnet run --project Graver.UI
```

Each connection has its own composition. TSF selects `start_pinyin`; older clients keep `latin-buffer`. `Ctrl` and `Alt` combinations pass through. The pipe is restricted to the current user and rejects remote clients.

Settings control 3–9 candidates, orientation, fuzzy initials, `gn` correction and optional frequency learning (off by default). Custom phrases use `code=rank,text`. Settings, phrases, their backups and optional word counts are local plaintext in `%LOCALAPPDATA%\Graver`. Resetting settings does not delete phrases or counts.

## Test Bundle

```powershell
rustup target add i686-pc-windows-msvc
.\tools\package-dev.ps1
dotnet fsi tools/settings-test.fsx
```

On x64 Windows the unsigned `target\Graver-dev-*.zip` includes the runtime, settings, service, x64/x86 DLLs and [dictionary notice](crates/graver-engine/data/NOTICE.txt). Extract it and open `app\Graver.UI.exe` → 本机服务 → 启动并连接. Login startup is opt-in. [Registration and removal](tools/package-readme.md) are separate administrator steps on a test machine. There is no signed installer, in-place upgrade or full QQ Pinyin parity. See the [feature matrix](docs/product/feature-parity.md).

## Do Not

Do not link the composition engine, Serde, or Avalonia into `graver-tsf`. That DLL will be loaded into Notepad, browsers, and games under the host's AppContainer restrictions. Do not spin up an async runtime inside the DLL. Do not weaken the pipe ACL to let AppContainer connect; pass keys back to the host when the pipe is unreachable.
