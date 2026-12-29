// Modified for tedr: window-independent adapter for upstream Selection and Geometry.
use super::{
    Document, Ink,
    geometry::{Fragment, Geometry},
    selection::{self, Cell, Selection},
};
use crate::EntryId;
use gpui::*;
use std::time::Instant;
#[derive(Default)]
pub(crate) struct Drag {
    point: Option<Point<Pixels>>,
    stepped: Option<Instant>,
}

#[derive(Default)]
pub struct Reading {
    text_drag: Drag,
    document: selection::Document,
    selected: Selection,
    geometry: Geometry,
}
#[cfg(test)]
mod reader_tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn empty_copy_and_unknown_keys_propagate() {
        let list = ListState::new(0, ListAlignment::Top, px(400.));
        let glide = crate::glide::Glide::new(&list);
        let mut reader = Reading::default();
        for key in ["ctrl-a", "ctrl-c", "escape", "ctrl-f"] {
            assert!(!reader.reader_key(
                &Keystroke::parse(key).unwrap(),
                &list,
                &glide,
                |_| panic!("unexpected copy")
            ));
        }
        assert!(reader.reader_key(
            &Keystroke::parse("home").unwrap(),
            &list,
            &glide,
            |_| unreachable!()
        ));
        assert!(glide.stopped());
    }
    #[test]
    fn selection_shortcuts_follow_document_lifetime() {
        let list = ListState::new(2, ListAlignment::Top, px(400.));
        let glide = crate::glide::Glide::new(&list);
        let mut reader = Reading::default();
        reader.sync(
            0,
            [
                (EntryId(5), 1, "one", None, false),
                (EntryId(2), 1, "two", None, false),
            ]
            .into_iter(),
        );
        let key = |reader: &mut Reading, key: &'static str| {
            reader.reader_key(&Keystroke::parse(key).unwrap(), &list, &glide, |_| {
                panic!("unexpected copy")
            })
        };
        assert!(key(&mut reader, "ctrl-a"));
        assert!(!reader.release());
        let mut copied = None;
        assert!(reader.reader_key(
            &Keystroke::parse("ctrl-c").unwrap(),
            &list,
            &glide,
            |text| copied = Some(text)
        ));
        assert_eq!(copied.as_deref(), Some("one\n\ntwo"));
        assert!(key(&mut reader, "escape"));
        assert!(!key(&mut reader, "escape"));
        assert!(!key(&mut reader, "ctrl-c"));
        reader.sync(0, std::iter::empty());
        assert!(!key(&mut reader, "ctrl-a"));
    }
}
impl Reading {
    // chat/reader.rs: only consume commands handled by the focused reader.
    pub fn reader_key(
        &mut self,
        key: &Keystroke,
        list: &ListState,
        glide: &crate::glide::Glide,
        copy: impl FnOnce(String),
    ) -> bool {
        let edit = (key.modifiers.platform != key.modifiers.control)
            && !key.modifiers.alt
            && !key.modifiers.function;
        match key.key.as_str() {
            "c" if edit => {
                let Some(text) = self.text().filter(|text| !text.is_empty()) else {
                    return false;
                };
                copy(text);
            }
            "a" if edit => return self.selected.select_all(&self.document),
            "escape" if !key.modifiers.modified() && self.active() => self.clear(),
            "up" | "down" | "pageup" | "pagedown" | "space"
                if !key.modifiers.control && !key.modifiers.alt && !key.modifiers.platform =>
            {
                let direction = if key.key == "up"
                    || key.key == "pageup"
                    || (key.key == "space" && key.modifiers.shift)
                {
                    -1.
                } else {
                    1.
                };
                let amount = if key.key == "up" || key.key == "down" {
                    36.
                } else {
                    f32::from(list.viewport_bounds().size.height) * 0.85
                };
                list.scroll_by(px(direction * amount));
                glide.user_scrolled();
            }
            "home" if !key.modifiers.alt => {
                list.scroll_to(ListOffset {
                    item_ix: 0,
                    offset_in_item: px(0.),
                });
                glide.user_scrolled();
            }
            "end" if !key.modifiers.alt => {
                list.scroll_to(ListOffset {
                    item_ix: list.item_count(),
                    offset_in_item: px(0.),
                });
                glide.user_scrolled();
            }
            _ => return false,
        }
        true
    }
    pub fn sync<'a>(
        &mut self,
        first: usize,
        rows: impl Iterator<Item = (EntryId, u64, &'a str, Option<&'a Document>, bool)>,
    ) {
        self.document.sync(first, rows);
        self.selected.validate(&self.document);
    }
    pub fn begin_frame(&self) {
        self.geometry.begin_frame();
    }
    pub fn match_line(&self) -> impl Fn(EntryId) -> Option<Bounds<Pixels>> + use<> {
        let geometry = self.geometry.clone();
        move |entry| geometry.match_line(entry)
    }
    pub fn clear(&mut self) {
        self.text_drag = Default::default();
        self.geometry.begin_frame();
        self.selected.clear();
    }
    pub fn active(&self) -> bool {
        self.selected.is_selecting() || !self.selected.is_empty()
    }
    pub fn press(&mut self, e: &MouseDownEvent) -> bool {
        self.text_drag = Default::default();
        let caret = self.geometry.start(e.position);
        self.geometry.link_press(
            caret
                .filter(|_| e.click_count == 1 && !e.modifiers.shift)
                .map(|c| (c, e.position)),
        );
        let Some(c) = caret else {
            self.selected.clear();
            return false;
        };
        self.selected
            .press(&self.document, c, e.click_count, e.modifiers.shift)
    }
    pub fn move_text(&mut self, event: &MouseMoveEvent) -> bool {
        if !self.selected.is_selecting() {
            return false;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.release();
            return true;
        }
        self.text_drag.point = Some(event.position);
        let hit = self.geometry.hit(event.position);
        self.geometry.moved(event.position, hit);
        if let Some(caret) = hit {
            self.selected.drag(&self.document, caret);
        }
        // The pointer may have reached the edge without crossing a caret.
        true
    }
    pub fn release(&mut self) -> bool {
        let selecting = self.selected.is_selecting();
        self.text_drag = Default::default();
        self.selected.release();
        selecting
    }
    pub fn tick_text_drag(&mut self, list: &ListState) -> bool {
        if !self.selected.is_selecting() {
            return false;
        }
        let now = Instant::now();
        let Some(point) = self.text_drag.point else {
            return false;
        };
        let selected = self
            .geometry
            .hit(point)
            .is_some_and(|caret| self.selected.drag(&self.document, caret));
        let viewport = list.viewport_bounds();
        if viewport.size.height <= px(0.) {
            return selected;
        }
        let edge = px(24.);
        let outside = if point.y < viewport.top() + edge {
            f32::from(point.y - viewport.top() - edge)
        } else if point.y > viewport.bottom() - edge {
            f32::from(point.y - viewport.bottom() + edge)
        } else {
            self.text_drag.stepped = None;
            return selected;
        };
        let seconds = self.text_drag.stepped.map_or(1. / 60., |last| {
            now.saturating_duration_since(last).as_secs_f32().min(0.05)
        });
        self.text_drag.stepped = Some(now);
        let distance = outside.clamp(-150., 150.) * 6. * seconds;
        let before = list.logical_scroll_top();
        list.scroll_by(px(distance));
        let after = list.logical_scroll_top();
        selected || after.item_ix != before.item_ix || after.offset_in_item != before.offset_in_item
    }
    pub fn text(&self) -> Option<String> {
        self.selected.text(&self.document)
    }
    pub fn row(&self, id: EntryId, ink: Ink) -> Selectable<'_> {
        Selectable {
            query: None,
            reading: self,
            id,
            ink,
        }
    }
}
pub struct Selectable<'a> {
    query: Option<SharedString>,
    reading: &'a Reading,
    id: EntryId,
    ink: Ink,
}
impl Selectable<'_> {
    pub fn highlight(mut self, query: Option<SharedString>) -> Self {
        self.query = query;
        self
    }
    pub(super) fn code(&self, cell: Cell) -> Option<&super::CodeText> {
        let doc = &self.reading.document;
        doc.segment(doc.key(self.id, selection::Region::Body(0), cell)?)?
            .code()
    }
    pub(super) fn fragment(&self, cell: Cell) -> Option<Fragment> {
        let mut f = Fragment::new(
            self.id,
            cell,
            &self.reading.document,
            &self.reading.selected,
            &self.reading.geometry,
        )?;
        f.query = self.query.clone();
        Some(f)
    }
    pub fn plain(&self, text: SharedString) -> Div {
        let Some(f) = self.fragment(Cell::default()) else {
            return div().child(text);
        };
        let run = f.styled(text, [], &self.ink);
        f.attach(div().min_w_0(), Some(run.layout().clone()))
            .child(run)
    }
}
