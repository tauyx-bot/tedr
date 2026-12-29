//! Rust adaptation of Orca bab3c9a4 native-chat-turn-grouping and native-chat-turn-fold.
//! Copyright (c) 2026 Lovecast Inc., MIT. See core/UPSTREAM.md.
use super::*;
use tedr_protocol::timeline::project_turns;

impl Transcript {
    pub fn process(&mut self, key: &str) {
        if self.groups.remove(key) || self.auto_open.remove(key) {
            self.manual_closed.insert(key.into());
        } else {
            self.manual_closed.remove(key);
            self.groups.insert(key.into());
        }
        self.prepare(false);
    }
    pub(super) fn prepare(&mut self, reset: bool) {
        self.project_from((0, 0), reset && !self.preserve_reading);
    }
    pub(super) fn project_from(
        &mut self,
        (first_message, first_row): (usize, usize),
        snapshot: bool,
    ) {
        // Search swaps independent transcripts under the same chat instance.
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.generation = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut rows = Vec::new();
        let mut active = HashSet::new();
        let mut headers = HashSet::new();
        let entry = |i: usize| &self.messages[i].entry;
        self.tail = (0, 0);
        for turn in project_turns(first_message, self.messages.len(), entry) {
            let start = turn.start;
            self.tail = if turn.continued {
                (0, 0)
            } else {
                (start, first_row + rows.len())
            };
            let (end, running, process) = (turn.end, turn.running, turn.process);
            let key = turn.key.clone();
            let boundary = turn.answer.as_ref().map_or(end, |parts| parts[0]);
            let mut prompt = turn.prompt;
            let mut open = false;
            if process.is_some() {
                headers.insert(key.clone());
                let keep = self.auto_open.contains(&key) && self.preserve_reading;
                if (running || keep)
                    && !self.manual_closed.contains(&key)
                    && !self.groups.contains(&key)
                {
                    active.insert(key.clone());
                }
                open = active.contains(&key) || self.groups.contains(&key);
            }
            let mut i = start;
            let mut header = None;
            while i < end {
                if entry(i).removed() {
                    i += 1;
                    continue;
                }
                if entry(i).kind == "user" {
                    prompt = Some(i);
                    let user = i;
                    i += 1;
                    while i < end
                        && !entry(i).output_image()
                        && matches!(entry(i).kind.as_str(), "image" | "attachment")
                    {
                        if !entry(i).removed() {
                            self.push(&mut rows, i, Placement::Body, None, None);
                        }
                        i += 1;
                    }
                    if i == user + 1 || !entry(user).text.trim().is_empty() {
                        self.push(&mut rows, user, Placement::Body, None, None);
                    }
                    continue;
                }
                if process == Some(i) {
                    let title = turn.title.clone();
                    header = Some(rows.len());
                    rows.push(self.header(i, &key, "process", title, open, !running));
                }
                if i == boundary
                    && open
                    && !running
                    && let Some(h) = header
                    && (rows.len() - h > 7
                        || rows[h + 1..]
                            .iter()
                            .any(|r| r.kind.as_ref() == "tools" && r.expanded))
                {
                    Self::close_row(&mut rows, h);
                }
                if turn.folds(i, entry(i)) {
                    if !open {
                        i += 1;
                        continue;
                    }
                    let first = rows.len();
                    if entry(i).tool_activity() {
                        let begin = i;
                        let mut class = None;
                        while i < end && !entry(i).removed() && entry(i).tool_activity() {
                            if entry(i).kind == "tool" {
                                let next = entry(i).tool_class();
                                if class.is_some_and(|c| c != next) {
                                    break;
                                }
                                class = Some(next);
                            }
                            i += 1;
                        }
                        self.tool_rows(&mut rows, begin..i, !running);
                    } else {
                        self.push(&mut rows, i, Placement::Activity(!running), None, None);
                        i += 1;
                    }
                    let parent = header.map(|h| rows[h].key);
                    for row in &mut rows[first..] {
                        row.fold_parent = parent;
                    }
                    continue;
                } else {
                    let range = turn
                        .answer
                        .as_ref()
                        .filter(|parts| parts.last() == Some(&i));
                    self.push(&mut rows, i, Placement::Body, range, prompt);
                }
                i += 1;
            }
            if open
                && !running
                && boundary == end
                && let Some(h) = header
                && rows.len() - h > 7
            {
                Self::close_row(&mut rows, h);
            }
            if let Some(label) = turn.notice {
                let mut r = self.header(start, &key, "notice", label.into(), false, true);
                r.body = label.into();
                rows.push(r);
            }
        }
        if first_message == 0 {
            self.groups
                .retain(|id| !id.starts_with("turn:") || headers.contains(id));
            self.manual_closed.retain(|id| headers.contains(id));
            self.auto_open = active;
        } else {
            self.auto_open.retain(|id| !headers.contains(id));
            self.auto_open.extend(active);
        }
        let keys: Vec<_> = self.rows[first_row..]
            .iter()
            .chain(&rows)
            .map(|r| (r.key, r.revision))
            .collect();
        let (old, new) = keys.split_at(self.rows.len() - first_row);
        chat_list::sheprd_list::sync_view(
            &self.feed.list,
            &mut self.feed.glide,
            first_row,
            old,
            new,
            snapshot,
            |ix| {
                let removed = &self.rows[ix];
                if let Some(row) = rows.iter().find(|r| r.id == removed.id) {
                    return Some(row.key);
                }
                let parent = removed.fold_parent?;
                rows.iter()
                    .find(|r| r.key == parent && !r.expanded)
                    .map(|r| r.key)
            },
        );
        self.changed_from = first_row;
        self.rows.truncate(first_row);
        self.rows.extend(rows);
    }
    fn header(
        &self,
        i: usize,
        key: &str,
        kind: &str,
        title: String,
        expanded: bool,
        completed: bool,
    ) -> Row {
        Row {
            message: i,
            media: None,
            id: key.to_owned().into(),
            key: EntryId((fingerprint((key, kind)) << 20) + (1 << 19)),
            revision: fingerprint((&title, expanded, completed)),
            kind: kind.to_owned().into(),
            title: title.into(),
            body: "".into(),
            first: true,
            nested: kind == "tools",
            fold_parent: None,
            divider: false,
            failed: false,
            time: "".into(),
            answer: None,
            prompt: None,
            expanded,
        }
    }
    fn close_row(rows: &mut Vec<Row>, h: usize) {
        let mut r = rows[h].clone();
        r.kind = "process-end".into();
        r.key = EntryId(r.key.0 + 1);
        r.title = "收起过程".into();
        rows.push(r);
    }
    fn tool_rows(&self, rows: &mut Vec<Row>, range: std::ops::Range<usize>, done: bool) {
        let Some(group) = super::super::zeron_groups::rows_for_entry(&self.messages, range, done)
        else {
            return;
        };
        let Some(&first) = group.visible.first() else {
            return;
        };
        let first_entry = &self.messages[first].entry;
        if group.visible.len() != 1 || first_entry.name.as_deref() != Some("subagent") {
            let key = &first_entry.id;
            let open = self.groups.contains(key);
            let mut header = self.header(first, key, "tools", group.summary, open, group.done);
            header.failed = group.failed;
            rows.push(header);
            if !open {
                return;
            }
        }
        for i in group.visible {
            let entry = &self.messages[i].entry;
            let id = &entry.id;
            let first = rows.len();
            self.push(rows, i, Placement::Activity(done), None, None);
            if self.expanded.contains(id)
                && let Some(children) = group.linked.get(&i)
            {
                if entry.tool_class() == tedr_protocol::timeline::ToolClass::SubAgent
                    && entry.detail_text() == entry.text
                {
                    rows.truncate(first + 1);
                    if let Some(header) = rows.get_mut(first) {
                        header.body = SharedString::default();
                    }
                }
                for &child in children {
                    let from = rows.len();
                    self.push(rows, child, Placement::Linked, None, None);
                    for row in &mut rows[from..] {
                        row.first = false;
                        row.expanded = true;
                    }
                }
            }
        }
    }
}
