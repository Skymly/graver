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

Use Rust 1.98.1 (both MSVC targets), .NET 10 and Python 3.12. The [local checks](AGENTS.md) follow CI order.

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

Choose full Pinyin or one of five double-Pinyin layouts, or edit a layout. Settings cover 11 fuzzy pairs, `gn` correction, 3 to 9 candidates, paging keys, Chinese punctuation, paired marks, full-width characters and traditional output. Try `xiaoCase`, `https://example.org/a?b=1` or `v(12+3)*4/2` in the [offline replays](docs/testing/acceptance.md). In full Pinyin, `v1` through `v9` show symbol groups. Navigate before using a number to select.

`%LOCALAPPDATA%\Graver` stores local plaintext. Use `code=rank,text` for phrases and tab-separated code, word and optional frequency for category dictionaries. You can reorder pinned candidates and delete individual learned entries. Learning is off by default. A JSON transfer replaces settings, phrases, pins and the custom layout, **disables learning**, and excludes learned counts, dictionary packs and startup preferences. Treat the file as private. See [data formats and limits](docs/architecture/overview.md).

## Test Bundle

```powershell
rustup target add i686-pc-windows-msvc
.\tools\package-dev.ps1
dotnet fsi tools/settings-test.fsx
.\tools\verify-package.ps1 -Archive .\target\Graver-dev-YYYYMMDD-HHMMSS.zip
```

Use the ZIP name printed by the build and keep its staging directory. Verification checks CRCs, binary contents, DLL types, COM exports and the [data notice](crates/graver-engine/data/NOTICE.txt), then tests the extracted service. It does not register the DLLs. The x64 Windows bundle is unsigned. Test [registration and removal](tools/package-readme.md), login startup, physical keys and mouse behavior only in a disposable VM. The [matrix](docs/product/feature-parity.md) distinguishes offline checks from host acceptance.

## Do Not

Do not link the composition engine, Serde, or Avalonia into `graver-tsf`. That DLL will be loaded into Notepad, browsers, and games under the host's AppContainer restrictions. Do not spin up an async runtime inside the DLL. Do not weaken the pipe ACL to let AppContainer connect; pass keys back to the host when the pipe is unreachable.
