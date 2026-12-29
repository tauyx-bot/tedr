# Rust Core 来源与验证

`providers/orca_codex_helpers.rs` 适配 Orca `bab3c9a4` 的 `codex/structured/items/codex-collab-agent-{tool-call,item-translation}.ts`。tedr 将派发与追加投递分开；等待不视为终态，显式跨轮派发更新所属轮次，恢复时拒绝已退出轮次的重放。验证见 `helper_wait_is_not_terminal_and_only_new_spawn_reopens`。

Codex 子线程归属参考 Orca `bab3c9a4` (MIT) `codex-state-thread-info.ts` 与 `session-scanner-codex-non-user-origin.ts`。只读 SQLite 的 `thread_spawn_edges`、原生来源和 `thread/list` 汇入同一记录；`sideChat` / `side_chat` 为显式旁聊标签适配，不根据 fork、历史分段、标题或正文推断。缺少可靠关系的其他 Provider 不作推断。

同一 Claude 子任务的再委派参考 Orca `bab3c9a4`（Lovecast Inc., MIT）`src/main/claude/background-tasks/claude-task-invocations.ts`。只接受当前轮已观察到的新 `SendMessage` 调用和明确的 `local_agent` 启动，未覆盖隐式唤醒及任务名册恢复。

Claude 历史参考 Orca `bab3c9a4`（Lovecast Inc., MIT）`src/main/claude/transcripts/claude-transcript-tail.ts`、`src/main/native-chat/transcript-decoding/transcript-turn-markers.ts` 和 `transcript-line-decoders-claude.ts`。按逻辑父链跨压缩边界，`interruptedMessageId` 区分中断通知和普通用户原文。

Claude 中断终态参考 Orca `bab3c9a4`（Lovecast Inc., MIT）`src/main/claude/structured/turns/claude-result-outcome.ts` 和 `__fixtures__/claude-lifecycle-capture-interrupt-lost.jsonl`。`aborted_streaming`、`aborted_tools` 优先于错误标记。

Claude MCP 表单参考 Orca `bab3c9a4`（Lovecast Inc., MIT）`src/main/claude/structured/permissions/claude-mcp-elicitation.ts`。`providers/interactions.rs` 复用现有问答，空表单须人确认，最多四个简单字段；当前所有显示字段均需填写。URL、复杂约束和无法完整展示的表单拒绝，未移植 URL 打开流程。

`providers/orca_claude_patch.rs` 局部适配 Orca `bab3c9a4`（Lovecast Inc., MIT）`src/main/native-chat/transcript-decoding/claude-edit-patch.ts` 和 `src/main/claude/structured/journal/claude-message-journaling.ts`。单个成功结果的原生补丁转统一差异，不读取现有文件；未移植上游制表符推断。

Claude 任务与上下文参考 Orca `bab3c9a4` 的 `src/main/claude/child-work/claude-child-work-decoder.ts`、`context-usage/claude-context-usage.ts` 和 `structured/permissions/claude-prompt-registry.ts`（Lovecast Inc., MIT）。仅匹配主回答模型的窗口，不以总用量代替上下文；任务按当前连接的任务和调用身份归属，尚未移植重委派和自动唤醒。

`providers/claude.rs` 参考 Orca `bab3c9a4`（Lovecast Inc., MIT）`src/main/claude/structured/journal/claude-streamed-block-identity.ts`：按原生消息 ID 和同类块次序关联流式及完整正文，未移植 Relay 续传；不按正文猜测或删除标签。

Cursor ACP 参考 Orca `src/main/cursor/cursor-acp-workspace-trust.ts` 的启动参数位置。tedr 按个人项目约定，所有 Cursor ACP 进程默认 `--trust --force`，不维护目录授权表，不修改 Cursor 全局配置；明确拒绝的命令仍由 CLI 拦截。

`protocol/src/timeline/orca_quote.rs` 局部移植 Orca `bab3c9a4`（Lovecast Inc., MIT）`src/shared/native-chat/input/quotes/native-chat-quote-selection.ts` 的格式化与追加函数。测试复用 `input/commands/native-chat-side-chat-command.test.ts` 中的单段及连续引用输入与引用部分断言，不移植侧聊命令和 DOM 选区。

`providers/orca_codex_helpers.rs` 局部移植 Orca `bab3c9a4` 的 `src/main/codex/structured/items/codex-collab-agent-tool-call.ts`（Lovecast Inc., MIT）：开始和完成事件接收者并集、notFound 过滤及 80 UTF-16 单元标题。tedr 将父线程快照与结构化通知投影到既有工具及结果行，尚未覆盖独立子线程的全部状态回填。

工具详情：Orca `bab3c9a4` 的 `src/shared/native-chat/tools/native-chat-tool-input-text.ts`（Lovecast Inc., MIT）为 `providers/events.rs` 的 command、cmd 和纯字符串 argv 行为参考。保留额外参数对象供展开及复制；未移植完整 POSIX shell 语法分析。

Orca `bab3c9a4`（Lovecast Inc., MIT）`src/main/acp/timeline/acp-tool-companion-events.ts`、`src/shared/native-chat/tools/native-chat-companion-diff.ts`、`src/main/acp/acp-dialects/cursor-dialect.ts`：`providers/events.rs` 局部适配调用 ID 与路径组成的 Diff 身份、空旧内容表示新文件。图片与链接沿用 tedr 的结构化媒体解码和 Zeron 分组。终端帧未完整移植。

补充参考：[Alma](https://github.com/yetone/alma) `719f797a`（MIT），仅用于核对后端缺口，未移植源码。

## Orca 轮次规则

Codex `bab3c9a4`（Lovecast Inc., MIT）：局部适配 `src/main/codex/structured/journal/codex-structured-journal-compactions.ts`、`codex-open-text-items.ts` 和 `src/main/codex/app-server/codex-relay-item-continuation.ts`。`providers/codex.rs` 在单连接、单活动轮次内记录压缩用量和开放回答；`sessions/stream.rs` 沿用已写入位置，改写原生 item ID。上游撤销日志由当前轮次内的过期 ID 集合及原位覆盖替代，未实现跨连接撤销日志。

Pi 活动局部适配 Orca `bab3c9a4` 的 `src/main/pi/rpc/rpc-retry-activity.ts`、`rpc-compaction.ts`（Lovecast Inc., MIT）。重试仅显示临时状态，不回显原始诊断。压缩成功保留可用摘要和估计 token 数，取消不创建错误行。未覆盖主动请求压缩的等待队列。

Orca `bab3c9a4` 的 `src/main/pi/rpc/rpc-turns.ts`、`rpc-idle-check.ts`、`rpc-turns.test.ts` 为 Pi 空闲竞争行为参考。Rust 走现有进程有界队列和会话代次；模拟 RPC 工作流使用自有进程和 SQLite 断言。除 `agent_settled` 外还支持仅有 `agent_end` 时查询确认，未将结束通知直接判定为成功。

`history/orca_lineage.rs` 的 `rollout_line` 局部适配 Orca `bab3c9a4`（Lovecast Inc., MIT）`src/main/native-chat/transcript-history/codex/codex-local-history.ts` 和 `src/main/native-chat/transcript-streaming/transcript-stream-lines.ts`。使用 Rust `BufRead` 计数并跳过 16 MiB 以上的标准 compacted 检查点；活动文件半行等后续追加，父段要求完整边界。

`providers/orca_acp_replay.rs` 局部适配 Orca `bab3c9a4`（Lovecast Inc., MIT）`src/main/acp/history/acp-history-replay.ts` 的标记输入边界及 `src/main/acp/timeline/acp-turn-messages.ts` 的具名通道归属。限定于单次有界重放，未引入跨连接 owner 缓存或其他 Agent 的正文匹配策略。测试为本地组合样例。

同一固定提交的新增适配（Lovecast Inc., MIT）：

- `src/main/native-chat/transcript-history/codex/{codex-local-history,codex-rollout-history-source}.ts`、`src/main/native-chat/agent-session-journal/history-import/{journal-codex-history.test,codex-history-test-fixture}.ts` → `src/history/orca_lineage.rs`。只在同一会话根内解析物理前缀；比较首行字节代替存储首行摘要。
- `src/main/codex/structured/items/codex-image-item-translation.ts`、`src/main/native-chat/transcript-decoding/transcript-line-decoders-codex.test.ts` → `src/providers/orca_codex_image.rs`、`src/history/orca_codex.rs`。只保留内嵌预览，不按记录路径读取本机文件。
- `src/main/pi/rpc/prompts/rpc-assistant-failure.ts` → `src/providers/orca_pi_failure.rs`。保留重试终态，不查询凭据。`src/main/pi/rpc/history/rpc-history-import.ts` 的 completedPiHistory 和 `rpc-history-catch-up.test.ts` → Pi 分支读取器的增量游标规则。
- `src/main/ai-vault/scanners/cursor/session-scanner-cursor-acp-sessions.ts` 为活动时间参考。tedr 同时检查 WAL，保留本机项目历史发现；不扫描终端记录。

`src/main/acp/history/acp-history-replay.ts` → `core/src/providers/orca_acp_replay.rs`，局部移植 AcpLoadHistory 的同会话过滤、20,000 帧或 16 MiB 限额及重放内容归属。Rust 适配将控制响应作为边界，SQLite 按 256 行分批提交到同一事务。未移植完整 Journal Overlay。`src/shared/native-chat/native-chat-types.ts` 为内容块语义参考。许可与版本见下。

局部 Rust 适配：`codex-local-history.ts`、`transcript-line-decoders-codex.ts` 的分页来源选择，`native-chat-turn-fold.ts` 的追加回复保留，`rpc-messages.ts` 的时间戳编号和文件变更（含 `provider-timeline-replacement-patch.ts` 的空旧文件分支），`rpc-idle-check.ts` 的空闲确认，以及 `cursor-dialect.ts`、`acp-reply-notice-failure.ts` 的独立错误帧判断。原始路径、关联测试、差异见 [覆盖矩阵](../docs/PROTOCOL-COVERAGE.md)。

新增分支读取参考 `src/main/native-chat/agent-session-journal/history-import/journal-pi-active-branch.ts`，Rust 对应 `src/history/pi_branch.rs`，用文件偏移代替临时 SQLite 保存原始行，分支切换触发重投影。ACP 标准计划更新参考 `src/main/acp/timeline/acp-plan-update.ts`，Cursor 请求差异参考 `src/main/acp/acp-dialects/cursor-dialect.ts`。详见[覆盖与差异](../docs/PROTOCOL-COVERAGE.md)。

固定 `stablyai/orca@bab3c9a4af65e9963174912a6e5bc40e41728bee`，Copyright (c) 2026 Lovecast Inc.，[MIT](vendor/orca/LICENSE)。TypeScript 模块依赖 Orca Journal 与 UI，不能作为 Rust crate 引用，以下为规则和样例的局部等价适配，不引入其宿主：

- `src/main/ai-vault/scanners/codex/session-scanner-codex-request-text.ts` 和 `src/main/native-chat/agent-session-journal/history-import/journal-codex-history.ts` → `src/history/orca_codex.rs`：按已知上下文和最后一个请求标题提取正文；保留结构化图片、轮次来源、阶段和耗时。测试使用脱敏混合记录。
- `src/shared/native-chat/transcript/turns/native-chat-turn-grouping.ts`、`folding/native-chat-turn-fold.ts` 及其测试 → `protocol/src/timeline/fold.rs`：优先原生轮次，缺少时使用用户锚点；保留交互和最终文本。`app/tedr/src/timeline/model/orca_turns.rs` 负责投影行组装、两级工具组和 GPUI 阅读锚点；不包含 Orca 特有的代理邮箱、插件和 hook UI。

`providers/codex.rs`、`pi.rs`、`cursor.rs`、`interactions.rs` 是本地协议适配，并非 Orca 整模块移植。`runtime/models.rs` 参考其缓存和选择规则。Herdr 的现有分帧和进程组代码未因本轮拆分而改变。

- Herdr Core `b7a5ad18f4c96ed49d1242d7aa43dc07abfde70e`，Apache-2.0。`protocol/vendor/herdr/wire.rs` 保留上游分帧和测试；`core/src/process.rs` 局部适配进程组和 Windows Job，直接使用 Rust ChildExt 持有的主线程句柄。无需启动 Herdr 服务。
- Orca `bab3c9a4af65e9963174912a6e5bc40e41728bee`，MIT。模型记忆、恢复与目录缓存为行为参考，非 TypeScript Runtime 移植。
- [ACP Rust SDK 5.10.0](https://docs.rs/agent-client-protocol/5.10.0/) 及其 [Schema 1.26.1](https://docs.rs/agent-client-protocol-schema/1.26.1/)（Apache-2.0）：直接用 `v1::schema` 和 `JsonRpcMessage`，不启用完整连接。SDK Lines 内部无界通道不提供 tedr 所需的回放总量与首帧确认边界。Pipe 是唯一 stdout 消费者和请求 ID 匹配者。
- [pi-rpc 0.5.0](https://docs.rs/pi-rpc/0.5.0/)（Apache-2.0）：复用 JSONL、`v1_10::AssistantEvent` 兼容子集及 `ContentBlock`。本轮核对 crates.io 未见更高非撤回版本。本机 Pi 1.11.0 的 `dist/modes/rpc/rpc-mode.js` 中 `prompt` 可回报 `disposition: handled`，由宿主单独处理；未用旧版本冒充握手。`session_file` 的 v3 入口不替代旧格式、归档、分支和游标读取。
- [Codex rust-v0.180.0 App Server v2](https://github.com/openai/codex/tree/rust-v0.180.0/codex-rs/app-server-protocol/schema/json/v2)：核对 `TurnCompletedNotification` 的 `TurnStatus` 枚举，未复制源码。完整协议 crate 依赖 Codex 内部模块，暂未证明生成全量类型或额外客户端能减少维护量；仍用原生 JSON、现有 `TurnStatus` 和 `MessagePhase`。

- [similar 2.7.0](https://docs.rs/similar/2.7.0/)（Apache-2.0）：Core 直接复用工作区锁定版的 `text` 功能生成 ACP 编辑 Diff。按 Orca `provider-timeline-bounded-patch.ts` 取 4 行上下文和 25 ms 搜索时限；使用 Rust 库近似回退，不保证与 jsdiff 逐字相同。

## 隔离 Release 测量

`tests/workflow.rs` 的 lan 测试使用 automation 构建、临时数据库和模拟 Agent。运行编号 19fdfea0c9bc4d9388e186db57b1f523。每机 10 次探测与已连接 Codex 模拟回复，取中位数。RSS 只含 Core，两个会话为 Codex 和 Pi。上传每种大小各一次，另验 SHA256。

|机器|空载 / 双会话 MiB|探测 ms|回复 ms|1 / 10 MiB 上传 ms|
|---|---:|---:|---:|---:|
|Windows|8.84 / 9.79|0.050|0.598|1.64 / 8.47|
|ubuntu26|3.88 / 4.42|0.470|1.328|35.30 / 124.85|
|5.180|3.89 / 4.43|0.444|1.092|11.43 / 98.04|

Windows 单次创建 2.229 ms，Job 0.041 ms，恢复阶段 0.006 ms，初始化另计 19.195 ms。回复计时从客户端发送至收到匹配文本，不含 GPUI 绘制或冷启动。不能据此推算真实模型耗时。跨机业务明文 TCP，仅建连时认证，不提供传输保密性。
- `tedr_protocol::data_frame` 使用 Herdr `wire::decode_header` 读取 Tokio `LengthDelimitedCodec` 缓冲的完整帧，握手及桌面响应仅允许通道 0，Core 上传另允许通道 1。测试见 `protocol/src/reconnect.rs`。
- 上传使用 Herdr `wire::encode` 直接生成队列帧。Core 通过 `bytes::Bytes` 传递已校验的 Tokio 完整帧，本地写入仅借用负载，远端直接转发，队列消费或关闭后释放。分块上限统一为 `tedr_protocol::UPLOAD_CHUNK`。回归：`upload_frames_preserve_binary_boundaries_and_abort`、`remote_upload_forwards_frame_and_aborts_on_disconnect`。
- `transport/upload.rs` 使用已有 `tempfile` 的 `TempPath` 管理未提交附件，写入完整且刷新成功后才 `keep`。回归：`upload_task_cancellation_removes_uncommitted_file`。
- `scopeguard` 1.2 的 `defer!` 绑定 `Link::call` 和 `Pipe::call` 的响应记录与请求生命周期。任务在排队或等待回复时被取消也释放对应记录，不重发请求。回归：`cancelled_call_releases_only_its_own_reply_slot`。
- `process.rs` 的共享管道使用 `pi-rpc` 0.5.0 `codec::encode` 和 `JsonlReader` 处理 JSONL。发送上限 24 MiB（不含 LF），接收上限 16 MiB；编码器自带 512 层嵌套限制。各 Provider 仍负责原生消息结构。回归：`jsonl_requests_keep_wire_bytes_and_exclude_terminator_from_limit`。
- Pi 模型目录及输入回执复用 `pi_rpc::protocol::{Models, Disposition, PromptDisposition}`。`Command` 不公开线格式，保留共用 Pipe；`SessionState` 要求当前部分响应缺失的队列字段，不用它拒绝有效历史。回归：`only_confirmed_handled_input_finishes_without_streaming`。
- Cursor 实时与回放共用 ACP `SessionUpdate`，标准计划和 Markdown 直接借用输入。Schema 1.26.1 的 `VecSkipError` 会跳过缺字段的步骤，故仅对缺少 priority/status 的旧步骤补 SDK 枚举值；解析失败产生的空列表不视作显式清空。回归：`plan_updates_preserve_legacy_steps_and_reject_invalid_clears`。
- Cursor 目录、会话确认与回放共用 ACP `SessionConfigOptionCategory`。精简选项可能缺少 `SessionConfigSelectOption` 要求的 `name`，保留原始选项，仅缺少字符串类别时取 ID；实时与回放只接收数组配置通知。回归：`partial_cursor_config_preserves_explicit_categories`。
- [hashlink 0.11.1](https://github.com/djc/hashlink)（MIT 或 Apache-2.0）：`sessions.rs` 用 `LinkedHashSet` 保留最近 1024 个已提交 ID，查询不刷新顺序。回归：`submission_deduplication_expires_in_send_order`。
- [tokio-util 0.7.20](https://docs.rs/tokio-util/0.7.20/tokio_util/task/struct.AbortOnDropHandle.html)（MIT，`rt`）：机器视图用 `AbortOnDropHandle` 绑定重连任务生命周期，清空句柄或释放视图时取消任务。远端上传退出仍需异步发送 abort，不共用该策略。回归：`dropping_machine_view_stops_reconnect_task`。
- 历史前插沿用 `futures::abortable`，由 `scopeguard` 在订阅释放或首页重载时取消。下次轮询优先识别取消，即使旧结果已就绪。回归：`discarded_page_cannot_win_a_ready_result_race`。
- 本地和远端连接信息统一用 `tempfile::NamedTempFile::persist` 在目标目录原子替换，写入失败时由库清理未发布文件。回归：`endpoint_replacement_keeps_last_valid_file_on_failure`。
- [memchr 2.8.4](https://docs.rs/memchr/2.8.4/)（MIT 或 Unlicense）：Codex 超大压缩记录用 `memmem::find` 定位 payload，`memchr` 搜索缓冲区换行；保留 Orca 的物理字节计数及未完成尾行语义。回归：`oversized_checkpoint_waits_for_newline_across_buffers`。
- `history/orca_lineage.rs` 使用 Serde 校验超大压缩记录头部及顶层 `payload` 对象边界，允许元数据换序与 JSON 空白，拒绝重复字段、未知字段和非压缩消息。回归：`checkpoint_header_uses_json_fields_without_discarding_visible_records`、`checkpoint_payload_boundary_obeys_json_syntax`。
- [image 0.25.10](https://docs.rs/image/0.25.10/)（MIT 或 Apache-2.0）：发送附件用 `guess_format` 和 `to_mime_type` 识别文件头，Core 单独构建不启用默认解码器。保留四种格式白名单、声明类型校验与传输预算。回归：`attachment_headers_reject_partial_and_unsupported_formats`。
- 历史内嵌图片使用 `base64` 0.22.1 的 `DecoderReader` 和标准库 `io::sink` 流式校验，不保留整张解码副本。回归：`streamed_image_validation_matches_standard_base64`。
- 本地附件读取使用 Tokio `AsyncReadExt::take`，允许额外读取一个字节判定超限。发送前用 `base64::encoded_len` 计算含填充的编码长度，连同 URI 前缀一起计入预算。回归：`growing_attachment_stops_at_first_excess_byte`、`attachment_budget_includes_prefix_and_padding`。
