mod models;
mod projects;
use crate::{
    history,
    providers::{Agent, items, text},
    sessions::{Live, Slot},
    storage::Store,
};
use anyhow::{Result, bail, ensure};
use models::Cached;
use serde_json::{Value as V, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tedr_protocol::control::{Action, Request};
use tokio::sync::{Mutex, broadcast};

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
pub fn key(agent: &str, native: &str) -> String {
    format!("local:{agent}:{native}")
}
pub const AGENTS: [&str; 4] = ["codex", "pi", "cursor", "claude"];
mod record;
pub use record::Record;
pub fn fresh(record: &V) -> V {
    json!(Record::from_history(record))
}
#[derive(Default)]
struct Book {
    projects: Vec<tedr_protocol::drafts::Project>,
    sessions: HashMap<String, Record>,
    archived: HashSet<String>,
    catalogs: HashMap<String, Cached>,
    live: HashMap<String, Arc<Slot>>,
    readers: HashMap<String, usize>,
    probes: HashSet<String>,
}
type ReadyAgent = (Agent, crate::process::Notifications);
struct Warm {
    provider: String,
    cwd: PathBuf,
    ready: tokio::sync::oneshot::Receiver<ReadyAgent>,
    stamp: std::time::Instant,
}
pub struct Core {
    warm: Mutex<Option<Warm>>,
    pub shutdown: tokio::sync::Notify,
    /// A viewer connected: look for sessions made elsewhere now.
    pub(crate) look: Arc<tokio::sync::Notify>,
    pub fleet: crate::machines::Fleet,
    pub db: Store,
    pub root: PathBuf,
    pub home: PathBuf,
    pub tx: broadcast::Sender<Arc<V>>,
    state: RwLock<Book>,
    project_lock: Mutex<()>,
    model_lock: Mutex<()>,
}
impl Core {
    pub(crate) async fn startup(&self, kind: &str, cwd: &Path) -> Result<ReadyAgent> {
        let warm = self
            .warm
            .lock()
            .await
            .take_if(|w| w.provider == kind && w.cwd == cwd);
        if let Some(w) = warm
            && let Ok(Ok((agent, events))) =
                tokio::time::timeout(Duration::from_millis(250), w.ready).await
            && !events.is_closed()
        {
            return Ok((agent, events));
        }
        Agent::start_session(kind, cwd, None).await
    }
    pub async fn start(root: PathBuf, home: PathBuf) -> Result<Arc<Self>> {
        let db = Store::open(&root)?;
        let mut book = Book::default();
        let projects = db.get("desktop", "projects").await?;
        if !projects.is_null() {
            book.projects = serde_json::from_value(projects)?;
        }
        for row in db.list("sessions").await? {
            if !Self::supported_history(&row) {
                continue;
            }
            let mut row = Record::from_history(&row).disconnected();
            if row.view.agent == "codex"
                && row.view.title.is_empty()
                && let Some(title) = db.first_prompt(row.view.id.clone()).await?
            {
                row.view.title = title;
            }
            // Older builds listed Pi records under a path Pi itself never reports.
            if row.view.agent == "pi"
                && PathBuf::from_iter(Path::new(&row.native).components()).to_str()
                    != Some(&row.native)
            {
                db.forget(&row.view.id).await?;
                continue;
            }
            book.sessions.insert(row.view.id.clone(), row);
        }
        for stored in db.list("catalogs").await? {
            let mut row: Cached = serde_json::from_value(stored)?;
            let agent = row.view.agent.clone();
            row.restore(now());
            book.catalogs.insert(agent, row);
        }
        let core = Arc::new(Self {
            warm: Default::default(),
            shutdown: Default::default(),
            look: Default::default(),
            fleet: Default::default(),
            db,
            root,
            home: home.clone(),
            tx: broadcast::channel(1024).0,
            state: RwLock::new(book),
            project_lock: Mutex::new(()),
            model_lock: Mutex::new(()),
        });
        let archived = core.db.get("desktop", "archived").await?;
        if !archived.is_null() {
            core.state.write().unwrap().archived = serde_json::from_value(archived)?;
        }
        let root = home.clone();
        let (initial, mut activity) = tokio::task::spawn_blocking(move || {
            let mut rows = history::codex_index(&root).unwrap_or_default();
            let mut activity = HashMap::new();
            history::observe_codex(&mut rows, &mut activity);
            (rows, activity)
        })
        .await?;
        // Resolve cached children before the first desktop snapshot.
        core.index(initial).await;
        let mut initial = Some(Vec::new());
        let weak = Arc::downgrade(&core);
        tokio::spawn(async move {
            let mut seen = HashMap::new();
            loop {
                let home = home.clone();
                let codex = initial.take();
                let found = tokio::task::spawn_blocking(move || {
                    let mut rows = history::discover(&home, &mut seen, codex);
                    history::observe_codex(&mut rows, &mut activity);
                    (rows, seen, activity)
                })
                .await;
                let Some(core) = weak.upgrade() else { break };
                let Ok((rows, next, cursors)) = found else {
                    break;
                };
                activity = cursors;
                seen = next;
                core.index(rows).await;
                let look = core.look.clone();
                drop(core);
                loop {
                    let wait = tokio::time::timeout(Duration::from_secs(30), look.notified());
                    let notified = wait.await.is_ok();
                    let Some(core) = weak.upgrade() else { return };
                    if notified || core.tx.receiver_count() > 0 {
                        break;
                    }
                }
            }
        });
        let weak = Arc::downgrade(&core);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                let Some(core) = weak.upgrade() else { break };
                core.reap(std::time::Instant::now());
            }
        });
        Ok(core)
    }
    fn supported_history(row: &V) -> bool {
        if !cfg!(feature = "isolated-history")
            && Path::new(text(&row["cwd"])).ancestors().any(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("tedr-agent-test-"))
                    && p.parent()
                        .is_some_and(|dir| dir.ends_with("Temp") || dir == std::env::temp_dir())
            })
        {
            return false;
        }
        if row["agent"] != "cursor" {
            return true;
        }
        if let Some(path) = row["path"].as_str() {
            return Path::new(path)
                .ancestors()
                .any(|d| d.file_name().is_some_and(|s| s == "acp-sessions"));
        }
        row["cli"] != true
    }
    pub(crate) fn archived(&self, id: &str) -> bool {
        self.state.read().unwrap().archived.contains(id)
    }
    async fn reconcile_archives(&self, rows: &[V]) -> bool {
        let updated = {
            let mut book = self.state.write().unwrap();
            let mut changed = false;
            for row in rows {
                if let Some(hidden) = row["archived"].as_bool() {
                    let id = key(text(&row["agent"]), text(&row["native"]));
                    changed |= if hidden {
                        book.archived.insert(id)
                    } else {
                        book.archived.remove(&id)
                    };
                }
            }
            if !changed {
                return false;
            }
            json!(book.archived)
        };
        let _ = self.db.put("desktop", "archived", &updated).await;
        true
    }
    pub async fn index(&self, rows: Vec<V>) {
        let visibility_changed = self.reconcile_archives(&rows).await;
        let mut changed = vec![];
        for record in rows {
            if record["archived"] == true || !Self::supported_history(&record) {
                continue;
            }
            let mut row = Record::from_history(&record);
            let id = row.view.id.clone();
            let open = {
                let book = self.state.read().unwrap();
                // A provider catalog response carries metadata, not journal activity.
                row.view.external_turn = match record.get("externalTurn") {
                    Some(_) => {
                        <tedr_protocol::ExternalTurn as serde::Deserialize>::deserialize(&record)
                            .ok()
                            .filter(|t| !t.id.is_empty())
                    }
                    None => book
                        .sessions
                        .get(&id)
                        .and_then(|old| old.view.external_turn.clone()),
                };
                book.live.get(&id).cloned()
            };
            if let Some(slot) = open {
                let learned = slot.try_lock().ok().and_then(|mut s| {
                    let row = s.learn(&row)?;
                    self.state
                        .write()
                        .unwrap()
                        .sessions
                        .insert(id.clone(), row.clone());
                    Some(row)
                });
                if let Some(row) = learned {
                    let _ = self.db.put("sessions", &id, &json!(row)).await;
                    changed.push(row);
                }
                continue;
            }
            {
                let mut b = self.state.write().unwrap();
                if b.live.contains_key(&id) {
                    continue;
                }
                if let Some(old) = b.sessions.get_mut(&id) {
                    if !old.learn(&row, true) {
                        continue;
                    }
                    row = old.clone();
                } else {
                    b.sessions.insert(id.clone(), row.clone());
                }
            }
            let _ = self.db.put("sessions", &id, &json!(row)).await;
            changed.push(row);
        }
        if visibility_changed {
            self.publish(self.snapshot());
        } else if !changed.is_empty() {
            self.publish(json!({"type":"patch","sessions":changed}));
        }
    }
    pub fn publish(&self, mut v: V) {
        if v["type"] == "patch"
            && let Some(rows) = v.get_mut("sessions").and_then(V::as_array_mut)
        {
            let book = self.state.read().unwrap();
            rows.retain(|r| !book.archived.contains(text(&r["id"])));
        }
        if v["type"] == "patch" && v.get("catalogs").is_some() {
            v["catalogs"] = self.snapshot()["catalogs"].take();
        }
        let _ = self.tx.send(Arc::new(v));
    }
    pub fn snapshot(&self) -> V {
        let b = self.state.read().unwrap();
        let visible = b
            .sessions
            .values()
            .filter(|row| !b.archived.contains(&row.view.id));
        self.fleet.merge(json!({"type":"snapshot","machines":[{"id":"local","name":"本机","online":true,"providers":AGENTS}],"sessions":visible.collect::<Vec<_>>(),"projects":b.projects,"catalogs":b.catalogs.values().map(|c|&c.view).collect::<Vec<_>>()}))
    }
    pub fn mark_reader(&self, id: &str, add: bool) {
        let mut b = self.state.write().unwrap();
        if add {
            *b.readers.entry(id.into()).or_default() += 1;
        } else if let Some(n) = b.readers.get_mut(id) {
            *n -= 1;
            if *n == 0 {
                b.readers.remove(id);
                if let Some(slot) = b.live.get(id)
                    && let Ok(mut s) = slot.try_lock()
                {
                    s.touch();
                }
            }
        }
    }
    fn reap(&self, now: std::time::Instant) {
        let mut expired = Vec::new();
        let mut release = Vec::new();
        {
            let mut book = self.state.write().unwrap();
            let Book {
                live,
                readers,
                sessions,
                ..
            } = &mut *book;
            live.retain(|id, slot| {
                // A cloned slot may be between lookup and lock acquisition.
                if readers.contains_key(id) || Arc::strong_count(slot) != 1 {
                    return true;
                }
                let Ok(mut session) = slot.try_lock() else {
                    return true;
                };
                if !session.can_expire(now) {
                    return true;
                }
                session.invalidate();
                release.push(slot.clone());
                if let Some(row) = sessions.get_mut(id) {
                    *row = row.disconnected();
                    expired.push(row.clone());
                }
                false
            });
        }
        drop(release);
        if !expired.is_empty() {
            self.publish(json!({"type":"patch","sessions":expired}));
        }
    }
    pub fn reading(&self, id: &str) -> bool {
        self.state
            .read()
            .unwrap()
            .readers
            .get(id)
            .is_some_and(|n| *n > 0)
    }
    pub(crate) fn reserve(&self, row: Record) -> Result<Arc<Slot>> {
        let mut book = self.state.write().unwrap();
        let id = row.view.id.clone();
        ensure!(!book.live.contains_key(&id), "Agent 返回了正在使用的会话");
        let slot = Arc::new(Slot::new(row));
        book.live.insert(id, slot.clone());
        Ok(slot)
    }
    pub(crate) fn discard_reservation(&self, id: &str, slot: &Arc<Slot>) {
        let mut book = self.state.write().unwrap();
        if book
            .live
            .get(id)
            .is_some_and(|current| Arc::ptr_eq(current, slot))
        {
            book.live.remove(id);
        }
    }
    pub fn preview_path(&self, id: &str) -> Option<PathBuf> {
        let book = self.state.read().unwrap();
        let row = book.sessions.get(id)?;
        if row.view.agent != "codex" {
            return None;
        }
        row.path.clone()
    }
    pub fn slot(&self, id: &str) -> Result<Arc<Slot>> {
        let mut b = self.state.write().unwrap();
        let row = b
            .sessions
            .get(id)
            .ok_or_else(|| anyhow::anyhow!("会话不存在"))?
            .clone();
        Ok(b.live
            .entry(id.into())
            .or_insert_with(|| Arc::new(Slot::new(row)))
            .clone())
    }
    pub fn patch(&self, row: &Record) {
        self.state
            .write()
            .unwrap()
            .sessions
            .insert(row.view.id.clone(), row.clone());
        self.publish(json!({"type":"patch","sessions":[row]}));
    }
    pub async fn control(self: &Arc<Self>, r: V) -> Result<V> {
        #[cfg(feature = "automation")]
        if matches!(text(&r["type"]), "stats" | "probe" | "digest") {
            let machine = text(&r["machineId"]);
            if machine != "local" {
                return self.fleet.link(machine)?.control(r).await;
            }
            match text(&r["type"]) {
                "stats" => return Ok(crate::metrics::stats()?),
                "probe" => return Ok(json!({"ok":true})),
                _ => {
                    use sha2::{Digest, Sha256};
                    let file = PathBuf::from(text(&r["path"]));
                    ensure!(file.parent() == Some(self.root.join("attachments").as_path()));
                    let bytes = tokio::fs::read(file).await?;
                    return Ok(json!(format!("{:x}", Sha256::digest(bytes))));
                }
            }
        }
        let request: Request = serde_json::from_value(r)?;
        let machine = request.machine_id.0.as_str();
        if machine != "local" {
            if let Action::Project { op, cwd, .. } = &request.action {
                if matches!(op.as_str(), "add" | "browse") {
                    let result = self
                        .fleet
                        .link(machine)?
                        .control(json!({"type":"project","op":"browse","cwd":cwd}))
                        .await?;
                    if result["ok"] != true || op == "browse" {
                        return Ok(result);
                    }
                }
            } else {
                return self.fleet.link(machine)?.control(json!(request)).await;
            }
        }
        match request.action {
            Action::Warm { provider, cwd } => {
                let cwd = PathBuf::from(cwd);
                ensure!(
                    matches!(provider.as_str(), "codex" | "cursor")
                        && cwd.is_absolute()
                        && cwd.is_dir()
                );
                let mut slot = self.warm.lock().await;
                if slot
                    .as_ref()
                    .is_none_or(|w| w.provider != provider || w.cwd != cwd)
                {
                    let (mut tx, ready) = tokio::sync::oneshot::channel();
                    let stamp = std::time::Instant::now();
                    *slot = Some(Warm {
                        provider: provider.clone(),
                        cwd: cwd.clone(),
                        ready,
                        stamp,
                    });
                    let core = Arc::downgrade(self);
                    tokio::spawn(async move {
                        let result = tokio::select! {
                            _=tx.closed()=>return,
                            r=tokio::time::timeout(Duration::from_secs(12),Agent::start_session(&provider,&cwd,None))=>r,
                        };
                        if let Ok(Ok(pair)) = result {
                            if tx.send(pair).is_ok() {
                                tokio::time::sleep(Duration::from_secs(60)).await;
                            }
                        }
                        if let Some(core) = core.upgrade() {
                            core.warm.lock().await.take_if(|w| w.stamp == stamp);
                        }
                    });
                }
                Ok(json!({"ok":true,"type":"warm"}))
            }
            Action::Outline { query, after } => {
                let key = request
                    .session_id
                    .ok_or_else(|| anyhow::anyhow!("缺少会话"))?
                    .0;
                self.db.outline(key, query, after).await
            }
            Action::Locate { anchor, direction } => {
                let key = request
                    .session_id
                    .ok_or_else(|| anyhow::anyhow!("缺少会话"))?
                    .0;
                self.db.locate(key, anchor, direction).await
            }
            Action::Manage { operation } => {
                let result = self.fleet.manage(self, operation).await?;
                Ok(json!({"ok":true,"type":"managed","result":result}))
            }
            action @ Action::Project { .. } => self.project(machine, action).await,
            Action::Models {
                provider,
                model,
                thinking,
                cwd,
            } => {
                let agent = provider.as_str();
                ensure!(AGENTS.contains(&agent));
                if let Some(model) = model.filter(|m| !m.is_empty()) {
                    ensure!(self.has_model(agent, &model), "模型不可用");
                    if let Some(level) = &thinking {
                        ensure!(self.levels(agent, &model).contains(level), "无效推理等级");
                    }
                    self.remember(agent, &model, thinking.as_deref(), true)
                        .await?;
                } else {
                    self.probe(agent, cwd.as_deref().unwrap_or_default(), None);
                }
                Ok(json!({"ok":true,"type":"models"}))
            }
            Action::Run {
                argv,
                cwd,
                thinking,
                images,
            } => {
                Live::create(
                    self,
                    argv,
                    cwd.unwrap_or_default(),
                    thinking,
                    images,
                    request.request_id,
                )
                .await
            }
            action => {
                Live::dispatch(
                    self,
                    request
                        .session_id
                        .ok_or_else(|| anyhow::anyhow!("缺少会话 ID"))?,
                    request.request_id,
                    action,
                )
                .await
            }
        }
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    #[tokio::test]
    async fn native_effort_only_fills_matching_model() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let core = Core::start(dir.path().into(), dir.path().into()).await?;
        let mut row =
            json!({"agent":"codex","native":"one","updatedAt":1,"settings":{"model":"x"}});
        core.index(vec![row.clone()]).await;
        row["settings"] = json!({"model":"y","thinking":"high"});
        core.index(vec![row.clone()]).await;
        assert!(core.snapshot()["sessions"][0]["settings"]["thinking"].is_null());
        row["settings"]["model"] = json!("x");
        core.index(vec![row]).await;
        assert_eq!(
            core.snapshot()["sessions"][0]["settings"]["thinking"],
            "high"
        );
        Ok(())
    }
    #[tokio::test]
    async fn archive_is_reversible_without_changing_timestamp() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let core = Core::start(dir.path().into(), dir.path().into()).await?;
        let mut row = json!({"agent":"codex","native":"test","updatedAt":1,"archived":false,"settings":{"model":"m","thinking":"high"}});
        core.index(vec![row.clone()]).await;
        let id = "local:codex:test";
        let slot = core.slot(id)?;
        row["archived"] = json!(true);
        core.index(vec![row.clone()]).await;
        core.index(vec![]).await;
        assert_eq!(core.snapshot()["sessions"], json!([]));
        assert!(Arc::ptr_eq(&slot, &core.slot(id)?));
        row["archived"] = json!(false);
        core.index(vec![row]).await;
        assert_eq!(
            core.snapshot()["sessions"][0]["settings"]["thinking"],
            "high"
        );
        Ok(())
    }
    #[tokio::test]
    async fn external_codex_activity_without_open_reader() -> Result<()> {
        use std::io::Write;
        let dir = tempfile::tempdir()?;
        let core = Core::start(dir.path().into(), dir.path().into()).await?;
        let path = dir.path().join("external.jsonl");
        let mut file = std::fs::File::create(&path)?;
        let mut cursors = HashMap::new();
        let mut rows =
            vec![json!({"agent":"codex","native":"external","path":path,"title":"test"})];
        for (event, turn, expected) in [
            ("task_started", "historical", V::Null),
            ("task_started", "a", json!("running")),
            ("agent_message", "a", json!("running")),
            ("item_completed", "a", json!("running")),
            ("task_complete", "a", json!("completed")),
            ("task_started", "a", json!("completed")),
            ("task_started", "b", json!("running")),
            ("task_failed", "a", json!("running")),
            ("turn_aborted", "b", json!("interrupted")),
            ("task_started", "c", json!("running")),
            ("task_failed", "c", json!("failed")),
        ] {
            writeln!(
                file,
                "{}",
                json!({"type":"event_msg","payload":{"type":event,"turn_id":turn}})
            )?;
            history::observe_codex(&mut rows, &mut cursors);
            core.index(rows.clone()).await;
            let snapshot = core.snapshot();
            let s = snapshot["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["id"] == "local:codex:external")
                .unwrap();
            assert_eq!(s["externalTurn"], expected, "{event} {turn}");
            let session: tedr_protocol::Session = serde_json::from_value(s.clone())?;
            assert_eq!(
                json!(session.external_turn.as_ref().map(|t| t.status)),
                expected
            );
            if let Some(t) = session.external_turn {
                assert_eq!(t.id, s["externalTurnId"]);
            }
            assert_ne!(s["status"], "working");
        }
        Ok(())
    }
    #[tokio::test]
    async fn idle_reaping_releases_index_and_preserves_readers() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let core = Core::start(dir.path().into(), dir.path().into()).await?;
        let id = "local:codex:old";
        let mut record = json!({"agent":"codex","native":"old","updatedAt":1,"title":"first"});
        core.index(vec![record.clone()]).await;
        let slot = core.slot(id)?;
        let now = std::time::Instant::now();
        let later = now + Duration::from_secs(901);
        core.reap(later);
        assert!(core.state.read().unwrap().live.contains_key(id));
        drop(slot);
        core.mark_reader(id, true);
        core.reap(later);
        assert!(core.state.read().unwrap().live.contains_key(id));
        core.mark_reader(id, false);
        core.reap(now + Duration::from_secs(899));
        assert!(core.state.read().unwrap().live.contains_key(id));
        core.reap(later);
        assert!(core.state.read().unwrap().live.is_empty());
        assert!(core.state.read().unwrap().readers.is_empty());
        record["updatedAt"] = json!(2);
        record["title"] = json!("updated");
        core.index(vec![record]).await;
        assert_eq!(core.snapshot()["sessions"][0]["title"], "updated");
        Ok(())
    }
}
