use crate::{
    providers::text,
    runtime::Core,
    sessions::follow,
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
    sync::{broadcast::error::RecvError, mpsc},
    time::timeout,
};

struct Watch {
    core: Arc<Core>,
    id: String,
    before: i64,
    /// The first page went out; before that there is nothing an update could continue.
    ready: bool,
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
/// Sends the newest page, which replaces whatever the viewer has.
async fn page(
    c: &Conn,
    core: &Core,
    sub: u64,
    watch: &mut Watch,
    issue: Option<tedr_protocol::timeline::HistoryIssue>,
) -> Result<()> {
    // The reply in progress is read first: once finished it moves into the stored page.
    let live = core
        .slot(&watch.id)
        .map(|s| s.writing())
        .unwrap_or_default();
    let (mut rows, before, more) = core.db.page(&watch.id, i64::MAX).await?;
    for row in live {
        match rows.iter_mut().rev().find(|r| r["id"] == row["id"]) {
            Some(old) => *old = row,
            None => rows.push(row),
        }
    }
    watch.before = before;
    watch.ready = true;
    send(
        c,
        &json!({"sub":sub,"data":{"reset":true,"entries":rows,"hasMore":more,"stale":issue.is_some(),"reason":issue}}),
    );
    Ok(())
}
mod upload;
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
    let inject_only = cfg!(feature = "automation") && hello["testInject"] == true;
    w.write_all(&frame(&core.snapshot())).await?;
    let c = Arc::new(Conn::default());
    let mut watches = HashMap::<u64, Watch>::new();
    let (first, mut firsts) = mpsc::channel::<crate::sessions::HistoryUpdate>(64);
    core.look.notify_one();
    let mut remote_watches = HashMap::<u64, crate::machines::Subscription>::new();
    let (uploads, queue) = mpsc::channel(64);
    let worker = tokio::spawn(upload::serve(core.clone(), c.clone(), queue));
    let rx = async {
        loop {
            tokio::select! {
                event=events.recv(), if !inject_only=>{
                    let event=match event{
                        Ok(event)=>event,
                        Err(RecvError::Closed)=>break,
                        Err(RecvError::Lagged(_))=>{
                            // Updates were lost, so send the current state instead.
                            send(&c,&core.snapshot());
                            for (sub,watch) in watches.iter_mut().filter(|(_,w)|w.ready){page(&c,&core,*sub,watch,None).await?;}
                            continue;
                        }
                    };
                if event["type"]=="snapshot"{
                    for (sub,watch) in &mut remote_watches{
                        if let Some(link)=watch.replacement(&core) && let Ok(next)=link.subscribe(&watch.key,c.clone(),*sub,watch.mode){*watch=next;}
                    }
                }
                    if event["type"]=="entry"{
                        for (sub,watch) in &watches{if watch.ready&&event["sessionId"]==watch.id{send(&c,&json!({"sub":sub,"data":event["data"]}));}}
                    }else if event["type"]=="reload"{
                        for (sub,watch) in &mut watches{if watch.ready&&event["sessionId"]==watch.id{page(&c,&core,*sub,watch,None).await?;}}
                    }else{send(&c,&event);}
                },
                Some((sub,stale,preview))=firsts.recv()=>{
                    if let Some(watch)=watches.get_mut(&sub){
                        if let Some(rows)=preview {
                            send(&c,&json!({"sub":sub,"data":{"reset":true,"entries":rows,"hasMore":false,"stale":false}}));
                        } else if watch.ready {
                            send(&c,&json!({"sub":sub,"data":{"reset":false,"stale":stale.is_some(),"entries":[],"reason":stale}}));
                        } else {
                            page(&c,&core,sub,watch,stale).await?;
                        }
                    }
                },
                next=input.next()=>{
                    let Some(buf)=next else{break};let buf=buf?;
                    let channel=u32::from_le_bytes(buf[..4].try_into().unwrap());let bytes=&buf[wire::HEADER..];
                    if channel==1{
                        ensure!(bytes.len()<=32768);
                        uploads.send(upload::Part::Bytes(bytes.to_vec())).await?;
                        continue;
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
                                let watch=core.fleet.link(machine).and_then(|link|link.subscribe(&key,c.clone(),sub,mode));
                                if let Ok(watch)=watch{remote_watches.insert(sub,watch);}
                                else{send(&c,&json!({"sub":sub,"data":{"reset":false,"stale":true,"entries":[],"reason":"offline"}}));}
                                continue;
                            }
                            ensure!(key.starts_with("local:"));
                            if core.slot(&key).is_err() {
                                send(&c,&json!({"sub":sub,"data":{"reset":true,"stale":true,"entries":[],"reason":"unknown_session"}}));
                                continue;
                            }
                            core.mark_reader(&key,true);
                            let task=tokio::spawn(follow(core.clone(),key.clone(),mode,sub,first.clone()));
                            watches.insert(sub,Watch{core:core.clone(),id:key,before:i64::MAX,ready:false,task});
                        },
                        "history"=>if let Some(remote)=remote_watches.get(&sub){
                            if remote.older().is_err(){send(&c,&json!({"sub":sub,"data":{"reset":false,"stale":true,"entries":[],"reason":"history_refresh_failed"}}));}
                        }else if let Some(w)=watches.get_mut(&sub).filter(|w|w.ready){
                            let (rows,before,more)=core.db.page(&w.id,w.before).await?;
                            w.before=before;
                            send(&c,&json!({"sub":sub,"data":{"reset":false,"prepend":true,"hasMore":more,"entries":rows,"stale":false}}));
                        },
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
                        "begin"|"commit"|"abort"=>uploads.send(upload::Part::Command(v)).await?,
                        "ping"=>send(&c,&json!({"id":id,"data":true})),
                        _=>bail!("未知请求"),
                    }
                }
            }
        }
        Ok::<_, anyhow::Error>(())
    };
    tokio::select! {r=rx=>r,w=write_frames(c.clone(),w)=>w,r=worker=>r?,_=c.overflowed.notified()=>Err(anyhow::anyhow!("客户端读取超时"))}
}
