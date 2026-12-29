# 多行输入组件

宿主适配：默认 24 像素行高下最多显示 14 行，编辑区高度上限 336 逻辑像素，超出后沿用原生滚动。

[Sheprd](https://github.com/sheprd-labs/sheprd/tree/c0c291e3be4d9d6949743f0d832c0537f51be43d/crates/sheprd-gpui/src)，提交 `c0c291e3be4d9d6949743f0d832c0537f51be43d`，Apache-2.0，Copyright 2026 Fabien Penso。随附 LICENSE 和 NOTICE。

以下列出 `crates/sheprd-gpui/src` 的原路径。本地 `src` 保留子目录，所有 Rust 文件名加 `sheprd_` 前缀，例如 `src/sheprd_multiline_input.rs`、`src/multiline_input/sheprd_handler.rs`。本地入口为 `src/sheprd_lib.rs`。

- `multiline_input.rs`、`multiline_input/`：绘制、IME、键盘、历史、滚动和尺寸测试。改用宿主字体和配色、固定 LTR 界面、GPUI 剪贴板、回车换行和撤销重做。历史附件上限取自 `crates/sheprd-chat-protocol/src/model.rs` 的 MAX_ATTACHMENTS。
- `caret.rs`、`caret/`、`words.rs`、`words/`、`text_editing.rs`：双向文字光标、词边界、UTF-16 编辑及原测试。
- `input.rs` 仅保留平台选择，`input/weak.rs` 保留弱引用处理器；`actions.rs` 仅提取编辑键及修饰键判断，重新声明字段动作。
- `lib.rs` 是本地入口，不引入原窗口、服务或聊天协议。
- 导出 `Changed` 和 `set_text_quiet`，用于订阅编辑和静默恢复草稿。确认原样组字或结束标记时也通知订阅者，宿主只保存已确认文字。
- 文本复制、剪切与粘贴默认使用 GPUI 系统剪贴板；自动化启动时注入应用内 `IsolatedClipboard`，与消息操作和侧栏共用。
