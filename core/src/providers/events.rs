use super::interactions::Interaction;
use super::*;
use crate::history;
use tedr_protocol::Provider;
use tedr_protocol::timeline::Entry;

// Orca native-chat-tool-input-text: argv must consist entirely of strings.
pub(crate) fn command_text(value: &V) -> Option<String> {
    if let Some(s) = value.as_str() { return Some(s.to_owned()); }
    let words = value.as_array()?.iter().map(V::as_str).collect::<Option<Vec<_>>>()?;
    Some(words.join(" "))
}

pub(crate) fn tool_input(value: &V) -> Option<String> {
    if value.is_null() || value.as_str().is_some_and(|s|s.trim().is_empty()) { return None; }
    if let Some(fields) = value.as_object() && fields.len() == 1
        && let Some(command) = fields.get("command").or(fields.get("cmd"))
        && let Some(text) = command_text(command) {
        return Some(text);
    }
    Some(command_text(value).unwrap_or_else(||value.to_string()))
}

pub(crate) enum Event {
    Receipt(String),
    ReplaceDraft {
        old: String, item: String, body: String, closed: bool,
        phase: tedr_protocol::timeline::MessagePhase,
    },
    Media(Entry),
    Plan {
        item: String,
        body: String,
    },
    TextItem {
        item: String,
        body: String,
        phase: tedr_protocol::timeline::MessagePhase,
    },
    Boundary,
    Settling(String),
    RunResumed,
    Retry(bool),
    Notice(String),
    CompactionStart,
    CompactionDone { row: Option<Entry>, retry: bool },
    MessageStart(Option<u64>),
    BlockEnd {
        index: usize,
        kind: &'static str,
        body: String,
    },
    MessageEnd(Vec<(usize, &'static str, String)>),
    BlockDelta {
        index: usize,
        kind: &'static str,
        text: String,
    },
    Ignore,
    Delta {
        kind: &'static str,
        item: String,
        text: String,
    },
    Tool(Vec<Entry>),
    Interaction(Result<Option<Interaction>>),
    Usage(tedr_protocol::Usage),
    Config(V),
    Ack(V),
    Completed {
        interrupted: bool,
        error: String,
    },
}
impl Event {
    pub fn decode(agent: &mut Agent, raw: &V) -> Self {
        let (native, turn) = (&agent.native, &agent.turn);
        match agent.kind {
            Provider::Codex => agent.codex_activity.decode(raw, native, turn),
            Provider::Pi => agent.pi_failure.observe(raw,pi::event(raw)),
            Provider::Cursor => agent
                .notice
                .observe(&raw["params"]["update"], cursor::event(raw, native, turn)),
        }
    }
    pub(super) fn delta(thinking: bool, text: &str, item: &str) -> Self {
        Self::Delta {
            kind: if thinking { "thinking" } else { "assistant" },
            item: item.into(),
            text: text.into(),
        }
    }
    pub(super) fn completed(error: &str) -> Self {
        Self::Completed {
            interrupted: false,
            error: error.into(),
        }
    }
    pub(super) fn interaction(method: &str, id: &V, p: &V) -> Self {
        Self::Interaction(Interaction::parse(method, id, p))
    }
    pub(super) fn tool(method: &str, it: &V) -> Self {
        if matches!(
            text(&it["type"]),
            "agentMessage" | "userMessage" | "reasoning"
        ) {
            return Self::Ignore;
        }
        let Some(call) = it["toolCallId"].as_str().or(it["id"].as_str()) else {
            return Self::Ignore;
        };
        let name = it["toolName"]
            .as_str()
            .or(it["name"].as_str())
            .or(it["kind"].as_str())
            .or(it["title"].as_str())
            .unwrap_or(text(&it["type"]));
        let status =
            if it["isError"] == true || it["exitCode"].as_i64().is_some_and(|code| code != 0) {
                "failed"
            } else if method == "session/update" {
                use agent_client_protocol::v1::schema::ToolCallStatus;
                use serde::Deserialize;
                match ToolCallStatus::deserialize(&it["status"]) {
                    Ok(ToolCallStatus::Completed) => "completed",
                    Ok(ToolCallStatus::Failed) => "failed",
                    _ if it["status"] == "cancelled" => "interrupted",
                    _ => "running",
                }
            } else if matches!(
                method,
                "item/started" | "tool_execution_start" | "tool_execution_update"
            ) {
                "running"
            } else {
                match it["status"].as_str() {
                    Some("inProgress" | "in_progress" | "pending") => "running",
                    Some(status) => status,
                    None => "completed",
                }
            };
        let mut rows = vec![Entry {
            blocks: vec![tedr_protocol::timeline::ContentBlock::ToolCall {
                name: name.into(),
                input: ["rawInput", "arguments", "args", "command", "input"]
                    .iter().find_map(|key| tool_input(&it[*key])),
                exit_code: it["exitCode"].as_i64(),
            }],
            id: call.into(),
            call_id: Some(call.into()),
            kind: "tool".into(),
            name: Some(name.into()),
            text: it["command"]
                .as_str()
                .or(it["title"].as_str())
                .unwrap_or(name)
                .into(),
            status: Some(status.into()),
            ..Default::default()
        }];
        let mut result = it["aggregatedOutput"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| history::content(&it["result"]["content"]));
        if result.is_empty() {
            result = history::content(&it["partialResult"]["content"]);
        }
        if result.is_empty() {
            result = items(&it["content"])
                .iter()
                .filter_map(|part| {
                    let block = &part["content"];
                    block["text"].as_str().or_else(|| block["resource"]["text"].as_str())
                })
                .collect::<Vec<_>>()
                .join("\n");
        }
        if !result.is_empty() {
            rows.push(Entry {
                kind: "result".into(),
                id: format!("{call}:result"),
                call_id: Some(call.into()),
                text: result,
                ..Default::default()
            });
        }
        for (i, change) in items(&it["changes"])
            .iter()
            .chain(items(&it["content"]))
            .enumerate()
        {
            if method == "session/update" && change["type"] == "content"
                && let Some(mut media) = cursor::media(&change["content"])
            {
                media.id = format!("{call}:{}:{i}", media.kind);
                media.call_id = Some(call.into());
                rows.push(media);
                continue;
            }
            let diff = change["diff"].as_str().map(str::to_owned).or_else(|| {
                (change["type"] == "diff").then(|| {
                    if method == "session/update" && change["oldText"].is_null() {
                        return format!("+{}", text(&change["newText"]).replace('\n', "\n+"));
                    }
                    format!(
                        "-{}\n+{}",
                        text(&change["oldText"]).replace('\n', "\n-"),
                        text(&change["newText"]).replace('\n', "\n+")
                    )
                })
            });
            if let Some(body) = diff {
                rows.push(Entry {
                    // Orca acpCompanionDiffKey: reordered updates still refer to the same file.
                    id: match change["path"].as_str() {
                        Some(path) if method == "session/update" && !path.is_empty() => {
                            format!("diff:{}", json!([call, path]))
                        }
                        _ => format!("{call}:diff:{i}"),
                    },
                    kind: "diff".into(),
                    name: change["path"].as_str().map(str::to_owned),
                    call_id: Some(call.into()),
                    text: body,
                    ..Default::default()
                });
            }
        }
        Self::Tool(rows)
    }
}
#[test]
fn command_input_preserves_options_and_partial_updates() {
    let Event::Tool(mut started) = Event::tool("session/update", &json!({
        "toolCallId":"c", "title":"Check", "rawInput":{"command":["git","status","--short"],"cwd":"project"}
    })) else {panic!()};
    let Event::Tool(mut done) = Event::tool("session/update", &json!({
        "toolCallId":"c", "status":"completed", "exitCode":0
    })) else {panic!()};
    done[0].inherit_tool(&started.remove(0));
    assert_eq!(done[0].text,"Check");
    assert_eq!(serde_json::from_str::<V>(done[0].detail_text()).unwrap(),json!({"command":["git","status","--short"],"cwd":"project"}));
    assert_eq!(tool_input(&json!({"cmd":["git","status","--short"]})).as_deref(),Some("git status --short"));
    assert!(command_text(&json!(["git",false])).is_none());
}

#[test]
fn codex_terminal_status_without_diagnostic() {
    for status in ["failed", "completed", "interrupted"] {
        let frame = json!({"method":"turn/completed","params":{"turn":{"id":"t","status":status}}});
        let Event::Completed { interrupted, error } = codex::event(&frame, "thread", "t") else {
            panic!("missing completion: {status}");
        };
        assert_eq!(interrupted, status == "interrupted");
        assert_eq!(error.is_empty(), status != "failed");
    }
}
#[test]
fn foreign_session_and_previous_turn_are_ignored() {
    let event =
        json!({"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"old"}}});
    assert!(matches!(
        codex::event(&event, "thread", "new"),
        Event::Ignore
    ));
    assert!(matches!(
        codex::event(&event, "another", "old"),
        Event::Ignore
    ));
    let event = json!({"method":"session/update","params":{"sessionId":"foreign","update":{"sessionUpdate":"agent_message_chunk"}}});
    assert!(matches!(
        cursor::event(&event, "active", "turn"),
        Event::Ignore
    ));
}
