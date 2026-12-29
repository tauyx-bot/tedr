// Modified for tedr: exercise the original assertions using the local document adapter.
use super::*;
#[test]
fn code_tab_map_preserves_original_source_and_unicode() {
    let (_, prepared, _) = prepare(vec![agent(1, "```text\nα\tb\n中\tc\n```")]);
    let document = prepared.text();
    let first = caret(document, 1, 0, 0, 0, 2);
    let segment = document.segment(first.key).unwrap();
    assert_eq!(segment.text(), "α   b");
    assert_eq!(segment.code().unwrap().shown(3), Some(5));
    assert_eq!(segment.source_offset(4), 2);
    let mut selection = Selection::default();
    selection.press(document, first, 1, false);
    selection.drag(document, Caret { offset: 5, ..first });
    assert_eq!(selection.text(document).as_deref(), Some("\t"));
    selection.drag(document, caret(document, 1, 0, 1, 0, 6));
    assert_eq!(selection.text(document).as_deref(), Some("\tb\n中\tc"));
}

#[test]
fn inline_math_is_one_atomic_tex_range() {
    let (_, prepared, _) = prepare(vec![agent(1, "Before $\\alpha+1$ after.\n\n$$\nx^2\n$$")]);
    let document = prepared.text();
    let start = caret(document, 1, 0, 0, 0, 0);
    let segment = document.segment(start.key).unwrap();
    assert_eq!(segment.text(), "Before \\alpha+1 after.");
    assert_eq!(segment.atomic(), std::slice::from_ref(&(7..15)));
    let mut selection = Selection::default();
    selection.press(
        document,
        Caret {
            offset: 13,
            ..start
        },
        2,
        false,
    );
    assert_eq!(selection.text(document).as_deref(), Some("\\alpha+1"));
    selection.press(document, start, 1, false);
    selection.drag(
        document,
        Caret {
            offset: 14,
            ..start
        },
    );
    assert_eq!(
        selection.text(document).as_deref(),
        Some("Before \\alpha+1")
    );
    selection.select_all(document);
    assert!(
        selection
            .text(document)
            .unwrap()
            .trim_end()
            .ends_with("x^2")
    );
}
use crate::chat::Ink;
fn agent(id: u64, s: &str) -> (EntryId, &str) {
    (EntryId(id), s)
}
struct Prepared(Document);
impl Prepared {
    fn text(&self) -> &Document {
        &self.0
    }
}
fn prepare(rows: Vec<(EntryId, &str)>) -> ((), Prepared, ()) {
    let mut document = Document::default();
    let ink = Ink {
        text: 0,
        surface: 0,
        border: 0,
        muted: 0,
        accent: 0,
        added: 0,
        removed: 0,
    };
    let docs: Vec<_> = rows
        .iter()
        .map(|(_, s)| crate::Document::prepare(s, false, ink))
        .collect();
    document.sync(
        0,
        rows.iter()
            .zip(&docs)
            .map(|((id, text), doc)| (*id, 1, *text, doc.as_ref(), false)),
    );
    ((), Prepared(document), ())
}
fn caret(
    document: &Document,
    entry: u64,
    block: usize,
    row: usize,
    column: usize,
    offset: usize,
) -> Caret {
    Caret {
        key: document
            .key(EntryId(entry), Region::Body(0), Cell { block, row, column })
            .unwrap(),
        offset,
    }
}

#[test]
fn prepending_keeps_selected_chunks_but_editing_an_interior_chunk_clears_them() {
    let mut doc = Document::default();
    let mut selection = Selection::default();
    let rows = [
        (EntryId(3), 1, "甲", None, false),
        (EntryId(4), 1, "乙", None, true),
        (EntryId(5), 1, "end", None, false),
    ];
    doc.sync(0, rows.into_iter());
    selection.select_all(&doc);
    doc.sync(
        0,
        std::iter::once((EntryId(8), 1, "earlier", None, false)).chain(rows),
    );
    assert!(!selection.validate(&doc));
    assert_eq!(selection.text(&doc).as_deref(), Some("甲乙\n\nend"));
    let mut revised = rows;
    revised[1].1 = 2;
    doc.sync(0, revised.into_iter());
    assert!(selection.validate(&doc));
    assert!(selection.text(&doc).is_none());
}
#[test]
fn unicode_reverse_selection_uses_transcript_order_and_readable_markdown() {
    let (_, prepared, _) = prepare(vec![agent(90, "**café** 東京"), agent(2, "next 🦀 end")]);
    let document = prepared.text();
    let start = caret(document, 90, 0, 0, 0, 3);
    let end = caret(document, 2, 0, 0, 0, 9);
    let mut selection = Selection::default();
    selection.press(document, end, 1, false);
    selection.drag(document, start);
    assert_eq!(
        selection.text(document).as_deref(),
        Some("é 東京\n\nnext 🦀")
    );
    assert_eq!(selection.highlight(document, start.key), Some(3..12));
    assert_eq!(selection.highlight(document, end.key), Some(0..9));
    selection.release();
    assert!(!selection.drag(document, Caret { offset: 0, ..start }));
}

#[test]
fn invalid_utf8_offsets_are_floored_and_word_shift_line_selection_work() {
    let (_, prepared, _) = prepare(vec![agent(1, "café 東京_test !")]);
    let document = prepared.text();
    let mut selection = Selection::default();
    let key = caret(document, 1, 0, 0, 0, 4);
    selection.press(document, key, 2, false);
    assert_eq!(selection.text(document).as_deref(), Some("café"));
    selection.press(document, Caret { offset: 17, ..key }, 1, true);
    assert_eq!(selection.text(document).as_deref(), Some("café 東京_test"));
    selection.press(document, Caret { offset: 6, ..key }, 3, false);
    assert_eq!(
        selection.text(document).as_deref(),
        Some("café 東京_test !")
    );
    assert!(selection.clear());
    assert!(selection.is_empty());
    assert!(!selection.clear());
}

#[test]
fn blocks_code_lines_and_table_cells_share_one_selection() {
    let (_, prepared, _) = prepare(vec![agent(
        1,
        "Intro\n\n```rust\nlet x = 1;\n\tx\n```\n\n| A | B |\n| - | - |\n| 3 | 4 |",
    )]);
    let document = prepared.text();
    let mut selection = Selection::default();
    selection.press(document, caret(document, 1, 0, 0, 0, 2), 1, false);
    selection.drag(document, caret(document, 1, 2, 1, 1, 1));
    assert_eq!(
        selection.text(document).as_deref(),
        Some("tro\n\nlet x = 1;\n\tx\n\nA\tB\n3\t4")
    );
    selection.select_all(document);
    assert_eq!(
        selection.text(document).as_deref(),
        Some("Intro\n\nlet x = 1;\n\tx\n\nA\tB\n3\t4")
    );
}
