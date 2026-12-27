use super::*;
impl Desk {
    pub(super) fn session_row(
        &self,
        s: &Session,
        in_tree: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = self.p;
        let title = self.display_title(s);
        let mid = s.machine_id.clone();
        let id = s.id.clone();
        let active = self.nav.from_tree == in_tree
            && self
                .state
                .current
                .as_ref()
                .is_some_and(|v| v.id == id && v.machine_id == mid);
        let key = format!(
            "{}:{mid}:{id}",
            if in_tree {
                "project-session"
            } else {
                "session"
            }
        );
        let symbol = match s.agent.as_str() {
            "pi" => "pi",
            "cursor" => "cursor",
            _ => "codex",
        };
        let (right, color) = status_dot(&s.status, p);
        let item = ListItem::new(SharedString::from(key.clone()))
            .selected(active)
            .child(
                div()
                    .flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(icon(symbol, 14., p.muted))
                    .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(color))
                            .child(right.to_owned()),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.nav.from_tree = in_tree;
                this.nav.home = false;
                this.nav.pending = None;
                this.nav.menu = Menu::None;
                this.state.choose(&mid, Some(&id), None);
                this.sync(cx);
                this.save_preferences();
            }));
        self.tracked(div(), key, "button", title, active)
            .pl(px(if in_tree { 16. } else { 0. }))
            .child(item)
    }
    pub(crate) fn display_title(&self, s: &Session) -> String {
        self.nav
            .titles
            .iter()
            .find(|(m, id, _)| m == &s.machine_id && id == &s.id)
            .map(|(_, _, name)| name)
            .unwrap_or(&s.title)
            .clone()
    }
}
