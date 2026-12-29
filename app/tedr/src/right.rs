//! Zeron b0e62255 shell.rs: right surfaces, spawn chips and resize drag.
use super::*;
use gpui::prelude::FluentBuilder;
use gpui_component::button::{Button, ButtonVariants};
use gpui_kit_assets::IconName;

type Key = (String, String);

#[derive(Default)]
pub(super) struct Pane {
    groups: HashMap<Key, Tabs>,
    width: Option<f32>,
    focus: Option<FocusHandle>,
}

#[derive(Default)]
struct Tabs {
    open: bool,
    picker: bool,
    selected: Option<String>,
    items: Vec<(String, Entity<Desk>)>,
}

impl Tabs {
    fn close(&mut self, id: &str) {
        self.items.retain(|(key, _)| key != id);
        if self.selected.as_deref() == Some(id) {
            self.selected = self.items.last().map(|(key, _)| key.clone());
        }
        self.open = !self.items.is_empty();
    }
}

pub(super) struct Resize;
impl Render for Resize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn related<'a>(root: &Session, all: &'a [Session]) -> Vec<(&'a Session, bool)> {
    let index: HashMap<_, _> = all
        .iter()
        .filter(|s| s.machine_id == root.machine_id && s.agent == root.agent)
        .map(|s| (s.id.as_str(), s))
        .collect();
    let mut rows = Vec::new();
    for s in index.values().copied().filter(|s| s.relation.is_some()) {
        let mut at = s;
        let mut seen = std::collections::HashSet::new();
        while let Some(link) = &at.relation {
            let Some(parent) = link
                .parent
                .as_deref()
                .and_then(|id| index.get(id))
                .filter(|_| seen.insert(at.id.as_str()))
            else {
                rows.push((s, true));
                break;
            };
            if parent.id == root.id {
                rows.push((s, false));
                break;
            }
            at = parent;
        }
    }
    rows.sort_by_key(|(s, orphan)| (*orphan, std::cmp::Reverse(s.updated_at), &s.id));
    rows
}

impl Desk {
    fn right_key(&self) -> Option<Key> {
        let s = self.state.current.as_ref()?;
        (!self.is_home()).then(|| (s.machine_id.clone(), s.id.clone()))
    }
    pub(super) fn right_focused(&self, w: &Window, cx: &App) -> bool {
        self.right
            .focus
            .as_ref()
            .is_some_and(|f| f.contains_focused(w, cx))
    }
    pub(super) fn hide_left(&self, w: &Window) -> bool {
        self.right_key()
            .and_then(|k| self.right.groups.get(&k))
            .is_some_and(|g| g.open)
            && f32::from(w.viewport_size().width) < ui::SIDEBAR + 700.
    }
    pub(super) fn right_width(&self, w: &Window) -> f32 {
        if !self
            .right_key()
            .and_then(|k| self.right.groups.get(&k))
            .is_some_and(|g| g.open)
        {
            return 0.;
        }
        let available = f32::from(w.viewport_size().width)
            - if self.nav.collapsed || self.hide_left(w) {
                0.
            } else {
                ui::SIDEBAR
            };
        self.right
            .width
            .unwrap_or(520.)
            .max(360.)
            .min((available - 340.).max(0.))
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
        if let Some(host) = self.host.clone() {
            cx.defer(move |cx| {
                let _ = host.update(cx, |desk, cx| desk.open_child(id, cx));
            });
            return;
        }
        let Some(key) = self.right_key() else { return };
        let Some((s, _)) = related(
            self.state.current.as_ref().unwrap(),
            &self.state.data.sessions,
        )
        .into_iter()
        .find(|(s, _)| s.id == id) else {
            return;
        };
        let group = self.right.groups.entry(key).or_default();
        if !group.items.iter().any(|(k, _)| k == &id) {
            let host = cx.weak_entity();
            let view = cx.new(|cx| {
                let mut state = State::new(Snapshot::default(), self.state.link);
                state.current = Some(s.clone());
                state.machine = Some(s.machine_id.clone());
                let mut reader = Desk::reader(state, self.p, cx);
                reader.host = Some(host);
                reader
            });
            group.items.push((id.clone(), view));
        }
        group.selected = Some(id);
        group.picker = false;
        group.open = true;
        self.sync_right(cx);
        cx.notify();
    }
    pub(super) fn sync_right(&mut self, cx: &mut Context<Self>) {
        let current = self.right_key();
        for (key, g) in &mut self.right.groups {
            let visible_group =
                current.as_ref() == Some(key) && g.open && !g.picker && !self.settings.open;
            let rows = if visible_group && !g.items.is_empty() {
                self.state
                    .current
                    .as_ref()
                    .map(|root| related(root, &self.state.data.sessions))
            } else {
                None
            };
            if let Some(rows) = &rows {
                g.items
                    .retain(|(id, _)| rows.iter().any(|(s, _)| s.id == *id));
                if !g
                    .items
                    .iter()
                    .any(|(id, _)| Some(id) == g.selected.as_ref())
                {
                    g.selected = g.items.last().map(|(id, _)| id.clone());
                }
            }
            for (id, view) in &g.items {
                view.update(cx, |d, cx| {
                    let Some((row, _)) = rows
                        .as_ref()
                        .filter(|_| g.selected.as_ref() == Some(id))
                        .and_then(|rows| rows.iter().find(|(s, _)| s.id == *id))
                    else {
                        d.pause_reader(cx);
                        return;
                    };
                    d.state.current = Some((*row).clone());
                    d.state.link = self.state.link;
                    d.state.font = self.state.font;
                    d.state.data.machines.clone_from(&self.state.data.machines);
                    d.sync_chat(cx);
                    cx.notify();
                });
            }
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
            .flex()
            .items_center()
            .flex_1()
            .min_w_0()
            .overflow_x_scroll();
        let mut active = None;
        for (id, view) in &g.items {
            let Some(s) = view.read(cx).state.current.as_ref() else {
                continue;
            };
            let selected = g.selected.as_ref() == Some(id);
            if selected {
                active = Some(view.clone());
            }
            let target = id.clone();
            let close = id.clone();
            let owner = key.clone();
            strip = strip.child(
                div()
                    .id(SharedString::from(format!("tab-{id}")))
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
                    .child(div().min_w_0().truncate().child(if s.title.is_empty() {
                        s.id.clone()
                    } else {
                        s.title.clone()
                    }))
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
            panel = panel.child(div().flex_1().min_h_0().overflow_hidden().child(view));
        } else {
            let rows = related(self.state.current.as_ref()?, &self.state.data.sessions);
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
            for (s, orphan) in rows {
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
                        .child(div().flex_1().truncate().child(if s.title.is_empty() {
                            s.id.clone()
                        } else {
                            s.title.clone()
                        }))
                        .children(
                            match s.status {
                                tedr_protocol::SessionStatus::Working => {
                                    Some((self.p.accent, "运行中"))
                                }
                                tedr_protocol::SessionStatus::Error => {
                                    Some((self.p.warning, "失败"))
                                }
                                tedr_protocol::SessionStatus::Blocked => {
                                    Some((self.p.warning, "等待中"))
                                }
                                tedr_protocol::SessionStatus::Finished => {
                                    Some((self.p.muted, "已结束"))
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
        self.right.width = Some(f32::from(w.viewport_size().width - e.event.position.x));
        self.right.width = Some(self.right_width(w));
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
                .map(|(s, o)| (s.id.as_str(), *o))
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
    fn headless_dual_chat_independent_wheels() {
        use chat_list::glide::behind;
        use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point, px, size};
        let mut app = TestAppContext::single();
        app.update(gpui_component::init);
        let (host, view) = app.add_window_view(|_, cx| {
            let mut state = State::new(Snapshot::default(), Link::Demo);
            state.current = Some(session("root", None));
            state.data.sessions = vec![session("root", None), session("child", Some("root"))];
            let mut d = Desk::reader(state, palette(), cx);
            d.nav.collapsed = true;
            d.nav.home = false;
            d.open_child("child".into(), cx);
            d
        });
        let (main, side) = host.update(view, |d, cx| {
            let child = d.right.groups[&d.right_key().unwrap()].items[0].1.clone();
            (
                d.fixture_chat(cx),
                child.update(cx, |d, cx| d.fixture_chat(cx)),
            )
        });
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
                }
            }
        }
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
            let mut d = Desk::reader(state, p, cx);
            d.nav.home = false;
            d
        });
        for _ in 0..3 {
            let weak = host.update(&mut app, |d, cx| {
                let key = d.right_key().unwrap();
                d.open_child("child".into(), cx);
                let view = d.right.groups[&key].items[0].1.clone();
                assert!(view.read(cx).input.is_none());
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
