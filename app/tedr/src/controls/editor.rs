use super::*;
impl Desk {
    pub(super) fn composer_input(&self, input: &Field) -> Div {
        let host = div().w_full().min_w_0().min_h(px(24.)).child(input.clone());
        #[cfg(feature = "automation")]
        if let Some(layout) = self.layout.clone() {
            let field = input.clone();
            return host.on_children_prepainted(move |bounds, w, cx| {
                if let Some(b) = bounds.first() {
                    let f = field.read(cx);
                    layout.record(
                        "composer",
                        "textbox",
                        f.text(),
                        false,
                        f.focus.is_focused(w),
                        *b,
                        w,
                    );
                }
            });
        }
        host
    }
}
