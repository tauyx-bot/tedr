// Modified for tedr: prepare token spans on Sheprd's expanded code lines, not source offsets.
use std::ops::Range;

pub(super) type Marks = Vec<(Range<usize>, u32)>;

pub(super) fn marks(line: &str, lang: &str, dark: bool) -> Marks {
    let mut out = Vec::new();
    let colors = if dark {
        [
            0xc792ea, 0x99d7ac, 0x9099aa, 0x82baff, 0x84d2df, 0xf6ae78, 0xb5bfd0,
        ]
    } else {
        [
            0x8443ac, 0x08724e, 0x69788c, 0x2453ac, 0x006e86, 0xa84b17, 0x53617a,
        ]
    };
    let mut chars = line.char_indices().peekable();
    let hash = matches!(
        lang,
        "python" | "py" | "sh" | "shell" | "bash" | "yaml" | "toml" | "ruby" | "rb"
    );
    while let Some((start, c)) = chars.next() {
        let rest = &line[start..];
        let kind = if rest.starts_with("//")
            || (hash && c == '#')
            || (lang == "sql" && rest.starts_with("--"))
        {
            out.push((start..line.len(), colors[2]));
            break;
        } else if matches!(c, '\'' | '"' | '`') {
            while let Some((_, next)) = chars.next() {
                if next == '\\' {
                    chars.next();
                } else if next == c {
                    break;
                }
            }
            1
        } else if c.is_ascii_digit() {
            while chars
                .next_if(|(_, ch)| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_'))
                .is_some()
            {}
            5
        } else if c.is_alphabetic() || c == '_' {
            while chars
                .next_if(|(_, ch)| ch.is_alphanumeric() || *ch == '_')
                .is_some()
            {}
            let end = chars.peek().map_or(line.len(), |v| v.0);
            match &line[start..end] {
                "async" | "await" | "break" | "case" | "catch" | "class" | "const" | "continue"
                | "def" | "default" | "else" | "enum" | "export" | "fn" | "for" | "from"
                | "function" | "if" | "impl" | "import" | "in" | "interface" | "let" | "match"
                | "mod" | "mut" | "new" | "of" | "pub" | "return" | "struct" | "switch"
                | "throw" | "try" | "type" | "use" | "var" | "while" | "yield" => 0,
                "true" | "false" | "null" | "None" | "True" | "False" | "undefined" => 5,
                _ if line[end..].starts_with('(') => 3,
                _ if c.is_uppercase() => 4,
                _ => continue,
            }
        } else if c.is_ascii_punctuation() {
            6
        } else {
            continue;
        };
        out.push((
            start..chars.peek().map_or(line.len(), |v| v.0),
            colors[kind],
        ));
    }
    out
}

#[test]
fn spans_follow_utf8_and_quoted_comments() {
    let line = "const 名 = call(42, \"//订单\"); // ok";
    let parts = marks(line, "tsx", false);
    let words: Vec<_> = parts.iter().map(|(r, _)| &line[r.clone()]).collect();
    assert!(words.contains(&"call") && words.contains(&"42") && words.contains(&"\"//订单\""));
    assert_eq!(words.last(), Some(&"// ok"));
}
