use super::events::Event;
use super::*;
use crate::error::AgentError;
use agent_client_protocol::{JsonRpcMessage, schema::ProtocolVersion, v1::schema as acp};
use serde::Deserialize;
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
        use acp::StopReason::*;
        if let Some(error) = v.get("error").filter(|v| !v.is_null()) {
            return Event::completed(error["message"].as_str().unwrap_or("Cursor 请求失败"));
        }
        return match acp::PromptResponse::deserialize(&v["result"]).map(|r| r.stop_reason) {
            Ok(Cancelled) => Event::Completed {
                interrupted: true,
                error: String::new(),
            },
            Ok(MaxTokens) => Event::completed("已达到输出长度上限"),
            Ok(MaxTurnRequests) => Event::completed("已达到本轮请求上限"),
            Ok(Refusal) => Event::completed("模型拒绝了本次请求"),
            Ok(EndTurn) => Event::completed(""),
            _ => Event::completed("Cursor 未确认结束原因"),
        };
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
    update(p)
}

pub(super) fn update(p: &V) -> Event {
    use acp::SessionUpdate::*;
    let u = &p["update"];
    match text(&u["sessionUpdate"]) {
        "user_message_chunk" => return u["prompt_id"].as_str().or(p["_meta"]["promptId"].as_str())
            .filter(|s| !s.is_empty()).map_or(Event::Ignore, |id| Event::Receipt(id.into())),
        "config_option_update" => return Event::Config(u["configOptions"].clone()),
        "tool_call" | "tool_call_update" => return Event::tool("session/update", u),
        _ => {}
    }
    let normalized;
    let u = if matches!(text(&u["sessionUpdate"]), "plan" | "plan_update") {
        normalized = normalize_plan(u.clone());
        &normalized
    } else {
        u
    };
    match acp::SessionUpdate::deserialize(u) {
        Ok(UsageUpdate(usage)) => Event::Usage(tedr_protocol::Usage {
            used: usage.used as f64,
            limit: usage.size as f64,
        }),
        Ok(Plan(p)) => plan(None, p.entries, String::new()),
        Ok(PlanRemoved(p)) => plan(Some(p.plan_id), Vec::new(), String::new()),
        Ok(PlanUpdate(p)) => match p.plan {
            acp::PlanUpdateContent::Items(p) => plan(Some(p.plan_id), p.entries, String::new()),
            acp::PlanUpdateContent::Markdown(p) => plan(Some(p.plan_id), Vec::new(), p.content),
            _ => Event::Ignore,
        },
        Ok(AgentThoughtChunk(c)) => chunk(c, true, p),
        Ok(AgentMessageChunk(c)) => chunk(c, false, p),
        _ => Event::Ignore,
    }
}

fn chunk(c: acp::ContentChunk, thinking: bool, p: &V) -> Event {
    let id = c.message_id.map(|id| id.to_string()).unwrap_or_default();
    let content = &p["update"]["content"];
    match c.content {
        acp::ContentBlock::Text(t) => Event::delta(thinking, &t.text, &id),
        _ if thinking => Event::Ignore,
        _ if content["resource"]["text"].is_string() => Event::delta(false,text(&content["resource"]["text"]),&id),
        _ => media(content).map_or(Event::Ignore, |mut entry| {
            entry.turn.item_id = (!id.is_empty()).then_some(id);
            entry.id = p["_meta"]["eventId"].as_str().filter(|s| !s.is_empty()).map(str::to_owned)
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            Event::Media(entry)
        }),
    }
}

pub(super) fn replay_chunk(p:&V) -> Event {
    let u = &p["update"];
    if u["sessionUpdate"] == "user_message_chunk" {
        if let Some(display) = u["content"]["_meta"]["displayText"].as_str() {
            return Event::delta(false, display, text(&u["messageId"]));
        }
        return acp::ContentChunk::deserialize(u).map_or(Event::Ignore, |c| chunk(c,false,p));
    }
    update(p)
}

// Cursor omits priority and sometimes status on historical step lists.
fn normalize_plan(mut raw: V) -> V {
    let data = if raw["sessionUpdate"] == "plan_update" {
        &mut raw["plan"]
    } else {
        &mut raw
    };
    if let Some(entries) = data.get_mut("entries").and_then(V::as_array_mut) {
        for step in entries.iter_mut().filter_map(V::as_object_mut) {
            step.entry("priority").or_insert_with(|| json!("medium"));
            step.entry("status").or_insert_with(|| json!("pending"));
        }
    }
    raw
}

fn plan(id: Option<acp::PlanId>, entries: Vec<acp::PlanEntry>, body: String) -> Event {
    use tedr_protocol::timeline::{ContentBlock, Entry, StepState};
    let item = match id {
        Some(id) if id.0.trim().is_empty() => return Event::Ignore,
        Some(id) => format!("named:{}", id.0.trim()),
        None => "steps".to_owned(),
    };
    let mut row = Entry {
        id: format!("plan:{item}"),
        kind: "plan".into(),
        text: body,
        ..Default::default()
    };
    row.turn.item_id = Some(item);
    row.blocks = entries
        .into_iter()
        .filter(|e| !e.content.trim().is_empty())
        .map(|e| ContentBlock::PlanStep {
            title: e.content,
            state: match e.status {
                acp::PlanEntryStatus::Completed => StepState::Completed,
                acp::PlanEntryStatus::InProgress => StepState::InProgress,
                _ => StepState::Pending,
            },
        })
        .collect();
    if !row.blocks.is_empty() {
        row.text = "计划步骤".into();
    }
    if row.text.trim().is_empty() {
        row.status = Some("removed".into());
    }
    Event::Tool(vec![row])
}

#[test]
fn named_plan_replaces_and_clears_same_item() {
    for (op, title) in [
        ("plan_update", "one"),
        ("plan_update", "two"),
        ("plan_removed", ""),
    ] {
        let v = json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":op,"planId":"a","plan":{"type":"items","planId":"a","entries":[{"content":title}]}}}});
        let Event::Tool(mut rows) = event(&v, "s", "t") else {
            panic!("expected plan")
        };
        let row = rows.remove(0);
        assert_eq!(row.turn.item_id.as_deref(), Some("named:a"));
        let blocks = row.blocks;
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
        input: Vec<acp::ContentBlock>,
        stop: &tokio::sync::Notify,
    ) -> Result<()> {
        let params = acp::PromptRequest::new(native.to_owned(), input);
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
            pipe.write(json!({"jsonrpc":"2.0","method":params.method(),"id":id,"params":params}))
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

async fn request(
    pipe: &Pipe,
    req: impl agent_client_protocol::JsonRpcRequest + serde::Serialize,
) -> Result<V> {
    pipe.call(req.method(), serde_json::to_value(&req)?).await
}

pub(super) async fn initialize(pipe: &Pipe, info: V) -> Result<&'static str> {
    let caps = acp::ClientCapabilities::new()
        .plan(acp::PlanCapabilities::new())
        .meta(serde_json::Map::from_iter([(
            "parameterizedModelPicker".into(),
            json!(true),
        )]));
    let req = acp::InitializeRequest::new(ProtocolVersion::V1)
        .client_info(acp::Implementation::deserialize(info)?)
        .client_capabilities(caps);
    let init = acp::InitializeResponse::deserialize(request(pipe, req).await?)?;
    ensure!(
        init.protocol_version == ProtocolVersion::V1,
        "Cursor ACP 协议版本不匹配"
    );
    let caps = init.agent_capabilities;
    Ok(if caps.load_session {
        "session/load"
    } else if caps.session_capabilities.resume.is_some() {
        "session/resume"
    } else {
        ""
    })
}
impl Agent {
    pub(super) async fn open_cursor(&mut self, cwd: &Path, native: Option<&str>) -> Result<()> {
        let v = match (native, self.resume_method) {
            (None, _) => request(&self.pipe, acp::NewSessionRequest::new(cwd)).await?,
            (Some(id), "session/load") => {
                request(&self.pipe, acp::LoadSessionRequest::new(id.to_owned(), cwd)).await?
            }
            (Some(id), "session/resume") => {
                request(
                    &self.pipe,
                    acp::ResumeSessionRequest::new(id.to_owned(), cwd),
                )
                .await?
            }
            _ => bail!("Cursor 未声明会话恢复能力"),
        };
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
            match option["category"].as_str().unwrap_or(text(&option["id"])) {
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
        let response = if let Some(option) = items(&self.configs).iter()
            .find(|o| o["category"] == category || o["id"] == category) {
            request(&self.pipe, acp::SetSessionConfigOptionRequest::new(
                self.native.clone(), text(&option["id"]).to_owned(), acp::SessionConfigValueId::new(value),
            )).await?
        } else {
            ensure!(field == "model", "Cursor 未提供该选项");
            self.pipe.call("session/set_model", json!({"sessionId":self.native,"modelId":value})).await?
        };
        let options = &response["configOptions"];
        let current = items(options).iter().find(|o| o["category"] == category || o["id"] == category)
            .and_then(|o| o["currentValue"].as_str()).or_else(|| {
                (field == "model").then(|| response["models"]["currentModelId"].as_str()
                    .or(response["currentModelId"].as_str())).flatten()
            });
        ensure!(current == Some(value), "Cursor 未确认设置");
        if field == "model" {
            self.settings.model = current.map(str::to_owned);
            self.settings.thinking = None;
        }
        self.config(options);
        Ok(())
    }
    pub(super) async fn send_cursor(
        &mut self,
        id: &str,
        input: Vec<acp::ContentBlock>,
        stop: &tokio::sync::Notify,
    ) -> Result<()> {
        self.pipe
            .acceptance
            .prompt(&self.pipe, &self.native, id, input, stop)
            .await
    }
    pub(super) async fn interrupt_cursor(&self) -> Result<()> {
        let cancel = acp::CancelNotification::new(self.native.clone());
        self.pipe
            .write(json!({"jsonrpc":"2.0","method":cancel.method(),"params":cancel}))
            .await
    }
}
