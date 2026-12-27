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

static UPLOAD:tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
async fn upload(machine:&str,path:&std::path::Path)->io::Result<Reply>{
    use tokio::io::AsyncReadExt;
    let _guard=UPLOAD.lock().await;
    let mut file=tokio::fs::File::open(path).await?;
    let size=file.metadata().await?.len();
    if call("begin",json!({"machineId":machine,"size":size,"name":path.file_name().unwrap_or_default().to_string_lossy()})).await?!=true{
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let result=async{
        let mut chunk=vec![0u8;32769];
        loop{
            let len=file.read(&mut chunk[1..]).await?;
            if len==0{break;}
            let (tx,rx)=oneshot::channel();
            if !send(Command::Binary(Bytes::copy_from_slice(&chunk[..=len]),tx)){return Err(io::ErrorKind::BrokenPipe.into());}
            tokio::time::timeout(Duration::from_secs(5),rx).await.map_err(|_|io::ErrorKind::TimedOut)?.map_err(|_|io::ErrorKind::BrokenPipe)?;
        }
        let v=call("commit",Value::Null).await?;
        Ok(Reply::Uploaded(v.as_str().ok_or(io::ErrorKind::InvalidData)?.into()))
    }.await;
    if result.is_err(){let _=call("abort",Value::Null).await;}
    result
}

pub type PendingReply=oneshot::Receiver<Reply>;
pub fn submit(machine:&str,session:Option<&str>,action:Action)->PendingReply{
    let (tx,rx)=oneshot::channel();
    let Some(worker)=WORKER.get() else {return rx};
    let machine=machine.to_owned();
    let session_id=session.map(|s|SessionId(s.into()));
    worker.spawn(async move{
        if tx.is_closed(){return;}
        let result=match action{
            Action::Put{path}=>upload(&machine,&path).await,
            action=>{
                let request=Request{machine_id:MachineId(machine),session_id,request_id:Some(RequestId(uuid::Uuid::new_v4().to_string())),action};
                call("control",json!(request)).await.map(|v|decode(&v))
            }
        };
        let _=tx.send(result.unwrap_or(Reply::Unconfirmed));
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
