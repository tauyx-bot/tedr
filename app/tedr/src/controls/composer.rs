// Shared dock, following chat-in-herdr/render/composer.js: attachments and input
// above a compact toolbar with the current project next to the attachment button.
use super::*;

impl Desk {
    pub(super) fn warm_agent(&mut self, cx: &mut Context<Self>) {
        if !self.is_home() || self.engaging() || !self.settings.loaded {
            return;
        }
        let (Some(machine), Some(cwd), Some(provider)) = (
            &self.state.machine,
            &self.state.project,
            self.controls.agent.provider(),
        ) else {
            return;
        };
        if !matches!(provider, "codex" | "cursor")
            || !self.settings.options.enabled(machine, provider)
        {
            return;
        }
        let target = (machine.clone(), cwd.clone(), provider);
        if self
            .controls
            .last_hint
            .as_ref()
            .is_some_and(|(prev, t)| prev == &target && t.elapsed().as_secs() < 2)
        {
            return;
        }
        self.controls.last_hint = Some((target, std::time::Instant::now()));
        let rx = tedr_protocol::control::submit(
            machine,
            None,
            tedr_protocol::control::Action::Warm {
                provider: provider.into(),
                cwd: cwd.clone(),
            },
        );
        cx.spawn(async move |_, _| {
            let _ = rx.await;
        })
        .detach();
    }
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
                tedr_protocol::DeliveryState::Submitted
                | tedr_protocol::DeliveryState::Confirmed => return None,
                tedr_protocol::DeliveryState::Failed => match &d.error {
                    Some(error) => {
                        return self.status_line(&format!("发送失败，内容已退回输入框：{error}"));
                    }
                    None => "发送失败",
                },
                _ => "未确认",
            }
            .to_owned()
        } else {
            self.controls.notices.get(key)?.clone()
        };
        if matches!(text.as_str(), "已提交" | "已确认") {
            return None;
        }
        self.status_line(&text)
    }
    fn status_line(&self, text: &str) -> Option<Div> {
        let line = div()
            .px_3()
            .pb_1()
            .text_size(px(12.))
            .text_color(rgb(self.p.muted))
            .truncate()
            .child(text.to_owned());
        Some(self.composer_node(line, "action-status", "status", text, false))
    }
    pub(crate) fn composer(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let root = div().w_full().min_w_0().flex().flex_col();
        let Some(key) = self.composer_key() else {
            return root;
        };
        if !self.can_chat()
            && self
                .state
                .current
                .as_ref()
                .is_none_or(|s| s.approval.is_none() && s.questionnaire.is_none())
        {
            let mut line = self
                .tracked(div(), "agent-readonly", "status", "只读", false)
                .flex()
                .items_center()
                .justify_between()
                .py_3()
                .px_4()
                .rounded_lg()
                .bg(rgb(p.sidebar))
                .child(if self.is_home() {
                    "没有可用于新会话的 Agent"
                } else {
                    "此 Agent 已关闭，历史仅供阅读"
                });
            if self
                .state
                .current
                .as_ref()
                .is_some_and(|s| s.capabilities.iter().any(|v| v == "interrupt"))
            {
                line = line.child(
                    Button::new("stop-disabled")
                        .label("停止任务")
                        .on_click(cx.listener(|d, _, w, cx| d.interrupt(false, w, cx))),
                );
            }
            return root.child(
                line.child(
                    Button::new("open-agents")
                        .ghost()
                        .label("Agent 设置")
                        .on_click(cx.listener(|d, _, _, cx| d.open_settings(2, cx))),
                ),
            );
        }
        if let Some(s) = &self.state.current
            && (!online(&self.state, &key.0)
                || !matches!(
                    s.write_state,
                    tedr_protocol::WriteState::Checking | tedr_protocol::WriteState::Writable
                ))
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
                        let changes = cx.subscribe(
                            field,
                            move |d, field, _: &multiline_input::Changed, cx| {
                                cx.notify();
                                if !field.read(cx).text().trim().is_empty() {
                                    d.warm_agent(cx);
                                }
                            },
                        );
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
            chips: if self.engaging() && self.is_home() {
                None
            } else {
                self.attachment_strip(&key, cx)
            },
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
                    let panel = self.approval_panel(request, limit, bar);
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
