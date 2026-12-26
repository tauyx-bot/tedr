// Adapted from Sheprd c0c291e3 chat/code_block.rs (Apache-2.0). Host Ink and font size, no stripes.
//! A code block's frame, which chat messages and the Settings preview share:
//! a header with the block's name and buttons, then its rows, wrapped or
//! scrolling sideways, optionally numbered and striped. Callers make each
//! row's text and fill and the buttons; this lays them out.

use gpui::{prelude::*, *};
/// Space around the rows and between the gutter and the code.
const PAD: f32 = 14.;
const GUTTER_GAP: f32 = 10.;

/// How a block draws its rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub wrap: bool,
    pub numbers: bool,
}

/// One source line: its text element and its fill.
pub struct Row {
    pub fill: u32,
    pub text: AnyElement,
}
/// Line `number` padded to `width` digits. Code is drawn in the terminal
/// face, which is monospaced, so every number takes the same width.
pub fn line_number(number: usize, width: usize) -> String {
    format!("{number:>width$}")
}

/// The digits of the largest of `count` line numbers.
pub fn digits(count: usize) -> usize {
    count.max(1).ilog10() as usize + 1
}

/// The block's box, which the caller fills with [`header`] and [`body`].
pub fn frame(theme: &crate::Ink) -> Div {
    div()
        .debug_selector(|| "chat-code-block".into())
        .min_w_0()
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(theme.border))
        .bg(rgb(theme.surface))
        .text_color(rgb(theme.text))
        .overflow_hidden()
}

/// The bar over the rows: the block's name, or what stands in for it, then
/// its buttons in order.
pub fn header(
    theme: &crate::Ink,
    size: f32,
    name: impl IntoElement,
    buttons: impl IntoIterator<Item = AnyElement>,
) -> Div {
    div()
        .flex()
        .justify_between()
        .items_center()
        .gap(px(8.))
        .px(px(PAD))
        .py(px(6.))
        .border_b_1()
        .border_color(rgb(theme.border))
        .text_size(px(size))
        .text_color(rgb(theme.muted))
        .child(div().min_w_0().truncate().child(name))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .children(buttons),
        )
}
/// The rows, in the terminal face. Wrapped rows each carry their number;
/// unwrapped ones scroll sideways beside a gutter that stays put, which
/// lines up because each unwrapped row is exactly one line tall.
pub fn body(theme: &crate::Ink, size: f32, look: Look, rows: Vec<Row>) -> Div {
    let height = px(size * 1.5);
    let width = digits(rows.len());
    let muted = theme.muted;
    let number = move |index: usize| {
        div()
            .flex_none()
            .whitespace_nowrap()
            .pl(px(PAD))
            .pr(px(GUTTER_GAP))
            .min_h(height)
            .text_color(rgb(muted))
            .child(line_number(index + 1, width))
    };
    let text_start = if look.numbers { 0. } else { PAD };
    let base = div()
        .min_w_0()
        .py(px(PAD))
        .text_size(px(size))
        .line_height(relative(1.5))
        .font_family("Consolas");
    if look.wrap {
        return base
            .debug_selector(|| "chat-code-scroll".into())
            .flex()
            .flex_col()
            .children(rows.into_iter().enumerate().map(|(index, row)| {
                div()
                    .debug_selector(move || format!("chat-code-line-{index}"))
                    .flex()
                    .w_full()
                    .min_h(height)
                    .bg(rgb(row.fill))
                    .when(look.numbers, |line| line.child(number(index)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pl(px(text_start))
                            .pr(px(PAD))
                            .child(row.text),
                    )
            }));
    }
    let gutter = look.numbers.then(|| {
        div()
            .debug_selector(|| "chat-code-gutter".into())
            .flex_none()
            .flex()
            .flex_col()
            .children(
                rows.iter()
                    .enumerate()
                    .map(|(index, row)| number(index).bg(rgb(row.fill))),
            )
    });
    base.flex().children(gutter).child(
        div()
            .id("code-scroll")
            .debug_selector(|| "chat-code-scroll".into())
            .flex_1()
            .min_w_0()
            .map(scroll_sideways)
            .flex()
            .flex_col()
            .items_start()
            .children(rows.into_iter().enumerate().map(|(index, row)| {
                div()
                    .debug_selector(move || format!("chat-code-line-{index}"))
                    .flex_none()
                    .min_w_full()
                    .whitespace_nowrap()
                    .min_h(height)
                    .bg(rgb(row.fill))
                    .pl(px(text_start))
                    .pr(px(PAD))
                    .child(row.text)
            })),
    )
}

/// Lets a sideways-scrolling element inside the chat log scroll on the
/// horizontal axis only: a plain wheel scrolls the log alone, Shift + wheel
/// scrolls the element alone, and a diagonal trackpad swipe does both.
///
/// GPUI's `overflow_x_scroll` alone turns vertical wheel input into horizontal
/// scrolling while the log scrolls too, and `restrict_scroll_to_axis` locks a
/// trackpad gesture to one axis. Declaring both axes scrollable maps each
/// axis to itself; the vertical offset stays clamped at zero because the
/// element is as tall as its content.
pub fn scroll_sideways<E: StatefulInteractiveElement + Styled>(mut element: E) -> E {
    element.style().allow_concurrent_scroll = Some(true);
    element.overflow_scroll()
}
#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn line_numbers_share_the_widest_numbers_width() {
        assert_eq!(digits(0), 1);
        assert_eq!(digits(9), 1);
        assert_eq!(digits(10), 2);
        assert_eq!(digits(1_000), 4);
        assert_eq!(line_number(7, 3), "  7");
        assert_eq!(line_number(120, 3), "120");
    }
}
