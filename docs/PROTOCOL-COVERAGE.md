# 消息协议覆盖清单

Orca `bab3c9a4af65e9963174912a6e5bc40e41728bee`，源路径相对 `src/`，许可见 `core/vendor/orca/LICENSE`。状态按整模块判定；下列 Rust 回归只能证明对应行为，不能证明整个 TS 测试套件等价。未列出的传递依赖尚待审查。

| 上游文件及关键依赖 | 上游测试 | Rust 对应及已验证范围 | 状态及差异 |
| --- | --- | --- | --- |
| main/native-chat/transcript-history/codex/codex-local-history.ts → transcript-decoding/transcript-line-decoders-codex.ts | journal-codex-history.test.ts、transcript-line-decoders-codex.test.ts | history/orca_codex.rs：paginated_steer_mirrors_across_reads，按 session_meta 选择来源，四条 ordinal 在分批读取和全量读取中一致 | 未完成：history_base 跨文件谱系、摘要校验与损坏图片测试 |
| main/codex/history/rollouts/codex-rollout-item-projection.ts → structured/items/codex-image-item-translation.ts | transcript-line-decoders-codex.test.ts | 内嵌图补入随后结构化 local_image，不读取路径 | 未完成：非相邻来源、生成图片及完整资源解析 |
| main/native-chat/agent-session-journal/history-import/journal-codex-history.ts → journal-codex-history-placement.ts | journal-codex-history.test.ts | history/orca_codex.rs：原生轮次、client_id、phase、工具、耗时 | 未完成：跨批次起止事件、所有权及重新排序 |
| main/codex/history/journal-views/codex-history-import-plan.ts → codex-history-observations.ts、codex-history-item-keys.ts、codex-history-helper-import.ts | journal-codex-history.test.ts | helper_notifications_and_replayed_items_do_not_open_turns | 未完成：完整 helper、saved constraints 与历史覆盖关系 |
| main/pi/rpc/rpc-messages.ts → rpc-message-dispatch.ts | rpc-messages.test.ts | providers/pi.rs：concurrent_blocks_and_repeated_stamps，160 个块、迟到增量、相同时间戳及 256 上限 | 未完成：全套事件断言及 usage/custom 块 |
| main/pi/rpc/rpc-turns.ts → rpc-idle-check.ts、rpc-joined-turns.ts、rpc-retry-activity.ts | rpc-turns.test.ts | providers/pi、sessions/events：空闲确认、代次和 revision 检查 | 未完成：扩展竞争用例、重试活动及 joined-turns |
| main/native-chat/agent-session-journal/history-import/journal-pi-active-branch.ts → Pi entry decoder | rpc-history-catch-up.test.ts | history/pi_branch.rs：compaction_precedes_kept_messages、branch_change_reprojects_only_active_messages | 未完成：用偏移索引而非临时 SQLite，尚缺大文件与异常分支全套对照 |
| main/pi/rpc/history/rpc-history-import.ts → rpc-history-catch-up.ts、rpc-history-journal-view.ts | rpc-history-catch-up.test.ts | history、sessions/stream、storage：历史增量和事务游标 | 未完成：未答请求的完整跟踪 |
| main/acp/timeline/acp-session-update.ts → acp-turn-messages.ts、acp-tool-companion-events.ts | acp-turn-message-numbering.test.ts | providers/cursor、sessions/stream：文本、工具、资源、空增量过滤 | 未完成：完整消息编号和伴随事件 |
| main/acp/timeline/acp-plan-update.ts | 本地 named_plan_replaces_and_clears_same_item | 标准计划与命名计划，按 ID 覆盖，清除帧隐藏 | 未完成：完整帧保留及重放 |
| main/acp/acp-dialects/cursor-dialect.ts → acp-reply-notice-failure.ts | cursor-dialect.test.ts | transport_notice_after_work_or_recovery：部分输出、传输错误、恢复及引用 | 未完成：后台任务保留期限与原始错误详情 |
| main/acp/history/acp-history-replay.ts → acp-history-turn-matching.ts、acp-history-journal-overlay.ts、acp-history-native-followups.ts | acp-history-catch-up-batches.test.ts | history::cursor：仅读 ACP SQLite；排除终端历史 | 未完成：ACP 重放合并、未答请求和分批幂等性 |
| main/acp/options/acp-resume-cursor-sync.ts → cursor-model-catalog.ts | acp-resume-cursor-sync.test.ts | providers/cursor、models：模型目录与设置回读 | 未完成：完整恢复测试 |
| shared/native-chat/transcript/folding/native-chat-turn-fold.ts → native-chat-repeated-bot-answer.ts、turns/native-chat-turn-grouping.ts | native-chat-turn-fold.test.ts、native-chat-turn-grouping.test.ts | protocol/src/timeline/fold.rs、orca_turns.rs：steer_keeps_previous_and_first_split_reply | 未完成：机器人重复回复、委派来源、hook 及跨轮细节 |
| Cursor 终端启动、CLI 恢复 | 排除测试 excludes_terminal_history_and_respects_codex_writer | 无执行器 | 不适用于 tedr：仅支持 ACP |
