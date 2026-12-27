use super::*;
impl Desk {
    pub(super) fn font_row(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .px_1()
            .child(self.button("font-down", "−", self.state.font > 13, cx))
            .child(
                self.tracked(
                    div(),
                    "font-size",
                    "status",
                    self.state.font.to_string(),
                    false,
                )
                .child(format!("字号 {}", self.state.font)),
            )
            .child(self.button("font-up", "+", self.state.font < 18, cx))
    }
}
