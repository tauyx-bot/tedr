# tedr：开发规范

给在这个仓库里干活的人和 Agent。先读"底线"和"怎样算做完"。当前计划在 `.plans/plan2.md`（只在本机，不进 Git）；性能目标见 `.plans/plan1.md` 第 8 节。只留最近一次错误摘要，不做日志轮换或上报。

tedr 是基于 Herdr 的多机、多 Agent 桌面工作台。Herdr 负责机器管理与 Agent 对话（后台使用 terminal.run/send/interrupt），桌面只提供聊天，禁止附着终端、模拟按键或解析屏幕，Node 统一会话和聊天数据，Rust + GPUI 画界面。

## 底线

- **UI 和实际操作优先。** 唯一实施计划是 `.plans/plan2.md`，`plan1.md` 仅作研究和视觉参考。每阶段用 `../chat-in-herdr/dist/live` 的同数据、同尺寸、同缩放截图对照。不得用编译、测试数或窗口启动代替新建、发送、回复和继续工作的验收，不交付占位界面。暂停压测和安装优化。
- **先能用，再优化。** 正式版只允许一个桌面实例，测试版独立运行，窗口必须隐藏、不抢焦点。未经用户要求不跑压测或长时间测试。
- **纯个人自用，只支持当前环境。** 以用户现用的桌面、远端机器、工具版本和工作流为准。不做新旧版本兼容、历史数据迁移、多版本协议或为其他环境预留的适配层。接口和数据格式可以直接改，相关代码与测试一起更新，旧实现直接删除。
- **更新直接重启 tedr 前后端。** 前后端始终成套更新，不做热升级、不等待在途请求、不做进程交接或端口复用。只重启 tedr，不重启 Herdr 或 Agent。重开后通过 Herdr 接回任务，送达不明的消息不自动重发。
- **机器和进程归 Herdr。** 不另建 SSH、远程进程管理或保活系统。Agent 不依赖界面或 Node 后端存活。
- **远程连接只有 Herdr 一个入口。** 应用、测试、脚本、调试和 Agent 手工操作都遵守。用 `machine.add(target, session)`、`machine.list`、`machine.connect`、`machine.rm` 管理远端。由 Herdr 解析别名、验证主机、认证和重连。禁止直接调用 SSH、SCP、SFTP、读取 SSH 配置或密钥、另开隧道，禁止以 `--via` 或包装脚本绕过。只有纯本机隔离测试允许用 `--via` 对接本机 `hc connect`，不得接受远端参数。
- **准备、执行、清理也走 Herdr。** 远端命令与文件只用 `machine.exec`、`file.*`、`terminal.*`。测试用独立本机 `HC_SESSION`、随机远端 `session` 和临时目录，先核对目标再操作。连接失败就报告 Herdr 错误，不另开连接兜底。部署或安装超出上述能力时，先说明限制并单独确认。
- **Agent 差异只放在后端。** 优先参考 Alma 读取已关联会话的结构化记录，控制走 Herdr。确有缺口再评估通用 ACP 或原生协议。禁止从终端文字猜消息、状态和审批。不强依赖 `sheprd-acp` 或 `acpx`。
- **完整聊天时间线和 Agent 交互组件优先移植。** 找不到成熟实现时，先记录缺口、已查的项目和替代方案，经用户确认后才自研控件。
- **不碰用户正在用的东西。** 测试用独立的 `HC_SESSION` 和临时目录。不重启、不停止用户的 herdr-core，不往真实会话发消息，不关别人启动的终端。
- **真实 Agent 测试先征得同意**，会花模型额度。日常测试用模拟数据。
- **审批只能由用户决定。** 不自动同意，不用 `force` 向 blocked 的程序发送。
- **参考仓库只读。** `../tedr-study` 里的代码不改、不提交、不作为构建依赖。
- 令牌、日志里的对话、真实会话截图不提交、不外传。
- 用户没要求就不提交、不推送、不安装。

## 前后端复用规则

- **前端按组件移植。** 通用控件先用 `gpui-kit`。聊天优先移植 sheprd，缺口再查 Ghostex 等 GPUI 项目。保留渲染逻辑、交互行为和测试，tedr 负责组装、主题与数据转换。不从 Alma 取界面、布局或交互实现。
- **时间线覆盖整个渲染过程。** 包括流式更新、虚拟滚动、位置保持、气泡、富文本、工具调用、思考折叠、Diff、附件和跨消息选字。
- **交互组件同样按来源移植。** 包括输入与撤销、附件、发送与排队、停止、模型与权限、审批与提问、上下文用量、进度。由后端声明可用能力，不能操作的控件不显示。审批和提问在没有可靠回复通道时只显示内容，不提供终端入口。
- **组件自带的类型跟着组件走。** sheprd 的列表、消息、选字等组件依赖 `sheprd-chat-protocol` 的类型，只把用到的类型移入 `app/vendor`。tedr 的网络协议仍由自己定义，两者只在 `app/tedr` 的一处转换。
- **后端只按需提取代码。** tedr 自行设计 Node 后端，直接对接 Herdr。Alma 仅供提取必要的函数、算法、独立解析器和测试，不搬整套模块或架构，不引入 Electron、数据库、账号、同步、记忆系统或 Alma 运行时。没有现成支持时说明原因，不自行补写厂商协议适配器。

## 结构和边界

```text
app/（Rust + GPUI）── 本机 TCP ── backend/（Node）── hc connect ── herdr-core
                                        └── providers/：会话关联、记录解析、能力映射
```

| 位置 | 负责 | 不许做 |
|---|---|---|
| `app/tedr` | 窗口、组装、连接后端 | 读写用户文件、直接连 herdr-core |
| `app/tedr-theme` | 颜色、字号、圆角、间距 | 放业务逻辑 |
| `app/vendor` | 移植的组件 | 依赖 `app/tedr` |
| `backend` | 连接 herdr-core、机器、项目、会话、偏好、草稿、统一事件 | 放界面逻辑、绕过 Herdr 管进程 |
| `backend/providers` | 识别 Agent、关联记录、增量解析和协议转换 | 向界面暴露厂商私有格式、直接操作 UI |

- 界面、后端、Agent 是三个独立的生命周期。关掉或崩掉前两个，Agent 都要继续跑。
- 依赖只能从界面指向协议，协议代码不能引用 GPUI。
- 同一种语言里，一个类型只定义一次，不用字符串来回转。例外是网络协议：Rust 和 TypeScript 各有一份，共用 `protocol/fixtures/` 里的 JSON 样例，两边的测试都要通过。
- 单个手写文件不超过 1,000 行。快超了就按职责拆，不要硬切。`app/vendor` 里的上游文件不受此限，不为行数去拆它。后端提取的代码按手写文件算。

## Rust 和 GPUI

- 界面线程上不读写磁盘和网络，不等进程，不 `sleep`，不做长计算。放到后台执行器，再把结果交回来。
- 渲染只读准备好的状态。不在 `render` 里解析 Markdown、查数据或启动进程。
- 每个操作在下一帧就要有反馈，目标 50 ms 内，最晚 200 ms。先改界面状态，再等后端。失败时在原处显示错误，**保留用户输入的内容**。
- 绘制、点击判断、输入法候选框用同一套坐标。
- 正式代码不用 `unwrap()`、`expect()`；不用 `unsafe`，除非没有安全的替代，并写明原因。
- 错误用有类型的枚举，不用字符串当错误，也不靠错误文字做判断。
- 队列、缓存、日志都要有上限。缓存上限必须大于一次遍历的数量，否则等于没有缓存。
- `gpui` 和 `gpui-kit` 锁定版本，升级单独提交。

### 消息列表

- 用 GPUI 的 `list`，不自己写虚拟列表。
- 流式输出时只重新测量变化的那一行，只重排最后一块 Markdown。
- 长回复和长输出只构建看得见附近的部分，不要为了量高度把全文排一遍。
- 用户往上翻时停在原处，不要拉回底部。"是否在底部"以用户的滚动动作为准，不靠会抖动的总高度推断。
- 思考过程默认折叠，所有 Agent 样式一致。

### 输入

- 输入法组字时，回车归输入法，不能触发发送。
- 草稿按会话保存，切换会话和重启后都在。
- 发送失败时把文字还给草稿。输入框里已有新内容就放在它前面，不能丢掉任何一份。

## 后端和 Herdr

- 接口以 `hc schema` 的输出为准，不凭记忆。
- 用稳定机器标识和终端 ID 定位目标，另存 Agent 会话 ID。机器保存 `machine.list` 返回的 `id`；`name` 可以改，只在调用时用来拼地址。
- 关联不明确时不读记录，不凭目录或修改时间选最新文件。可靠依据只有：启动时由我们指定或传入的会话 ID、Agent 自己上报的 ID、该终端的进程正打开的记录文件。
- 记录通常在一条消息完成后才写入，**读记录得不到逐字输出**。没有实时来源时按条显示，并显示"正在回复"，不从终端文字补。
- 远端记录用 `machine.exec` 按字节位置续读，每次不超过 4 MB（接口最多返回 8 MB），只提交完整的行。首次打开先读末尾，不从头复制整份文件。
- 程序没上报过状态时，`terminal.interrupt` 发的是 Ctrl+C，可能直接退出 Agent。这种情况先让用户确认。
- `terminal.put` 单次最多 8 MB，更大的文件用分块接口。
- 往 Agent 的配置目录装扩展或改它的配置，必须先征得用户同意，逐台机器说明，并能干净卸载。
- 记录只用于展示和有可靠依据的消息确认。审批、模型切换等按实际控制能力开放。每次发送只走一条通道。
- 增量读取要处理半行、截断、轮换和断线补读。单台机器超时或单个解析器失败不能阻塞其他会话。
- 流断开不等于程序结束。收到 restarted 事件后重新接上。
- **"发出去了"不等于"Agent 收到了"。** 界面区分：排队、已提交、已确认、未确认、失败。拿不准时标"未确认"，不自动重发。
- 去重用消息 ID 或发送时的位置，不用"最后 N 条里有没有相同文字"。
- "暂时查不到会话"不能当成"历史为空"。保留已显示的内容，标成过期。
- Windows 上，直接在 shell 里启动的 Agent 可能没有状态。没有就显示"未知"，不根据终端文字猜。
- 我们自己启动的程序，启动参数自己记住，不要事后从进程列表读回来。
- 改消息格式时，同步修改界面、后端和共享样例，只验证当前版本端到端互通。

## 移植第三方代码

1. 先核对提交、许可证和依赖。移植、摘取或改写的源码与测试，文件名必须带小写上游项目前缀，如 `sheprd_view.rs`、`alma_transcript.ts`，目录名或注释不能替代。组件内本地支撑文件可沿用组件前缀，须在来源表中区分。纯依赖、只参考算法或视觉的独立实现不冒用上游前缀。前端组件放 `app/vendor/`，宿主适配和后端解析器就近放置。
2. 保留版权声明，新建 `UPSTREAM.md`，写明仓库、提交号、原路径、许可证和改动。
3. 把对原程序窗口、配置的依赖换成参数或小的 trait。不要把整个窗口类型一起搬来。
4. 保留相关上游测试。前端先过测试再接主题；后端用脱敏样例验证解析、去重和异常恢复。
5. 增删、改名或升级移植代码时，同步更新 [组件来源表](COMPONENTS.md)、对应 `UPSTREAM.md`、`THIRD_PARTY_NOTICES.md` 和打包清单。修改过的 Apache-2.0 文件要标明已修改。许可证、NOTICE 和构建清单保留标准文件名。

获准提交时，将选定代码的原始提取与本地改造分开提交。只借鉴算法时记录参考来源，无需引入上游代码。不使用原项目的名称、图标和商标作为产品标识。

## 参考代码

放在 `../tedr-study`，没有的话按下面的提交克隆。克隆时没有带完整历史。

| 项目 | 提交 | 许可证 | 怎么用 |
|---|---|---|---|
| [sheprd](https://github.com/sheprd-labs/sheprd) | `c0c291e3` | Apache-2.0 | **移植组件**，也是主要规范来源 |
| [Ghostex](https://github.com/maddada/Ghostex) | `2d3a052e` | MIT | GPUI 第二来源，补充组件和渲染优化，移植前核查依赖 |
| [Alma](https://github.com/yetone/alma) | `719f797a` | MIT | 后端首选参考，评估复用 Herdr 接入、会话关联、解析器与测试 |

Ghostex 的子仓库只取了 `.dependencies/gpui-component`（Apache-2.0），其他是空目录。

### sheprd：要移植的

路径省略了前缀 `sheprd/crates/`。

| 要做什么 | 看哪里 |
|---|---|
| 输入框、中文输入法 | `sheprd-gpui/src/multiline_input.rs` 和同名目录 |
| 输入区、撤销与提问 | `sheprd-gpui/src/chat/view/composer.rs`、`chat/view/entries/questions.rs`，对应测试见 `chat/tests/` |
| 列表增量更新、平滑跟随 | `sheprd-gpui/src/chat/list.rs`、`chat/glide.rs` |
| Markdown 解析 / 绘制 | `sheprd-gpui/src/chat/rich.rs`、`chat/view/rich.rs` 和同名目录 |
| 代码块、公式和图片 | `sheprd-gpui/src/chat/code_block.rs`、`chat/visual.rs` |
| 跨消息选字 | `sheprd-gpui/src/chat/selection.rs`、`chat/view/selection.rs` |
| 渲染前的数据准备 | `sheprd-gpui/src/chat/prepared.rs` |
| 消息、工具、气泡布局 | `sheprd-gpui/src/chat/view/entries.rs`、`view/tool_pane.rs`、`view/layout/bubbles.rs` |
| 组件用到的聊天类型（按需移入） | `sheprd-chat-protocol/src/` |
| 聊天协议和桥接程序（仅参考） | `sheprd-chat-protocol/README.md`、`sheprd-acp/README.md` |
| herdr-core 客户端对照 | `sheprd-core-client/src/connection.rs`、`stream.rs` |

规范和背景：`sheprd/docs/engineering-guide.md`（GPUI、界面反馈、协议安全）、`docs/crate-map.md`、`docs/rich-chat.md`、`docs/windows-qa.md`。

### Ghostex：补充组件与渲染优化

路径省略了前缀 `Ghostex/apps/desktop/src/app/native_chat/`。

| 问题 | 看哪里 |
|---|---|
| Markdown 解析结果的有上限缓存、只追加新文字 | `rich_markdown.rs` 里的 `TextViewCache` |
| 展开折叠时位置不跳 | `disclosure_anchor.rs` |
| 新回答的滚动定位 | `answer_anchor.rs`、`scroll_bottom.rs` |
| 已发送但还没出现在记录里的消息 | `send_watch.rs` |
| 上下文用量、模式、权限、计划、排队 | `context_meter.rs`、`mode_section.rs`、`permission_card.rs`、`plan_card.rs`、`queue.rs` |
| 发送问题怎么排查 | `Ghostex/ai/chat-send-debugging.md` |

Ghostex 用的是 Zed 仓库里的 GPUI 和自己维护的组件库，不是我们锁定的 0.3.0。搬之前先确认接口能对上，对不上就只借鉴做法。

### Alma：Herdr 接入和踩过的坑

路径省略了前缀 `alma/`。

| 问题 | 看哪里 |
|---|---|
| 连接 herdr-core、找到管道 | `electron/herdr/core-client.ts` |
| **远端机器上找会话、续读记录** | `electron/herdr/core-machine.ts` 和 `core-machine.test.ts` |
| 大记录文件分段读，不卡住后端 | `electron/herdr/line-scan.ts` |
| Pi 的会话 ID 和实时文字（靠 Pi 扩展） | `electron/herdr/pi-live.ts` 开头的说明 |
| Codex 共用后台进程带来的问题 | `electron/herdr/codex-no-daemon.ts`、`postmortem/339-*` |
| 终端和 Herdr 布局合并成列表 | `electron/herdr/core-snapshot.ts` |
| Windows 上状态缺失 | `electron/herdr/core-status.ts` 开头的说明 |
| 粘贴后回车丢失 | `electron/herdr/submit.ts` 开头的说明 |
| 终端历史只读到 256 KB | `postmortem/457-*` |
| 首条消息显示两次 | `postmortem/367-*` |
| 发送失败后文字丢失 | `postmortem/560-*` |
| 唤醒后历史消失 | `postmortem/363-*` |
| 缓存上限太小，反复全量读取 | `postmortem/407-*` |
| 长对话卡死、滚动抖动 | `postmortem/323-*`、`145-*` |
| 长输出被重复排版 | `postmortem/574-*` |

解析记录先读 `electron/herdr/transcript.ts`（4,640 行，只提取 Codex 和 Pi 的部分）、`codex-session.ts`、`pi-session.ts` 和对应测试。这几个文件没有直接引用 Electron，但 `codex-session.ts` 用了原生模块 `better-sqlite3`，提取时避开它。

Alma 有三处不能照搬：
- 按目录和时间推测会话，违反上面的关联规则。
- 首次打开从头复制整份远端记录。
- 远端脚本只支持 Linux 和 macOS；在 Windows 上读不到 Codex 进程。

## 测试

- `node --test tools/boundary.test.mjs` 检查直接远程访问；修改连接代码时另审查子进程、网络目标、凭证来源和清理路径。真实远端测试须显式启用，真实模型留到最后另行确认。

- 桌面回归只测 1920 物理像素宽、浅色，系统缩放 150%。对照原版时客户区为 1280 × 788 逻辑像素，原图另含 48 物理像素的系统标题栏。先构建 `automation` 版本，再运行 `./tedr-test.cmd run all`。测试窗口隐藏，不激活。
- 自动化仅使用隔离的模拟后端与 GPUI 内部事件。按语义 ID 操作，不能用测试接口控制正常应用。只测已有业务能力；模拟记录不算真实聊天渲染或系统输入法验证。

- 修 bug 先写能复现它的测试。
- 协议和状态用纯函数测；收发走真实的 TCP；界面用 GPUI 的测试支持和模拟数据。
- 必测的异常：断线重连、重复事件、乱序、半个包、超大包、后端被结束、切换会话后旧结果才到。
- 界面改动要打开截图看，和 `.plans/reference/` 的对照图比。
- 性能先量再改，改完用同一个脚本再量。只看发布版的数字，写明机器、次数和 P95。
- 不用系统鼠标键盘和坐标点击做自动测试，不截用户的窗口。

## 怎样算做完

- [ ] 格式检查、静态检查、编译和相关测试都通过。
- [ ] 修 bug 有回归测试；动界面看过截图；动性能有前后数字。
- [ ] 动了输入：在真实中文输入法下试过，没试就写明。
- [ ] 移植的代码有 `UPSTREAM.md`，第三方声明已更新。
- [ ] 清掉自己启动的进程和临时文件，`git status` 里只有该有的改动。

汇报时写清楚改了什么、实测了什么、**什么没有测**。没跑过的不要说成已验证。

提交信息格式：`feat(app): ...`、`fix(backend): ...`、`vendor(sheprd): ...`。
