use super::*;

fn strings(v:&V)->Vec<String>{items(v).iter().map(|o|o.as_str().or(o["label"].as_str()).unwrap_or_default().to_string()).collect()}
fn question(q:&V)->V{
    let options=strings(&q["options"]);
    json!({"id":text(&q["id"]),"question":q["question"].as_str().unwrap_or(text(&q["prompt"])),"multiSelect":q["multiSelect"]==true||q["allowMultiple"]==true,"allowOther":q["isOther"]==true||options.is_empty(),"options":options})
}
impl Live{
    async fn ask(&mut self,core:&Core,m:&str,id:&V,p:&V)->Result<()>{
        ensure!(self.ask.is_none(),"有多个待回答请求");
        let token=Uuid::new_v4().to_string();let mut options=Vec::<(String,String)>::new();
        let mut questions=items(&p["questions"]).iter().map(question).collect::<Vec<_>>();
        let title=[&p["title"],&p["command"],&p["cwd"],&p["reason"],&p["toolCall"]["title"],&p["message"],&p["plan"]].into_iter().filter_map(V::as_str).collect::<Vec<_>>().join("\n");
        match m{
            "session/request_permission"=>for o in items(&p["options"]){options.push((text(&o["optionId"]).into(),text(&o["name"]).into()));},
            "extension_ui_request"=>match text(&p["method"]){
                "input"|"editor"=>questions.push(json!({"id":"value","question":title,"multiSelect":false,"options":[],"allowOther":true,"multiline":p["method"]=="editor"})),
                "select"=>for name in strings(&p["options"]){options.push((name.clone(),name));},
                "confirm"=>options.extend([("yes".into(),"确认".into()),("no".into(),"拒绝".into())]),
                _=>return Ok(())
            },
            "cursor/create_plan"=>options.extend([("accept".into(),"接受计划".into()),("decline".into(),"拒绝".into())]),
            "item/commandExecution/requestApproval"|"item/fileChange/requestApproval"|"item/permissions/requestApproval"=>{
                let decisions=if p["availableDecisions"].is_array(){strings(&p["availableDecisions"])}else{vec!["accept".into(),"decline".into()]};
                for d in decisions{let label=match d.as_str(){"accept"=>"允许一次","acceptForSession"=>"会话内允许","decline"=>"拒绝","cancel"=>"取消",_=>continue};options.push((d,label.into()));}
            },
            _=>{}
        }
        ensure!(!options.is_empty()||!questions.is_empty(),"请求没有可用选项");
        let kind=if questions.is_empty(){"approval"}else{"question"};
        if !questions.is_empty(){self.row.view.questionnaire=Some(tedr_protocol::Questionnaire{id:token.clone(),questions:serde_json::from_value(json!(questions))?});}else{
            let mut changes=items(&p["changes"]).iter().map(|file|json!({"path":text(&file["path"]),"diff":text(&file["diff"])})).collect::<Vec<_>>();
            if changes.is_empty() && (p["path"].is_string() || p["diff"].is_string()) {
                changes.push(json!({"path":text(&p["path"]),"diff":text(&p["diff"])}));
            }
            let reason=["reason","title","message","plan","grantRoot"].iter().filter_map(|k|p[*k].as_str())
                .chain(p["toolCall"]["title"].as_str()).collect::<Vec<_>>().join("\n");
            self.row.view.approval=Some(serde_json::from_value(json!({"id":token,"kind":m,"command":text(&p["command"]),"cwd":p["cwd"].as_str().unwrap_or(&self.row.view.cwd),"reason":reason,"changes":changes}))?);
        }
        self.row.view.actions=options.iter().enumerate().map(|(i,(_,label))|(format!("{token}:{i}"),label.clone())).collect();
        self.ask=Some(json!({"method":m,"id":id,"params":p,"token":token,"choices":options}));self.row.view.status=SessionStatus::Blocked;self.publish(core);
        self.record(core,json!({"id":format!("ask:{token}"),"kind":kind,"text":if title.is_empty(){"需要确认".to_string()}else{title}}),None).await
    }
    pub(super) async fn answer(&mut self,core:&Core,answer:Option<(&str,&std::collections::BTreeMap<String,Vec<String>>)>,selected:Option<&str>)->Result<()>{
        let ask=self.ask.as_ref().ok_or_else(||anyhow!("请求已结束"))?;
        let a=self.agent.as_ref().ok_or_else(||anyhow!("连接不可用"))?;
        let p=&ask["params"];let id=&ask["id"];let method=text(&ask["method"]);
        let answers=&json!(answer.map(|(_,values)|values));
        let choice=if let Some((ask_id,values))=answer{
            let form=self.row.view.questionnaire.as_ref().filter(|q|q.id==ask_id).ok_or_else(||anyhow!("问题已失效"))?;
            ensure!(values.len()==form.questions.len(),"回答数量错误");
            for q in &form.questions{
                let v=values.get(&q.id).ok_or_else(||anyhow!("缺少回答"))?;
                ensure!(!v.is_empty()&&(q.multi_select||v.len()==1)&&v.iter().all(|x|!x.trim().is_empty()&&(q.allow_other||q.options.contains(x))),"回答无效");
            }""
        }else{
            let i=self.row.view.actions.iter().position(|(id,_)|Some(id.as_str())==selected).ok_or_else(||anyhow!("选项已失效"))?;
            text(&ask["choices"][i][0])
        };
        let reply=match method{
            "extension_ui_request"=>match text(&p["method"]){
                "confirm"=>json!({"confirmed":choice=="yes"}),"select"=>json!({"value":choice}),_=>json!({"value":answers["value"][0]})},
            "cursor/create_plan"=>json!({"outcome":{"outcome":if choice=="accept"{"accepted"}else{"cancelled"}}}),
            "session/request_permission"=>json!({"outcome":{"outcome":"selected","optionId":choice}}),
            "cursor/ask_question"=>{
                let mut rows=vec![];
                for q in items(&p["questions"]){let qid=text(&q["id"]);let ids=items(&answers[qid]).iter().filter_map(|v|items(&q["options"]).iter().find(|o|o["label"]==*v).map(|o|&o["id"])).collect::<Vec<_>>();ensure!(!ids.is_empty());rows.push(json!({"questionId":qid,"selectedOptionIds":ids}));}
                json!({"outcome":{"outcome":"answered","answers":rows}})
            },
            "item/tool/requestUserInput"=>{let mut result=json!({});for (k,v) in answers.as_object().ok_or_else(||anyhow!("无效回答"))?{result[k]=json!({"answers":v});}json!({"answers":result})},
            "item/permissions/requestApproval"=>json!({"permissions":if choice=="accept"{p["permissions"].clone()}else{json!({})},"scope":"turn"}),
            _=>json!({"decision":choice})
        };
        let reply=if method=="extension_ui_request"{let mut v=reply;v["type"]=json!("extension_ui_response");v["id"]=id.clone();v}else{json!({"jsonrpc":"2.0","id":id,"result":reply})};
        a.pipe.write(reply).await?;self.clear_ask();self.row.view.status=SessionStatus::Working;self.publish(core);Ok(())
    }
    pub(super) fn clear_ask(&mut self){self.ask=None;self.row.view.actions.clear();self.row.view.questionnaire=None;self.row.view.approval=None;}
    pub(super) async fn finish(&mut self,core:&Arc<Core>,error:&str)->Result<()>{
        if self.turn.is_empty(){return Ok(())}
        if self.cli.take().is_some(){self.generation+=1;}
        let pending=self.partial.drain().map(|(_,v)|v).collect::<Vec<_>>();
        if !pending.is_empty(){core.db.upsert(self.id(),pending).await?;}
        self.turn.clear();self.clear_ask();self.last=Instant::now();
        self.row.view.status=if error.is_empty(){SessionStatus::Idle}else{SessionStatus::Error};
        if !error.is_empty(){self.stopped=true;self.record(core,json!({"id":Uuid::new_v4().to_string(),"kind":"error","text":error}),None).await?;}
        self.publish(core);self.save(core).await?;self.next(core).await
    }
    pub(super) async fn event(&mut self,core:&Arc<Core>,v:V)->Result<()>{
        let method=v["method"].as_str().unwrap_or(text(&v["type"]));let p=&v["params"];
        if self.row.cli==Some(true)&&method=="result"{
            if !self.streamed&&v["result"].is_string(){self.record(core,json!({"kind":"assistant","id":format!("{}:result",self.turn),"text":v["result"]}),None).await?;}
            return self.finish(core,if v["is_error"]==true{"Cursor 任务失败"}else{""}).await;
        }
        if v["type"]=="extension_ui_request"{return self.ask(core,"extension_ui_request",&v["id"],&v).await;}
        if v.get("method").is_some()&&v.get("id").is_some(){
            if matches!(method,"cursor/update_todos"|"cursor/task"|"cursor/generate_image"){return self.agent.as_ref().unwrap().pipe.write(json!({"jsonrpc":"2.0","id":v["id"],"result":{}})).await;}
            return self.ask(core,method,&v["id"],p).await;
        }
        if method=="session/update"&&p["sessionId"].is_string()&&p["sessionId"]!=self.row.native{return Ok(());}
        if method=="response"&&v["success"]==false{return self.finish(core,text(&v["error"])).await;}
        if method.is_empty()&&v["id"]==self.turn{return self.finish(core,text(&v["error"]["message"])).await;}
        let update=&p["update"];
        let cli_text;
        let (kind,delta,item)=match method{
            "assistant" if self.row.cli==Some(true)=>{
                let partial=v.get("timestamp_ms").is_some()&&v.get("model_call_id").is_none();
                if self.streamed&&!partial{return Ok(());}
                self.streamed=true;cli_text=history::content(&v["message"]["content"]);("assistant",cli_text.as_str(),"")
            },
            "thinking" if self.row.cli==Some(true)=>("thinking",text(&v["text"]),""),
            "turn/completed"=>{if p["turn"]["status"]=="interrupted"{self.stopped=true;}return self.finish(core,text(&p["turn"]["error"]["message"])).await;},
            "agent_end" if v["willRetry"]!=true=>return self.finish(core,text(&v["error"])).await,
            "thread/tokenUsage/updated"=>{let u=&p["tokenUsage"];self.row.view.settings.usage=Some(tedr_protocol::Usage{used:u["last"]["totalTokens"].as_f64().unwrap_or_default(),limit:u["modelContextWindow"].as_f64().unwrap_or_default()});self.publish(core);return Ok(())},
            "item/agentMessage/delta"=>("assistant",text(&p["delta"]),text(&p["itemId"])),
            "item/reasoning/summaryTextDelta"|"item/reasoning/textDelta"|"item/plan/delta"=>("thinking",text(&p["delta"]),text(&p["itemId"])),
            "message_update"=>{let x=&v["assistantMessageEvent"];(if x["type"]=="thinking_delta"{"thinking"}else{"assistant"},text(&x["delta"]),"")},
            "session/update" if update["sessionUpdate"]=="config_option_update"=>{let a=self.agent.as_mut().unwrap();a.config(&update["configOptions"]);self.row.view.settings=serde_json::from_value(a.settings.clone())?;self.publish(core);return self.save(core).await;},
            "session/update" if matches!(text(&update["sessionUpdate"]),"agent_message_chunk"|"agent_thought_chunk")=>(if update["sessionUpdate"]=="agent_thought_chunk"{"thinking"}else{"assistant"},text(&update["content"]["text"]),text(&update["messageId"])),
            "item/started"|"item/completed"|"tool_execution_start"|"tool_execution_end"|"session/update"=>{
                let it=if method=="session/update"{update}else if p["item"].is_object(){&p["item"]}else{&v};
                if matches!(text(&it["type"]),"agentMessage"|"userMessage"|"reasoning"){return Ok(())}
                let Some(call)=it["toolCallId"].as_str().or(it["id"].as_str())else{return Ok(())};
                let name=it["toolName"].as_str().or(it["title"].as_str()).unwrap_or(text(&it["type"]));
                let status=if it["isError"]==true{"failed"}else if method=="item/started"||method=="tool_execution_start"{"running"}else{it["status"].as_str().unwrap_or("completed")};
                let mut rows=vec![json!({"id":call,"callId":call,"kind":"tool","name":name,"text":it["command"].as_str().unwrap_or(name),"status":status})];
                let result=it["aggregatedOutput"].as_str().map(str::to_owned).unwrap_or_else(||history::content(&it["result"]["content"]));
                if !result.is_empty(){rows.push(json!({"kind":"result","id":format!("{call}:result"),"callId":call,"text":result}));}
                for (i,change) in items(&it["changes"]).iter().chain(items(&it["content"])).enumerate(){
                    let diff=change["diff"].as_str().map(str::to_owned).or_else(||(change["type"]=="diff").then(||format!("-{}\n+{}",text(&change["oldText"]).replace('\n',"\n-"),text(&change["newText"]).replace('\n',"\n+"))));
                    if let Some(body)=diff{rows.push(json!({"id":format!("{call}:diff:{i}"),"kind":"diff","name":change["path"],"callId":call,"text":body}));}
                }
                core.db.upsert(self.id(),rows.clone()).await?;self.timeline(core,rows,None);return Ok(())
            },_=>return Ok(())
        };
        if delta.is_empty()||self.turn.is_empty(){return Ok(())}
        let id=format!("{}:{kind}:{item}",self.turn);
        let row=self.partial.entry(id.clone()).or_insert_with(||json!({"kind":kind,"id":id,"text":""}));
        row["text"]=json!(format!("{}{delta}",text(&row["text"])));let output=row.clone();
        self.timeline(core,vec![output],None);Ok(())
    }
}
