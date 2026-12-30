use super::viewport::Viewport;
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
use std::sync::Arc;
use tedr_protocol::timeline::{Batch, Entry};

const MAX_ENTRIES: usize = 16384;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const CHUNK: usize = 3072;
mod orca_turns;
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
    media: Option<usize>,
    pub key: EntryId,
    pub id: SharedString,
    pub kind: SharedString,
    pub title: SharedString,
    pub body: SharedString,
    pub first: bool,
    pub nested: bool,
    pub fold_parent: Option<EntryId>,
    pub divider: bool,
    pub failed: bool,
    pub time: SharedString,
    pub answer: Option<Arc<[usize]>>,
    pub prompt: Option<usize>,
    pub expanded: bool,
}

impl Row {
    pub(super) fn rich_text(&self) -> bool {
        matches!(
            self.kind.as_ref(),
            "assistant" | "user" | "plan" | "compaction" | "thinking"
        ) && !self.collapsed()
            && !self.body.is_empty()
    }
    pub(super) fn disclosure(&self) -> bool {
        match self.kind.as_ref() {
            "user" | "error" => !self.title.is_empty(),
            "thinking" => !self.nested,
            "plan" | "tool" | "result" | "diff" | "compaction" => true,
            _ => false,
        }
    }
    pub(super) fn collapsed(&self) -> bool {
        !self.expanded && self.disclosure()
    }
}

#[derive(Default)]
pub(super) struct Transcript {
    pub generation: u64,
    pub size: usize,
    pub changed_from: usize,
    pub sending: Option<String>,
    tail: (usize, usize),
    messages: Vec<Message>,
    helpers: std::collections::HashMap<String, usize>,
    pub folds: Folds,
    pub preserve_reading: bool,
    external_running: Option<String>,
    pub feed: Viewport,
    pub rows: Vec<Row>,
    pub stale: Option<tedr_protocol::timeline::HistoryIssue>,
    pub loaded: bool,
    pub has_more: bool,
    /// An update did not continue what is shown; the session has to be read again.
    pub gap: bool,
}

#[derive(Default, Clone, PartialEq, Eq)]
pub(super) struct Folds {
    pub groups: HashMap<String, bool>,
    pub details: HashSet<String>,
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
    if matches!(entry.kind.as_str(), "user" | "plan") {
        *previous = vec![entry.text.clone().into()];
        return;
    }
    if entry.kind != "assistant" {
        *previous = blocks(
            entry
                .failure_parts()
                .map_or_else(|| entry.detail_text(), |(_, details)| details),
        );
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
    // Without a blank line in between, the next characters may still join the block above:
    // a lone "|" is a paragraph until it becomes a table row.
    while keep > 0 && !previous[keep - 1].ends_with("\n\n") {
        keep -= 1;
        offset -= previous[keep].len();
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
fn patch_tool(tool: &mut Entry, patch: &Entry) -> bool {
    if tool.kind != "tool"
        || tool.turn.id != patch.turn.id
        || tool.removed()
        || tool.status == patch.status
        || (tool.tool_class() == tedr_protocol::timeline::ToolClass::SubAgent
            && patch.stale_replay(tool))
    {
        return false;
    }
    tool.status.clone_from(&patch.status);
    true
}

fn bytes(e: &Entry) -> usize {
    use tedr_protocol::timeline::ContentBlock;
    e.text.len()
        + e.blocks
            .iter()
            .map(|b| match b {
                ContentBlock::OutputImage => 0,
                ContentBlock::InlineImage { data } => data.len(),
                ContentBlock::PlanStep { title, .. } => title.len(),
                ContentBlock::ToolCall { name, input, .. } => {
                    name.len() + input.as_ref().map_or(0, String::len)
                }
                ContentBlock::Resource { name, uri } => name.len() + uri.len(),
            })
            .sum::<usize>()
        + e.image.as_ref().map_or(0, String::len)
        + e.id.len()
        + e.kind.len()
        + e.name.as_ref().map_or(0, String::len)
        + e.call_id.as_ref().map_or(0, String::len)
}

impl Transcript {
    pub fn user_side(&self, row: &Row) -> bool {
        row.kind == "user"
            || (matches!(row.kind.as_ref(), "attachment" | "image")
                && row.media.is_none()
                && self
                    .messages
                    .get(row.message)
                    .is_some_and(|m| !m.entry.output_image()))
    }
    pub fn preview(&self, row: &Row) -> &str {
        &self.messages[row.message].entry.text
    }
    pub(super) fn helper_status(&self, native: &str) -> Option<&str> {
        self.messages
            .get(*self.helpers.get(native)?)?
            .entry
            .status
            .as_deref()
    }
    pub(super) fn tool_class(&self, row: &Row) -> tedr_protocol::timeline::ToolClass<'_> {
        self.messages[row.message].entry.tool_class()
    }
    pub(super) fn external_activity(&mut self, id: Option<&str>) -> bool {
        if self.external_running.as_deref() == id {
            return false;
        }
        self.external_running = id.map(str::to_owned);
        self.prepare(false);
        true
    }
    pub(super) fn task_row_status(&self, row: &Row) -> Option<&str> {
        let e = &self.messages.get(row.message)?.entry;
        let latest = self
            .helpers
            .get(self.helper(row)?)
            .and_then(|i| self.messages.get(*i))
            .filter(|m| m.entry.turn.id == e.turn.id);
        latest.map_or(e, |m| &m.entry).status.as_deref()
    }
    pub(super) fn helper(&self, row: &Row) -> Option<&str> {
        self.messages
            .get(row.message)?
            .entry
            .call_id
            .as_deref()?
            .strip_prefix("helper:")
    }
    pub fn text(&self, row: &Row) -> &str {
        self.messages[row.message].entry.detail_text()
    }
    pub fn prompt_id(&self, index: usize) -> String {
        self.messages[index].entry.id.clone()
    }
    pub fn answer(&self, parts: &[usize]) -> String {
        tedr_protocol::timeline::reply_text(parts.iter().map(|&i| &self.messages[i].entry))
    }
    pub fn source(&self, row: &Row) -> Option<&str> {
        if let [tedr_protocol::timeline::ContentBlock::InlineImage { data }] = self.content(row) {
            return Some(data);
        }
        self.messages.get(row.message)?.entry.image.as_deref()
    }
    pub fn content(&self, row: &Row) -> &[tedr_protocol::timeline::ContentBlock] {
        let Some(message) = self.messages.get(row.message) else {
            return &[];
        };
        let blocks = &message.entry.blocks;
        match row.media {
            Some(index) => blocks.get(index..=index).unwrap_or_default(),
            None => blocks,
        }
    }
    pub fn edge_id(&self, dir: i8) -> Option<String> {
        Some(
            if dir < 0 {
                self.messages.first()?
            } else {
                self.messages.last()?
            }
            .entry
            .id
            .clone(),
        )
    }
    pub(super) fn exceeds_window(&self, entries: &[Entry]) -> bool {
        self.messages.len() + entries.len() > MAX_ENTRIES
            || self.size + entries.iter().map(bytes).sum::<usize>() > MAX_BYTES
    }
    pub(super) fn latest_page(&self) -> Self {
        let mut tail = Self::default();
        let start = self.messages.len().saturating_sub(100);
        tail.folds.clone_from(&self.folds);
        tail.external_running.clone_from(&self.external_running);
        tail.apply(Batch {
            entries: self.messages[start..]
                .iter()
                .map(|m| m.entry.clone())
                .collect(),
            reset: true,
            has_more: Some(true),
            own_turn: None,
            prepend: false,
            stale: false,
            reason: None,
        });
        tail
    }
    pub fn restore_folds(&mut self, folds: Folds) {
        if self.folds != folds {
            self.folds = folds;
            self.prepare(false);
        }
    }
    pub fn reveal(&mut self, id: &str, query: &str) -> bool {
        let Some(index) = self.messages.iter().position(|m| m.entry.id == id) else {
            return false;
        };
        self.feed.hold();
        // A turn header and its notice can share the first message's index.
        let content = |r: &Row| {
            r.message == index
                && r.id.as_ref() == id
                && !matches!(r.kind.as_ref(), "process" | "tools" | "notice")
        };
        for kind in ["process", "tools"] {
            if self.rows.iter().any(content) {
                break;
            }
            if let Some(row) = self
                .rows
                .iter()
                .rev()
                .find(|r| r.message <= index && r.kind.as_ref() == kind)
                .filter(|r| !r.expanded)
            {
                let key = row.id.to_string();
                self.process(&key);
            }
        }
        if self
            .rows
            .iter()
            .any(|r| r.message == index && r.collapsed())
        {
            self.toggle(id);
        }
        // Match SQLite lower() and the reader's byte-preserving highlight rules.
        let needle = query.trim().to_ascii_lowercase();
        let hit = self.rows.iter().position(|r| {
            content(r) && (needle.is_empty() || r.body.to_ascii_lowercase().contains(&needle))
        });
        if let Some(i) = hit.or_else(|| self.rows.iter().position(content)) {
            if !needle.is_empty() {
                self.feed.reveal_match(self.rows[i].key);
            }
            self.feed.list.scroll_to(gpui::ListOffset {
                item_ix: i,
                offset_in_item: gpui::px(0.),
            });
            return true;
        }
        false
    }
    pub fn begin_prompt(&mut self, local_id: u64, text: String) {
        let id = format!("local-prompt:{local_id}");
        self.apply(Batch {
            own_turn: None,
            prepend: false,
            has_more: None,
            reset: false,
            stale: false,
            reason: None,
            entries: vec![Entry {
                id,
                kind: "user".into(),
                text,
                ..Default::default()
            }],
        });
        self.loaded = false;
    }

    pub fn pending_prompt(&self) -> bool {
        matches!(self.messages.as_slice(), [m] if m.entry.id.starts_with("local-prompt:"))
    }

    pub fn pending_send(&mut self, id: &str, text: Option<&String>) {
        if let Some(text) = text {
            self.apply(Batch {
                own_turn: None,
                prepend: false,
                has_more: None,
                reset: false,
                stale: false,
                reason: None,
                entries: vec![Entry {
                    id: id.into(),
                    kind: "user".into(),
                    text: text.clone(),
                    ..Default::default()
                }],
            });
            self.sending = Some(id.into());
        } else if self.sending.as_deref() == Some(id) {
            self.sending = None;
            self.messages.retain(|m| m.entry.id != id);
            self.size = self.messages.iter().map(|m| bytes(&m.entry)).sum();
            self.prepare(false);
        }
    }
    pub fn apply(&mut self, mut batch: Batch) {
        if let Some(id) = &self.sending
            && (batch.reset || batch.entries.iter().any(|e| &e.id == id))
        {
            self.sending = None;
        }
        if self.pending_prompt() && !batch.stale {
            if batch.entries.iter().all(Entry::is_patch) {
                return;
            }
            // The first authoritative window replaces the local user entry in this list.
            batch.reset = true;
        }
        use tedr_protocol::timeline::HistoryIssue;
        if batch.stale {
            self.stale = Some(batch.reason.unwrap_or(HistoryIssue::Unknown));
        } else if batch.reset
            || (!batch.prepend
                && (batch.entries.is_empty() || self.stale == Some(HistoryIssue::Offline)))
        {
            // A live entry confirms connectivity, not a successful history sync.
            self.stale = None;
        }
        if batch.stale && batch.entries.is_empty() {
            return;
        }
        self.loaded = true;
        self.gap &= !batch.reset;
        if let Some(more) = batch.has_more {
            self.has_more = more;
        } else if batch.reset {
            self.has_more = false;
        }
        let reset = batch.reset && !batch.stale;
        let prepend = batch.prepend && !reset;
        if !reset && batch.entries.is_empty() {
            return;
        }
        if !reset
            && !prepend
            && !batch.stale
            && let [delta] = batch.entries.as_slice()
            && let Some(last) = self.messages.last_mut()
            && last.entry.id == delta.id
            && delta.offset == Some(last.entry.text.len())
            && matches!(last.entry.kind.as_str(), "assistant" | "thinking")
            && !delta.text.is_empty()
            && self.size + delta.text.len() <= MAX_BYTES
        {
            last.entry.text.push_str(&delta.text);
            self.size += delta.text.len();
            update_blocks(&last.entry, &mut last.blocks);
            self.project_from(self.tail, false);
            return;
        }
        // A status-only update preserves ordering, content size and the helper index.
        if !reset
            && !prepend
            && let [patch] = batch.entries.as_slice()
            && patch.kind == "toolUpdate"
        {
            let Some(index) = self.messages.iter().rposition(|m| m.entry.id == patch.id) else {
                return;
            };
            let tool = &mut self.messages[index].entry;
            if tool.name.as_deref() != Some("subagent")
                && patch.status.as_deref() != Some("removed")
            {
                if patch_tool(tool, patch) {
                    let start = if index >= self.tail.0 {
                        self.tail
                    } else {
                        (0, 0)
                    };
                    self.project_from(start, false);
                }
                return;
            }
        }
        // Only independent snapshots can discard a prefix before resolving identities.
        let mut prepared = false;
        if (reset || self.messages.is_empty() && !prepend) && batch.entries.len() > MAX_ENTRIES {
            let mut ids = HashSet::with_capacity(batch.entries.len());
            if batch.entries.iter().all(|e| {
                !e.id.is_empty() && !e.is_patch() && e.offset.is_none() && ids.insert(e.id.as_str())
            }) {
                let mut total = 0;
                let mut keep = 0;
                for e in batch.entries.iter_mut().rev().take(MAX_ENTRIES) {
                    e.prepare_for_reading();
                    total += bytes(e);
                    if keep > 0 && total > MAX_BYTES {
                        break;
                    }
                    keep += 1;
                }
                batch.entries.drain(..batch.entries.len() - keep);
                prepared = true;
                self.has_more = true;
            }
        }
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
        if batch.entries.len() >= MAX_ENTRIES {
            self.messages
                .reserve_exact((MAX_ENTRIES + CHUNK).saturating_sub(self.messages.len()));
        }
        let mut changed = reset;
        for mut entry in batch.entries {
            if entry.kind == "toolUpdate" {
                if let Some(&index) = indices.get(&entry.id) {
                    changed |= patch_tool(&mut self.messages[index].entry, &entry);
                }
                continue;
            }
            if entry.kind == "turnUpdate" {
                let start = indices.get(&entry.id).copied().unwrap_or_default();
                for m in &mut self.messages[start..] {
                    changed |= m.entry.settle_turn(&entry);
                }
                continue;
            }
            if !prepared {
                entry.prepare_for_reading();
            }
            if entry.id.is_empty() {
                continue;
            }
            if let Some(offset) = entry.offset.take() {
                if let Some(&index) = indices.get(&entry.id) {
                    let m = &mut self.messages[index];
                    let shown = m.entry.text.len();
                    if offset > shown || !m.entry.text.is_char_boundary(offset) {
                        self.gap = true;
                    } else if offset + entry.text.len() > shown {
                        m.entry.text.truncate(offset);
                        m.entry.text.push_str(&entry.text);
                        update_blocks(&m.entry, &mut m.blocks);
                        changed = true;
                    }
                    continue;
                }
                if offset > 0 {
                    self.gap = true;
                    continue;
                }
            }
            if let Some(&index) = indices.get(&entry.id) {
                if prepend {
                    continue;
                }
                let m = &mut self.messages[index];
                if entry.same_item(&m.entry)
                    && entry.tool_class() == tedr_protocol::timeline::ToolClass::SubAgent
                    && entry.stale_replay(&m.entry)
                {
                    continue;
                }
                if m.entry != entry {
                    update_blocks(&entry, &mut m.blocks);
                    m.entry = entry;
                    changed = true;
                }
                continue;
            }
            changed = true;
            if !prepared {
                indices.insert(entry.id.clone(), self.messages.len());
            }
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
        let len = self.messages.len();
        let mut keep = 0;
        for i in 0..len.min(MAX_ENTRIES) {
            let index = if prepend { i } else { len - 1 - i };
            let next = total + bytes(&self.messages[index].entry);
            if i > 0 && next > MAX_BYTES {
                break;
            }
            total = next;
            keep += 1;
        }
        if prepend {
            self.messages.truncate(keep);
        } else if len > keep {
            self.messages.drain(..len - keep);
            self.has_more = true;
        }
        // Keep room for a full prepend, not an oversized import's high-water mark.
        if self.messages.capacity() > 2 * MAX_ENTRIES {
            self.messages.shrink_to(MAX_ENTRIES + CHUNK);
        }
        self.size = total;
        self.helpers.clear();
        let prune = !self.folds.details.is_empty() || !self.folds.groups.is_empty();
        let mut live = HashSet::new();
        for (i, m) in self.messages.iter().enumerate() {
            let e = &m.entry;
            if prune {
                live.insert(e.id.as_str());
            }
            if e.name.as_deref() == Some("subagent")
                && let Some(native) = e.call_id.as_deref().and_then(|s| s.strip_prefix("helper:"))
                && !self.helpers.get(native).is_some_and(|&old| {
                    let prev = &self.messages[old].entry;
                    prev.turn.id == e.turn.id
                        && Entry::stale_snapshot(
                            prev.status.as_deref(),
                            e.status.as_deref(),
                            false,
                            false,
                        )
                })
            {
                self.helpers.insert(native.to_owned(), i);
            }
        }
        self.folds.details.retain(|id| live.contains(id.as_str()));
        self.folds
            .groups
            .retain(|id, _| id.starts_with("turn:") || live.contains(id.as_str()));
        self.prepare(reset);
    }
    pub fn toggle(&mut self, id: &str) {
        if !self.folds.details.remove(id) {
            self.folds.details.insert(id.to_owned());
        }
        self.prepare(false);
    }
    // Turn projection and disclosure state live in orca_turns.

    fn push(
        &self,
        rows: &mut Vec<Row>,
        message: usize,
        place: Placement,
        answer: Option<&Arc<[usize]>>,
        prompt: Option<usize>,
    ) {
        let nested = !matches!(place, Placement::Body);
        let completed = matches!(place, Placement::Activity(true) | Placement::Linked);
        let m = &self.messages[message];
        let e = &m.entry;
        let expanded = matches!(place, Placement::Linked)
            || (self.folds.details.contains(&e.id) != (e.kind == "plan"))
            || nested && e.kind == "thinking";
        let failure = e.failure_parts().map(|(title, _)| title);
        let fold = failure.is_some()
            || e.tool_activity()
            || matches!(e.kind.as_str(), "thinking" | "compaction");
        let name = e.name.as_deref().unwrap_or("");
        let plan = e
            .implementation_plan()
            .map(|heading| format!("计划 · {heading}"));
        let title: SharedString = match e.kind.as_str() {
            "user" => plan.as_deref().unwrap_or(""),
            "error" => failure.as_deref().unwrap_or(""),
            "plan" => e
                .text
                .lines()
                .next()
                .and_then(|s| s.trim().strip_prefix("# "))
                .map_or("计划", |heading| heading),
            "thinking" => "思考过程",
            "compaction" if !name.is_empty() => name,
            "compaction" => match e.status.as_deref() {
                Some("failed") => "上下文压缩失败",
                Some("interrupted") => "上下文压缩已中断",
                _ => "上下文压缩",
            },
            "tool" | "diff" | "approval_diff" if !name.is_empty() => name,
            "tool" => "工具",
            "diff" => "文件变更",
            "result" => "执行结果",
            "question" => "提问",
            "approval" => "等待审批",
            "image" if e.output_image() => "输出图片",
            "image" => "图片附件",
            _ => "",
        }
        .to_owned()
        .into();
        let length = if fold && !expanded { 1 } else { m.blocks.len() };
        for (i, body) in m.blocks.iter().take(length).enumerate() {
            let preview: SharedString;
            let body = if !expanded && e.kind == "tool" && !e.text.is_empty() {
                preview = e.text.clone().into();
                &preview
            } else {
                body
            };
            let last = i + 1 == length;
            rows.push(Row {
                revision: fingerprint((
                    body.as_ref(),
                    &e.blocks,
                    &title,
                    &e.status,
                    expanded,
                    completed,
                    last && answer.is_some(),
                    &e.time,
                    &e.image,
                )),
                message,
                media: None,
                key: EntryId((m.base << 20) + i as u64),
                id: e.id.clone().into(),
                kind: e.kind.clone().into(),
                title: title.clone(),
                body: body.clone(),
                first: i == 0,
                nested,
                fold_parent: None,
                divider: false,
                failed: matches!(e.status.as_deref(), Some("error" | "failed")),
                time: e.time.clone().unwrap_or_default().into(),
                answer: answer.filter(|_| last).cloned(),
                prompt,
                expanded,
            });
        }
        if expanded && e.kind == "compaction" {
            use tedr_protocol::timeline::ContentBlock;
            for (index, block) in e.blocks.iter().enumerate() {
                let (kind, body) = match block {
                    ContentBlock::InlineImage { .. } => ("image", ""),
                    ContentBlock::Resource { name, .. } => ("resource", name.as_str()),
                    _ => continue,
                };
                rows.push(Row {
                    revision: fingerprint(block),
                    message,
                    media: Some(index),
                    key: EntryId((m.base << 20) + (length + index) as u64),
                    id: format!("{}:media:{index}", e.id).into(),
                    kind: kind.into(),
                    body: body.to_owned().into(),
                    title: "".into(),
                    first: true,
                    nested: true,
                    fold_parent: None,
                    divider: false,
                    failed: false,
                    time: "".into(),
                    answer: None,
                    prompt: None,
                    expanded: false,
                });
            }
        }
    }
}

enum Placement {
    Body,
    Activity(bool),
    Linked,
}
