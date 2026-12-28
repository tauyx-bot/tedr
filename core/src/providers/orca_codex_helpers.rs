//! Partial port of Orca bab3c9a4 codex/structured/items/codex-collab-agent-tool-call.ts.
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
            "errored" | "failed" => "failed",
            "shutdown" | "interrupted" => "interrupted",
            _ => "running",
        };
        if status == "running" {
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
        let states = item.get("agentsStates").unwrap_or(&item["agents_states"]);
        let mut rows = Vec::new();
        for id in receivers {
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
