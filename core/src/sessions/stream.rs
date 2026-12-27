//! The reply being written: what viewers got, what is stored, and what other clients added.
use super::*;
use std::collections::BTreeMap;
use tedr_protocol::timeline::Entry;

/// Deltas arriving within one frame of the desktop travel together.
const FLUSH: Duration = Duration::from_millis(30);
/// A Core that is killed loses at most this much of a reply.
const SAVE: Duration = Duration::from_secs(1);

pub(super) struct Part {
    closed: bool,
    entry: Entry,
    sent: usize,
    saved: usize,
}
/// Readable without the session lock, which a starting Agent may hold for seconds.
pub(super) type Tail = Arc<std::sync::Mutex<Vec<Part>>>;
impl Slot {
    /// The reply in progress, complete up to now.
    pub(crate) fn writing(&self) -> Vec<V> {
        let tail = self.tail.lock().unwrap();
        tail.iter().map(|part| json!(part.entry)).collect()
    }
}

pub(super) struct Stream {
    pub retrying: bool,
    pub compacting: bool,
    pub revision: u64,
    pub settling: Option<String>,
    pub messages: crate::providers::pi::Messages,
    pub turn_id: String,
    pub opener: Option<V>,
    pub started: Instant,
    pub phases: BTreeMap<String, tedr_protocol::timeline::MessagePhase>,
    pub tail: Tail,
    flushed: Instant,
    saved: Instant,
    /// Agents that do not name their text blocks: the kind being written, and its number.
    pub(super) open: Option<&'static str>,
    block: usize,
    tools: BTreeMap<String, Entry>,
}
impl Default for Stream {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            messages: Default::default(),
            retrying: false,
            compacting: false,
            revision: 0,
            settling: None,
            turn_id: String::new(),
            opener: None,
            started: now,
            phases: Default::default(),
            tail: Default::default(),
            flushed: now,
            saved: now,
            open: None,
            block: 0,
            tools: BTreeMap::new(),
        }
    }
}
impl Stream {
    /// When unsent or unstored text is next due.
    pub fn due(&self) -> Option<Instant> {
        let tail = self.tail.lock().unwrap();
        let unsent = tail.iter().any(|p| p.sent < p.entry.text.len());
        let unsaved = tail.iter().any(|p| p.saved < p.entry.text.len());
        [
            unsent.then(|| self.flushed + FLUSH),
            unsaved.then(|| self.saved + SAVE),
        ]
        .into_iter()
        .flatten()
        .min()
    }
}

impl Live {
    pub(super) async fn close_turn(
        &mut self,
        core: &Core,
        status: tedr_protocol::timeline::TurnStatus,
    ) -> Result<()> {
        if let Some(mut opener) = self.stream.opener.take() {
            opener["turn"]["status"] = json!(status);
            opener["turn"]["durationMs"] = json!(self.stream.started.elapsed().as_millis() as u64);
            self.record(core, opener, None).await?;
        }
        self.stream.phases.clear();
        Ok(())
    }
    pub(super) async fn replace_draft(&mut self, core: &Core, old: &str, item: String,
        body: String, closed: bool, phase: tedr_protocol::timeline::MessagePhase) -> Result<()> {
        if self.turn.is_empty() { return Ok(()); }
        let row = {
            let mut tail = self.stream.tail.lock().unwrap();
            let Some(part) = tail.iter_mut().find(|p| !p.closed && p.entry.kind == "assistant"
                && p.entry.turn.item_id.as_deref() == Some(old)) else { return Ok(()); };
            part.entry.turn.phase = self.stream.phases.get(&item).cloned().unwrap_or(phase);
            part.entry.turn.item_id = Some(item);
            part.entry.text = body;
            part.sent = part.entry.text.len();
            part.saved = part.sent;
            part.closed = closed;
            json!(part.entry)
        };
        self.record(core, row, None).await
    }
    pub(super) async fn complete_text(
        &mut self,
        core: &Core,
        kind: &'static str,
        item: String,
        body: String,
        phase: tedr_protocol::timeline::MessagePhase,
    ) -> Result<()> {
        if self.turn.is_empty() || item.is_empty() {
            return Ok(());
        }
        use tedr_protocol::timeline::MessagePhase;
        if phase != MessagePhase::Unknown {
            self.stream.phases.insert(item.clone(), phase);
        }
        if body.is_empty() && kind != "plan" {
            return Ok(());
        }
        self.stream.open = None;
        let id = format!("{}:{kind}:{item}", self.turn);
        let row = {
            let mut tail = self.stream.tail.lock().unwrap();
            let removed = kind == "plan" && body.is_empty();
            let entry = Entry {
                blocks: vec![],
                id: id.clone(),
                kind: kind.into(),
                text: body,
                offset: None,
                status: removed.then(|| "removed".into()),
                time: None,
                name: None,
                call_id: None,
                image: None,
                turn: tedr_protocol::timeline::TurnMeta {
                    id: self.stream.turn_id.clone(),
                    phase: self.stream.phases.get(&item).cloned().unwrap_or_default(),
                    item_id: Some(item),
                    ..Default::default()
                },
            };
            let mut part = Part {
                closed: true,
                saved: entry.text.len(),
                sent: entry.text.len(),
                entry,
            };
            let slot = tail.iter().position(|p| p.entry.kind == kind && p.entry.turn.item_id == part.entry.turn.item_id);
            if let Some(index) = slot {
                let old = &mut tail[index];
                part.entry.id.clone_from(&old.entry.id);
                *old = part;
            } else {
                tail.push(part);
            }
            json!(tail[slot.unwrap_or(tail.len()-1)].entry)
        };
        self.record(core, row, None).await
    }
    pub(super) async fn delta(
        &mut self,
        core: &Core,
        kind: &'static str,
        item: String,
        text: &str,
    ) -> Result<()> {
        let item = if item.is_empty() {
            if self.stream.open != Some(kind) {
                self.stream.open = Some(kind);
                self.stream.block += 1;
            }
            self.stream.block.to_string()
        } else {
            item
        };
        let id = format!("{}:{kind}:{item}", self.turn);
        let new = {
            let mut tail = self.stream.tail.lock().unwrap();
            let found = tail.iter_mut().find(|p| p.entry.kind == kind && p.entry.turn.item_id.as_ref() == Some(&item));
            let new = found.is_none();
            match found {
                Some(part) if part.closed => return Ok(()),
                Some(part) => part.entry.text.push_str(text),
                None => tail.push(Part {
                    closed: false,
                    entry: Entry {
                        blocks: vec![],
                        turn: tedr_protocol::timeline::TurnMeta {
                            id: self.stream.turn_id.clone(),
                            item_id: Some(item.clone()),
                            phase: self.stream.phases.get(&item).cloned().unwrap_or_default(),
                            ..Default::default()
                        },
                        id,
                        kind: kind.into(),
                        text: text.into(),
                        name: None,
                        status: None,
                        time: None,
                        call_id: None,
                        image: None,
                        offset: None,
                    },
                    sent: 0,
                    saved: 0,
                }),
            }
            new
        };
        if new {
            // Storing it now fixes its place before any tool that follows.
            self.store(core).await?;
        }
        self.tick(core).await
    }
    pub(super) async fn tick(&mut self, core: &Core) -> Result<()> {
        if self.stream.flushed.elapsed() >= FLUSH {
            self.flush(core);
        }
        if self.stream.saved.elapsed() >= SAVE {
            self.store(core).await?;
        }
        Ok(())
    }
    pub(super) fn flush(&mut self, core: &Core) {
        let mut rows = vec![];
        for part in self.stream.tail.lock().unwrap().iter_mut() {
            if part.sent < part.entry.text.len() {
                let mut row = part.entry.clone();
                row.text = part.entry.text[part.sent..].to_owned();
                row.offset = Some(part.sent);
                part.sent = part.entry.text.len();
                rows.push(json!(row));
            }
        }
        self.stream.flushed = Instant::now();
        if !rows.is_empty() {
            self.timeline(core, rows, None);
        }
    }
    async fn store(&mut self, core: &Core) -> Result<()> {
        let rows = self
            .stream
            .tail
            .lock()
            .unwrap()
            .iter_mut()
            .filter(|p| p.saved < p.entry.text.len())
            .map(|p| {
                p.saved = p.entry.text.len();
                json!(p.entry)
            })
            .collect::<Vec<_>>();
        self.stream.saved = Instant::now();
        if !rows.is_empty() {
            core.db.upsert(self.id(), rows).await?;
        }
        Ok(())
    }
    pub(super) async fn tools(&mut self, core: &Core, mut rows: Vec<Entry>) -> Result<()> {
        self.stream.open = None;
        if self.turn.is_empty() {
            return Ok(());
        }
        for row in &mut rows {
            row.turn.id.clone_from(&self.stream.turn_id);
            row.id = tedr_protocol::timeline::tool_row_id(&self.stream.turn_id, &row.id);
        }
        for row in rows.iter_mut().filter(|r| r.kind == "tool") {
            let id = row.id.clone();
            // Later updates may leave out what the first one said.
            if let Some(first) = self.stream.tools.get(&id) {
                row.inherit_tool(first);
            }
            self.stream.tools.insert(id, row.clone());
        }
        let rows = rows.into_iter().map(|r| json!(r)).collect::<Vec<_>>();
        core.db.upsert(self.id(), rows.clone()).await?;
        self.timeline(core, rows, None);
        Ok(())
    }
    /// Ends the reply: everything written so far is stored and nothing is left "running".
    pub(super) async fn settle(&mut self, core: &Core) -> Result<()> {
        if self.stream.retrying || self.stream.compacting {
            self.stream.retrying = false;
            self.stream.compacting = false;
            self.activity(core);
        }
        self.flush(core);
        self.store(core).await?;
        self.stream.tail.lock().unwrap().clear();
        self.stream.open = None;
        self.stream.block = 0;
        self.stream.messages = Default::default();
        self.stream.revision += 1;
        self.stream.settling = None;
        let left = std::mem::take(&mut self.stream.tools)
            .into_values()
            .filter(|row| row.status.as_deref() == Some("running"))
            .map(|mut row| {
                row.status = Some("interrupted".into());
                json!(row)
            })
            .collect::<Vec<_>>();
        if !left.is_empty() {
            core.db.upsert(self.id(), left.clone()).await?;
            self.timeline(core, left, None);
        }
        Ok(())
    }

    /// Picks up what other clients wrote to the session's own record.
    fn can_sync(&self) -> bool {
        self.turn.is_empty()
            && !matches!(
                self.row.view.status,
                SessionStatus::Working | SessionStatus::Blocked
            )
    }
    pub(crate) async fn refresh(core: &Core, id:&str) -> Result<()> {
        let slot=core.slot(id)?;
        let _importing=slot.importing.lock().await;
        let s=slot.lock().await;
        if !s.can_sync() {return Ok(());}
        let Some(path) = s.row.path.clone() else {
            return Ok(());
        };
        let Some(signature) = history::signature(&path) else {
            return Ok(());
        };
        if s.seen == Some(signature) {
            return Ok(());
        }
        let agent = s.kind().to_owned();
        let generation=s.generation;
        drop(s);
        let mark = serde_json::from_value(core.db.get("native", id).await?)?;
        let (path,news) = tokio::task::spawn_blocking(move || history::read(&path, &agent, mark).map(|news|(path,news))).await??;
        let mut s=slot.lock().await;
        if !s.can_sync() || s.generation!=generation || s.row.path.as_ref()!=Some(&path) {return Ok(());}
        let reload=news.replace || news.rows.len()>100;
        let changes=if reload {vec![]} else {news.rows.clone()};
        core.db
            .import(id, news.rows, json!(news.mark), news.replace)
            .await?;
        s.seen = Some(signature);
        if reload {
            core.publish(json!({"type":"reload","sessionId":id}));
        } else if !changes.is_empty() {
            s.timeline(core, changes, None);
        }
        Ok(())
    }
    /// Remembers that the next matching turn in the record is already on screen.
    pub(super) async fn claim(&self, core: &Core, r: &Submission) -> Result<()> {
        let stored = core.db.get("native", self.id()).await?;
        // Rows without a mark predate it; the first readable record replaces them.
        if stored.is_null() && core.db.any(self.id()).await? {
            return Ok(());
        }
        let mut mark: history::Mark =
            serde_json::from_value::<Option<_>>(stored)?.unwrap_or_default();
        let turn = (self.kind() == "codex").then_some(self.stream.turn_id.as_str());
        mark.sent(&r.id, turn, &r.text);
        core.db.put("native", self.id(), &json!(mark)).await
    }
}
