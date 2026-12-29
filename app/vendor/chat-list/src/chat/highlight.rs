use super::{CodeText, rich::MAX_CODE_LINES};
use gpui_component::{
    Rope,
    highlighter::{HighlightTheme, SyntaxHighlighter},
};
use std::ops::Range;

pub(super) type Marks = Vec<(Range<usize>, u32)>;

// Sheprd chat/view/rich/code.rs: map grammar bytes through the selected line.
pub(super) fn shown(code: &CodeText, range: &Range<usize>) -> Option<Range<usize>> {
    let start = code.shown(range.start)?;
    let end = code.shown(range.end.min(code.end))?;
    (start < end).then_some(start..end)
}

pub(super) fn lines(source: &str, language: &str) -> Vec<Marks> {
    let hint = language
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let lang = match hint.as_str() {
        "rs" => "rust",
        "ts" => "typescript",
        "js" | "jsx" => "javascript",
        "py" => "python",
        "sh" | "shell" | "zsh" => "bash",
        "yml" => "yaml",
        other => other,
    };
    let mut text = String::new();
    let mut ranges = Vec::new();
    for line in source.lines().take(MAX_CODE_LINES) {
        let start = text.len();
        text.push_str(line);
        ranges.push(start..text.len());
        text.push('\n');
    }
    let mut parser = SyntaxHighlighter::new(lang);
    let rope = Rope::from(text.as_str());
    parser.update(None, &rope, None);
    let theme = HighlightTheme::default_light();
    let spans = parser.styles(&(0..text.len()), theme.as_ref());
    ranges
        .into_iter()
        .map(|line| {
            spans
                .iter()
                .skip_while(|(span, _)| span.end <= line.start)
                .take_while(|(span, _)| span.start < line.end)
                .filter_map(|(span, style)| {
                    let start = span.start.max(line.start);
                    let end = span.end.min(line.end);
                    let color = style.color?;
                    (start < end).then(|| {
                        (
                            start - line.start..end - line.start,
                            u32::from(color.to_rgb()) >> 8,
                        )
                    })
                })
                .collect()
        })
        .collect()
}

#[test]
fn configured_grammars_produce_colors() {
    for (lang, code) in [
        ("ts", "const n: number = 1;"),
        ("tsx", "const a = <b>hello</b>;"),
        ("js", "let n = 12;"),
        ("py", "def hello(): return 1"),
        ("json", r#"{"hello":1}"#),
        ("sh", "echo 'hello'"),
        ("sql", "SELECT 1 FROM test;"),
        ("toml", "test = true"),
        ("yaml", "test: true"),
    ] {
        assert!(
            lines(code, lang).iter().any(|row| !row.is_empty()),
            "missing {lang}"
        );
    }
}
#[test]
fn grammar_spans_are_utf8_aligned() {
    let source = "\tlet 中文 = 42; /* first\r\n\tsecond */";
    let colors = lines(source, "rs");
    assert!(
        colors[0]
            .iter()
            .any(|(r, _)| source.get(r.clone()) == Some("let"))
    );
    assert!(colors.iter().all(|row| !row.is_empty()));
    for (line, row) in source.lines().zip(colors) {
        let code = CodeText::expand(line);
        for (r, _) in row {
            let drawn = shown(&code, &r).unwrap();
            assert_eq!(code.text[drawn].trim(), line[r].trim());
        }
    }
    assert!(lines(source, "not-a-language").iter().all(Vec::is_empty));
}

#[test]
fn shown_clips_at_the_drawn_end_and_rejects_partial_characters() {
    let code = CodeText::expand(&format!("中\t{}", "x".repeat(4100)));
    assert_eq!(shown(&code, &(1..3)), None);
    assert_eq!(shown(&code, &(0..2)), None);
    assert_eq!(shown(&code, &(4..4104)), Some(5..code.text.len()));
    assert_eq!(shown(&code, &(code.end..4104)), None);
}
