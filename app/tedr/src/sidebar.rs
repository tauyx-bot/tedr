use super::*;
use gpui_kit::component::{
    Icon,
    button::{Button, ButtonVariants},
};
use tedr_protocol::drafts::Project;

impl Desk {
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
        let active = self.state.current.as_ref().is_some_and(|v| v.id == id);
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
            "cursor" => "box",
            _ => "terminal",
        };
        let (right, color) = match s.status.as_str() {
            "working" => ("处理中", p.accent),
            "blocked" => ("待处理", p.warning),
            "error" => ("失败", p.warning),
            _ => (s.time.as_str(), p.muted),
        };
        self.tracked(div(), key.clone(), "button", title.clone(), active)
            .id(SharedString::from(key))
            .flex()
            .items_center()
            .h(px(32.))
            .gap(px(6.))
            .pl(px(if in_tree { 32. } else { 21. }))
            .pr(px(8.))
            .rounded(px(8.))
            .bg(rgb(if active { p.selected } else { p.sidebar }))
            .cursor_pointer()
            .hover(move |d| d.bg(rgb(p.hover)))
            .child(icon(symbol, 14., p.muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(if active { p.text } else { p.muted }))
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(color))
                    .child(right.to_owned()),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.nav.home = false;
                this.nav.pending = None;
                this.nav.menu = Menu::None;
                this.state.choose(&mid, Some(&id), None);
                this.sync(cx);
                this.save_preferences();
            }))
    }
    fn project_row(&self, path: String, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let name = self.project_name(&path);
        let info = self.project_info(&path);
        let favorite = info.is_some_and(|v| v.favorite);
        let expanded = info.is_some_and(|v| !v.collapsed);
        let mid = self.state.machine.clone().unwrap_or_default();
        let key = format!("project:{mid}:{path}");
        let toggle = path.clone();
        let open = path.clone();
        let more = path.clone();
        let row = self
            .tracked(div(), key.clone(), "button", path.clone(), expanded)
            .id(SharedString::from(key.clone()))
            .flex()
            .items_center()
            .h(px(32.))
            .gap_1()
            .px_2()
            .rounded(px(8.))
            .cursor_pointer()
            .hover(move |d| d.bg(rgb(p.hover)))
            .child(icon(
                if expanded {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                12.,
                p.muted,
            ))
            .child(icon(if favorite { "star" } else { "folder" }, 15., p.muted))
            .child(div().min_w_0().flex_1().truncate().child(name))
            .child(
                self.tracked(div(), format!("more:{key}"), "button", "项目选项", false)
                    .id("more")
                    .p_1()
                    .child(icon("ellipsis", 14., p.muted))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_menu(Menu::Project(more.clone()), cx);
                    })),
            )
            .child(
                self.tracked(div(), format!("new:{key}"), "button", "在此新建", false)
                    .id("create")
                    .p_1()
                    .child(icon("plus", 14., p.muted))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.new_page(Some(open.clone()), w, cx);
                    })),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.project_mut(&toggle).collapsed = expanded;
                this.save_preferences();
                cx.notify();
            }));
        let mut group = div().child(row);
        if self.nav.menu == Menu::Project(path.clone()) {
            let pin = path.clone();
            let rename = path.clone();
            group = group.child(
                self.menu()
                    .child(
                        self.item(
                            "favorite-project".into(),
                            if favorite {
                                "取消收藏"
                            } else {
                                "收藏项目"
                            }
                            .into(),
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.project_mut(&pin).favorite = !favorite;
                            this.nav.menu = Menu::None;
                            this.save_preferences();
                            cx.notify();
                        })),
                    )
                    .child(
                        self.item("rename-project".into(), "重命名项目".into(), false)
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.edit_nav(Edit::Project(rename.clone()), w, cx)
                            })),
                    ),
            );
        }
        if expanded {
            for s in &self.state.sessions {
                if s.cwd == path && self.matches(s, cx) {
                    group = group.child(self.session_row(s, true, cx));
                }
            }
        }
        group
    }
    fn matches(&self, s: &Session, cx: &App) -> bool {
        if self.nav.filter.is_some_and(|a| a != s.agent) {
            return false;
        }
        if let Some((Edit::Search, field)) = &self.nav.edit {
            let q = field.read(cx).text().trim().to_lowercase();
            return self.display_title(s).to_lowercase().contains(&q)
                || s.cwd.to_lowercase().contains(&q);
        }
        true
    }
    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let machine = self.machine_name();
        let trigger = self
            .tracked(div(), "machine-trigger", "button", machine.clone(), false)
            .id("machine-trigger")
            .flex()
            .items_center()
            .px_2()
            .gap_1()
            .h(px(32.))
            .rounded_md()
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(p.hover)))
            .child(machine)
            .child(icon("chevron-down", 12., p.muted))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::Machines, cx)));
        let mut nav = self
            .tracked(div(), "nav", "navigation", "", false)
            .relative()
            .w(px(ui::SIDEBAR))
            .flex_none()
            .flex()
            .flex_col()
            .h_full()
            .bg(rgb(p.sidebar))
            .border_r_1()
            .border_color(rgb(p.border))
            .child(
                div()
                    .flex_none()
                    .mx_3()
                    .mt(px(10.))
                    .mb(px(10.))
                    .child(trigger),
            )
            .child(
                self.tracked(div(), "new-session", "button", "新会话", false)
                    .id("new-session")
                    .flex_none()
                    .mx_3()
                    .h(px(38.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(7.))
                    .bg(rgb(p.canvas))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(p.border))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(p.hover)))
                    .child(icon("plus", 18., p.text))
                    .child("新会话")
                    .on_click(cx.listener(|this, _, w, cx| {
                        let path = this
                            .state
                            .current
                            .as_ref()
                            .map(|s| s.cwd.clone())
                            .filter(|v| !v.is_empty())
                            .or_else(|| this.state.project.clone());
                        this.new_page(path, w, cx);
                    })),
            )
            .child(
                div()
                    .mt(px(18.))
                    .mx(px(16.))
                    .flex()
                    .flex_none()
                    .h(px(32.))
                    .items_center()
                    .gap(px(2.))
                    .text_color(rgb(p.muted))
                    .child(
                        div().flex_1().child(
                            self.nav
                                .filter
                                .map_or_else(|| "项目".to_owned(), |v| format!("项目 · {v}")),
                        ),
                    )
                    .child(self.nav_icon("workspace-search", "search", "搜索会话", cx))
                    .child(self.nav_icon("add-project", "plus", "添加项目", cx))
                    .child(self.nav_icon("workspace-filter", "ellipsis", "筛选和设置", cx)),
            );
        if let Some((kind, field)) = &self.nav.edit {
            let search = matches!(kind, Edit::Search);
            let mut edit = self
                .tracked(
                    div(),
                    "nav-input",
                    "textbox",
                    field.read(cx).text().to_owned(),
                    false,
                )
                .flex()
                .mx_3()
                .px_2()
                .py_1()
                .items_center()
                .rounded_md()
                .bg(rgb(p.canvas))
                .border_1()
                .border_color(rgb(p.border))
                .child(div().flex_1().min_w_0().child(field.clone()))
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
            if !search {
                edit = edit.child(self.nav_icon("edit-accept", "check", "保存", cx));
            }
            nav = nav.child(edit.child(self.nav_icon("edit-cancel", "x", "关闭", cx)));
        }
        let mut list = div()
            .id("nav-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_3();
        for path in self.paths() {
            if self.project_info(&path).is_some() {
                list = list.child(self.project_row(path, cx));
            }
        }
        list = list.child(
            div()
                .flex()
                .items_center()
                .px_2()
                .gap(px(6.))
                .h(px(32.))
                .text_color(rgb(p.muted))
                .child(icon("clock", 16., p.muted))
                .child("最近"),
        );
        for s in &self.state.sessions {
            if self.matches(s, cx) {
                list = list.child(self.session_row(s, false, cx));
            }
        }
        nav = nav.child(list);
        if self.nav.menu == Menu::Machines {
            let mut menu = self.menu().absolute().left_3().right_3().top(px(43.));
            for (i, m) in self.state.data.machines.iter().enumerate() {
                let mid = m.id.clone();
                let label = if i == 0 {
                    "本机".to_owned()
                } else {
                    m.name.clone()
                };
                menu = menu.child(
                    self.item(
                        format!("machine:{mid}"),
                        label,
                        self.state.machine.as_ref() == Some(&mid),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(if m.online { p.online } else { p.muted }))
                            .child(if m.online { "在线" } else { "离线" }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.nav.menu = Menu::None;
                        this.nav.edit = None;
                        this.nav.pending = None;
                        if this.state.machine.as_ref() != Some(&mid) {
                            this.state.choose(&mid, None, None);
                            if this.nav.home {
                                this.state.project = this.state.projects().first().cloned();
                            }
                            this.sync(cx);
                            this.save_preferences();
                        }
                        cx.notify();
                    })),
                );
            }
            nav = nav.child(deferred(menu).with_priority(5));
        } else if self.nav.menu == Menu::Filter {
            let mut menu = self.menu().absolute().right_3().top(px(140.)).w(px(188.));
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
                        desk.nav.menu = Menu::None;
                        cx.notify();
                    })),
                );
            }
            nav = nav.child(deferred(menu.child(self.font_row(cx))).with_priority(5));
        }
        nav
    }
}

#[derive(Default, PartialEq, Clone)]
pub(super) enum Menu {
    #[default]
    None,
    Machines,
    Header,
    Filter,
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
    pub home: bool,
    pub collapsed: bool,
    pub menu: Menu,
    pub pending: Option<DraftKey>,
    pub titles: Vec<(String, String, String)>,
    pub projects: Vec<Project>,
    pub edit: Option<(Edit, Entity<MultilineInput>)>,
    filter: Option<&'static str>,
}
impl Default for Navigation {
    fn default() -> Self {
        Self {
            home: true,
            collapsed: false,
            menu: Menu::None,
            pending: None,
            titles: vec![],
            projects: vec![],
            edit: None,
            filter: None,
        }
    }
}
pub(super) fn icon(name: &'static str, n: f32, color: u32) -> impl IntoElement {
    svg()
        .path(format!("icons/{name}.svg"))
        .size(px(n))
        .flex_none()
        .text_color(rgb(color))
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
        let mut all: Vec<_> = self
            .nav
            .projects
            .iter()
            .filter(|p| Some(&p.machine) == self.state.machine.as_ref())
            .map(|p| p.path.clone())
            .collect();
        for path in self.state.projects() {
            if !all.contains(&path) {
                all.push(path);
            }
        }
        all.sort_by_key(|path| !self.project_info(path).is_some_and(|p| p.favorite));
        all
    }
    fn project_info(&self, path: &str) -> Option<&Project> {
        self.nav
            .projects
            .iter()
            .find(|p| Some(&p.machine) == self.state.machine.as_ref() && p.path == path)
    }
    fn project_name(&self, path: &str) -> String {
        self.project_info(path)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| basename(path))
    }
    fn project_mut(&mut self, path: &str) -> &mut Project {
        let machine = self.state.machine.clone().unwrap_or_default();
        let i = self
            .nav
            .projects
            .iter()
            .position(|p| p.machine == machine && p.path == path)
            .unwrap_or_else(|| {
                self.nav.projects.push(Project {
                    machine,
                    path: path.into(),
                    name: basename(path),
                    ..Default::default()
                });
                self.nav.projects.len() - 1
            });
        &mut self.nav.projects[i]
    }
    fn toggle_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.nav.menu = if self.nav.menu == menu {
            Menu::None
        } else {
            menu
        };
        cx.notify();
    }
    fn edit_nav(&mut self, mode: Edit, w: &mut Window, cx: &mut Context<Self>) {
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
        self.nav.collapsed = false;
        let input = cx.new(|cx| {
            let mut input = MultilineInput::new(cx);
            input.set_placeholder_with(move || hint.into(), cx);
            input.set_text_quiet(&text, cx);
            input.reset_history(true);
            input
        });
        w.focus(&input.read(cx).focus.clone(), cx);
        cx.subscribe(&input, |_, _, _: &Changed, cx| cx.notify())
            .detach();
        self.nav.edit = Some((mode, input));
        cx.notify();
    }
    fn add_project(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.local() || self.layout_testing() {
            self.edit_nav(Edit::Add, w, cx);
            return;
        }
        self.nav.menu = Menu::None;
        let machine = self.state.machine.clone();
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
                let _ = this.update(cx, |desk, cx| {
                    if desk.state.machine != machine {
                        return;
                    }
                    let path = path.display().to_string();
                    desk.project_mut(&path);
                    desk.start_project(path, cx);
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
        let text = field.read(cx).text().trim().to_string();
        if text.is_empty() || text.contains(['\n', '\r']) {
            return;
        }
        match mode.clone() {
            Edit::Add => {
                self.project_mut(&text);
                self.start_project(text, cx);
            }
            Edit::Project(path) => self.project_mut(&path).name = text,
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
        let b = Button::new(id)
            .ghost()
            .compact()
            .tooltip(label)
            .icon(
                Icon::default()
                    .path(format!("icons/{name}.svg"))
                    .size(px(16.))
                    .text_color(rgb(self.p.muted)),
            )
            .on_click(cx.listener(move |this, _, w, cx| match id {
                "sidebar-toggle" => {
                    this.nav.collapsed = !this.nav.collapsed;
                    this.nav.menu = Menu::None;
                    this.save_preferences();
                    cx.notify();
                }
                "session-more" => this.toggle_menu(Menu::Header, cx),
                "workspace-filter" => this.toggle_menu(Menu::Filter, cx),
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
    fn menu(&self) -> Div {
        div()
            .flex()
            .flex_col()
            .p_1()
            .rounded(px(10.))
            .bg(rgb(self.p.canvas))
            .border_1()
            .border_color(rgb(self.p.border))
            .shadow_md()
            .occlude()
    }
    fn item(&self, id: String, txt: String, selected: bool) -> Stateful<Div> {
        let p = self.p;
        self.tracked(div(), id.clone(), "button", txt.clone(), selected)
            .id(SharedString::from(id))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(32.))
            .px_2()
            .rounded(px(8.))
            .cursor_pointer()
            .bg(rgb(if selected { p.selected } else { p.canvas }))
            .hover(move |style| style.bg(rgb(p.hover)))
            .child(div().flex_1().truncate().child(txt))
    }
    pub(super) fn header_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut menu = self.menu().w(px(202.)).absolute().right_3().top(px(43.));
        if let Some(s) = &self.state.current {
            let id = s.id.clone();
            menu = menu.child(
                self.item("rename-session".into(), "重命名会话".into(), false)
                    .on_click(cx.listener(move |desk, _, w, cx| {
                        desk.edit_nav(Edit::Session(id.clone()), w, cx)
                    })),
            );
            let title = self.display_title(s);
            menu = menu.child(
                self.item("copy-title".into(), "复制标题".into(), false)
                    .on_click(cx.listener(move |desk, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(title.clone()));
                        desk.nav.menu = Menu::None;
                        cx.notify();
                    })),
            );
        }
        deferred(menu.child(self.font_row(cx))).with_priority(3)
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
    pub(crate) fn project_picker(&self, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let label = self
            .state
            .project
            .as_deref()
            .map(|path| self.project_name(path))
            .unwrap_or_else(|| "选择项目".into());
        let trigger = self
            .tracked(div(), "workspace-picker", "button", label.clone(), false)
            .id("workspace-picker")
            .flex()
            .items_center()
            .gap_1()
            .h(px(32.))
            .px_2()
            .cursor_pointer()
            .rounded_md()
            .hover(move |s| s.bg(rgb(p.hover)))
            .text_color(rgb(p.muted))
            .text_size(px(13.))
            .child(icon("folder", 14., p.muted))
            .child(div().max_w(px(300.)).truncate().child(label))
            .child(icon("chevron-down", 12., p.muted))
            .on_click(cx.listener(|desk, _, _, cx| desk.toggle_menu(Menu::Picker, cx)));
        let mut root = div()
            .relative()
            .flex()
            .w_full()
            .items_center()
            .justify_center()
            .h(px(40.))
            .child(trigger);
        if self.nav.menu == Menu::Picker {
            let mut menu = self.menu().w(px(280.)).absolute().top(px(36.));
            let mut list = div()
                .id("project-options")
                .max_h(px(180.))
                .overflow_y_scroll();
            for path in self.paths() {
                list = list.child(
                    self.item(
                        format!("workspace:{path}"),
                        self.project_name(&path),
                        self.state.project.as_ref() == Some(&path),
                    )
                    .on_click(
                        cx.listener(move |desk, _, _, cx| desk.start_project(path.clone(), cx)),
                    ),
                );
            }
            menu = menu.child(list).child(
                self.item("pick-project".into(), "添加项目…".into(), false)
                    .on_click(cx.listener(|desk, _, w, cx| desk.add_project(w, cx))),
            );
            root = root.child(deferred(menu).with_priority(4));
        }
        root
    }
}
