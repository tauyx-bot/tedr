use super::*;
use tedr_protocol::WatchMode;

type Key = (String, String);
// Readers never own the session's settings, approvals, or queued actions.
pub(super) struct ReaderSession {
    pub machine_id: String,
    pub id: String,
    pub cwd: String,
    pub status: tedr_protocol::SessionStatus,
    pub timeline: bool,
    pub external: Option<String>,
}

pub(crate) struct ChatView {
    pub(crate) chat: Option<Chat>,
    pub(crate) p: Palette,
    pub(super) session: Option<ReaderSession>,
    pub(super) draft: Option<Key>,
    pub(super) font: u8,
    pub(super) mode: WatchMode,
    pub(super) online: bool,
    pub(super) children: std::collections::HashMap<String, String>,
    resend: bool,
    pub(crate) rich: crate::rich::Cache,
    pub(super) bookmarks: std::rc::Rc<std::cell::RefCell<hashlink::LinkedHashMap<Key, Bookmark>>>,
    pub(super) primary: bool,
    #[cfg(feature = "automation")]
    pub(super) layout: Option<crate::automation::Layout>,
}

pub(super) enum Action {
    TasksChanged,
    Edit(String),
    Quote(String),
    Resend(String),
    Open(String),
    ExportFailed,
}
pub(crate) struct Request {
    pub(super) key: Key,
    pub(super) instance: u64,
    pub(super) action: Action,
}
impl EventEmitter<Request> for ChatView {}

impl ChatView {
    pub(crate) fn update_font(&mut self, font: u8, cx: &mut Context<Self>) {
        if self.font != font {
            self.font = font;
            cx.notify();
        }
    }
    pub(crate) fn reading_focus(&self) -> Option<FocusHandle> {
        self.chat.as_ref().map(|c| c.focus.clone())
    }
    pub(crate) fn paused_helper_status(&self, s: &Session) -> Option<String> {
        let parent = s.relation.as_ref()?.parent.as_ref()?;
        let native = s.id.strip_prefix(&s.machine_id)?.strip_prefix(":codex:")?;
        self.bookmarks
            .borrow()
            .get(&(s.machine_id.clone(), parent.clone()))?
            .view
            .as_ref()?
            .0
            .helper_status(native)
            .map(str::to_owned)
    }
    pub(crate) fn helper_status(&self, s: &Session) -> Option<&str> {
        let chat = self.chat.as_ref()?;
        if s.machine_id != chat.key.0 || s.relation.as_ref()?.parent.as_ref()? != &chat.key.1 {
            return None;
        }
        let native = s.id.strip_prefix(&s.machine_id)?.strip_prefix(":codex:")?;
        chat.live
            .as_ref()
            .unwrap_or(&chat.data)
            .helper_status(native)
    }
    pub(super) fn request(&self, action: Action, cx: &mut Context<Self>) {
        if let Some(chat) = &self.chat {
            cx.emit(Request {
                key: chat.key.clone(),
                instance: chat.local_id,
                action,
            });
        }
    }
    pub(crate) fn can_resend(&self) -> bool {
        self.resend && self.mode == WatchMode::Interactive
    }
    pub(crate) fn present(&self) -> bool {
        self.chat.is_some()
    }
    pub(super) fn tracked(
        &self,
        el: Div,
        _id: impl Into<String>,
        _role: &'static str,
        _text: impl Into<String>,
        _selected: bool,
    ) -> Div {
        #[cfg(feature = "automation")]
        if let Some(layout) = &self.layout {
            return el.child(layout.probe(_id.into(), _role, _text.into(), _selected));
        }
        el
    }
}
impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .overflow_hidden()
            .children(self.chat_body(window, cx))
    }
}

impl Desk {
    pub(crate) fn new_reader(
        p: Palette,
        parent: Option<&Entity<ChatView>>,
        cx: &mut Context<Self>,
    ) -> Entity<ChatView> {
        let view = cx.new(|cx: &mut Context<ChatView>| {
            cx.on_release(|v, cx| v.release_chat_images(cx)).detach();
            let main = parent.map(|v| v.read(cx));
            ChatView {
                chat: None,
                p,
                session: None,
                draft: None,
                font: 15,
                mode: WatchMode::ReadOnly,
                online: false,
                children: Default::default(),
                resend: false,
                rich: crate::rich::Cache {
                    docs: main.map(|v| v.rich.docs.clone()).unwrap_or_default(),
                    ..Default::default()
                },
                bookmarks: main.map(|v| v.bookmarks.clone()).unwrap_or_default(),
                primary: main.is_none(),
                #[cfg(feature = "automation")]
                layout: None,
            }
        });
        cx.subscribe(&view, |d, view, req: &Request, cx| {
            let v = view.read(cx);
            if !v
                .chat
                .as_ref()
                .is_some_and(|c| c.local_id == req.instance && c.key == req.key)
            {
                return;
            }
            match &req.action {
                Action::TasksChanged => cx.notify(),
                Action::Open(id) if v.children.contains_key(id) => d.open_child(id.clone(), cx),
                Action::ExportFailed => {
                    d.nav.error = Some("无法导出计划，请检查保存位置".into());
                    cx.notify();
                }
                _ if view != d.reader
                    || v.mode != WatchMode::Interactive
                    || !d
                        .state
                        .current
                        .as_ref()
                        .is_some_and(|s| s.machine_id == req.key.0 && s.id == req.key.1) => {}
                Action::Resend(id) if d.can_resend() => d.resend(id.clone(), cx),
                Action::Edit(text) | Action::Quote(text) => {
                    let Some(field) = &d.input else { return };
                    if field.read(cx).is_composing() {
                        return;
                    }
                    let draft = field.read(cx).text();
                    let (next, end) = if matches!(req.action, Action::Quote(_)) {
                        let next = tedr_protocol::timeline::append_quote(draft, text);
                        let end = next.len();
                        (next, end)
                    } else {
                        if !d.can_resend() {
                            return;
                        }
                        (
                            if draft.is_empty() || draft == text {
                                text.clone()
                            } else {
                                format!("{text}\n{draft}")
                            },
                            text.len(),
                        )
                    };
                    field.update(cx, |input, cx| input.rewrite(&next, end..end, cx));
                    d.controls.last_editor = None;
                    cx.notify();
                }
                _ => {}
            }
        })
        .detach();
        view
    }
    pub(crate) fn sync_chat(&self, cx: &mut Context<Self>) {
        self.configure_reader(&self.reader, self.state.current.as_ref(), cx);
    }
    pub(crate) fn configure_reader(
        &self,
        view: &Entity<ChatView>,
        s: Option<&Session>,
        cx: &mut Context<Self>,
    ) {
        let primary = view == &self.reader;
        let interactive = primary
            && self.settings.loaded
            && s.is_some_and(|s| {
                self.settings.options.enabled(&s.machine_id, &s.agent)
                    && (s.write_state != tedr_protocol::WriteState::Unavailable
                        || self.state.sessions.iter().any(|row| row.id == s.id))
            });
        #[cfg(feature = "automation")]
        let interactive = interactive && std::env::var_os("TEDR_AUDIT_READ_ONLY").is_none();
        view.update(cx, |v, cx| {
            v.session = s.map(|s| ReaderSession {
                machine_id: s.machine_id.clone(),
                id: s.id.clone(),
                cwd: s.cwd.clone(),
                status: s.status,
                timeline: s.capabilities.iter().any(|v| v == "timeline"),
                external: s
                    .external_turn
                    .as_ref()
                    .filter(|t| t.status == tedr_protocol::timeline::TurnStatus::Running)
                    .map(|t| t.id.clone()),
            });
            v.update_font(self.state.font, cx);
            v.online = self.state.link == Link::Live
                && s.is_some_and(|s| {
                    self.state
                        .data
                        .machines
                        .iter()
                        .any(|m| m.id == s.machine_id && m.online)
                });
            v.mode = if interactive {
                WatchMode::Interactive
            } else {
                WatchMode::ReadOnly
            };
            v.resend = primary && self.can_resend();
            v.draft = if primary && s.is_none() {
                self.composer_key()
            } else {
                None
            };
            v.children.clear();
            if let Some(parent) = s {
                v.children.extend(self.child_labels(parent));
            }
            #[cfg(feature = "automation")]
            if primary {
                v.layout = self.layout.clone();
            }
            v.sync_chat(cx);
            cx.notify();
        });
    }
    pub(crate) fn pending_send(
        &mut self,
        key: &Key,
        id: &str,
        text: Option<&String>,
        cx: &mut Context<Self>,
    ) {
        self.reader
            .update(cx, |v, cx| v.pending_send(key, id, text, cx));
    }
}
