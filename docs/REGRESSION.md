# Rust 回归入口

恢复专项：`anonymous_history_does_not_disable_cursor` 检查带身份和匿名输入混合时整批放弃、重启后缓存不变且仍可写。另检查不可写提示无通用重试，诊断支持跨行拖选、双击和 Ctrl+C，草稿不变。

## 按改动范围验收

- 自动化使用独立临时 `TEDR_RUST_HOME`、模拟 Agent 和 GPUI 内部事件。仅按语义 ID 操作已有业务，不用系统键鼠、坐标点击或测试接口控制正常应用，不截用户窗口。Linux 构建工具链与测试数据分离。
- 协议和状态用纯函数测试，网络收发走隔离真实 TCP。检查子进程、网络目标、凭证来源和清理路径；覆盖断线重连、重复、乱序、半包、超大包、后端退出、切换后旧结果迟到。改协议同时运行三协议重启和旧缓存隔离回归。
- 桌面测试窗口隐藏、不激活，150% 缩放、浅色。日常默认 1920×1182；涉及布局、窗口或正式发布时另跑 1050×690（最窄）、1800×1170 和 2560×1334。界面改动要实际打开截图，与 `.plans/reference/` 及[产品基准](rules/frontend.md)对照。
- 做 DSH 对照时实际运行隔离 Web 回放，逐场景查看首页、项目、输入浮层、发送、流式、折叠和完成截图。模拟记录不代表真实聊天或系统输入法验证。改输入要试真实中文输入法，未试须说明。
- 性能改动先测再改，前后使用同一脚本和发布版，记录机器、次数和 P95。遵守[全局授权限制](../AGENTS.md)。

## 构建

Windows 在根目录运行 `cargo build --release --locked`。正式版正在运行时可以用 `--target-dir target/verified` 验证独立产物，不关闭用户实例。

Linux 从 Windows 运行 `pwsh -NoProfile -File tools/linux-core.ps1`。首选当前 rustup 工具链的 `x86_64-unknown-linux-musl` 和 PATH 中的 `zig.exe`。手动配置可使用 `TEDR_MUSL_SYSROOT`（含同版本 `lib/rustlib/x86_64-unknown-linux-musl/lib`）及 `TEDR_ZIG_DIR`。未配置时还会查找本机忽略目录 `.toolchains/rust-std` 和 `.toolchains/ziglang`。工具缺失则报错，不执行安装。仓库镜像设置只影响依赖下载；依赖缓存就绪后可离线验证。

`--features automation` 只用于隔离测试。跨机运行前先用 `tools/linux-core.ps1 -Automation` 生成独立 Linux 产物，令 `TEDR_LINUX_CORE` 指向 `target/isolated/x86_64-unknown-linux-musl/release/tedr-core`，再运行 `cargo test --release --locked --target-dir target/isolated -p tedr-core --features automation --test workflow -- lan --ignored --nocapture`。仅在获得目标主机授权后执行。

## 测试

控制操作：发送一次只提交一次，确认后清空对应草稿，未确认时不得静默重发。切换会话不串投，新建任务不沿用旧会话 ID，含空格的路径与参数保留原始边界。

在仓库根运行 `tedr-test.cmd`。默认只使用本机临时目录、模拟 Agent 和隐藏窗口。远端用例仅在显式授权的隔离目录运行。`tools/linux-core.ps1 -Automation` 构建隔离 Linux Core，正式版不带该开关。

窗口用例位于 [Rust 时间线回归](../core/tests/window/timeline.rs)，由 `tedr-test.cmd` 单独运行隐藏窗口阶段。定位同一消息 ID，布局稳定后垂直偏差不超过 2 逻辑像素。复制测试通过 GPUI 派发 Ctrl+C，写入测试剪贴板，不覆盖系统剪贴板。

- `history_and_follow`：S01–S05、S07、S08、S10。SQLite 预置 300 条记录，自动化版 Core 通过 IPC 注入内容增量与状态变更。
- `selection_and_folding`：S06、S09。测试跨消息选择与复制、工具组展开及底部收起、代码展开。
- `own_turn_and_completion`：模拟 Codex 经实际会话通道执行发送、短回复完成、长回复跟随、手动脱离和拒绝发送。
- `fast_stream_is_shown_as_it_arrives`：每 10 ms 一段的长回复，界面显示完成不得比 Core 晚 0.5 秒。
- `hidden_gpui`：项目创建、长模型名截断、方向键与 Enter、同一面板连续选模型及拖动强度、两级 Esc、点击外部关闭、无强度模型、草稿恢复和 Ctrl+K 搜索。
- 归档验证先缓存活动话题，再原地更改隔离索引归档标记；重启首个快照、增量刷新及取消归档均核对身份和配置，时间戳不变也须生效。
- `reading_and_questions`：中文 Markdown、表格、代码、错误、命令和文件审批、输入区接管、草稿和焦点恢复、单选、多选、自由回答及提交。

会话恢复用例位于 [recovery](../core/tests/workflow/recovery.rs)，只经 IPC，不开窗口：消息顺序与半截回复在崩溃和重启后保留；流式文字每个字节只发一次；排队失败退回原文；并发审批逐个回答，不支持的请求回绝后继续；慢 Agent 不阻塞连接和停止；其他客户端写入的回合自动出现且不重复。原生记录解析（含 Codex 的 `.jsonl.zst`）由 `core/src/history.rs` 的单元测试覆盖。

|编号|场景|
|---|---|
|S01|300 条历史连续上滚，首条可见消息单调向前|
|S02|分页前插后保留原可见行和偏移|
|S03|阅读历史时流式更新不推走阅读位置|
|S04|跟随长回复时没有反向跳动，尾部能稳定|
|S05|流式转完成不跳动|
|S06|展开、收起工具和长代码时保持操作锚点|
|S07|每次从侧栏打开或切回会话均定位最新消息，布局稳定后距底不超过 2 逻辑像素；仅在当前会话内保持阅读锚点|
|S08|异步图片加载后保留阅读位置|
|S09|长消息跨块拖选和复制内容一致|
|S10|拖动滚动条到中段，再回到底部恢复跟随|

新轮次：本人发送确认后，提示行应位于可视区顶部 -2 到 +65 逻辑像素；短回复及完成时保持位置，长回复跟随，主动上滚后解除。失败、排队未执行、后台更新不触发定位。

Pi 重试与压缩：`pi_turn_failure_survives_until_settlement` 检查成功、重试耗尽、取消和部分结果，历史页应保留同轮摘要且没有临时运行状态。`structured_activity_rows` 使用隔离结构化消息，点击摘要展开后采集 `compaction-summary.png`，再次收起后正文不再可见。已查看 1920×1182 样例，不能替代最终三尺寸矩阵。
