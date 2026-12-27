//! Adapted from Orca bab3c9a4 native-chat-turn-fold.ts (Lovecast Inc., MIT).
use super::{Entry, MessagePhase};
use std::collections::HashSet;

/// Indices within one host-attributed turn. Reasoning splits prose but is not work.
pub fn visible_replies<'a>(entries: impl Iterator<Item = &'a Entry>) -> HashSet<usize> {
    let mut visible = HashSet::new();
    let mut latest = None;
    let mut previous_words = None;
    let mut awaiting = false;
    let mut thought = false;
    let mut steer_reply = false;
    let mut split = Vec::new();
    for (i, e) in entries.enumerate() {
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
                if let Some(prev) = previous_words {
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
