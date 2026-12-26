use super::{CodeText, rich::MAX_CODE_LINES};
use gpui_component::{
    Rope,
    highlighter::{HighlightTheme, SyntaxHighlighter},
};
use std::ops::Range;

pub(super) type Marks = Vec<(Range<usize>, u32)>;

// The selection renderer uses UTF-8 byte offsets on tab-expanded lines.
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
        text.push_str(&CodeText::expand(line).text);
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
    let source = "let 中文 = 42; /* first\nsecond */";
    let colors = lines(source, "rs");
    assert!(colors.iter().all(|row| !row.is_empty()));
    for (line, row) in source.lines().zip(colors) {
        for (r, _) in row {
            assert!(line.get(r).is_some());
        }
    }
    assert!(lines(source, "not-a-language").iter().all(Vec::is_empty));
}
