use crate::{Frame, frame};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    env,
    io::{self, BufReader, Read, Write},
    net::{Ipv4Addr, TcpStream},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Serialize)]
#[serde(
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum Action {
    Check,
    Setting {op:String,value:String},
    Project {op:String,cwd:String,name:Option<String>,pinned:Option<bool>,collapsed:Option<bool>},
    Queue {queue_id:String,op:String},
    Answer {ask_id:String,answers:std::collections::BTreeMap<String,Vec<String>>},
    Models { provider:String,model:Option<String>,thinking:Option<String>,cwd:Option<String> },
    Choose { choice:String, value:String },
    Run {
        thinking:Option<String>,
        images: Vec<(PathBuf,String)>,
        argv: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
    Send {
        images: Vec<(PathBuf,String)>,
        text: String,
    },
    Interrupt {
        confirm_unknown: bool,
    },
    Put {
        path: PathBuf,
    },
}

#[derive(Debug, PartialEq)]
pub enum Reply {
    Project(String),
    Directories(Vec<String>),
    Queued,
    Started(String),
    Submitted,
    Unconfirmed,
    Interrupted,
    Uploaded(String),
    Failed(String),
}

fn decode(v: &Value) -> Reply {
    if v["ok"] == false {
        return match v["error"].as_str() {
            Some("unconfirmed") | None => Reply::Unconfirmed,
            Some(code) => Reply::Failed(code.to_owned()),
        };
    }
    if v["ok"] != true {
        return Reply::Unconfirmed;
    }
    match v["type"].as_str() {
        Some("project")=>Reply::Project(v["path"].as_str().unwrap_or_default().to_owned()),
        Some("directories")=>Reply::Directories(serde_json::from_value(v["paths"].clone()).unwrap_or_default()),
        Some("choose"|"answer"|"queue"|"check"|"setting") => Reply::Submitted,
        Some("models") => Reply::Submitted,
        Some("run") => v["sessionId"]
            .as_str()
            .map(|s| Reply::Started(s.to_owned()))
            .unwrap_or(Reply::Unconfirmed),
        Some("send") if v["delivery"] == "queued" => Reply::Queued,
        Some("send") if v["delivery"] == "submitted" => Reply::Submitted,
        Some("interrupt") => Reply::Interrupted,
        Some("put") => v["path"]
            .as_str()
            .map(|s| Reply::Uploaded(s.to_owned()))
            .unwrap_or(Reply::Unconfirmed),
        _ => Reply::Unconfirmed,
    }
}

fn open() -> io::Result<BufReader<TcpStream>> {
    let token = env::var("TEDR_TOKEN").map_err(|_| io::ErrorKind::PermissionDenied)?;
    let port = env::var("TEDR_PORT")
        .unwrap_or_else(|_| "42871".into())
        .parse::<u16>()
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    socket.set_write_timeout(Some(Duration::from_secs(5)))?;
    let hello = json!({"type":"hello","version":2,"token":token,"channel":"control"});
    writeln!(socket, "{hello}")?;
    let mut reader = BufReader::new(socket);
    if !matches!(frame(&mut reader), Some(Frame::Ready { version: 2 })) {
        return Err(io::ErrorKind::NotConnected.into());
    }
    reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(95)))?;
    Ok(reader)
}

fn execute(machine: String, session: Option<String>, action: Action) -> Reply {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let Ok(mut data) = serde_json::to_value(action) else {
        return Reply::Failed("invalid_request".into());
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    data["requestId"] = format!(
        "{}-{now}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
    .into();
    data["machineId"] = machine.into();
    if let Some(id) = session {
        data["sessionId"] = id.into();
    }
    let Ok(mut reader) = open() else {
        return Reply::Failed("unavailable".into());
    };
    if writeln!(reader.get_mut(), "{data}").is_err() {
        return Reply::Unconfirmed;
    }
    match serde_json::from_reader::<_, Value>(reader.take(64 * 1024)) {
        Ok(reply) => decode(&reply),
        Err(_) => Reply::Unconfirmed,
    }
}

pub fn submit(machine: &str, session: Option<&str>, action: Action) -> Receiver<Reply> {
    let (tx, rx) = mpsc::sync_channel(1);
    let machine = machine.to_owned();
    let session = session.map(str::to_owned);
    thread::spawn(move || {
        let _ = tx.send(execute(machine, session, action));
    });
    rx
}

#[test]
fn uncertain_delivery_is_not_a_failure_or_an_ack() {
    assert_eq!(
        decode(&json!({"ok":true,"type":"send","delivery":"submitted"})),
        Reply::Submitted
    );
    assert_eq!(
        decode(&json!({"ok":false,"error":"unconfirmed"})),
        Reply::Unconfirmed
    );
    assert_eq!(
        decode(&json!({"ok":true,"type":"send"})),
        Reply::Unconfirmed
    );
}
