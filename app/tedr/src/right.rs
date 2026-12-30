//! Zeron b0e62255 shell.rs: right surfaces, spawn chips and resize drag.
use super::*;
use gpui::prelude::FluentBuilder;
use gpui_component::button::{Button, ButtonVariants};
use gpui_kit_assets::IconName;

type Key = (String, String);

#[derive(Default)]
pub(super) struct Pane {
    indexed: Option<(String, String, String)>,
    groups: HashMap<Key, Tabs>,
    visible: Option<gpui::WeakEntity<crate::timeline::ChatView>>,
    links: Vec<(usize, bool)>,
    paths: HashMap<String, usize>,
    focus: Option<FocusHandle>,
}

fn label(s: &Session) -> std::borrow::Cow<'_, str> {
    let Some(short) = s.task_label() else {
        return if s.relation.as_ref().is_some_and(|r| r.side_chat) {
            "旁聊"
        } else {
            "子任务"
        }
        .into();
    };
    if let Some((end, _)) = short.char_indices().nth(60) {
        return format!("{}…", &short[..end]).into();
    }
    short.into()
}
fn name(s: &Session) -> String {
    label(s).into_owned()
}

#[derive(Default)]
struct Tabs {
    open: bool,
    picker: bool,
    selected: Option<String>,
    history: Vec<String>,
    strip: ScrollHandle,
    items: Vec<(String, Entity<timeline::ChatView>)>,
}

impl Tabs {
    fn select(&mut self, id: String) {
        self.history.retain(|key| key != &id);
        self.history.push(id.clone());
        self.selected = Some(id);
        self.reveal();
    }
    fn reveal(&self) {
        if let Some(i) = self
            .items
            .iter()
            .position(|(key, _)| Some(key) == self.selected.as_ref())
        {
            self.strip.scroll_to_item(i);
        }
    }
    fn prune(&mut self) {
        self.history
            .retain(|id| self.items.iter().any(|(key, _)| key == id));
        self.selected = self
            .history
            .last()
            .cloned()
            .or_else(|| self.items.first().map(|(k, _)| k.clone()));
        self.reveal();
    }
    fn reorder(&mut self, from: &str, to: &str) {
        let index = |id| self.items.iter().position(|(key, _)| key == id);
        if let (Some(from), Some(to)) = (index(from), index(to))
            && from != to
        {
            let tab = self.items.remove(from);
            self.items.insert(to, tab);
            self.reveal();
        }
    }
    fn close(&mut self, id: &str) {
        self.items.retain(|(key, _)| key != id);
        self.prune();
        self.open = !self.items.is_empty();
    }
}

#[derive(Clone)]
struct TabDrag {
    owner: Key,
    id: String,
    title: String,
}
impl Render for TabDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(160.))
            .truncate()
            .text_size(px(13.))
            .child(self.title.clone())
    }
}

pub(super) struct Resize;
impl Render for Resize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn related(root: &Session, all: &[Session]) -> Vec<(usize, bool)> {
    let index: HashMap<_, _> = all
        .iter()
        .enumerate()
        .filter(|(_, s)| s.machine_id == root.machine_id && s.agent == root.agent)
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();
    let mut rows = Vec::new();
    for i in index
        .values()
        .copied()
        .filter(|&i| all[i].relation.is_some())
    {
        let mut at = &all[i];
        let mut seen = std::collections::HashSet::new();
        while let Some(link) = &at.relation {
            let Some(parent) = link
                .parent
                .as_deref()
                .and_then(|id| index.get(id))
                .filter(|_| seen.insert(at.id.as_str()))
            else {
                rows.push((i, true));
                break;
            };
            if all[*parent].id == root.id {
                rows.push((i, false));
                break;
            }
            at = &all[*parent];
        }
    }
    rows.sort_by_key(|(i, orphan)| (*orphan, std::cmp::Reverse(all[*i].updated_at), &all[*i].id));
    rows
}

impl Desk {
    pub(super) fn sync_children(&mut self) {
        if !self.state.relations_changed
            && match (&self.right.indexed, &self.state.current) {
                (Some((machine, id, agent)), Some(s)) => {
                    machine == &s.machine_id && id == &s.id && agent == &s.agent
                }
                (None, None) => true,
                _ => false,
            }
        {
            return;
        }
        self.index_children();
    }
    pub(super) fn index_children(&mut self) {
        self.state.relations_changed = false;
        self.right.indexed = self
            .state
            .current
            .as_ref()
            .map(|s| (s.machine_id.clone(), s.id.clone(), s.agent.clone()));
        self.right.links.clear();
        self.right.paths.clear();
        let Some(root) = &self.state.current else {
            return;
        };
        let all = &self.state.data.sessions;
        self.right.links = related(root, all);
        for &(i, _) in &self.right.links {
            self.right.paths.insert(all[i].id.clone(), i);
        }
    }
    pub(crate) fn child_labels<'a>(
        &'a self,
        parent: &'a Session,
    ) -> impl Iterator<Item = (&'a str, std::borrow::Cow<'a, str>)> + 'a {
        self.right.links.iter().filter_map(move |&(i, _)| {
            let row = self.state.data.sessions.get(i)?;
            (row.relation.as_ref()?.parent.as_ref()? == &parent.id)
                .then(|| (row.id.as_str(), label(row)))
        })
    }
    fn task_state(&self, s: &Session, cx: &App) -> (tedr_protocol::SessionStatus, &'static str) {
        use tedr_protocol::SessionStatus::*;
        let status = self.reader.read(cx).helper_status(s).or_else(|| {
            let view = self.right.visible.as_ref()?.upgrade()?;
            view.read(cx).helper_status(s)
        });
        let cached = if status.is_none() && matches!(s.status, Idle | Unknown) {
            self.reader.read(cx).paused_helper_status(s)
        } else {
            None
        };
        crate::timeline::task_state(status.or(cached.as_deref()), s.status)
    }
    pub(super) fn task_badge(&self, cx: &App) -> Option<Div> {
        let mut working = 0;
        let mut warning = false;
        for &(i, orphan) in &self.right.links {
            let Some(s) = self.state.data.sessions.get(i) else {
                continue;
            };
            if orphan || s.relation.as_ref().is_none_or(|r| r.side_chat) {
                continue;
            }
            match self.task_state(s, cx).0 {
                tedr_protocol::SessionStatus::Working => working += 1,
                tedr_protocol::SessionStatus::Blocked | tedr_protocol::SessionStatus::Error => {
                    warning = true
                }
                _ => {}
            }
        }
        (working > 0 || warning).then(|| {
            div()
                .text_size(px(12.))
                .text_color(rgb(if warning {
                    self.p.warning
                } else {
                    self.p.accent
                }))
                .child(match (working, warning) {
                    (0, true) => "!".into(),
                    (_, true) => format!("{working} !"),
                    _ => working.to_string(),
                })
        })
    }
    fn path_bar(&self, id: &str, cx: &Context<Self>) -> Option<Div> {
        let root = self.state.current.as_ref()?;
        let mut path = Vec::new();
        let mut at = id;
        while at != root.id {
            if path.len() >= self.right.paths.len() {
                return None;
            }
            let row = self.state.data.sessions.get(*self.right.paths.get(at)?)?;
            path.push(row);
            at = row.relation.as_ref()?.parent.as_deref()?;
        }
        let mut bar = div()
            .flex()
            .items_center()
            .h(px(30.))
            .flex_none()
            .px_2()
            .gap_1()
            .text_size(px(12.))
            .text_color(rgb(self.p.muted))
            .overflow_hidden()
            .child(
                div()
                    .id("task-root")
                    .flex_none()
                    .cursor_pointer()
                    .child("主会话")
                    .on_click(cx.listener(|d, _, w, cx| d.return_to_main(w, cx))),
            );
        for row in path.into_iter().rev() {
            let target = row.id.clone();
            bar = bar
                .child(gpui_component::Icon::new(IconName::ChevronRight).size(px(12.)))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(name(row))
                        .id(SharedString::from(format!("ancestor-{target}")))
                        .cursor_pointer()
                        .on_click(cx.listener(move |d, _, _, cx| d.open_child(target.clone(), cx))),
                );
        }
        Some(bar)
    }
    fn right_key(&self) -> Option<Key> {
        let s = self.state.current.as_ref()?;
        (!self.is_home()).then(|| (s.machine_id.clone(), s.id.clone()))
    }
    pub(super) fn reader_overlay(&self, cx: &App) -> bool {
        self.reader.read(cx).reading_overlay()
            || self
                .right
                .visible
                .as_ref()
                .and_then(|v| v.upgrade())
                .is_some_and(|v| v.read(cx).reading_overlay())
    }
    pub(super) fn right_focused(&self, w: &Window, cx: &App) -> bool {
        self.right
            .focus
            .as_ref()
            .is_some_and(|f| f.contains_focused(w, cx))
    }
    pub(super) fn right_open(&self) -> bool {
        self.right_key()
            .and_then(|k| self.right.groups.get(&k))
            .is_some_and(|g| g.open)
    }
    pub(super) fn update_reader_fonts(&self, cx: &mut Context<Self>) {
        let side = self.right.visible.as_ref().and_then(|v| v.upgrade());
        for reader in std::iter::once(&self.reader).chain(side.as_ref()) {
            reader.update(cx, |v, cx| v.update_font(self.state.font, cx));
        }
    }
    pub(super) fn hide_left(&self, w: &Window) -> bool {
        self.right_open() && f32::from(w.viewport_size().width) < ui::SIDEBAR + 700.
    }
    pub(super) fn right_width(&self, w: &Window) -> f32 {
        if !self.right_open() {
            return 0.;
        }
        let available = f32::from(w.viewport_size().width)
            - if self.nav.collapsed || self.hide_left(w) {
                0.
            } else {
                ui::SIDEBAR
            };
        self.settings
            .options
            .right_width
            .unwrap_or(520.)
            .max(360.)
            .min((available - 340.).max(0.))
    }
    fn return_to_main(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.reader.read(cx).reading_focus() {
            w.focus(&focus, cx);
        }
        self.toggle_right(w, cx);
    }
    pub(super) fn toggle_right(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.right_key() else { return };
        let group = self.right.groups.entry(key).or_default();
        group.open = !group.open;
        if !group.open
            && self.right_focused(w, cx)
            && let Some(input) = &self.input
        {
            w.focus(&input.read(cx).focus.clone(), cx);
        }
        self.sync_right(cx);
        cx.notify();
    }
    pub(super) fn open_child(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(key) = self.right_key() else { return };
        if !self.right.paths.contains_key(&id) {
            return;
        }
        let group = self.right.groups.entry(key).or_default();
        if group.open
            && !group.picker
            && group.selected.as_ref() == Some(&id)
            && self
                .right
                .visible
                .as_ref()
                .and_then(|v| v.upgrade())
                .is_some_and(|current| group.items.iter().any(|(k, v)| k == &id && v == &current))
        {
            group.reveal();
            return;
        }
        if !group.items.iter().any(|(k, _)| k == &id) {
            let view = Desk::new_reader(self.p, Some(&self.reader), cx);
            group.items.push((id.clone(), view));
        }
        group.select(id);
        group.picker = false;
        group.open = true;
        self.sync_right(cx);
        cx.notify();
    }
    pub(super) fn sync_right(&mut self, cx: &mut Context<Self>) {
        let active = self.right_key().and_then(|key| {
            let g = self.right.groups.get_mut(&key)?;
            let count = g.items.len();
            g.items.retain(|(id, _)| self.right.paths.contains_key(id));
            if count != g.items.len() {
                g.prune();
                g.open &= !g.items.is_empty();
            }
            if !g.open || g.picker || self.settings.open {
                return None;
            }
            let id = g.selected.as_ref()?;
            let (_, view) = g.items.iter().find(|(k, _)| k == id)?;
            let row = self.state.data.sessions.get(*self.right.paths.get(id)?)?;
            Some((view.clone(), row))
        });
        if let Some(old) = self.right.visible.take().and_then(|v| v.upgrade())
            && active.as_ref().is_none_or(|(view, _)| view != &old)
        {
            old.update(cx, |v, cx| v.remember_chat(cx));
        }
        if let Some((view, row)) = active {
            self.right.visible = Some(view.downgrade());
            self.configure_reader(&view, Some(row), cx);
        }
    }
    pub(super) fn right_panel(&mut self, w: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let width = self.right_width(w);
        if width <= 0. {
            return None;
        }
        let key = self.right_key()?;
        let g = self.right.groups.get(&key)?;
        let focus = self.right.focus.get_or_insert_with(|| cx.focus_handle());
        let mut strip = div()
            .id("right-tabs")
            .track_scroll(&g.strip)
            .flex()
            .items_center()
            .flex_1()
            .min_w_0()
            .overflow_x_scroll();
        let mut active = None;
        for (id, view) in &g.items {
            let Some(s) = self
                .right
                .paths
                .get(id)
                .and_then(|i| self.state.data.sessions.get(*i))
            else {
                continue;
            };
            let selected = g.selected.as_ref() == Some(id);
            if selected {
                active = Some(view.clone());
            }
            let target = id.clone();
            let close = id.clone();
            let owner = key.clone();
            let destination = id.clone();
            let drop_owner = key.clone();
            let title = name(s);
            strip = strip.child(
                div()
                    .id(SharedString::from(format!("tab-{id}")))
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(title.clone()).build(w, cx)
                    })
                    .on_drag(
                        TabDrag {
                            owner: key.clone(),
                            id: id.clone(),
                            title: name(s),
                        },
                        |drag, _, _, cx| cx.new(|_| drag.clone()),
                    )
                    .drag_over::<TabDrag>(|v, _, _, _| v.bg(rgb(ui::ACTIVE)))
                    .on_drop::<TabDrag>(cx.listener(move |d, drag: &TabDrag, _, cx| {
                        if drag.owner == drop_owner
                            && d.right_key().as_ref() == Some(&drop_owner)
                            && let Some(group) = d.right.groups.get_mut(&drop_owner)
                        {
                            group.reorder(&drag.id, &destination);
                            cx.notify();
                        }
                    }))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .flex_none()
                    .max_w(px(160.))
                    .px_2()
                    .h(px(36.))
                    .when(selected, |v| {
                        v.border_b_2().border_color(rgb(self.p.accent))
                    })
                    .text_color(rgb(if selected { self.p.text } else { self.p.muted }))
                    .child(div().min_w_0().truncate().child(name(s)))
                    .child(
                        Button::new(SharedString::from(format!("close-{id}")))
                            .ghost()
                            .compact()
                            .icon(IconName::Close)
                            .tooltip("关闭标签")
                            .on_click(cx.listener(move |d, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(g) = d.right.groups.get_mut(&owner) {
                                    g.close(&close);
                                }
                                d.sync_right(cx);
                                cx.notify();
                            })),
                    )
                    .on_click(cx.listener(move |d, _, _, cx| d.open_child(target.clone(), cx))),
            );
        }
        let mut panel = div()
            .flex()
            .flex_col()
            .h_full()
            .w(px(width))
            .flex_none()
            .overflow_hidden()
            .track_focus(focus)
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(48.))
                    .flex_none()
                    .text_size(px(13.))
                    .child(strip)
                    .child(
                        Button::new("right-picker")
                            .ghost()
                            .compact()
                            .icon(IconName::ChevronDown)
                            .tooltip("全部子任务与旁聊")
                            .on_click(cx.listener(move |d, _, _, cx| {
                                if let Some(g) = d.right.groups.get_mut(&key) {
                                    g.picker = !g.picker;
                                }
                                d.sync_right(cx);
                                cx.notify();
                            })),
                    ),
            );
        if let Some(view) = active.filter(|_| !g.picker) {
            panel = panel.children(g.selected.as_deref().and_then(|id| self.path_bar(id, cx)));
            panel = panel.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(view.clone())
                    .capture_key_down(cx.listener(move |_, e, w, cx| {
                        if !view.read(cx).preview_open() {
                            view.update(cx, |v, cx| v.chat_find_key(e, w, cx));
                        }
                    })),
            );
        } else {
            let rows = &self.right.links;
            let mut picker = div()
                .id("right-children")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px_2()
                .text_size(px(13.));
            if rows.is_empty() {
                picker = picker.child(
                    div()
                        .p_3()
                        .text_color(rgb(self.p.muted))
                        .child("暂无子任务或旁聊"),
                );
            }
            for &(i, orphan) in rows {
                let Some(s) = self.state.data.sessions.get(i) else {
                    continue;
                };
                let id = s.id.clone();
                let kind = if orphan {
                    "未归属"
                } else if s.relation.as_ref()?.side_chat {
                    "旁聊"
                } else {
                    "子任务"
                };
                picker = picker.child(
                    div()
                        .id(SharedString::from(format!("child-{id}")))
                        .flex()
                        .items_center()
                        .gap_2()
                        .p_2()
                        .cursor_pointer()
                        .hover(|v| v.bg(rgb(self.p.border)))
                        .child(div().flex_none().text_color(rgb(self.p.muted)).child(kind))
                        .child(div().flex_1().truncate().child(name(s)))
                        .children(
                            match self.task_state(s, cx) {
                                (tedr_protocol::SessionStatus::Working, label) => {
                                    Some((self.p.accent, label))
                                }
                                (
                                    tedr_protocol::SessionStatus::Error
                                    | tedr_protocol::SessionStatus::Blocked,
                                    label,
                                ) => Some((self.p.warning, label)),
                                (tedr_protocol::SessionStatus::Finished, label) => {
                                    Some((self.p.muted, label))
                                }
                                _ => None,
                            }
                            .map(|(color, text)| {
                                div().flex_none().text_color(rgb(color)).child(text)
                            }),
                        )
                        .on_click(cx.listener(move |d, _, _, cx| d.open_child(id.clone(), cx))),
                );
            }
            panel = panel.child(picker);
        }
        Some(
            panel
                .relative()
                .pl(px(5.))
                .border_l_1()
                .border_color(rgb(self.p.border))
                .child(
                    div()
                        .id("right-resize")
                        .absolute()
                        .left_0()
                        .top_0()
                        .w(px(5.))
                        .h_full()
                        .cursor_col_resize()
                        .on_drag(Resize, |_, _, _, cx| cx.new(|_| Resize)),
                ),
        )
    }
    pub(super) fn resize_right(
        &mut self,
        e: &DragMoveEvent<Resize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.options.right_width =
            Some(f32::from(w.viewport_size().width - e.event.position.x));
        self.settings.options.right_width = Some(self.right_width(w));
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
