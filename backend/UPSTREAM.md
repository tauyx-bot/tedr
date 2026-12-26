# chat-in-herdr 后端

来源：用户提供的 `C:\project\chat-in-herdr`，提交 `e669355325e0e051cb2042e67ed030f8e3795491`。上游未找到独立 LICENSE，未推定开源授权。仅用于本机个人项目，对外分发前核实授权。

`src/<模块>/<名称>.ts` 对应 `packages/<模块>/src/<名称>.ts`。模块为 core-client、providers、runtime、protocol、history 和 storage。`test/` 下的原测试分别来自 `tests/p1/session-state.test.ts`、`tests/p2/providers.test.ts`、`tests/p3/history.test.ts`。runtime 仅取 sessions、session-state、workspace、attachments、catalog 和 event-batcher。没有复制原宿主或网页渲染。

本地改动：按 tedr 模块命名、相对导入与 Node 26 可擦除类型语法；稳定机器 ID 的路由和环境注入；恢复身份校验；进程归属标签；Pi 模型标识、远端附件目录和测试主机标识。TCP 桥接和桌面事件转换由 tedr 实现。
