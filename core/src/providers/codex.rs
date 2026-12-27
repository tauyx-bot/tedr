use super::{events::Event, *};
pub(super) fn event(v: &V, native: &str, turn: &str) -> Event {
    let p = &v["params"];
    if p["threadId"].as_str().is_some_and(|s| s != native) {
        return Event::Ignore;
    }
    let method = text(&v["method"]);
    let incoming = p["turnId"].as_str().or(p["turn"]["id"].as_str());
    if !turn.is_empty() && incoming.is_some_and(|id| id != turn) {
        return Event::Ignore;
    }
    if v.get("id").is_some() && !method.is_empty() {
        return Event::interaction(method, &v["id"], p);
    }
    match method {
        "turn/completed" => Event::Completed {
            interrupted: p["turn"]["status"] == "interrupted",
            error: text(&p["turn"]["error"]["message"]).into(),
            result: None,
        },
        "thread/tokenUsage/updated" => {
            let u = &p["tokenUsage"];
            Event::Usage(tedr_protocol::Usage {
                used: u["last"]["totalTokens"].as_f64().unwrap_or_default(),
                limit: u["modelContextWindow"].as_f64().unwrap_or_default(),
            })
        }
        "item/agentMessage/delta" => Event::delta(false, text(&p["delta"]), text(&p["itemId"])),
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" | "item/plan/delta" => {
            Event::delta(true, text(&p["delta"]), text(&p["itemId"]))
        }
        "item/started" | "item/completed" => Event::tool(method, &p["item"]),
        _ => Event::Ignore,
    }
}

pub(super) async fn initialize(pipe: &Pipe, info: V) -> Result<()> {
    pipe.call(
        "initialize",
        json!({"clientInfo":info,"capabilities":{"experimentalApi":true}}),
    )
    .await?;
    pipe.write(json!({"jsonrpc":"2.0","method":"initialized"}))
        .await
}
impl Agent {
    pub(super) async fn open_codex(&mut self, cwd: &Path, native: Option<&str>) -> Result<()> {
        let result = if let Some(id) = native {
            let params = json!({"cwd":cwd,"threadId":id,"excludeTurns":true});
            match self.pipe.call("thread/resume", params.clone()).await {
                Err(e)
                    if ["is closing", "already has an active writer"]
                        .iter()
                        .any(|reason| e.to_string().contains(&format!("thread {id} {reason}"))) =>
                {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    self.pipe.call("thread/resume", params).await?
                }
                r => r?,
            }
        } else {
            self.pipe
                .call(
                    "thread/start",
                    json!({"cwd":cwd,"sandbox":"danger-full-access","approvalPolicy":"never"}),
                )
                .await?
        };
        self.native = text(&result["thread"]["id"]).into();
        self.settings = Settings {
            model: result["model"].as_str().map(str::to_owned),
            thinking: result["reasoningEffort"].as_str().map(str::to_owned),
            permission: result["collaborationMode"]["mode"]
                .as_str()
                .map(str::to_owned),
            ..Default::default()
        };
        self.full = native.is_none()
            && result["sandbox"]["type"] == "dangerFullAccess"
            && result["approvalPolicy"] == "never";
        Ok(())
    }
    pub(super) async fn configure_codex(&mut self, field: &str, value: &str) -> Result<()> {
        let mut v = json!({"threadId":self.native});
        match field {
            "model" => v["model"] = json!(value),
            "thinking" => v["effort"] = json!(value),
            _ => {
                ensure!(
                    matches!(value, "plan" | "default") && self.settings.model.is_some(),
                    "无法切换计划模式"
                );
                v["collaborationMode"] = json!({"mode":value,"settings":{"model":self.settings.model,"reasoning_effort":self.settings.thinking,"developer_instructions":null}});
            }
        }
        self.pipe.call("thread/settings/update", v).await?;
        Ok(())
    }
    pub(super) async fn send_codex(&mut self, id: &str, input: Vec<V>) -> Result<()> {
        if !self.full {
            self.pipe.call("thread/settings/update",json!({"threadId":self.native,"approvalPolicy":"never","sandboxPolicy":{"type":"dangerFullAccess"}})).await?;
            self.full = true;
        }
        let v = self
            .pipe
            .call(
                "turn/start",
                json!({"threadId":self.native,"clientUserMessageId":id,"input":input}),
            )
            .await?;
        self.turn = text(&v["turn"]["id"]).into();
        Ok(())
    }
    pub(super) async fn interrupt_codex(&self) -> Result<()> {
        self.pipe
            .call(
                "turn/interrupt",
                json!({"threadId":self.native,"turnId":self.turn}),
            )
            .await?;
        Ok(())
    }
}
