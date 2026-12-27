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
    pub(crate) fn rich_jobs(&self) -> Option<Vec<Job>> {
        let data = &self.chat.as_ref()?.data;
        let top = data
            .feed
            .list
            .logical_scroll_top()
            .item_ix
            .min(data.rows.len().saturating_sub(1));
        let mut jobs = Vec::new();
        for row in data.rows.iter().skip(top.saturating_sub(8)).take(96) {
            if !matches!(row.kind.as_ref(), "assistant" | "user")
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
                && row.kind.as_ref() == if job.user { "user" } else { "assistant" }
            {
                chat.data.feed.list.remeasure_items(i..i + 1);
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
        let chat = self.chat.as_ref()?;
        let banner = chat.data.stale.as_ref().map(|reason| {
            let text: SharedString = format!("记录已过期：{reason}").into();
            let mut banner = div()
                .flex()
                .items_center()
                .gap_2()
                .px_4()
                .py_1()
                .text_color(rgb(self.p.warning))
                .child(
                    self.tagged(
                        div().child(text.clone()),
                        "timeline-stale".into(),
                        "status",
                        text,
                        false,
                    )
                    .min_w_0(),
                );
            if chat.active {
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
                    } else {
                        "正在读取会话…"
                    }),
            );
        }
        let feed = &mut data.feed;
        let watch = feed.follow(&data.rows, chat.reading.active() || chat.pictures.opened());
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
        let questions = data
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.first && r.kind.as_ref() == "user")
            .collect::<Vec<_>>();
        if questions.len() > 1 {
            let mut nav = div().absolute().right_4().top_4().flex().flex_col().gap_1();
            let top = feed.list.logical_scroll_top().item_ix;
            for (name, icon, prev) in [
                ("上一个问题", gpui_component::IconName::ChevronUp, true),
                ("下一个问题", gpui_component::IconName::ChevronDown, false),
            ] {
                let target = if prev {
                    questions.iter().rfind(|(i, _)| *i < top)
                } else {
                    questions.iter().find(|(i, _)| *i > top)
                };
                if let Some((_, row)) = target {
                    let question = row.body.chars().take(48).collect::<String>();
                    let key = row.key;
                    nav = nav.child(
                        Button::new(name)
                            .ghost()
                            .compact()
                            .icon(icon)
                            .tooltip(format!("{name}：{question}"))
                            .on_click(cx.listener(move |d, _, _, cx| {
                                if let Some(chat) = &d.chat
                                    && let Some(item_ix) =
                                        chat.data.rows.iter().position(|r| r.key == key)
                                {
                                    chat.data.feed.hold();
                                    chat.data.feed.list.scroll_to(ListOffset {
                                        item_ix,
                                        offset_in_item: px(0.),
                                    });
                                    cx.notify();
                                }
                            })),
                    );
                }
            }
            body = body.child(nav);
        }
        if feed.away() {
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
                        chat.data.feed.jump();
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
        Some(body.children(self.picture_overlay(cx)))
    }
    fn chat_row(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(chat) = self.chat.as_ref() else {
            return div().into_any_element();
        };
        let Some(row) = chat.data.rows.get(index) else {
            return div().into_any_element();
        };
        let p = self.p;
        let scope = chat.reading.row(
            row.key,
            chat_list::Ink {
                text: p.text,
                border: p.selected,
                surface: p.sidebar,
                accent: p.accent,
                muted: p.muted,
            },
        );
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
        let width = self.body_width(window).min(800.);
        let font = f32::from(self.state.font);
        let mut body = div()
            .flex()
            .flex_col()
            .min_w_0()
            .text_size(px(font))
            .line_height(px(font * 1.6));
        let mut visible = row.body.clone();
        let disclosure =
            matches!(k, "tool" | "result" | "diff") || (k == "thinking" && !row.nested);
        if k == "process" || (disclosure && row.first) {
            body = body.child(self.disclosure(row, cx));
            if !row.expanded || k == "process" {
                visible = row.title.clone();
            }
        }
        if !disclosure || row.expanded {
            match k {
                "process" => {}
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
                                    chat.data.process(&target);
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
                "diff" | "approval_diff" => body = body.child(self.diff_card(row, cx)),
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
                "tool" | "result" => {
                    body = body.child(
                        div()
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(8.))
                            .bg(rgb(self.block_fill()))
                            .font_family("Consolas")
                            .text_size(px(13.))
                            .line_height(px(20.))
                            .child(scope.plain(row.body.clone())),
                    )
                }
                "thinking" | "notice" => {
                    body = body
                        .text_color(rgb(p.muted))
                        .text_size(px(13.))
                        .child(scope.plain(row.body.clone()))
                }
                "image" => body = body.child(self.thumbnail(row, cx)),
                "assistant" | "user" => {
                    if let Some(doc) = self.rich.get(&row.body, k == "user") {
                        let mut number = 0;
                        body = body.child(doc.cards(Some(&scope), |_, lang, source, lines| {
                            let key = if row.first {
                                format!("{}:{number}", row.id)
                            } else {
                                format!("{}:{}:{number}", row.id, id & 0xfffff)
                            };
                            number += 1;
                            self.code_card(key, lang, source, lines, cx)
                        }));
                    } else {
                        body = body.child(scope.plain(row.body.clone()));
                    }
                }
                _ => body = body.child(scope.plain(row.body.clone())),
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
                        .bg(rgb(0xe9edf5))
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
            lane = lane.group("user-bubble").pt(px(26.)).child(message);
        } else if k == "assistant" {
            let mut message = Message::new()
                .gap_1()
                .content(MessageContent::new().w_full().child(body.w_full()));
            if row.answer.is_some() {
                lane = lane.group("answer-row");
                let show = index + 1 == chat.data.rows.len()
                    || chat.display.menu.as_ref() == Some(&row.id);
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
                .when(row.nested, |v| v.pl(px(22.)))
                .child(body);
            if row.divider {
                lane = lane.pb(px(6.)).border_b_1().border_color(rgb(p.border));
            }
        }
        if k == "user"
            && index + 1 == chat.data.rows.len()
            && self
                .state
                .current
                .as_ref()
                .is_some_and(|s| s.status == "working" && s.write_state == "writable")
        {
            lane = lane.child(
                div()
                    .w_full()
                    .pt_3()
                    .text_size(px(13.))
                    .text_color(rgb(p.muted))
                    .child("正在处理…"),
            );
        }
        let lane = div().w_full().flex().justify_center().child(lane);
        self.tagged(lane, name, "listitem", visible, row.expanded)
            .into_any_element()
    }
}
