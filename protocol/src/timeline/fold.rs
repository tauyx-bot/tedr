//! Adapted from Orca bab3c9a4 native-chat-turn-fold.ts (Lovecast Inc., MIT).
use super::{Entry, MessagePhase, TurnStatus};
use std::collections::HashSet;

/// Transient indices into the caller's timeline. No message content is copied.
#[derive(Clone)]
pub struct Fold {
    pub key: String,
    pub end: usize,
    pub running: bool,
    pub status: Option<TurnStatus>,
    pub process: Option<usize>,
    pub title: String,
    pub answer: Option<std::sync::Arc<[usize]>>,
    pub notice: Option<&'static str>,
    replies: std::sync::Arc<HashSet<usize>>,
    pub start: usize,
    pub prompt: Option<usize>,
    pub continued: bool,
}

impl Fold {
    pub fn folds(&self, i: usize, e: &Entry) -> bool {
        is_activity(e, self.replies.contains(&i))
    }
}

fn is_activity(entry: &Entry, reply: bool) -> bool {
    !reply && (entry.process_activity() || entry.kind == "assistant")
}

/// Orca nativeChatRowTurnKeys/nativeChatTurnBarRows: compute ownership before
/// folding; do not reorder journal rows when earlier turns resume.
pub fn project_turns<'a>(
    start: usize,
    len: usize,
    entry: impl Fn(usize) -> &'a Entry,
) -> Vec<Fold> {
    use TurnStatus::*;
    let mut groups = std::collections::HashMap::<&str, Vec<usize>>::new();
    let mut spans = Vec::new();
    let mut i = start;
    while i < len {
        if entry(i).removed() {
            i += 1;
            continue;
        }
        let first = i;
        let mut native = entry(i).turn.id.as_str();
        i += 1;
        while i < len {
            let e = entry(i);
            if !e.removed() {
                if (e.kind == "user" && (native.is_empty() || e.turn.id.is_empty()))
                    || (!native.is_empty() && !e.turn.id.is_empty() && native != e.turn.id)
                {
                    break;
                }
                if native.is_empty() {
                    native = &e.turn.id;
                }
            }
            i += 1;
        }
        let key = if native.is_empty() {
            &entry(first).id
        } else {
            native
        };
        groups
            .entry(key)
            .or_default()
            .extend((first..i).filter(|&n| !entry(n).removed()));
        spans.push((first, i, key));
    }
    let mut folds = std::collections::HashMap::new();
    for (key, indices) in groups {
        let rows = || indices.iter().copied();
        let mut status = None;
        for next in rows().filter_map(|i| entry(i).turn.status) {
            status = Some(next);
            if matches!(next, Completed | Failed | Interrupted) {
                break;
            }
        }
        let running = matches!(status, Some(Running | Waiting));
        let mut replies = visible_replies(rows().map(&entry))
            .into_iter()
            .map(|i| indices[i])
            .collect::<HashSet<_>>();
        // Codex emits a proposed plan instead of a final AgentMessage.
        if status == Some(Completed)
            && let Some(last) = rows().next_back()
            && entry(last).kind == "plan"
            && entry(last).blocks.is_empty()
            && !entry(last).text.trim().is_empty()
        {
            replies.retain(|&i| entry(i).turn.phase != MessagePhase::Commentary);
            if replies.is_empty() {
                replies.insert(last);
            }
        }
        let answer = indices
            .iter()
            .rposition(|i| replies.contains(i))
            .map(|last| {
                let first = indices[..last]
                    .iter()
                    .rposition(|i| !replies.contains(i))
                    .map_or(0, |i| i + 1);
                std::sync::Arc::from(&indices[first..=last])
            });
        let process = rows().find(|&i| is_activity(entry(i), replies.contains(&i)));
        let title = if running {
            "执行过程".into()
        } else {
            rows()
                .rev()
                .map(&entry)
                .find(|e| e.turn.duration_ms.is_some())
                .map_or_else(|| "查看过程".into(), |e| e.turn.label())
        };
        let notice = match status {
            Some(Completed) if answer.is_none() && process.is_some() => Some("已完成"),
            Some(Interrupted | Failed | Unconfirmed)
                if rows().any(|i| entry(i).kind == "error") =>
            {
                None
            }
            Some(Interrupted) => Some("已中断"),
            Some(Unconfirmed) => Some("执行结果未确认"),
            Some(Failed) => Some("任务未完成"),
            _ => None,
        };
        folds.insert(
            key,
            (
                indices,
                Fold {
                    key: format!("turn:{key}"),
                    start: 0,
                    end: 0,
                    process,
                    running,
                    status,
                    title,
                    answer,
                    notice,
                    replies: replies.into(),
                    prompt: None,
                    continued: false,
                },
            ),
        );
    }
    spans
        .into_iter()
        .map(|(start, end, key)| {
            let (indices, fold) = folds.get_mut(key).unwrap();
            let mut span = fold.clone();
            span.start = start;
            span.end = end;
            span.continued = indices[0] != start;
            if let Some(i) = (start..end)
                .rev()
                .find(|&i| entry(i).kind == "user" && !entry(i).removed())
            {
                fold.prompt = Some(i);
            }
            if indices.last().is_some_and(|&i| i >= end) {
                span.notice = None;
            }
            span
        })
        .collect()
}

pub fn reply_text<'a>(entries: impl Iterator<Item = &'a Entry>) -> String {
    entries
        .filter(|e| !e.removed() && matches!(e.kind.as_str(), "assistant" | "plan"))
        .map(|e| e.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Indices within one host-attributed turn. Reasoning splits prose but is not work.
fn visible_replies<'a>(entries: impl Iterator<Item = &'a Entry>) -> HashSet<usize> {
    let mut visible = HashSet::new();
    let mut latest = None;
    let mut previous_words = None;
    let mut previous_commentary = false;
    let mut awaiting = false;
    let mut thought = false;
    let mut steer_reply = false;
    let mut split = Vec::new();
    for (i, e) in entries.enumerate() {
        if e.removed() {
            continue;
        }
        match e.kind.as_str() {
            "thinking" => {
                thought = true;
                continue;
            }
            "user" => {
                visible.extend(latest.take());
                awaiting = i != 0;
            }
            "question" => visible.extend(previous_words),
            "assistant" if !e.text.trim().is_empty() => {
                if let Some(prev) = previous_words
                    && !previous_commentary
                {
                    if thought {
                        split.push((i, prev));
                    } else {
                        visible.insert(prev);
                    }
                }
                steer_reply = awaiting || (steer_reply && thought && previous_words.is_some());
                awaiting = false;
                if steer_reply || e.turn.phase == MessagePhase::FinalAnswer {
                    visible.insert(i);
                }
                latest = Some(i);
                previous_words = Some(i);
                previous_commentary = e.turn.phase == MessagePhase::Commentary;
                thought = false;
                continue;
            }
            "error" => {
                latest = None;
            }
            _ => {}
        }
        previous_words = None;
        thought = false;
    }
    visible.extend(latest);
    for (end, start) in split.into_iter().rev() {
        if visible.contains(&end) {
            visible.insert(start);
        }
    }
    visible
}

#[test]
fn completed_plan_is_readable_and_copyable() {
    let mut rows = ["user", "assistant", "tool", "plan"].map(|kind| Entry {
        kind: kind.into(),
        text: kind.into(),
        ..Default::default()
    });
    rows[1].turn.phase = MessagePhase::Commentary;
    rows[3].turn.status = Some(TurnStatus::Completed);
    let turn = &project_turns(0, rows.len(), |i| &rows[i])[0];
    assert!(!turn.folds(3, &rows[3]));
    assert!(turn.folds(1, &rows[1]));
    assert_eq!(
        reply_text(turn.answer.as_ref().unwrap().iter().map(|&i| &rows[i])),
        "plan"
    );
    rows[3].turn.status = Some(TurnStatus::Running);
    assert!(!project_turns(0, rows.len(), |i| &rows[i])[0].folds(3, &rows[3]));
}

#[test]
fn plans_are_independent_of_process_and_reply() {
    let rows = ["plan", "tool", "plan", "assistant"].map(|kind| Entry {
        kind: kind.into(),
        text: kind.into(),
        ..Default::default()
    });
    let turn = &project_turns(0, rows.len(), |i| &rows[i])[0];
    assert_eq!(turn.process, Some(1));
    assert!(!turn.folds(0, &rows[0]) && !turn.folds(2, &rows[2]));
    assert_eq!(turn.answer.as_deref(), Some(&[3][..]));
}

#[test]
fn revoked_reply_cannot_hide_a_valid_answer() {
    let mut rows = ["assistant", "tool", "assistant"].map(|kind| Entry {
        kind: kind.into(),
        text: "words".into(),
        ..Default::default()
    });
    rows[2].status = Some("removed".into());
    assert_eq!(visible_replies(rows.iter()), HashSet::from([0]));
}

#[test]
fn commentary_is_not_part_of_the_final_answer() {
    use MessagePhase::{Commentary, FinalAnswer};
    let rows = [Commentary, Commentary, FinalAnswer, FinalAnswer].map(|phase| {
        let mut row = Entry {
            kind: "assistant".into(),
            text: "words".into(),
            ..Default::default()
        };
        row.turn.phase = phase;
        row
    });
    assert_eq!(visible_replies(rows.iter()), HashSet::from([2, 3]));
    assert_eq!(visible_replies(rows[..1].iter()), HashSet::from([0]));
}
