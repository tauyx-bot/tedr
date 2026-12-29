use super::interactions::Interaction;
use super::*;
use crate::history;
use tedr_protocol::Provider;
use tedr_protocol::timeline::Entry;

// Orca provider-timeline-replacement-patch: empty old side of a whole-file hunk.
pub(super) fn added_file(old: &str, path: &str, body: &str) -> String {
    let count = body.split_terminator('\n').count();
    let start = usize::from(count != 0);
    let mut patch = format!("--- {old}\n+++ {path}\n@@ -0,0 +{start},{count} @@\n");
    for line in body.split_terminator('\n') {
        patch.push('+');
        patch.push_str(line);
        patch.push('\n');
    }
    if !body.is_empty() && !body.ends_with('\n') {
        patch.push_str("\\ No newline at end of file\n");
    }
    patch
}

// Orca native-chat-tool-input-text: argv must consist entirely of strings.
pub(crate) fn command_text(value: &V) -> Option<String> {
    if let Some(s) = value.as_str() {
        return Some(s.to_owned());
    }
    let words = value
        .as_array()?
        .iter()
        .map(V::as_str)
        .collect::<Option<Vec<_>>>()?;
    Some(words.join(" "))
}

pub(crate) fn tool_input(value: &V) -> Option<String> {
    if value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty()) {
        return None;
    }
    if let Some(fields) = value.as_object()
        && fields.len() == 1
        && let Some(command) = fields.get("command").or(fields.get("cmd"))
        && let Some(text) = command_text(command)
    {
        return Some(text);
    }
    Some(command_text(value).unwrap_or_else(|| value.to_string()))
}

pub(crate) fn tool_status(status: &str, exit: Option<i64>, failed: bool) -> &str {
    if failed || exit.is_some_and(|code| code != 0) {
        "failed"
    } else {
        status
    }
}

pub(crate) enum Event {
    IdentityMismatch,
    Batch(Vec<Event>),
    Receipt(String),
    ReplaceDraft {
        old: String,
        item: String,
        body: String,
        closed: bool,
        phase: tedr_protocol::timeline::MessagePhase,
    },
    Media(Entry),
    TextItem {
        kind: &'static str,
        item: String,
        body: String,
        phase: tedr_protocol::timeline::MessagePhase,
    },
    Boundary,
    Settling(String),
    RunResumed {
        starts_run: bool,
    },
    Retry(bool),
    Notice(String),
    CompactionStart,
    CompactionDone {
        row: Option<Entry>,
        retry: bool,
    },
    MessageStart(Option<u64>),
    BlockEnd {
        index: usize,
        kind: &'static str,
        body: String,
    },
    MessageEnd(Vec<(usize, &'static str, String)>),
    TextSnapshots(Vec<(String, &'static str, String)>),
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
    Withdraw(String),
    Usage(tedr_protocol::Usage),
    Config(V),
    Ack(V),
    Completed {
        interrupted: bool,
        error: String,
    },
}
impl Agent {
    pub(crate) fn apply_config(&mut self, config: &V) {
        match self.kind {
            Provider::Cursor => {
                self.config(config);
            }
            Provider::Claude => {
                if let Some(model) = config["model"].as_str().filter(|v| !v.is_empty())
                    && self.settings.model.as_deref() != Some(model)
                {
                    self.settings.model = Some(model.into());
                    self.settings.thinking = None;
                    self.settings.usage = None;
                }
                if let Some(mode) = config["permission"].as_str().filter(|v| !v.is_empty()) {
                    self.settings.permission = Some(mode.into());
                }
            }
            _ => (),
        }
    }
}

impl Event {
    pub fn decode<'a>(
        agent: &mut Agent,
        raw: &V,
        tool: impl FnOnce(&str) -> Option<&'a Entry>,
    ) -> Self {
        let (native, turn) = (&agent.native, &agent.turn);
        match agent.kind {
            Provider::Codex => agent.codex_activity.decode(raw, native, turn),
            Provider::Pi => agent.pi_failure.observe(raw, pi::event(raw, tool)),
            Provider::Claude => agent.claude_blocks.decode(raw, native, turn),
            Provider::Cursor => {
                let update = &raw["params"]["update"];
                let previous = cursor::previous(update, tool);
                let event = agent.cursor_activity.decode(raw, native, turn, previous);
                if matches!(event, Event::Completed { .. }) {
                    agent.turn.clear();
                }
                event
            }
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
        let status = if matches!(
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
        if it["type"] == "commandExecution" {
            return Self::Tool(codex::command(it, call, status));
        }
        let mut output = it["aggregatedOutput"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| history::content(&it["result"]["content"]));
        if output.is_empty() {
            output = history::content(&it["partialResult"]["content"]);
        }
        let mut rows = Self::tool_rows(
            it,
            call,
            name,
            status,
            it.get("rawInput"),
            it["exitCode"].as_i64(),
            output,
        );
        for (i, change) in items(&it["changes"]).iter().enumerate() {
            if let Some(diff) = change["diff"].as_str() {
                rows.push(Entry {
                    id: format!("{call}:diff:{i}"),
                    kind: "diff".into(),
                    name: change["path"].as_str().map(str::to_owned),
                    call_id: Some(call.into()),
                    text: diff.into(),
                    ..Default::default()
                });
            }
        }
        Self::Tool(rows)
    }
    pub(super) fn tool_rows(
        it: &V,
        call: &str,
        name: &str,
        status: &str,
        input: Option<&V>,
        exit_code: Option<i64>,
        output: String,
    ) -> Vec<Entry> {
        let status = tool_status(status, exit_code, it["isError"] == true);
        let title = it["command"]
            .as_str()
            .or(it["title"].as_str())
            .unwrap_or(name);
        let input = input.and_then(tool_input).or_else(|| {
            ["arguments", "args", "command", "input"]
                .iter()
                .find_map(|key| tool_input(&it[*key]))
        });
        tool_entries(
            tool_call(call, name, title.into(), status, input, exit_code),
            output,
        )
    }
}

pub(crate) fn tool_call(
    call: &str,
    name: &str,
    title: String,
    status: &str,
    input: Option<String>,
    exit_code: Option<i64>,
) -> Entry {
    Entry {
        blocks: vec![tedr_protocol::timeline::ContentBlock::ToolCall {
            name: name.into(),
            input: input.filter(|s| s != &title),
            exit_code,
        }],
        id: call.into(),
        call_id: Some(call.into()),
        kind: "tool".into(),
        name: Some(name.into()),
        text: title,
        status: Some(status.into()),
        ..Default::default()
    }
}

pub(crate) fn tool_result(call: &str, text: String) -> Option<Entry> {
    (!text.is_empty()).then(|| Entry {
        kind: "result".into(),
        id: format!("{call}:result"),
        call_id: Some(call.into()),
        text,
        ..Default::default()
    })
}

pub(super) fn tool_entries(tool: Entry, output: String) -> Vec<Entry> {
    let result = tool_result(&tool.id, output);
    let mut rows = vec![tool];
    rows.extend(result);
    rows
}
#[test]
fn command_input_preserves_options_and_partial_updates() {
    let Event::Tool(mut started) = cursor::tool(
        &json!({
            "toolCallId":"c", "title":"Check", "rawInput":{"command":["git","status","--short"],"cwd":"project"}
        }),
        None,
    ) else {
        panic!()
    };
    let Event::Tool(mut done) = cursor::tool(
        &json!({
            "toolCallId":"c", "status":"completed", "exitCode":0
        }),
        None,
    ) else {
        panic!()
    };
    done[0].inherit_tool(&started.remove(0));
    assert_eq!(done[0].text, "Check");
    assert_eq!(
        serde_json::from_str::<V>(done[0].detail_text()).unwrap(),
        json!({"command":["git","status","--short"],"cwd":"project"})
    );
    assert_eq!(
        tool_input(&json!({"cmd":["git","status","--short"]})).as_deref(),
        Some("git status --short")
    );
    assert!(command_text(&json!(["git", false])).is_none());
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
        cursor::event(&event, "active", "turn", None),
        Event::Ignore
    ));
}
