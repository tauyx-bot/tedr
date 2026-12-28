# Rust Core 来源与验证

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
