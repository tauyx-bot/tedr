use super::*;

fn insert(history: &mut History, edit: &mut Editing, text: &str, now: Instant) {
    history.apply(edit, true, now, |edit| {
        edit.replace(None, text, false, None)
    });
}

#[test]
fn typing_groups_until_a_pause_or_move_and_new_edits_discard_redo() {
    let mut history = History::default();
    let mut edit = Editing::default();
    let now = Instant::now();
    insert(&mut history, &mut edit, "a", now);
    insert(&mut history, &mut edit, "😀", now);
    let later = now + TYPING_PAUSE;
    insert(&mut history, &mut edit, "b", later);
    edit.select_to(1, false);
    insert(&mut history, &mut edit, "!", later);
    for expected in ["a😀b", "a😀", ""] {
        assert!(history.restore(false, &mut edit));
        assert_eq!(edit.text, expected);
    }
    assert!(!history.available(false));
    assert!(history.restore(true, &mut edit));
    assert_eq!(edit.text, "a😀");
    insert(&mut history, &mut edit, "c", later);
    assert!(!history.available(true));
    assert!(history.restore(false, &mut edit));
    assert_eq!(edit.text, "a😀");
}

#[test]
fn a_composed_character_is_one_step_and_does_not_restore_marked_text() {
    let mut history = History::default();
    let mut edit = Editing::default();
    let now = Instant::now();
    insert(&mut history, &mut edit, "a", now);
    for (text, marking) in [("n", true), ("に", true), ("日", false)] {
        history.apply(&mut edit, false, now, |edit| {
            edit.replace(None, text, marking, None)
        });
    }
    assert!(history.restore(false, &mut edit));
    assert_eq!(edit.text, "a");
    assert!(edit.marked.is_none());
    assert!(history.restore(true, &mut edit));
    assert_eq!(edit.text, "a日");
    assert!(edit.marked.is_none());
}

#[test]
fn old_snapshots_are_evicted_by_both_size_and_count() {
    let mut history = History::default();
    for _ in 0..=MAX_STEPS {
        history.record(Editing::default());
    }
    assert_eq!(history.undo.steps.len(), MAX_STEPS);
    for _ in 0..2 {
        history.record(Editing {
            text: "x".repeat(MAX_HISTORY_BYTES / 2 + 1),
            ..Editing::default()
        });
    }
    assert_eq!(history.undo.steps.len(), 1);
}

#[test]
fn multiline_paste_restores_the_replaced_selection() {
    let mut history = History::default();
    let mut edit = Editing {
        text: "abc".into(),
        anchor: 1,
        cursor: 2,
        ..Default::default()
    };
    history.apply(&mut edit, false, Instant::now(), |e| {
        e.replace(None, "X\r\nY", false, None)
    });
    assert_eq!(edit.text, "aX\nYc");
    assert!(history.restore(false, &mut edit));
    assert_eq!(edit.text, "abc");
    assert_eq!(edit.selection(), 1..2);
    assert!(history.restore(true, &mut edit));
    assert_eq!(edit.text, "aX\nYc");
}
