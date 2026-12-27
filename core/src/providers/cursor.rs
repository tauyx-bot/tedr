use super::events::Event;
use super::*;
use crate::error::AgentError;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

pub(super) fn media(content: &V) -> Option<tedr_protocol::timeline::Entry> {
    use tedr_protocol::timeline::{ContentBlock, Entry};
    match text(&content["type"]) {
        "image" => {
            let mime = text(&content["mimeType"]);
            let data = text(&content["data"]);
            if !matches!(mime, "image/png" | "image/jpeg" | "image/webp")
                || data.is_empty()
                || data.len() > 8 * 1024 * 1024
            {
                return None;
            }
            Some(Entry {
                kind: "image".into(),
                blocks: vec![ContentBlock::OutputImage],
                image: Some(format!("data:{mime};base64,{data}")),
                ..Default::default()
            })
        }
        "resource_link" | "resource" => {
            let link = if content["type"] == "resource" {
                &content["resource"]
            } else {
                content
            };
            if link["text"].is_string() {
                return None;
            }
            let uri = link["uri"].as_str()?.to_owned();
            let name = link["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("资源")
                .to_owned();
            Some(Entry {
                kind: "resource".into(),
                text: name.clone(),
                blocks: vec![ContentBlock::Resource { name, uri }],
                ..Default::default()
            })
        }
        _ => None,
    }
}

// Orca cursor-dialect.ts + acp-reply-notice-failure.ts: only an entire notice chunk counts.
#[derive(Default)]
pub(crate) struct ReplyNotice(Option<String>);
impl ReplyNotice {
    pub fn observe(&mut self, update: &V, event: Event) -> Event {
        match event {
            Event::Delta {
                kind: "assistant",
                ref text,
                ..
            } if update["content"]["type"] == "text" && !text.is_empty() => {
                let transport = text
                    .strip_prefix("\n\nError: RetriableError: ")
                    .is_some_and(|s| !s.is_empty() && !s.contains('\n'));
                if transport
                    || matches!(
                        text.as_str(),
                        "\n\nUpgrade your plan to continue"
                            | "\n\nAdd a payment method to continue"
                    )
                {
                    self.0 = Some(text.trim().into());
                    return Event::Ignore;
                }
                self.0 = None;
            }
            Event::Completed {
                interrupted: false,
                ref error,
            } if error.is_empty() => {
                if let Some(reason) = self.0.take() {
                    return Event::completed(&reason);
                }
            }
            _ => {}
        }
        event
    }
}

#[test]
fn transport_notice_after_work_or_recovery() {
    let error = "\n\nError: RetriableError: [unavailable] upstream connect error";
    for (chunk, recover, failed) in [
        (error, false, true),
        (error, true, false),
        ("Error: RetriableError: example", false, false),
        ("\n\nError: RetriableError: test\n(quoted)", false, false),
    ] {
        let mut state = ReplyNotice::default();
        let u = json!({"content":{"type":"text"}});
        state.observe(&u, Event::delta(false, "Writing", ""));
        state.observe(&u, Event::Tool(vec![]));
        state.observe(&u, Event::delta(false, chunk, ""));
        if recover {
            state.observe(&u, Event::delta(false, "Recovered.", ""));
        }
        assert_eq!(
            matches!(state.observe(&V::Null,Event::completed("")),Event::Completed{error,..} if !error.is_empty()),
            failed
        );
    }
}

pub(super) fn event(v: &V, native: &str, request: &str) -> Event {
    let p = &v["params"];
    if p["sessionId"].as_str().is_some_and(|id| id != native) {
        return Event::Ignore;
    }
    let method = text(&v["method"]);
    if method.is_empty() && v["id"] == request {
        match text(&v["result"]["stopReason"]) {
            "cancelled" => {
                return Event::Completed {
                    interrupted: true,
                    error: String::new(),
                };
            }
            "max_tokens" => return Event::completed("已达到输出长度上限"),
            "max_turn_requests" => return Event::completed("已达到本轮请求上限"),
            "refusal" => return Event::completed("模型拒绝了本次请求"),
            _ => {}
        }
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
        "plan" | "plan_update" | "plan_removed" => {
            let (item, entries) = if u["sessionUpdate"] == "plan" {
                ("steps".to_string(), items(&u["entries"]))
            } else {
                let removed = u["sessionUpdate"] == "plan_removed";
                let plan = if removed { u } else { &u["plan"] };
                let id = text(&plan["planId"]).trim();
                if id.is_empty() {
                    return Event::Ignore;
                }
                let entries = if !removed && plan["type"] == "items" {
                    items(&plan["entries"])
                } else {
                    &[]
                };
                (format!("named:{id}"), entries)
            };
            use tedr_protocol::timeline::{ContentBlock, StepState};
            Event::Steps {
                item,
                blocks: entries
                    .iter()
                    .filter(|e| !text(&e["content"]).trim().is_empty())
                    .filter_map(|e| {
                        let state = match text(&e["status"]) {
                            "completed" => StepState::Completed,
                            "in_progress" => StepState::InProgress,
                            _ => StepState::Pending,
                        };
                        Some(ContentBlock::PlanStep {
                            title: e["content"].as_str()?.into(),
                            state,
                        })
                    })
                    .collect(),
            }
        }
        "agent_message_chunk" if u["content"]["type"] != "text" => {
            let content = &u["content"];
            if let Some(mut entry) = media(content) {
                entry.turn.item_id = u["messageId"].as_str().map(str::to_owned);
                entry.id = p["_meta"]["eventId"]
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                Event::Media(entry)
            } else if content["type"] == "resource" && content["resource"]["text"].is_string() {
                Event::delta(
                    false,
                    text(&content["resource"]["text"]),
                    text(&u["messageId"]),
                )
            } else {
                Event::Ignore
            }
        }
        "agent_message_chunk" | "agent_thought_chunk" => Event::delta(
            u["sessionUpdate"] == "agent_thought_chunk",
            text(&u["content"]["text"]),
            text(&u["messageId"]),
        ),
        "tool_call" | "tool_call_update" => Event::tool(method, u),
        _ => Event::Ignore,
    }
}

#[test]
fn named_plan_replaces_and_clears_same_item() {
    for (op, title) in [
        ("plan_update", "one"),
        ("plan_update", "two"),
        ("plan_removed", ""),
    ] {
        let v = json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":op,"planId":"a","plan":{"type":"items","planId":"a","entries":[{"content":title}]}}}});
        let Event::Steps { item, blocks } = event(&v, "s", "t") else {
            panic!("expected plan")
        };
        assert_eq!(item, "named:a");
        assert_eq!(blocks.is_empty(), title.is_empty());
        if !title.is_empty() {
            assert!(
                matches!(&blocks[0],tedr_protocol::timeline::ContentBlock::PlanStep{title:t,..} if t==title)
            );
        }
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
    pub async fn prompt(
        &self,
        pipe: &Pipe,
        native: &str,
        id: &str,
        input: Vec<V>,
        stop: &tokio::sync::Notify,
    ) -> Result<()> {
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
            tokio::select! {
                accepted = wait => accepted.map_err(|_| AgentError::Disconnected)?,
                _ = stop.notified() => Ok(()),
            }
        })
        .await;
        self.close();
        result.map_err(|_| AgentError::Timeout)?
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
                    Err(AgentError::reply(message).into())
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
    pub(super) async fn send_cursor(
        &mut self,
        id: &str,
        input: Vec<V>,
        stop: &tokio::sync::Notify,
    ) -> Result<()> {
        self.pipe
            .acceptance
            .prompt(&self.pipe, &self.native, id, input, stop)
            .await
    }
    pub(super) async fn interrupt_cursor(&self) -> Result<()> {
        self.pipe.write(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":self.native}})).await
    }
}
