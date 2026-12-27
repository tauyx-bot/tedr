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
    fn session_row(
        &self,
        s: &Session,
        in_tree: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = self.p;
        let title = self.display_title(s);
        let mid = s.machine_id.clone();
        let id = s.id.clone();
        let active = self.nav.from_tree == in_tree
            && self
                .state
                .current
                .as_ref()
                .is_some_and(|v| v.id == id && v.machine_id == mid);
        let key = format!(
            "{}:{mid}:{id}",
            if in_tree {
                "project-session"
            } else {
                "session"
            }
        );
        let symbol = match s.agent.as_str() {
            "pi" => "pi",
            "cursor" => "cursor",
            _ => "codex",
        };
        let (right, color) = status_dot(&s.status, p);
        let item = ListItem::new(SharedString::from(key.clone()))
            .selected(active)
            .child(
                div()
                    .flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(icon(symbol, 14., p.muted))
                    .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(color))
                            .child(right.to_owned()),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.nav.from_tree = in_tree;
                this.nav.home = false;
                this.nav.pending = None;
                this.nav.menu = Menu::None;
                this.state.choose(&mid, Some(&id), None);
                this.sync(cx);
                this.save_preferences();
            }));
        self.tracked(div(), key, "button", title, active)
            .pl(px(if in_tree { 16. } else { 0. }))
            .child(item)
    }
    fn project_row(&self, path: String, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.p;
        let name = self.project_name(&path);
        let info = self.project_info(&path);
        let favorite = info.is_some_and(|v| v.favorite);
        let expanded = info.is_some_and(|v| !v.collapsed);
        let mid = self.state.machine.clone().unwrap_or_default();
        let key = format!("project:{mid}:{path}");
        let open = path.clone();
        let pin = path.clone();
        let rename = path.clone();
        let label = if favorite {
            "取消收藏"
        } else {
            "收藏项目"
        };
        let menu = div()
            .flex()
            .flex_col()
            .w(px(165.))
            .child(
                self.item("favorite-project".into(), label.into(), false)
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        desk.change_project("pin", pin.clone(), None, cx);
                        desk.nav.menu = Menu::None;
                        desk.save_preferences();
                        cx.notify();
                    })),
            )
            .child(
                self.item("rename-project".into(), "重命名项目".into(), false)
                    .on_click(cx.listener(move |desk, _, w, cx| {
                        desk.edit_nav(Edit::Project(rename.clone()), w, cx)
                    })),
            );
        let remove = path.clone();
        let menu = menu.child(
            self.item("remove-project".into(), "移除项目".into(), false)
                .on_click(cx.listener(move |desk, _, _, cx| {
                    desk.nav.menu = Menu::None;
                    desk.change_project("remove", remove.clone(), None, cx);
                })),
        );
        let more = Button::new("more")
            .ghost()
            .compact()
            .icon(Icon::new(Glyph::Ellipsis))
            .tooltip("项目选项");
        let pop = self
            .nav_popover("project-options", Menu::Project(path.clone()), more, cx)
            .child(menu);
        let add = Button::new("create")
            .ghost()
            .compact()
            .icon(Icon::new(Glyph::Plus))
            .tooltip("在此新建")
            .on_click(cx.listener(move |desk, _, w, cx| {
                cx.stop_propagation();
                desk.new_page(Some(open.clone()), w, cx);
            }));
        let item = ListItem::new("toggle").child(
            div()
                .flex()
                .gap_1()
                .items_center()
                .min_w_0()
                .child(icon(
                    if expanded {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    12.,
                    p.muted,
                ))
                .child(icon(
                    if favorite { "star" } else { "folder" },
                    16.,
                    if self.state.project.as_ref() == Some(&path) {
                        p.accent
                    } else {
                        p.muted
                    },
                ))
                .child(div().min_w_0().truncate().child(name)),
        );
        let weak = cx.weak_entity();
        let context_path = path.clone();
        let group = div()
            .group("project-row")
            .id(SharedString::from(key.clone()))
            .flex()
            .items_center()
            .child(
                self.tracked(div(), key.clone(), "button", path.clone(), expanded)
                    .flex_1()
                    .min_w_0()
                    .child(div().id("project-context").child(item).context_menu(
                        move |menu, _, _| {
                            let (new, rename, pin) = (weak.clone(), weak.clone(), weak.clone());
                            let (a, b, c) = (
                                context_path.clone(),
                                context_path.clone(),
                                context_path.clone(),
                            );
                            menu.item(PopupMenuItem::new("在此新建会话").on_click(
                                move |_, w, cx| {
                                    let _ =
                                        new.update(cx, |d, cx| d.new_page(Some(a.clone()), w, cx));
                                },
                            ))
                            .item(PopupMenuItem::new("重命名项目").on_click(move |_, w, cx| {
                                let _ = rename.update(cx, |d, cx| {
                                    d.edit_nav(Edit::Project(b.clone()), w, cx)
                                });
                            }))
                            .item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                                let _ = pin.update(cx, |d, cx| {
                                    d.change_project("pin", c.clone(), None, cx)
                                });
                            }))
                        },
                    )),
            )
            .child(
                self.tracked(div(), format!("more:{key}"), "button", "项目选项", false)
                    .id("project-more-slot")
                    .opacity(0.)
                    .group_hover("project-row", |s| s.opacity(1.))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(pop),
            )
            .child(
                self.tracked(div(), format!("new:{key}"), "button", "在此新建", false)
                    .opacity(0.)
                    .group_hover("project-row", |s| s.opacity(1.))
                    .child(add),
            );
        group
    }
    fn project_tree(&mut self, cx: &mut Context<Self>) -> Div {
        let mut roots = vec![];
        let mut signature = Vec::new();
        let mut count = 0;
        for path in self.paths() {
            let Some(project) = self.project_info(&path) else {
                continue;
            };
            let mut node = TreeItem::new(path.clone(), self.project_name(&path))
                .folder(true)
                .expanded(!project.collapsed);
            signature.push((path.clone(), project.collapsed));
            count += 1;
            for s in self.state.sessions.iter().filter(|s| s.cwd == path) {
                node = node.child(TreeItem::new(s.id.clone(), self.display_title(s)));
                signature.push((s.id.clone(), false));
                if !project.collapsed {
                    count += 1;
                }
            }
            roots.push(node);
        }
        if roots.is_empty() {
            return div().py_1().child(
                Button::new("empty-project")
                    .ghost()
                    .w_full()
                    .icon(Icon::new(Glyph::FolderPlus))
                    .label("新建项目")
                    .on_click(cx.listener(|d, _, w, cx| d.add_project(w, cx))),
            );
        }
        if self.nav.tree.is_none() {
            let state = cx.new(|cx| TreeState::new(cx));
            cx.subscribe(&state, |desk, _, event: &TreeEvent, cx| {
                let (path, collapsed) = match event {
                    TreeEvent::Collapsed(p) => (p, true),
                    TreeEvent::Expanded(p) => (p, false),
                };
                if desk.project_info(path).is_some() {
                    desk.change_project(
                        if collapsed { "collapse" } else { "expand" },
                        path.to_string(),
                        None,
                        cx,
                    );
                    cx.notify();
                }
            })
            .detach();
            self.nav.tree = Some(state);
        }
        let Some(state) = self.nav.tree.as_ref() else {
            return div();
        };
        if self.nav.tree_keys != signature {
            self.nav.tree_keys = signature;
            state.update(cx, |tree, cx| tree.set_items(roots, cx));
        }
        let weak = cx.weak_entity();
        let tree = Tree::new(state, move |ix, entry, _, _, cx| {
            let id = entry.item().id.to_string();
            let row = ListItem::new(("tree-row", ix));
            let content = weak.update(cx, |desk, cx| {
                if entry.is_root() {
                    return desk.project_row(id, cx).into_any_element();
                }
                if let Some(session) = desk.state.sessions.iter().find(|s| s.id == id) {
                    return desk.session_row(session, true, cx).into_any_element();
                }
                div().into_any_element()
            });
            row.children(content.ok())
        });
        div()
            .w_full()
            .h(px((count * 42 + 2).min(254) as f32))
            .child(tree)
    }
    fn matches(&self, s: &Session, cx: &App) -> bool {
        if self.nav.filter.is_some_and(|a| a != s.agent) {
            return false;
        }
        if let Some((Edit::Search, field)) = &self.nav.edit {
            let q = field.read(cx).value().trim().to_lowercase();
            return self.display_title(s).to_lowercase().contains(&q)
                || s.cwd.to_lowercase().contains(&q);
        }
        true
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
    fn filter_menu(&self, cx: &mut Context<Self>) -> Div {
        let mut menu = div().flex().gap_1().text_size(px(13.));
        for (value, name) in [
            (None, "全部 Agent"),
            (Some("codex"), "Codex"),
            (Some("pi"), "Pi"),
            (Some("cursor"), "Cursor"),
        ] {
            menu = menu.child(
                self.item(
                    format!("filter:{}", value.unwrap_or("all")),
                    name.into(),
                    self.nav.filter == value,
                )
                .on_click(cx.listener(move |desk, _, _, cx| {
                    desk.nav.filter = value;
                    desk.nav.search_cursor = 0;
                    desk.nav.search_scroll.scroll_to_item(0);
                    desk.nav.menu = Menu::None;
                    cx.notify();
                })),
            );
        }
        menu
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
fn status_dot(status: &str, p: Palette) -> (&'static str, u32) {
    match status {
        "working" => ("●", p.accent),
        "blocked" => ("◉", p.warning),
        "error" => ("!", p.warning),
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
    fn local(&self) -> bool {
        self.state
            .data
            .machines
            .first()
            .is_some_and(|m| Some(&m.id) == self.state.machine.as_ref())
    }
    fn machine_name(&self) -> String {
        if self.local() {
            return "本机".into();
        }
        self.state
            .data
            .machines
            .iter()
            .find(|m| Some(&m.id) == self.state.machine.as_ref())
            .map(|m| m.name.clone())
            .unwrap_or_else(|| "本机".into())
    }
    pub(super) fn display_title(&self, s: &Session) -> String {
        self.nav
            .titles
            .iter()
            .find(|(m, id, _)| m == &s.machine_id && id == &s.id)
            .map(|(_, _, name)| name)
            .unwrap_or(&s.title)
            .clone()
    }
    fn paths(&self) -> Vec<String> {
        self.state.projects()
    }
    fn project_info(&self, path: &str) -> Option<&Project> {
        self.state
            .data
            .projects
            .iter()
            .find(|p| Some(&p.machine) == self.state.machine.as_ref() && p.path == path)
    }
    pub(crate) fn project_name(&self, path: &str) -> String {
        self.project_info(path)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| basename(path))
    }
    fn change_project(
        &mut self,
        op: &'static str,
        path: String,
        name: Option<String>,
        cx: &mut Context<Self>,
    ) {
        use tedr_protocol::control::{Action, Reply, submit};
        let Some(machine) = self.state.machine.clone() else {
            return;
        };
        let pinned = (op == "pin").then(|| !self.project_info(&path).is_some_and(|p| p.favorite));
        let collapsed = match op {
            "collapse" => Some(true),
            "expand" => Some(false),
            _ => None,
        };
        let action = Action::Project {
            op: match op {
                "add" | "remove" | "browse" => op,
                _ => "update",
            }
            .into(),
            cwd: path.clone(),
            name,
            pinned,
            collapsed,
        };
        self.nav.error = None;
        let rx = submit(&machine, None, action);
        cx.spawn(async move |this, cx| {
            let reply = cx
                .background_spawn(async move {
                    rx.recv_timeout(Duration::from_secs(20))
                        .unwrap_or(Reply::Unconfirmed)
                })
                .await;
            let _ = this.update(cx, |desk, cx| {
                if desk.state.machine.as_ref() != Some(&machine) {
                    return;
                }
                match reply {
                    Reply::Project(cwd) => {
                        if op == "add" {
                            desk.nav.edit = None;
                            desk.nav.project_name = None;
                            desk.start_project(cwd, cx);
                        }
                        if op == "rename" {
                            desk.nav.edit = None;
                        }
                        if op == "remove" && desk.state.project.as_ref() == Some(&path) {
                            desk.state.project = None;
                            desk.sync(cx);
                            desk.save_preferences();
                        }
                    }
                    Reply::Directories(paths) => {
                        if matches!(desk.nav.edit, Some((Edit::Add, _))) {
                            desk.nav.directories = paths;
                            if path != "/" {
                                let parent = path
                                    .trim_end_matches('/')
                                    .rsplit_once('/')
                                    .map_or("/", |p| p.0);
                                desk.nav.directories.insert(
                                    0,
                                    if parent.is_empty() {
                                        "/".into()
                                    } else {
                                        parent.into()
                                    },
                                );
                            }
                        }
                    }
                    Reply::Failed(reason) => desk.nav.error = Some(reason),
                    _ => desk.nav.error = Some("项目操作未确认".into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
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
    pub(super) fn new_project_button(&self, id: &'static str, cx: &Context<Self>) -> Div {
        self.tracked(div(), id, "button", "新建项目", false)
            .flex_1()
            .child(
                Button::new(id)
                    .ghost()
                    .w_full()
                    .h(px(32.))
                    .icon(Icon::new(Glyph::FolderPlus).size(px(18.)))
                    .tooltip("新建项目")
                    .on_click(cx.listener(|desk, _, w, cx| desk.add_project(w, cx))),
            )
    }
    fn add_project(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.edit_nav(Edit::Add, w, cx);
    }
    fn finish_search(&mut self, key: Option<DraftKey>, w: &mut Window, cx: &mut Context<Self>) {
        self.nav.edit = None;
        self.nav.filter = None;
        if let Some((mid, id)) = key {
            self.nav.from_tree = false;
            if let Some(tree) = &self.nav.tree {
                tree.update(cx, |t, cx| t.set_selected_index(None, cx));
            }
            self.nav.home = false;
            self.nav.pending = None;
            self.state.choose(&mid, Some(&id), None);
            self.sync(cx);
            self.save_preferences();
        }
        if let Some(field) = &self.input {
            w.focus(&field.read(cx).focus.clone(), cx);
        }
        cx.notify();
    }
    pub(super) fn search_dialog(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (Edit::Search, field) = self.nav.edit.as_ref()? else {
            return None;
        };
        let mut list = div()
            .id("search-results")
            .track_scroll(&self.nav.search_scroll)
            .max_h(px(320.))
            .overflow_y_scroll();
        let mut keys = Vec::new();
        for (i, s) in self
            .state
            .sessions
            .iter()
            .filter(|s| self.matches(s, cx))
            .enumerate()
        {
            let key = (s.machine_id.clone(), s.id.clone());
            keys.push(key.clone());
            let id = format!("search-result:{i}");
            let title = self.display_title(s);
            let selected = i == self.nav.search_cursor;
            list = list.child(
                ListItem::new(SharedString::from(id.clone()))
                    .selected(selected)
                    .child(
                        self.tracked(div(), id, "button", title.clone(), selected)
                            .flex()
                            .items_center()
                            .gap_2()
                            .w_full()
                            .py_1()
                            .child(
                                Icon::default()
                                    .path(crate::agent_icon(&s.agent))
                                    .size(px(16.)),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(title))
                            .child(
                                div()
                                    .max_w(px(180.))
                                    .truncate()
                                    .text_size(px(13.))
                                    .text_color(rgb(self.p.muted))
                                    .child(self.project_name(&s.cwd)),
                            ),
                    )
                    .on_click(cx.listener(move |desk, _, w, cx| {
                        desk.finish_search(Some(key.clone()), w, cx)
                    })),
            );
        }
        if keys.is_empty() {
            list = list.child(
                div()
                    .p_4()
                    .text_color(rgb(self.p.muted))
                    .child("没有匹配的会话"),
            );
        }
        let panel = div()
            .id("session-search")
            .w(px(560.))
            .max_w_full()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .rounded_lg()
            .shadow_lg()
            .bg(rgb(self.p.canvas))
            .on_mouse_down_out(cx.listener(|d, _, w, cx| d.finish_search(None, w, cx)))
            .capture_key_down(cx.listener(move |d, e: &KeyDownEvent, w, cx| {
                if d.nav
                    .edit
                    .as_ref()
                    .is_some_and(|(_, f)| f.read(cx).is_composing())
                {
                    return;
                }
                let i = d.nav.search_cursor;
                match e.keystroke.key.as_str() {
                    "escape" => d.finish_search(None, w, cx),
                    "enter" => {
                        if let Some(key) = keys.get(i) {
                            d.finish_search(Some(key.clone()), w, cx)
                        }
                    }
                    "up" | "down" => {
                        d.nav.search_cursor = if e.keystroke.key == "up" {
                            i.saturating_sub(1)
                        } else {
                            (i + 1).min(keys.len().saturating_sub(1))
                        };
                        d.nav.search_scroll.scroll_to_item(d.nav.search_cursor);
                    }
                    _ => return,
                }
                cx.stop_propagation();
                w.prevent_default();
                cx.notify();
            }))
            .child(
                self.tracked(
                    div(),
                    "nav-input",
                    "textbox",
                    field.read(cx).value().to_string(),
                    false,
                )
                .child(
                    Input::new(field)
                        .appearance(false)
                        .bordered(false)
                        .focus_bordered(false)
                        .prefix(Icon::new(Glyph::Search)),
                ),
            )
            .child(div().h(px(1.)).bg(rgb(self.p.border)))
            .child(self.filter_menu(cx))
            .child(list);
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(112.))
                .bg(rgba(0x10182830))
                .child(panel),
        )
    }
    pub(super) fn project_dialog(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (Edit::Add, path) = self.nav.edit.as_ref()? else {
            return None;
        };
        let name = self.nav.project_name.as_ref()?;
        let mut picker = self.nav_popover(
            "project-machine",
            Menu::ProjectMachine,
            Button::new("select-machine")
                .outline()
                .label(self.machine_name())
                .dropdown_caret(true),
            cx,
        );
        for m in &self.state.data.machines {
            let id = m.id.clone();
            picker = picker.child(
                ListItem::new(SharedString::from(id.clone()))
                    .child(m.name.clone())
                    .on_click(cx.listener(move |desk, _, w, cx| {
                        if desk.state.machine.as_ref() != Some(&id) {
                            desk.state.choose(&id, None, None);
                            desk.nav.home = true;
                            desk.sync(cx);
                            desk.edit_nav(Edit::Add, w, cx);
                        }
                        desk.nav.menu = Menu::None;
                        cx.notify();
                    })),
            );
        }
        let browse = Button::new("browse-dir")
            .outline()
            .label("浏览")
            .on_click(cx.listener(|desk, _, w, cx| {
                if desk.local() {
                    desk.browse_local(w, cx);
                } else if let Some((_, f)) = &desk.nav.edit {
                    let v = f.read(cx).value();
                    let path = v.trim();
                    desk.change_project(
                        "browse",
                        if path.is_empty() {
                            "/".into()
                        } else {
                            path.into()
                        },
                        None,
                        cx,
                    );
                }
            }));
        let mut content = div()
            .w(px(480.))
            .flex()
            .flex_col()
            .gap_3()
            .p_6()
            .bg(rgb(self.p.canvas))
            .rounded_xl()
            .shadow_lg()
            .child(
                div()
                    .text_size(px(19.))
                    .font_weight(FontWeight::MEDIUM)
                    .child("新建项目"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child("机器")
                    .child(picker),
            )
            .child("项目目录")
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        self.tracked(
                            div(),
                            "nav-input",
                            "textbox",
                            path.read(cx).value().to_string(),
                            false,
                        )
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(path)),
                    )
                    .child(browse),
            );
        if !self.nav.directories.is_empty() {
            let mut dirs = div().id("remote-dirs").max_h(px(164.)).overflow_y_scroll();
            for (i, dir) in self.nav.directories.iter().enumerate() {
                let dir = dir.clone();
                dirs = dirs.child(ListItem::new(("folder", i)).child(dir.clone()).on_click(
                    cx.listener(move |desk, _, w, cx| {
                        if let Some((_, f)) = &desk.nav.edit {
                            f.update(cx, |v, cx| v.set_value(dir.clone(), w, cx));
                        }
                        if let Some(f) = &desk.nav.project_name {
                            f.update(cx, |v, cx| v.set_value(basename(&dir), w, cx));
                        }
                        desk.change_project("browse", dir.clone(), None, cx);
                    }),
                ));
            }
            content = content.child(dirs);
        }
        let cancel = Button::new("project-cancel")
            .ghost()
            .label("取消")
            .on_click(cx.listener(|d, _, _, cx| {
                d.nav.edit = None;
                d.nav.error = None;
                cx.notify();
            }));
        let create = Button::new("project-create")
            .primary()
            .label("创建项目")
            .on_click(cx.listener(|d, _, _, cx| d.finish_nav(cx)));
        content = content
            .child("项目名称")
            .child(Input::new(name))
            .children(
                self.nav
                    .error
                    .clone()
                    .map(|e| div().text_color(rgb(self.p.warning)).child(e)),
            )
            .child(
                div().flex().justify_end().gap_2().child(cancel).child(
                    self.tracked(div(), "edit-accept", "button", "创建项目", false)
                        .child(create),
                ),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x10182840))
                .child(content),
        )
    }
    fn browse_local(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.layout_testing() {
            return;
        }
        self.nav.menu = Menu::None;
        let machine = self.state.machine.clone();
        let window = w.window_handle();
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("添加项目".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            if let Some(path) = paths.first() {
                let _ = window.update(cx, |_, w, cx| {
                    this.update(cx, |desk, cx| {
                        if desk.state.machine != machine {
                            return;
                        }
                        let path = path.display().to_string();
                        desk.edit_nav(Edit::Add, w, cx);
                        if let Some((_, field)) = &desk.nav.edit {
                            field.update(cx, |f, cx| f.set_value(path.clone(), w, cx));
                        }
                        if let Some(name) = &desk.nav.project_name {
                            name.update(cx, |f, cx| {
                                f.set_value(basename(&path), w, cx);
                                f.focus(w, cx);
                                f.select_all(w, cx);
                            });
                        }
                    })
                });
            }
        })
        .detach();
        cx.notify();
    }
    fn layout_testing(&self) -> bool {
        cfg!(feature = "automation")
    }
    fn start_project(&mut self, path: String, cx: &mut Context<Self>) {
        self.nav.home = true;
        self.state.project = Some(path);
        self.nav.menu = Menu::None;
        self.state.touched = true;
        self.sync(cx);
        self.save_preferences();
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
    fn font_row(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .px_1()
            .child(self.button("font-down", "−", self.state.font > 13, cx))
            .child(
                self.tracked(
                    div(),
                    "font-size",
                    "status",
                    self.state.font.to_string(),
                    false,
                )
                .child(format!("字号 {}", self.state.font)),
            )
            .child(self.button("font-up", "+", self.state.font < 18, cx))
    }
    fn project_picker(&self, cx: &mut Context<Self>) -> Div {
        let label = self
            .state
            .project
            .as_deref()
            .map(|path| self.project_name(path))
            .unwrap_or_else(|| "选择项目".into());
        let trigger = Button::new("project-trigger")
            .ghost()
            .compact()
            .tooltip(
                self.state
                    .project
                    .clone()
                    .unwrap_or_else(|| "选择项目".into()),
            )
            .child(div().max_w(px(132.)).truncate().child(label.clone()))
            .dropdown_caret(true);
        let mut list = div()
            .id("project-options")
            .w(px(280.))
            .max_h(px(205.))
            .overflow_y_scroll();
        let query = self
            .nav
            .project_search
            .as_ref()
            .map(|f| f.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        for path in self.paths() {
            let name = self.project_name(&path);
            if !name.to_lowercase().contains(&query) && !path.to_lowercase().contains(&query) {
                continue;
            }
            let id = format!("workspace:{path}");
            let selected = self.state.project.as_ref() == Some(&path);
            let entry = ListItem::new(SharedString::from(id.clone()))
                .confirmed(selected)
                .child(div().truncate().child(name.clone()))
                .on_click(cx.listener(move |desk, _, w, cx| {
                    desk.start_project(path.clone(), cx);
                    if let Some(field) = &desk.input {
                        w.focus(&field.read(cx).focus.clone(), cx);
                    }
                }));
            list = list.child(
                self.tracked(div(), id, "button", name, selected)
                    .child(entry),
            );
        }
        let add = Button::new("pick-project")
            .ghost()
            .w_full()
            .icon(Icon::new(Glyph::Plus))
            .label("新建项目")
            .on_click(cx.listener(|desk, _, w, cx| desk.add_project(w, cx)));
        let picker = self
            .nav_popover("projects-picker", Menu::Picker, trigger, cx)
            .children(self.nav.project_search.as_ref().map(|f| {
                Input::new(f)
                    .appearance(false)
                    .prefix(Icon::new(Glyph::Search).size(px(15.)))
            }))
            .child(list)
            .child(
                self.tracked(div(), "pick-project", "button", "新建项目", false)
                    .child(add),
            );
        self.tracked(div(), "workspace-picker", "button", label, false)
            .flex()
            .items_center()
            .justify_center()
            .h(px(28.))
            .child(picker)
    }
}
