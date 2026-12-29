use chat_list::{EntryId, glide::Glide};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};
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
    pub fn waiting(&self) -> bool {
        self.glide.waiting()
    }
    pub fn reveal_match(&self, key: EntryId) {
        self.search.set(Some(key))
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
