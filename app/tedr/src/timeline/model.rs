use super::zeron_viewport::Viewport;
use chat_list::EntryId;
use std::hash::{DefaultHasher, Hash, Hasher};
// The selection projection stores its rich/plain flag in the low bit.
fn fingerprint(v: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish() >> 1
}
use gpui::SharedString;
use std::collections::{HashMap, HashSet};
use tedr_protocol::timeline::{Batch, Entry};

const MAX_ENTRIES: usize = 16384;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const CHUNK: usize = 3072;
#[cfg(test)]
mod tests;

pub(super) struct Message {
    pub(super) entry: Entry,
    base: u64,
    blocks: Vec<SharedString>,
}

#[derive(Clone)]
pub(super) struct Row {
    pub revision: u64,
    message: usize,
    pub key: EntryId,
    pub id: SharedString,
    pub kind: SharedString,
    pub title: SharedString,
    pub body: SharedString,
    pub first: bool,
    pub nested: bool,
    pub divider: bool,
    pub completed: bool,
    pub failed: bool,
    pub time: SharedString,
    pub answer: Option<(usize, usize)>,
    pub prompt: Option<usize>,
    pub expanded: bool,
}

#[derive(Default)]
pub(super) struct Transcript {
    messages: Vec<Message>,
    pub expanded: HashSet<String>,
    pub groups: HashSet<String>,
    pub feed: Viewport,
    pub rows: Vec<Row>,
    pub stale: Option<String>,
    pub loaded: bool,
    pub has_more: bool,
}

fn blocks(text: &str) -> Vec<SharedString> {
    let mut out = Vec::new();
    let mut rest = text;
    while rest.len() > CHUNK {
        let limit = rest.floor_char_boundary(CHUNK);
        let n = rest[..limit]
            .rfind('\n')
            .filter(|&i| i > limit / 2)
            .map_or(limit, |i| i + 1);
        out.push(rest[..n].to_owned().into());
        rest = &rest[n..];
    }
    if !rest.is_empty() || out.is_empty() {
        out.push(rest.to_owned().into());
    }
    out
}

fn update_blocks(entry: &Entry, previous: &mut Vec<SharedString>) {
    use pulldown_cmark::{Event, Options, Parser};
    if entry.kind == "user" {
        *previous = vec![entry.text.clone().into()];
        return;
    }
    if entry.kind != "assistant" {
        *previous = blocks(&entry.text);
        return;
    }
    // Revisit the last open block; a later line can turn it into a table or heading.
    let mut offset = 0;
    let mut keep = 0;
    for block in previous.iter().take(previous.len().saturating_sub(1)) {
        if !entry.text[offset..].starts_with(block.as_ref()) {
            break;
        }
        offset += block.len();
        keep += 1;
    }
    if offset > 0 && !entry.text[offset..].starts_with(|c: char| !c.is_whitespace()) {
        offset = 0;
        keep = 0;
    }
    previous.truncate(keep);
    let tail = &entry.text[offset..];
    let mut depth = 0;
    let mut start = 0;
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH;
    for (event, range) in Parser::new_ext(tail, options).into_offset_iter() {
        if depth == 0 && range.start > start && !tail[start..range.start].trim().is_empty() {
            previous.push(tail[start..range.start].to_owned().into());
            start = range.start;
        }
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth -= 1,
            _ => {}
        }
    }
    if start < tail.len() || previous.is_empty() {
        previous.push(tail[start..].to_owned().into());
    }
}
fn bytes(e: &Entry) -> usize {
    e.text.len()
        + e.image.as_ref().map_or(0, String::len)
        + e.id.len()
        + e.kind.len()
        + e.name.as_ref().map_or(0, String::len)
        + e.call_id.as_ref().map_or(0, String::len)
}

impl Transcript {
    pub fn text(&self, row: &Row) -> &str {
        &self.messages[row.message].entry.text
    }
    pub fn prompt(&self, index: usize) -> String {
        self.messages[index].entry.text.clone()
    }
    pub fn answer(&self, range: (usize, usize)) -> String {
        self.messages[range.0..=range.1]
            .iter()
            .filter(|m| m.entry.kind == "assistant")
            .map(|m| m.entry.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    }
    pub fn source(&self, row: &Row) -> Option<&str> {
        self.messages.get(row.message)?.entry.image.as_deref()
    }
    pub fn apply(&mut self, batch: Batch) {
        self.stale = batch.stale.then(|| {
            match batch.reason.as_deref() {
                Some("auth_required") => "Agent 需要登录，请完成身份验证",
                Some("no_agent_session") => "无法确认 Agent 会话 ID，未读取其他会话的记录",
                Some("record_not_found") => "尚未找到对应的聊天记录",
                Some("machine_changed" | "association_changed") => "会话关联已变化",
                Some("unknown_session") => "当前会话不可用",
                Some("offline") => "机器离线",
                Some("record_replaced") => "记录文件已更换",
                _ => "暂时无法读取聊天记录",
            }
            .to_owned()
        });
        if batch.stale && batch.entries.is_empty() {
            return;
        }
        self.loaded = true;
        if let Some(more) = batch.has_more {
            self.has_more = more;
        } else if batch.reset {
            self.has_more = false;
        }
        let reset = batch.reset && !batch.stale;
        let prepend = batch.prepend && !reset;
        let original = self.messages.len();
        let mut old = HashMap::new();
        if reset {
            old.extend(self.messages.drain(..).map(|m| (m.entry.id.clone(), m)));
        }
        let mut indices: HashMap<_, _> = self
            .messages
            .iter()
            .enumerate()
            .map(|(i, m)| (m.entry.id.clone(), i))
            .collect();
        let mut changed = reset;
        for entry in batch.entries {
            if entry.id.is_empty() {
                continue;
            }
            if let Some(&index) = indices.get(&entry.id) {
                if prepend {
                    continue;
                }
                let m = &mut self.messages[index];
                if m.entry != entry {
                    update_blocks(&entry, &mut m.blocks);
                    m.entry = entry;
                    changed = true;
                }
                continue;
            }
            changed = true;
            indices.insert(entry.id.clone(), self.messages.len());
            if let Some(mut m) = old.remove(&entry.id) {
                if m.entry != entry {
                    update_blocks(&entry, &mut m.blocks);
                    m.entry = entry;
                }
                self.messages.push(m);
            } else {
                let base = fingerprint(&entry.id);
                let mut parts = vec![];
                update_blocks(&entry, &mut parts);
                self.messages.push(Message {
                    base,
                    blocks: parts,
                    entry,
                });
            }
        }
        if !changed {
            return;
        }
        if prepend {
            self.messages.rotate_left(original);
        }
        let mut total = 0;
        let keep = self
            .messages
            .iter()
            .rev()
            .take(MAX_ENTRIES)
            .take_while(|m| {
                total += bytes(&m.entry);
                total <= MAX_BYTES
            })
            .count();
        if self.messages.len() > keep {
            self.has_more = false;
        }
        self.messages.drain(..self.messages.len() - keep);
        let live: HashSet<_> = self.messages.iter().map(|m| m.entry.id.as_str()).collect();
        self.expanded.retain(|id| live.contains(id.as_str()));
        self.groups.retain(|id| live.contains(id.as_str()));
        self.prepare(reset);
    }
    pub fn toggle(&mut self, id: &str) {
        if !self.expanded.remove(id) {
            self.expanded.insert(id.to_owned());
        }
        self.prepare(false);
    }
    pub fn process(&mut self, id: &str) {
        if !self.groups.remove(id) {
            self.groups.insert(id.to_owned());
        }
        self.prepare(false);
    }
    fn prepare(&mut self, _reset: bool) {
        let mut rows = Vec::new();
        let mut start = 0;
        let mut prompt = None;
        while start < self.messages.len() {
            if self.messages[start].entry.kind == "user" {
                prompt = Some(start);
                self.push(&mut rows, start, false, false, None, None);
                start += 1;
                continue;
            }
            let end = start
                + self.messages[start..]
                    .iter()
                    .take_while(|m| m.entry.kind != "user")
                    .count();
            let group = super::zeron_groups::rows_for_entry(&self.messages, start..end);
            let mut grouped = HashSet::new();
            if let Some(group) = group {
                grouped.extend(group.visible.iter().copied());
                grouped.extend(group.linked.values().flatten().copied());
                let first = group.visible[0];
                if grouped.len() == 1 && self.messages[first].entry.kind == "thinking" {
                    self.push(&mut rows, first, false, group.done, None, None);
                } else {
                    self.process_rows(&mut rows, group);
                }
            }
            let mut answers = (start..end)
                .filter(|i| !grouped.contains(i) && self.messages[*i].entry.kind == "assistant");
            let first_answer = answers.next();
            let last_answer = answers.next_back().or(first_answer);
            for i in start..end {
                if grouped.contains(&i) {
                    continue;
                }
                let answer = first_answer
                    .filter(|_| Some(i) == last_answer)
                    .map(|a| (a, i));
                self.push(&mut rows, i, false, false, answer, prompt);
            }
            start = end;
        }
        self.feed.sync(&self.rows, &rows);
        self.rows = rows;
    }

    fn process_rows(&self, rows: &mut Vec<Row>, group: super::zeron_groups::Group) {
        let super::zeron_groups::Group {
            visible,
            linked,
            summary: title,
            failed,
            done,
        } = group;
        let first = visible[0];
        let m = &self.messages[first];
        let open = self.groups.contains(&m.entry.id);
        let header = rows.len();
        rows.push(Row {
            revision: fingerprint((&title, open, done)),
            message: first,
            key: EntryId((m.base << 20) + (1 << 19)),
            id: m.entry.id.clone().into(),
            kind: "process".into(),
            title: title.into(),
            body: "".into(),
            first: true,
            nested: false,
            divider: false,
            completed: done,
            failed,
            time: "".into(),
            answer: None,
            prompt: None,
            expanded: open,
        });
        if open || failed {
            for i in visible {
                let error = matches!(
                    self.messages[i].entry.status.as_deref(),
                    Some("error" | "failed")
                );
                if !open && !error {
                    continue;
                }
                let children = linked.get(&i);
                self.push(rows, i, true, children.is_some() || done, None, None);
                if let Some(children) = children
                    && (error || self.expanded.contains(&self.messages[i].entry.id))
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
        if open {
            let mut tail = rows[header].clone();
            tail.kind = "process-end".into();
            tail.key = EntryId(tail.key.0 + 1);
            tail.title = "收起过程".into();
            rows.push(tail);
        }
        if let Some(last) = rows.last_mut() {
            last.divider = done;
        }
    }

    fn push(
        &self,
        rows: &mut Vec<Row>,
        message: usize,
        nested: bool,
        completed: bool,
        answer: Option<(usize, usize)>,
        prompt: Option<usize>,
    ) {
        self.push_inner(rows, message, nested, completed, answer, prompt, false);
    }
    fn push_inner(
        &self,
        rows: &mut Vec<Row>,
        message: usize,
        nested: bool,
        completed: bool,
        answer: Option<(usize, usize)>,
        prompt: Option<usize>,
        linked: bool,
    ) {
        let m = &self.messages[message];
        let e = &m.entry;
        let expanded = linked || self.expanded.contains(&e.id) || nested && e.kind == "thinking";
        let fold = matches!(e.kind.as_str(), "thinking" | "tool" | "result" | "diff");
        let name = e.name.as_deref().unwrap_or("");
        let title: SharedString = match e.kind.as_str() {
            "thinking" => "思考过程",
            "tool" | "diff" | "approval_diff" if !name.is_empty() => name,
            "tool" => "工具",
            "diff" => "文件变更",
            "result" => "执行结果",
            "question" => "提问",
            "approval" => "等待审批",
            "image" => "图片附件",
            _ => "",
        }
        .to_owned()
        .into();
        let length = if fold && !expanded { 1 } else { m.blocks.len() };
        for (i, body) in m.blocks.iter().take(length).enumerate() {
            let last = i + 1 == length;
            rows.push(Row {
                revision: fingerprint((
                    body.as_ref(),
                    &title,
                    &e.status,
                    expanded,
                    completed,
                    last && answer.is_some(),
                    &e.time,
                    &e.image,
                )),
                message,
                key: EntryId((m.base << 20) + i as u64),
                id: e.id.clone().into(),
                kind: e.kind.clone().into(),
                title: title.clone(),
                body: body.clone(),
                first: i == 0,
                nested,
                divider: false,
                completed: completed || e.status.as_deref() == Some("done"),
                failed: matches!(e.status.as_deref(), Some("error" | "failed")),
                time: e.time.clone().unwrap_or_default().into(),
                answer: answer.filter(|_| last),
                prompt,
                expanded,
            });
        }
    }
}
