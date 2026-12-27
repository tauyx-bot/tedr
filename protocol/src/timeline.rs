use crate::{Frame, frame};
use serde::Deserialize;
use std::{
    env,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, Shutdown, TcpStream},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::Duration,
};

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub status: Option<String>,
    pub time: Option<String>,
    pub id: String,
    pub kind: String,
    pub text: String,
    pub call_id: Option<String>,
    pub name: Option<String>,
    pub image: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Batch {
    #[serde(rename="ownTurn")]
    pub own_turn:Option<String>,
    #[serde(default)]
    pub prepend: bool,
    #[serde(rename = "hasMore")]
    pub has_more: Option<bool>,
    pub reset: bool,
    pub stale: bool,
    pub entries: Vec<Entry>,
    pub reason: Option<String>,
}

pub struct Timeline {
    history: SyncSender<()>,
    updates: Receiver<Batch>,
    cancellation: Receiver<TcpStream>,
}

fn listen(
    machine: String,
    session: String,
    cancel: SyncSender<TcpStream>,
    history: Receiver<()>,
    tx: &SyncSender<Batch>,
) -> io::Result<()> {
    let token = env::var("TEDR_TOKEN").map_err(|_| io::ErrorKind::PermissionDenied)?;
    let port = env::var("TEDR_PORT")
        .unwrap_or_else(|_| "42871".into())
        .parse::<u16>()
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    socket.set_read_timeout(Some(Duration::from_secs(10)))?;
    if cancel.send(socket.try_clone()?).is_err() {
        return Ok(());
    }
    let hello = serde_json::json!({"type":"hello","version":2,"token":token,"channel":"timeline","machineId":machine,"sessionId":session});
    writeln!(socket, "{hello}")?;
    let mut reader = BufReader::new(socket);
    if !matches!(frame(&mut reader), Some(Frame::Ready { version: 2 })) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    reader.get_ref().set_read_timeout(None)?;
    let mut publisher = reader.get_ref().try_clone()?;
    publisher.set_write_timeout(Some(Duration::from_secs(3)))?;
    thread::spawn(move || {
        while history.recv().is_ok() {
            if publisher.write_all(b"{\"type\":\"history\"}\n").is_err() {
                break;
            }
        }
    });
    let mut line = Vec::new();
    loop {
        line.clear();
        (&mut reader)
            .take(16 * 1024 * 1024)
            .read_until(b'\n', &mut line)?;
        if line.last() != Some(&b'\n') {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "lowercase")]
        enum Message {
            Timeline(Batch),
            End,
        }
        let Message::Timeline(batch) = serde_json::from_slice(&line)? else {
            return Ok(());
        };
        if tx.send(batch).is_err() {
            return Ok(());
        }
    }
}

impl Timeline {
    pub fn open(machine: &str, session: &str) -> Self {
        let (tx, updates) = mpsc::sync_channel(4);
        let (cancel, cancellation) = mpsc::sync_channel(1);
        let (history, requests) = mpsc::sync_channel(1);
        let machine = machine.to_owned();
        let session = session.to_owned();
        thread::spawn(move || {
            if listen(machine, session, cancel, requests, &tx).is_err() {
                let _ = tx.send(Batch {
                    own_turn:None,
                    prepend: false,
                    has_more: None,
                    reset: false,
                    stale: true,
                    entries: vec![],
                    reason: Some("记录连接已断开".into()),
                });
            }
        });
        Self {
            history,
            updates,
            cancellation,
        }
    }
    pub fn poll(&self) -> Option<Batch> {
        self.updates.try_recv().ok()
    }
    pub fn history(&self) -> bool {
        self.history.try_send(()).is_ok()
    }
}

impl Drop for Timeline {
    fn drop(&mut self) {
        if let Ok(socket) = self.cancellation.try_recv() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}
