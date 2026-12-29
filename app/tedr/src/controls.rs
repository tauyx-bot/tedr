use crate::{Desk, DraftKey, Link, State};
use gpui::*;
use gpui_component::{
    Disableable,
    button::{Button, ButtonVariants},
};
use multiline_input::{FontConfig, MultilineInput, Theme};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tedr_protocol::control::{Action, Reply, submit};
mod approval;
mod attachments;
mod composer;
mod editor;
mod launch;
mod menus;
mod questions;
mod queue;
mod selection;
mod sheprd_composer;
#[cfg(test)]
mod tests;
mod toolbar;
mod view;
mod zeron_chips;
mod zeron_wizard;
use attachments::Attachment;
use gpui_component::{Icon, Selectable};
use gpui_kit_assets::IconName as Glyph;
use launch::Agent;
use menus::Menu;

type Field = Entity<MultilineInput>;
pub(super) struct Form {
    pub command: Field,
    pub cwd: Field,
}
#[derive(Default)]
pub(super) struct Controls {
    pub(super) takeover: Option<DraftKey>,
    pub(super) last_editor: Option<EntityId>,
    wizard: Option<(DraftKey, zeron_wizard::Wizard, Vec<Field>)>,
    pub form: Option<Form>,
    pending: HashSet<DraftKey>,
    notices: HashMap<DraftKey, String>,
    confirm: Option<DraftKey>,
    rejected_interrupt: Option<(DraftKey, std::time::Instant)>,
    agent: Agent,
    plan: bool,
    model_cursor: usize,
    effort_cursor: Option<usize>,
    selections: HashMap<(DraftKey, String), selection::Target>,
    effort_view: Option<(String, Vec<String>, Option<String>)>,
    effort_slider: Option<Entity<gpui_component::slider::SliderState>>,
    model_scroll: ScrollHandle,
    menu: Option<Menu>,
    pub(crate) agents: HashMap<String, String>,
    model_input: Option<Entity<gpui_component::input::InputState>>,
    choices: Option<Vec<menus::ModelChoice>>,
    machine: Option<String>,
    files: HashMap<DraftKey, Vec<Attachment>>,
    selected: Option<DraftKey>,
    input_watch: Option<(EntityId, Subscription)>,
    last_hint: Option<((String, String, &'static str), std::time::Instant)>,
}
impl Controls {
    pub fn busy(&self, key: &DraftKey) -> bool {
        self.pending.contains(key) || self.selections.keys().any(|(k, _)| k == key)
    }
    fn notice(&mut self, key: &DraftKey, message: String) {
        if self.notices.len() >= 64 && !self.notices.contains_key(key) {
            if let Some(old) = self.notices.keys().next().cloned() {
                self.notices.remove(&old);
            }
        }
        self.notices.insert(key.clone(), message);
    }
}

fn online(state: &State, machine: &str) -> bool {
    state.link == Link::Live
        && state
            .data
            .machines
            .iter()
            .any(|m| m.id == machine && m.online)
}
fn current(state: &State) -> Option<DraftKey> {
    state
        .current
        .as_ref()
        .map(|s| (s.machine_id.clone(), s.id.clone()))
}
fn allowed(state: &State, key: &DraftKey, cap: &str) -> bool {
    online(state, &key.0)
        && state.current.as_ref().is_some_and(|s| {
            s.machine_id == key.0
                && s.write_state == tedr_protocol::WriteState::Writable
                && s.id == key.1
                && (cap == "choose" || s.status != tedr_protocol::SessionStatus::Blocked)
                && s.capabilities.iter().any(|c| c == cap)
        })
}
fn run_action(command: &str, cwd: &str) -> Option<Action> {
    if command.contains(['\0', '\n', '\r']) || cwd.contains(['\0', '\n', '\r']) {
        return None;
    }
    let argv = shlex::split(command)?;
    if argv.first()?.trim().is_empty() {
        return None;
    }
    Some(Action::Run {
        thinking: None,
        images: vec![],
        argv,
        cwd: (!cwd.trim().is_empty()).then(|| cwd.trim().to_string()),
    })
}

// Keep the exact pending draft until delivery is known. Never write into the newly selected field.
#[cfg(test)]
fn merge(existing: &str, sent: Option<&str>, reply: &Reply) -> Option<String> {
    if let Some(text) = sent {
        if matches!(reply, Reply::Submitted | Reply::Queued) || existing == text {
            return None;
        }
        return Some(if existing.is_empty() {
            text.to_owned()
        } else {
            format!("{text}\n{existing}")
        });
    }
    if let Reply::Uploaded(path) = reply
        && !path.is_empty()
    {
        let sep = if existing.is_empty() || existing.ends_with(char::is_whitespace) {
            ""
        } else {
            " "
        };
        return Some(format!("{existing}{sep}{path}"));
    }
    None
}

impl Desk {
    pub(crate) fn select_enabled_agent(&mut self) {
        if !self.is_home() || self.can_chat() {
            return;
        }
        let candidates = [Agent::Codex, Agent::Pi, Agent::Cursor, Agent::Claude];
        if let Some(agent) = candidates
            .into_iter()
            .find(|a| self.agent_enabled(a.provider().unwrap_or_default()))
        {
            self.controls.agent = agent;
        }
        self.controls.menu = None;
    }
    pub(crate) fn composer_key(&self) -> Option<DraftKey> {
        if self.is_home() {
            Some((
                self.state.machine.clone()?,
                format!("new:{}", self.state.project.as_deref().unwrap_or_default()),
            ))
        } else {
            current(&self.state)
        }
    }
    pub(super) fn sync_controls(&mut self, cx: &mut Context<Self>) {
        self.sync_questions(cx);
        let selected = self.composer_key();
        if self.controls.selected != selected {
            self.controls.selected = selected.clone();
            self.controls.menu = None;
            self.controls.confirm = None;
        }
        self.check_interrupt_status();
        if self.controls.confirm.as_ref() != selected.as_ref()
            || !self
                .state
                .current
                .as_ref()
                .is_some_and(|s| s.status == tedr_protocol::SessionStatus::Unknown)
            || !selected
                .as_ref()
                .is_some_and(|k| allowed(&self.state, k, "interrupt"))
        {
            self.controls.confirm = None;
        }
    }
    // A rejection can arrive before the matching status snapshot on the other socket.
    // Only offer a fresh confirmation; never replay an interrupt on our own.
    fn check_interrupt_status(&mut self) {
        let Some((key, at)) = &self.controls.rejected_interrupt else {
            return;
        };
        if at.elapsed() > Duration::from_secs(2) || !allowed(&self.state, key, "interrupt") {
            self.controls.rejected_interrupt = None;
        } else if self
            .state
            .current
            .as_ref()
            .is_some_and(|s| s.status == tedr_protocol::SessionStatus::Unknown)
        {
            self.controls.confirm = Some(key.clone());
            self.controls.rejected_interrupt = None;
        }
    }
    pub(super) fn send_shortcut(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = &self.input else { return };
        let settings = self
            .controls
            .form
            .iter()
            .flat_map(|f| [&f.command, &f.cwd])
            .find(|f| f.read(cx).focus.is_focused(w));
        if let Some(field) = settings {
            if !field.read(cx).is_composing()
                && matches!(e.keystroke.key.as_str(), "enter" | "escape")
            {
                self.controls.menu = None;
                w.focus(&input.read(cx).focus.clone(), cx);
                cx.stop_propagation();
                w.prevent_default();
                cx.notify();
            }
            return;
        }
        if input.read(cx).is_composing() {
            return;
        }
        if e.keystroke.key == "escape" && self.controls.menu.take().is_some() {
            cx.stop_propagation();
            w.prevent_default();
            cx.notify();
            return;
        }
        let m = e.keystroke.modifiers;
        if e.keystroke.key != "enter" || m.shift || m.alt || !input.read(cx).focus.is_focused(w) {
            return;
        }
        cx.stop_propagation();
        w.prevent_default();
        if !e.is_held && self.controls.menu.is_none() && self.controls.confirm.is_none() {
            self.send_draft(cx);
        }
    }
    fn action_enabled(&self, key: &DraftKey, cap: &str) -> bool {
        (matches!(cap, "choose" | "interrupt") || self.can_chat())
            && allowed(&self.state, key, cap)
            && !self.controls.busy(key)
            && self.controls.pending.len() < 64
    }
    fn draft_ready(&self, key: &DraftKey, cx: &App) -> bool {
        let Some(input) = &self.input else {
            return false;
        };
        let input = input.read(cx);
        if input.is_composing() || !self.can_chat() {
            return false;
        }
        if self.is_home() && self.controls.agent == Agent::Custom {
            return self.controls.form.as_ref().is_some_and(|form| {
                let command = form.command.read(cx);
                !command.is_composing()
                    && !form.cwd.read(cx).is_composing()
                    && !command.text().trim().is_empty()
            });
        }
        !input.text().trim().is_empty()
            || self
                .controls
                .files
                .get(key)
                .is_some_and(|items| !items.is_empty())
    }
    fn send_draft(&mut self, cx: &mut Context<Self>) {
        if !self.can_chat() {
            return;
        }
        if self.is_home() {
            self.start_home(cx);
            return;
        }
        let Some(key) = current(&self.state) else {
            return;
        };
        let Some(input) = &self.input else { return };
        if !self.draft_ready(&key, cx) {
            return;
        }
        let text = self.controls.with_files(&key, input.read(cx).text());
        let images = self.controls.images(&key);
        self.start_action(key, Action::Send { text, images }, true, cx);
    }
    pub(crate) fn resend(&mut self, source: String, cx: &mut Context<Self>) {
        if self.is_home()
            || source.is_empty()
            || self.state.current.as_ref().is_none_or(|s| {
                s.write_state != tedr_protocol::WriteState::Writable
                    || !s.capabilities.iter().any(|v| v == "send")
            })
        {
            return;
        }
        if let Some(key) = current(&self.state) {
            self.start_action(key, Action::Resend { source }, false, cx);
        }
    }
    fn interrupt(&mut self, confirmed: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = current(&self.state) else {
            return;
        };
        if !allowed(&self.state, &key, "interrupt") {
            return;
        }
        let needs = self
            .state
            .current
            .as_ref()
            .is_some_and(|s| s.status == tedr_protocol::SessionStatus::Unknown);
        if !needs && !confirmed {
            let Some(session) = &self.state.current else {
                return;
            };
            let started = session.updated_at;
            Self::confirm_risk(
                &format!("中断「{}」的任务？", self.display_title(session)),
                "将停止当前执行，已经写入的文件不会自动还原。",
                "中断任务",
                w,
                cx,
                move |d, w, cx| {
                    if current(&d.state) == Some(key)
                        && d.state
                            .current
                            .as_ref()
                            .is_some_and(|s| s.updated_at == started)
                    {
                        d.interrupt(true, w, cx);
                    }
                },
            );
            return;
        }
        if needs && (!confirmed || self.controls.confirm.as_ref() != Some(&key)) {
            self.controls.confirm = Some(key);
            cx.notify();
            return;
        }
        self.start_action(
            key,
            Action::Interrupt {
                confirm_unknown: needs && confirmed,
            },
            false,
            cx,
        );
    }
    fn start_action(
        &mut self,
        key: DraftKey,
        action: Action,
        consume: bool,
        cx: &mut Context<Self>,
    ) {
        let cap = match &action {
            Action::Choose { .. } | Action::Answer { .. } => "choose",
            Action::Setting { .. } => "setting",
            Action::Send { .. } | Action::Resend { .. } | Action::Queue { .. } => "send",
            Action::Put { .. } => "put",
            Action::Interrupt { .. } => "interrupt",
            _ => return,
        };
        if !self.action_enabled(&key, cap) {
            return;
        }
        let Some(field) = self.drafts.get(&key).cloned() else {
            return;
        };
        let sent = if consume && matches!(&action, Action::Send { .. }) {
            if field.read(cx).is_composing() {
                return;
            }
            let original = field.read(cx).text().to_owned();
            Some(original)
        } else {
            None
        };
        self.controls.confirm = None;
        self.controls.pending.insert(key.clone());
        self.controls.notice(
            &key,
            match cap {
                "send" | "choose" => "正在发送…",
                "put" => "正在上传…",
                _ => "正在中断…",
            }
            .into(),
        );
        cx.notify();
        self.controls.rejected_interrupt = None;
        let first_interrupt = matches!(
            action,
            Action::Interrupt {
                confirm_unknown: false
            }
        );
        let preview = match &action {
            Action::Send { text, .. }
                if self
                    .state
                    .current
                    .as_ref()
                    .is_some_and(|s| s.status == tedr_protocol::SessionStatus::Idle) =>
            {
                Some(text.clone())
            }
            _ => None,
        };
        let (id, rx) = tedr_protocol::control::submit_identified(&key.0, Some(&key.1), action);
        if let Some(text) = preview.as_ref() {
            self.pending_send(&key, &id, Some(text), cx);
        }
        cx.spawn(async move |this, cx| {
            let reply = receive(rx, cx).await;
            if preview.is_some() && !matches!(reply, Reply::Submitted) {
                let _ = this.update(cx, |d, cx| d.pending_send(&key, &id, None, cx));
            }
            loop {
                let result = this.update(cx, |desk, cx| {
                    if (sent.is_some() || matches!(reply, Reply::Uploaded(_)))
                        && field.read(cx).is_composing()
                    {
                        return false;
                    }
                    if consume && matches!(reply, Reply::Queued | Reply::Submitted) {
                        desk.controls.files.remove(&key);
                        if sent.as_deref() == Some(field.read(cx).text()) {
                            field.update(cx, |f, cx| f.clear(cx));
                        }
                    }
                    desk.controls.pending.remove(&key);
                    if first_interrupt && matches!(reply, Reply::Failed(_)) {
                        desk.controls.rejected_interrupt =
                            Some((key.clone(), std::time::Instant::now()));
                        desk.check_interrupt_status();
                    }
                    desk.controls.notice(
                        &key,
                        match &reply {
                            Reply::Queued => "已排队".into(),
                            Reply::Submitted => "已提交".into(),
                            Reply::Unconfirmed => "送达未确认，请检查聊天记录".into(),
                            Reply::Uploaded(_) => "附件已上传".into(),
                            Reply::Interrupted => "已中断".into(),
                            Reply::Failed(e) => format!("操作失败：{e}"),
                            _ => "操作未确认".into(),
                        },
                    );
                    cx.notify();
                    true
                });
                if !matches!(result, Ok(false)) {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
            }
        })
        .detach();
    }
}
async fn receive(rx: tedr_protocol::control::PendingReply, _: &mut AsyncApp) -> Reply {
    rx.await.unwrap_or(Reply::Unconfirmed)
}
