//! Sheprd chat/view/layout/timeline.rs. The host supplies the role icon and status ink.
use gpui::{prelude::*, *};
const GUTTER: f32 = 22.;
const SPACING: f32 = 8.;
// Sheprd config/chat.rs DEFAULT_MAX_WIDTH.
const MAX_WIDTH: f32 = 800.;
pub struct Timeline {
    pub previous: bool,
    pub next: bool,
    pub line: u32,
    pub dot: u32,
    pub filled: bool,
    pub surface: u32,
    pub text: f32,
}
impl Timeline {
    pub fn row(
        self,
        id: u64,
        speaker: Option<(&'static str, AnyElement)>,
        content: Div,
    ) -> Stateful<Div> {
        let Self {
            previous,
            next,
            line,
            dot,
            filled,
            surface,
            text,
        } = self;
        let line = rgb(line);
        let label = speaker.as_ref().map(|(name, _)| {
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(text))
                .child(*name)
        });
        let mark = if let Some((_, icon)) = speaker {
            div()
                .flex_none()
                .size(px(GUTTER))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(line)
                .bg(rgb(surface))
                .child(icon)
        } else {
            div()
                .flex_none()
                .h(px(text * 1.5))
                .flex()
                .items_center()
                .child(
                    div()
                        .size(px(8.))
                        .rounded_full()
                        .border_2()
                        .border_color(rgb(dot))
                        .when(filled, |d| d.bg(rgb(dot))),
                )
        };
        let gutter = div()
            .flex_none()
            .w(px(GUTTER))
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w(px(1.))
                    .h(px(SPACING))
                    .when(previous, |segment| segment.bg(line)),
            )
            .child(mark)
            .child(
                div()
                    .flex_1()
                    .w(px(1.))
                    .when(next, |segment| segment.bg(line)),
            );

        div()
            .id(("chat-entry", id))
            .w_full()
            .max_w(px(MAX_WIDTH))
            .flex()
            .px(px(12.))
            .min_w_0()
            .child(gutter)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .pl(px(10.))
                    .pt(px(SPACING))
                    .pb(px(2.))
                    .children(label)
                    .child(content),
            )
    }
}
