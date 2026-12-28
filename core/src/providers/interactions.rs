use super::*;
use agent_client_protocol::v1::schema as acp;
use anyhow::anyhow;
use serde::Deserialize;
use uuid::Uuid;
fn strings(v: &V) -> Vec<String> {
    items(v)
        .iter()
        .map(|o| {
            o.as_str()
                .or(o["label"].as_str())
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}
fn question(q: &V) -> V {
    let options = strings(&q["options"]);
    json!({"id":text(&q["id"]),"question":q["question"].as_str().unwrap_or(text(&q["prompt"])),"multiSelect":q["multiSelect"]==true||q["allowMultiple"]==true,"allowOther":q["isOther"]==true||options.is_empty(),"options":options})
}
pub(crate) struct Interaction {
    method: String,
    id: V,
    params: V,
    choices: Vec<(String, String)>,
    pub token: String,
    pub title: String,
    pub kind: &'static str,
    pub questionnaire: Option<tedr_protocol::Questionnaire>,
    pub approval: Option<tedr_protocol::Approval>,
    pub actions: Vec<(String, String)>,
}
impl Interaction {
    pub async fn refuse(agent: &Agent, v: &V, why: &str) -> Result<String> {
        let reply = if v["type"] == "extension_ui_request" {
            json!({"type":"extension_ui_response","id":v["id"],"cancelled":true})
        } else {
            json!({"jsonrpc":"2.0","id":v["id"],"error":{"code":-32601,"message":"not supported by tedr"}})
        };
        agent.pipe.write(reply).await?;
        Ok(format!("未处理 Agent 的请求 {}：{why}", text(&v["method"])))
    }
    pub fn parse(m: &str, id: &V, p: &V) -> Result<Option<Self>> {
        let mut questionnaire = None;
        let mut approval = None;
        let token = Uuid::new_v4().to_string();
        let mut options = Vec::<(String, String)>::new();
        let mut questions = items(&p["questions"])
            .iter()
            .map(question)
            .collect::<Vec<_>>();
        let title = [
            &p["title"],
            &p["command"],
            &p["cwd"],
            &p["reason"],
            &p["toolCall"]["title"],
            &p["message"],
            &p["plan"],
        ]
        .into_iter()
        .filter_map(V::as_str)
        .collect::<Vec<_>>()
        .join("\n");
        match m{
            "session/request_permission" => {
                for option in Vec::<acp::PermissionOption>::deserialize(&p["options"])? {
                    ensure!(!option.option_id.0.is_empty() && !option.name.trim().is_empty(), "权限选项无效");
                    options.push((option.option_id.to_string(), option.name));
                }
            }
            "extension_ui_request"=>match text(&p["method"]){
                "input"|"editor"=>questions.push(json!({"id":"value","question":title,"multiSelect":false,"options":[],"allowOther":true,"multiline":p["method"]=="editor"})),
                "select"=>for name in strings(&p["options"]){options.push((name.clone(),name));},
                "confirm"=>options.extend([("yes".into(),"确认".into()),("no".into(),"拒绝".into())]),
                _=>return Ok(None)
            },
            "cursor/create_plan"=>options.extend([("accept".into(),"接受计划".into()),("decline".into(),"拒绝".into())]),
            "item/commandExecution/requestApproval"|"item/fileChange/requestApproval"|"item/permissions/requestApproval"=>{
                let decisions=if p["availableDecisions"].is_array(){strings(&p["availableDecisions"])}else{vec!["accept".into(),"decline".into()]};
                for d in decisions{let label=match d.as_str(){"accept"=>"允许一次","acceptForSession"=>"会话内允许","decline"=>"拒绝","cancel"=>"取消",_=>continue};options.push((d,label.into()));}
            },
            _=>{}
        }
        ensure!(
            !options.is_empty() || !questions.is_empty(),
            "请求没有可用选项"
        );
        let kind = if questions.is_empty() {
            "approval"
        } else {
            "question"
        };
        if !questions.is_empty() {
            questionnaire = Some(tedr_protocol::Questionnaire {
                id: token.clone(),
                questions: serde_json::from_value(json!(questions))?,
            });
        } else {
            let mut changes = items(&p["changes"])
                .iter()
                .map(|file| json!({"path":text(&file["path"]),"diff":text(&file["diff"])}))
                .collect::<Vec<_>>();
            if changes.is_empty() && (p["path"].is_string() || p["diff"].is_string()) {
                changes.push(json!({"path":text(&p["path"]),"diff":text(&p["diff"])}));
            }
            let reason = ["reason", "title", "message", "plan", "grantRoot"]
                .iter()
                .filter_map(|k| p[*k].as_str())
                .chain(p["toolCall"]["title"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            approval = Some(serde_json::from_value(
                json!({"id":token,"kind":m,"command":text(&p["command"]),"cwd":p["cwd"].as_str().unwrap_or_default(),"reason":reason,"changes":changes}),
            )?);
        }
        let actions = options
            .iter()
            .enumerate()
            .map(|(i, (_, label))| (format!("{token}:{i}"), label.clone()))
            .collect();
        Ok(Some(Self {
            token,
            title,
            kind,
            questionnaire,
            approval,
            actions,
            method: m.into(),
            params: p.clone(),
            id: id.clone(),
            choices: options,
        }))
    }
    pub async fn cancel(&self, agent: &Agent) -> Result<()> {
        let reply = match self.method.as_str() {
            "extension_ui_request" => {
                json!({"type":"extension_ui_response","id":self.id,"cancelled":true})
            }
            "session/request_permission" | "cursor/ask_question" | "cursor/create_plan" => {
                let result =
                    acp::RequestPermissionResponse::new(acp::RequestPermissionOutcome::Cancelled);
                json!({"jsonrpc":"2.0","id":self.id,"result":result})
            }
            _ => return Ok(()),
        };
        agent.pipe.write(reply).await
    }
    pub async fn respond(
        &self,
        agent: &Agent,
        answer: Option<(&str, &std::collections::BTreeMap<String, Vec<String>>)>,
        selected: Option<&str>,
    ) -> Result<()> {
        let p = &self.params;
        let id = &self.id;
        let method = self.method.as_str();
        let answers = &json!(answer.map(|(_, values)| values));
        let choice = if let Some((ask_id, values)) = answer {
            let form = self
                .questionnaire
                .as_ref()
                .filter(|q| q.id == ask_id)
                .ok_or_else(|| anyhow!("问题已失效"))?;
            ensure!(values.len() == form.questions.len(), "回答数量错误");
            for q in &form.questions {
                let v = values.get(&q.id).ok_or_else(|| anyhow!("缺少回答"))?;
                ensure!(
                    !v.is_empty()
                        && (q.multi_select || v.len() == 1)
                        && v.iter()
                            .all(|x| !x.trim().is_empty()
                                && (q.allow_other || q.options.contains(x))),
                    "回答无效"
                );
            }
            ""
        } else {
            let i = self
                .actions
                .iter()
                .position(|(id, _)| Some(id.as_str()) == selected)
                .ok_or_else(|| anyhow!("选项已失效"))?;
            self.choices[i].0.as_str()
        };
        let reply = match method {
            "extension_ui_request" => match text(&p["method"]) {
                "confirm" => json!({"confirmed":choice=="yes"}),
                "select" => json!({"value":choice}),
                _ => json!({"value":answers["value"][0]}),
            },
            "cursor/create_plan" => {
                json!({"outcome":{"outcome":if choice=="accept"{"accepted"}else{"cancelled"}}})
            }
            "session/request_permission" => {
                json!(acp::RequestPermissionResponse::new(
                    acp::RequestPermissionOutcome::Selected(acp::SelectedPermissionOutcome::new(
                        choice.to_owned()
                    ),)
                ))
            }
            "cursor/ask_question" => {
                let mut rows = vec![];
                for q in items(&p["questions"]) {
                    let qid = text(&q["id"]);
                    let ids = items(&answers[qid])
                        .iter()
                        .filter_map(|v| {
                            items(&q["options"])
                                .iter()
                                .find(|o| o["label"] == *v)
                                .map(|o| &o["id"])
                        })
                        .collect::<Vec<_>>();
                    ensure!(!ids.is_empty());
                    rows.push(json!({"questionId":qid,"selectedOptionIds":ids}));
                }
                json!({"outcome":{"outcome":"answered","answers":rows}})
            }
            "item/tool/requestUserInput" => {
                let mut result = json!({});
                for (k, v) in answers.as_object().ok_or_else(|| anyhow!("无效回答"))? {
                    result[k] = json!({"answers":v});
                }
                json!({"answers":result})
            }
            "item/permissions/requestApproval" => {
                json!({"permissions":if choice=="accept"{p["permissions"].clone()}else{json!({})},"scope":"turn"})
            }
            _ => json!({"decision":choice}),
        };
        let reply = if method == "extension_ui_request" {
            let mut v = reply;
            v["type"] = json!("extension_ui_response");
            v["id"] = id.clone();
            v
        } else {
            json!({"jsonrpc":"2.0","id":id,"result":reply})
        };
        agent.pipe.write(reply).await
    }
}
