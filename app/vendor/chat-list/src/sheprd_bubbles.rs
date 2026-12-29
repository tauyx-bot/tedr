//! Sheprd chat/view/layout/{bubbles.rs, ../layout.rs}: Bubbles and bubble_row.
use gpui::{prelude::*, *};

pub fn bubble(content: Div, fill: u32) -> Div {
    div()
        .max_w(relative(0.8))
        .min_w_0()
        .px(px(7. * 1.4))
        .py(px(7.))
        .rounded(px(10.))
        .bg(rgb(fill))
        .child(content)
}

pub fn row(id: u64, starts_group: bool, content: Div) -> Stateful<Div> {
    div()
        .id(("chat-entry", id))
        .group("chat-entry")
        .w_full()
        .max_w(px(800.))
        .min_w_0()
        .px(px(16.))
        .pt(px(if starts_group { 18. } else { 6. }))
        .pb(px(2.))
        .child(content)
}
