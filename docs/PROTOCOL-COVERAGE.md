# 消息协议覆盖清单

Codex 12：`orca_codex_helpers.rs` 共享实时、历史接收者和通知解析。`receiver_snapshots_keep_order_labels_and_exclude_missing_threads` 验证接收者、标题及游标重开，`helper_snapshots_and_notifications_have_one_identity` 比较分段与完整导入，`helper_results_stay_in_parent_turn_after_restart` 验证两个子任务及结果重启后归属。未完成：独立子线程的迟到事件、跨轮再次委派和无父轮次活动恢复。

工具输入：Codex 11、Pi 10、Cursor 6 按需重建。`codex_command_history_preserves_argv_and_exit_status` 覆盖历史参数与退出码；`command_input_preserves_options_and_partial_updates` 覆盖额外字段、混合数组和部分更新；`process_links_results_and_preserves_answer_target` 比较折叠标题、展开正文和复制数据。历史工具内容沿用既有大小限制。

Codex 解析版本 10：`compaction_items_collapse_per_turn_across_imports` 核对历史压缩身份，`three_protocols_preserve_turns_across_restart` 包含压缩前后用量和重复完成。Orca `codex-structured-journal-items.test.ts` 的中断重试、显式和静默替换、steer 与 async 保护场景对应 `interrupted_retry_keeps_partial_reply` 和 `retry_reuses_draft_position_except_after_steer_or_async`。局部覆盖：断言持久化位置与可见内容，不等价于逐次记录 Orca tombstone；计划及思考的重试替换未完整覆盖。

Cursor ACP：`delayed_blocks_use_explicit_owner_without_switching_active_prompt` 验证迟到的具名文字、匿名思考、追加输入及链接；`tool_companions_follow_path_across_reordered_snapshots` 验证文件顺序变化、参数继承及图片资源；`settled_tool_companions_survive_late_drafts_and_reopen` 验证 SQLite 重开后拒绝未完成快照回退。这些为 tedr 隔离测试，并非上游全部原始用例。工具多媒体仍按内容位置编号，未证明媒体重排时身份稳定。

`storage.rs::catch_up` 在末行无法匹配时仍可补入两个已知原生位置之间的缺失项。按会话、记录 ID、类别、轮次和 item ID 校验，顺序冲突或重复 ID 不提交。补入和本地尾部重排在同一事务内完成；尾部仍有无法定位的新增帧时同时刷新和提示。`replay_fills_gaps_without_a_matching_tail_and_rejects_reordering` 验证中间工具、结果、同文输入、本地尾部、乱序拒绝及重开幂等。没有任何共同身份时仍不合并，未证明跨来源映射。

`history.rs` 校验 JSONL 已消费字节的 SHA-256，压缩源以解压后的完整行计算，半行不推进游标。`packed_prefix_tracks_complete_lines_across_rewrites` 覆盖同长度改写与半行补全。Pi 解析版本 8：普通及压缩输入统一经 `pi_branch.rs` 选择有效分支，`branch_change_reprojects_only_active_messages` 对照归档前后结果。压缩 Pi 文件以已锁定的 `tempfile`（从测试依赖移至运行依赖）提供匿名可寻址文件，关闭即释放，需要可用临时磁盘空间。这是 tedr 存储适配，不代表上游测试全量覆盖。

ACP 重放按 prompt、通道及 messageId 归属具名文本；追加输入按 eventId 分组，保留同一事件下的多帧文字和附件。恢复与原生刷新共用导入锁和会话代次检查，握手超时不取消已开始的重放事务。可越过本地通知定位已知记录；正式结束的快照可缩短已存文本，计划撤销后旧内容不能将其恢复。无法确定新增范围时保留本地历史并提示。尚缺无可信锚点外部补入、完整跨来源映射和所有过期任务竞争用例。

原生缓存重建保留首条匹配消息之前的本地记录；已关联本地 ID 用 SQLite 消息 JSON 内部标记 `linked` 在再次重建时沿用。实时完整快照关闭对应流式块，忽略其后迟到的增量，允许后续完整快照校正。

Orca `bab3c9a4af65e9963174912a6e5bc40e41728bee`，源路径相对 `src/`，许可见 `core/vendor/orca/LICENSE`。状态按整模块判定；下列 Rust 回归只能证明对应行为，不能证明整个 TS 测试套件等价。未列出的传递依赖尚待审查。

| 上游文件及关键依赖 | 上游测试 | Rust 对应及已验证范围 | 状态及差异 |
| --- | --- | --- | --- |
| main/native-chat/transcript-history/codex/codex-local-history.ts → codex-rollout-history-source.ts、transcript-streaming/transcript-stream-lines.ts | journal-codex-history.test.ts、oversized_checkpoint_keeps_ordinal_and_physical_boundary | history/orca_lineage.rs：三层 history_base、活动/归档/zstd、严格字节与 ordinal 边界、超限 compacted 仅保留头部，按物理长度计数 | 未完成：文件变动全矩阵 |
| main/codex/history/rollouts/codex-rollout-item-projection.ts → structured/items/codex-image-item-translation.ts | transcript-line-decoders-codex.test.ts | orca_codex_image.rs：内嵌图、超限和无效编码、单次生成；intervening_usage_does_not_detach_local_image | 未完成：不直接打开 savedPath；远端文件读取须另有受信资源通道 |
| main/native-chat/agent-session-journal/history-import/journal-codex-history.ts → journal-codex-history-placement.ts | journal-codex-history.test.ts | history/orca_codex.rs：split_lifecycle_replaces_started_and_keeps_terminal，开始、完成、迟到、跨批次耗时 | 未完成：多轮交错时的完整所有权和位置协调 |
| main/codex/history/journal-views/codex-history-import-plan.ts → codex-history-observations.ts、codex-history-item-keys.ts、codex-history-helper-import.ts | journal-codex-history.test.ts | helper_notifications_and_replayed_items_do_not_open_turns | 未完成：完整 helper、saved constraints 与历史覆盖关系 |
| main/pi/rpc/rpc-messages.ts → rpc-message-dispatch.ts | rpc-messages.test.ts | providers/pi.rs：concurrent_blocks_and_repeated_stamps，160 个块、迟到增量、相同时间戳及 256 上限 | 未完成：全套事件断言及 usage/custom 块 |
| main/pi/rpc/rpc-turns.ts → rpc-idle-check.ts、rpc-joined-turns.ts、rpc-retry-activity.ts、rpc-compaction.ts | rpc-turns.test.ts 两种扩展竞争 → pi_extension_before_idle_reply；本地 pi_turn_failure_survives_until_settlement | 有界队列顺序交付空闲确认、代次和 revision 检查；重试和压缩活动独立清理；解析版本 9 恢复压缩摘要折叠 | 未完成：joined-turns、主动压缩与外部追加竞争 |
| main/native-chat/agent-session-journal/history-import/journal-pi-active-branch.ts → Pi entry decoder | rpc-history-catch-up.test.ts | history/pi_branch.rs：compaction_precedes_kept_messages、branch_change_reprojects_only_active_messages | 未完成：用偏移索引而非临时 SQLite，尚缺大文件与异常分支全套对照 |
| main/pi/rpc/history/rpc-history-import.ts → rpc-history-catch-up.ts、rpc-history-journal-view.ts | rpc-history-catch-up.test.ts | external_tail_waits_for_terminal_assistant：外部补入保留未结束尾部及工具循环；pi_blocks_keep_attachments_and_hide_extension_state：图片、扩展、文件提及、执行和中断 | 未完成：完整的 RPC 与磁盘双源协调 |
| main/pi/rpc/prompts/rpc-assistant-failure.ts | pi_turn_failure_survives_until_settlement | providers/orca_pi_failure.rs：直接失败、重试成功、重试耗尽和中断 | 未完成：不读取凭据，未进行登录来源分类 |
| main/acp/timeline/acp-session-update.ts → acp-turn-messages.ts、acp-tool-companion-events.ts | acp-turn-message-numbering.test.ts | providers/cursor、sessions/stream：文本、工具、资源、空增量过滤 | 未完成：完整消息编号和伴随事件 |
| main/acp/timeline/acp-plan-update.ts | 本地 named_plan_replaces_and_clears_same_item | 标准计划与命名计划，按 ID 覆盖，清除帧隐藏 | 未完成：完整帧保留及重放 |
| main/acp/acp-dialects/cursor-dialect.ts → acp-reply-notice-failure.ts | cursor-dialect.test.ts | transport_notice_after_work_or_recovery：部分输出、传输错误、恢复及引用 | 未完成：后台任务保留期限与原始错误详情 |
| main/acp/history/acp-history-replay.ts → acp-history-turn-matching.ts、acp-history-journal-overlay.ts、acp-history-native-followups.ts | acp-history-catch-up-batches.test.ts；本地 acp_load_drains_before_response_and_reopens_once | providers/orca_acp_replay.rs、process.rs、storage.rs，按会话和响应边界收集，300 帧连续两次装载；SQLite 事务分批补入 | 未完成：仅空库和已知末行身份可补入；未移植全文候选匹配、未答请求与完整上游批次矩阵 |
| main/acp/options/acp-resume-cursor-sync.ts → cursor-model-catalog.ts | acp-resume-cursor-sync.test.ts | providers/cursor、models：模型目录与设置回读 | 未完成：完整恢复测试 |
| shared/native-chat/transcript/folding/native-chat-turn-fold.ts → native-chat-repeated-bot-answer.ts、turns/native-chat-turn-grouping.ts | native-chat-turn-fold.test.ts、native-chat-turn-grouping.test.ts | protocol/src/timeline/fold.rs、orca_turns.rs：steer_keeps_previous_and_first_split_reply | 未完成：机器人重复回复、委派来源、hook 及跨轮细节 |
| Cursor 终端启动、CLI 恢复 | 排除测试 excludes_terminal_history_and_respects_codex_writer | 无执行器 | 不适用于 tedr：仅支持 ACP |

## 消息语义与验证

适用性核对：Orca `main/acp/session/start/acp-structured-handshake.ts` 仅在 `spec.historyCatchUp` 打开时调用通用重放补入；`main/cursor/cursor-acp-launch-spec.ts` 未开启该选项。OpenCode 的用户文本认领、Antigravity 专用提示词前缀不能当作 Cursor 的协议保证。tedr 的有界捕获、独立数据库读取和精确身份补入是本地适配。`cursor_index_tracks_store_and_wal_not_just_metadata`、`replay_keeps_visible_prompt_and_rich_output` 验证来源和内容块，不证明完整上游覆盖。

| 对象 | 身份、更新、展示及复制 | 状态 |
|---|---|---|
| Codex 分页输入 | 结构化输入负责正文；同轮镜像正文及图片槽位一致时补图；允许中间出现用量事件。`intervening_usage_does_not_detach_local_image` | 未完成：跨文件与生成图片 |
| Pi 文本 | 缺失 contentIndex 时使用 0，消息终态替换对应块；工具切断前后匿名块。`three_protocols_preserve_turns_across_restart` | 未完成：重试、扩展与外部补入 |
| 可见答复 | 同一投影范围选择和复制，不再二次排除已保留的 commentary。`visible_commentary_is_copyable` | 未完成：重新发送附件、引用与机器人边界 |
| ACP 工具 | 按轮次与调用 ID 更新，不让缺字段覆盖名称、输入、退出码及终态。 | 未完成：结构化工具详情与后台任务 |
| ACP 计划 | 有序 PlanStep 列表，按计划 ID 替换，移除时写清除标记；可复制文本在阅读投影时生成 | 未完成：上游重放全量测试 |
| 资源和异常 | Resource 保存名称和 URI；仅 HTTP(S) 使用链接。未支持行在选字前替换为固定提示。 | 未完成：完整资源内容与错误详情分类 |
