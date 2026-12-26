use chat_list::{EntryId, Feed};
use gpui::SharedString;
use std::collections::{HashMap, HashSet};
use tedr_protocol::timeline::{Batch, Entry};

const MAX_ENTRIES: usize = 16384;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const CHUNK: usize = 3072;
#[cfg(test)]
mod tests;

struct Message {
    entry: Entry,
    base: u64,
    revision: u64,
    blocks: Vec<SharedString>,
}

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
    next: u64,
    pub feed: Feed,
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
                    m.blocks = blocks(&entry.text);
                    m.entry = entry;
                    m.revision += 1;
                    changed = true;
                }
                continue;
            }
            changed = true;
            indices.insert(entry.id.clone(), self.messages.len());
            if let Some(mut m) = old.remove(&entry.id) {
                if m.entry != entry {
                    m.blocks = blocks(&entry.text);
                    m.entry = entry;
                    m.revision += 1;
                }
                self.messages.push(m);
            } else {
                self.next += 1;
                self.messages.push(Message {
                    base: self.next,
                    revision: 1,
                    blocks: blocks(&entry.text),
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
    fn prepare(&mut self, reset: bool) {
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
            let kind = |i: usize| self.messages[i].entry.kind.as_str();
            let step = |i| matches!(kind(i), "thinking" | "tool" | "result" | "diff");
            let last_step = (start..end).rfind(|&i| step(i));
            let last_answer = (start..end).rfind(|&i| kind(i) == "assistant");
            let done = last_answer.is_some_and(|a| last_step.is_none_or(|s| a > s));
            let progress = |i| done && kind(i) == "assistant" && last_step.is_some_and(|s| i < s);
            let steps: Vec<_> = (start..end).filter(|&i| step(i) || progress(i)).collect();
            let first_answer = (start..end).find(|&i| kind(i) == "assistant" && !progress(i));
            if let Some(&first) = steps.first() {
                if steps.len() == 1 && kind(first) == "thinking" {
                    self.push(&mut rows, first, false, done, None, None);
                } else {
                    self.process_rows(&mut rows, &steps, done);
                }
            }
            for i in start..end {
                if step(i) || progress(i) {
                    continue;
                }
                let answer = first_answer
                    .filter(|_| Some(i) == last_answer)
                    .map(|a| (a, i));
                self.push(&mut rows, i, false, false, answer, prompt);
            }
            start = end;
        }
        let keys = rows.iter().map(|r| (r.key, r.revision)).collect();
        self.rows = rows;
        self.feed.sync(keys, reset);
    }

    fn process_rows(&self, rows: &mut Vec<Row>, steps: &[usize], done: bool) {
        let first = steps[0];
        let m = &self.messages[first];
        let open = self.groups.contains(&m.entry.id);
        let mut owners = HashMap::new();
        let mut linked: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut visible = Vec::new();
        let mut count = 0;
        for &i in steps {
            let e = &self.messages[i].entry;
            if let Some(call) = e.call_id.as_deref().filter(|s| !s.is_empty()) {
                if matches!(e.kind.as_str(), "result" | "diff")
                    && let Some(&owner) = owners.get(call)
                {
                    linked.entry(owner).or_default().push(i);
                    continue;
                }
                if matches!(e.kind.as_str(), "tool" | "diff") {
                    owners.insert(call, i);
                }
            }
            if matches!(e.kind.as_str(), "tool" | "diff" | "result") {
                count += 1;
            }
            visible.push(i);
        }
        let title = match (count, done) {
            (0, true) => "思考完成".to_owned(),
            (0, false) => "思考过程".to_owned(),
            (_, true) => format!("已完成 · {count} 项操作"),
            (_, false) => format!("{count} 项操作"),
        };
        rows.push(Row {
            revision: m.revision * 2 + u64::from(open),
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
            time: "".into(),
            answer: None,
            prompt: None,
            expanded: open,
        });
        if open {
            for i in visible {
                let children = linked.get(&i);
                self.push(rows, i, true, children.is_some() || done, None, None);
                if let Some(children) = children
                    && self.expanded.contains(&self.messages[i].entry.id)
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
            "tool" | "diff" if !name.is_empty() => name,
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
                revision: m.revision * 4
                    + u64::from(expanded) * 2
                    + u64::from(last && answer.is_some()),
                message,
                key: EntryId((m.base << 20) + i as u64),
                id: e.id.clone().into(),
                kind: e.kind.clone().into(),
                title: title.clone(),
                body: body.clone(),
                first: i == 0,
                nested,
                divider: false,
                completed,
                time: e.time.clone().unwrap_or_default().into(),
                answer: answer.filter(|_| last),
                prompt,
                expanded,
            });
        }
    }
}
