// Modified for tedr from chat/visual.rs and chat/view/viewer.rs: inline raster data only.
use super::{
    Chat,
    model::{Row, Transcript},
};
use crate::Desk;
use base64::{Engine, engine::general_purpose::STANDARD};
use chat_list::{EntryId, picture::Picture};
use gpui::*;
use gpui_component::{
    IconName,
    button::{Button, ButtonVariants},
};
use std::collections::VecDeque;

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
    let (mime, payload) = url.strip_prefix("data:")?.split_once(";base64,")?;
    if !matches!(
        mime,
        "image/png" | "image/gif" | "image/jpeg" | "image/webp"
    ) {
        return None;
    }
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
    ready: VecDeque<(Key, Option<Picture>)>,
    loading: Option<Task<()>>,
    viewer: Option<Key>,
    preview: Option<(Key, Option<Picture>)>,
}
impl Pictures {
    pub fn opened(&self) -> bool {
        self.viewer.is_some()
    }
    pub fn close(&mut self) {
        self.viewer = None;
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
        self.viewer = None;
        if let Some((_, Some(pic))) = self.preview.take() {
            pic.release(cx);
        }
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
        self.viewer = self.viewer.filter(|k| valid(*k));
        self.ready.retain_mut(|(k, pic)| {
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
        self.ready.iter().find(|(id, _)| *id == k).map(|(_, p)| p)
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
    pub fn step(&mut self, data: &Transcript, forward: bool) {
        if let Some(next) = self.neighbor(data, forward) {
            self.viewer = Some(next);
        }
    }
}
impl Chat {
    pub(super) fn load_picture(&mut self, cx: &mut Context<Desk>) {
        let viewer = self.pictures.viewer;
        if self.pictures.preview.as_ref().map(|(k, _)| *k) != viewer
            && let Some((_, Some(pic))) = self.pictures.preview.take()
        {
            pic.release(cx);
        }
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
                let Some(chat) = desk.chat.as_mut().filter(|c| c.key == session) else {
                    return;
                };
                chat.pictures.loading = None;
                if viewer.is_some() {
                    if chat.pictures.viewer == viewer {
                        chat.pictures.preview = Some((k, result));
                    }
                    cx.notify();
                    return;
                }
                let data = &chat.data;
                let Some(index) = data.rows.iter().position(|r| is_picture(r) && key(r) == k)
                else {
                    return;
                };
                let anchor = data.feed.list.logical_scroll_top();
                let cache = &mut chat.pictures.ready;
                // 64 thumbnails at 312 x 200 RGBA are bounded to 16 MiB.
                while cache.len() >= 64 {
                    let Some((old, pic)) = cache.pop_front() else {
                        break;
                    };
                    if let Some(pic) = pic {
                        pic.release(cx);
                    }
                    if let Some(i) = data.rows.iter().position(|r| key(r) == old) {
                        data.feed.list.remeasure_items(i..i + 1);
                    }
                }
                chat.pictures.ready.push_back((k, result));
                data.feed.list.remeasure_items(index..index + 1);
                if !data.feed.following() || chat.reading.active() || chat.pictures.opened() {
                    data.feed.list.scroll_to(anchor);
                }
                cx.notify();
            });
        }));
    }
}
impl Desk {
    pub(super) fn thumbnail(&self, row: &Row, cx: &mut Context<Self>) -> Div {
        let target = key(row);
        let holder = div()
            .flex()
            .w_full()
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
                            if let Some(chat) = &mut desk.chat
                                && matches!(chat.pictures.get(target), Some(Some(_)))
                            {
                                chat.pictures.viewer = Some(target);
                                chat.reading.release();
                                w.focus(&chat.focus, cx);
                                cx.notify();
                            }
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
        let target = chat.pictures.viewer?;
        let mut toolbar = div().bg(rgb(self.p.sidebar)).rounded_md();
        for (id, label, icon, direction) in [
            (
                "image-previous",
                "上一张",
                IconName::ChevronLeft,
                Some(false),
            ),
            ("image-next", "下一张", IconName::ChevronRight, Some(true)),
            ("image-close", "关闭预览", IconName::Close, None),
        ] {
            if let Some(forward) = direction
                && chat.pictures.neighbor(&chat.data, forward).is_none()
            {
                continue;
            }
            let button = Button::new(id)
                .ghost()
                .icon(icon)
                .tooltip(label)
                .on_click(cx.listener(move |desk, _, _, cx| {
                    if let Some(chat) = &mut desk.chat {
                        if let Some(forward) = direction {
                            chat.pictures.step(&chat.data, forward);
                        } else {
                            chat.pictures.close();
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }
                }));
            toolbar = toolbar.child(self.tagged(button, id.into(), "button", label.into(), false));
        }
        let bounds = chat.data.feed.list.viewport_bounds();
        let overlay = match chat
            .pictures
            .preview
            .as_ref()
            .filter(|(k, _)| *k == target)
            .map(|(_, pic)| pic)
        {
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
        .on_click(cx.listener(|desk, _, _, cx| {
            if let Some(chat) = &mut desk.chat {
                chat.pictures.close();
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
