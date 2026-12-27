use super::*;
use std::rc::Rc;

fn command(
    cx: &mut Context<PopupMenu>,
    glyph: Glyph,
    label: &'static str,
    shortcut: &'static str,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    let run = Rc::new(run);
    let target = cx.weak_entity();
    let invoke = run.clone();

    let subscription = cx.intercept_keystrokes(move |event, w, cx| {
        let pressed = &event.keystroke;
        if !pressed.key.eq_ignore_ascii_case(shortcut) || pressed.modifiers != Modifiers::default()
        {
            return;
        }
        let Some(menu) = target.upgrade() else { return };
        if !menu.read(cx).focus_handle(cx).is_focused(w) {
            return;
        }
        cx.stop_propagation();
        w.prevent_default();
        menu.update(cx, |_, cx| cx.emit(DismissEvent));
        invoke(w, cx);
    });
    cx.on_release(move |_, _| drop(subscription)).detach();
    PopupMenuItem::element(move |_, _| {
        div()
            .flex()
            .flex_1()
            .items_center()
            .gap_4()
            .child(div().flex_1().child(label))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(0x85858a))
                    .child(shortcut),
            )
    })
    .accessibility_label(label)
    .icon(Icon::new(glyph))
    .on_click(move |_, w, cx| run(w, cx))
}

fn copy(
    cx: &mut Context<PopupMenu>,
    label: &'static str,
    key: &'static str,
    value: String,
) -> PopupMenuItem {
    command(cx, Glyph::Copy, label, key, move |_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(value.clone()))
    })
}

fn folder(menu: PopupMenu, cx: &mut Context<PopupMenu>, machine: &str, path: &str) -> PopupMenu {
    if machine != "local" || path.is_empty() {
        return menu;
    }
    let path = std::path::PathBuf::from(path);
    let valid = path.is_absolute() && path.is_dir();
    if !valid {
        return menu;
    }
    menu.item(command(
        cx,
        Glyph::FolderOpen,
        "在资源管理器中打开",
        "E",
        move |_, cx| {
            if path.is_dir() {
                cx.open_with_system(&path);
            }
        },
    ))
}

pub(super) fn project_menu(
    desk: WeakEntity<Desk>,
    mid: String,
    path: String,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu {
    move |menu, _, cx| {
        let (new, rename, remove) = (desk.clone(), desk.clone(), desk.clone());
        let (a, b, c) = (path.clone(), path.clone(), path.clone());
        let menu = menu.min_w(px(232.)).item(command(
            cx,
            Glyph::SquarePen,
            "在此新建聊天",
            "N",
            move |w, cx| {
                let _ = new.update(cx, |d, cx| d.new_page(Some(a.clone()), w, cx));
            },
        ));
        folder(menu, cx, &mid, &path)
            .item(copy(cx, "复制路径", "C", path.clone()))
            .item(command(
                cx,
                Glyph::Pencil,
                "重命名项目",
                "R",
                move |w, cx| {
                    let _ = rename.update(cx, |d, cx| d.edit_nav(Edit::Project(b.clone()), w, cx));
                },
            ))
            .separator()
            .item(
                PopupMenuItem::new("移除项目")
                    .icon(Icon::new(Glyph::FolderMinus))
                    .on_click(move |_, w, cx| {
                        let _ = remove.update(cx, |d, cx| {
                            let path = c.clone();
                            let machine = d.state.machine.clone();
                            let title = format!("移除项目「{}」？", d.project_name(&path));
                            Desk::confirm_risk(&title, &format!("{path}\n仅从 tedr 移除，保留项目文件和聊天记录。"), "移除项目", w, cx, move |d, _, cx| {
                                if d.state.machine == machine && d.project_info(&path).is_some() {
                                    d.change_project("remove", path, None, cx);
                                }
                            });
                        });
                    }),
            )
    }
}

impl Desk {
    pub(crate) fn topic_menu(
        &self,
        s: &Session,
        tree: bool,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        let desk = cx.weak_entity();
        let (mid, id, path, title) = (
            s.machine_id.clone(),
            s.id.clone(),
            s.cwd.clone(),
            self.display_title(s),
        );
        move |menu, w, cx| {
            let (rename, target, machine) = (desk.clone(), id.clone(), mid.clone());
            let mut menu = menu.min_w(px(232.)).item(command(
                cx,
                Glyph::Pencil,
                "重命名话题",
                "R",
                move |w, cx| {
                    let _ = rename.update(cx, |d, cx| {
                        if !d
                            .state
                            .current
                            .as_ref()
                            .is_some_and(|s| s.id == target && s.machine_id == machine)
                        {
                            d.nav.home = false;
                            d.nav.from_tree = tree;
                            d.nav.pending = None;
                            d.state.choose(&machine, Some(&target), None);
                            d.sync(cx);
                        }
                        d.edit_nav(Edit::Session(target.clone()), w, cx);
                    });
                },
            ));
            if !path.is_empty() {
                let (new, cwd) = (desk.clone(), path.clone());
                menu = menu.item(command(
                    cx,
                    Glyph::SquarePen,
                    "在此新建聊天",
                    "N",
                    move |w, cx| {
                        let _ = new.update(cx, |d, cx| d.new_page(Some(cwd.clone()), w, cx));
                    },
                ));
                menu = folder(menu, cx, &mid, &path);
            }
            let (name, key, cwd) = (title.clone(), id.clone(), path.clone());
            menu.submenu_with_icon(
                Some(Icon::new(Glyph::Copy)),
                "复制",
                w,
                cx,
                move |sub, _, cx| {
                    let sub = sub
                        .min_w(px(198.))
                        .item(copy(cx, "复制标题", "C", name.clone()))
                        .item(copy(cx, "复制会话 ID", "I", key.clone()));
                    if cwd.is_empty() {
                        sub
                    } else {
                        sub.item(copy(cx, "复制路径", "P", cwd.clone()))
                    }
                },
            )
        }
    }
}
