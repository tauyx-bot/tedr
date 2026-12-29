// Each ChatView owns its selection; prepared documents are workspace-wide.
use super::Chat;
use crate::{rich::Cache, timeline::ChatView};
use gpui::*;

impl Chat {
    pub(crate) fn sync_reading(&mut self, rich: &Cache) {
        self.sync_from(rich, 0);
    }
    pub(super) fn sync_from(&mut self, rich: &Cache, first: usize) {
        let rich = rich.docs.borrow();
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
                let document = if !hidden
                    && matches!(
                        kind,
                        "user" | "assistant" | "plan" | "compaction" | "thinking"
                    ) {
                    rich.get(&r.body, kind == "user")
                } else {
                    None
                };
                (r.key, r.revision, text, document, !r.first)
            }),
        );
    }
}

impl ChatView {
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
        if let Some(chat) = &mut self.chat
            && chat.reading.move_text(e)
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
            && chat.reading.release()
        {
            cx.notify();
        }
    }
    pub(super) fn chat_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else { return };
        if chat.pictures.opened() {
            let Some(action) = chat_list::picture::ViewerAction::from_key(&e.keystroke) else {
                return;
            };
            chat.pictures.apply(action, &chat.data, w, cx);
        } else if !chat.focus.is_focused(w)
            || !chat.reading.reader_key(
                &e.keystroke,
                &chat.data.feed.list,
                &chat.data.feed.glide,
                |text| multiline_input::copy_text(cx, text),
            )
        {
            return;
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
}
