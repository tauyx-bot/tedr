pub mod control;
mod types;
pub use types::*;
#[path="../vendor/herdr/wire.rs"]
pub mod wire;
pub mod timeline;
pub mod drafts;
use serde::{Serialize,Deserialize};
use crate::timeline::Batch;
#[derive(Clone, Debug, Serialize,Deserialize, Default)]
pub struct Snapshot {
    #[serde(default)] pub catalogs:Vec<Catalog>,
    #[serde(default)]
    pub projects:Vec<drafts::Project>,
    pub machines: Vec<Machine>,
    pub sessions: Vec<Session>,
}

#[derive(Clone,Debug,Serialize,Deserialize,Default)]
#[serde(default)]
pub struct Catalog {
    pub machine:String,pub agent:String,pub models:Vec<Model>,pub model:Option<String>,pub thinking:Option<String>,
    pub stale:bool,pub refreshing:bool,pub failed:bool,
}
#[derive(Clone,Debug,Serialize,Deserialize)]
pub struct Model {pub id:String,pub name:String,#[serde(default)]pub reasoning:Vec<String>}

#[derive(Clone, Debug, Serialize,Deserialize)]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub online: bool,
}

#[derive(Clone, Debug, Default, Serialize,Deserialize, PartialEq)]
#[serde(default,rename_all="camelCase")]
pub struct Question {
    pub id:String, pub question:String, pub options:Vec<String>, pub multi_select:bool,
    pub allow_other:bool,pub prefill:Option<String>,pub multiline:bool,
}
#[derive(Clone, Debug, Serialize,Deserialize, PartialEq)]
pub struct Questionnaire {pub id:String,pub questions:Vec<Question>}

#[derive(Clone,Debug,Serialize,Deserialize,Default)]
pub struct Settings {
    #[serde(default)] pub confirmed:bool,
    pub model:Option<String>,pub thinking:Option<String>,pub permission:Option<String>,
    #[serde(default)] pub reasoning:Vec<String>,pub usage:Option<Usage>,
}
#[derive(Clone,Debug,Serialize,Deserialize)]
pub struct Usage {pub used:f64,pub limit:f64}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Approval {
    pub id: String,
    pub kind: String,
    pub command: String,
    pub cwd: String,
    pub reason: String,
    pub changes: Vec<ApprovalChange>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApprovalChange {
    pub path: String,
    pub diff: String,
}
#[derive(Clone, Debug, Serialize,Deserialize,Default)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    #[serde(default)]pub write_state:WriteState,
    #[serde(default)]pub write_reason:String,
    #[serde(default)]pub settings:Settings,
    #[serde(default)]
    pub updated_at:i64,
    pub questionnaire:Option<Questionnaire>,
    pub approval:Option<Approval>,
    #[serde(default)]
    pub actions: Vec<(String,String)>,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub time: String,
    pub id: String,
    pub machine_id: String,
    pub title: String,
    pub status: SessionStatus,
    pub cwd: String,
    pub capabilities: Vec<String>,
}

pub enum Update {
    Delivery(Delivery),
    Restart,
    Snapshot(Snapshot),
    Disconnected,
    Incompatible,
}

#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(rename_all="camelCase")]
pub struct Delivery {
    pub machine_id:String,
    pub session_id:String,
    pub request_id:String,
    pub delivery:DeliveryState,
    pub preview:String,
    pub restore:Option<String>,
    pub error:Option<String>,
}

pub fn demo() -> Snapshot {
    serde_json::from_str(include_str!("../demo.json")).unwrap_or_default()
}

use bytes::Bytes;
use futures::StreamExt;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt},
    sync::{mpsc as queue,oneshot},
};
use tokio_util::codec::{LengthDelimitedCodec,FramedRead};

enum Command {
    Call(u64, Value, oneshot::Sender<Value>),
    Watch(u64, Value, mpsc::Sender<Batch>),
    Frame(Value),
    Binary(Bytes, oneshot::Sender<()>),
    Stop(u64),
}
static WORKER: OnceLock<tokio::runtime::Handle> = OnceLock::new();
static BUS: OnceLock<queue::Sender<Command>> = OnceLock::new();
fn id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
fn send(c: Command) -> bool {
    BUS.get().is_some_and(|tx| tx.try_send(c).is_ok())
}
async fn call(method: &str, data: Value) -> io::Result<Value> {
    let (tx, rx) = oneshot::channel();
    let n = id();
    if !send(Command::Call(
        n,
        json!({"id":n,"method":method,"data":data}),
        tx,
    )) {
        return Err(io::ErrorKind::NotConnected.into());
    }
    tokio::time::timeout(Duration::from_secs(30),rx).await
        .map_err(|_| io::ErrorKind::TimedOut)?.map_err(|_|io::ErrorKind::BrokenPipe.into())
}
pub fn frame(v:&Value)->Vec<u8>{wire::encode(0,wire::DATA,&serde_json::to_vec(v).unwrap())}
pub fn reader<R:AsyncRead>(r:R)->FramedRead<R,LengthDelimitedCodec>{
    LengthDelimitedCodec::builder().little_endian().length_field_offset(5).length_field_length(4).length_adjustment(wire::HEADER as isize).num_skip(0).max_frame_length(wire::MAX_PAYLOAD).new_read(r)
}
#[tokio::test]async fn coalesced_frames_keep_header_and_payload(){
    let a=frame(&json!({"k":"中文"}));let b=frame(&json!([42]));let data=[a.clone(),b.clone()].concat();
    let mut frames=reader(data.as_slice());
    for expected in [a,b]{assert_eq!(frames.next().await.unwrap().unwrap().as_ref(),expected);}
    assert!(frames.next().await.is_none());
}
async fn session<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    socket: S,
    token: String,
    rx: &mut queue::Receiver<Command>,
    events: queue::Sender<Update>,
) -> io::Result<()> {
    let (r,mut sink)=tokio::io::split(socket);let mut input=reader(r);
    sink.write_all(&frame(&json!({"method":"hello","token":token}))).await?;
    let mut calls:HashMap<u64,oneshot::Sender<Value>> = HashMap::new();
    let mut streams = HashMap::new();
    let mut snapshot=Snapshot::default();
    loop {
        use futures::future::{Either, select};
        let next = Box::pin(rx.recv());
        let message=tokio::select!{v=select(input.next(),next)=>v, _=tokio::time::sleep(Duration::from_secs(1)), if !calls.is_empty()=>{calls.retain(|_,tx|!tx.is_closed());continue;}};match message {
            Either::Left((Some(msg), _)) => {
                let buf = msg?;
                if buf.first() != Some(&0) {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let mut v: Value = serde_json::from_slice(&buf[wire::HEADER..])?;
                if let Some(n) = v["id"].as_u64() {
                    if let Some(tx) = calls.remove(&n) {
                        let tx: oneshot::Sender<Value> = tx;
                        let _ = tx.send(v["data"].take());
                    }
                } else if let Some(n) = v["sub"].as_u64() {
                    if let Some(tx) = streams.get(&n) {
                        let tx: &mpsc::Sender<Batch> = tx;
                        let _ = tx.send(serde_json::from_value(v["data"].take())?);
                    }
                } else {
                    let update = match v["type"].as_str() {
                        Some("snapshot") => {snapshot=serde_json::from_value(v)?;Update::Snapshot(snapshot.clone())},
                        Some("patch")=>{
                            let rows:Vec<Session>=serde_json::from_value(v["sessions"].take())?;
                            for row in rows{
                                if let Some(s)=snapshot.sessions.iter_mut().find(|s|s.machine_id==row.machine_id&&s.id==row.id){*s=row}else{snapshot.sessions.push(row)}
                            }
                            if let Some(c)=v.get_mut("catalogs"){snapshot.catalogs=serde_json::from_value(c.take())?;}
                            if let Some(p)=v.get_mut("projects"){snapshot.projects=serde_json::from_value(p.take())?;}
                            if let Some(m)=v.get_mut("machines"){snapshot.machines=serde_json::from_value(m.take())?;}
                            Update::Snapshot(snapshot.clone())
                        },
                        Some("delivery") => Update::Delivery(serde_json::from_value(v)?),
                        _ => continue,
                    };
                    if events.send(update).await.is_err() {
                        return Ok(());
                    }
                }
            }
            Either::Right((Some(cmd), _)) => {
                let v = match cmd {
                    Command::Binary(data, ack) => {
                        sink.write_all(&wire::encode(1,wire::DATA,&data[1..])).await?;
                        let _ = ack.send(());
                        continue;
                    }
                    Command::Call(n, v, tx) => {
                        if tx.is_closed(){continue;} calls.insert(n, tx);
                        v
                    }
                    Command::Watch(n, v, tx) => {
                        streams.insert(n, tx);
                        v
                    }
                    Command::Stop(n) => {
                        streams.remove(&n);
                        json!({"method":"unwatch","sub":n})
                    }
                    Command::Frame(v) => v,
                };
                sink.write_all(&frame(&v)).await?;
            }
            _ => return Ok(()),
        }
    }
}
pub mod endpoint;
pub fn connect()->queue::Receiver<Update>{
    let (tx,events)=queue::channel(32);
    let (bus,mut rx)=queue::channel(256);assert!(BUS.set(bus).is_ok());
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    WORKER.set(rt.handle().clone()).expect("only one desktop client");
    thread::spawn(move||{
        rt.block_on(async move{
            loop{
                let result=endpoint::open().await;
                if let Ok((sock,token))=result {let _=session(sock,token,&mut rx,tx.clone()).await;}
                if tx.send(Update::Disconnected).await.is_err(){break;}
                while rx.try_recv().is_ok(){}
                tokio::time::sleep(Duration::from_millis(600)).await;
            }
        });
    });events
}
#[test]
fn demo_keeps_machine_scoped_ids() {
    let snapshot = demo();
    assert_eq!(snapshot.machines.len(), 3);
    assert_eq!(snapshot.sessions[0].id, snapshot.sessions[1].id);
    assert_ne!(
        snapshot.sessions[0].machine_id,
        snapshot.sessions[1].machine_id
    );
}
