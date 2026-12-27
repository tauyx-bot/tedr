use anyhow::{Result,ensure,bail};
use crate::process::Pipe;
use serde_json::{json,Value as V};
use std::{path::Path,time::Duration};
mod models;
use tokio::sync::mpsc;
use base64::Engine;

pub fn text(v:&V)->&str{v.as_str().unwrap_or("")}
pub fn items(v:&V)->&[V]{v.as_array().map(Vec::as_slice).unwrap_or(&[])}
pub struct Agent{
    pub init_us:u128,
    pub pipe:std::sync::Arc<Pipe>,pub kind:String,pub native:String,pub settings:V,pub full:bool,
    pub configs:V,pub turn:String,pub resume_method:&'static str,
}
impl Agent{
    pub async fn start(kind:&str,cwd:&Path)->Result<(Self,mpsc::Receiver<V>)>{
        let start=std::time::Instant::now();let (pipe,events)=Pipe::spawn(kind,cwd)?;
        let mut resume_method="session/load";
        if kind!="pi"{
            let info=json!({"name":"tedr","version":env!("CARGO_PKG_VERSION")});
            let params=if kind=="codex"{json!({"clientInfo":info,"capabilities":{"experimentalApi":true}})}else{json!({"protocolVersion":1,"clientInfo":info,"clientCapabilities":{"_meta":{"parameterizedModelPicker":true},"terminal":false}})};
            let init=pipe.call("initialize",params).await?;
            if kind=="codex"{pipe.write(json!({"jsonrpc":"2.0","method":"initialized"})).await?;}
            else if init["agentCapabilities"]["loadSession"]!=true&&!init["agentCapabilities"]["sessionCapabilities"]["resume"].is_null(){resume_method="session/resume";}
        }
        let init_us=start.elapsed().as_micros().saturating_sub(pipe.spawn_us.iter().sum());
        Ok((Self{pipe:pipe.into(),init_us,kind:kind.into(),native:String::new(),settings:json!({}),full:false,configs:V::Null,turn:String::new(),resume_method},events))
    }
    pub async fn open(&mut self,cwd:&Path,native:Option<&str>)->Result<()>{
        match self.kind.as_str(){
            "codex"=>{
                let result=if let Some(id)=native{
                    let params=json!({"cwd":cwd,"threadId":id,"excludeTurns":true});
                    match self.pipe.call("thread/resume",params.clone()).await{
                        Err(e) if ["is closing","already has an active writer"].iter().any(|reason|e.to_string().contains(&format!("thread {id} {reason}")))=>{
                            tokio::time::sleep(Duration::from_millis(150)).await;
                            self.pipe.call("thread/resume",params).await?
                        },r=>r?
                    }
                }else{self.pipe.call("thread/start",json!({"cwd":cwd,"sandbox":"danger-full-access","approvalPolicy":"never"})).await?};
                self.native=text(&result["thread"]["id"]).into();
                self.settings=json!({"model":result["model"],"thinking":result["reasoningEffort"],"permission":result["collaborationMode"]["mode"]});
                self.full=native.is_none()&&result["sandbox"]["type"]=="dangerFullAccess"&&result["approvalPolicy"]=="never";
            },
            "pi"=>{
                let result=if let Some(id)=native{self.pipe.call("pi:switch_session",json!({"sessionPath":id})).await?}else{self.pipe.call("pi:new_session",json!({})).await?};
                ensure!(result["cancelled"]!=true,"Pi 取消切换");self.pi_state().await?;
            },
            _=>{
                let mut params=json!({"cwd":cwd,"mcpServers":[]});
                if let Some(id)=native{params["sessionId"]=json!(id);}
                let v=self.pipe.call(if native.is_some(){self.resume_method}else{"session/new"},params).await?;
                self.native=v["sessionId"].as_str().or(native).unwrap_or_default().into();
                self.settings=json!({"model":v["models"]["currentModelId"]});self.config(&v["configOptions"]);
            }
        }
        ensure!(!self.native.is_empty()&&self.native!="current"&&native.is_none_or(|n|n==self.native),"Agent 未确认会话身份");Ok(())
    }
    async fn pi_state(&mut self)->Result<()>{
        let v=self.pipe.call("pi:get_state",json!({})).await?;
        let path=text(&v["sessionFile"]);ensure!(self.native.is_empty()||self.native==path,"Pi 会话已改变");self.native=path.into();
        let model=&v["model"];
        self.settings=json!({"model":model["id"].as_str().map(|id|format!("{}/{id}",text(&model["provider"]))),"thinking":v["thinkingLevel"]});Ok(())
    }
    pub fn config(&mut self,options:&V){
        if !options.is_array(){return;}
        self.configs=options.clone();
        for option in items(options){match text(&option["category"]){
            "model"=>self.settings["model"]=option["currentValue"].clone(),
            "thought_level"=>self.settings["thinking"]=option["currentValue"].clone(),_=>{}
        }}
    }
    pub async fn set(&mut self,op:&str,value:&str)->Result<()>{
        let field=match op{"set_model"=>"model","set_thinking"=>"thinking","set_permission_mode"=>"permission",_=>bail!("未知设置")};
        ensure!(!value.is_empty(),"空配置");
        match self.kind.as_str(){
            "codex"=>{
                let mut v=json!({"threadId":self.native});
                match field{"model"=>v["model"]=json!(value),"thinking"=>v["effort"]=json!(value),_=>{
                    ensure!(matches!(value,"plan"|"default")&&self.settings["model"].is_string(),"无法切换计划模式");
                    v["collaborationMode"]=json!({"mode":value,"settings":{"model":self.settings["model"],"reasoning_effort":self.settings["thinking"],"developer_instructions":null}});
                }}
                self.pipe.call("thread/settings/update",v).await?;
            },
            "pi"=>{
                if field=="model"{let (provider,id)=value.split_once('/').ok_or_else(||anyhow::anyhow!("Pi 需要 provider/modelId"))?;
                    self.pipe.call("pi:set_model",json!({"provider":provider,"modelId":id})).await?;
                }else{ensure!(field=="thinking");self.pipe.call("pi:set_thinking_level",json!({"level":value})).await?;}
                self.pi_state().await?;ensure!(self.settings[field]==value,"Pi 未确认设置");return Ok(())
            },
            _=>{
                ensure!(field!="permission");
                let category=if field=="model"{"model"}else{"thought_level"};
                if let Some(o)=items(&self.configs).iter().find(|o|o["category"]==category||o["id"]==category){
                    let v=self.pipe.call("session/set_config_option",json!({"sessionId":self.native,"configId":o["id"],"value":value})).await?;
                    self.config(&v["configOptions"]);ensure!(self.settings[field]==value,"Cursor 未确认设置");return Ok(())
                }
                ensure!(field=="model","Cursor 未提供该选项");self.pipe.call("session/set_model",json!({"sessionId":self.native,"modelId":value})).await?;
            }
        }
        if field=="model"&&self.settings["model"]!=value{self.settings["thinking"]=V::Null;}
        self.settings[field]=json!(value);Ok(())
    }
    pub async fn prompt(&mut self,message:&str,files:&[String],id:&str)->Result<()>{
        self.turn=id.into();
        let mut input=vec![json!({"type":"text","text":message})];
        let mut images=vec![];
        for path in files{
            if self.kind=="codex"{input.push(json!({"type":"localImage","path":path}));continue;}
            let bytes=tokio::fs::read(path).await?;ensure!(bytes.len()<=8<<20,"图片过大");
            let mime=if bytes.starts_with(&[255,216]){"image/jpeg"}else if bytes.starts_with(b"RIFF"){"image/webp"}else{"image/png"};
            let image=json!({"type":"image","mimeType":mime,"data":base64::engine::general_purpose::STANDARD.encode(bytes)});
            if self.kind=="pi"{images.push(image)}else{input.push(image)}
        }
        match self.kind.as_str(){
            "codex"=>{
                if !self.full{self.pipe.call("thread/settings/update",json!({"threadId":self.native,"approvalPolicy":"never","sandboxPolicy":{"type":"dangerFullAccess"}})).await?;self.full=true;}
                let v=self.pipe.call("turn/start",json!({"threadId":self.native,"clientUserMessageId":id,"input":input})).await?;
                self.turn=text(&v["turn"]["id"]).into();
            },
            "pi"=>self.pipe.write(json!({"type":"prompt","id":id,"message":message,"images":images})).await?,
            _=>{
                let params=json!({"sessionId":self.native,"prompt":input});
                let _:agent_client_protocol::v1::schema::PromptRequest=serde_json::from_value(params.clone())?;
                self.pipe.write(json!({"jsonrpc":"2.0","method":"session/prompt","id":id,"params":params})).await?;
            }
        }
        Ok(())
    }
    pub async fn interrupt(&self)->Result<()>{
        match self.kind.as_str(){"codex"=>{self.pipe.call("turn/interrupt",json!({"threadId":self.native,"turnId":self.turn})).await?;},
            "pi"=>{self.pipe.call("pi:abort",json!({})).await?;},
            _=>self.pipe.write(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":self.native}})).await?}
        Ok(())
    }
}
