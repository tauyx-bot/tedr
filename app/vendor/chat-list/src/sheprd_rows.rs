// Modified for tedr from chat/view/layout{,/bubbles}.rs and chat/view/entries.rs.
// The host supplies prepared plain text, events and theme, not SheprdWindow.
use gpui::private::serde_json::{self, Value};
use gpui::*;

pub fn file_name(text: &str) -> Option<String> {
    if text.trim_start().starts_with('{')
        && let Ok(value) = serde_json::from_str::<Value>(text)
    {
        return ["file_path", "path"]
            .iter()
            .find_map(|key| value.get(key)?.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    for line in text.lines() {
        for prefix in [
            "*** Update File: ",
            "*** Add File: ",
            "*** Delete File: ",
            "*** Move to: ",
            "+++ ",
        ] {
            if let Some(path) = line.strip_prefix(prefix) {
                let path = path.split('\t').next()?.trim();
                if path != "/dev/null" && !path.is_empty() {
                    return Some(
                        if prefix == "+++ " {
                            path.strip_prefix("b/").unwrap_or(path)
                        } else {
                            path
                        }
                        .to_owned(),
                    );
                }
            }
        }
    }
    text.lines()
        .find_map(|line| line.strip_prefix("--- a/").map(str::to_owned))
}

fn changes(text: &str) -> std::borrow::Cow<'_, str> {
    if text.trim_start().starts_with('{')
        && let Ok(value) = serde_json::from_str::<Value>(text)
    {
        let mut lines = Vec::new();
        let edits = value["edits"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(std::slice::from_ref(&value));
        for edit in edits {
            for (field, sign) in [("old_string", '-'), ("new_string", '+'), ("content", '+')] {
                if let Some(body) = edit[field].as_str() {
                    lines.extend(body.lines().map(|line| format!("{sign}{line}")));
                }
            }
        }
        if !lines.is_empty() {
            return lines.join("\n").into();
        }
    }
    text.into()
}

fn header(line: &str) -> bool {
    line.starts_with("+++ ") || line.starts_with("--- ") || line.starts_with("@@")
}

pub fn counts(text: &str) -> (usize, usize) {
    changes(text)
        .lines()
        .filter(|line| !header(line))
        .fold((0, 0), |(a, d), line| {
            (
                a + usize::from(line.starts_with('+')),
                d + usize::from(line.starts_with('-')),
            )
        })
}

// Adapted from view/rich/code.rs: changed lines keep their sign and a tinted ground.
pub fn diff(text: &str, surface: u32, added: u32, removed: u32, muted: u32) -> Div {
    let mut block = div()
        .flex()
        .flex_col()
        .bg(rgb(surface))
        .font_family("Consolas")
        .text_size(px(13.))
        .line_height(px(20.));
    let mut next = None;
    for line in changes(text).lines() {
        if line.starts_with("*** ") {
            continue;
        }
        if line.starts_with("@@") {
            next = line.split_whitespace().find_map(|part| {
                part.strip_prefix('+')?
                    .split(',')
                    .next()?
                    .parse::<usize>()
                    .ok()
            });
        }
        let mut row = div().flex().px_2();
        if header(line) {
            row = row.text_color(rgb(muted));
        } else if line.starts_with('+') {
            row = row.bg(rgba((added << 8) | 0x19)).text_color(rgb(added));
        } else if line.starts_with('-') {
            row = row.bg(rgba((removed << 8) | 0x19)).text_color(rgb(removed));
        }
        let number = if !header(line)
            && !line.starts_with('-')
            && let Some(n) = next
        {
            next = Some(n.saturating_add(1));
            n.to_string()
        } else {
            String::new()
        };
        block = block.child(
            row.child(
                div()
                    .w(px(48.))
                    .pr(px(14.))
                    .flex_none()
                    .text_right()
                    .text_color(rgb(muted))
                    .child(number),
            )
            .child(div().min_w_0().flex_1().child(line.to_owned())),
        );
    }
    block
}

#[cfg(test)]
mod tests {
    use super::{counts, file_name};
    #[test]
    fn diff_metadata() {
        let patch = "--- a/old\n+++ b/a b.ts\n@@ -1 +1,2 @@\n-old\n+new\n+extra";
        assert_eq!(file_name(patch).as_deref(), Some("a b.ts"));
        assert_eq!(counts(patch), (2, 1));
        let edit = r#"{"file_path":"a.rs","old_string":"x","new_string":"y\nz"}"#;
        assert_eq!(file_name(edit).as_deref(), Some("a.rs"));
        assert_eq!(counts(edit), (2, 1));
        assert_eq!(
            file_name("*** Update File: src/test.rs").as_deref(),
            Some("src/test.rs")
        );
    }
}

// chat/prepared.rs: preview the first non-empty line, bounded by FOLDED_THOUGHT.
pub fn folded_thought(text: &str) -> String {
    text.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect()
}

pub fn bubble_row(id: u64, user: bool, first: bool, fill: u32, body: AnyElement) -> Div {
    let above = if first { 18. } else { 6. };
    let body = if user {
        div().flex().flex_col().items_end().child(
            div()
                .debug_selector(move || format!("chat-bubble-{id}"))
                .max_w(relative(0.8))
                .min_w_0()
                .px(px(7. * 1.4))
                .py(px(7.))
                .rounded(px(10.))
                .bg(rgb(fill))
                .child(body),
        )
    } else {
        div().min_w_0().child(body)
    };
    div().w_full().flex().justify_center().child(
        div()
            .id(("chat-entry", id))
            .w_full()
            .max_w(px(880.))
            .px(px(16.))
            .pt(px(above))
            .pb(px(2.))
            .min_w_0()
            .child(body),
    )
}

pub fn thought(
    id: u64,
    muted: u32,
    expanded: bool,
    chevron: AnyElement,
    shown: SharedString,
) -> Stateful<Div> {
    use gpui::prelude::FluentBuilder;
    div()
        .id(("chat-thought", id))
        .debug_selector(move || format!("chat-thought-{id}"))
        .flex()
        .gap(px(6.))
        .text_color(rgb(muted))
        .italic()
        .cursor_pointer()
        .child(chevron)
        .child(
            div()
                .id(("chat-thought-text", id))
                .min_w_0()
                .when(!expanded, |row| row.truncate())
                .child(shown),
        )
}

pub fn tool(id: u64, title: SharedString, muted: u32, chevron: AnyElement) -> Stateful<Div> {
    div()
        .id(("chat-tool", id))
        .debug_selector(move || format!("chat-tool-{id}"))
        .aria_label(title.clone())
        .flex()
        .items_center()
        .gap(px(6.))
        .pl(px(10.))
        .cursor_pointer()
        .text_color(rgb(muted))
        .child(chevron)
        .child(div().min_w_0().truncate().child(title))
}
