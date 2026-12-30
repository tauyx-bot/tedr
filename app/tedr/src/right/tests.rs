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
        b.external_turn = Some(tedr_protocol::ExternalTurn {
            id: "native".into(),
            status: TurnStatus::Running,
        });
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
            left.size.width > px(0.) && left.right() <= right.left() && right.size.width > px(300.),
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
fn headless_orphan_parse_releases_payload() {
    orphan_parse(format!("# orphan\n{}", "content ".repeat(1500)));
    orphan_parse("# orphan\n\n$$x^2$$".into());
}
fn orphan_parse(text: String) {
    let mut app = TestAppContext::single();
    let host = app.new(|cx| {
        let mut state = State::new(Snapshot::default(), Link::Demo);
        state.current = Some(session("root", None));
        state.data.sessions = vec![session("root", None), session("child", Some("root"))];
        let mut desk = Desk::workspace(state, palette(), cx);
        desk.nav.home = false;
        desk.index_children();
        desk.sync_chat(cx);
        desk.open_child("child".into(), cx);
        desk
    });
    let (docs, weak) = host.update(&mut app, |d, cx| {
        let key = d.right_key().unwrap();
        let side = d.right.groups[&key].items[0].1.clone();
        side.update(cx, |v, cx| v.fixture_markdown(&text, cx));
        let docs = d.reader.read(cx).rich.docs.clone();
        assert_eq!(docs.borrow().outstanding(), (1, 1));
        d.right.groups.get_mut(&key).unwrap().close("child");
        (docs, side.downgrade())
    });
    assert!(weak.upgrade().is_none());
    app.run_until_parked();
    assert_eq!(docs.borrow().outstanding(), (0, 0));
    assert!(docs.borrow().get(&text.into(), false).is_none());
}

#[test]
#[ignore = "in-memory reader lifecycle timing"]
fn baseline_lifecycle() {
    use std::time::Instant;
    let mut app = TestAppContext::single();
    app.update(gpui_component::init);
    let (host, view) = app.add_window_view(|_, cx| {
        let mut state = State::new(Snapshot::default(), Link::Demo);
        state.current = Some(session("root", None));
        let mut child = session("child", Some("root"));
        child.capabilities.push("timeline".into());
        state.data.sessions = vec![session("root", None), child];
        state.data.machines.push(tedr_protocol::Machine {
            id: "local".into(),
            name: "mock".into(),
            online: true,
            providers: vec![],
            detail: None,
        });
        let mut d = Desk::workspace(state, palette(), cx);
        d.nav.home = false;
        d.sync_children();
        d.sync_chat(cx);
        d.open_child("child".into(), cx);
        d
    });
    view.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(780.)));
    let list=host.update(view,|d,cx| {
        let key=d.right_key().unwrap();
        let tabs=d.right.groups.get_mut(&key).unwrap();
        let reader=tabs.items[0].1.clone();
        let start=Instant::now();
        for _ in 0..100 {tabs.select("child".into());}
        let select_us=start.elapsed().as_micros();
        let list=reader.update(cx,|v,cx|v.fixture_chat(cx));
        let mut pause=std::time::Duration::ZERO;
        let mut restore=pause;
        for _ in 0..100 {
            let start=Instant::now();
            reader.update(cx,|v,cx|v.remember_chat(cx));
            pause+=start.elapsed();
            let start=Instant::now();
            d.sync_right(cx);
            restore+=start.elapsed();
            assert!(reader.read(cx).chat.is_some());
        }
        d.state.link=Link::Live;
        let start=Instant::now();
        d.sync_right(cx);
        let subscribe_ns=start.elapsed().as_nanos();
        assert!(reader.read(cx).active_subscription().is_some());
        eprintln!("baseline lifecycle select_us={select_us} pause_us={} restore_us={} subscribe_ns={subscribe_ns} subscriptions=1",pause.as_micros(),restore.as_micros());
        list
    });
    let start = Instant::now();
    view.update(|w, cx| w.draw(cx).clear(cx));
    let first = start.elapsed().as_micros();
    assert!(list.viewport_bounds().size.height > gpui::px(0.));
    view.run_until_parked();
    let start = Instant::now();
    view.update(|w, cx| w.draw(cx).clear(cx));
    eprintln!(
        "baseline layout first_us={first} stable_us={}",
        start.elapsed().as_micros()
    );
}

#[test]
fn headless_history_tabs_send_reopen() {
    let mut app = TestAppContext::single();
    app.update(gpui_component::init);
    let (host, view) = app.add_window_view(|_, cx| {
        let mut state = State::new(Snapshot::default(), Link::Demo);
        state.current = Some(session("root", None));
        state.data.sessions = (0..10)
            .map(|i| session(&format!("local:codex:{i}"), Some("root")))
            .collect();
        let mut d = Desk::workspace(state, palette(), cx);
        d.nav.home = false;
        d.sync_children();
        d.sync_chat(cx);
        d
    });
    view.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(780.)));
    let main = host.update(view, |d, _| d.reader.clone());
    let list = main.update(view, |v, cx| {
        let list = v.fixture_chat(cx);
        v.fixture_history_pages();
        list
    });
    view.update(|w, cx| {
        w.focus(&main.read(cx).reading_focus().unwrap(), cx);
        w.draw(cx).clear(cx);
    });
    let before = list.logical_scroll_top();
    view.simulate_keystrokes("ctrl-f");
    main.update(view, |v, _| {
        assert!(v.reading_overlay());
        v.fixture_reveal("past-2-0");
    });
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(list.logical_scroll_top().item_ix < before.item_ix);
    view.simulate_keystrokes("escape");
    view.update(|w, cx| w.draw(cx).clear(cx));
    let after = list.logical_scroll_top();
    assert_eq!(before.item_ix, after.item_ix);
    assert!((after.offset_in_item - before.offset_in_item).abs() <= gpui::px(2.));
    host.update(view, |d, cx| {
        for i in 0..20 {
            d.open_child(format!("local:codex:{}", i % 10), cx);
            let child = d.right.visible.as_ref().unwrap().upgrade().unwrap();
            child.update(cx, |v, cx| v.fixture_chat(cx));
            d.state.data.sessions[(i + 1) % 10].status = tedr_protocol::SessionStatus::Working;
            d.sync_chat(cx);
        }
        assert_eq!(d.right.groups[&d.right_key().unwrap()].items.len(), 10);
    });
    main.update(view, |v, cx| {
        v.fixture_latest();
        v.fixture_delegate(false, cx);
        v.fixture_delegate(true, cx);
        v.remember_chat(cx);
    });
    host.update(view, |d, cx| d.sync_chat(cx));
    main.update(view, |v, _| v.fixture_reveal("final"));
}

#[test]
fn headless_unrelated_refresh_skips_reader_notifications() {
    let mut app = TestAppContext::single();
    let host = app.new(|cx| {
        let mut state = State::new(Snapshot::default(), Link::Demo);
        state.current = Some(session("root", None));
        state.data.sessions = vec![
            session("root", None),
            session("child", Some("root")),
            session("other", None),
        ];
        let mut d = Desk::workspace(state, palette(), cx);
        d.nav.home = false;
        d.index_children();
        d.sync_chat(cx);
        d.reader.update(cx, |v, cx| v.fixture_chat(cx));
        d
    });
    let notices = std::rc::Rc::new(std::cell::Cell::new(0));
    host.update(&mut app, |d, cx| {
        let count = notices.clone();
        cx.observe(&d.reader, move |_, _, _| count.set(count.get() + 1))
            .detach();
        d.state.data.sessions[2].title = "background".into();
        d.sync_chat(cx);
    });
    assert_eq!(notices.get(), 0);
    host.update(&mut app, |d, cx| {
        d.state.data.sessions[1].title = "new title".into();
        d.sync_chat(cx);
        assert_eq!(d.reader.read(cx).rich.docs.borrow().outstanding(), (0, 0));
    });
    assert_eq!(notices.get(), 1);
}

#[test]
#[ignore = "in-memory session and tab baseline"]
fn baseline_readers() {
    let mut app = TestAppContext::single();
    let host = app.new(|cx| {
        let mut state = State::new(Snapshot::default(), Link::Demo);
        state.current = Some(session("root", None));
        state.data.sessions = (0..1000)
            .map(|i| session(&i.to_string(), (i < 10).then_some("root")))
            .collect();
        let mut d = Desk::workspace(state, palette(), cx);
        d.nav.home = false;
        d.index_children();
        d.sync_chat(cx);
        d
    });
    host.update(&mut app,|d,cx|{
        let key=d.right_key().unwrap();
        let start=std::time::Instant::now();
        let mut switch = std::time::Duration::ZERO;
        for i in 0..100 {
            let id=(i%10).to_string();
            let now=std::time::Instant::now();
            d.open_child(id,cx);
            switch+=now.elapsed();
            let reader=&d.right.groups[&key].items[i%10].1;
            reader.update(cx,|v,cx|v.fixture_chat(cx));
        }
        let switch_us=start.elapsed().as_micros();
        let tabs=&d.right.groups[&key];
        assert_eq!(tabs.items.len(),10);
        let readers=tabs.items.iter().filter(|(_,r)|r.read(cx).chat.is_some()).count();
        assert_eq!(readers,1);
        let start=std::time::Instant::now();
        for _ in 0..100 {d.sync_chat(cx);d.sync_right(cx);}
        let refresh=start.elapsed().as_micros();
        let start=std::time::Instant::now();
        for _ in 0..100 {d.open_child("9".into(),cx);}
        eprintln!("baseline sessions=1000 switches=100 tabs=10 active={readers} combined_us={switch_us} switch_us={} refresh_us={refresh} repeat_us={}",switch.as_micros(),start.elapsed().as_micros());
    });
    let text = format!(
        "{}\n$$x^2+y^2$$\n\n```rust\n{}```\n",
        "# Title\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```rust\nlet x = 42;\n```\n\n".repeat(160),
        "let value = 1;\n".repeat(256)
    );
    let start = std::time::Instant::now();
    let docs = host.update(&mut app, |d, cx| {
        let tabs = &d.right.groups[&d.right_key().unwrap()];
        for reader in [&d.reader, &tabs.items[9].1] {
            reader.update(cx, |v, cx| v.fixture_markdown(&text, cx));
        }
        d.reader.read(cx).rich.docs.clone()
    });
    assert_eq!(docs.borrow().outstanding(), (1, 2));
    app.run_until_parked();
    let parse_us = start.elapsed().as_micros();
    assert_eq!(docs.borrow().outstanding(), (0, 0));
    let key = text.into();
    let start = std::time::Instant::now();
    for _ in 0..100 {
        assert!(docs.borrow().get(&key, false).is_some());
    }
    let hits_us = start.elapsed().as_micros();
    let (entries, texture_bytes) = docs.borrow().occupancy();
    eprintln!(
        "baseline rich readers=2 jobs=1 parse_us={parse_us} hits100_us={hits_us} entries={entries} texture_bytes={texture_bytes}"
    );
    let reader = host.update(&mut app, |d, _| d.reader.clone());
    reader.update(&mut app, |v, cx| v.fixture_png(true, cx));
    app.run_until_parked();
    reader.update(&mut app, |v, cx| v.fixture_preview(cx));
    app.run_until_parked();
    let (thumbnail, preview) = app.update(|cx| reader.read(cx).decoded_bytes());
    assert_eq!((thumbnail, preview), (4, 4));
    eprintln!("baseline png thumbnail_bytes={thumbnail} preview_bytes={preview}");
}

#[test]
fn headless_shared_parse_survives_closed_initiator() {
    shared_parse_survives_close(
        format!("# Title\n\n{}", "long markdown ".repeat(700)),
        false,
    );
    shared_parse_survives_close("# Title\n\n$$x^2+y^2$$".into(), true);
}
fn shared_parse_survives_close(text: String, formula: bool) {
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
    if formula {
        assert!(docs.borrow().occupancy().1 > 0);
    } else {
        assert_eq!(copy.matches("long markdown").count(), 700);
    }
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
            d.open_child("a".into(), cx);
            d.state.data.sessions[1].status = tedr_protocol::SessionStatus::Working;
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
    use gpui::{MouseButton::Left, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point, px};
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
    let host =
        app.new(|cx| Desk::workspace(State::new(Snapshot::default(), Link::Demo), palette(), cx));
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
