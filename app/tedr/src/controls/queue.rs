use super::*;
impl Desk {
    pub(super) fn queue_rows(&self, key: &DraftKey, cx: &Context<Self>) -> Option<Div> {
        let mut items = self
            .state
            .deliveries
            .iter()
            .filter(|d| {
                d.machine_id == key.0
                    && d.session_id == key.1
                    && d.delivery == tedr_protocol::DeliveryState::Queued
            })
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
                    (
                        "steer",
                        Glyph::Send,
                        "追加到当前轮",
                        allowed(&self.state, key, "steer"),
                    ),
                    ("up", Glyph::ArrowUp, "上移", index > 0),
                    ("down", Glyph::ArrowDown, "下移", index + 1 < count),
                    ("remove", Glyph::X, "撤回", true),
                ] {
                    if op == "steer" && !enabled {
                        continue;
                    }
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
                        .on_click(cx.listener(move |desk, _, w, cx| {
                            if op == "remove" {
                                let target = target.clone();
                                let queue_id = id.clone();
                                Desk::confirm_risk(
                                    "撤回这条排队消息？",
                                    "撤回后，这条消息将不再发送。",
                                    "撤回消息",
                                    w,
                                    cx,
                                    move |d, _, cx| {
                                        if current(&d.state).as_ref() == Some(&target) {
                                            d.start_action(
                                                target,
                                                Action::Queue {
                                                    queue_id,
                                                    op: "remove".into(),
                                                },
                                                false,
                                                cx,
                                            );
                                        }
                                    },
                                );
                                return;
                            }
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
                    actions = actions.content(self.composer_node(
                        button,
                        &format!("{op}:{}", d.request_id),
                        "button",
                        label,
                        false,
                    ));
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
}
