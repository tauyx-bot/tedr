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
    pub fn matches_request(&self, id: &str) -> bool {
        self.id == id
    }

    pub(super) fn claude(frame: &V) -> Result<Option<Self>> {
        let request = &frame["request"];
        if request["subtype"] == "elicitation" {
            return Self::mcp_form(&frame["request_id"], request);
        }
        let input = &request["input"];
        let name = text(&request["tool_name"]);
        ensure!(
            request["subtype"] == "can_use_tool"
                && !name.is_empty()
                && input.is_object()
                && !text(&request["tool_use_id"]).is_empty(),
            "不支持的 Claude 控制请求"
        );
        let mut p = json!({"title":name,"request":request});
        if name == "AskUserQuestion" {
            let mut questions = items(&input["questions"]).to_vec();
            ensure!(!questions.is_empty(), "问题为空");
            let mut seen = std::collections::HashSet::new();
            for (i, q) in questions.iter_mut().enumerate() {
                let prompt = text(&q["question"]);
                ensure!(
                    !prompt.trim().is_empty() && seen.insert(prompt.to_owned()),
                    "问题无效或重复"
                );
                q["id"] = json!(i.to_string());
                q["isOther"] = json!(true);
            }
            p["questions"] = json!(questions);
        } else {
            p["command"] = input["command"].clone();
            p["path"] = input["file_path"].clone();
            if matches!(name, "Write" | "Edit") {
                let mut preview = String::new();
                let fields = if name == "Write" {
                    &[("+", "content")][..]
                } else {
                    &[("-", "old_string"), ("+", "new_string")][..]
                };
                for (prefix, key) in fields {
                    let body = input[*key]
                        .as_str()
                        .ok_or_else(|| anyhow!("缺少文件变更内容"))?;
                    for line in body.split('\n') {
                        preview.push_str(prefix);
                        preview.push_str(line);
                        preview.push('\n');
                        ensure!(preview.len() <= 65536, "文件变更过长，无法完整预览");
                    }
                }
                p["diff"] = json!(preview);
                p["title"] = json!(if name == "Write" {
                    "写入文件（可能覆盖）"
                } else if input["replace_all"] == true {
                    "替换全部匹配项"
                } else {
                    "替换文本"
                });
            }
            p["plan"] = input["plan"].clone();
            p["reason"] = request["description"].clone();
        }
        Self::parse("claude:permission", &frame["request_id"], &p)
    }

    fn mcp_form(id: &V, r: &V) -> Result<Option<Self>> {
        let server = text(&r["mcp_server_name"]);
        let message = text(&r["message"]);
        ensure!(
            !server.trim().is_empty()
                && !message.trim().is_empty()
                && (r.get("mode").is_none() || r["mode"] == "form")
                && r.get("url").is_none(),
            "无法安全展示 MCP 请求"
        );
        let empty = json!({});
        let schema = r.get("requested_schema").unwrap_or(&empty);
        ensure!(
            schema.is_object() && (schema.get("type").is_none() || schema["type"] == "object"),
            "MCP 表单无效"
        );
        let props = schema
            .get("properties")
            .unwrap_or(&empty)
            .as_object()
            .ok_or_else(|| anyhow!("MCP 字段无效"))?;
        ensure!(
            props.len() <= 4
                && schema
                    .get("required")
                    .is_none_or(|v| v.as_array().is_some_and(|a| a
                        .iter()
                        .all(|k| k.as_str().is_some_and(|s| props.contains_key(s))))),
            "无法完整显示 MCP 表单"
        );
        let title = format!("MCP · {server}\n{message}");
        let mut questions = vec![];
        for (key, field) in props {
            ensure!(
                !key.trim().is_empty()
                    && field
                        .as_object()
                        .is_some_and(|obj| obj.keys().all(|k| matches!(
                            k.as_str(),
                            "title" | "description" | "type" | "enum" | "default"
                        ))),
                "不支持该 MCP 字段约束"
            );
            let options = match text(&field["type"]) {
                "string" if field.get("enum").is_some() => {
                    let opts = items(&field["enum"]);
                    ensure!(
                        (1..=64).contains(&opts.len())
                            && opts
                                .iter()
                                .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())),
                        "无效 MCP 选项"
                    );
                    field["enum"].clone()
                }
                "boolean" if field.get("enum").is_none() => json!(["true", "false"]),
                "string" | "integer" | "number" if field.get("enum").is_none() => json!([]),
                _ => anyhow::bail!("不支持该 MCP 字段类型"),
            };
            let prompt = format!(
                "{title}\n{key} ({}) {} {}",
                text(&field["type"]),
                text(&field["title"]),
                text(&field["description"])
            );
            questions.push(json!({"id":key,"question":prompt,"options":options}));
        }
        Self::parse(
            "claude:elicitation",
            id,
            &json!({"title":title,"questions":questions,"properties":props}),
        )
    }

    fn mcp_reply(&self, action: &str, answers: &V) -> Result<V> {
        let mut response = json!({"action":action});
        if action == "accept" {
            let mut content = json!({});
            for (key, field) in self.params["properties"]
                .as_object()
                .ok_or_else(|| anyhow!("MCP 表单无效"))?
            {
                let value = answers[key][0]
                    .as_str()
                    .ok_or_else(|| anyhow!("缺少 MCP 回答"))?;
                content[key] = match text(&field["type"]) {
                    "integer" => json!(value.parse::<i64>()?),
                    "number" => json!(serde_json::from_str::<serde_json::Number>(value)?),
                    "boolean" => json!(value.parse::<bool>()?),
                    _ => json!(value),
                };
            }
            response["content"] = content;
        }
        Ok(
            json!({"type":"control_response","response":{"subtype":"success","request_id":self.id,"response":response}}),
        )
    }

    fn claude_reply(&self, allow: bool, answers: &V) -> V {
        let request = &self.params["request"];
        let mut response = if allow {
            let mut input = request["input"].clone();
            if let Some(form) = &self.questionnaire {
                let mut values = json!({});
                for question in &form.questions {
                    values[&question.question] = json!(strings(&answers[&question.id]).join(", "));
                }
                input["answers"] = values;
            }
            json!({"behavior":"allow","updatedInput":input})
        } else {
            json!({"behavior":"deny","message":"用户拒绝或取消了请求"})
        };
        response["toolUseID"] = request["tool_use_id"].clone();
        json!({"type":"control_response","response":{"subtype":"success","request_id":self.id,"response":response}})
    }

    pub async fn refuse(agent: &Agent, v: &V, why: &str) -> Result<String> {
        let reply = if agent.kind == Provider::Claude && v["request"]["subtype"] == "elicitation" {
            json!({"type":"control_response","response":{"subtype":"success","request_id":v["request_id"],"response":{"action":"decline"}}})
        } else if agent.kind == Provider::Claude {
            json!({"type":"control_response","response":{"subtype":"error","request_id":v["request_id"],"error":"unsupported or invalid request"}})
        } else if v["type"] == "extension_ui_request" {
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
            "claude:elicitation" if questions.is_empty()=>options.extend([("accept".into(),"确认".into()),("decline".into(),"拒绝".into())]),
            "claude:permission" if questions.is_empty()=>options.extend([("accept".into(),if p["title"]=="ExitPlanMode"{"接受计划"}else{"允许一次"}.into()),("decline".into(),"拒绝".into())]),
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
            "claude:elicitation" => self.mcp_reply("cancel", &V::Null)?,
            "claude:permission" => self.claude_reply(false, &V::Null),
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
        agent: &mut Agent,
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
            "claude:elicitation" => {
                self.mcp_reply(if answer.is_some() { "accept" } else { choice }, answers)?
            }
            "claude:permission" => {
                if choice == "accept"
                    && p["request"]["tool_name"] == "ExitPlanMode"
                    && agent.settings.permission.as_deref() == Some("plan")
                {
                    agent.configure_claude("permission", "manual").await?;
                }
                return agent
                    .pipe
                    .write(self.claude_reply(answer.is_some() || choice == "accept", answers))
                    .await;
            }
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
        let reply = if method == "claude:elicitation" {
            reply
        } else if method == "extension_ui_request" {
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

#[cfg(test)]
mod claude_tests {
    #[test]
    fn mcp_form_requires_explicit_decision() -> Result<()> {
        let mut frame = json!({"request_id":"m", "request":{"subtype":"elicitation","mcp_server_name":"demo","message":"选择数量","requested_schema":{"type":"object","properties":{}}}});
        let empty = Interaction::claude(&frame)?.unwrap();
        assert_eq!(empty.actions.len(), 2);
        frame["request"]["requested_schema"] = json!({"type":"object","properties":{"count":{"type":"integer"},"enabled":{"type":"boolean"}},"required":["count","enabled"]});
        let form = Interaction::claude(&frame)?.unwrap();
        assert_eq!(form.questionnaire.as_ref().unwrap().questions.len(), 2);
        assert_eq!(
            form.mcp_reply("accept", &json!({"count":["3"],"enabled":["false"]}))?["response"]["response"]
                ["content"],
            json!({"count":3,"enabled":false})
        );
        assert!(
            form.mcp_reply("accept", &json!({"count":["3.5"],"enabled":["false"]}))
                .is_err()
        );
        assert_eq!(
            form.mcp_reply("cancel", &V::Null)?["response"]["response"],
            json!({"action":"cancel"})
        );
        frame["request"]["mode"] = json!("url");
        assert!(Interaction::claude(&frame).is_err());
        Ok(())
    }
    use super::super::events::Event;
    use super::*;

    fn request(id: &str, name: &str, input: V) -> V {
        json!({"type":"control_request","request_id":id,"parent_tool_use_id":"parent","request":{"subtype":"can_use_tool","tool_name":name,"tool_use_id":format!("tool-{id}"),"input":input,"permission_suggestions":[{"type":"setMode","mode":"acceptEdits"}]}})
    }

    #[test]
    fn concurrent_requests_cancel_and_replay() {
        let mut blocks = claude::Blocks::default();
        let mut decode = |frame: &V| blocks.decode(frame, "session", "turn");
        let a = request("a", "Bash", json!({"command":"echo hello"}));
        let b = request("b", "ExitPlanMode", json!({"plan":"review"}));
        let Event::Interaction(Ok(Some(first))) = decode(&a) else {
            panic!()
        };
        let Event::Interaction(Ok(Some(second))) = decode(&b) else {
            panic!()
        };
        assert_ne!(first.token, second.token);
        assert!(matches!(decode(&a), Event::Ignore));
        let Event::Withdraw(id) =
            decode(&json!({"type":"control_cancel_request","request_id":"b"}))
        else {
            panic!()
        };
        assert!(second.matches_request(&id) && !first.matches_request(&id));
        assert!(matches!(decode(&b), Event::Ignore));
        let reply = first.claude_reply(true, &V::Null);
        assert_eq!(reply["response"]["request_id"], "a");
        assert_eq!(
            reply["response"]["response"],
            json!({"behavior":"allow","toolUseID":"tool-a","updatedInput":{"command":"echo hello"}})
        );
        let deny = first.claude_reply(false, &V::Null);
        assert_eq!(deny["response"]["response"]["behavior"], "deny");
        assert!(deny["response"]["response"]["updatedInput"].is_null());
    }

    #[test]
    fn questions_preserve_input_and_answer_by_prompt() -> Result<()> {
        let questions = json!([{"question":"选项","multiSelect":true,"options":[{"label":"A"},{"label":"B"}]},{"question":"备注"}]);
        let ask = Interaction::claude(&request(
            "q",
            "AskUserQuestion",
            json!({"questions":questions}),
        ))?
        .unwrap();
        let form = ask.questionnaire.as_ref().unwrap();
        assert!(form.questions[0].multi_select && form.questions[1].allow_other);
        let reply = ask.claude_reply(true, &json!({"0":["A","B"],"1":["其他"]}));
        let input = &reply["response"]["response"]["updatedInput"];
        assert_eq!(input["questions"], questions);
        assert_eq!(input["answers"], json!({"选项":"A, B","备注":"其他"}));
        assert!(
            Interaction::claude(&request("bad", "AskUserQuestion", json!({"questions":[]})))
                .is_err()
        );
        Ok(())
    }
}
