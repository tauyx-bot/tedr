use super::events::Event;
use super::*;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

pub(super) fn event(v: &V, native: &str, request: &str) -> Event {
    let p = &v["params"];
    if p["sessionId"].as_str().is_some_and(|id| id != native) {
        return Event::Ignore;
    }
    let method = text(&v["method"]);
    if method.is_empty() && v["id"] == request {
        return Event::completed(text(&v["error"]["message"]));
    }
    if !method.is_empty() && v.get("id").is_some() {
        if matches!(
            method,
            "cursor/update_todos" | "cursor/task" | "cursor/generate_image"
        ) {
            return Event::Ack(json!({"jsonrpc":"2.0","id":v["id"],"result":{}}));
        }
        return Event::interaction(method, &v["id"], p);
    }
    if method != "session/update" {
        return Event::Ignore;
    }
    let u = &p["update"];
    match text(&u["sessionUpdate"]) {
        "config_option_update" => Event::Config(u["configOptions"].clone()),
        "agent_message_chunk" | "agent_thought_chunk" => Event::delta(
            u["sessionUpdate"] == "agent_thought_chunk",
            text(&u["content"]["text"]),
            text(&u["messageId"]),
        ),
        "tool_call" | "tool_call_update" => Event::tool(method, u),
        _ => Event::Ignore,
    }
}

pub(super) fn cli_event(v: &V, streamed: &mut bool) -> Event {
    match text(&v["type"]) {
        "result" => Event::Completed {
            interrupted: false,
            error: if v["is_error"] == true {
                "Cursor 任务失败".into()
            } else {
                String::new()
            },
            result: (!*streamed)
                .then(|| v["result"].as_str().map(str::to_owned))
                .flatten(),
        },
        "assistant" => {
            let partial = v.get("timestamp_ms").is_some() && v.get("model_call_id").is_none();
            if *streamed && !partial {
                return Event::Ignore;
            }
            *streamed = true;
            Event::delta(
                false,
                &crate::history::content(&v["message"]["content"]),
                "",
            )
        }
        "thinking" => Event::delta(true, text(&v["text"]), ""),
        "tool_call" => Event::tool("tool_call", v),
        _ => Event::Ignore,
    }
}

struct Awaiting {
    native: String,
    request: String,
    done: oneshot::Sender<Result<()>>,
}

#[derive(Default, Clone)]
pub(crate) struct Acceptance(Arc<Mutex<Option<Awaiting>>>);

impl Acceptance {
    pub async fn prompt(&self, pipe: &Pipe, native: &str, id: &str, input: Vec<V>) -> Result<()> {
        let params = json!({"sessionId":native,"prompt":input});
        let _: agent_client_protocol::v1::schema::PromptRequest =
            serde_json::from_value(params.clone())?;
        let (done, wait) = oneshot::channel();
        {
            let mut pending = self.0.lock().unwrap();
            ensure!(pending.is_none(), "正在等待上次发送确认");
            *pending = Some(Awaiting {
                native: native.into(),
                request: id.into(),
                done,
            });
        }
        let result = tokio::time::timeout(Duration::from_secs(25), async {
            pipe.write(json!({"jsonrpc":"2.0","method":"session/prompt","id":id,"params":params}))
                .await?;
            wait.await
                .map_err(|_| anyhow::anyhow!("Agent 连接已断开"))?
        })
        .await;
        self.close();
        result.map_err(|_| anyhow::anyhow!("Cursor 请求超时"))?
    }
    pub fn close(&self) {
        self.0.lock().unwrap().take();
    }
    pub fn observe(&self, event: &V) {
        let mut slot = self.0.lock().unwrap();
        let Some(pending) = slot.as_ref() else { return };
        let p = &event["params"];
        let accepted =
            match event["method"].as_str() {
                None if event["id"] == pending.request && event.get("error").is_some() => {
                    let message = event["error"]["message"]
                        .as_str()
                        .unwrap_or("Cursor 拒绝请求");
                    Err(anyhow::anyhow!("{message}"))
                }
                None if event["id"] == pending.request && event["result"].is_object() => Ok(()),
                Some("session/update")
                    if p["sessionId"] == pending.native
                        && matches!(
                            text(&p["update"]["sessionUpdate"]),
                            "agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "plan"
                        ) =>
                {
                    Ok(())
                }
                Some(
                    "session/request_permission" | "cursor/ask_question" | "cursor/create_plan",
                ) if p["sessionId"] == pending.native && event.get("id").is_some() => Ok(()),
                _ => return,
            };
        if let Some(pending) = slot.take() {
            let _ = pending.done.send(accepted);
        }
    }
}

pub(crate) async fn cli_confirmation(events: &mut mpsc::Receiver<V>) -> Result<V> {
    tokio::time::timeout(Duration::from_secs(25), async {
        while let Some(v) = events.recv().await {
            if v["is_error"] == true || v["type"] == "error" {
                bail!("{}", v["result"].as_str().unwrap_or("Cursor CLI 拒绝请求"));
            }
            if matches!(
                text(&v["type"]),
                "assistant" | "thinking" | "tool_call" | "result"
            ) {
                return Ok(v);
            }
        }
        bail!("Cursor CLI 连接已断开")
    })
    .await
    .map_err(|_| anyhow::anyhow!("Cursor CLI 确认超时"))?
}

pub(super) async fn initialize(pipe: &Pipe, info: V) -> Result<&'static str> {
    let init=pipe.call("initialize",json!({"protocolVersion":1,"clientInfo":info,"clientCapabilities":{"_meta":{"parameterizedModelPicker":true},"terminal":false}})).await?;
    Ok(
        if init["agentCapabilities"]["loadSession"] != true
            && !init["agentCapabilities"]["sessionCapabilities"]["resume"].is_null()
        {
            "session/resume"
        } else {
            "session/load"
        },
    )
}
impl Agent {
    pub(super) async fn open_cursor(&mut self, cwd: &Path, native: Option<&str>) -> Result<()> {
        let mut params = json!({"cwd":cwd,"mcpServers":[]});
        if let Some(id) = native {
            params["sessionId"] = json!(id);
        }
        let v = self
            .pipe
            .call(
                if native.is_some() {
                    self.resume_method
                } else {
                    "session/new"
                },
                params,
            )
            .await?;
        self.native = v["sessionId"]
            .as_str()
            .or(native)
            .unwrap_or_default()
            .into();
        self.settings.model = v["models"]["currentModelId"].as_str().map(str::to_owned);
        self.config(&v["configOptions"]);
        Ok(())
    }
    pub fn config(&mut self, options: &V) {
        if !options.is_array() {
            return;
        }
        self.configs = options.clone();
        for option in items(options) {
            match text(&option["category"]) {
                "model" => self.settings.model = option["currentValue"].as_str().map(str::to_owned),
                "thought_level" => {
                    self.settings.thinking = option["currentValue"].as_str().map(str::to_owned)
                }
                _ => {}
            }
        }
    }
    pub(super) async fn configure_cursor(&mut self, field: &str, value: &str) -> Result<()> {
        ensure!(field != "permission");
        let category = if field == "model" {
            "model"
        } else {
            "thought_level"
        };
        if let Some(o) = items(&self.configs)
            .iter()
            .find(|o| o["category"] == category || o["id"] == category)
        {
            let v = self
                .pipe
                .call(
                    "session/set_config_option",
                    json!({"sessionId":self.native,"configId":o["id"],"value":value}),
                )
                .await?;
            self.config(&v["configOptions"]);
            ensure!(
                (if field == "model" {
                    &self.settings.model
                } else {
                    &self.settings.thinking
                })
                .as_deref()
                    == Some(value),
                "Cursor 未确认设置"
            );
            return Ok(());
        }
        ensure!(field == "model", "Cursor 未提供该选项");
        self.pipe
            .call(
                "session/set_model",
                json!({"sessionId":self.native,"modelId":value}),
            )
            .await?;
        self.settings.model = Some(value.into());
        self.settings.thinking = None;
        Ok(())
    }
    pub(super) async fn send_cursor(&mut self, id: &str, input: Vec<V>) -> Result<()> {
        self.pipe
            .acceptance
            .prompt(&self.pipe, &self.native, id, input)
            .await
    }
    pub(super) async fn interrupt_cursor(&self) -> Result<()> {
        self.pipe.write(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":self.native}})).await
    }
}
