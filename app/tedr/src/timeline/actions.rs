use super::model::Row;
use crate::Desk;
use gpui::{prelude::*, *};
use gpui_kit::{assets::IconName, component::tooltip::Tooltip};
use std::time::Duration;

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
        let button = div()
            .id(SharedString::from(id.clone()))
            .size(px(size))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .text_color(rgb(if copied { p.online } else { p.muted }))
            .hover(move |v| v.bg(rgb(p.hover)).text_color(rgb(p.text)))
            .tooltip(move |w, cx| Tooltip::new(if copied { "已复制" } else { title }).build(w, cx))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |desk, _, w, cx| {
                cx.stop_propagation();
                action(desk, w, cx)
            }))
            .child(
                icon(if copied { IconName::Check } else { name }, 15.).text_color(rgb(if copied {
                    p.online
                } else {
                    p.muted
                })),
            );
        self.tagged(button, id, "button", title.into(), false)
    }
    pub(super) fn copy_chat(&mut self, id: String, text: String, cx: &mut Context<Self>) {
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
        let id = row.id.clone();
        let edit = self.chat_action(
            format!("edit-u:{id}"),
            IconName::Pencil,
            "放回输入框编辑",
            22.,
            cx,
            move |desk, w, cx| {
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
            .child(edit)
            .child(copy)
    }
    fn answer_action(&mut self, id: &str, retry: bool, cx: &mut Context<Self>) {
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
        if retry {
            if let Some(prompt) = row.prompt {
                let text = chat.data.prompt(prompt);
                self.resend(text, cx);
            }
        } else if let Some(range) = row.answer {
            let text = chat.data.answer(range);
            self.copy_chat(format!("copy-a:{id}"), text, cx);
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
                move |d, _, cx| d.answer_action(&id, false, cx),
            ));
        let retry = row.prompt.is_some()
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
                move |d, _, cx| d.answer_action(&id, true, cx),
            ));
        }
        let id = row.id.clone();
        let open = self.chat.as_ref().and_then(|c| c.display.menu.as_ref()) == Some(&id);
        bar = bar
            .child(self.chat_action(
                format!("more:{id}"),
                IconName::Ellipsis,
                "更多",
                28.,
                cx,
                move |d, _, cx| {
                    if let Some(c) = &mut d.chat {
                        c.display.menu = (!open).then(|| id.clone());
                        cx.notify();
                    }
                },
            ))
            .child(
                div()
                    .pl(px(6.))
                    .text_color(rgb(self.p.muted))
                    .text_size(px(12.))
                    .child(row.time.clone()),
            );
        if open {
            let p = self.p;
            let mut menu = div()
                .id("answer-menu")
                .occlude()
                .w(px(175.))
                .rounded(px(8.))
                .shadow_md()
                .p_1()
                .border_1()
                .border_color(rgb(p.border))
                .bg(rgb(p.canvas))
                .text_size(px(13.))
                .on_mouse_down_out(cx.listener(|d, _, _, cx| {
                    if let Some(c) = &mut d.chat {
                        c.display.menu = None;
                        cx.notify();
                    }
                }));
            for (key, title, again) in [("retry", "重新生成", true), ("md", "复制 Markdown", false)]
            {
                if again && !retry {
                    continue;
                }
                let id = row.id.clone();
                let item = div()
                    .id(key)
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .rounded_md()
                    .hover(move |v| v.bg(rgb(p.hover)))
                    .child(title)
                    .on_click(cx.listener(move |d, _, _, cx| d.answer_action(&id, again, cx)));
                menu = menu.child(self.tagged(
                    item,
                    format!("{key}:{}", row.id),
                    "menuitem",
                    title.into(),
                    false,
                ));
            }
            bar = bar.child(
                deferred(
                    div()
                        .absolute()
                        .bottom(px(29.))
                        .left(px(if retry { 68. } else { 34. }))
                        .child(menu),
                )
                .with_priority(2),
            );
        }
        bar
    }
}
