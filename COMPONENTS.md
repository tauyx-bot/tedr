# tedr 组件来源表

前缀标识组件来源，不表示每行代码都来自上游。下列目录包含子目录和移植测试。各 `UPSTREAM.md` 记录原文件、取舍和本地修改。

| 本地文件 | 上游及用途 | 改动与边界 |
| --- | --- | --- |
| [app/vendor/chat-list/src](app/vendor/chat-list/UPSTREAM.md) 下的 `sheprd_*.rs` | Sheprd `crates/sheprd-gpui/src/chat`，列表、富文本、选字、图片 | 接入本地行模型和主题。`sheprd_syntax.rs` 为本地着色逻辑，`sheprd_terminal_painter.rs` 只提取图片处理。 |
| `app/tedr/src/timeline/sheprd_{view,interaction,pictures}.rs` | 同一 Sheprd 提交的 `chat/view.rs`、`chat/view/selection.rs`、`chat/view/viewer.rs` 等 | 接入单窗口、选择、预览和只读提问。 |
| [app/vendor/multiline-input/src](app/vendor/multiline-input/UPSTREAM.md) 下的 `sheprd_*.rs` | Sheprd `multiline_input`、`caret`、`words`、`text_editing` | 输入法、撤销、选择、滚动；`sheprd_lib.rs` 是本地入口。 |
| [backend/src](backend/UPSTREAM.md) 和 `backend/test` | 原 chat-in-herdr 的 core-client、providers、runtime、history、storage、protocol 与测试 | 已合入 tedr 自有后端，按职责命名，保留来源记录。 |

## 固定版本与许可

- [Sheprd](https://github.com/sheprd-labs/sheprd/tree/c0c291e3be4d9d6949743f0d832c0537f51be43d)，Fabien Penso，Apache-2.0。两组件各自保留 `LICENSE`、`NOTICE`。
- chat-in-herdr `e669355325e0e051cb2042e67ed030f8e3795491`，用户本地源码，未找到独立许可证，发布前核实授权。

## 未移植源码的部分

`gpui-kit` 通过 Cargo 引入。界面参考图在 `.plans/reference/`。当前没有移植 Ghostex 或 Alma 源文件。
