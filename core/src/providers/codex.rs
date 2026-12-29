use super::{events::Event, *};
use crate::error::AgentError;

pub(crate) fn turn_error(error: &V) -> &str {
    error["message"]
        .as_str()
        .or_else(|| error.as_str())
        .filter(|message| !message.trim().is_empty())
        .unwrap_or("Codex 请求失败")
}

pub(crate) fn command(it: &V, call: &str, status: &str) -> Vec<tedr_protocol::timeline::Entry> {
    let command = match items(&it["command"]) {
        [_, .., flag, script]
            if matches!(text(flag), "-c" | "-lc" | "-Command" | "-command" | "/c") =>
        {
            text(script).to_owned()
        }
        _ => events::command_text(&it["command"]).unwrap_or_default(),
    };
    let exit = it["exitCode"].as_i64().or(it["exit_code"].as_i64());
    let output = it["aggregatedOutput"]
        .as_str()
        .unwrap_or(text(&it["aggregated_output"]));
    let status = events::tool_status(status, exit, it["isError"] == true);
    let tool = events::tool_call(call, "commandExecution", command, status, None, exit);
    events::tool_entries(tool, output.into())
}

// Orca codex-item-result-readers and codex-rollout-item-projection.
pub(crate) fn reasoning(item: &V) -> String {
    ["text", "summary_text", "summary", "raw_content", "content"]
        .iter()
        .find_map(|key| {
            let field = &item[*key];
            if let Some(s) = field.as_str() {
                return (!s.is_empty()).then(|| s.to_owned());
            }
            let parts = field
                .as_array()?
                .iter()
                .filter_map(|p| p.as_str().or(p["text"].as_str()))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>();
            (!parts.is_empty()).then(|| parts.join("\n"))
        })
        .unwrap_or_default()
}

// Orca bab3c9a4 codex-structured-journal-compactions.ts. One Agent owns one
// thread, and the transport filters notifications for older turns.
#[derive(Default)]
pub(super) struct Activity {
    helpers: orca_codex_helpers::Helpers,
    draft: Option<String>,
    retired: std::collections::HashSet<String>,
    closed: std::collections::HashSet<String>,
    asynchronous: std::collections::HashSet<String>,
    usage: Option<(u64, Option<u64>)>,
    before: Option<u64>,
    after: Option<u64>,
    running: bool,
    completed: bool,
    canonical: bool,
}

impl Activity {
    pub(super) fn decode(&mut self, v: &V, native: &str, turn: &str) -> Event {
        let decoded = event(v, native, turn);
        if matches!(decoded, Event::Ignore) {
            return decoded;
        }
        let item = &v["params"]["item"];
        let id = item["id"].as_str().or(v["params"]["itemId"].as_str());
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            if v["method"] == "item/completed" {
                // A corrected snapshot can update its row, never retire a newer draft.
                if !self.closed.insert(id.to_owned()) && matches!(decoded, Event::TextItem { .. }) {
                    return if self.retired.contains(id) {
                        Event::Ignore
                    } else {
                        decoded
                    };
                }
            } else if self.closed.contains(id)
                && (v["method"] == "item/started" || matches!(decoded, Event::Delta { .. }))
            {
                return Event::Ignore;
            }
        }
        if matches!(decoded, Event::Boundary) && item["type"] == "userMessage" {
            let body = item["text"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| crate::history::content(&item["content"]));
            if let Some(rows) = self.helpers.notification(&body) {
                return if turn.is_empty() || rows.is_empty() {
                    Event::Ignore
                } else {
                    Event::Tool(rows)
                };
            }
        }
        if item["type"] == "collabAgentToolCall" && matches!(decoded, Event::Tool(_)) {
            self.draft = None;
            let rows = self.helpers.call(item, v["method"] == "item/started", turn);
            return if rows.is_empty() {
                Event::Ignore
            } else {
                Event::Tool(rows)
            };
        }
        if item["type"] == "agentMessage" && item["delivery"] == "async" {
            self.asynchronous.insert(text(&item["id"]).into());
        }
        // Orca codex-open-text-items: a new attempt supersedes an open reply
        // only when it actually writes. Steer and async delivery are fences.
        let output = match &decoded {
            Event::TextItem {
                kind: "assistant",
                item,
                body,
                ..
            } => Some((item, body, true)),
            Event::Delta {
                item,
                kind: "assistant",
                text,
            } => Some((item, text, false)),
            _ => None,
        };
        if let Some((id, body, closed)) = output {
            if self.retired.contains(id) {
                return Event::Ignore;
            }
            if !id.is_empty() && !body.is_empty() && !self.asynchronous.contains(id) {
                let previous = self.draft.take();
                if !closed {
                    self.draft = Some(id.clone());
                }
                if let Some(old) = previous
                    && old != *id
                    && !continues(&old, id)
                    && !continues(id, &old)
                {
                    self.retired.insert(old.clone());
                    return Event::ReplaceDraft {
                        old,
                        item: id.clone(),
                        body: body.clone(),
                        closed,
                        phase: match decoded {
                            Event::TextItem { phase, .. } => phase,
                            _ => Default::default(),
                        },
                    };
                }
            }
        }
        match &decoded {
            Event::Boundary | Event::Tool(_) => self.draft = None,
            Event::Usage(_) => {
                let usage = &v["params"]["tokenUsage"];
                if let Some(used) = usage["last"]["totalTokens"].as_u64().filter(|n| *n > 0) {
                    let spent = usage["total"]["totalTokens"].as_u64();
                    if self.running {
                        self.after = self
                            .usage
                            .is_none_or(|(_, old)| old == spent)
                            .then_some(used);
                    }
                    self.usage = Some((used, spent));
                }
            }
            Event::CompactionStart => {
                if self.completed || self.running {
                    return Event::Ignore;
                }
                self.running = true;
                self.before = self.usage.map(|(used, _)| used);
            }
            Event::CompactionDone { .. } => {
                let canonical = v["method"] == "item/completed";
                if turn.is_empty() || self.canonical || (self.completed && !canonical) {
                    return Event::Ignore;
                }
                self.running = false;
                self.completed = true;
                self.canonical = canonical;
                let text = match (self.before, self.after) {
                    (Some(before), Some(after)) => {
                        format!("上下文压缩 · {before} → {after} tokens")
                    }
                    (Some(before), None) => format!("已压缩上下文 · 压缩前 {before} tokens"),
                    (None, Some(after)) => format!("已压缩上下文 · 压缩后 {after} tokens"),
                    _ => "已压缩上下文".into(),
                };
                let row = tedr_protocol::timeline::Entry {
                    id: format!("codex:compaction:{turn}"),
                    kind: "notice".into(),
                    text,
                    ..Default::default()
                };
                return Event::CompactionDone {
                    row: Some(row),
                    retry: false,
                };
            }
            _ => {}
        }
        decoded
    }
}
fn continues(relay: &str, id: &str) -> bool {
    let mut fields = relay.splitn(4, ':');
    fields.next() == Some("relay")
        && fields.next().is_some_and(|s| !s.is_empty())
        && fields
            .next()
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
        && fields.next() == Some(id)
}

#[test]
fn only_explicit_empty_plan_text_can_remove_a_draft() {
    let mut frame =
        json!({"method":"item/completed","params":{"item":{"type":"plan","id":"steps"}}});
    assert!(matches!(event(&frame, "s", "t"), Event::Ignore));
    for malformed in [V::Null, json!([])] {
        frame["params"]["item"]["text"] = malformed;
        assert!(matches!(event(&frame, "s", "t"), Event::Ignore));
    }
    frame["params"]["item"]["text"] = json!("");
    assert!(matches!(event(&frame, "s", "t"), Event::TextItem { body, .. } if body.is_empty()));
}

#[test]
fn terminal_frames_cannot_reopen_items_or_claim_success() {
    let mut activity = Activity::default();
    for kind in ["plan", "agentMessage", "commandExecution"] {
        let mut frame = json!({"method":"item/completed","params":{"turnId":"t","item":{"type":kind,"id":kind,"text":"done"}}});
        activity.decode(&frame, "s", "t");
        frame["method"] = json!("item/started");
        assert!(
            matches!(activity.decode(&frame, "s", "t"), Event::Ignore),
            "{kind}"
        );
    }
    for status in ["inProgress", "unknown", ""] {
        let frame = json!({"method":"turn/completed","params":{"threadId":"s","turn":{"id":"t","status":status,"items":[]}}});
        assert!(
            matches!(activity.decode(&frame, "s", "t"), Event::Completed {error,..} if !error.is_empty())
        );
    }
}

#[test]
fn closed_snapshot_does_not_supersede_new_draft() {
    let mut activity = Activity::default();
    let frame = json!({"method":"item/completed","params":{"item":{"type":"agentMessage","id":"done","text":"prior"}}});
    let delta =
        json!({"method":"item/agentMessage/delta","params":{"itemId":"draft","delta":"next"}});
    activity.decode(&frame, "s", "t");
    activity.decode(&delta, "s", "t");
    assert!(matches!(
        activity.decode(&frame, "s", "t"),
        Event::TextItem { .. }
    ));
    assert_eq!(activity.draft.as_deref(), Some("draft"));
}

#[test]
fn compaction_excludes_summarizer_spend_and_keeps_legacy_sizes() {
    let mut activity = Activity::default();
    let usage = |used, spent| json!({"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"last":{"totalTokens":used},"total":{"totalTokens":spent}}}});
    activity.decode(&usage(800, 900), "s", "t");
    activity.decode(
        &json!({"method":"item/started","params":{"item":{"type":"contextCompaction"}}}),
        "s",
        "t",
    );
    activity.decode(&usage(1200, 2100), "s", "t");
    let canonical =
        json!({"method":"item/completed","params":{"item":{"type":"contextCompaction"}}});
    for frame in [json!({"method":"thread/compacted"}), canonical.clone()] {
        let Event::CompactionDone { row: Some(row), .. } = activity.decode(&frame, "s", "t") else {
            panic!()
        };
        assert_eq!(row.text, "已压缩上下文 · 压缩前 800 tokens");
        assert_eq!(row.id, "codex:compaction:t");
    }
    assert!(matches!(
        activity.decode(&canonical, "s", "t"),
        Event::Ignore
    ));
}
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
        "item/started" | "item/completed" if p["item"]["type"] == "userMessage" => Event::Boundary,
        "error" if p["willRetry"] == true => Event::Retry(true),
        "item/started" if p["item"]["type"] == "contextCompaction" => Event::CompactionStart,
        "thread/compacted" => Event::CompactionDone {
            row: None,
            retry: false,
        },
        "item/completed" if p["item"]["type"] == "contextCompaction" => Event::CompactionDone {
            row: None,
            retry: false,
        },
        "item/started" | "item/completed" if p["item"]["type"] == "imageGeneration" => {
            orca_codex_image::generation(&p["item"]).map_or(Event::Ignore, Event::Media)
        }
        "turn/completed" => {
            // App Server v2 TurnStatus: inProgress is not a terminal acknowledgement.
            use tedr_protocol::timeline::TurnStatus::*;
            let status = serde::Deserialize::deserialize(&p["turn"]["status"]);
            let error = &p["turn"]["error"];
            Event::Completed {
                interrupted: matches!(status, Ok(Interrupted)),
                error: match status {
                    Ok(Interrupted) => String::new(),
                    Ok(Failed) => turn_error(error).into(),
                    _ if !error.is_null() => turn_error(error).into(),
                    Ok(Completed) => String::new(),
                    _ => "Codex 未确认结束状态".into(),
                },
            }
        }
        "thread/tokenUsage/updated" => {
            let u = &p["tokenUsage"];
            Event::Usage(tedr_protocol::Usage {
                used: u["last"]["totalTokens"].as_f64().unwrap_or_default(),
                limit: u["modelContextWindow"].as_f64().unwrap_or_default(),
            })
        }
        "item/agentMessage/delta" => Event::delta(false, text(&p["delta"]), text(&p["itemId"])),
        "item/plan/delta" => Event::Delta {
            kind: "plan",
            item: text(&p["itemId"]).into(),
            text: text(&p["delta"]).into(),
        },
        "item/started" | "item/completed" if p["item"]["type"] == "plan" => {
            match p["item"]["text"].as_str() {
                Some(body) if !body.is_empty() || method == "item/completed" => Event::TextItem {
                    kind: "plan",
                    phase: Default::default(),
                    item: text(&p["item"]["id"]).into(),
                    body: body.into(),
                },
                _ => Event::Ignore,
            }
        }
        "item/completed" if p["item"]["type"] == "reasoning" => Event::TextItem {
            kind: "thinking",
            phase: Default::default(),
            item: text(&p["item"]["id"]).into(),
            body: reasoning(&p["item"]),
        },
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
            Event::delta(true, text(&p["delta"]), text(&p["itemId"]))
        }
        "item/started" | "item/completed" if p["item"]["type"] == "agentMessage" => {
            let it = &p["item"];
            Event::TextItem {
                kind: "assistant",
                item: text(&it["id"]).into(),
                phase: serde::Deserialize::deserialize(&it["phase"]).unwrap_or_default(),
                body: if method == "item/completed" {
                    it["text"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| crate::history::content(&it["content"]))
                } else {
                    String::new()
                },
            }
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
                    if matches!(
                        AgentError::of(&e),
                        Some(AgentError::Closing | AgentError::Occupied)
                    ) =>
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
        self.path = result["thread"]["path"].as_str().map(Into::into);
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
        self.turn = v["turn"]["id"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or(AgentError::Unconfirmed)?
            .into();
        self.codex_activity = Activity {
            helpers: std::mem::take(&mut self.codex_activity.helpers),
            usage: self.codex_activity.usage,
            ..Default::default()
        };
        Ok(())
    }
    pub(super) async fn steer_codex(&self, id: &str, input: Vec<V>) -> Result<()> {
        let response = self
            .pipe
            .call(
                "turn/steer",
                json!({
                    "threadId":self.native, "expectedTurnId":self.turn,
                    "clientUserMessageId":id, "input":input
                }),
            )
            .await?;
        ensure!(response["turnId"] == self.turn, AgentError::Unconfirmed);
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
