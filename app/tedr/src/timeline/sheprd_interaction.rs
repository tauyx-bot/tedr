// Modified for tedr: route sheprd's chat selection through the one active Desk pane.
use super::Chat;
use crate::{Desk, rich::Cache};
use gpui::*;

impl Chat {
    pub(crate) fn sync_reading(&mut self, rich: &Cache) {
        self.sync_from(rich, 0);
    }
    pub(super) fn sync_from(&mut self, rich: &Cache, first: usize) {
        self.reading.sync(
            first,
            self.data.rows[first..].iter().map(|r| {
                let kind = r.kind.as_ref();
                let hidden = r.collapsed();
                let text = if hidden || kind == "image" {
                    ""
                } else {
                    r.body.as_ref()
                };
                let document =
                    if !hidden && matches!(kind, "user" | "assistant" | "plan" | "compaction") {
                        rich.get(&r.body, kind == "user")
                    } else {
                        None
                    };
                (r.key, r.revision, text, document, !r.first)
            }),
        );
    }
}

impl Desk {
    pub(super) fn press_text(
        &mut self,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = &mut self.chat else { return };
        if chat.pictures.opened() {
            return;
        }
        let was_active = chat.reading.active();
        if chat.reading.press(e) {
            w.focus(&chat.focus, cx);
            cx.stop_propagation();
            cx.notify();
        } else if was_active {
            cx.notify();
        }
    }
    pub(super) fn drag_text(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.pressed_button == Some(MouseButton::Left)
            && let Some(chat) = &mut self.chat
            && chat.reading.drag(e.position)
        {
            cx.notify();
        }
    }
    pub(super) fn release_text(
        &mut self,
        _: &MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(chat) = &mut self.chat
            && chat.reading.active()
        {
            chat.reading.release();
            cx.notify();
        }
    }
    pub(super) fn chat_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else { return };
        let mods = e.keystroke.modifiers;
        let edit = (mods.control || mods.platform) && !mods.alt;
        if chat.pictures.opened() {
            match e.keystroke.key.as_str() {
                "escape" => chat.pictures.close(),
                "left" => chat.pictures.step(&chat.data, false),
                "right" => chat.pictures.step(&chat.data, true),
                _ => return,
            }
        } else {
            match e.keystroke.key.as_str() {
                "c" if edit => {
                    if let Some(text) = chat.reading.text() {
                        #[cfg(feature = "automation")]
                        crate::automation::COPIED.set(Some(text));
                        #[cfg(not(feature = "automation"))]
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                }
                "a" if edit => chat.reading.select_all(),
                "escape" => chat.reading.clear(),
                _ => return,
            }
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
}
