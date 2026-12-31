# 模块和故障边界

```text
host STA: ITfThreadMgr → ITfKeyEventSink → FIFO → Windows thread pool
            ↑                               ↓           ⇅ local pipe
            └ ITfEditSession ← WM_APP wakeup + channel  graver-service
                    ↓                                   ⇅
          TSF range + Win32 popup                 graver-engine
Graver.UI (F#/Avalonia) ───── local pipe ────→ graver-ipc / service
```

- 管道 `\\.\pipe\Graver.<SID>` 按用户隔离，测试实例追加 `.Test.<id>`。只允许当前 SID、拒远端，不向 AppContainer 额外授权。客户端使用匿名 SQOS，TSF 在首帧前校验服务进程的用户 SID，设置端校验管道所有者。SID 无法鉴别同一用户下的不同程序，也不能阻止抢占名称造成拒绝服务。
- 每个连接是独立会话。帧为 LE u32 + 1..1048576 字节 UTF-8 JSON。v1 `ping/reset/deactivate/key` 保留，旧连接 `key` 是 latin-buffer，TSF 必须先 `start_pinyin`，得到空 `update` 后才接键。每连接顺序 id；失败丢弃连接，不重放已提交请求。`update` 新增从 0 起的 `page/selected`、总 `pages`、UTF-16 `cursor`，只传当前页，注释独立于 `text`。
- TSF 不链接引擎、Serde、UI 运行时；后台仅有管道和自有消息，Windows 线程池回调单独持有 DLL 引用。每连接最多一帧在途。窗口消息仅唤醒，不信任外部窗口消息携带的文本。STA 重新比对焦点和代次，失焦丢弃待处理回复；异步编辑不借用旧 cookie。`Ctrl`/`Alt` 及未就绪的连接透传。已接收按键发生断线不能事后把物理事件交还宿主，尝试保留可打印文本，这与断线前直接透传不同。
- [TSF 注册](https://learn.microsoft.com/windows/win32/tsf/text-service-registration) 使用固定 CLSID、语言 0804、既有 profile GUID、Apartment、键盘 category。开发版不声明尚未实现的安全桌面、UIElement 或沉浸式能力，不修改默认键盘。正式发行还需要[签名与兼容性检查](https://learn.microsoft.com/windows/apps/develop/input/input-method-editors)。
- [TF_IAS_QUERYONLY](https://learn.microsoft.com/windows/win32/tsf/tf-ias--constants) 先取得范围再开始组字。响应在按键回调外，使用 [TF_ES_ASYNCDONTCARE](https://learn.microsoft.com/windows/win32/api/msctf/nf-msctf-itfcontext-requesteditsession) 允许 TSF 延迟写入。Win32 原生弹窗 `WS_EX_NOACTIVATE`、`MA_NOACTIVATE`，无 Avalonia 注入；仍需比较不同宿主布局延迟、无障碍及跨进程窗口方案。

## 词库

输入数据为 [jieba 0.42.1](https://pypi.org/project/jieba/0.42.1/) 的 `jieba/dict.txt` 和 [pypinyin 0.56.0](https://pypi.org/project/pypinyin/0.56.0/) 两份 JSON。上游项目均标 MIT，见 [jieba 授权](https://github.com/fxsjy/jieba/blob/v0.42.1/LICENSE) 和 wheel 的 `licenses/LICENSE.txt`。分发包含数据的二进制需附 `crates/graver-engine/data/NOTICE.txt`；发行前仍须复查上游词表来源和衍生数据权利，不引入 QQ 词库。

从 PyPI 获取 `jieba-0.42.1.tar.gz` 和 `pypinyin-0.56.0-py2.py3-none-any.whl` 到同一目录，运行 `python tools/dictionary.py <目录>`。脚本校验固定 SHA-256，只读指定成员，不导入上游代码。去声调、ü→v、优先整词注音、缺失退回逐字首音，保留单字多读音并降低次音权重；丢弃非字典字符和超过 12 字词。输出 UTF-8 LF `音节串 TAB 字词 TAB 频次`，390436 行（53098 单字读音，非去重字数），SHA-256 `056569f1a3d5b1c972ae15d34324fcd3afa07d32e3fa05bb7c3c85042f13a56c`。更新时显式变更版本和摘要，再跑质量语料。语料词频不是输入法点击率，逐字回退可能错音。

Cargo 在构建时按全码、单音节前缀、首字母和二字混合码生成只读倒排表，键排序二分，列表存 TSV 偏移。简拼用词频与组成字几何平均频率做回退。完整词优先，另在编码位置 DAG 上取 `Σ(ln(freq)-18)` 最优整句及前段候选。当前无上下文概率或 beam；每段最多 40 个输入位置、基础候选最多 180，编码上限 128。运行时不访问网络或逐键读全表。

完整编码无匹配且输入至少四个字符时，由二分查找的位置开始，最多检查 96 个相邻编码的前 3 项，按词频补最多 3 个多音节词。手动分隔约束实际读音，末音可未完成；例如 `xi'a` 还可由全简混合索引找到“西安”。不保证召回长前缀下的所有词。补全不是精确匹配，不参与学习。

## 本地配置与学习

设置窗口经过 v1 管道读写输入配置。服务在 `%LOCALAPPDATA%\Graver` 维护明文 `settings-v1.json`、`phrases-v1.txt` 和可选 `frequency-v1.json`，不记录逐键日志。设置和短语独立原子替换，保留上一版 `.bak`；短语按修订号拒绝过期写入，导入只合并到草稿。设置损坏时可以恢复上一版的普通选项，但不会从过期备份恢复学习授权。恢复默认设置不清除短语、词频或登录启动项。

`learn` 和 `fixed_first` 默认关闭。组字开始时取不可变快照；学习只对明确选中的完整全拼或双拼基础词计数，不记录原始编码、分段、补全、纠错、模糊匹配、生成句或自定义短语。关闭学习同时停止动态调序和记录。简繁转换只作用于显示和提交，计数与固顶使用原词面，按词面共享频率。

排序从高到低：自定义短语的指定位置、同一原始编码的固顶顺序、固定系统首选、动态词频、词典原序。先在基础候选上调序，固定首选时跳过第一项。再按 `pinned-v1.json` 的同码顺序提升已有精确词，最后去重并插入指定位置的短语。固顶不会凭空造词，解固不删除词频。双拼先应用完整解码对应的全拼短语，再应用双拼原码短语。固顶和自定义双拼方案各有独立修订号，旧版本写入被拒绝。

服务收到明确选词时计数，不等于宿主确认编辑成功。同一会话在 3 秒内（含端点）的下一次空闲退格可撤销刚增加的 1 次计数。服务使用自身的单调时钟，拒绝跨词条生命周期的撤回。TSF 在成功提交后只异步通知，不吞掉宿主退格。失焦、切换语言和后续输入会取消该机会。设置窗口可以列出词频并单独删除；删除的是学习记录，基础词仍可检索。

服务内单一后台写入线程合并唤醒，最多保留 4096 个词；进程突然退出可能丢失最后尚未落盘的选择。`learning_count` 等待此前写入并只返回不同词条数。`clear_learning` 通过同一写入线程原子替换为空表；不保留词频备份，损坏时停止学习并提示。清除不等于安全擦除磁盘，已开始的组字仍使用原快照。
