//! Partial port of Orca bab3c9a4 codex/structured/items/codex-collab-agent-{tool-call,item-translation}.ts.
//! Copyright (c) 2026 Lovecast Inc., MIT. See core/UPSTREAM.md.
use super::{V, items, text};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tedr_protocol::timeline::Entry;

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Helpers {
    pending: HashMap<String, (Vec<String>, String)>,
    labels: HashMap<String, String>,
    #[serde(default)]
    parents: HashMap<String, String>,
    #[serde(default)]
    settled: std::collections::HashSet<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    retired: HashMap<String, std::collections::HashSet<String>>,
}

fn label(prompt: &str) -> String {
    let short = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    if short.encode_utf16().count() <= 80 {
        return short;
    }
    let mut units = 0;
    let mut prefix = short
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= 79
        })
        .collect::<String>();
    prefix.push('…');
    prefix
}

impl Helpers {
    pub(crate) fn notification(&mut self, source: &str) -> Option<Vec<Entry>> {
        let payload = source
            .trim()
            .strip_prefix("<subagent_notification>")?
            .strip_suffix("</subagent_notification>")?;
        let event = serde_json::from_str::<V>(payload).ok()?;
        let id = ["agent_id", "agent_path"]
            .iter()
            .find_map(|k| event[*k].as_str().filter(|s| !s.is_empty()))?;
        let state = event.get("status").filter(|v| !v.is_null())?;
        let (status, message) = if let Some(result) = state["completed"].as_str() {
            ("completed", result)
        } else if let Some(error) = state["failed"].as_str().or(state["errored"].as_str()) {
            ("failed", error)
        } else {
            (text(state), "")
        };
        if let Some(name) = event["agent_nickname"].as_str().filter(|s| !s.is_empty()) {
            self.labels.insert(id.into(), label(name));
        }
        Some(self.rows(id, status, message))
    }

    fn rows(&mut self, id: &str, state: &str, message: &str) -> Vec<Entry> {
        let status = match state {
            "notFound" | "not_found" => return vec![],
            "completed" => "completed",
            "blocked" | "waiting" => "waiting",
            "errored" | "failed" => "failed",
            "shutdown" | "interrupted" => "interrupted",
            _ => "running",
        };
        if matches!(status, "running" | "waiting") {
            if self.settled.contains(id) {
                return vec![];
            }
        } else {
            self.settled.insert(id.into());
        }
        let key = format!("helper:{id}");
        let mut rows = vec![Entry {
            id: key.clone(),
            call_id: Some(key.clone()),
            name: Some("subagent".into()),
            kind: "tool".into(),
            status: Some(status.into()),
            text: self.labels.get(id).cloned().unwrap_or_else(|| id.into()),
            ..Default::default()
        }];
        if !message.is_empty() {
            rows.push(Entry {
                id: format!("{key}:result"),
                call_id: Some(key),
                kind: "result".into(),
                text: message.into(),
                ..Default::default()
            });
        }
        if let Some(turn) = self.parents.get(id) {
            for row in &mut rows {
                row.turn.id.clone_from(turn);
            }
        }
        rows
    }

    pub(crate) fn call(&mut self, item: &V, started: bool, turn: &str) -> Vec<Entry> {
        let call = text(&item["id"]);
        if call.is_empty() {
            return vec![];
        }
        let (mut receivers, mut prompt) = self.pending.remove(call).unwrap_or_default();
        if prompt.is_empty() {
            prompt = label(text(&item["prompt"]));
        }
        for value in items(&item["receiverThreadIds"])
            .iter()
            .chain(items(&item["receiver_thread_ids"]))
        {
            if let Some(id) = value.as_str().filter(|s| !s.is_empty())
                && !receivers.iter().any(|r| r == id)
            {
                receivers.push(id.into());
            }
        }
        if started {
            self.pending
                .insert(call.into(), (receivers.clone(), prompt.clone()));
        }
        // A send reports delivery, not the previous child execution in agentsStates.
        if matches!(text(&item["tool"]), "sendInput" | "send_input") {
            let (status, output) = match text(&item["status"]) {
                "completed" => ("completed", "Sent input"),
                "failed" => ("failed", text(&item["error"]["message"])),
                "interrupted" => ("interrupted", ""),
                _ => ("running", ""),
            };
            let title = receivers
                .iter()
                .map(|id| self.labels.get(id).unwrap_or(id).as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let tool = super::events::tool_call(
                call,
                "send_input",
                title,
                status,
                (!prompt.is_empty()).then_some(prompt),
                None,
            );
            let mut rows = super::events::tool_entries(tool, output.into());
            for row in &mut rows {
                turn.clone_into(&mut row.turn.id);
            }
            return rows;
        }
        let states = item.get("agentsStates").unwrap_or(&item["agents_states"]);
        let mut rows = Vec::new();
        for id in receivers {
            if self
                .retired
                .get(&id)
                .is_some_and(|turns| turns.contains(turn))
            {
                continue;
            }
            if matches!(text(&item["tool"]), "spawnAgent" | "spawn_agent")
                && !turn.is_empty()
                && let Some(old) = self.parents.get_mut(&id)
                && old != turn
            {
                self.retired
                    .entry(id.clone())
                    .or_default()
                    .insert(std::mem::replace(old, turn.into()));
                self.settled.remove(&id);
                self.labels.remove(&id);
            }
            if !turn.is_empty() {
                self.parents
                    .entry(id.clone())
                    .or_insert_with(|| turn.into());
            }
            let state = &states[&id];
            if !prompt.is_empty() {
                self.labels
                    .entry(id.clone())
                    .or_insert_with(|| prompt.clone());
            }
            rows.extend(self.rows(&id, text(&state["status"]), text(&state["message"])));
        }
        rows
    }
}

#[test]
fn helper_wait_is_not_terminal_and_only_new_spawn_reopens() {
    use serde_json::json;
    let mut h = Helpers::default();
    let spawn = json!({"tool":"spawnAgent","id":"s","receiverThreadIds":["a"]});
    let wait = json!({"tool":"wait","id":"w","receiverThreadIds":["a"],"agentsStates":{"a":{"status":"blocked"}}});
    h.call(&spawn, false, "first");
    assert_eq!(
        h.call(&wait, false, "first")[0].status.as_deref(),
        Some("waiting")
    );
    assert_eq!(h.rows("a", "running", "").len(), 1);
    h.rows("a", "completed", "ok");
    assert!(h.call(&wait, false, "second").is_empty());
    assert!(h.call(&spawn, false, "first").is_empty());
    let mut next = spawn.clone();
    next["id"] = json!("new");
    let rows = h.call(&next, false, "second");
    assert_eq!(rows[0].turn.id, "second");
    assert_eq!(rows[0].status.as_deref(), Some("running"));
    h.rows("a", "completed", "new result");
    let mut restored: Helpers = serde_json::from_value(json!(h)).unwrap();
    assert!(restored.call(&spawn, false, "first").is_empty());
    assert_eq!(restored.parents["a"], "second");
    assert!(restored.rows("a", "running", "").is_empty());
}

#[test]
fn sending_more_input_reports_the_action_not_the_previous_answer() {
    use serde_json::json;
    let mut helpers = Helpers::default();
    let spawn =
        json!({"tool":"spawnAgent","id":"spawn","receiverThreadIds":["child"],"prompt":"review"});
    helpers.call(&spawn, false, "t1");
    let wait = json!({"tool":"wait","id":"wait","receiverThreadIds":["child"],"agentsStates":{"child":{"status":"completed","message":"old"}}});
    assert_eq!(helpers.call(&wait, false, "t1")[1].text, "old");
    let mut send = json!({"tool":"sendInput","id":"send","receiverThreadIds":["child"],"prompt":"follow up","status":"completed","agentsStates":wait["agentsStates"]});
    let rows = helpers.call(&send, false, "t2");
    assert_eq!(rows[0].turn.id, "t2");
    assert_eq!(rows[0].call_id.as_deref(), Some("send"));
    assert_eq!(rows[0].name.as_deref(), Some("send_input"));
    assert_eq!(rows[1].text, "Sent input");
    send["id"] = json!("refused");
    send["status"] = json!("failed");
    let refused = helpers.call(&send, false, "t3");
    assert_eq!(refused[0].status.as_deref(), Some("failed"));
    assert!(refused.iter().all(|r| r.text != "Sent input"));
}

#[test]
fn receiver_snapshots_keep_order_labels_and_exclude_missing_threads() {
    use serde_json::json;
    let mut helpers = Helpers::default();
    let start = json!({"id":"spawn","prompt":"review  \n history"});
    assert!(helpers.call(&start, true, "a").is_empty());
    let mut restored: Helpers = serde_json::from_value(json!(helpers)).unwrap();
    let spawn = json!({"id":"spawn","receiverThreadIds":["a","a","",null]});
    let rows = restored.call(&spawn, false, "a");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text, "review history");
    restored.call(
        &json!({"id":"wait","receiverThreadIds":["a","b"]}),
        true,
        "b",
    );
    let end = json!({"id":"wait","receiverThreadIds":["b","missing"],"agentsStates":{
        "a":{"status":"completed","message":"done"},"b":{"status":"errored","message":"failed"},
        "missing":{"status":"notFound"}}});
    let rows = restored.call(&end, false, "b");
    assert_eq!(rows[0].turn.id, "a");
    assert_eq!(
        rows.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(),
        ["review history", "done", "b", "failed"]
    );
    let notify = r#"<subagent_notification>{"agent_id":"a","agent_path":"alias","status":{"completed":"done"}}</subagent_notification>"#;
    assert_eq!(restored.notification(notify).unwrap(), rows[..2]);
    assert!(
        restored
            .notification(&format!("explain {notify}"))
            .is_none()
    );
    assert_eq!(
        label(&format!("{}𐐀more", "a".repeat(78))),
        format!("{}…", "a".repeat(78))
    );
}
