use super::*;
use std::path::PathBuf;
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub machine_id: MachineId,
    pub session_id: Option<SessionId>,
    pub request_id: Option<RequestId>,
    #[serde(flatten)]
    pub action: Action,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum Action {
    Outline {
        query: String,
        after: i64,
    },
    Warm {
        provider: String,
        cwd: String,
    },
    Locate {
        anchor: String,
        direction: i8,
    },
    Manage {
        operation: Management,
    },
    Check,
    Setting {
        op: String,
        value: String,
    },
    Project {
        op: String,
        cwd: String,
        name: Option<String>,
        pinned: Option<bool>,
        collapsed: Option<bool>,
    },
    Queue {
        queue_id: String,
        op: String,
    },
    Answer {
        ask_id: String,
        answers: std::collections::BTreeMap<String, Vec<String>>,
    },
    Models {
        provider: String,
        model: Option<String>,
        thinking: Option<String>,
        cwd: Option<String>,
    },
    Choose {
        choice: String,
        #[serde(default)]
        value: String,
    },
    Run {
        thinking: Option<String>,
        #[serde(default)]
        images: Vec<(PathBuf, String)>,
        argv: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
    Send {
        #[serde(default)]
        images: Vec<(PathBuf, String)>,
        text: String,
    },
    Resend {
        source: String,
    },
    Interrupt {
        #[serde(default)]
        confirm_unknown: bool,
    },
    Put {
        path: PathBuf,
    },
}

#[derive(Debug, PartialEq)]
pub enum Reply {
    Outline(Vec<(i64, String, String)>, bool),
    Located(Vec<timeline::Entry>, bool, bool),
    Managed(Managed),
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

#[derive(Debug, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum Response {
    Outline {
        hits: Vec<(i64, String, String)>,
        more: bool,
    },
    Located {
        entries: Vec<timeline::Entry>,
        older: bool,
        newer: bool,
    },
    Managed {
        result: Managed,
    },
    Project {
        path: String,
    },
    Directories {
        paths: Vec<String>,
    },
    Choose,
    Answer,
    Queue,
    Check,
    Setting,
    Models,
    Warm,
    Run {
        session_id: SessionId,
    },
    Send {
        delivery: DeliveryState,
    },
    Interrupt,
    Put {
        path: String,
    },
}
fn decode(v: &Value) -> Reply {
    match v["ok"].as_bool() {
        Some(false) => {
            return match v["error"].as_str() {
                Some("unconfirmed") | None => Reply::Unconfirmed,
                Some(msg) => Reply::Failed(msg.into()),
            };
        }
        Some(true) => {}
        None => return Reply::Unconfirmed,
    }
    match Response::deserialize(v) {
        Ok(Response::Outline { hits, more }) => Reply::Outline(hits, more),
        Ok(Response::Located {
            entries,
            older,
            newer,
        }) => Reply::Located(entries, older, newer),
        Ok(Response::Managed { result }) => Reply::Managed(result),
        Ok(Response::Project { path }) => Reply::Project(path),
        Ok(Response::Directories { paths }) => Reply::Directories(paths),
        Ok(Response::Run { session_id }) => Reply::Started(session_id.0),
        Ok(
            Response::Choose
            | Response::Answer
            | Response::Queue
            | Response::Check
            | Response::Setting
            | Response::Models
            | Response::Warm
            | Response::Send {
                delivery: DeliveryState::Submitted,
            },
        ) => Reply::Submitted,
        Ok(Response::Send {
            delivery: DeliveryState::Queued,
        }) => Reply::Queued,
        Ok(Response::Interrupt) => Reply::Interrupted,
        Ok(Response::Put { path }) => Reply::Uploaded(path),
        _ => Reply::Unconfirmed,
    }
}
static UPLOAD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
async fn upload(machine: &str, path: &std::path::Path, epoch: u64) -> io::Result<Reply> {
    use tokio::io::AsyncReadExt;
    let _guard = UPLOAD.lock().await;
    let mut file = tokio::fs::File::open(path).await?;
    let size = file.metadata().await?.len();
    if EPOCH.load(Ordering::Acquire) != epoch {
        return Err(io::ErrorKind::BrokenPipe.into());
    }
    if call("begin",json!({"machineId":machine,"size":size,"name":path.file_name().unwrap_or_default().to_string_lossy()})).await?!=true{
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let result = async {
        let mut chunk = vec![0u8; UPLOAD_CHUNK];
        loop {
            let len = file.read(&mut chunk).await?;
            if EPOCH.load(Ordering::Acquire) != epoch {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            if len == 0 {
                break;
            }
            let (tx, rx) = oneshot::channel();
            if !send(Command::UploadFrame(
                wire::encode(1, wire::DATA, &chunk[..len]),
                tx,
            )) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            tokio::time::timeout(Duration::from_secs(5), rx)
                .await
                .map_err(|_| io::ErrorKind::TimedOut)?
                .map_err(|_| io::ErrorKind::BrokenPipe)?;
        }
        let v = call("commit", Value::Null).await?;
        Ok(Reply::Uploaded(
            v.as_str().ok_or(io::ErrorKind::InvalidData)?.into(),
        ))
    }
    .await;
    if result.is_err() && EPOCH.load(Ordering::Acquire) == epoch {
        let _ = call("abort", Value::Null).await;
    }
    result
}

pub type PendingReply = oneshot::Receiver<Reply>;
pub fn submit(machine: &str, session: Option<&str>, action: Action) -> PendingReply {
    submit_identified(machine, session, action).1
}
/// Only locally generated UUIDs can contribute to the diagnostic tag.
pub fn trace_send(id: &str, stage: &'static str) {
    static TRACE: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var("TEDR_TRACE_SEND").as_deref() == Ok("1"));
    if !*TRACE {
        return;
    }
    let Ok(request) = uuid::Uuid::parse_str(id) else {
        return;
    };
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    use std::io::Write;
    let _ = writeln!(
        std::io::stderr(),
        "tedr.send ts_ms={ms} request={:012x} stage={stage}",
        request.as_u128() >> 80
    );
}

pub fn submit_identified(
    machine: &str,
    session: Option<&str>,
    action: Action,
) -> (String, PendingReply) {
    let id = uuid::Uuid::new_v4().to_string();
    let sending = matches!(
        action,
        Action::Run { .. } | Action::Send { .. } | Action::Resend { .. }
    );
    if sending {
        trace_send(&id, "desktop.submit");
    }
    let request_id = Some(RequestId(id.clone()));
    let (tx, rx) = oneshot::channel();
    let Some(worker) = WORKER.get() else {
        if sending {
            trace_send(&id, "ipc.unavailable");
        }
        return (id, rx);
    };
    let epoch = EPOCH.load(Ordering::Acquire);
    let machine = machine.to_owned();
    let session_id = session.map(|s| SessionId(s.into()));
    worker.spawn(async move {
        if tx.is_closed() || epoch.is_multiple_of(2) || EPOCH.load(Ordering::Acquire) != epoch {
            if sending && let Some(id) = &request_id {
                trace_send(&id.0, "ipc.cancelled");
            }
            return;
        }
        let result = match action {
            Action::Put { path } => upload(&machine, &path, epoch).await,
            action => {
                let request = Request {
                    machine_id: MachineId(machine),
                    session_id,
                    request_id,
                    action,
                };
                let result = call("control", json!(request)).await.map(|v| decode(&v));
                if sending && let Some(id) = &request.request_id {
                    trace_send(
                        &id.0,
                        match &result {
                            Ok(Reply::Started(_)) => "ipc.started",
                            Ok(Reply::Submitted) => "ipc.submitted",
                            Ok(Reply::Queued) => "ipc.queued",
                            Ok(Reply::Failed(_)) => "ipc.failed",
                            _ => "ipc.unconfirmed",
                        },
                    );
                }
                result
            }
        };
        let _ = tx.send(result.unwrap_or(Reply::Unconfirmed));
    });
    (id, rx)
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
