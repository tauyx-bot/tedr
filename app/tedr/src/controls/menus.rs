use super::*;
use gpui_component::{
    IndexPath,
    input::{Input, InputEvent, InputState},
    list::ListItem,
    popover::Popover,
    searchable_list::{SearchableListDelegate, SearchableVec},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Menu {
    Agent,
    Permission,
    Model,
    Tools,
    Photo(usize),
}

impl Desk {
    pub(super) fn controls_popover(
        &self,
        id: impl Into<ElementId>,
        menu: Menu,
        trigger: Button,
        cx: &mut Context<Self>,
    ) -> Popover {
        let open = self.controls.menu == Some(menu);
        let mut pop = Popover::new(id)
            .trigger(trigger)
            .open(open)
            .on_open_change(cx.listener(move |desk, next: &bool, w, cx| {
                if *next {
                    desk.open_controls_menu(menu, w, cx);
                } else if desk.controls.menu == Some(menu) {
                    desk.controls.menu = None;
                    cx.notify();
                }
            }));
        if open && let Some(key) = self.composer_key() {
            if menu == Menu::Model
                && let Some(field) = self.composer_model_input()
            {
                pop = pop.track_focus(&field.read(cx).focus_handle(cx));
            }
            pop = pop.children(self.popup(&key, cx));
        }
        pop
    }
    fn open_controls_menu(&mut self, menu: Menu, w: &mut Window, cx: &mut Context<Self>) {
        self.controls.menu = Some(menu);
        if menu == Menu::Model {
            let model = self.controls.model().to_owned();
            let field = cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder("搜索或填写模型 ID")
                    .default_value(model)
            });
            field.update(cx, |input, cx| input.focus(w, cx));
            cx.subscribe_in(&field, w, |desk, field, _: &InputEvent, w, cx| {
                if let Some(items) = desk.controls.choices.as_mut() {
                    items
                        .perform_search(field.read(cx).value().trim(), w, cx)
                        .detach();
                }
                cx.notify();
            })
            .detach();
            self.controls.choices = None;
            if self.controls.agent != Agent::Custom
                && let Some(machine) = self.state.machine.as_deref()
            {
                let rx = submit(
                    machine,
                    None,
                    Action::Models {
                        provider: self.controls.agent.provider().unwrap_or_default().into(),
                    },
                );
                let id = field.entity_id();
                let window = w.window_handle();
                cx.spawn(async move |this, cx| {
                    if let Reply::Models(models) = receive(rx, cx).await {
                        let _ = window.update(cx, |_, w, cx| {
                            this.update(cx, |desk, cx| {
                                if let Some(field) = desk
                                    .controls
                                    .model_input
                                    .as_ref()
                                    .filter(|f| f.entity_id() == id)
                                {
                                    let mut items = SearchableVec::new(models);
                                    items
                                        .perform_search(field.read(cx).value().trim(), w, cx)
                                        .detach();
                                    desk.controls.choices = Some(items);
                                    cx.notify();
                                }
                            })
                        });
                    }
                })
                .detach();
            }
            self.controls.model_input = Some(field);
        }
        cx.notify();
    }
    pub(crate) fn composer_model_input(&self) -> Option<Entity<InputState>> {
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
        let el = ListItem::new(id)
            .selected(selected)
            .confirmed(selected)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        if id == "agent-cursor" {
                            Icon::default().path("icons/cursor.svg")
                        } else {
                            Icon::new(icon)
                        }
                        .size(px(15.)),
                    )
                    .child(label),
            )
            .on_click(cx.listener(move |desk, _, w, cx| {
                desk.controls.menu = None;
                match id {
                    "agent-codex" => desk.choose_agent(Agent::Codex, w, cx),
                    "agent-pi" => desk.choose_agent(Agent::Pi, w, cx),
                    #[cfg(feature = "automation")]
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
        let mut panel = div().flex().flex_col().w(px(188.)).gap_1();
        match menu {
            Menu::Agent => {
                for (id, agent) in [
                    ("agent-codex", Agent::Codex),
                    ("agent-pi", Agent::Pi),
                    #[cfg(feature = "automation")]
                    ("agent-cursor", Agent::Cursor),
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
                    .child(self.composer_node(
                        Input::new(&field),
                        "model-input",
                        "textbox",
                        &field.read(cx).value(),
                        false,
                    ))
                    .child(
                        div()
                            .id("model-results")
                            .max_h(px(180.))
                            .overflow_y_scroll()
                            .children(
                                self.controls
                                    .choices
                                    .iter()
                                    .flat_map(|items| {
                                        (0..items.items_count(0)).filter_map(move |i| {
                                            items.item(IndexPath::new(i)).map(|name| (i, name))
                                        })
                                    })
                                    .map(|(i, name)| {
                                        let value = name.clone();
                                        let id = format!("model-option:{i}");
                                        self.composer_node(
                                            ListItem::new(SharedString::from(id.clone()))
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
                            ),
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
        Some(panel)
    }
}
