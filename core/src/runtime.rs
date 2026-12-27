mod projects;
use tedr_protocol::control::{Action,Request};
use crate::{history,providers::{Agent,items,text},storage::Store,sessions::Live};
use anyhow::{Result,bail,ensure};
use std::{collections::{HashMap,HashSet},path::{Path,PathBuf},sync::{Arc,RwLock},time::{SystemTime,UNIX_EPOCH,Duration}};
use serde_json::{json,Value as V};
use tokio::sync::{broadcast,Mutex};

pub fn now()->u64{SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()as u64}
pub fn key(agent:&str,native:&str)->String{format!("local:{agent}:{native}")}
pub const AGENTS:[&str;3]=["codex","pi","cursor"];
pub fn fresh(record:&V)->V{
    let agent=text(&record["agent"]);let id=key(agent,text(&record["native"]));
    json!({"machineId":"local","id":id,"agent":agent,"title":text(&record["title"]),"cwd":text(&record["cwd"]),"updatedAt":record["updatedAt"],"status":"idle","writeState":"checking","writeReason":"","capabilities":["timeline"],"actions":[],"settings":record["settings"].as_object().cloned().unwrap_or_default(),"native":record["native"],"path":record["path"],"cli":record["cli"]})
}
#[derive(Default)]struct Book{
    projects:Vec<tedr_protocol::drafts::Project>,sessions:HashMap<String,V>,catalogs:HashMap<String,V>,
    live:HashMap<String,Arc<Mutex<Live>>>,readers:HashMap<String,usize>,probes:HashSet<String>,
}
pub struct Core{
    pub fleet:crate::machines::Fleet,
    pub db:Store,pub root:PathBuf,pub home:PathBuf,pub tx:broadcast::Sender<Arc<V>>,
    state:RwLock<Book>,project_lock:Mutex<()>,
}
impl Core{
    pub async fn start(root:PathBuf,home:PathBuf)->Result<Arc<Self>>{
        let db=Store::open(&root)?;let mut book=Book::default();
        let projects=db.get("desktop","projects").await?;if !projects.is_null(){book.projects=serde_json::from_value(projects)?;}
        for row in db.list("sessions").await?{book.sessions.insert(text(&row["id"]).into(),fresh(&row));}
        for mut row in db.list("catalogs").await?{
            let agent=text(&row["agent"]).to_owned();row["refreshing"]=json!(false);row["stale"]=json!(now().saturating_sub(row["verified"].as_u64().unwrap_or_default())>=21600000);
            book.catalogs.insert(agent,row);
        }
        let core=Arc::new(Self{fleet:Default::default(),db,root,home:home.clone(),tx:broadcast::channel(1024).0,state:RwLock::new(book),project_lock:Mutex::new(())});
        let this=core.clone();tokio::spawn(async move{
            let rows=tokio::task::spawn_blocking(move||history::discover(&home)).await.unwrap_or_default();
            this.index(rows).await;
        });
        let weak=Arc::downgrade(&core);
        tokio::spawn(async move{loop{
            tokio::time::sleep(Duration::from_secs(30)).await;let Some(core)=weak.upgrade()else{break};
            core.reap(std::time::Instant::now());
        }});
        Ok(core)
    }
    pub async fn index(&self,rows:Vec<V>){
        let mut changed=vec![];
        for record in rows{
            let mut row=fresh(&record);let id=text(&row["id"]).to_owned();
            {let mut b=self.state.write().unwrap();
            if b.live.contains_key(&id){continue;}
            if let Some(old)=b.sessions.get(&id){
                if old["updatedAt"].as_u64()>=row["updatedAt"].as_u64()&&(!old["path"].is_null()||row["path"].is_null()){continue;}
                row["settings"]=old["settings"].clone();
                if row["path"].is_null(){row["path"]=old["path"].clone();}
            }
            b.sessions.insert(id.clone(),row.clone());}
            let _=self.db.put("sessions",&id,&row).await;changed.push(row);
        }
        if !changed.is_empty(){self.publish(json!({"type":"patch","sessions":changed}));}
    }
    pub fn publish(&self,mut v:V){
        if v["type"]=="patch"&&v.get("catalogs").is_some(){v["catalogs"]=self.snapshot()["catalogs"].take();}
        let _=self.tx.send(Arc::new(v));
    }
    pub fn snapshot(&self)->V{
        let b=self.state.read().unwrap();self.fleet.merge(json!({"type":"snapshot","machines":[{"id":"local","name":"本机","online":true}],"sessions":b.sessions.values().collect::<Vec<_>>(),"projects":b.projects,"catalogs":b.catalogs.values().collect::<Vec<_>>()}))
    }
    pub fn mark_reader(&self,id:&str,add:bool){
        let mut b=self.state.write().unwrap();
        if add{*b.readers.entry(id.into()).or_default()+=1;}
        else if let Some(n)=b.readers.get_mut(id){
            *n-=1;
            if *n==0{
                b.readers.remove(id);
                if let Some(slot)=b.live.get(id) && let Ok(mut s)=slot.try_lock(){s.touch();}
            }
        }
    }
    fn reap(&self,now:std::time::Instant){
        let mut expired=Vec::new();
        let mut release=Vec::new();
        {
            let mut book=self.state.write().unwrap();
            let Book{live,readers,sessions,..}=&mut *book;
            live.retain(|id,slot|{
                // A cloned slot may be between lookup and lock acquisition.
                if readers.contains_key(id)||Arc::strong_count(slot)!=1{return true;}
                let Ok(mut session)=slot.try_lock() else{return true};
                if !session.can_expire(now){return true;}
                session.invalidate();
                release.push(slot.clone());
                if let Some(row)=sessions.get_mut(id){*row=fresh(row);expired.push(row.clone());}
                false
            });
        }
        drop(release);
        if !expired.is_empty(){self.publish(json!({"type":"patch","sessions":expired}));}
    }
    pub fn reading(&self,id:&str)->bool{self.state.read().unwrap().readers.get(id).is_some_and(|n|*n>0)}
    pub fn slot(&self,id:&str)->Result<Arc<Mutex<Live>>>{
        let mut b=self.state.write().unwrap();let row=b.sessions.get(id).ok_or_else(||anyhow::anyhow!("会话不存在"))?.clone();
        Ok(b.live.entry(id.into()).or_insert_with(||Arc::new(Mutex::new(Live::new(row)))).clone())
    }
    pub fn patch(&self,row:&V){self.state.write().unwrap().sessions.insert(text(&row["id"]).into(),row.clone());self.publish(json!({"type":"patch","sessions":[row]}));}
    pub fn catalog(&self,agent:&str)->V{self.state.read().unwrap().catalogs.get(agent).cloned().unwrap_or_else(||json!({"agent":agent,"machine":"local","models":[],"stale":true,"efforts":{}}))}
    pub fn levels(&self,agent:&str,model:&str)->V{
        items(&self.catalog(agent)["models"]).iter().find(|m|m["id"]==model).map(|m|m["reasoning"].clone()).unwrap_or(json!([]))
    }
    async fn update_catalog(&self,agent:&str,row:V)->Result<()>{
        let catalogs={let mut state=self.state.write().unwrap();state.catalogs.insert(agent.into(),row.clone());state.catalogs.values().cloned().collect::<Vec<_>>()};
        self.publish(json!({"type":"patch","sessions":[],"catalogs":catalogs}));
        self.db.put("catalogs",agent,&row).await
    }
    pub async fn remember(&self,agent:&str,model:&str,thinking:Option<&str>,adopt:bool)->Result<()>{
        let mut row=self.catalog(agent);
        if adopt{row["model"]=json!(model);}
        if let Some(level)=thinking{row["efforts"][model]=json!(level);}
        let selected=text(&row["model"]).to_string();let level=row["efforts"][&selected].clone();
        row["thinking"]=if items(&self.levels(agent,&selected)).contains(&level){level}else{V::Null};
        self.update_catalog(agent,row).await
    }
    pub fn probe(self:&Arc<Self>,agent:&str,cwd:&str,connected:Option<Arc<crate::process::Pipe>>){
        let current=self.catalog(agent);
        if current["retryAt"].as_u64().unwrap_or(0)>now()||now().saturating_sub(current["verified"].as_u64().unwrap_or(0))<21600000{return;}
        if !self.state.write().unwrap().probes.insert(agent.into()){return;}
        let this=self.clone();let agent=agent.to_owned();let dir=if Path::new(cwd).is_dir(){PathBuf::from(cwd)}else{this.home.clone()};
        tokio::spawn(async move{
            let mut row=this.catalog(&agent);row["refreshing"]=json!(true);let _=this.update_catalog(&agent,row).await;
            let result=tokio::time::timeout(Duration::from_secs(20),async{
                let pipe=match connected {
                    Some(pipe)=>pipe,
                    None=>{
                        let (query,mut notifications)=Agent::start(&agent,&dir).await?;
                        // A catalog-only process has no session event consumer.
                        tokio::spawn(async move {while notifications.recv().await.is_some() {}});
                        query.pipe
                    },
                };
                let models=Agent::models(&agent,&pipe).await?;
                if agent=="codex"{
                    let this=this.clone();
                    tokio::spawn(async move {
                    if let Ok(v)=pipe.call("thread/list",json!({"limit":100,"sortKey":"updated_at"})).await{
                    this.index(items(&v["data"]).iter().filter(|t|t["id"].is_string()).map(|t|json!({"native":t["id"],"agent":"codex","cwd":t["cwd"],"title":t["name"].as_str().unwrap_or(text(&t["preview"])),"updatedAt":t["updatedAt"].as_u64().unwrap_or(0)*1000,"path":t["path"]})).collect()).await;
                    }
                    });
                }
                Ok::<_,anyhow::Error>(models)
            }).await;
            let mut row=this.catalog(&agent);row["refreshing"]=json!(false);
            if let Ok(Ok(models))=result{
                row["verified"]=json!(now());row["stale"]=json!(false);row["failed"]=json!(false);row["backoff"]=json!(0);
                if !models.iter().any(|m|m["id"]==row["model"]){row["model"]=V::Null;row["thinking"]=V::Null;}
                row["models"]=json!(models);
            }else{let delay=(row["backoff"].as_u64().unwrap_or(0)*2).clamp(30000,900000);row["backoff"]=json!(delay);row["retryAt"]=json!(now()+delay);row["failed"]=json!(true);row["stale"]=json!(true);}
            let _=this.update_catalog(&agent,row).await;this.state.write().unwrap().probes.remove(&agent);
        });
    }
    pub async fn control(self:&Arc<Self>,r:V)->Result<V>{
        #[cfg(feature="automation")]
        if matches!(text(&r["type"]),"stats"|"probe"|"digest"){
            let machine=text(&r["machineId"]);
            if machine!="local"{return self.fleet.link(machine)?.control(r).await;}
            match text(&r["type"]){
                "stats"=>return Ok(crate::metrics::stats()?),
                "probe"=>return Ok(json!({"ok":true})),
                _=>{
                    use sha2::{Digest,Sha256};
                    let file=PathBuf::from(text(&r["path"]));ensure!(file.parent()==Some(self.root.join("attachments").as_path()));
                    let bytes=tokio::fs::read(file).await?;return Ok(json!(format!("{:x}",Sha256::digest(bytes))))
                }
            }
        }
        let request:Request=serde_json::from_value(r)?;
        let machine=request.machine_id.0.as_str();
        if machine!="local" {
            if let Action::Project{op,cwd,..}=&request.action {
                if matches!(op.as_str(),"add"|"browse") {
                    let result=self.fleet.link(machine)?.control(json!({"type":"project","op":"browse","cwd":cwd})).await?;
                    if result["ok"]!=true||op=="browse"{return Ok(result);}
                }
            }else{return self.fleet.link(machine)?.control(json!(request)).await;}
        }
        match request.action {
            action@Action::Project{..}=>self.project(machine,action).await,
            Action::Models{provider,model,thinking,cwd}=>{
                let agent=provider.as_str();ensure!(AGENTS.contains(&agent));
                if let Some(model)=model.filter(|m|!m.is_empty()){
                    ensure!(items(&self.catalog(agent)["models"]).iter().any(|m|m["id"]==model),"模型不可用");
                    if let Some(level)=&thinking{ensure!(items(&self.levels(agent,&model)).iter().any(|v|v==level),"无效推理等级");}
                    self.remember(agent,&model,thinking.as_deref(),true).await?;
                }else{self.probe(agent,cwd.as_deref().unwrap_or_default(),None);}
                Ok(json!({"ok":true,"type":"models"}))
            },
            Action::Run{argv,cwd,thinking,images}=>Live::create(self,argv,cwd.unwrap_or_default(),thinking,images,request.request_id).await,
            action=>Live::dispatch(self,request.session_id.ok_or_else(||anyhow::anyhow!("缺少会话 ID"))?,request.request_id,action).await,
        }
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    #[tokio::test]
    async fn idle_reaping_releases_index_and_preserves_readers()->Result<()>{
        let dir=tempfile::tempdir()?;
        let core=Core::start(dir.path().into(),dir.path().into()).await?;
        let id="local:codex:old";
        let mut record=json!({"agent":"codex","native":"old","updatedAt":1,"title":"first"});
        core.index(vec![record.clone()]).await;
        let slot=core.slot(id)?;
        let now=std::time::Instant::now();
        let later=now+Duration::from_secs(901);
        core.reap(later);
        assert!(core.state.read().unwrap().live.contains_key(id));
        drop(slot);
        core.mark_reader(id,true);
        core.reap(later);
        assert!(core.state.read().unwrap().live.contains_key(id));
        core.mark_reader(id,false);
        core.reap(now+Duration::from_secs(899));
        assert!(core.state.read().unwrap().live.contains_key(id));
        core.reap(later);
        assert!(core.state.read().unwrap().live.is_empty());
        assert!(core.state.read().unwrap().readers.is_empty());
        record["updatedAt"]=json!(2);record["title"]=json!("updated");
        core.index(vec![record]).await;
        assert_eq!(core.snapshot()["sessions"][0]["title"],"updated");
        Ok(())
    }
}
