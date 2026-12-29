// Adapted from sheprd-gpui chat/view.rs, view/entries.rs and view/entries/questions.rs.
use super::Paging;
use crate::rich::Job;
use crate::timeline::ChatView;
use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants};

impl ChatView {
    pub(crate) fn rich_jobs(&mut self) -> Option<(u64, Vec<Job>)> {
        let chat = self.chat.as_ref()?;
        let data = &chat.data;
        let top = data
            .feed
            .list
            .logical_scroll_top()
            .item_ix
            .min(data.rows.len().saturating_sub(1));
        let stamp = (chat.local_id, data.generation, top);
        if self.rich.scanned == Some(stamp) {
            return None;
        }
        let mut jobs = Vec::new();
        for row in data.rows[top..]
            .iter()
            .take(88)
            .chain(data.rows[top.saturating_sub(8)..top].iter().rev())
        {
            if !matches!(
                row.kind.as_ref(),
                "assistant" | "user" | "plan" | "compaction"
            ) || row.collapsed()
                || row.body.is_empty()
            {
                continue;
            }
            let job = Job {
                text: row.body.clone(),
                user: row.kind.as_ref() == "user",
            };
            if !self.rich.contains(&job) && !jobs.contains(&job) {
                jobs.push(job);
            }
            if jobs.len() == 8 {
                break;
            }
        }
        if jobs.len() < 8 {
            self.rich.scanned = Some(stamp);
        }
        (!jobs.is_empty()).then_some((chat.local_id, jobs))
    }
    pub(crate) fn rich_target(&self, local: u64, job: &Job) -> bool {
        self.chat.as_ref().is_some_and(|chat| {
            chat.local_id == local
                && chat.data.rows.iter().any(|r| {
                    !r.collapsed() && r.body == job.text && (r.kind.as_ref() == "user") == job.user
                })
        })
    }
    pub(crate) fn remeasure_rich(&self, job: &Job) {
        let Some(chat) = &self.chat else { return };
        let top = chat.data.feed.list.logical_scroll_top().item_ix;
        for (i, row) in chat
            .data
            .rows
            .iter()
            .enumerate()
            .skip(top.saturating_sub(10))
            .take(100)
        {
            if row.body == job.text
                && (if job.user {
                    row.kind.as_ref() == "user"
                } else {
                    matches!(row.kind.as_ref(), "assistant" | "plan" | "compaction")
                })
            {
                chat_list::glide::splice_in_place(&chat.data.feed.list, i..i + 1, 1);
            }
        }
    }
    pub(super) fn tagged(
        &self,
        element: impl IntoElement,
        _id: String,
        _role: &'static str,
        _text: SharedString,
        _selected: bool,
    ) -> Div {
        let host = div().child(element);
        #[cfg(feature = "automation")]
        if let Some(layout) = self.layout.clone() {
            return host.on_children_prepainted(move |bounds, w, _| {
                if let Some(b) = bounds.first() {
                    layout.record(&_id, _role, &_text, _selected, false, *b, w);
                }
            });
        }
        host
    }
    pub(crate) fn chat_body(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        self.prepare_rich(cx);
        let c = self.chat.as_mut()?;
        c.load_picture(cx);
        if c.active
            && c.paging == Paging::Idle
            && c.live.is_none()
            && c.data.has_more
            && c.nav.locate.is_none()
            // Sheprd history.rs: prefetch only while reading near the top.
            // A folded page without scroll range also needs more data.
            && (c.data.rows.is_empty()
                || chat_list::sheprd_list::near_history(&c.data.feed.list,&c.data.feed.glide)
                || (c.data.feed.list.viewport_bounds().size.height > px(0.)
                    && c.data.feed.list.max_offset_for_scrollbar().y <= px(0.)))
        {
            c.request_older();
        }
        let chat = self.chat.as_ref()?;
        let page_failed = chat.paging == Paging::Failed && chat.live.is_none();
        let banner = page_failed
            .then_some(tedr_protocol::timeline::HistoryIssue::HistoryRefreshFailed)
            .or(chat.data.stale)
            .map(|reason| {
                use tedr_protocol::timeline::HistoryIssue::*;
                let text: SharedString = match reason {
                    AuthRequired => "Agent 需要登录，请完成身份验证",
                    NoAgentSession => "无法确认 Agent 会话 ID，未读取其他会话的记录",
                    RecordNotFound => "未找到原始聊天记录",
                    MachineChanged | AssociationChanged => "会话关联已变化",
                    UnknownSession => "当前会话不可用",
                    Offline => "机器离线",
                    RecordReplaced => "记录文件已更换",
                    HistoryRefreshFailed if page_failed => "无法加载更早的消息",
                    HistoryRefreshFailed => "历史记录读取失败",
                    HistoryUnmatched => "部分历史无法确认归属",
                    ReplayLimit => "历史重放超过上限，部分历史未能同步",
                    _ => "暂时无法读取聊天记录",
                }
                .into();
                let mut banner = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .py_1()
                    .text_color(rgb(self.p.warning))
                    .child(
                        self.tagged(
                            div().child(crate::diagnostic("history-issue", text.clone())),
                            "timeline-stale".into(),
                            "status",
                            text,
                            false,
                        )
                        .min_w_0(),
                    );
                if chat.active && (page_failed || reason == RecordNotFound) {
                    let retry = Button::new("timeline-retry")
                        .compact()
                        .label("重试")
                        .on_click(cx.listener(|desk, _, _, cx| desk.retry_chat(cx)));
                    banner = banner.child(self.tagged(
                        retry,
                        "timeline-retry".into(),
                        "button",
                        "重试".into(),
                        false,
                    ));
                }
                banner
            });
        let find_bar = self.find_bar(cx);
        let chat = self.chat.as_mut()?;
        if !chat.focus.is_focused(window) || !window.is_window_active() {
            chat.reading.release();
        } else if chat.reading.tick_text_drag(&chat.data.feed.list) {
            window.request_animation_frame();
        }
        chat.reading.begin_frame();
        let data = &mut chat.data;
        let mut body = div()
            .size_full()
            .relative()
            .track_focus(&chat.focus)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press_text))
            .on_mouse_move(cx.listener(Self::drag_text))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release_text))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release_text))
            .on_key_down(cx.listener(Self::chat_key))
            .flex()
            .flex_col()
            .overflow_hidden();
        body = body.children(find_bar).children(banner);
        if data.rows.is_empty() {
            return Some(
                body.items_center()
                    .justify_center()
                    .text_color(rgb(self.p.muted))
                    .child(if data.stale.is_some() {
                        ""
                    } else if data.loaded {
                        "暂无消息"
                    } else if chat.loading_hint {
                        "正在读取会话…"
                    } else {
                        ""
                    }),
            );
        }
        let feed = &mut data.feed;
        let held =
            chat.reading.active() || chat.pictures.opened() || feed.list.is_scrollbar_dragging();
        if !held && feed.glide.tick(&feed.list, std::time::Instant::now(), true) {
            window.request_animation_frame();
        }
        let watch = feed.glide.watch(&feed.list, held);
        let locate = feed.match_overlay(&chat.reading);
        let entries = list(
            feed.list.clone(),
            cx.processor(|desk, index: usize, window, cx| desk.chat_row(index, window, cx)),
        )
        .flex_1()
        .min_h_0();
        body = body.child(entries).child(watch).child(locate);
        body = feed.thumb.area(&feed.list, &feed.glide, body, self.p.muted);
        let shown = feed.glide.away_shown(std::time::Instant::now());
        if let Some(shown) = shown.or_else(|| chat.live.is_some().then_some(1.)) {
            let label = if feed.waiting() {
                "新消息"
            } else {
                "回到底部"
            };
            let jump = Button::new("timeline-bottom")
                .compact()
                .rounded_full()
                .h(px(28.))
                .min_w(px(28.))
                .icon(gpui_component::Icon::new(gpui_kit_assets::IconName::ArrowDown).size(px(15.)))
                .when(feed.waiting(), |button| button.label(label))
                .tooltip(label)
                .on_click(cx.listener(|desk, _, _, cx| {
                    if let Some(chat) = &mut desk.chat {
                        chat.resume_live();
                        chat.data.feed.jump();
                        chat.sync_reading(&desk.rich);
                        cx.notify();
                    }
                }));
            body = body.child(
                self.tagged(
                    jump,
                    "timeline-bottom".into(),
                    "button",
                    label.into(),
                    false,
                )
                .absolute()
                .flex()
                .justify_center()
                .left_0()
                .right_0()
                .opacity(shown)
                .bottom(px(12. - (1. - shown) * 6.)),
            );
        }
        Some(
            body.children(self.navigation_ui(cx))
                .children(self.picture_overlay(cx)),
        )
    }
    fn chat_row(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(chat) = self.chat.as_ref() else {
            return div().into_any_element();
        };
        let Some(row) = chat.data.rows.get(index) else {
            return div().into_any_element();
        };
        let p = self.p;
        let scope = chat
            .reading
            .row(
                row.key,
                chat_list::Ink {
                    border: p.selected,
                    surface: p.sidebar,
                    ..self.chat_ink()
                },
            )
            .highlight(chat.highlight(&row.id));
        let k = row.kind.as_ref();
        let id = row.key.0;
        let name = if k == "process" {
            format!("process-row:{}", row.id)
        } else if row.first && k == "image" {
            format!("image-row:{}", row.id)
        } else if row.first {
            format!("{k}:{}", row.id)
        } else {
            format!("block:{id}")
        };
        let font = f32::from(self.font);
        let mut body = div()
            .flex()
            .flex_col()
            .min_w_0()
            .text_size(px(font))
            .line_height(px(font * 1.6));
        let mut visible = row.body.clone();
        let disclosure = row.disclosure();
        if k == "error" && disclosure && row.first {
            body = body.child(crate::diagnostic(("failure", id), row.title.clone()));
        }
        if k == "plan" {
            body = body
                .border_1()
                .border_color(rgb(p.border))
                .rounded(px(8.))
                .px(px(16.))
                .py(px(10.))
                .child(self.plan_header(row, cx));
            if row.expanded {
                body = body.gap_3().pb(px(16.));
            } else {
                visible = row.title.clone();
            }
        } else if matches!(k, "process" | "tools") || (disclosure && row.first) {
            body = body.child(self.disclosure(row, cx));
            if !row.expanded || matches!(k, "process" | "tools") {
                visible = row.title.clone();
            }
        }
        if (!disclosure || row.expanded) && !(k == "tool" && row.body.is_empty()) {
            use tedr_protocol::timeline::ContentBlock;
            let blocks = chat.data.content(row);
            // Sheprd chat/view/entries/previews.rs: one action per original, not per display chunk.
            let copy_bar = if (matches!(k, "tool" | "result" | "diff" | "approval_diff")
                || (k == "error" && disclosure))
                && (index == 0
                    || chat.data.rows[index - 1].id != row.id
                    || chat.data.rows[index - 1].kind != row.kind)
            {
                let target = row.id.clone();
                let key = format!("copy-tool:{target}");
                let label = match k {
                    "tool" => "复制调用",
                    "result" => "复制输出",
                    "error" => "复制错误详情",
                    _ => "复制补丁",
                };
                let action = self.chat_action(
                    key.clone(),
                    gpui_kit_assets::IconName::Copy,
                    label,
                    24.,
                    cx,
                    move |desk, _, cx| {
                        let Some(chat) = &desk.chat else { return };
                        if let Some(r) = chat.data.rows.iter().find(|r| r.id == target) {
                            desk.copy_chat(key.clone(), chat.data.text(r).to_owned(), cx);
                        }
                    },
                );
                let mut bar = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .justify_end()
                    .text_size(px(12.))
                    .text_color(rgb(p.muted));
                if let Some(ContentBlock::ToolCall {
                    exit_code: Some(code),
                    ..
                }) = blocks.first()
                {
                    bar = bar.child(format!("退出码 {code}"));
                }
                Some(bar.flex_none().child(action))
            } else {
                None
            };
            match k {
                "error" if !disclosure => {
                    body = body.child(crate::diagnostic(("failure", id), row.body.clone()))
                }
                "resource" => {
                    for block in blocks {
                        if let ContentBlock::Resource { name, uri } = block {
                            if uri.starts_with("https://") || uri.starts_with("http://") {
                                body = body.child(
                                    gpui_component::link::Link::new(("resource", id))
                                        .href(uri.clone())
                                        .child(name.clone()),
                                );
                            } else {
                                body = body.child(
                                    gpui_component::list::ListItem::new(("resource", id))
                                        .child(name.clone()),
                                );
                            }
                        }
                    }
                }
                "plan" if !blocks.is_empty() => {
                    for (index, block) in blocks.iter().enumerate() {
                        if let ContentBlock::PlanStep { title, state } = block {
                            let label = state.label();
                            body = body.child(
                                gpui_component::list::ListItem::new(SharedString::from(format!(
                                    "step:{id}:{index}"
                                )))
                                .child(
                                    div()
                                        .flex()
                                        .gap_2()
                                        .child(
                                            div().flex_none().text_color(rgb(p.muted)).child(label),
                                        )
                                        .child(title.clone()),
                                ),
                            );
                        }
                    }
                }
                "process" | "tools" => {}
                "process-end" => {
                    let target = row.id.clone();
                    let close = Button::new(("close-process", id))
                        .ghost()
                        .compact()
                        .icon(gpui_component::IconName::ChevronUp)
                        .label("收起过程")
                        .on_click(cx.listener(move |desk, _, _, cx| {
                            desk.toggle_card(&target, true, cx);
                        }));
                    body = body.child(self.tagged(
                        close,
                        format!("collapse:{}", row.id),
                        "button",
                        "收起过程".into(),
                        false,
                    ));
                }
                "diff" | "approval_diff" => body = body.child(self.diff_card(row, copy_bar, cx)),
                "approval" | "question" => {
                    if row.first {
                        body = body.child(
                            div()
                                .text_color(rgb(p.warning))
                                .font_weight(FontWeight::MEDIUM)
                                .child(row.title.clone()),
                        );
                    }
                    body = body.child(scope.plain(row.body.clone()));
                }
                "tool" | "result" | "error" => {
                    body = body.child(
                        div()
                            .flex()
                            .items_start()
                            .gap_2()
                            .pl(px(12.))
                            .pr(px(4.))
                            .py(px(4.))
                            .rounded(px(8.))
                            .bg(rgb(self.block_fill()))
                            .font_family("Consolas")
                            .text_size(px(13.))
                            .line_height(px(20.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .py(px(2.))
                                    .child(scope.plain(row.body.clone())),
                            )
                            .children(copy_bar),
                    )
                }
                "thinking" | "notice" | "attachment" => {
                    body = body
                        .text_color(rgb(p.muted))
                        .text_size(px(13.))
                        .child(scope.plain(row.body.clone()))
                }
                "image" => body = body.child(self.thumbnail(row, cx)),
                "assistant" | "user" | "plan" | "compaction" => {
                    if let Some(doc) = self.rich.docs.borrow().get(&row.body, k == "user") {
                        let mut number = 0;
                        let cards =
                            doc.cards(window, font, Some(&scope), |_, lang, source, lines| {
                                let key = if row.first {
                                    format!("{}:{number}", row.id)
                                } else {
                                    format!("{}:{}:{number}", row.id, id & 0xfffff)
                                };
                                number += 1;
                                self.code_card(
                                    (row.key, key),
                                    lang,
                                    chat.highlight(&row.id),
                                    source,
                                    lines,
                                    cx,
                                )
                            });
                        body = body.child(if k == "user" {
                            cards.gap(px(2.))
                        } else {
                            cards
                        });
                    } else {
                        body = body.child(scope.plain(row.body.clone()));
                    }
                }
                _ => {
                    visible = "暂不支持此消息类型".into();
                    body = body.child(gpui_component::alert::Alert::warning(
                        ("unknown", id),
                        visible.clone(),
                    ));
                }
            }
        }
        let user = chat.data.user_side(row);
        let body = if user && k != "image" {
            chat_list::sheprd_bubbles::bubble(body, p.sidebar)
        } else {
            body
        };
        let lane = div()
            .flex()
            .flex_col()
            .min_w_0()
            .when(user, |column| column.items_end());
        #[cfg(feature = "automation")]
        let lane = if let Some(layout) = self.layout.clone() {
            let key = format!("content:{name}");
            lane.on_children_prepainted(move |bounds, w, _| {
                if let Some(b) = bounds.first() {
                    layout.record(
                        &key,
                        "content",
                        &SharedString::default(),
                        false,
                        false,
                        *b,
                        w,
                    );
                }
            })
        } else {
            lane
        };
        let mut lane = lane.child(body);
        if k == "user" {
            lane = lane.child(
                self.user_actions(row, cx)
                    .opacity(0.)
                    .group_hover("chat-entry", |v| v.opacity(1.)),
            );
        }
        if row.answer.is_some() && k == "assistant" {
            let show = chat.display.menu.as_ref() == Some(&row.id);
            let bar = self.answer_actions(row, cx).when(!show, |v| {
                v.opacity(0.72).group_hover("chat-entry", |v| v.opacity(1.))
            });
            lane = lane
                .child(gpui_component::toolbar::Toolbar::new(("answer-actions", id)).content(bar));
        }
        if row.divider {
            lane = lane.pb(px(6.)).border_b_1().border_color(rgb(p.border));
        }
        if k == "user"
            && index + 1 == chat.data.rows.len()
            && (self.engaging()
                || self.session.as_ref().is_some_and(|s| {
                    s.status == tedr_protocol::SessionStatus::Working
                        && s.write_state == tedr_protocol::WriteState::Writable
                }))
            && chat.data.stale.is_none()
        {
            use gpui::AnimationExt;
            lane = lane.child(
                div()
                    .w_full()
                    .pt_3()
                    .text_size(px(13.))
                    .text_color(rgb(p.muted))
                    .child(if self.engaging() && self.session.is_none() {
                        "正在启动…"
                    } else {
                        "正在处理…"
                    })
                    .with_animation(
                        "turn-wait",
                        Animation::new(std::time::Duration::from_millis(1400)).repeat(),
                        |label, t| {
                            label.opacity(0.55 + 0.45 * (t * std::f32::consts::TAU).cos().abs())
                        },
                    ),
            );
        }
        let starts_group = index
            .checked_sub(1)
            .and_then(|i| chat.data.rows.get(i))
            .is_none_or(|prev| prev.divider || chat.data.user_side(prev) != user);
        let lane = chat_list::sheprd_bubbles::row(id, starts_group, lane);
        let lane = div()
            .w_full()
            // Reserve the folded outline rail beyond the column's 16px inset.
            .px(px(24.))
            .flex()
            .justify_center()
            .when(chat.flashing(&row.id), |v| v.bg(rgba(0xffbf0030)))
            .child(lane);
        #[cfg(feature = "automation")]
        let lane = if let Some(layout) = self.layout.clone() {
            let key = format!("column:{name}");
            lane.on_children_prepainted(move |bounds, w, _| {
                if let Some(b) = bounds.first() {
                    layout.record(
                        &key,
                        "column",
                        &SharedString::default(),
                        false,
                        false,
                        *b,
                        w,
                    );
                }
            })
        } else {
            lane
        };
        self.tagged(lane, name, "listitem", visible, row.expanded)
            .into_any_element()
    }
}
