# Rust 回归入口

`structured_activity_rows` 的 `helper-results.png`：检查两项子任务共用一组，第一项展开后仅结果显示复制按钮，第二项结果保持隐藏。1920×1182 已实际查看。

`pi_extension_before_idle_reply`：模拟 `get_state` 返回前插入可见扩展通知，分别验证仅通知时当前轮结束、扩展启动新执行时旧响应无效且后续回答保留。对应 Orca `rpc-turns.test.ts` 的两个竞争场景。

消息协调：`replay_scopes_named_channels_and_marked_followups` 验证同文、跨轮同 ID、迟到文本及隐藏帧；`late_replay_extends_native_stream_without_replacing_local_tail` 验证本地尾部保护和幂等；`rebuild_joins_exact_native_item_without_crossing_turns` 连续重建两次。`three_protocols_preserve_turns_across_restart` 包含 Codex 与 Pi 完整快照后迟到增量；`commentary_is_not_part_of_the_final_answer` 验证连续最终回答与单段降级。均为隔离测试，不代表真实模型验证。

历史保护：`ancestor_prefixes_oldest_first_exclude_later_turns`、`rejects_cycles_missing_parents_and_invalid_boundaries` 覆盖三层物理前缀及异常。`broken_parent_keeps_cached_rows_then_recovers` 验证真实 IPC 只读订阅、失败时保留缓存和游标以及原地恢复。`equal_length_replacement_invalidates_cursor` 覆盖普通 JSONL 已读前缀中间等长替换；`partial_line_waits_and_corrupt_line_rejects_the_batch` 区分半行和损坏整行。`output_image_preview` 检查生成图位置、点击和 Esc。Pi 终态与外部补入、Cursor 资源与 WAL 补入见协议覆盖表。

`one_interjection_can_span_multiple_blocks` 检查同一事件多帧；`late_completion_and_removal_never_settle_the_next_prompt` 检查迟到完成及撤销；`replay_corrects_closed_text_and_keeps_removals_across_restart` 检查正式短快照、撤销和重复打开；`unknown_local_submission_is_not_a_replay_anchor` 禁止按正文合并不同来源输入。

`acp_load_drains_before_response_and_reopens_once` 在 load 响应之前发送 300 条重放及一条异会话事件，验证两次启动均为 300 条。`load_is_scoped_and_bounded`、`inserting_an_earlier_turn_preserves_ids` 验证重放上限与身份。`structured_activity_rows` 展开计划并检查链接、失败与未知记录；`unsupported_frame_is_never_a_selection_source` 检查复制来源。以上为隔离模拟用例。

`paginated_steer_mirrors_across_reads` 逐条读取脱敏 ordinal 34697/34698 和 34951/34952，比较全量与增量结果。`paginated_steer_layout` 在 1800、1920、2560 三种宽度下验证两个问题、一张缩略图、前后回复与附件相对位置。`concurrent_blocks_and_repeated_stamps`、`compaction_precedes_kept_messages`、`transport_notice_after_work_or_recovery` 和 `named_plan_replaces_and_clears_same_item` 分别覆盖 Pi 与 ACP 的特定行为。

`three_protocols_preserve_turns_across_restart` 连续两次提交同文，验证跨轮工具 ID、计划快照、Pi 完整块校正及重启复读。`excludes_terminal_history_and_respects_codex_writer` 验证终端缓存不可见、不可订阅、不可发送且未删除。`plan_and_helpers` 检查双层折叠、计划正文和子任务。`whole_turn_is_one_disclosure_after_pagination_and_settle` 校验分页、折叠、正文复制及身份。`complete_turn_disclosure` 验证 3/2/2 命令组、失败日志、原生日志图片与请求正文。默认隐藏窗口 1920×1182，可设置 `TEDR_TEST_DEFAULT_WINDOW=1` 检查 1800×1170，`startup_resize` 另覆盖 2560×1334。跨协议样例不替代真实模型验证。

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
- `fast_stream_is_shown_as_it_arrives`：每 10 ms 一段的长回复，界面显示完成不得比 Core 晚 0.5 秒。
- `hidden_gpui`：项目创建、长模型名截断、方向键与 Enter、模型切换后编辑焦点、Pi 推理菜单、草稿恢复和 Ctrl+K 搜索。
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
|S07|多次切换会话后恢复消息及偏移|
|S08|异步图片加载后保留阅读位置|
|S09|长消息跨块拖选和复制内容一致|
|S10|拖动滚动条到中段，再回到底部恢复跟随|

新轮次：本人发送确认后，提示行应位于可视区顶部 -2 到 +65 逻辑像素；短回复及完成时保持位置，长回复跟随，主动上滚后解除。失败、排队未执行、后台更新不触发定位。

历史实验记录：[传输](REPORT.md)、[优化](OPTIMIZATION.md)、[薄宿主](HOST.md)、[源码研究](RESEARCH.md)。其中的命令与源码路径已退役。完整 Runtime 见 [三机数据](lan.json) 和 [测量口径](../core/UPSTREAM.md)。

Pi 重试与压缩：`pi_turn_failure_survives_until_settlement` 检查成功、重试耗尽、取消和部分结果，历史页应保留同轮摘要且没有临时运行状态。`structured_activity_rows` 使用隔离结构化消息，点击摘要展开后采集 `compaction-summary.png`，再次收起后正文不再可见。已查看 1920×1182 样例，不能替代最终三尺寸矩阵。
