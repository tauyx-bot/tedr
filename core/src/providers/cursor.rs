use super::events::Event;
use super::*;
use crate::error::AgentError;
use acp::SessionConfigOptionCategory as Category;
use agent_client_protocol::{JsonRpcMessage, schema::ProtocolVersion, v1::schema as acp};
use serde::Deserialize;
use std::sync::{Arc, Mutex};
use tedr_protocol::timeline::Entry;
use tokio::sync::oneshot;
mod compaction;

pub(super) fn previous<'a>(
    u: &V,
    lookup: impl FnOnce(&str) -> Option<&'a Entry>,
) -> Option<&'a Entry> {
    match text(&u["sessionUpdate"]) {
        "compaction_update" | "compaction_summary_chunk" => {
            lookup(&format!("compaction:{}", u["compactionId"].as_str()?))
        }
        _ => u["toolCallId"].as_str().and_then(lookup),
    }
}

pub(crate) fn media(content: &V) -> Option<tedr_protocol::timeline::Entry> {
    if !matches!(
        text(&content["type"]),
        "image" | "resource" | "resource_link"
    ) {
        return None;
    }
    if content["type"] == "resource_link" && !content["name"].is_string() {
        return media_entry(acp::ContentBlock::ResourceLink(acp::ResourceLink::new(
            "资源",
            content["uri"].as_str()?,
        )));
    }
    media_entry(acp::ContentBlock::deserialize(content).ok()?)
}

fn media_entry(content: acp::ContentBlock) -> Option<tedr_protocol::timeline::Entry> {
    use tedr_protocol::timeline::{ContentBlock, Entry};
    let (name, uri) = match content {
        acp::ContentBlock::Image(image) => {
            let mime = image.mime_type.as_str();
            if mime == "image/gif" {
                return None;
            }
            return Some(Entry {
                kind: "image".into(),
                blocks: vec![ContentBlock::OutputImage],
                image: Some(inline_image(mime, &image.data, 8 * 1024 * 1024)?),
                ..Default::default()
            });
        }
        acp::ContentBlock::ResourceLink(link) => (link.name, link.uri),
        acp::ContentBlock::Resource(r) => match r.resource {
            acp::EmbeddedResourceResource::BlobResourceContents(blob) => (String::new(), blob.uri),
            _ => return None,
        },
        _ => return None,
    };
    let name = if name.is_empty() {
        "资源".into()
    } else {
        name
    };
    Some(Entry {
        kind: "resource".into(),
        text: name.clone(),
        blocks: vec![ContentBlock::Resource { name, uri }],
        ..Default::default()
    })
}

pub(super) fn prompt_id(p: &V) -> Option<&str> {
    p["update"]["prompt_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .or_else(|| p["_meta"]["promptId"].as_str().filter(|id| !id.is_empty()))
}

type Owners = Arc<std::collections::HashMap<String, Owner>>;

#[derive(Default)]
pub(super) struct Activity {
    prompt: Option<String>,
    notice: ReplyNotice,
    owners: Owners,
}

#[derive(Clone)]
struct Owner {
    turn: String,
    expires: std::time::Instant,
    calls: std::collections::HashSet<String>,
}

impl Activity {
    fn begin(&mut self) -> Owners {
        let now = std::time::Instant::now();
        Arc::make_mut(&mut self.owners).retain(|_, task| task.expires > now);
        self.notice = ReplyNotice::default();
        self.prompt = None;
        self.owners.clone()
    }

    fn remember(&mut self, owner: &str, request: &str) -> &mut Owner {
        // Retain identities, not message bodies, for Orca's background hold interval.
        let expires = std::time::Instant::now() + std::time::Duration::from_secs(3600);
        let task = Arc::make_mut(&mut self.owners)
            .entry(owner.into())
            .or_insert_with(|| Owner {
                turn: request.into(),
                expires,
                calls: Default::default(),
            });
        task.expires = expires;
        task
    }

    pub(super) fn decode(
        &mut self,
        raw: &V,
        native: &str,
        request: &str,
        previous: Option<&Entry>,
    ) -> Event {
        let p = &raw["params"];
        let u = &p["update"];
        if raw["method"] == "session/update"
            && p["sessionId"] == native
            && let Some(owner) = prompt_id(p)
        {
            let call = text(&u["toolCallId"]);
            if let Some(task) = self.owners.get(owner)
                && task.turn != request
            {
                if u["sessionUpdate"] != "tool_call_update"
                    || task.expires <= std::time::Instant::now()
                {
                    return Event::Ignore;
                }
                if !task.calls.contains(call)
                    || matches!(text(&u["status"]), "pending" | "in_progress")
                {
                    return Event::Ignore;
                }
                let Event::Tool(mut rows) = tool(u, None) else {
                    return Event::Ignore;
                };
                for row in &mut rows {
                    row.turn.id.clone_from(&task.turn);
                }
                return Event::Tool(rows);
            }
            if self.prompt.as_deref().is_some_and(|id| id != owner) {
                return Event::Ignore;
            }
            if !request.is_empty() && u["sessionUpdate"] == "user_message_chunk" {
                self.remember(owner, request);
                self.prompt = Some(owner.into());
            }
        }
        let event = event(raw, native, request, previous);
        if u["rawOutput"]["isBackground"] == true
            && u["status"] == "completed"
            && !request.is_empty()
            && let Some(owner) = prompt_id(p)
                .map(str::to_owned)
                .or_else(|| self.prompt.clone())
            && let Event::Tool(rows) = &event
            && let Some(first) = rows.first()
        {
            self.remember(&owner, request)
                .calls
                .insert(first.id.clone());
        }
        self.notice.observe(u, event)
    }
}

// Orca cursor-dialect.ts + acp-reply-notice-failure.ts: only an entire notice chunk counts.
#[derive(Default)]
pub(crate) struct ReplyNotice(Option<String>);
impl ReplyNotice {
    pub(super) fn into_error(self) -> Option<String> {
        self.0
    }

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

// Orca cursor-dialect.ts: these Cursor extensions can omit the ACP session ID.
fn belongs_to(v: &V, native: &str) -> bool {
    match v["params"].get("sessionId") {
        Some(id) => id == native,
        None => matches!(
            text(&v["method"]),
            "cursor/ask_question"
                | "cursor/create_plan"
                | "cursor/update_todos"
                | "cursor/task"
                | "cursor/generate_image"
        ),
    }
}

pub(super) fn event(v: &V, native: &str, request: &str, previous: Option<&Entry>) -> Event {
    let p = &v["params"];
    if v.get("method").is_some() && !belongs_to(v, native) {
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
    update(p, previous)
}

pub(super) fn config_update(u: &V) -> Option<&V> {
    (u["sessionUpdate"] == "config_option_update" && u["configOptions"].is_array())
        .then(|| &u["configOptions"])
}

pub(super) fn update(p: &V, previous: Option<&Entry>) -> Event {
    use acp::SessionUpdate::*;
    let u = &p["update"];
    if let Some(options) = config_update(u) {
        return Event::Config(options.clone());
    }
    match text(&u["sessionUpdate"]) {
        "user_message_chunk" => {
            return prompt_id(p).map_or(Event::Boundary, |id| Event::Receipt(id.into()));
        }
        "tool_call" | "tool_call_update" => return tool(u, previous),
        _ => {}
    }
    let normalized = cursor_update(u);
    match acp::SessionUpdate::deserialize(normalized.as_ref()) {
        Ok(UsageUpdate(usage)) => Event::Usage(tedr_protocol::Usage {
            used: usage.used as f64,
            limit: usage.size as f64,
        }),
        Ok(Plan(p)) => checklist(None, p.entries, u),
        Ok(PlanRemoved(p)) => plan(Some(p.plan_id), Vec::new(), String::new()),
        Ok(PlanUpdate(p)) => match p.plan {
            acp::PlanUpdateContent::Items(p) => checklist(Some(p.plan_id), p.entries, &u["plan"]),
            acp::PlanUpdateContent::Markdown(p) => plan(Some(p.plan_id), Vec::new(), p.content),
            _ => Event::Ignore,
        },
        Ok(AgentThoughtChunk(c)) => chunk(c, true, p),
        Ok(AgentMessageChunk(c)) => chunk(c, false, p),
        Ok(change @ (CompactionUpdate(_) | CompactionSummaryChunk(_))) => {
            compaction::apply(change, previous)
        }
        _ => Event::Ignore,
    }
}

pub(super) fn tool(u: &V, previous: Option<&Entry>) -> Event {
    use acp::ToolCallStatus;
    let Ok(update) = acp::ToolCallUpdate::deserialize(u) else {
        return Event::Ignore;
    };
    let call = update.tool_call_id.0.as_ref();
    if call.trim().is_empty() {
        return Event::Ignore;
    }
    let f = update.fields;
    // A status-free update can still supply the final title, output or exit code.
    if Entry::terminal_status(previous.and_then(|row| row.status.as_deref()))
        && (matches!(
            f.status,
            Some(ToolCallStatus::Pending | ToolCallStatus::InProgress)
        ) || (f.status.is_none() && u["sessionUpdate"] == "tool_call"))
    {
        return Event::Ignore;
    }
    let name = u["toolName"]
        .as_str()
        .or(f.name.as_deref())
        .filter(|s| !s.is_empty())
        .or(previous
            .and_then(|row| row.name.as_deref())
            .filter(|s| !s.is_empty()))
        .or(u["kind"].as_str())
        .or(f.title.as_deref())
        .unwrap_or_default();
    let status = match f.status {
        Some(ToolCallStatus::Completed) => "completed",
        Some(ToolCallStatus::Failed) => "failed",
        _ if u["status"] == "cancelled" => "interrupted",
        _ => "running",
    };
    let raw = f.raw_output.as_ref();
    let exit = u["exitCode"].as_i64().or_else(|| raw?["exitCode"].as_i64());
    let mut visible = Vec::new();
    let mut companions = Vec::new();
    for (i, block) in f.content.unwrap_or_default().into_iter().enumerate() {
        match block {
            acp::ToolCallContent::Content(c) => match c.content {
                acp::ContentBlock::Text(t) => visible.push(t.text),
                other => {
                    if let Some(mut row) = media_entry(other) {
                        row.id = format!("{call}:{}:{i}", row.kind);
                        row.call_id = Some(call.into());
                        companions.push(row);
                    }
                }
            },
            acp::ToolCallContent::Diff(d) => {
                let path = d.path.to_string_lossy();
                let patch = match d.old_text {
                    None => events::added_file("/dev/null", &path, &d.new_text),
                    Some(old) if old == d.new_text => continue,
                    Some(old) => similar::TextDiff::configure()
                        .timeout(std::time::Duration::from_millis(25))
                        .diff_lines(&old, &d.new_text)
                        .unified_diff()
                        .context_radius(4)
                        .header(&path, &path)
                        .to_string(),
                };
                companions.push(Entry {
                    id: if path.is_empty() {
                        format!("{call}:diff:{i}")
                    } else {
                        format!("diff:{}", json!([call, path]))
                    },
                    kind: "diff".into(),
                    name: Some(path.into_owned()),
                    call_id: Some(call.into()),
                    text: patch,
                    ..Default::default()
                });
            }
            _ => {}
        }
    }
    // Cursor also sends inline resource text without the URI required by ACP.
    if visible.is_empty() {
        visible.extend(
            items(&u["content"])
                .iter()
                .filter_map(|b| b["content"]["resource"]["text"].as_str().map(str::to_owned)),
        );
    }
    let output = if visible.is_empty() {
        raw.map(tool_output).unwrap_or_default()
    } else {
        visible.join("\n")
    };
    let mut rows = Event::tool_rows(u, call, name, status, f.raw_input.as_ref(), exit, output);
    rows.extend(companions);
    Event::Tool(rows)
}

// Orca acp-tool-timeline.outputText: visible content takes precedence over raw streams.
pub(super) fn tool_output(raw: &V) -> String {
    match (raw["stdout"].as_str(), raw["stderr"].as_str()) {
        (Some(out), Some(err)) => format!("{out}\n{err}"),
        (Some(s), None) | (None, Some(s)) => s.into(),
        _ if raw
            .as_object()
            .is_some_and(|obj| obj.keys().all(|k| k == "exitCode" || k == "isBackground")) =>
        {
            String::new()
        }
        _ => raw
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| raw.to_string()),
    }
}

#[test]
fn edit_diff_keeps_context_and_skips_unchanged_files() {
    let Event::Tool(rows) = tool(
        &json!({"toolCallId":"c","content":[
            {"type":"diff","path":"a","oldText":"first\nold\nlast\n","newText":"first\nnew\nlast\n"},
            {"type":"diff","path":"b","oldText":"same","newText":"same"}
        ]}),
        None,
    ) else {
        panic!()
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[1].text,
        "--- a\n+++ a\n@@ -1,3 +1,3 @@\n first\n-old\n+new\n last\n"
    );
}

#[test]
fn tool_output_prefers_visible_content_and_requires_call_identity() {
    let mut p = json!({"update":{"sessionUpdate":"tool_call_update","toolCallId":"cmd","status":"completed",
        "rawOutput":{"stdout":"ok","stderr":"warning"}}});
    let Event::Tool(rows) = update(&p, None) else {
        panic!()
    };
    assert_eq!(rows.last().unwrap().text, "ok\nwarning");
    p["update"]["content"] = json!([{"type":"content","content":{"type":"text","text":"visible"}}]);
    let Event::Tool(rows) = update(&p, None) else {
        panic!()
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].text, "visible");
    p["update"]["content"] = json!([
        {"type":"content","content":{"type":"text","text":""}},
        {"type":"diff","path":"missing-new-text","oldText":"not a deletion"}
    ]);
    let Event::Tool(rows) = update(&p, None) else {
        panic!()
    };
    assert_eq!(
        rows.len(),
        1,
        "empty visible output suppresses raw streams; malformed diff is ignored"
    );
    for invalid in [V::Null, json!("")] {
        p["update"]["toolCallId"] = invalid;
        p["update"]["id"] = json!("not-a-call");
        assert!(matches!(update(&p, None), Event::Ignore));
    }
}

fn chunk(c: acp::ContentChunk, thinking: bool, p: &V) -> Event {
    let id = c.message_id.map(|id| id.to_string()).unwrap_or_default();
    let content = &p["update"]["content"];
    match c.content {
        acp::ContentBlock::Text(t) => Event::delta(thinking, &t.text, &id),
        _ if thinking => Event::Ignore,
        _ if content["resource"]["text"].is_string() => {
            Event::delta(false, text(&content["resource"]["text"]), &id)
        }
        other => media_entry(other).map_or(Event::Ignore, |mut entry| {
            entry.turn.item_id = (!id.is_empty()).then_some(id);
            entry.id = p["_meta"]["eventId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            Event::Media(entry)
        }),
    }
}

#[test]
fn unnamed_history_link_keeps_its_uri() {
    let link = media(&json!({"type":"resource_link","uri":"https://example.org"})).unwrap();
    assert_eq!(link.text, "资源");
    assert!(
        matches!(&link.blocks[0], tedr_protocol::timeline::ContentBlock::Resource { uri, .. } if uri == "https://example.org")
    );
}

#[test]
fn cursor_image_envelope_preserves_user_content() {
    let prefix = "<image_files>photo.png</image_files>\n<timestamp>123</timestamp>\n";
    let query = "解释这张图\n保留 <user_query>示例</user_query>";
    let wrapped = format!("{prefix}<user_query>{query}</user_query>");
    assert_eq!(visible_input(&wrapped), Some(query));
    for raw in [
        format!("{wrapped} 后面的内容"),
        format!("{prefix}<user_query>未闭合"),
        "<image_files>示例</image_files><user_query>原样</user_query>".to_owned(),
    ] {
        assert_eq!(visible_input(&raw), Some(raw.as_str()));
    }
}

#[test]
fn cursor_preserves_quoted_tags_in_user_prose() {
    let prose = "解释 `<user_query>示例</user_query>` 的作用";
    let literal = "<user_query>示例</user_query> 后面的内容也要保留";
    assert_eq!(visible_input(literal), Some(literal));
    assert_eq!(visible_input(prose), Some(prose));
    assert_eq!(
        visible_input(&format!("<user_query>{prose}</user_query>")),
        Some(prose)
    );
    assert_eq!(
        visible_input("<user_info>cwd</user_info><user_query>yes</user_query>"),
        Some("yes")
    );
}

pub(crate) fn visible_input(raw: &str) -> Option<&str> {
    let body = raw.trim();
    // A compaction summary can quote earlier user_query blocks.
    let body = body
        .strip_prefix("<summary>")
        .and_then(|s| s.rsplit_once("</summary>"))
        .map(|(_, tail)| tail.trim_start())
        .filter(|s| s.starts_with("<transcript_location>") && s.contains("</transcript_location>"))
        .unwrap_or(body);
    let body = body
        .strip_prefix("<transcript_location>")
        .and_then(|s| s.split_once("</transcript_location>"))
        .map_or(body, |(_, tail)| tail.trim());
    // Only unwrap a complete Cursor image preamble; literal tags can be user prose.
    if let Some((_, tail)) = body
        .strip_prefix("<image_files>")
        .and_then(|s| s.split_once("</image_files>"))
        && let Some((_, tail)) = tail
            .trim_start()
            .strip_prefix("<timestamp>")
            .and_then(|s| s.split_once("</timestamp>"))
        && let Some(query) = tail
            .trim_start()
            .strip_prefix("<user_query>")
            .and_then(|s| s.strip_suffix("</user_query>"))
    {
        return Some(query.trim());
    }
    let input = if body.starts_with("<user_info>") || body.starts_with("<timestamp>") {
        &body[body.find("<user_query>")?..]
    } else {
        body
    };
    Some(
        input
            .strip_prefix("<user_query>")
            .and_then(|query| query.strip_suffix("</user_query>"))
            .map_or(input, str::trim),
    )
}

pub(crate) fn user_text(block: &V) -> Option<&str> {
    match block["type"].as_str() {
        Some("resource") => block["resource"]["text"].as_str(),
        Some("text") | None => block["_meta"]["displayText"]
            .as_str()
            .or_else(|| block["text"].as_str()),
        _ => None,
    }
}

pub(super) fn replay_chunk(p: &V) -> Event {
    let u = &p["update"];
    if u["sessionUpdate"] == "user_message_chunk" {
        if let Some(display) = user_text(&u["content"]) {
            return Event::delta(false, display, text(&u["messageId"]));
        }
        return acp::ContentChunk::deserialize(u).map_or(Event::Ignore, |c| chunk(c, false, p));
    }
    update(p, None)
}

// Cursor omits priority and sometimes status on historical step lists.
fn cursor_update(raw: &V) -> std::borrow::Cow<'_, V> {
    use std::borrow::Cow;
    let mut update = Cow::Borrowed(raw);
    let path = match text(&raw["sessionUpdate"]) {
        "plan_update" => "/plan/entries",
        "plan" => "/entries",
        _ => return update,
    };
    if let Some(steps) = raw.pointer(path).and_then(V::as_array)
        && steps
            .iter()
            .filter_map(V::as_object)
            .any(|s| !s.contains_key("priority") || !s.contains_key("status"))
        && let Some(entries) = update.to_mut().pointer_mut(path).and_then(V::as_array_mut)
    {
        for fields in entries.iter_mut().filter_map(V::as_object_mut) {
            fields
                .entry("priority")
                .or_insert_with(|| json!(acp::PlanEntryPriority::Medium));
            fields
                .entry("status")
                .or_insert_with(|| json!(acp::PlanEntryStatus::Pending));
        }
    }
    update
}

fn checklist(id: Option<acp::PlanId>, entries: Vec<acp::PlanEntry>, raw: &V) -> Event {
    // ACP skips malformed entries. Only an explicit empty list clears a checklist.
    if entries.iter().all(|e| e.content.trim().is_empty())
        && !raw["entries"].as_array().is_some_and(Vec::is_empty)
    {
        return Event::Ignore;
    }
    plan(id, entries, String::new())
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
fn plan_updates_preserve_legacy_steps_and_reject_invalid_clears() {
    use tedr_protocol::timeline::{ContentBlock::PlanStep, StepState};
    let p = json!({"update":{"sessionUpdate":"plan","entries":[
        {"content":"done","priority":"high","status":"completed"},
        {"content":"next"}
    ]}});
    for event in [update(&p, None), replay_chunk(&p)] {
        let Event::Tool(rows) = event else {
            panic!("expected steps")
        };
        assert!(matches!(
            rows[0].blocks.as_slice(),
            [
                PlanStep {
                    state: StepState::Completed,
                    ..
                },
                PlanStep {
                    state: StepState::Pending,
                    ..
                }
            ]
        ));
    }
    for entries in [
        json!([{"content":42}]),
        json!("invalid"),
        json!([{"content":" "}]),
    ] {
        let p = json!({"update":{"sessionUpdate":"plan","entries":entries}});
        assert!(matches!(replay_chunk(&p), Event::Ignore));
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
        let Event::Tool(mut rows) = event(&v, "s", "t", None) else {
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
    previous: Owners,
    done: oneshot::Sender<Result<()>>,
}

#[derive(Default, Clone)]
pub(crate) struct Acceptance(Arc<Mutex<Option<Awaiting>>>);

impl Acceptance {
    async fn prompt(
        &self,
        pipe: &Pipe,
        native: &str,
        id: &str,
        activity: &mut Activity,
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
                previous: activity.begin(),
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
        if event.get("method").is_some()
            && prompt_id(p).is_some_and(|id| pending.previous.contains_key(id))
        {
            return;
        }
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
                ) if belongs_to(event, &pending.native) && event.get("id").is_some() => Ok(()),
                _ => return,
            };
        if let Some(pending) = slot.take() {
            let _ = pending.done.send(accepted);
        }
    }
}

#[test]
fn foreign_questions_cannot_accept_or_block_the_current_prompt() {
    let acceptance = Acceptance::default();
    let (done, mut wait) = oneshot::channel();
    *acceptance.0.lock().unwrap() = Some(Awaiting {
        native: "here".into(),
        request: "prompt".into(),
        previous: Default::default(),
        done,
    });
    for method in [
        "cursor/ask_question",
        "cursor/create_plan",
        "session/request_permission",
    ] {
        let frame = json!({"id":4,"method":method,"params":{"sessionId":"elsewhere"}});
        acceptance.observe(&frame);
        assert!(matches!(
            event(&frame, "here", "prompt", None),
            Event::Ignore
        ));
    }
    let mut frame = json!({"id":5,"method":"session/request_permission","params":{}});
    acceptance.observe(&frame);
    assert!(matches!(
        wait.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    frame["method"] = json!("cursor/ask_question");
    acceptance.observe(&frame);
    wait.try_recv().unwrap().unwrap();
}

// Cursor rejects these requests before allocating or loading a session.
pub(crate) fn services_failed(method: &str, error: &V) -> bool {
    error["code"] == -32603
        && matches!(
            (method, error["data"]["message"].as_str()),
            (
                "session/new" | "session/load",
                Some("Failed to initialize session services")
            ) | (
                "cursor/list_available_models",
                Some("Failed to initialize ACP services")
            )
        )
}

#[test]
fn only_retry_before_session_creation() {
    let e = json!({"code":-32603,"data":{"message":"Failed to initialize session services"}});
    assert!(services_failed("session/new", &e));
    assert!(!services_failed("session/prompt", &e));
    assert!(!services_failed("session/load", &json!({"code":-32603})));
}

pub(super) async fn service_call(pipe: &Pipe, method: &str, params: V) -> Result<V> {
    for _ in 0..2 {
        match pipe.call(method, params.clone()).await {
            Err(e) if matches!(AgentError::of(&e), Some(AgentError::CursorServices)) => continue,
            result => return result,
        }
    }
    pipe.call(method, params).await
}

async fn request(
    pipe: &Pipe,
    req: impl agent_client_protocol::JsonRpcRequest + serde::Serialize,
) -> Result<V> {
    service_call(pipe, req.method(), serde_json::to_value(&req)?).await
}

pub(super) async fn initialize(pipe: &Pipe, info: V) -> Result<&'static str> {
    let caps = acp::ClientCapabilities::new()
        .session(
            acp::ClientSessionCapabilities::new().compaction(acp::CompactionCapabilities::new()),
        )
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
pub(super) struct Config {
    model: Option<acp::SessionConfigId>,
    thinking: Option<acp::SessionConfigId>,
    levels: Option<Vec<String>>,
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
        self.read_config(&v);
        Ok(())
    }
    pub(crate) fn restored_entries(
        &mut self,
    ) -> Result<Vec<tedr_protocol::timeline::Entry>, tedr_protocol::timeline::HistoryIssue> {
        let replay = self.pipe.take_replay();
        if self.configs.is_none()
            && let Some(options) = replay.config()
        {
            let current = self.settings.model.as_deref();
            if current.is_none()
                || options_of(options, Category::Model).next().and_then(value) == current
            {
                self.config(options);
            }
        }
        replay.project()
    }
    fn read_config<'a>(&mut self, response: &'a V) -> (Option<&'a str>, Option<&'a str>) {
        let options = &response["configOptions"];
        let (model, thinking) = self.config(options);
        if model.is_some() {
            return (model, thinking);
        }
        let fallback = response["models"]["currentModelId"]
            .as_str()
            .or(response["currentModelId"].as_str());
        if fallback.is_some() && self.settings.model.as_deref() != fallback {
            self.settings.model = fallback.map(str::to_owned);
            if !options.is_array() {
                self.settings.thinking = None;
                self.configs = None;
            }
        }
        (fallback, thinking)
    }
    pub fn config<'a>(&mut self, options: &'a V) -> (Option<&'a str>, Option<&'a str>) {
        if !options.is_array() {
            return (None, None);
        }
        let model = options_of(options, Category::Model).next();
        let thinking = options_of(options, Category::ThoughtLevel).next();
        let id = |o: &V| {
            o["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(acp::SessionConfigId::new)
        };
        let selected = (model.and_then(value), thinking.and_then(value));
        if let Some(model) = selected.0 {
            self.settings.model = Some(model.into());
        }
        self.settings.thinking = selected.1.map(str::to_owned);
        self.configs = Some(Config {
            model: model.and_then(id),
            thinking: thinking.and_then(id),
            levels: thinking
                .filter(|o| o["options"].is_array())
                .map(models::levels),
        });
        selected
    }
    pub(crate) fn session_levels(&self) -> Option<Vec<String>> {
        self.configs.as_ref()?.levels.clone()
    }
    pub(super) async fn configure_cursor(&mut self, field: &str, value: &str) -> Result<()> {
        ensure!(field != "permission");
        let id = self.configs.as_ref().and_then(|c| match field {
            "model" => c.model.as_ref(),
            _ => c.thinking.as_ref(),
        });
        let response = if let Some(id) = id {
            request(
                &self.pipe,
                acp::SetSessionConfigOptionRequest::new(
                    self.native.clone(),
                    id.clone(),
                    acp::SessionConfigValueId::new(value),
                ),
            )
            .await?
        } else {
            ensure!(field == "model", "Cursor 未提供该选项");
            self.pipe
                .call(
                    "session/set_model",
                    json!({"sessionId":self.native,"modelId":value}),
                )
                .await?
        };
        let (model, thinking) = self.read_config(&response);
        let current = if field == "model" { model } else { thinking };
        ensure!(current == Some(value), "Cursor 未确认设置");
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
            .prompt(
                &self.pipe,
                &self.native,
                id,
                &mut self.cursor_activity,
                input,
                stop,
            )
            .await
    }
    pub(super) async fn interrupt_cursor(&self) -> Result<()> {
        let cancel = acp::CancelNotification::new(self.native.clone());
        self.pipe
            .write(json!({"jsonrpc":"2.0","method":cancel.method(),"params":cancel}))
            .await
    }
}

pub(super) fn options_of(options: &V, expected: Category) -> impl Iterator<Item = &V> {
    items(options).iter().filter(move |o| {
        let key = if o["category"].is_string() {
            &o["category"]
        } else {
            &o["id"]
        };
        Category::deserialize(key).is_ok_and(|c| c == expected)
    })
}

#[test]
fn partial_cursor_config_preserves_explicit_categories() {
    let p = json!({"update":{"sessionUpdate":"config_option_update","configOptions":[
        {"id":"model","category":"extension","currentValue":"ignore"},
        {"id":"model","currentValue":"a"},
        {"id":"effort","category":"thought_level","options":[{"value":"low"}]}
    ]}});
    let Event::Config(options) = update(&p, None) else {
        panic!("missing config")
    };
    assert_eq!(config_update(&p["update"]), Some(&options));
    assert_eq!(
        options_of(&options, Category::Model).next().and_then(value),
        Some("a")
    );
    assert_eq!(
        options_of(&options, Category::ThoughtLevel)
            .flat_map(models::levels)
            .collect::<Vec<_>>(),
        ["low"]
    );
    let invalid = json!({"update":{"sessionUpdate":"config_option_update","configOptions":null}});
    assert!(matches!(update(&invalid, None), Event::Ignore));
}

fn value(option: &V) -> Option<&str> {
    option["currentValue"].as_str()
}
