use super::*;
use serde::{Deserialize, Serialize};
use tedr_protocol::{Catalog, Model};
const TTL: u64 = 6 * 60 * 60 * 1000;
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Cached {
    #[serde(flatten)]
    pub view: Catalog,
    verified: u64,
    retry_at: u64,
    backoff: u64,
    efforts: HashMap<String, String>,
}
impl Cached {
    pub fn restore(&mut self, now: u64) {
        self.view.refreshing = false;
        self.view.stale = now.saturating_sub(self.verified) >= TTL || self.view.failed;
    }
    fn levels(&self, model: &str) -> &[String] {
        self.view
            .models
            .iter()
            .find(|m| m.id == model)
            .map(|m| m.reasoning.as_slice())
            .unwrap_or_default()
    }
    fn select(&mut self, model: &str, level: Option<&str>, adopt: bool) {
        if adopt {
            self.view.model = Some(model.into());
        }
        if let Some(level) = level {
            self.efforts.insert(model.into(), level.into());
        }
        self.reconcile();
    }
    fn reconcile(&mut self) {
        self.view.thinking = self
            .view
            .model
            .as_ref()
            .and_then(|m| self.efforts.get(m).filter(|v| self.levels(m).contains(v)))
            .cloned();
    }
    fn refreshed(&mut self, models: Option<Vec<Model>>, now: u64) {
        self.view.refreshing = false;
        self.view.stale = models.is_none();
        self.view.failed = models.is_none();
        if let Some(models) = models {
            self.verified = now;
            self.retry_at = 0;
            self.backoff = 0;
            self.view.model = self
                .view
                .model
                .take()
                .filter(|id| models.iter().any(|m| m.id == *id));
            self.view.models = models;
            self.reconcile();
        } else {
            self.backoff = (self.backoff.saturating_mul(2)).clamp(30_000, 900_000);
            self.retry_at = now + self.backoff;
        }
    }
}
impl Core {
    pub(crate) fn refresh_catalog(self: &Arc<Self>, agent: &str) {
        if let Some(c) = self.state.write().unwrap().catalogs.get_mut(agent) {
            c.retry_at = 0;
            c.verified = 0;
        }
        self.probe(agent, "", None);
    }
    pub(crate) fn has_model(&self, agent: &str, id: &str) -> bool {
        self.state
            .read()
            .unwrap()
            .catalogs
            .get(agent)
            .is_some_and(|c| c.view.models.iter().any(|m| m.id == id))
    }
    fn catalog(&self, agent: &str) -> Cached {
        self.state
            .read()
            .unwrap()
            .catalogs
            .get(agent)
            .cloned()
            .unwrap_or_else(|| Cached {
                view: Catalog {
                    agent: agent.into(),
                    machine: "local".into(),
                    stale: true,
                    ..Default::default()
                },
                ..Default::default()
            })
    }
    pub fn levels(&self, agent: &str, model: &str) -> Vec<String> {
        self.state
            .read()
            .unwrap()
            .catalogs
            .get(agent)
            .map(|c| c.levels(model).to_owned())
            .unwrap_or_default()
    }
    async fn change_catalog(&self, agent: &str, edit: impl FnOnce(&mut Cached)) -> Result<()> {
        let _writer = self.model_lock.lock().await;
        let mut row = self.catalog(agent);
        edit(&mut row);
        let result = self.db.put("catalogs", agent, &json!(row)).await;
        if result.is_err() {
            row = self.catalog(agent);
            row.view.refreshing = false;
            row.view.failed = true;
            row.view.stale = true;
        }
        self.state
            .write()
            .unwrap()
            .catalogs
            .insert(agent.into(), row);
        self.publish(json!({"type":"patch","sessions":[],"catalogs":[]}));
        result
    }
    pub async fn remember(
        &self,
        agent: &str,
        model: &str,
        thinking: Option<&str>,
        adopt: bool,
    ) -> Result<()> {
        self.change_catalog(agent, |c| c.select(model, thinking, adopt))
            .await
    }
    pub fn probe(
        self: &Arc<Self>,
        agent: &str,
        cwd: &str,
        connected: Option<Arc<crate::process::Pipe>>,
    ) {
        {
            let mut book = self.state.write().unwrap();
            let time = now();
            if book
                .catalogs
                .get(agent)
                .is_some_and(|c| c.retry_at > time || time.saturating_sub(c.verified) < TTL)
                || !book.probes.insert(agent.into())
            {
                return;
            }
        }
        let this = self.clone();
        let agent = agent.to_owned();
        let dir = if Path::new(cwd).is_dir() {
            PathBuf::from(cwd)
        } else {
            this.home.clone()
        };
        tokio::spawn(async move {
            let _ = this
                .change_catalog(&agent, |c| c.view.refreshing = true)
                .await;
            let result=tokio::time::timeout(Duration::from_secs(20),async{
                let pipe=match connected {
                    Some(pipe)=>pipe,
                    None=>{
                        let (query,mut notifications)=Agent::start_session(&agent,&dir,None).await?;
                        // A catalog-only process has no session event consumer.
                        tokio::spawn(async move {while notifications.recv().await.is_some() {}});
                        query.pipe
                    },
                };
                let models=Agent::models(&agent,&pipe).await?;
                if agent=="codex" && !cfg!(feature="isolated-history"){
                    let this=this.clone();
                    tokio::spawn(async move {
                    if let Ok(v)=pipe.call("thread/list",json!({"limit":100,"sortKey":"updated_at"})).await{
                    this.index(items(&v["data"]).iter().filter(|t|t["id"].is_string()).map(|t|json!({
                        "native":t["id"],"source":t["source"],"threadSource":t["threadSource"],
                        "parentThreadId":t["parentThreadId"],"agent":"codex","cwd":t["cwd"],
                        "agentNickname":t["agentNickname"],"agentRole":t["agentRole"],
                        "title":t["name"].as_str().unwrap_or(text(&t["preview"])),
                        "updatedAt":t["updatedAt"].as_u64().unwrap_or(0)*1000,"path":t["path"]
                    })).collect()).await;
                    }
                    });
                }
                Ok::<_,anyhow::Error>(models)
            }).await;
            let models = result.ok().and_then(Result::ok);
            let _ = this
                .change_catalog(&agent, |c| c.refreshed(models, now()))
                .await;
            this.state.write().unwrap().probes.remove(&agent);
        });
    }
}
#[test]
fn refresh_and_preference_rules() {
    let mut c = Cached::default();
    let models = ["a/x", "b/x"].map(|id| Model {
        id: id.into(),
        name: "X".into(),
        reasoning: vec!["low".into(), "high".into()],
    });
    c.refreshed(Some(models.to_vec()), 1);
    c.select("a/x", Some("high"), true);
    c.select("b/x", Some("low"), false);
    assert_eq!(c.view.model.as_deref(), Some("a/x"));
    assert_eq!(c.view.thinking.as_deref(), Some("high"));
    c.refreshed(None, 42);
    assert_eq!(c.retry_at, 30042);
    assert_eq!(c.view.models.len(), 2);
    let mut c: Cached = serde_json::from_value(json!(c)).unwrap();
    c.select("b/x", None, true);
    assert_eq!(c.view.thinking.as_deref(), Some("low"));
    c.refreshed(Some(vec![models[0].clone()]), 50);
    assert!(c.view.model.is_none() && c.view.thinking.is_none());
    c.restore(TTL + 50);
    assert!(c.view.stale);
}

#[tokio::test]
async fn catalog_failure_keeps_last_confirmed_preference() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let core = Core::start(dir.path().into(), dir.path().into()).await?;
    let models = ["a", "b"].map(|id| Model {
        id: id.into(),
        name: id.into(),
        reasoning: vec!["low".into(), "high".into()],
    });
    core.change_catalog("codex", |c| c.refreshed(Some(models.to_vec()), 1))
        .await?;
    core.remember("codex", "a", Some("low"), true).await?;
    core.db.query(|db| {
        db.execute_batch("CREATE TEMP TRIGGER deny_catalog BEFORE INSERT ON kv WHEN new.bucket='catalogs' BEGIN SELECT RAISE(FAIL, 'test'); END;")?;
        Ok(())
    }).await?;
    assert!(
        core.remember("codex", "b", Some("high"), true)
            .await
            .is_err()
    );
    let failed = core.catalog("codex").view;
    assert_eq!(failed.model.as_deref(), Some("a"));
    assert_eq!(failed.thinking.as_deref(), Some("low"));
    assert!(failed.failed && !failed.refreshing);
    core.db
        .query(|db| {
            db.execute_batch("DROP TRIGGER deny_catalog")?;
            Ok(())
        })
        .await?;
    core.remember("codex", "b", Some("high"), true).await?;
    for result in [None, Some(models.to_vec())] {
        core.change_catalog("codex", |c| c.refreshed(result, 2))
            .await?;
        let view = core.catalog("codex").view;
        assert_eq!(view.model.as_deref(), Some("b"));
        assert_eq!(view.thinking.as_deref(), Some("high"));
    }
    Ok(())
}
