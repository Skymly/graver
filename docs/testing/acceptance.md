# 输入验收

测试接口分别为 `Engine::pinyin().handle`、真实命名管道两端、原生 TSF 线程管理器、真实应用。前三者不替代第四者。每批运行 AGENTS.md 四项检查。对齐证据和未确认行为见 [调研](../research/qq-pinyin/overview.md)。

## Graver 独立行为规格

|状态|事件|结果|
|---|---|---|
|未就绪/英文/敏感|普通键|不开始组字；连接未就绪不追补该键|
|空闲中文|小写字母|新组字；未命中仍显示编码|
|组字|左右、插入、Delete、退格|移动编码光标；有已选段时退格先撤销段|
|组字|上下、分号、PgUp/PgDn、减号等号|换亮选/页；越界不循环|
|组字|空格、页内数字、点击|确认全部或保留前段继续；无候选时空格提交原串|
|组字|0|切换单字页，确认首音后保留后续编码；空闲时交还宿主|
|组字|左、右方括号|分别取亮选项首字或末字，不计词频|
|退格删空|连续重复退格|保护正文 500 ms；松开后重按不拦截|
|组字|回车、单独 Shift|提交已选段及剩余原串；Shift 切语言|
|组字|Esc、失焦|取消，不把旧候选写到新上下文|
|任意|Ctrl/Alt|不消耗，不发管道|

## 可复现的分层检查

在 x64 Windows 的普通权限终端中，从仓库根目录运行。桌面用例会创建窗口、切换焦点，需单独运行，不要在日常输入过程中执行。不要对含私人短语或已启用学习的服务跑桌面回放。

```powershell
cargo test -p graver-engine --test pinyin
cargo test -p graver-service --test pinyin_pipe
cargo test -p graver-tsf native_thread_manager
cargo build --locked --release -p graver-service
dotnet fsi tools/settings-test.fsx
```

`settings-test.fsx` 创建独立管道和临时用户目录，跨进程验证设置、短语、词频和重启。默认不记录；开启后选 `shi` 第二项“时”，重启后首选仍为“时”；固定系统首选后“是”仍在首位。关闭后不再学习或调序，清除后重启恢复基础排序。自定义短语、取消、分段与回车提交原文不计入学习。UI Automation 另测启用、读取 1 个词、取消清除、确认清除至 0。[设置](settings-144dpi.png)和[短语](phrases-144dpi.png)均为 144 DPI。

脚本还验证 `shuruf` 补全“输入法”不计频、翻页和移动亮选不计频、两次“时”优先于后来一次“是”，以及临时设置和短语主文件损坏后的恢复标记、可用短语与默认关闭学习。可指定已解压的可信开发包验证同样六次启动：`dotnet fsi tools/settings-test.fsx -- "解压目录\app\graver-service.exe"`。

先在**默认管道空闲**时运行 `cargo test -p graver-tsf rich_edit_service_restart -- --ignored --nocapture`。它自行启动无用户配置的 Release 服务，只停止自己的子进程。RichEdit 有预编辑 `n` 时停服，下一键 `i` 在预判、分发都交还宿主，候选隐藏，`n` 留在控件中，不补发 `i`。重启后继续上屏“你好”。另检查测试线程的 Ctrl、Alt、CapsLock、Shift 组合、独按与空闲数字。未测在途写入中断。

在没有其他 Graver 进程的交互测试桌面，从**单独的普通终端**以临时目录启动服务，结束后用 Ctrl+C 停止该服务并关闭该终端：

```powershell
$env:LOCALAPPDATA = Join-Path $env:TEMP ("Graver-desktop-" + [guid]::NewGuid())
.\target\release\graver-service.exe
```

在原终端分别运行以下用例，不能用 `--ignored` 的合计结果代替逐项记录：

|入口|本机结果与边界|
|---|---|
|`cargo test -p graver-tsf rich_edit_from_com_sink -- --ignored --nocapture`|通过。线程局部注册，直接调用 `ITfKeyEventSink`，经真实管道和 TSF 编辑会话读回 RichEdit 正文，覆盖逐键、15 键连打、选词、失焦、重复退格和密码框。没有经过系统按键管理器。|
|`cargo test -p graver-tsf native_rich_edit_composition -- --ignored --nocapture`|失败。相同的局部注册和控件，`TestKeyDown` 在 N 返回 `S_OK` 但 `eaten=false`。`GetForeground` 为 Graver；当前键盘类别的 profile 仍是另一输入法。切换消息泵读取方法未解决。|
|`cargo test -p graver-tsf installed_rich_edit_composition -- --ignored --nocapture`|未运行。需先按下节实装、启用中文键盘。此用例不注册局部类工厂或直接调用 sink，检查键盘类别和实际激活的 GUID。仍非物理输入。|

将 `--target i686-pc-windows-msvc` 放在 `cargo test` 后可在 x64 Windows 上启动 32 位测试程序，服务仍用 x64。两种位宽分别实测：`rich_edit_service_restart` 和 `rich_edit_from_com_sink` 通过，`native_rich_edit_composition` 均在首键失败。两者均未运行已装 DLL 用例，不表示 32 位第三方应用通过。

`.\tools\capture-panel.ps1 -OutputPath <新文件.png>` 仅捕获测试进程的候选窗。分别用默认配置和设置页保存的竖排 9 项（追加 `-VerticalNine`）运行。已取得 [横排](candidates-96dpi.png) 和 [九项竖排](candidates-vertical-96dpi.png)，后者 214×304，窗口报告 96 DPI。向窗口发送点击消息选第九项“十”，焦点保持在 RichEdit。截图不能证明跨屏缩放或物理鼠标行为。

## 开发包

`rustup target add i686-pc-windows-msvc` 后运行 `.\tools\package-dev.ps1`，无需管理员权限。按[包内说明](../../tools/package-readme.md)完整解压。已在含空格的目录运行[本机服务页](service-144dpi.png)并验证 `--start-service` 静默冷启动、重复启动复用同一 PID、重启读取短语。使用真实文件选择器导出 `grv=1,刻字，Graver`，导入含 `ni=1,测试短语` 的草稿、保存、重读，两条编码在管道选 1 均返回预期文本。未写入登录启动项，未验证重登启动。

## 系统安装与现场验收（未实测）

1. x64 普通终端运行 `cargo build --release -p graver-service -p graver-tsf`。可选 `rustup target add i686-pc-windows-msvc`、`cargo build --release -p graver-tsf --target i686-pc-windows-msvc`。检查 `.\tools\dev-ime.ps1 Status` 和 `.\tools\dev-ime.ps1 Install -WhatIf`。不要在不信任的构建上提权。
2. 在可恢复的 Windows 测试机上，以管理员运行 `.\tools\dev-ime.ps1 Install`，双架构追加 `-IncludeX86`。复制 DLL 至 Program Files 后调用匹配位宽的 regsvr32。不要以管理员启动常驻服务。普通用户执行 `.\target\release\graver-service.exe`。系统设置→时间和语言→简体中文→语言选项→添加键盘→Graver；Win+Space 选择。列表找不到时查注册视图、语言、架构、签名策略、注销重登；不改安全策略或管道权限。
3. 打开全新记事本，用物理键逐个输入 n/i/h/a/o，检查预编辑、五项以内候选、第一项“你好”，空格后正文只含一次“你好”，再分别测试数字 1 和鼠标。连续输入中国、输入法、今天天气很好；测试 `shi` 上下和翻页、首尾边界、Esc、退格、空格、Ctrl+C/V、独按 Shift 后英文。切换文档、关闭服务、重启服务，核对焦点、旧回复、不丢键。记录系统 build、应用版本/位宽、词库摘要、DPI、步骤、实际文本和裁剪图（无私人内容）。
4. 切回原键盘，退出测试服务，管理员运行 `.\tools\dev-ime.ps1 Uninstall`（安装时用了 `-IncludeX86` 则此处也用）。确认两个视图和键盘列表，重登释放 DLL。脚本只注销，不删除文件、用户数据或其他输入法。不是正式安装器。

## 兼容性

尚未验证：Windows 10 和 Windows 11 真实宿主，记事本、Edge、Chrome、Firefox、VS Code、Visual Studio、Terminal、Word、Excel、PowerPoint、微信、QQ、Electron、Win32 Edit、WPF、WinUI、Avalonia 的 x86/x64。逐个跑第 3 步并补两屏负坐标、125/150/200%、全屏、休眠、长按、密码框、打开文件对话框、Word 拖标尺、连续切换及停服。禁止由可构建推断兼容。
