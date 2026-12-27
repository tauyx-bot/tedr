use super::*;
impl Desk {
    pub(super) fn matches(&self, s: &Session, cx: &App) -> bool {
        if self.nav.filter.is_some_and(|a| a != s.agent) {
            return false;
        }
        if let Some((Edit::Search, field)) = &self.nav.edit {
            let q = field.read(cx).value().trim().to_lowercase();
            return self.display_title(s).to_lowercase().contains(&q)
                || s.cwd.to_lowercase().contains(&q);
        }
        true
    }
    pub(super) fn filter_menu(&self, cx: &mut Context<Self>) -> Div {
        let mut menu = div().flex().gap_1().text_size(px(13.));
        for (value, name) in [
            (None, "全部 Agent"),
            (Some("codex"), "Codex"),
            (Some("pi"), "Pi"),
            (Some("cursor"), "Cursor"),
        ] {
            menu = menu.child(
                self.item(
                    format!("filter:{}", value.unwrap_or("all")),
                    name.into(),
                    self.nav.filter == value,
                )
                .on_click(cx.listener(move |desk, _, _, cx| {
                    desk.nav.filter = value;
                    desk.nav.search_cursor = 0;
                    desk.nav.search_scroll.scroll_to_item(0);
                    desk.nav.menu = Menu::None;
                    cx.notify();
                })),
            );
        }
        menu
    }
    pub(super) fn finish_search(&mut self, key: Option<DraftKey>, w: &mut Window, cx: &mut Context<Self>) {
        self.nav.edit = None;
        self.nav.filter = None;
        if let Some((mid, id)) = key {
            self.nav.from_tree = false;
            if let Some(tree) = &self.nav.tree {
                tree.update(cx, |t, cx| t.set_selected_index(None, cx));
            }
            self.nav.home = false;
            self.nav.pending = None;
            self.state.choose(&mid, Some(&id), None);
            self.sync(cx);
            self.save_preferences();
        }
        if let Some(field) = &self.input {
            w.focus(&field.read(cx).focus.clone(), cx);
        }
        cx.notify();
    }
    pub(crate) fn search_dialog(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (Edit::Search, field) = self.nav.edit.as_ref()? else {
            return None;
        };
        let mut list = div()
            .id("search-results")
            .track_scroll(&self.nav.search_scroll)
            .max_h(px(320.))
            .overflow_y_scroll();
        let mut keys = Vec::new();
        for (i, s) in self
            .state
            .sessions
            .iter()
            .filter(|s| self.matches(s, cx))
            .enumerate()
        {
            let key = (s.machine_id.clone(), s.id.clone());
            keys.push(key.clone());
            let id = format!("search-result:{i}");
            let title = self.display_title(s);
            let selected = i == self.nav.search_cursor;
            list = list.child(
                ListItem::new(SharedString::from(id.clone()))
                    .selected(selected)
                    .child(
                        self.tracked(div(), id, "button", title.clone(), selected)
                            .flex()
                            .items_center()
                            .gap_2()
                            .w_full()
                            .py_1()
                            .child(
                                Icon::default()
                                    .path(crate::agent_icon(&s.agent))
                                    .size(px(16.)),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(title))
                            .child(
                                div()
                                    .max_w(px(180.))
                                    .truncate()
                                    .text_size(px(13.))
                                    .text_color(rgb(self.p.muted))
                                    .child(self.project_name(&s.cwd)),
                            ),
                    )
                    .on_click(cx.listener(move |desk, _, w, cx| {
                        desk.finish_search(Some(key.clone()), w, cx)
                    })),
            );
        }
        if keys.is_empty() {
            list = list.child(
                div()
                    .p_4()
                    .text_color(rgb(self.p.muted))
                    .child("没有匹配的会话"),
            );
        }
        let panel = div()
            .id("session-search")
            .w(px(560.))
            .max_w_full()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .rounded_lg()
            .shadow_lg()
            .bg(rgb(self.p.canvas))
            .on_mouse_down_out(cx.listener(|d, _, w, cx| d.finish_search(None, w, cx)))
            .capture_key_down(cx.listener(move |d, e: &KeyDownEvent, w, cx| {
                if d.nav
                    .edit
                    .as_ref()
                    .is_some_and(|(_, f)| f.read(cx).is_composing())
                {
                    return;
                }
                let i = d.nav.search_cursor;
                match e.keystroke.key.as_str() {
                    "escape" => d.finish_search(None, w, cx),
                    "enter" => {
                        if let Some(key) = keys.get(i) {
                            d.finish_search(Some(key.clone()), w, cx)
                        }
                    }
                    "up" | "down" => {
                        d.nav.search_cursor = if e.keystroke.key == "up" {
                            i.saturating_sub(1)
                        } else {
                            (i + 1).min(keys.len().saturating_sub(1))
                        };
                        d.nav.search_scroll.scroll_to_item(d.nav.search_cursor);
                    }
                    _ => return,
                }
                cx.stop_propagation();
                w.prevent_default();
                cx.notify();
            }))
            .child(
                self.tracked(
                    div(),
                    "nav-input",
                    "textbox",
                    field.read(cx).value().to_string(),
                    false,
                )
                .child(
                    Input::new(field)
                        .appearance(false)
                        .bordered(false)
                        .focus_bordered(false)
                        .prefix(Icon::new(Glyph::Search)),
                ),
            )
            .child(div().h(px(1.)).bg(rgb(self.p.border)))
            .child(self.filter_menu(cx))
            .child(list);
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(112.))
                .bg(rgba(0x10182830))
                .child(panel),
        )
    }
}
