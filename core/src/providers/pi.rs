pub(crate) use super::orca_pi_failure::assistant_error;
use super::{events::Event, *};
use serde::Deserialize;

pub(crate) fn block(block: &V) -> Option<(&'static str, String)> {
    use pi_rpc::protocol::ContentBlock;
    match text(&block["type"]) {
        "image" => {
            let mime = text(&block["mimeType"]);
            let data = text(&block["data"]);
            return inline_image(mime, data, 4 * 1024 * 1024).map(|uri| ("image", uri));
        }
        "thinking" if block["redacted"] == true => return None,
        "thinking" if block["thinking"].is_null() => {
            return Some(("thinking", block["text"].as_str()?.into()));
        }
        "text" | "thinking" => (),
        _ => return None,
    }
    match ContentBlock::deserialize(block).ok()? {
        ContentBlock::Text { text, .. } => Some(("assistant", text)),
        ContentBlock::Thinking { thinking, .. } => Some(("thinking", thinking)),
        _ => None,
    }
}

// Orca rpc-messages.ts: stamp, key and the per-message block set.
#[derive(Default)]
pub(crate) struct Messages {
    pub(crate) custom_ordinal: usize,
    seen: std::collections::HashMap<u64, usize>,
    ordinal: usize,
    active: Option<String>,
}

impl Messages {
    pub fn start(&mut self, timestamp: Option<u64>, generation: u64) {
        self.ordinal += 1;
        self.active = Some(
            if let Some(ts) =
                timestamp.filter(|ts| self.seen.len() < 256 || self.seen.contains_key(ts))
            {
                let count = self.seen.entry(ts).or_default();
                let stamp = if *count == 0 {
                    format!("ts:{ts}")
                } else {
                    format!("ts:{ts}:{count}")
                };
                *count += 1;
                stamp
            } else {
                format!("{generation}:{}", self.ordinal)
            },
        );
    }
    pub fn key(&mut self, generation: u64, index: usize, kind: &str) -> String {
        if self.active.is_none() {
            self.start(None, generation);
        }
        let channel = if kind == "thinking" {
            "reasoning"
        } else {
            kind
        };
        format!(
            "message:{}:{index}:{channel}",
            self.active.as_deref().unwrap_or_default()
        )
    }
    pub fn end(&mut self) {
        self.active = None;
    }
}

#[test]
fn missing_index_is_zero_but_invalid_index_is_not() {
    let mut frame = json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"valid"}});
    assert!(matches!(
        event(&frame, |_| None),
        Event::BlockDelta { index: 0, .. }
    ));
    frame["assistantMessageEvent"]["contentIndex"] = json!(-1);
    assert!(matches!(event(&frame, |_| None), Event::Ignore));
}

#[test]
fn redacted_blocks_never_replace_visible_content() {
    let frame = json!({"type":"message_end","message":{"role":"assistant","content":[
        {"type":"thinking","redacted":true,"thinking":"hidden"},
        {"type":"unknown"}, {"type":"text","text":"answer"}
    ]}});
    let Event::MessageEnd(blocks) = event(&frame, |_| None) else {
        panic!()
    };
    assert_eq!(blocks, [(2, "assistant", "answer".to_owned())]);
}

#[test]
fn concurrent_blocks_and_repeated_stamps() {
    let mut m = Messages::default();
    m.start(None, 1);
    for i in 0..160 {
        assert_eq!(
            m.key(1, i, "assistant"),
            format!("message:1:1:{i}:assistant")
        );
    }
    assert_eq!(m.key(1, 0, "assistant"), "message:1:1:0:assistant");
    m.end();
    assert!(m.active.is_none());
    let ts = 1791281821988;
    for suffix in ["", ":1"] {
        m.start(Some(ts), 1);
        assert_eq!(
            m.key(1, 0, "assistant"),
            format!("message:ts:{ts}{suffix}:0:assistant")
        );
        m.end();
    }
    for i in 1..=260 {
        m.start(Some(ts + i), 1);
    }
    m.start(Some(ts), 1);
    assert_eq!(
        m.key(1, 0, "assistant"),
        format!("message:ts:{ts}:2:0:assistant")
    );
}
// Orca rpc-compaction.ts: cancellation clears activity without a failure row.
fn compaction(frame: &V) -> Option<tedr_protocol::timeline::Entry> {
    use tedr_protocol::timeline::Entry;
    let result = &frame["result"];
    let mut row = Entry {
        kind: "compaction".into(),
        ..Default::default()
    };
    if result.is_object() {
        row.text = text(&result["summary"]).into();
        if let (Some(before), Some(after)) = (
            result["tokensBefore"].as_u64(),
            result["estimatedTokensAfter"].as_u64(),
        ) {
            row.name = Some(format!("上下文压缩 · {before} → 约 {after} tokens"));
        }
        if row.text.trim().is_empty() {
            row.kind = "notice".into();
            row.text = row.name.take().unwrap_or_else(|| "已压缩上下文".into());
        }
    } else {
        let error = text(&frame["errorMessage"]);
        if frame["aborted"] == true || error.trim().is_empty() {
            return None;
        }
        row.name = Some("上下文压缩失败".into());
        row.status = Some("failed".into());
        row.text = error.chars().take(512).collect();
    }
    Some(row)
}

#[test]
fn cancelled_compaction_is_not_a_failure() {
    assert!(compaction(&json!({"aborted":true,"errorMessage":"cancelled"})).is_none());
    let error = compaction(&json!({"errorMessage":"unavailable"})).unwrap();
    assert_eq!(error.status.as_deref(), Some("failed"));
    let result =
        compaction(&json!({"result":{"tokensBefore":1200,"estimatedTokensAfter":400}})).unwrap();
    assert_eq!(result.text, "上下文压缩 · 1200 → 约 400 tokens");
}

pub(crate) fn companions<'a>(
    event: &'a V,
    args: &V,
    result: &'a V,
) -> impl Iterator<Item = tedr_protocol::timeline::Entry> + 'a {
    use tedr_protocol::timeline::{ContentBlock, Entry};
    let call = text(&event["toolCallId"]);
    let images = items(&result["content"])
        .iter()
        .enumerate()
        .filter_map(move |(index, b)| {
            if call.is_empty() || b["type"] != "image" {
                return None;
            }
            let (_, image) = block(b)?;
            Some(Entry {
                id: format!("{call}:image:{index}"),
                kind: "image".into(),
                call_id: Some(call.into()),
                image: Some(image),
                blocks: vec![ContentBlock::OutputImage],
                ..Default::default()
            })
        });
    file_change(event, args, &result["details"])
        .into_iter()
        .chain(images)
}

// Orca rpc-messages.fileChange and provider-timeline-replacement-patch (empty old file).
fn file_change(event: &V, args: &V, details: &V) -> Option<tedr_protocol::timeline::Entry> {
    if event["isError"] == true {
        return None;
    }
    let call = event["toolCallId"].as_str()?;
    let path = args["path"]
        .as_str()
        .or(details["path"].as_str())
        .filter(|s| !s.is_empty());
    let patch = match text(&event["toolName"]) {
        "write" if args["content"].is_string() => {
            let path = path?;
            let body = text(&args["content"]);
            if body.encode_utf16().nth(64 * 1024).is_some()
                || body.matches('\n').nth(16 * 1024).is_some()
            {
                return None;
            }
            events::added_file(path, path, body)
        }
        "edit" if !text(&details["patch"]).is_empty() => text(&details["patch"]).to_owned(),
        _ => details["diff"]
            .as_str()
            .filter(|s| !s.is_empty())?
            .to_owned(),
    };
    Some(tedr_protocol::timeline::Entry {
        id: format!("{call}:diff:0"),
        kind: "diff".into(),
        call_id: Some(call.into()),
        name: path.map(str::to_owned),
        text: patch,
        ..Default::default()
    })
}

#[test]
fn write_patch_limits_and_failures() {
    let write = |content: &str, failed: bool| {
        let v = json!({"type":"tool_execution_end","toolName":"write","toolCallId":"w",
            "args":{"path":"a","content":content},"isError":failed});
        let Event::Tool(rows) = event(&v, |_| None) else {
            panic!()
        };
        assert_eq!(
            rows[0].status.as_deref(),
            Some(if failed { "failed" } else { "completed" })
        );
        rows.into_iter().find(|r| r.kind == "diff").map(|r| r.text)
    };
    assert_eq!(write("", false).unwrap(), "--- a\n+++ a\n@@ -0,0 +0,0 @@\n");
    assert_eq!(
        write("a\r\n\n", false).unwrap(),
        "--- a\n+++ a\n@@ -0,0 +1,2 @@\n+a\r\n+\n"
    );
    assert!(write("failed", true).is_none());
    for mut body in ["\u{20000}".repeat(32768), "\n".repeat(16384)] {
        assert!(write(&body, false).is_some());
        body.push('\n');
        assert!(write(&body, false).is_none());
    }
}

pub(super) fn event<'a>(
    v: &V,
    tool: impl FnOnce(&str) -> Option<&'a tedr_protocol::timeline::Entry>,
) -> Event {
    let method = text(&v["type"]);
    match method {
        "extension_ui_request" => Event::interaction(method, &v["id"], v),
        "agent_end" | "agent_settled" if v["willRetry"] != true => {
            Event::Settling(text(&v["error"]).into())
        }
        "agent_start" | "turn_start" => Event::RunResumed {
            starts_run: method == "agent_start",
        },
        "auto_retry_start" | "auto_retry_end" => Event::Retry(method == "auto_retry_start"),
        "auto_compaction_start" | "compaction_start" => Event::CompactionStart,
        "auto_compaction_end" | "compaction_end" => Event::CompactionDone {
            row: compaction(v),
            retry: v["willRetry"] == true,
        },
        "message_start" | "message_update" | "message_end"
            if matches!(text(&v["message"]["role"]), "custom" | "hookMessage") =>
        {
            if method == "message_end" && v["message"]["display"] == true {
                Event::Notice(crate::history::content(&v["message"]["content"]))
            } else {
                Event::Ignore
            }
        }
        "message_update" => {
            use pi_rpc::protocol::v1_10::AssistantEvent::*;
            let mut x = &v["assistantMessageEvent"];
            let mut normalized;
            if x.is_object() && x.get("contentIndex").is_none() {
                normalized = x.clone();
                normalized["contentIndex"] = json!(0);
                x = &normalized;
            }
            match pi_rpc::protocol::v1_10::AssistantEvent::deserialize(x) {
                Ok(TextDelta {
                    content_index,
                    delta,
                }) => Event::BlockDelta {
                    index: content_index as usize,
                    kind: "assistant",
                    text: delta,
                },
                Ok(ThinkingDelta {
                    content_index,
                    delta,
                }) => Event::BlockDelta {
                    index: content_index as usize,
                    kind: "thinking",
                    text: delta,
                },
                Ok(TextEnd {
                    content_index,
                    content,
                }) => Event::BlockEnd {
                    index: content_index as usize,
                    kind: "assistant",
                    body: content,
                },
                Ok(ThinkingEnd {
                    content_index,
                    content,
                }) => Event::BlockEnd {
                    index: content_index as usize,
                    kind: "thinking",
                    body: content,
                },
                _ => Event::Ignore,
            }
        }
        "message_start" if v["message"]["role"] == "user" => v["message"]["timestamp"]
            .as_u64()
            .map_or(Event::Boundary, |ts| Event::Receipt(format!("pi:{ts}"))),
        "message_start" if v["message"]["role"] == "assistant" || v["message"].is_null() => {
            Event::MessageStart(v["message"]["timestamp"].as_u64())
        }
        "message_end"
            if v["message"]["role"] == "assistant" && v["message"]["content"].is_string() =>
        {
            Event::MessageEnd(vec![(
                0,
                "assistant",
                text(&v["message"]["content"]).into(),
            )])
        }
        "message_end" if v["message"]["role"] == "assistant" => Event::MessageEnd(
            items(&v["message"]["content"])
                .iter()
                .enumerate()
                .filter_map(|(i, b)| block(b).map(|(kind, body)| (i, kind, body)))
                .collect(),
        ),
        "message_start" | "message_end" | "turn_end" => Event::Boundary,
        "tool_execution_start" | "tool_execution_update" | "tool_execution_end" => {
            let mut event = Event::tool(method, v);
            if method == "tool_execution_end"
                && let Event::Tool(rows) = &mut event
            {
                let previous =
                    if v["args"].is_null() && matches!(text(&v["toolName"]), "edit" | "write") {
                        tool(text(&v["toolCallId"]))
                            .and_then(|row| serde_json::from_str(row.detail_text()).ok())
                    } else {
                        None
                    };
                rows.extend(companions(
                    v,
                    previous.as_ref().unwrap_or(&v["args"]),
                    &v["result"],
                ));
            }
            event
        }
        _ => Event::Ignore,
    }
}

fn handled(result: V) -> bool {
    use pi_rpc::protocol::{Disposition, PromptDisposition};
    serde_json::from_value::<Disposition<PromptDisposition>>(result)
        .is_ok_and(|reply| reply.disposition == PromptDisposition::Handled)
}

#[test]
fn only_confirmed_handled_input_finishes_without_streaming() {
    assert!(handled(json!({"disposition":"handled","extra":true})));
    for reply in [
        json!({"disposition":"queued"}),
        json!({"disposition":"started"}),
        json!({"disposition":"unknown"}),
        json!({}),
        V::Null,
    ] {
        assert!(!handled(reply));
    }
}

impl Agent {
    pub(crate) async fn pi_idle(pipe: &Pipe) -> Result<bool> {
        for attempt in 0..3 {
            match pipe
                .call("pi:get_state", json!({}))
                .await
                .and_then(|state| {
                    let streaming = state["isStreaming"].as_bool();
                    let compacting = state["isCompacting"].as_bool();
                    let pending = state.get("pendingMessageCount").map_or(Some(0), V::as_u64);
                    ensure!(
                        streaming.is_some() && compacting.is_some() && pending.is_some(),
                        "Pi 空闲状态无效"
                    );
                    Ok(streaming == Some(false) && compacting == Some(false) && pending == Some(0))
                }) {
                Ok(idle) => return Ok(idle),
                Err(e) if attempt == 2 => return Err(e),
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
        unreachable!()
    }
    pub(super) async fn open_pi(&mut self, native: Option<&str>) -> Result<()> {
        let result = if let Some(id) = native {
            self.pipe
                .call("pi:switch_session", json!({"sessionPath":id}))
                .await?
        } else {
            self.pipe.call("pi:new_session", json!({})).await?
        };
        ensure!(result["cancelled"] != true, "Pi 取消切换");
        self.pi_state().await?;
        Ok(())
    }
    async fn pi_state(&mut self) -> Result<()> {
        let v = self.pipe.call("pi:get_state", json!({})).await?;
        let path = text(&v["sessionFile"]);
        ensure!(
            self.native.is_empty() || self.native == path,
            "Pi 会话已改变"
        );
        self.native = path.into();
        self.path = Some(path.into());
        let model = &v["model"];
        self.settings.model = model["id"]
            .as_str()
            .zip(model["provider"].as_str())
            .map(|(id, p)| format!("{p}/{id}"));
        self.settings.thinking = v["thinkingLevel"].as_str().map(str::to_owned);
        Ok(())
    }
    pub(super) async fn configure_pi(&mut self, field: &str, value: &str) -> Result<()> {
        if field == "model" {
            let (provider, id) = value
                .split_once('/')
                .ok_or_else(|| anyhow::anyhow!("Pi 需要 provider/modelId"))?;
            self.pipe
                .call("pi:set_model", json!({"provider":provider,"modelId":id}))
                .await?;
        } else {
            ensure!(field == "thinking");
            self.pipe
                .call("pi:set_thinking_level", json!({"level":value}))
                .await?;
        }
        self.pi_state().await?;
        ensure!(
            (if field == "model" {
                &self.settings.model
            } else {
                &self.settings.thinking
            })
            .as_deref()
                == Some(value),
            "Pi 未确认设置"
        );
        Ok(())
    }
    pub(super) async fn send_pi(&self, message: &str, images: Vec<V>, steer: bool) -> Result<bool> {
        let method = if steer { "pi:steer" } else { "pi:prompt" };
        let result = self
            .pipe
            .call(method, json!({"message":message,"images":images}))
            .await?;
        Ok(handled(result))
    }
    pub(super) async fn interrupt_pi(&self) -> Result<()> {
        self.pipe.call("pi:abort", json!({})).await?;
        Ok(())
    }
}
