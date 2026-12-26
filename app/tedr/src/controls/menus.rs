use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Menu {
    Agent,
    Permission,
    Model,
    Tools,
    Photo(usize),
}

impl Desk {
    pub(super) fn menu_toggle(&mut self, menu: Menu, w: &mut Window, cx: &mut Context<Self>) {
        self.controls.menu = if self.controls.menu == Some(menu) {
            None
        } else {
            Some(menu)
        };
        if self.controls.menu == Some(Menu::Model) {
            let agent = self.controls.agent;
            if !self.controls.models.contains_key(&agent) {
                let field = self.setup_field("模型 ID", cx);
                self.controls.models.insert(agent, field);
            }
            if let Some(field) = self.controls.models.get(&agent) {
                w.focus(&field.read(cx).focus.clone(), cx);
            }
        }
        cx.notify();
    }
    pub(crate) fn composer_model_input(&self) -> Option<Field> {
        self.controls.models.get(&self.controls.agent).cloned()
    }
    fn option(
        &self,
        id: &'static str,
        label: &'static str,
        icon: Glyph,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.p;
        let el = div()
            .id(id)
            .flex()
            .w_full()
            .items_center()
            .gap_2()
            .h(px(32.))
            .px_2()
            .rounded_md()
            .cursor_pointer()
            .text_size(px(13.))
            .text_color(rgb(p.text))
            .when(selected, |d| d.bg(rgb(p.selected)))
            .hover(move |s| s.bg(rgb(p.hover)))
            .child(Icon::new(icon).size(px(15.)).text_color(rgb(p.muted)))
            .child(div().flex_1().child(label))
            .when(selected, |d| {
                d.child(
                    Icon::new(Glyph::Check)
                        .size(px(14.))
                        .text_color(rgb(p.accent)),
                )
            })
            .on_click(cx.listener(move |desk, _, w, cx| {
                desk.controls.menu = None;
                match id {
                    "agent-codex" => desk.choose_agent(Agent::Codex, w, cx),
                    "agent-pi" => desk.choose_agent(Agent::Pi, w, cx),
                    "agent-cursor" => desk.choose_agent(Agent::Cursor, w, cx),
                    "agent-custom" | "advanced" => desk.choose_agent(Agent::Custom, w, cx),
                    "permission-default" => desk.controls.permission = Sandbox::Default,
                    "permission-read-only" => desk.controls.permission = Sandbox::ReadOnly,
                    "permission-workspace" => desk.controls.permission = Sandbox::Workspace,
                    "put" => desk.attach(cx),
                    _ => {}
                }
                cx.notify();
            }));
        self.composer_node(el, id, "button", label, selected)
    }
    pub(super) fn popup(&self, key: &DraftKey, cx: &mut Context<Self>) -> Option<Div> {
        let menu = self.controls.menu?;
        let p = self.p;
        let mut panel = div()
            .flex()
            .flex_col()
            .w(px(188.))
            .gap_1()
            .p_2()
            .bg(rgb(p.canvas))
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(p.border))
            .shadow_lg();
        match menu {
            Menu::Agent => {
                for (id, agent) in [
                    ("agent-codex", Agent::Codex),
                    ("agent-pi", Agent::Pi),
                    ("agent-cursor", Agent::Cursor),
                    ("agent-custom", Agent::Custom),
                ] {
                    panel = panel.child(self.option(
                        id,
                        agent.label(),
                        Glyph::Terminal,
                        self.controls.agent == agent,
                        cx,
                    ));
                }
            }
            Menu::Permission => {
                for (id, mode) in [
                    ("permission-default", Sandbox::Default),
                    ("permission-read-only", Sandbox::ReadOnly),
                    ("permission-workspace", Sandbox::Workspace),
                ] {
                    panel = panel.child(self.option(
                        id,
                        mode.label(),
                        Glyph::Shield,
                        self.controls.permission == mode,
                        cx,
                    ));
                }
            }
            Menu::Tools => {
                if self.can_attach(key) {
                    panel =
                        panel.child(self.option("put", "添加附件", Glyph::Paperclip, false, cx));
                }
                if self.is_home() {
                    panel = panel.child(self.option(
                        "advanced",
                        "高级 · 自定义命令",
                        Glyph::Settings2,
                        false,
                        cx,
                    ));
                }
            }
            Menu::Model => {
                let field = self.composer_model_input()?;
                panel = panel
                    .w(px(290.))
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .text_size(px(12.))
                            .text_color(rgb(p.muted))
                            .child("模型"),
                    )
                    .child(self.form_field("model-input", &field))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .child(self.button("model-clear", "使用默认值", true, cx))
                            .child(self.button("model-apply", "完成", true, cx)),
                    );
            }
            Menu::Photo(i) => {
                let attachment = self.controls.files.get(key)?.get(i)?;
                panel = panel
                    .w(px(320.))
                    .child(div().text_size(px(12.)).truncate().child(attachment.name()));
                if attachment.photo() {
                    panel = panel.child(
                        img(attachment.path.clone())
                            .w_full()
                            .h(px(180.))
                            .object_fit(ObjectFit::Contain),
                    );
                }
                panel = panel.child(self.button("preview-close", "关闭", true, cx));
            }
        }
        let host = div()
            .absolute()
            .bottom(px(39.))
            .when(menu == Menu::Model, |d| d.right(px(40.)))
            .when(menu != Menu::Model, |d| {
                d.left(px(match menu {
                    Menu::Agent if self.controls.agent == Agent::Codex => 148.,
                    Menu::Agent | Menu::Permission => 36.,
                    _ => 0.,
                }))
            })
            .child(
                panel
                    .occlude()
                    .on_mouse_down_out(cx.listener(move |desk, _, _, cx| {
                        if desk.controls.menu == Some(menu) {
                            desk.controls.menu = None;
                            cx.notify();
                        }
                    })),
            );
        Some(host)
    }
}
