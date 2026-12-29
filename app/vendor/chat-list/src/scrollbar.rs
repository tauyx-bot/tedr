//! The chat's scrollbar: a thumb along the conversation's right edge, drawn
//! as every scrollbar in the app is, which shows where the conversation sits
//! and how much of it shows, and drags it. Its track runs from the entries'
//! top to the bottom of the chat's column, past the composer, so at the end
//! of a conversation the thumb rests at the bottom of the pane. Entries are
//! measured as they lay out, so its size settles as the conversation scrolls.

use gpui::{prelude::*, *};
const MIN_THUMB: f32 = 24.;
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Thumb {
    pub(crate) left: f32,
    pub(crate) width: f32,
}

impl Thumb {
    /// The thumb for a strip `viewport` wide that scrolls `max` further,
    /// scrolled `scrolled` of the way; none when its tabs fit.
    pub(crate) fn of(viewport: f32, max: f32, scrolled: f32) -> Option<Self> {
        if viewport <= 0. || max < 0.5 {
            return None;
        }
        let width =
            (viewport * viewport / (viewport + max)).clamp(MIN_THUMB.min(viewport), viewport);
        let left = (scrolled / max).clamp(0., 1.) * (viewport - width);
        Some(Self { left, width })
    }

    /// How far a strip scrolls with this thumb moved to `left`.
    pub(crate) fn scrolled_at(self, viewport: f32, max: f32, left: f32) -> f32 {
        let travel = viewport - self.width;
        if travel <= 0. {
            return 0.;
        }
        (left / travel).clamp(0., 1.) * max
    }
}

use std::{cell::Cell, rc::Rc};

/// How far above the column's bottom the track stops.
const BOTTOM: f32 = 4.;

/// The pointer's hold on a chat's thumb, and the column its track runs
/// down as it last laid out.
#[derive(Default)]
pub struct Hold {
    /// Where the pointer holds the thumb, from its top.
    grab: Rc<Cell<f32>>,
    column: Rc<Cell<Bounds<Pixels>>>,
}

/// What a chat's thumb drags: the chat's pane.
#[derive(Clone, Debug)]
struct ChatThumb(Rc<Cell<f32>>);

/// Where a chat's thumb sits on its track, as the list and the column last
/// laid out.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Track {
    thumb: Thumb,
    /// The track's top in the window, and its length.
    top: f32,
    length: f32,
    /// How far the list scrolls.
    max: f32,
}

/// The track for `list` in `column`; none while it all fits. The thumb's
/// share and place are the list's, stretched over the longer track.
fn track(list: &ListState, column: Bounds<Pixels>) -> Option<Track> {
    let viewport = list.viewport_bounds();
    let height = f32::from(viewport.size.height);
    let max = f32::from(list.max_offset_for_scrollbar().y);
    let thumb = Thumb::of(
        height,
        max,
        -f32::from(list.scroll_px_offset_for_scrollbar().y),
    )?;
    let top = f32::from(viewport.top());
    // A column not yet laid out leaves the track the list's own height.
    let length = (f32::from(column.bottom()) - BOTTOM - top).max(height);
    let scale = length / height;
    Some(Track {
        thumb: Thumb {
            left: thumb.left * scale,
            width: thumb.width * scale,
        },
        top,
        length,
        max,
    })
}

/// Draws again when the list or the column, laid out after the thumb was
/// placed, moved it: the first frame, a resize, a streamed reply, the
/// composer growing, or rows measured on the way. It also records where the
/// column lays out.
fn keep_current(
    list: ListState,
    column: Rc<Cell<Bounds<Pixels>>>,
    drawn: Option<Track>,
) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            column.set(bounds);
            if track(&list, bounds) != drawn {
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

impl Hold {
    pub fn area(
        &self,
        list: &ListState,
        glide: &crate::glide::Glide,
        mut body: Div,
        muted: u32,
    ) -> Div {
        let column = self.column.clone();
        let drawn = track(list, column.get());
        body = body.child(keep_current(list.clone(), column.clone(), drawn));
        let Some(track_now) = drawn else { return body };
        let thumb = track_now.thumb;
        let grab = self.grab.clone();
        let grip = div()
            .id("chat-thumb")
            .absolute()
            .right_0()
            .top(px(thumb.left))
            .w_full()
            .h(px(thumb.width))
            .block_mouse_except_scroll()
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                cx.stop_propagation();
                grab.set(f32::from(event.position.y) - track_now.top - thumb.left);
            })
            .on_drag(ChatThumb(self.grab.clone()), |_, _, _, cx| {
                cx.new(|_| EmptyView)
            })
            .child(
                div()
                    .absolute()
                    .right(px(2.))
                    .h_full()
                    .w(px(4.))
                    .rounded_full()
                    .bg(rgba((muted << 8) | 0x80))
                    .group_hover("chat-scroll", |d| d.w(px(8.)).bg(rgba((muted << 8) | 0xc0))),
            );
        let list = list.clone();
        let grab = self.grab.clone();
        let scrolled = glide.scroll_signal();
        body.child(
            div()
                .group("chat-scroll")
                .absolute()
                .right_0()
                .top(px(track_now.top - f32::from(column.get().top())))
                .w(px(14.))
                .h(px(track_now.length))
                .child(grip),
        )
        .on_drag_move(move |event: &DragMoveEvent<ChatThumb>, window, cx| {
            if !Rc::ptr_eq(&event.drag(cx).0, &grab) {
                return;
            }
            let Some(track) = track(&list, column.get()) else {
                return;
            };
            let top = f32::from(event.event.position.y) - track.top - grab.get();
            let distance = track.thumb.scrolled_at(track.length, track.max, top);
            let offset = list.scroll_px_offset_for_scrollbar();
            if (f32::from(offset.y) + distance).abs() >= 0.5 {
                list.set_offset_from_scrollbar(point(offset.x, px(-distance)));
                scrolled.set(true);
                window.refresh();
            }
        })
    }
}
