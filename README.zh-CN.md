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

使用 Rust 1.98.1（两个 MSVC 目标）、.NET 10 和 Python 3.12。[本地门禁](AGENTS.md)与 CI 顺序一致。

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

设置可选全拼、小鹤、微软 2003、自然码、搜狗、智能 ABC 或自定义双拼。支持每页 3 至 9 项、横竖排、11 组模糊音、`gn` 纠错、翻页键、二三选、中文标点、全角、配对和繁体输出。离线回放覆盖 `xiaoCase`、`https://example.org/a?b=1` 和百键长句。全拼下 `v(12+3)*4/2` 得到 `30`，`v1` 至 `v9` 显示符号组，移动亮选或翻页后再用数字选符号。

`%LOCALAPPDATA%\Graver` 使用本地明文。短语用 `编码=位置,文本`，分类词库每行用 Tab 分隔全拼编码、词面和可选频次。可移动固顶项和单删学习记录。学习默认关闭。JSON 迁移包会替换设置、短语、固顶和自定义双拼，**导入后关闭学习**，不含词频、分类词库或启动项。迁移包可能包含私人短语，见[数据格式和限制](docs/architecture/overview.md)。

## 开发包

```powershell
rustup target add i686-pc-windows-msvc
.\tools\package-dev.ps1
dotnet fsi tools/settings-test.fsx
.\tools\verify-package.ps1 -Archive .\target\Graver-dev-YYYYMMDD-HHMMSS.zip
```

将示例 ZIP 名替换成构建输出，保留同名暂存目录。验测检查 CRC、文件内容、两种 DLL 的机器类型和 COM 导出、[词库声明](crates/graver-engine/data/NOTICE.txt)，再运行解压出的服务，不注册 DLL。开发包未签名，登录启动、[安装卸载](tools/package-readme.md)、物理按键和鼠标只在可还原的独立 VM 验收，见[功能矩阵](docs/product/feature-parity.md)。

## 不要做的事

不要把引擎、Serde 或 Avalonia 链进 `graver-tsf`。这个 DLL 会被加载进记事本、浏览器和游戏，还要承受宿主的 AppContainer 限制。不要在 DLL 里启动 async runtime。不要为了让 AppContainer 连上管道而放宽 ACL；连不上时交还按键。
