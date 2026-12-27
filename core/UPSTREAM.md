# Rust Core 来源与验证

`providers/codex.rs`、`pi.rs`、`cursor.rs`、`interactions.rs` 是本地协议适配，并非 Orca 整模块移植。`runtime/models.rs` 参考其缓存和选择规则。Herdr 的现有分帧和进程组代码未因本轮拆分而改变。

- Herdr Core `b7a5ad18f4c96ed49d1242d7aa43dc07abfde70e`，Apache-2.0。`protocol/vendor/herdr/wire.rs` 保留上游分帧和测试；`core/src/process.rs` 局部适配进程组和 Windows Job，直接使用 Rust ChildExt 持有的主线程句柄。无需启动 Herdr 服务。
- Orca `bab3c9a4af65e9963174912a6e5bc40e41728bee`，MIT。模型记忆、恢复与目录缓存为行为参考，非 TypeScript Runtime 移植。
- Cargo 直接依赖 Tokio、rusqlite、pi-rpc、agent-client-protocol。Pi 编解码和 ACP 类型仅覆盖部分接口，Codex App Server 使用 JSON；会话管理、协议适配及 SQLite 为本地实现。

## 隔离 Release 测量

`tests/workflow.rs` 的 lan 测试使用 automation 构建、临时数据库和模拟 Agent。运行编号 19fdfea0c9bc4d9388e186db57b1f523。每机 10 次探测与已连接 Codex 模拟回复，取中位数。RSS 只含 Core，两个会话为 Codex 和 Pi。上传每种大小各一次，另验 SHA256。

|机器|空载 / 双会话 MiB|探测 ms|回复 ms|1 / 10 MiB 上传 ms|
|---|---:|---:|---:|---:|
|Windows|8.84 / 9.79|0.050|0.598|1.64 / 8.47|
|ubuntu26|3.88 / 4.42|0.470|1.328|35.30 / 124.85|
|5.180|3.89 / 4.43|0.444|1.092|11.43 / 98.04|

Windows 单次创建 2.229 ms，Job 0.041 ms，恢复阶段 0.006 ms，初始化另计 19.195 ms。回复计时从客户端发送至收到匹配文本，不含 GPUI 绘制或冷启动。不能据此推算真实模型耗时。跨机业务明文 TCP，仅建连时认证，不提供传输保密性。
