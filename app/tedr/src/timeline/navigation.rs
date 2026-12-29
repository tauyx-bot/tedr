use super::*;
use gpui::prelude::*;
use gpui_component::{
    button::{Button, ButtonVariants},
    input::{Input, InputState},
};
use tedr_protocol::control::{Action, Reply, submit};

type Hit = (i64, String, String);
pub(super) struct SearchAnchor {
    row_id: chat_list::EntryId,
    entry_id: SharedString,
    fallback_ix: usize,
    offset_in_row: Pixels,
}

impl SearchAnchor {
    pub(super) fn bookmark(data: &Transcript) -> Option<Self> {
        if data.feed.following() {
            return None;
        }
        Self::capture(&data.rows, data.feed.list.logical_scroll_top())
    }
    pub(super) fn restore_bookmark(self, data: &mut Transcript) {
        if data.rows.iter().any(|row| row.id == self.entry_id) {
            self.restore(data);
        }
    }
    fn restore(self, data: &mut Transcript) -> bool {
        if let Some(top) = self.resolve(&data.rows) {
            data.feed.hold();
            data.feed.list.scroll_to(top);
            return true;
        }
        false
    }
    fn capture(rows: &[model::Row], scroll_top: ListOffset) -> Option<Self> {
        let fallback_ix = scroll_top.item_ix.min(rows.len().checked_sub(1)?);
        let row = &rows[fallback_ix];
        Some(Self {
            row_id: row.key,
            entry_id: row.id.clone(),
            fallback_ix,
            offset_in_row: scroll_top.offset_in_item,
        })
    }

    fn resolve_exact(&self, rows: &[model::Row]) -> Option<ListOffset> {
        let item_ix = rows.iter().position(|row| row.key == self.row_id)?;
        Some(ListOffset {
            item_ix,
            offset_in_item: self.offset_in_row,
        })
    }

    fn resolve(&self, rows: &[model::Row]) -> Option<ListOffset> {
        if let Some(offset) = self.resolve_exact(rows) {
            return Some(offset);
        }

        // A row can disappear when a streaming block is reshaped. Stay in the
        // same message entry, choosing the surviving row nearest the old
        // location; the intra-row offset is no longer meaningful in that case.
        let item_ix = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.id == self.entry_id)
            .min_by_key(|(ix, _)| ix.abs_diff(self.fallback_ix))
            .map(|(ix, _)| ix)
            .unwrap_or_else(|| self.fallback_ix.min(rows.len().saturating_sub(1)));
        (!rows.is_empty()).then_some(ListOffset {
            item_ix,
            offset_in_item: px(0.0),
        })
    }
}

struct Origin {
    browsing: bool,
    anchor: Option<SearchAnchor>,
    folds: super::model::Folds,
    window: Option<Transcript>,
    older: bool,
    newer: bool,
}

#[derive(Default)]
pub(super) struct Navigator {
    pub(super) collapsed_code: HashSet<String>,
    pub dirty: bool,
    outline: Vec<Hit>,
    matches: Vec<Hit>,
    query: Option<Entity<InputState>>,
    previous: String,
    selected: usize,
    expanded: bool,
    hover: u64,
    scroll: UniformListScrollHandle,
    active_prompt: Option<SharedString>,
    shown: Option<(SharedString, bool)>,
    request: Option<Task<()>>,
    search: Option<Task<()>>,
    pub(super) locate: Option<Task<()>>,
    older: bool,
    newer: bool,
    error: Option<String>,
    origin: Option<Origin>,
    flash: Option<String>,
}

impl Chat {
    pub(super) fn external_activity(&mut self, id: Option<&str>) -> bool {
        if let Some(live) = &mut self.live {
            live.external_activity(id);
        }
        if let Some(saved) = self.nav.origin.as_mut().and_then(|o| o.window.as_mut()) {
            saved.external_activity(id);
        }
        self.data.external_activity(id)
    }
    pub(super) fn toggle_detail(&mut self, id: &str, group: bool) {
        if group {
            self.data.process(id);
        } else {
            self.data.toggle(id);
        }
        if let Some(origin) = &mut self.nav.origin {
            let saved = &mut origin.folds;
            if group {
                if let Some(&open) = self.data.folds.groups.get(id) {
                    saved.groups.insert(id.to_owned(), open);
                } else {
                    saved.groups.remove(id);
                }
            } else if self.data.folds.details.contains(id) {
                saved.details.insert(id.to_owned());
            } else {
                saved.details.remove(id);
            }
        }
    }
    pub(super) fn leave_navigation(&mut self) {
        self.resume_live();
        if let Some(origin) = self.nav.origin.take() {
            self.data.restore_folds(origin.folds);
        }
    }
    pub(super) fn enter_history(&mut self, older: bool) {
        self.live = Some(self.data.latest_page());
        self.nav.older = older;
        self.nav.newer = true;
    }
    pub(super) fn highlight(&self, id: &str) -> Option<SharedString> {
        self.selected_hit(id)
            .then(|| self.nav.previous.trim().to_ascii_lowercase().into())
    }
    pub(super) fn flashing(&self, id: &str) -> bool {
        self.nav.flash.as_deref() == Some(id)
    }
    pub(super) fn append_outline(&mut self, e: &tedr_protocol::timeline::Entry) {
        if self.nav.outline.iter().any(|v| v.1 == e.id) {
            return;
        }
        let label = e.text.split_whitespace().collect::<Vec<_>>().join(" ");
        self.nav.outline.push((
            0,
            e.id.clone(),
            if label.is_empty() {
                "（附件）".into()
            } else {
                label
            },
        ));
    }
    pub(super) fn selected_hit(&self, id: &str) -> bool {
        self.nav
            .matches
            .get(self.nav.selected)
            .is_some_and(|hit| hit.1 == id)
    }
    pub(super) fn resume_live(&mut self) {
        self.nav.locate = None;
        if let Some(live) = self.live.take() {
            self.data = live;
        }
    }
}

impl Navigator {
    fn active_mark(&mut self, data: &Transcript, live: bool) -> Option<usize> {
        let feed = &data.feed;
        if live && feed.following() {
            let (index, (_, id, _)) = self.outline.iter().enumerate().next_back()?;
            if self.active_prompt.as_deref() != Some(id.as_str()) {
                self.active_prompt = Some(id.clone().into());
            }
            return Some(index);
        }
        // Only input or navigation changes the reading turn. A remeasure can
        // move the logical top across a prompt without the reader scrolling.
        if feed.glide.scroll_pending() || self.active_prompt.is_none() {
            let end = feed
                .list
                .logical_scroll_top()
                .item_ix
                .saturating_add(1)
                .min(data.rows.len());
            if let Some(row) = data.rows[..end].iter().rev().find(|r| r.kind == "user") {
                self.active_prompt = Some(row.id.clone());
            }
        }
        let id = self.active_prompt.as_deref()?;
        self.outline.iter().position(|hit| hit.1 == id)
    }
}

impl ChatView {
    #[cfg(test)]
    pub(crate) fn fixture_rail(&mut self) -> UniformListScrollHandle {
        let nav = &mut self.chat.as_mut().unwrap().nav;
        nav.outline = (0..60)
            .step_by(2)
            .map(|i| (0, i.to_string(), format!("prompt {i}")))
            .collect();
        nav.scroll.clone()
    }

    fn close_find(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.chat.as_mut() else { return };
        c.nav.query = None;
        c.nav.collapsed_code.clear();
        c.nav.matches.clear();
        c.nav.search = None;
        c.nav.locate = None;
        c.nav.error = None;
        if let Some(origin) = c.nav.origin.take() {
            if let Some(window) = origin.window {
                c.data = window;
            } else {
                c.resume_live();
            }
            c.nav.older = origin.older;
            c.nav.newer = origin.newer;
            c.data.restore_folds(origin.folds);
            if !origin.anchor.is_some_and(|a| a.restore(&mut c.data)) {
                c.data.feed.jump();
            }
            c.sync_reading(&self.rich);
        }
        w.focus(&c.focus, cx);
        cx.notify();
    }
    #[cfg(feature = "automation")]
    pub(crate) fn find_input(&self) -> Option<Entity<InputState>> {
        self.chat.as_ref()?.nav.query.clone()
    }
    pub(super) fn fetch_index(&mut self, search: bool, cx: &mut Context<Self>) {
        let Some(chat) = self.chat.as_mut() else {
            return;
        };
        let key = chat.key.clone();
        let local = chat.local_id;
        let mut query = String::new();
        if search {
            chat.nav.search = None;
            chat.nav.locate = None;
            chat.nav.error = None;
            chat.nav.matches.clear();
            chat.nav.selected = 0;
            if let Some(input) = &chat.nav.query {
                query = input.read(cx).value().trim().to_owned();
            }
            if query.is_empty() {
                cx.notify();
                return;
            }
        } else {
            chat.nav.dirty = false;
        }
        let task = cx.spawn(async move |this, cx| {
            if search {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
            }
            let mut total = 0;
            let mut after = 0;
            let mut failed = false;
            loop {
                let reply = submit(
                    &key.0,
                    Some(&key.1),
                    Action::Outline {
                        query: query.clone(),
                        after,
                    },
                )
                .await;
                let Ok(Reply::Outline(page, more)) = reply else {
                    failed = true;
                    break;
                };
                if let Some(last) = page.last() {
                    after = last.0;
                } else {
                    break;
                }
                let first = total == 0;
                total += page.len();
                if this
                    .update(cx, |d, cx| {
                        let Some(c) = d
                            .chat
                            .as_mut()
                            .filter(|c| c.local_id == local && c.key == key)
                        else {
                            return false;
                        };
                        if search {
                            c.nav.matches.extend(page);
                            if first {
                                d.find_move(0, cx);
                            }
                        } else {
                            if first {
                                c.nav.outline.retain(|v| v.0 == 0);
                            }
                            let pending = c
                                .nav
                                .outline
                                .split_off(c.nav.outline.partition_point(|v| v.0 != 0));
                            c.nav.outline.extend(page);
                            for hit in pending {
                                if !c.nav.outline.iter().any(|v| v.1 == hit.1) {
                                    c.nav.outline.push(hit);
                                }
                            }
                            c.nav.shown = None;
                        }
                        cx.notify();
                        true
                    })
                    .ok()
                    != Some(true)
                {
                    return;
                }
                if !more {
                    break;
                }
                if total >= 65536 {
                    failed = true;
                    break;
                }
            }
            let _ = this.update(cx, |desk, cx| {
                let Some(c) = desk
                    .chat
                    .as_mut()
                    .filter(|c| c.local_id == local && c.key == key)
                else {
                    return;
                };
                if search {
                    c.nav.search = None;
                    c.nav.error = failed.then(|| "搜索结果不完整".into());
                } else {
                    if total == 0 && !failed {
                        c.nav.outline.retain(|v| v.0 == 0);
                    }
                    c.nav.request = None;
                }
                cx.notify();
            });
        });
        if search {
            chat.nav.search = Some(task);
        } else {
            chat.nav.request = Some(task);
        }
    }

    fn navigate_to(&mut self, id: String, direction: i8, cx: &mut Context<Self>) {
        let Some(c) = self.chat.as_mut() else { return };
        c.nav.locate = None;
        c.restore = None;
        if direction == 0 {
            c.nav.collapsed_code.clear();
        }
        let query = if direction == 0 && c.selected_hit(&id) {
            c.nav.previous.clone()
        } else {
            String::new()
        };
        if direction == 0 && c.data.reveal(&id, &query) {
            c.sync_reading(&self.rich);
            cx.notify();
            return;
        }
        let key = c.key.clone();
        let local = c.local_id;
        let rx = submit(
            &key.0,
            Some(&key.1),
            Action::Locate {
                anchor: id.clone(),
                direction,
            },
        );
        c.nav.locate = Some(cx.spawn(async move |this, cx| {
            let reply = rx.await;
            let _ = this.update(cx, |desk, cx| {
                let Some(c) = desk
                    .chat
                    .as_mut()
                    .filter(|c| c.local_id == local && c.key == key)
                else {
                    return;
                };
                c.nav.locate = None;
                let Ok(Reply::Located(entries, older, newer)) = reply else {
                    c.nav.error = Some("无法定位，历史可能已更新".into());
                    cx.notify();
                    return;
                };
                if c.live.is_none() {
                    c.live = Some(std::mem::take(&mut c.data));
                } else if direction == 0
                    && let Some(origin) = c.nav.origin.as_mut()
                    && origin.window.is_none()
                    && origin.browsing
                {
                    origin.window = Some(std::mem::take(&mut c.data));
                }
                if direction <= 0 {
                    c.nav.older = older;
                }
                if direction >= 0 {
                    c.nav.newer = newer;
                }
                let edge = c.data.edge_id(direction);
                let visible_hit = c
                    .nav
                    .matches
                    .get(c.nav.selected)
                    .filter(|(_, hit, _)| {
                        direction != 0
                            && c.data.rows.iter().enumerate().any(|(ix, row)| {
                                row.id.as_ref() == hit
                                    && c.data.feed.list.bounds_for_item(ix).is_some_and(|b| {
                                        b.intersects(&c.data.feed.list.viewport_bounds())
                                    })
                            })
                    })
                    .map(|(_, hit, _)| hit.clone());
                if direction != 0 && c.data.exceeds_window(&entries) {
                    if direction < 0 {
                        c.nav.newer = true;
                    } else {
                        c.nav.older = true;
                    }
                }
                c.data.apply(tedr_protocol::timeline::Batch {
                    entries,
                    reset: direction == 0,
                    has_more: Some(false),
                    own_turn: None,
                    stale: false,
                    prepend: direction < 0,
                    reason: None,
                });
                if direction == 0 {
                    c.data.reveal(&id, &query);
                } else if let Some(hit) = visible_hit
                    && !c.data.rows.iter().any(|row| row.id.as_ref() == hit)
                {
                    c.data.reveal(&hit, &c.nav.previous);
                }
                if direction != 0 && c.data.edge_id(direction) == edge {
                    if direction < 0 {
                        c.nav.older = false;
                    } else {
                        c.nav.newer = false;
                    }
                }
                c.sync_reading(&desk.rich);
                c.pictures.retain(&c.data, cx);
                cx.notify();
            });
        }));
    }

    fn find_move(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(c) = self.chat.as_mut() else { return };
        let n = c.nav.matches.len();
        if n == 0 {
            return;
        }
        c.nav.selected = (c.nav.selected as isize + step).rem_euclid(n as isize) as usize;
        let id = c.nav.matches[c.nav.selected].1.clone();
        self.navigate_to(id, 0, cx);
    }

    pub(crate) fn reading_overlay(&self) -> bool {
        self.preview_open() || self.chat.as_ref().is_some_and(|c| c.nav.query.is_some())
    }
    pub(crate) fn chat_find_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.session.is_none() {
            return false;
        }
        let Some(c) = self.chat.as_mut() else {
            return false;
        };
        let mods = e.keystroke.modifiers;
        match e.keystroke.key.as_str() {
            "f" if mods.control && !mods.alt => {
                if c.nav.query.is_none() {
                    c.nav.origin = Some(Origin {
                        browsing: c.live.is_some(),
                        anchor: SearchAnchor::bookmark(&c.data),
                        folds: c.data.folds.clone(),
                        window: None,
                        older: c.nav.older,
                        newer: c.nav.newer,
                    });
                }
                let field = c.nav.query.get_or_insert_with(|| {
                    let field = cx.new(|cx| InputState::new(w, cx).placeholder("搜索当前会话"));
                    c.nav.previous.clear();
                    cx.observe(&field, |d, input, cx| {
                        let value = input.read(cx).value();
                        if let Some(chat) = d.chat.as_mut()
                            && chat.nav.query.as_ref() == Some(&input)
                            && chat.nav.previous != value.as_ref()
                        {
                            chat.nav.previous = value.to_string();
                            d.fetch_index(true, cx);
                            cx.notify();
                        }
                    })
                    .detach();
                    field
                });
                field.update(cx, |f, cx| f.focus(w, cx));
            }
            "escape" if c.nav.query.is_some() => {
                self.close_find(w, cx);
            }
            "enter"
                if c.nav
                    .query
                    .as_ref()
                    .is_some_and(|q| q.read(cx).focus_handle(cx).is_focused(w)) =>
            {
                self.find_move(if mods.shift { -1 } else { 1 }, cx);
            }
            _ => return false,
        }
        cx.stop_propagation();
        w.prevent_default();
        cx.notify();
        true
    }

    pub(super) fn navigation_ui(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut parts = Vec::new();
        let Some(c) = self.chat.as_mut() else {
            return parts;
        };
        let nav = &mut c.nav;
        let n = nav.outline.len();
        if n >= 2 && !c.data.rows.is_empty() && !c.pictures.opened() {
            let active = nav.active_mark(&c.data, c.live.is_none());
            let open = nav.expanded;
            let pitch = if open { 32. } else { 24. };
            if let Some(i) = active
                && let Some(id) = nav.active_prompt.as_ref()
                && nav
                    .shown
                    .as_ref()
                    .is_none_or(|(prev, expanded)| prev != id || *expanded != open)
            {
                nav.scroll.scroll_to_item(i, ScrollStrategy::Center);
                nav.shown = Some((id.clone(), open));
            }
            let rail = uniform_list(
                "turn-list",
                n,
                cx.processor(move |d, range: std::ops::Range<usize>, _, cx| {
                    let Some(c) = &d.chat else { return Vec::new() };
                    range
                        .filter_map(|i| {
                            let (_, id, label) = c.nav.outline.get(i)?;
                            let target = id.clone();
                            let hint = label.clone();
                            let current = active == Some(i);
                            let color = if current { 0x416aff } else { 0x92969e };
                            Some(
                                d.tracked(
                                    div(),
                                    format!("turn-mark:{i}"),
                                    "button",
                                    label.clone(),
                                    current,
                                )
                                .id(SharedString::from(format!("turn-mark:{id}")))
                                .when(open && hint.chars().count() > 17, |v| {
                                    v.tooltip(move |w, cx| {
                                        gpui_component::tooltip::Tooltip::new(hint.clone())
                                            .build(w, cx)
                                    })
                                })
                                .flex()
                                .items_center()
                                .justify_end()
                                .cursor_pointer()
                                .w_full()
                                .h(px(pitch))
                                .pr(px(8.))
                                .gap_3()
                                .text_size(px(13.))
                                .text_color(rgb(color))
                                .hover(|el| el.text_color(rgb(0x202124)))
                                .when(open, |el| {
                                    el.child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_right()
                                            .child(label.clone()),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_none()
                                        .rounded_full()
                                        .w(px(if current { 13. } else { 8. }))
                                        .h(px(if current { 3. } else { 2. }))
                                        .bg(rgb(if current { color } else { 0xd5d7db })),
                                )
                                .on_click(cx.listener(
                                    move |d, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(c) = &mut d.chat {
                                            c.nav.flash = Some(target.clone());
                                        }
                                        let id = target.clone();
                                        cx.spawn(async move |this, cx| {
                                            cx.background_executor()
                                                .timer(Duration::from_millis(900))
                                                .await;
                                            let _ =
                                                this.update(cx, |d, cx| {
                                                    if let Some(c) = d.chat.as_mut().filter(|c| {
                                                        c.nav.flash.as_ref() == Some(&id)
                                                    }) {
                                                        c.nav.flash = None;
                                                        cx.notify();
                                                    }
                                                });
                                        })
                                        .detach();
                                        d.navigate_to(target.clone(), 0, cx);
                                    },
                                )),
                            )
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&nav.scroll)
            .size_full();
            let panel = div()
                .id("turn-rail")
                .occlude()
                .w_full()
                .max_h_full()
                .h(px((pitch * n as f32 + 16.).min(420.)))
                .py_2()
                .when(open, |el| {
                    el.pl_3()
                        .bg(rgb(self.p.canvas))
                        .border_1()
                        .border_color(rgb(self.p.border))
                        .rounded_xl()
                        .shadow_md()
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .on_hover(cx.listener(|d, inside: &bool, _, cx| {
                    let Some(c) = d.chat.as_mut() else { return };
                    c.nav.hover += 1;
                    if *inside {
                        c.nav.expanded = true;
                        c.nav.shown = None;
                        cx.notify();
                        return;
                    }
                    let stamp = (c.local_id, c.nav.hover);
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(150))
                            .await;
                        let _ = this.update(cx, |d, cx| {
                            if let Some(c) = d
                                .chat
                                .as_mut()
                                .filter(|c| (c.local_id, c.nav.hover) == stamp)
                            {
                                c.nav.expanded = false;
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }))
                .child(rail);
            parts.push(
                div()
                    .absolute()
                    .right(px(12.))
                    .top(px(32.))
                    .bottom(px(32.))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .w(px(if open { 280. } else { 28. }))
                    .max_w_full()
                    .child(panel)
                    .into_any_element(),
            );
        }
        let page = if c.live.is_some() && nav.locate.is_none() && nav.error.is_none() {
            let list = &c.data.feed.list;
            let top = list
                .logical_scroll_top()
                .item_ix
                .min(c.data.rows.len().saturating_sub(1));
            let near_end = list
                .bounds_for_item(c.data.rows.len().saturating_sub(1))
                .is_some_and(|b| b.bottom() < list.viewport_bounds().bottom() + px(640.));
            let dir = if top < 10 && nav.older {
                -1
            } else if near_end && nav.newer {
                1
            } else {
                0
            };
            c.data.edge_id(dir).filter(|_| dir != 0).map(|id| (id, dir))
        } else {
            None
        };
        if let Some((id, dir)) = page {
            self.navigate_to(id, dir, cx);
        }
        parts
    }

    pub(super) fn find_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        let nav = &self.chat.as_ref()?.nav;
        let field = nav.query.as_ref()?;
        let count = nav.matches.len();
        let status = if nav.search.is_some() && count == 0 {
            "搜索中…".into()
        } else if let Some(err) = &nav.error {
            err.clone()
        } else {
            format!(
                "{} / {count}",
                if count == 0 { 0 } else { nav.selected + 1 }
            )
        };
        Some(
            div()
                .flex()
                .flex_shrink_0()
                .justify_end()
                .px_6()
                .py_1()
                .child(
                    div()
                        .occlude()
                        .flex()
                        .items_center()
                        .w(px(330.))
                        .max_w_full()
                        .p_1()
                        .gap_1()
                        .bg(rgb(self.p.canvas))
                        .rounded_md()
                        .shadow_md()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(div().flex_1().min_w_0().child(Input::new(field)))
                        .child(
                            self.tracked(div(), "find-status", "status", status.clone(), false)
                                .text_size(px(12.))
                                .child(status),
                        )
                        .children(
                            [
                                (-1, "上一个", gpui_kit_assets::IconName::ChevronUp),
                                (1, "下一个", gpui_kit_assets::IconName::ChevronDown),
                            ]
                            .map(|(step, label, icon)| {
                                Button::new(label)
                                    .ghost()
                                    .compact()
                                    .icon(icon)
                                    .tooltip(label)
                                    .on_click(cx.listener(move |d, _, _, cx| d.find_move(step, cx)))
                            }),
                        )
                        .child(
                            Button::new("close-find")
                                .ghost()
                                .compact()
                                .icon(gpui_kit_assets::IconName::X)
                                .tooltip("关闭")
                                .on_click(cx.listener(|d, _, w, cx| {
                                    d.close_find(w, cx);
                                })),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Navigator, Transcript};
    #[test]
    fn headless_prompt_rail_tracks_identity_across_reflow_and_prepend() {
        use tedr_protocol::timeline::{Batch, Entry};
        let mut data = Transcript::default();
        let mut nav = Navigator::default();
        let entries: Vec<Entry> = ["90", "2", "11"]
            .into_iter()
            .map(|id| {
                nav.outline.push((0, id.into(), "same".into()));
                Entry {
                    id: id.into(),
                    text: "same".into(),
                    kind: "user".into(),
                    ..Default::default()
                }
            })
            .collect();
        let batch = || Batch {
            entries: entries.clone(),
            reset: true,
            stale: false,
            has_more: None,
            own_turn: None,
            reason: None,
            prepend: false,
        };
        data.apply(batch());
        assert_eq!(nav.active_mark(&data, true), Some(2));
        assert!(data.reveal("2", ""));
        assert_eq!(nav.active_mark(&data, true), Some(1));
        // Layout has settled at a different top in a bounded history window.
        let mut data = Transcript::default();
        data.apply(batch());
        assert_eq!(nav.active_mark(&data, false), Some(1));
        nav.outline.insert(0, (0, "a".into(), "same".into()));
        assert_eq!(nav.active_mark(&data, false), Some(2));
        assert_eq!(nav.active_prompt.as_deref(), Some("2"));
        assert!(data.reveal("90", ""));
        assert_eq!(nav.active_mark(&data, false), Some(1));
    }
}
