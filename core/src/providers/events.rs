use super::interactions::Interaction;
use super::*;
use crate::history;
use tedr_protocol::Provider;

pub(crate) enum Event {
    Ignore,
    Delta {
        kind: &'static str,
        item: String,
        text: String,
    },
    Tool(Vec<V>),
    Interaction(Result<Option<Interaction>>),
    Usage(tedr_protocol::Usage),
    Config(V),
    Ack(V),
    Completed {
        interrupted: bool,
        error: String,
        result: Option<String>,
    },
}
impl Event {
    pub fn decode(
        provider: Provider,
        cli: bool,
        raw: &V,
        native: &str,
        turn: &str,
        streamed: &mut bool,
    ) -> Self {
        match provider {
            Provider::Codex => codex::event(raw, native, turn),
            Provider::Pi => pi::event(raw),
            Provider::Cursor if cli => cursor::cli_event(raw, streamed),
            Provider::Cursor => cursor::event(raw, native, turn),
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
            result: None,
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
            .or(it["title"].as_str())
            .unwrap_or(text(&it["type"]));
        let status = if it["isError"] == true {
            "failed"
        } else if method == "item/started" || method == "tool_execution_start" {
            "running"
        } else {
            it["status"].as_str().unwrap_or("completed")
        };
        let mut rows = vec![
            json!({"id":call,"callId":call,"kind":"tool","name":name,"text":it["command"].as_str().unwrap_or(name),"status":status}),
        ];
        let result = it["aggregatedOutput"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| history::content(&it["result"]["content"]));
        if !result.is_empty() {
            rows.push(
                json!({"kind":"result","id":format!("{call}:result"),"callId":call,"text":result}),
            );
        }
        for (i, change) in items(&it["changes"])
            .iter()
            .chain(items(&it["content"]))
            .enumerate()
        {
            let diff = change["diff"].as_str().map(str::to_owned).or_else(|| {
                (change["type"] == "diff").then(|| {
                    format!(
                        "-{}\n+{}",
                        text(&change["oldText"]).replace('\n', "\n-"),
                        text(&change["newText"]).replace('\n', "\n+")
                    )
                })
            });
            if let Some(body) = diff {
                rows.push(json!({"id":format!("{call}:diff:{i}"),"kind":"diff","name":change["path"],"callId":call,"text":body}));
            }
        }
        Self::Tool(rows)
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
