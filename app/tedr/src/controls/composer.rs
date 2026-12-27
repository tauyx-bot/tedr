// Shared dock, following chat-in-herdr/render/composer.js: attachments and input
// above a compact toolbar; project context lives outside the bordered surface.
use super::*;
use gpui::prelude::FluentBuilder;

impl Desk {
    pub(super) fn composer_node(
        &self,
        element: impl IntoElement,
        _id: &str,
        _role: &'static str,
        _label: &str,
        _selected: bool,
    ) -> Div {
        let host = div().child(element);
        #[cfg(feature = "automation")]
        if let Some(layout) = self.layout.clone() {
            let id = _id.to_owned();
            let label = _label.to_owned();
            return host.on_children_prepainted(move |bounds, w, _| {
                if let Some(b) = bounds.first() {
                    layout.record(&id, _role, &label, _selected, false, *b, w);
                }
            });
        }
        host
    }
    fn composer_input(&self, input: &Field) -> Div {
        let host = div().w_full().min_w_0().min_h(px(24.)).child(input.clone());
        #[cfg(feature = "automation")]
        if let Some(layout) = self.layout.clone() {
            let field = input.clone();
            return host.on_children_prepainted(move |bounds, w, cx| {
                if let Some(b) = bounds.first() {
                    let f = field.read(cx);
                    layout.record(
                        "composer",
                        "textbox",
                        f.text(),
                        false,
                        f.focus.is_focused(w),
                        *b,
                        w,
                    );
                }
            });
        }
        host
    }
    fn chip(
        &self,
        id: &'static str,
        label: String,
        icon: Option<Glyph>,
        menu: Menu,
        cx: &mut Context<Self>,
    ) -> Div {
        let selected = self.controls.menu == Some(menu);
        let mut item = Button::new(id)
            .ghost()
            .compact()
            .selected(selected)
            .tooltip(label.clone())
            .h(px(tedr_theme::CHIP))
            .child(
                div()
                    .max_w(px(if id == "model-trigger" { 220. } else { 96. }))
                    .text_size(px(tedr_theme::SECONDARY))
                    .text_color(rgb(if id == "effort-trigger" {
                        self.p.muted
                    } else {
                        self.p.text
                    }))
                    .truncate()
                    .child(label.clone()),
            )
            .dropdown_caret(id != "model-trigger" || self.levels().is_empty());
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
                self.controls_popover(id, Menu::Tools, button.ghost().bg(rgb(self.p.sidebar)), cx),
                id,
                "button",
                label,
                false,
            );
        }
        let item = match id {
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
        .on_click(cx.listener(move |desk, _, _, cx| {
            if !enabled {
                return;
            }
            match id {
                "put" => desk.attach(cx),
                "interrupt" => desk.interrupt(false, cx),
                _ => desk.send_draft(cx),
            }
        }));
        self.composer_node(item, id, "button", label, false)
            .flex_none()
    }
    fn toolbar(&self, key: &DraftKey, cx: &mut Context<Self>) -> (Div, Div) {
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
        let mut row = div().flex().items_center().gap_1().h(px(tedr_theme::TOOL));
        let mut send = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .text_size(px(13.));
        let checking = self
            .state
            .current
            .as_ref()
            .is_some_and(|s| s.write_state == tedr_protocol::WriteState::Checking);
        if home || capable("put") || checking {
            row = row.child(self.circle(
                "attach-trigger",
                "附件与工具",
                Glyph::Plus,
                !busy && !checking,
                cx,
            ));
        }
        if home {
            send = send.child(self.chip(
                "agent-trigger",
                self.controls.agent.label().into(),
                Some(Glyph::Terminal),
                Menu::Agent,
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
        if checking {
            if let Some(model) = self.selected_model() {
                send = send.child(
                    div()
                        .px_2()
                        .max_w(px(155.))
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
                        .child(effort.to_owned()),
                );
            }
            send = send.child(self.circle(
                "writer-checking",
                "正在连接，暂不能发送",
                Glyph::ArrowUp,
                false,
                cx,
            ));
            return (row, send);
        } else if self.controls.confirm.is_none() && (home || capable("setting")) {
            let label = self.selected_model().unwrap_or("选择模型");
            let mut group = div()
                .flex()
                .items_center()
                .min_w_0()
                .rounded_md()
                .hover(|s| s.bg(rgb(tedr_theme::SIDE)))
                .child(self.chip(
                    "model-trigger",
                    self.model_label(label),
                    None,
                    Menu::Model,
                    cx,
                ));
            if !self.levels().is_empty() {
                let effort = self.selected_effort();
                group = group.child(self.chip(
                    "effort-trigger",
                    effort.unwrap_or("思考").to_owned(),
                    None,
                    Menu::Effort,
                    cx,
                ));
            }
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
                && self
                    .state
                    .current
                    .as_ref()
                    .is_some_and(|s| s.status != tedr_protocol::SessionStatus::Idle && s.status != tedr_protocol::SessionStatus::Finished)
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
                    !busy && ready && allowed(&self.state, key, "send"),
                    cx,
                ));
            }
        }
        (row, send)
    }
    fn attachment_strip(&self, key: &DraftKey, cx: &mut Context<Self>) -> Option<Div> {
        let files = self.controls.files.get(key).filter(|v| !v.is_empty())?;
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_4()
            .pt_3();
        let names = files.iter().map(|f| f.name()).collect::<Vec<_>>();
        let labels = files
            .iter()
            .zip(&names)
            .map(|(f, n)| {
                if names.iter().filter(|v| *v == n).count() > 1 {
                    f.path.to_string_lossy().into_owned()
                } else {
                    n.clone()
                }
            })
            .collect::<Vec<_>>();
        let labels = super::zeron_chips::compact_chip_labels(&labels);
        for (i, file) in files.iter().enumerate() {
            let name = labels[i].clone();
            let id = format!("attachment:{i}");
            let open = Button::new(("preview", i))
                .ghost()
                .tooltip(file.path.to_string_lossy().into_owned());
            let open = if file.photo() {
                open.size(px(72.)).child(
                    img(file.path.clone())
                        .size(px(68.))
                        .object_fit(ObjectFit::Cover),
                )
            } else {
                open.icon(Icon::new(Glyph::File)).child(
                    div()
                        .max_w(px(146.))
                        .truncate()
                        .text_size(px(12.))
                        .child(name.clone()),
                )
            };
            let target = key.clone();
            let remove = Button::new(("remove", i))
                .ghost()
                .compact()
                .icon(Glyph::X)
                .tooltip("移除附件")
                .disabled(self.controls.busy(key))
                .on_click(cx.listener(move |desk, _, _, cx| {
                    if desk.controls.busy(&target) {
                        return;
                    }
                    if let Some(files) = desk.controls.files.get_mut(&target)
                        && i < files.len()
                    {
                        files.remove(i);
                        if files.is_empty() {
                            desk.controls.files.remove(&target);
                        }
                    }
                    desk.controls.menu = None;
                    cx.notify();
                }));
            row = row.child(
                div()
                    .flex()
                    .items_start()
                    .child(self.composer_node(
                        self.controls_popover(("photo", i), Menu::Photo(i), open, cx),
                        &id,
                        "button",
                        &name,
                        false,
                    ))
                    .child(self.composer_node(
                        remove,
                        &format!("attachment-remove:{i}"),
                        "button",
                        "移除附件",
                        false,
                    )),
            );
        }
        Some(row)
    }
    fn queue_rows(&self, key: &DraftKey, cx: &Context<Self>) -> Option<Div> {
        let mut items = self
            .state
            .deliveries
            .iter()
            .filter(|d| d.machine_id == key.0 && d.session_id == key.1 && d.delivery == tedr_protocol::DeliveryState::Queued)
            .peekable();
        items.peek()?;
        let count = items.clone().count();
        let list = div()
            .id("composer-queue")
            .max_h(px(112.))
            .overflow_y_scroll()
            .children(items.enumerate().map(|(index, d)| {
                let mut actions = gpui_component::toolbar::Toolbar::new(("queue-actions", index));
                for (op, icon, label, enabled) in [
                    ("up", Glyph::ArrowUp, "上移", index > 0),
                    ("down", Glyph::ArrowDown, "下移", index + 1 < count),
                    ("remove", Glyph::X, "撤回", true),
                ] {
                    let target = key.clone();
                    let id = d.request_id.clone();
                    let button = Button::new(SharedString::from(format!("{op}:{id}")))
                        .ghost()
                        .compact()
                        .icon(Icon::new(icon))
                        .tooltip(label)
                        .disabled(
                            !enabled
                                || !allowed(&self.state, key, "send")
                                || self.controls.busy(key),
                        )
                        .on_click(cx.listener(move |desk, _, _, cx| {
                            desk.start_action(
                                target.clone(),
                                Action::Queue {
                                    queue_id: id.clone(),
                                    op: op.into(),
                                },
                                false,
                                cx,
                            )
                        }));
                    actions = actions.content(button);
                }
                let item = gpui_component::list::ListItem::new(SharedString::from(format!(
                    "queue:{}",
                    d.request_id
                )))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .h(px(28.))
                        .px_3()
                        .text_size(px(12.))
                        .text_color(rgb(self.p.muted))
                        .child(Icon::new(Glyph::ListOrdered).size(px(14.)))
                        .child(format!("{} / {}", index + 1, count))
                        .child(div().flex_1().truncate().child(d.preview.clone()))
                        .child(actions),
                );
                self.composer_node(
                    item,
                    &format!("queue:{}", d.request_id),
                    "listitem",
                    &d.preview,
                    false,
                )
            }));
        Some(
            self.composer_node(list, "queue", "list", "排队中", false)
                .mb_2(),
        )
    }
    fn notice(&self, key: &DraftKey) -> Option<Div> {
        let text = if self.controls.confirm.as_ref() == Some(key) {
            "状态未知，中断可能退出程序".into()
        } else if let Some(d) = self
            .state
            .deliveries
            .iter()
            .rev()
            .find(|d| d.machine_id == key.0 && d.session_id == key.1)
            && self
                .controls
                .notices
                .get(key)
                .is_none_or(|msg| msg == "已排队")
        {
            match d.delivery {
                tedr_protocol::DeliveryState::Queued => "已排队",
                tedr_protocol::DeliveryState::Submitted | tedr_protocol::DeliveryState::Confirmed => return None,
                tedr_protocol::DeliveryState::Failed => "发送失败",
                _ => "未确认",
            }
            .to_owned()
        } else {
            self.controls.notices.get(key)?.clone()
        };
        if matches!(text.as_str(), "已提交" | "已确认") {
            return None;
        }
        let line = div()
            .px_3()
            .pb_1()
            .text_size(px(12.))
            .text_color(rgb(self.p.muted))
            .truncate()
            .child(text.clone());
        Some(self.composer_node(line, "action-status", "status", &text, false))
    }
    pub(crate) fn composer(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let root = div().w_full().min_w_0().flex().flex_col();
        let Some(key) = self.composer_key() else {
            return root;
        };
        if let Some(s) = &self.state.current
            && (!online(&self.state, &key.0)
                || !matches!(s.write_state, tedr_protocol::WriteState::Checking | tedr_protocol::WriteState::Writable))
        {
            let label = if !online(&self.state, &key.0) {
                "机器离线"
            } else if s.write_reason.is_empty() {
                "无法确认会话可写"
            } else {
                &s.write_reason
            };
            let mut mask = self
                .tracked(div(), "writer-mask", "status", label, false)
                .w_full()
                .h(px(124.))
                .rounded(px(20.))
                .bg(rgb(p.hover))
                .border_1()
                .border_color(rgb(p.border))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .occlude()
                .child(label.to_owned());
            if online(&self.state, &key.0) {
                let retry = Button::new("writer-retry")
                    .outline()
                    .compact()
                    .label("重新检查")
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let rx = submit(&key.0, Some(&key.1), Action::Check);
                        cx.spawn(async move |_, cx| {
                            let _ = receive(rx, cx).await;
                        })
                        .detach();
                    }));
                mask = mask.child(self.composer_node(
                    retry,
                    "writer-retry",
                    "button",
                    "重新检查",
                    false,
                ));
            }
            return root.child(mask);
        }
        let Some(input) = &self.input else {
            return root;
        };
        // Child edits must refresh the send affordance, even without a draft backend.
        let id = input.entity_id();
        if self
            .controls
            .input_watch
            .as_ref()
            .is_none_or(|(old, _)| *old != id)
        {
            let desk = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = desk.update(cx, |desk, cx| {
                    if let Some(field) = desk.input.as_ref().filter(|f| f.entity_id() == id) {
                        let changes = cx
                            .subscribe(field, |_, _, _: &multiline_input::Changed, cx| cx.notify());
                        desk.controls.input_watch = Some((id, changes));
                    }
                });
            });
        }
        let limit = (f32::from(window.viewport_size().height) * 0.6).min(520.);
        if let Some(questions) = self.questions(&key, limit, cx) {
            return root
                .px(px(tedr_theme::INSET))
                .children(self.notice(&key))
                .child(questions);
        }
        let (settings, send) = self.toolbar(&key, cx);
        let card = super::sheprd_composer::ComposerParts {
            chips: self.attachment_strip(&key, cx),
            draft: self.composer_input(input),
            settings,
            send,
        }
        .render(p)
        .capture_key_down(cx.listener(Self::send_shortcut));
        let mut root = root;
        if let Some(s) = &self.state.current {
            if !s.actions.is_empty() {
                let mut bar = div().flex().flex_wrap().justify_end().gap_2().py_2();
                for (i, (choice, label)) in s.actions.iter().enumerate() {
                    let choice = choice.clone();
                    let key = key.clone();
                    let id = format!("choice:{i}");
                    let button = Button::new(SharedString::from(id.clone()))
                        .compact()
                        .label(label.clone())
                        .disabled(self.controls.busy(&key))
                        .on_click(cx.listener(move |desk, _, _, cx| {
                            let Some(input) = desk.input.as_ref() else {
                                return;
                            };
                            if input.read(cx).is_composing() {
                                return;
                            }
                            let value = String::new();
                            desk.start_action(
                                key.clone(),
                                Action::Choose {
                                    choice: choice.clone(),
                                    value,
                                },
                                false,
                                cx,
                            );
                        }));
                    bar = bar.child(self.composer_node(button, &id, "button", label, false));
                }
                if let Some(request) = &s.approval {
                    let title = match request.kind.as_str() {
                        "item/commandExecution/requestApproval" => "确认执行命令",
                        "item/fileChange/requestApproval" => "确认文件修改",
                        "item/permissions/requestApproval" => "确认权限请求",
                        "cursor/create_plan" => "确认计划",
                        _ => "需要确认",
                    };
                    let mut body = div()
                        .id("approval-content")
                        .flex()
                        .flex_col()
                        .gap_2()
                        .max_h(px((limit - 112.).max(60.)))
                        .overflow_y_scroll();
                    if !request.reason.is_empty() {
                        body = body.child(request.reason.clone());
                    }
                    if !request.command.is_empty() {
                        body = body.child(
                            div()
                                .bg(rgb(p.sidebar))
                                .rounded_md()
                                .p_2()
                                .font_family("Consolas")
                                .child(request.command.clone()),
                        );
                    }
                    for change in &request.changes {
                        body = body.child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(change.path.clone()),
                        );
                        if !change.diff.is_empty() {
                            body = body.child(
                                chat_list::rows::diff(
                                    &change.diff,
                                    p.sidebar,
                                    p.online,
                                    0xc93a3a,
                                    p.muted,
                                )
                                .rounded_md(),
                            );
                        }
                    }
                    if !request.cwd.is_empty() {
                        body = body.child(
                            div()
                                .text_size(px(13.))
                                .text_color(rgb(p.muted))
                                .child(request.cwd.clone()),
                        );
                    }
                    let panel = self
                        .tracked(div(), "approval-panel", "group", title, false)
                        .flex()
                        .flex_col()
                        .gap_2()
                        .px_4()
                        .pt_3()
                        .rounded(px(tedr_theme::PANEL_RADIUS))
                        .border_1()
                        .border_color(rgb(p.border))
                        .bg(rgb(p.canvas))
                        .shadow_md()
                        .child(div().font_weight(FontWeight::MEDIUM).child(title))
                        .child(body)
                        .child(bar);
                    return root
                        .px(px(tedr_theme::INSET))
                        .children(self.notice(&key))
                        .child(panel);
                }
                root = root.child(bar);
            }
        }
        let root = root
            .children(self.queue_rows(&key, cx))
            .children(self.notice(&key))
            .child(self.tracked(card, "composer-card", "group", "", false));
        root
    }
}
