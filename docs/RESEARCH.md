# M1：Rust 后端复用审计

本次验证范围见 [对照报告](REPORT.md)。实际编译的是 Herdr 独立组件、Tokio、rustls 和进程宿主；以下协议库只查验仓库清单、发布者和公开接口，不代表已通过接入测试。

| 来源 | 核实结果 | 决策 |
|---|---|---|
| Herdr Core `b7a5ad18`，Apache-2.0 | `wire.rs` 可单独构建，含 9 项测试；平台进程组可拆出。`exec.rs` 的完整生命周期还依赖注册表、sweep、运行时状态，`stream/bridge.rs` 绑定 iroh 网络。 | 直接复用 wire 和平台进程组；保留现有 Windows 协议处理，不整体引入终端或 iroh。 |
| [OpenAI app-server-client](https://github.com/openai/codex/tree/main/codex-rs/app-server-client) | 官方客户端包含进程内 app-server、cloud-client、config 等大量工作区依赖。remote-client 仍含 codex-uds 和内部类型。crates.io 同名 [协议包 0.63.0](https://crates.io/crates/codex-app-server-protocol) 指向第三方 fork。 | 如进入下一阶段，优先核对目标 CLI 导出的 schema、官方 protocol 类型及 [sei 客户端](https://crates.io/crates/sei-codex-app-server-client) 的 stdio 接口；不把 fork 当作官方版本。 |
| [ACP Rust SDK 5.10.0](https://github.com/agentclientprotocol/rust-sdk)，Apache-2.0 | 维护官方类型和协议 trait。SDK 支持不等于 Cursor 专用能力已覆盖。 | 首选独立 SDK；用 Orca 的 Cursor 方言用例核对参数化模型、thought_level、问答与错误通知。 |
| [pi-rpc 0.5.0](https://github.com/Coder-Sang/pi-rpc)，Apache-2.0 | Tokio JSONL 客户端，分版本协议，默认包含 subprocess 和 Pi 1.7–1.10 功能。 | 应优先试接自有传输和版本匹配，核实 get_state、完整 provider/modelId、取消和 agent_settled；不能直接假设覆盖本机版本。 |
| [agents-hub 0.5.0](https://github.com/42ch-dev/agents-hub)，Apache-2.0 | 声明 ACP、Codex、Pi 等驱动及执行配置、权限策略。 | 候选而非已验证替代，接入前必须证明不接管进程、不改账号和权限并支持历史身份恢复。 |
| [Zed agent_servers](https://github.com/zed-industries/zed/tree/main/crates/agent_servers)，GPL-3.0-or-later | 依赖工作区及 ACP SDK。 | 只作接口参考，不移植其代码。 |
| Orca `bab3c9a4`，MIT | 现有移植覆盖模型目录、配置读回和协议扩展。 | 本轮直接复用同一份 Windows 业务代码。Rust 如替换业务层，先把现有回放和失败测试作为验收合同。 |

**决策边界**：只为节省 Linux 常驻内存，没有必要立即重写所有协议。若后续要求远端本地会话管理、直接索引 SQLite、断线后继续任务，当前薄宿主均不满足，需另做完整 Rust 业务 Runtime 验证。
