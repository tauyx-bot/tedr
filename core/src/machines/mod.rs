use crate::{providers::{items,text},runtime::Core,wire::{self,Conn}};
use anyhow::{Result,ensure,anyhow,bail};
use serde::{Serialize,Deserialize};
use serde_json::{Value as V,json};
use std::{collections::{HashMap,BTreeMap},sync::{Arc,RwLock,Mutex,atomic::{AtomicU64,Ordering}},time::Duration,net::Ipv4Addr};
use tokio::{io::AsyncWriteExt,net::TcpStream,sync::{oneshot,mpsc},time::{sleep,timeout}};
use hmac::{Hmac,Mac};
use sha2::Sha256;
use uuid::Uuid;
pub mod bootstrap;

#[derive(Clone,Serialize,Deserialize)]pub struct Target{pub id:String,pub alias:String,pub address:Ipv4Addr}
#[derive(Serialize,Deserialize)]pub struct RemoteEndpoint{pub address:Ipv4Addr,pub port:u16,pub token:String,pub pid:u32,pub build:String}
#[derive(Default)]pub struct Fleet(RwLock<BTreeMap<String,View>>);
#[derive(Default)]struct View{link:Option<Arc<Link>>,sessions:HashMap<String,V>,catalogs:Vec<V>}
pub struct Link{
    id:String,tx:mpsc::Sender<Vec<u8>>,seq:AtomicU64,
    calls:Mutex<HashMap<u64,oneshot::Sender<V>>>,
    watches:Mutex<HashMap<u64,(Arc<Conn>,u64)>>,
}
pub struct Subscription{link:Arc<Link>,sub:u64}
impl Drop for Subscription{fn drop(&mut self){
    self.link.watches.lock().unwrap().remove(&self.sub);
    let _=self.link.tx.try_send(tedr_protocol::frame(&json!({"method":"unwatch","sub":self.sub})));
}}
impl Subscription{pub async fn older(&self)->Result<()>{self.link.enqueue(tedr_protocol::frame(&json!({"method":"history","sub":self.sub}))).await}}
fn qualify(machine:&str,key:&str)->Result<String>{Ok(format!("{}:{}",machine,key.strip_prefix("local:").ok_or_else(||anyhow!("无效远端标识"))?))}
fn local(machine:&str,key:&str)->Result<String>{Ok(format!("local:{}",key.strip_prefix(&format!("{machine}:")).ok_or_else(||anyhow!("会话不属于目标机器"))?))}
impl Link{
    async fn enqueue(&self,b:Vec<u8>)->Result<()>{timeout(Duration::from_secs(5),self.tx.send(b)).await?.map_err(|_|anyhow!("机器离线"))}
    pub async fn call(&self,method:&str,data:V)->Result<V>{
        let n=self.seq.fetch_add(1,Ordering::Relaxed);let (tx,rx)=oneshot::channel();
        self.calls.lock().unwrap().insert(n,tx);
        let result=async{
            self.enqueue(tedr_protocol::frame(&json!({"id":n,"method":method,"data":data}))).await?;
            timeout(Duration::from_secs(28),rx).await.map_err(|_|anyhow!("unconfirmed"))?.map_err(|_|anyhow!("unconfirmed"))
        }.await;
        self.calls.lock().unwrap().remove(&n);result
    }
    pub(crate) async fn control(&self,mut data:V)->Result<V>{
        if let Some(key)=data["sessionId"].as_str(){data["sessionId"]=json!(local(&self.id,key)?);}
        data["machineId"]=json!("local");let mut reply=self.call("control",data).await?;
        if let Some(key)=reply["sessionId"].as_str(){reply["sessionId"]=json!(qualify(&self.id,key)?);}
        Ok(reply)
    }
    pub async fn subscribe(self:&Arc<Self>,key:&str,c:Arc<Conn>,client:u64)->Result<Subscription>{
        let key=local(&self.id,key)?;let sub=self.seq.fetch_add(1,Ordering::Relaxed);
        self.watches.lock().unwrap().insert(sub,(c,client));let handle=Subscription{link:self.clone(),sub};
        self.enqueue(tedr_protocol::frame(&json!({"method":"watch","sub":sub,"data":{"machineId":"local","sessionId":key}}))).await?;Ok(handle)
    }
    pub async fn binary(&self,data:&[u8])->Result<()>{self.enqueue(wire::encode(1,wire::DATA,data)).await}
}
impl Fleet{
    pub fn link(&self,id:&str)->Result<Arc<Link>>{self.0.read().unwrap().get(id).and_then(|v|v.link.clone()).ok_or_else(||anyhow!("机器离线"))}
    pub fn merge(&self,mut snapshot:V)->V{
        for (id,view) in self.0.read().unwrap().iter(){
            snapshot["machines"].as_array_mut().unwrap().push(json!({"id":id,"name":id,"online":view.link.is_some()}));
            snapshot["sessions"].as_array_mut().unwrap().extend(view.sessions.values().cloned());
            snapshot["catalogs"].as_array_mut().unwrap().extend(view.catalogs.clone());
        }snapshot
    }
    fn update(&self,core:&Core,link:&Arc<Link>,mut v:V)->Result<()>{
        let id=&link.id;
        if let Some(n)=v["id"].as_u64(){if let Some(sender)=link.calls.lock().unwrap().remove(&n){let _=sender.send(v["data"].take());}return Ok(());}
        if let Some(n)=v["sub"].as_u64(){if let Some((c,sub))=link.watches.lock().unwrap().get(&n){v["sub"]=json!(sub);c.with(|q|q.control(tedr_protocol::frame(&v)));}return Ok(());}
        if v["type"]=="delivery"{v["machineId"]=json!(id);v["sessionId"]=json!(qualify(id,text(&v["sessionId"]))?);core.publish(v);return Ok(());}
        let initial=v["type"]=="snapshot";ensure!(initial||v["type"]=="patch");
        let mut changed=vec![];
        {
            let mut views=self.0.write().unwrap();let view=views.entry(id.clone()).or_default();
            if initial{view.link=Some(link.clone());view.sessions.clear();}
            for original in items(&v["sessions"]){let mut row=original.clone();let key=qualify(id,text(&row["id"]))?;
                row["machineId"]=json!(id);row["id"]=json!(key);view.sessions.insert(key,row.clone());changed.push(row);}
            if v["catalogs"].is_array(){view.catalogs=items(&v["catalogs"]).to_vec();for row in &mut view.catalogs{row["machine"]=json!(id);}}
        }
        if initial{core.publish(core.snapshot());}else{
            let mut update=json!({"type":"patch","sessions":changed});if v["catalogs"].is_array(){update["catalogs"]=json!([]);}core.publish(update);
        }Ok(())
    }
}

pub async fn listen(core:Arc<Core>,address:Ipv4Addr,token:&str,build:String)->Result<()>{
    ensure!(address.is_private(),"只允许绑定明确的局域网地址");
    let listener=tokio::net::TcpListener::bind((address,0)).await?;
    let info=RemoteEndpoint{address,port:listener.local_addr()?.port(),token:token.into(),pid:std::process::id(),build};
    let root=&core.root;
    std::fs::write(root.join("remote.tmp"),serde_json::to_vec(&info)?)?;
    std::fs::rename(root.join("remote.tmp"),root.join("remote.json"))?;
    let token=token.to_owned();
    tokio::spawn(async move{while let Ok((mut stream,peer))=listener.accept().await{
        if !matches!(peer.ip(),std::net::IpAddr::V4(ip) if ip.is_private()){continue;}
        let core=core.clone();let token=token.clone();
        tokio::spawn(async move{let _=async{
            stream.set_nodelay(true)?;
            let nonce=Uuid::new_v4();stream.write_all(nonce.as_bytes()).await?;
            let mut mac=Hmac::<Sha256>::new_from_slice(token.as_bytes())?;mac.update(nonce.as_bytes());
            let proof=mac.finalize().into_bytes().iter().map(|v|format!("{v:02x}")).collect::<String>();
            crate::transport::serve(stream,core,&proof).await
        }.await;});
    }});Ok(())
}

async fn connect(core:&Arc<Core>,id:&str,info:&RemoteEndpoint)->Result<()>{
    use tokio::io::AsyncReadExt;
    let mut s=timeout(Duration::from_secs(3),TcpStream::connect((info.address,info.port))).await??;s.set_nodelay(true)?;
    let mut nonce=[0u8;16];timeout(Duration::from_secs(3),s.read_exact(&mut nonce)).await??;
    let mut mac=Hmac::<Sha256>::new_from_slice(info.token.as_bytes())?;mac.update(&nonce);
    let token=mac.finalize().into_bytes().iter().map(|v|format!("{v:02x}")).collect::<String>();
    s.write_all(&tedr_protocol::frame(&json!({"method":"hello","token":token}))).await?;
    let (mut input,mut output)=s.into_split();let (tx,mut rx)=mpsc::channel::<Vec<u8>>(8);
    let link=Arc::new(Link{id:id.into(),tx,seq:AtomicU64::new(1),calls:Mutex::new(HashMap::new()),watches:Mutex::new(HashMap::new())});
    let writer=async{while let Some(data)=rx.recv().await{timeout(Duration::from_secs(10),output.write_all(&data)).await??;}Ok::<_,anyhow::Error>(())};
    let reader=async{loop{
        let Some((0,wire::DATA,data))=timeout(Duration::from_secs(35),wire::read_frame(&mut input)).await?? else{bail!("远端连接断开")};
        core.fleet.update(core,&link,serde_json::from_slice(&data)?)?;
    }};
    let pulse=async{loop{sleep(Duration::from_secs(12)).await;timeout(Duration::from_secs(8),link.call("ping",V::Null)).await??;}};
    let result=tokio::select!{r=reader=>r,w=writer=>w,h=pulse=>h};
    link.calls.lock().unwrap().clear();link.watches.lock().unwrap().clear();
    {let mut map=core.fleet.0.write().unwrap();let view=map.entry(id.into()).or_default();view.link=None;
    for s in view.sessions.values_mut(){s["writeState"]=json!("unavailable");s["writeReason"]=json!("机器离线");s["capabilities"]=json!(["timeline"]);}}
    core.publish(core.snapshot());result
}
pub async fn coordinate(core:&Arc<Core>)->Result<()>{
    for row in core.db.list("machines").await?{
        let t:Target=serde_json::from_value(row)?;t.validate()?;
        core.fleet.0.write().unwrap().insert(t.id.clone(),View::default());let core=core.clone();
        tokio::spawn(async move{loop{
            match t.bootstrap().await{
                Ok(info)=>{for _ in 0..3{let _=connect(&core,&t.id,&info).await;sleep(Duration::from_millis(500)).await;}},
                Err(e)=>{eprintln!("{}: {e}",t.id);sleep(Duration::from_secs(15)).await;}
            }
        }});
    }Ok(())
}
