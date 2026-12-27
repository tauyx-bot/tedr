use super::*;
use std::sync::{Arc,Mutex};
use tokio::sync::oneshot;

struct Awaiting {
    native:String,
    request:String,
    done:oneshot::Sender<Result<()>>,
}

#[derive(Default,Clone)]
pub(crate) struct Acceptance(Arc<Mutex<Option<Awaiting>>>);

impl Acceptance {
    pub async fn prompt(&self,pipe:&Pipe,native:&str,id:&str,input:Vec<V>)->Result<()>{
        let params=json!({"sessionId":native,"prompt":input});
        let _:agent_client_protocol::v1::schema::PromptRequest=serde_json::from_value(params.clone())?;
        let (done,wait)=oneshot::channel();
        {
            let mut pending=self.0.lock().unwrap();
            ensure!(pending.is_none(),"正在等待上次发送确认");
            *pending=Some(Awaiting{native:native.into(),request:id.into(),done});
        }
        let result=tokio::time::timeout(Duration::from_secs(25),async {
            pipe.write(json!({"jsonrpc":"2.0","method":"session/prompt","id":id,"params":params})).await?;
            wait.await.map_err(|_|anyhow::anyhow!("Agent 连接已断开"))?
        }).await;
        self.close();
        result.map_err(|_|anyhow::anyhow!("Cursor 请求超时"))?
    }
    pub fn close(&self){self.0.lock().unwrap().take();}
    pub fn observe(&self,event:&V){
        let mut slot=self.0.lock().unwrap();
        let Some(pending)=slot.as_ref() else{return};
        let p=&event["params"];
        let accepted=match event["method"].as_str(){
            None if event["id"]==pending.request && event.get("error").is_some()=>{
                let message=event["error"]["message"].as_str().unwrap_or("Cursor 拒绝请求");
                Err(anyhow::anyhow!("{message}"))
            },
            None if event["id"]==pending.request && event["result"].is_object()=>Ok(()),
            Some("session/update") if p["sessionId"]==pending.native && matches!(text(&p["update"]["sessionUpdate"]),"agent_message_chunk"|"agent_thought_chunk"|"tool_call"|"plan")=>Ok(()),
            Some("session/request_permission"|"cursor/ask_question"|"cursor/create_plan") if p["sessionId"]==pending.native && event.get("id").is_some()=>Ok(()),
            _=>return,
        };
        if let Some(pending)=slot.take(){let _=pending.done.send(accepted);}
    }
}

pub(crate) async fn cli_confirmation(events:&mut mpsc::Receiver<V>)->Result<V>{
    tokio::time::timeout(Duration::from_secs(25),async{
        while let Some(v)=events.recv().await{
            if v["is_error"]==true || v["type"]=="error"{bail!("{}",v["result"].as_str().unwrap_or("Cursor CLI 拒绝请求"));}
            if matches!(text(&v["type"]),"assistant"|"thinking"|"tool_call"|"result"){return Ok(v);}
        }
        bail!("Cursor CLI 连接已断开")
    }).await.map_err(|_|anyhow::anyhow!("Cursor CLI 确认超时"))?
}
