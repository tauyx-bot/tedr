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
    projects:Vec<V>,sessions:HashMap<String,V>,catalogs:HashMap<String,V>,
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
        book.projects=items(&db.get("desktop","projects").await?).to_vec();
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
            let live=core.state.read().unwrap().live.clone();
            for (key,slot) in live {if !core.reading(&key)&&let Ok(mut s)=slot.try_lock(){s.expire(&core).await;}}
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
    pub fn mark_reader(&self,id:&str,add:bool){let mut b=self.state.write().unwrap();let n=b.readers.entry(id.into()).or_default();if add{*n+=1}else{*n=n.saturating_sub(1)}}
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
    pub async fn project(&self,r:&V)->Result<V>{
        let _guard=self.project_lock.lock().await;let op=text(&r["op"]);let machine=text(&r["machineId"]);
        let raw=text(&r["cwd"]).trim();ensure!(!raw.is_empty(),"请选择目录");
        let path=if machine=="local"&&op=="add"{
            ensure!(tokio::fs::metadata(raw).await?.is_dir(),"目录不可用");
            tokio::fs::canonicalize(raw).await?.to_string_lossy().trim_start_matches(r"\\?\").to_string()
        }else{raw.to_string()};
        if op=="browse"{
            let mut dirs=tokio::fs::read_dir(&path).await?;let mut paths=vec![];
            while let Some(e)=dirs.next_entry().await?{if e.file_type().await?.is_dir(){paths.push(e.path());}}
            paths.sort();return Ok(json!({"ok":true,"type":"directories","paths":paths}));
        }
        let mut projects=self.state.read().unwrap().projects.clone();
        let pos=projects.iter().position(|p|p["machine"]==machine&&(p["path"]==path||machine=="local"&&cfg!(windows)&&text(&p["path"]).eq_ignore_ascii_case(&path)));
        let mut actual=path.clone();
        if let Some(i)=pos{
            actual=text(&projects[i]["path"]).into();
            if op=="remove"{projects.remove(i);}else if op=="add"{projects[i]["collapsed"]=json!(false);}else{
                for (k,dst) in [("pinned","favorite"),("collapsed","collapsed"),("name","name")]{if !r[k].is_null(){projects[i][dst]=r[k].clone();}}
            }
        }else{
            ensure!(op=="add","找不到项目");let name=text(&r["name"]).trim();
            let name=if name.is_empty(){path.trim_end_matches(['/','\\']).rsplit(['/','\\']).next().unwrap_or(&path)}else{name};
            projects.push(json!({"machine":machine,"path":path,"name":name,"favorite":false,"collapsed":false}));
        }
        self.db.put("desktop","projects",&json!(projects)).await?;self.state.write().unwrap().projects=projects.clone();
        self.publish(json!({"type":"patch","sessions":[],"projects":projects}));Ok(json!({"ok":true,"type":"project","path":actual}))
    }
    pub async fn control(self:&Arc<Self>,r:V)->Result<V>{
        let op=text(&r["type"]);let model=text(&r["model"]);
        let machine=text(&r["machineId"]);
        if machine!="local"{
            if op!="project"{return self.fleet.link(machine)?.control(r).await;}
            if matches!(text(&r["op"]),"add"|"browse"){
                let mut request=r.clone();request["op"]=json!("browse");
                let result=self.fleet.link(machine)?.control(request).await?;
                if result["ok"]!=true||r["op"]=="browse"{return Ok(result);}
            }
        }
        match op{
            "project"=>self.project(&r).await,
            #[cfg(feature="automation")]
            "stats"=>Ok(crate::metrics::stats()?),
            #[cfg(feature="automation")]
            "probe"=>Ok(json!({"ok":true})),
            #[cfg(feature="automation")]
            "digest"=>{
                use sha2::{Digest,Sha256};
                let file=PathBuf::from(text(&r["path"]));ensure!(file.parent()==Some(self.root.join("attachments").as_path()));
                let bytes=tokio::fs::read(file).await?;Ok(json!(format!("{:x}",Sha256::digest(bytes))))
            },
            "models"=>{
                let agent=text(&r["provider"]);ensure!(AGENTS.contains(&agent));
                if model.is_empty(){self.probe(agent,text(&r["cwd"]),None);}else{
                    ensure!(items(&self.catalog(agent)["models"]).iter().any(|m|m["id"]==model),"模型不可用");
                    if r["thinking"].is_string(){ensure!(items(&self.levels(agent,model)).contains(&r["thinking"]),"无效推理等级");}
                    self.remember(agent,model,r["thinking"].as_str(),true).await?;
                }
                Ok(json!({"ok":true,"type":"models"}))
            },
            "run"=>Live::create(self,r).await,
            "send"|"setting"|"choose"|"answer"|"interrupt"|"queue"|"check"=>Live::dispatch(self,r).await,
            _=>bail!("不支持的操作")
        }
    }
}
