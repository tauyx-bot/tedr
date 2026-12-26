# tedr-test

在仓库根目录运行。仅测试浅色、1920 × 1080 逻辑客户区，系统缩放 150% 时 PNG 为 2880 × 1620。测试窗口使用真实 GPUI 渲染，不读取桌面。

```powershell
cargo build --manifest-path app/Cargo.toml -p tedr --features automation
.\tedr-test.cmd run all
```

`run smoke` 检查布局、截图、选择与中文文本输入。`all` 追加窗口重启、草稿恢复、后端崩溃重连、长文本、长标题、同目录多会话和空列表。未启动服务时自动创建隔离实例并关闭。报告目录见 JSON 的 `dir`，内含布局、截图、日志、步骤耗时和失败现场。耗时是调试构建的命令耗时，不是帧率或发布版性能结论。

```powershell
.\tedr-test.cmd start --fixture multi-machine
.\tedr-test.cmd tree
.\tedr-test.cmd click machine:linux
.\tedr-test.cmd inspect session:linux:t1
.\tedr-test.cmd type composer '你好'
.\tedr-test.cmd screenshot composer --out draft.png
.\tedr-test.cmd assert-layout
.\tedr-test.cmd fault backend-crash
.\tedr-test.cmd restart-backend
.\tedr-test.cmd stop
```

`start` 启动随机端口本机服务；从 `.test-artifacts/session.json` 读取 `port` 和 `token`，不要输出凭证。以 `Authorization: Bearer <token>` 请求 `POST http://127.0.0.1:<port>/command`，JSON 如 `{"cmd":"inspect","args":["composer"]}`，返回 `{ok,data}` 或错误；串行调用，忙时返回 409。`GET /events` 订阅 SSE 命令事件。截图返回 `data.png`（base64）。CLI 路径仅由本地调用者处理。`stop` 后令牌失效。

`hover ID`、`drag ID ID`、`scroll ID dy`、`key ctrl+z`、`metrics`、`restart` 也是窗口命令。模拟数据与故障列表见 [fixtures](fixtures/README.md)。切场景后轮询 `tree` 确认状态，不能把 IPC 回执当作已渲染。`diff expected.png actual.png diff.png` 对比同尺寸图片，红色表示变化，差异时退出码非零，不覆盖已有文件。基准图需人工核准。

测试入口 `node --test tools/layout.test.mjs tools/fixtures/server.test.mjs tools/boundary.test.mjs`。真实 Herdr 另跑 `node --test backend/test/hc.integration.ts`。模拟聊天通过独立 timeline 通道接入界面。`rich-chat` 覆盖折叠、工具结果和 Diff，`long-chat` 传输 10000 项，`paged-chat` 每次给 100 项。模拟控制只接受名为 `fixture` 的预设启动请求，不执行命令。测试不代表真实模型或发布版性能通过。普通构建不启用 automation。
