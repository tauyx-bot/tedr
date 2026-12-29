# 消息协议覆盖清单

Cursor ACP `session/load`：会话身份不一致拒绝恢复；输入无可靠轮次归属或重放超限分别返回 `history_unmatched`、`replay_limit`，不导入该批次，不撤销已确认的会话。原生文件读取失败与数据库提交失败分别处理。

Cursor 图片输入：仅剥离完整的 `image_files`、`timestamp`、`user_query` 外层组合，不按清单打开文件。`cursor_image_envelope_preserves_user_content` 覆盖嵌套引用、未闭合与尾随文字；`cursor_image_upgrade_reuses_identity_once` 验证旧游标重读、身份稳定与增量读取。

| 接入 | 身份与恢复边界 |
|---|---|
| Codex App Server | 按客户端消息、原生轮次及 Item ID 关联。完整快照可校正流式回答；独立子线程与重复委派不能仅凭接收者推断父轮次。 |
| Pi RPC | 读取有效分支；用户回显时间戳有歧义时保留记录。旧格式位置和跨批时间戳不能单独证明身份。 |
| Claude Code 2.1.358 | Stream JSON 按消息 ID、块索引与完整帧 UUID 校正正文，不过滤字面标签。工具参数分片在块结束后合并，完整帧按工具 ID 校正。`aborted_streaming`、`aborted_tools` 为中断。按请求 ID 与工具 ID 响应审批；MCP 支持确认和简单标量表单，不支持 URL。JSONL 按 UUID 父链恢复，子任务独立历史、压缩边界和跨来源块身份尚未完整覆盖。 |
| Cursor ACP | 按 prompt、message 和 event 身份重放，保持有界接收。SQLite 读取位置不等于消息身份；设置以实际回读为准。 |

历史行与游标同事务提交。没有可信锚点时保留本地内容并提示，不按正文相同认领。连接或轮次变化时放弃过期读取。非连续轮次共享过程入口，保留原始顺序。

Codex 分页父段必须完整覆盖指定序号和换行边界。仅允许在完整前缀之后恰好多计下一行的单个 `{`，该字节不参与投影。普通子段和 Zstd 流可从有原生身份的 `task_started` 展示近期轮次；续段缺少起点时仅预览能确认轮次、消息身份及终态的回复。复用文件头和正式解析器，不提交局部游标。`Batch.reason` 使用 `HistoryIssue` 区分缺源、读取失败和身份未确认，失败不得清空旧页。

## 上游与实现对应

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
| main/acp/history/acp-history-replay.ts → acp-history-turn-matching.ts、acp-history-journal-overlay.ts、acp-history-native-followups.ts | acp-history-catch-up-batches.test.ts；本地 acp_load_drains_before_response_and_reopens_once、replay_fills_gaps_without_a_matching_tail_and_rejects_reordering | providers/orca_acp_replay.rs、process.rs、storage.rs：有界接收，按已确认的右侧记录补前缀和中间缺口；仅空库或末行身份匹配时追加尾部 | 未完成：未答请求与完整上游批次矩阵；无可靠位置时保留原记录，不按正文猜测 |
| main/acp/options/acp-resume-cursor-sync.ts → cursor-model-catalog.ts | acp-resume-cursor-sync.test.ts | providers/cursor、models：模型目录与设置回读 | 未完成：完整恢复测试 |
| shared/native-chat/transcript/folding/native-chat-turn-fold.ts → native-chat-repeated-bot-answer.ts、turns/native-chat-turn-grouping.ts | native-chat-turn-fold.test.ts、native-chat-turn-grouping.test.ts | protocol/src/timeline/fold.rs、orca_turns.rs：steer_keeps_previous_and_first_split_reply | 未完成：机器人重复回复、委派来源、hook 及跨轮细节 |
| Cursor 终端启动、CLI 恢复 | 排除测试 excludes_terminal_history_and_respects_codex_writer | 无执行器 | 不适用于 tedr：仅支持 ACP |

## 消息语义与验证

适用性核对：Orca `main/acp/session/start/acp-structured-handshake.ts` 仅在 `spec.historyCatchUp` 打开时调用通用重放补入；`main/cursor/cursor-acp-launch-spec.ts` 未开启该选项。OpenCode 的用户文本认领、Antigravity 专用提示词前缀不能当作 Cursor 的协议保证。tedr 的有界捕获、独立数据库读取和精确身份补入是本地适配。`cursor_index_tracks_store_and_wal_not_just_metadata`、`replay_keeps_visible_prompt_and_rich_output` 验证来源和内容块，不证明完整上游覆盖。

| 对象 | 身份、更新、展示及复制 | 状态 |
|---|---|---|
| Codex 分页输入 | 结构化输入负责正文；同轮镜像正文及图片槽位一致时补图；允许中间出现用量事件。`intervening_usage_does_not_detach_local_image` | 未完成：跨文件与生成图片 |
| Pi 文本 | 缺失 contentIndex 时使用 0，消息终态替换对应块；历史重试由终态校正失败原因，保留部分答复。`pi_turn_failure_survives_until_settlement` | 未完成：扩展与外部补入的全部竞争场景 |
| 可见答复 | 复制按原轮回复索引；重发按会话和用户消息 ID 恢复已保存图片，跨页不使用相邻正文匹配。 | 未完成：引用与机器人边界 |
| ACP 工具 | SDK 解码调用、内容块和 Diff；按轮次与调用 ID 更新，文件变更按路径定位。显式空文本不回退到原始输出。 | 未完成：结构化工具详情与后台任务 |
| ACP 计划 | 有序 PlanStep 列表，按计划 ID 替换，移除时写清除标记；可复制文本在阅读投影时生成 | 未完成：上游重放全量测试 |
| 资源和异常 | Resource 保存名称和 URI；仅 HTTP(S) 使用链接。未支持行在选字前替换为固定提示。 | 未完成：完整资源内容与错误详情分类 |

## 原生索引与配置

Codex 按原生 `threads.archived` 显式更新可见性，归档不移除父链、消息或身份映射。扫描失败或增量未返回记录不表示删除。模型及强度只用同一会话、同一模型的原生记录补缺；Pi 使用 `provider/modelId`，Cursor 优先使用 ACP 会话能力。
