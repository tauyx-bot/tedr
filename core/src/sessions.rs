use tedr_protocol::{
    DeliveryState, RequestId, SessionId, SessionStatus, WriteState, control::Action,
};
type Images = Vec<(PathBuf, String)>;
#[derive(Clone)]
struct Submission {
    id: String,
    text: String,
    images: Images,
}
impl Submission {
    fn new(request: Option<RequestId>, text: String, images: Images) -> Result<Self> {
        let id = request.ok_or_else(|| anyhow!("缺少请求 ID"))?.0;
        ensure!(!id.is_empty(), "缺少请求 ID");
        Ok(Self { id, text, images })
    }
}
use crate::process::Pipe;
use crate::{
    history,
    providers::Agent,
    runtime::{AGENTS, Core, Record, now},
};
use anyhow::{Result, anyhow, bail, ensure};
use serde_json::{Value as V, json};
use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;
mod events;

pub struct Live {
    row: Record,
    agent: Option<Agent>,
    generation: u64,
    last: Instant,
    queue: VecDeque<Submission>,
    sent: HashSet<String>,
    recent: VecDeque<String>,
    partial: Vec<tedr_protocol::timeline::Entry>,
    ask: Option<crate::providers::interactions::Interaction>,
    turn: String,
    stopped: bool,
    cli: Option<Pipe>,
    streamed: bool,
}
impl Live {
    pub fn new(row: Record) -> Self {
        Self {
            row,
            agent: None,
            generation: 0,
            last: Instant::now(),
            queue: VecDeque::new(),
            sent: HashSet::new(),
            recent: VecDeque::new(),
            partial: Vec::new(),
            ask: None,
            turn: String::new(),
            stopped: false,
            cli: None,
            streamed: false,
        }
    }
    fn id(&self) -> &str {
        &self.row.view.id
    }
    pub fn tail(&self) -> Vec<V> {
        self.partial.iter().map(|row| json!(row)).collect()
    }
    fn kind(&self) -> &str {
        &self.row.view.agent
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
                caps.extend(["send", "put"]);
                if self.row.cli != Some(true) {
                    caps.push("setting");
                }
            }
            if self.row.view.status == SessionStatus::Working {
                caps.push("interrupt");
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
        let levels = core.levels(
            self.kind(),
            self.row.view.settings.model.as_deref().unwrap_or_default(),
        );
        self.row.view.settings.reasoning = levels;
        self.row.view.settings.confirmed = writable;
        core.patch(&self.row);
    }
    fn delivery(&self, core: &Core, r: &Submission, state: DeliveryState) {
        core.publish(json!({"type":"delivery","machineId":"local","sessionId":self.id(),"requestId":r.id,"delivery":state,"preview":r.text.chars().take(96).collect::<String>()}));
    }
    fn timeline(&self, core: &Core, entries: Vec<V>, own: Option<&str>) {
        core.publish(json!({"type":"entry","sessionId":self.id(),"data":{"reset":false,"entries":entries,"ownTurn":own,"stale":false}}));
    }
    async fn record(&self, core: &Core, e: V, own: Option<&str>) -> Result<()> {
        core.db.upsert(self.id(), vec![e.clone()]).await?;
        self.timeline(core, vec![e], own);
        Ok(())
    }
    async fn save(&self, core: &Core) -> Result<()> {
        core.db.put("sessions", self.id(), &json!(self.row)).await
    }
    fn fail(&mut self, core: &Core, reason: &str) {
        let lower = reason.to_lowercase();
        let occupied = lower.contains("active writer") || lower.contains("live local writer");
        self.row.view.write_state = if occupied {
            WriteState::Occupied
        } else {
            WriteState::Unavailable
        };
        self.row.view.write_reason = if occupied {
            "此会话正在其他客户端中使用".to_owned()
        } else if [
            "unauthorized",
            "login required",
            "sign in",
            "401",
            "refresh token",
        ]
        .iter()
        .any(|v| lower.contains(v))
        {
            "请先登录 Agent，再重新检查".into()
        } else {
            reason.chars().take(160).collect()
        };
        self.cli = None;
        self.row.view.status = SessionStatus::Error;
        self.agent = None;
        self.generation += 1;
        self.clear_ask();
        self.publish(core);
    }
    pub(crate) fn touch(&mut self) {
        self.last = Instant::now();
    }
    pub(crate) fn invalidate(&mut self) {
        self.generation += 1;
    }
    pub(crate) fn can_expire(&self, now: Instant) -> bool {
        self.cli.is_none()
            && !matches!(
                self.row.view.status,
                SessionStatus::Working | SessionStatus::Blocked
            )
            && self.ask.is_none()
            && self.queue.is_empty()
            && now.saturating_duration_since(self.last) >= Duration::from_secs(900)
    }
    fn listen(
        &mut self,
        core: &Arc<Core>,
        slot: &Arc<Mutex<Live>>,
        mut rx: mpsc::Receiver<V>,
        mut initial: Option<V>,
    ) {
        self.generation += 1;
        let gen_id = self.generation;
        let core = Arc::downgrade(core);
        let slot = Arc::downgrade(slot);
        tokio::spawn(async move {
            loop {
                let msg = match initial.take() {
                    Some(v) => Some(v),
                    None => rx.recv().await,
                };
                let (Some(core), Some(slot)) = (core.upgrade(), slot.upgrade()) else {
                    break;
                };
                let mut s = slot.lock().await;
                if s.generation != gen_id {
                    break;
                }
                let Some(msg) = msg else {
                    s.fail(&core, "Agent 连接已断开");
                    break;
                };
                if let Err(err) = s.event(&core, msg).await {
                    s.fail(&core, &err.to_string());
                    break;
                }
            }
        });
    }
    pub async fn restore(core: &Arc<Core>, id: &str) -> Result<()> {
        let slot = core.slot(id)?;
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
        if s.row.cli == Some(true) {
            if !cwd.is_dir() || Uuid::parse_str(&native).is_err() {
                s.fail(core, "Cursor CLI 历史标识无效");
                bail!("Cursor CLI 历史标识无效");
            }
            s.row.view.write_state = WriteState::Writable;
            s.row.view.status = if s.cli.is_some() {
                SessionStatus::Working
            } else {
                SessionStatus::Idle
            };
            s.publish(core);
            return Ok(());
        }
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            ensure!(cwd.is_dir(), "原工作目录不可用");
            let (mut a, events) = Agent::start(&kind, &cwd).await?;
            a.open(&cwd, Some(&native)).await?;
            Ok::<_, anyhow::Error>((a, events))
        })
        .await
        .map_err(|_| anyhow!("会话连接超时，请重新检查"))
        .and_then(|x| x);
        match result {
            Ok((a, events)) => {
                s.row.view.settings = a.settings.clone();
                s.agent = Some(a);
                s.row.view.write_state = WriteState::Writable;
                s.row.view.status = SessionStatus::Idle;
                s.listen(core, &slot, events, None);
                s.publish(core);
                s.save(core).await?;
                core.probe(
                    &kind,
                    &cwd.to_string_lossy(),
                    s.agent.as_ref().map(|a| a.pipe.clone()),
                );
                Ok(())
            }
            Err(e) => {
                s.fail(core, &e.to_string());
                Err(e)
            }
        }
    }
    pub async fn preview(core: &Core, id: &str) -> Result<()> {
        let slot = core.slot(id)?;
        let path = slot.lock().await.row.path.clone();
        if let Some(path) = path
            && path.extension().is_some_and(|x| x == "jsonl" || x == "db")
            && core.db.page(id, i64::MAX).await?.0.is_empty()
        {
            let entries = tokio::task::spawn_blocking(move || history::preview(&path)).await??;
            core.db.upsert(id, entries).await?;
        }
        Ok(())
    }
    pub async fn create(
        core: &Arc<Core>,
        args: Vec<String>,
        cwd: String,
        thinking: Option<String>,
        images: Images,
        request: Option<RequestId>,
    ) -> Result<V> {
        ensure!(args.len() >= 4, "缺少模型或任务");
        let kind = match args[0].as_str() {
            "cursor-agent" => "cursor",
            v => v,
        }
        .to_string();
        ensure!(AGENTS.contains(&kind.as_str()));
        ensure!(
            kind != "cursor" || cfg!(feature = "automation"),
            "Cursor 新建需要真实验证"
        );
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
        let r = Submission::new(request, message.clone(), images)?;
        let (mut a, events) = Agent::start(&kind, &cwd).await?;
        a.open(&cwd, None).await?;
        if a.settings.model.as_deref() != Some(model.as_str()) {
            a.set("set_model", &model).await?;
        }
        if let Some(level) = thinking.as_deref() {
            a.set("set_thinking", level).await?;
        }
        if plan {
            a.set("set_permission_mode", "plan").await?;
        }
        let mut row = Record::from_history(
            &json!({"native":a.native,"agent":kind,"cwd":cwd,"title":message.chars().take(80).collect::<String>(),"updatedAt":now(),"settings":a.settings}),
        );
        let id = row.view.id.clone();
        row.view.write_state = WriteState::Writable;
        let slot = core.reserve(row)?;
        let mut s = slot.lock().await;
        s.agent = Some(a);
        s.listen(core, &slot, events, None);
        if let Err(e) = s.submit(core, r).await {
            if s.turn.is_empty() {
                s.invalidate();
                core.discard_reservation(&id, &slot);
            }
            return Err(e);
        }
        Ok(json!({"ok":true,"type":"run","sessionId":id}))
    }
    async fn submit(&mut self, core: &Arc<Core>, r: Submission) -> Result<()> {
        let id = r.id.as_str();
        ensure!(!id.is_empty() && !self.sent.contains(id), "消息已提交");
        let mut paths = vec![];
        for (_, p) in &r.images {
            ensure!(PathBuf::from(p).is_file(), "附件不可用");
            paths.push(p.to_string());
        }
        let message = r.text.as_str();
        ensure!(!message.trim().is_empty() || !paths.is_empty());
        let result = if self.row.cli == Some(true) {
            let (pipe, mut events) = Pipe::cli(
                std::path::Path::new(&self.row.view.cwd),
                &self.row.native,
                self.row.view.settings.model.as_deref().unwrap_or_default(),
            )?;
            pipe.finish_input(&format!("{}\n{}\n", message, paths.join("\n")))
                .await?;
            match crate::providers::cursor::cli_confirmation(&mut events).await {
                Ok(first) => {
                    self.cli = Some(pipe);
                    self.streamed = false;
                    self.listen(core, &core.slot(self.id())?, events, Some(first));
                    Ok(())
                }
                Err(e) => Err(e),
            }
        } else {
            self.agent
                .as_mut()
                .ok_or_else(|| anyhow!("连接不可用"))?
                .prompt(message, &paths, id)
                .await
        };
        if let Err(e) = result {
            let reason = e.to_string();
            if reason.contains("writer") || reason.contains("超时") || reason.contains("断开") {
                self.fail(core, &reason);
            }
            if reason.contains("超时") || reason.contains("断开") {
                bail!("unconfirmed");
            }
            return Err(e);
        }
        self.last = Instant::now();
        self.turn = id.to_string();
        self.sent.insert(id.to_string());
        self.stopped = false;
        self.recent.push_back(id.to_owned());
        if self.recent.len() > 1024
            && let Some(old) = self.recent.pop_front()
        {
            self.sent.remove(&old);
        }
        self.row.view.status = SessionStatus::Working;
        self.row.view.actions.clear();
        self.row.view.updated_at = now() as i64;
        self.publish(core);
        self.record(
            core,
            json!({"kind":"user","id":id,"text":message}),
            Some(id),
        )
        .await?;
        self.save(core).await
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
        let slot = core.slot(&id.0)?;
        let mut s = slot.lock().await;
        ensure!(
            (s.agent.is_some() || s.row.cli == Some(true))
                && s.row.view.write_state == WriteState::Writable,
            "会话不可写"
        );
        s.last = Instant::now();
        let op = match action {
            Action::Send { text, images } => {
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
                s.submit(core, r).await?;
                return Ok(json!({"ok":true,"type":"send","delivery":"submitted"}));
            }
            Action::Interrupt { .. } => {
                s.stopped = true;
                if s.cli.is_some() {
                    s.finish(core, "").await?;
                } else {
                    s.agent
                        .as_ref()
                        .ok_or_else(|| anyhow!("没有正在执行的任务"))?
                        .interrupt()
                        .await?;
                }
                "interrupt"
            }
            Action::Setting { op, value } => {
                let a = s
                    .agent
                    .as_mut()
                    .ok_or_else(|| anyhow!("此会话不能更改设置"))?;
                a.set(&op, &value).await?;
                s.row.view.settings = a.settings.clone();
                if op != "set_permission_mode" {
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
                "setting"
            }
            Action::Queue { queue_id, op } => {
                let i = s
                    .queue
                    .iter()
                    .position(|q| q.id == queue_id)
                    .ok_or_else(|| anyhow!("排队消息不存在"))?;
                match op.as_str() {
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
            match self.submit(core, r.clone()).await {
                Ok(()) => self.delivery(core, &r, DeliveryState::Submitted),
                Err(e) => {
                    self.delivery(core, &r, DeliveryState::Failed);
                    return Err(e);
                }
            }
        }
        Ok(())
    }
}
