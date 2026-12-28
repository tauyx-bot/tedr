// Adapted from Zeron transcript.rs, b0e62255, Copyright (c) 2026 Wing, MIT.
use super::model::Row;
use chat_list::EntryId;
use gpui::{prelude::*, *};
use std::{cell::Cell, ops::Range, rc::Rc, time::Instant};
pub const SPRING_DAMPING: f32 = 0.7;
pub const SPRING_STIFFNESS: f32 = 0.05;
pub const SPRING_MASS: f32 = 1.25;
pub const SPRING_FRAME_MS: f32 = 1000.0 / 60.0;
pub const SPRING_MAX_CATCHUP_FRAMES: f32 = 8.0;
pub const SPRING_GROWTH_EMA: f32 = 0.12;
pub const SPRING_CHASE_MAX_LEAD: f32 = 32.0;
#[derive(Debug, Clone, Copy)]
pub struct StickSpring {
    /// Spring velocity, px per 60fps frame.
    velocity: f32,
    /// Feed-forward: smoothed target growth, px per 60fps frame.
    target_vel: f32,
    /// Target observed at the previous tick (`None` = fresh/parked).
    last_target: Option<f32>,
}

impl Default for StickSpring {
    fn default() -> Self {
        Self::new()
    }
}

impl StickSpring {
    pub fn new() -> Self {
        Self {
            velocity: 0.0,
            target_vel: 0.0,
            last_target: None,
        }
    }

    /// Park the spring (drops all state; the next tick starts cold).
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Residual motion below mugen's settle thresholds (`v < .05 && targetVel
    /// < .05`)?
    #[cfg(test)]
    pub fn is_idle(&self) -> bool {
        self.velocity < 0.05 && self.target_vel < 0.05
    }

    fn needs_frame(distance: f32) -> bool {
        // The spring is clamped to the target. Residual velocity cannot move
        // a viewport already there; virtual-list height estimates can keep
        // that velocity nonzero indefinitely even after a turn completes.
        distance > 0.5
    }

    #[cfg(test)]
    pub(crate) fn target_vel(&self) -> f32 {
        self.target_vel
    }

    /// Advance one tick. `pos`/`target` are scroll offsets in px (larger =
    /// closer to the bottom); `frames` is elapsed time in 60fps frames
    /// (clamped by the caller to [`SPRING_MAX_CATCHUP_FRAMES`]). Returns the
    /// new position: never overshoots `target`, monotone while approaching,
    /// and snaps exactly once within 0.5px.
    pub fn step(&mut self, mut pos: f32, target: f32, mut frames: f32) -> f32 {
        let grew = self.last_target.map_or(0.0, |last| target - last);
        self.last_target = Some(target);
        if grew < -1.0 {
            // Target shrank (row collapse/removal) — growth estimate is stale.
            self.target_vel = 0.0;
        } else {
            let observed = grew.max(0.0) / frames.max(0.25);
            self.target_vel += SPRING_GROWTH_EMA * (observed - self.target_vel);
        }
        let chase = target - (self.target_vel * 9.0).min(SPRING_CHASE_MAX_LEAD);
        let mut v = self.velocity;
        while frames > 0.0 {
            let h = frames.min(1.0);
            frames -= h;
            let diff = (chase - pos).max(0.0);
            v += h * ((SPRING_DAMPING * v + SPRING_STIFFNESS * diff) / SPRING_MASS - v);
            pos = (pos + (v + self.target_vel) * h).min(target);
        }
        self.velocity = v;
        if target - pos <= 0.5 { target } else { pos }
    }
}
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
#[derive(Default)]
struct Motion {
    pending_up: f32,
    spring: StickSpring,
    last: Option<Instant>,
    waiting: bool,
}
pub(super) struct Viewport {
    own_turn: Rc<Cell<Option<EntryId>>>,
    runway: Rc<Cell<f32>>,
    pub list: ListState,
    input: Rc<Cell<bool>>,
    pinned: Rc<Cell<bool>>,
    motion: Rc<Cell<Motion>>,
}
impl Default for Viewport {
    fn default() -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(400.));
        let input = Rc::new(Cell::new(false));
        let flag = input.clone();
        list.set_scroll_handler(move |_, _, _| flag.set(true));
        Self {
            list,
            own_turn: Default::default(),
            runway: Default::default(),
            input,
            pinned: Rc::new(Cell::new(true)),
            motion: Default::default(),
        }
    }
}
impl Viewport {
    // GPUI excludes list padding from max_offset_for_scrollbar.
    fn tail_gap(list: &ListState, runway: Pixels) -> Pixels {
        if runway > px(0.)
            && let Some(last) = list.bounds_for_item(list.item_count().saturating_sub(1))
        {
            return (last.bottom() + runway - list.viewport_bounds().bottom()).max(px(0.));
        }
        (list.max_offset_for_scrollbar().y + list.scroll_px_offset_for_scrollbar().y + runway)
            .max(px(0.))
    }
    pub fn gap(&self) -> Pixels {
        Self::tail_gap(&self.list, self.runway())
    }
    pub fn on_own_send(&self, id: EntryId) {
        if self.own_turn.get() == Some(id) {
            return;
        }
        self.own_turn.set(Some(id));
        self.pinned.set(true);
        self.input.set(false);
        self.motion.set(Motion::default());
        self.runway.set(0.);
    }
    pub fn runway(&self) -> Pixels {
        px(self.runway.get())
    }
    pub fn sync_from(&self, old: &[Row], new: &[Row], base: usize) {
        let Some((local, count)) = diff_rows(&old[base..], new) else {
            return;
        };
        let range = base + local.start..base + local.end;
        let anchor = (!self.following())
            .then(|| ViewportAnchor::capture(old, self.list.logical_scroll_top()))
            .flatten();
        let after = range.start + count;
        if range.len() == count {
            self.list.remeasure_items(range.clone());
        } else {
            self.list.splice(range.clone(), count);
            if let Some(top) = anchor.and_then(|v| {
                if v.fallback_ix < base {
                    return None;
                }
                let mut v = v;
                v.fallback_ix -= base;
                v.resolve(new).map(|mut top| {
                    top.item_ix += base;
                    top
                })
            }) {
                self.list.scroll_to(top);
            }
        }
        if after < new.len() + base {
            self.list.remeasure_items(after..after + 1);
        }
        if old.is_empty() {
            self.jump();
        } else if !self.following()
            && range.end == old.len()
            && old.last().map(|v| v.key) != new.last().map(|v| v.key)
        {
            let mut m = self.motion.take();
            m.waiting = true;
            self.motion.set(m);
        }
    }
    pub fn following(&self) -> bool {
        self.pinned.get() && !self.input.get()
    }
    pub fn hold(&self) {
        self.motion.set(Motion::default());
        self.pinned.set(false);
        self.input.set(false);
    }
    pub fn jump(&self) {
        self.pinned.set(true);
        self.input.set(false);
        self.motion.set(Motion::default());
        self.list.scroll_to_end();
    }
    pub(super) fn settle_history(&self) {
        if self.following() && self.own_turn.get().is_none() && !self.list.is_scrollbar_dragging() {
            self.list.scroll_to_end();
        }
    }
    pub fn away(&self) -> bool {
        !self.following() && self.gap() > px(1.)
    }
    pub fn waiting(&self) -> bool {
        let m = self.motion.take();
        let waiting = m.waiting;
        self.motion.set(m);
        waiting
    }
    pub fn defer_wheel(&self, event: &gpui::ScrollEvent) {
        let size = self.list.viewport_bounds().size;
        let dy = event.delta.pixel_delta(px(20.)).y;
        let mut m = self.motion.take();
        m.pending_up = (m.pending_up + f32::from(dy)).clamp(0., f32::from(size.height));
        self.motion.set(m);
    }
    pub fn follow(&self, rows: &[Row], held: bool, more: bool) -> impl IntoElement + use<> {
        let own = self.own_turn.clone();
        let runway = self.runway.clone();
        let anchor = own
            .get()
            .and_then(|key| rows.iter().position(|r| r.key == key));
        let list = self.list.clone();
        let pinned = self.pinned.clone();
        let input = self.input.clone();
        let motion = self.motion.clone();
        canvas(
            move |_, window, _| {
                let mut m = motion.take();
                let pos = -f32::from(list.scroll_px_offset_for_scrollbar().y);
                let distance = f32::from(Self::tail_gap(&list, px(runway.get())));
                let target = pos + distance;
                if input.replace(false) || list.is_scrollbar_dragging() {
                    // Scrolling cancels motion, not the space below the latest turn.
                    pinned.set(distance <= 0.5);
                    m.spring.reset();
                    m.last = None;
                    window.request_animation_frame();
                }
                if m.pending_up > 0. && target > 0. && !held {
                    pinned.set(false);
                    list.scroll_by(px(distance - m.pending_up));
                    m.pending_up = 0.;
                    motion.set(m);
                    window.request_animation_frame();
                    return;
                }
                if !more || held {
                    m.pending_up = 0.;
                }
                // GPUI skips every row when padding fills the resized viewport.
                // Drop stale runway so the next layout can measure the prompt again.
                let viewport = list.viewport_bounds();
                if runway.get() > 0. && px(runway.get()) >= viewport.size.height {
                    runway.set(0.);
                    motion.set(m);
                    window.request_animation_frame();
                    return;
                }
                // Zeron step_own_turn: glide to the submitted question, then let reply
                // growth consume the remaining viewport before following the tail.
                if own.get().is_some() && anchor.is_none() {
                    own.set(None);
                    runway.set(0.);
                    window.request_animation_frame();
                }
                if !held
                    && own.get().is_some()
                    && let Some(ix) = anchor
                {
                    if let (Some(prompt), Some(last)) = (
                        list.bounds_for_item(ix),
                        list.bounds_for_item(list.item_count().saturating_sub(1)),
                    ) {
                        let inset = if ix == 0 { 0. } else { 10. };
                        let remaining =
                            (f32::from(viewport.size.height - (last.bottom() - prompt.top()))
                                - inset)
                                .max(0.);
                        if (runway.replace(remaining) - remaining).abs() > 0.5 {
                            window.request_animation_frame();
                        }
                        if remaining > 0.5 && pinned.get() {
                            let error = f32::from(prompt.top() - viewport.top()) - inset;
                            if error.abs() > 0.5 {
                                let now = Instant::now();
                                let frames = m
                                    .last
                                    .map_or(1., |v| {
                                        (now - v).as_secs_f32() * 1000. / SPRING_FRAME_MS
                                    })
                                    .clamp(0.25, SPRING_MAX_CATCHUP_FRAMES);
                                let ease = 1. - 0.85_f32.powf(frames);
                                list.scroll_by(px(if error.abs() <= 1. {
                                    error
                                } else {
                                    error * ease
                                }));
                                m.last = Some(now);
                                window.request_animation_frame();
                            }
                            motion.set(m);
                            return;
                        }
                        if remaining <= 0.5 {
                            own.set(None);
                        }
                    } else if list.logical_scroll_top().item_ix > ix {
                        own.set(None);
                        runway.set(0.);
                        window.request_animation_frame();
                    }
                }
                if !held && pinned.get() && StickSpring::needs_frame(distance) {
                    let now = Instant::now();
                    let frames = m
                        .last
                        .map_or(1., |t| (now - t).as_secs_f32() * 1000. / SPRING_FRAME_MS)
                        .clamp(0.25, SPRING_MAX_CATCHUP_FRAMES);
                    m.last = Some(now);
                    let next = m.spring.step(pos, target, frames);
                    list.scroll_by(px(next - pos));
                    window.request_animation_frame();
                } else {
                    m.last = None;
                    m.spring.reset();
                }
                if pinned.get() {
                    m.waiting = false;
                }
                motion.set(m);
            },
            |_, _, _, _| {},
        )
        .absolute()
    }
}
#[cfg(test)]
mod tests {
    use super::StickSpring;
    #[test]
    fn spring_converges_to_a_fixed_target() {
        let mut spring = StickSpring::new();
        let target = 400.0;
        let mut pos = 0.0;
        let mut frames = 0;
        while pos < target && frames < 600 {
            pos = spring.step(pos, target, 1.0);
            frames += 1;
        }
        assert_eq!(pos, target, "spring must land exactly on the target");
        assert!(
            frames < 300,
            "400px should converge within 5s of frames, took {frames}"
        );
        // Once landed it stays landed (and idles out).
        for _ in 0..120 {
            pos = spring.step(pos, target, 1.0);
            assert_eq!(pos, target);
        }
        assert!(spring.is_idle(), "no residual motion at rest");
    }

    #[test]
    fn spring_never_overshoots_or_oscillates() {
        let mut spring = StickSpring::new();
        let target = 250.0;
        let mut pos = 0.0;
        let mut last = pos;
        for _ in 0..600 {
            pos = spring.step(pos, target, 1.0);
            assert!(pos <= target, "overshoot: {pos} > {target}");
            assert!(
                pos >= last - 1e-3,
                "oscillation: position moved backwards {last} -> {pos}"
            );
            last = pos;
        }
        assert_eq!(pos, target);
    }
}
