# Rust 回归入口

## 隔离检查和基准

从仓库根目录运行 `./tools/check.ps1`，默认 `quick`。共享 `target/timeline-check` 和锁文件；每条 Cargo 命令输出墙钟耗时，区分依赖变化后的重编译和热缓存。不得作为发布入口。

- `quick`：内存窗口、阅读回放和工具补丁；不连接真实桌面。
- `full`：格式、默认配置检查、automation 全目标 Clippy（警告即失败）、工作区 lib/bin 和模拟 workflow；不运行忽略的 LAN 或原生窗口测试。
- `bench`：PowerShell 7，单测试线程，预热一次、正式五次，写入 `target/timeline-check/current.json`。单位由字段后缀标明，报告最小值、中位数、最大值。SQL 计数在计时后独立采样，包含定位事务；只对测试启用 trace。
- `compare`：重新采样并与 `tools/baseline.json` 比较，输出 `comparison.json`。环境或数据集不同不判退化。耗时中位数增加 ≥10% 提醒，>20% 自动补一组完整采样，保留初测及 `retry.json`，不以时间阻断。以报告的 retry 字段判断本轮是否补测。行为断言、缺失指标或资源约束失败则阻断。只有审核后才可手工以 `current.json` 替换仓库基线。改变测量口径须更新 dataset，并先用旧生产代码复测。
- 排查发送时仅在隔离进程设置 `TEDR_TRACE_SEND=1`，按 stderr 的 `request` 短码及 `ts_ms` 对齐阶段，时间差仅在时钟一致时有效。`desktop.applied` 表示投影更新，不代表 GPU 完成绘制。模拟工作流的 `recent` 只保留最近 16 个响应类别，不包含消息正文。

- `trace`：隔离 Core 重启工作流，四个模拟协议各一次新建、两次继续，检查 12 个请求均按接收、提交、返回、落库、发布顺序出现。仅检查 Core，不代表真实 Agent 耗时或桌面绘制。工具事件回放见 `timeline/model/tests/recording.rs`：一行一个 Protocol Batch，测试中只保存白名单字段，身份按首次出现编号。
- `upstream`：只读本地 Sheprd Git 对象，默认 `../tedr-study/sheprd`，可传 `-Sheprd`。只比较固定提交的 Glide，允许已审阅的可见性、滚动信号访问和时间源差异；其他模块仍按 `app/vendor/chat-list/UPSTREAM.md` 人工审查。正式构建不依赖参考库。

### S161–S180：数据集 2，同机五轮中位数

优化前为 `cc1c2d4` 生产代码加同口径采样，优化后基线为该提交上的工作区修改（`dirty=true`），没有另建提交。时间单位 μs。新增加的生命周期分段只建立初值，不与旧版混比。

| 工作负载 | 优化前 | 优化后 |
|---|---:|---:|
| 10 万输入加载 / 10 次工具状态补丁 | 61061 / 995 | 22021 / 973 |
| 1000 轮、100 次流式增量 | 496 | 457 |
| 10 万行 SQLite 分页 / 目录 / 定位 | 247 / 1202 / 179 | 209 / 1053 / 186 |
| 搜索尾部 / 首部和中部混合 / 无结果 | 61328 / 62868 / 61832 | 20110 / 20009 / 18715 |
| 大量命中首批 256 条 | 499 | 576 |
| 10 万行合成写入（含 SQL 数据构造） | 195077 | 184618 |
| 100 次标签切换（含重建 / 仅切换） | 9266 / 979 | 8503 / 954 |
| 100 次刷新 / 重复选择 | 141 / 71 | 87 / 20 |

10 万条投影保留 16384 条，两个 Vec 的分配容量 14548992 → 10076160 字节，非 RSS。SQLite 逻辑页占用均为 12402688 字节，不含 WAL。查询先过滤原始 JSON，转义行仍按正文复核；密集命中有额外过滤开销。没有增加索引或迁移。常规打开走分页，超长批次计时不代表首次绘制。含重建的切换未达到 7 ms；单独切换约 0.95 ms，不含后台数据返回及绘制。首次比较中 1 万行定位增加 34.78%，自动补测增加 9.57%，保留两次观察。

- S161–S166：`baseline_projection`、`oversized_snapshots_resolve_duplicates_and_offsets_before_trimming`、`full_history_window_keeps_the_requested_edge`、`stream_cost` 和 `tool_patch_replay`，检查窗口两端、字节预算、身份、乱序与增量。
- S167–S170：`baseline_history`、`navigation_uses_session_range_without_sorting`、`search_reopened_history_matches_literal_text_only`、`older_search_result_can_be_located`、`busy_writer_does_not_block_readers`，覆盖旧格式重开、查询计划、字面匹配、256 条翻页与读写并发。
- S171–S176：`baseline_readers`、`baseline_lifecycle`、`headless_unrelated_refresh`、`headless_read_only_watch` 和现有双栏资源回归。选择、暂停和恢复各计 100 次，订阅为单次本地建立，首次与稳定绘制为 TestAppContext 显式 draw；不是实机 GPU 帧时间。
- S177–S180：`headless_history_tabs_send_reopen` 连续前插 3×4000 条、Ctrl+F 后按模拟命中 ID 定位、退出恢复（≤2px）、十标签切换、后台状态更新、回到最新、模拟委派和完成、重开及最终回答定位。SQLite 搜索与 Core 重启由独立测试验证。`tools/benchmark.tests.ps1` 在 full 中检查提醒、补测、环境和异常阻断。

### 历史记录：0767f9e 与 cc1c2d4 的三轮对照

| 固定负载 | 优化前 μs | 优化后 μs |
|---|---:|---:|
| 10 万输入，500 工具，10 次单工具补丁 | 139371 | 1283 |
| 10 万输入加载 | 65166 | 68787 |
| 1000 轮，100 次增量 | 499.5 | 462.3 |
| 1000 会话，10 标签，100 次切换 | 9123 | 9482 |
| 同一组会话刷新 100 次 | 169 | 148 |
| SQLite 10 万行分页 / 目录 / 搜索 / 定位 | 238 / 1248 / 61177 / 165 | 265 / 1172 / 60620 / 205 |

主要收益在单工具补丁；不能据此声称通用搜索或切换变快。分页、目录、搜索、定位分别执行 1、1、1、5 条语句。10 万输入保留 16384 条，内容估算 317518 字节。修正超大批次裁剪后，消息和行两个 Vec 的槽位容量从 47579136 降至 14548992 字节，不含堆上字符串、分配器开销，也不是进程内存。

10 个子标签仅一个活跃子阅读器。双栏长代码、表格与公式共享 1 个解析任务，完成后等待者为 0，缓存 1 份文档，纹理 20700 字节。100 次缓存读取中位数 56 μs。文档缓存最多 256 项，32 MiB 只计纹理，允许保留最后一份文档。1×1 PNG 缩略图和预览各 4 字节，切换标签清除预览。短公式在结构已缓存但纹理未完成时也必须登记第二位读者；最后一位读者离开后清掉未完成文档。

本轮 `full`：工作区 417 个通过，四协议工作流 47 个通过；另跑 4 个计时用例。`quick` 28 个用例连续三轮通过。默认配置增量 check 3.86 秒，automation 全目标 Clippy 5.55 秒，均为已有依赖缓存，非冷编译。`cargo tree --locked --workspace -d` 报告 53 组多版本名称，保留上游依赖约束。GPUI、image、pulldown-cmark、tree-sitter、rusqlite 在当前平台各一个版本，SQL 跟踪只由测试启用。未运行真实 Agent、LAN、原生桌面和正式发布。

## 子任务和旁聊（只读）

- S77–S79：检查显式来源、正常 Fork、缓存补齐、迟到父关系、跨机器隔离。运行 `explicit_origin_is_required_for_children`、`codex_children_are_learned_without_changing_the_timestamp`、`late_child_relation_leaves_main_selection_and_recent_list`。
- S80–S82：后台创建不打开面板；标题栏、正文入口、同级和嵌套标签可切换；两侧必须调用同一 `chat_body`。运行 `headless_tabs_reuse_readers_and_drop_closed_views`。
- S83–S88：运行 `headless_dual_chat_independent_wheels`，四组逻辑尺寸分别三轮小幅滚动和反向。另检查搜索、选区、预览、输入法和侧栏拖动；右栏没有写入控件，只订阅读取。
- S89–S90：运行 `nested_orphan_and_cycle_never_cross_roots` 和标签释放测试；补测断线、迟到响应、反复收起展开后的订阅数量及图片资源。原生交互只能在获授权的专用桌面验证。

| 编号 | 行为与检查入口 |
|---|---|
| S91 | 主右使用独立 ChatView，`headless_tabs_reuse_readers_and_drop_closed_views` |
| S92 | 只读实例不创建 Desk、草稿或写入后端；检查 `new_reader`、请求权限和只读模式 |
| S93 | `headless_width_round_trip_keeps_preference_when_constrained` 对比等净宽下两栏最后四行实际高度和 60 条相同消息的复制结果；`headless_dual_chat_independent_wheels` 检查独立滚动、选区和两栏字号 15→18→15 的行高变化 |
| S94 | 双栏隔离剪贴板、搜索及 Ctrl+R 优先级；`headless_width_round_trip_keeps_preference_when_constrained` 三轮验证预览聚焦、Ctrl+R 不关闭右栏、Esc 恢复原阅读器焦点。系统输入法另验 |
| S95 | 最近访问回退，`headless_reorder_preserves_recent_visit_and_skips_stale_tabs` |
| S96 | `headless_dual_chat_independent_wheels` 按实际标签边界模拟三轮拖出释放、交换和拖回，核对顺序与活动项；`headless_reorder_preserves_recent_visit_and_skips_stale_tabs` 检查访问历史 |
| S97 | `right_width_round_trips_and_missing_values_use_default` 验证偏好读写；`headless_width_round_trip_keeps_preference_when_constrained` 验证窄窗不覆盖用户宽度 |
| S98 | `headless_root_switch_restores_tabs_and_prunes_invalid_links` 三轮切换、重排快照、删除关联后核对标签集合与活动项 |
| S99 | 并行任务统计及五种状态，`headless_task_badge_and_picker_use_parent_execution` |
| S100 | `single_helper_exposes_direct_entry_and_linked_output` 单项直达且保留输出；`task_summary_deduplicates_delegates_not_followups` 检查追加指令和重复通知不增加任务数 |
| S101 | 等待、再次派发和恢复后迟到事件，`helper_wait_is_not_terminal_and_only_new_spawn_reopens` |
| S102 | 多级路径、祖先切换及父标签暂停，`headless_nested_task_survives_parent_pause` |
| S103 | `headless_parallel_delegation_fold_and_revisit` 检查完成折叠、最终回答、部分失败、通过面板打开任务以及关闭回退 |
| S104 | `headless_dual_chat_independent_wheels` 三轮更新运行、失败、完成，检查右栏保持关闭、主栏焦点及位置 |
| S105 | `headless_read_only_watch_resumes_once_after_disconnect` 检查三轮重复同步、断线、重连的只读订阅编号和任务生命周期；设置页进出后恢复原文。Core 只读历史异常和恢复由 workflow 的 `broken_parent_keeps_cached_rows_then_recovers` 验证；桌面模拟批次不证明远端连接数 |
| S106 | `headless_tabs_share_bounded_history`：淘汰热视图，重载后恢复消息和行内偏移，锚点误差 ≤ 2px |
| S107 | `headless_png_decode_preview_and_reopen_are_instance_scoped` 同 ID 换图、解码中暂停、重开、预览、释放。1×1 PNG 缩略图和预览各计 4 字节，暂停只保留缩略图，关闭后检查弱引用和书签 |
| S108 | 35 个标签共用 32 个书签、6 个热视图和估算 48 MiB；两栏长文只解析一次，发起者关闭后全文可复制 |
| S109 | `relation_projection_tracks_order_and_parent_not_status` 检查状态更新不重建关系，重排、增删和父级变化使关系失效 |
| S110 | 四组逻辑尺寸测滚动和切换；`headless_parallel_delegation_fold_and_revisit` 在 1280×788 运行三轮模拟发送、并行任务、上滚、嵌套、拖动、搜索开关、复制、折叠、设置和主会话切换。输入在 `pending_send` 接入，回复为模拟 Batch；不代表真实 GPU、系统输入法、原生截图或远端全文检索 |
| S111 | tedr 工作时标题栏和侧栏共用蓝色 Spinner；`activity_tracks_execution_and_ownership` 与 `headless_activity_markers_survive_long_titles_and_panels` |
| S112 | `external_codex_activity_without_open_reader` 模拟新增 task_started、中间说明、工具、完成；在索引刷新后检查外部状态，不能依赖打开会话 |
| S113 | 已占用但没有可靠开始信号时显示静态黄圈；启动前的历史不作为运行依据 |
| S114 | 模拟完成、失败、中断和离线，停止旋转；外部执行失败保留错误标记 |
| S115 | `machine_crud_and_read_only_subscription` 验证占用不再返回执行错误 |
| S116 | 审批、待回答和 Blocked 优先于运行提示；确认操作入口仍可用 |
| S117 | 两个并行会话分别显示本机和外部状态，机器和会话 ID 隔离 |
| S118 | `codex_prompt_title_repairs_existing_cache` 验证截断的附件包装使用原生首条提问 |
| S119 | `cached_prompt_skips_broken_envelopes` 验证 SQLite 提问回退；重命名优先，原生文件不改写 |
| S120 | 超长标题时状态图标保持 15px，标题截断；完整标题和状态悬停提示须另做视觉验收 |
| S121 | automation 特性下运行 `headless_activity_markers_survive_long_titles_and_panels`，四组尺寸三轮切换左右栏，窄窗自动隐藏左栏时保留顶部图标 |
| S122 | 断线重连、旧轮次终态和重复开始不应重启旧动画；真实多客户端切换另验 |
| S123–S125 | `reading_replay_mixed_activity`：说明分界、思考不拆组、混合工具；核对重复调用 ID 与失败统计 |
| S126–S128 | 终态单入口、多段最终回答、追加提问；跨页后重新打开核对顺序 |
| S129–S131 | `reading_replay_external_identity_and_late_delta`：轮次隔离、迟到运行；另查中断、审批和缺失终态的唯一回答 |
| S132 | 手动展开、搜索思考详情、退出恢复展开状态和锚点（≤2px） |
| S133–S135 | `reading_replay_links`：HTTP(S)、Windows/Linux、相对路径、中文空格括号行号和危险协议；另验悬停目标 |
| S136 | 链接单击与拖选互斥，跨块复制可见内容，Markdown 保留目标 |
| S137–S138 | 回答无操作栏和占位，右键复制、引用、重新生成，子会话只读；`quote_and_retry` |
| S139–S140 | 四档窗口检查中英文、表格、代码、Diff、列表外 24px 间距；实际字体另验 |
| S141–S142 | `wheel_reversal_and_return_to_latest`：行输入 1/1.25/1.5，像素 1/8/36，反向；另验物理滚轮、触控板和分页边界 |
| S143–S144 | 双栏隔离；连续模拟发送、过程、完成、浏览、选择、搜索和返回最新，三轮检查过程帧和稳定帧 |

### S145–S160 内部重构验收

下表为验收入口；组件测试不能代替完整连续流程。仅用隔离数据、模拟协议和 TestAppContext。

| 编号 | 核对内容与入口 |
|---|---|
| S145 | `reading_replay_external_identity_and_late_delta`：原生轮次隔离、终态优先，Core 快照往返保留身份 |
| S146 | `cached_native_issue_survives_poll_and_recovers_independently`：历史异常、写入和外部活动互不覆盖 |
| S147 | `reading_replay_search_restores_manual_close_and_ignores_repeat_settlement`：主动收起、搜索、退出、重复终态；另验书签重开 |
| S148 | `appended_text_equals_whole_text_and_gaps_are_noticed`：增量和整段结果一致，历史行身份不变 |
| S149 | `headless_read_only_watch_resumes_once_after_disconnect`：右栏重连只恢复一次 |
| S150 | `headless_tabs_reuse_readers_and_drop_closed_views`、`headless_tabs_share_bounded_history`：关闭和预算淘汰 |
| S151 | 编辑或打开回答菜单后撤销权限，发送和重试均不写入；只读标签禁止重试 |
| S152 | `refresh_and_preference_rules`、`catalog_failure_keeps_last_confirmed_preference`；另验乱序确认 |
| S153 | `workflow` 原生会话重启与恢复，重放不重复消息或附件 |
| S154 | `late_delta_cannot_reopen_a_settled_turn` 和四协议中断、重连工作流 |
| S155 | `inline_formulas_and_table_share_the_selection_document`：可见正文与选区内容一致，折叠详情不参与 |
| S156 | `headless_shared_parse_survives_closed_initiator`、`headless_png_decode_preview_and_reopen_are_instance_scoped` |
| S157 | 同一隔离库跨版本核对消息 ID、会话、草稿和文件关联，禁止正式库 |
| S158 | 长历史前插、过程开合、跨页搜索和退出，锚点误差 ≤2px |
| S159 | 同输入比较投影次数、解析任务和缓存预算；分开统计直接依赖、重复版本和搬移代码 |
| S160 | 三轮模拟发送、流式中上滚、完成、搜索、切换子任务、重启恢复；核对每个阶段 |

外部 Codex 使用已有发现周期与打开会话的历史变化通知读取增量。仅验证带轮次身份的新增 JSONL 事件；首次发现的既有内容作为基线。Cursor、Pi、Claude 无明确外部执行信号时不从历史文本、时间或占用推断运行。模拟测试不证明真实 GPU 动画或外部客户端同步延迟。

多阅读器基准：`cargo test --release --locked --target-dir target/timeline-check -p tedr --bins -- right:: --nocapture`，GPUI TestAppContext，主区和右栏各 60 条模拟消息。`d5ba7b5` 的 48 次滚动 / 20 次切换 P95 为 2.3427 / 2.9318 ms；独立 ChatView 的一次复测为 2.1127 / 2.4622 ms。计时包含内存窗口绘制，不包含原生显示、GPU 或冷读取。重构后额外验证上滚 36px 的位置恢复，切换前状态与旧基线有差异，不能据此推断加速比例。

`headless_attachment_budget_evicts_before_count_limit` 载入三份 9 MiB 模拟附件，按正文两倍加行开销计费，第三个隐藏视图令总估算超过 48 MiB，仅保留最近两个。关闭后四个阅读器弱引用全部失效、书签归零。这不是进程驻留内存或真实图片纹理测量。`headless_shared_parse_survives_closed_initiator` 检查两个等待者共用一次解析，关闭发起者后另一栏能复制完整解析正文。

资源采样：使用同一个 release 单元测试二进制，每项以 `--exact right::tests::<用例名>` 单独运行，读取进程 `PeakWorkingSet64`。一次观测：纯名称测试 7.38 MiB，35 标签 10.30 MiB，附件淘汰 35.80 MiB，三轮协作 32.91 MiB。各场景工作负载不同，不以差值推算每个标签的成本，也不据此推断原生 GPU 占用。旧版右侧每项持有完整 Desk；当前每个打开标签只持有阅读器，隐藏时移出 Chat，工作区统一淘汰热视图。

恢复专项：`anonymous_history_does_not_disable_cursor` 检查带身份和匿名输入混合时整批放弃、重启后缓存不变且仍可写。另检查不可写提示无通用重试，诊断支持跨行拖选、双击和 Ctrl+C，草稿不变。

## 按改动范围验收

- 自动化使用独立临时 `TEDR_RUST_HOME`、模拟 Agent 和 GPUI 内部事件。仅按语义 ID 操作已有业务，不用系统键鼠、坐标点击或测试接口控制正常应用，不截用户窗口。Linux 构建工具链与测试数据分离。
- 协议和状态用纯函数测试，网络收发走隔离真实 TCP。检查子进程、网络目标、凭证来源和清理路径；覆盖断线重连、重复、乱序、半包、超大包、后端退出、切换后旧结果迟到。改协议同时运行三协议重启和旧缓存隔离回归。
- 桌面测试窗口隐藏、不激活。按[交互测试方法](rules/interaction-testing.md)选取任务、窗口尺寸、缩放和证据，对照[产品基准](rules/interaction.md)。下列编号不能代替全应用任务清单。
- 做 DSH 对照时实际运行隔离 Web 回放，逐场景查看首页、项目、输入浮层、发送、流式、折叠和完成截图。模拟记录不代表真实聊天或系统输入法验证。改输入要试真实中文输入法，未试须说明。
- 性能改动先测再改，前后使用同一脚本和发布版，记录机器、次数和 P95。遵守[全局授权限制](../AGENTS.md)。

## 构建

正式构建遵守[提交与授权要求](../AGENTS.md)。Windows 在根目录运行 `pwsh -NoProfile -File tools/build-desktop.ps1`。仅验证独立产物时可用 `cargo build --release --locked --target-dir target/verified`，不关闭用户实例。

Linux 从 Windows 运行 `pwsh -NoProfile -File tools/linux-core.ps1`。首选当前 rustup 工具链的 `x86_64-unknown-linux-musl` 和 PATH 中的 `zig.exe`。手动配置可使用 `TEDR_MUSL_SYSROOT`（含同版本 `lib/rustlib/x86_64-unknown-linux-musl/lib`）及 `TEDR_ZIG_DIR`。未配置时还会查找本机忽略目录 `.toolchains/rust-std` 和 `.toolchains/ziglang`。工具缺失则报错，不执行安装。仓库镜像设置只影响依赖下载；依赖缓存就绪后可离线验证。

`--features automation` 只用于隔离测试。跨机运行前先用 `tools/linux-core.ps1 -Automation` 生成独立 Linux 产物，令 `TEDR_LINUX_CORE` 指向 `target/isolated/x86_64-unknown-linux-musl/release/tedr-core`，再运行 `cargo test --release --locked --target-dir target/isolated -p tedr-core --features automation --test workflow -- lan --ignored --nocapture`。仅在获得目标主机授权后执行。

## 测试

控制操作：发送一次只提交一次，确认后清空对应草稿，未确认时不得静默重发。切换会话不串投，新建任务不沿用旧会话 ID，含空格的路径与参数保留原始边界。

在仓库根运行 `tedr-test.cmd`。默认只使用本机临时目录、模拟 Agent 和隐藏窗口。远端用例仅在显式授权的隔离目录运行。`tools/linux-core.ps1 -Automation` 构建隔离 Linux Core，正式版不带该开关。

窗口用例位于 [GPUI 窗口回归](../core/tests/window.rs)和[时间线回归](../core/tests/window/timeline.rs)，由 `tedr-test.cmd` 单独运行隐藏窗口阶段。复制测试通过 GPUI 派发 Ctrl+C，写入测试剪贴板，不覆盖系统剪贴板。

- `history_and_follow`：S01–S05、S07、S08、S10。SQLite 预置 300 条记录，自动化版 Core 通过 IPC 注入内容增量与状态变更。
- 真实缓存遍历须保留来源类型，按 [后端规则](rules/backend.md) 排除 Cursor 终端历史，不得改写路径冒充 ACP。原生 SQLite 使用一致性快照。逐会话核对最早缓存 ID、首行位置和剩余页状态，返回最新后核对末条 ID 与距底误差；短会话与实际滚动样本分列。缓存首尾可达不证明原生历史无缺失，自动化绘制计时不代表 GPU 帧耗时。
- `search_inside_long_block`、`search_inside_code`、`search_inside_table`：S20 多屏段落、折叠代码第 81 行及表格单元格命中，检查 `search-long`、`search-code`、`search-table` 高亮像素。手动滚离后不抢回位置，临时展开的代码可主动收起，Esc 恢复跟随。
- `selection_and_folding`：S06、S09。测试跨消息选择与复制、工具组展开及底部收起、代码展开。
- `paged_plan_copy`：从会话底部向上跨页，首次点击不同历史计划的复制按钮，逐字核对隔离剪贴板。被裁切控件按可见交集取点击点，布局断言仍使用原始尺寸。
- `plan_and_helpers`：计划复制后粘贴到草稿，核对 Markdown、剪切、折叠与 `Ctrl+Shift+C` 的最后回答范围。`composer_ime_stays_with_its_draft`：模拟组字、跨话题编辑和确认原文，检查隔离 SQLite 不保存未确认拼音；不替代系统输入法验证。
- `own_turn_and_completion`：模拟 Codex 经实际会话通道执行发送、短回复完成、长回复跟随、手动脱离和拒绝发送。
- `interrupted_own_turn`：发送后滚动打断，短回复结束不抢位置；跨屏后可回到最新，底部误差不超过 2px。
- `fast_stream_is_shown_as_it_arrives`：每 10 ms 一段的长回复，界面显示完成不得比 Core 晚 0.5 秒。
- `hidden_gpui`：项目创建、长模型名截断、方向键与 Enter、同一面板连续选模型及拖动强度、两级 Esc、点击外部关闭、无强度模型、草稿恢复和 Ctrl+K 搜索。
- 归档验证先缓存活动话题，再原地更改隔离索引归档标记；重启首个快照、增量刷新及取消归档均核对身份和配置，时间戳不变也须生效。
- `reading_and_questions`：中文 Markdown、表格、代码、错误、命令和文件审批、输入区接管、草稿和焦点恢复、单选、多选、自由回答及提交。

会话恢复用例位于 [recovery](../core/tests/workflow/recovery.rs)，只经 IPC，不开窗口：消息顺序与半截回复在崩溃和重启后保留；流式文字每个字节只发一次；排队失败退回原文；并发审批逐个回答，不支持的请求回绝后继续；慢 Agent 不阻塞连接和停止；其他客户端写入的回合自动出现且不重复。原生记录解析（含 Codex 的 `.jsonl.zst`）由 `core/src/history.rs` 的单元测试覆盖。

## 永久交互回归

此表登记覆盖能力，不代表某版本通过。自动化「已有」指上列映射有对应脚本，「部分」仍需补断言，「待补」无完整专项。视觉和实机列均为每轮待验动作，结果按版本另记。S11–S13 的 `first_wheel_after_folded_page` 来自当前工作区；运行前核对目标版本含此用例，缺失按待补处理。

|编号|任务及预期|自动化覆盖与待补|人工视觉待验|实机待验|
|---|---|---|---|---|
|S01|300 条历史连续上滚，首条可见消息单调向前|已有|方向和空白|连续滚轮|
|S02|分页前插后保留原可见行和偏移|已有|同块位置|触控板跨页|
|S03|阅读历史时流式更新不推走阅读位置|已有|更新过程帧|滚动后停读|
|S04|跟随长回复时没有反向跳动，尾部能稳定|已有|尾部轨迹|手动打断跟随|
|S05|流式转完成不跳动|已有|完成前后帧|完成时滚动|
|S06|展开、收起工具和长代码时保持操作锚点|已有|首尾收起入口|鼠标连续开合|
|S07|每次从侧栏打开或切回会话均定位最新消息，布局稳定后距底不超过 2 逻辑像素；仅在当前会话内保持阅读锚点|`history_and_follow`、`switch_during_pagination`：暂扣 A 的分页，B 必须能独立显示正文，切回 A 仍贴底|无旧位置闪现|快速切回|
|S08|异步图片加载后保留阅读位置|已有|占位与实际高度|预览关闭|
|S09|长消息跨块拖选和复制内容一致|已有|选区高亮|拖出视口再复制|
|S10|拖动滚动条到中段，再回到底部恢复跟随|已有|滑块与正文同步|拖出释放|
|S11|刚打开有可滚内容的会话即小幅上滚，第一格生效|已有：普通页 36px、按行滚动，折叠边界见 S13|首帧至位移|单格与细滚|
|S12|多页工具折叠后不足一屏，无操作自动补出原提问或读到开头|`folded_tool_tail_reaches_readable_history` 单批 1600 条，`first_wheel_after_folded_page` 跨批 2248 条工具重开|无空白或跳动|冷开后停读|
|S13|有空间立即移动；无空间不积累位移，前插锚点误差 ≤2px|`first_wheel_after_folded_page` 和 `reverse_wheel_during_pagination` 暂扣分页，输入 36 或 800、−400，释放后无重放；后续 36、−8、−28 到 36、28、0；`wheel_across_viewport` 验正常跨屏往返|前插前后位置|触控板轻滚|
|S14|快速上滚转下滚、再反向，未到底不错误贴底|`reverse_wheel_keeps_reading_position` 检查 36→28→44px；`own_turn_and_completion` 检查短回复后 1/8/36px 往返。大幅手势对照 Sheprd Glide，验证方向、连续性和边界可达，另验重开后首滚与测高交错|反向轨迹|惯性反转|
|S15|未知强度不假选首档，确认后标题、滑杆、实际值一致|部分：`hidden_gpui` 检查首次方向键及提交，补协议实值对照|标题与滑块|键鼠交替|
|S16|窄窗项目可辨，模型、强度、发送可操作|部分：`startup_resize`、`hidden_gpui` 检查项目宽度和首页面板位置，补长名称同屏热区|最窄及临界帧|连续缩放点击|
|S17|诊断跨行选择复制准确，输入焦点与草稿隔离|`unavailable_keeps_editor`：单行拖选、Ctrl+C、返回编辑器全选复制草稿；待补跨行|`selected-diagnostic` 高亮与光标|双击、拖选、系统剪贴板待实机|
|S18|历史异常不阻断实时消息，实时增量不清历史错误，历史恢复后才清除|`history_issue_survives_live_and_older_entries`、`failed_pagination_keeps_live_updates`：分页失败后不自动重试，保留缓存与实时增量，手动重试只补旧页|`failed-pagination` 提示不遮挡输入|隔离断线恢复|
|S19|连续配置保持面板，子菜单 Esc 返回，再 Esc 聚焦输入|已有：`hidden_gpui` 关闭后直接退格编辑原草稿|父子浮层和焦点|中文组字回车|
|S20|目录跳转、搜索折叠命中、滚动、退出恢复原锚点和手动展开|`rail_search`、`search_restores_folds`、`search_restores_reader_during_live_updates`：跨页搜索期间收到回复，Esc 恢复原消息及纵坐标，保留手动展开，验证工具复制|`search-tool-output`、`search-tool-narrow` 命中与遮挡|嵌套滚动及 Esc|
|S21|真实新建、发送、核对回复与入库次数|授权专项 `real_send`、`real::desktop_send` 前两轮|首条和流式过程|四 Agent 分列|
|S22|重启桌面和 Core，原库恢复同一会话再发|`real::desktop_send` 第三轮核对侧栏、可见回复与 SQLite|恢复期间草稿|另验正式快捷方式|
|S23|协议无响应和占用时编辑器、草稿、光标不丢|`timeout_keeps_editor`、`unavailable_keeps_editor`；待补握手无响应|可复制原因与输入框同屏|输入法选区|
|S24|切换、悬停、滚动期间保留编辑器|部分：S23 含悬停和重开|排查闪烁|快速滚动切换|
|S25|断开再连接只提交一次|待补提前退出、迟到回复及恢复组合|清除旧错误|实际断网恢复|
|S26|按钮与 Enter 同时禁用或可用|`first_send_waits_for_ime_commit`、`composer_ime_stays_with_its_draft` 对比组字与确认时的按钮截图并验证提交；`unavailable_keeps_editor`、`timeout_keeps_editor` 验证禁用按钮与 Enter 保留草稿和光标|`ime-preedit` 禁用态与焦点|系统输入法下两种发送入口待验|
|S27|正式启动和模拟启动差异|部分：非 automation 专项|检查错误分类|核对快捷方式环境、工作区信任、模型配置|
|S28|Bubbles 用户靠右，Agent 靠左，完成折叠|`own_turn_and_completion` 短气泡收缩、`paginated_steer_layout` 图文右边界与 80% 上限、`review_layout` 连续输入、`complete_turn_disclosure` 过程恢复|核对窄屏换行、无头像和引导线、悬停不遮字|高 DPI 和触控板|
|S29|同侧消息无轮次 ID 不增加间距|`reverse_wheel_keeps_reading_position` 内容上缘与列差 6px|连续短回答|缩放|
|S30|折叠不足一屏自动补页|见 S12|无空页|冷开|
|S31|等待分页不重放滚轮|见 S13|无迟到位移|触控板|
|S32|等待分页时切换、搜索、移动鼠标|待补并发组合|无串页|快速切换|
|S33|快速反向符合原生边界|部分：S14；待同输入上游对照|轨迹|惯性|
|S34|完成折叠不抢阅读位置|部分：S28，待滚动中完成|锚点|流式期间上滚|
|S35|高度变化无额外贴底|部分：图片预览、代码展开|重排过程|连续缩放|
|S36|长历史所有消息及计划可达|部分：`history_and_follow`，待逐计划比对|最早记录|连续翻页|
|S37|气泡尺寸、换行及操作|部分：S28|底色、操作栏|悬停|
|S38|正文边界与段落密度|部分：S29|长短混排|缩放|
|S39|执行到完成的转换|部分：`complete_turn_disclosure`|说明、耗时、终答|中途展开|
|S40|工具摘要、详情、失败、复制|部分：展开，待逐项核对复制|状态与缩进|剪贴板|
|S41|Markdown、代码、表格、Diff|部分：`reading_and_questions` 不滚动等两个换行控件|对照解析中及稳定帧|横滚|
|S42|计划、图片和附件|部分：`output_image_preview`、S28|独立卡片与比例|预览关闭|
|S43|窄屏目录搜索不挡操作|部分：目录与搜索，待热区交叉|展开收起|窄屏点击|
|S44|悬停选字及焦点变化不移位|待补高度连续断言|不遮正文|跨消息拖选|
|S45|首开只初始化一次|部分：`history_and_follow`，待调用计数|无二次贴底|立即上滚|
|S46|前插同时裁尾|`unordered_prepend_and_tail_eviction`、`full_history_window_keeps_the_requested_edge`|身份与行内偏移|长历史|
|S47|展开过程|`selection_and_folding`|同一提问误差 ≤2px|点击展开|
|S48|收起过程|通过原过程入口收起|保留可见锚点|反复开合|
|S49|图片加载|部分：`output_image_preview`|检查异步重排|慢加载上滚|
|S50|结构先于高亮|`structure_precedes_highlighting`、`reading_and_questions`，待逐帧位移|围栏及表格|冷开|
|S51|代码展开与换行|部分：S47，待换行|无额外贴底|反复切换|
|S52|拖选及释放|部分：S47，待视口外释放|选区连续|窗口外释放|
|S53|空选区不消费复制|`empty_copy_and_unknown_keys_propagate`|剪贴板不变|Ctrl+C|
|S54|正文、输入、搜索和预览切换|部分：搜索和预览独立用例|焦点恢复|组字切换|
|S55|滚动条拖出反向|待补|无残留拖动|窗口外释放|
|S56|连续缩放|部分：`paginated_steer_layout` 离散尺寸|重排及换行|连续拉伸|
|S57|上滚时完成折叠|部分：`complete_turn_disclosure`，待并发|不抢位置|流式中上滚|
|S58|迟到结果|部分：`switch_during_pagination`，待图片和解析|不串会话|快速切换|
|S59|跨页搜索退出|部分：`rail_search`、`search_restores_reader_during_live_updates`|锚点误差 ≤2px|多次定位|
|S60|双端同序列|部分：移植五个原生列表用例；待同尺寸窗口逐帧对照|顶部身份、坐标、范围、跟随与消费者|同设备输入|
|S61|收起正在阅读的详情不跳底|`whole_turn_is_one_disclosure_after_pagination_and_settle`|同一消息或过程入口|跨屏收起|
|S62|搜索中预览图片，Esc 逐层退出|`output_image_preview`，待菜单叠加|搜索保留|焦点恢复|
|S63|组字不触发快捷键|部分：`composer_ime_stays_with_its_draft`|候选框|系统 IME|
|S64|仅重测目标代码行|部分：`selection_and_folding`，待测量计数|不跳动|长历史|
|S65|同会话跨窗口准备富文本|部分：跨页搜索，待版本碰撞专项|无原始围栏|快速切换|
|S66|重开时隔离旧图片结果|待延迟注入|无旧图|慢解码|
|S67|签名不变保留原生异常|`cached_native_issue_survives_poll_and_recovers_independently`，待实际轮询|提示持续|反复打开|
|S68|导入和重放独立恢复|同 S67|仅清除已恢复项|重新连接|
|S69|模型确认与目录乱序|待组合注入|标题、菜单及实际值|连续切换|
|S70|会话草稿及选区隔离|部分：S63、S52|原草稿不变|中途切换|
|S71|重复连接无重复订阅|待订阅计数|无重复消息|断线恢复|
|S72|四协议历史和写入独立|部分：模拟工作流，待全组合|历史仍可读|各 Agent|
|S73|终态后增量、取消乱序|部分：`streaming_and_retry_outcomes`|终态不倒退|连续停止|
|S74|淘汰和窗口关闭释放|待资源计数|不留旧图|多次关闭|
|S75|自动化输入不混入桌面输入|部分：`quote_answer` 分阶段检查草稿，待系统输入来源验证|核对焦点|同时打字|
|S76|清理前后已有数据读取|部分：历史、Storage、工作流测试|身份与顺序|隔离快照|

Windows 真实桌面专项仅在获准使用真实模型时执行。先构建隐藏桌面，再单独构建使用正式 Provider 的隔离 Core。`isolated-history` 隔离 tedr 历史扫描并关闭 Codex 目录探测附带的 `thread/list`，不隔离 Agent 自己的登录和原生存储。每次使用全新临时项目，显式设置 `TEDR_REAL_AGENT` 为 `codex`、`cursor`、`pi` 或 `claude`。不可用 automation Core 替代 verified 产物。

Claude 专项仅在隔离配置、网关和模型与授权范围一致时执行。先用 `--no-run` 编译，凭据只通过测试进程环境 `TEDR_TEST_MAGPIE_KEY` 注入，不传给 Cargo。`TEDR_REAL_CASE` 留空执行三轮，`read` 验证临时文件与工具身份，`interrupt` 在桌面出现首段正文后通过隔离 Core IPC 中断并从桌面续发，未覆盖系统确认框。遇审批须由用户决定。

```powershell
cargo build --release --locked --target-dir target/isolated -p tedr --features automation
cargo build --release --locked --target-dir target/verified -p tedr-core --features isolated-history
cargo test --release --locked --target-dir target/isolated -p tedr-core --features automation,isolated-history --test window -- real::desktop_send --ignored --nocapture
```

真实专项会消耗模型额度。仅在获授权后逐个设置 `TEDR_REAL_AGENT` 为 `codex`、`cursor` 或 `pi`，不启用 automation，运行 `cargo test --locked --release --target-dir target/verified -p tedr-core --test real_send -- --ignored --nocapture`。不得绕过工作区信任或执行审批。核对进程、协议、恢复、配置、确认、首响应及持久化时间，合并计时注明范围。Core 测试不代替桌面切换、选区和快捷方式实测。

新轮次：本人发送确认后，提示行应位于可视区顶部 -2 到 +65 逻辑像素；短回复及完成时保持位置，长回复跟随，主动上滚后解除。失败、排队未执行、后台更新不触发定位。

Pi 重试与压缩：`pi_turn_failure_survives_until_settlement` 检查成功、重试耗尽、取消和部分结果，历史页应保留同轮摘要且没有临时运行状态。`structured_activity_rows` 使用隔离结构化消息，点击摘要展开后采集 `compaction-summary.png`，再次收起后正文不再可见。
