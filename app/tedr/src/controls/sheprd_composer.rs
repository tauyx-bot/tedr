// Sheprd c0c291e3, chat/view/layout.rs and layout/bubbles.rs, Apache-2.0.
// Adapted for tedr: host palette, toolbar slots, no terminal, voice or auto-accept.
use gpui::{prelude::*, *};
use gpui_component::toolbar::Toolbar;
use tedr_theme::Palette;

pub(super) struct ComposerParts {
    pub chips: Option<Div>,
    pub draft: Div,
    pub settings: Div,
    pub send: Div,
}
impl ComposerParts {
    pub fn render(self, theme: Palette) -> Div {
        let field = div()
            .flex()
            .flex_col()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.canvas))
            .children(self.chips)
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(8.))
                    .pl(px(14.))
                    .pr(px(8.))
                    .py(px(8.))
                    .child(self.draft.flex_1().min_w_0().py(px(2.)))
                    .child(self.send),
            );
        div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(field)
            .child(
                div().flex().items_center().gap(px(6.)).px(px(4.)).child(
                    div()
                        .id("chat-settings-options")
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .map(chat_list::code_block::scroll_sideways)
                        .items_center()
                        .gap(px(6.))
                        .child(Toolbar::new("composer-tools").content(self.settings)),
                ),
            )
    }
}
