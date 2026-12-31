# Graver

[English](README.md) | **简体中文** | [繁體中文](README.zh-TW.md) | [日本語](README.ja.md)

[![CI](https://github.com/Skymly/graver/actions/workflows/check.yml/badge.svg)](https://github.com/Skymly/graver/actions/workflows/check.yml)

开发中的 Windows 离线拼音输入法。TSF 入口和组字引擎用 Rust，设置界面用 F# 和 Avalonia。

**尚不适合作为日常输入法。** 从 COM 按键接口到候选和编辑的原生 RichEdit 测试已通过；线程局部配置下，系统按键管理器仍拒绝首键。尚未验收系统注册、记事本物理输入。见[验收证据和限制](docs/testing/acceptance.md)。

## 布局

| 路径 | 角色 |
| --- | --- |
| `crates/graver-engine` | 组字会话，不依赖 Windows |
| `crates/graver-ipc` | 长度前缀帧和 JSON 协议 |
| `crates/graver-service` | 用户会话里的常驻进程，不是 Windows 服务 |
| `crates/graver-tsf` | 供宿主加载的 TSF DLL，目前未注册 |
| `Graver.UI` | 设置窗口 |

文本服务的 CLSID 固定在 `crates/graver-tsf`。注册完成之前不要改它。每个用户的管道名为 `\\.\pipe\Graver.<SID>`，测试实例追加 `.Test.<id>`。

## 构建

需要 Rust 1.98 和 .NET 10。

```powershell
cargo test --workspace
dotnet build Graver.slnx
```

## 试运行

分别在两个普通权限终端运行，设置窗口自动读取。此操作不安装键盘。

```powershell
cargo run -p graver-service
dotnet run --project Graver.UI
```

每个管道连接有自己的组字会话。TSF 选择 `start_pinyin`，旧客户端保留 `latin-buffer`。按住 Ctrl 或 Alt 的键交还宿主。管道只授予当前用户，并拒绝远程客户端。

设置支持每页 3–9 项、横竖排、平翘舌模糊音、`gn` 纠错和默认关闭的词频学习。自定义短语格式为 `编码=位置,文本`。设置、短语、各自的备份和可选词频以明文存放在 `%LOCALAPPDATA%\Graver`。恢复默认设置不会删除短语和词频。

## 开发包

```powershell
rustup target add i686-pc-windows-msvc
.\tools\package-dev.ps1
dotnet fsi tools/settings-test.fsx
```

在 x64 Windows 上生成未签名的 `target\Graver-dev-*.zip`，包含运行时、设置、服务、x64/x86 DLL 和[词库声明](crates/graver-engine/data/NOTICE.txt)。解压后打开 `app\Graver.UI.exe` → 本机服务 → 启动并连接。登录启动需主动开启。另在测试机按[开发包说明](tools/package-readme.md)以管理员权限注册或注销。尚无签名安装器、原地升级，也未全面对齐 QQ 拼音，见[功能矩阵](docs/product/feature-parity.md)。

## 不要做的事

不要把引擎、Serde 或 Avalonia 链进 `graver-tsf`。这个 DLL 会被加载进记事本、浏览器和游戏，还要承受宿主的 AppContainer 限制。不要在 DLL 里启动 async runtime。不要为了让 AppContainer 连上管道而放宽 ACL；连不上时交还按键。
