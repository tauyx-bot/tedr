//! Orca bab3c9a4 native-chat-quote-selection.ts, Copyright (c) 2026 Lovecast Inc., MIT.

pub fn append_quote(draft: &str, text: &str) -> String {
    let mut out = draft.trim_end().to_owned();
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    for line in text
        .trim()
        .replace("\r\n", "\n")
        .split(['\r', '\n', '\u{2028}', '\u{2029}'])
    {
        out.push('>');
        if !line.trim().is_empty() {
            out.push(' ');
            out.push_str(line);
        }
        out.push('\n');
    }
    out.push('\n');
    out
}

#[test]
fn quote_excerpts_from_side_chat_command() {
    assert_eq!(
        append_quote("", "First line\n\nSecond paragraph"),
        "> First line\n>\n> Second paragraph\n\n"
    );
    let first = append_quote("", "First excerpt");
    assert_eq!(
        append_quote(&first, "Second excerpt"),
        "> First excerpt\n\n> Second excerpt\n\n"
    );
    assert_eq!(
        append_quote("draft  ", "a\r\nb\rc\u{2028}d\u{2029}e"),
        "draft\n\n> a\n> b\n> c\n> d\n> e\n\n"
    );
}
