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
            let field = self.setup_field("模型 ID", cx);
            field.update(cx, |input, cx| {
                input.set_text_quiet(self.controls.model(), cx)
            });
            w.focus(&field.read(cx).focus.clone(), cx);
            self.controls.choices.clear();
            if self.controls.agent != Agent::Custom
                && let Some(machine) = self.state.machine.as_deref()
            {
                let rx = submit(
                    machine,
                    None,
                    Action::Models {
                        provider: self.controls.agent.program().unwrap_or_default().into(),
                    },
                );
                let id = field.entity_id();
                cx.spawn(async move |this, cx| {
                    if let Reply::Models(models) = receive(rx, cx).await {
                        let _ = this.update(cx, |desk, cx| {
                            if desk
                                .controls
                                .model_input
                                .as_ref()
                                .is_some_and(|f| f.entity_id() == id)
                            {
                                desk.controls.choices = models;
                                cx.notify();
                            }
                        });
                    }
                })
                .detach();
            }
            self.controls.model_input = Some(field);
        }
        cx.notify();
    }
    pub(crate) fn composer_model_input(&self) -> Option<Field> {
        self.controls.model_input.clone()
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
                for (id, agent) in [("agent-codex", Agent::Codex), ("agent-pi", Agent::Pi)] {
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
                    .children(
                        self.controls
                            .choices
                            .iter()
                            .enumerate()
                            .filter(|(_, name)| {
                                name.to_lowercase()
                                    .contains(&field.read(cx).text().trim().to_lowercase())
                            })
                            .take(5)
                            .map(|(i, name)| {
                                let value = name.clone();
                                let id = format!("model-option:{i}");
                                self.composer_node(
                                    div()
                                        .id(SharedString::from(id.clone()))
                                        .px_2()
                                        .py_1()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .hover(move |d| d.bg(rgb(p.hover)))
                                        .text_size(px(12.))
                                        .child(name.clone())
                                        .on_click(cx.listener(move |desk, _, w, cx| {
                                            let key = desk.controls.model_key();
                                            desk.controls.models.insert(key, value.clone());
                                            desk.controls.menu = None;
                                            desk.controls.model_input = None;
                                            desk.state.touched = true;
                                            desk.save_preferences();
                                            if let Some(input) = &desk.input {
                                                w.focus(&input.read(cx).focus.clone(), cx);
                                            }
                                            cx.notify();
                                        })),
                                    &id,
                                    "button",
                                    name,
                                    false,
                                )
                            }),
                    )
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
