# 输入验收

测试接口分别为 `Engine::pinyin().handle`、真实命名管道两端、原生 TSF 线程管理器、真实应用。前三者不替代第四者。每批按 [AGENTS.md](../../AGENTS.md) 顺序执行八项检查，涉及 TSF 时另跑 `cargo test -p graver-tsf --target i686-pc-windows-msvc`。对齐证据和未确认行为见[调研](../research/qq-pinyin/overview.md)。

## Graver 独立行为规格

|状态|事件|结果|
|---|---|---|
|未就绪/英文/敏感|普通键|不开始组字；连接未就绪不追补该键|
|空闲中文、半角|小写字母|新组字；未命中仍显示编码。全拼开头的 `v` 可进入工具模式，双拼不保留此键|
|空闲中文、全角|可打印 ASCII|直接转换全角字母、标点、数字或全角空格，不开始拼音组字|
|中文标点|句点、冒号、引号和括号|数字后保留半角句点和冒号。引号开闭交替；启用配对后回退一个 UTF-16 单元|
|组字|左右、插入、Delete、退格|移动编码光标；有已选段时退格先撤销段|
|组字|上下、分号、PgUp/PgDn、减号等号|默认换亮选或翻页，越界不循环。逗号句点、方括号、Tab 可选；Shift+Tab 向前。禁用物理翻页不禁用面板箭头|
|组字|开启二三选后的分号和单引号|替代亮选和分隔；短页不存在的项不提交。双拼可完成韵母的分号优先成音|
|组字|大写字母、地址前缀、邮箱 @|保留大小写，网址和邮箱空格或回车原文提交，不学习。退格删掉触发字符后恢复候选|
|组字|普通标点|优先按启用的键组执行，否则确认亮选再附标点。切英文、失焦或 Reset 清除引号状态|
|组字|空格、页内数字、点击|确认全部或保留前段继续；无候选时空格提交原串|
|组字|0|切换单字页，确认首音后保留后续编码；空闲时交还宿主|
|组字|左、右方括号|默认分别取亮选项首字或末字，不计词频。与方括号翻页互斥|
|工具模式|`v1` 至 `v9`|显示符号组。数字继续输入，用方向键移动或翻页后按编号选择；回车提交原文，非法输入空格不提交|
|精确词|右键|在原窗口显示适用的固顶、取消固顶和删除词频操作。再次右键或单击空白取消。操作刷新当前页，不上屏|
|明确选择并学习后|3 秒内下一次非重复退格|交还宿主并发送一次撤学通知；删除的是本次新增的一次计数，非基础词|
|退格删空|连续重复退格|保护正文 500 ms；松开后重按不拦截|
|组字|回车、单独 Shift|提交已选段及剩余原串；Shift 切语言|
|组字|Esc、失焦|取消，不把旧候选写到新上下文|
|任意|Ctrl/Alt|不消耗，不发管道|

## 可复现的分层检查

在 x64 Windows 的普通权限终端中，从仓库根目录运行。默认测试不安装键盘。下文标有 `--ignored` 的桌面用例、物理输入与注册类现场检查只在独立 VM 执行，不要连接含私人短语的服务。

```powershell
cargo test -p graver-engine --test pinyin
cargo test -p graver-service --test pinyin_pipe
cargo test -p graver-tsf native_thread_manager
cargo build --locked --release -p graver-service
dotnet fsi tools/settings-test.fsx
```

`settings-test.fsx` 创建独立管道和临时用户目录，跨进程验证设置、短语、词频和重启。默认不记录；开启后选 `shi` 第二项“时”，重启后首选仍为“时”；固定系统首选后“是”仍在首位。关闭后不再学习或调序，清除后重启恢复基础排序。自定义短语、取消、分段与回车提交原文不计入学习。UI Automation 另测启用、读取 1 个词、取消清除、确认清除至 0。[设置](settings-144dpi.png)和[短语](phrases-144dpi.png)均为 144 DPI。

脚本还验证 `shuruf` 补全“输入法”不计频、翻页和移动亮选不计频、两次“时”优先于后来一次“是”，以及临时设置和短语主文件损坏后的恢复标记、可用短语与默认关闭学习。可指定已解压的可信开发包验证同样 15 次启动：`dotnet fsi tools/settings-test.fsx -- "解压目录\app\graver-service.exe"`。

### 2027-01-01 本地证据

|验收面|复跑入口和检查结果|证据不包含|
|---|---|---|
|标点、全角和混输|`cargo test -p graver-engine --test pinyin --test composition`。`nihao.`、`3.14`、`12:30`、`“你好”`、95 个 ASCII、配对、`xiaoCase`、网址、邮箱和 120 键中插撤段通过|物理按键、宿主选区和小数输入|
|键组和模糊音|`--test keys --test fuzzy`。32 种开关组合、两种短页、11 组音对的双向和优先级检查通过；`settings-test.fsx` 验证冲突拒绝与重启|宿主实际收到的快捷键|
|双拼|`--lib shuangpin` 和 `--test double_input` 分开执行。每套 420 音节和 702 个键对对照，另测五种感叹读音、前缀、选段、模糊音和学习。脚本验证五套预设、模板、交换 n/m 后 `mihc`、备份和旧版本拒写|实际桌面键盘布局|
|词库与学习|`--test preferences`、`cargo test -p graver-service --lib`。简繁词级转换、固顶顺序、单删、恢复通过。真实管道注入单调时钟，2999 和 3000 ms 各扣一次，3001 ms 不扣。只有 `.Test.<id>` 进程接受附加的每帧毫秒步长；I/O 超时仍用真实时钟|宿主编辑是否接受、物理退格时序|
|配置包与分类词库|`settings::migration::tests`、`settings::dictionaries::tests`、`settings-test.fsx`。同机不同数据目录间传输，确认关闭学习、四份备份、拒绝坏包、中断恢复和双包热切换|异机传递、真实文件选择器和用户确认操作|
|V 模式|`--test offline_tools`、`pinyin_pipe` 和设置脚本验证数字、人民币、算式、日期、时间及九组符号选词；`v_mode` 单测拒绝溢出、除零和非法闰日|真实按键及符号菜单可视性|
|候选菜单|x64/x86 `panel::tests` 隐藏 HWND 消息检查命中、拖出、换页失效、焦点、激活和绘制恢复。`menu_actions_refresh_a_live_page_without_committing_preedit_or_learning` 与设置脚本验证服务操作和不提交|真实鼠标和跨屏焦点|

表中的 `--test` 和 `--lib` 短写接在 `cargo test -p graver-engine` 后。F# 脚本加载 Debug 程序集，调用真实 ViewModel 和 Release 服务；不是这批设置窗口的桌面自动化。以下 RichEdit 与桌面截图均为**此前批次记录**，本轮未重跑四项桌面用例。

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
|`cargo test -p graver-tsf installed_rich_edit_composition -- --ignored --nocapture`|未运行。仅在独立 VM 实装、启用中文键盘后运行。不注册局部类工厂，不直调 sink，检查键盘类别和实际激活的 GUID。仍非物理输入。|

将 `--target i686-pc-windows-msvc` 放在 `cargo test` 后可在 x64 Windows 上启动 32 位测试程序，服务仍用 x64。两种位宽分别实测：`rich_edit_service_restart` 和 `rich_edit_from_com_sink` 通过，`native_rich_edit_composition` 均在首键失败。两者均未运行已装 DLL 用例，不表示 32 位第三方应用通过。

`.\tools\capture-panel.ps1 -OutputPath <新文件.png>` 仅捕获测试进程的候选窗。分别用默认配置和设置页保存的竖排 9 项（追加 `-VerticalNine`）运行。已取得 [横排](candidates-96dpi.png) 和 [九项竖排](candidates-vertical-96dpi.png)，后者 214×304，窗口报告 96 DPI。向窗口发送点击消息选第九项“十”，焦点保持在 RichEdit。截图不能证明跨屏缩放或物理鼠标行为。

### GRV-006 首键诊断

2026-12-31 审计证据 `evidence/tsf-first-key-diagnosis.txt:19-30`：`with_local_profile` 用 `TF_RP_LOCALTHREAD` 注册线程局部 Profile，没有注册 `GUID_TFCAT_TIP_KEYBOARD`。`GetProfile` 返回 `catid=GUID_NULL`、`dwFlags=0x3`。RichEdit 已获焦，`GetForeground` 指向 Graver，但获焦前后 `GetActiveProfile(TIP_KEYBOARD)` 都指向微软拼音。

|首键 `N` 的入口|返回|Graver `OnTestKeyDown` 命中次数|
|---|---|---|
|`ITfKeystrokeMgr::TestKeyDown`|`S_OK`，`eaten=false`|`hits=0`|
|显式置 `OPENCLOSE=1` 后重试|`S_OK`，`eaten=false`|`hits=0`|
|直接调用 sink 作对照|`S_OK`，`eaten=false`|`hits=1`|

这次按键管理器没有把首键送到 Graver。直调只证明计数器能观察到回调，不证明接键成功。不要为线程局部测试改系统类别，也不能据此判定实装后首键通过或失败。`cargo test -p graver-tsf registration::tests` 只测路径和双视图决策，不接触注册表。

## 开发包

在仓库根目录先运行 `dotnet build Graver.slnx`，用 PowerShell 7.3 以上版本构建并验测。将示例 ZIP 名换成实际文件名，保留同名暂存目录和同次构建的 `target` 文件。`-Python` 可指定 Python 3.12 解释器。

```powershell
.\tools\package-dev.ps1
.\tools\verify-package.ps1 -Archive .\target\Graver-dev-YYYYMMDD-HHMMSS.zip -Python python
```

2027-01-01 提交前的 `Graver-dev-20270101-025719.zip` 共 245 项，CRC 与逐文件对比通过。`NOTICE.txt`、`DICTIONARY-NOTICE.txt` 均与数据声明一致。按 PE 字节解析得到 x64 `0x8664`、x86 `0x014c`，均有 `DllCanUnloadNow`、`DllGetClassObject`、`DllRegisterServer`、`DllUnregisterServer`。脚本未加载或注册 DLL。解压到含空格临时目录，指定解压服务的 15 次启动回归通过，随后清理目录。不是安装、已安装 UI 或重登测试。

先前批次按[包内说明](../../tools/package-readme.md)完整解压，在含空格的目录运行[本机服务页](service-144dpi.png)并验证 `--start-service` 静默冷启动、重复启动复用同一 PID、重启读取短语。使用真实文件选择器导出 `grv=1,刻字，Graver`，导入含 `ni=1,测试短语` 的草稿、保存、重读，两条编码在管道选 1 均返回预期文本。未写入登录启动项，未验证重登启动。

## 系统安装与现场验收（待独立 VM 实测）

分别使用可还原快照的 Windows 10、Windows 11 x64 独立 VM。仅在 VM 内进行以下检查，包括 `Status` 和 `-WhatIf`，两者也会读取注册表。只对可信构建提权。

按微软的 [TSF 类别定义](https://learn.microsoft.com/windows/win32/tsf/predefined-category-values)和 [IME 兼容要求](https://learn.microsoft.com/windows/apps/develop/input/input-method-editor-requirements)，`GUID_TFCAT_TIP_KEYBOARD` 表示键盘类型，不代表实现了 `TIPCAP`。本开发版仅注册键盘类型。没有托盘集成和相应图标，不声明 `SYSTRAYSUPPORT`；未验证 Windows 应用容器中的管道和候选窗，不声明 `IMMERSIVESUPPORT`；安全模式不启用输入，不声明 `SECUREMODE`。未签名、能力不足或系统策略都可能影响可见性和加载。记录阻断点，不伪报能力，不放宽安全策略或管道权限。

1. 从干净快照分别测 x64 单架构和双架构。在普通终端运行 `cargo build --release -p graver-service -p graver-tsf`。双架构另运行 `rustup target add i686-pc-windows-msvc` 和 `cargo build --release -p graver-tsf --target i686-pc-windows-msvc`。用 64 位 PowerShell 检查 `.\tools\dev-ime.ps1 Status` 和 `.\tools\dev-ime.ps1 Install -WhatIf`。双架构的预演、安装和卸载都追加 `-IncludeX86`。
2. 管理员运行 `.\tools\dev-ime.ps1 Install`。用 `Status` 核对各视图的 `InprocServer32` 指向各自的 DLL。普通用户启动 `.\target\release\graver-service.exe`，在简体中文语言选项中添加 Graver，用 `Win+Space` 选中。记录键盘列表、语言栏和重登后的可见性。
3. 在普通终端运行 `cargo test -p graver-tsf installed_rich_edit_composition -- --ignored --nocapture`。双架构再在 `cargo test` 后加 `--target i686-pc-windows-msvc` 单独运行。确认 `catid=GUID_TFCAT_TIP_KEYBOARD`、Profile 已启用、活动 CLSID 和 Profile GUID 都属于 Graver。记录首键 `N` 的预判、分发、预编辑 `n` 和最终正文。失败时分别留存 HRESULT、`eaten`、活动 Profile 和焦点，不能用直调 sink 代替。
4. 打开全新记事本，用物理键逐个输入 `nihao`。检查预编辑、五项以内候选、第一项“你好”，空格后正文只含一次“你好”。再分别测试数字 1 和鼠标。连续输入中国、输入法、今天天气很好。测试 `shi` 上下和翻页、首尾边界、Esc、退格、空格、Ctrl+C/V、独按 Shift 后英文。切换文档、停服、重启服务，检查焦点、旧回复和丢键。记录系统 build、应用版本和位宽、词库摘要、DPI、步骤、实际文本和无私人内容的裁剪图。
5. 切回原键盘，在设置中移除 Graver，退出测试服务。管理员运行 `.\tools\dev-ime.ps1 Uninstall`。用 `Status` 检查两个视图均无 `InprocServer32`，另查 TSF Profile、键盘类别和重登后的键盘列表。脚本保留 DLL 和用户数据。恢复快照后再测下一组。

### GRV-006 双架构（待独立 VM 实测）

按 [WOW64 视图规则](https://learn.microsoft.com/windows/win32/winprog64/shared-registry-keys)，两个 COM 视图使用同一 CLSID，但 `CTF\TIP` 共享。`Status` 不能证明 TSF 状态。用 VM 内的 TSF 枚举和调试器分别观察以下场景：

- 双架构安装只注册一次 Profile 和键盘类别。脚本先卸 x86，再卸 x64。在两次调用之间确认 x86 COM 已删除，x64 COM 和共享项仍在。最后一个视图卸载后共享项才消失。另从快照验证 DLL 反向卸载顺序，不把仅剩 x86 当作受支持的部署。
- 双架构漏带 `-IncludeX86`、任一视图路径属于其他安装、键值异常或读取被拒时，应报错且不误删。大小写变化和等价绝对路径应通过。中断后带原参数重试，只处理仍存在且归属匹配的视图。确认重复卸载不重复注销共享项。
- 模拟第二架构安装失败、共享项部分已删除和真实权限错误。核对回滚只处理本次新增的注册，失败保留错误和位宽。若两个 COM 视图均不存在，脚本不会接管孤立的 TSF 项，需单独记录并还原快照。

### GRV-008 锁与快速输入（待独立 VM 实测）

在记事本、Edge、Chrome、VS Code、Word、密码框和可控 TSF 宿主中分别记录行为。未观察到拒锁或空选区的宿主标为未覆盖。

- 组字中分别触发 `TF_ES_READ | TF_ES_SYNC` 同步拒锁、`GetSelection` 返回零项和正常折叠光标。记录请求与会话 HRESULT、返回项数、预编辑和后续按键。确认临时失败不误清组字，恢复后不重复提交。未知或敏感上下文不得泄露输入；密码框、禁用和失焦另测。
- 保持预编辑时独按 `Shift`，在异步提交回复前立即连打英文，再快速切回中文。核对提交与后续字符的顺序，不吞键、不重复、不覆盖新文本。另测 `Shift` 组合键、连续切换及在途失焦、停服。

### 离线核心（待独立 VM 实测）

1. 在已安装的 x64 与 x86 宿主中物理输入 `3.14`、`12:30`、`nihao.`、引号、括号和书名号。验证居中后续写、全角数字和标点、切换英文与跨文档重置。复测密码框、拒锁和非美式键盘。
2. 回放含 Shift 和 CapsLock 的混输、URL、邮箱、双拼分号、快捷键禁用和 120 键中插。核对宿主拿到 `Ctrl`、`Alt`，禁用的 Tab 和 PgUp/PgDn 不被消耗。检查 V 模式翻页、编号和鼠标选择。
3. 记录系统焦点和正文。物理右键打开第二项、解固、删除词频，分别验证原页刷新、跨屏缩放、取消和失焦。繁体显示「時」时对照内部简体「时」记录；物理退格分别测试 3 秒内外，不以注入时钟代替。
4. 在两台隔离系统之间移动明文包，验证导入确认、四项内容、学习保持关闭、分类包和登录启动互不迁移。复核真实文件选择器的覆盖和取消。
5. 在同一时钟下采集物理按键至候选首次可见的 P95、持续高频输入、休眠恢复、空闲资源和长稳结果。不得拿[引擎和管道基准](performance.md)相加代替 16 ms 显示指标。

## 兼容性

尚未验证：Windows 10 和 Windows 11 真实宿主，记事本、Edge、Chrome、Firefox、VS Code、Visual Studio、Terminal、Word、Excel、PowerPoint、微信、QQ、Electron、Win32 Edit、WPF、WinUI、Avalonia 的 x86/x64。逐个跑物理键入步骤并补两屏负坐标、125/150/200%、全屏、休眠、长按、密码框、打开文件对话框、Word 拖标尺、连续切换及停服。禁止由可构建推断兼容。
