//! Rust adaptation of Orca bab3c9a4 native-chat-turn-grouping and native-chat-turn-fold.
//! Copyright (c) 2026 Lovecast Inc., MIT. See core/UPSTREAM.md.
use super::*;
use tedr_protocol::timeline::{TurnStatus, visible_replies};

fn tool_class(e: &Entry) -> &str {
    match e.name.as_deref().unwrap_or("") {
        "commandExecution" | "exec_command" | "exec" | "bash" | "Bash" | "shell" => "exec",
        "read" | "Read" | "read_file" => "read",
        "search" | "grep" | "glob" | "web_search" => "search",
        "write" | "edit" | "apply_patch" | "fileChange" => "edit",
        name => name,
    }
}
fn work(e: &Entry) -> bool {
    matches!(e.kind.as_str(), "thinking" | "tool" | "result" | "diff")
        || (e.kind == "plan" && e.status.as_deref() != Some("removed"))
}
fn tools(e: &Entry) -> bool {
    matches!(e.kind.as_str(), "tool" | "result" | "diff")
}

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
    pub(super) fn prepare(&mut self, _reset: bool) {
        self.project_from((0, 0));
    }
    pub(super) fn project_from(&mut self, (first_message, first_row): (usize, usize)) {
        self.generation = self.generation.wrapping_add(1);
        let mut rows = Vec::new();
        let mut start = first_message;
        let mut active = HashSet::new();
        let mut headers = HashSet::new();
        while start < self.messages.len() {
            self.tail = (start, first_row + rows.len());
            let head = &self.messages[start].entry;
            let mut end = start + 1;
            let mut native = head.turn.id.as_str();
            while end < self.messages.len() {
                let next = &self.messages[end].entry;
                if (next.kind == "user" && (native.is_empty() || next.turn.id.is_empty()))
                    || (!next.turn.id.is_empty() && !native.is_empty() && next.turn.id != native)
                {
                    break;
                }
                if native.is_empty() {
                    native = &next.turn.id;
                }
                end += 1;
            }
            let mut prompt = (head.kind == "user").then_some(start);
            let mut first = start + usize::from(prompt.is_some());
            while first < end
                && !self.messages[first].entry.output_image()
                && matches!(
                    self.messages[first].entry.kind.as_str(),
                    "image" | "attachment"
                )
            {
                self.push(&mut rows, first, false, false, None, None);
                first += 1;
            }
            if prompt.is_some() && !(first > start + 1 && head.text == "（图片）") {
                self.push(&mut rows, start, false, false, None, None);
            }
            if first == end {
                start = end;
                continue;
            }
            let entry = |i: usize| &self.messages[i].entry;
            let status = (start..end).rev().find_map(|i| entry(i).turn.status);
            let running = matches!(status, Some(TurnStatus::Running | TurnStatus::Waiting));
            let replies = visible_replies((start..end).map(entry));
            let last_answer = replies.iter().max().map(|i| start + i);
            let answer = last_answer.map(|last| {
                let mut i = last;
                while i > first && replies.contains(&(i - 1 - start)) {
                    i -= 1;
                }
                i
            });
            let boundary = answer.unwrap_or(end);
            let foldable = |i: usize| {
                let e = entry(i);
                work(e) || (e.kind == "assistant" && !replies.contains(&(i - start)))
            };
            let process = (first..end).find(|&i| foldable(i));
            let key = format!("turn:{}", if native.is_empty() { &head.id } else { native });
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
            let mut i = first;
            let mut header = None;
            while i < end {
                if entry(i).kind == "plan" && entry(i).status.as_deref() == Some("removed") {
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
                        self.push(&mut rows, i, false, false, None, None);
                        i += 1;
                    }
                    if i == user + 1 || entry(user).text != "（图片）" {
                        self.push(&mut rows, user, false, false, None, None);
                    }
                    continue;
                }
                if process == Some(i) {
                    let title = if running {
                        "正在处理…".into()
                    } else {
                        (start..end)
                            .rev()
                            .find(|&n| entry(n).turn.duration_ms.is_some())
                            .map_or_else(|| "查看过程".into(), |n| entry(n).turn.label())
                    };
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
                if foldable(i) {
                    if !open {
                        i += 1;
                        continue;
                    }
                    if tools(entry(i)) {
                        let begin = i;
                        let mut class = None;
                        while i < end && tools(entry(i)) {
                            if entry(i).kind == "tool" {
                                let next = tool_class(entry(i));
                                if class.is_some_and(|c| c != next) {
                                    break;
                                }
                                class = Some(next);
                            }
                            i += 1;
                        }
                        self.tool_rows(&mut rows, begin..i, !running);
                        continue;
                    }
                    self.push(&mut rows, i, true, !running, None, None);
                } else {
                    let range = answer.filter(|_| last_answer == Some(i)).map(|a| (a, i));
                    self.push(&mut rows, i, false, false, range, prompt);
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
            if answer.is_none() && status == Some(TurnStatus::Completed) && process.is_some() {
                let mut r = self.header(first, &key, "notice", "已完成".into(), false, true);
                r.body = "已完成".into();
                rows.push(r);
            }
            if matches!(
                status,
                Some(TurnStatus::Interrupted | TurnStatus::Failed | TurnStatus::Unconfirmed)
            ) && !(first..end).any(|i| entry(i).kind == "error")
            {
                let label = match status {
                    Some(TurnStatus::Interrupted) => "已中断",
                    Some(TurnStatus::Unconfirmed) => "执行结果未确认",
                    _ => "任务未完成",
                };
                let mut r = self.header(first, &key, "notice", label.into(), false, true);
                r.body = label.into();
                rows.push(r);
            }
            start = end;
        }
        if first_message == 0 {
            self.groups.retain(|id| !id.starts_with("turn:") || headers.contains(id));
            self.manual_closed.retain(|id| headers.contains(id));
            self.auto_open = active;
        } else {
            self.auto_open.retain(|id| !headers.contains(id));
            self.auto_open.extend(active);
        }
        self.feed.sync_from(&self.rows, &rows, first_row);
        self.changed_from=first_row;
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
            id: key.to_owned().into(),
            key: EntryId((fingerprint((key, kind)) << 20) + (1 << 19)),
            revision: fingerprint((&title, expanded, completed)),
            kind: kind.to_owned().into(),
            title: title.into(),
            body: "".into(),
            first: true,
            nested: kind == "tools",
            divider: false,
            failed: false,
            completed,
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
        let key = &self.messages[first].entry.id;
        let open = self.groups.contains(key);
        let mut header = self.header(first, key, "tools", group.summary, open, group.done);
        header.failed = group.failed;
        rows.push(header);
        if !open {
            return;
        }
        for i in group.visible {
            let id = &self.messages[i].entry.id;
            self.push(rows, i, true, done, None, None);
            if self.expanded.contains(id)
                && let Some(children) = group.linked.get(&i)
            {
                for &child in children {
                    let from = rows.len();
                    self.push_inner(rows, child, true, true, None, None, true);
                    for row in &mut rows[from..] {
                        row.first = false;
                        row.expanded = true;
                    }
                }
            }
        }
    }
}
