use super::*;
use crate::sidebar::Menu;
use gpui_component::alert::Alert;

impl Desk {
    pub(crate) fn is_home(&self) -> bool {
        self.nav.home || self.state.current.is_none()
    }

    pub(crate) fn body_width(&self, window: &Window) -> f32 {
        let available = f32::from(window.viewport_size().width)
            - if self.nav.collapsed { 0. } else { ui::SIDEBAR };
        (available * 0.64)
            .round()
            .clamp(680., 880.)
            .min((available - 64.).max(0.))
    }
    pub(crate) fn show_session(&mut self, machine: &str, id: &str, cx: &mut Context<Self>) {
        if self.state.machine.as_deref() != Some(machine) {
            return;
        }
        self.nav.pending = Some((machine.into(), id.into()));
        self.sync(cx);
    }
    pub(super) fn sync_page(&mut self) {
        if self.nav.home
            && self.state.project.is_none()
            && !self
                .state
                .machine
                .as_ref()
                .is_some_and(|m| self.controls.busy(&(m.clone(), "new:".into())))
        {
            self.state.project = self
                .state
                .sessions
                .first()
                .map(|s| s.cwd.clone())
                .filter(|s| !s.is_empty());
        }
        if let Some((machine, id)) = &self.nav.pending
            && self
                .state
                .sessions
                .iter()
                .any(|s| s.id == *id && s.machine_id == *machine)
        {
            self.state.choose(machine, Some(id), None);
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
        let p = self.p;
        let title = self.display_title(s);
        let (status, color) = match s.status.as_str() {
            "blocked" => ("等待处理", p.warning),
            "working" => ("处理中", p.accent),
            "error" => ("出错", p.warning),
            "finished" => ("已结束", p.muted),
            _ => ("", p.muted),
        };
        self.tracked(div(), "header", "heading", title.clone(), false)
            .flex()
            .flex_none()
            .h(px(48.))
            .items_center()
            .gap_3()
            .px(px(22.))
            .border_b_1()
            .border_color(rgb(p.border))
            .child(self.nav_icon("sidebar-toggle", "panel-left", "切换侧栏", cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(15.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .child(
                self.tracked(
                    div().flex().items_center().gap_1().min_w(px(1.)).h(px(22.)),
                    "session-status",
                    "status",
                    s.status.clone(),
                    false,
                )
                .text_color(rgb(color))
                .text_size(px(12.))
                .children((s.status == "working").then(gpui_component::spinner::Spinner::new))
                .child(status),
            )
            .child(
                gpui_component::toolbar::Toolbar::new("session-tools").content(self.nav_icon(
                    "session-more",
                    "ellipsis",
                    "会话选项",
                    cx,
                )),
            )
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
        let dock = self.body_width(window) + 32.;
        let mut main = self
            .tracked(div(), "main", "main", "", false)
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full();
        if home {
            if self.nav.collapsed {
                main = main.child(div().absolute().top_3().left_4().child(self.nav_icon(
                    "sidebar-toggle",
                    "panel-left",
                    "展开侧栏",
                    cx,
                )));
            }
            let title = if self.nav.pending.is_some() || self.state.link == Link::Waiting {
                "正在连接…"
            } else {
                "今天想完成什么？"
            };
            main = main.items_center().justify_center().child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(dock))
                    .max_w_full()
                    .items_center()
                    .child(
                        self.tracked(div(), "welcome", "heading", title, false)
                            .mb(px(10.))
                            .text_size(px(26.))
                            .line_height(px(36.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(self.composer(cx)),
            );
        } else {
            if let Some(s) = &self.state.current {
                main = main.child(self.header(s, cx));
            }
            let center = || div().flex_1().min_h_0().overflow_hidden();
            if let Some(body) = self.chat_body(window, cx) {
                main = main.child(
                    self.tracked(center(), "timeline", "list", "", false)
                        .child(body),
                );
            } else {
                let hint = if self
                    .state
                    .current
                    .as_ref()
                    .is_some_and(|s| s.status == "finished")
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
                    .pb(px(12.))
                    .child(div().w(px(dock)).max_w_full().child(self.composer(cx))),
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
                    .child(Alert::warning("connection-warning", warning)),
            );
        }
        let mut root = div()
            .flex()
            .size_full()
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .text_size(px(f32::from(self.state.font)))
            .line_height(px(ui::LINE * f32::from(self.state.font) / ui::BODY));
        if !self.nav.collapsed {
            root = root.child(self.sidebar(cx));
        }
        root.child(main)
    }
}
