pub mod control;
pub fn new_machine_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
mod types;
pub use types::*;
pub mod drafts;
pub mod inline_image;
pub mod timeline;
#[path = "../vendor/herdr/wire.rs"]
pub mod wire;
use crate::timeline::Batch;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Snapshot {
    #[serde(default)]
    pub catalogs: Vec<Catalog>,
    #[serde(default)]
    pub projects: Vec<drafts::Project>,
    pub machines: Vec<Machine>,
    pub sessions: Vec<Session>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Catalog {
    pub machine: String,
    pub agent: String,
    pub models: Vec<Model>,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub stale: bool,
    pub refreshing: bool,
    pub failed: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub reasoning: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Machine {
    #[serde(default)]
    pub providers: Vec<String>,
    #[serde(default)]
    pub detail: Option<MachineDetail>,
    pub id: String,
    pub name: String,
    pub online: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Question {
    pub id: String,
    pub question: String,
    pub options: Vec<String>,
    pub multi_select: bool,
    pub allow_other: bool,
    pub prefill: Option<String>,
    pub multiline: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Questionnaire {
    pub id: String,
    pub questions: Vec<Question>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Settings {
    #[serde(default)]
    pub confirmed: bool,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub permission: Option<String>,
    #[serde(default)]
    pub reasoning: Vec<String>,
    pub usage: Option<Usage>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Usage {
    pub used: f64,
    pub limit: f64,
}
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalTurn {
    #[serde(rename = "externalTurnId")]
    pub id: String,
    #[serde(rename = "externalTurn")]
    pub status: timeline::TurnStatus,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    /// Native execution is independent of tedr's writer and must not block history imports.
    #[serde(flatten)]
    pub external_turn: Option<ExternalTurn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation: Option<SessionRelation>,
    #[serde(default)]
    pub write_state: WriteState,
    #[serde(default)]
    pub write_reason: String,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub updated_at: i64,
    pub questionnaire: Option<Questionnaire>,
    pub approval: Option<Approval>,
    #[serde(default)]
    pub actions: Vec<(String, String)>,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRelation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub parent: Option<String>,
    pub side_chat: bool,
}

impl Session {
    pub fn task_label(&self) -> Option<&str> {
        let relation = self.relation.as_ref()?;
        [relation.label.as_deref(), Some(self.title.as_str())]
            .into_iter()
            .flatten()
            .filter_map(|value| value.lines().next())
            .map(str::trim)
            .find(|s| {
                !s.is_empty()
                    && *s != self.id
                    && self.id.rsplit(':').next() != Some(*s)
                    && uuid::Uuid::parse_str(s).is_err()
            })
    }
}

pub enum Update {
    Delivery(Delivery),
    Restart,
    Snapshot(Snapshot),
    Disconnected,
    Incompatible,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    pub machine_id: String,
    pub session_id: String,
    pub request_id: String,
    pub delivery: DeliveryState,
    pub preview: String,
    pub restore: Option<String>,
    pub error: Option<String>,
}

pub fn demo() -> Snapshot {
    serde_json::from_str(include_str!("../demo.json")).unwrap_or_default()
}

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
    sync::{mpsc as queue, oneshot},
};
use tokio_util::codec::{FramedRead, LengthDelimitedCodec};

enum Command {
    Call(u64, Value, oneshot::Sender<Value>),
    Watch(u64, Value, tokio::sync::mpsc::UnboundedSender<Batch>),
    Frame(Value),
    UploadFrame(Vec<u8>, oneshot::Sender<()>),
    Stop(u64),
}
static WORKER: OnceLock<tokio::runtime::Handle> = OnceLock::new();
// Even epochs are offline. Control work cannot cross a reconnect.
static EPOCH: AtomicU64 = AtomicU64::new(0);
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
    tokio::time::timeout(Duration::from_secs(30), rx)
        .await
        .map_err(|_| io::ErrorKind::TimedOut)?
        .map_err(|_| io::ErrorKind::BrokenPipe.into())
}
pub fn frame(v: &Value) -> Vec<u8> {
    wire::encode(0, wire::DATA, &serde_json::to_vec(v).unwrap())
}
pub const UPLOAD_CHUNK: usize = 32 * 1024;
/// Tokio buffers partial reads; Herdr owns the complete header layout.
pub fn data_frame(buf: &[u8]) -> io::Result<(u32, &[u8])> {
    let invalid = io::ErrorKind::InvalidData;
    let (header, payload) = buf.split_first_chunk::<{ wire::HEADER }>().ok_or(invalid)?;
    let (channel, kind, len) = wire::decode_header(header).map_err(|_| invalid)?;
    if kind != wire::DATA || len != payload.len() {
        return Err(invalid.into());
    }
    Ok((channel, payload))
}
pub fn reader<R: AsyncRead>(r: R) -> FramedRead<R, LengthDelimitedCodec> {
    LengthDelimitedCodec::builder()
        .little_endian()
        .length_field_offset(5)
        .length_field_length(4)
        .length_adjustment(wire::HEADER as isize)
        .num_skip(0)
        .max_frame_length(wire::MAX_PAYLOAD)
        .new_read(r)
}
#[tokio::test]
async fn coalesced_frames_keep_header_and_payload() {
    let a = frame(&json!({"k":"中文"}));
    let b = frame(&json!([42]));
    let data = [a.clone(), b.clone()].concat();
    let mut frames = reader(data.as_slice());
    for expected in [a, b] {
        assert_eq!(frames.next().await.unwrap().unwrap().as_ref(), expected);
    }
    assert!(frames.next().await.is_none());
}
async fn session<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    socket: S,
    token: String,
    rx: &mut queue::Receiver<Command>,
    events: queue::Sender<Update>,
) -> io::Result<()> {
    let (r, mut sink) = tokio::io::split(socket);
    let mut input = reader(r);
    sink.write_all(&frame(&json!({"method":"hello","token":token})))
        .await?;
    let mut calls: HashMap<u64, oneshot::Sender<Value>> = HashMap::new();
    let mut streams = HashMap::new();
    let mut snapshot = Snapshot::default();
    let mut cleanup = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = cleanup.tick(), if !calls.is_empty() => {
                calls.retain(|_, tx| !tx.is_closed());
            }
            next = input.next() => {
                let Some(msg) = next else { return Ok(()) };
                let buf = msg?;
                let (channel, payload) = data_frame(&buf)?;
                if channel != 0 {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let mut v: Value = serde_json::from_slice(payload)?;
                if let Some(n) = v["id"].as_u64() {
                    if let Some(tx) = calls.remove(&n) {
                        let tx: oneshot::Sender<Value> = tx;
                        let _ = tx.send(v["data"].take());
                    }
                } else if let Some(n) = v["sub"].as_u64() {
                    if let Some(tx) = streams.get(&n) {
                        let tx: &tokio::sync::mpsc::UnboundedSender<Batch> = tx;
                        let _ = tx.send(serde_json::from_value(v["data"].take())?);
                    }
                } else {
                    let update = match serde_json::from_value::<Event>(v)? {
                        Event::Snapshot(initial) => {
                            snapshot = initial;
                            Update::Snapshot(snapshot.clone())
                        }
                        Event::Patch {
                            sessions,
                            catalogs,
                            projects,
                            machines,
                        } => {
                            for row in sessions {
                                if let Some(s) = snapshot
                                    .sessions
                                    .iter_mut()
                                    .find(|s| s.machine_id == row.machine_id && s.id == row.id)
                                {
                                    *s = row;
                                } else {
                                    snapshot.sessions.push(row);
                                }
                            }
                            if let Some(models) = catalogs {
                                snapshot.catalogs = models;
                            }
                            if let Some(values) = projects {
                                snapshot.projects = values;
                            }
                            if let Some(values) = machines {
                                snapshot.machines = values;
                            }
                            Update::Snapshot(snapshot.clone())
                        }
                        Event::Delivery(delivery) => Update::Delivery(delivery),
                        Event::Unknown => continue,
                    };
                    if events.send(update).await.is_err() {
                        return Ok(());
                    }
                }
            }
            next = rx.recv() => {
                let Some(cmd) = next else { return Ok(()) };
                let v = match cmd {
                    Command::UploadFrame(frame, ack) => {
                        sink.write_all(&frame).await?;
                        let _ = ack.send(());
                        continue;
                    }
                    Command::Call(n, v, tx) => {
                        if tx.is_closed() {
                            continue;
                        }
                        calls.insert(n, tx);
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
        }
    }
}
pub mod endpoint;
#[cfg(test)]
mod reconnect;
pub fn connect() -> queue::Receiver<Update> {
    let (tx, events) = queue::channel(32);
    let (bus, mut rx) = queue::channel(256);
    assert!(BUS.set(bus).is_ok());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    WORKER
        .set(rt.handle().clone())
        .expect("only one desktop client");
    thread::spawn(move || {
        rt.block_on(async move {
            loop {
                let result = endpoint::open().await;
                if let Ok((sock, token)) = result {
                    EPOCH.fetch_add(1, Ordering::Release);
                    let _ = session(sock, token, &mut rx, tx.clone()).await;
                    EPOCH.fetch_add(1, Ordering::Release);
                }
                if tx.send(Update::Disconnected).await.is_err() {
                    break;
                }
                while rx.try_recv().is_ok() {}
                tokio::time::sleep(Duration::from_millis(600)).await;
            }
        });
    });
    events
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
