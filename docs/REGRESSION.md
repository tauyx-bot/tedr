# Rust 回归入口

恢复专项：`anonymous_history_does_not_disable_cursor` 检查带身份和匿名输入混合时整批放弃、重启后缓存不变且仍可写。另检查不可写提示无通用重试，诊断支持跨行拖选、双击和 Ctrl+C，草稿不变。

## 按改动范围验收

- 自动化使用独立临时 `TEDR_RUST_HOME`、模拟 Agent 和 GPUI 内部事件。仅按语义 ID 操作已有业务，不用系统键鼠、坐标点击或测试接口控制正常应用，不截用户窗口。Linux 构建工具链与测试数据分离。
- 协议和状态用纯函数测试，网络收发走隔离真实 TCP。检查子进程、网络目标、凭证来源和清理路径；覆盖断线重连、重复、乱序、半包、超大包、后端退出、切换后旧结果迟到。改协议同时运行三协议重启和旧缓存隔离回归。
- 桌面测试窗口隐藏、不激活。按[交互测试方法](rules/interaction-testing.md)选取任务、窗口尺寸、缩放和证据，对照[产品基准](rules/interaction.md)。下列编号不能代替全应用任务清单。
- 做 DSH 对照时实际运行隔离 Web 回放，逐场景查看首页、项目、输入浮层、发送、流式、折叠和完成截图。模拟记录不代表真实聊天或系统输入法验证。改输入要试真实中文输入法，未试须说明。
- 性能改动先测再改，前后使用同一脚本和发布版，记录机器、次数和 P95。遵守[全局授权限制](../AGENTS.md)。

## 构建

正式构建遵守[提交与授权要求](../AGENTS.md)。Windows 在根目录运行 `pwsh -NoProfile -File tools/build-desktop.ps1`。仅验证独立产物时可用 `cargo build --release --locked --target-dir target/verified`，不关闭用户实例。

Linux 从 Windows 运行 `pwsh -NoProfile -File tools/linux-core.ps1`。首选当前 rustup 工具链的 `x86_64-unknown-linux-musl` 和 PATH 中的 `zig.exe`。手动配置可使用 `TEDR_MUSL_SYSROOT`（含同版本 `lib/rustlib/x86_64-unknown-linux-musl/lib`）及 `TEDR_ZIG_DIR`。未配置时还会查找本机忽略目录 `.toolchains/rust-std` 和 `.toolchains/ziglang`。工具缺失则报错，不执行安装。仓库镜像设置只影响依赖下载；依赖缓存就绪后可离线验证。

`--features automation` 只用于隔离测试。跨机运行前先用 `tools/linux-core.ps1 -Automation` 生成独立 Linux 产物，令 `TEDR_LINUX_CORE` 指向 `target/isolated/x86_64-unknown-linux-musl/release/tedr-core`，再运行 `cargo test --release --locked --target-dir target/isolated -p tedr-core --features automation --test workflow -- lan --ignored --nocapture`。仅在获得目标主机授权后执行。

## 测试

控制操作：发送一次只提交一次，确认后清空对应草稿，未确认时不得静默重发。切换会话不串投，新建任务不沿用旧会话 ID，含空格的路径与参数保留原始边界。

在仓库根运行 `tedr-test.cmd`。默认只使用本机临时目录、模拟 Agent 和隐藏窗口。远端用例仅在显式授权的隔离目录运行。`tools/linux-core.ps1 -Automation` 构建隔离 Linux Core，正式版不带该开关。

窗口用例位于 [GPUI 窗口回归](../core/tests/window.rs)和[时间线回归](../core/tests/window/timeline.rs)，由 `tedr-test.cmd` 单独运行隐藏窗口阶段。复制测试通过 GPUI 派发 Ctrl+C，写入测试剪贴板，不覆盖系统剪贴板。

- `history_and_follow`：S01–S05、S07、S08、S10。SQLite 预置 300 条记录，自动化版 Core 通过 IPC 注入内容增量与状态变更。
- 真实缓存遍历须保留来源类型，按 [后端规则](rules/backend.md) 排除 Cursor 终端历史，不得改写路径冒充 ACP。原生 SQLite 使用一致性快照。逐会话核对最早缓存 ID、首行位置和剩余页状态，返回最新后核对末条 ID 与距底误差；短会话与实际滚动样本分列。缓存首尾可达不证明原生历史无缺失，自动化绘制计时不代表 GPU 帧耗时。
- `search_inside_long_block`、`search_inside_code`、`search_inside_table`：S20 多屏段落、折叠代码第 81 行及表格单元格命中，检查 `search-long`、`search-code`、`search-table` 高亮像素。手动滚离后不抢回位置，临时展开的代码可主动收起，Esc 恢复跟随。
- `selection_and_folding`：S06、S09。测试跨消息选择与复制、工具组展开及底部收起、代码展开。
- `paged_plan_copy`：从会话底部向上跨页，首次点击不同历史计划的复制按钮，逐字核对隔离剪贴板。被裁切控件按可见交集取点击点，布局断言仍使用原始尺寸。
- `plan_and_helpers`：计划复制后粘贴到草稿，核对 Markdown、剪切、折叠与 `Ctrl+Shift+C` 的最后回答范围。`composer_ime_stays_with_its_draft`：模拟组字、跨话题编辑和确认原文，检查隔离 SQLite 不保存未确认拼音；不替代系统输入法验证。
- `own_turn_and_completion`：模拟 Codex 经实际会话通道执行发送、短回复完成、长回复跟随、手动脱离和拒绝发送。
- `interrupted_own_turn`：发送后滚动打断，短回复结束不抢位置；跨屏后可回到最新，底部误差不超过 2px。
- `fast_stream_is_shown_as_it_arrives`：每 10 ms 一段的长回复，界面显示完成不得比 Core 晚 0.5 秒。
- `hidden_gpui`：项目创建、长模型名截断、方向键与 Enter、同一面板连续选模型及拖动强度、两级 Esc、点击外部关闭、无强度模型、草稿恢复和 Ctrl+K 搜索。
- 归档验证先缓存活动话题，再原地更改隔离索引归档标记；重启首个快照、增量刷新及取消归档均核对身份和配置，时间戳不变也须生效。
- `reading_and_questions`：中文 Markdown、表格、代码、错误、命令和文件审批、输入区接管、草稿和焦点恢复、单选、多选、自由回答及提交。

会话恢复用例位于 [recovery](../core/tests/workflow/recovery.rs)，只经 IPC，不开窗口：消息顺序与半截回复在崩溃和重启后保留；流式文字每个字节只发一次；排队失败退回原文；并发审批逐个回答，不支持的请求回绝后继续；慢 Agent 不阻塞连接和停止；其他客户端写入的回合自动出现且不重复。原生记录解析（含 Codex 的 `.jsonl.zst`）由 `core/src/history.rs` 的单元测试覆盖。

## 永久交互回归

此表登记覆盖能力，不代表某版本通过。自动化「已有」指上列映射有对应脚本，「部分」仍需补断言，「待补」无完整专项。视觉和实机列均为每轮待验动作，结果按版本另记。S11–S13 的 `first_wheel_after_folded_page` 来自当前工作区；运行前核对目标版本含此用例，缺失按待补处理。

|编号|任务及预期|自动化覆盖与待补|人工视觉待验|实机待验|
|---|---|---|---|---|
|S01|300 条历史连续上滚，首条可见消息单调向前|已有|方向和空白|连续滚轮|
|S02|分页前插后保留原可见行和偏移|已有|同块位置|触控板跨页|
|S03|阅读历史时流式更新不推走阅读位置|已有|更新过程帧|滚动后停读|
|S04|跟随长回复时没有反向跳动，尾部能稳定|已有|尾部轨迹|手动打断跟随|
|S05|流式转完成不跳动|已有|完成前后帧|完成时滚动|
|S06|展开、收起工具和长代码时保持操作锚点|已有|首尾收起入口|鼠标连续开合|
|S07|每次从侧栏打开或切回会话均定位最新消息，布局稳定后距底不超过 2 逻辑像素；仅在当前会话内保持阅读锚点|`history_and_follow`、`switch_during_pagination`：暂扣 A 的分页，B 必须能独立显示正文，切回 A 仍贴底|无旧位置闪现|快速切回|
|S08|异步图片加载后保留阅读位置|已有|占位与实际高度|预览关闭|
|S09|长消息跨块拖选和复制内容一致|已有|选区高亮|拖出视口再复制|
|S10|拖动滚动条到中段，再回到底部恢复跟随|已有|滑块与正文同步|拖出释放|
|S11|刚打开会话即小幅上滚，第一格生效|已有：折叠页与普通页 36px、按行滚动|首帧至位移|单格与细滚|
|S12|多页工具折叠后不足一屏，无操作自动补出原提问或读到开头|`folded_tool_tail_reaches_readable_history` 单批 1600 条，`first_wheel_after_folded_page` 跨批 2248 条工具重开|无空白或跳动|冷开后停读|
|S13|分页期间保留首次上滚 36px，稳定误差不超过 2px|`first_wheel_after_folded_page` 和 `reverse_wheel_during_pagination` 暂扣分页，验证 36px 和 800−400px；`wheel_across_viewport` 验证正常跨屏往返|前插前后位置|触控板轻滚|
|S14|快速上滚转下滚、再反向，未到底不错误贴底|`reverse_wheel_keeps_reading_position` 检查 36→28→44px；`own_turn_and_completion` 检查短回复后 1/8/36px 往返。大幅手势对照 Sheprd Glide，验证方向、连续性和边界可达，另验重开后首滚与测高交错|反向轨迹|惯性反转|
|S15|未知强度不假选首档，确认后标题、滑杆、实际值一致|部分：`hidden_gpui` 检查首次方向键及提交，补协议实值对照|标题与滑块|键鼠交替|
|S16|窄窗项目可辨，模型、强度、发送可操作|部分：`startup_resize`、`hidden_gpui` 检查项目宽度和首页面板位置，补长名称同屏热区|最窄及临界帧|连续缩放点击|
|S17|诊断跨行选择复制准确，输入焦点与草稿隔离|`unavailable_keeps_editor`：单行拖选、Ctrl+C、返回编辑器全选复制草稿；待补跨行|`selected-diagnostic` 高亮与光标|双击、拖选、系统剪贴板待实机|
|S18|历史异常不阻断实时消息，实时增量不清历史错误，历史恢复后才清除|`history_issue_survives_live_and_older_entries`、`failed_pagination_keeps_live_updates`：分页失败后不自动重试，保留缓存与实时增量，手动重试只补旧页|`failed-pagination` 提示不遮挡输入|隔离断线恢复|
|S19|连续配置保持面板，子菜单 Esc 返回，再 Esc 聚焦输入|已有：`hidden_gpui` 关闭后直接退格编辑原草稿|父子浮层和焦点|中文组字回车|
|S20|目录跳转、搜索折叠命中、滚动、退出恢复原锚点和手动展开|`rail_search`、`search_restores_folds`、`search_restores_reader_during_live_updates`：跨页搜索期间收到回复，Esc 恢复原消息及纵坐标，保留手动展开，验证工具复制|`search-tool-output`、`search-tool-narrow` 命中与遮挡|嵌套滚动及 Esc|
|S21|真实新建、发送、核对回复与入库次数|授权专项 `real_send`、`real::desktop_send` 前两轮|首条和流式过程|三 Agent 分列|
|S22|重启桌面和 Core，原库恢复同一会话再发|`real::desktop_send` 第三轮核对侧栏、可见回复与 SQLite|恢复期间草稿|另验正式快捷方式|
|S23|协议无响应和占用时编辑器、草稿、光标不丢|`timeout_keeps_editor`、`unavailable_keeps_editor`；待补握手无响应|可复制原因与输入框同屏|输入法选区|
|S24|切换、悬停、滚动期间保留编辑器|部分：S23 含悬停和重开|排查闪烁|快速滚动切换|
|S25|断开再连接只提交一次|待补提前退出、迟到回复及恢复组合|清除旧错误|实际断网恢复|
|S26|按钮与 Enter 同时禁用或可用|`first_send_waits_for_ime_commit`、`composer_ime_stays_with_its_draft` 对比组字与确认时的按钮截图并验证提交；`unavailable_keeps_editor`、`timeout_keeps_editor` 验证禁用按钮与 Enter 保留草稿和光标|`ime-preedit` 禁用态与焦点|系统输入法下两种发送入口待验|
|S27|正式启动和模拟启动差异|部分：非 automation 专项|检查错误分类|核对快捷方式环境、工作区信任、模型配置|

Windows 真实桌面专项仅在获准使用真实模型时执行。先构建隐藏桌面，再单独构建使用正式 Provider 的隔离 Core。`isolated-history` 隔离 tedr 历史扫描并关闭 Codex 目录探测附带的 `thread/list`，不隔离 Agent 自己的登录和原生存储。每次使用全新临时项目，显式设置 `TEDR_REAL_AGENT` 为 `codex`、`cursor`、`pi` 或 `claude`。不可用 automation Core 替代 verified 产物。

Claude 专项仅在隔离配置、网关和模型与授权范围一致时执行。先用 `--no-run` 编译，凭据只通过测试进程环境 `TEDR_TEST_MAGPIE_KEY` 注入，不传给 Cargo。`TEDR_REAL_CASE` 留空执行三轮，`read` 验证临时文件与工具身份，`interrupt` 在桌面出现首段正文后通过隔离 Core IPC 中断并从桌面续发，未覆盖系统确认框。遇审批须由用户决定。

```powershell
cargo build --release --locked --target-dir target/isolated -p tedr --features automation
cargo build --release --locked --target-dir target/verified -p tedr-core --features isolated-history
cargo test --release --locked --target-dir target/isolated -p tedr-core --features automation,isolated-history --test window -- real::desktop_send --ignored --nocapture
```

真实专项会消耗模型额度。仅在获授权后逐个设置 `TEDR_REAL_AGENT` 为 `codex`、`cursor` 或 `pi`，不启用 automation，运行 `cargo test --locked --release --target-dir target/verified -p tedr-core --test real_send -- --ignored --nocapture`。不得绕过工作区信任或执行审批。核对进程、协议、恢复、配置、确认、首响应及持久化时间，合并计时注明范围。Core 测试不代替桌面切换、选区和快捷方式实测。

新轮次：本人发送确认后，提示行应位于可视区顶部 -2 到 +65 逻辑像素；短回复及完成时保持位置，长回复跟随，主动上滚后解除。失败、排队未执行、后台更新不触发定位。

Pi 重试与压缩：`pi_turn_failure_survives_until_settlement` 检查成功、重试耗尽、取消和部分结果，历史页应保留同轮摘要且没有临时运行状态。`structured_activity_rows` 使用隔离结构化消息，点击摘要展开后采集 `compaction-summary.png`，再次收起后正文不再可见。
