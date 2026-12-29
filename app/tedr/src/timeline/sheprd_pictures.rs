// Modified for tedr from chat/visual.rs and chat/view/viewer.rs: inline raster data only.
use super::{
    Chat,
    model::{Row, Transcript},
};
use crate::timeline::ChatView;
use base64::{Engine, engine::general_purpose::STANDARD};
use chat_list::{
    EntryId,
    picture::{Picture, ViewerAction},
};
use gpui::*;
use gpui_component::{
    IconName,
    button::{Button, ButtonVariants},
};
use hashlink::LinkedHashMap;

type Key = (EntryId, u64);
fn key(r: &Row) -> Key {
    (r.key, r.revision)
}
fn is_picture(r: &Row) -> bool {
    r.first && r.kind.as_ref() == "image"
}
fn decode(url: &str, preview: bool) -> Option<Picture> {
    if url.len() > 4 * 1024 * 1024 {
        return None;
    }
    let (mime, payload) = tedr_protocol::inline_image::parts(url)?;
    let bytes = STANDARD.decode(payload).ok()?;
    if preview {
        Picture::preview(mime, &bytes)
    } else {
        Picture::decode(mime, &bytes)
    }
}

#[derive(Default)]
pub(super) struct Pictures {
    // Decoded images have a separate budget from the encoded transcript.
    ready: LinkedHashMap<Key, Option<Picture>>,
    loading: Option<Task<()>>,
    viewer: Option<Key>,
    return_focus: Option<FocusHandle>,
    preview: Option<Option<Picture>>,
}
#[core::prelude::v1::test]
fn thumbnail_failures_are_revision_scoped_and_replacement_refreshes_order() {
    let app = TestAppContext::single();
    app.update(|cx| {
        let mut pictures = Pictures::default();
        let key = |id| (EntryId(id), 1);
        for id in 0..64 {
            assert_eq!(pictures.store(key(id), None, cx), None);
        }
        assert!(matches!(pictures.get(key(0)), Some(None)));
        assert!(pictures.get((EntryId(0), 2)).is_none());
        assert_eq!(pictures.store(key(0), None, cx), None);
        assert_eq!(pictures.store(key(64), None, cx), Some(key(1)));
        assert!(pictures.get(key(1)).is_none());
        assert_eq!(pictures.ready.len(), 64);
    });
}

#[core::prelude::v1::test]
fn changing_preview_retires_only_the_previous_target() {
    let app = TestAppContext::single();
    app.update(|cx| {
        let mut pictures = Pictures::default();
        let first = (EntryId(1), 1);
        let second = (EntryId(1), 2);
        pictures.store((EntryId(2), 1), None, cx);
        pictures.set_viewer(Some(first), cx);
        pictures.loading = Some(cx.spawn(async |_| std::future::pending::<()>().await));
        pictures.set_viewer(Some(first), cx);
        assert!(pictures.loading.is_some());
        pictures.set_viewer(Some(second), cx);
        assert!(pictures.loading.is_none());
        pictures.preview = Some(None);
        pictures.set_viewer(None, cx);
        assert!(!pictures.opened());
        assert!(pictures.preview.is_none());
        assert!(pictures.get((EntryId(2), 1)).is_some());
    });
}

impl Pictures {
    fn store(&mut self, k: Key, result: Option<Picture>, cx: &mut App) -> Option<Key> {
        if let Some(Some(old)) = self.ready.insert(k, result) {
            old.release(cx);
        }
        // 64 thumbnails at 312 x 200 RGBA are bounded to 16 MiB.
        if self.ready.len() <= 64 {
            return None;
        }
        let (old, pic) = self.ready.pop_front()?;
        if let Some(pic) = pic {
            pic.release(cx);
        }
        Some(old)
    }
    pub fn opened(&self) -> bool {
        self.viewer.is_some()
    }
    fn set_viewer(&mut self, target: Option<Key>, cx: &mut App) {
        if self.viewer == target {
            return;
        }
        self.loading = None;
        if let Some(Some(pic)) = self.preview.take() {
            pic.release(cx);
        }
        self.viewer = target;
    }
    fn close(&mut self, w: &mut Window, cx: &mut App) {
        self.set_viewer(None, cx);
        if let Some(focus) = self.return_focus.take() {
            w.focus(&focus, cx);
        }
    }
    pub fn bytes(&self) -> usize {
        self.ready
            .iter()
            .filter_map(|(_, p)| p.as_ref())
            .map(Picture::bytes)
            .sum()
    }
    pub fn suspend(&mut self, cx: &mut App) {
        self.loading = None;
        self.return_focus = None;
        self.set_viewer(None, cx);
    }
    pub fn release(mut self, cx: &mut App) {
        self.suspend(cx);
        for (_, pic) in self.ready {
            if let Some(p) = pic {
                p.release(cx);
            }
        }
    }
    pub fn retain(&mut self, data: &Transcript, cx: &mut App) {
        let valid = |k: Key| data.rows.iter().any(|r| key(r) == k && is_picture(r));
        if self.viewer.is_some_and(|k| !valid(k)) {
            self.suspend(cx);
        }
        self.ready.retain(|k, pic| {
            if valid(*k) {
                return true;
            }
            if let Some(p) = pic.take() {
                p.release(cx);
            }
            false
        });
    }
    fn get(&self, k: Key) -> Option<&Option<Picture>> {
        self.ready.get(&k)
    }
    fn neighbor(&self, data: &Transcript, forward: bool) -> Option<Key> {
        let current = self.viewer?;
        let index = data.rows.iter().position(|r| key(r) == current)?;
        let valid = |r: &&Row| is_picture(r) && !matches!(self.get(key(r)), Some(None));
        if forward {
            data.rows[index + 1..].iter().find(valid).map(key)
        } else {
            data.rows[..index].iter().rev().find(valid).map(key)
        }
    }
    pub(super) fn apply(
        &mut self,
        action: ViewerAction,
        data: &Transcript,
        w: &mut Window,
        cx: &mut App,
    ) {
        match action {
            ViewerAction::Close => self.close(w, cx),
            ViewerAction::Step(forward) => {
                if let Some(next) = self.neighbor(data, forward) {
                    self.set_viewer(Some(next), cx);
                }
            }
        }
    }
}
impl Chat {
    pub(super) fn load_picture(&mut self, cx: &mut Context<ChatView>) {
        let viewer = self.pictures.viewer;
        if self.pictures.loading.is_some() {
            return;
        }
        let data = &self.data;
        let top = data
            .feed
            .list
            .logical_scroll_top()
            .item_ix
            .saturating_sub(2);
        let target = if let Some(k) = viewer {
            if self.pictures.preview.is_some() {
                return;
            }
            data.rows.iter().find(|r| key(r) == k)
        } else {
            data.rows
                .iter()
                .skip(top)
                .take(48)
                .find(|r| is_picture(r) && self.pictures.get(key(r)).is_none())
        };
        let Some(row) = target else { return };
        let k = key(row);
        let session = self.key.clone();
        let local = self.local_id;
        let source = data
            .source(row)
            .filter(|s| s.len() <= 4 * 1024 * 1024)
            .map(str::to_owned);
        self.pictures.loading = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    source.as_deref().and_then(|s| decode(s, viewer.is_some()))
                })
                .await;
            let _ = this.update(cx, |desk, cx| {
                let Some(chat) = desk
                    .chat
                    .as_mut()
                    .filter(|c| c.local_id == local && c.key == session)
                else {
                    return;
                };
                chat.pictures.loading = None;
                if viewer.is_some() {
                    if chat.pictures.viewer == viewer {
                        chat.pictures.preview = Some(result);
                    }
                    cx.notify();
                    return;
                }
                let data = &chat.data;
                let Some(index) = data.rows.iter().position(|r| is_picture(r) && key(r) == k)
                else {
                    cx.notify();
                    return;
                };
                if let Some(old) = chat.pictures.store(k, result, cx)
                    && let Some(i) = data.rows.iter().position(|r| key(r) == old)
                {
                    chat_list::glide::splice_in_place(&data.feed.list, i..i + 1, 1);
                }
                chat_list::glide::splice_in_place(&data.feed.list, index..index + 1, 1);
                cx.notify();
            });
        }));
    }
}
impl ChatView {
    #[cfg(test)]
    pub(crate) fn fixture_png(&mut self, valid: bool, cx: &mut Context<Self>) {
        use tedr_protocol::timeline::{Batch, Entry};
        let url = if valid {
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
        } else {
            "data:image/png;base64,AA=="
        };
        let chat = self.chat.as_mut().unwrap();
        chat.data.apply(Batch {
            reset: true,
            stale: false,
            has_more: Some(false),
            own_turn: None,
            reason: None,
            prepend: false,
            entries: vec![Entry {
                id: "photo".into(),
                kind: "image".into(),
                image: Some(url.into()),
                ..Default::default()
            }],
        });
        chat.pictures.retain(&chat.data, cx);
        chat.load_picture(cx);
        assert!(chat.pictures.loading.is_some());
    }
    #[cfg(test)]
    pub(crate) fn fixture_preview(&mut self, cx: &mut Context<Self>) {
        let chat = self.chat.as_mut().unwrap();
        chat.pictures.set_viewer(Some(key(&chat.data.rows[0])), cx);
        chat.load_picture(cx);
    }
    #[cfg(test)]
    pub(crate) fn decoded_bytes(&self) -> (usize, usize) {
        let pics = &self.chat.as_ref().unwrap().pictures;
        assert!(pics.loading.is_none());
        (
            pics.bytes(),
            pics.preview
                .as_ref()
                .and_then(|p| p.as_ref())
                .map_or(0, Picture::bytes),
        )
    }
    pub(crate) fn preview_open(&self) -> bool {
        self.chat.as_ref().is_some_and(|c| c.pictures.opened())
    }
    fn open_thumbnail(&mut self, target: Key, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(chat) = &mut self.chat
            && matches!(chat.pictures.get(target), Some(Some(_)))
        {
            chat.pictures.set_viewer(Some(target), cx);
            chat.pictures.return_focus = w.focused(cx);
            chat.reading.release();
            w.focus(&chat.focus, cx);
            cx.notify();
        }
    }
    #[cfg(test)]
    pub(crate) fn open_fixture_thumbnail(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_thumbnail(key(&self.chat.as_ref().unwrap().data.rows[0]), w, cx);
    }
    pub(super) fn thumbnail(&self, row: &Row, cx: &mut Context<Self>) -> Div {
        let target = key(row);
        let holder = div()
            .flex()
            .items_start()
            .min_h(px(32.))
            .text_color(rgb(self.p.muted));
        match self.chat.as_ref().and_then(|c| c.pictures.get(target)) {
            Some(Some(pic)) => holder.child(
                self.tagged(
                    div()
                        .id(("chat-picture", target.0.0))
                        .rounded(px(8.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(rgb(self.p.border))
                        .cursor_pointer()
                        .child(pic.thumbnail())
                        .on_click(cx.listener(move |desk, _, w, cx| {
                            desk.open_thumbnail(target, w, cx);
                        })),
                    format!("image:{}", row.id),
                    "image",
                    row.title.clone(),
                    false,
                ),
            ),
            Some(None) => holder.child("图片不可用"),
            None => holder.child("正在读取图片…"),
        }
    }
    pub(super) fn picture_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let chat = self.chat.as_ref()?;
        chat.pictures.viewer?;
        let mut toolbar = div().bg(rgb(self.p.sidebar)).rounded_md();
        for (id, label, icon, action) in [
            (
                "image-previous",
                "上一张",
                IconName::ChevronLeft,
                ViewerAction::Step(false),
            ),
            (
                "image-next",
                "下一张",
                IconName::ChevronRight,
                ViewerAction::Step(true),
            ),
            (
                "image-close",
                "关闭预览",
                IconName::Close,
                ViewerAction::Close,
            ),
        ] {
            if let ViewerAction::Step(forward) = action
                && chat.pictures.neighbor(&chat.data, forward).is_none()
            {
                continue;
            }
            let button = Button::new(id)
                .ghost()
                .icon(icon)
                .tooltip(label)
                .on_click(cx.listener(move |desk, _, w, cx| {
                    if let Some(chat) = &mut desk.chat {
                        chat.pictures.apply(action, &chat.data, w, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }));
            toolbar = toolbar.child(self.tagged(button, id.into(), "button", label.into(), false));
        }
        let bounds = chat.data.feed.list.viewport_bounds();
        let overlay = match chat.pictures.preview.as_ref() {
            Some(Some(pic)) => pic.overlay(bounds, self.p.canvas, toolbar),
            state => div()
                .id("chat-viewer")
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgb(self.p.canvas))
                .flex()
                .flex_col()
                .justify_center()
                .items_center()
                .child(if state.is_none() {
                    "正在读取图片…"
                } else {
                    "图片不可用"
                })
                .child(toolbar),
        }
        .on_click(cx.listener(|desk, _, w, cx| {
            if let Some(chat) = &mut desk.chat {
                chat.pictures.close(w, cx);
                cx.stop_propagation();
                cx.notify();
            }
        }));
        Some(
            self.tagged(
                overlay,
                "image-viewer".into(),
                "dialog",
                "图片预览".into(),
                false,
            )
            .absolute()
            .inset_0()
            .into_any_element(),
        )
    }
}
