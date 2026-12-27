mod machines;
mod projects;
mod search;
mod sessions;
mod settings;
use super::*;
use gpui::prelude::FluentBuilder;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_component::{
    Icon,
    button::{Button, ButtonVariants},
};
use gpui_component::{
    list::ListItem,
    popover::Popover,
    sidebar::{Sidebar, SidebarMenu, SidebarMenuItem},
    tree::{Tree, TreeEvent, TreeItem, TreeState},
};
use gpui_kit_assets::IconName as Glyph;
use tedr_protocol::drafts::Project;

impl Desk {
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
            .on_open_change(cx.listener(move |desk, open: &bool, w, cx| {
                if *open {
                    if which == Menu::Picker {
                        let field = cx.new(|cx| InputState::new(w, cx).placeholder("搜索项目"));
                        field.update(cx, |input, cx| input.focus(w, cx));
                        cx.subscribe(&field, |_, _, _: &gpui_component::input::InputEvent, cx| {
                            cx.notify()
                        })
                        .detach();
                        desk.nav.project_search = Some(field);
                    }
                    desk.nav.menu = which.clone();
                } else if desk.nav.menu == which {
                    desk.nav.menu = Menu::None;
                }
                cx.notify();
            }))
    }
    pub(super) fn sidebar(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let machine = self.machine_name();
        let trigger = Button::new("machine-trigger")
            .ghost()
            .w_full()
            .label(machine.clone())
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
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(18.))
                            .child("tedr"),
                    )
                    .child(self.nav_icon("sidebar-toggle", "panel-left", "收起侧栏", cx)),
            )
            .child(
                self.tracked(div(), "machine-trigger", "button", machine, false)
                    .flex()
                    .child(picker),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .w_full()
                    .child(
                        self.tracked(div(), "new-session", "button", "新建会话", false)
                            .flex_1()
                            .child(
                                Button::new("new-session")
                                    .ghost()
                                    .w_full()
                                    .h(px(32.))
                                    .icon(Icon::new(Glyph::SquarePen).size(px(18.)))
                                    .tooltip("新建会话")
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
                    )
                    .child(
                        self.tracked(div(), "workspace-search", "button", "搜索会话", false)
                            .flex_1()
                            .child(
                                Button::new("workspace-search")
                                    .ghost()
                                    .w_full()
                                    .h(px(32.))
                                    .icon(Icon::new(Glyph::Search).size(px(18.)))
                                    .tooltip("搜索会话  Ctrl+K")
                                    .on_click(cx.listener(|desk, _, w, cx| {
                                        desk.edit_nav(Edit::Search, w, cx)
                                    })),
                            ),
                    )
                    .child(self.new_project_button("add-project", cx)),
            )
            .child(
                div()
                    .mt_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_color(rgb(p.muted))
                    .h(px(28.))
                    .child("项目")
                    .when(self.is_home(), |line| line.child(self.project_picker(cx))),
            );
        if let Some((Edit::Project(_) | Edit::Session(_), field)) = &self.nav.edit {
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
            nav = nav.child(
                edit.child(self.nav_icon("edit-accept", "check", "保存", cx))
                    .child(self.nav_icon("edit-cancel", "x", "关闭", cx)),
            );
        }
        if let Some(error) = &self.nav.error {
            nav = nav.child(gpui_component::alert::Alert::error(
                "project-error",
                error.clone(),
            ));
        }
        let list = self.project_tree(cx);
        nav = nav.child(list).child(
            div()
                .text_color(rgb(p.muted))
                .text_size(px(12.))
                .child("最近"),
        );
        let mut recent = SidebarMenu::new();
        let machine = self.state.machine.clone().unwrap_or_default();
        let matches = self.state.sessions.iter().collect::<Vec<_>>();
        let cursor = self.nav.recent_cursor.get(&machine);
        let limit = recent_limit(&matches, cursor);
        for s in matches.iter().take(limit) {
            let mid = s.machine_id.clone();
            let id = s.id.clone();
            let title = self.display_title(s);
            let key = format!("session:{mid}:{id}");
            let selected = !self.nav.from_tree
                && self
                    .state
                    .current
                    .as_ref()
                    .is_some_and(|v| v.id == id && v.machine_id == mid);
            let (right, color) = status_dot(&s.status, p);
            let right = right.to_owned();
            #[cfg(feature = "automation")]
            let layout = self.layout.clone();
            recent = recent.child(
                SidebarMenuItem::new(title.clone())
                    .id(SharedString::from(key.clone()))
                    .active(selected)
                    .icon(Icon::default().path(crate::agent_icon(&s.agent)))
                    .suffix(move |_, _| {
                        let suffix = div()
                            .relative()
                            .size(px(16.))
                            .text_size(px(11.))
                            .text_color(rgb(color))
                            .child(right.clone());
                        #[cfg(feature = "automation")]
                        if let Some(layout) = &layout {
                            return suffix.child(layout.probe(
                                key.clone(),
                                "button",
                                title.clone(),
                                selected,
                            ));
                        }
                        suffix
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.nav.from_tree = false;
                        if let Some(tree) = &this.nav.tree {
                            tree.update(cx, |t, cx| t.set_selected_index(None, cx));
                        }
                        this.nav.home = false;
                        this.nav.pending = None;
                        this.nav.menu = Menu::None;
                        this.state.choose(&mid, Some(&id), None);
                        this.sync(cx);
                        this.save_preferences();
                    })),
            );
        }
        if matches.len() > limit {
            let next = matches[(limit + 20).min(matches.len()) - 1];
            let end = (next.updated_at, next.id.clone());
            #[cfg(feature = "automation")]
            let layout = self.layout.clone();
            recent = recent.child(
                SidebarMenuItem::new("加载更多")
                    .id("recent-more")
                    .icon(Icon::new(Glyph::ChevronDown))
                    .suffix(move |_, _| {
                        let slot = div().relative().size(px(20.));
                        #[cfg(feature = "automation")]
                        if let Some(layout) = &layout {
                            return slot.child(layout.probe(
                                "recent-more".into(),
                                "button",
                                "加载更多".into(),
                                false,
                            ));
                        }
                        slot
                    })
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.nav.recent_cursor.insert(machine.clone(), end.clone());
                        cx.notify();
                    })),
            );
        }
        let nav = self
            .tracked(div(), "nav", "navigation", "", false)
            .text_size(px(14.))
            .bg(rgb(self.p.sidebar))
            .relative()
            .w(px(ui::SIDEBAR))
            .flex_none()
            .h_full()
            .child(
                Sidebar::new("navigation")
                    .w(px(ui::SIDEBAR))
                    .header(nav)
                    .child(recent)
                    .footer(
                        self.tracked(div(), "settings", "button", "设置", false)
                            .child(
                                self.nav_popover(
                                    "settings",
                                    Menu::Settings,
                                    Button::new("settings-trigger")
                                        .ghost()
                                        .icon(Icon::new(Glyph::Settings2))
                                        .label("设置"),
                                    cx,
                                )
                                .child(self.font_row(cx).w(px(190.))),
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
    Settings,
    Picker,
    Project(String),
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
    from_tree: bool,
    tree: Option<Entity<TreeState>>,
    tree_keys: Vec<(String, bool)>,
    pub home: bool,
    pub collapsed: bool,
    pub menu: Menu,
    pub pending: Option<DraftKey>,
    pub titles: Vec<(String, String, String)>,
    recent_cursor: HashMap<String, (i64, String)>,
    pub error: Option<String>,
    directories: Vec<String>,
    project_name: Option<Entity<InputState>>,
    project_search: Option<Entity<InputState>>,
    pub edit: Option<(Edit, Entity<InputState>)>,
    filter: Option<&'static str>,
}
impl Default for Navigation {
    fn default() -> Self {
        Self {
            tree: None,
            search_cursor: 0,
            search_scroll: ScrollHandle::new(),
            from_tree: false,
            tree_keys: vec![],
            home: true,
            collapsed: false,
            menu: Menu::None,
            pending: None,
            titles: vec![],
            recent_cursor: HashMap::new(),
            error: None,
            directories: vec![],
            project_name: None,
            project_search: None,
            edit: None,
            filter: None,
        }
    }
}
fn status_dot(status: &tedr_protocol::SessionStatus, p: Palette) -> (&'static str, u32) {
    match status {
        tedr_protocol::SessionStatus::Working => ("●", p.accent),
        tedr_protocol::SessionStatus::Blocked => ("◉", p.warning),
        tedr_protocol::SessionStatus::Error => ("!", p.warning),
        _ => ("", p.muted),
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
        } else {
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
        let b = Button::new(id).ghost().compact().tooltip(label).icon(
            Icon::default()
                .path(format!("icons/{name}.svg"))
                .size(px(16.))
                .text_color(rgb(self.p.muted)),
        );
        let b = b.on_click(cx.listener(move |this, _, w, cx| match id {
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
            false,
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
