use tedr_protocol::{
    DeliveryState, RequestId, SessionId, SessionStatus, WriteState, control::Action,
};
type Images = Vec<(PathBuf, String)>;
struct Submission {
    id: String,
    text: String,
    images: Vec<String>,
}
impl Submission {
    fn new(request: Option<RequestId>, text: String, images: Vec<String>) -> Result<Self> {
        let id = request.ok_or_else(|| anyhow!("缺少请求 ID"))?.0;
        ensure!(!id.is_empty(), "缺少请求 ID");
        Ok(Self { id, text, images })
    }
}
use crate::providers::interactions::Interaction;
use crate::{
    error::AgentError,
    history,
    providers::Agent,
    runtime::{AGENTS, Core, Record, now},
};
use anyhow::{Error, Result, anyhow, bail, ensure};
use serde_json::{Value as V, json};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tedr_protocol::control::trace_send;
use tokio::sync::{Mutex, MutexGuard, Notify, TryLockError, mpsc};
use uuid::Uuid;
mod events;
mod stream;
use tedr_protocol::timeline::HistoryIssue;
use tokio::time::sleep;
pub(crate) type HistoryUpdate = (u64, tokio::task::Id, Option<HistoryIssue>, Option<Vec<V>>);
/// Shows a session, connects it, and keeps up with other clients for as long as it is watched.
pub(crate) async fn follow(
    core: Arc<Core>,
    id: String,
    mode: tedr_protocol::WatchMode,
    sub: u64,
    first: mpsc::Sender<HistoryUpdate>,
) {
    if mode == tedr_protocol::WatchMode::Interactive {
        let (core, id) = (core.clone(), id.clone());
        tokio::spawn(async move {
            sleep(Duration::from_millis(150)).await;
            if core.reading(&id) {
                let _ = Live::restore(&core, &id).await;
            }
        });
    }
    let shown = core.db.any(&id).await.unwrap_or(false);
    if shown {
        let _ = first.send((sub, tokio::task::id(), None, None)).await;
    } else if let Some(path) = core.preview_path(&id)
        && let Ok(Ok(rows)) =
            tokio::task::spawn_blocking(move || crate::history::tail_preview(&path)).await
        && !rows.is_empty()
    {
        let _ = first.send((sub, tokio::task::id(), None, Some(rows))).await;
    }
    let mut previous = shown.then_some(None);
    loop {
        let issue = Live::refresh(&core, &id)
            .await
            .unwrap_or(Some(HistoryIssue::HistoryRefreshFailed));
        if previous != Some(issue) {
            previous = Some(issue);
            if first
                .send((sub, tokio::task::id(), issue, None))
                .await
                .is_err()
            {
                return;
            }
        }
        sleep(Duration::from_secs(3)).await;
    }
}

/// A session and what has to be reachable while its lock is held.
pub struct Slot {
    connecting: Mutex<()>,
    importing: Mutex<()>,
    live: Mutex<Live>,
    tail: stream::Tail,
    stop: Arc<Notify>,
}
impl Slot {
    pub fn new(row: Record) -> Self {
        let live = Live::new(row);
        Self {
            tail: live.stream.tail.clone(),
            stop: live.stop.clone(),
            live: Mutex::new(live),
            connecting: Mutex::new(()),
            importing: Mutex::new(()),
        }
    }
    pub async fn lock(&self) -> MutexGuard<'_, Live> {
        self.live.lock().await
    }
    pub fn try_lock(&self) -> Result<MutexGuard<'_, Live>, TryLockError> {
        self.live.try_lock()
    }
    /// A message waiting for its first answer holds the lock; end that wait instead of joining it.
    async fn interrupt(&self) -> MutexGuard<'_, Live> {
        loop {
            self.stop.notify_waiters();
            if let Ok(live) = tokio::time::timeout(Duration::from_millis(100), self.lock()).await {
                return live;
            }
        }
    }
}

pub struct Live {
    row: Record,
    agent: Option<Agent>,
    generation: u64,
    last: Instant,
    queue: VecDeque<Submission>,
    sent: hashlink::LinkedHashSet<String>,
    stream: stream::Stream,
    seen: Option<([u64; 4], Option<HistoryIssue>)>,
    replay_issue: Option<HistoryIssue>,
    ask: Option<Interaction>,
    waiting: VecDeque<Interaction>,
    stop: Arc<Notify>,
    turn: String,
    stopped: bool,
}
#[test]
fn submission_deduplication_expires_in_send_order() {
    let mut live = Live::new(Record::from_history(
        &json!({"agent":"pi","native":"fixture"}),
    ));
    for id in 0..1024 {
        live.remember_sent(&id.to_string());
    }
    assert!(live.sent.contains("0"));
    live.remember_sent("1024");
    assert!(!live.sent.contains("0"));
    assert!(live.sent.contains("1"));
    assert!(live.sent.contains("1024"));
    assert_eq!(live.sent.len(), 1024);
}

#[tokio::test]
async fn replaced_listener_cannot_settle_the_current_turn() -> Result<()> {
    use crate::process::Incoming;
    let dir = tempfile::tempdir()?;
    let core = Core::start(dir.path().into(), dir.path().into()).await?;
    for agent in AGENTS {
        let row = Record::from_history(&json!({"agent":agent,"native":"fixture"}));
        let id = row.view.id.clone();
        let slot = core.reserve(row)?;
        let (old, first) = mpsc::channel(4);
        let (new, second) = mpsc::channel(1);
        let mut s = slot.lock().await;
        s.listen(&core, &slot, first);
        let revision = s.stream.revision;
        old.try_send(Incoming::Idle(revision, Ok(true)))?;
        old.try_send(Incoming::Notification(
            json!({"method":"turn/completed"}),
            None,
        ))?;
        s.listen(&core, &slot, second);
        s.turn = "current".into();
        s.stream.turn_id = s.turn.clone();
        s.stream.settling = Some(String::new());
        s.stream.opener =
            Some(json!({"id":"current","kind":"user","text":"new","turn":{"id":"current"}}));
        s.row.view.status = SessionStatus::Working;
        drop(s);
        tokio::time::timeout(Duration::from_secs(2), old.closed()).await?;
        assert_eq!(slot.lock().await.turn, "current");
        assert!(!core.db.any(&id).await?);
        new.send(Incoming::Idle(revision, Ok(true))).await?;
        tokio::time::timeout(Duration::from_secs(2), async {
            while !slot.lock().await.turn.is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        let saved = core.db.page(&id, i64::MAX).await?.0;
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0]["turn"]["status"], "completed");
        slot.lock().await.invalidate();
    }
    Ok(())
}

impl Live {
    pub fn new(row: Record) -> Self {
        Self {
            row,
            agent: None,
            generation: 0,
            last: Instant::now(),
            queue: VecDeque::new(),
            sent: Default::default(),
            stream: Default::default(),
            seen: None,
            replay_issue: None,
            ask: None,
            waiting: VecDeque::new(),
            stop: Default::default(),
            turn: String::new(),
            stopped: false,
        }
    }
    fn id(&self) -> &str {
        &self.row.view.id
    }
    /// Takes over what the Agent's own index says about a session that is open here.
    pub(crate) fn learn(&mut self, found: &Record) -> Option<Record> {
        self.row
            .learn(found, self.turn.is_empty())
            .then(|| self.row.clone())
    }
    fn kind(&self) -> &str {
        &self.row.view.agent
    }
    fn can_steer(&self) -> bool {
        self.row.view.status == SessionStatus::Working
            && !self.stopped
            && self.ask.is_none()
            && self.stream.opener.is_some()
            && self.stream.settling.is_none()
            && !self.stream.compacting
            && self.agent.as_ref().is_some_and(Agent::can_steer)
    }
    fn publish(&mut self, core: &Core) {
        #[cfg(feature = "automation")]
        if let Some(a) = &self.agent {
            self.row.spawn_us = Some(a.pipe.spawn_us);
            self.row.init_us = Some(a.init_us);
        }
        let writable = self.row.view.write_state == WriteState::Writable;
        let mut caps = vec!["timeline"];
        if writable {
            if self.ask.is_some() {
                caps.push("choose");
            } else {
                caps.extend(["send", "put", "setting"]);
            }
            if self.row.view.status == SessionStatus::Working {
                caps.push("interrupt");
                if self.can_steer() {
                    caps.push("steer");
                }
            }
            if !self.queue.is_empty()
                && self.row.view.status != SessionStatus::Working
                && self.ask.is_none()
            {
                caps.push("choose");
                self.row.view.actions = vec![("resume".into(), "继续队列".into())];
            }
        }
        self.row.view.capabilities = caps.into_iter().map(str::to_owned).collect();
        let levels = self
            .agent
            .as_ref()
            .and_then(Agent::session_levels)
            .unwrap_or_else(|| {
                core.levels(
                    self.kind(),
                    self.row.view.settings.model.as_deref().unwrap_or_default(),
                )
            });
        if writable || !levels.is_empty() {
            self.row.view.settings.reasoning = levels;
        }
        self.row.view.settings.confirmed = writable;
        core.patch(&self.row);
    }
    fn delivery(&self, core: &Core, r: &Submission, state: DeliveryState) {
        self.notify(core, r, state, None);
    }
    /// Reports a queued message that was not sent and hands its text back to the composer.
    fn give_back(&self, core: &Core, r: &Submission, error: &Error) {
        let state = match AgentError::of(error) {
            Some(AgentError::Unconfirmed) => DeliveryState::Unconfirmed,
            _ => DeliveryState::Failed,
        };
        self.notify(core, r, state, Some(error.to_string()));
    }
    fn notify(&self, core: &Core, r: &Submission, state: DeliveryState, error: Option<String>) {
        let restore = error.is_some().then_some(&r.text);
        core.publish(json!({"type":"delivery","machineId":"local","sessionId":self.id(),"requestId":r.id,"delivery":state,"preview":r.text.chars().take(96).collect::<String>(),"restore":restore,"error":error}));
    }
    fn timeline(&self, core: &Core, entries: Vec<V>, own: Option<&str>) {
        core.publish(json!({"type":"entry","sessionId":self.id(),"data":{"reset":false,"entries":entries,"ownTurn":own,"stale":false}}));
    }
    async fn record(&self, core: &Core, mut e: V, own: Option<&str>) -> Result<()> {
        if !self.turn.is_empty() && e.get("turn").is_none() {
            e["turn"] = json!({"id":self.stream.turn_id});
        }
        self.record_batch(core, vec![e], own).await
    }
    async fn record_batch(&self, core: &Core, rows: Vec<V>, own: Option<&str>) -> Result<()> {
        if !rows.is_empty() {
            let saved = core.db.upsert(self.id(), rows).await.inspect_err(|_| {
                if let Some(id) = own {
                    trace_send(id, "storage.failed");
                }
            })?;
            if let Some(id) = own {
                trace_send(id, "storage.saved");
            }
            self.timeline(core, saved, own);
            if let Some(id) = own {
                trace_send(id, "timeline.published");
            }
        }
        Ok(())
    }
    fn history_unmatched(&self, core: &Core) {
        core.publish(json!({"type":"entry","sessionId":self.id(),"data":{"reset":false,"stale":true,"entries":[],"reason":"history_unmatched"}}));
    }
    async fn save(&self, core: &Core) -> Result<()> {
        core.db.put("sessions", self.id(), &json!(self.row)).await
    }
    async fn fail(&mut self, core: &Core, error: &Error) {
        use tedr_protocol::timeline::TurnStatus;
        let outcome = if self.agent.as_ref().is_some_and(Agent::requires_echo)
            && self.stream.receipts.front() == Some(&self.turn)
        {
            TurnStatus::Unconfirmed
        } else {
            TurnStatus::Failed
        };
        self.row.view.write_state = match AgentError::of(error) {
            Some(AgentError::Occupied) => WriteState::Occupied,
            _ => WriteState::Unavailable,
        };
        self.row.view.write_reason = error.to_string().chars().take(160).collect();
        self.row.view.status = if self.row.view.write_state == WriteState::Occupied {
            SessionStatus::Unknown
        } else {
            SessionStatus::Error
        };
        self.agent = None;
        self.generation += 1;
        self.waiting.clear();
        self.clear_ask();
        if let Err(e) = self.settle(core).await {
            eprintln!("会话 {} 的回复未能保存: {e}", self.id());
        }
        let _ = self.close_turn(core, outcome).await;
        self.turn.clear();
        self.publish(core);
    }
    pub(crate) fn touch(&mut self) {
        self.last = Instant::now();
    }
    pub(crate) fn invalidate(&mut self) {
        self.generation += 1;
    }
    pub(crate) fn can_expire(&self, now: Instant) -> bool {
        !matches!(
            self.row.view.status,
            SessionStatus::Working | SessionStatus::Blocked
        ) && self.ask.is_none()
            && self.queue.is_empty()
            && !self.agent.as_ref().is_some_and(|a| a.background(None))
            && now.saturating_duration_since(self.last) >= Duration::from_secs(900)
    }
    fn listen(
        &mut self,
        core: &Arc<Core>,
        slot: &Arc<Slot>,
        mut rx: crate::process::Notifications,
    ) {
        use crate::process::Incoming;
        self.generation += 1;
        let gen_id = self.generation;
        let core = Arc::downgrade(core);
        let slot = Arc::downgrade(slot);
        tokio::spawn(async move {
            let mut due: Option<Instant> = None;
            loop {
                // The outer None is a due write, the inner one the end of the Agent.
                let msg = tokio::select! {
                            biased;
                            _ = tokio::time::sleep_until(due.unwrap_or_else(Instant::now).into()), if due.is_some() => None,
                            v = rx.recv() => Some(v),
                };
                let (Some(core), Some(slot)) = (core.upgrade(), slot.upgrade()) else {
                    break;
                };
                let mut s = slot.lock().await;
                if s.generation != gen_id {
                    break;
                }
                let result = match msg {
                    None => s.tick(&core).await,
                    Some(Some(Incoming::Notification(msg, _budget))) => s.event(&core, msg).await,
                    Some(Some(Incoming::Overflow)) => {
                        Err(anyhow::anyhow!("Agent 未处理消息超过缓存上限，连接已关闭"))
                    }
                    Some(Some(Incoming::Idle(revision, idle))) => {
                        if revision != s.stream.revision {
                            continue;
                        }
                        match idle {
                            Ok(true) => match s.stream.settling.take() {
                                Some(error) => s.finish(&core, &error).await,
                                None => Ok(()),
                            },
                            Ok(false) => Ok(()),
                            Err(e) => Err(e),
                        }
                    }
                    Some(None) => Err(AgentError::Disconnected.into()),
                };
                if let Err(err) = result {
                    s.fail(&core, &err).await;
                    break;
                }
                due = s.stream.due();
            }
        });
    }
    pub async fn restore(core: &Arc<Core>, id: &str) -> Result<()> {
        let slot = core.slot(id)?;
        let _connecting = slot.connecting.lock().await;
        ensure!(!core.archived(id), "会话已归档");
        let mut s = slot.lock().await;
        s.last = Instant::now();
        if s.agent.is_some() {
            return Ok(());
        }
        s.row.view.write_state = WriteState::Checking;
        s.row.view.write_reason.clear();
        s.publish(core);
        let cwd = PathBuf::from(&s.row.view.cwd);
        let kind = s.kind().to_owned();
        let native = s.row.native.clone();
        let generation = s.generation;
        drop(s);
        let init = async {
            ensure!(
                !cwd.as_os_str().is_empty(),
                "此会话未记录工作目录，仅可阅读历史"
            );
            match tokio::fs::metadata(&cwd).await {
                Ok(info) if info.is_dir() => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    anyhow::bail!("原工作目录不存在，恢复目录后可重新打开会话")
                }
                _ => anyhow::bail!("无法访问原工作目录，请检查目录权限或网络连接"),
            }
            Agent::start_session(&kind, &cwd, Some(&native)).await
        };
        let (started, history) = tokio::join!(init, Self::refresh(core, id));
        // Pipe::call owns the request deadline, including initialization.
        let result = async {
            history?;
            let (mut a, events) = started?;
            a.open(&cwd, Some(&native)).await.map_err(|e| {
                if matches!(AgentError::of(&e), Some(AgentError::Timeout)) {
                    AgentError::RestoreTimeout.into()
                } else {
                    e
                }
            })?;
            let entries = a.restored_entries();
            Ok::<_, anyhow::Error>((a, events, entries))
        }
        .await;
        // Use refresh's lock order. A connection timeout must not detach an SQLite write.
        let _importing = slot.importing.lock().await;
        let mut s = slot.lock().await;
        ensure!(
            s.generation == generation && s.row.native == native,
            "会话已变化"
        );
        match result {
            Ok((a, events, entries)) => {
                s.replay_issue = entries.as_ref().err().copied();
                if let Ok(entries) = entries
                    && !entries.is_empty()
                {
                    use crate::storage::ReplayResult;
                    match core.db.catch_up(id, entries).await {
                        Ok(result) => {
                            if matches!(result, ReplayResult::Changed | ReplayResult::Partial) {
                                core.publish(json!({"type":"reload","sessionId":id}));
                            }
                            if matches!(result, ReplayResult::Unmatched | ReplayResult::Partial) {
                                s.replay_issue = Some(HistoryIssue::HistoryUnmatched);
                            }
                        }
                        Err(e) => {
                            s.fail(core, &e).await;
                            return Err(e);
                        }
                    }
                }
                s.row.view.settings = a.settings.clone();
                s.row.path = s.row.path.take().or_else(|| a.path.clone());
                s.agent = Some(a);
                s.row.view.write_state = WriteState::Writable;
                s.row.view.external_turn = None;
                s.row.view.status = SessionStatus::Idle;
                if let Err(e) = s.save(core).await {
                    s.fail(core, &e).await;
                    return Err(e);
                }
                s.listen(core, &slot, events);
                s.publish(core);
                core.probe(
                    &kind,
                    &cwd.to_string_lossy(),
                    s.agent.as_ref().map(|a| a.pipe.clone()),
                );
                Ok(())
            }
            Err(e) => {
                s.fail(core, &e).await;
                Err(e)
            }
        }
    }
    pub async fn create(
        core: &Arc<Core>,
        args: Vec<String>,
        cwd: String,
        thinking: Option<String>,
        images: Images,
        request: Option<RequestId>,
    ) -> Result<V> {
        if let Some(req) = &request {
            trace_send(&req.0, "core.received");
        }
        ensure!(args.len() >= 4, "缺少模型或任务");
        let kind = match args[0].as_str() {
            "cursor-agent" => "cursor",
            v => v,
        }
        .to_string();
        ensure!(AGENTS.contains(&kind.as_str()));
        let cwd = PathBuf::from(cwd);
        ensure!(cwd.is_absolute() && cwd.is_dir(), "项目目录不可用");
        let message = args.last().unwrap().clone();
        ensure!(!message.trim().is_empty(), "任务不能为空");
        let model = args[..args.len() - 1]
            .windows(2)
            .find(|a| a[0] == "--model")
            .map(|a| a[1].as_str())
            .unwrap_or_default()
            .to_string();
        let plan = args[..args.len() - 1].iter().any(|v| v == "--plan");
        ensure!(core.has_model(&kind, &model), "请选择可用模型");
        let r = Submission::new(
            request,
            message.clone(),
            images.into_iter().map(|(_, p)| p).collect(),
        )?;
        let (mut a, events) = core.startup(&kind, &cwd).await?;
        a.open(&cwd, None).await?;
        if a.settings.model.as_deref() != Some(model.as_str()) {
            a.set("set_model", &model).await?;
        }
        if let Some(level) = thinking.as_deref()
            && a.settings.thinking.as_deref() != Some(level)
        {
            a.set("set_thinking", level).await?;
        }
        if plan && a.settings.permission.as_deref() != Some("plan") {
            a.set("set_permission_mode", "plan").await?;
        }
        let mut row = Record::from_history(
            &json!({"native":a.native,"agent":kind,"cwd":cwd,"title":message.chars().take(80).collect::<String>(),"updatedAt":now(),"settings":a.settings,"path":a.path}),
        );
        if kind == "cursor" && Uuid::parse_str(&a.native).is_ok() {
            let home = core.home.clone();
            #[cfg(all(feature = "isolated-history", not(feature = "automation"), windows))]
            let home = std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .unwrap_or(home);
            row.path = Some(
                home.join(".cursor/acp-sessions")
                    .join(&a.native)
                    .join("store.db"),
            );
        }
        let id = row.view.id.clone();
        row.view.write_state = WriteState::Writable;
        let slot = core.reserve(row)?;
        let mut s = slot.lock().await;
        s.agent = Some(a);
        s.listen(core, &slot, events);
        if let Err(e) = s.submit(core, &r, false).await {
            if s.turn.is_empty() {
                s.invalidate();
                core.discard_reservation(&id, &slot);
            }
            return Err(e);
        }
        Ok(json!({"ok":true,"type":"run","sessionId":id}))
    }
    fn remember_sent(&mut self, id: &str) {
        self.sent.insert(id.to_owned());
        if self.sent.len() > 1024 {
            self.sent.pop_front();
        }
    }
    async fn submit(&mut self, core: &Arc<Core>, r: &Submission, steer: bool) -> Result<()> {
        let id = r.id.as_str();
        ensure!(!id.is_empty() && !self.sent.contains(id), "消息已提交");
        let message = r.text.as_str();
        ensure!(!message.trim().is_empty() || !r.images.is_empty());
        ensure!(steer != self.turn.is_empty(), "任务状态已变化");
        if steer {
            self.flush(core);
            self.store(core).await?;
        }
        if self.kind() == "cursor"
            && !steer
            && let Some(path) = self.row.path.clone()
        {
            self.stream.cursor_window = history::CursorWindow::begin(path).await;
        }
        let agent = self.agent.as_mut().ok_or_else(|| anyhow!("连接不可用"))?;
        trace_send(id, "provider.prompt");
        let (images, handled) = match agent
            .prompt(message, &r.images, id, &self.stop, steer)
            .await
        {
            Ok(images) => {
                trace_send(id, "provider.returned");
                images
            }
            Err(e) => {
                trace_send(
                    id,
                    match AgentError::of(&e) {
                        Some(AgentError::Timeout) => "provider.timeout",
                        Some(AgentError::Disconnected) => "provider.disconnected",
                        Some(AgentError::Occupied) => "provider.occupied",
                        Some(AgentError::Unconfirmed) => "provider.unconfirmed",
                        _ => "provider.failed",
                    },
                );
                return Err(match AgentError::of(&e) {
                    Some(
                        AgentError::Timeout | AgentError::Disconnected | AgentError::Unconfirmed,
                    ) => {
                        self.fail(core, &e).await;
                        AgentError::Unconfirmed.into()
                    }
                    Some(AgentError::Occupied) => {
                        self.fail(core, &e).await;
                        e
                    }
                    _ => e,
                });
            }
        };
        self.last = Instant::now();
        if steer {
            self.stream.open = None;
        } else {
            self.turn = id.to_string();
            self.stream.started = Instant::now();
            self.stream.turn_id = if handled {
                id.into()
            } else {
                agent.turn.clone()
            };
        }
        self.remember_sent(id);
        self.stopped = false;
        self.row.view.status = SessionStatus::Working;
        self.row.view.actions.clear();
        self.row.view.updated_at = now() as i64;
        if !handled {
            self.claim(core, r).await?;
            self.stream.receipts.push_back(id.to_owned());
        }
        let mut opener =
            json!({"kind":"user","id":id,"text":message,"turn":{"id":self.stream.turn_id}});
        if !steer {
            opener["turn"]["status"] = json!("running");
            self.stream.opener = Some(opener.clone());
        }
        self.publish(core);
        let mut rows = vec![opener];
        rows.extend(images.into_iter().enumerate().map(|(i, image)| json!({
            "kind":"image","id":format!("{id}:image:{i}"),"text":"","image":image,"turn":{"id":self.stream.turn_id}
        })));
        self.record_batch(core, rows, Some(id)).await?;
        if handled && !steer {
            Box::pin(self.finish(core, "")).await
        } else {
            self.save(core).await
        }
    }
    pub async fn dispatch(
        core: &Arc<Core>,
        id: SessionId,
        request: Option<RequestId>,
        action: Action,
    ) -> Result<V> {
        if matches!(action, Action::Check) {
            Self::restore(core, &id.0).await?;
            return Ok(json!({"ok":true,"type":"check"}));
        }
        let sending = matches!(action, Action::Send { .. } | Action::Resend { .. });
        if sending && let Some(req) = &request {
            trace_send(&req.0, "core.received");
        }
        let slot = core.slot(&id.0)?;
        if sending {
            let _connected = slot.connecting.lock().await;
            Self::refresh(core, &id.0).await?;
        }
        let mut s = match action {
            Action::Interrupt { .. } => slot.interrupt().await,
            _ => slot.lock().await,
        };
        ensure!(
            s.agent.is_some() && s.row.view.write_state == WriteState::Writable,
            "会话不可写"
        );
        s.last = Instant::now();
        let op = match action {
            Action::Send { .. } | Action::Resend { .. } => {
                let (text, images) = match action {
                    Action::Send { text, images } => {
                        (text, images.into_iter().map(|(_, p)| p).collect())
                    }
                    Action::Resend { source } => core.db.prompt(&id.0, source).await?,
                    _ => unreachable!(),
                };
                let r = Submission::new(request, text, images)?;
                ensure!(s.ask.is_none(), "请先回答当前请求");
                if s.row.view.status == SessionStatus::Working {
                    ensure!(
                        !s.queue.iter().any(|q| q.id == r.id) && !s.sent.contains(&r.id),
                        "消息已经排队"
                    );
                    s.delivery(core, &r, DeliveryState::Queued);
                    s.queue.push_back(r);
                    return Ok(json!({"ok":true,"type":"send","delivery":"queued"}));
                }
                s.submit(core, &r, false).await?;
                return Ok(json!({"ok":true,"type":"send","delivery":"submitted"}));
            }
            Action::Interrupt { .. } => {
                s.stopped = true;
                let agent = s
                    .agent
                    .as_ref()
                    .ok_or_else(|| anyhow!("没有正在执行的任务"))?;
                agent.interrupt().await?;
                for pending in s.ask.iter().chain(&s.waiting) {
                    pending.cancel(agent).await?;
                }
                s.waiting.clear();
                s.clear_ask();
                "interrupt"
            }
            Action::Setting { op, value } => {
                let a = s
                    .agent
                    .as_mut()
                    .ok_or_else(|| anyhow!("此会话不能更改设置"))?;
                let result = a.set(&op, &value).await;
                s.row.view.settings = a.settings.clone();
                if result.is_ok() && op != "set_permission_mode" {
                    core.remember(
                        s.kind(),
                        s.row.view.settings.model.as_deref().unwrap_or_default(),
                        s.row.view.settings.thinking.as_deref(),
                        op == "set_model",
                    )
                    .await?;
                }
                s.publish(core);
                s.save(core).await?;
                result?;
                "setting"
            }
            Action::Queue { queue_id, op } => {
                let i = s
                    .queue
                    .iter()
                    .position(|q| q.id == queue_id)
                    .ok_or_else(|| anyhow!("排队消息不存在"))?;
                match op.as_str() {
                    "steer" => {
                        ensure!(s.can_steer(), "当前轮次不能追加消息");
                        let r = s.queue.remove(i).unwrap();
                        if let Err(e) = s.submit(core, &r, true).await {
                            s.give_back(core, &r, &e);
                            return Err(e);
                        }
                        s.delivery(core, &r, DeliveryState::Submitted);
                    }
                    "remove" => {
                        let old = s.queue.remove(i).unwrap();
                        s.delivery(core, &old, DeliveryState::Confirmed);
                    }
                    "up" => s.queue.swap(i, i.saturating_sub(1)),
                    "down" => {
                        let last = s.queue.len() - 1;
                        s.queue.swap(i, (i + 1).min(last));
                    }
                    "promote" => {
                        let q = s.queue.remove(i).unwrap();
                        s.queue.push_front(q);
                    }
                    _ => bail!("无效队列操作"),
                }
                for r in &s.queue {
                    s.delivery(core, r, DeliveryState::Queued);
                }
                "queue"
            }
            Action::Choose { choice, .. } if choice == "resume" && s.ask.is_none() => {
                ensure!(s.row.view.status != SessionStatus::Working);
                s.stopped = false;
                s.next(core).await?;
                "choose"
            }
            Action::Choose { choice, .. } => {
                s.answer(core, None, Some(&choice)).await?;
                "choose"
            }
            Action::Answer { ask_id, answers } => {
                s.answer(core, Some((&ask_id, &answers)), None).await?;
                "answer"
            }
            _ => bail!("未知操作"),
        };
        Ok(json!({"ok":true,"type":op}))
    }
    async fn next(&mut self, core: &Arc<Core>) -> Result<()> {
        if !self.stopped
            && self.ask.is_none()
            && let Some(r) = self.queue.pop_front()
        {
            match self.submit(core, &r, false).await {
                Ok(()) => self.delivery(core, &r, DeliveryState::Submitted),
                Err(e) => {
                    // The rest of the queue waits for the user.
                    self.stopped = true;
                    self.give_back(core, &r, &e);
                    self.publish(core);
                }
            }
        }
        Ok(())
    }
}
