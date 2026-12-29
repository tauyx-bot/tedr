// Adapted from Sheprd c0c291e3 chat/prepared/tool/diff.rs, Apache-2.0.
// Copyright 2026 Fabien Penso. tedr owns labels and exposes aggregate counts.
use gpui::private::serde_json::{self, Value};
const MAX_PARTS: usize = 16;
const STRUCTURED_BYTES: usize = 64 * 1024;

pub(super) struct Shown {
    pub source: String,
    pub counts: (usize, usize),
}
const LINES: usize = 2_048;
const CELLS: usize = 65_536;
const CONTEXT: usize = 3;
// i18n: data
const HEADER: &str = "@@ Provided text @@";
fn path(value: &str) -> bool {
    !value.is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control)
}

fn bounded(text: &str) -> bool {
    text.len() <= STRUCTURED_BYTES && text.lines().take(LINES + 1).count() <= LINES
}

fn shown(source: String, counts: (usize, usize)) -> Shown {
    Shown { source, counts }
}
/// A diff of the supplied fragments, not reconstructed complete files.
pub(super) fn between(pathname: &str, old: &str, new: &str) -> Option<Shown> {
    if !path(pathname) || old.len().checked_add(new.len())? > STRUCTURED_BYTES {
        return None;
    }
    let old: Vec<_> = old.split_inclusive('\n').take(LINES + 1).collect();
    let new: Vec<_> = new.split_inclusive('\n').take(LINES + 1).collect();
    if old.len() > LINES || new.len() > LINES {
        return None;
    }
    // An edit's fragments rarely end in a newline and are not a file's end,
    // so the marker only shows when the newline itself is what changed.
    let marked =
        old.last().map(|line| line.ends_with('\n')) != new.last().map(|line| line.ends_with('\n'));
    let mut source = format!("--- {pathname}\n+++ {pathname}\n");
    if old == new {
        source.push_str("没有变化");
        source.push('\n');
        return Some(shown(source, (0, 0)));
    }
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut rows = Vec::new();
    rows.extend(
        old[prefix.saturating_sub(CONTEXT)..prefix]
            .iter()
            .map(|line| (' ', *line)),
    );
    let a = &old[prefix..old.len() - suffix];
    let b = &new[prefix..new.len() - suffix];
    if (a.len() + 1).checked_mul(b.len() + 1)? <= CELLS {
        let width = b.len() + 1;
        let mut lengths = vec![0_u16; (a.len() + 1) * width];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                lengths[i * width + j] = if a[i] == b[j] {
                    lengths[(i + 1) * width + j + 1] + 1
                } else {
                    lengths[(i + 1) * width + j].max(lengths[i * width + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && a[i] == b[j] {
                rows.push((' ', a[i]));
                i += 1;
                j += 1;
            } else if i < a.len()
                && (j == b.len() || lengths[(i + 1) * width + j] >= lengths[i * width + j + 1])
            {
                rows.push(('-', a[i]));
                i += 1;
            } else {
                rows.push(('+', b[j]));
                j += 1;
            }
        }
    } else {
        // A bounded coarse replacement remains truthful; no quadratic work.
        rows.extend(a.iter().map(|line| ('-', *line)));
        rows.extend(b.iter().map(|line| ('+', *line)));
    }
    rows.extend(
        old[old.len() - suffix..]
            .iter()
            .take(CONTEXT)
            .map(|line| (' ', *line)),
    );
    let counts = rows.iter().fold((0, 0), |(added, removed), (kind, _)| {
        (
            added + usize::from(*kind == '+'),
            removed + usize::from(*kind == '-'),
        )
    });
    source.push_str(HEADER);
    source.push('\n');
    let mut at = 0;
    while at < rows.len() {
        if rows[at].0 == ' ' {
            let end = at
                + rows[at..]
                    .iter()
                    .take_while(|(kind, _)| *kind == ' ')
                    .count();
            if end - at > CONTEXT * 2 {
                for &(kind, line) in &rows[at..at + CONTEXT] {
                    row(&mut source, kind, line, marked);
                }
                source.push_str(HEADER);
                source.push('\n');
                at = end - CONTEXT;
            }
        }
        row(&mut source, rows[at].0, rows[at].1, marked);
        at += 1;
    }
    (source.len() <= STRUCTURED_BYTES + LINES * 4 + 8192).then(|| shown(source, counts))
}

fn row(source: &mut String, kind: char, line: &str, marked: bool) {
    source.push(kind);
    source.push_str(line);
    if !line.ends_with('\n') {
        source.push('\n');
        if marked {
            // i18n: data
            source.push_str("\\ No newline at end of supplied text\n");
        }
    }
}

/// Only an edit tool's first retained input may be interpreted as edit arguments.
pub(super) fn input(text: &str) -> Option<Shown> {
    if !bounded(text) {
        return None;
    }
    let value: Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    let pathname = object
        .get("file_path")
        .or_else(|| object.get("path"))?
        .as_str()?;
    if !path(pathname)
        || object.contains_key("cmd")
        || object.contains_key("command")
        || object.contains_key("code")
    {
        return None;
    }
    if let (Some(a), Some(b)) = (object.get("file_path"), object.get("path"))
        && a != b
    {
        return None;
    }
    // Whole-file writes use the same preview as an insertion into an empty file.
    if let Some(content) = object.get("content") {
        if ["edits", "old_string", "new_string", "oldText", "newText"]
            .iter()
            .any(|key| object.contains_key(*key))
        {
            return None;
        }
        return between(pathname, "", content.as_str()?);
    }
    let edits = if let Some(edits) = object.get("edits") {
        if object.contains_key("old_string")
            || object.contains_key("new_string")
            || object.contains_key("oldText")
            || object.contains_key("newText")
        {
            return None;
        }
        let edits = edits.as_array()?;
        if edits.is_empty() || edits.len() > MAX_PARTS {
            return None;
        }
        edits.iter().collect::<Vec<_>>()
    } else {
        vec![&value]
    };
    let mut source = String::new();
    let mut counts = (0, 0);
    for edit in edits {
        if ["path", "file_path"].iter().any(|key| {
            edit.get(*key)
                .is_some_and(|value| value.as_str() != Some(pathname))
        }) {
            return None;
        }
        let (old, new) = if edit.get("old_string").is_some() || edit.get("new_string").is_some() {
            if edit.get("oldText").is_some() || edit.get("newText").is_some() {
                return None;
            }
            (
                edit.get("old_string")?.as_str()?,
                edit.get("new_string")?.as_str()?,
            )
        } else {
            (
                edit.get("oldText")?.as_str()?,
                edit.get("newText")?.as_str()?,
            )
        };
        let fragment = between(pathname, old, new)?;
        let (added, removed) = fragment.counts;
        counts.0 += added;
        counts.1 += removed;
        let fragment = fragment.source;
        if source.is_empty() {
            source.push_str(&fragment);
        } else {
            // MultiEdit entries share one path. Keep one header pair so the
            // next uncounted fragment cannot mistake file headers for changes.
            source.push_str(fragment.splitn(3, '\n').nth(2)?);
        }
        if source.len() > STRUCTURED_BYTES {
            return None;
        }
    }
    Some(shown(source, counts))
}
