use super::*;
use gpui::prelude::FluentBuilder;
impl Desk {
    fn chip(
        &self,
        id: &'static str,
        label: String,
        icon: Option<Glyph>,
        menu: Menu,
        max_width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let selected = self.controls.menu == Some(menu);
        let mut item = Button::new(id)
            .ghost()
            .compact()
            .selected(selected)
            .tooltip(if id == "model-trigger" {
                self.selected_model().unwrap_or(&label).to_owned()
            } else {
                label.clone()
            })
            .h(px(tedr_theme::CHIP))
            .child(
                div()
                    .max_w(px(max_width))
                    .text_size(px(tedr_theme::SECONDARY))
                    .text_color(rgb(self.p.text))
                    .truncate()
                    .child(label.clone()),
            )
            .dropdown_caret(id != "model-trigger");
        if id == "model-trigger"
            && !self.levels().is_empty()
            && let Some(effort) = self.selected_effort()
        {
            let text = div()
                .text_color(rgb(self.p.muted))
                .text_size(px(tedr_theme::SECONDARY))
                .child(menus::effort_label(effort).to_owned());
            item = item.child(self.composer_node(text, "effort-trigger", "label", effort, false));
        }
        if let Some(icon) = icon {
            item = item.icon(if id == "agent-trigger" {
                Icon::default().path(crate::agent_icon(
                    self.controls.agent.provider().unwrap_or_default(),
                ))
            } else {
                Icon::new(icon)
            });
        }
        self.composer_node(
            self.controls_popover(id, menu, item, cx),
            id,
            "button",
            &label,
            selected,
        )
        .min_w_0()
    }
    fn circle(
        &self,
        id: &'static str,
        label: &'static str,
        icon: Glyph,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let button = Button::new(id)
            .rounded(px(16.))
            .size(px(tedr_theme::TOOL))
            .icon(Icon::new(icon))
            .tooltip(label)
            .disabled(!enabled);
        if id == "attach-trigger" {
            return self.composer_node(
                self.controls_popover(id, Menu::Tools, button.ghost(), cx),
                id,
                "button",
                label,
                false,
            );
        }
        let item = match id {
            "send" | "run-submit" if enabled => button
                .primary()
                .bg(rgb(tedr_theme::BLUE))
                .text_color(rgb(0xffffff)),
            "send" | "run-submit" | "writer-checking" => button.custom(
                gpui_component::button::ButtonCustomVariant::new(cx)
                    .color(rgb(tedr_theme::BLUE).into())
                    .foreground(rgb(0xffffff).into())
                    .hover(rgb(0x3459d9).into())
                    .active(rgb(0x294abf).into()),
            ),
            "interrupt" => button.danger(),
            _ => button.ghost(),
        }
        .on_click(cx.listener(move |desk, _, w, cx| {
            if !enabled {
                return;
            }
            match id {
                "put" => desk.attach(cx),
                "interrupt" => desk.interrupt(false, w, cx),
                _ => desk.send_draft(cx),
            }
        }));
        self.composer_node(item, id, "button", label, false)
            .flex_none()
    }
    pub(super) fn toolbar(&self, key: &DraftKey, width: f32, cx: &mut Context<Self>) -> (Div, Div) {
        let model_width = (width - 310.).clamp(62., 220.);
        let home = self.is_home();
        let busy = self.controls.busy(key);
        let capable = |cap: &str| {
            !home
                && self
                    .state
                    .current
                    .as_ref()
                    .is_some_and(|s| s.capabilities.iter().any(|v| v == cap))
        };
        let ready = self
            .input
            .as_ref()
            .is_some_and(|input| !input.read(cx).text().trim().is_empty())
            || self
                .controls
                .files
                .get(key)
                .is_some_and(|items| !items.is_empty());
        let mut row = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap_1()
            .h(px(tedr_theme::TOOL));
        let mut send = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .text_size(px(13.));
        let checking = !home
            && (!online(&self.state, &key.0)
                || self
                    .state
                    .current
                    .as_ref()
                    .is_none_or(|s| s.write_state != tedr_protocol::WriteState::Writable));
        if home || capable("put") || checking {
            row = row.child(
                self.circle(
                    "attach-trigger",
                    "附件与工具",
                    Glyph::Plus,
                    !busy && !checking,
                    cx,
                )
                .flex_none(),
            );
        }
        let path = if home {
            self.state.project.as_deref()
        } else {
            self.state.current.as_ref().map(|s| s.cwd.as_str())
        }
        .filter(|path| self.project_info(path).is_some());
        let name = path
            .map(|p| self.project_name(p))
            .unwrap_or_else(|| "空".into());
        row = row.child(
            self.tracked(div(), "composer-project", "label", name.clone(), false)
                .id("composer-project-label")
                .flex()
                .items_center()
                .min_w_0()
                .max_w(px(200.))
                .overflow_hidden()
                .gap_1()
                .text_size(px(13.))
                .text_color(rgb(self.p.muted))
                .child(Icon::new(Glyph::Folder).size(px(15.)).flex_none())
                .child(div().min_w_0().truncate().child(name))
                .when_some(path.map(str::to_owned), |el, path| {
                    el.tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(path.clone()).build(w, cx)
                    })
                }),
        );
        if home {
            send = send.child(self.chip(
                "agent-trigger",
                self.controls.agent.label().into(),
                Some(Glyph::Terminal),
                Menu::Agent,
                96.,
                cx,
            ));
        } else if let Some(s) = &self.state.current {
            let usage = s
                .settings
                .usage
                .as_ref()
                .filter(|u| u.limit > 0.)
                .map(|u| format!("上下文 {:.0} / {:.0}", u.used, u.limit));
            send = send.child(
                div()
                    .id("session-agent")
                    .when_some(usage, |v, hint| {
                        v.tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(hint.clone()).build(w, cx)
                        })
                    })
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_color(rgb(self.p.muted))
                    .child(
                        Icon::default()
                            .path(crate::agent_icon(&s.agent))
                            .size(px(16.)),
                    )
                    .child(match s.agent.as_str() {
                        "codex" => "Codex",
                        "pi" => "Pi",
                        "cursor" => "Cursor",
                        _ => "",
                    }),
            );
        }
        if checking || (!home && !capable("setting")) {
            if let Some(model) = self.selected_model() {
                send = send.child(
                    div()
                        .px_2()
                        .max_w(px(model_width.min(155.)))
                        .truncate()
                        .text_color(rgb(self.p.muted))
                        .child(self.model_label(model)),
                );
            }
            if let Some(effort) = self.selected_effort() {
                send = send.child(
                    div()
                        .px_2()
                        .text_color(rgb(self.p.muted))
                        .child(menus::effort_label(effort).to_owned()),
                );
            }
            if checking {
                send = send.child(self.circle(
                    "writer-checking",
                    "当前无法发送",
                    Glyph::ArrowUp,
                    false,
                    cx,
                ));
                return (row, send);
            }
        } else if self.controls.confirm.is_none() && (home || capable("setting")) {
            let label = self.selected_model().unwrap_or("选择模型");
            let group = div()
                .flex()
                .items_center()
                .min_w_0()
                .rounded_full()
                .bg(rgb(tedr_theme::SIDE))
                .hover(|s| s.bg(rgb(tedr_theme::SIDE)))
                .child(self.chip(
                    "model-trigger",
                    self.model_label(label),
                    None,
                    Menu::Model,
                    model_width,
                    cx,
                ));
            send = send.child(group);
        }
        if self.controls.confirm.as_ref() == Some(key) {
            send = send
                .child(self.button("interrupt-cancel", "取消", true, cx))
                .child(self.button(
                    "interrupt-confirm",
                    "确认中断",
                    !busy && allowed(&self.state, key, "interrupt"),
                    cx,
                ));
        } else if home {
            let custom = self.controls.agent == Agent::Custom
                && self
                    .controls
                    .form
                    .as_ref()
                    .is_some_and(|f| !f.command.read(cx).text().trim().is_empty());
            send = send.child(self.circle(
                "run-submit",
                "启动",
                Glyph::ArrowUp,
                !busy
                    && (custom || self.selected_model().is_some())
                    && self.state.project.is_some()
                    && online(&self.state, &key.0)
                    && (ready || custom),
                cx,
            ));
        } else {
            if capable("interrupt")
                && self.state.current.as_ref().is_some_and(|s| {
                    s.status != tedr_protocol::SessionStatus::Idle
                        && s.status != tedr_protocol::SessionStatus::Finished
                })
            {
                send = send.child(self.circle(
                    "interrupt",
                    "中断",
                    Glyph::Square,
                    !busy && allowed(&self.state, key, "interrupt"),
                    cx,
                ));
            }
            if capable("send")
                && (ready
                    || !capable("interrupt")
                    || self
                        .state
                        .current
                        .as_ref()
                        .is_none_or(|s| s.status != tedr_protocol::SessionStatus::Working))
            {
                let label = if self
                    .state
                    .current
                    .as_ref()
                    .is_some_and(|s| s.status == tedr_protocol::SessionStatus::Working)
                {
                    "排队"
                } else {
                    "发送"
                };
                send = send.child(self.circle(
                    "send",
                    label,
                    Glyph::ArrowUp,
                    ready && self.action_enabled(key, "send"),
                    cx,
                ));
            }
        }
        (row, send)
    }
}
