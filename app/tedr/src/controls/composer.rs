// Shared dock, following chat-in-herdr/render/composer.js: attachments and input
// above a compact toolbar; project context lives outside the bordered surface.
use super::*;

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
        let host = div()
            .w_full()
            .min_w_0()
            .px(px(16.))
            .pt(px(14.))
            .pb(px(20.))
            .child(input.clone());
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
        let p = self.p;
        let selected = self.controls.menu == Some(menu);
        let mut item = div()
            .id(id)
            .h(px(30.))
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(5.))
            .px(px(8.))
            .rounded_full()
            .text_size(px(13.))
            .text_color(rgb(p.muted))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(p.hover)))
            .when(selected, |d| d.bg(rgb(p.hover)))
            .on_click(cx.listener(move |desk, _, w, cx| desk.menu_toggle(menu, w, cx)));
        if let Some(icon) = icon {
            item = item.child(Icon::new(icon).size(px(15.)));
        }
        item = item
            .child(div().max_w(px(165.)).truncate().child(label.clone()))
            .child(Icon::new(Glyph::ChevronDown).size(px(12.)));
        self.composer_node(item, id, "button", &label, selected)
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
        let p = self.p;
        let send = matches!(id, "send" | "run-submit");
        let item = div()
            .id(id)
            .aria_label(label)
            .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(label).build(w, cx))
            .flex()
            .size(px(32.))
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(rgb(if send { p.accent } else { p.hover }))
            .text_color(rgb(if send { 0xffffff } else { p.text }))
            .when(!enabled, |d| d.opacity(0.38))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(rgb(if send { 0x3966e5 } else { p.selected })))
            })
            .child(Icon::new(icon).size(px(if id == "interrupt" { 14. } else { 18. })))
            .on_click(cx.listener(move |desk, _, w, cx| {
                if !enabled {
                    return;
                }
                match id {
                    "attach-trigger" => desk.menu_toggle(Menu::Tools, w, cx),
                    "put" => desk.attach(cx),
                    "interrupt" => desk.interrupt(false, cx),
                    _ => desk.send_draft(cx),
                }
            }));
        self.composer_node(item, id, "button", label, false)
            .flex_none()
    }
    fn toolbar(&self, key: &DraftKey, cx: &mut Context<Self>) -> Div {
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
            .relative()
            .mx(px(10.))
            .mb(px(10.))
            .flex()
            .items_center()
            .gap(px(4.))
            .min_h(px(32.));
        if home {
            row = row.child(self.circle("attach-trigger", "附件与设置", Glyph::Plus, !busy, cx));
            if self.controls.agent == Agent::Codex {
                row = row.child(self.chip(
                    "permission-trigger",
                    self.controls.permission.label().into(),
                    Some(Glyph::Shield),
                    Menu::Permission,
                    cx,
                ));
            }
            row = row.child(self.chip(
                "agent-trigger",
                self.controls.agent.label().into(),
                Some(Glyph::Terminal),
                Menu::Agent,
                cx,
            ));
        } else if capable("put") {
            row = row.child(self.circle(
                "put",
                "添加附件",
                Glyph::Plus,
                !busy && self.can_attach(key),
                cx,
            ));
        }
        row = row.child(div().flex_1());
        if self.controls.confirm.as_ref() == Some(key) {
            row = row
                .child(self.button("interrupt-cancel", "取消", true, cx))
                .child(self.button(
                    "interrupt-confirm",
                    "确认中断",
                    !busy && allowed(&self.state, key, "interrupt"),
                    cx,
                ));
        } else if home {
            if self.controls.agent != Agent::Custom {
                let model = self.controls.model();
                let label = if model.is_empty() {
                    "选择模型"
                } else {
                    model.rsplit('/').next().unwrap_or(model)
                };
                row = row.child(self.chip("model-trigger", label.into(), None, Menu::Model, cx));
            }
            let custom = self.controls.agent == Agent::Custom
                && self
                    .controls
                    .form
                    .as_ref()
                    .is_some_and(|f| !f.command.read(cx).text().trim().is_empty());
            row = row.child(self.circle(
                "run-submit",
                "启动",
                Glyph::ArrowUp,
                !busy && online(&self.state, &key.0) && (ready || custom),
                cx,
            ));
        } else {
            if capable("interrupt")
                && self
                    .state
                    .current
                    .as_ref()
                    .is_some_and(|s| s.status != "idle" && s.status != "finished")
            {
                row = row.child(self.circle(
                    "interrupt",
                    "中断",
                    Glyph::Square,
                    !busy && allowed(&self.state, key, "interrupt"),
                    cx,
                ));
            }
            if capable("send") {
                let label = if self
                    .state
                    .current
                    .as_ref()
                    .is_some_and(|s| s.status == "working")
                {
                    "排队"
                } else {
                    "发送"
                };
                row = row.child(self.circle(
                    "send",
                    label,
                    Glyph::ArrowUp,
                    !busy && ready && allowed(&self.state, key, "send"),
                    cx,
                ));
            }
        }
        row.children(self.popup(key, cx))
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
        for (i, file) in files.iter().enumerate() {
            let name = file.name();
            let id = format!("attachment:{i}");
            let open = div()
                .id(("preview", i))
                .cursor_pointer()
                .rounded_md()
                .overflow_hidden()
                .on_click(
                    cx.listener(move |desk, _, w, cx| desk.menu_toggle(Menu::Photo(i), w, cx)),
                );
            let open = if file.photo() {
                open.child(
                    img(file.path.clone())
                        .size(px(68.))
                        .object_fit(ObjectFit::Cover),
                )
            } else {
                open.flex()
                    .items_center()
                    .gap_1()
                    .bg(rgb(self.p.hover))
                    .px_2()
                    .py_1()
                    .child(Icon::new(Glyph::File).size(px(14.)))
                    .child(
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
                    .child(self.composer_node(open, &id, "button", &name, false))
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
    fn queue_rows(&self, key: &DraftKey) -> Option<Div> {
        let mut items = self
            .state
            .deliveries
            .iter()
            .filter(|d| d.machine_id == key.0 && d.session_id == key.1 && d.delivery == "queued")
            .peekable();
        items.peek()?;
        let list = div()
            .id("composer-queue")
            .max_h(px(112.))
            .overflow_y_scroll()
            .children(items.map(|d| {
                let item = div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .h(px(28.))
                    .px_3()
                    .text_size(px(12.))
                    .text_color(rgb(self.p.muted))
                    .child(Icon::new(Glyph::ListOrdered).size(px(14.)))
                    .child("排队中")
                    .child(div().flex_1().truncate().child(d.preview.clone()));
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
            match d.delivery.as_str() {
                "queued" => "已排队",
                "submitted" => "已提交",
                "confirmed" => "已确认",
                "failed" => "发送失败",
                _ => "未确认",
            }
            .to_owned()
        } else {
            self.controls.notices.get(key)?.clone()
        };
        let line = div()
            .px_3()
            .pb_1()
            .text_size(px(12.))
            .text_color(rgb(self.p.muted))
            .truncate()
            .child(text.clone());
        Some(self.composer_node(line, "action-status", "status", &text, false))
    }
    pub(crate) fn composer(&self, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let home = self.is_home();
        let root = div().w_full().min_w_0().flex().flex_col();
        let Some(key) = self.composer_key() else {
            return root;
        };
        let Some(input) = &self.input else {
            return root.child("暂无可用输入框");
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
        let mut card = div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .rounded(px(28.))
            .shadow_sm()
            .border_1()
            .border_color(rgb(p.border))
            .bg(rgb(p.canvas))
            .capture_key_down(cx.listener(Self::send_shortcut));
        if home
            && self.controls.agent == Agent::Custom
            && let Some(form) = &self.controls.form
        {
            card = card.child(
                div()
                    .mx_4()
                    .mt_3()
                    .flex()
                    .gap_2()
                    .child(
                        self.form_field("run-command", &form.command)
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(self.form_field("run-cwd", &form.cwd).flex_1().min_w_0()),
            );
        }
        card = card
            .children(self.attachment_strip(&key, cx))
            .child(self.composer_input(input))
            .child(self.toolbar(&key, cx));
        let mut root = root;
        if let Some(s) = &self.state.current {
            if !s.summary.is_empty() {
                root = root.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(p.muted))
                        .child(s.summary.clone()),
                );
            }
            if !s.actions.is_empty() {
                let mut bar = div().flex().flex_wrap().gap_1().mb_1();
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
                            let value = input.read(cx).text().to_owned();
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
                root = root.child(bar);
            }
        }
        let mut root = root
            .children(self.queue_rows(&key))
            .children(self.notice(&key))
            .child(card);
        if home {
            root = root.child(
                div()
                    .flex()
                    .h(px(40.))
                    .items_center()
                    .justify_center()
                    .child(self.project_picker(cx)),
            );
        } else if let Some(s) = &self.state.current {
            let folder = s
                .cwd
                .trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(&s.cwd);
            let agent = match s.agent.as_str() {
                "codex" => "Codex",
                "pi" => "Pi",
                "cursor" => "Cursor",
                _ => "Agent",
            };
            root = root.child(
                div()
                    .h(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(rgb(p.muted))
                    .child(Icon::new(Glyph::Folder).size(px(13.)))
                    .child(div().max_w(px(280.)).truncate().child(folder.to_owned()))
                    .child(format!("·  {agent}")),
            );
        }
        root
    }
}
