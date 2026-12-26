use super::*;

impl Desk {
    pub(crate) fn button(
        &self,
        id: &'static str,
        label: &'static str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let b = Button::new(id).compact().label(label).disabled(!enabled);
        let b = match id {
            "send" | "run-submit" => b.primary(),
            "interrupt-confirm" => b.danger(),
            _ => b.ghost(),
        };
        let b = b.on_click(cx.listener(move |desk, _, w, cx| {
            if !enabled {
                return;
            }
            match id {
                "model-clear" | "model-apply" | "preview-close" => {
                    if id != "preview-close"
                        && let Some(f) = desk.composer_model_input()
                    {
                        if f.read(cx).is_composing() {
                            return;
                        }
                        let model = f.read(cx).value().trim().to_owned();
                        let key = desk.controls.model_key();
                        if id == "model-clear" || model.is_empty() {
                            desk.controls.models.remove(&key);
                        } else if model.starts_with('-')
                            || model.contains(['\r', '\n', '\0'])
                            || model.len() > 256
                        {
                            return;
                        } else {
                            desk.controls.models.insert(key, model);
                        }
                        desk.controls.model_input = None;
                        desk.state.touched = true;
                        desk.save_preferences();
                    }
                    desk.controls.menu = None;
                    if let Some(input) = &desk.input {
                        w.focus(&input.read(cx).focus.clone(), cx);
                    }
                    cx.notify();
                }
                "font-up" | "font-down" => {
                    desk.state.font = if id == "font-up" {
                        (desk.state.font + 1).min(18)
                    } else {
                        (desk.state.font - 1).max(13)
                    };
                    desk.state.touched = true;
                    desk.update_font(cx);
                    desk.save_preferences();
                }
                "run-submit" => desk.start_home(cx),
                "send" => desk.send_draft(cx),
                "put" => desk.attach(cx),
                "interrupt" => desk.interrupt(false, cx),
                "interrupt-confirm" => desk.interrupt(true, cx),
                "interrupt-cancel" => {
                    desk.controls.confirm = None;
                    cx.notify();
                }
                _ => {}
            }
        }));
        let host = div().flex().flex_none().child(b);
        #[cfg(feature = "automation")]
        let host = if let Some(layout) = self.layout.clone() {
            host.on_children_prepainted(move |bounds, window, _| {
                if let Some(button) = bounds.first() {
                    layout.record(id, "button", label, false, false, *button, window);
                }
            })
        } else {
            host
        };
        host
    }
    pub(super) fn form_field(&self, _id: &'static str, field: &Field) -> Div {
        let host = div()
            .p_2()
            .rounded_md()
            .bg(rgb(self.p.canvas))
            .border_1()
            .border_color(rgb(self.p.border))
            .child(field.clone());
        #[cfg(feature = "automation")]
        let host = if let Some(layout) = self.layout.clone() {
            let input = field.clone();
            host.on_children_prepainted(move |bounds, w, cx| {
                if let Some(b) = bounds.first() {
                    let f = input.read(cx);
                    layout.record(
                        _id,
                        "textbox",
                        f.text(),
                        false,
                        f.focus.is_focused(w),
                        *b,
                        w,
                    );
                }
            })
        } else {
            host
        };
        host
    }
}
