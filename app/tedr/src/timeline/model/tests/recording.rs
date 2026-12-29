use super::*;

// Only record synthetic tool lifecycle fixtures. Rebuild from an allowlist so
// newly added protocol fields cannot accidentally include the original payload.
fn record(events: Vec<Batch>) -> String {
    let mut ids = HashMap::new();
    let mut alias = |id: String| {
        let next = ids.len();
        ids.entry(id).or_insert_with(|| format!("k{next}")).clone()
    };
    let mut lines = String::new();
    for event in events {
        let mut safe = batch("");
        safe.reset = event.reset;
        safe.entries = event
            .entries
            .into_iter()
            .map(|e| {
                assert!(matches!(
                    e.kind.as_str(),
                    "user" | "assistant" | "tool" | "toolUpdate"
                ));
                let mut item = Entry {
                    id: alias(e.id),
                    kind: e.kind,
                    status: e
                        .status
                        .filter(|s| matches!(s.as_str(), "running" | "failed" | "completed")),
                    ..Default::default()
                };
                item.turn.id = alias(e.turn.id);
                item.turn.status = e.turn.status;
                item
            })
            .collect();
        lines.push_str(&serde_json::to_string(&safe).unwrap());
        lines.push('\n');
    }
    lines
}

#[test]
fn reading_replay_redacted_tool_sequence() {
    let event = |kind: &str, turn: &str, status: &str| {
        let mut b = batch("private body");
        b.own_turn = Some("private request".into());
        let e = &mut b.entries[0];
        e.id = "private tool".into();
        e.kind = kind.into();
        e.turn.id = turn.into();
        e.name = Some("private name".into());
        e.image = Some("private image".into());
        e.status = Some(status.into());
        b
    };
    let lines = record(vec![
        event("tool", "private current", "running"),
        event("toolUpdate", "private old", "failed"),
        event("toolUpdate", "private current", "completed"),
        event("toolUpdate", "private current", "completed"),
    ]);
    assert!(!lines.contains("private"));
    let mut t = Transcript::default();
    let mut states = vec![];
    for line in lines.lines() {
        let before = t.generation;
        t.apply(serde_json::from_str(line).unwrap());
        assert_eq!(t.messages.len(), 1, "{lines}");
        states.push((
            t.generation != before,
            t.messages[0].entry.status.clone().unwrap(),
        ));
    }
    assert_eq!(
        states,
        [
            (true, "running".into()),
            (false, "running".into()),
            (true, "completed".into()),
            (false, "completed".into())
        ],
        "{lines}"
    );
}
