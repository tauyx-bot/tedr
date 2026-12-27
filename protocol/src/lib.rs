pub mod control;
pub mod drafts;
pub mod timeline;
use serde::Deserialize;
use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpStream},
    sync::mpsc::{Receiver, SyncSender, sync_channel},
    thread,
    time::Duration,
};

#[derive(Clone, Debug, Deserialize, Default)]
pub struct Snapshot {
    #[serde(default)] pub catalogs:Vec<Catalog>,
    #[serde(default)]
    pub projects:Vec<drafts::Project>,
    pub machines: Vec<Machine>,
    pub sessions: Vec<Session>,
}

#[derive(Clone,Debug,Deserialize,Default)]
#[serde(default)]
pub struct Catalog {
    pub machine:String,pub agent:String,pub models:Vec<Model>,pub model:Option<String>,pub thinking:Option<String>,
    pub stale:bool,pub refreshing:bool,pub failed:bool,
}
#[derive(Clone,Debug,Deserialize)]
pub struct Model {pub id:String,pub name:String,#[serde(default)]pub reasoning:Vec<String>}

#[derive(Clone, Debug, Deserialize)]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub online: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default,rename_all="camelCase")]
pub struct Question {
    pub id:String, pub question:String, pub options:Vec<String>, pub multi_select:bool,
    pub allow_other:bool,pub prefill:Option<String>,pub multiline:bool,
}
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Questionnaire {pub id:String,pub questions:Vec<Question>}

#[derive(Clone,Debug,Deserialize,Default)]
pub struct Settings {
    #[serde(default)] pub confirmed:bool,
    pub model:Option<String>,pub thinking:Option<String>,pub permission:Option<String>,
    #[serde(default)] pub reasoning:Vec<String>,pub usage:Option<Usage>,
}
#[derive(Clone,Debug,Deserialize)]
pub struct Usage {pub used:f64,pub limit:f64}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    #[serde(default)]pub write_state:String,
    #[serde(default)]pub write_reason:String,
    #[serde(default)]pub settings:Settings,
    #[serde(default)]
    pub updated_at:i64,
    pub questionnaire:Option<Questionnaire>,
    #[serde(default)]
    pub actions: Vec<(String,String)>,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub time: String,
    pub id: String,
    pub machine_id: String,
    pub title: String,
    pub status: String,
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

#[derive(Clone,Debug,Deserialize)]
#[serde(rename_all="camelCase")]
pub struct Delivery {
    pub machine_id:String,
    pub session_id:String,
    pub request_id:String,
    pub delivery:String,
    pub preview:String,
    pub restore:Option<String>,
    pub error:Option<String>,
}

pub fn demo() -> Snapshot {
    serde_json::from_str(include_str!("../demo.json")).unwrap_or_default()
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Frame {
    Delivery(Delivery),
    Restart,
    Ready { version: u32 },
    Incompatible,
    Snapshot(Snapshot),
}

fn frame(reader: &mut impl BufRead) -> Option<Frame> {
    let mut bytes = Vec::new();
    reader
        .take(8 * 1024 * 1024)
        .read_until(b'\n', &mut bytes)
        .ok()?;
    if bytes.last() != Some(&b'\n') {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

pub fn read_session(tx: &SyncSender<Update>, port: u16, token: &str) -> Option<()> {
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).ok()?;
    socket.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let hello = serde_json::json!({"type":"hello", "version":2, "token":token});
    writeln!(socket, "{hello}").ok()?;
    let mut reader = BufReader::new(socket);
    match frame(&mut reader)? {
        Frame::Ready { version: 2 } => (),
        Frame::Ready { .. } | Frame::Incompatible => {
            let _ = tx.send(Update::Incompatible);
            return Some(());
        }
        Frame::Restart | Frame::Snapshot(_) | Frame::Delivery(_) => return None,
    }
    reader.get_ref().set_read_timeout(None).ok()?;
    loop {
        let snapshot = match frame(&mut reader)? {
            Frame::Delivery(event)=>{
                if tx.send(Update::Delivery(event)).is_err(){return Some(());}
                continue;
            }
            Frame::Snapshot(snapshot) => snapshot,
            Frame::Restart => {
                let _ = tx.send(Update::Restart);
                return Some(());
            }
            _ => return None,
        };
        if tx.send(Update::Snapshot(snapshot)).is_err() {
            return Some(());
        }
    }
}

pub fn connect() -> Receiver<Update> {
    let (tx, rx) = sync_channel(4);
    thread::spawn(move || {
        let port = env::var("TEDR_PORT").unwrap_or_else(|_| "42871".into());
        let token = env::var("TEDR_TOKEN").unwrap_or_default();
        let Ok(port) = port.parse::<u16>() else {
            let _ = tx.send(Update::Disconnected);
            return;
        };
        if token.trim().is_empty() {
            let _ = tx.send(Update::Disconnected);
            return;
        }
        while read_session(&tx, port, &token).is_none() {
            if tx.send(Update::Disconnected).is_err() {
                break;
            }
            thread::sleep(Duration::from_secs(2));
        }
    });
    rx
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
