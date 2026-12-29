use super::*;

#[derive(Clone, PartialEq, Debug)]
pub(super) struct Target {
    pub model: String,
    pub thinking: Option<String>,
}

impl Target {
    fn failed_write_applies(&self, requested: &Self, model_only: bool) -> bool {
        self.model == requested.model && (model_only || self.thinking == requested.thinking)
    }
}

#[::core::prelude::v1::test]
fn stale_failure_does_not_discard_new_selection() {
    let target = |m: &str, t: &str| Target {
        model: m.into(),
        thinking: Some(t.into()),
    };
    let first = target("a", "low");
    for model_only in [false, true] {
        assert!(first.failed_write_applies(&first, model_only));
        assert!(!target("b", "low").failed_write_applies(&first, model_only));
        assert_eq!(
            target("a", "high").failed_write_applies(&first, model_only),
            model_only
        );
    }
}

impl Desk {
    pub(super) fn selecting(&self) -> Option<&Target> {
        if self.controls.selections.is_empty() {
            return None;
        }
        self.controls
            .selections
            .get(&(self.composer_key()?, self.provider()?.to_owned()))
    }

    // One in-flight write per destination. Re-read the latest target after each acknowledgement.
    pub(super) fn select_config(
        &mut self,
        model: String,
        thinking: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let (Some(key), Some(agent)) = (self.composer_key(), self.provider().map(str::to_owned))
        else {
            return;
        };
        let home = self.is_home();
        if !self.can_chat()
            || !online(&self.state, &key.0)
            || (!home && !allowed(&self.state, &key, "setting"))
            || self.controls.pending.contains(&key)
        {
            return;
        }
        let dest = (key.clone(), agent.clone());
        let mut applied = self.selected_model().map(|id| Target {
            model: id.into(),
            thinking: self.selected_effort().map(str::to_owned),
        });
        let target = Target { model, thinking };
        if applied.as_ref() == Some(&target) {
            return;
        }
        if let Some(pending) = self.controls.selections.get_mut(&dest) {
            *pending = target;
            return;
        }
        if self.controls.selections.len() >= 64 {
            return;
        }
        self.controls.notices.remove(&key);
        self.controls
            .selections
            .insert(dest.clone(), target.clone());
        let cwd = self.state.project.clone();
        cx.spawn(async move |this, cx| {
            let mut wanted = target;
            loop {
                let model_only = !home && applied.as_ref().is_none_or(|v| v.model != wanted.model);
                let action = if home {
                    Action::Models {
                        provider: agent.clone(),
                        model: Some(wanted.model.clone()),
                        thinking: wanted.thinking.clone(),
                        cwd: cwd.clone(),
                    }
                } else if model_only {
                    Action::Setting {
                        op: "set_model".into(),
                        value: wanted.model.clone(),
                    }
                } else if let Some(level) = &wanted.thinking {
                    Action::Setting {
                        op: "set_thinking".into(),
                        value: level.clone(),
                    }
                } else {
                    break;
                };
                let requested = wanted.clone();
                if model_only {
                    // The model acknowledgement does not confirm a queued effort.
                    wanted.thinking = None;
                }
                let result = receive(
                    submit(&key.0, (!home).then_some(key.1.as_str()), action),
                    cx,
                )
                .await;
                let next = this.update(cx, |desk, cx| {
                    let pending = desk.controls.selections.get(&dest)?.clone();
                    if matches!(result, Reply::Submitted) {
                        applied = Some(wanted.clone());
                    } else if pending.failed_write_applies(&requested, model_only) {
                        desk.controls.selections.remove(&dest);
                        let message = match result {
                            Reply::Failed(e) => e,
                            _ => "配置未确认".into(),
                        };
                        desk.controls.notice(&key, message);
                        cx.notify();
                        return None;
                    }
                    if applied.as_ref() != Some(&pending) {
                        return Some(pending);
                    }
                    desk.controls.selections.remove(&dest);
                    cx.notify();
                    None
                });
                let Ok(Some(next)) = next else { return };
                wanted = next;
            }
            let _ = this.update(cx, |desk, cx| {
                desk.controls.selections.remove(&dest);
                cx.notify();
            });
        })
        .detach();
    }
}
