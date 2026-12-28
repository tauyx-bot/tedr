// Adapted from sheprd-gpui chat/view.rs, view/entries.rs and view/entries/questions.rs.
use crate::Desk;
use crate::rich::Job;
use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{
    bubble::{Bubble, BubbleContent, BubbleVariant},
    message::{Message, MessageAlignment, MessageContent, MessageFooter},
};

impl Desk {
    pub(crate) fn rich_jobs(&mut self) -> Option<Vec<Job>> {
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
                || !row.body.contains([
                    '#', '*', '_', '`', '|', '~', '$', '\\', '[', '>', '\n', '-', '+', '.', ')',
                ])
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
        (!jobs.is_empty()).then_some(jobs)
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
                chat.data.feed.list.remeasure_items(i..i + 1);
                if !chat.reading.active() && !chat.pictures.opened() {
                    chat.data.feed.settle_history();
                }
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
            && !c.loading_history
            && c.live.is_none()
            && c.data.has_more
            && c.data.feed.list.logical_scroll_top().item_ix < 12
            // A folded page may fit entirely, so scrolling cannot release tail follow.
            && (!c.data.feed.following()
                || (c.data.feed.list.viewport_bounds().size.height > px(0.)
                    && c.data.feed.list.max_offset_for_scrollbar().y <= px(0.)))
        {
            c.loading_history = super::Timeline::history(c.subscription);
        }
        let chat = self.chat.as_ref()?;
        let banner = chat.data.stale.map(|reason| {
            use tedr_protocol::timeline::HistoryIssue::*;
            let text: SharedString = match reason {
                AuthRequired => "Agent 需要登录，请完成身份验证",
                NoAgentSession => "无法确认 Agent 会话 ID，未读取其他会话的记录",
                RecordNotFound => "未找到原始聊天记录",
                MachineChanged | AssociationChanged => "会话关联已变化",
                UnknownSession => "当前会话不可用",
                Offline => "机器离线",
                RecordReplaced => "记录文件已更换",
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
            if chat.active && reason == RecordNotFound {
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
        let chat = self.chat.as_mut()?;
        if chat.reading.tick_text_drag(&chat.data.feed.list) {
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
        body = body.children(banner);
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
        let more = data.has_more && chat.live.is_none();
        let watch = feed.follow(
            &data.rows,
            chat.reading.active() || chat.pictures.opened(),
            more,
        );
        if more {
            body = body.on_scroll(cx.listener(|desk, event, _, cx| {
                if let Some(chat) = &desk.chat
                    && chat.data.feed.list.max_offset_for_scrollbar().y <= px(0.)
                {
                    chat.data.feed.defer_wheel(event);
                    cx.notify();
                }
            }));
        }
        let entries = list(
            feed.list.clone(),
            cx.processor(|desk, index: usize, window, cx| desk.chat_row(index, window, cx)),
        )
        .pb(feed.runway())
        .flex_1()
        .min_h_0();
        body = body
            .child(entries)
            .child(watch)
            .vertical_scrollbar(&feed.list);
        if feed.away() || chat.live.is_some() {
            let label = if feed.waiting() {
                "新消息"
            } else {
                "回到底部"
            };
            let jump = Button::new("timeline-bottom")
                .compact()
                .label(label)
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
                .bottom_3()
                .right_4(),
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
                    text: p.text,
                    border: p.selected,
                    surface: p.sidebar,
                    accent: p.accent,
                    muted: p.muted,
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
        let width = self.body_width(window);
        let font = f32::from(self.state.font);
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
        if matches!(k, "process" | "tools") || (disclosure && row.first) {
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
                    let close =
                        Button::new(("close-process", id))
                            .ghost()
                            .compact()
                            .icon(gpui_component::IconName::ChevronUp)
                            .label("收起过程")
                            .on_click(cx.listener(move |desk, _, _, cx| {
                                if let Some(chat) = &mut desk.chat {
                                    chat.data.feed.hold();
                                    chat.toggle_detail(&target, true);
                                    chat.sync_reading(&desk.rich);
                                    if let Some(item_ix) = chat.data.rows.iter().position(|r| {
                                        r.kind.as_ref() == "process" && r.id == target
                                    }) {
                                        chat.data.feed.list.scroll_to(ListOffset {
                                            item_ix,
                                            offset_in_item: px(0.),
                                        });
                                    }
                                    cx.notify();
                                }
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
                    if let Some(doc) = self.rich.get(&row.body, k == "user") {
                        let mut number = 0;
                        let cards = doc.cards(Some(&scope), |_, lang, source, lines| {
                            let key = if row.first {
                                format!("{}:{number}", row.id)
                            } else {
                                format!("{}:{}:{number}", row.id, id & 0xfffff)
                            };
                            number += 1;
                            self.code_card(key, lang, source, lines, cx)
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
        let mut lane = div()
            .id(("chat-entry", id))
            .relative()
            .flex()
            .flex_col()
            .min_w_0()
            .w(px(width))
            .max_w_full();
        if k == "user" {
            let bubble = Bubble::new()
                .alignment(MessageAlignment::End)
                .with_variant(BubbleVariant::Muted)
                .content(
                    BubbleContent::new()
                        .max_w(px(width * 0.702))
                        .bg(rgb(tedr_theme::BUBBLE))
                        .child(body),
                );
            let message = Message::new()
                .alignment(MessageAlignment::End)
                .gap_0()
                .content(MessageContent::new().bubble(bubble))
                .footer(
                    MessageFooter::new().content_inset(false).child(
                        self.user_actions(row, cx)
                            .opacity(0.)
                            .group_hover("user-bubble", |v| v.opacity(1.)),
                    ),
                );
            let previous = index.checked_sub(1).and_then(|i| chat.data.rows.get(i));
            let spacing = match previous {
                Some(prev) if prev.kind.as_ref() == "user" => 7.,
                Some(prev) if matches!(prev.kind.as_ref(), "image" | "attachment") => 7.,
                Some(prev) if prev.answer.is_some() => 0., // The answer footer supplies the gap.
                _ => 24.,
            };
            lane = lane.group("user-bubble").pt(px(spacing)).child(message);
        } else if k == "assistant" {
            let mut message = Message::new()
                .gap_1()
                .content(MessageContent::new().w_full().child(body.w_full()));
            if row.answer.is_some() {
                lane = lane.group("answer-row");
                let show = chat.display.menu.as_ref() == Some(&row.id);
                let bar = self.answer_actions(row, cx).when(!show, |v| {
                    v.opacity(0.).group_hover("answer-row", |v| v.opacity(1.))
                });
                message = message.footer(MessageFooter::new().content_inset(false).child(
                    gpui_component::toolbar::Toolbar::new(("answer-actions", id)).content(bar),
                ));
            }
            lane = lane
                .pt(px(if row.first { 14. } else { 10. }))
                .child(message);
        } else {
            let above = if row.nested {
                2.
            } else if !row.first {
                0.
            } else if k == "process" {
                12.
            } else {
                16.
            };
            lane = lane
                .pt(px(above))
                .when(row.nested && k != "tools", |v| v.pl(px(18.)))
                .child(body);
            if row.divider {
                lane = lane.pb(px(6.)).border_b_1().border_color(rgb(p.border));
            }
        }
        if k == "user"
            && index + 1 == chat.data.rows.len()
            && (self.engaging()
                || self.state.current.as_ref().is_some_and(|s| {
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
                    .child(if self.engaging() && self.is_home() {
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
        let lane = div()
            .w_full()
            .flex()
            .justify_center()
            .when(chat.flashing(&row.id), |v| v.bg(rgba(0xffbf0030)))
            .child(lane);
        self.tagged(lane, name, "listitem", visible, row.expanded)
            .into_any_element()
    }
}
