// Modified for tedr from chat/view/layout{,/bubbles}.rs and chat/view/entries.rs.
// The host supplies prepared plain text, events and theme, not SheprdWindow.
use gpui::private::serde_json::{self, Value};
use gpui::*;
#[path = "sheprd_git_path.rs"]
mod git_path;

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
    if !text.contains(['\n', '\r'])
        && !text.starts_with("*** ")
        && !text.starts_with("+++ ")
        && !text.starts_with("--- ")
    {
        return None;
    }
    // Some history labels contain only the file operation, without Begin Patch.
    let fragment;
    let source = if text.starts_with("*** ") && !text.starts_with("*** Begin Patch") {
        fragment = format!(
            "*** Begin Patch\n{}",
            &text[..text.floor_char_boundary(crate::MAX_CODE_BYTES)]
        );
        &fragment
    } else {
        text
    };
    let rows = crate::diff::rows(source, usize::MAX);
    let row = rows
        .iter()
        .find(|r| r.file.is_some() && matches!(r.kind, Kind::Added | Kind::Removed))
        .or_else(|| rows.iter().rev().find(|r| r.file.is_some()))?;
    let file = row.file?;
    if row.quoted_git {
        let decoded = git_path::unquote(file);
        if !decoded.chars().any(crate::notifications::unsafe_char) {
            return Some(decoded);
        }
    }
    Some(file.to_owned())
}

#[path = "sheprd_edit.rs"]
mod edit;

use crate::diff::Kind;

pub struct Patch<'a> {
    source: std::borrow::Cow<'a, str>,
    rows: Vec<(Kind, Option<u32>)>,
    pub counts: Option<(usize, usize)>,
}

pub fn patch(text: &str) -> Patch<'_> {
    let structured = text.trim_start().starts_with('{');
    let prepared = structured.then(|| edit::input(text)).flatten();
    let counts = prepared.as_ref().map(|p| p.counts);
    let source = prepared.map_or(std::borrow::Cow::Borrowed(text), |p| p.source.into());
    let rows = crate::diff::rows(&source, usize::MAX);
    let counts = if structured
        || source.len() > crate::MAX_CODE_BYTES
        || source.lines().nth(rows.len()).is_some()
    {
        counts
    } else {
        Some(rows.iter().fold((0, 0), |(a, d), r| {
            (
                a + usize::from(r.kind == Kind::Added),
                d + usize::from(r.kind == Kind::Removed),
            )
        }))
    };
    let rows = rows.into_iter().map(|r| (r.kind, r.number)).collect();
    Patch {
        source,
        rows,
        counts,
    }
}

// Adapted from view/rich/code.rs: changed lines keep their sign and a tinted ground.
impl Patch<'_> {
    pub fn render(&self, theme: crate::Ink) -> Div {
        let crate::Ink { surface, muted, .. } = theme;
        let mut block = div()
            .flex()
            .flex_col()
            .bg(rgb(surface))
            .font_family("Consolas")
            .text_size(px(13.))
            .line_height(px(20.));
        for (i, line) in self.source.lines().enumerate() {
            let classified = self.rows.get(i).map(|r| r.0);
            let (fill, ink) = crate::diff_colors::diff_colors(&theme, classified);
            let sign = crate::diff_colors::diff_sign(&theme, classified, fill).map(|color| {
                (
                    0..1,
                    HighlightStyle {
                        color: Some(rgb(color).into()),
                        ..Default::default()
                    },
                )
            });
            let row = div().flex().px_2().bg(rgb(fill)).text_color(rgb(ink));
            let number = self
                .rows
                .get(i)
                .and_then(|r| r.1)
                .map(|v| v.to_string())
                .unwrap_or_default();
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
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(StyledText::new(line.to_owned()).with_highlights(sign)),
                ),
            );
        }
        block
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

#[cfg(test)]
mod tests {
    use super::{file_name, patch};
    #[test]
    fn only_quoted_git_paths_decode_escapes() {
        let control = "diff --git a/x b/y\n--- a/x\n+++ \"b/line\\nbreak.rs\"\n@@ -1 +1 @@\n-x\n+y";
        assert_eq!(file_name(control).as_deref(), Some(r"line\nbreak.rs"));
        let renamed =
            "diff --git a/x b/y\n--- a/x\n+++ \"b/\\344\\270\\255.rs\"\n@@ -1 +1 @@\n-x\n+y";
        assert_eq!(file_name(renamed).as_deref(), Some("中.rs"));
        let deleted = "diff --git a/x b/x\n--- \"a/caf\\303\\251 \\\"q\\\".rs\"\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone";
        assert_eq!(file_name(deleted).as_deref(), Some("café \"q\".rs"));
        let plain = "diff --git a/x b/y\n--- \"a/x\"\n+++ b/dir\\new.rs\n@@ -1 +1 @@\n-x\n+y";
        assert_eq!(file_name(plain).as_deref(), Some(r"dir\new.rs"));
        assert_eq!(
            file_name(r#"*** Update File: "C:\temp\new.rs""#).as_deref(),
            Some(r"C:\temp\new.rs")
        );
    }
    fn counts(text: &str) -> Option<(usize, usize)> {
        patch(text).counts
    }
    #[test]
    fn edit_counts_match_the_changed_lines() {
        let edit = r#"{"path":"a.rs","old_string":"a\nb\nc\n","new_string":"a\nB\nc\n"}"#;
        assert_eq!(counts(edit), Some((1, 1)));
        assert!(patch(edit).source.contains(" a\n-b\n+B\n c\n"));
        let multi = r#"{"path":"a.rs","edits":[{"oldText":"a","newText":"a"},{"oldText":"-- old","newText":"++ new"}]}"#;
        assert_eq!(counts(multi), Some((1, 1)));
        assert_eq!(
            counts(r#"{"path":"a","oldText":"x","newText":"x"}"#),
            Some((0, 0))
        );
        assert_eq!(
            counts(r#"{"path":"a","oldText":"x","newText":"x\n"}"#),
            Some((1, 1))
        );
        assert_eq!(counts(r#"{"path":"a","content":"one\ntwo"}"#), Some((2, 0)));
        assert_eq!(
            counts(r#"{"path":"a","edits":[{"path":"b","oldText":"x","newText":"y"}]}"#),
            None
        );
    }
    #[test]
    fn patch_paths_follow_the_changed_file() {
        assert_eq!(
            file_name("diff --git a/x b/x\n--- a/x\n+++ /dev/null\n@@ -1 +0,0 @@\n-x").as_deref(),
            Some("x")
        );
        assert_eq!(
            file_name("--- \"a/a b\"\n+++ \"b/c d\"\n@@ -1 +1 @@\n-x\n+y").as_deref(),
            Some("c d")
        );
        let moved = "*** Begin Patch\n*** Update File: old.rs\n*** Move to: new.rs\n@@\n-old\n+new\n*** End Patch";
        assert_eq!(file_name(moved).as_deref(), Some("new.rs"));
        assert_eq!(
            file_name("src/main.rs\n@@ -1 +1 @@\n-x\n+y").as_deref(),
            Some("src/main.rs")
        );
        assert_eq!(
            file_name("--- src/old\n+++ b/real\n@@ -1 +1 @@\n-x\n+y").as_deref(),
            Some("b/real")
        );
    }
    #[test]
    fn diff_metadata() {
        let patch = "--- a/old\n+++ b/a b.ts\n@@ -1 +1,2 @@\n-old\n+new\n+extra";
        assert_eq!(file_name(patch).as_deref(), Some("a b.ts"));
        assert_eq!(counts(patch), Some((2, 1)));
        let edit = r#"{"file_path":"a.rs","old_string":"x","new_string":"y\nz"}"#;
        assert_eq!(file_name(edit).as_deref(), Some("a.rs"));
        assert_eq!(counts(edit), Some((2, 1)));
        assert_eq!(counts(&"+x\n".repeat(512)), Some((512, 0)));
        assert_eq!(counts(&"+x\n".repeat(513)), None);
        assert_eq!(
            counts(&format!("+{}", "x".repeat(crate::MAX_CODE_BYTES))),
            None
        );
        assert_eq!(
            file_name("*** Update File: src/test.rs").as_deref(),
            Some("src/test.rs")
        );
    }
}
