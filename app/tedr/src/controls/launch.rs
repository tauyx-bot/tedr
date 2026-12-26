use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) enum Agent {
    #[default]
    Codex,
    Pi,
    Cursor,
    Custom,
}

impl Agent {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Pi => "Pi",
            Self::Cursor => "Cursor",
            Self::Custom => "自定义命令",
        }
    }
    pub(super) fn program(self) -> Option<&'static str> {
        match self {
            Self::Codex => Some("codex"),
            Self::Pi => Some("pi"),
            Self::Cursor => Some("cursor-agent"),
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

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Sandbox {
    #[default]
    Default,
    ReadOnly,
    Workspace,
}
impl Sandbox {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Default => "默认权限",
            Self::ReadOnly => "只读",
            Self::Workspace => "工作区写入",
        }
    }
    fn value(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::ReadOnly => Some("read-only"),
            Self::Workspace => Some("workspace-write"),
        }
    }
}

pub(super) fn launch(
    agent: Agent,
    permission: Sandbox,
    model: &str,
    custom: &str,
    project: Option<&str>,
    prompt: &str,
) -> Option<Action> {
    let model = model.trim();
    let cwd = project.filter(|s| !s.trim().is_empty());
    let mut argv = if let Some(program) = agent.program() {
        if prompt.trim().is_empty() || model.contains(['\r', '\n', '\0']) || model.starts_with('-')
        {
            return None;
        }
        let mut args = vec![program.to_owned()];
        if !model.is_empty() {
            args.extend(["--model".to_owned(), model.to_owned()]);
        }
        if agent == Agent::Codex
            && let Some(mode) = permission.value()
        {
            args.extend(["--sandbox".into(), mode.into()]);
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
        self.permission = Sandbox::Default;
        self.form = None;
        self.agent = match machine.and_then(|m| self.agents.get(m)).map(String::as_str) {
            Some("pi") => Agent::Pi,
            Some("cursor") if cfg!(feature = "automation") => Agent::Cursor,
            _ => Agent::Codex,
        };
    }
    pub(super) fn model_key(&self) -> String {
        format!(
            "{}:{}",
            self.machine.as_deref().unwrap_or_default(),
            self.agent.label()
        )
    }
    pub(super) fn model(&self) -> &str {
        self.models
            .get(&self.model_key())
            .map_or("", String::as_str)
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
        let Some(key) = self.composer_key() else {
            return;
        };
        let Some(field) = self.input.clone() else {
            return;
        };
        if !self.is_home()
            || !online(&self.state, &key.0)
            || self.controls.busy(&key)
            || field.read(cx).is_composing()
        {
            return;
        }
        let agent = self.controls.agent;
        let form = self
            .controls
            .form
            .as_ref()
            .filter(|_| agent == Agent::Custom);
        let model = self.controls.model();
        if form.is_some_and(|f| f.command.read(cx).is_composing() || f.cwd.read(cx).is_composing())
            || self.controls.menu == Some(Menu::Model)
        {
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
        let Some(mut action) = launch(
            agent,
            self.controls.permission,
            model,
            custom,
            project,
            &prompt,
        ) else {
            self.controls
                .notice(&key, "请检查任务、命令、模型或参数长度".into());
            cx.notify();
            return;
        };
        if let Action::Run { images, .. } = &mut action {
            *images = photos;
        }
        self.controls.menu = None;
        self.controls.pending.insert(key.clone());
        self.controls.notice(&key, "正在启动…".into());
        cx.notify();
        let rx = submit(&key.0, None, action);
        cx.spawn(async move |this, cx| {
            let reply = receive(rx, cx).await;
            let _ = this.update(cx, |desk, cx| {
                desk.controls.pending.remove(&key);
                match reply {
                    Reply::Started(id) => {
                        if !field.read(cx).is_composing() && field.read(cx).text() == text {
                            field.update(cx, |f, cx| f.clear(cx));
                        }
                        desk.controls.files.remove(&key);
                        desk.controls.notices.remove(&key);
                        if desk.is_home() && desk.composer_key().as_ref() == Some(&key) {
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
