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
impl Reading {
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
        self.geometry.clear();
        self.selected.clear();
    }
    pub fn active(&self) -> bool {
        self.selected.is_selecting() || !self.selected.is_empty()
    }
    pub fn press(&mut self, e: &MouseDownEvent) -> bool {
        self.text_drag = Default::default();
        let Some(c) = self
            .geometry
            .start(e.position, e.click_count, e.modifiers.shift)
        else {
            self.selected.clear();
            return false;
        };
        self.selected
            .press(&self.document, c, e.click_count, e.modifiers.shift)
    }
    pub fn drag(&mut self, p: Point<Pixels>) -> bool {
        if self.selected.is_selecting() {
            self.text_drag.point = Some(p);
        }
        self.selected.is_selecting()
            && self
                .geometry
                .hit(p)
                .is_some_and(|c| self.selected.drag(&self.document, c))
    }
    pub fn release(&mut self) {
        self.text_drag = Default::default();
        self.geometry.release();
        self.selected.release();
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
    pub fn select_all(&mut self) {
        self.selected.select_all(&self.document);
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
