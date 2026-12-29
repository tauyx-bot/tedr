use super::model::Row;
use chat_list::{
    EntryId,
    glide::{Glide, splice_in_place},
};
use gpui::{prelude::*, *};
use std::{cell::Cell, ops::Range, rc::Rc};
pub fn diff_rows(old: &[Row], new: &[Row]) -> Option<(Range<usize>, usize)> {
    let eq = |a: &Row, b: &Row| a.key == b.key && a.revision == b.revision;
    let mut prefix = 0usize;
    let max_prefix = old.len().min(new.len());
    while prefix < max_prefix && eq(&old[prefix], &new[prefix]) {
        prefix += 1;
    }
    if prefix == old.len() && prefix == new.len() {
        return None;
    }
    let mut suffix = 0usize;
    let max_suffix = (old.len() - prefix).min(new.len() - prefix);
    while suffix < max_suffix && eq(&old[old.len() - 1 - suffix], &new[new.len() - 1 - suffix]) {
        suffix += 1;
    }
    Some((prefix..old.len() - suffix, new.len() - suffix - prefix))
}
pub(super) struct ViewportAnchor {
    row_id: EntryId,
    entry_id: SharedString,
    fallback_ix: usize,
    offset_in_row: Pixels,
}

impl ViewportAnchor {
    pub(super) fn capture(rows: &[Row], scroll_top: ListOffset) -> Option<Self> {
        let fallback_ix = scroll_top.item_ix.min(rows.len().checked_sub(1)?);
        let row = &rows[fallback_ix];
        Some(Self {
            row_id: row.key,
            entry_id: row.id.clone(),
            fallback_ix,
            offset_in_row: scroll_top.offset_in_item,
        })
    }

    pub(super) fn resolve_exact(&self, rows: &[Row]) -> Option<ListOffset> {
        let item_ix = rows.iter().position(|row| row.key == self.row_id)?;
        Some(ListOffset {
            item_ix,
            offset_in_item: self.offset_in_row,
        })
    }

    pub(super) fn resolve(&self, rows: &[Row]) -> Option<ListOffset> {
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

pub(super) struct Viewport {
    pub list: ListState,
    pub thumb: chat_list::scrollbar::Hold,
    pub glide: Glide,
    search: Rc<Cell<Option<EntryId>>>,
}
impl Default for Viewport {
    fn default() -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(400.));
        let glide = Glide::new(&list);
        Self {
            list,
            glide,
            thumb: Default::default(),
            search: Default::default(),
        }
    }
}
impl Viewport {
    #[cfg(feature = "automation")]
    pub fn gap(&self) -> Pixels {
        px(chat_list::glide::behind(&self.list))
    }
    pub fn following(&self) -> bool {
        !self.glide.stopped()
    }
    pub fn jump(&mut self) {
        self.search.set(None);
        self.glide.reset(&self.list)
    }
    pub fn hold(&self) {
        self.search.set(None);
        self.glide.user_scrolled()
    }
    pub fn settle_history(&mut self) {
        if self.following() {
            self.jump()
        }
    }
    pub fn waiting(&self) -> bool {
        self.glide.waiting()
    }
    pub fn reveal_match(&self, key: EntryId) {
        self.search.set(Some(key))
    }
    pub fn sync_from(&mut self, old: &[Row], new: &[Row], base: usize) {
        let Some((local, count)) = diff_rows(&old[base..], new) else {
            return;
        };
        let range = base + local.start..base + local.end;
        let prepend = base == 0
            && old.first().is_some_and(|first| {
                new.first().is_some_and(|row| row.key != first.key)
                    && new.iter().any(|row| row.key == first.key)
            });
        if range.end == old.len() && count > 0 && !prepend {
            self.glide
                .note_added_rows(count.saturating_sub(range.len()));
            self.glide.note_output();
        }
        let top = self.list.logical_scroll_top();
        // A bounded window can prepend and evict the same number of entries.
        let anchor = (!self.following() && range.start <= top.item_ix)
            .then(|| ViewportAnchor::capture(old, top))
            .flatten();
        splice_in_place(&self.list, range.clone(), count);
        if let Some(mut a) = anchor
            && a.fallback_ix >= base
        {
            a.fallback_ix -= base;
            if let Some(mut offset) = a.resolve(new) {
                offset.item_ix += base;
                self.list.scroll_to(offset)
            }
        }
        if old.is_empty() {
            self.jump()
        }
    }
    pub fn match_overlay(&self, reading: &chat_list::Reading) -> impl IntoElement + use<> {
        let search = self.search.clone();
        let line = reading.match_line();
        let list = self.list.clone();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                if let Some(key) = search.get()
                    && let Some(hit) = line(key)
                {
                    search.set(None);
                    let bounds = list.viewport_bounds();
                    if hit.top() < bounds.top() || hit.bottom() > bounds.bottom() {
                        list.scroll_by(hit.top() - bounds.top() - bounds.size.height * 0.33);
                        window.request_animation_frame();
                    }
                }
            },
        )
        .absolute()
        .size_0()
    }
}
