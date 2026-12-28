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
                            Desk::confirm_risk(
                                &title,
                                &format!("{path}\n仅从 tedr 移除，保留项目文件和聊天记录。"),
                                "移除项目",
                                w,
                                cx,
                                move |d, _, cx| {
                                    if d.state.machine == machine && d.project_info(&path).is_some()
                                    {
                                        d.change_project("remove", path, None, cx);
                                    }
                                },
                            );
                        });
                    }),
            )
    }
}

impl Desk {
    pub(crate) fn topic_menu(
        &self,
        s: &Session,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        let desk = cx.weak_entity();
        let (mid, id, title) = (s.machine_id.clone(), s.id.clone(), self.display_title(s));
        let pinned = self.nav.pin_rank(s).is_some();
        move |menu, _, cx| {
            let (rename, target, machine) = (desk.clone(), id.clone(), mid.clone());
            let (pin, key) = (desk.clone(), (mid.clone(), id.clone()));
            let (remove, topic, label) = (desk.clone(), key.clone(), title.clone());
            menu.min_w(px(198.))
                .item(command(
                    cx,
                    if pinned { Glyph::StarFill } else { Glyph::Star },
                    if pinned {
                        "取消置顶"
                    } else {
                        "置顶话题"
                    },
                    "P",
                    move |_, cx| {
                        let _ = pin.update(cx, |d, cx| d.set_pinned(key.clone(), !pinned, cx));
                    },
                ))
                .item(command(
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
                                d.nav.pending = None;
                                d.state.choose(&machine, Some(&target), None);
                                d.sync(cx);
                            }
                            d.edit_nav(Edit::Session(target.clone()), w, cx);
                        });
                    },
                ))
                .separator()
                .item(copy(cx, "复制标题", "C", title.clone()))
                .item(copy(cx, "复制会话 ID", "I", id.clone()))
                .separator()
                .item(
                    PopupMenuItem::new("从 tedr 移除")
                        .icon(Icon::new(Glyph::Trash))
                        .on_click(move |_, w, cx| {
                            let key = topic.clone();
                            let _ = remove.update(cx, |_, cx| {
                                Desk::confirm_risk(
                                    &format!("移除话题「{label}」？"),
                                    "此设备将不再显示该话题。保留 Agent 原始记录。",
                                    "移除话题",
                                    w,
                                    cx,
                                    move |d, w, cx| {
                                        let Some(row) = d
                                            .state
                                            .sessions
                                            .iter()
                                            .find(|s| s.machine_id == key.0 && s.id == key.1)
                                        else {
                                            return;
                                        };
                                        if matches!(
                                            row.status,
                                            tedr_protocol::SessionStatus::Working
                                                | tedr_protocol::SessionStatus::Blocked
                                        ) {
                                            d.nav.error = Some("请先结束当前任务".into());
                                            cx.notify();
                                            return;
                                        }
                                        let active = d.state.current.as_ref().is_some_and(|s| {
                                            s.id == key.1 && s.machine_id == key.0
                                        });
                                        d.state.removed.insert(key.clone());
                                        d.state.recent.retain(|k| k != &key);
                                        d.nav.pinned.retain(|k| k != &key);
                                        d.state.sessions.retain(|s| s.id != key.1);
                                        d.state
                                            .data
                                            .sessions
                                            .retain(|s| s.id != key.1 || s.machine_id != key.0);
                                        if active {
                                            d.new_page(None, w, cx);
                                        } else {
                                            d.save_preferences();
                                            cx.notify();
                                        }
                                    },
                                )
                            });
                        }),
                )
        }
    }
}
