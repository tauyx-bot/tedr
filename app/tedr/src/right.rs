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

fn name(s: &Session) -> String {
    let Some(short) = s.task_label() else {
        return if s.relation.as_ref().is_some_and(|r| r.side_chat) {
            "旁聊"
        } else {
            "子任务"
        }
        .into();
    };
    let mut chars = short.chars();
    let mut title: String = chars.by_ref().take(60).collect();
    if chars.next().is_some() {
        title.push('…');
    }
    title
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
    ) -> impl Iterator<Item = (String, String)> + 'a {
        self.right.links.iter().filter_map(move |&(i, _)| {
            let row = self.state.data.sessions.get(i)?;
            (row.relation.as_ref()?.parent.as_ref()? == &parent.id)
                .then(|| (row.id.clone(), name(row)))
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
        if !group.items.iter().any(|(k, _)| k == &id) {
            let view = Desk::new_reader(self.p, cx);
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
            old.update(cx, |v, cx| v.pause_reader(cx));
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
mod tests {
    use super::{Desk, Link, Palette, Session, Snapshot, State, related};
    use gpui::{AppContext, TestAppContext};
    fn session(id: &str, parent: Option<&str>) -> Session {
        Session {
            id: id.into(),
            title: id.into(),
            machine_id: "local".into(),
            agent: "codex".into(),
            relation: parent.map(|p| tedr_protocol::SessionRelation {
                label: None,
                parent: Some(p.into()),
                side_chat: false,
            }),
            ..Default::default()
        }
    }
    #[test]
    fn nested_orphan_and_cycle_never_cross_roots() {
        let mut all = vec![
            session("root", None),
            session("child", Some("root")),
            session("nested", Some("child")),
            session("other", None),
            session("hidden", Some("other")),
            session("lost", Some("missing")),
            session("a", Some("b")),
            session("b", Some("a")),
        ];
        let mut remote = session("remote", Some("root"));
        remote.machine_id = "other".into();
        all.push(remote);
        let rows = related(&all[0], &all);
        assert_eq!(
            rows.iter()
                .map(|(i, o)| (all[*i].id.as_str(), *o))
                .collect::<Vec<_>>(),
            [
                ("child", false),
                ("nested", false),
                ("a", true),
                ("b", true),
                ("lost", true)
            ]
        );
    }

    fn palette() -> Palette {
        Palette {
            canvas: 0xffffff,
            sidebar: 0,
            selected: 0,
            hover: 0,
            text: 0,
            muted: 0,
            accent: 0,
            online: 0,
            warning: 0,
            border: 0,
        }
    }
    #[test]
    #[cfg(feature = "automation")]
    fn headless_activity_markers_survive_long_titles_and_panels() {
        use gpui::{px, size};
        use tedr_protocol::{Machine, SessionStatus, WriteState, timeline::TurnStatus};
        let mut app = TestAppContext::single();
        app.update(gpui_component::init);
        let layout = crate::automation::Layout::default();
        let (host, view) = app.add_window_view(|_, cx| {
            let mut a = session("a", None);
            a.title = "带附件的长标题".repeat(60);
            a.status = SessionStatus::Working;
            a.write_state = WriteState::Writable;
            let mut b = session("b", None);
            b.write_state = WriteState::Occupied;
            b.external_turn = Some(TurnStatus::Running);
            let snapshot = Snapshot {
                machines: vec![Machine {
                    id: "local".into(),
                    name: "demo".into(),
                    detail: None,
                    online: true,
                    providers: vec![],
                }],
                sessions: vec![a, b, session("child", Some("a"))],
                ..Default::default()
            };
            let mut state = State::new(snapshot, Link::Demo);
            state.choose("local", Some("a"), None);
            let mut d = Desk::workspace(state, palette(), cx);
            d.nav.home = false;
            d.index_children();
            d.sync_chat(cx);
            d.open_child("child".into(), cx);
            d.layout = Some(layout.clone());
            d
        });
        for (width, height) in [(700., 460.), (1200., 780.), (1280., 788.), (1707., 889.)] {
            view.simulate_resize(size(px(width), px(height)));
            for _ in 0..3 {
                for (collapsed, online, right) in [
                    (false, true, true),
                    (true, true, true),
                    (false, true, false),
                    (false, false, false),
                ] {
                    host.update(view, |d, cx| {
                        d.nav.collapsed = collapsed;
                        let key = d.right_key().unwrap();
                        d.right.groups.get_mut(&key).unwrap().open = right;
                        d.state.link = if online { Link::Live } else { Link::Offline };
                        cx.notify();
                    });
                    view.update(|w, cx| w.draw(cx).clear(cx));
                    let header = layout.visible_rect("marker:header:local:a");
                    assert_eq!(header.is_some(), online);
                    if let Some([x, _, w, h]) = header {
                        assert_eq!((w, h), (15., 15.));
                        assert!(x >= 0. && x + w <= width);
                    }
                    for id in ["a", "b"] {
                        let badge = layout.visible_rect(&format!("marker:sidebar:local:{id}"));
                        assert_eq!(
                            badge.is_some(),
                            online && !collapsed && !(right && width == 700.),
                            "{width} {id} {right}"
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn headless_prompt_rail_long_jumps() {
        use gpui::{px, size};
        let mut app = TestAppContext::single();
        app.update(gpui_component::init);
        let (host, view) = app.add_window_view(|_, cx| {
            let mut state = State::new(Snapshot::default(), Link::Demo);
            state.current = Some(session("root", None));
            state.data.sessions = vec![session("root", None)];
            let mut d = Desk::workspace(state, palette(), cx);
            d.nav.collapsed = true;
            d.nav.home = false;
            d.sync_chat(cx);
            d
        });
        let reader = host.update(view, |d, _| d.reader.clone());
        let (body, rail) = reader.update(view, |v, cx| (v.fixture_chat(cx), v.fixture_rail()));
        view.simulate_resize(size(px(1200.), px(780.)));
        view.update(|w, cx| w.draw(cx).clear(cx));
        let handle = rail.0.borrow().base_handle.clone();
        assert!(handle.bounds().size.height > px(0.));
        view.simulate_mouse_move(handle.bounds().center(), None, Default::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
        for _ in 0..3 {
            for i in [0usize, 38, 2, 34] {
                reader.update(view, |v, cx| {
                    v.fixture_reveal(&i.to_string());
                    cx.notify()
                });
                for frame in 0..3 {
                    view.update(|w, cx| w.draw(cx).clear(cx));
                    let target = body.bounds_for_item(i).unwrap();
                    assert!(
                        target.intersects(&body.viewport_bounds()),
                        "body {i}, frame {frame}"
                    );
                    let y = handle.offset().y + px(32.) * (i / 2);
                    assert!(
                        y >= px(0.) && y + px(32.) <= handle.bounds().size.height,
                        "prompt {i}, frame {frame}, y={y:?}, rail={:?}",
                        handle.bounds()
                    );
                }
            }
            rail.scroll_to_item(0, gpui::ScrollStrategy::Top);
            view.update(|w, cx| w.draw(cx).clear(cx));
            assert_eq!(handle.offset().y, px(0.));
            let first = gpui::point(handle.bounds().center().x, handle.bounds().top() + px(16.));
            view.simulate_mouse_down(first, gpui::MouseButton::Left, Default::default());
            view.simulate_mouse_up(first, gpui::MouseButton::Left, Default::default());
            view.update(|w, cx| w.draw(cx).clear(cx));
            assert_eq!(body.logical_scroll_top().item_ix, 0);
            assert_eq!(handle.offset().y, px(0.));
        }
    }
    #[test]
    fn headless_dual_chat_independent_wheels() {
        use chat_list::glide::behind;
        use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point, px, size};
        let mut app = TestAppContext::single();
        app.update(gpui_component::init);
        let (host, view) = app.add_window_view(|_, cx| {
            let mut state = State::new(Snapshot::default(), Link::Demo);
            state.current = Some(session("root", None));
            state.data.sessions = vec![
                session("root", None),
                session("child", Some("root")),
                session("nested", Some("child")),
            ];
            let mut d = Desk::workspace(state, palette(), cx);
            d.nav.collapsed = true;
            d.nav.home = false;
            d.index_children();
            d.sync_chat(cx);
            d.open_child("child".into(), cx);
            d
        });
        let (main, side) = host.update(view, |d, cx| {
            let child = d.right.groups[&d.right_key().unwrap()].items[0].1.clone();
            (
                d.reader.update(cx, |v, cx| v.fixture_chat(cx)),
                child.update(cx, |d, cx| {
                    let list = d.fixture_chat(cx);
                    d.sync_chat(cx);
                    list
                }),
            )
        });
        let mut samples = Vec::new();
        for (width, height) in [(700., 460.), (1200., 780.), (1280., 788.), (1707., 889.)] {
            view.simulate_resize(size(px(width), px(height)));
            view.update(|w, cx| w.draw(cx).clear(cx));
            let left = main.viewport_bounds();
            let right = side.viewport_bounds();
            assert!(
                left.size.width > px(0.)
                    && left.right() <= right.left()
                    && right.size.width > px(300.),
                "{left:?} {right:?}"
            );
            for _ in 0..3 {
                for dy in [1., 8., 36., -45.] {
                    let gap = behind(&side);
                    let start = std::time::Instant::now();
                    view.simulate_event(ScrollEvent {
                        position: point(right.center().x, right.center().y),
                        modifiers: Default::default(),
                        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
                        touch_phase: TouchPhase::Moved,
                        source: ScrollSource::Pointer,
                    });
                    assert!(
                        (behind(&side) - gap - dy).abs() < 1.,
                        "{dy}: {gap} -> {}",
                        behind(&side)
                    );
                    assert!(behind(&main).abs() < 2.);
                    view.update(|w, cx| w.draw(cx).clear(cx));
                    samples.push(start.elapsed());
                }
            }
        }
        samples.sort();
        eprintln!("wheel n={} P95={:?}", samples.len(), samples[45]);
        let heights = || [&main, &side].map(|list| list.bounds_for_item(59).unwrap().size.height);
        let original = heights();
        for font in [18, 15] {
            host.update(view, |d, cx| {
                d.state.font = font;
                d.update_font(cx);
            });
            view.update(|w, cx| w.draw(cx).clear(cx));
            for (before, after) in original.into_iter().zip(heights()) {
                if font == 18 {
                    assert!(after > before, "{before:?} -> {after:?}");
                } else {
                    assert_eq!(after, before);
                }
            }
        }
        view.simulate_event(ScrollEvent {
            position: side.viewport_bounds().center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(36.))),
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!((behind(&side) - 36.).abs() < 2.);
        host.update(view, |d, cx| {
            d.open_child("nested".into(), cx);
            let child = d.right.groups[&d.right_key().unwrap()].items[1].1.clone();
            child.update(cx, |d, cx| d.fixture_chat(cx));
        });
        samples.clear();
        for id in ["child", "nested"].into_iter().cycle().take(20) {
            let start = std::time::Instant::now();
            host.update(view, |d, cx| d.open_child(id.into(), cx));
            view.update(|w, cx| w.draw(cx).clear(cx));
            samples.push(start.elapsed());
            host.update(view, |d, cx| {
                for (key, reader) in &d.right.groups[&d.right_key().unwrap()].items {
                    assert_eq!(reader.read(cx).present(), key == id);
                    if key == id {
                        reader.read(cx).check_fixture(id);
                    }
                }
            });
            assert!(behind(&main).abs() < 2.);
            if id == "child" {
                assert!((behind(&side) - 36.).abs() < 2., "{}", behind(&side));
            }
        }
        samples.sort();
        eprintln!("switch n={} P95={:?}", samples.len(), samples[18]);
        use gpui::MouseButton::Left;
        for _ in 0..3 {
            for (outside, expected) in [(true, "child"), (false, "nested"), (false, "child")] {
                let [start, target] = host.update(view, |d, _| {
                    let strip = &d.right.groups[&d.right_key().unwrap()].strip;
                    [0, 1].map(|i| {
                        let b = strip.bounds_for_item(i).unwrap();
                        point(b.left() + px(10.), b.center().y)
                    })
                });
                let end = if outside {
                    main.viewport_bounds().center()
                } else {
                    target
                };
                view.simulate_mouse_down(start, Left, Default::default());
                view.simulate_mouse_move(start + point(px(7.), px(0.)), Left, Default::default());
                view.update(|w, cx| w.draw(cx).clear(cx));
                view.simulate_mouse_move(end, Left, Default::default());
                view.simulate_mouse_up(end, Left, Default::default());
                view.update(|w, cx| w.draw(cx).clear(cx));
                host.update(view, |d, _| {
                    let tabs = &d.right.groups[&d.right_key().unwrap()];
                    assert_eq!(tabs.items[0].0, expected);
                    assert_eq!(tabs.selected.as_deref(), Some("nested"));
                });
            }
        }
        use multiline_input::IsolatedClipboard;
        for id in ["root", "nested", "root", "nested"] {
            let focus = host.update(view, |d, cx| {
                let reader = if id == "root" {
                    &d.reader
                } else {
                    &d.right.groups[&d.right_key().unwrap()].items[1].1
                };
                reader.read(cx).reading_focus().unwrap()
            });
            view.update(|w, cx| {
                cx.set_global(IsolatedClipboard(None));
                w.focus(&focus, cx);
                w.draw(cx).clear(cx);
            });
            view.simulate_keystrokes("ctrl-a ctrl-c");
            view.update(|_, cx| {
                let text = cx.global::<IsolatedClipboard>().0.as_deref().unwrap();
                assert_eq!(text.matches(" message ").count(), 60);
                assert_eq!(text.matches(&format!("{id} message ")).count(), 60);
            });
        }
        view.simulate_keystrokes("ctrl-f");
        host.update(view, |d, cx| {
            let child = d.right.visible.as_ref().unwrap().upgrade().unwrap();
            assert!(child.read(cx).reading_overlay());
            assert!(!d.reader.read(cx).reading_overlay());
        });
        view.simulate_keystrokes("ctrl-r");
        host.update(view, |d, cx| {
            assert!(d.right.groups[&d.right_key().unwrap()].open);
            assert!(d.reader_overlay(cx));
        });
        view.simulate_keystrokes("escape");
        host.update(view, |d, cx| assert!(!d.reader_overlay(cx)));
        let focus = host.update(view, |d, cx| d.reader.read(cx).reading_focus().unwrap());
        view.update(|w, cx| {
            w.focus(&focus, cx);
            w.draw(cx).clear(cx);
        });
        view.simulate_keystrokes("ctrl-r");
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.simulate_event(ScrollEvent {
            position: main.viewport_bounds().center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(36.))),
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        view.update(|w, cx| w.draw(cx).clear(cx));
        let gap = behind(&main);
        assert!(gap > px(30.).into());
        use tedr_protocol::SessionStatus::{Error, Finished, Working};
        for _ in 0..3 {
            for status in [Working, Error, Finished] {
                host.update(view, |d, cx| {
                    d.state.data.sessions[1].status = status;
                    d.sync_children();
                    d.sync_right(cx);
                    assert!(d.right.visible.is_none());
                    assert!(!d.right.groups[&d.right_key().unwrap()].open);
                    assert_eq!(d.task_badge(cx).is_some(), status != Finished);
                    cx.notify();
                });
                view.update(|w, cx| {
                    w.draw(cx).clear(cx);
                    assert!(focus.is_focused(w));
                    assert!((behind(&main) - gap).abs() <= 2.);
                });
            }
        }
    }
    #[test]
    fn headless_width_round_trip_keeps_preference_when_constrained() {
        let mut app = TestAppContext::single();
        app.update(gpui_component::init);
        let (host, view) = app.add_window_view(|_, cx| {
            let mut state = State::new(Snapshot::default(), Link::Demo);
            state.current = Some(session("root", None));
            state.data.sessions = vec![session("root", None), session("child", Some("root"))];
            let mut d = Desk::workspace(state, palette(), cx);
            d.nav.collapsed = true;
            d.nav.home = false;
            d.index_children();
            assert_eq!(d.settings.options.right_width, None);
            d.settings.options.right_width = Some(614.);
            assert!(d.right.groups.is_empty());
            d.open_child("child".into(), cx);
            d
        });
        let reader = host.update(view, |d, _| {
            d.right.visible.as_ref().unwrap().upgrade().unwrap()
        });
        // Panel width includes the resize handle and its border.
        view.simulate_resize(gpui::size(
            gpui::px(614. + (614. - 5. - 1.)),
            gpui::px(788.),
        ));
        let main = host.update(view, |d, cx| {
            d.sync_chat(cx);
            d.reader.clone()
        });
        let [left, right] =
            [&main, &reader].map(|r| r.update(view, |v, cx| v.fixture_text("same", cx)));
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(
            (left.viewport_bounds().size.width - right.viewport_bounds().size.width).abs()
                <= gpui::px(2.),
            "{:?} {:?}",
            left.viewport_bounds(),
            right.viewport_bounds()
        );
        for i in 56..60 {
            assert_eq!(
                left.bounds_for_item(i).unwrap().size.height,
                right.bounds_for_item(i).unwrap().size.height
            );
        }
        let copied = main.update(view, |v, _| v.fixture_copy());
        assert_eq!(copied.matches("same message").count(), 60);
        assert_eq!(copied, reader.update(view, |v, _| v.fixture_copy()));
        reader.update(view, |v, cx| {
            v.fixture_chat(cx);
            v.fixture_png(true, cx);
        });
        for (width, expected) in [(1200., 614.), (700., 360.), (640., 300.), (1200., 614.)] {
            view.simulate_resize(gpui::size(gpui::px(width), gpui::px(600.)));
            view.run_until_parked();
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                assert_eq!(reader.read(cx).decoded_bytes(), (4, 0));
                let d = host.read(cx);
                assert_eq!(d.right_width(w), expected);
                assert_eq!(d.settings.options.right_width, Some(614.));
            });
        }
        for _ in 0..3 {
            view.update(|w, cx| {
                w.focus(&main.read(cx).reading_focus().unwrap(), cx);
                reader.update(cx, |v, cx| v.open_fixture_thumbnail(w, cx));
                w.draw(cx).clear(cx);
                assert!(reader.read(cx).reading_focus().unwrap().is_focused(w));
            });
            view.simulate_keystrokes("ctrl-r");
            view.update(|_, cx| {
                assert!(host.read(cx).right_open());
                assert!(reader.read(cx).preview_open());
            });
            view.simulate_keystrokes("escape");
            view.update(|w, cx| {
                assert!(!reader.read(cx).preview_open());
                assert!(main.read(cx).reading_focus().unwrap().is_focused(w));
            });
        }
    }
    #[test]
    fn headless_root_switch_restores_tabs_and_prunes_invalid_links() {
        let mut app = TestAppContext::single();
        let host = app.new(|cx| {
            let mut state = State::new(Snapshot::default(), Link::Demo);
            state.data.sessions = vec![
                session("root", None),
                session("a", Some("root")),
                session("b", Some("root")),
                session("other", None),
                session("c", Some("other")),
            ];
            let mut d = Desk::workspace(state, palette(), cx);
            d.nav.home = false;
            d
        });
        host.update(&mut app, |d, cx| {
            let switch = |d: &mut Desk, id: &str, cx: &mut gpui::Context<Desk>| {
                d.state.current = Some(session(id, None));
                d.index_children();
                d.sync_chat(cx);
                d.sync_right(cx);
            };
            switch(d, "root", cx);
            assert!(d.right.visible.is_none());
            for id in ["a", "b"] {
                d.open_child(id.into(), cx);
                d.right
                    .visible
                    .as_ref()
                    .unwrap()
                    .upgrade()
                    .unwrap()
                    .update(cx, |v, cx| v.fixture_chat(cx));
            }
            let first = d.right_key().unwrap();
            for _ in 0..3 {
                switch(d, "other", cx);
                d.open_child("c".into(), cx);
                d.open_child("a".into(), cx);
                assert_eq!(d.right.groups[&d.right_key().unwrap()].items.len(), 1);
                assert!(
                    d.right.groups[&first]
                        .items
                        .iter()
                        .all(|(_, v)| !v.read(cx).present())
                );
                d.state.data.sessions.reverse();
                switch(d, "root", cx);
                assert_eq!(d.right.groups[&first].selected.as_deref(), Some("b"));
                d.right
                    .visible
                    .as_ref()
                    .unwrap()
                    .upgrade()
                    .unwrap()
                    .read(cx)
                    .check_fixture("b");
            }
            d.state.data.sessions.retain(|s| s.id != "b");
            switch(d, "root", cx);
            assert_eq!(d.right.groups[&first].selected.as_deref(), Some("a"));
            d.right
                .visible
                .as_ref()
                .unwrap()
                .upgrade()
                .unwrap()
                .read(cx)
                .check_fixture("a");
            d.state.data.sessions.retain(|s| s.id != "a");
            switch(d, "root", cx);
            assert!(!d.right.groups[&first].open);
            assert!(d.right.visible.is_none());
        });
    }
    #[test]
    fn headless_nested_task_survives_parent_pause() {
        let mut app = TestAppContext::single();
        let host = app.new(|cx| {
            let mut state = State::new(Snapshot::default(), Link::Demo);
            state.current = Some(session("root", None));
            state.data.sessions = vec![
                session("root", None),
                session("parent", Some("root")),
                session("local:codex:a", Some("parent")),
            ];
            let mut d = Desk::workspace(state, palette(), cx);
            d.nav.home = false;
            d.index_children();
            d.sync_chat(cx);
            d.open_child("parent".into(), cx);
            d
        });
        host.update(&mut app, |d, cx| {
            let parent = d.right.visible.as_ref().unwrap().upgrade().unwrap();
            parent.update(cx, |v, cx| v.fixture_task("waiting", cx));
            for id in ["parent", "local:codex:a", "parent", "local:codex:a"] {
                d.open_child(id.into(), cx);
                assert_eq!(parent.read(cx).present(), id == "parent");
                assert_eq!(d.task_state(&d.state.data.sessions[2], cx).1, "等待中");
                assert!(d.task_badge(cx).is_some());
            }
            d.state.data.sessions[2].status = tedr_protocol::SessionStatus::Finished;
            assert!(d.task_badge(cx).is_none());
        });
    }
    #[test]
    fn headless_task_badge_and_picker_use_parent_execution() {
        let mut app = TestAppContext::single();
        let host = app.new(|cx| {
            let mut state = State::new(Snapshot::default(), Link::Demo);
            state.current = Some(session("root", None));
            state.data.sessions = vec![
                session("root", None),
                session("local:codex:a", Some("root")),
            ];
            let mut d = Desk::workspace(state, palette(), cx);
            d.nav.home = false;
            d.index_children();
            d.sync_chat(cx);
            d
        });
        host.update(&mut app, |d, cx| {
            for (status, label, badge) in [
                ("running", "运行中", true),
                ("waiting", "等待中", true),
                ("failed", "失败", true),
                ("interrupted", "已中断", true),
                ("completed", "已结束", false),
            ] {
                d.reader.update(cx, |v, cx| v.fixture_task(status, cx));
                assert_eq!(d.task_state(&d.state.data.sessions[1], cx).1, label);
                assert_eq!(d.task_badge(cx).is_some(), badge);
                assert_eq!(
                    d.task_state(&session("local:codex:a", Some("other")), cx).1,
                    ""
                );
            }
        });
    }
    #[test]
    fn headless_shared_parse_survives_closed_initiator() {
        let mut app = TestAppContext::single();
        let host = app.new(|cx| {
            let mut state = State::new(Snapshot::default(), Link::Demo);
            state.current = Some(session("root", None));
            state.data.sessions = vec![session("root", None), session("child", Some("root"))];
            let mut d = Desk::workspace(state, palette(), cx);
            d.nav.home = false;
            d.index_children();
            d.sync_chat(cx);
            d.open_child("child".into(), cx);
            d
        });
        let text = format!("# Title\n\n{}", "long markdown ".repeat(700));
        let (docs, weak) = host.update(&mut app, |d, cx| {
            let key = d.right_key().unwrap();
            let side = d.right.groups[&key].items[0].1.clone();
            for reader in [&side, &d.reader] {
                reader.update(cx, |v, cx| v.fixture_markdown(&text, cx));
            }
            let docs = d.reader.read(cx).rich.docs.clone();
            assert_eq!(docs.borrow().outstanding(), (1, 2));
            d.right.groups.get_mut(&key).unwrap().close("child");
            (docs, side.downgrade())
        });
        assert!(weak.upgrade().is_none());
        app.run_until_parked();
        assert_eq!(docs.borrow().outstanding(), (0, 0));
        assert!(docs.borrow().get(&text.into(), false).is_some());
        let copy = host.update(&mut app, |d, cx| {
            d.reader.update(cx, |v, _| v.fixture_copy())
        });
        assert!(copy.starts_with("Title"));
        assert_eq!(copy.matches("long markdown").count(), 700);
    }
    #[test]
    fn headless_read_only_watch_resumes_once_after_disconnect() {
        let mut app = TestAppContext::single();
        let host = app.new(|cx| {
            let mut state = State::new(Snapshot::default(), Link::Live);
            state.current = Some(session("root", None));
            state.data.machines.push(tedr_protocol::Machine {
                id: "local".into(),
                name: "mock".into(),
                online: true,
                providers: vec![],
                detail: None,
            });
            for id in ["a", "b"] {
                let mut s = session(id, Some("root"));
                s.capabilities.push("timeline".into());
                state.data.sessions.push(s);
            }
            let mut d = Desk::workspace(state, palette(), cx);
            d.nav.home = false;
            d.sync_children();
            d.open_child("a".into(), cx);
            d
        });
        host.update(&mut app, |d, cx| {
            let a = d.right.visible.as_ref().unwrap().upgrade().unwrap();
            let mut sub = a.read(cx).active_subscription().unwrap();
            for _ in 0..3 {
                d.sync_right(cx);
                assert_eq!(a.read(cx).active_subscription(), Some(sub));
                d.state.link = Link::Offline;
                d.sync_right(cx);
                assert_eq!(a.read(cx).active_subscription(), None);
                d.state.link = Link::Live;
                d.sync_right(cx);
                let next = a.read(cx).active_subscription().unwrap();
                assert_ne!(next, sub);
                sub = next;
            }
            d.open_child("b".into(), cx);
            assert_eq!(a.read(cx).active_subscription(), None);
            let b = d.right.visible.as_ref().unwrap().upgrade().unwrap();
            assert_ne!(b.read(cx).active_subscription().unwrap(), sub);
            d.open_settings(0, cx);
            assert_eq!(b.read(cx).active_subscription(), None);
        });
        app.run_until_parked();
    }
    #[test]
    fn headless_parallel_delegation_fold_and_revisit() {
        use gpui::{
            MouseButton::Left, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point, px,
        };
        use multiline_input::IsolatedClipboard;
        use tedr_protocol::SessionStatus::{Error, Finished, Working};
        const A: &str = "local:codex:a";
        const B: &str = "local:codex:b";
        for _ in 0..3 {
            let mut app = TestAppContext::single();
            app.update(gpui_component::init);
            let (host, view) = app.add_window_view(|_, cx| {
                let mut state = State::new(Snapshot::default(), Link::Demo);
                state.current = Some(session("root", None));
                state.data.sessions = vec![
                    session("root", None),
                    session(A, Some("root")),
                    session(B, Some("root")),
                    session("nested", Some(A)),
                ];
                let mut d = Desk::workspace(state, palette(), cx);
                d.nav.home = false;
                d.nav.collapsed = true;
                d.sync_children();
                d.sync_chat(cx);
                d
            });
            view.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(788.)));
            let main = host.update(view, |d, _| d.reader.clone());
            let list = main.update(view, |v, cx| {
                let list = v.fixture_chat(cx);
                v.fixture_delegate(false, cx);
                list
            });
            view.update(|w, cx| w.draw(cx).clear(cx));
            view.simulate_event(ScrollEvent {
                position: list.viewport_bounds().center(),
                delta: ScrollDelta::Pixels(point(px(0.), px(36.))),
                modifiers: Default::default(),
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::Pointer,
            });
            view.update(|w, cx| w.draw(cx).clear(cx));
            assert!((chat_list::glide::behind(&list) - 36.).abs() <= 2.);
            host.update(view, |d, cx| {
                assert!(d.right.groups.is_empty());
                for s in &d.state.data.sessions[1..3] {
                    assert_eq!(d.task_state(s, cx).0, Working);
                }
            });
            main.update(view, |v, cx| v.fixture_open(A, cx));
            let a = host.update(view, |d, _| {
                d.right.visible.as_ref().unwrap().upgrade().unwrap()
            });
            a.update(view, |v, cx| {
                v.fixture_chat(cx);
                v.fixture_open("nested", cx);
            });
            let nested = host.update(view, |d, _| {
                d.right.visible.as_ref().unwrap().upgrade().unwrap()
            });
            nested.update(view, |v, cx| v.fixture_chat(cx));
            view.update(|w, cx| w.draw(cx).clear(cx));
            let [start, end] = host.update(view, |d, _| {
                let strip = &d.right.groups[&d.right_key().unwrap()].strip;
                [0, 1].map(|i| {
                    let b = strip.bounds_for_item(i).unwrap();
                    point(b.left() + px(10.), b.center().y)
                })
            });
            view.simulate_mouse_down(start, Left, Default::default());
            view.simulate_mouse_move(start + point(px(7.), px(0.)), Left, Default::default());
            view.update(|w, cx| w.draw(cx).clear(cx));
            view.simulate_mouse_move(end, Left, Default::default());
            view.simulate_mouse_up(end, Left, Default::default());
            view.update(|w, cx| {
                cx.set_global(IsolatedClipboard(None));
                w.focus(&nested.read(cx).reading_focus().unwrap(), cx);
                w.draw(cx).clear(cx);
            });
            view.simulate_keystrokes("ctrl-f");
            host.update(view, |_, cx| assert!(nested.read(cx).reading_overlay()));
            view.simulate_keystrokes("escape ctrl-a ctrl-c");
            view.update(|_, cx| {
                assert_eq!(
                    cx.global::<IsolatedClipboard>()
                        .0
                        .as_deref()
                        .unwrap()
                        .matches("nested message ")
                        .count(),
                    60
                )
            });
            host.update(view, |d, cx| {
                assert_eq!(d.state.current.as_ref().unwrap().id, "root");
                assert_eq!(d.right.groups[&d.right_key().unwrap()].items[0].0, "nested");
                assert!(d.path_bar("nested", cx).is_some());
                d.open_child(A.into(), cx);
                a.read(cx).check_fixture(A);
            });
            main.update(view, |v, cx| v.fixture_delegate(true, cx));
            view.update(|w, cx| w.draw(cx).clear(cx));
            host.update(view, |d, cx| {
                assert_eq!(d.task_state(&d.state.data.sessions[1], cx).0, Finished);
                assert_eq!(d.task_state(&d.state.data.sessions[2], cx).0, Error);
                assert!(d.task_badge(cx).is_some());
                assert_eq!(d.right.visible.as_ref().unwrap().upgrade().unwrap(), a);
                d.open_child(B.into(), cx);
                let k = d.right_key().unwrap();
                let tabs = d.right.groups.get_mut(&k).unwrap();
                assert_eq!(tabs.selected.as_deref(), Some(B));
                tabs.close(B);
                d.sync_right(cx);
                assert_eq!(d.right.groups[&k].selected.as_deref(), Some(A));
                a.read(cx).check_fixture(A);
            });
            host.update(view, |d, cx| {
                d.open_settings(0, cx);
                assert!(d.right.visible.is_none());
                assert!(!a.read(cx).present());
            });
            view.update(|w, cx| {
                host.update(cx, |d, cx| {
                    d.back_settings(w, cx);
                    a.read(cx).check_fixture(A);
                })
            });
            view.update(|w, cx| host.update(cx, |d, cx| d.return_to_main(w, cx)));
            view.update(|w, cx| assert!(main.read(cx).reading_focus().unwrap().is_focused(w)));
            host.update(view, |d, cx| {
                for root in ["other", "root"] {
                    d.state.current = Some(session(root, None));
                    d.sync_children();
                    d.sync_chat(cx);
                    d.sync_right(cx);
                    assert!(d.right.visible.is_none());
                }
            });
            view.update(|w, cx| host.update(cx, |d, cx| d.toggle_right(w, cx)));
            host.update(view, |d, cx| {
                assert_eq!(d.right.visible.as_ref().unwrap().upgrade().unwrap(), a);
                a.read(cx).check_fixture(A);
            });
        }
    }
    #[test]
    fn task_labels_prefer_native_names_and_hide_identifiers() {
        let mut s = session("local:codex:a", Some("root"));
        s.title = "a9346ae1-88da-481e-ab6b-381081d1593c".into();
        assert_eq!(super::name(&s), "子任务");
        s.title = "检查历史\n完整指令".into();
        assert_eq!(super::name(&s), "检查历史");
        s.relation.as_mut().unwrap().label = Some("审查员".into());
        assert_eq!(super::name(&s), "审查员");
        s.relation.as_mut().unwrap().label = Some("长".repeat(120));
        assert_eq!(super::name(&s), format!("{}…", "长".repeat(60)));
        s.title = s.id.clone();
        let r = s.relation.as_mut().unwrap();
        r.label = None;
        r.side_chat = true;
        assert_eq!(super::name(&s), "旁聊");
    }
    #[test]
    fn headless_png_decode_preview_and_reopen_are_instance_scoped() {
        let mut app = TestAppContext::single();
        let host = app.new(|cx| {
            let mut state = State::new(Snapshot::default(), Link::Demo);
            state.current = Some(session("root", None));
            state.data.sessions = ["a", "b"].map(|s| session(s, Some("root"))).into();
            let mut d = Desk::workspace(state, palette(), cx);
            d.nav.home = false;
            d.sync_children();
            d.open_child("a".into(), cx);
            d
        });
        let reader = host.update(&mut app, |d, cx| {
            let reader = d.right.visible.as_ref().unwrap().upgrade().unwrap();
            reader.update(cx, |v, cx| {
                v.fixture_chat(cx);
                v.fixture_png(true, cx);
            });
            d.open_child("b".into(), cx);
            d.open_child("a".into(), cx);
            reader.update(cx, |v, cx| v.fixture_png(false, cx));
            reader
        });
        app.run_until_parked();
        reader.update(&mut app, |v, cx| {
            assert_eq!(v.decoded_bytes(), (0, 0));
            v.fixture_png(true, cx);
        });
        app.run_until_parked();
        reader.update(&mut app, |v, cx| {
            assert_eq!(v.decoded_bytes(), (4, 0));
            v.fixture_preview(cx);
        });
        app.run_until_parked();
        host.update(&mut app, |d, cx| {
            assert_eq!(reader.read(cx).decoded_bytes(), (4, 4));
            d.open_child("b".into(), cx);
            d.open_child("a".into(), cx);
            assert_eq!(reader.read(cx).decoded_bytes(), (4, 0));
            assert!(!reader.read(cx).preview_open());
            let k = d.right_key().unwrap();
            d.right.groups.get_mut(&k).unwrap().close("a");
            d.sync_right(cx);
        });
        let weak = reader.downgrade();
        app.update(|_| drop(reader));
        app.run_until_parked();
        assert!(weak.upgrade().is_none());
        host.update(&mut app, |d, cx| {
            assert_eq!(d.reader.read(cx).cached_views().0, 0)
        });
    }
    #[test]
    fn headless_attachment_budget_evicts_before_count_limit() {
        let mut app = TestAppContext::single();
        let host = app.new(|cx| {
            let mut state = State::new(Snapshot::default(), Link::Demo);
            state.current = Some(session("root", None));
            state.data.sessions = ["a", "b", "c", "d"]
                .map(|s| session(s, Some("root")))
                .into();
            let mut d = Desk::workspace(state, palette(), cx);
            d.nav.home = false;
            d.sync_children();
            d
        });
        let weak = host.update(&mut app, |d, cx| {
            for id in ["a", "b", "c"] {
                d.open_child(id.into(), cx);
                d.right
                    .visible
                    .as_ref()
                    .unwrap()
                    .upgrade()
                    .unwrap()
                    .update(cx, |v, cx| v.fixture_attachment(cx));
            }
            d.open_child("d".into(), cx);
            let (count, hot) = d.reader.read(cx).cached_views();
            assert_eq!(count, 3);
            assert_eq!(hot, ["b", "c"]);
            let key = d.right_key().unwrap();
            let tabs = d.right.groups.remove(&key).unwrap();
            tabs.items
                .iter()
                .map(|(_, v)| v.downgrade())
                .collect::<Vec<_>>()
        });
        assert!(weak.iter().all(|w| w.upgrade().is_none()));
        host.update(&mut app, |d, cx| {
            assert_eq!(d.reader.read(cx).cached_views().0, 0)
        });
    }
    #[test]
    fn headless_tabs_share_bounded_history() {
        let mut app = TestAppContext::single();
        let host = app.new(|cx| {
            let mut state = State::new(Snapshot::default(), Link::Demo);
            state.current = Some(session("root", None));
            state.data.sessions = (0..35)
                .map(|i| session(&i.to_string(), Some("root")))
                .collect();
            let mut d = Desk::workspace(state, palette(), cx);
            d.nav.home = false;
            d.index_children();
            d
        });
        host.update(&mut app, |d, cx| {
            let key = d.right_key().unwrap();
            for i in 0..35 {
                d.open_child(i.to_string(), cx);
                let reader = &d.right.groups[&key].items[i].1;
                assert!(std::rc::Rc::ptr_eq(
                    &reader.read(cx).rich.docs,
                    &d.reader.read(cx).rich.docs
                ));
                let list = reader.update(cx, |v, cx| v.fixture_chat(cx));
                if i == 5 {
                    reader.update(cx, |v, _| v.fixture_reveal("15"));
                    list.scroll_to(gpui::ListOffset {
                        item_ix: 15,
                        offset_in_item: gpui::px(7.),
                    });
                }
            }
            let (count, hot) = d.reader.read(cx).cached_views();
            assert_eq!(count, 32);
            assert_eq!(hot, ["28", "29", "30", "31", "32", "33"]);
            d.open_child("5".into(), cx);
            let cold = &d.right.groups[&key].items[5].1;
            let restored = cold
                .update(cx, |v, cx| v.fixture_chat(cx))
                .logical_scroll_top();
            assert_eq!(restored.item_ix, 15);
            assert_eq!(restored.offset_in_item, gpui::px(7.));
            cold.read(cx).check_fixture("5");
            d.open_child("33".into(), cx);
            d.right.groups[&key].items[33]
                .1
                .read(cx)
                .check_fixture("33");
            d.open_child("0".into(), cx);
            assert!(!d.right.groups[&key].items[0].1.read(cx).present());
        });
    }
    #[test]
    fn headless_reorder_preserves_recent_visit_and_skips_stale_tabs() {
        let mut app = TestAppContext::single();
        let host = app
            .new(|cx| Desk::workspace(State::new(Snapshot::default(), Link::Demo), palette(), cx));
        host.update(&mut app, |d, _| {
            let mut tabs = super::Tabs::default();
            for id in ["a", "b", "c"] {
                tabs.items.push((id.into(), d.reader.clone()));
                tabs.select(id.into());
            }
            tabs.select("a".into());
            tabs.reorder("c", "b");
            assert_eq!(
                tabs.items.iter().map(|v| v.0.as_str()).collect::<Vec<_>>(),
                ["a", "c", "b"]
            );
            assert_eq!(tabs.selected.as_deref(), Some("a"));
            tabs.close("a");
            assert_eq!(tabs.selected.as_deref(), Some("c"));
            tabs.close("b");
            assert_eq!(tabs.selected.as_deref(), Some("c"));
            tabs.close("c");
            assert!(!tabs.open && tabs.history.is_empty());
        });
    }
    #[test]
    fn headless_tabs_reuse_readers_and_drop_closed_views() {
        let mut app = TestAppContext::single();
        let p = palette();
        let host = app.new(|cx| {
            let mut state = State::new(Snapshot::default(), Link::Demo);
            state.current = Some(session("root", None));
            state.data.sessions = vec![
                session("root", None),
                session("child", Some("root")),
                session("nested", Some("child")),
            ];
            let mut d = Desk::workspace(state, p, cx);
            d.nav.home = false;
            d.index_children();
            d
        });
        for _ in 0..3 {
            let weak = host.update(&mut app, |d, cx| {
                let key = d.right_key().unwrap();
                d.open_child("child".into(), cx);
                let view = d.right.groups[&key].items[0].1.clone();
                assert_ne!(d.reader, view);
                assert!(!view.read(cx).can_resend());
                d.open_child("nested".into(), cx);
                d.open_child("child".into(), cx);
                let g = d.right.groups.get_mut(&key).unwrap();
                assert_eq!(g.items.len(), 2);
                assert_eq!(g.items[0].1, view);
                g.close("child");
                assert_eq!(g.selected.as_deref(), Some("nested"));
                g.close("nested");
                assert!(!g.open);
                assert_eq!(d.state.current.as_ref().unwrap().id, "root");
                view.downgrade()
            });
            assert!(weak.upgrade().is_none());
        }
    }
}
