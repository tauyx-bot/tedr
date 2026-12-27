use super::*;
use std::path::PathBuf;
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all="camelCase")]
pub struct Request {
    pub machine_id: MachineId,
    pub session_id: Option<SessionId>,
    pub request_id: Option<RequestId>,
    #[serde(flatten)] pub action: Action,
}
#[derive(Debug, Serialize, Deserialize)]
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
    Choose { choice:String, #[serde(default)] value:String },
    Run {
        thinking:Option<String>,
        #[serde(default)]
        images: Vec<(PathBuf,String)>,
        argv: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
    Send {
        #[serde(default)]
        images: Vec<(PathBuf,String)>,
        text: String,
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

    fn upload(machine: &str, path: &std::path::Path) -> io::Result<Reply> {
        use std::io::Read;
        let mut file = std::fs::File::open(path)?;
        let size = file.metadata()?.len();
        if call("begin", json!({"machineId":machine,"size":size,"name":path.file_name().unwrap_or_default().to_string_lossy()}))? != true {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let result = (|| {
            let mut chunk = [0u8; 32769];
            chunk[0] = 1;
            loop {
                let len = file.read(&mut chunk[1..])?;
                if len == 0 {
                    break;
                }
                let (tx, rx) = mpsc::channel();
                if !send(Command::Binary(Bytes::copy_from_slice(&chunk[..=len]), tx)) {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                rx.recv_timeout(Duration::from_secs(5))
                    .map_err(|_| io::ErrorKind::TimedOut)?;
            }
            let digest = call("commit", Value::Null)?;
            let hash = digest.as_str().ok_or(io::ErrorKind::InvalidData)?;
            Ok(Reply::Uploaded(hash.into()))
        })();
        if result.is_err() {
            let _ = call("abort", Value::Null);
        }
        result
    }
    pub fn submit(machine: &str, session: Option<&str>, action: Action) -> Receiver<Reply> {
        let (tx, rx) = mpsc::channel();
        if let Action::Put { path } = action {
            let machine = machine.to_owned();
            thread::spawn(move || {
                let _ = tx.send(upload(&machine, &path).unwrap_or(Reply::Unconfirmed));
            });
            return rx;
        }
        let data = json!(Request {machine_id: MachineId(machine.to_owned()),session_id:session.map(|v|SessionId(v.into())),request_id:Some(RequestId(uuid::Uuid::new_v4().to_string())),action});
        thread::spawn(move || {
            let _ = tx.send(
                call("control", data)
                    .map(|v| decode(&v))
                    .unwrap_or(Reply::Unconfirmed),
            );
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
