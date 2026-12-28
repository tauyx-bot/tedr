//! Orca bab3c9a4 main/acp/history/acp-history-replay.ts, Lovecast Inc., MIT.
use super::*;
use tedr_protocol::timeline::Entry;

pub(crate) fn message_id(
    counts: &mut std::collections::HashMap<String, usize>,
    turn: &str,
    kind: &str,
    message: &str,
) -> String {
    let key = stream_key(turn, kind, message);
    let index = counts.entry(key.clone()).or_default();
    let id = format!("{key}:{index}");
    *index += 1;
    id
}

pub(crate) fn stream_key(turn: &str, kind: &str, message: &str) -> String {
    format!(
        "cursor:replay:{}:{turn}:{kind}:{}:{message}",
        turn.len(),
        message.len()
    )
}

#[derive(Default)]
pub(crate) struct Replay {
    request: Option<u64>,
    session: String,
    bytes: usize,
    frames: Vec<V>,
    overflow: bool,
}

impl Replay {
    pub fn begin(&mut self, request: u64, session: &str) {
        *self = Self {
            request: Some(request),
            session: session.into(),
            ..Default::default()
        };
    }
    #[cfg(test)]
    pub fn route(&mut self, v: &V) -> bool {
        self.capture(&mut v.clone(), v.to_string().len())
    }
    pub fn capture(&mut self, v: &mut V, size: usize) -> bool {
        let Some(request) = self.request else {
            return false;
        };
        if v.get("method").is_none() && crate::process::response_id(&v["id"]) == Some(request) {
            self.request = None;
            return false;
        }
        if v.get("id").is_some() || v["method"] != "session/update" {
            return false;
        }
        if self.overflow || self.session.is_empty() || v["params"]["sessionId"] != self.session {
            return true;
        }
        self.bytes += size;
        if self.frames.len() >= 20_000 || self.bytes > 16 * 1024 * 1024 {
            self.overflow = true;
            self.frames = Vec::new();
        } else {
            self.frames.push(v["params"].take());
        }
        true
    }

    pub(super) fn config(&self) -> Option<&V> {
        self.frames
            .iter()
            .rev()
            .map(|p| &p["update"])
            .find(|u| u["sessionUpdate"] == "config_option_update" && u["configOptions"].is_array())
            .map(|u| &u["configOptions"])
    }

    pub fn project(self) -> Result<Vec<Entry>, tedr_protocol::timeline::HistoryIssue> {
        use tedr_protocol::timeline::{HistoryIssue, TurnStatus};
        if self.overflow {
            return Err(HistoryIssue::ReplayLimit);
        }
        let mut rows: Vec<Entry> = Vec::new();
        let mut turn = String::new();
        let mut marked = false;
        let mut settled = std::collections::HashMap::new();
        let mut notices = std::collections::HashMap::<String, cursor::ReplyNotice>::new();
        let mut last_group = String::new();
        let mut input = None::<usize>;
        let mut prompts = std::collections::HashMap::<String, String>::new();
        let mut bound = false;
        let mut owners = std::collections::HashMap::<(String, &str, String), usize>::new();
        let mut positions = std::collections::HashMap::<String, usize>::new();
        let mut occurrences = std::collections::HashMap::<String, usize>::new();
        for p in self.frames {
            let u = &p["update"];
            if u["_meta"]["hideFromScrollback"] == true {
                continue;
            }
            let prompt = cursor::prompt_id(&p).unwrap_or_default();
            let update = text(&u["sessionUpdate"]);
            if update != "user_message_chunk"
                && !turn.is_empty()
                && !prompt.is_empty()
                && !prompts.contains_key(prompt)
            {
                if bound {
                    continue;
                }
                prompts.insert(prompt.to_owned(), turn.clone());
                bound = true;
            }
            let owner = prompts.get(prompt).unwrap_or(&turn);
            if update == "turn_completed" && !owner.is_empty() {
                if settled.contains_key(owner) {
                    continue;
                }
                let mut status = TurnStatus::Completed;
                if let Some(error) = notices
                    .remove(owner)
                    .and_then(cursor::ReplyNotice::into_error)
                {
                    status = TurnStatus::Failed;
                    let mut row = Entry {
                        id: message_id(&mut occurrences, owner, "error", ""),
                        kind: "error".into(),
                        text: error,
                        ..Default::default()
                    };
                    row.turn.id.clone_from(owner);
                    rows.push(row);
                }
                settled.insert(owner.clone(), status);
                continue;
            }
            if !turn.is_empty()
                && matches!(
                    text(&u["sessionUpdate"]),
                    "tool_call"
                        | "tool_call_update"
                        | "plan"
                        | "plan_update"
                        | "plan_removed"
                        | "compaction_update"
                        | "compaction_summary_chunk"
                )
            {
                let previous = cursor::previous(u, |id| {
                    positions
                        .get(&tedr_protocol::timeline::tool_row_id(owner, id))
                        .map(|&i| &rows[i])
                });
                let changes = match cursor::update(&p, previous) {
                    events::Event::Tool(entries) => entries,
                    _ => continue,
                };
                for mut change in changes {
                    change.turn.id.clone_from(owner);
                    change.id = tedr_protocol::timeline::tool_row_id(owner, &change.id);
                    if let Some(&i) = positions.get(&change.id) {
                        if rows[i].removed() {
                            continue;
                        }
                        if change.kind == "tool" {
                            change.inherit_tool(&rows[i]);
                        }
                        rows[i] = change;
                    } else {
                        positions.insert(change.id.clone(), rows.len());
                        rows.push(change);
                    }
                }
                continue;
            }
            let kind = match text(&u["sessionUpdate"]) {
                "user_message_chunk" => "user",
                "agent_message_chunk" => "assistant",
                "agent_thought_chunk" => "thinking",
                _ => continue,
            };
            let message = text(&u["messageId"]);
            let index = u["_meta"]["promptIndex"].as_u64();
            let mut group = message;
            let mut continuation = true;
            if kind == "user" {
                marked |= index.is_some();
                let followup = u["_meta"]["interjection"] == true || (marked && index.is_none());
                if followup {
                    // One interjection event can contain several text and media frames.
                    if let Some(id) = p["_meta"]["eventId"].as_str().filter(|s| !s.is_empty()) {
                        group = id;
                    } else {
                        continuation = false;
                    }
                } else {
                    turn = if !prompt.is_empty() {
                        prompt.into()
                    } else if let Some(i) = index {
                        format!("prompt-index:{i}")
                    } else {
                        message.into()
                    };
                    bound = !prompt.is_empty();
                    if bound {
                        prompts.insert(prompt.into(), turn.clone());
                    }
                }
                if turn.is_empty() {
                    return Err(HistoryIssue::HistoryUnmatched);
                }
            }
            if turn.is_empty() {
                continue;
            }
            // Delayed blocks can belong to an earlier prompt without changing
            // the active prompt for subsequent untagged frames.
            let scope = prompts.get(prompt).unwrap_or(&turn);
            input = input.filter(|&i| {
                kind == "user"
                    && continuation
                    && last_group == group
                    && rows[i].turn.id == *scope
                    && rows[i].turn.item_id.as_deref() == Some(message)
            });
            let mut chunk = cursor::replay_chunk(&p);
            if kind == "assistant" {
                chunk = notices.entry(scope.clone()).or_default().observe(u, chunk);
            }
            let body = match chunk {
                events::Event::Media(mut entry) => {
                    if kind == "user" && entry.output_image() {
                        entry.blocks.clear();
                        if input.is_none() {
                            let mut opener = Entry {
                                kind: kind.into(),
                                id: message_id(&mut occurrences, scope, kind, group),
                                ..Default::default()
                            };
                            opener.turn.id.clone_from(scope);
                            opener.turn.item_id = Some(message.into());
                            input = Some(rows.len());
                            group.clone_into(&mut last_group);
                            rows.push(opener);
                        }
                    }
                    entry.id = message_id(&mut occurrences, scope, &entry.kind, group);
                    entry.turn.id.clone_from(scope);
                    entry.turn.item_id = Some(message.into());
                    rows.push(entry);
                    continue;
                }
                events::Event::Delta { text, .. } => text,
                _ => continue,
            };
            if body.is_empty() {
                continue;
            }
            // Orca acp-turn-messages: named assistant streams keep their original owner.
            if kind != "user" && !message.is_empty() {
                let key = (scope.to_owned(), kind, message.to_owned());
                if let Some(&i) = owners.get(&key) {
                    rows[i].text.push_str(&body);
                    continue;
                }
                owners.insert(key, rows.len());
            } else if let Some(i) = input {
                rows[i].text.push_str(&body);
                continue;
            } else if kind != "user"
                && let Some(last) = rows.last_mut()
                && last.turn.id == *scope
                && last.kind == kind
                && last.turn.item_id.as_deref() == Some(message)
            {
                last.text.push_str(&body);
                continue;
            }
            let mut entry = Entry {
                kind: kind.into(),
                text: body,
                ..Default::default()
            };
            entry.turn.id.clone_from(scope);
            entry.turn.item_id = Some(message.into());
            entry.id = message_id(&mut occurrences, scope, kind, group);
            if kind == "user" {
                input = Some(rows.len());
                group.clone_into(&mut last_group);
            }
            rows.push(entry);
        }
        rows.retain_mut(|row| {
            if row.kind != "user" || row.text.is_empty() {
                return true;
            }
            let Some(body) = cursor::visible_input(&row.text).filter(|s| !s.is_empty()) else {
                return false;
            };
            if body.len() != row.text.len() {
                row.text = body.into();
            }
            true
        });
        for row in &mut rows {
            row.turn.status = settled.get(&row.turn.id).cloned();
        }
        Ok(rows)
    }
}

#[tokio::test]
async fn compaction_catch_up_preserves_terminal_snapshots() -> anyhow::Result<()> {
    for (status, expected) in [
        ("completed", "completed"),
        ("failed", "failed"),
        ("cancelled", "interrupted"),
    ] {
        let root = tempfile::tempdir()?;
        let store = crate::storage::Store::open(root.path())?;
        let snapshot = |done| {
            let mut replay = Replay::default();
            replay.frames.push(json!({"_meta":{"promptId":"p"},"update":{"sessionUpdate":"user_message_chunk","messageId":"q","content":{"type":"text","text":"question"}}}));
            replay.frames.push(json!({"update":{"sessionUpdate":"compaction_update","compactionId":"c","status":"in_progress","summary":[{"type":"text","text":"draft"}]}}));
            if done {
                replay.frames.push(json!({"update":{"sessionUpdate":"compaction_update","compactionId":"c","status":status,"summary":[{"type":"text","text":"final"}]}}));
            }
            replay.project().unwrap()
        };
        let full = snapshot(true);
        assert_eq!(full[1].status.as_deref(), Some(expected));
        for batch in [snapshot(false), full.clone(), full.clone(), snapshot(false)] {
            store.catch_up("s", batch).await?;
        }
        drop(store);
        let reopened = crate::storage::Store::open(root.path())?;
        let saved: Vec<Entry> =
            serde_json::from_value(json!(reopened.page("s", i64::MAX).await?.0))?;
        assert_eq!(saved, full);
    }
    Ok(())
}

#[test]
fn cursor_replayed_transport_notice_is_not_prose() {
    use tedr_protocol::timeline::TurnStatus;
    let mut replay = Replay::default();
    for prompt in ["failed", "recovered"] {
        for (kind, body) in [
            ("user_message_chunk", prompt),
            ("agent_message_chunk", "partial"),
            (
                "agent_message_chunk",
                "\n\nError: RetriableError: Connection stalled repeatedly",
            ),
            (
                "agent_message_chunk",
                if prompt == "recovered" { " answer" } else { "" },
            ),
            ("turn_completed", ""),
        ] {
            replay.frames.push(json!({"_meta":{"promptId":prompt},"update":{"sessionUpdate":kind,"content":{"type":"text","text":body}}}));
        }
    }
    let rows = replay.project().unwrap();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[1].text, "partial");
    assert_eq!(rows[0].turn.status, Some(TurnStatus::Failed));
    assert_eq!(rows[2].kind, "error");
    assert!(rows[2].text.contains("Connection stalled repeatedly"));
    assert_eq!(rows[4].text, "partial answer");
    assert_eq!(rows[3].turn.status, Some(TurnStatus::Completed));
}

#[test]
fn compaction_media_survives_replay_and_clears_with_summary() {
    let mut replay = Replay::default();
    for update in [
        json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"q"}}),
        json!({"sessionUpdate":"compaction_update","compactionId":"c","status":"in_progress","summary":[
            {"type":"resource","resource":{"uri":"file:///private","text":"excerpt"}},
            {"type":"image","mimeType":"image/png","data":"YQ=="},
            {"type":"resource","resource":{"uri":"https://example.org/blob","blob":"Yg=="}}
        ]}),
        json!({"sessionUpdate":"compaction_summary_chunk","compactionId":"c","content":{"type":"image","mimeType":"image/png","data":"Yw=="}}),
        json!({"sessionUpdate":"compaction_update","compactionId":"c","status":"completed"}),
    ] {
        replay
            .frames
            .push(json!({"_meta":{"promptId":"p"},"update":update}));
    }
    let rows = replay.project().unwrap();
    assert_eq!(rows.len(), 2);
    let summary = &rows[1];
    assert_eq!(summary.text, "excerpt");
    assert_eq!(summary.blocks.len(), 3);
    assert_eq!(
        json!(summary.blocks[0])["data"],
        "data:image/png;base64,YQ=="
    );
    assert_eq!(json!(summary.blocks[1])["uri"], "https://example.org/blob");
    assert_eq!(
        json!(summary.blocks[2])["data"],
        "data:image/png;base64,Yw=="
    );
    let patch = json!({"update":{"sessionUpdate":"compaction_update","compactionId":"c","status":"completed","summary":null}});
    let events::Event::Tool(rows) = cursor::update(&patch, Some(summary)) else {
        panic!()
    };
    assert!(rows[0].text.is_empty() && rows[0].blocks.is_empty());
}

#[test]
fn compaction_patches_keep_one_position_across_replay() {
    let mut replay = Replay::default();
    let mut previous = None;
    let frames = [
        json!({"sessionUpdate":"user_message_chunk","messageId":"q","content":{"type":"text","text":"question"}}),
        json!({"sessionUpdate":"compaction_update","status":"in_progress","summary":[{"type":"text","text":"old"},{"type":"resource_link","name":"source","uri":"https://example.org"}]}),
        json!({"sessionUpdate":"compaction_summary_chunk","content":{"type":"text","text":" draft"}}),
        json!({"sessionUpdate":"compaction_update","status":"in_progress","summary":null}),
        json!({"sessionUpdate":"compaction_summary_chunk","content":{"type":"resource_link","name":"source","uri":"https://example.org"}}),
        json!({"sessionUpdate":"compaction_update","status":"in_progress","summary":[]}),
        json!({"sessionUpdate":"agent_message_chunk","messageId":"a","content":{"type":"text","text":"answer"}}),
        json!({"sessionUpdate":"compaction_update","status":"completed","summary":[{"type":"text","text":"summary"},{"type":"resource_link","name":"source","uri":"https://example.org"}]}),
        json!({"sessionUpdate":"compaction_summary_chunk","content":{"type":"text","text":"late"}}),
    ];
    for (i, mut update) in frames.into_iter().enumerate() {
        if i != 0 && i != 6 {
            update["compactionId"] = json!("c");
        }
        let params = json!({"sessionId":"s","_meta":{"promptId":"turn"},"update":update});
        replay.frames.push(params.clone());
        if i == 0 || i == 6 {
            continue;
        }
        let event = cursor::update(&params, previous.as_ref());
        if i == 8 {
            assert!(matches!(event, events::Event::Ignore));
            continue;
        }
        let events::Event::Tool(mut rows) = event else {
            panic!("missing patch {i}")
        };
        let row = rows.remove(0);
        assert_eq!(row.kind, "compaction");
        assert_eq!(
            row.text,
            ["", "old", "old draft", "", "", "", "", "summary"][i]
        );
        assert_eq!(row.blocks.len(), usize::from(matches!(i, 1 | 2 | 4 | 7)));
        previous = Some(row);
    }
    let rows = replay.project().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1].text, "summary");
    assert_eq!(rows[1].blocks, previous.unwrap().blocks);
    assert_eq!(rows[1].status.as_deref(), Some("completed"));
    assert_eq!(rows[2].text, "answer");
}

#[test]
fn corrupt_inline_images_do_not_displace_following_text() {
    let mut replay = Replay::default();
    replay.begin(1, "s");
    for (id, content) in [
        ("q", json!({"type":"text","text":"show"})),
        ("a", json!({"type":"text","text":"before"})),
        (
            "good",
            json!({"type":"image","mimeType":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="}),
        ),
        (
            "bad",
            json!({"type":"image","mimeType":"image/png","data":"file:///private.png"}),
        ),
        ("b", json!({"type":"text","text":"after"})),
    ] {
        let v = json!({"method":"session/update","params":{"sessionId":"s","update":{
            "sessionUpdate":if id == "q" {"user_message_chunk"} else {"agent_message_chunk"},"messageId":id,"content":content}}});
        assert!(replay.route(&v));
        if id == "good" {
            assert_eq!(
                cursor::media(&content).unwrap().image,
                Some(pi::block(&content).unwrap().1)
            );
        }
        if id == "bad" {
            assert!(matches!(
                cursor::event(&v, "s", "t", None),
                events::Event::Ignore
            ));
            assert!(pi::block(&content).is_none());
        }
    }
    let rows = replay.project().unwrap();
    assert_eq!(
        rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
        ["show", "before", "", "after"]
    );
    assert!(rows[2].output_image());
}

#[test]
fn replay_keeps_visible_prompt_and_rich_output() {
    let mut r = Replay::default();
    r.begin(1, "s");
    let frames = [
        json!({"type":"text","text":"INTERNAL","_meta":{"displayText":"read"}}),
        json!({"type":"resource_link","name":"notes","uri":"https://example.org/notes"}),
        json!({"type":"resource","resource":{"text":"notes body","uri":"file:///notes"}}),
        json!({"type":"resource_link","name":"README.md","uri":"file:///repo/README.md"}),
        json!({"type":"image","mimeType":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="}),
    ];
    for (i, content) in frames.iter().enumerate() {
        let v = json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":if i==0{"user_message_chunk"}else{"agent_message_chunk"},"messageId":format!("m{i}"),"content":content}}});
        assert!(r.route(&v));
        if i > 0 {
            let event = cursor::event(&v, "s", "t", None);
            if i == 3 {
                let events::Event::Media(ref entry) = event else {
                    panic!("missing resource")
                };
                assert_eq!(entry.text, "README.md");
                assert!(entry.image.is_none());
            }
            assert!(!matches!(event, events::Event::Ignore));
            assert!(!matches!(event,events::Event::Delta{text,..} if text.is_empty()));
        }
    }
    let rows = r.project().unwrap();
    assert_eq!(
        rows.iter().map(|r| r.kind.as_str()).collect::<Vec<_>>(),
        ["user", "resource", "assistant", "resource", "image"]
    );
    assert_eq!(rows[0].text, "read");
    assert_eq!(rows[1].text, "notes");
    assert_eq!(rows[2].text, "notes body");
    assert_eq!(rows[3].text, "README.md");
    assert!(!rows[3].detail_text().contains("file:///"));
    assert!(
        rows[4]
            .image
            .as_ref()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
}

#[test]
fn inserting_an_earlier_turn_preserves_ids() {
    let replay = |ids: &[&str]| {
        let mut r = Replay::default();
        r.begin(1, "s");
        for id in ids {
            for kind in ["user_message_chunk", "agent_message_chunk"] {
                assert!(r.route(&json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":kind,"messageId":id,"content":{"type":"text","text":"same"}}}})));
            }
        }
        r.project().unwrap()
    };
    assert_eq!(replay(&["a"]), replay(&["before", "a"])[2..]);
}

#[test]
fn replay_scopes_named_channels_and_marked_followups() {
    let user = "user_message_chunk";
    let answer = "agent_message_chunk";
    let mut r = Replay::default();
    for (kind, prompt, meta, body) in [
        (user, "", json!({"promptIndex":0}), "same"),
        (answer, "a", json!({}), "one"),
        (
            user,
            "hidden",
            json!({"hideFromScrollback":true}),
            "internal",
        ),
        (user, "", json!({}), "followup"),
        (user, "b", json!({"promptIndex":1}), "same"),
        (answer, "b", json!({}), "two"),
        (answer, "a", json!({}), "!"),
    ] {
        r.frames.push(json!({"_meta":{"promptId":prompt},"update":{
            "sessionUpdate":kind,"messageId":"shared","_meta":meta,
            "content":{"type":"text","text":body}
        }}));
    }
    let rows = r.project().unwrap();
    assert_eq!(
        rows.iter()
            .map(|e| (e.turn.id.as_str(), e.text.as_str()))
            .collect::<Vec<_>>(),
        [
            ("prompt-index:0", "same"),
            ("prompt-index:0", "one!"),
            ("prompt-index:0", "followup"),
            ("b", "same"),
            ("b", "two")
        ]
    );
}

#[test]
fn tool_companions_follow_path_across_reordered_snapshots() {
    use tedr_protocol::timeline::ContentBlock;
    let mut replay = Replay {
        session: "s".into(),
        ..Default::default()
    };
    let diff =
        |path: &str, body: &str| json!({"type":"diff","path":path,"oldText":null,"newText":body});
    for update in [
        json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"edit"}}),
        json!({"sessionUpdate":"tool_call","toolCallId":"c","title":"Edit","rawInput":{"path":"a"},
            "content":[diff("a","draft"),diff("b","second")]}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"c","status":"completed","rawInput":null,
            "content":[diff("b","second"),diff("a","final"),
                {"type":"content","content":{"type":"image","mimeType":"image/png","data":"iVBORw0KGgo="}},
                {"type":"content","content":{"type":"resource_link","name":"doc","uri":"https://example.org"}},
                {"type":"content","content":{"type":"resource","resource":{"text":"output"}}}]}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"c","kind":"edit","title":"Edited a.rs","rawOutput":{"exitCode":0}}),
        json!({"sessionUpdate":"tool_call","toolCallId":"c","title":"stale","rawInput":{"path":"old"},"content":[diff("a","stale")]}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"c","status":"in_progress","title":"stale","content":[diff("b","stale")]}),
    ] {
        replay
            .frames
            .push(json!({"sessionId":"s","_meta":{"promptId":"p"},"update":update}));
    }
    let rows = replay.project().unwrap();
    assert_eq!(rows.len(), 7);
    assert!(
        rows[1..]
            .iter()
            .all(|r| r.call_id.as_deref() == Some("c") && r.turn.id == "p")
    );
    assert_eq!(rows[1].status.as_deref(), Some("completed"));
    assert_eq!(rows[1].name.as_deref(), Some("Edit"));
    assert_eq!(rows[1].text, "Edited a.rs");
    assert!(
        matches!(&rows[1].blocks[0], ContentBlock::ToolCall {input: Some(args), exit_code: Some(0), ..} if args == r#"{"path":"a"}"#)
    );
    assert_eq!(rows[2].name.as_deref(), Some("a"));
    assert_eq!(
        rows[2].text,
        "--- /dev/null\n+++ a\n@@ -0,0 +1,1 @@\n+final\n\\ No newline at end of file\n"
    );
    assert_eq!(
        rows[3].text,
        "--- /dev/null\n+++ b\n@@ -0,0 +1,1 @@\n+second\n\\ No newline at end of file\n"
    );
    assert_eq!(rows[4].text, "output");
    assert!(rows[5].output_image());
    assert_eq!(rows[6].kind, "resource");
}

#[test]
fn cancelled_tool_keeps_its_input_and_ignores_late_start() {
    let mut replay = Replay::default();
    for update in [
        json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"query"}}),
        json!({"sessionUpdate":"tool_call","toolCallId":"c","title":"Check","rawInput":{"command":"check"}}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"c","status":"cancelled"}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"c","status":"pending","title":"old"}),
    ] {
        replay
            .frames
            .push(json!({"_meta":{"promptId":"p"},"update":update}));
    }
    let rows = replay.project().unwrap();
    assert_eq!(rows[1].status.as_deref(), Some("interrupted"));
    assert_eq!(rows[1].text, "Check");
    assert_eq!(rows[1].detail_text(), "check");
}

#[test]
fn delayed_blocks_use_explicit_owner_without_switching_active_prompt() {
    let mut replay = Replay::default();
    for (prompt, kind, message, body) in [
        ("a", "user_message_chunk", "q", "first"),
        ("b", "user_message_chunk", "q", "second"),
        ("a", "agent_message_chunk", "late", "answer"),
        ("a", "agent_thought_chunk", "", "thought"),
        ("a", "user_message_chunk", "follow", "extra"),
        ("a", "agent_message_chunk", "doc", "link"),
        ("", "agent_message_chunk", "late", "active"),
        ("a", "agent_message_chunk", "late", "!"),
    ] {
        let content = if message == "doc" {
            json!({"type":"resource_link","name":"doc","uri":"https://example.org/doc"})
        } else {
            json!({"type":"text","text":body})
        };
        replay
            .frames
            .push(json!({"_meta":{"promptId":prompt},"update":{
                "sessionUpdate":kind,"messageId":message,"content":content,
                "_meta":{"interjection":message=="follow"}
            }}));
    }
    let rows = replay.project().unwrap();
    assert_eq!(
        rows.iter().map(|r| r.turn.id.as_str()).collect::<Vec<_>>(),
        ["a", "b", "a", "a", "a", "a", "b"]
    );
    assert_eq!(rows[2].text, "answer!");
    assert_eq!(rows[5].kind, "resource");
    assert_eq!(rows[6].text, "active");
    assert_ne!(rows[2].id, rows[6].id);
}

#[test]
fn markdown_plan_is_not_a_removal() {
    let mut r = Replay::default();
    r.begin(1, "s");
    for update in [
        json!({"sessionUpdate":"user_message_chunk","messageId":"q","content":{"type":"text","text":"plan"}}),
        json!({"sessionUpdate":"plan_update","plan":{"type":"markdown","planId":"a","content":"# First"}}),
        json!({"sessionUpdate":"plan_update","plan":{"type":"markdown","planId":"a","content":"# Revised"}}),
    ] {
        assert!(
            r.route(&json!({"method":"session/update","params":{"sessionId":"s","update":update}}))
        );
    }
    let rows = r.project().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].text, "# Revised");
    assert_eq!(rows[1].turn.item_id.as_deref(), Some("named:a"));
    assert_ne!(rows[1].status.as_deref(), Some("removed"));
}

#[tokio::test]
async fn late_completion_and_removal_never_settle_the_next_prompt() -> anyhow::Result<()> {
    use crate::storage::Store;
    let mut r = Replay::default();
    let user =
        json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"same"}});
    let plan = json!({"sessionUpdate":"plan_update","plan":{"planId":"1","type":"items","entries":[{"content":"step"}]}});
    for (prompt, update) in [
        ("a", user.clone()),
        ("a", plan.clone()),
        ("b", user),
        ("a", json!({"sessionUpdate":"plan_removed","planId":"1"})),
        ("a", plan),
        ("a", json!({"sessionUpdate":"turn_completed"})),
        ("foreign", json!({"sessionUpdate":"turn_completed"})),
    ] {
        r.frames
            .push(json!({"sessionId":"s","_meta":{"promptId":prompt},"update":update}));
    }
    r.session = "s".into();
    let stale = Replay {
        session: r.session.clone(),
        frames: r.frames[..3].to_vec(),
        ..Default::default()
    };
    let draft = stale.project().unwrap();
    assert_eq!(draft[1].blocks.len(), 1);
    let rows = r.project().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1].status.as_deref(), Some("removed"));
    assert_eq!(
        rows[0].turn.status,
        Some(tedr_protocol::timeline::TurnStatus::Completed)
    );
    assert_eq!(rows[2].turn.status, None);
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    db.catch_up("s", draft.clone()).await?;
    let first = db.page("s", i64::MAX).await?.0;
    assert_eq!(first[1]["blocks"][0]["title"], "step");
    assert_ne!(first[1]["status"], "removed");
    db.catch_up("s", rows).await?;
    let saved = db.page("s", i64::MAX).await?.0;
    assert_eq!(saved.len(), 3);
    assert_eq!(saved[1]["id"], first[1]["id"]);
    assert_eq!(saved[1]["status"], "removed");
    drop(db);
    let db = Store::open(dir.path())?;
    db.catch_up("s", draft).await?;
    assert_eq!(db.page("s", i64::MAX).await?.0, saved);
    Ok(())
}

#[test]
fn one_interjection_can_span_multiple_blocks() {
    let mut r = Replay::default();
    for (event, content) in [
        ("initial", json!({"type":"text","text":"same"})),
        ("first", json!({"type":"text","text":"sa"})),
        ("first", json!({"type":"text","text":"me"})),
        (
            "first",
            json!({"type":"resource_link","name":"doc","uri":"https://example.org/doc"}),
        ),
        ("second", json!({"type":"text","text":"same"})),
    ] {
        r.frames
            .push(json!({"_meta":{"eventId":event,"promptId":"p"},"update":{
                "sessionUpdate":"user_message_chunk","content":content,
                "_meta":{"interjection":event!="initial"}
            }}));
    }
    let rows = r.project().unwrap();
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|e| e.turn.id == "p"));
    assert_eq!(rows[2].kind, "resource");
    assert_eq!(rows[1].text, "same");
    assert_ne!(rows[1].id, rows[3].id);
}

#[test]
fn load_is_scoped_and_bounded() {
    let mut r = Replay::default();
    let update = json!({"method":"session/update","params":{"sessionId":"s"}});
    r.begin(2, "s");
    for id in ["02", "+2", " 2", "other"] {
        assert!(!r.route(&json!({"id":id,"result":{}})));
        assert!(r.route(&update));
    }
    assert!(!r.route(&json!({"id":"2","result":{}})));
    assert!(!r.route(&update));
    r.begin(2, "s");
    assert!(r.route(&json!({"method":"session/update","params":{"sessionId":"foreign"}})));
    assert!(r.frames.is_empty());
    r.bytes = 16 * 1024 * 1024;
    assert!(r.route(&update));
    assert!(!r.route(&json!({"id":2,"result":{}})));
    assert!(!r.route(&update));
    assert_eq!(
        r.project().unwrap_err(),
        tedr_protocol::timeline::HistoryIssue::ReplayLimit
    );
}
