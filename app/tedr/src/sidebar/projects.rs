use super::*;
impl Desk {
    pub(super) fn project_row(&self, path: String, cx: &mut Context<Self>) -> Stateful<Div> {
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
    pub(super) fn project_tree(&mut self, cx: &mut Context<Self>) -> Div {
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
    pub(super) fn paths(&self) -> Vec<String> {
        self.state.projects()
    }
    pub(super) fn project_info(&self, path: &str) -> Option<&Project> {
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
    pub(super) fn project_picker(&self, cx: &mut Context<Self>) -> Div {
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
    pub(super) fn add_project(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.edit_nav(Edit::Add, w, cx);
    }
    pub(crate) fn new_project_button(&self, id: &'static str, cx: &Context<Self>) -> Div {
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
}
