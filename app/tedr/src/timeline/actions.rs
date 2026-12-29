use super::model::Row;
use crate::timeline::ChatView;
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

impl ChatView {
    pub(super) fn chat_action(
        &self,
        id: String,
        name: IconName,
        title: &'static str,
        size: f32,
        cx: &Context<Self>,
        action: impl Fn(&mut ChatView, &mut Window, &mut Context<ChatView>) + 'static,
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
        multiline_input::copy_text(cx, text);
        let Some(chat) = &mut self.chat else { return };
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
        let can_send = self.can_resend();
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
                        desk.request(super::view::Action::Resend(row.id.to_string()), cx);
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
            move |desk, _, cx| {
                let Some(chat) = &desk.chat else { return };
                let Some(row) = chat.data.rows.iter().find(|r| r.id == id) else {
                    return;
                };
                desk.request(
                    super::view::Action::Edit(chat.data.text(row).to_owned()),
                    cx,
                );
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
    fn allows_answer(&self, action: AnswerAction) -> bool {
        match action {
            AnswerAction::Copy => true,
            AnswerAction::Quote => self.mode == tedr_protocol::WatchMode::Interactive,
            AnswerAction::Retry => self.can_resend(),
        }
    }
    fn answer_action(
        &mut self,
        id: &str,
        action: AnswerAction,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = &mut self.chat else { return };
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
                self.request(super::view::Action::Resend(source), cx);
            }
        } else if let Some(parts) = row.answer.as_deref() {
            let text = chat.data.answer(parts);
            if matches!(action, AnswerAction::Copy) {
                self.copy_chat(format!("copy-a:{id}"), text, cx);
            } else if !text.trim().is_empty() {
                self.request(super::view::Action::Quote(text), cx);
            }
        }
        cx.notify();
    }
    pub(super) fn answer_menu(
        &self,
        row: &Row,
        cx: &Context<Self>,
    ) -> impl Fn(
        gpui_component::menu::PopupMenu,
        &mut Window,
        &mut Context<gpui_component::menu::PopupMenu>,
    ) -> gpui_component::menu::PopupMenu
    + use<> {
        let view = cx.weak_entity();
        let instance = self.chat.as_ref().map(|c| c.local_id);
        let id = row.id.clone();
        let has_prompt = row.prompt.is_some();
        move |mut menu, _, cx| {
            let Some(reader) = view.upgrade() else {
                return menu;
            };
            for (label, action) in [
                ("复制 Markdown", AnswerAction::Copy),
                ("引用回答", AnswerAction::Quote),
                ("重新生成", AnswerAction::Retry),
            ] {
                if !reader.read(cx).allows_answer(action)
                    || matches!(action, AnswerAction::Retry) && !has_prompt
                {
                    continue;
                }
                let view = view.clone();
                let id = id.clone();
                menu = menu.item(gpui_component::menu::PopupMenuItem::new(label).on_click(
                    move |_, w, cx| {
                        let _ = view.update(cx, |d, cx| {
                            if d.chat.as_ref().map(|c| c.local_id) == instance
                                && d.allows_answer(action)
                            {
                                d.answer_action(&id, action, w, cx);
                            }
                        });
                    },
                ));
            }
            menu
        }
    }
}
