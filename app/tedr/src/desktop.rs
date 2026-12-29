use super::*;
use crate::sidebar::{Edit, Menu};
use gpui_component::menu::ContextMenuExt;

fn risk_confirmed(answer: Option<usize>) -> bool {
    answer == Some(1)
}

fn agent_activity(s: &Session, online: bool) -> Option<&'static str> {
    use tedr_protocol::{SessionStatus::*, WriteState};
    if !online || s.approval.is_some() || s.questionnaire.is_some() {
        return None;
    }
    match s.status {
        Working => Some("正在思考…"),
        Idle | Unknown if s.write_state == WriteState::Occupied => Some("等待外部更新…"),
        _ => None,
    }
}

#[cfg(test)]
mod confirmation_tests {
    use super::risk_confirmed;

    #[test]
    fn activity_follows_execution_not_write_access() {
        use tedr_protocol::{SessionStatus::*, WriteState};
        let mut s = super::Session::default();
        for access in [WriteState::Writable, WriteState::Occupied] {
            s.write_state = access;
            s.status = Working;
            assert_eq!(super::agent_activity(&s, true), Some("正在思考…"));
            assert_eq!(super::agent_activity(&s, false), None);
            for status in [Blocked, Error, Finished] {
                s.status = status;
                assert_eq!(super::agent_activity(&s, true), None);
            }
            s.status = Idle;
            assert_eq!(
                super::agent_activity(&s, true),
                (access == WriteState::Occupied).then_some("等待外部更新…")
            );
        }
    }

    #[test]
    fn only_explicit_confirmation_runs_a_risky_action() {
        assert!(!risk_confirmed(None));
        assert!(!risk_confirmed(Some(0)));
        assert!(!risk_confirmed(Some(2)));
        assert!(risk_confirmed(Some(1)));
    }
}

impl Desk {
    pub(crate) fn confirm_risk(
        title: &str,
        detail: &str,
        action: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let answer = w.prompt(
            PromptLevel::Warning,
            title,
            Some(detail),
            &[PromptButton::cancel("取消"), PromptButton::new(action)],
            cx,
        );
        cx.spawn_in(w, async move |desk, cx| {
            if risk_confirmed(answer.await.ok()) {
                let _ = desk.update_in(cx, run);
            }
        })
        .detach();
    }

    pub(crate) fn is_home(&self) -> bool {
        self.nav.home || self.state.current.is_none()
    }

    pub(crate) fn body_width(&self, window: &Window) -> f32 {
        let available = f32::from(window.viewport_size().width)
            - self.right_width(window)
            - if self.nav.collapsed || self.hide_left(window) {
                0.
            } else {
                ui::SIDEBAR
            };
        (available * 0.68)
            .clamp(680., ui::CONTENT_MAX)
            .min((available - 64.).max(280.))
    }
    pub(crate) fn show_session(&mut self, machine: &str, id: &str, cx: &mut Context<Self>) {
        if self.state.machine.as_deref() != Some(machine) {
            return;
        }
        self.nav.pending = Some((machine.into(), id.into()));
        self.sync(cx);
    }
    pub(super) fn sync_page(&mut self, cx: &mut Context<Self>) {
        if self.nav.home
            && self.state.project.is_none()
            && !self
                .state
                .machine
                .as_ref()
                .is_some_and(|m| self.controls.busy(&(m.clone(), "new:".into())))
        {
            self.state.project = self.state.projects().into_iter().next();
        }
        if let Some((machine, id)) = &self.nav.pending
            && self
                .state
                .sessions
                .iter()
                .any(|s| s.id == *id && s.machine_id == *machine)
        {
            let (machine, id) = (machine.clone(), id.clone());
            self.bind_chat(&machine, &id, cx);
            self.state.choose(&machine, Some(&id), None);
            self.nav.home = false;
            self.nav.pending = None;
            self.nav.menu = Menu::None;
            self.save_preferences();
        }
        if self.nav.home {
            self.state.current = None;
        }
    }
    pub(super) fn new_page(
        &mut self,
        project: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reader.update(cx, |v, cx| v.remember_chat(cx));
        self.nav.home = true;
        self.nav.pending = None;
        self.nav.menu = Menu::None;
        self.state.current = None;
        self.state.project = project;
        self.state.touched = true;
        self.save_preferences();
        self.sync(cx);
        if let Some(field) = &self.input {
            w.focus(&field.read(cx).focus.clone(), cx);
        }
    }
    pub(super) fn tracked(
        &self,
        el: Div,
        _id: impl Into<String>,
        _role: &'static str,
        _text: impl Into<String>,
        _selected: bool,
    ) -> Div {
        #[cfg(feature = "automation")]
        if let Some(layout) = &self.layout {
            return el.child(layout.probe(_id.into(), _role, _text.into(), _selected));
        }
        el
    }
    fn header(&self, s: &Session, cx: &mut Context<Self>) -> Div {
        let title = self.display_title(s);
        let id = s.id.clone();
        let edit = id.clone();
        let header = self
            .tracked(div(), "header", "heading", title.clone(), false)
            .flex()
            .flex_none()
            .h(px(48.))
            .items_center()
            .gap_3()
            .px(px(22.))
            .children(
                self.nav
                    .collapsed
                    .then(|| self.nav_icon("sidebar-toggle", "panel-left", "切换侧栏", cx)),
            );
        if matches!(&self.nav.edit, Some((Edit::Session(target), _)) if target == &s.id) {
            return header.child(self.rename_editor(cx));
        }
        header
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title)
                    .id("session-title")
                    .on_click(cx.listener(move |d, e: &ClickEvent, w, cx| {
                        if e.click_count() == 2 {
                            d.edit_nav(Edit::Session(edit.clone()), w, cx);
                        }
                    }))
                    .context_menu(self.topic_menu(s, cx)),
            )
            .children(
                agent_activity(s, crate::controls::online(&self.state, &s.machine_id)).map(
                    |label| {
                        self.tracked(div(), "agent-activity", "status", label, false)
                            .flex_none()
                            .text_size(px(13.))
                            .text_color(rgb(self.p.muted))
                            .child(label)
                    },
                ),
            )
            .children(self.task_badge(cx))
            .child(self.nav_icon("right-toggle", "panel-right", "子任务与旁聊", cx))
    }
}

impl Render for Desk {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "automation")]
        if let Some(layout) = &self.layout {
            layout.begin();
        }
        let p = self.p;
        let home = self.is_home();
        if let Some((Edit::Session(target), _)) = &self.nav.edit
            && (home || self.state.current.as_ref().is_none_or(|s| &s.id != target))
        {
            self.nav.edit = None;
        }
        if self.settings.open {
            return self.settings_page(cx);
        }
        if window.is_window_active() {
            self.mark_read(cx);
        }
        let request = self
            .state
            .current
            .as_ref()
            .filter(|s| !home && (s.questionnaire.is_some() || s.approval.is_some()));
        let next = request.map(|s| (s.machine_id.clone(), s.id.clone()));
        if let Some(previous) = self.controls.takeover.take()
            && next.is_none()
            && !home
            && self.nav.edit.is_none()
            && self.state.current.as_ref().is_some_and(|s| {
                s.machine_id == previous.0
                    && s.id == previous.1
                    && s.write_state == tedr_protocol::WriteState::Writable
            })
            && let Some(input) = &self.input
        {
            window.focus(&input.read(cx).focus.clone(), cx);
        }
        self.controls.takeover = next;
        if self.controls.takeover.is_none()
            && self.nav.edit.is_none()
            && let Some(input) = &self.input
            && self.controls.last_editor != Some(input.entity_id())
        {
            self.controls.last_editor = Some(input.entity_id());
            window.focus(&input.read(cx).focus.clone(), cx);
        }
        let dock = self.body_width(window) + 2. * ui::INSET;
        self.sync_model_menu(window, cx);
        let mut main = self
            .tracked(div(), "main", "main", "", false)
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(rgb(p.canvas));
        if home && !self.reader.read(cx).engaging() {
            if self.nav.collapsed {
                main = main.child(div().absolute().top_3().left_4().child(self.nav_icon(
                    "sidebar-toggle",
                    "panel-left",
                    "展开侧栏",
                    cx,
                )));
            }
            let title = "tedr";
            main = main.items_center().justify_center().pb(px(44.)).child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(dock))
                    .max_w_full()
                    .items_center()
                    .child(
                        self.tracked(div(), "welcome", "heading", title, false)
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(img("icons/tedr.svg").size(px(39.)))
                            .mb(px(24.))
                            .text_size(px(28.))
                            .line_height(px(36.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(self.composer(window, cx)),
            );
        } else {
            if let Some(s) = &self.state.current {
                main = main.child(self.header(s, cx));
            } else if self.nav.collapsed {
                main = main.child(div().pl_4().pt_3().child(self.nav_icon(
                    "sidebar-toggle",
                    "panel-left",
                    "展开侧栏",
                    cx,
                )));
            }
            let center = || div().flex_1().min_h_0().overflow_hidden();
            if self.reader.read(cx).present() {
                main = main.child(
                    self.tracked(center(), "timeline", "list", "", false)
                        .child(self.reader.clone()),
                );
            } else {
                let hint = if self
                    .state
                    .current
                    .as_ref()
                    .is_some_and(|s| s.status == tedr_protocol::SessionStatus::Finished)
                {
                    "会话已结束"
                } else if self
                    .state
                    .data
                    .machines
                    .iter()
                    .any(|m| Some(&m.id) == self.state.machine.as_ref() && !m.online)
                {
                    "机器离线，等待重新连接"
                } else if self.state.link == Link::Offline {
                    "连接已断开，正在重连…"
                } else {
                    ""
                };
                main = main.child(
                    center()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(rgb(p.muted))
                        .child(hint),
                );
            }
            main = main.child(
                div()
                    .flex()
                    .flex_none()
                    .justify_center()
                    .pt(px(8.))
                    .pb(px(20.))
                    .child(
                        div()
                            .w(px(dock))
                            .max_w_full()
                            .child(self.composer(window, cx)),
                    ),
            );
        }
        let warning = match self.state.link {
            Link::Offline => Some("连接已断开，正在重连…"),
            Link::Incompatible => Some("请重新启动 tedr"),
            _ if self.preference_error => Some("无法保存偏好"),
            _ if self.restore.failed => Some("草稿未保存"),
            _ => None,
        };
        if let Some(warning) = warning {
            main = main.child(
                div()
                    .absolute()
                    .right_6()
                    .top_2()
                    .text_color(rgb(p.warning))
                    .child(crate::diagnostic("connection-warning", warning)),
            );
        }
        let mut root = div()
            .flex()
            .size_full()
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .text_size(px(f32::from(self.state.font)))
            .line_height(px(ui::LINE * f32::from(self.state.font) / ui::BODY));
        if !self.nav.collapsed && !self.hide_left(window) {
            root = root.child(self.sidebar(cx));
        }
        root.child(main)
            .on_drag_move::<right::Resize>(cx.listener(Self::resize_right))
            .on_drop::<right::Resize>(cx.listener(|d, _, _, _| d.save_preferences()))
            .on_key_down(cx.listener(|d, e: &KeyDownEvent, w, cx| {
                let mods = e.keystroke.modifiers;
                if mods.control
                    && !mods.shift
                    && !mods.alt
                    && e.keystroke.key == "r"
                    && !d.is_home()
                    && d.nav.edit.is_none()
                    && !d.reader_overlay(cx)
                    && !d.input.as_ref().is_some_and(|f| f.read(cx).is_composing())
                {
                    d.toggle_right(w, cx);
                    cx.stop_propagation();
                    w.prevent_default();
                }
            }))
            .children(self.right_panel(window, cx))
            .children(self.project_dialog(cx))
            .children(self.search_dialog(cx))
            .capture_key_down(cx.listener(|d, e: &KeyDownEvent, w, cx| {
                if d.right_focused(w, cx)
                    || d.input.as_ref().is_some_and(|f| f.read(cx).is_composing())
                    || d.reader.read(cx).preview_open()
                    || d.model_keydown(e, w, cx)
                {
                    return;
                }
                if d.state
                    .current
                    .as_ref()
                    .is_some_and(|s| s.questionnaire.is_some())
                {
                    return;
                }
                let mods = e.keystroke.modifiers;
                if d.nav.edit.is_none() && d.reader.update(cx, |v, cx| v.chat_find_key(e, w, cx)) {
                    return;
                }
                if mods.control && !mods.alt && d.nav.edit.is_none() {
                    match (e.keystroke.key.as_str(), mods.shift) {
                        ("k", false) => d.edit_nav(Edit::Search, w, cx),
                        (",", false) => d.open_settings(0, cx),
                        ("n", true) => d.edit_nav(Edit::Add, w, cx),
                        ("n", false) => d.new_page(
                            d.state
                                .current
                                .as_ref()
                                .map(|s| s.cwd.clone())
                                .or_else(|| d.state.project.clone()),
                            w,
                            cx,
                        ),
                        ("b", false) => {
                            d.nav.collapsed = !d.nav.collapsed;
                            d.save_preferences();
                            cx.notify();
                        }
                        ("c", true) => d.reader.update(cx, |v, cx| v.copy_last_answer(cx)),
                        _ => return,
                    }
                    cx.stop_propagation();
                    w.prevent_default();
                } else if matches!(d.nav.edit, Some((Edit::Add, _))) && e.keystroke.key == "escape"
                {
                    d.nav.edit = None;
                    d.nav.error = None;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
    }
}
