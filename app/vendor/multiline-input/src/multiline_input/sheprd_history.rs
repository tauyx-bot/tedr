//! Sheprd composer history for text-only edits.

use crate::text_editing::Editing;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const MAX_STEPS: usize = 100;
pub(crate) const MAX_HISTORY_BYTES: usize = 4 * 1024 * 1024;
const TYPING_PAUSE: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Stack {
    steps: VecDeque<Editing>,
    bytes: usize,
}

impl Stack {
    fn push(&mut self, step: Editing) {
        self.bytes += step.text.len();
        self.steps.push_back(step);
        self.trim();
    }

    fn trim(&mut self) {
        while self.bytes > MAX_HISTORY_BYTES || self.steps.len() > MAX_STEPS {
            if let Some(oldest) = self.steps.pop_front() {
                self.bytes -= oldest.text.len();
            }
        }
    }

    fn pop(&mut self) -> Option<Editing> {
        let step = self.steps.pop_back()?;
        self.bytes -= step.text.len();
        Some(step)
    }
}

#[derive(Default)]
pub(super) struct History {
    undo: Stack,
    redo: Stack,
    typing: Option<(usize, Instant)>,
}

impl History {
    pub(super) fn break_run(&mut self) {
        self.typing = None;
    }

    /// A native input method updates the marked range repeatedly. Capture
    /// only the state before its first update, never an intermediate clause.
    pub(super) fn apply(
        &mut self,
        edit: &mut Editing,
        typing: bool,
        now: Instant,
        change: impl FnOnce(&mut Editing) -> bool,
    ) -> bool {
        let continues = typing
            && edit.selection().is_empty()
            && self.typing.is_some_and(|(at, when)| {
                at == edit.cursor && now.duration_since(when) < TYPING_PAUSE
            });
        let before = (edit.marked.is_none() && !continues).then(|| edit.clone());
        let changed = change(edit);
        if (changed || edit.marked.is_some())
            && let Some(before) = before
        {
            self.record(before);
        }
        self.typing = (typing && changed).then_some((edit.cursor, now));
        changed
    }

    pub(super) fn record(&mut self, edit: Editing) {
        self.break_run();
        self.redo = Stack::default();
        self.undo.push(edit);
    }

    pub(super) fn available(&self, redo: bool) -> bool {
        let stack = if redo { &self.redo } else { &self.undo };
        !stack.steps.is_empty()
    }

    pub(super) fn restore(&mut self, redo: bool, edit: &mut Editing) -> bool {
        self.break_run();
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let Some(step) = from.pop() else { return false };
        to.push(std::mem::replace(edit, step));
        true
    }
}

#[cfg(test)]
#[path = "history/sheprd_tests.rs"]
mod tests;
