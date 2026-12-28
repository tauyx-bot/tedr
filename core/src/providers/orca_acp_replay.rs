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
    pub fn route(&mut self, v: &V) -> bool {
        let Some(request) = self.request else {
            return false;
        };
        if v.get("method").is_none() && (v["id"] == request || v["id"] == request.to_string()) {
            self.request = None;
            return false;
        }
        if v.get("id").is_some() || v["method"] != "session/update" {
            return false;
        }
        let p = &v["params"];
        if self.overflow || self.session.is_empty() || p["sessionId"] != self.session {
            return true;
        }
        self.bytes += p.to_string().len();
        if self.frames.len() >= 20_000 || self.bytes > 16 * 1024 * 1024 {
            self.overflow = true;
            self.frames = Vec::new();
        } else {
            self.frames.push(p.clone());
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
        use tedr_protocol::timeline::HistoryIssue;
        if self.overflow {
            return Err(HistoryIssue::ReplayLimit);
        }
        let mut rows: Vec<Entry> = Vec::new();
        let mut turn = String::new();
        let mut marked = false;
        let mut settled = std::collections::HashSet::new();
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
            let prompt = u["prompt_id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .unwrap_or(text(&p["_meta"]["promptId"]));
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
                settled.insert(owner.clone());
                continue;
            }
            if !turn.is_empty()
                && matches!(
                    text(&u["sessionUpdate"]),
                    "tool_call" | "tool_call_update" | "plan" | "plan_update" | "plan_removed"
                )
            {
                let previous = u["toolCallId"]
                    .as_str()
                    .and_then(|id| positions.get(&tedr_protocol::timeline::tool_row_id(owner, id)))
                    .map(|&i| &rows[i]);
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
            let body = match cursor::replay_chunk(&p) {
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
            if settled.contains(&row.turn.id) {
                row.turn.status = Some(tedr_protocol::timeline::TurnStatus::Completed);
            }
        }
        Ok(rows)
    }
}

#[test]
fn replay_keeps_visible_prompt_and_rich_output() {
    let mut r = Replay::default();
    r.begin(1, "s");
    let frames = [
        json!({"type":"text","text":"INTERNAL","_meta":{"displayText":"read"}}),
        json!({"type":"resource_link","name":"notes","uri":"https://example.org/notes"}),
        json!({"type":"resource","resource":{"text":"notes body","uri":"file:///notes"}}),
        json!({"type":"image","mimeType":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="}),
    ];
    for (i, content) in frames.iter().enumerate() {
        let v = json!({"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":if i==0{"user_message_chunk"}else{"agent_message_chunk"},"messageId":format!("m{i}"),"content":content}}});
        assert!(r.route(&v));
        if i > 0 {
            let event = cursor::event(&v, "s", "t", None);
            assert!(!matches!(event, events::Event::Ignore));
            assert!(!matches!(event,events::Event::Delta{text,..} if text.is_empty()));
        }
    }
    let rows = r.project().unwrap();
    assert_eq!(
        rows.iter().map(|r| r.kind.as_str()).collect::<Vec<_>>(),
        ["user", "resource", "assistant", "image"]
    );
    assert_eq!(rows[0].text, "read");
    assert_eq!(rows[1].text, "notes");
    assert_eq!(rows[2].text, "notes body");
    assert!(
        rows[3]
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

#[test]
fn late_completion_and_removal_never_settle_the_next_prompt() {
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
    let rows = r.project().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1].status.as_deref(), Some("removed"));
    assert_eq!(
        rows[0].turn.status,
        Some(tedr_protocol::timeline::TurnStatus::Completed)
    );
    assert_eq!(rows[2].turn.status, None);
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
    r.begin(2, "s");
    let update = json!({"method":"session/update","params":{"sessionId":"s"}});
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
