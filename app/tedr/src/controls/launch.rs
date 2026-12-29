use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) enum Agent {
    #[default]
    Codex,
    Pi,
    Cursor,
    Claude,
    Custom,
}

impl Agent {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Pi => "Pi",
            Self::Cursor => "Cursor",
            Self::Claude => "Claude Code",
            Self::Custom => "自定义命令",
        }
    }
    pub(super) fn program(self) -> Option<&'static str> {
        match self {
            Self::Codex => Some("codex"),
            Self::Pi => Some("pi"),
            Self::Cursor => Some("cursor-agent"),
            Self::Claude => Some("claude"),
            Self::Custom => None,
        }
    }
    pub(super) fn provider(self) -> Option<&'static str> {
        match self {
            Self::Cursor => Some("cursor"),
            _ => self.program(),
        }
    }
}

pub(super) fn launch(
    agent: Agent,
    plan: bool,
    model: &str,
    custom: &str,
    project: Option<&str>,
    prompt: &str,
) -> Option<Action> {
    let model = model.trim();
    let cwd = project.filter(|s| !s.trim().is_empty());
    let mut argv = if let Some(program) = agent.program() {
        if model.is_empty()
            || prompt.trim().is_empty()
            || model.contains(['\r', '\n', '\0'])
            || model.starts_with('-')
        {
            return None;
        }
        let mut args = vec![program.to_owned()];
        if !model.is_empty() {
            args.extend(["--model".to_owned(), model.to_owned()]);
        }
        if matches!(agent, Agent::Codex | Agent::Claude) && plan {
            args.push("--plan".into());
        }
        args
    } else {
        let Action::Run { argv, .. } = run_action(custom, "")? else {
            return None;
        };
        argv
    };
    if !prompt.trim().is_empty() {
        if prompt.starts_with('-') {
            argv.push("--".into());
        }
        argv.push(prompt.to_owned());
    }
    let valid = |s: &str| !s.contains('\0') && s.encode_utf16().count() <= 8192;
    if argv.len() > 128 || !argv.iter().all(|s| valid(s)) || cwd.is_some_and(|s| !valid(s)) {
        return None;
    }
    Some(Action::Run {
        thinking: None,
        images: vec![],
        argv,
        cwd: cwd.map(str::to_owned),
    })
}

impl Controls {
    pub(crate) fn reset_machine(&mut self) {
        self.machine = None;
    }
    pub(crate) fn sync_machine(&mut self, machine: Option<&str>) {
        if self.machine.as_deref() == machine {
            return;
        }
        self.machine = machine.map(str::to_owned);
        self.menu = None;
        self.model_input = None;
        self.plan = false;
        self.form = None;
        self.agent = match machine.and_then(|m| self.agents.get(m)).map(String::as_str) {
            Some("pi") => Agent::Pi,
            Some("cursor") => Agent::Cursor,
            Some("claude") => Agent::Claude,
            _ => Agent::Codex,
        };
    }
}

impl Desk {
    pub(super) fn setup_field(&self, hint: &'static str, cx: &mut Context<Self>) -> Field {
        let p = self.p;
        let field = cx.new(|cx| {
            let mut f = MultilineInput::new(cx);
            f.set_appearance(
                FontConfig::default(),
                Theme {
                    foreground: p.text,
                    muted: p.muted,
                    active: p.selected,
                    cursor: p.accent,
                },
                cx,
            );
            f.reset_history(true);
            f.set_placeholder_with(move || hint.into(), cx);
            f
        });
        cx.subscribe(&field, |_, _, _: &multiline_input::Changed, cx| cx.notify())
            .detach();
        field
    }

    pub(super) fn choose_agent(&mut self, agent: Agent, w: &mut Window, cx: &mut Context<Self>) {
        self.controls.agent = agent;
        if let (Some(machine), Some(program)) = (&self.state.machine, agent.provider()) {
            self.controls.agents.insert(machine.clone(), program.into());
            self.state.touched = true;
            self.save_preferences();
        }
        self.controls.menu = None;
        if agent == Agent::Custom {
            if self.controls.form.is_none() {
                self.controls.form = Some(Form {
                    command: self.setup_field("命令与参数", cx),
                    cwd: self.setup_field("工作目录（可选）", cx),
                });
            }
            if let Some(form) = &self.controls.form {
                w.focus(&form.command.read(cx).focus.clone(), cx);
            }
        } else if let Some(field) = &self.input {
            w.focus(&field.read(cx).focus.clone(), cx);
        }
        cx.notify();
    }

    pub(super) fn start_home(&mut self, cx: &mut Context<Self>) {
        if !self.can_chat() {
            return;
        }
        let Some(key) = self.composer_key() else {
            return;
        };
        let Some(field) = self.input.clone() else {
            return;
        };
        if !self.is_home()
            || !online(&self.state, &key.0)
            || self.controls.busy(&key)
            || !self.draft_ready(&key, cx)
        {
            return;
        }
        let agent = self.controls.agent;
        if self.state.project.is_none() {
            self.controls.notice(&key, "请先选择或新建项目".into());
            cx.notify();
            return;
        }
        let form = self
            .controls
            .form
            .as_ref()
            .filter(|_| agent == Agent::Custom);
        let model = self.selected_model().unwrap_or_default();
        if agent != Agent::Custom && self.selected_model().is_none() {
            return;
        }
        if self.controls.menu == Some(Menu::Model) {
            return;
        }
        let custom = form.map_or("", |f| f.command.read(cx).text());
        let project = form
            .map(|f| f.cwd.read(cx).text().trim())
            .filter(|s| !s.is_empty())
            .or(self.state.project.as_deref());
        let text = field.read(cx).text().to_owned();
        let mut prompt = self.controls.with_files(&key, &text);
        let photos = self.controls.images(&key);
        if !photos.is_empty() && prompt.trim().is_empty() {
            prompt = "请查看图片".into();
        }
        let Some(mut action) = launch(agent, self.controls.plan, model, custom, project, &prompt)
        else {
            self.controls
                .notice(&key, "请检查任务、命令、模型或参数长度".into());
            cx.notify();
            return;
        };
        if let Action::Run {
            images, thinking, ..
        } = &mut action
        {
            *thinking = self.selected_effort().map(str::to_owned);
            *images = photos;
        }
        let mut message = text.clone();
        if let Some(files) = self.controls.files.get(&key) {
            for file in files {
                if !message.is_empty() {
                    message.push('\n');
                }
                message.push_str(&file.name());
            }
        }
        let Some(local_id) = self.reader.update(cx, |v, cx| {
            cx.notify();
            v.chat.as_mut().and_then(|chat| chat.engage(message))
        }) else {
            return;
        };
        self.controls.menu = None;
        self.controls.pending.insert(key.clone());
        self.controls.notices.remove(&key);
        field.update(cx, |f, cx| f.set_text_quiet("", cx));
        cx.notify();
        let rx = submit(&key.0, None, action);
        cx.spawn(async move |this, cx| {
            let reply = receive(rx, cx).await;
            let _ = this.update(cx, |desk, cx| {
                desk.controls.pending.remove(&key);
                let owns = desk
                    .reader
                    .read(cx)
                    .chat
                    .as_ref()
                    .is_some_and(|c| c.owns_send(local_id));
                if !matches!(&reply, Reply::Started(_)) {
                    if owns {
                        desk.reader.update(cx, |v, cx| {
                            if let Some(chat) = &mut v.chat {
                                chat.reject();
                                cx.notify();
                            }
                        });
                    }
                    field.update(cx, |f, cx| {
                        if !f.is_composing() {
                            let draft = if f.text().is_empty() {
                                text.clone()
                            } else {
                                format!("{text}\n{}", f.text())
                            };
                            f.rewrite(&draft, draft.len()..draft.len(), cx);
                        }
                    });
                }
                match reply {
                    Reply::Started(id) => {
                        if let Some(store) = &desk.store {
                            store.save(
                                &key.0,
                                &key.1,
                                if owns { "" } else { field.read(cx).text() },
                            );
                            if owns {
                                store.save(&key.0, &id, field.read(cx).text());
                            }
                        }
                        desk.controls.files.remove(&key);
                        desk.controls.notices.remove(&key);
                        if owns && desk.is_home() && desk.composer_key().as_ref() == Some(&key) {
                            desk.show_session(&key.0, &id, cx);
                        }
                    }
                    Reply::Failed(error) => {
                        desk.controls.notice(&key, format!("启动失败：{error}"))
                    }
                    _ => desk
                        .controls
                        .notice(&key, "启动未确认，请核对会话列表".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
