// Modified for tedr from chat/chats/view_sync.rs and chat/view.rs.
#[path = "sheprd_chat.rs"]
mod chat;
#[path = "sheprd_glide.rs"]
mod glide;
#[path = "sheprd_notifications.rs"]
mod notifications;
#[path = "sheprd_picture.rs"]
pub mod picture;
#[path = "sheprd_terminal_painter.rs"]
mod terminal_painter;
pub use chat::{Document, Ink, Reading, Selectable};
#[path = "sheprd_list.rs"]
mod list;
#[path = "sheprd_motion.rs"]
mod motion;
#[path = "sheprd_rows.rs"]
pub mod rows;
#[cfg(test)]
#[path = "sheprd_tests.rs"]
mod tests;

use glide::{Glide, splice_in_place};
use gpui::{IntoElement, ListAlignment, ListOffset, ListState, Window, px};
use list::Splice;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryId(pub u64);

pub struct Feed {
    pub list: ListState,
    glide: Glide,
    keys: Vec<(EntryId, u64)>,
}
impl Default for Feed {
    fn default() -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(400.));
        Self {
            glide: Glide::new(&list),
            list,
            keys: Vec::new(),
        }
    }
}
impl Feed {
    pub fn sync(&mut self, keys: Vec<(EntryId, u64)>, reset: bool) {
        if self.keys == keys {
            return;
        }
        if let Some(changes) = (!reset).then(|| list::splices(&self.keys, &keys)).flatten() {
            if self.keys.last() != keys.last() {
                self.glide.note_output();
            }
            for Splice { range, count } in changes {
                if range.is_empty() && range.start == self.list.item_count() {
                    self.glide.note_added_rows(count);
                }
                splice_in_place(&self.list, range, count);
            }
        } else {
            let top = self.list.logical_scroll_top();
            let place = self
                .glide
                .stopped()
                .then(|| self.keys.get(top.item_ix))
                .flatten()
                .and_then(|(reading, _)| keys.iter().position(|(id, _)| id == reading));
            self.list.reset(keys.len());
            match place {
                Some(item_ix) => {
                    self.list.scroll_to(ListOffset { item_ix, ..top });
                    self.glide.note_output();
                }
                None => self.glide.reset(&self.list),
            }
        }
        self.keys = keys;
    }
    pub fn jump(&mut self) {
        self.glide.reset(&self.list);
    }
    pub fn follow(&mut self, window: &Window, held: bool) -> impl IntoElement + use<> {
        if !held && self.glide.tick(&self.list, Instant::now(), true) {
            window.request_animation_frame();
        }
        self.glide.watch(&self.list, held)
    }
    pub fn away(&self) -> bool {
        self.glide.away_shown(Instant::now()).is_some()
    }
    pub fn waiting(&self) -> bool {
        self.glide.waiting()
    }
    pub fn following(&self) -> bool {
        self.glide.following()
    }
    pub fn top(&self) -> ListOffset {
        self.glide.top()
    }
    pub fn hold(&self) {
        self.glide.user_scrolled();
    }
}
