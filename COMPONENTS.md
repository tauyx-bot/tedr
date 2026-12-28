# tedr 组件来源表

## 消息组件映射（Orca bab3c9a4）

连续说明与最终回答的边界由 `protocol/src/timeline/fold.rs` 判定，既有 GPUI 过程入口和回答复制共用投影；不在富文本组件中再次判断 Agent 或正文。

输出图片和用户附件共用 Sheprd Picture 与查看器，`ContentBlock::OutputImage` 决定归属，左侧为 Agent 输出、右侧为输入附件。没有新增图片控件。生成图内嵌预览采用上游 8 KiB 引用上限，损坏数据不进入正文。

| 阅读语义 | 当前组件与交互 | 覆盖状态 |
|---|---|---|
| 正文、表格、代码、补丁、图片 | Message/Bubble、Sheprd 文档、代码框、Diff、图片预览 | 成熟库已覆盖：已有展示；生成图片导入另计 |
| 计划步骤 | gpui-component 1.1.0 ListItem，沿用既有计划展开操作 | 成熟库已覆盖：只读状态列表 |
| 资源 | Link 或不可执行的 ListItem | 成熟库已覆盖：HTTP(S) 和只读名称 |
| 整轮失败、未知消息 | Alert::error、Alert::warning。沿用现有 disclosure、Sheprd 详情和复制按钮，未知帧不直接输出 | 成熟库已覆盖：简短原因、默认收起的多行诊断及完整原文复制，见 structured_activity_rows |
| 思考、命令、读写、搜索、MCP、子任务 | Zeron 分组、Sheprd 详情 | 未完成：缺参数分类、可点击来源和后台任务独立状态 |
| 子任务结果 | 复用 Zeron 工具组和 Sheprd 结果复制栏 | `structured_activity_rows` 验证两项独立开合，只有名称时不重复绘制详情 |
| 调用参数、退出码 | 现有 Sheprd 详情与复制栏、Zeron 标题 | `Entry::detail_text` 统一展开与复制，标题使用调用摘要；`complete_turn_disclosure` 验证参数折叠 |
| 工具返回图片、资源链接 | Protocol `tool_activity` + 现有 `zeron_groups` 调用关联、图片与资源行 | `process_links_results_and_preserves_answer_target` 验证随工具展开；尚待隐藏窗口截图核验 |
| 自动重试、上下文压缩 | 现有 notice 状态行、disclosure、Sheprd Markdown 和选字 | `structured_activity_rows` 隐藏窗口验证摘要展开、收起；运行中提示不写入 SQLite |
| 审批、提问、撤回、危险动作 | 既有输入接管、标准表单、Windows prompt | 未完成：逐项上游交互对照 |
| 模型、目录、侧栏 | gpui-component 1.1.0 Slider、Popover、SearchableVec、PopupMenu；保留现有分组布局 | 强度滑块已验证动态档位、拖动提交、方向键预览、Enter 确认和 Esc 取消；侧栏完整组件对照未完成 |
| 重试、压缩、生成图片、文件附件 | 目前只有部分提示与图片预览 | 未完成：未确认完整成熟组件前不自研 |

共享回复选择在 `protocol/src/timeline/fold.rs`。GPUI 负责显示、附件位置及交互；原生消息来源筛选在 Core。模块差异以 [协议覆盖清单](docs/PROTOCOL-COVERAGE.md) 为准。

轮次阅读：Codex App Server、Cursor ACP、Pi RPC 共用 Entry、TurnMeta 和 SQLite 消息表。Cursor 仅支持 ACP，不读取终端历史。`orca_turns.rs`、`orca_codex.rs`、`pi_branch.rs` 局部移植 Orca 轮次、历史及分支规则（MIT），GPUI 使用 Zeron ListState 锚点和二级工具摘要。详见 [来源](core/UPSTREAM.md) 和 [覆盖清单](docs/PROTOCOL-COVERAGE.md)。

Core 内部使用共享 Rust 类型、Tokio mpsc/oneshot 和 SQLite。`providers` 负责各 Agent 的原生事件和交互编码，`runtime/models.rs` 负责模型目录和偏好。桌面 `desk.rs` 同步状态，`sidebar/` 与 `controls/` 按功能持有 GPUI 视图。未新增运行时或 crate。

DSH Web `e018ed8b99` 的 InputBar、ModelSelect、ApprovalPanel、QuestionComposer 为布局和交互参考。使用 gpui-component Theme、Popover、SearchableVec、ListItem 及表单控件；审批使用共享 Approval 类型和既有 Sheprd Diff。未引入 Web 运行时。

桌面与 Rust Core 共用 `protocol`，参见 [Core 来源与验证](core/UPSTREAM.md)。

前缀标识组件来源，不表示每行代码都来自上游。下列目录包含子目录和移植测试。各 `UPSTREAM.md` 记录原文件、取舍和本地修改。

| 本地文件 | 上游及用途 | 改动与边界 |
| --- | --- | --- |
| `app/tedr/src/timeline/zeron_viewport.rs` | [Zeron transcript.rs](https://github.com/zeronsh/zeron/blob/b0e62255daa56530ddb00ba8f9994c13b5d65c10/crates/ui/src/transcript.rs)，MIT，Copyright 2026 Wing | 移植行差异、阅读锚点、跟随弹簧和测试，适配 GPUI 0.3 ListState；不引入 ZUI。 |
| [app/vendor/chat-list/src](app/vendor/chat-list/UPSTREAM.md) 下的 `sheprd_*.rs` | Sheprd `crates/sheprd-gpui/src/chat`，富文本、代码框、补丁、选字、图片 | 接入本地行模型和主题。`sheprd_terminal_painter.rs` 只提取图片处理。 |
| `app/tedr/src/timeline/sheprd_{view,interaction,pictures}.rs` | 同一 Sheprd 提交的 `chat/view.rs`、`chat/view/selection.rs`、`chat/view/viewer.rs` 等 | 接入单窗口、选择、预览和只读提问。 |
| [app/vendor/multiline-input/src](app/vendor/multiline-input/UPSTREAM.md) 下的 `sheprd_*.rs` | Sheprd `multiline_input`、`caret`、`words`、`text_editing` | 输入法、撤销、选择、滚动；`sheprd_lib.rs` 是本地入口。 |
| `protocol`、`core` | Herdr 分帧及进程管理、Tokio、rusqlite、pi-rpc、ACP | 进程内本机 Runtime、原生 IPC 与跨机 TCP。Orca 仅作行为参考。 |

## 固定版本与许可

- [Sheprd](https://github.com/sheprd-labs/sheprd/tree/c0c291e3be4d9d6949743f0d832c0537f51be43d)，Fabien Penso，Apache-2.0。两组件各自保留 `LICENSE`、`NOTICE`。
- chat-in-herdr `e669355325e0e051cb2042e67ed030f8e3795491`，用户本地源码，未找到独立许可证，发布前核实授权。

## 未移植源码的部分

直接锁定 `gpui-component 1.1.0`、`gpui-kit-assets 1.1.0`、`gpui 0.3.0`，已移除仅转导的 gpui-kit。官方组件直接使用 Cargo 依赖，不复制源码。界面参考图在 `.plans/reference/`。未移植 Zed、Ghostex 或 Alma 源文件。

## 桌面组件清单

| 位置 | 实际实现 | 来源与边界 |
| --- | --- | --- |
| 窗口和主题 | Root、ThemeMode::Light、GPUI 布局 | 官方依赖，旧绘制模块通过 Palette 取同一主题的颜色 |
| 导航、最近会话 | Sidebar、SidebarMenu、SidebarMenuItem | 官方依赖，时间和运行状态用 suffix |
| 项目和机器 | Tree、TreeState、ListItem、Popover、Button | 直接依赖。Tree 管理父子项与展开事件，业务层保留收藏、重命名、新建、机器路由和展开偏好 |
| 标题、筛选、项目和消息菜单 | Toolbar、Popover、ListItem、Tooltip | 标准组合，弹层由库管理位置和关闭 |
| 搜索、添加、重命名、模型 | Input、Popover、SearchableVec、ListItem | 直接使用 searchable_list 的搜索委托；模型 ID 仍可手填，结果列表不再限制五项 |
| 输入工具栏、附件、队列、审批 | Toolbar、Button、ListItem、Popover | 标准组件组合，实际能力由会话提供 |
| 状态 | Spinner、Alert、文字 | 直接依赖，运行与连接警告；上下文用量仍按后端摘要显示 |
| 消息 | Message、MessageContent、Bubble、MessageFooter、Toolbar | 默认气泡，消息身份和回调由本地管理 |
| 代码、工具和 Diff | Button、ListItem、Sheprd 富文本及 Diff 行 | 标准操作控件，折叠由虚拟行模型管理，保留跨块选字与公式投影 |
| 主输入框 | Sheprd multiline-input | 标准 TextareaState 写入依赖窗口且 set_value 清空撤销历史、replace_all 重置光标。保留移植组件以支持异步恢复、中文组字保护和失败回填 |
| 消息图片 | Sheprd Picture、GPUI 图片及标准按钮 | 保留原有跨图切换、解码和纹理释放逻辑 |
| 滚动 | GPUI ListState、gpui-component Scrollbar、Zeron 锚点 | MessageScroller 1.1.0 未公开选字拖动和图片定位所需的底层接口；仅一套滚动控制器 |

查不到满足需求的官方组件时，先查其他持续维护的库，再移植其他开源项目已有的组件和相关测试。记录缺口及授权，不把自行实现标为移植。

## 高层组件审计

固定版本与许可见上表。Zeron 路径相对 `crates/ui/src`，Sheprd 路径相对 `crates/sheprd-gpui/src/chat`。Zeron 桌面端已停止维护，只选取和 GPUI 分支无关的部分，不引入 ZUI、原文档服务器或终端界面。

| 功能 | 来源和复用程度 | 仍由 tedr 负责 |
| --- | --- | --- |
| 分块和分组 | `timeline/zeron_groups.rs` 局部移植 `transcript.rs` 紧凑模式末尾回复规则、`crates/proto/src/view.rs` 工具摘要分类 | `model.rs` 通过 pulldown-cmark 切块、缓存内容指纹；按 call ID 关联独立结果，适配中文。没有移植完整 Zeron 文档模型和 `render_tool_group` |
| 代码 | `sheprd_code_block.rs` 移植 `code_block.rs` 的 frame/header/body、横向滚动、行号与测试 | 主题、复制、换行和展开由宿主提供，不含上游条纹主题和设置预览 |
| 高亮 | 直接依赖 gpui-component 的 SyntaxHighlighter 与 Tree-sitter 语法包 | `chat/highlight.rs` 仅映射别名和分行字节偏移，保留跨消息选字；无手写词法规则 |
| 补丁 | `sheprd_diff.rs` 和 `sheprd_diff_tests.rs` 移植 `rich/diff.rs` 及其测试 | 行号、颜色、复制和折叠由现有渲染适配；上游仅在 512 行及字节预算内分类 |
| Composer | `controls/sheprd_composer.rs` 局部移植 `view/layout.rs` 和 `view/layout/bubbles.rs`，沿用 Sheprd 编辑器 | 输入提交、工具栏设置、失败回填由宿主绑定；不移植 SheprdWindow、终端、语音和自动审批 |
| 附件 | `controls/zeron_chips.rs` 移植 `composer.rs` 的字素截断、重名消歧及测试 | 预览、删除和传输是本地组件组合，未引入原编辑器内联提及系统 |
| 多题表单 | `controls/zeron_wizard.rs` 移植 `composer.rs` 的 Wizard 状态及测试；Sheprd 的 `view/entries/questions.rs` 仅用于已回答历史 | `questions.rs` 绑定 Radio、Checkbox、独立输入和显式提交。后端核验请求及选项，不自动提交 |
| 队列和消息栏 | 现有 SessionManager 队列、标准按钮和菜单组合 | 队列排序、撤回和继续绑定本地协议；Sheprd `view/panels.rs` 的 steer 与当前协议不同。消息编辑、重发和复制未移植完整上游操作栏 |

### Agent 图标
Agent 品牌资源：`app/tedr/sheprd_codex.svg`、`app/tedr/sheprd_pi.svg` 原样取自 Sheprd `c0c291e3be4d9d6949743f0d832c0537f51be43d` 的 `assets/icons/providers/{codex,pi}.svg`（Apache-2.0，沿用 Sheprd 许可声明）。组件库只有通用符号，故通过 GPUI AssetSource 注册品牌图形，供侧栏和输入区共用。

### 性能记录

[历史实验及完整 Runtime 测量](docs/REGRESSION.md)。
