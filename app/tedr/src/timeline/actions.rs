use super::model::Row;
use crate::Desk;
use gpui::{prelude::*, *};
use gpui_component::button::{Button, ButtonVariants};
use gpui_kit_assets::IconName;
use std::time::Duration;

#[derive(Clone, Copy)]
enum AnswerAction {
    Retry,
    Copy,
    Quote,
}

pub(super) fn icon(name: IconName, size: f32) -> Svg {
    svg()
        .path(name.path())
        .size(px(size))
        .flex_none()
        .text_color(rgb(0x667085))
}

impl Desk {
    pub(super) fn chat_action(
        &self,
        id: String,
        name: IconName,
        title: &'static str,
        size: f32,
        cx: &Context<Self>,
        action: impl Fn(&mut Desk, &mut Window, &mut Context<Desk>) + 'static,
    ) -> Div {
        let p = self.p;
        let copied = self.chat.as_ref().and_then(|c| c.display.copied.as_ref()) == Some(&id);
        let button = Button::new(SharedString::from(id.clone()))
            .ghost()
            .compact()
            .size(px(size))
            .icon(
                gpui_component::Icon::new(if copied { IconName::Check } else { name })
                    .size(px(15.))
                    .text_color(rgb(if copied { p.online } else { p.muted })),
            )
            .tooltip(if copied { "已复制" } else { title })
            .on_click(cx.listener(move |desk, _, w, cx| {
                cx.stop_propagation();
                action(desk, w, cx)
            }));
        self.tagged(button, id, "button", title.into(), false)
    }
    pub(crate) fn copy_chat(&mut self, id: String, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let Some(chat) = &mut self.chat else { return };
        chat.display.menu = None;
        chat.display.copied = Some(id.clone());
        let session = chat.key.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1400))
                .await;
            let _ = this.update(cx, |desk, cx| {
                if let Some(chat) = &mut desk.chat
                    && chat.key == session
                    && chat.display.copied.as_ref() == Some(&id)
                {
                    chat.display.copied = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(super) fn user_actions(&self, row: &Row, cx: &Context<Self>) -> Div {
        let can_send = self.can_chat()
            && self.state.current.as_ref().is_some_and(|s| {
                s.write_state == tedr_protocol::WriteState::Writable
                    && s.capabilities.iter().any(|cap| cap == "send")
            });
        let retry = can_send.then(|| {
            let id = row.id.clone();
            self.chat_action(
                format!("resend-u:{id}"),
                IconName::RotateCcw,
                "重新发送",
                22.,
                cx,
                move |desk, _, cx| {
                    if let Some(chat) = &desk.chat
                        && let Some(row) = chat.data.rows.iter().find(|r| r.id == id)
                    {
                        desk.resend(row.id.to_string(), cx);
                    }
                },
            )
        });
        let id = row.id.clone();
        let edit = self.chat_action(
            format!("edit-u:{id}"),
            IconName::Pencil,
            "放回输入框编辑",
            22.,
            cx,
            move |desk, w, cx| {
                if desk
                    .state
                    .current
                    .as_ref()
                    .is_none_or(|s| s.write_state != tedr_protocol::WriteState::Writable)
                {
                    return;
                }
                let Some(field) = &desk.input else { return };
                if field.read(cx).is_composing() {
                    return;
                }
                let Some(chat) = &desk.chat else { return };
                let Some(row) = chat.data.rows.iter().find(|r| r.id == id) else {
                    return;
                };
                let mut text = chat.data.text(row).to_owned();
                let end = text.len();
                let draft = field.read(cx).text();
                if !draft.is_empty() && draft != text {
                    text.push('\n');
                    text.push_str(draft);
                }
                field.update(cx, |input, cx| input.rewrite(&text, end..end, cx));
                w.focus(&field.read(cx).focus.clone(), cx);
            },
        );
        let id = row.id.clone();
        let copy = self.chat_action(
            format!("copy-u:{id}"),
            IconName::Copy,
            "复制提问",
            22.,
            cx,
            move |desk, _, cx| {
                if let Some(chat) = &desk.chat
                    && let Some(row) = chat.data.rows.iter().find(|r| r.id == id)
                {
                    desk.copy_chat(format!("copy-u:{id}"), chat.data.text(row).to_owned(), cx);
                }
            },
        );
        div()
            .absolute()
            .top(px(4.))
            .right_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .h(px(22.))
            .bg(rgb(self.p.canvas))
            .text_color(rgb(self.p.muted))
            .text_size(px(12.))
            .child(row.time.clone())
            .children(can_send.then_some(edit))
            .children(retry)
            .child(copy)
    }
    fn answer_action(
        &mut self,
        id: &str,
        action: AnswerAction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = &mut self.chat else { return };
        chat.display.menu = None;
        let Some(row) = chat
            .data
            .rows
            .iter()
            .find(|r| r.id.as_ref() == id && r.answer.is_some())
        else {
            return;
        };
        if matches!(action, AnswerAction::Retry) {
            if let Some(prompt) = row.prompt {
                let source = chat.data.prompt_id(prompt);
                self.resend(source, cx);
            }
        } else if let Some(parts) = row.answer.as_deref() {
            let text = chat.data.answer(parts);
            if matches!(action, AnswerAction::Copy) {
                self.copy_chat(format!("copy-a:{id}"), text, cx);
            } else if !text.trim().is_empty()
                && let Some(field) = &self.input
                && !field.read(cx).is_composing()
            {
                let draft = tedr_protocol::timeline::append_quote(field.read(cx).text(), &text);
                let end = draft.len();
                field.update(cx, |input, cx| input.rewrite(&draft, end..end, cx));
                w.focus(&field.read(cx).focus.clone(), cx);
            }
        }
        cx.notify();
    }
    pub(super) fn answer_actions(&self, row: &Row, cx: &Context<Self>) -> Div {
        let id = row.id.clone();
        let mut bar = div()
            .relative()
            .flex()
            .items_center()
            .h(px(28.))
            .gap(px(6.))
            .child(self.chat_action(
                format!("copy-a:{id}"),
                IconName::Copy,
                "复制回答",
                28.,
                cx,
                move |d, w, cx| d.answer_action(&id, AnswerAction::Copy, w, cx),
            ));
        let retry = self.can_chat()
            && row.prompt.is_some()
            && self
                .state
                .current
                .as_ref()
                .is_some_and(|s| s.capabilities.iter().any(|v| v == "send"));
        if retry {
            let id = row.id.clone();
            bar = bar.child(self.chat_action(
                format!("retry-answer:{id}"),
                IconName::RotateCcw,
                "重新生成",
                28.,
                cx,
                move |d, w, cx| d.answer_action(&id, AnswerAction::Retry, w, cx),
            ));
        }
        let id = row.id.clone();
        let open = self.chat.as_ref().and_then(|c| c.display.menu.as_ref()) == Some(&id);
        let name = format!("more:{id}");
        let mut menu = div().flex().flex_col().w(px(175.));
        for (key, title, action) in [
            ("retry", "重新生成", AnswerAction::Retry),
            ("md", "复制 Markdown", AnswerAction::Copy),
            ("quote", "引用回答", AnswerAction::Quote),
        ] {
            if matches!(action, AnswerAction::Retry) && !retry
                || matches!(action, AnswerAction::Quote) && self.input.is_none()
            {
                continue;
            }
            let item_id = id.clone();
            let item = gpui_component::list::ListItem::new(key)
                .child(title)
                .on_click(cx.listener(move |d, _, w, cx| d.answer_action(&item_id, action, w, cx)));
            menu = menu.child(self.tagged(
                item,
                format!("{key}:{id}"),
                "menuitem",
                title.into(),
                false,
            ));
        }
        let pop = gpui_component::popover::Popover::new(SharedString::from(name.clone()))
            .trigger(
                Button::new("answer-more")
                    .ghost()
                    .compact()
                    .icon(IconName::Ellipsis)
                    .tooltip("更多"),
            )
            .open(open)
            .on_open_change(cx.listener(move |d, next: &bool, _, cx| {
                if let Some(c) = &mut d.chat {
                    if *next {
                        c.display.menu = Some(id.clone());
                    } else if c.display.menu.as_ref() == Some(&id) {
                        c.display.menu = None;
                    }
                    cx.notify();
                }
            }))
            .child(menu);
        bar.child(self.tagged(pop, name, "button", "更多".into(), open))
            .child(
                div()
                    .pl_1()
                    .text_color(rgb(self.p.muted))
                    .text_size(px(12.))
                    .child(row.time.clone()),
            )
    }
}
