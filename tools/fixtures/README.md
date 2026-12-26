# 测试后端（Node 24）

从仓库根执行 `node --test tools/fixtures/server.test.mjs`。测试通过 fork、IPC 与真实回环 TCP 验证，不启动 hc 或 UI。

用 `fork('tools/fixtures/server.mjs', [], { env })` 启动。传入非空 `TEDR_TOKEN`、独立临时目录 `TEDR_HOME`，可选 `TEDR_FIXTURE`（默认 `multi-machine`）、`TEDR_PORT`（默认 0）。只监听 127.0.0.1，收到 `{port}` 后再逐条发送命令。退出时调用 `child.disconnect()`；崩溃、重启归驱动管理。草稿走原网关 drafts 通道，仅写 `TEDR_HOME/fixture-drafts.json`，切场景及 reset 都保留。需要全新草稿时用新目录。

每次发送 `{cmd, args: string[]}`，等待 `{ok:true,data}` 或 `{ok:false,error}`。例如：

```js
child.send({cmd:'fault', args:['offline','linux']});
// 等回复后再发下一条
child.send({cmd:'inject', args:['status','linux','t1','done']});
// 恢复时 linux/t1 显示 done，不改变 local/t1
child.send({cmd:'fault', args:['online','linux']});
```

`data` 含 `fixture`、`snapshot`（最近已发布的快照）、`faults`、`pending`（待发布数量）、`backendOnly`。`state` 查询，`reset` 恢复当前场景；`fixture 名称` 切换场景。后两者取消排队事件并清除故障。

## 场景与注入

- `multi-machine` 直接使用 `protocol/demo.json`；`same-id` 同样包含跨机器同名终端。另有 `empty`（空会话）、`single`、`same-cwd`、`offline`、`many-sessions`、`long-title`、`no-capabilities`。
- `idle working blocked done error unknown finished` 任一名称设置首个会话状态。`approval question` 仅 blocked 状态进入快照，详情仅后端。
- `inject status|title|capabilities [机器ID 终端ID] 值`，不指定目标时传单个值，默认首个会话。能力用逗号分隔。`inject rename 机器ID 新名字` 不改 ID。
- **仅后端**：`rich-chat`、`long-chat` / `long-history`（一条带 count 的描述，非实际万行）、`streaming` / `long-reply`（100 KiB 样例）。`message stream thinking tool diff approval question attachment queue terminal partial-line truncate rotate resume` 可作为场景或 `inject 类型 [机器ID 终端ID] 文本`。这些记录只进 IPC 的 `backendOnly`，不模拟真实文件读写、审批操作、逐字渲染或性能指标。

## 故障参数

- `fault delay 毫秒` 影响后续快照，默认 500，0 关闭。最多排队 32 条。握手、IPC、草稿不延迟。
- `fault duplicate` 发送语义相同、键顺序不同的快照；`fault out-of-order`（或 `reorder`）按新、旧、新发送。对后续更新生效，追加 `off` 关闭。
- `fault offline [机器ID]`（默认 linux）令目标会话显示 unknown，隐藏能力；`fault online [机器ID]` 恢复最新状态。支持 `machine-offline` / `machine-online` 别名。
- `fault disconnect` 断开已有 TCP 连接，仍可重连。`fault clear` 取消待发更新，清除故障并发布当前数据。
