use super::*;
impl Desk {
    pub(super) fn project_row(&self, path: String, cx: &mut Context<Self>) -> Stateful<Div> {
        let name = self.project_name(&path);
        let info = self.project_info(&path);
        let favorite = info.is_some_and(|v| v.favorite);
        let expanded = info.is_some_and(|v| !v.collapsed);
        let mid = self.state.machine.clone().unwrap_or_default();
        let key = format!("project:{mid}:{path}");
        let open = path.clone();
        let pop = Button::new("more")
            .ghost()
            .compact()
            .icon(Icon::new(Glyph::Ellipsis))
            .tooltip("项目选项")
            .dropdown_menu_with_anchor(
                Anchor::TopRight,
                context::project_menu(cx.weak_entity(), mid.clone(), path.clone()),
            );
        let add = Button::new("create")
            .ghost()
            .compact()
            .icon(Icon::new(Glyph::Plus))
            .tooltip("在此新建")
            .on_click(cx.listener(move |desk, _, w, cx| {
                cx.stop_propagation();
                desk.new_page(Some(open.clone()), w, cx);
            }));
        let toggle = path.clone();
        let item = div()
            .id("toggle")
            .flex()
            .h(px(32.))
            .items_center()
            .min_w_0()
            .gap_2()
            .pl_2()
            .cursor_pointer()
            .child(icon(
                if favorite { "star" } else { "folder" },
                15.,
                0x626265,
            ))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .on_click(cx.listener(move |desk, _, _, cx| {
                desk.change_project(
                    if expanded { "collapse" } else { "expand" },
                    toggle.clone(),
                    None,
                    cx,
                );
            }));
        let group = div()
            .group("project-row")
            .rounded(px(10.))
            .hover(|s| s.bg(rgb(0xefeff0)))
            .id(SharedString::from(key.clone()))
            .flex()
            .items_center()
            .child(
                self.tracked(div(), key.clone(), "button", path.clone(), expanded)
                    .flex_1()
                    .min_w_0()
                    .child(item.context_menu(context::project_menu(
                        cx.weak_entity(),
                        mid,
                        path.clone(),
                    ))),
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
    pub(super) fn project_tree(&self, cx: &mut Context<Self>) -> Div {
        let mut list = div().flex().flex_col().flex_none();
        for path in self.paths() {
            list = list.child(self.project_row(path.clone(), cx));
            if self.project_info(&path).is_some_and(|p| !p.collapsed) {
                let key = (self.state.machine.clone().unwrap_or_default(), path.clone());
                let limit = self.nav.project_limits.get(&key).copied().unwrap_or(20);
                let (pinned, sessions) = self
                    .nav
                    .split_pins(self.state.sessions.iter().filter(|s| s.cwd == path));
                for session in pinned
                    .into_iter()
                    .chain(sessions.iter().copied().take(limit))
                {
                    list = list.child(self.session_row(session, true, cx));
                }
                if sessions.len() > limit {
                    list = list.child(
                        Button::new(SharedString::from(format!("more-sessions:{path}")))
                            .ghost()
                            .compact()
                            .label("加载更多")
                            .on_click(cx.listener(move |desk, _, _, cx| {
                                desk.nav.project_limits.insert(key.clone(), limit + 20);
                                cx.notify();
                            })),
                    );
                }
            }
        }
        list
    }
    pub(super) fn paths(&self) -> Vec<String> {
        self.state.projects()
    }
    pub(crate) fn project_info(&self, path: &str) -> Option<&Project> {
        self.state
            .data
            .projects
            .iter()
            .find(|p| Some(&p.machine) == self.state.machine.as_ref() && p.path == path)
    }
    pub(crate) fn project_name(&self, path: &str) -> String {
        self.project_info(path)
            .filter(|p| !p.name.trim().is_empty())
            .map(|p| p.name.clone())
            .unwrap_or_else(|| basename(path))
    }
    pub(super) fn change_project(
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
            let reply = rx.await.unwrap_or(Reply::Unconfirmed);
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
    pub(crate) fn project_dialog(&self, cx: &mut Context<Self>) -> Option<Div> {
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
    pub(super) fn browse_local(&mut self, w: &mut Window, cx: &mut Context<Self>) {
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
    pub(super) fn layout_testing(&self) -> bool {
        cfg!(feature = "automation")
    }
    pub(super) fn start_project(&mut self, path: String, cx: &mut Context<Self>) {
        self.nav.home = true;
        self.state.project = Some(path);
        self.nav.menu = Menu::None;
        self.state.touched = true;
        self.sync(cx);
        self.save_preferences();
    }

    pub(super) fn add_project(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.edit_nav(Edit::Add, w, cx);
    }
    pub(crate) fn new_project_button(&self, id: &'static str, cx: &Context<Self>) -> Div {
        self.tracked(div(), id, "button", "新建项目", false)
            .flex_none()
            .w(px(32.))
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
}
