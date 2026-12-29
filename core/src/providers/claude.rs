use super::*;
#[cfg(any(test, not(feature = "automation")))]
use std::path::PathBuf;
use std::process::Command;
use uuid::Uuid;

pub(super) fn models(init: &V) -> Vec<tedr_protocol::Model> {
    let mut rows = Vec::new();
    for model in items(&init["models"]) {
        let id = text(&model["value"]);
        if !id.is_empty() {
            rows.push(tedr_protocol::Model {
                id: id.into(),
                name: model["displayName"].as_str().unwrap_or(id).into(),
                reasoning: if model["supportsEffort"] == true
                    && !id.contains('/')
                    && std::env::var_os("ANTHROPIC_BASE_URL").is_none()
                {
                    items(&model["supportedEffortLevels"])
                        .iter()
                        .filter_map(V::as_str)
                        .filter(|v| matches!(*v, "low" | "medium" | "high" | "xhigh" | "max"))
                        .map(str::to_owned)
                        .collect()
                } else {
                    vec![]
                },
            });
        }
    }
    #[cfg(not(feature = "automation"))]
    if let Ok(id) = std::env::var("ANTHROPIC_MODEL")
        && !id.is_empty()
        && !rows.iter().any(|m| m.id == id)
    {
        rows.insert(
            0,
            tedr_protocol::Model {
                name: id.clone(),
                id,
                reasoning: vec![],
            },
        );
    }
    rows
}

impl Agent {
    fn supports_claude_effort(&self, value: &str) -> bool {
        self.pipe.claude_models.get().is_some_and(|models| {
            models.iter().any(|m| {
                Some(m.id.as_str()) == self.settings.model.as_deref()
                    && m.reasoning.iter().any(|level| level == value)
            })
        })
    }

    pub(super) async fn configure_claude(&mut self, field: &str, value: &str) -> Result<()> {
        match field {
            "model" => {
                self.pipe
                    .call("claude:set_model", json!({"model":value}))
                    .await?;
            }
            "thinking" => {
                ensure!(
                    self.supports_claude_effort(value),
                    "当前模型未确认支持该思考强度"
                );
                self.pipe
                    .call(
                        "claude:apply_flag_settings",
                        json!({"settings":{"effortLevel":value}}),
                    )
                    .await?;
            }
            "permission" if matches!(value, "plan" | "manual" | "default") => {
                let mode = if value == "default" { "manual" } else { value };
                self.pipe
                    .call("claude:set_permission_mode", json!({"mode":mode}))
                    .await?;
                self.settings.permission = Some(mode.into());
                return Ok(());
            }
            _ => bail!("Claude 不支持此设置"),
        }
        let state = self.pipe.call("claude:get_settings", json!({})).await?;
        let applied = &state["applied"];
        if field == "model" {
            ensure!(applied["model"] == value, "Claude 未确认模型变更");
            self.apply_config(&json!({"model":value}));
        } else {
            ensure!(
                applied["effort"] == value && applied["ultracode"] != true,
                "Claude 未确认思考强度变更"
            );
        }
        self.settings.thinking = applied["effort"]
            .as_str()
            .filter(|s| applied["ultracode"] != true && self.supports_claude_effort(s))
            .map(str::to_owned);
        Ok(())
    }
}

#[cfg(any(test, not(feature = "automation")))]
pub(crate) fn executable() -> Option<PathBuf> {
    let file = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::var_os("TEDR_CLAUDE_PATH")
        .map(PathBuf::from)
        .into_iter()
        .chain(std::env::home_dir().map(|p| p.join(".local/bin").join(file)))
        .chain(std::env::split_paths(&path).map(|dir| dir.join(file)))
        .find(|p| {
            p.is_absolute()
                && p.is_file()
                && (!cfg!(windows) || p.extension().is_some_and(|s| s.eq_ignore_ascii_case("exe")))
        })
}

#[cfg(any(test, not(feature = "automation")))]
fn command(file: &Path, native: Option<&str>) -> Result<(Command, String)> {
    let id = match native {
        Some(s) => Uuid::parse_str(s)?,
        None => Uuid::new_v4(),
    }
    .to_string();
    let mut cmd = Command::new(file);
    cmd.args([
        "--print",
        "--verbose",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--include-partial-messages",
        "--replay-user-messages",
        "--permission-prompts",
        "host",
        "--permission-mode",
        "manual",
        if native.is_some() {
            "--resume"
        } else {
            "--session-id"
        },
        &id,
    ]);
    #[cfg(all(feature = "isolated-history", not(feature = "automation")))]
    if std::env::var("TEDR_REAL_AGENT").as_deref() == Ok("claude") {
        cmd.args([
            "--strict-mcp-config",
            "--tools",
            "Read",
            "--setting-sources",
            "",
            "--settings",
            r#"{"disableAllHooks":true}"#,
            "--model",
            &std::env::var("ANTHROPIC_MODEL")?,
        ]);
    }
    Ok((cmd, id))
}

pub(super) fn launch(native: Option<&str>) -> Result<(Command, String)> {
    #[cfg(not(feature = "automation"))]
    return command(
        &executable().ok_or_else(|| anyhow::anyhow!("未找到 Claude Code"))?,
        native,
    );
    #[cfg(feature = "automation")]
    {
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.args(["--mock", "claude"]);
        let id = native
            .map(str::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        cmd.env("TEDR_MOCK_SESSION", &id);
        Ok((cmd, id))
    }
}

// Orca claude-streamed-block-identity: a final frame can hold just one block,
// even when its stream index is not zero. Frame UUIDs identify replays.
#[derive(Default)]
pub(super) struct Blocks {
    tasks: std::collections::HashMap<String, Task>,
    usage: Option<(String, u64)>,
    controls: std::collections::HashSet<String>,
    current: String,
    arguments: std::collections::HashMap<u64, (V, String)>,
    tool_snapshots: std::collections::HashSet<String>,
    sends: std::collections::HashSet<String>,
    messages: std::collections::HashMap<String, Vec<(u64, &'static str, bool)>>,
    finals: std::collections::HashSet<String>,
}

pub(crate) fn compaction(id: &str) -> tedr_protocol::timeline::Entry {
    tedr_protocol::timeline::Entry {
        id: id.into(),
        kind: "compaction".into(),
        text: "上下文已压缩".into(),
        ..Default::default()
    }
}

pub(crate) fn image(block: &V) -> Option<String> {
    let source = &block["source"];
    if block["type"] != "image" || source["type"] != "base64" {
        return None;
    }
    inline_image(text(&source["media_type"]), text(&source["data"]), 12 << 20)
}

pub(crate) fn tool(block: &V, frame: &V) -> Vec<tedr_protocol::timeline::Entry> {
    use crate::history::{content, cut};
    use events::{tool_call, tool_entries, tool_input};
    match text(&block["type"]) {
        "tool_use" if !text(&block["id"]).is_empty() => {
            let name = text(&block["name"]);
            let input = &block["input"];
            let title = [
                "command",
                "file_path",
                "pattern",
                "description",
                "url",
                "query",
            ]
            .iter()
            .find_map(|k| input[*k].as_str())
            .unwrap_or(name);
            vec![tool_call(
                text(&block["id"]),
                name,
                cut(title.into()),
                "running",
                tool_input(input).map(cut),
                None,
            )]
        }
        "tool_result" if !text(&block["tool_use_id"]).is_empty() => {
            let status = if block["is_error"] == true {
                "failed"
            } else {
                "completed"
            };
            let entry = tool_call(
                text(&block["tool_use_id"]),
                "",
                String::new(),
                status,
                None,
                None,
            );
            let mut rows = tool_entries(entry, cut(content(&block["content"])));
            let call = text(&block["tool_use_id"]);
            if block["is_error"] != true
                && items(&frame["message"]["content"])
                    .iter()
                    .filter(|v| v["type"] == "tool_result")
                    .count()
                    == 1
                && let Some(diff) = super::orca_claude_patch::entry(frame, call)
            {
                rows.push(diff);
            }
            for (index, part) in items(&block["content"]).iter().enumerate() {
                if let Some(uri) = image(part) {
                    rows.push(tedr_protocol::timeline::Entry {
                        id: format!("{call}:image:{index}"),
                        call_id: Some(call.into()),
                        kind: "image".into(),
                        image: Some(uri),
                        blocks: vec![tedr_protocol::timeline::ContentBlock::OutputImage],
                        ..Default::default()
                    });
                }
            }
            rows
        }
        _ => vec![],
    }
}

pub(crate) fn block_id(message: &str, index: u64) -> String {
    format!("block:{message}:{index}")
}

fn visible(block: &V) -> Option<(&'static str, &str)> {
    match text(&block["type"]) {
        "text" | "text_delta" => Some(("assistant", block["text"].as_str()?)),
        "thinking" | "thinking_delta" => Some(("thinking", block["thinking"].as_str()?)),
        _ => None,
    }
}

struct Task {
    turn: String,
    call: String,
    ended: bool,
    resumed: bool,
}

impl Agent {
    pub(crate) fn background(&self, call: Option<&str>) -> bool {
        self.claude_blocks
            .tasks
            .values()
            .any(|t| !t.ended && call.is_none_or(|id| id == t.call))
    }
}

impl Blocks {
    pub(super) fn next_turn(&mut self) {
        let tasks = std::mem::take(&mut self.tasks);
        let controls = std::mem::take(&mut self.controls);
        *self = Self {
            tasks,
            controls,
            ..Default::default()
        };
    }

    fn tool_fragment(&mut self, e: &V, index: u64) -> events::Event {
        use events::Event;
        match text(&e["type"]) {
            "content_block_start" => {
                let block = &e["content_block"];
                let id = text(&block["id"]);
                let name = text(&block["name"]);
                if !id.is_empty()
                    && !name.is_empty()
                    && id.len() + name.len() <= 4096
                    && self.arguments.len() < 32
                    && !self.tool_snapshots.contains(id)
                {
                    self.arguments.entry(index).or_insert_with(|| {
                        (
                            json!({"id":id,"name":name,"type":"tool_use"}),
                            String::new(),
                        )
                    });
                }
            }
            "content_block_delta" => {
                if let Some((_, buf)) = self.arguments.get_mut(&index) {
                    if let Some(part) = e["delta"]["partial_json"]
                        .as_str()
                        .filter(|p| buf.len() + p.len() <= 256 * 1024)
                    {
                        buf.push_str(part);
                    } else {
                        self.arguments.remove(&index);
                    }
                }
            }
            "content_block_stop" => {
                if let Some((mut block, buf)) = self.arguments.remove(&index)
                    && !self.tool_snapshots.contains(text(&block["id"]))
                    && let Ok(V::Object(input)) = serde_json::from_str(&buf)
                {
                    block["input"] = V::Object(input);
                    return Event::Tool(tool(&block, &V::Null));
                }
            }
            _ => {}
        }
        Event::Ignore
    }

    fn task(&mut self, frame: &V, turn: &str) -> events::Event {
        use events::Event;
        let id = text(&frame["task_id"]);
        let call = frame["tool_use_id"]
            .as_str()
            .unwrap_or_else(|| text(&frame["patch"]["tool_use_id"]));
        let subtype = text(&frame["subtype"]);
        if id.is_empty() {
            return Event::Ignore;
        }
        if subtype == "task_started" {
            if turn.is_empty()
                || call.is_empty()
                || frame["ambient"] == true
                || frame["skip_transcript"] == true
            {
                return Event::Ignore;
            }
            let resumed = self.tasks.contains_key(id);
            if let Some(previous) = self.tasks.get(id)
                && (!previous.ended
                    || previous.call == call
                    || frame["task_type"] != "local_agent"
                    || !self.sends.remove(call))
            {
                return Event::Ignore;
            }
            self.tasks.insert(
                id.into(),
                Task {
                    turn: turn.into(),
                    call: call.into(),
                    ended: false,
                    resumed,
                },
            );
        }
        let Some(task) = self.tasks.get_mut(id) else {
            return Event::Ignore;
        };
        if task.ended || task.resumed && call.is_empty() || !call.is_empty() && task.call != call {
            return Event::Ignore;
        }
        let update = if subtype == "task_updated" {
            &frame["patch"]
        } else {
            frame
        };
        let status = match text(&update["status"]) {
            "completed" => "completed",
            "failed" => "failed",
            "stopped" | "cancelled" | "killed" => "interrupted",
            _ if subtype == "task_notification" => return Event::Ignore,
            _ => "running",
        };
        task.ended = status != "running";
        let title = crate::history::cut(text(&update["description"]).into());
        let tool = events::tool_call(&task.call, "", title, status, None, None);
        let mut rows =
            events::tool_entries(tool, crate::history::cut(text(&update["summary"]).into()));
        for row in &mut rows {
            row.turn.id.clone_from(&task.turn);
        }
        Event::Tool(rows)
    }

    fn child_tools(&self, frame: &V, parent: &str) -> events::Event {
        use events::Event;
        let Some(task) = self.tasks.values().find(|t| t.call == parent) else {
            return Event::Ignore;
        };
        let mut events = vec![];
        let scope = |id: &str| format!("child:{}:{parent}:{id}", parent.len());
        for block in items(&frame["message"]["content"]) {
            match (text(&frame["type"]), text(&block["type"])) {
                ("assistant", "tool_use") if !task.ended => (),
                ("user", "tool_result") => (),
                _ => continue,
            }
            let mut rows = tool(block, frame);
            for row in &mut rows {
                row.id = scope(&row.id);
                row.call_id = row.call_id.as_deref().map(scope);
                row.turn.id.clone_from(&task.turn);
            }
            if !rows.is_empty() {
                events.push(Event::Tool(rows));
            }
        }
        match events.len() {
            0 => Event::Ignore,
            1 => events.pop().unwrap(),
            _ => Event::Batch(events),
        }
    }

    pub(super) fn decode(&mut self, frame: &V, native: &str, turn: &str) -> events::Event {
        use events::Event;
        if frame["type"] == "system" && frame["subtype"] == "init" && frame["session_id"] != native
        {
            return Event::IdentityMismatch;
        }
        if frame["session_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s != native)
        {
            return Event::Ignore;
        }
        if matches!(
            text(&frame["type"]),
            "control_request" | "control_cancel_request"
        ) {
            let id = text(&frame["request_id"]);
            if id.is_empty() {
                return Event::Ignore;
            }
            if frame["type"] == "control_cancel_request" {
                self.controls.insert(id.into());
                return Event::Withdraw(id.into());
            }
            if !self.controls.insert(id.into()) {
                return Event::Ignore;
            }
            return Event::Interaction(interactions::Interaction::claude(frame));
        }
        if frame["type"] == "system"
            && matches!(
                text(&frame["subtype"]),
                "task_started" | "task_updated" | "task_progress" | "task_notification"
            )
        {
            return self.task(frame, turn);
        }
        if let Some(parent) = frame["parent_tool_use_id"].as_str() {
            return self.child_tools(frame, parent);
        }
        if !frame["parent_tool_use_id"].is_null() || turn.is_empty() && frame["type"] != "system" {
            return Event::Ignore;
        }
        match text(&frame["type"]) {
            "system" if frame["subtype"] == "compact_boundary" => {
                self.usage = None;
                let id = text(&frame["uuid"]);
                if !id.is_empty() && !self.finals.insert(id.into()) {
                    return Event::Ignore;
                }
                Event::CompactionDone {
                    row: Some(compaction(id)),
                    retry: false,
                }
            }
            "system" if frame["subtype"] == "status" && frame["status"] == "compacting" => {
                Event::CompactionStart
            }
            "user"
                if items(&frame["message"]["content"])
                    .iter()
                    .any(|b| b["type"] == "tool_result") =>
            {
                Event::Tool(
                    items(&frame["message"]["content"])
                        .iter()
                        .filter(|b| b["type"] == "tool_result")
                        .flat_map(|block| tool(block, frame))
                        .collect(),
                )
            }
            "system"
                if frame["subtype"] == "init"
                    || frame["subtype"] == "status" && frame["permissionMode"].is_string() =>
            {
                Event::Config(json!({"model":frame["model"],"permission":frame["permissionMode"]}))
            }
            "user" if frame["uuid"] == turn => Event::Receipt(turn.into()),
            "stream_event" => {
                let e = &frame["event"];
                let block = match text(&e["type"]) {
                    "message_start" => {
                        self.arguments.clear();
                        self.current = text(&e["message"]["id"]).into();
                        if self.current.is_empty() {
                            self.current = text(&frame["uuid"]).into();
                        }
                        return Event::Ignore;
                    }
                    "message_stop" => {
                        self.arguments.clear();
                        self.current.clear();
                        return Event::Ignore;
                    }
                    "content_block_start" => &e["content_block"],
                    "content_block_delta" => &e["delta"],
                    "content_block_stop" => &V::Null,
                    _ => return Event::Ignore,
                };
                let Some(index) = e["index"].as_u64() else {
                    return Event::Ignore;
                };
                if self.current.is_empty() {
                    return Event::Ignore;
                }
                if block["type"] == "tool_use"
                    || block["type"] == "input_json_delta"
                    || e["type"] == "content_block_stop"
                {
                    return self.tool_fragment(e, index);
                }
                let Some((kind, body)) = visible(block) else {
                    return Event::Ignore;
                };
                let slots = self.messages.entry(self.current.clone()).or_default();
                if let Some((_, old, closed)) = slots.iter().find(|s| s.0 == index) {
                    if *closed || *old != kind {
                        return Event::Ignore;
                    }
                } else {
                    slots.push((index, kind, false));
                }
                if body.is_empty() {
                    return Event::Ignore;
                }
                Event::delta(kind == "thinking", body, &block_id(&self.current, index))
            }
            "assistant" => {
                let uuid = text(&frame["uuid"]);
                if !uuid.is_empty() && !self.finals.insert(uuid.into()) {
                    return Event::Ignore;
                }
                let message = &frame["message"];
                let usage = &message["usage"];
                let used = [
                    "input_tokens",
                    "cache_creation_input_tokens",
                    "cache_read_input_tokens",
                    "output_tokens",
                ]
                .into_iter()
                .filter_map(|k| usage[k].as_u64())
                .fold(0u64, u64::saturating_add);
                if used > 0
                    && let Some(model) = message["model"].as_str().filter(|m| !m.is_empty())
                {
                    self.usage = Some((model.into(), used));
                }
                let id = message["id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(uuid);
                if id.is_empty() {
                    return Event::Ignore;
                }
                let slots = self.messages.entry(id.into()).or_default();
                let content = items(&message["content"]);
                let mut rows = vec![];
                let mut batch = vec![];
                for (i, block) in content.iter().enumerate() {
                    let visible = visible(block);
                    if visible.is_none() {
                        // Hidden and tool blocks still occupy a slot in the transcript.
                        let index = if content.len() == 1 {
                            slots.iter().filter(|s| s.2).count() as u64
                        } else {
                            i as u64
                        };
                        if !slots.iter().any(|s| s.0 == index) {
                            slots.push((index, "", true));
                        }
                    }
                    if block["type"] == "tool_use" {
                        let call = text(&block["id"]);
                        if self.tool_snapshots.insert(call.into()) && block["name"] == "SendMessage"
                        {
                            self.sends.insert(call.into());
                        }
                        if !rows.is_empty() {
                            batch.push(Event::TextSnapshots(std::mem::take(&mut rows)));
                        }
                        batch.push(Event::Tool(tool(block, frame)));
                        continue;
                    }
                    let Some((kind, body)) = visible else {
                        continue;
                    };
                    let index = if let Some(slot) = slots.iter_mut().find(|s| {
                        s.1 == kind
                            && if content.len() == 1 {
                                !s.2
                            } else {
                                s.0 == i as u64
                            }
                    }) {
                        slot.2 = true;
                        slot.0
                    } else {
                        let mut index = i as u64;
                        if slots.iter().any(|s| s.0 == index) {
                            index = slots.iter().map(|s| s.0).max().unwrap().saturating_add(1);
                        }
                        slots.push((index, kind, true));
                        index
                    };
                    rows.push((block_id(id, index), kind, body.into()));
                }
                if batch.is_empty() {
                    return Event::TextSnapshots(rows);
                }
                if !rows.is_empty() {
                    batch.push(Event::TextSnapshots(rows));
                }
                Event::Batch(batch)
            }
            "result"
                if matches!(
                    text(&frame["terminal_reason"]),
                    "aborted_streaming" | "aborted_tools"
                ) =>
            {
                Event::Completed {
                    interrupted: true,
                    error: String::new(),
                }
            }
            "result" if frame["subtype"] == "success" && frame["is_error"] != true => {
                if let Some((model, used)) = self.usage.take()
                    && let Some(limit) = frame["modelUsage"][&model]["contextWindow"]
                        .as_u64()
                        .filter(|v| *v > 0)
                {
                    return Event::Batch(vec![
                        Event::Usage(tedr_protocol::Usage {
                            used: used as f64,
                            limit: limit as f64,
                        }),
                        Event::completed(""),
                    ]);
                }
                Event::completed("")
            }
            "result" => Event::completed("Claude Code 执行失败"),
            _ => Event::Ignore,
        }
    }
}

#[cfg(test)]
mod tests;
