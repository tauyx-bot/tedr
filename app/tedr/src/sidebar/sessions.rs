use super::*;
impl Desk {
    pub(super) fn session_row(
        &self,
        s: &Session,
        in_tree: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let title = self.display_title(s);
        let mid = s.machine_id.clone();
        let id = s.id.clone();
        let active = self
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
        let full_title = title.clone();
        let star = self.nav.pin_rank(s).map(|_| {
            let target = (mid.clone(), id.clone());
            let button = format!("unpin:{mid}:{id}");
            self.tracked(div(), button.clone(), "button", "取消置顶", false)
                .size(px(26.))
                .flex_none()
                .child(
                    Button::new(SharedString::from(button))
                        .ghost()
                        .size(px(26.))
                        .icon(
                            Icon::new(Glyph::StarFill)
                                .size(px(14.))
                                .text_color(rgb(0xc38b26)),
                        )
                        .tooltip("取消置顶")
                        .on_click(cx.listener(move |d, _, _, cx| {
                            cx.stop_propagation();
                            d.set_pinned(target.clone(), false, cx);
                        })),
                )
        });
        let item = div()
            .id(SharedString::from(key.clone()))
            .cursor_pointer()
            .flex()
            .h(px(31.))
            .w_full()
            .items_center()
            .rounded(px(10.))
            .pl(px(if in_tree { 31. } else { 8. }))
            .pr_2()
            .text_size(px(14.))
            .text_color(rgb(if active { 0x303033 } else { 0x555559 }))
            .bg(rgb(if active { 0xebebec } else { 0xf9f9f9 }))
            .hover(move |s| s.bg(rgb(if active { 0xebebec } else { 0xefeff0 })))
            .child(
                svg()
                    .path(crate::agent_icon(&s.agent))
                    .size(px(14.))
                    .flex_none()
                    .mr(px(7.))
                    .text_color(rgb(0x626265)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(title.clone())
                    .id("row-title")
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(full_title.clone()).build(w, cx)
                    }),
            )
            .children(self.session_marker(s, "sidebar"))
            .children(star)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.nav.home = false;
                this.nav.pending = None;
                this.nav.menu = Menu::None;
                this.state.choose(&mid, Some(&id), None);
                this.sync(cx);
                this.save_preferences();
            }));
        self.tracked(div(), key, "button", title, active)
            .flex_none()
            .w_full()
            .child(item.context_menu(self.topic_menu(s, cx)))
    }
    pub(crate) fn display_title(&self, s: &Session) -> String {
        self.nav
            .titles
            .iter()
            .find(|(m, id, _)| m == &s.machine_id && id == &s.id)
            .map(|(_, _, name)| name.clone())
            .unwrap_or_else(|| display_text(&s.title))
    }
}

fn display_text(raw: &str) -> String {
    use pulldown_cmark::{Event, Parser};
    let mut out = String::new();
    for event in Parser::new(raw) {
        match event {
            Event::Text(s) | Event::Code(s) | Event::InlineHtml(s) | Event::Html(s) => {
                out.push_str(&s)
            }
            Event::SoftBreak | Event::HardBreak | Event::End(pulldown_cmark::TagEnd::Paragraph) => {
                out.push(' ')
            }
            _ => {}
        }
    }
    let line = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        let raw = raw.trim();
        if raw.is_empty() {
            "未命名会话".into()
        } else {
            raw.into()
        }
    } else {
        line
    }
}
#[cfg(test)]
mod tests {
    use super::display_text;
    #[test]
    fn activity_tracks_execution_and_ownership() {
        use crate::sidebar::{Marker, activity};
        use tedr_protocol::{Session, SessionStatus::*, WriteState, timeline::TurnStatus};
        for _ in 0..3 {
            let mut local = Session {
                status: Working,
                write_state: WriteState::Writable,
                ..Default::default()
            };
            let mut remote = Session {
                status: Unknown,
                write_state: WriteState::Occupied,
                ..Default::default()
            };
            assert_eq!(activity(&remote, true), Some(Marker::Occupied));
            remote.external_turn = Some(tedr_protocol::ExternalTurn {
                id: "native".into(),
                status: TurnStatus::Running,
            });
            assert_eq!(activity(&remote, true), Some(Marker::External));
            assert_eq!(activity(&local, true), Some(Marker::Local));
            assert_eq!(activity(&remote, false), None);
            assert_eq!(activity(&local, false), None);
            local.status = Blocked;
            assert_eq!(activity(&local, true), Some(Marker::Pending));
            local.status = Error;
            assert_eq!(activity(&local, true), Some(Marker::Failed));
            local.status = Idle;
            assert_eq!(activity(&local, true), None);
            remote.questionnaire = Some(tedr_protocol::Questionnaire {
                id: "ask".into(),
                questions: vec![],
            });
            assert_eq!(activity(&remote, true), Some(Marker::Pending));
            remote.questionnaire = None;
            for status in [TurnStatus::Completed, TurnStatus::Interrupted] {
                remote.external_turn.as_mut().unwrap().status = status;
                assert_eq!(activity(&remote, true), Some(Marker::Occupied));
            }
            remote.external_turn.as_mut().unwrap().status = TurnStatus::Failed;
            assert_eq!(activity(&remote, true), Some(Marker::Failed));
        }
    }
    #[test]
    fn native_title_as_plain_text() {
        assert_eq!(
            display_text("&#x20;`sheprd-acp` 还有哪些组件"),
            "sheprd-acp 还有哪些组件"
        );
        assert_eq!(
            display_text("[项目](https://example.org)\n **说明**"),
            "项目 说明"
        );
    }
}
