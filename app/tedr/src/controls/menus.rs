use super::*;
use gpui::prelude::FluentBuilder;
use gpui_base::{Slider, SliderIndicator, SliderThumb, SliderTrack};
use gpui_component::{
    IndexPath,
    input::{Input, InputEvent, InputState},
    list::ListItem,
    popover::Popover,
    searchable_list::{SearchableListDelegate, SearchableVec},
    slider::{SliderEvent, SliderState},
};

#[derive(Clone, PartialEq)]
pub(super) struct ModelChoice {
    id: String,
    label: String,
}
impl gpui_component::searchable_list::SearchableListItem for ModelChoice {
    type Value = String;
    fn title(&self) -> SharedString {
        self.label.clone().into()
    }
    fn value(&self) -> &String {
        &self.id
    }
    fn matches(&self, query: &str) -> bool {
        let q = query.to_lowercase();
        self.id.to_lowercase().contains(&q) || self.label.to_lowercase().contains(&q)
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Menu {
    Agent,
    Model,
    Effort,
    Tools,
    Photo(usize),
}

pub(super) fn effort_label(value: &str) -> &str {
    match value {
        "none" => "None",
        "off" => "Off",
        "minimal" => "Minimal",
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "XHigh",
        "max" => "Max",
        _ => value,
    }
}

impl Desk {
    pub(super) fn plan_enabled(&self) -> bool {
        self.state.current.as_ref().map_or(self.controls.plan, |s| {
            s.settings.permission.as_deref() == Some("plan")
        })
    }
    pub(crate) fn provider(&self) -> Option<&str> {
        if let Some(s) = &self.state.current {
            Some(s.agent.as_str())
        } else {
            self.controls.agent.provider()
        }
    }
    pub(super) fn catalog(&self) -> Option<&tedr_protocol::Catalog> {
        let machine = self.state.machine.as_deref()?;
        let provider = self.provider()?;
        self.state
            .data
            .catalogs
            .iter()
            .find(|c| c.machine == machine && c.agent == provider)
    }
    pub(super) fn selected_model(&self) -> Option<&str> {
        if let Some(target) = self.selecting() {
            return Some(&target.model);
        }
        if let Some(s) = &self.state.current {
            s.settings.model.as_deref()
        } else {
            self.catalog()?.model.as_deref()
        }
    }
    pub(super) fn selected_effort(&self) -> Option<&str> {
        if let Some(target) = self.selecting() {
            return target.thinking.as_deref();
        }
        if let Some(s) = &self.state.current {
            s.settings.thinking.as_deref()
        } else {
            self.catalog()?.thinking.as_deref()
        }
    }
    pub(super) fn levels(&self) -> &[String] {
        if let Some(s) = &self.state.current
            && self.selected_model() == s.settings.model.as_deref()
            && (!s.settings.reasoning.is_empty() || (s.agent == "cursor" && s.settings.confirmed))
        {
            return &s.settings.reasoning;
        }
        self.catalog()
            .and_then(|c| {
                c.models
                    .iter()
                    .find(|m| Some(m.id.as_str()) == self.selected_model())
            })
            .map_or(&[], |m| &m.reasoning)
    }
    pub(super) fn model_label(&self, id: &str) -> String {
        self.catalog()
            .and_then(|c| c.models.iter().find(|m| m.id == id))
            .map_or_else(|| id.into(), |m| m.name.clone())
    }
    fn request_catalog(&mut self, cx: &mut Context<Self>) {
        let Some(machine) = self.state.machine.clone() else {
            return;
        };
        let Some(provider) = self.provider().map(str::to_owned) else {
            return;
        };
        let Some(key) = self.composer_key() else {
            return;
        };
        let cwd = self
            .state
            .current
            .as_ref()
            .map(|s| s.cwd.clone())
            .or_else(|| self.state.project.clone());
        let rx = submit(
            &machine,
            None,
            Action::Models {
                provider,
                model: None,
                thinking: None,
                cwd,
            },
        );
        cx.spawn(async move |this, cx| {
            let result = receive(rx, cx).await;
            let _ = this.update(cx, |desk, cx| {
                if let Reply::Failed(error) = result {
                    desk.controls.notice(&key, error);
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn sync_model_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.controls.menu == Some(Menu::Effort) {
            let view = self.controls.effort_view.as_ref();
            if view.is_none_or(|(model, levels, level)| {
                model != self.selected_model().unwrap_or_default()
                    || levels != self.levels()
                    || level.as_deref() != self.selected_effort()
            }) {
                self.open_controls_menu(Menu::Effort, w, cx);
            }
        } else {
            self.controls.effort_view = None;
            self.controls.effort_slider = None;
        }
        if self.controls.menu != Some(Menu::Model) {
            return;
        }
        let Some(field) = self.composer_model_input() else {
            return;
        };
        let Some(catalog) = self.catalog() else {
            return;
        };
        let ids: Vec<_> = catalog
            .models
            .iter()
            .map(|m| ModelChoice {
                id: m.id.clone(),
                label: m.name.clone(),
            })
            .collect();
        if self.controls.menu_ids == ids && self.controls.choices.is_some() {
            return;
        }
        let mut items = SearchableVec::new(ids.clone());
        items
            .perform_search(field.read(cx).value().trim(), w, cx)
            .detach();
        self.controls.menu_ids = ids;
        self.controls.choices = Some(items);
        self.controls.model_cursor = 0;
    }
    pub(super) fn set_option(
        &mut self,
        op: &str,
        value: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.controls.menu = None;
        self.controls.model_input = None;
        if op == "set_model" || op == "set_thinking" {
            if op == "set_model" {
                if self.selected_model() != Some(&value) {
                    self.select_config(value, None, cx);
                }
            } else if let Some(model) = self.selected_model().map(str::to_owned) {
                self.select_config(model, Some(value), cx);
            }
            self.open_controls_menu(Menu::Effort, w, cx);
        } else if let Some(key) = current(&self.state) {
            self.start_action(
                key,
                Action::Setting {
                    op: op.into(),
                    value,
                },
                false,
                cx,
            );
        }
        if let Some(input) = &self.input {
            w.focus(&input.read(cx).focus.clone(), cx);
        }
        cx.notify();
    }
    pub(super) fn controls_popover(
        &self,
        id: impl Into<ElementId>,
        menu: Menu,
        trigger: Button,
        cx: &mut Context<Self>,
    ) -> Popover {
        let matches_menu = move |current| {
            current == Some(menu) || (menu == Menu::Model && current == Some(Menu::Effort))
        };
        let open = matches_menu(self.controls.menu);
        let mut pop = Popover::new(id)
            .anchor(if menu == Menu::Tools {
                if self.is_home() {
                    Anchor::TopLeft
                } else {
                    Anchor::BottomLeft
                }
            } else if self.is_home() {
                Anchor::TopRight
            } else {
                Anchor::BottomRight
            })
            .trigger(trigger)
            .open(open)
            .on_open_change(cx.listener(move |desk, next: &bool, w, cx| {
                if *next {
                    let first = if menu == Menu::Model && desk.selected_model().is_some() {
                        Menu::Effort
                    } else {
                        menu
                    };
                    desk.open_controls_menu(first, w, cx);
                } else if matches_menu(desk.controls.menu) {
                    desk.controls.menu = None;
                    cx.notify();
                }
            }));
        if open && let Some(key) = self.composer_key() {
            if self.controls.menu == Some(Menu::Model)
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
        if menu == Menu::Effort {
            self.controls.effort_slider = None;
            self.controls.effort_cursor = self
                .levels()
                .iter()
                .position(|v| Some(v.as_str()) == self.selected_effort());
            let levels = self.levels().to_vec();
            let model = self.selected_model().map(str::to_owned);
            self.controls.effort_view = Some((
                model.clone().unwrap_or_default(),
                levels.clone(),
                self.selected_effort().map(str::to_owned),
            ));
            let key = self.composer_key();
            let agent = self.provider().map(str::to_owned);
            if levels.len() > 1 {
                let initial = self.controls.effort_cursor.unwrap_or_default();
                let slider = cx.new(|_| {
                    SliderState::new()
                        .min(0.)
                        .max((levels.len() - 1) as f32)
                        .step(1.)
                        .default_value(initial as f32)
                });
                cx.subscribe_in(
                    &slider,
                    w,
                    move |desk, source, event: &SliderEvent, w, cx| {
                        if desk.controls.menu != Some(Menu::Effort)
                            || desk.controls.effort_slider.as_ref() != Some(source)
                            || desk.composer_key() != key
                            || desk.selected_model() != model.as_deref()
                            || desk.provider() != agent.as_deref()
                            || desk.levels() != levels.as_slice()
                        {
                            return;
                        }
                        let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                        let index = value.end().round() as usize;
                        let Some(level) = levels.get(index) else {
                            return;
                        };
                        desk.controls.effort_cursor = Some(index);
                        if matches!(event, SliderEvent::Release(_)) {
                            desk.set_option("set_thinking", level.clone(), w, cx);
                        }
                        cx.notify();
                    },
                )
                .detach();
                self.controls.effort_slider = Some(slider);
            }
        }
        if menu == Menu::Model {
            self.controls.model_cursor = 0;
            self.controls.model_scroll = ScrollHandle::new();
            let model = String::new();
            let field = cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder("搜索模型")
                    .default_value(model)
            });
            field.update(cx, |input, cx| input.focus(w, cx));
            cx.subscribe_in(&field, w, |desk, field, event: &InputEvent, w, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                desk.controls.model_cursor = 0;
                desk.controls.model_scroll.scroll_to_item(0);
                if let Some(items) = desk.controls.choices.as_mut() {
                    items
                        .perform_search(field.read(cx).value().trim(), w, cx)
                        .detach();
                }
                cx.notify();
            })
            .detach();
            self.controls.model_input = Some(field);
            self.controls.menu_ids.clear();
            self.controls.choices = None;
            self.sync_model_menu(w, cx);
            if self.catalog().is_none_or(|c| c.stale && !c.refreshing) {
                self.request_catalog(cx);
            }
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
                        if let Some(agent) = id.strip_prefix("agent-") {
                            Icon::default().path(crate::agent_icon(agent))
                        } else {
                            Icon::new(icon)
                        }
                        .size(px(15.)),
                    )
                    .child(label),
            )
            .on_click(cx.listener(move |desk, _, w, cx| {
                desk.controls.menu = None;
                if id == "plan-mode" {
                    let plan = !desk.plan_enabled();
                    if desk.is_home() {
                        desk.controls.plan = plan;
                    } else {
                        desk.set_option(
                            "set_permission_mode",
                            if plan { "plan" } else { "default" }.into(),
                            w,
                            cx,
                        );
                        return;
                    }
                }
                match id {
                    "agent-codex" => desk.choose_agent(Agent::Codex, w, cx),
                    "agent-pi" => desk.choose_agent(Agent::Pi, w, cx),
                    "agent-cursor" => desk.choose_agent(Agent::Cursor, w, cx),
                    "agent-custom" | "advanced" => desk.choose_agent(Agent::Custom, w, cx),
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
                    ("agent-cursor", Agent::Cursor),
                ] {
                    if !self.agent_enabled(agent.provider().unwrap_or_default()) {
                        continue;
                    }
                    panel = panel.child(self.option(
                        id,
                        agent.label(),
                        Glyph::Terminal,
                        self.controls.agent == agent,
                        cx,
                    ));
                }
            }
            Menu::Effort => {
                let levels = self.levels();
                let cursor = self.controls.effort_cursor;
                let label = cursor
                    .and_then(|i| levels.get(i))
                    .or_else(|| (levels.len() == 1).then(|| &levels[0]))
                    .map_or("未选择", |v| effort_label(v));
                let model = self.model_label(self.selected_model().unwrap_or("选择模型"));
                let link = div()
                    .id("choose-model")
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_color(rgb(p.muted))
                    .text_size(px(13.))
                    .hover(|s| s.text_color(rgb(p.text)))
                    .child(div().max_w(px(207.)).truncate().child(model.clone()))
                    .tooltip({
                        let name = model.clone();
                        move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(name.clone()).build(w, cx)
                        }
                    })
                    .child(Icon::new(Glyph::ChevronRight).size(px(14.)))
                    .on_click(
                        cx.listener(|desk, _, w, cx| desk.open_controls_menu(Menu::Model, w, cx)),
                    );
                panel = panel
                    .w(px(230.))
                    .gap_0()
                    .when(!levels.is_empty(), |panel| {
                        panel.child(
                            div()
                                .text_center()
                                .truncate()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0x0758ab))
                                .child(label.to_owned()),
                        )
                    })
                    .child(self.composer_node(link, "choose-model", "button", &model, false));
                if let Some(slider) = &self.controls.effort_slider
                    && levels.len() > 1
                {
                    let axis = Axis::Horizontal;
                    let position = |i: usize| relative(i as f32 / (levels.len() - 1) as f32);
                    let indicator = SliderIndicator::new(slider)
                        .relative()
                        .w_full()
                        .h(px(24.))
                        .children((0..levels.len()).map(|i| {
                            div()
                                .absolute()
                                .left(position(i))
                                .top(px(10.))
                                .ml(px(-2.))
                                .size(px(4.))
                                .rounded_full()
                                .bg(rgb(0xb5b7ba))
                        }))
                        .when_some(cursor, |bar, i| {
                            bar.child(
                                SliderThumb::new(slider)
                                    .axis(axis)
                                    .start(false)
                                    .absolute()
                                    .left(position(i))
                                    .ml(px(-14.))
                                    .top(px(-2.))
                                    .size(px(28.))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(rgb(0xdedfe1))
                                    .bg(rgb(0xffffff))
                                    .shadow_sm(),
                            )
                        });
                    let track = Slider::new(slider)
                        .axis(axis)
                        .accessibility_label("思考强度")
                        .w_full()
                        .child(
                            SliderTrack::new(slider)
                                .axis(axis)
                                .w_full()
                                .h(px(24.))
                                .child(indicator),
                        );
                    let rail = div()
                        .relative()
                        .mt(px(10.))
                        .mb(px(3.))
                        .px(px(13.))
                        .h(px(24.))
                        .w_full()
                        .rounded_full()
                        .bg(rgb(0xe8e9ea))
                        .child(track);
                    #[cfg(feature = "automation")]
                    let rail = if let Some(layout) = self.layout.clone() {
                        let stops = levels.to_vec();
                        rail.on_children_prepainted(move |bounds, w, _| {
                            if let Some(b) = bounds.first() {
                                for (i, level) in stops.iter().enumerate() {
                                    let x = (b.size.width - px(4.))
                                        * (i as f32 / (stops.len() - 1) as f32);
                                    let stop = Bounds::new(
                                        point(b.origin.x + x, b.origin.y),
                                        size(px(4.), b.size.height),
                                    );
                                    layout.record(
                                        &format!("effort:{i}"),
                                        "slider",
                                        level,
                                        cursor == Some(i),
                                        false,
                                        stop,
                                        w,
                                    );
                                }
                            }
                        })
                    } else {
                        rail
                    };
                    panel = panel.child(rail);
                }
            }
            Menu::Tools => {
                if self
                    .state
                    .current
                    .as_ref()
                    .map_or(self.controls.agent == Agent::Codex, |s| s.agent == "codex")
                {
                    panel = panel.child(self.option(
                        "plan-mode",
                        "计划模式",
                        Glyph::List,
                        self.plan_enabled(),
                        cx,
                    ));
                }
                if self.can_attach(key) {
                    panel =
                        panel.child(self.option("put", "添加附件", Glyph::Paperclip, false, cx));
                }
            }
            Menu::Model => {
                let field = self.composer_model_input()?;
                let count = self
                    .controls
                    .choices
                    .as_ref()
                    .map_or(0, |items| items.items_count(0));
                panel = panel
                    .w(px(316.))
                    .capture_action(cx.listener(
                        |desk, _: &gpui_component::input::Escape, w, cx| {
                            if desk
                                .controls
                                .model_input
                                .as_ref()
                                .is_some_and(|f| !f.read(cx).is_composing())
                            {
                                desk.leave_model_list(w, cx);
                                cx.stop_propagation();
                            }
                        },
                    ))
                    .gap(px(6.))
                    .p_1()
                    .child(
                        self.composer_node(
                            Input::new(&field)
                                .appearance(false)
                                .bordered(false)
                                .focus_bordered(false)
                                .prefix(Icon::new(Glyph::Search).size(px(15.))),
                            "model-input",
                            "textbox",
                            &field.read(cx).value(),
                            false,
                        ),
                    )
                    .child(div().h(px(1.)).bg(rgb(p.border)))
                    .when(
                        self.catalog()
                            .is_some_and(|c| !c.models.is_empty() && c.failed),
                        |v| {
                            v.child(
                                div()
                                    .px_2()
                                    .text_size(px(13.))
                                    .text_color(rgb(p.muted))
                                    .child("刷新失败，显示已缓存的模型"),
                            )
                        },
                    )
                    .child(
                        div()
                            .id("model-results")
                            .track_scroll(&self.controls.model_scroll)
                            .children((count == 0).then(|| {
                                div().p_2().text_color(rgb(p.muted)).child(
                                    if self.catalog().is_some_and(|c| c.failed) {
                                        "无法加载模型"
                                    } else if self.controls.choices.is_none() {
                                        "正在加载…"
                                    } else {
                                        "没有匹配的模型"
                                    },
                                )
                            }))
                            .max_h(px(232.))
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
                                    .map(|(i, model)| {
                                        let name = &model.id;
                                        let value = name.clone();
                                        let id = format!("model-option:{i}");
                                        self.composer_node(
                                            ListItem::new(SharedString::from(id.clone()))
                                                .selected(self.controls.model_cursor == i)
                                                .confirmed(
                                                    self.selected_model() == Some(name.as_str()),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .w_full()
                                                        .min_w_0()
                                                        .gap_2()
                                                        .items_center()
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .truncate()
                                                                .child(
                                                                    model
                                                                        .label
                                                                        .split_once(" · ")
                                                                        .map_or(
                                                                            model.label.as_str(),
                                                                            |v| v.0,
                                                                        )
                                                                        .to_owned(),
                                                                ),
                                                        )
                                                        .when_some(
                                                            model.label.split_once(" · "),
                                                            |v, (_, provider)| {
                                                                v.child(
                                                                    div()
                                                                        .text_size(px(13.))
                                                                        .text_color(rgb(p.muted))
                                                                        .max_w(px(100.))
                                                                        .truncate()
                                                                        .child(provider.to_owned()),
                                                                )
                                                            },
                                                        ),
                                                )
                                                .on_click(cx.listener(move |desk, _, w, cx| {
                                                    desk.set_option(
                                                        "set_model",
                                                        value.clone(),
                                                        w,
                                                        cx,
                                                    );
                                                })),
                                            &id,
                                            "button",
                                            name,
                                            false,
                                        )
                                    }),
                            ),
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
    fn leave_model_list(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.controls.menu = None;
        self.controls.model_input = None;
        if self.selected_model().is_some() {
            self.open_controls_menu(Menu::Effort, w, cx);
        }
        if let Some(f) = &self.input {
            w.focus(&f.read(cx).focus.clone(), cx);
        }
        cx.notify();
    }
    pub(crate) fn model_keydown(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.controls.menu == Some(Menu::Effort) {
            let i = self.controls.effort_cursor;
            if self.levels().len() < 2 && e.keystroke.key != "escape" {
                return false;
            }
            match e.keystroke.key.as_str() {
                "up" | "left" => {
                    self.controls.effort_cursor = Some(i.unwrap_or_default().saturating_sub(1));
                }
                "down" | "right" => {
                    self.controls.effort_cursor =
                        Some(i.map_or(0, |v| (v + 1).min(self.levels().len() - 1)));
                }
                "enter" => {
                    if let Some(value) = i.and_then(|index| self.levels().get(index)).cloned() {
                        self.set_option("set_thinking", value, w, cx);
                    }
                }
                "escape" => {
                    self.controls.menu = None;
                    if let Some(field) = &self.input {
                        w.focus(&field.read(cx).focus.clone(), cx);
                    }
                }
                _ => return false,
            }
            if let Some(slider) = self.controls.effort_slider.as_ref()
                && self.controls.menu == Some(Menu::Effort)
                && let Some(value) = self.controls.effort_cursor
            {
                slider.update(cx, |state, cx| state.set_value(value as f32, w, cx));
            }
            cx.stop_propagation();
            w.prevent_default();
            cx.notify();
            return true;
        }
        if self.controls.menu != Some(Menu::Model)
            || self
                .controls
                .model_input
                .as_ref()
                .is_some_and(|f| f.read(cx).is_composing())
        {
            return false;
        }
        let count = self
            .controls
            .choices
            .as_ref()
            .map_or(0, |items| items.items_count(0));
        let index = self.controls.model_cursor;
        match e.keystroke.key.as_str() {
            "escape" => self.leave_model_list(w, cx),
            "up" | "down" if count > 0 => {
                let i = if e.keystroke.key == "up" {
                    index.saturating_sub(1)
                } else {
                    (index + 1).min(count - 1)
                };
                self.controls.model_cursor = i;
                self.controls.model_scroll.scroll_to_item(i);
            }
            "enter" => {
                if let Some(value) = self
                    .controls
                    .choices
                    .as_ref()
                    .and_then(|items| items.item(IndexPath::new(index)))
                    .cloned()
                {
                    self.set_option("set_model", value.id, w, cx);
                }
            }
            _ => return false,
        }
        cx.stop_propagation();
        w.prevent_default();
        cx.notify();
        true
    }
}
