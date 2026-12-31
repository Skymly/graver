# 功能对齐矩阵

[证据索引](../research/qq-pinyin/overview.md)：H1–6 历史、L 版本日志、A 账号帮助、W [Windows TSF](https://learn.microsoft.com/windows/win32/tsf/text-service-registration)，? 无可靠 PC 结论，G 为 Graver 工程要求并非 QQ 行为。模块即 ID 前缀。位置 E=graver-engine，S=graver-service，T=graver-tsf，I=graver-ipc，U=Graver.UI，B=tools。位置为模块落点，不代表文件已经实现。缺口“全”表示目标全部待做。验收包括目标列；输入体验必须实机，仅测试后端记 Partial。核心=P0+P1，全量不排除未研究、阻塞或历史功能。运行 `python tools/parity.py` 计数，仅 Verified 进分子。新增发现追加 ID，不复用旧 ID。

ID|功能|QQ 行为|证据|当前|目标|差距|优先|位置|验收|测试证据|状态
---|---|---|---|---|---|---|---|---|---|---|---
SYS01|注册|安装入列表|H2 W|COM、配置、键盘类别|中文键盘|管理员实装|P0|T registration|系统可添加 Graver|本线程 profile|Partial
SYS02|激活|选输入法|H2|局部前台 CLSID 正确但键盘仍非 Graver|激活及释放|安装后切换|P0|T service|连续切换十次|native_thread_manager 两轮，native_rich_edit_composition 首键失败|Partial
SYS03|中文上屏|选词写入|H3|RichEdit 范围置换|替换组字|系统路由与实机|P0|T service|记事本 nihao 只出一次你好|rich_edit_from_com_sink，未经过系统按键管理器|Partial
SYS04|掉线|未知|G|空闲管道断开检测和异步重连|断线自动恢复|发送中断线、实际应用|P0|T bridge|停服输入英文再重启|rich_edit_service_restart x86/x64|Partial
SYS05|焦点隔离|未知|G|按上下文清理|按上下文|跨文档实机|P0|T service|两个文档不串字|rich_edit_from_com_sink 在途切密码框|Partial
SYS06|安装|选目录|H2|自包含开发包及脚本|开发安装|现场|P0|B dev-ime|干净系统安装|解压启动、双架构 WhatIf|Partial
SYS07|卸载|重启清除|H6|注销脚本|注销不删数据|现场|P0|T B|列表消失配置保留|线程注销|Partial
SYS08|升级|覆盖安装|L6.3|无|失败回滚|全|P1|B|故障注入后旧版可用|—|Researched
SYS09|x86|历史 Win7|L5.6|双位宽 DLL、32 位 RichEdit 到 64 位服务|双架构|系统路由与安装|P1|T B|32 位宿主上屏|i686 Release、rich_edit_from_com_sink|Partial
SYS10|发行|稳定版本|Q|未签名开发包|签名安装包|证书和安装器|P1|B|签名校验及版本对齐|package-dev.ps1 仅开发版|Blocked
SYS11|首次启动|配置向导|H2|无|可跳过的向导|全|P2|U|不修改其他键盘|—|Researched
SYS12|启动管理|未知|G|设置页与静默启动入口|按用户自启可退|登录项与重登实测|P0|S U|重登启动且不重复|开发包 UI 启动及重复执行复用 PID|Partial
SYS13|更新|关/自动/提示|H5|无|用户控制|全|P3|U|关闭零请求|—|Researched
PY01|全拼|全音节|H5|离线词库|真实拼音|宿主|P0|E dictionary|shurufa 出输入法|everyday_phrases|Partial
PY02|前缀|未确认|?|单音节和有界多音节补全|途中给候选|召回、宿主|P0|E dictionary|n 至 nihao 逐键有候选|pinyin_pipe、unfinished_syllables、settings-test.fsx|Partial
PY03|切分|分隔符|H5|显式边界+动态规划|多切分|消歧|P0|E dictionary|xian 和 xi'an 可区分|everyday_phrases|Partial
PY04|简拼|首字母|H5|首字母索引|简拼检索|声母组合|P1|E build|nh、zg 命中|everyday_phrases|Partial
PY05|全简混合|声母+全拼|H5|二字|混合检索|长词|P1|E build|nihao 与 nih 同词|quality|Partial
PY06|多音字|未知|?|词组读音|按词消歧|回退质量|P1|E data|重庆和银行|everyday_phrases|Partial
PY07|整句|智能组词|H5|一元 Viterbi|跨词生成|上下文|P1|E dictionary|今天天气很好|quality|Partial
PY08|分段|整句修改|H5|可撤销前段|先选前段|实机|P1|E pinyin|选桌球后能选费|edit_select_undo_and_page|Partial
PY09|模糊音|可选规则|H4 L6.5|11 组声韵母双向开关，精确优先，不学习|按音对开关|宿主输入|P1|E S U|z/zh 开关前后对照|tests/fuzzy.rs、settings-test.fsx 逐对开关与重启|Partial
PY10|纠错|gn/ng|H5|可关 gn 纠错|可关闭|宿主|P1|E U|gognping 公平|settings-test.fsx|Partial
PY11|错音提示|提示正确音|H4|无|显示纠正|全|P1|E T|提示不写入正文|—|Researched
PY12|双拼|两键一音|H5|五套方案、前缀、整句和撤段|多预设|实机连续输入和分号键|P1|E I S T U|切方案按码表回放|shuangpin/tests.rs 每套 420 音节，double_input.rs、settings-test.fsx 五方案回放|Partial
PY13|自定义双拼|编辑方案|L5.5|模板编辑、校验、修订号和备份|保存方案|无|P1|E I S U|冲突提示及重启恢复|settings-test.fsx 交换 n/m、拒绝冲突和过期写入、两次重启及损坏回退|Verified
PY14|双拼辅助|全双互提示|H5|无|学习模式|全|P2|E T|双向显示读音|—|Researched
PY15|全双混输|同时解析|H5|无|合并去重|全|P2|E|同词两种输入|—|Researched
PY16|零声母|未知|?|独立音节候选|独立音节|宿主|P1|E|an 出安|everyday_phrases|Partial
PY17|ü|未知|?|v 编码|键盘 v|宿主、首选质量|P1|E|lv 出绿或旅|everyday_phrases、quality|Partial
PY18|联想|四音节补全|H5|前缀补全含北京大学|词库补全|范围与宿主|P1|E|长词未输完可选|unfinished_syllables|Partial
PY19|上下文|未确认|?|无|本会话关联|全|P1|E|切应用不继承|—|Unresearched
PY20|人名|逗号进出|H5|无|人名模式|全|P2|E|进退出且不丢码|—|Researched
PY21|辅助码|过滤候选|H5|无|按偏旁过滤|全|P2|E|过滤可撤销|—|Researched
PY22|长句|整句修正|H5|按前缀剪枝，保留原码光标和选段|长句可编辑|实机连打、候选布局|P1|E S T|百键中插不乱序|composition.rs、hundred_key_middle_edit_and_undo_round_trip、settings-test.fsx|Partial
KEY01|预编辑|编码显示|H4|范围和光标|可见组字|实机|P0|T service|逐键文本一致|pinyin_pipe|Partial
KEY02|空格|选亮选|H3|按亮选提交|按亮选上屏|实机|P0|E T|下移后空格选第二|pinyin_pipe|Partial
KEY03|数字|对应序号|H3|页内选择|页内选择|实机|P0|E T|翻页后 2 选本页第二|pinyin_pipe|Partial
KEY04|回车|英文原串|H5|原串|原串上屏|宿主|P0|E T|nihao 回车无换行|edit_select_undo_and_page|Partial
KEY05|退格|删拼音|H5|撤段和删除|删光标前|宿主|P0|E T|删空不删正文|edit_select_undo_and_page|Partial
KEY06|取消|未知|?|清空|Esc 丢弃|宿主|P0|E T|取消不留文字|edit_select_undo_and_page|Partial
KEY07|语言|Shift|H5|在线可编辑时独按切换|独按切换|实机|P0|T service|组合不切换|rich_edit_service_restart、rich_edit_from_com_sink|Partial
KEY08|移动|左右|H3|内部插删|编码光标|实机|P1|E T|niho 左 a 得 nihao|edit_select_undo_and_page|Partial
KEY09|亮选|上下及分号|H3|页内高亮|移动高亮|实机|P0|E T|上下不动插入点|pinyin_pipe|Partial
KEY10|翻页|PgUp/PgDn|H3|页切换|页边界不循环|实机|P0|E T|首尾页无越界|pinyin_pipe|Partial
KEY11|翻页键组|多种|H3|五组可独立关闭，鼠标翻页独立|可配置|真实宿主键路由|P1|E T U|关闭后交还宿主|keys.rs 覆盖 32 种组合、TSF 预判和 settings-test.fsx|Partial
KEY12|二三选|可配置|H5|分号和单引号按页选二三项，可关闭|二三快捷键|实机短页与连打|P1|E T U|短页不误选|keys.rs 一项及两项短页、settings-test.fsx 跨页选词|Partial
KEY13|以词定字|括号|H5|方括号取亮选首尾|首尾字|宿主及配置|P1|E T|瘫痪取瘫/痪|brackets_extract、rich_edit_from_com_sink|Partial
KEY14|恢复|Ctrl+退格|H5|无|改菜单|全|P2|T|只恢复未改的原范围|—|Researched
KEY15|防误删|停半秒|H5|重复退格保护 500 ms|按重复标记保护|实机|P1|T|释放重按不拦截|rich_edit_from_com_sink|Partial
KEY16|宿主快捷键|多处使用 Ctrl|G H5|透传|Ctrl/Alt 不进引擎|宿主|P0|T|Ctrl+C、Alt+Tab 正常|ctrl_or_alt、rich_edit_service_restart 线程键盘状态|Partial
KEY17|字母选词|空格转换|H5|无|ABC 风格|全|P2|E U|两次空格上屏|—|Researched
KEY18|大写锁|状态图标|H4|大写透传|大写直通|状态与实机|P1|T|CapsLock 不起组字|rich_edit_service_restart|Partial
CAN01|候选窗|两行编号|H4|NOACTIVATE 弹窗|不取焦点|宿主|P0|T panel|shi 显示五项|rich_edit_from_com_sink|Partial
CAN02|随光标|可选跟随|H5|GetTextExt|按范围定位|布局延迟|P0|T service|换行定位|—|Partial
CAN03|鼠标选词|点选|H5|逐项命中|点击提交|宿主|P1|T panel|不切焦点|rich_edit_from_com_sink 点击第 1 和第 9 项|Partial
CAN04|箭头|右上翻页|H4|首尾隐藏|点击换页|边界与宿主|P1|T panel|页边界禁用|rich_edit_from_com_sink 消息往返|Partial
CAN05|排列|横竖|H5|横竖切换|实时布局|宿主|P1|T U|9 项竖排无截断|settings-test.fsx、[竖排截图](../testing/candidates-vertical-96dpi.png)|Partial
CAN06|页容量|默认 5|H3|3–9 持久化|3–9|宿主|P0|E U|重启保留|settings-test.fsx|Partial
CAN07|单字页|0 键|H5|首音单字页及切回|只看单字|宿主及开关|P1|E T|yy 后 0|single_character_page、rich_edit_from_com_sink|Partial
CAN08|注释|读音提示|H4|窗口显示亮选读音|独立注释|宿主|P1|T|注释不入正文|pinyin_pipe、[横排截图](../testing/candidates-96dpi.png)|Partial
CAN09|菜单|固顶等|H5|原窗口内固顶、解固和删词频，异步刷新|候选右键|物理右键、宿主焦点、跨屏|P1|T S E|右键不提交|right_click_never_selects_and_only_a_menu_click_emits_an_action、menu_actions_refresh_a_live_page、settings-test.fsx|Partial
CAN10|多行|5.4 新增|L|按候选宽度折行|长词换行|超长单项与窄屏|P1|T|窄屏仍可选|—|Partial
CAN11|边缘|未知|G|工作区内定位|避让工作区|跨屏实机|P1|T|四角及负坐标|right_bottom_corner_on_monitor_left_of_primary|Partial
CAN12|高 DPI|适配|L6.1|原生缩放和 Avalonia|按屏缩放|跨屏实机|P1|T U|100/150/200 跨屏|候选 96 DPI、设置 144 DPI|Partial
CAN13|限词|非单字限额|H5|无|单字优先|全|P2|E U|yy 词组不超限|—|Researched
DIC01|基础词库|系统词库|L6.6|390436 读音条目|可追溯离线数据|数据质量复查|P0|E data|断网检索字词含频率|quality|Partial
DIC02|动态词频|按使用调序|H5|全拼基础词明确选中计数，默认关|可关学习|自造词和宿主|P1|S E U|重复选择后前移|settings-test.fsx、UI→管道|Partial
DIC03|造词|指定读音|H5|自定义精确码|自造词|自动标音|P1|S U|保存后首次即命中|settings-test.fsx|Partial
DIC04|删词|手动或误选 3 秒|H5|学习记录单删、3 秒内撤一次，不删基础词|撤销及删除|真实退格与宿主编辑时序|P1|E S T U|重启不再出现|settings-test.fsx 单删重启，learned_backspace_crosses_the_pipe 在 2999、3000、3001 ms 回放|Partial
DIC05|首词固定|首位绑定|H5|保留系统第一项|学习不改第一|宿主|P1|E U|复选后仍固定|settings-test.fsx|Partial
DIC06|固顶|多个可移动|H5|设置页支持同码多项、上下移动和解固|调序解固|无；物理菜单另见 CAN09|P1|E S U T|前移后恢复|settings-test.fsx checkPins、checkPinRestart、checkPinRecovery 和真实管道调序后重启|Verified
DIC07|自定义短语|编码=位置,文本|H5|编辑与排序|可编辑|宿主|P1|S U E|自定内容命中指定位置|phrases_are_ranked、UI→管道|Partial
DIC08|宏|日期、符号|H5|无|受限宏|全|P2|E|固定日期测展开|—|Researched
DIC09|导入|明文|H5|UTF-8 追加草稿，保存时校验|校验预览|无|P1|S U|非法行报告|[文件选择器往返](../testing/acceptance.md)、UI 行号提示、settings-test.fsx|Verified
DIC10|导出|用户词库|H5|UTF-8 短语|可读文本|异机|P1|S U|异机往返|开发包同机导出再导入|Partial
DIC11|合并|未知|G|短语去重和冲突拒绝|重复去重|其他格式|P1|S|重复导入幂等|settings-test.fsx|Partial
DIC12|清空|词频复原|H5|取消或二次确认后清除|确认后清除|无|P1|S U|基础词保留|UI Automation、settings-test.fsx 清除重启|Verified
DIC13|备份恢复|上传下载|H4|本机上一版短语|离线备份|无|P1|S U|损坏恢复上一版|settings-test.fsx 临时主文件损坏、重启读回并选词|Verified
DIC14|分类|多格式|H5|本地 UTF-8 TSV 多包、数量、启停、删除|按包启停|无；不支持专有格式|P1|E S U|切换专业词|settings/dictionaries.rs、settings-test.fsx 双包切换、重启、删除与全双拼回放|Verified
DIC15|城市|道路站名|H5|无|本地地名包|全|P2|E U|切城不污染基础词|—|Researched
DIC16|在线分类|下载更新|H5|无|校验资源包|全|P3|S U|断网仍可输入|—|Researched
DIC17|通讯录|好友、RTX|H5|无|显式文件导入|全|P2|U|仅导入选中项|—|Researched
CHR01|中文标点|中文符号|H4|中文映射、引号交替、数字后句点冒号直通|中英可切|宿主选区和键盘布局|P1|T E S U|句号和小数点|pinyin_pipe.rs、settings-test.fsx 的 nihao.、3.14、成对引号|Partial
CHR02|全半角|状态栏|H4|全角直接输出 ASCII 全角对应字符|字符宽度|宿主数字及小键盘|P1|T E U|数字宽度可切|settings-test.fsx 95 个 ASCII 字符和重启，width_and_pairing_are_known_before_the_first_key|Partial
CHR03|自定标点|映射|H5|无|按状态映射|全|P2|E U|自定义 &|—|Researched
CHR04|配对|光标居中|H5|括号、引号和书名号可补右半，UTF-16 回退|成对插入|真实插入点及括号内续写|P1|T E I U|括号内继续输入|settings-test.fsx 检查偏移，TSF 协议拒越界与半代理对|Partial
CHR05|繁体|初始简体|H5|最长词优先，等宽逐字回退，内部仍为简体|词级转换|实机显示与提交|P1|E S U|切换后输出繁体|traditional.rs、preferences.rs、settings-test.fsx 八组词及学习键|Partial
CHR06|混输|小case|H5|大写开启原文后缀，保留原拼写候选|保留大小写|物理 Shift 和 CapsLock|P1|E T|混合句回放|composition.rs、pinyin_pipe.rs、settings-test.fsx 回放 xiaoCase 和 iPhone|Partial
CHR07|英文补全|逗号切换|H5|无|词表建议|全|P2|E|回切保留原文|—|Researched
CHR08|通配|星号问号|H5|无|英文通配|全|P2|E|单字符与任意长度|—|Researched
CHR09|网址|前缀|H3|前缀切原文，保留查询参数和大小写|原样输出|浏览器及实机键序|P1|T E|https://example.org|composition.rs、settings-test.fsx 回放 https://example.org/a?b=1 不学习|Partial
CHR10|邮箱|@ 触发|H3|编码内 @ 切原文，退格可退出|原样输出|宿主邮箱输入框|P1|T E|a@b.cn|addresses_and_mixed_case、settings-test.fsx 原文提交不学习|Partial
CHR11|生僻字|笔画器|H5|无|扩展字符|全|P2|T E|非 BMP 不截断|—|Researched
CHR12|Unicode|未知|?|无|码点输入|全|P2|E|拒绝代理项|—|Unresearched
CHR13|BIG5|限进程|H5|无|研究旧应用|全|P2|T|不得影响其他进程|—|Researched
CHR14|数字|未知|G|直通|空闲直通|实机|P0|T|0123456789 原样|rich_edit_service_restart 空闲数字预判|Partial
ADV01|笔画|U 五笔画|H5|无|字母数字|全|P2|E|uh 与 u1 一致|—|Researched
ADV02|拆字|部件读音|H5|无|U 拆合|全|P2|E|日月出明|—|Researched
ADV03|数字转换|v+数字|H5|中文及大写数字，万亿分节|中文数字|无|P2|E|含连续零|v_mode/tests.rs 连续零与十位规则、settings-test.fsx 回放 v10050|Verified
ADV04|金额|小数金额|H5|人民币大写和省略前缀两种输出|人民币大写|无|P2|E|分位精确|[exact_yuan_jiao_and_fen_never_round_or_truncate_input](../../crates/graver-engine/src/v_mode/tests.rs#L34)、settings-test.fsx 的 v123.45|Verified
ADV05|计算器|a/b/c|H5|有界分数运算、括号与优先级|安全算式|无|P2|E|优先级、除零|v_mode/tests.rs 括号、溢出和除零，settings-test.fsx 的 v(12+3)*4/2|Verified
ADV06|日期时间|V 日期|H5|公历日期和时分秒校验、两种读法|合法日期时间|无|P2|E|闰年拒错|v_mode/tests.rs、settings-test.fsx 平闰年、非法月份、时分秒|Verified
ADV07|符号|v1–9|H5|九组符号，翻页后数字可选|分组表|物理按键与鼠标选符号|P2|E T|九组可选|offline_tools.rs、pinyin_pipe.rs 九组首页及次页、settings-test.fsx、隐藏窗口命中|Partial
ADV08|字符表情|vzf|H5|无|颜文字|全|P2|E|编号可选|—|Researched
ADV09|图片表情|vbq|H5|无|本地图片|全|P2|U|用户图片可输出|—|Researched
ADV10|Emoji|面板|L5.5|无|原生字符|全|P2|E U|序列完整|—|Researched
ADV11|股票|代码转名称|H5|无|可选行情|全|P3|U|明确数据日期|—|Researched
ADV12|网址直达|6 上屏|H5|无|本地别名|全|P2|E|不自动访问|—|Researched
BAR01|状态栏|一行按钮|H4|无|模式可见可切|全|P1|U|切换和输入同步|—|Researched
BAR02|拖动|图标区|H4|无|记忆位置|全|P1|U|拔屏仍可见|—|Researched
BAR03|隐藏|托盘恢复|H5|无|含全屏|全|P1|U|隐藏可找回|—|Researched
BAR04|透明度|半透明|H5|无|可调|全|P2|U|预览和重启|—|Researched
BAR05|定制|六键可选|H5|无|按钮配置|全|P2|U|显隐可恢复|—|Researched
BAR06|右键|快捷输出设置|H4|无|菜单直达|全|P1|U|两步内开属性|—|Researched
SET01|设置读写|确定应用取消|H4|设置页和原子替换|校验持久化|无|P0|U I S|重启后读回|UI Automation + settings-test.fsx|Verified
SET02|恢复默认|本页恢复|H4|重置并重读|重置配置|无|P0|U S|恢复后行为一致|UI Automation + settings-test.fsx|Verified
SET03|配置迁移|配置同步|H4|版本化 JSON 包，四文件备份和失败回滚，导入禁用学习|导入导出|两台独立系统实测|P1|U S|异机迁移|settings/migration.rs 故障注入、settings-test.fsx 同机两目录与独立服务|Partial
SET04|快捷键|按键页|H3|方括号冲突阻止保存，只允许预定义键组|冲突检测|宿主实际接收组合键|P1|U I S T|不覆盖 Ctrl/Alt|keys.rs、TSF 预判、settings-test.fsx 中 UI 禁用和服务拒绝|Partial
SET05|隐私|见政策|A|学习默认关、可停用与清除|本地控制|无|P1|U S|清除学习数据|UI Automation、settings-test.fsx|Verified
SET06|帮助关于|菜单帮助|H4|版本文案|版本及离线帮助|入口|P2|U|断网打开|—|Partial
SET07|反馈|反馈入口|L6.1|无|用户确认导出诊断|全|P2|U|不包含输入|—|Researched
SKN01|字体|字体字号|H3|无|独立调节|全|P2|T U|大字号不裁切|—|Researched
SKN02|颜色|自定颜色|H3|无|编码背景边框亮选|全|P2|T U|高对比可读|—|Researched
SKN03|皮肤|选择删除|H5|无|预览切换|全|P2|U|可恢复内置|—|Researched
SKN04|自制|相框图片|H5|无|本地主题包交换|全|P2|U|导入导出同效果|—|Researched
SKN05|在线皮肤|皮肤盒|L6.5|无|独立资源|全|P3|U|下载失败回退|—|Researched
TOOL01|工具箱|i+序号|H5|无|键鼠启动|全|P2|U E|重排后入口同步|—|Researched
TOOL02|小字典|粘贴查音|H5|无|本地查音笔画|全|P2|U|多音字多读音|—|Researched
TOOL03|手写|手写板|L6.2|无|离线识别|全|P2|U|写字可选|—|Researched
TOOL04|笔画器|部首组合|H5|无|面板筛选|全|P2|U|选择部首更新|—|Researched
TOOL05|符号大全|分类|H5|无|面板|全|P2|U|点击输出|—|Researched
TOOL06|软键盘|菜单选择|H4|无|布局可切|全|P2|U|点击不抢焦点|—|Researched
TOOL07|剪贴板|默认关|H5|无|显式启用|全|P2|U|关闭不读取|—|Researched
TOOL08|截屏|双屏编辑|H5|无|本地截取|全|P2|U|取消不改剪贴板|—|Researched
TOOL09|计数|字词数|H5|无|可关闭统计|全|P2|S U|取消不计数|—|Researched
TOOL10|速度|实时均值峰值|H5|无|聚合统计|全|P2|S U|固定时钟回放|—|Researched
TOOL11|自造字|有入口|H5|无|调查字体移植性|全|P2|U|缺字体可提示|—|Researched
TOOL12|特效|特效输入|H5|无|本地文本效果|全|P2|U|预览不改原文|—|Researched
NET01|账号|登录隔离|A L6.0|无|本地多档案|全|P3|S U|切换不串词|—|Researched
NET02|同步|配置和词库|H5|无|用户指定备份位置|全|P3|S U|两机冲突可解决|—|Researched
NET03|云候选|智能模式|H5|无|可选增强|全|P3|S|禁用不发送|—|Researched
NET04|热词|每日新词|H5|无|可审核更新|全|P3|S|撤销恢复|—|Researched
NET05|翻译|悬停点击|H5|无|本地包优先|全|P3|U|用户点选才输出|—|Researched
NET06|跨端剪贴板|安卓联动|L5.2|无|显式传送|全|P3|U|拒绝后无传输|—|Researched
NET07|等级|好友活跃日|A|无|个人进度替代|全|P3|U|可关闭清空|—|Researched
NET08|分享|微博工具|H5|无|系统分享面板|全|P3|U|取消不外发|—|Researched
QA01|协议防护|未知|G|长度限制|校验版本和 id|跨端|P0|I S T U|错帧不提交|oversized_frame|Partial
QA02|本机管道|未知|G|当前 SID 拒远端|保持限制|无|P0|S|核对实际 DACL 与 flags|production_pipe_dacl_allows_only_the_current_user|Verified
QA03|敏感输入|未知|G|InputScope、Edit 和安全模式|禁止接管|更多宿主及范围|P0|T scope|密码框无组字无学习|rich_edit_from_com_sink 密码框透传|Partial
QA04|性能|未知|G|Release 引擎与管道分测，含百键句|计算 5ms、显示 16ms|真实宿主按键到显示|P1|E S T|常用输入 P95|[固定语料和分组数据](../testing/performance.md)，未计宿主绘制|Partial
QA05|稳定性|兼容修复|L|局部单测|多宿主长稳|实测|P1|T S|兼容表全部留证|—|Partial
