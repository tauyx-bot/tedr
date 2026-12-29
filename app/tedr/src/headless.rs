//! In-memory GPUI input tests. Never construct the OS application or connect to Core.
use chat_list::glide::{Glide, behind};
use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use gpui::{
    ListAlignment, ListState, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, div, list, point,
    prelude::*,
};
use multiline_input::MultilineInput;

#[test]
fn inline_formulas_and_table_share_the_selection_document() {
    use chat_list::{Document, EntryId, Ink, Reading};
    struct Prose(Document, Reading, Ink);
    impl Render for Prose {
        fn render(
            &mut self,
            window: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            self.1.begin_frame();
            let row = self.1.row(EntryId(1), self.2);
            self.0
                .cards(window, 16., Some(&row), "", |_, language, _, body| {
                    assert_eq!(language, "diff");
                    body(false, 512, 13.).into_any_element()
                })
                .text_size(px(16.))
                .line_height(px(25.6))
        }
    }
    let mut app = TestAppContext::single();
    let (prose, view) = app.add_window_view(|_, _| {
        let source = "Before $x^2$ after\n\n| Formula | Value |\n| --- | --- |\n| $y_1$ | 7 |\n\n```diff\n-\t旧值\n+\t新值\n```";
        let ink = Ink {
            text: 0,
            surface: 0xffffff,
            border: 0,
            muted: 0,
            accent: 0,
            added: 0x008800,
            removed: 0xaa0000,
        };
        let doc = Document::prepare(source, false, ink).unwrap();
        assert!(doc.texture_bytes() > 0);
        let mut reading = Reading::default();
        reading.sync(
            0,
            std::iter::once((EntryId(1), 1, source, Some(&doc), false)),
        );
        let list = ListState::new(1, ListAlignment::Top, px(400.));
        assert!(reading.reader_key(
            &gpui::Keystroke::parse("ctrl-a").unwrap(),
            &list,
            &Glide::new(&list),
            |_| unreachable!()
        ));
        Prose(doc, reading, ink)
    });
    for width in [700., 320., 700.] {
        view.simulate_resize(size(px(width), px(460.)));
        frame(view);
        prose.read_with(view, |p, _| {
            let text = p.1.text().unwrap();
            assert!(text.contains("-\t旧值\n+\t新值"), "{text:?}");
            assert!(
                text.contains("Before x^2 after") && text.contains("y_1"),
                "{text:?}"
            );
        });
    }
}

struct Feed {
    rows: ListState,
    glide: Glide,
}

impl Render for Feed {
    fn render(
        &mut self,
        window: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        if self.glide.tick(&self.rows, std::time::Instant::now(), true) {
            window.request_animation_frame();
        }
        div()
            .size_full()
            .child(
                list(self.rows.clone(), |i, _, _| {
                    div()
                        .h(px(if i % 2 == 0 { 36. } else { 64. }))
                        .into_any_element()
                })
                .size_full(),
            )
            .child(self.glide.watch(&self.rows, false))
    }
}

#[test]
fn remeasure_only_the_requested_entry() {
    use chat_list::{EntryId, sheprd_list::remeasure};
    let mut app = TestAppContext::single();
    let (feed, view) = app.add_window_view(|_, _| {
        let rows = ListState::new(3, ListAlignment::Top, px(400.));
        let glide = Glide::new(&rows);
        Feed { rows, glide }
    });
    view.simulate_resize(size(px(700.), px(460.)));
    frame(view);
    let rows = feed.read_with(view, |f, _| f.rows.clone());
    let ids = [EntryId(19), EntryId(3), EntryId(12)];
    let bounds = || [0, 1, 2].map(|i| rows.bounds_for_item(i));
    let before = bounds();
    assert!(before.iter().all(Option::is_some));
    remeasure(&rows, ids.into_iter(), EntryId(1));
    assert_eq!(bounds(), before);
    remeasure(&rows, ids.into_iter(), ids[1]);
    assert_eq!(bounds(), [before[0], None, before[2]]);
    feed.update(view, |_, cx| cx.notify());
    frame(view);
    assert_eq!(bounds(), before);
}

#[test]
fn wheel_reversal_and_return_to_latest() {
    let mut app = TestAppContext::single();
    let (feed, view) = app.add_window_view(|_, _| {
        let rows = ListState::new(0, ListAlignment::Top, px(400.));
        let glide = Glide::new(&rows);
        Feed { rows, glide }
    });
    view.simulate_resize(size(px(700.), px(460.)));
    frame(view);
    feed.update(view, |feed, cx| {
        feed.rows.reset(100);
        feed.glide.reset(&feed.rows);
        cx.notify();
    });
    frame(view);
    feed.read_with(view, |f, _| assert!(behind(&f.rows).abs() < 0.5));
    for _ in 0..3 {
        for scale in [1., 1.25, 1.5] {
            for dy in [scale, -scale] {
                view.simulate_event(ScrollEvent {
                    position: point(px(200.), px(100.)),
                    modifiers: Default::default(),
                    delta: ScrollDelta::Lines(point(0., dy)),
                    touch_phase: TouchPhase::Moved,
                    source: ScrollSource::Pointer,
                });
                feed.read_with(view, |f, _| {
                    assert!((behind(&f.rows) - 20. * dy.max(0.)).abs() < 0.5)
                });
                frame(view);
            }
        }
        for (dy, expected) in [
            (1., 1.),
            (8., 9.),
            (36., 45.),
            (-36., 9.),
            (-8., 1.),
            (-1., 0.),
        ] {
            view.simulate_event(ScrollEvent {
                position: point(px(200.), px(100.)),
                modifiers: Default::default(),
                delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::Pointer,
            });
            feed.read_with(view, |f, _| {
                let gap = behind(&f.rows);
                assert!(
                    (gap - expected).abs() < 0.5,
                    "dy={dy} gap={gap} expected={expected}"
                );
                assert_eq!(f.glide.stopped(), dy > 0. || expected > 1.);
            });
            frame(view);
            feed.read_with(view, |f, _| {
                let settled = if dy < 0. && expected == 1. {
                    0.5
                } else {
                    expected
                };
                assert!((behind(&f.rows) - settled).abs() < 0.5);
            });
        }
    }
}

fn composer(cx: &mut TestAppContext) -> (Entity<MultilineInput>, &mut VisualTestContext) {
    let (field, view) = cx.add_window_view(|_, cx| MultilineInput::new(cx));
    view.update(|window, app| window.focus(&field.read(app).focus.clone(), app));
    frame(view);
    (field, view)
}

fn frame(view: &mut VisualTestContext) {
    view.run_until_parked();
    view.update(|window, app| window.draw(app).clear(app));
    view.run_until_parked();
}

#[test]
fn composer_routes_only_history_shortcuts() {
    let mut app = TestAppContext::single();
    let (field, view) = composer(&mut app);
    field.update(view, |input, _| input.reset_history(true));
    view.simulate_input("draft");
    view.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke {
            modifiers: gpui::Modifiers {
                control: true,
                platform: true,
                ..Default::default()
            },
            key: "z".into(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    });
    field.read_with(view, |input, _| assert_eq!(input.text(), "draft"));
    let (undo, redo) = if cfg!(target_os = "macos") {
        ("cmd-z", "cmd-shift-z")
    } else {
        ("ctrl-z", "ctrl-shift-z")
    };
    view.simulate_keystrokes(undo);
    field.read_with(view, |input, _| assert_eq!(input.text(), ""));
    view.simulate_keystrokes(redo);
    field.read_with(view, |input, _| assert_eq!(input.text(), "draft"));
    field.update(view, |input, cx| input.set_text_quiet("other", cx));
    view.simulate_keystrokes(undo);
    field.read_with(view, |input, _| assert_eq!(input.text(), "other"));
    view.simulate_input("!");
    view.simulate_keystrokes(undo);
    field.read_with(view, |input, _| assert_eq!(input.text(), "other"));
    view.simulate_keystrokes(redo);
    field.read_with(view, |input, _| assert_eq!(input.text(), "other!"));
    field.update(view, |input, cx| input.clear(cx));
    view.simulate_keystrokes(undo);
    field.read_with(view, |input, _| assert_eq!(input.text(), "other!"));
}

#[test]
fn independent_drafts_during_resize_and_typing() {
    let mut app = TestAppContext::single();
    let mut other = app.new_app();
    let (field, view) = composer(&mut app);
    let (second, background) = composer(&mut other);
    view.simulate_input("draft");
    for (width, height) in [
        (1050., 690.),
        (1800., 1170.),
        (1920., 1182.),
        (2560., 1334.),
    ] {
        view.simulate_resize(size(px(width / 1.5), px(height / 1.5)));
        frame(view);
        background.simulate_input("h");
        field.read_with(view, |input, _| assert_eq!(input.text(), "draft"));
    }
    view.simulate_keystrokes("ctrl-a");
    view.simulate_input("turn-contract");
    field.read_with(view, |input, _| assert_eq!(input.text(), "turn-contract"));
    second.read_with(background, |input, _| assert_eq!(input.text(), "hhhh"));
}
