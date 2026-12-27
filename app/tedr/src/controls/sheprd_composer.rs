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
        div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .rounded(px(tedr_theme::PANEL_RADIUS))
            .shadow_sm()
            .gap(px(12.))
            .pt(px(8.))
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.canvas))
            .children(self.chips)
            .child(
                self.draft
                    .min_w_0()
                    .px(px(tedr_theme::INSET))
                    .pt_1()
                    .min_h(px(52.)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .pb(px(9.))
                    .child(
                        div()
                            .id("chat-settings-options")
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .map(chat_list::code_block::scroll_sideways)
                            .items_center()
                            .gap(px(6.))
                            .child(Toolbar::new("composer-tools").content(self.settings)),
                    )
                    .child(self.send),
            )
    }
}
