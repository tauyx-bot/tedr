# Rust 回归入口

## 构建

Windows 在根目录运行 `cargo build --release --locked`。正式版正在运行时可以用 `--target-dir target/verified` 验证独立产物，不关闭用户实例。

Linux 从 Windows 运行 `pwsh -NoProfile -File tools/linux-core.ps1`。首选当前 rustup 工具链的 `x86_64-unknown-linux-musl` 和 PATH 中的 `zig.exe`。手动配置可使用 `TEDR_MUSL_SYSROOT`（含同版本 `lib/rustlib/x86_64-unknown-linux-musl/lib`）及 `TEDR_ZIG_DIR`。未配置时还会查找本机忽略目录 `.toolchains/rust-std` 和 `.toolchains/ziglang`。工具缺失则报错，不执行安装。仓库镜像设置只影响依赖下载；依赖缓存就绪后可离线验证。

`--features automation` 只用于隔离测试。跨机运行前先用 `tools/linux-core.ps1 -Automation` 生成独立 Linux 产物，令 `TEDR_LINUX_CORE` 指向 `target/isolated/x86_64-unknown-linux-musl/release/tedr-core`，再运行 `cargo test --release --locked --target-dir target/isolated -p tedr-core --features automation --test workflow -- lan --ignored --nocapture`。仅在获得目标主机授权后执行。

## 测试

控制操作：发送一次只提交一次，确认后清空对应草稿，未确认时不得静默重发。切换会话不串投，新建任务不沿用旧会话 ID，含空格的路径与参数保留原始边界。

在仓库根运行 `tedr-test.cmd`。默认只使用本机临时目录、模拟 Agent 和隐藏窗口。远端用例仅在显式授权的隔离目录运行。`tools/linux-core.ps1 -Automation` 构建隔离 Linux Core，正式版不带该开关。

窗口用例位于 [Rust 时间线回归](../core/tests/window/timeline.rs)，由 `tedr-test.cmd` 单独运行隐藏窗口阶段。1920 物理像素宽，150% 缩放，浅色。定位同一消息 ID，布局稳定后垂直偏差不超过 2 逻辑像素。复制测试通过 GPUI 派发 Ctrl+C，写入测试剪贴板，不覆盖系统剪贴板。

- `history_and_follow`：S01–S05、S07、S08、S10。SQLite 预置 300 条记录，自动化版 Core 通过 IPC 注入内容增量与状态变更。
- `selection_and_folding`：S06、S09。测试跨消息选择与复制、工具组展开及底部收起、代码展开。
- `own_turn_and_completion`：模拟 Codex 经实际会话通道执行发送、短回复完成、长回复跟随、手动脱离和拒绝发送。
- `hidden_gpui`：项目创建、长模型名截断、方向键与 Enter、模型切换后编辑焦点、Pi 推理菜单、草稿恢复和 Ctrl+K 搜索。
- `reading_and_questions`：中文 Markdown、表格、代码、错误、命令和文件审批、输入区接管、草稿和焦点恢复、单选、多选、自由回答及提交。

|编号|场景|
|---|---|
|S01|300 条历史连续上滚，首条可见消息单调向前|
|S02|分页前插后保留原可见行和偏移|
|S03|阅读历史时流式更新不推走阅读位置|
|S04|跟随长回复时没有反向跳动，尾部能稳定|
|S05|流式转完成不跳动|
|S06|展开、收起工具和长代码时保持操作锚点|
|S07|多次切换会话后恢复消息及偏移|
|S08|异步图片加载后保留阅读位置|
|S09|长消息跨块拖选和复制内容一致|
|S10|拖动滚动条到中段，再回到底部恢复跟随|

新轮次：本人发送确认后，提示行应位于可视区顶部 -2 到 +65 逻辑像素；短回复及完成时保持位置，长回复跟随，主动上滚后解除。失败、排队未执行、后台更新不触发定位。

历史实验记录：[传输](REPORT.md)、[优化](OPTIMIZATION.md)、[薄宿主](HOST.md)、[源码研究](RESEARCH.md)。其中的命令与源码路径已退役。完整 Runtime 见 [三机数据](lan.json) 和 [测量口径](../core/UPSTREAM.md)。
