use super::zeron_wizard::{Wizard, WizardStep};
use super::*;
use gpui_component::{checkbox::Checkbox, radio::Radio};

impl Desk {
    #[cfg(feature = "automation")]
    pub(crate) fn question_input(&self) -> Option<Field> {
        let (_, wizard, fields) = self.controls.wizard.as_ref()?;
        fields.get(wizard.page).cloned()
    }

    pub(super) fn sync_questions(&mut self, cx: &mut Context<Self>) {
        let Some((key, form)) = current(&self.state).zip(
            self.state
                .current
                .as_ref()
                .and_then(|s| s.questionnaire.as_ref()),
        ) else {
            self.controls.wizard = None;
            return;
        };
        if self.controls.wizard.as_ref().is_some_and(|(k, w, _)| {
            k == &key && w.request_id == form.id && w.questions == form.questions
        }) {
            return;
        }
        let fields = form
            .questions
            .iter()
            .map(|q| {
                let field = self.setup_field("填写回答", cx);
                if let Some(value) = &q.prefill {
                    field.update(cx, |f, cx| f.set_text_quiet(value, cx));
                }
                field
            })
            .collect();
        self.controls.wizard = Some((
            key,
            Wizard::new(form.id.clone(), form.questions.clone()),
            fields,
        ));
    }
    pub(super) fn questions(
        &self,
        key: &DraftKey,
        limit: f32,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let (_, wizard, fields) = self.controls.wizard.as_ref().filter(|(k, _, _)| k == key)?;
        let page = wizard.page;
        let q = wizard.current()?;
        let mut panel = self
            .tracked(div(), "question-panel", "group", q.question.clone(), false)
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .max_h(px(limit))
            .rounded(px(tedr_theme::PANEL_RADIUS))
            .shadow_md()
            .border_1()
            .border_color(rgb(self.p.border))
            .bg(rgb(self.p.canvas));
        let mut options = div()
            .id("question-options")
            .flex()
            .flex_col()
            .gap_1()
            .min_h_0()
            .max_h(px((limit - 100.).max(60.)))
            .overflow_y_scroll()
            .child(
                div()
                    .text_color(rgb(self.p.muted))
                    .text_size(px(13.))
                    .child(wizard.counter()),
            )
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .mb_2()
                    .child(q.question.clone()),
            );
        for (i, label) in q.options.iter().enumerate() {
            let checked = wizard.is_picked(i);
            let request = wizard.request_id.clone();
            let select = cx.listener(move |desk, _: &bool, _, cx| {
                if let Some((_, w, _)) = &mut desk.controls.wizard
                    && w.request_id == request
                    && w.page == page
                {
                    w.select(i);
                    cx.notify();
                }
            });
            let id = format!("question-option:{i}");
            let button = if q.multi_select {
                Checkbox::new(("multi", i))
                    .checked(checked)
                    .label(label.clone())
                    .on_change(select)
                    .into_any_element()
            } else {
                Radio::new(("single", i))
                    .checked(checked)
                    .label(label.clone())
                    .on_change(select)
                    .into_any_element()
            };
            options = options.child(self.composer_node(button, &id, "button", label, checked));
        }
        let field = fields.get(page)?;
        if q.allow_other {
            options = options.child(self.form_field("question-text", field));
        }
        panel = panel.child(options);
        let enabled = !self.controls.busy(key)
            && (wizard.page_has_pick() || !field.read(cx).text().trim().is_empty());
        let mut footer = div().flex().gap_2().justify_end();
        if page > 0 {
            footer = footer.child(
                Button::new("question-back")
                    .ghost()
                    .label("上一题")
                    .on_click(cx.listener(|d, _, _, cx| {
                        if let Some((_, w, _)) = &mut d.controls.wizard {
                            w.back();
                            cx.notify();
                        }
                    })),
            );
        }
        let label = if page + 1 == wizard.questions.len() {
            "提交回答"
        } else {
            "下一题"
        };
        let next = Button::new("question-next")
            .primary()
            .disabled(!enabled)
            .label(label)
            .on_click(cx.listener(|d, _, _, cx| {
                let Some((key, w, fields)) = &mut d.controls.wizard else {
                    return;
                };
                let f = fields[w.page].read(cx);
                if f.is_composing() {
                    return;
                }
                w.set_typed(f.text().to_owned());
                if let WizardStep::Done(values) = w.advance() {
                    let action = Action::Answer {
                        ask_id: w.request_id.clone(),
                        answers: values
                            .into_iter()
                            .map(|a| (a.question_id, a.labels))
                            .collect(),
                    };
                    let key = key.clone();
                    d.start_action(key, action, false, cx);
                }
                cx.notify();
            }));
        Some(panel.child(footer.child(self.composer_node(
            next,
            "question-next",
            "button",
            label,
            false,
        ))))
    }
}
