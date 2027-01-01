# 工作记录

## 2027-01-01 离线核心第二轮

本轮从审计分支 `683d50e` 建立本地 `feat/ime-core-wave2`。没有安装或注销输入法，没有运行登录启动、物理键入或注册表测试。四项需要交互桌面的 Rust 测试仍显式忽略。**未验证系统首键路由，不作为日常可用声明。** 下方 2026 年的记录保留原实验条件和失败结果。

|批次|工作内容|工作区通过数（新增）|i686 TSF 通过数|
|---|---|---:|---:|
|0 `683d50e`|原分支基线、八项门禁和五轮测量|96|未单列|
|1 `b3c4a8a`|中文标点、数字例外、全角、配对偏移|121 (+25)|57|
|2 `84b37ab`|网址、邮箱、混输、百键编辑和词典前缀剪枝|134 (+13)|59|
|3 `e3a0ab0`|五组翻页键、二三选、冲突拒绝、11 组模糊音|153 (+19)|64|
|4 `e28da9e`|五套双拼、完整音节回放、自定义编辑及恢复|178 (+25)|65|
|5 `3c124b5`|词级繁体、固顶、单删和 3 秒撤学|207 (+29)|68|
|6 `d1c396f`|迁移包、分类词库、离线 V 模式|238 (+31)|71|
|7 本次更新|右键操作、扩充基准、开发包校验、验收矩阵|247 (+9)|77|

工作区通过数不重复计入 i686 和 F# 场景。`settings-test.fsx` 以 15 个隔离服务进程覆盖 UI 命令、快照、迁移和重启。开发包验测另在含空格路径运行同一脚本。来源和限制见[架构](../architecture/overview.md)，可复跑步骤见[验收](../testing/acceptance.md)。

[矩阵](../product/feature-parity.md)共 152 项。`Verified` 从 7 增至 14，核心从 7/92 增至 10/92。新增 `PY13`、`DIC06`、`DIC14`、`ADV03` 至 `ADV06`，仅限自定义方案、词库管理和离线计算。另 18 项本轮目标保留 `Partial`，包括仅在同机隔离目录验证的 `SET03`。不将隐藏窗口消息、直接 COM 调用或管道回放计作真实宿主验收。原 20 条语料首选 19、首页 20；另 69 条新语料首选 41、首页 69，详见[五轮实测](../testing/performance.md)。

## 历史批次

2026-12-28，`main` 初始工作区干净，HEAD `f20b9ca`。Windows NT 10.0.26300 x64 交互式非管理员；rustup 按仓库拉取 1.98.1 MSVC，.NET SDK 10.0.303；另装 i686 标准库。原始 fmt、Clippy `-D warnings`、workspace 测试 54/54（17+5+8+24）、`dotnet build Graver.slnx` 零警告零错误。拉取 Rust 依赖一次 TLS 重试后成功。

基线：Engine 为 latin-buffer，PinyinMin 独立 4 词。每管道一线程一会话，v1 帧限 1 MiB，当前用户 DACL、拒远程有真管道测试。TSF 类工厂可创建，但注册/注销 E_NOTIMPL、卸载恒 S_OK、NOQUERY 取不到范围、候选丢弃、预判漏数字、焦点不清理、掉线不重连、同步等待读写、响应未校对 id。F# 仅探测且使用管道不支持的超时属性和子串判断。CI 只覆盖 x64 Debug。

M0：已查官网、30 条 PC 日志、经典六章及候选/属性原图，未黑盒运行 QQ。下一步 SYS、PY、KEY、CAN 纵向联调。需管理员做系统注册，未取得发行签名。无记事本或其他真实宿主通过记录。

M1/M2 批次一（PY01–08、KEY01–10、CAN01–04、DIC01、QA01）：离线转换 390436 行，构建时索引，逐键候选、全拼/首字母/部分混合、整句、分段、分页、编辑已接通 `start_pinyin`。三项引擎回放与 TSF 客户端→实际安全管道→服务的 `pinyin_pipe` 通过。`nh` 原首屏无“你好”，增加常用字先验后通过。实现原生窗口、TSF 非阻塞管道分发、注册导出、双架构开发脚本。现场安装未执行；原生线程管理器测试用应用 id 激活时报 E_INVALIDARG，正在核对 TIP id。不能据此宣称宿主可用。

批次二（SYS01–09、QA03/04）：错误定位为手动调用 TIP.Activate 时 `AdviseKeyEventSink` 被系统拒绝，传应用 id 或按 CLSID 查询的 id 均失败。将测试改为本线程 COM 类工厂、`TF_RP_LOCALTHREAD`、系统 `ActivateProfile`，两次 `GetForeground` 均为 Graver CLSID，完成线程停用和本线程注销。该测试**不是**系统安装或文字上屏。Windows 11 专业版 26300，i7-12700。x64、x86 Release DLL 已构建；`Status` 两视图均空，`Install -IncludeX86 -WhatIf` 通过，未提权。下一优先：设置与引擎联动、窗口截图、管道基准和完整 CI。系统安装和真实记事本物理输入仍待有权限的测试机。

批次三（SET01/02、CAN05/06、PY09/10）：补齐 Avalonia `UsePlatformDetect()`；原入口可构建却在启动时报 `No runtime platform services configured`。Windows 11 x64，144 DPI，`cargo run -p graver-service` 使用独立 LOCALAPPDATA，`dotnet run --project Graver.UI --no-restore`，UI Automation 在窗口内启用竖排和 gn 纠错、保存、重新读取、恢复默认均成功。`dotnet fsi tools/settings-test.fsx` 实跑三个隔离服务进程，同一输入连接上检查 shi 五/三项、方向字段、gognping/公平、zongguo/中国、拒绝 10 项、重启和复原后再重启。Rust 61 个测试、严格 Clippy、.NET 构建通过。此轮未实测 TSF 竖排绘制或真实应用。

批次四（SYS02/03、CAN01/03/08）：`rich_edit_from_com_sink` 从真实 `ITfKeyEventSink` 接口调用，经线程池、管道、服务、TSF 编辑会话，在系统 RICHEDIT50W 控件中逐键读回 nihao、空格后「你好」、zhongguo1 后「你好中国」、Esc 未删正文、翻页往返与点击首候选得到「你好中国是」，焦点未离开控件。**独立的** `native_rich_edit_composition` 在同样线程局部注册和前台 CLSID 下，`ITfKeystrokeMgr::TestKeyDown` 对首键 N 返回 false，未到达按键 sink；局部 profile 类别为 GUID_NULL，不能推定原因。直接投递窗口消息只得到 `nihao `。均不是记事本物理输入，必须保留失败记录并在注册机复测。

批次五（DIC03/04/07/09–11/13）：引擎按精确码合入本地短语，服务使用独立文件、不可变快照、版本冲突保护和上一版备份。设置页 UI Automation 保存 `grv=1,刻字，Graver` 并重读；独立真实管道输入 grv 再按 1 得到「刻字，Graver」，非法行显示行号，未修改已保存版本。`settings-test.fsx` 覆盖冲突、去重、重启、配置复原不清词和删除后重启。文件选择器导入导出尚未现场验证。Rust 62 通过，另有两项需交互桌面的显式测试，如批次四分别记录。下一步：可关学习及清除、输入故障保护、独立兼容验证。

批次六（DIC02/05/12、SET05）：`dotnet fsi tools/settings-test.fsx` 五次独立服务启动通过。默认不学习，开启后明确选择 `shi` 第二项“时”提升首选、重启保留、固定“是”、关闭不调序、清除后重启复原。回车原文、取消、分段和短语未被计入。UI Automation 操作学习、固定、取消清除仍为 1、确认清除变为 0。见[本地数据说明](../architecture/overview.md)。

批次七（KEY13/15、CAN01/03–08、QA03、SYS02/03/05）：`yy` 加 0 进入单字页，`ni'hao` 可选“你”后继续，`tanhuan` 取“瘫”或“痪”。RichEdit 直接 COM 接口通过 15 键连打、重复退格 500 ms 保护、在途切密码框、横排与竖排点击。**系统按键管理器用例仍失败**：N 键 `TestKeyDown` 返回 `S_OK` 但未接受，`GetActiveProfile(GUID_TFCAT_TIP_KEYBOARD)` 为 `81D4E9C9-…`，而 `GetForeground` 为 Graver；没有证明注册后必然正常。新增已装 DLL 专用用例，未运行。见[验收步骤及截图](../testing/acceptance.md)。

批次八（SYS06/09/10/12、DIC09/10、QA04）：`package-dev.ps1` 构建自包含未签名开发包。检查 ZIP 完整性、x86/x64 PE 位宽和包内容；含空格路径解压、UI 启动、重复启动复用原进程、静默启动和短语重读通过。Windows 文件选择器导出、合并导入、保存后真实管道 `grv` 与 `ni` 均提交对应短语。未写入登录启动项，安装仅执行 `Status` 和 `Install -IncludeX86 -WhatIf`。64 个默认 Rust 测试、格式、严格 Clippy、.NET 构建通过，三项交互测试另记。CI 已增加双位宽 Release、跨进程与矩阵检查，未据此声称远端 CI 通过。[性能复测](../testing/performance.md)与[功能矩阵](../product/feature-parity.md)分开记录。

批次九（SYS04/09、KEY07/16/18、CHR14、QA03、DIC13、SET05）：新增停服、重连和损坏恢复的可复现回归。原有管道句柄在服务退出后仍被判为在线，Shift 在断线或密码框中会切换语言，损坏配置回退时旧备份会重新开启学习。现在检查空闲管道是否仍连接，保留原预编辑而不补发被交还的键，语言切换检查就绪状态与输入范围；损坏配置恢复时强制关闭学习。短语主文件损坏后读回上一版并能选词。x86/x64 的 `rich_edit_service_restart` 与 `rich_edit_from_com_sink` 均通过，`native_rich_edit_composition` 均在 N 失败。`installed_rich_edit_composition` 未运行。

批次十（PY02/03/16/18）：补全 `shuruf`、`bei'jing'dax`、`ni'ha`、`xi'a`、`zhonghuarenmingongh`，保留 `xian` 和 `xi'an` 的不同首选。固定语料 19/20 首选、20/20 首页，详见[测量范围](../testing/performance.md)。`cargo fmt --all -- --check`、严格 Clippy、`cargo test --workspace`（65 通过，4 项桌面测试默认忽略）、`dotnet build Graver.slnx`（0 警告、0 错误）通过。重新生成双位宽开发包，校验 ZIP、DLL 的机器类型和四个导出、与本地 Release 的文件哈希。解压后的服务及仓库 Release 各运行一遍六次启动的 `settings-test.fsx`，两者通过。未在系统中注册、卸载或执行记事本物理输入。
