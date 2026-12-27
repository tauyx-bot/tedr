use crate::{
    providers::text,
    runtime::Core,
    sessions::Live,
    wire::{self, Conn},
};
use anyhow::{Result, bail, ensure};
use futures::StreamExt;
use serde_json::{Value as V, json};
use std::{collections::HashMap, io, sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use tedr_protocol::{frame, reader};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt},
    time::{sleep, timeout},
};

struct Watch {
    core: Arc<Core>,
    id: String,
    before: i64,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.task.abort();
        self.core.mark_reader(&self.id, false);
    }
}

fn send(c: &Conn, v: &V) {
    c.with(|q| q.control(frame(v)));
}
async fn write_frames(c: Arc<Conn>, mut w: impl AsyncWrite + Unpin) -> Result<()> {
    loop {
        c.wake.notified().await;
        loop {
            let next = c.outbox().next_frame();
            let Some(bytes) = next else {
                break;
            };
            timeout(Duration::from_secs(15), w.write_all(&bytes)).await??;
        }
    }
}
pub async fn serve<S: AsyncRead + AsyncWrite + Unpin>(
    socket: S,
    core: Arc<Core>,
    token: &str,
) -> Result<()> {
    let (r, mut w) = tokio::io::split(socket);
    let mut input = reader(r);
    let buf = timeout(Duration::from_secs(4), input.next())
        .await?
        .ok_or(io::Error::from(io::ErrorKind::UnexpectedEof))??;
    let hello: V = serde_json::from_slice(&buf[wire::HEADER..])?;
    ensure!(
        hello["method"] == "hello"
            && token.len() >= 32
            && bool::from(text(&hello["token"]).as_bytes().ct_eq(token.as_bytes())),
        "认证失败"
    );
    let mut events = core.tx.subscribe();
    w.write_all(&frame(&core.snapshot())).await?;
    let c = Arc::new(Conn::default());
    let mut watches = HashMap::<u64, Watch>::new();
    let mut remote_watches = HashMap::<u64, crate::machines::Subscription>::new();
    let mut forwarding: Option<Arc<crate::machines::Link>> = None;
    let mut upload: Option<(tokio::fs::File, std::path::PathBuf, u64)> = None;
    let rx = async {
        loop {
            tokio::select! {
                event=events.recv()=>{
                    let event=event?;
                if event["type"]=="snapshot"{
                    for (sub,watch) in &mut remote_watches{
                        if let Some(link)=watch.replacement(&core) && let Ok(next)=link.subscribe(&watch.key,c.clone(),*sub,watch.mode).await{*watch=next;}
                    }
                }
                    if event["type"]=="entry"{
                        for (sub,watch) in &watches{if event["sessionId"]==watch.id{send(&c,&json!({"sub":sub,"data":event["data"]}));}}
                    }else{send(&c,&event);}
                },
                next=input.next()=>{
                    let Some(buf)=next else{break};let buf=buf?;
                    let channel=u32::from_le_bytes(buf[..4].try_into().unwrap());let bytes=&buf[wire::HEADER..];
                    if channel==1{
                        if let Some(link)=&forwarding{ensure!(bytes.len()<=32768);link.binary(bytes).await?;continue;}
                        let (file,_,remaining)=upload.as_mut().ok_or(io::Error::from(io::ErrorKind::InvalidData))?;
                        ensure!(bytes.len()<=32768&&bytes.len()as u64<=*remaining);file.write_all(bytes).await?;*remaining-=bytes.len()as u64;continue;
                    }
                    ensure!(channel==0&&buf[4]==wire::DATA);
                    let v:V=serde_json::from_slice(bytes)?;
                    let id=&v["id"];let sub=v["sub"].as_u64().unwrap_or(0);let method=text(&v["method"]);let data=&v["data"];
                    match method{
                        #[cfg(feature="automation")]
                        "testEntry" => {
                            let key=text(&data["sessionId"]);
                            let entry=data["entry"].clone();
                            if let Some(status)=entry["status"].as_str(){
                                let mut session=core.snapshot()["sessions"].as_array().unwrap().iter().find(|s|s["id"]==key).cloned().ok_or_else(||io::Error::from(io::ErrorKind::NotFound))?;
                                session["status"]=json!(status);
                                core.patch(&serde_json::from_value(session)?);
                            }
                            core.db.upsert(key,vec![entry.clone()]).await?;
                            core.publish(json!({"type":"entry","sessionId":key,"data":{"reset":false,"entries":[entry],"stale":false}}));
                            send(&c,&json!({"id":id,"data":true}));
                        }
                        "watch"=>{
                            let mode=data.get("mode").cloned().map(serde_json::from_value::<tedr_protocol::WatchMode>).transpose()?.unwrap_or_default();
                            let key=text(&data["sessionId"]).to_owned();ensure!(sub!=0&&watches.len()+remote_watches.len()<64);
                            let machine=text(&data["machineId"]);
                            if machine!="local"{
                                if let Ok(link)=core.fleet.link(machine){remote_watches.insert(sub,link.subscribe(&key,c.clone(),sub,mode).await?);}
                                else{send(&c,&json!({"sub":sub,"data":{"reset":false,"stale":true,"entries":[],"reason":"机器离线"}}));}
                                continue;
                            }
                            ensure!(key.starts_with("local:"));
                            core.mark_reader(&key,true);
                            let task=tokio::spawn({let core=core.clone();let id=key.clone();async move{
                                sleep(Duration::from_millis(150)).await;
                                if mode==tedr_protocol::WatchMode::Interactive && core.reading(&id){tokio::spawn(async move{let _=Live::restore(&core,&id).await;});}
                            }});
                            watches.insert(sub,Watch{core:core.clone(),id:key.clone(),before:i64::MAX,task});
                            let stale=Live::preview(&core,&key).await.is_err();
                            let (mut rows,before,more)=core.db.page(&key,i64::MAX).await?;
                            if let Ok(slot)=core.slot(&key)&&let Ok(s)=slot.try_lock(){rows.extend(s.tail());}
                            watches.get_mut(&sub).unwrap().before=before;
                            send(&c,&json!({"sub":sub,"data":{"reset":true,"entries":rows,"hasMore":more,"stale":stale}}));
                        },
                        "history"=>if let Some(remote)=remote_watches.get(&sub){let _=remote.older().await;}else if let Some(w)=watches.get_mut(&sub){let (rows,before,more)=core.db.page(&w.id,w.before).await?;w.before=before;send(&c,&json!({"sub":sub,"data":{"reset":false,"prepend":true,"hasMore":more,"entries":rows,"stale":false}}));},
                        "unwatch"=>{watches.remove(&sub);remote_watches.remove(&sub);},
                        "control"=>{
                            let core=core.clone();let c=c.clone();let id=id.clone();let data=data.clone();
                            tokio::spawn(async move{
                                let reply=core.control(data).await.unwrap_or_else(|e|json!({"ok":false,"error":e.to_string()}));
                                // Publish state changes on the same connection before a control receipt.
                                tokio::task::yield_now().await;
                                send(&c,&json!({"id":id,"data":reply}));
                            });
                        },
                        "drafts"|"preferences"=>{let rows=core.db.rows(method,data).await?;send(&c,&json!({"id":id,"data":rows}));},
                        "begin"=>{
                            let size=data["size"].as_u64().unwrap_or_default();
                            if upload.is_some()||forwarding.is_some()||size>20*1024*1024{send(&c,&json!({"id":id,"data":false}));continue;}
                            let machine=text(&data["machineId"]);
                            if machine!="local"{
                                if let Ok(link)=core.fleet.link(machine){
                                    let mut req=data.clone();req["machineId"]=json!("local");
                                    if link.call("begin",req).await.is_ok_and(|v|v==true){forwarding=Some(link);}
                                }
                                send(&c,&json!({"id":id,"data":forwarding.is_some()}));continue;
                            }
                            let ext=std::path::Path::new(text(&data["name"])).extension().and_then(|s|s.to_str()).filter(|s|s.len()<=10&&s.bytes().all(|b|b.is_ascii_alphanumeric())).unwrap_or("bin");
                            let dir=core.root.join("attachments");tokio::fs::create_dir_all(&dir).await?;
                            let path=dir.join(format!("{}.{}",uuid::Uuid::new_v4(),ext));
                            upload=Some((tokio::fs::File::create_new(&path).await?,path,size));send(&c,&json!({"id":id,"data":true}));
                        },
                        "commit"|"abort"=>{
                            let mut result=V::Null;
                            if let Some(link)=forwarding.take(){result=link.call(method,V::Null).await.unwrap_or(V::Null);}
                            if let Some((mut f,path,left))=upload.take(){
                                if left==0&&method=="commit"{f.flush().await?;result=json!(path)}else{drop(f);let _=tokio::fs::remove_file(path).await;}
                            }
                            send(&c,&json!({"id":id,"data":result}));
                        },
                        "ping"=>send(&c,&json!({"id":id,"data":true})),
                        _=>bail!("未知请求"),
                    }
                }
            }
        }
        Ok::<_, anyhow::Error>(())
    };
    let outcome = tokio::select! {r=rx=>r,w=write_frames(c.clone(),w)=>w,_=c.overflowed.notified()=>Err(anyhow::anyhow!("客户端读取超时"))};
    if let Some(link) = forwarding {
        let _ = link.call("abort", V::Null).await;
    }
    if let Some((file, path, _)) = upload {
        drop(file);
        let _ = tokio::fs::remove_file(path).await;
    }
    outcome
}
