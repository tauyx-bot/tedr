use super::*;
use gpui_component::{
    Icon, Selectable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    switch::Switch,
};
use gpui_kit_assets::IconName as Glyph;
use tedr_protocol::{
    MachineConfig, MachineStatus, Managed, Management as Op,
    control::{Action, Reply, submit},
    drafts::DesktopOptions,
};

#[derive(Default)]
pub(super) struct SettingsPage {
    restarting: bool,
    pub unread: std::collections::HashSet<DraftKey>,
    pub open: bool,
    pub loaded: bool,
    pub options: DesktopOptions,
    tab: usize,
    selected: String,
    hosts: Vec<String>,
    message: String,
    form: Option<MachineForm>,
    seq: u64,
}
struct MachineForm {
    id: String,
    alias: Entity<InputState>,
    name: Entity<InputState>,
    address: Entity<InputState>,
    paused: bool,
}
impl Desk {
    fn machine_supports(&self, machine: &str, name: &str) -> bool {
        name != "claude"
            || self
                .state
                .data
                .machines
                .iter()
                .any(|m| m.id == machine && m.providers.iter().any(|p| p == name))
    }
    pub(crate) fn agent_enabled(&self, name: &str) -> bool {
        let machine = self.state.machine.as_deref().unwrap_or("local");
        self.settings.options.enabled(machine, name) && self.machine_supports(machine, name)
    }
    pub(crate) fn can_chat(&self) -> bool {
        self.provider().is_some_and(|a| self.agent_enabled(a))
    }
    pub(crate) fn open_settings(&mut self, tab: usize, cx: &mut Context<Self>) {
        self.settings.open = true;
        self.sync_right(cx);
        self.settings.tab = tab;
        self.settings.form = None;
        self.settings.message.clear();
        self.settings.seq += 1;
        self.settings.selected = self.state.machine.clone().unwrap_or_else(|| "local".into());
        cx.notify();
    }
    pub(super) fn back_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.settings.seq += 1;
        self.settings.message.clear();
        if self.settings.form.take().is_none() {
            self.settings.open = false;
            self.sync_right(cx);
            if let Some(input) = &self.input {
                w.focus(&input.read(cx).focus.clone(), cx);
            }
        }
        cx.notify();
    }
    fn manage(&mut self, operation: Op, w: &mut Window, cx: &mut Context<Self>) {
        let risk = match &operation {
            Op::RemoveMachine(id) => Some((
                id,
                "移除机器",
                "将断开连接并移除登记。远端项目文件和历史记录会保留。",
            )),
            Op::UpdateMachine(id) => {
                Some((id, "更新远端 Core", "更新会重新连接，可能中断远端任务。"))
            }
            Op::ReconnectMachine(id)
                if self
                    .state
                    .data
                    .machines
                    .iter()
                    .any(|m| m.id == *id && m.online) =>
            {
                Some((id, "重新连接", "将断开当前连接，暂时无法收发消息。"))
            }
            Op::SaveMachine(c) => self
                .state
                .data
                .machines
                .iter()
                .find(|m| m.id == c.id)
                .and_then(|m| m.detail.as_ref())
                .and_then(|m| {
                    if c.paused && !m.config.paused {
                        Some((&c.id, "暂停连接", "将断开当前连接并暂停自动重连。"))
                    } else if c.alias != m.config.alias || c.address != m.config.address {
                        Some((
                            &c.id,
                            "更改连接目标",
                            "将断开现有连接，并使用新地址或 SSH 别名。",
                        ))
                    } else {
                        None
                    }
                }),
            _ => None,
        };
        if let Some((id, action, detail)) = risk {
            let name = self
                .state
                .data
                .machines
                .iter()
                .find(|m| m.id == *id)
                .map_or(id.as_str(), |m| m.name.as_str());
            Self::confirm_risk(
                &format!("{action}：{name}？"),
                detail,
                action,
                w,
                cx,
                move |d, w, cx| d.manage_confirmed(operation, w, cx),
            );
            return;
        }
        self.manage_confirmed(operation, w, cx);
    }
    fn manage_confirmed(&mut self, operation: Op, w: &mut Window, cx: &mut Context<Self>) {
        let machine = match operation {
            Op::InspectAgents | Op::RefreshModels(_) => self.settings.selected.as_str(),
            _ => "local",
        };
        let saving = matches!(operation, Op::SaveMachine(_));
        let resolve = if let Op::Resolve(alias) = &operation {
            Some(alias.clone())
        } else {
            None
        };
        let rx = submit(machine, None, Action::Manage { operation });
        self.settings.seq += 1;
        let seq = self.settings.seq;
        self.settings.message = "处理中…".into();
        cx.notify();
        let weak = cx.weak_entity();
        w.spawn(cx, async move |cx| {
            let reply = rx.await.unwrap_or(Reply::Unconfirmed);
            let _ = cx.update(|w, cx| {
                weak.update(cx, |d, cx| {
                    if d.settings.seq != seq {
                        return;
                    }
                    d.settings.message = match reply {
                        Reply::Managed(Managed::Hosts(hosts)) => {
                            d.settings.hosts = hosts;
                            String::new()
                        }
                        Reply::Managed(Managed::Address(ip)) => {
                            if let Some(f) = &d.settings.form
                                && resolve.as_deref() == Some(f.alias.read(cx).value().trim())
                            {
                                f.address.update(cx, |i, cx| i.set_value(ip, w, cx));
                                if f.name.read(cx).value().trim().is_empty() {
                                    f.name.update(cx, |i, cx| {
                                        i.set_value(resolve.unwrap_or_default(), w, cx)
                                    });
                                }
                            }
                            String::new()
                        }
                        Reply::Managed(Managed::Info(info)) => info,
                        Reply::Managed(Managed::Saved) => {
                            if saving {
                                d.settings.form = None;
                            }
                            "操作已提交".into()
                        }
                        Reply::Failed(e) => e,
                        _ => "操作未确认，请检查本机 Core 版本和连接".into(),
                    };
                    cx.notify();
                })
            });
        })
        .detach();
    }
    fn edit_machine(&mut self, old: Option<MachineConfig>, w: &mut Window, cx: &mut Context<Self>) {
        let field = |text: String, hint: &'static str, w: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(w, cx).placeholder(hint).default_value(text))
        };
        let alias = field(
            old.as_ref().map(|c| c.alias.clone()).unwrap_or_default(),
            "输入或选择 SSH 别名",
            w,
            cx,
        );
        let name = field(
            old.as_ref().map(|c| c.name.clone()).unwrap_or_default(),
            "显示名称",
            w,
            cx,
        );
        let address = field(
            old.as_ref()
                .map(|c| c.address.to_string())
                .unwrap_or_default(),
            "192.168.x.x",
            w,
            cx,
        );
        cx.subscribe(&alias, |_, _, _: &InputEvent, cx| cx.notify())
            .detach();
        alias.update(cx, |f, cx| f.focus(w, cx));
        let id = old
            .as_ref()
            .map(|c| c.id.clone())
            .unwrap_or_else(|| format!("host-{}", tedr_protocol::new_machine_id()));
        self.settings.form = Some(MachineForm {
            id,
            name,
            alias,
            address,
            paused: old.is_some_and(|c| c.paused),
        });
        self.manage(Op::ListSshHosts, w, cx);
    }
    fn machine_form(&self, f: &MachineForm, cx: &mut Context<Self>) -> Div {
        let mut panel = div().flex().flex_col().gap_3().max_w(px(540.));
        for (key, label, field) in [
            ("host-alias", "SSH 主机", &f.alias),
            ("host-name", "显示名称", &f.name),
            ("host-ip", "局域网 IPv4", &f.address),
        ] {
            let mut row = div()
                .flex()
                .items_center()
                .gap_3()
                .child(div().w(px(112.)).child(label))
                .child(
                    self.tracked(
                        div(),
                        key,
                        "textbox",
                        field.read(cx).value().to_string(),
                        false,
                    )
                    .flex_1()
                    .child(Input::new(field)),
                );
            if key == "host-alias" {
                row = row.child(Button::new("resolve").label("解析").on_click(cx.listener(
                    |d, _, w, cx| {
                        if let Some(f) = &d.settings.form {
                            d.manage(
                                Op::Resolve(f.alias.read(cx).value().trim().to_owned()),
                                w,
                                cx,
                            );
                        }
                    },
                )));
            }
            panel = panel.child(row);
            if key == "host-alias" {
                let query = field.read(cx).value().trim().to_lowercase();
                let mut hosts = div()
                    .id("ssh-hosts")
                    .ml(px(124.))
                    .max_h(px(128.))
                    .overflow_y_scroll();
                for (i, host) in self
                    .settings
                    .hosts
                    .iter()
                    .enumerate()
                    .filter(|(_, h)| h.to_lowercase().contains(&query))
                {
                    let alias = host.clone();
                    hosts = hosts.child(
                        Button::new(("host", i))
                            .ghost()
                            .label(host.clone())
                            .on_click(cx.listener(move |d, _, w, cx| {
                                if let Some(f) = &d.settings.form {
                                    f.alias
                                        .update(cx, |i, cx| i.set_value(alias.clone(), w, cx));
                                    d.manage(Op::Resolve(alias.clone()), w, cx);
                                }
                            })),
                    );
                }
                panel = panel.child(hosts);
            }
        }
        let mut actions = div().flex().justify_end().gap_2().child(
            Button::new("cancel")
                .ghost()
                .label("取消")
                .on_click(cx.listener(|d, _, w, cx| d.back_settings(w, cx))),
        );
        for (test, label) in [(true, "测试连接"), (false, "保存")] {
            actions = actions.child(Button::new(label).label(label).on_click(cx.listener(
                move |d, _, w, cx| {
                    let Some(f) = &d.settings.form else { return };
                    let Ok(address) = f.address.read(cx).value().trim().parse() else {
                        d.settings.message = "请输入有效的局域网 IPv4 地址".into();
                        cx.notify();
                        return;
                    };
                    let c = MachineConfig {
                        id: f.id.clone(),
                        name: f.name.read(cx).value().trim().into(),
                        alias: f.alias.read(cx).value().trim().into(),
                        address,
                        paused: f.paused,
                    };
                    d.manage(
                        if test {
                            Op::TestMachine(c)
                        } else {
                            Op::SaveMachine(c)
                        },
                        w,
                        cx,
                    );
                },
            )));
        }
        panel.child(actions)
    }
    fn settings_row(&self, label: impl Into<SharedString>, right: impl IntoElement) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .py_3()
            .border_b_1()
            .border_color(rgb(self.p.border))
            .child(div().min_w_0().flex_1().child(label.into()))
            .child(right)
    }
    fn machines_page(&self, cx: &mut Context<Self>) -> Div {
        if let Some(f) = &self.settings.form {
            return self.machine_form(f, cx);
        }
        let mut panel = div().flex().flex_col().gap_2().child(
            div().flex().justify_end().child(
                self.tracked(div(), "machine-add", "button", "添加机器", false)
                    .child(
                        Button::new("machine-add")
                            .primary()
                            .icon(Icon::new(Glyph::Plus))
                            .label("添加机器")
                            .on_click(cx.listener(|d, _, w, cx| d.edit_machine(None, w, cx))),
                    ),
            ),
        );
        for (n, m) in self.state.data.machines.iter().enumerate() {
            let Some(detail) = &m.detail else {
                panel = panel.child(self.settings_row(
                    m.name.clone(),
                    div().child(if m.online { "在线" } else { "离线" }),
                ));
                continue;
            };
            let c = detail.config.clone();
            let mut paused = c.clone();
            paused.paused = !paused.paused;
            let mut actions = div().flex().items_center().gap_1().child(
                Button::new(("edit", n)).ghost().label("编辑").on_click(
                    cx.listener(move |d, _, w, cx| d.edit_machine(Some(c.clone()), w, cx)),
                ),
            );
            for (label, op) in [
                (
                    if paused.paused { "暂停" } else { "启用" },
                    Op::SaveMachine(paused),
                ),
                ("重连", Op::ReconnectMachine(m.id.clone())),
                ("更新", Op::UpdateMachine(m.id.clone())),
                ("移除", Op::RemoveMachine(m.id.clone())),
            ] {
                actions = actions.child(
                    Button::new((label, n))
                        .ghost()
                        .compact()
                        .label(label)
                        .on_click(cx.listener(move |d, _, w, cx| {
                            d.manage(op.clone(), w, cx);
                        })),
                );
            }
            let status = match detail.status {
                MachineStatus::Disconnected => "已暂停",
                MachineStatus::Bootstrap => "SSH 引导中",
                MachineStatus::Connecting => "正在连接",
                MachineStatus::Online => "在线",
                MachineStatus::Reconnecting => "重新连接中",
                MachineStatus::Offline => "离线",
            };
            panel = panel.child(self.settings_row(
                format!(
                    "{}  ·  {status}\n{}    {}",
                    m.name, detail.config.address, detail.config.alias
                ),
                actions,
            ));
            if let Some(note) = detail.error.as_ref().or(detail.build.as_ref()) {
                panel = panel.child(
                    div()
                        .text_size(px(13.))
                        .text_color(rgb(self.p.muted))
                        .child(crate::diagnostic("agent-detail", note.clone())),
                );
            }
        }
        panel
    }
    fn agents_page(&self, cx: &mut Context<Self>) -> Div {
        let mut machines = div().flex().flex_wrap().gap_1();
        for (i, m) in self.state.data.machines.iter().enumerate() {
            let id = m.id.clone();
            machines = machines.child(
                Button::new(("agent-host", i))
                    .ghost()
                    .selected(id == self.settings.selected)
                    .label(m.name.clone())
                    .on_click(cx.listener(move |d, _, _, cx| {
                        d.settings.selected = id.clone();
                        d.settings.seq += 1;
                        d.settings.message.clear();
                        cx.notify();
                    })),
            );
        }
        let mut body = div().flex().flex_col().child(machines);
        for (key, label) in [
            ("codex", "Codex   ·   OpenAI App Server"),
            ("pi", "Pi   ·   JSONL RPC"),
            ("cursor", "Cursor   ·   ACP"),
            ("claude", "Claude Code   ·   Stream JSON"),
        ] {
            let machine = self.settings.selected.clone();
            if !self.machine_supports(&machine, key) {
                continue;
            }
            let enabled = self.settings.options.enabled(&machine, key);
            let toggle = Switch::new(key).checked(enabled).on_change(cx.listener(
                move |d, on: &bool, _, cx| {
                    let list = d
                        .settings
                        .options
                        .disabled
                        .entry(machine.clone())
                        .or_default();
                    list.retain(|v| v != key);
                    if !on {
                        list.push(key.into());
                    }
                    d.save_preferences();
                    d.sync(cx);
                },
            ));
            let actions = div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    Button::new(SharedString::from(format!("refresh-{key}")))
                        .ghost()
                        .label("刷新模型")
                        .on_click(cx.listener(move |d, _, w, cx| {
                            d.manage(Op::RefreshModels(key.into()), w, cx)
                        })),
                )
                .child(
                    self.tracked(div(), format!("enabled-{key}"), "switch", label, enabled)
                        .child(toggle),
                );
            body = body.child(self.settings_row(label, actions));
        }
        body.child(
            div().mt_4().child(
                Button::new("inspect-agents")
                    .label("检测安装状态")
                    .on_click(cx.listener(|d, _, w, cx| d.manage(Op::InspectAgents, w, cx))),
            ),
        )
    }
    pub(crate) fn restart_app(&mut self, cx: &mut Context<Self>) {
        if self.settings.restarting {
            return;
        }
        let apply = crate::update::ready();
        self.save_preferences();
        self.settings.restarting = true;
        let rx = submit(
            "local",
            None,
            Action::Manage {
                operation: Op::ShutdownLocal,
            },
        );
        cx.spawn(async move |this, cx| {
            let accepted = matches!(rx.await, Ok(Reply::Managed(Managed::Saved)));
            let _ = this.update(cx, |d, cx| {
                d.settings.restarting = false;
                if !accepted {
                    d.settings.message = "本机 Core 未确认重启，请检查版本".into();
                } else if let Err(e) = tedr_protocol::endpoint::request_remote_restart(
                    &tedr_protocol::endpoint::root(),
                ) {
                    d.settings.message = format!("无法登记远程重启：{e}");
                } else if apply {
                    match crate::update::schedule() {
                        Ok(()) => cx.quit(),
                        Err(e) => d.settings.message = e.to_string(),
                    }
                } else {
                    match std::env::current_exe().and_then(|exe| {
                        std::process::Command::new(exe.with_file_name("tedr.exe"))
                            .arg("--restart-desktop")
                            .spawn()
                    }) {
                        Ok(_) => cx.quit(),
                        Err(e) => d.settings.message = format!("桌面重启失败：{e}"),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn maintenance(&self, cx: &mut Context<Self>) -> Div {
        let panel = div().flex().flex_col().gap_2();
        if self.settings.restarting {
            return panel.child("正在重启…");
        }
        if !crate::update::ready() {
            return panel;
        }
        let label = "重启并应用更新";
        panel.child(
            Button::new("apply-update")
                .label(label)
                .primary()
                .on_click(cx.listener(move |d, _, w, cx| {
                    let count = d
                        .state
                        .data
                        .sessions
                        .iter()
                        .filter(|s| {
                            s.machine_id == "local"
                                && matches!(
                                    s.status,
                                    tedr_protocol::SessionStatus::Working
                                        | tedr_protocol::SessionStatus::Blocked
                                        | tedr_protocol::SessionStatus::Unknown
                                )
                        })
                        .count();
                    if count == 0 && d.state.link == Link::Live {
                        d.restart_app(cx);
                        return;
                    }
                    Self::confirm_risk(
                        &format!("{label}？"),
                        &format!("本机有 {count} 个活动或状态未知的任务，重启可能中断任务。"),
                        label,
                        w,
                        cx,
                        move |d, _, cx| d.restart_app(cx),
                    );
                })),
        )
    }
    pub(crate) fn settings_page(&self, cx: &mut Context<Self>) -> Div {
        let tabs = ["常规", "机器", "Agent", "关于"];
        let mut nav = div()
            .w(px(ui::SIDEBAR))
            .h_full()
            .bg(rgb(self.p.sidebar))
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                self.tracked(div(), "settings-back", "button", "返回", false)
                    .child(
                        Button::new("back")
                            .ghost()
                            .icon(Icon::new(Glyph::ArrowLeft))
                            .label("返回")
                            .on_click(cx.listener(|d, _, w, cx| d.back_settings(w, cx))),
                    ),
            );
        for (i, label) in tabs.iter().copied().enumerate() {
            let selected = self.settings.tab == i;
            nav = nav.child(
                self.tracked(
                    div(),
                    format!("settings-tab:{i}"),
                    "button",
                    label,
                    selected,
                )
                .child(
                    Button::new(("tab", i))
                        .ghost()
                        .w_full()
                        .selected(selected)
                        .label(label)
                        .on_click(cx.listener(move |d, _, _, cx| d.open_settings(i, cx))),
                ),
            );
        }
        let mut content = div()
            .w_full()
            .max_w(px(720.))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(px(21.))
                    .font_weight(FontWeight::MEDIUM)
                    .mb_3()
                    .child(tabs[self.settings.tab]),
            );
        match self.settings.tab {
            0 => {
                content =
                    content.child(self.settings_row("文字大小", self.font_row(cx).w(px(180.))));
                let p = &self.settings.options;
                for (i, (label, on)) in [
                    ("关闭到托盘", p.tray),
                    ("审批通知", p.notify_approval),
                    ("提问通知", p.notify_question),
                    ("错误通知", p.notify_error),
                    ("Windows 登录后启动", p.autostart),
                    ("登录后启动时隐藏窗口", p.start_hidden),
                ]
                .into_iter()
                .enumerate()
                {
                    content = content.child(
                        self.settings_row(
                            label,
                            Switch::new(("option", i))
                                .checked(on)
                                .on_change(cx.listener(move |d, on: &bool, _, cx| {
                                    let mut p = d.settings.options.clone();
                                    match i {
                                        0 => p.tray = *on,
                                        1 => p.notify_approval = *on,
                                        2 => p.notify_question = *on,
                                        3 => p.notify_error = *on,
                                        4 => p.autostart = *on,
                                        _ => p.start_hidden = *on,
                                    };
                                    #[cfg(all(windows, not(feature = "automation")))]
                                    if (i == 4 || i == 5 && p.autostart)
                                        && let Err(e) =
                                            crate::tray::startup(p.autostart, p.start_hidden)
                                    {
                                        d.settings.message = e.to_string();
                                        cx.notify();
                                        return;
                                    }
                                    d.settings.options = p;
                                    d.save_preferences();
                                    cx.notify();
                                })),
                        ),
                    );
                }
            }
            1 => content = content.child(self.machines_page(cx)),
            2 => content = content.child(self.agents_page(cx)),
            _ => {
                content =
                    content
                        .child(format!("tedr   {}", env!("CARGO_PKG_VERSION")))
                        .child(Button::new("open-data").label("打开数据目录").on_click(
                            cx.listener(|_, _, _, _| {
                                #[cfg(not(feature = "automation"))]
                                let _ = std::process::Command::new("explorer.exe")
                                    .arg(tedr_protocol::endpoint::root())
                                    .spawn();
                            }),
                        ))
            }
        }
        if self.settings.tab == 3 {
            content = content.child(self.maintenance(cx));
        }
        content = content.child(
            div()
                .text_color(rgb(self.p.muted))
                .text_size(px(13.))
                .child(crate::diagnostic(
                    "settings-status",
                    self.settings.message.clone(),
                )),
        );
        div()
            .size_full()
            .flex()
            .text_size(px(14.))
            .line_height(px(22.))
            .text_color(rgb(self.p.text))
            .bg(rgb(self.p.canvas))
            .child(nav)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .id("settings-page")
                    .overflow_y_scroll()
                    .child(div().flex().justify_center().p_8().child(content)),
            )
            .capture_key_down(cx.listener(|d, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    d.back_settings(w, cx);
                    cx.stop_propagation();
                }
            }))
    }
}
