//! Adapted from Orca bab3c9a4 session-scanner-codex-request-text and journal-codex-history.
//! Copyright (c) 2026 Lovecast Inc., MIT. See core/UPSTREAM.md.
use super::*;
use tedr_protocol::timeline::TurnStatus;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Journal {
    #[serde(skip)]
    first_row: usize,
    opener: Option<V>,
    compacted: bool,
    completed: std::collections::HashSet<String>,
    ids: HashMap<String, String>,
    pending: Vec<Observation>,
    submission_images: HashMap<String, Vec<String>>,
    pending_images: usize,
    image_source: Option<(u64, Vec<String>)>,
    image_prompt: Option<String>,
}
fn image_slots(item: &V) -> impl Iterator<Item = &V> + Clone {
    items(&item["content"])
        .iter()
        .filter(|b| {
            matches!(
                text(&b["type"]),
                "local_image" | "LocalImage" | "localImage" | "image" | "Image" | "input_image"
            )
        })
        .chain(items(&item["images"]))
}
fn image_data(block: &V) -> Option<&str> {
    block
        .as_str()
        .or(block["image_url"].as_str())
        .or(block["url"].as_str())
        .filter(|s| s.starts_with("data:image/") && s.len() <= 8 * 1024 * 1024)
}
fn submission(item: &V) -> Option<&str> {
    ["clientUserMessageId", "client_id", "clientId"]
        .into_iter()
        .find_map(|key| item[key].as_str().filter(|id| !id.is_empty()))
}
#[derive(Serialize, Deserialize)]
struct Observation {
    role: String,
    native: Option<String>,
    row: String,
    #[serde(default)]
    body: String,
    sources: Vec<String>,
}
impl Journal {
    fn observe(
        &mut self,
        role: &str,
        body: &str,
        origin: &str,
        native: Option<&str>,
        row: &str,
    ) -> Option<String> {
        let key = native.map(|id| format!("{role}:{id}"));
        if let Some(saved) = key.as_ref().and_then(|k| self.ids.get(k)) {
            return Some(saved.clone());
        }
        let mirror = self.pending.iter_mut().find(|entry| {
            !body.is_empty()
                && entry.role == role
                && entry.body == body
                && !entry.sources.iter().any(|s| s == origin)
                && (native.is_none() || entry.native.is_none())
        });
        let matched = if let Some(entry) = mirror {
            entry.sources.push(origin.into());
            if let Some(id) = native {
                entry.native = Some(id.into());
            }
            Some(entry.row.clone())
        } else {
            self.pending.retain(|entry| entry.sources.len() < 3);
            self.pending.push(Observation {
                role: role.into(),
                native: native.map(str::to_owned),
                row: row.into(),
                body: body.into(),
                sources: vec![origin.into()],
            });
            None
        };
        if let Some(key) = key {
            self.ids
                .insert(key, matched.clone().unwrap_or_else(|| row.into()));
        }
        matched
    }
}

fn wrapped(body: &str) -> bool {
    [
        "# Files mentioned by the user:",
        "# Context from my IDE:",
        "# Chrome tabs:",
        "<page-comment-context>",
        "# Active file:",
    ]
    .iter()
    .any(|prefix| body.starts_with(prefix))
}

pub(crate) fn codex_title(source: &str) -> Option<String> {
    let (body, _) = request(source)?;
    if body.is_empty() || wrapped(&body) || body.starts_with("Files mentioned by the user:") {
        return None;
    }
    Some(body)
}

fn request(source: &str) -> Option<(String, Vec<String>)> {
    let normalized = source.replace("\r\n", "\n");
    let body = normalized.trim_start();
    if [
        "# AGENTS.md instructions for ",
        "<environment_context>",
        "<permissions instructions>",
        "<collaboration_mode>",
        "<app-context>",
        "<skills_instructions>",
    ]
    .iter()
    .any(|prefix| body.starts_with(prefix))
    {
        return None;
    }
    let mut names = Vec::new();
    if wrapped(body)
        && let Some((start, marker)) = ["\n## My request:\n", "\n## My request for Codex:\n"]
            .into_iter()
            .filter_map(|m| body.rfind(m).map(|i| (i, m)))
            .max_by_key(|p| p.0)
    {
        for line in body[..start].lines() {
            if let Some((name, _)) = line
                .trim_start()
                .strip_prefix("## ")
                .and_then(|s| s.split_once(": "))
            {
                let base = name.rsplit(['/', '\\']).next().unwrap_or_default().trim();
                if !base.is_empty() && base.contains('.') {
                    names.push(base.to_string());
                }
            }
        }
        let mut typed = body[start + marker.len()..].trim();
        if !names.is_empty()
            && let Some((prefix, tail)) = typed.split_once("<image name=\"")
            && tail.ends_with("</image>")
        {
            typed = prefix.trim();
        }
        return Some((typed.to_owned(), names));
    }
    Some((source.trim().to_owned(), names))
}
pub(super) fn task_status(p: &V) -> Option<TurnStatus> {
    match text(&p["type"]) {
        "task_started" => Some(TurnStatus::Running),
        "turn_aborted" => Some(TurnStatus::Interrupted),
        "task_failed" => Some(TurnStatus::Failed),
        "task_complete" if !p["error"].is_null() => Some(TurnStatus::Failed),
        "task_complete" => Some(TurnStatus::Completed),
        _ => None,
    }
}

fn millis(value: &V) -> Option<u64> {
    value
        .as_u64()
        .map(|v| if v < 10_000_000_000 { v * 1000 } else { v })
        .or_else(|| {
            chrono::DateTime::parse_from_rfc3339(value.as_str()?)
                .ok()?
                .timestamp_millis()
                .try_into()
                .ok()
        })
}
impl Reader {
    pub(super) fn codex_snapshot(&mut self, mut row: V) {
        if let Some((status, elapsed)) = self.mark.settled.get(text(&row["turn"]["id"])) {
            row["turn"]["status"] = json!(status);
            row["turn"]["durationMs"] = json!(elapsed);
        }
        let id = text(&row["id"]);
        if let Some(&index) = self.positions.get(id) {
            if self.rows[index]["status"] != "removed" {
                self.rows[index] = row;
            }
        } else {
            self.positions.insert(id.to_owned(), self.rows.len());
            self.rows.push(row);
        }
    }

    fn helper_rows(&mut self, rows: Vec<tedr_protocol::timeline::Entry>) {
        for mut row in rows {
            if row.turn.id.is_empty() {
                if !self.mark.native_turn {
                    continue;
                }
                row.turn.id.clone_from(&self.mark.turn);
            }
            row.id = tedr_protocol::timeline::tool_row_id(&row.turn.id, &row.id);
            let mut value = json!(row);
            value["origin"] = json!("native");
            self.codex_snapshot(value);
        }
    }
    fn select_turn(&mut self, turn: &str) {
        let mark = &mut self.mark;
        if mark.turn != turn {
            if mark.native_turn {
                mark.suspended.insert(
                    std::mem::take(&mut mark.turn),
                    (std::mem::take(&mut mark.journal), mark.started, mark.own),
                );
            }
            (mark.journal, mark.started, mark.own) =
                mark.suspended.remove(turn).unwrap_or_else(|| {
                    (
                        Journal {
                            first_row: self.rows.len(),
                            ..Default::default()
                        },
                        None,
                        false,
                    )
                });
            turn.clone_into(&mut mark.turn);
        }
        mark.native_turn = true;
    }
    pub(super) fn codex(&mut self, id: String, v: &V) {
        let p = &v["payload"];
        let turn = p["turn_id"].as_str().or(p["turnId"].as_str());
        if let Some(turn) = turn.filter(|s| !s.is_empty() && v["type"] != "session_meta") {
            let closed = self.mark.settled.contains_key(turn);
            if closed
                && (v["type"] == "turn_context"
                    || matches!(
                        text(&p["type"]),
                        "task_started"
                            | "item_started"
                            | "task_complete"
                            | "task_failed"
                            | "turn_aborted"
                    ))
            {
                return;
            }
            // A delayed item does not change the owner of the next untagged record.
            let resume = (self.mark.native_turn
                && (closed || self.mark.suspended.contains_key(turn))
                && v["type"] != "turn_context"
                && p["type"] != "task_started")
                .then(|| self.mark.turn.clone());
            self.select_turn(turn);
            self.codex_record(id, v);
            if closed {
                self.mark.native_turn = false;
            }
            if let Some(current) = resume {
                self.select_turn(&current);
            }
        } else {
            self.codex_record(id, v);
        }
    }
    fn codex_record(&mut self, id: String, v: &V) {
        let p = &v["payload"];
        let source = text(&v["type"]);
        let kind = text(&p["type"]);
        if source == "session_meta" {
            self.positions.clear();
            self.mark.paginated = p["history_mode"] == "paginated";
            self.mark.segment = text(&p["id"]).into();
            self.mark.helpers = Default::default();
            self.mark.suspended.clear();
            self.mark.settled.clear();
            self.mark.started = None;
            self.mark.native_turn = false;
            self.mark.turn.clear();
            self.mark.own = false;
            self.mark.journal = Journal::default();
            return;
        }
        // Orca isCodexVisibleHistoryRecord: completed items own paginated prose.
        if self.mark.paginated {
            if source == "response_item"
                && matches!(kind, "message" | "reasoning" | "image_generation_call")
            {
                if kind == "message" && p["role"] == "user" {
                    let images: Vec<_> = image_slots(p)
                        .map(|b| image_data(b).unwrap_or_default().to_owned())
                        .collect();
                    if let Some(client) = submission(p) {
                        if !images.is_empty() {
                            self.mark
                                .journal
                                .submission_images
                                .insert(client.into(), images);
                        }
                        return;
                    }
                    if images.is_empty() {
                        return;
                    }
                    // Anonymous overlapping sources cannot be assigned by text or arrival order.
                    let journal = &mut self.mark.journal;
                    journal.pending_images += 1;
                    if journal.pending_images > 1 {
                        journal.image_source = None;
                        journal.image_prompt = None;
                        return;
                    }
                    journal.image_prompt = request(
                        &items(&p["content"])
                            .iter()
                            .filter_map(|b| b["text"].as_str())
                            .filter(|s| {
                                !s.trim_start().starts_with("<image name=")
                                    && s.trim() != "</image>"
                            })
                            .collect::<Vec<_>>()
                            .join("\n"),
                    )
                    .map(|(body, _)| body);
                    journal.image_source = v["ordinal"].as_u64().map(|n| (n, images));
                }
                return;
            }
            if source == "event_msg" && matches!(kind, "user_message" | "agent_message") {
                return;
            }
        }
        if source == "turn_context" {
            return;
        }
        if source == "event_msg" && kind == "task_started" {
            self.mark.started = self
                .mark
                .started
                .or_else(|| millis(&p["started_at"]))
                .or_else(|| millis(&v["timestamp"]));
            return;
        }
        if source == "event_msg"
            && let Some(status) = task_status(p)
        {
            if status == TurnStatus::Failed && !p["error"].is_null() {
                let reason = crate::providers::codex::turn_error(&p["error"]);
                self.say(format!("{id}:error"), "error", cut(reason.into()));
            }
            let elapsed = p["duration_ms"].as_u64().or_else(|| {
                millis(&p["completed_at"])
                    .or_else(|| millis(&v["timestamp"]))?
                    .checked_sub(self.mark.started?)
            });
            let first = self.mark.journal.first_row;
            if self.mark.native_turn {
                self.mark
                    .settled
                    .insert(self.mark.turn.clone(), (status, elapsed));
            }
            if let Some(mut opener) = self.mark.journal.opener.take()
                && !self.mark.own
                && !self.rows[first..].iter().any(|r| r["id"] == opener["id"])
            {
                opener["turn"]["status"] = json!(status);
                opener["turn"]["durationMs"] = json!(elapsed);
                self.rows.push(opener);
            }
            if !self.mark.turn.is_empty() {
                for row in self.rows[first..]
                    .iter_mut()
                    .rev()
                    .filter(|r| r["turn"]["id"] == self.mark.turn)
                {
                    row["turn"]["status"] = json!(status);
                    row["turn"]["durationMs"] = json!(elapsed);
                }
            }
            self.mark.native_turn = false;
            self.mark.started = None;
            self.mark.own = false;
            self.mark.journal = Journal::default();
            return;
        }
        let started = source == "event_msg" && kind == "item_started";
        let typed = started || (source == "event_msg" && kind == "item_completed");
        let it = if typed { &p["item"] } else { p };
        if typed && matches!(text(&it["type"]), "ContextCompaction" | "contextCompaction") {
            if !started && !self.mark.journal.compacted && !self.mark.turn.is_empty() {
                self.mark.journal.compacted = true;
                self.say(
                    format!("codex:compaction:{}", self.mark.turn),
                    "notice",
                    "已压缩上下文".into(),
                );
            }
            return;
        }
        let mut id = id;
        if typed
            && self.mark.paginated
            && let Some(key) = it["id"].as_str().filter(|s| !s.is_empty())
        {
            if started && self.mark.journal.completed.contains(key) {
                return;
            }
            if !started {
                self.mark.journal.completed.insert(key.into());
            }
            id = format!(
                "native:{}:{}:{}:{key}",
                self.mark.segment,
                self.mark.turn.len(),
                self.mark.turn
            );
        }
        if typed
            && matches!(
                text(&it["type"]),
                "CollabAgentToolCall" | "collabAgentToolCall"
            )
        {
            let rows = self.mark.helpers.call(it, started, &self.mark.turn);
            self.helper_rows(rows);
            return;
        }
        if (typed && matches!(text(&it["type"]), "ImageGeneration" | "imageGeneration"))
            || (source == "response_item" && kind == "image_generation_call")
        {
            if source == "response_item" && v["ordinal"].is_number() {
                return;
            }
            if !self.mark.own
                && let Some(mut image) = crate::providers::orca_codex_image::generation(it)
            {
                image.turn.id.clone_from(&self.mark.turn);
                image.id = format!("native:{}:media:{}", self.mark.turn, image.id);
                let mut row = json!(image);
                row["origin"] = json!("native");
                self.codex_snapshot(row);
            }
            return;
        }
        let role = match (source, text(&it["type"])) {
            ("event_msg", "UserMessage" | "userMessage" | "user_message") => "user",
            ("event_msg", "AgentMessage" | "agentMessage" | "agent_message") => "assistant",
            ("response_item", "message") => text(&it["role"]),
            _ => "",
        };
        if matches!(role, "user" | "assistant") {
            if started && role == "user" {
                return;
            }
            let raw = it["text"]
                .as_str()
                .or(it["message"].as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| content(&it["content"]));
            let (body, names) = if role == "user" {
                if let Some(rows) = self.mark.helpers.notification(&raw) {
                    self.helper_rows(rows);
                    return;
                }
                let Some(pair) = request(&raw) else { return };
                pair
            } else {
                (raw, vec![])
            };
            let origin = if typed { "typed" } else { source };
            let native_id = it["id"].as_str().filter(|s| !s.is_empty());
            let item_id = native_id.unwrap_or(&id);
            let client = submission(it);
            let row_id = client.unwrap_or(&id);
            let phase = it["phase"].as_str().or(p["phase"].as_str());
            if !self.mark.native_turn
                && role == "user"
                && self
                    .mark
                    .journal
                    .pending
                    .last()
                    .is_some_and(|r| r.role != role || r.sources.iter().any(|s| s == origin))
            {
                self.mark.journal = Journal::default();
            }
            let scoped = native_id.filter(|_| self.mark.native_turn);
            let observed = if self.mark.paginated {
                let key = format!("{role}:{item_id}");
                self.mark.journal.ids.insert(key, row_id.to_owned())
            } else {
                self.mark
                    .journal
                    .observe(role, &body, origin, scoped, row_id)
            };
            if let Some(saved) = observed {
                if let Some(row) = self.rows.iter_mut().rev().find(|r| r["id"] == saved) {
                    if self.mark.paginated && role == "assistant" && !started && !body.is_empty() {
                        row["text"] = json!(body);
                    }
                    if let Some(phase) = phase {
                        row["turn"]["phase"] = json!(phase);
                    }
                    if typed {
                        row["turn"]["itemId"] = json!(item_id);
                    }
                    return;
                }
                if !self.mark.paginated || role != "assistant" || started {
                    return;
                }
            }
            let before = self.rows.len();
            if role == "user" {
                self.user(id.clone(), client, &body);
                let mut slots = image_slots(it).peekable();
                let journal = &mut self.mark.journal;
                let inline = client
                    .and_then(|id| journal.submission_images.remove(id))
                    .or_else(|| {
                        slots.peek()?;
                        journal.pending_images = journal.pending_images.saturating_sub(1);
                        let prompt = journal.image_prompt.take();
                        let (n, images) = journal.image_source.take()?;
                        (prompt.as_deref() == Some(body.as_str()) && v["ordinal"].as_u64()? > n)
                            .then_some(images)
                    })
                    .filter(|images| images.len() == slots.clone().count())
                    .unwrap_or_default();
                for i in 0..names.len().max(slots.clone().count()) {
                    let data = slots
                        .next()
                        .and_then(image_data)
                        .or_else(|| inline.get(i).map(String::as_str).filter(|s| !s.is_empty()));
                    if let Some(data) = data {
                        self.push(json!({"id":format!("{id}:image:{i}"),"kind":"image","text":"","image":data}));
                    } else {
                        let label = names.get(i).map_or_else(
                            || "附件不可用".into(),
                            |name| format!("{name} · 附件不可用"),
                        );
                        self.say(format!("{id}:file:{i}"), "attachment", label);
                    }
                }
            } else if self.mark.own
                && self.mark.native_turn
                && typed
                && !started
                && let (Some(submission), Some(item)) =
                    (self.mark.linked.get(&self.mark.turn), native_id)
                && !body.trim().is_empty()
            {
                self.rows.push(
                    json!({"id":format!("{submission}:assistant:{item}"),"kind":role,
                    "turn":{"id":self.mark.turn},"text":body,"origin":"native","linked":true}),
                );
            } else {
                self.say(id.clone(), role, body);
            }
            if let Some(row) = self.rows.get_mut(before)
                && !self.mark.turn.is_empty()
            {
                row["turn"]["itemId"] = json!(item_id);
                if let Some(phase) = phase {
                    row["turn"]["phase"] = json!(phase);
                }
                if role == "user" && self.mark.native_turn && self.mark.journal.opener.is_none() {
                    self.mark.journal.opener = Some(row.clone());
                }
            }
            return;
        }
        if typed {
            if started {
                let mut running = it.clone();
                running["status"] = json!("running");
                self.item(id, &running);
            } else {
                self.item(id, it);
            }
            return;
        }
        if source != "response_item" {
            return;
        }
        let call = p["call_id"].as_str().or(p["id"].as_str()).unwrap_or(&id);
        match kind {
            "function_call" | "custom_tool_call" => {
                let args = p["arguments"]
                    .as_str()
                    .and_then(|v| serde_json::from_str::<V>(v).ok())
                    .unwrap_or_else(|| p["arguments"].clone());
                let input = if args.is_null() { &p["input"] } else { &args };
                self.call(call, text(&p["name"]), input);
            }
            "function_call_output" | "custom_tool_call_output" => {
                self.result(call, content(&p["output"]))
            }
            "reasoning" => self.say(id, "thinking", content(&p["summary"])),
            _ => {}
        }
    }
}
#[test]
fn paginated_generation_has_one_preview_and_corrupt_data_stays_private() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("images.jsonl");
    let png = "iVBORw0KGgo=";
    let lines = [
        json!({"ordinal":0,"type":"response_item","payload":{"type":"image_generation_call","id":"ig_2","status":"completed","result":png}}),
        json!({"ordinal":1,"type":"event_msg","payload":{"type":"item_completed","item":{"type":"ImageGeneration","id":"ig_2","status":"completed","result":png}}}),
        json!({"type":"response_item","payload":{"type":"image_generation_call","id":"big","status":"completed","result":"A".repeat(9000)}}),
        json!({"type":"response_item","payload":{"type":"image_generation_call","id":"bad","status":"completed","result":"%%%"}}),
        json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"ImageGeneration","id":"g","result":png}}}),
    ];
    fs::write(
        &path,
        lines.iter().map(|v| format!("{v}\n")).collect::<String>(),
    )?;
    let rows = read(&path, "codex", None)?.rows;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["turn"]["itemId"], "ig_2");
    assert_eq!(rows[0]["image"], format!("data:image/png;base64,{png}"));
    for row in &rows[1..] {
        assert_eq!(row["text"], "图片已生成，预览不可用");
        assert!(row["image"].is_null());
    }
    Ok(())
}

#[test]
fn compaction_items_collapse_per_turn_across_imports() -> Result<()> {
    use std::io::Write;
    let root = tempfile::tempdir()?;
    let path = root.path().join("history.jsonl");
    let mut out = fs::File::create(&path)?;
    let mut mark = None;
    for turn in ["first", "second"] {
        for (event, id, expected) in [
            ("item_started", "a", 0),
            ("item_completed", "a", 1),
            ("item_completed", "b", 0),
        ] {
            let frame = json!({"type":"event_msg","payload":{"type":event,"turn_id":turn,"item":{"type":"ContextCompaction","id":id}}});
            writeln!(out, "{frame}")?;
            let news = read(&path, "codex", mark)?;
            assert_eq!(news.rows.len(), expected);
            if expected == 1 {
                assert_eq!(news.rows[0]["id"], format!("codex:compaction:{turn}"));
            }
            mark = serde_json::from_value(json!(news.mark))?;
        }
    }
    assert_eq!(read(&path, "codex", None)?.rows.len(), 2);
    Ok(())
}

#[test]
fn split_lifecycle_replaces_started_and_keeps_terminal() -> Result<()> {
    use std::io::Write;
    let root = tempfile::tempdir()?;
    let path = root.path().join("history.jsonl");
    let mut out = fs::File::create(&path)?;
    let event = |kind, body| json!({"type":"event_msg","payload":{"turn_id":"t","type":kind,"item":{"type":"AgentMessage","id":"answer","text":body}}});
    let mut mark = None;
    let mut saved = std::collections::BTreeMap::new();
    for (i,v) in [
        json!({"type":"session_meta","payload":{"history_mode":"paginated","id":"session"}}),
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t","started_at":100}}),
        json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":"t","item":{"type":"UserMessage","id":"user","client_id":"client","text":"question"}}}),
        event("item_started","part"), event("item_completed","complete"), event("item_started","late"),
        json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":"t","completed_at":108}}),
    ].into_iter().enumerate() {
        writeln!(out,"{v}")?;
        let news=read(&path,"codex",mark)?;
        for row in news.rows {saved.insert(text(&row["id"]).to_owned(),row);}
        mark=serde_json::from_value(json!(news.mark))?;
        if i==3 {assert!(saved.values().any(|r|r["text"]=="part"));}
    }
    assert_eq!(saved.len(), 2);
    assert!(saved.values().any(|r| r["text"] == "complete"));
    assert_eq!(saved["client"]["turn"]["durationMs"], 8000);
    assert_eq!(saved["client"]["turn"]["status"], "completed");
    assert_eq!(read(&path, "codex", None)?.rows.len(), 2);
    Ok(())
}
#[test]
fn interleaved_images_follow_submission_identity() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rollout.jsonl");
    let raw = |n, client, data| json!({"ordinal":n,"type":"response_item","payload":{"type":"message","role":"user","clientUserMessageId":client,"content":[{"type":"input_text","text":"same"},{"type":"input_image","image_url":data}]}});
    let done = |n, client| json!({"ordinal":n,"type":"event_msg","payload":{"type":"item_completed","turn_id":"t","item":{"type":"UserMessage","id":format!("u{n}"),"client_id":client,"content":[{"type":"text","text":"same"},{"type":"local_image","path":"tmp/private.png"}]}}});
    let a = "data:image/png;base64,AA==";
    let b = "data:image/png;base64,AQ==";
    let events = [
        json!({"type":"session_meta","payload":{"id":"history","history_mode":"paginated"}}),
        json!({"type":"turn_context","payload":{"turn_id":"t"}}),
        raw(1, "a", a),
        raw(2, "b", b),
        done(3, "a"),
        done(4, "b"),
        raw(5, "", a),
        raw(6, "", b),
        done(7, ""),
        done(8, ""),
    ];
    let mut mark = None;
    let mut rows = vec![];
    for i in 1..=events.len() {
        fs::write(
            &path,
            events[..i]
                .iter()
                .map(|v| format!("{v}\n"))
                .collect::<String>(),
        )?;
        let page = read(&path, "codex", mark)?;
        rows.extend(page.rows);
        mark = serde_json::from_value(json!(page.mark))?;
    }
    assert_eq!(rows, read(&path, "codex", None)?.rows);
    assert_eq!(rows[1]["image"], a);
    assert_eq!(rows[3]["image"], b);
    assert_eq!(rows.len(), 8);
    for pair in rows[4..].as_chunks::<2>().0 {
        assert_eq!(pair[0]["text"], "same");
        assert_eq!(pair[1]["kind"], "attachment");
        assert_eq!(pair[1]["text"], "附件不可用");
        assert!(pair[1]["image"].is_null());
    }
    Ok(())
}

#[test]
fn missing_first_image_does_not_shift_second_slot() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rollout.jsonl");
    let b = "data:image/png;base64,AQ==";
    let events = [
        json!({"type":"session_meta","payload":{"id":"history","history_mode":"paginated"}}),
        json!({"type":"turn_context","payload":{"turn_id":"t"}}),
        json!({"ordinal":1,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"same"},{"type":"input_image","image_url":"file:///missing"},{"type":"input_image","image_url":b}]}}),
        json!({"ordinal":2,"type":"event_msg","payload":{"type":"item_completed","turn_id":"t","item":{"type":"UserMessage","id":"u","content":[{"type":"text","text":"same"},{"type":"local_image","path":"missing"},{"type":"LocalImage","path":"second"}]}}}),
    ];
    fs::write(
        &path,
        events.iter().map(|v| format!("{v}\n")).collect::<String>(),
    )?;
    let rows = read(&path, "codex", None)?.rows;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1]["text"], "附件不可用");
    assert_eq!(rows[2]["image"], b);
    assert!(text(&rows[2]["id"]).ends_with(":image:1"));
    Ok(())
}

#[test]
fn intervening_usage_does_not_detach_local_image() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rollout.jsonl");
    let events = [
        json!({"type":"session_meta","payload":{"id":"history","history_mode":"paginated"}}),
        json!({"type":"turn_context","payload":{"turn_id":"t"}}),
        json!({"ordinal":12,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"图片"},{"type":"input_image","image_url":"data:image/png;base64,AA=="}]}}),
        json!({"ordinal":13,"type":"event_msg","payload":{"type":"token_count"}}),
        json!({"ordinal":14,"type":"event_msg","payload":{"type":"item_completed","turn_id":"t","item":{"type":"UserMessage","id":"u","content":[{"type":"text","text":"图片"},{"type":"local_image","path":"tmp/test.png"}]}}}),
    ];
    fs::write(
        &path,
        events.iter().map(|v| format!("{v}\n")).collect::<String>(),
    )?;
    let rows = read(&path, "codex", None)?.rows;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1]["kind"], "image");
    Ok(())
}
#[tokio::test]
async fn paginated_steer_mirrors_across_reads() -> Result<()> {
    use std::io::Write;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rollout.jsonl");
    let mut out = fs::File::create(&path)?;
    writeln!(
        out,
        "{}",
        json!({"type":"session_meta","payload":{"history_mode":"paginated","id":"thread"}})
    )?;
    writeln!(
        out,
        "{}",
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"turn"}})
    )?;
    let mut mark = None;
    let store = crate::storage::Store::open(dir.path())?;
    for (n, body) in [(34697, "菜单"), (34951, "快捷键")] {
        let mut raw = vec![json!({"type":"input_text","text":body})];
        let mut blocks = vec![json!({"type":"text","text":body})];
        if n == 34951 {
            raw.extend([json!({"type":"input_text","text":"<image name=[Image #1] path=\"tmp/example.png\">"}),json!({"type":"input_image","image_url":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="}),json!({"type":"input_text","text":"</image>"})]);
            blocks.push(json!({"type":"local_image","path":"tmp/example.png"}));
        }
        for record in [
            json!({"ordinal":n,"type":"response_item","payload":{"id":format!("msg_{n}"),"type":"message","role":"user","content":raw}}),
            json!({"ordinal":n+1,"type":"event_msg","payload":{"turn_id":"turn","type":"item_completed","item":{"type":"UserMessage","id":format!("item{n}"),"client_id":format!("client{n}"),"content":blocks}}}),
        ] {
            writeln!(out, "{record}")?;
            let next = read(&path, "codex", mark)?;
            store
                .import("s", next.rows, json!(next.mark), next.replace)
                .await?;
            mark = serde_json::from_value(json!(next.mark))?;
        }
        let answer = if n == 34697 {
            "先检查菜单"
        } else {
            "完成"
        };
        writeln!(
            out,
            "{}",
            json!({"type":"event_msg","payload":{"turn_id":"turn","type":"item_completed","item":{"type":"AgentMessage","id":format!("reply{n}"),"text":answer}}})
        )?;
    }
    writeln!(
        out,
        "{}",
        json!({"type":"event_msg","payload":{"turn_id":"turn","type":"task_complete"}})
    )?;
    let next = read(&path, "codex", mark)?;
    store
        .import("s", next.rows, json!(next.mark), next.replace)
        .await?;
    let rows = store.page("s", i64::MAX).await?.0;
    assert_eq!(rows, read(&path, "codex", None)?.rows);
    drop(store);
    assert_eq!(
        rows,
        crate::storage::Store::open(dir.path())?
            .page("s", i64::MAX)
            .await?
            .0
    );
    assert_eq!(
        rows.iter().map(|r| text(&r["kind"])).collect::<Vec<_>>(),
        ["user", "assistant", "user", "image", "assistant"]
    );
    assert_eq!(rows[2]["text"], "快捷键");
    let entries = rows
        .iter()
        .cloned()
        .map(serde_json::from_value::<tedr_protocol::timeline::Entry>)
        .collect::<serde_json::Result<Vec<_>>>()?;
    let turns = tedr_protocol::timeline::project_turns(0, entries.len(), |i| &entries[i]);
    assert_eq!(turns.len(), 1);
    for i in [1, 4] {
        assert!(!turns[0].folds(i, &entries[i]));
    }
    assert!(!json!(rows).to_string().contains("tmp/"));
    Ok(())
}
#[test]
fn incremental_replay_preserves_distinct_prompts() -> Result<()> {
    use std::io::Write;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history.jsonl");
    let mut out = fs::File::create(&path)?;
    writeln!(
        out,
        "{}",
        json!({"type":"turn_context","payload":{"turn_id":"t"}})
    )?;
    let user = |id| json!({"type":"response_item","payload":{"type":"message","role":"user","id":id,"content":[{"text":"继续"}]}});
    writeln!(out, "{}", user("u1"))?;
    let first = read(&path, "codex", None)?;
    let mark = serde_json::from_value(json!(first.mark))?;
    writeln!(out, "{}", user("u1"))?;
    writeln!(
        out,
        "{}",
        json!({"type":"event_msg","payload":{"type":"user_message","message":"继续"}})
    )?;
    writeln!(out, "{}", user("u2"))?;
    let next = read(&path, "codex", Some(mark))?;
    assert_eq!(next.rows.len(), 1);
    assert_eq!(
        [first.rows, next.rows].concat(),
        read(&path, "codex", None)?.rows
    );
    Ok(())
}
#[test]
fn helper_snapshots_and_notifications_have_one_identity() -> Result<()> {
    use std::io::Write;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rollout.jsonl");
    let mut file = fs::File::create(&path)?;
    let notify = r#"<subagent_notification>{"agent_id":"child","status":{"completed":"verified"}}</subagent_notification>"#;
    let mut incremental = std::collections::BTreeMap::new();
    let mut mark = None;
    for event in [
        json!({"type":"item_started","item":{"type":"CollabAgentToolCall","id":"wait","receiver_thread_ids":["child"],"prompt":"review files"}}),
        json!({"type":"item_completed","item":{"type":"CollabAgentToolCall","id":"wait","agents_states":{"child":{"status":"completed","message":"verified"}}}}),
        json!({"type":"user_message","message":notify}),
        json!({"type":"item_started","item":{"type":"CollabAgentToolCall","id":"late","receiverThreadIds":["child"]}}),
        json!({"type":"item_started","turn_id":"next","item":{"type":"CollabAgentToolCall","tool":"send_input","id":"more","receiver_thread_ids":["child"],"prompt":"verify again"}}),
        json!({"type":"item_completed","turn_id":"next","item":{"type":"CollabAgentToolCall","tool":"send_input","status":"completed","id":"more","agents_states":{"child":{"status":"completed","message":"verified"}}}}),
    ] {
        let mut payload = event;
        if payload["turn_id"].is_null() {
            payload["turn_id"] = json!("parent");
        }
        writeln!(file, "{}", json!({"type":"event_msg","payload":payload}))?;
        let news = read(&path, "codex", mark)?;
        for row in news.rows {
            incremental.insert(text(&row["id"]).to_owned(), row);
        }
        mark = serde_json::from_value(json!(news.mark))?;
    }
    let full = read(&path, "codex", None)?.rows;
    assert_eq!(full.len(), 4);
    assert_eq!(full[0]["text"], "review files");
    assert_eq!(full[0]["status"], "completed");
    assert_eq!(full[1]["text"], "verified");
    assert_eq!(full[2]["turn"]["id"], "next");
    assert_eq!(full[2]["blocks"][0]["input"], "verify again");
    assert_eq!(full[3]["callId"], "more");
    assert_eq!(full[3]["text"], "Sent input");
    for row in full {
        assert_eq!(incremental.remove(text(&row["id"])), Some(row));
    }
    assert!(incremental.is_empty());
    Ok(())
}

#[test]
fn helper_notifications_and_replayed_items_do_not_open_turns() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("test.jsonl");
    let notification = r#"<subagent_notification>{"agent_path":"a","status":{"completed":"ok"}}</subagent_notification>"#;
    assert!(request(&format!("解释 {notification}")).is_some());
    let message = |role, id, body| json!({"type":"response_item","payload":{"type":"message","id":id,"role":role,"content":[{"text":body}]}});
    let records = [
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t"}}),
        message("user", "u", "问题"),
        message("assistant", "a", "检查"),
        message("user", "n", notification),
        message("assistant", "b", "完成"),
        message("assistant", "a", "检查"),
        message("user", "v", "问题"),
    ];
    fs::write(
        &path,
        records.iter().map(|v| format!("{v}\n")).collect::<String>(),
    )?;
    let rows = read(&path, "codex", None)?.rows;
    assert_eq!(
        rows.iter().map(|r| text(&r["text"])).collect::<Vec<_>>(),
        ["问题", "检查", "a", "ok", "完成", "问题"]
    );
    assert_eq!(rows[2]["name"], "subagent");
    assert_eq!(rows[3]["callId"], rows[2]["callId"]);
    Ok(())
}
#[test]
fn wrappers_preserve_real_markdown_and_ignore_context() {
    let text = "# Files mentioned by the user:\r\n## a.png: C:/Temp/a.png\r\nImage attachment: true\r\n## My request:\r\nquoted\r\n## My request:\r\n这是我刚进去的画面";
    assert_eq!(
        request(text),
        Some(("这是我刚进去的画面".into(), vec!["a.png".into()]))
    );
    for text in ["# 正文", "<xml>内容</xml>", "# 示例\n## My request:\n保留"] {
        assert_eq!(request(text).unwrap().0, text);
    }
    assert!(request("<environment_context>hidden</environment_context>").is_none());
}
#[test]
fn mixed_codex_items_keep_phase_and_real_timing() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("history.jsonl");
    let records = [
        json!({"timestamp":"2026-01-02T10:00:00Z","type":"event_msg","payload":{"type":"task_started","turn_id":"abc"}}),
        json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","content":[{"text":"# Files mentioned by the user:\n## pic.png: C:/tmp/pic.png\nImage attachment: true\n## My request:\n请核对"},{"type":"input_image","image_url":"data:image/png;base64,AA=="}]}}}),
        json!({"type":"response_item","payload":{"type":"message","role":"assistant","phase":"commentary","content":[{"text":"检查中"}]}}),
        json!({"type":"response_item","payload":{"type":"function_call","name":"exec_command","call_id":"call","arguments":"{\"cmd\":\"pwd\"}"}}),
        json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"call","output":"x"}}),
        json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"AgentMessage","phase":"final_answer","text":"完成"}}}),
        json!({"timestamp":"2026-01-02T10:01:26Z","type":"event_msg","payload":{"type":"task_complete","turn_id":"abc"}}),
    ];
    fs::write(
        &path,
        records.iter().map(|r| format!("{r}\n")).collect::<String>(),
    )?;
    let rows = read(&path, "codex", None)?.rows;
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[0]["text"], "请核对");
    assert_eq!(rows[1]["kind"], "image");
    assert_eq!(rows[2]["turn"]["phase"], "commentary");
    assert_eq!(rows[5]["turn"]["phase"], "final_answer");
    assert!(rows.iter().all(|r| r["turn"]["durationMs"] == 86000));
    Ok(())
}
