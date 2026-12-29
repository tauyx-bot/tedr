//! The reply being written: what viewers got, what is stored, and what other clients added.
use super::*;
use std::collections::BTreeMap;
use tedr_protocol::timeline::Entry;

/// Deltas arriving within one frame of the desktop travel together.
const FLUSH: Duration = Duration::from_millis(30);
/// A Core that is killed loses at most this much of a reply.
const SAVE: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Part {
    closed: bool,
    entry: Entry,
    sent: usize,
    saved: usize,
}
impl Part {
    fn replace(&mut self, body: String, closed: bool) -> V {
        self.saved = body.len();
        self.sent = self.saved;
        self.closed = closed;
        self.entry.text = body;
        json!(self.entry)
    }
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
    pub receipts: VecDeque<String>,
    pub cursor_window: Option<history::CursorWindow>,
    pub wake: Option<(String, Option<String>)>,
    pub started: Instant,
    pub phases: BTreeMap<String, tedr_protocol::timeline::MessagePhase>,
    pub tail: Tail,
    flushed: Instant,
    saved: Instant,
    /// Agents that do not name their text blocks: the kind being written, and its number.
    pub(super) open: Option<&'static str>,
    block: usize,
    pub(super) tools: BTreeMap<String, Entry>,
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
            receipts: VecDeque::new(),
            cursor_window: None,
            wake: None,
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
        if phase != tedr_protocol::timeline::MessagePhase::Unknown {
            self.stream.phases.insert(item.clone(), phase);
        }
        if body.is_empty() && kind != "plan" {
            return Ok(());
        }
        self.stream.open = None;
        let row = {
            let mut tail = self.stream.tail.lock().unwrap();
            let part = self.part(&mut tail, kind, item);
            if part.entry.removed() {
                return Ok(());
            }
            if kind == "plan" && body.is_empty() {
                part.entry.status = Some("removed".into());
            }
            part.replace(body, true)
        };
        self.record(core, row, None).await
    }
    fn part<'a>(&self, tail: &'a mut Vec<Part>, kind: &str, item: String) -> &'a mut Part {
        let phase = self.stream.phases.get(&item).cloned().unwrap_or_default();
        if let Some(index) = tail
            .iter()
            .position(|p| p.entry.kind == kind && p.entry.turn.item_id.as_ref() == Some(&item))
        {
            let part = &mut tail[index];
            part.entry.turn.phase = phase;
            return part;
        }
        let mut entry = Entry {
            id: format!("{}:{kind}:{item}", self.turn),
            kind: kind.into(),
            ..Default::default()
        };
        entry.turn.id.clone_from(&self.stream.turn_id);
        entry.turn.item_id = Some(item);
        entry.turn.phase = phase;
        tail.push(Part {
            entry,
            ..Default::default()
        });
        tail.last_mut().unwrap()
    }
    pub(super) async fn replace_draft(
        &mut self,
        core: &Core,
        old: &str,
        item: String,
        body: String,
        closed: bool,
        phase: tedr_protocol::timeline::MessagePhase,
    ) -> Result<()> {
        if self.turn.is_empty() {
            return Ok(());
        }
        let row = {
            let mut tail = self.stream.tail.lock().unwrap();
            let Some(part) = tail.iter_mut().find(|p| {
                !p.closed
                    && p.entry.kind == "assistant"
                    && p.entry.turn.item_id.as_deref() == Some(old)
            }) else {
                return Ok(());
            };
            part.entry.turn.phase = self.stream.phases.get(&item).cloned().unwrap_or(phase);
            part.entry.turn.item_id = Some(item);
            part.replace(body, closed)
        };
        self.record(core, row, None).await
    }
    pub(super) async fn delta(
        &mut self,
        core: &Core,
        kind: &'static str,
        mut item: String,
        text: &str,
    ) -> Result<()> {
        if self.turn.is_empty() {
            return Ok(());
        }
        if item.is_empty() {
            if self.stream.open != Some(kind) {
                self.stream.open = Some(kind);
                self.stream.block += 1;
            }
            item = self.stream.block.to_string();
        }
        let new = {
            let mut tail = self.stream.tail.lock().unwrap();
            let len = tail.len();
            let part = self.part(&mut tail, kind, item);
            if part.closed {
                return Ok(());
            }
            part.entry.text.push_str(text);
            tail.len() > len
        };
        // Store a new block before a subsequent tool can claim its position.
        if new {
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
    pub(super) async fn store(&mut self, core: &Core) -> Result<()> {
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
        if self.turn.is_empty() && rows.iter().any(|row| row.turn.id.is_empty()) {
            return Ok(());
        }
        let current = !self.turn.is_empty()
            && rows
                .iter()
                .any(|row| row.turn.id.is_empty() || row.turn.id == self.stream.turn_id);
        if current {
            self.stream.open = None;
        }
        for row in &mut rows {
            if row.turn.id.is_empty() {
                row.turn.id.clone_from(&self.stream.turn_id);
            }
            row.id = tedr_protocol::timeline::tool_row_id(&row.turn.id, &row.id);
        }
        if !current && rows.first().is_some_and(|r| r.kind == "tool") {
            let mut rows = rows.into_iter();
            let tool = rows.next();
            let saved = core
                .db
                .write_batch(self.id(), rows.map(|r| json!(r)).collect(), tool)
                .await?;
            if !saved.is_empty() {
                self.timeline(core, saved, None);
            }
            return Ok(());
        }
        let mut batch = Vec::with_capacity(rows.len());
        for mut row in rows {
            let first = self.stream.tools.get(&row.id);
            if first.is_some_and(Entry::removed) {
                continue;
            }
            let track = row.turn.id == self.stream.turn_id
                && (matches!(row.kind.as_str(), "tool" | "compaction") || row.removed());
            // Later updates may leave out what the first one said.
            if track
                && row.kind == "tool"
                && let Some(first) = first
            {
                row.inherit_tool(first);
            }
            batch.push(json!(row));
            if track {
                self.stream.tools.insert(row.id.clone(), row);
            }
        }
        self.record_batch(core, batch, None).await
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
        self.stream.receipts.clear();
        self.stream.cursor_window = None;
        self.stream.wake = None;
        self.stream.revision += 1;
        self.stream.settling = None;
        let left = std::mem::take(&mut self.stream.tools)
            .into_values()
            .filter(|row| row.status.as_deref() == Some("running"))
            .filter(|row| {
                !row.call_id
                    .as_deref()
                    .is_some_and(|id| self.agent.as_ref().is_some_and(|a| a.background(Some(id))))
            })
            .map(|mut row| {
                row.status = Some("interrupted".into());
                json!(row)
            })
            .collect::<Vec<_>>();
        self.record_batch(core, left, None).await
    }

    fn history_issue(&self) -> Option<tedr_protocol::timeline::HistoryIssue> {
        self.seen.and_then(|(_, issue)| issue).or(self.replay_issue)
    }

    /// Picks up what other clients wrote to the session's own record.
    fn history_owner(&self) -> Option<(u64, u64)> {
        (self.turn.is_empty()
            && !matches!(
                self.row.view.status,
                SessionStatus::Working | SessionStatus::Blocked
            ))
        .then_some((self.generation, self.stream.revision))
    }
    pub(crate) async fn refresh(
        core: &Core,
        id: &str,
    ) -> Result<Option<tedr_protocol::timeline::HistoryIssue>> {
        let slot = core.slot(id)?;
        let _importing = slot.importing.lock().await;
        let s = slot.lock().await;
        let Some(owner) = s.history_owner() else {
            return Ok(s.history_issue());
        };
        let Some(path) = s.row.path.clone() else {
            return Ok(s.replay_issue);
        };
        let seen = s.seen.map(|(signature, _)| signature);
        let issue = s.history_issue();
        let agent = s.kind().to_owned();
        drop(s);
        let Some(signature) = history::signature(&path) else {
            return Ok(Some(tedr_protocol::timeline::HistoryIssue::RecordNotFound));
        };
        if seen == Some(signature) {
            return Ok(issue);
        }
        if agent == "codex" && seen.is_some() {
            core.look.notify_one();
        }
        let mark = serde_json::from_value(core.db.get("native", id).await?)?;
        let Ok((path, news)) = tokio::task::spawn_blocking(move || {
            history::read(&path, &agent, mark).map(|news| (path, news))
        })
        .await?
        else {
            return Ok(Some(
                tedr_protocol::timeline::HistoryIssue::HistoryRefreshFailed,
            ));
        };
        let mut s = slot.lock().await;
        if s.history_owner() != Some(owner) || s.row.path.as_ref() != Some(&path) {
            return Ok(s.history_issue());
        }
        let unmatched = news.mark.unmatched;
        let changes = core
            .db
            .import(id, news.rows, json!(news.mark), news.replace)
            .await?;
        if s.kind() == "codex"
            && s.row.view.title.is_empty()
            && let Ok(Some(title)) = core.db.first_prompt(id.to_owned()).await
        {
            s.row.view.title = title;
            s.publish(core);
        }
        s.seen = Some((
            signature,
            unmatched.then_some(tedr_protocol::timeline::HistoryIssue::HistoryUnmatched),
        ));
        if let Some(batch) = changes.filter(|_| !news.replace) {
            if !batch.is_empty() {
                s.timeline(core, batch, None);
            }
        } else {
            core.publish(json!({"type":"reload","sessionId":id}));
        }
        if unmatched {
            s.history_unmatched(core);
        }
        Ok(s.history_issue())
    }
    pub(super) async fn confirm_receipt(
        &self,
        core: &Core,
        id: &str,
        wake_parent: Option<&str>,
        receipt: String,
    ) -> Result<()> {
        let stored = core.db.get("native", self.id()).await?;
        let Some(mut mark) = serde_json::from_value::<Option<history::Mark>>(stored)? else {
            return Ok(());
        };
        if wake_parent.is_some() {
            mark.sent(id, wake_parent);
        }
        mark.confirm(id, receipt);
        core.db.put("native", self.id(), &json!(mark)).await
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
        let turn =
            (self.kind() == "codex" || self.turn != r.id).then_some(self.stream.turn_id.as_str());
        mark.sent(&r.id, turn);
        core.db.put("native", self.id(), &json!(mark)).await
    }
}

#[tokio::test]
async fn late_delta_cannot_reopen_a_settled_turn() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let core = Core::start(dir.path().into(), dir.path().into()).await?;
    for agent in AGENTS {
        let row = Record::from_history(&json!({"agent":agent,"native":"late"}));
        core.patch(&row);
        let slot = core.slot(&row.view.id)?;
        let mut live = slot.lock().await;
        for status in [
            SessionStatus::Idle,
            SessionStatus::Error,
            SessionStatus::Finished,
        ] {
            live.row.view.status = status;
            live.delta(&core, "assistant", String::new(), "late")
                .await?;
            assert!(slot.writing().is_empty(), "{agent} {status:?}");
            assert_eq!(live.row.view.status, status);
            assert!(live.stream.open.is_none());
        }
    }
    Ok(())
}

#[tokio::test]
async fn native_poll_preserves_issue_until_file_changes() -> Result<()> {
    use tedr_protocol::timeline::HistoryIssue::{HistoryUnmatched, ReplayLimit};
    let dir = tempfile::tempdir()?;
    let core = Core::start(dir.path().into(), dir.path().into()).await?;
    let path = dir.path().join("rollout.jsonl");
    std::fs::write(&path, "{}\n")?;
    let row = Record::from_history(&json!({"agent":"codex","native":"poll","path":path}));
    let id = row.view.id.clone();
    core.patch(&row);
    let slot = core.slot(&id)?;
    slot.lock().await.seen = Some((history::signature(&path).unwrap(), Some(HistoryUnmatched)));
    slot.lock().await.replay_issue = Some(ReplayLimit);
    for _ in 0..3 {
        assert_eq!(Live::refresh(&core, &id).await?, Some(HistoryUnmatched));
    }
    std::fs::write(&path, "{}\n{}\n")?;
    assert_eq!(Live::refresh(&core, &id).await?, Some(ReplayLimit));
    slot.lock().await.replay_issue = None;
    assert_eq!(Live::refresh(&core, &id).await?, None);
    Ok(())
}

#[test]
fn cached_native_issue_survives_poll_and_recovers_independently() {
    use tedr_protocol::timeline::HistoryIssue::{HistoryUnmatched, ReplayLimit};
    let mut live = Live::new(Record::from_history(&json!({"agent":"pi","native":"file"})));
    live.seen = Some(([1; 4], Some(HistoryUnmatched)));
    assert_eq!(live.history_issue(), Some(HistoryUnmatched));
    live.replay_issue = Some(ReplayLimit);
    assert_eq!(live.history_issue(), Some(HistoryUnmatched));
    live.seen = Some(([2; 4], None));
    assert_eq!(live.history_issue(), Some(ReplayLimit));
    live.replay_issue = None;
    assert_eq!(live.history_issue(), None);
}
#[test]
fn history_read_cannot_commit_after_an_intervening_turn() {
    let mut live = Live::new(Record::from_history(&json!({"agent":"pi","native":"file"})));
    let owner = live.history_owner().unwrap();
    live.turn = "new".into();
    assert!(live.history_owner().is_none());
    live.stream.revision += 1;
    live.turn.clear();
    assert_ne!(live.history_owner(), Some(owner));
    let next = live.history_owner().unwrap();
    live.generation += 1;
    assert_ne!(live.history_owner(), Some(next));
}
