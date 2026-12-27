use super::*;
use gpui::prelude::*;
use gpui_component::{
    button::{Button, ButtonVariants},
    input::{Input, InputState},
};
use tedr_protocol::control::{Action, Reply, submit};

type Hit = (i64, String, String);

#[derive(Default)]
pub(super) struct Navigator {
    pub dirty: bool,
    pub live: Option<Transcript>,
    outline: Vec<Hit>,
    matches: Vec<Hit>,
    query: Option<Entity<InputState>>,
    previous: String,
    selected: usize,
    expanded: bool,
    hover: u64,
    scroll: UniformListScrollHandle,
    shown: Option<(usize, bool)>,
    request: Option<Task<()>>,
    search: Option<Task<()>>,
    locate: Option<Task<()>>,
    older: bool,
    newer: bool,
    error: Option<String>,
}

impl Chat {
    pub(super) fn selected_hit(&self, id: &str) -> bool {
        self.nav
            .matches
            .get(self.nav.selected)
            .is_some_and(|hit| hit.1 == id)
    }
    pub(super) fn resume_live(&mut self) {
        self.nav.locate = None;
        if let Some(live) = self.nav.live.take() {
            self.data = live;
        }
    }
}

impl Desk {
    #[cfg(feature = "automation")]
    pub(crate) fn find_input(&self) -> Option<Entity<InputState>> {
        self.chat.as_ref()?.nav.query.clone()
    }
    pub(super) fn fetch_index(&mut self, search: bool, cx: &mut Context<Self>) {
        let Some(chat) = self.chat.as_mut() else {
            return;
        };
        let key = chat.key.clone();
        let local = chat.local_id;
        let mut query = String::new();
        if search {
            chat.nav.search = None;
            chat.nav.matches.clear();
            chat.nav.selected = 0;
            if let Some(input) = &chat.nav.query {
                query = input.read(cx).value().trim().to_owned();
            }
            if query.is_empty() {
                cx.notify();
                return;
            }
        } else {
            chat.nav.dirty = false;
        }
        let task = cx.spawn(async move |this, cx| {
            if search {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
            }
            let mut hits = Vec::new();
            let mut after = 0;
            let mut failed = false;
            loop {
                let reply = submit(
                    &key.0,
                    Some(&key.1),
                    Action::Outline {
                        query: query.clone(),
                        after,
                    },
                )
                .await;
                let Ok(Reply::Outline(page, more)) = reply else {
                    failed = true;
                    break;
                };
                if let Some(last) = page.last() {
                    after = last.0;
                } else {
                    break;
                }
                hits.extend(page);
                if !more {
                    break;
                }
                if hits.len() >= 65536 {
                    failed = true;
                    break;
                }
            }
            let _ = this.update(cx, |desk, cx| {
                let Some(c) = desk
                    .chat
                    .as_mut()
                    .filter(|c| c.local_id == local && c.key == key)
                else {
                    return;
                };
                if search {
                    c.nav.matches = hits;
                    c.nav.search = None;
                    c.nav.error = failed.then(|| "搜索结果不完整".into());
                    if !c.nav.matches.is_empty() {
                        desk.find_move(0, cx);
                    }
                } else {
                    c.nav.outline = hits;
                    c.nav.shown = None;
                }
                cx.notify();
            });
        });
        if search {
            chat.nav.search = Some(task);
        } else {
            chat.nav.request = Some(task);
        }
    }

    fn navigate_to(&mut self, id: String, direction: i8, cx: &mut Context<Self>) {
        let Some(c) = self.chat.as_mut() else { return };
        c.nav.locate = None;
        c.restore = None;
        if direction == 0 && c.data.reveal(&id) {
            c.sync_reading(&self.rich);
            cx.notify();
            return;
        }
        let key = c.key.clone();
        let local = c.local_id;
        let rx = submit(
            &key.0,
            Some(&key.1),
            Action::Locate {
                anchor: id.clone(),
                direction,
            },
        );
        c.nav.locate = Some(cx.spawn(async move |this, cx| {
            let reply = rx.await;
            let _ = this.update(cx, |desk, cx| {
                let Some(c) = desk
                    .chat
                    .as_mut()
                    .filter(|c| c.local_id == local && c.key == key)
                else {
                    return;
                };
                c.nav.locate = None;
                let Ok(Reply::Located(entries, older, newer)) = reply else {
                    c.nav.error = Some("无法定位，历史可能已更新".into());
                    cx.notify();
                    return;
                };
                if c.nav.live.is_none() {
                    c.nav.live = Some(std::mem::take(&mut c.data));
                }
                c.nav.older = older;
                c.nav.newer = newer;
                c.data.apply(tedr_protocol::timeline::Batch {
                    entries,
                    reset: true,
                    has_more: Some(false),
                    own_turn: None,
                    stale: false,
                    prepend: false,
                    reason: None,
                });
                c.data.reveal(&id);
                c.sync_reading(&desk.rich);
                c.pictures.retain(&c.data, cx);
                cx.notify();
            });
        }));
    }

    fn find_move(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(c) = self.chat.as_mut() else { return };
        let n = c.nav.matches.len();
        if n == 0 {
            return;
        }
        c.nav.selected = (c.nav.selected as isize + step).rem_euclid(n as isize) as usize;
        let id = c.nav.matches[c.nav.selected].1.clone();
        self.navigate_to(id, 0, cx);
    }

    pub(crate) fn chat_find_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.state.current.is_none() || self.nav.edit.is_some() {
            return false;
        }
        let Some(c) = self.chat.as_mut() else {
            return false;
        };
        let mods = e.keystroke.modifiers;
        match e.keystroke.key.as_str() {
            "f" if mods.control && !mods.alt => {
                let field = c.nav.query.get_or_insert_with(|| {
                    let field = cx.new(|cx| InputState::new(w, cx).placeholder("搜索当前会话"));
                    c.nav.previous.clear();
                    cx.observe(&field, |d, input, cx| {
                        let value = input.read(cx).value();
                        if let Some(chat) = d.chat.as_mut()
                            && chat.nav.query.as_ref() == Some(&input)
                            && chat.nav.previous != value.as_ref()
                        {
                            chat.nav.previous = value.to_string();
                            d.fetch_index(true, cx);
                            cx.notify();
                        }
                    })
                    .detach();
                    field
                });
                field.update(cx, |f, cx| f.focus(w, cx));
            }
            "escape" if c.nav.query.is_some() => {
                c.nav.query = None;
                c.nav.matches.clear();
                c.nav.search = None;
                c.nav.error = None;
                w.focus(&c.focus, cx);
            }
            "enter"
                if c.nav
                    .query
                    .as_ref()
                    .is_some_and(|q| q.read(cx).focus_handle(cx).is_focused(w)) =>
            {
                self.find_move(if mods.shift { -1 } else { 1 }, cx);
            }
            _ => return false,
        }
        cx.stop_propagation();
        w.prevent_default();
        cx.notify();
        true
    }

    pub(super) fn navigation_ui(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut parts = Vec::new();
        let Some(c) = self.chat.as_mut() else {
            return parts;
        };
        let nav = &mut c.nav;
        let n = nav.outline.len();
        let top = c
            .data
            .feed
            .list
            .logical_scroll_top()
            .item_ix
            .min(c.data.rows.len().saturating_sub(1));
        if n >= 2 && !c.data.rows.is_empty() && !c.pictures.opened() {
            let active = if c.data.feed.following() {
                Some(n - 1)
            } else {
                c.data.rows[..=top]
                    .iter()
                    .rev()
                    .find(|r| r.kind.as_ref() == "user")
                    .and_then(|r| nav.outline.iter().position(|v| v.1 == r.id.as_ref()))
            };
            let open = nav.expanded;
            let pitch = if open { 32. } else { 24. };
            if let Some(i) = active
                && nav.shown != Some((i, open))
                && (!open || nav.shown.is_none())
            {
                nav.scroll.scroll_to_item(i, ScrollStrategy::Center);
                nav.shown = Some((i, open));
            }
            let rail = uniform_list(
                "turn-list",
                n,
                cx.processor(move |d, range: std::ops::Range<usize>, _, cx| {
                    let Some(c) = &d.chat else { return Vec::new() };
                    range
                        .filter_map(|i| {
                            let (_, id, label) = c.nav.outline.get(i)?;
                            let target = id.clone();
                            let current = active == Some(i);
                            let color = if current { 0x416aff } else { 0x92969e };
                            Some(
                                d.tracked(
                                    div(),
                                    format!("turn-mark:{i}"),
                                    "button",
                                    label.clone(),
                                    current,
                                )
                                .id(("turn-mark", i))
                                .flex()
                                .items_center()
                                .justify_end()
                                .cursor_pointer()
                                .w_full()
                                .h(px(pitch))
                                .pr(px(8.))
                                .gap_3()
                                .text_size(px(13.))
                                .text_color(rgb(color))
                                .hover(|el| el.text_color(rgb(0x202124)))
                                .when(open, |el| {
                                    el.child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_right()
                                            .child(label.clone()),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_none()
                                        .rounded_full()
                                        .w(px(if current { 13. } else { 8. }))
                                        .h(px(if current { 3. } else { 2. }))
                                        .bg(rgb(if current { color } else { 0xd5d7db })),
                                )
                                .on_click(cx.listener(
                                    move |d, _, _, cx| {
                                        cx.stop_propagation();
                                        d.navigate_to(target.clone(), 0, cx);
                                    },
                                )),
                            )
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&nav.scroll)
            .size_full();
            let panel = div()
                .id("turn-rail")
                .occlude()
                .w_full()
                .max_h_full()
                .h(px((pitch * n as f32 + 16.).min(420.)))
                .py_2()
                .when(open, |el| {
                    el.pl_3()
                        .bg(rgb(self.p.canvas))
                        .border_1()
                        .border_color(rgb(self.p.border))
                        .rounded_xl()
                        .shadow_md()
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .on_hover(cx.listener(|d, inside: &bool, _, cx| {
                    let Some(c) = d.chat.as_mut() else { return };
                    c.nav.hover += 1;
                    if *inside {
                        c.nav.expanded = true;
                        c.nav.shown = None;
                        cx.notify();
                        return;
                    }
                    let stamp = (c.local_id, c.nav.hover);
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(150))
                            .await;
                        let _ = this.update(cx, |d, cx| {
                            if let Some(c) = d
                                .chat
                                .as_mut()
                                .filter(|c| (c.local_id, c.nav.hover) == stamp)
                            {
                                c.nav.expanded = false;
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }))
                .child(rail);
            parts.push(
                div()
                    .absolute()
                    .right(px(12.))
                    .top(px(32.))
                    .bottom(px(32.))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .w(px(if open { 280. } else { 28. }))
                    .max_w_full()
                    .child(panel)
                    .into_any_element(),
            );
        }
        if nav.live.is_some() {
            for (dir, show, label) in [(-1, nav.older, "更早"), (1, nav.newer, "更晚")] {
                if show && let Some(id) = c.data.edge_id(dir) {
                    parts.push(
                        div()
                            .absolute()
                            .left_2()
                            .when(dir < 0, |v| v.top_2())
                            .when(dir > 0, |v| v.bottom_2())
                            .child(Button::new(label).compact().label(label).on_click(
                                cx.listener(move |d, _, _, cx| d.navigate_to(id.clone(), dir, cx)),
                            ))
                            .into_any_element(),
                    );
                }
            }
        }
        if let Some(field) = &nav.query {
            let count = nav.matches.len();
            let status = if nav.search.is_some() {
                "搜索中…".into()
            } else if let Some(err) = &nav.error {
                err.clone()
            } else {
                format!(
                    "{} / {count}",
                    if count == 0 { 0 } else { nav.selected + 1 }
                )
            };
            parts.push(
                div()
                    .absolute()
                    .top_1()
                    .right_6()
                    .occlude()
                    .flex()
                    .items_center()
                    .w(px(330.))
                    .max_w_full()
                    .p_1()
                    .gap_1()
                    .bg(rgb(self.p.canvas))
                    .rounded_md()
                    .shadow_md()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().flex_1().min_w_0().child(Input::new(field)))
                    .child(
                        self.tracked(div(), "find-status", "status", status.clone(), false)
                            .text_size(px(12.))
                            .child(status),
                    )
                    .children(
                        [
                            (-1, "上一个", gpui_kit_assets::IconName::ChevronUp),
                            (1, "下一个", gpui_kit_assets::IconName::ChevronDown),
                        ]
                        .map(|(step, label, icon)| {
                            Button::new(label)
                                .ghost()
                                .compact()
                                .icon(icon)
                                .tooltip(label)
                                .on_click(cx.listener(move |d, _, _, cx| d.find_move(step, cx)))
                        }),
                    )
                    .child(
                        Button::new("close-find")
                            .ghost()
                            .compact()
                            .icon(gpui_kit_assets::IconName::X)
                            .tooltip("关闭")
                            .on_click(cx.listener(|d, _, w, cx| {
                                if let Some(c) = &mut d.chat {
                                    c.nav.query = None;
                                    c.nav.search = None;
                                    c.nav.matches.clear();
                                    w.focus(&c.focus, cx);
                                    cx.notify();
                                }
                            })),
                    )
                    .into_any_element(),
            );
        }
        parts
    }
}
