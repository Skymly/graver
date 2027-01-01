# graver

Graver is a Windows IME with a Rust text service, engine, and IPC workspace and an F# Avalonia settings app.

## Build & Verify

Use Rust `1.98.1` with both MSVC targets from `rust-toolchain.toml`, .NET `10` from `global.json`, and Python `3.12`.
Run these checks from the repository root on x64 Windows. The F# script loads the Debug UI assembly and starts isolated Release service instances.

```powershell
# Matches .github/workflows/check.yml on windows-latest:
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
dotnet build Graver.slnx
cargo build --locked --release -p graver-service -p graver-tsf
cargo build --locked --release -p graver-tsf --target i686-pc-windows-msvc
python -B -X utf8 tools/parity.py
dotnet fsi tools/settings-test.fsx
```

- Local smoke test: run `cargo run -p graver-service` first, then `dotnet run --project Graver.UI`.
- Only test system registration, removal, login startup, and physical typing in a disposable VM. See [acceptance](docs/testing/acceptance.md). A local thread profile lacks the keyboard category. Direct sink tests do not prove first-key routing.

## Architecture & Invariants

- **Engine**: Keep `crates/graver-engine` free of `unsafe` code and Windows dependencies.
- **TSF**: Do not link `graver-engine`, `serde`, Avalonia, or an async runtime into `graver-tsf`. Keep `panic = "unwind"` and catch panics at DLL, COM, and callback boundaries.
- **IPC**: `graver-ipc` owns length-prefixed JSON framing over `\\.\pipe\Graver.<SID>`. Tests append `.Test.<id>`. Clients use anonymous SQOS and check the server identity before writing.
- **Service**: Keep the pipe local and restrict its DACL to the current user. Do not grant access to Everyone or AppContainer.
- **Fixed CLSID**: Both TSF DLLs must use `{91a1da98-cdfb-4d2e-8b83-4a2c18e65adf}`. Do not change it.
- **Input handling**: Keys held with `Ctrl` or `Alt` must pass back to the host application; `unsafe_op_in_unsafe_fn` is warned workspace-wide.

## Conventions

- Commit messages, issues, and PR text: **English**.
- Do not commit or push unless explicitly requested.
