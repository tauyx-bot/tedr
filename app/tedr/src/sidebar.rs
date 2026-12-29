mod context;
mod machines;
mod projects;
mod search;
mod sessions;
mod settings;
use super::*;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_component::{
    Icon, Selectable,
    button::{Button, ButtonVariants},
};
use gpui_component::{list::ListItem, popover::Popover};
use gpui_kit_assets::IconName as Glyph;
use tedr_protocol::drafts::Project;

#[derive(Clone, Copy)]
enum Section {
    Projects,
    Pinned,
    Recent,
}

impl Navigation {
    fn pin_rank(&self, s: &Session) -> Option<usize> {
        self.pinned
            .iter()
            .position(|(m, id)| *m == s.machine_id && *id == s.id)
    }

    pub(super) fn split_pins<'a>(
        &self,
        rows: impl IntoIterator<Item = &'a Session>,
    ) -> (Vec<&'a Session>, Vec<&'a Session>) {
        let mut pinned = Vec::new();
        let mut ordinary = Vec::new();
        for row in rows {
            if let Some(rank) = self.pin_rank(row) {
                pinned.push((rank, row));
            } else {
                ordinary.push(row);
            }
        }
        pinned.sort_unstable_by_key(|(rank, _)| *rank);
        (pinned.into_iter().map(|(_, row)| row).collect(), ordinary)
    }
}

impl Desk {
    fn set_pinned(&mut self, key: DraftKey, pinned: bool, cx: &mut Context<Self>) {
        self.nav.pinned.retain(|item| item != &key);
        if pinned {
            self.nav.pinned.insert(0, key);
        }
        self.save_preferences();
        cx.notify();
    }
    fn nav_popover(
        &self,
        id: &'static str,
        which: Menu,
        trigger: Button,
        cx: &Context<Self>,
    ) -> Popover {
        Popover::new(id)
            .trigger(trigger)
            .open(self.nav.menu == which)
            .on_open_change(cx.listener(move |desk, open: &bool, _, cx| {
                if *open {
                    desk.nav.menu = which.clone();
                } else if desk.nav.menu == which {
                    desk.nav.menu = Menu::None;
                }
                cx.notify();
            }))
    }
    fn section_toggle(&self, section: Section, cx: &Context<Self>) -> Div {
        let (id, label, closed) = match section {
            Section::Projects => ("toggle-projects", "项目", self.nav.projects_closed),
            Section::Pinned => ("toggle-pinned", "置顶", self.nav.pinned_closed),
            Section::Recent => ("toggle-recent", "最近", self.nav.recent_closed),
        };
        self.tracked(div(), id, "button", label, !closed)
            .flex_1()
            .child(
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .gap_1()
                    .h(px(32.))
                    .pl_2()
                    .cursor_pointer()
                    .text_color(rgb(0x89898d))
                    .hover(|s| s.text_color(rgb(0x535357)))
                    .child(label)
                    .child(icon(
                        if closed {
                            "chevron-right"
                        } else {
                            "chevron-down"
                        },
                        13.,
                        0x89898d,
                    ))
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        match section {
                            Section::Projects => desk.nav.projects_closed = !closed,
                            Section::Pinned => desk.nav.pinned_closed = !closed,
                            Section::Recent => desk.nav.recent_closed = !closed,
                        }
                        cx.notify();
                    })),
            )
    }
    pub(super) fn sidebar(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let machine = self.machine_name();
        let trigger = Button::new("machine-trigger")
            .ghost()
            .w_full()
            .compact()
            .tooltip(machine.clone())
            .child(div().min_w_0().truncate().child(machine.clone()))
            .dropdown_caret(true);
        let mut picker = self
            .nav_popover("machines", Menu::Machines, trigger, cx)
            .trigger_style(StyleRefinement::default().w_full());
        let mut options = div().flex().flex_col().w(px(220.));
        for (i, m) in self.state.data.machines.iter().enumerate() {
            let mid = m.id.clone();
            let id = format!("machine:{mid}");
            let label = if i == 0 {
                "本机".to_owned()
            } else {
                m.name.clone()
            };
            let selected = self.state.machine.as_ref() == Some(&mid);
            let entry = ListItem::new(SharedString::from(id.clone()))
                .selected(selected)
                .child(
                    div()
                        .flex()
                        .w_full()
                        .justify_between()
                        .child(label.clone())
                        .child(
                            div()
                                .text_color(rgb(if m.online { p.online } else { p.muted }))
                                .child(if m.online { "在线" } else { "离线" }),
                        ),
                )
                .on_click(cx.listener(move |desk, _, _, cx| {
                    desk.nav.menu = Menu::None;
                    desk.nav.edit = None;
                    desk.nav.pending = None;
                    if desk.state.machine.as_ref() != Some(&mid) {
                        desk.state.choose(&mid, None, None);
                        if desk.nav.home {
                            desk.state.project = desk.state.projects().first().cloned();
                        }
                        desk.sync(cx);
                        desk.save_preferences();
                    }
                    cx.notify();
                }));
            options = options.child(
                self.tracked(div(), id, "button", label, selected)
                    .child(entry),
            );
        }
        picker = picker.child(options);
        let mut nav = div()
            .flex()
            .flex_col()
            .w_full()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(40.))
                    .gap_1()
                    .child(
                        div()
                            .pl(px(8.))
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("tedr"),
                    )
                    .child(
                        self.tracked(div(), "machine-trigger", "button", machine, false)
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(picker),
                    )
                    .child(
                        self.tracked(div(), "workspace-search", "button", "搜索会话", false)
                            .child(
                                Button::new("workspace-search")
                                    .ghost()
                                    .compact()
                                    .icon(Icon::new(Glyph::Search).size(px(16.)))
                                    .tooltip("搜索会话  Ctrl+K")
                                    .on_click(cx.listener(|desk, _, w, cx| {
                                        desk.edit_nav(Edit::Search, w, cx)
                                    })),
                            ),
                    )
                    .child(self.nav_icon("sidebar-toggle", "panel-left", "收起侧栏", cx)),
            )
            .child(
                self.tracked(div(), "new-session", "button", "新聊天", false)
                    .child(
                        div()
                            .id("new-session")
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .h(px(32.))
                            .rounded(px(10.))
                            .hover(|s| s.bg(rgb(0xeeeeef)))
                            .child(Icon::new(Glyph::SquarePen).size(px(15.)))
                            .child("新聊天")
                            .on_click(cx.listener(|this, _, w, cx| {
                                let path = this
                                    .state
                                    .current
                                    .as_ref()
                                    .map(|s| s.cwd.clone())
                                    .filter(|s| !s.is_empty())
                                    .or_else(|| this.state.project.clone());
                                this.new_page(path, w, cx);
                            })),
                    ),
            );
        if matches!(self.nav.edit, Some((Edit::Project(_), _))) {
            nav = nav.child(self.rename_editor(cx));
        }
        if let Some(error) = &self.nav.error {
            nav = nav.child(crate::diagnostic("project-error", error.clone()));
        }
        let mut recent = div()
            .id("sidebar-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_1()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .mt_3()
                    .child(self.section_toggle(Section::Projects, cx))
                    .child(self.new_project_button("add-project", cx)),
            );
        if !self.nav.projects_closed {
            recent = recent.child(self.project_tree(cx));
        }
        let (pinned, matches) = self.nav.split_pins(self.state.recent_sessions());
        if !pinned.is_empty() {
            recent = recent.child(
                div()
                    .flex()
                    .flex_none()
                    .mt_3()
                    .child(self.section_toggle(Section::Pinned, cx)),
            );
            if !self.nav.pinned_closed {
                for s in pinned {
                    recent = recent.child(self.session_row(s, false, cx));
                }
            }
        }
        recent = recent.child(
            div()
                .flex()
                .flex_none()
                .mt_3()
                .child(self.section_toggle(Section::Recent, cx)),
        );
        if !self.nav.recent_closed {
            let machine = self.state.machine.clone().unwrap_or_default();
            let cursor = self.nav.recent_cursor.get(&machine);
            let limit = recent_limit(&matches, cursor);
            for s in matches.iter().take(limit) {
                recent = recent.child(self.session_row(s, false, cx));
            }
            if matches.len() > limit {
                let next = matches[(limit + 20).min(matches.len()) - 1];
                let end = (next.updated_at, next.id.clone());
                recent = recent.child(
                    self.tracked(div(), "recent-more", "button", "加载更多", false)
                        .flex_none()
                        .child(
                            Button::new("recent-more")
                                .ghost()
                                .label("加载更多")
                                .on_click(cx.listener(move |desk, _, _, cx| {
                                    desk.nav.recent_cursor.insert(machine.clone(), end.clone());
                                    cx.notify();
                                })),
                        ),
                );
            }
        }
        let nav = self
            .tracked(div(), "nav", "navigation", "", false)
            .flex()
            .flex_col()
            .text_size(px(14.))
            .text_color(rgb(0x535357))
            .bg(rgb(0xf9f9f9))
            .relative()
            .w(px(ui::SIDEBAR))
            .flex_none()
            .h_full()
            .child(div().px_1().pt_2().flex_none().child(nav))
            .child(recent.child(div().flex_none().h(px(48.))))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_start()
                    .p_2()
                    .bg(rgb(0xf9f9f9))
                    .child(
                        self.tracked(div(), "settings", "button", "设置", false)
                            .size(px(32.))
                            .child(
                                Button::new("settings-trigger")
                                    .ghost()
                                    .size(px(32.))
                                    .icon(Icon::new(Glyph::Settings2).size(px(17.)))
                                    .tooltip("设置")
                                    .on_click(cx.listener(|d, _, _, cx| d.open_settings(0, cx))),
                            ),
                    ),
            );
        nav
    }
}

#[derive(Default, PartialEq, Clone)]
pub(super) enum Menu {
    #[default]
    None,
    Machines,
    ProjectMachine,
}
#[derive(Clone)]
pub(super) enum Edit {
    Search,
    Add,
    Project(String),
    Session(String),
}
pub(super) struct Navigation {
    search_cursor: usize,
    search_scroll: ScrollHandle,
    projects_closed: bool,
    pinned_closed: bool,
    pub pinned: Vec<DraftKey>,
    recent_closed: bool,
    pub home: bool,
    pub collapsed: bool,
    pub menu: Menu,
    pub pending: Option<DraftKey>,
    pub titles: Vec<(String, String, String)>,
    recent_cursor: HashMap<String, (i64, String)>,
    project_limits: HashMap<DraftKey, usize>,
    pub error: Option<String>,
    directories: Vec<String>,
    project_name: Option<Entity<InputState>>,
    pub edit: Option<(Edit, Entity<InputState>)>,
    filter: Option<&'static str>,
}
impl Default for Navigation {
    fn default() -> Self {
        Self {
            search_cursor: 0,
            search_scroll: ScrollHandle::new(),
            projects_closed: false,
            pinned_closed: false,
            pinned: Vec::new(),
            recent_closed: false,
            home: true,
            collapsed: false,
            menu: Menu::None,
            pending: None,
            titles: vec![],
            recent_cursor: HashMap::new(),
            project_limits: HashMap::new(),
            error: None,
            directories: vec![],
            project_name: None,
            edit: None,
            filter: None,
        }
    }
}
#[derive(Debug, PartialEq, Eq, Copy, Clone)]
enum Marker {
    Local,
    External,
    Occupied,
    Pending,
    Failed,
    Unread,
}

fn activity(s: &Session, online: bool) -> Option<Marker> {
    use tedr_protocol::{SessionStatus::*, WriteState, timeline::TurnStatus};
    if !online || s.status == Finished {
        return None;
    }
    if s.approval.is_some() || s.questionnaire.is_some() || s.status == Blocked {
        return Some(Marker::Pending);
    }
    let occupied = s.write_state == WriteState::Occupied;
    match s.status {
        Working if occupied => Some(Marker::External),
        Working => Some(Marker::Local),
        _ if s
            .external_turn
            .as_ref()
            .is_some_and(|t| t.status == TurnStatus::Running) =>
        {
            Some(Marker::External)
        }
        _ if s
            .external_turn
            .as_ref()
            .is_some_and(|t| t.status == TurnStatus::Failed) =>
        {
            Some(Marker::Failed)
        }
        _ if occupied => Some(Marker::Occupied),
        Error => Some(Marker::Failed),
        _ => None,
    }
}

impl Desk {
    pub(crate) fn session_marker(&self, s: &Session, location: &str) -> Option<AnyElement> {
        use gpui_component::{Sizable, spinner::Spinner};
        let marker =
            activity(s, crate::controls::online(&self.state, &s.machine_id)).or_else(|| {
                (location == "sidebar"
                    && self
                        .settings
                        .unread
                        .contains(&(s.machine_id.clone(), s.id.clone())))
                .then_some(Marker::Unread)
            })?;
        let (hint, color) = match marker {
            Marker::Local => ("tedr 正在执行", self.p.accent),
            Marker::External => ("其他客户端正在执行", 0xe0a000),
            Marker::Occupied => ("其他客户端占用，执行状态未知", 0xe0a000),
            Marker::Pending => ("等待审批或回答", self.p.warning),
            Marker::Failed if s.external_turn.is_some() => ("外部任务执行失败", 0xc62e38),
            Marker::Failed if !s.write_reason.is_empty() => (s.write_reason.as_str(), 0xc62e38),
            Marker::Failed => ("会话发生错误", 0xc62e38),
            Marker::Unread => ("有未读消息", self.p.accent),
        };
        let id = format!("marker:{location}:{}:{}", s.machine_id, s.id);
        let label = hint.to_owned();
        let el = self
            .tracked(div(), id.clone(), "status", label.clone(), false)
            .id(SharedString::from(id))
            .flex_none()
            .ml_1()
            .size(px(15.))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.))
            .text_color(rgb(color))
            .tooltip(move |w, cx| {
                gpui_component::tooltip::Tooltip::new(label.clone()).build(w, cx)
            });
        Some(
            match marker {
                Marker::Local | Marker::External => {
                    el.child(Spinner::new().with_size(px(15.)).color(rgb(color).into()))
                }
                Marker::Occupied => el.rounded_full().border_2().border_color(rgb(color)),
                Marker::Pending => el.child("◉"),
                Marker::Failed => el
                    .rounded_full()
                    .bg(rgb(color))
                    .text_color(rgb(0xffffff))
                    .font_weight(FontWeight::BOLD)
                    .child("!"),
                Marker::Unread => el.child("•"),
            }
            .into_any_element(),
        )
    }
}
pub(super) fn icon(name: &'static str, n: f32, color: u32) -> impl IntoElement {
    svg()
        .path(format!("icons/{name}.svg"))
        .size(px(n))
        .flex_none()
        .text_color(rgb(color))
}
pub(crate) fn recent_limit(sessions: &[&Session], cursor: Option<&(i64, String)>) -> usize {
    let offset = cursor.map_or(0, |(time, id)| {
        sessions.partition_point(|s| s.updated_at > *time || (s.updated_at == *time && s.id <= *id))
    });
    offset.max(20).min(sessions.len())
}
fn basename(path: &str) -> String {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .into()
}

impl Desk {
    pub(super) fn rename_editor(&self, cx: &mut Context<Self>) -> Div {
        let Some((_, field)) = &self.nav.edit else {
            return div();
        };
        let edit = self
            .tracked(
                div(),
                "nav-input",
                "textbox",
                field.read(cx).value().to_string(),
                false,
            )
            .flex()
            .items_center()
            .child(div().flex_1().min_w_0().child(Input::new(field)))
            .capture_key_down(cx.listener(move |this, e: &KeyDownEvent, w, cx| {
                if this
                    .nav
                    .edit
                    .as_ref()
                    .is_some_and(|(_, field)| field.read(cx).is_composing())
                {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "enter" => this.finish_nav(cx),
                    "escape" => {
                        this.nav.edit = None;
                        cx.notify();
                    }
                    _ => return,
                }
                w.prevent_default();
                cx.stop_propagation();
            }));
        edit.flex_1()
            .min_w_0()
            .max_w(px(520.))
            .child(self.nav_icon("edit-accept", "check", "保存", cx))
            .child(self.nav_icon("edit-cancel", "x", "关闭", cx))
    }
    pub(super) fn edit_nav(&mut self, mode: Edit, w: &mut Window, cx: &mut Context<Self>) {
        let (hint, text) = match &mode {
            Edit::Search => ("搜索会话", String::new()),
            Edit::Add => ("项目绝对路径", String::new()),
            Edit::Project(path) => ("项目名称", self.project_name(path)),
            Edit::Session(_) => (
                "会话标题",
                self.state
                    .current
                    .as_ref()
                    .map(|s| self.display_title(s))
                    .unwrap_or_default(),
            ),
        };
        self.nav.menu = Menu::None;
        if matches!(mode, Edit::Search) {
            self.nav.search_cursor = 0;
            self.nav.filter = None;
            self.nav.search_scroll = ScrollHandle::new();
        } else if !matches!(mode, Edit::Session(_)) {
            self.nav.collapsed = false;
        }
        let input = cx.new(|cx| InputState::new(w, cx).placeholder(hint).default_value(text));
        input.update(cx, |field, cx| field.focus(w, cx));
        cx.subscribe(&input, |desk, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                desk.nav.search_cursor = 0;
                desk.nav.search_scroll.scroll_to_item(0);
            }
            cx.notify()
        })
        .detach();
        self.nav.directories.clear();
        self.nav.error = None;
        self.nav.project_name = matches!(mode, Edit::Add)
            .then(|| cx.new(|cx| InputState::new(w, cx).placeholder("项目名（默认目录名）")));
        self.nav.edit = Some((mode, input));
        cx.notify();
    }
    fn finish_nav(&mut self, cx: &mut Context<Self>) {
        let Some((mode, field)) = &self.nav.edit else {
            return;
        };
        if field.read(cx).is_composing() {
            return;
        }
        let text = field.read(cx).value().trim().to_string();
        if text.is_empty() || text.contains(['\n', '\r']) {
            return;
        }
        match mode.clone() {
            Edit::Add => {
                let name = self
                    .nav
                    .project_name
                    .as_ref()
                    .map(|f| f.read(cx).value().to_string());
                self.change_project("add", text, name, cx);
                return;
            }
            Edit::Project(path) => {
                self.change_project("rename", path, Some(text), cx);
                return;
            }
            Edit::Session(id) => {
                let machine = self.state.machine.clone().unwrap_or_default();
                self.nav
                    .titles
                    .retain(|(m, s, _)| *m != machine || *s != id);
                self.nav.titles.push((machine, id, text));
            }
            Edit::Search => return,
        }
        self.nav.edit = None;
        self.save_preferences();
        cx.notify();
    }
    pub(super) fn nav_icon(
        &self,
        id: &'static str,
        name: &'static str,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        let selected = id == "right-toggle" && self.right_open();
        let b = Button::new(id)
            .ghost()
            .compact()
            .selected(selected)
            .tooltip(label)
            .icon(
                Icon::default()
                    .path(format!("icons/{name}.svg"))
                    .size(px(16.))
                    .text_color(rgb(self.p.muted)),
            );
        let b = b.on_click(cx.listener(move |this, _, w, cx| match id {
            "right-toggle" => this.toggle_right(w, cx),
            "sidebar-toggle" => {
                this.nav.collapsed = !this.nav.collapsed;
                this.nav.menu = Menu::None;
                this.save_preferences();
                cx.notify();
            }
            "workspace-search" => this.edit_nav(Edit::Search, w, cx),
            "add-project" => this.add_project(w, cx),
            "edit-accept" => this.finish_nav(cx),
            "edit-cancel" => {
                this.nav.edit = None;
                cx.notify();
            }
            _ => {}
        }));
        self.tracked(
            div().flex().items_center().justify_center().size(px(26.)),
            id,
            "button",
            label,
            selected,
        )
        .child(b)
    }
    fn item(&self, id: String, txt: String, selected: bool) -> ListItem {
        ListItem::new(SharedString::from(id.clone()))
            .selected(selected)
            .confirmed(selected)
            .child(
                self.tracked(div(), id, "button", txt.clone(), selected)
                    .w_full()
                    .truncate()
                    .child(txt),
            )
    }
}
