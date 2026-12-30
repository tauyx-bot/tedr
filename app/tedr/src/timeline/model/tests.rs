use super::*;

#[cfg(feature = "automation")]
mod recording;

#[test]
#[ignore = "release timing fixture"]
fn baseline_projection() {
    for n in [100, 10_000, 100_000] {
        let mut t = Transcript::default();
        let mut b = batch("");
        b.entries = (0..n)
            .map(|i| Entry {
                id: format!("m{i}"),
                kind: if i % 2 == 0 { "user" } else { "assistant" }.into(),
                text: "example".into(),
                ..Default::default()
            })
            .collect();
        let start = std::time::Instant::now();
        t.apply(b);
        let load_us = start.elapsed().as_micros();
        assert_eq!(t.messages.len(), n.min(MAX_ENTRIES));
        assert!(
            t.messages.capacity() <= 2 * MAX_ENTRIES,
            "capacity={}",
            t.messages.capacity()
        );
        assert_eq!(t.messages.last().unwrap().entry.id, format!("m{}", n - 1));
        let mut tools = batch("");
        tools.entries = (0..500)
            .map(|i| {
                let mut e = Entry {
                    id: format!("t{i}"),
                    kind: "tool".into(),
                    name: Some("read".into()),
                    call_id: Some(format!("c{i}")),
                    status: Some("running".into()),
                    ..Default::default()
                };
                e.turn.id = "tools".into();
                e.turn.status = Some(tedr_protocol::timeline::TurnStatus::Running);
                e
            })
            .collect();
        t.apply(tools);
        let start = std::time::Instant::now();
        for i in 0..10 {
            let mut patch = batch("");
            let e = &mut patch.entries[0];
            e.kind = "toolUpdate".into();
            e.id = format!("t{i}");
            e.turn.id = "tools".into();
            e.status = Some("completed".into());
            t.apply(patch);
        }
        let patches_us = start.elapsed().as_micros();
        assert_eq!(
            t.messages
                .iter()
                .filter(|m| m.entry.status.as_deref() == Some("completed"))
                .count(),
            10
        );
        eprintln!(
            "baseline projection={n} load_us={load_us} ten_patches_us={patches_us} retained={} payload_bytes={} vec_bytes={}",
            t.messages.len(),
            t.size,
            t.messages.capacity() * size_of::<Message>() + t.rows.capacity() * size_of::<Row>()
        );
        let rows = t
            .rows
            .iter()
            .map(|r| (r.key, r.revision))
            .collect::<Vec<_>>();
        t.prepare(false);
        assert!(
            rows.into_iter()
                .eq(t.rows.iter().map(|r| (r.key, r.revision)))
        );
    }
}

#[test]
fn reading_replay_search_restores_manual_close_and_ignores_repeat_settlement() {
    use tedr_protocol::timeline::TurnStatus;
    let mut t = Transcript::default();
    let mut b = batch("thought");
    let entry = &mut b.entries[0];
    entry.kind = "thinking".into();
    entry.turn.id = "native".into();
    entry.turn.status = Some(TurnStatus::Running);
    let mut update = entry.clone();
    t.apply(b);
    assert!(t.rows[0].expanded);
    t.process("turn:native");
    let origin = t.folds.clone();
    assert!(!t.rows[0].expanded);
    assert!(t.reveal("same", "thought"));
    t.restore_folds(origin);
    assert!(!t.rows[0].expanded);
    update.kind = "turnUpdate".into();
    update.turn.status = Some(TurnStatus::Completed);
    let mut end = batch("");
    end.entries = vec![update.clone()];
    t.apply(end);
    assert!(t.folds.groups.is_empty());
    let generation = t.generation;
    for status in [TurnStatus::Completed, TurnStatus::Failed] {
        update.turn.status = Some(status);
        let mut late = batch("");
        late.entries = vec![update.clone()];
        t.apply(late);
        assert_eq!(t.generation, generation);
        assert_eq!(t.messages[0].entry.turn.status, Some(TurnStatus::Completed));
    }
}

#[test]
fn reading_replay_external_identity_and_late_delta() {
    use tedr_protocol::timeline::TurnStatus;
    let mut t = Transcript::default();
    let mut b = batch("");
    b.entries = ["user", "tool", "assistant", "user", "tool", "assistant"]
        .into_iter()
        .enumerate()
        .map(|(i, k)| {
            let mut e = Entry {
                id: format!("external{i}"),
                kind: k.into(),
                text: format!("body{i}"),
                ..Default::default()
            };
            e.turn.id = if i < 3 { "old" } else { "new" }.into();
            e
        })
        .collect();
    let mut end = batch("");
    end.entries.clone_from(&b.entries);
    t.apply(b);
    t.external_activity(Some("new"));
    assert_eq!(
        t.rows
            .iter()
            .filter(|r| r.kind == "tools")
            .map(|r| r.message)
            .collect::<Vec<_>>(),
        vec![4]
    );
    end.entries[3].turn.status = Some(TurnStatus::Completed);
    end.entries[5].turn.status = Some(TurnStatus::Running);
    end.reset = true;
    t.apply(end);
    assert!(!t.rows.iter().any(|r| r.kind == "tools"));
    assert_eq!(t.rows.iter().filter(|r| r.kind == "assistant").count(), 2);
}

#[test]
fn reading_replay_mixed_activity() {
    use tedr_protocol::timeline::TurnStatus;
    let mut t = Transcript::default();
    let mut b = batch("");
    b.entries = [
        "user",
        "tool",
        "thinking",
        "tool",
        "tool",
        "assistant",
        "tool",
        "assistant",
    ]
    .into_iter()
    .enumerate()
    .map(|(i, k)| {
        let mut e = Entry {
            id: format!("r{i}"),
            kind: k.into(),
            text: format!("text{i}"),
            ..Default::default()
        };
        e.turn.id = "native".into();
        if k == "tool" {
            e.name = Some(if i == 3 { "read" } else { "command" }.into());
            e.call_id = Some(e.id.clone());
        }
        e
    })
    .collect();
    b.entries[0].turn.status = Some(TurnStatus::Running);
    let mut opener = b.entries[0].clone();
    t.apply(b);
    assert_eq!(t.rows.iter().filter(|r| r.kind == "tools").count(), 2);
    assert!(!t.rows.iter().any(|r| r.kind == "thinking"));
    assert!(t.reveal("r2", "text2"));
    assert!(t.rows.iter().any(|r| r.kind == "thinking"));
    let mut end = batch("");
    opener.turn.status = Some(TurnStatus::Completed);
    end.entries = vec![opener];
    t.apply(end);
    assert_eq!(t.rows.iter().filter(|r| r.kind == "process").count(), 1);
    assert!(t.rows.iter().any(|r| r.id == "r7"));
}

#[test]
fn single_helper_exposes_direct_entry_and_linked_output() {
    let mut t = Transcript::default();
    let mut b = batch("");
    b.entries = vec![
        Entry {
            id: "helper:a".into(),
            kind: "tool".into(),
            call_id: Some("helper:a".into()),
            name: Some("subagent".into()),
            text: "review".into(),
            status: Some("running".into()),
            ..Default::default()
        },
        Entry {
            id: "result".into(),
            kind: "result".into(),
            call_id: Some("helper:a".into()),
            text: "details".into(),
            ..Default::default()
        },
    ];
    for entry in &mut b.entries {
        entry.turn.id = "review".into();
    }
    b.entries[0].turn.status = Some(tedr_protocol::timeline::TurnStatus::Running);
    t.apply(b);
    assert!(!t.rows.iter().any(|r| r.kind.as_ref() == "tools"));
    let task = t.rows.iter().find(|r| r.kind.as_ref() == "tool").unwrap();
    assert_eq!(t.helper(task), Some("a"));
    assert_eq!(t.task_row_status(task), Some("running"));
    t.toggle("helper:a");
    assert!(t.rows.iter().any(|r| r.body.as_ref() == "details"));
}

#[test]
fn task_summary_deduplicates_delegates_not_followups() {
    let mut t = Transcript::default();
    let tool = |id: &str, call: &str, name: &str, status: &str| Entry {
        id: id.into(),
        kind: "tool".into(),
        name: Some(name.into()),
        call_id: Some(call.into()),
        status: Some(status.into()),
        text: "review".into(),
        ..Default::default()
    };
    let mut b = batch("");
    b.entries = vec![
        tool("1", "helper:a", "subagent", "completed"),
        tool("2", "helper:b", "subagent", "failed"),
        tool("3", "send", "send_input", "completed"),
        tool("4", "helper:a", "subagent", "running"),
    ];
    t.apply(b);
    let group = super::super::zeron_groups::rows_for_entry(&t.messages, 0..4, false).unwrap();
    assert_eq!(group.summary, "2 个子任务 · 1 个完成 · 1 个失败");
    assert_eq!(group.visible.len(), 4);
    let settled = super::super::zeron_groups::rows_for_entry(&t.messages, 0..4, true).unwrap();
    assert!(settled.done && settled.failed);
    assert_eq!(t.helper_status("a"), Some("completed"));
    assert_eq!(t.helper_status("b"), Some("failed"));
    assert_eq!(t.helper_status("send"), None);
    let mut late = batch("");
    late.entries = vec![tool("1", "helper:a", "subagent", "running")];
    t.apply(late);
    assert_eq!(t.messages[0].entry.status.as_deref(), Some("completed"));
}

#[test]
fn host_only_positions_for_navigation() {
    use std::path::Path;
    fn check(path: &Path) {
        if path.is_dir() {
            for entry in std::fs::read_dir(path).unwrap() {
                check(&entry.unwrap().path());
            }
            return;
        }
        let name = path.file_name().unwrap().to_str().unwrap();
        if !name.ends_with(".rs") || name == "tests.rs" {
            return;
        }
        let source = std::fs::read_to_string(path).unwrap();
        let compact: String = source.split_whitespace().collect();
        for call in [
            ".dispatch_event(",
            ".remeasure_items(",
            ".on_scroll_wheel(",
            "ScrollWheelEvent",
            ".set_offset_from_scrollbar(",
            ".scroll_to(",
            ".scroll_by(",
            ".user_scrolled(",
            ".feed.hold(",
            ".feed.jump(",
            ".on_scroll(",
            ".glide.reset(",
        ] {
            let allowed = match (name, call) {
                (
                    "navigation.rs",
                    ".scroll_to(" | ".feed.hold(" | ".feed.jump(" | ".on_scroll(",
                )
                | ("viewport.rs", ".scroll_by(" | ".user_scrolled(" | ".glide.reset(")
                | ("model.rs", ".scroll_to(" | ".feed.hold(")
                | ("timeline.rs" | "sheprd_view.rs", ".feed.jump(") => 1,
                _ => 0,
            };
            assert!(
                compact.matches(call).count() <= allowed,
                "unexpected host intervention: {path:?} {call}"
            );
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/timeline");
    check(&root);
    check(&root.with_extension("rs"));
}

#[test]
fn interrupted_notice_is_not_a_search_result() {
    let mut t = Transcript::default();
    let mut b = batch("target");
    b.entries[0].turn.id = "interrupted".into();
    b.entries[0].turn.phase = tedr_protocol::timeline::MessagePhase::Commentary;
    b.entries[0].turn.status = Some(tedr_protocol::timeline::TurnStatus::Interrupted);
    let mut tool = b.entries[0].clone();
    tool.kind = "tool".into();
    tool.id = "tool".into();
    tool.text = "run".into();
    b.entries.push(tool);
    t.apply(b);
    assert!(t.reveal("same", "target"));
    assert_eq!(
        t.rows[t.feed.list.logical_scroll_top().item_ix]
            .body
            .as_ref(),
        "target"
    );
    let mut later = batch("final");
    later.entries[0].turn.id = "interrupted".into();
    later.entries[0].id = "last".into();
    t.apply(later);
    assert!(t.reveal("same", "target"));
    assert_eq!(
        t.rows[t.feed.list.logical_scroll_top().item_ix]
            .body
            .as_ref(),
        "target"
    );
}

#[test]
fn oversized_snapshots_resolve_duplicates_and_offsets_before_trimming() {
    let mut t = Transcript::default();
    let mut b = batch("a");
    b.entries.extend((1..MAX_ENTRIES).map(|i| Entry {
        id: i.to_string(),
        kind: "user".into(),
        text: "x".into(),
        ..Default::default()
    }));
    b.entries.push(batch("replacement").entries.remove(0));
    let mut delta = batch("!").entries.remove(0);
    delta.offset = Some(11);
    b.entries.push(delta);
    t.apply(b);
    assert_eq!(t.messages.len(), MAX_ENTRIES);
    assert_eq!(t.messages[0].entry.text, "replacement!");
    assert!(!t.has_more && !t.gap);
    let mut b = batch("");
    b.reset = true;
    b.entries = (0..=MAX_ENTRIES)
        .map(|i| Entry {
            id: i.to_string(),
            kind: "user".into(),
            text: "a".into(),
            ..Default::default()
        })
        .collect();
    b.entries[MAX_ENTRIES - 1].image = Some("x".repeat(MAX_BYTES));
    t.apply(b);
    assert_eq!(t.messages.len(), 1);
    assert!(t.has_more);
    assert_eq!(t.edge_id(1), Some(MAX_ENTRIES.to_string()));
}

#[test]
fn full_history_window_keeps_the_requested_edge() {
    let mut t = Transcript::default();
    let mut b = batch("");
    b.entries = (1..=MAX_ENTRIES)
        .map(|i| Entry {
            id: i.to_string(),
            kind: "user".into(),
            text: "a".into(),
            ..Default::default()
        })
        .collect();
    t.apply(b);
    let mut older = batch("earlier");
    t.feed.hold();
    t.feed.list.scroll_to(gpui::ListOffset::default());
    let first = t.rows[0].key;
    older.prepend = true;
    older.has_more = Some(true);
    t.apply(older);
    assert_eq!(t.edge_id(-1).as_deref(), Some("same"));
    assert_eq!(t.rows[t.feed.list.logical_scroll_top().item_ix].key, first);
    assert!(t.has_more);
    assert_eq!(t.messages.len(), MAX_ENTRIES);
    let mut newer = batch("latest");
    newer.entries[0].id = MAX_ENTRIES.to_string();
    t.apply(newer);
    assert_eq!(t.edge_id(1), Some(MAX_ENTRIES.to_string()));
    assert_eq!(t.edge_id(-1).as_deref(), Some("1"));
}

#[test]
fn search_uses_the_same_case_rules_as_sqlite_and_highlighting() {
    let mut t = Transcript::default();
    t.apply(batch(&format!(
        "Äbc\n\n{}中文äBC",
        "line text\n\n".repeat(950)
    )));
    assert!(t.reveal("same", "äbc"));
    let ix = t.feed.list.logical_scroll_top().item_ix;
    assert!(t.rows[ix].body.contains("中文äBC"));
}

#[test]
fn search_reveals_the_matching_block() {
    let mut t = Transcript::default();
    t.apply(batch(&format!(
        "{}target phrase",
        "line text\n\n".repeat(950)
    )));
    assert!(t.rows.len() > 1);
    assert!(t.reveal("same", "TARGET PHRASE"));
    let ix = t.feed.list.logical_scroll_top().item_ix;
    assert!(t.rows[ix].body.contains("target phrase"));
}

#[test]
fn pending_send_is_reconciled_by_id_only() {
    let mut t = Transcript::default();
    t.apply(batch("previous"));
    t.pending_send("failed", Some(&"question".into()));
    assert_eq!(t.rows.len(), 2);
    t.pending_send("failed", None);
    assert_eq!(t.rows.len(), 1);
    t.pending_send("accepted", Some(&"question".into()));
    let mut b = batch("question");
    b.entries[0].id = "accepted".into();
    b.entries[0].kind = "user".into();
    t.apply(b);
    t.pending_send("accepted", None);
    assert_eq!(t.rows.len(), 2);
    assert!(t.sending.is_none());
}

#[test]
#[ignore = "release timing fixture"]
fn stream_cost() {
    for turns in [2, 10, 100, 1000] {
        let mut data = Transcript::default();
        let mut b = batch("");
        b.entries.clear();
        for i in 0..turns {
            for kind in ["user", "assistant"] {
                b.entries.push(Entry {
                    id: format!("{kind}-{i}"),
                    kind: kind.into(),
                    text: "a".into(),
                    ..Default::default()
                });
            }
        }
        data.apply(b);
        let start = std::time::Instant::now();
        for i in 1..=100 {
            let mut delta = batch("b");
            delta.entries[0].id = format!("assistant-{}", turns - 1);
            delta.entries[0].offset = Some(i);
            data.apply(delta);
        }
        eprintln!(
            "baseline turns={turns} deltas_us={}",
            start.elapsed().as_micros()
        );
        assert_eq!(data.rows.last().unwrap().body.len(), 101);
        let before: Vec<_> = data.rows.iter().map(|r| (r.key, r.revision)).collect();
        data.prepare(true);
        assert_eq!(
            before,
            data.rows
                .iter()
                .map(|r| (r.key, r.revision))
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn pending_prompt_survives_empty_window_and_is_reconciled_once() {
    let mut t = Transcript::default();
    t.begin_prompt(42, "hi".into());
    let mut empty = batch("");
    empty.reset = true;
    empty.entries.clear();
    t.apply(empty);
    assert!(t.pending_prompt());
    assert_eq!(t.rows[0].body.as_ref(), "hi");
    let mut real = batch("hi");
    real.entries[0].kind = "user".into();
    t.apply(real);
    assert!(!t.pending_prompt());
    assert_eq!(t.rows.len(), 1);
    assert_eq!(t.rows[0].id.as_ref(), "same");
}

#[test]
fn unsupported_frame_is_never_a_selection_source() {
    let mut b = batch("PRIVATE_FRAME");
    b.entries[0].kind = "unknown".into();
    let mut transcript = Transcript::default();
    transcript.apply(b);
    assert_eq!(transcript.text(&transcript.rows[0]), "暂不支持此消息类型");
    assert_eq!(transcript.rows[0].body.as_ref(), "暂不支持此消息类型");
}
#[test]
fn compaction_title_distinguishes_failure_and_interruption() {
    for (status, title) in [
        ("failed", "上下文压缩失败"),
        ("interrupted", "上下文压缩已中断"),
        ("completed", "上下文压缩"),
    ] {
        let mut update = batch("summary");
        update.entries[0].kind = "compaction".into();
        update.entries[0].status = Some(status.into());
        let mut data = Transcript::default();
        data.apply(update);
        assert_eq!(data.rows[0].title.as_ref(), title);
    }
}

#[test]
fn compaction_media_follows_disclosure_and_source() {
    use tedr_protocol::timeline::ContentBlock;
    let mut update = batch("summary");
    update.entries[0].kind = "compaction".into();
    update.entries[0].blocks = vec![
        ContentBlock::InlineImage {
            data: "first".into(),
        },
        ContentBlock::Resource {
            name: "link".into(),
            uri: "https://example.org".into(),
        },
        ContentBlock::InlineImage {
            data: "second".into(),
        },
    ];
    let mut data = Transcript::default();
    data.apply(update);
    assert_eq!(data.rows.len(), 1);
    data.toggle("same");
    assert_eq!(
        data.rows
            .iter()
            .map(|r| r.kind.as_ref())
            .collect::<Vec<_>>(),
        ["compaction", "image", "resource", "image"]
    );
    assert_eq!(data.source(&data.rows[1]), Some("first"));
    assert_eq!(data.source(&data.rows[3]), Some("second"));
    assert!(
        matches!(data.content(&data.rows[2]), [ContentBlock::Resource { name, .. }] if name == "link")
    );
    assert_ne!(data.rows[1].key, data.rows[3].key);
    data.toggle("same");
    assert_eq!(data.rows.len(), 1);
}

#[test]
fn compaction_summary_folds_and_transient_activity_clears() {
    let mut update = batch("summary");
    update.entries[0].kind = "compaction".into();
    let mut status = update.entries[0].clone();
    status.kind = "notice".into();
    status.id = "activity".into();
    status.text = "retry".into();
    update.entries.push(status.clone());
    let mut data = Transcript::default();
    data.apply(update);
    assert_eq!(data.rows.len(), 2);
    assert!(data.rows[0].collapsed());
    let id = data.rows[0].id.clone();
    data.toggle(&id);
    assert!(data.rows[0].expanded);
    let mut clear = batch("");
    status.status = Some("removed".into());
    status.text.clear();
    clear.entries = vec![status];
    data.apply(clear);
    assert_eq!(data.rows.len(), 1);
    assert_eq!(data.rows[0].id, id);
}

#[test]
fn failure_details_are_virtualized_only_after_disclosure() {
    let full = format!("编译失败\n{}结束", "诊断行\n".repeat(900));
    let mut b = batch(&full);
    b.entries[0].kind = "error".into();
    let mut t = Transcript::default();
    t.apply(b);
    assert_eq!(t.rows.len(), 1);
    assert!(t.rows[0].collapsed());
    assert_eq!(t.rows[0].title.as_ref(), "编译失败");
    let id = t.rows[0].id.clone();
    let key = t.rows[0].key;
    t.toggle(&id);
    assert!(t.rows.len() > 1);
    assert_eq!(t.text(&t.rows[0]), full);
    let details = t.rows.iter().map(|r| r.body.as_ref()).collect::<String>();
    assert_eq!(format!("{}\n{details}", t.rows[0].title), full);
    t.toggle(&id);
    assert_eq!(t.rows.len(), 1);
    assert_eq!(t.rows[0].key, key);
}

#[test]
fn visible_commentary_is_copyable() {
    let mut b = batch("用户追加前的答复");
    b.entries[0].turn.phase = tedr_protocol::timeline::MessagePhase::Commentary;
    let mut transcript = Transcript::default();
    transcript.apply(b);
    assert_eq!(
        transcript.answer(transcript.rows.last().unwrap().answer.as_deref().unwrap()),
        "用户追加前的答复"
    );
}
#[test]
fn interleaved_answer_copies_only_its_own_parts() {
    let mut b = batch("");
    b.entries = [
        ("a", "user"),
        ("a", "assistant"),
        ("b", "user"),
        ("b", "assistant"),
        ("a", "assistant"),
    ]
    .iter()
    .enumerate()
    .map(|(i, &(turn, kind))| {
        let mut row = Entry {
            id: format!("r{i}"),
            kind: kind.into(),
            text: format!("part{i}"),
            ..Default::default()
        };
        row.turn.id = turn.into();
        row
    })
    .collect();
    let mut t = Transcript::default();
    t.apply(b);
    let answers = t
        .rows
        .iter()
        .filter_map(|r| r.answer.as_deref().map(|a| t.answer(a)))
        .collect::<Vec<_>>();
    assert_eq!(answers, ["part3", "part1\n\npart4"]);
}
#[test]
fn late_activity_keeps_one_disclosure_and_its_own_prompt() {
    let mut b = batch("");
    b.entries = [
        ("a", "user"),
        ("a", "tool"),
        ("b", "user"),
        ("b", "assistant"),
        ("a", "tool"),
        ("a", "assistant"),
    ]
    .iter()
    .enumerate()
    .map(|(i, &(turn, kind))| {
        let mut row = Entry {
            id: format!("r{i}"),
            kind: kind.into(),
            text: format!("words{i}"),
            ..Default::default()
        };
        row.turn.id = turn.into();
        row
    })
    .collect();
    let mut t = Transcript::default();
    t.apply(b);
    assert_eq!(
        t.rows
            .iter()
            .filter(|r| r.kind.as_ref() == "process")
            .count(),
        1
    );
    let last = t.rows.last().unwrap();
    assert_eq!(last.prompt, Some(0));
    assert_eq!(t.prompt_id(last.prompt.unwrap()), t.rows[0].id.as_ref());
    assert_eq!(t.text(last), last.body.as_ref());
    assert_eq!(t.answer(last.answer.as_deref().unwrap()), "words5");
    t.process("turn:a");
    assert_eq!(
        t.rows.iter().filter(|r| r.kind.as_ref() == "tools").count(),
        2
    );
    assert_eq!(
        t.rows
            .iter()
            .filter(|r| r.kind.as_ref() == "assistant")
            .map(|r| r.message)
            .collect::<Vec<_>>(),
        [3, 5]
    );
}
#[test]
fn steer_keeps_previous_and_first_split_reply() {
    let mut b = batch("");
    let seed = b.entries.pop().unwrap();
    for (i, kind) in [
        "user",
        "assistant",
        "tool",
        "user",
        "image",
        "tool",
        "assistant",
        "thinking",
        "assistant",
        "tool",
        "assistant",
        "tool",
        "assistant",
    ]
    .iter()
    .enumerate()
    {
        let mut e = Entry {
            id: format!("r{i}"),
            kind: kind.to_string(),
            text: format!("part{i}"),
            ..seed.clone()
        };
        e.turn.id = "opener".into();
        if i == 1 {
            e.turn.phase = tedr_protocol::timeline::MessagePhase::Commentary;
        }
        b.entries.push(e);
    }
    let mut t = Transcript::default();
    t.apply(b);
    assert_eq!(
        t.rows
            .iter()
            .filter(|r| r.kind.as_ref() != "process")
            .map(|r| r.message)
            .collect::<Vec<_>>(),
        [0, 1, 4, 3, 6, 8, 12]
    );
    assert_eq!(
        t.answer(t.rows.last().unwrap().answer.as_deref().unwrap()),
        "part12"
    );
}

#[test]
fn implementation_prompt_folds_without_replacing_original() {
    let text = "PLEASE IMPLEMENT THIS PLAN:\r\n# 修复滚动\r\n\r\n正文";
    let mut b = batch(text);
    b.entries[0].kind = "user".into();
    let mut t = Transcript::default();
    t.apply(b);
    let id = t.rows[0].id.to_string();
    assert_eq!(t.rows[0].title.as_ref(), "计划 · 修复滚动");
    assert!(!t.rows[0].expanded);
    t.toggle(&id);
    assert!(t.rows[0].expanded);
    assert_eq!(t.rows[0].body.as_ref(), text);
}

#[test]
fn whole_turn_is_one_disclosure_after_pagination_and_settle() {
    use tedr_protocol::timeline::{MessagePhase, TurnStatus};
    let mut b = batch("");
    let template = b.entries.pop().unwrap();
    for (n, k) in [
        "user",
        "assistant",
        "tool",
        "assistant",
        "tool",
        "assistant",
        "assistant",
    ]
    .iter()
    .enumerate()
    {
        let mut e = template.clone();
        e.id = format!("id-{n}");
        e.kind = k.to_string();
        e.text = format!("text-{n}");
        e.turn.id = "native".into();
        e.turn.phase = match n {
            1 | 3 => MessagePhase::Commentary,
            5 | 6 => MessagePhase::FinalAnswer,
            _ => MessagePhase::Unknown,
        };
        if n == 0 {
            e.turn.status = Some(TurnStatus::Running);
        }
        if n == 2 {
            e.status = Some("failed".into());
        }
        b.entries.push(e);
    }
    let mut t = Transcript::default();
    let mut earlier = batch("");
    earlier.entries = b.entries.drain(..3).collect();
    earlier.prepend = true;
    t.apply(b);
    let last = t.rows.last().unwrap().key;
    t.apply(earlier);
    assert_eq!(
        t.rows.iter().filter(|r| r.kind.as_ref() == "tools").count(),
        2
    );
    let mut finished = batch("");
    let mut opener = t.messages[0].entry.clone();
    opener.turn.status = Some(TurnStatus::Completed);
    opener.turn.duration_ms = Some(86000);
    finished.entries = vec![opener];
    t.apply(finished);
    assert_eq!(t.rows.len(), 4);
    assert_eq!(t.rows[1].title.as_ref(), "用时 1分钟26秒");
    assert_eq!(
        t.answer(t.rows.last().unwrap().answer.as_deref().unwrap()),
        "text-5\n\ntext-6"
    );
    t.process("turn:native");
    assert_eq!(t.rows.last().unwrap().key, last);
    assert_eq!(t.rows.iter().filter(|r| r.answer.is_some()).count(), 1);
    assert!(!t.rows.iter().any(|r| r.kind.as_ref() == "tool"));
    let ix = t.rows.iter().position(|r| r.id.as_ref() == "id-3").unwrap();
    t.feed.hold();
    t.feed.list.scroll_to(gpui::ListOffset {
        item_ix: ix,
        offset_in_item: gpui::px(8.),
    });
    t.process("turn:native");
    assert!(
        !t.feed.following(),
        "folding a visible detail resumed following"
    );
    assert_eq!(t.feed.list.logical_scroll_top().item_ix, 1);
}

#[test]
fn process_never_overtakes_an_answer_or_new_prompt() {
    let mut b = batch("");
    let seed = b.entries.pop().unwrap();
    for (i, k) in [
        "user",
        "assistant",
        "tool",
        "approval",
        "thinking",
        "assistant",
        "user",
        "user",
        "assistant",
    ]
    .into_iter()
    .enumerate()
    {
        b.entries.push(Entry {
            id: format!("row-{i}"),
            kind: k.into(),
            text: format!("message {i}"),
            ..seed.clone()
        });
    }
    let mut t = Transcript::default();
    t.apply(b);
    assert_eq!(
        t.rows
            .iter()
            .filter(|r| r.kind.as_ref() == "process")
            .count(),
        1
    );
    assert!(t.rows.iter().any(|r| r.kind.as_ref() == "approval"));
    t.process("turn:row-0");
    let visible = t
        .rows
        .iter()
        .filter(|r| r.kind != "process")
        .map(|r| r.message)
        .collect::<Vec<_>>();
    assert_eq!(visible, (0..9).collect::<Vec<_>>());
    assert_eq!(t.rows.last().unwrap().prompt, Some(7));
}

#[test]
fn markdown_tail_preserves_fenced_code_and_previous_identity() {
    let mut t = Transcript::default();
    let text = format!(
        "说明\n\n```rust\n{}\n```\n\n|字段|值|\n|---|---|\n|a|1|\n\n尾部",
        "let a=1;\n".repeat(400)
    );
    t.apply(batch(&text));
    assert_eq!(t.rows.len(), 4);
    let before = (t.rows[1].key, t.rows[1].revision);
    t.apply(batch(&(text.clone() + "新增")));
    assert_eq!((t.rows[1].key, t.rows[1].revision), before);
    assert_eq!(
        t.rows.iter().map(|r| r.body.as_ref()).collect::<String>(),
        text + "新增"
    );
}

#[test]
fn tool_patch_replay_preserves_prefix_and_rejects_unrelated_targets() {
    let mut t = Transcript::default();
    let mut b = batch("first");
    b.entries[0].turn.id = "old".into();
    let mut tool = Entry {
        id: "call".into(),
        kind: "tool".into(),
        name: Some("read".into()),
        ..Default::default()
    };
    tool.turn.id = "current".into();
    tool.turn.status = Some(tedr_protocol::timeline::TurnStatus::Running);
    b.entries.push(tool);
    t.apply(b);
    let original = (t.rows[0].key, t.rows[0].revision);
    for (id, turn, status, changed) in [
        ("absent", "current", "failed", false),
        ("call", "old", "failed", false),
        ("call", "current", "failed", true),
        ("call", "current", "failed", false),
    ] {
        let mut b = batch("");
        let e = &mut b.entries[0];
        e.kind = "toolUpdate".into();
        e.id = id.into();
        e.turn.id = turn.into();
        e.status = Some(status.into());
        let before = t.generation;
        t.apply(b);
        assert_eq!(t.generation != before, changed, "id={id} turn={turn}");
        if changed {
            assert_eq!(t.changed_from, 1);
        }
        assert_eq!((t.rows[0].key, t.rows[0].revision), original);
    }
    assert!(t.rows.iter().any(|r| r.kind == "tools" && r.failed));
}

#[test]
fn tool_status_patch_never_appends_an_unloaded_tool() {
    let mut t = Transcript::default();
    let mut page = batch("command");
    page.has_more = Some(true);
    let tool = &mut page.entries[0];
    tool.kind = "tool".into();
    tool.id = "loaded".into();
    tool.turn.id = "a".into();
    t.apply(page);
    let mut patch = batch("");
    patch.entries = ["older", "loaded"]
        .map(|id| {
            let mut e = batch("").entries.pop().unwrap();
            e.kind = "toolUpdate".into();
            e.id = id.into();
            e.turn.id = "a".into();
            e.status = Some("failed".into());
            e
        })
        .into();
    t.apply(patch);
    assert_eq!(t.messages.len(), 1);
    assert_eq!(t.messages[0].entry.status.as_deref(), Some("failed"));
    assert_eq!(t.messages[0].entry.text, "command");
    assert!(t.has_more);
}

#[test]
fn settle_without_loaded_opener_keeps_paginated_rows() {
    let mut t = Transcript::default();
    let mut page = batch("");
    page.has_more = Some(true);
    page.entries = (0..101)
        .map(|i| {
            let mut e = batch("answer").entries.pop().unwrap();
            e.id = i.to_string();
            e.turn.id = if i % 2 == 0 { "a" } else { "b" }.into();
            e
        })
        .collect();
    t.apply(page);
    let mut patch = batch("");
    let e = &mut patch.entries[0];
    e.kind = "turnUpdate".into();
    e.id = "opener".into();
    e.turn.id = "a".into();
    e.turn.status = Some(tedr_protocol::timeline::TurnStatus::Completed);
    e.turn.duration_ms = Some(5000);
    t.apply(patch);
    assert!(t.has_more);
    assert_eq!(t.messages.len(), 101);
    for (i, m) in t.messages.iter().enumerate() {
        assert_eq!(m.entry.id, i.to_string());
        assert_eq!(m.entry.text, "answer");
        assert_eq!(m.entry.turn.duration_ms, (i % 2 == 0).then_some(5000));
    }
}

fn batch(text: &str) -> Batch {
    Batch {
        own_turn: None,
        prepend: false,
        has_more: None,
        reset: false,
        stale: false,
        reason: None,
        entries: vec![Entry {
            blocks: vec![],
            turn: Default::default(),
            status: None,
            time: None,
            id: "same".into(),
            kind: "assistant".into(),
            text: text.into(),
            call_id: None,
            name: None,
            image: None,
            offset: None,
        }],
    }
}

#[test]
fn process_links_results_and_preserves_answer_target() {
    let mut turn = batch("");
    let seed = turn.entries[0].clone();
    turn.entries = [
        "user",
        "thinking",
        "tool",
        "result",
        "diff",
        "image",
        "resource",
        "assistant",
    ]
    .into_iter()
    .enumerate()
    .map(|(i, k)| {
        let mut e = seed.clone();
        e.id = format!("row-{}", i + 1);
        e.kind = k.into();
        e.text = format!("text-{i}");
        if k == "tool" {
            e.blocks
                .push(tedr_protocol::timeline::ContentBlock::ToolCall {
                    name: "bash".into(),
                    input: Some("git status --short".into()),
                    exit_code: Some(0),
                });
        }
        if matches!(k, "tool" | "result" | "image" | "resource") {
            e.call_id = Some("call".into());
        }
        e
    })
    .collect();
    let mut data = Transcript::default();
    data.apply(turn);
    assert_eq!(data.rows.len(), 3);
    assert_eq!(data.rows[1].title.as_ref(), "查看过程");
    assert_eq!(data.rows[2].prompt, Some(0));
    data.process("turn:row-1");
    data.process("row-3");
    assert!(
        !data
            .rows
            .iter()
            .any(|r| matches!(r.id.as_ref(), "row-4" | "row-6" | "row-7"))
    );
    data.toggle("row-3");
    let tool = data
        .rows
        .iter()
        .find(|r| r.id.as_ref() == "row-3" && r.kind.as_ref() == "tool")
        .unwrap();
    assert_eq!(tool.body.as_ref(), "git status --short");
    assert_eq!(data.preview(tool), "text-2");
    assert_eq!(data.text(tool), tool.body.as_ref());
    for id in ["row-6", "row-7"] {
        assert!(data.rows.iter().any(|r| r.id.as_ref() == id && r.expanded));
    }
    assert!(
        data.rows
            .iter()
            .any(|r| r.id.as_ref() == "row-4" && r.expanded)
    );
    data.toggle("row-5");
    assert!(
        data.rows
            .iter()
            .any(|r| r.id.as_ref() == "row-5" && r.expanded)
    );
}

#[test]
fn collapsed_summary_counts_files_once_even_when_result_arrives_first() {
    let mut b = batch("");
    let e = b.entries.pop().unwrap();
    for (i, k) in ["result", "tool", "tool", "assistant"]
        .into_iter()
        .enumerate()
    {
        b.entries.push(Entry {
            id: format!("part{i}"),
            kind: k.into(),
            text: "a.ts".into(),
            name: Some("edit".into()),
            call_id: Some(if i < 2 { "a" } else { "b" }.into()),
            status: (i == 2).then(|| "error".into()),
            ..e.clone()
        });
    }
    let mut t = Transcript::default();
    t.apply(b);
    assert_eq!(t.rows[0].title.as_ref(), "查看过程");
    assert_eq!(t.rows.len(), 2);
    t.process("turn:part0");
    assert!(
        t.rows
            .iter()
            .any(|r| r.title.as_ref() == "已编辑 1 个文件 · 1 项失败")
    );
}
#[test]
fn image_only_input_has_no_empty_bubble_and_keeps_retry_target() {
    for text in ["", "（图片）"] {
        let mut b = batch(text);
        b.entries[0].kind = "user".into();
        let id = b.entries[0].id.clone();
        b.entries.push(Entry {
            id: "photo".into(),
            kind: "image".into(),
            image: Some("data:image/png;base64,AA==".into()),
            ..Default::default()
        });
        b.entries.push(Entry {
            id: "reply".into(),
            kind: "assistant".into(),
            text: "done".into(),
            ..Default::default()
        });
        let mut t = Transcript::default();
        t.apply(b);
        let expected: &[&str] = if text.is_empty() {
            &["image", "assistant"]
        } else {
            &["image", "user", "assistant"]
        };
        assert_eq!(
            t.rows.iter().map(|r| r.kind.as_ref()).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(t.prompt_id(t.rows.last().unwrap().prompt.unwrap()), id);
    }
}

#[test]
fn image_source_survives_prepend_and_counts_towards_bytes() {
    let mut data = Transcript::default();
    let mut image = batch("");
    let item = &mut image.entries[0];
    item.kind = "image".into();
    let before = bytes(item);
    let url = "data:image/png;base64,AA==";
    item.image = Some(url.into());
    assert_eq!(bytes(item), before + url.len());
    data.apply(image);
    let mut prior = batch("prior");
    prior.entries[0].id = "prior".into();
    prior.prepend = true;
    data.apply(prior);
    assert_eq!(data.source(&data.rows[1]), Some(url));
}

#[test]
fn earlier_page_keeps_newer_duplicate_and_precedes_current_rows() {
    let mut data = Transcript::default();
    data.apply(batch("newer"));
    let key = data.rows[0].key;
    let mut prior = batch("stale copy");
    let mut older = prior.entries[0].clone();
    older.id = "older".into();
    older.text = "first".into();
    prior.entries.insert(0, older);
    prior.prepend = true;
    prior.has_more = Some(true);
    data.apply(prior);
    assert_eq!(data.rows.len(), 2);
    assert_eq!(data.rows[0].body.as_ref(), "first");
    assert_eq!(data.rows[1].body.as_ref(), "newer");
    assert_eq!(data.rows[1].key, key);
    assert!(data.has_more);
}

#[test]
fn history_issue_survives_live_and_older_entries() {
    use tedr_protocol::timeline::HistoryIssue::RecordNotFound;
    let mut data = Transcript::default();
    data.apply(batch("cached"));
    let mut status = batch("");
    status.entries.clear();
    status.stale = true;
    status.reason = Some(RecordNotFound);
    data.apply(status);
    data.apply(batch("live"));
    assert_eq!(data.stale, Some(RecordNotFound));
    let mut older = batch("previous");
    older.entries[0].id = "previous".into();
    older.prepend = true;
    data.apply(older);
    assert_eq!(data.stale, Some(RecordNotFound));
    let mut recovered = batch("");
    recovered.entries.clear();
    data.apply(recovered);
    assert!(data.stale.is_none());
    assert_eq!(data.rows.len(), 2);
}

#[test]
fn transient_stale_preserves_content_until_same_id_recovers() {
    let mut data = Transcript::default();
    data.apply(batch("first"));
    let key = data.rows[0].key;
    data.apply(Batch {
        own_turn: None,
        prepend: false,
        has_more: None,
        reset: true,
        stale: true,
        entries: vec![],
        reason: Some(tedr_protocol::timeline::HistoryIssue::Offline),
    });
    assert_eq!(
        data.stale,
        Some(tedr_protocol::timeline::HistoryIssue::Offline)
    );
    assert_eq!(data.rows[0].body.as_ref(), "first");
    data.apply(batch("second"));
    assert!(data.stale.is_none());
    assert_eq!(data.rows.len(), 1);
    assert_eq!(data.rows[0].key, key);
    assert_eq!(data.rows[0].body.as_ref(), "second");
}

#[test]
fn folded_blocks_survive_refresh_and_split_without_losing_unicode() {
    let text = "长文本测试\n".repeat(900);
    let mut update = batch(&text);
    update.entries[0].kind = "thinking".into();
    let mut data = Transcript::default();
    data.apply(update);
    assert_eq!(data.rows.len(), 1);
    data.process("turn:same");
    assert!(data.rows.len() > 1);
    assert_eq!(
        data.rows
            .iter()
            .map(|r| r.body.as_ref())
            .collect::<String>(),
        text
    );
    let mut reset = batch("updated");
    reset.entries[0].kind = "thinking".into();
    reset.reset = true;
    data.apply(reset);
    assert!(data.rows[0].expanded);
}

#[test]
fn appended_text_equals_whole_text_and_gaps_are_noticed() {
    let text = "# 标题\n\n第一段\n\n```rust\nlet a=1;\n```\n\n|a|b|\n|---|---|\n|1|2|\n\n结尾";
    let append = |offset: usize, text: &str| {
        let mut b = batch(text);
        b.entries[0].offset = Some(offset);
        b
    };
    let mut data = Transcript::default();
    for (i, c) in text.char_indices() {
        data.apply(append(i, &c.to_string()));
    }
    let mut whole = Transcript::default();
    whole.apply(batch(text));
    let show = |t: &Transcript| t.rows.iter().map(|r| r.body.clone()).collect::<Vec<_>>();
    assert_eq!(show(&data), show(&whole));
    // An overlap adds only what is new; a repeat changes nothing.
    data.apply(append(text.len() - "结尾".len(), "结尾了"));
    data.apply(append(0, "# 标题"));
    assert_eq!(data.text(&data.rows[0]), format!("{text}了"));
    assert!(!data.gap);
    data.apply(append(text.len() + 100, "丢了一段"));
    assert!(data.gap);
    let mut again = batch(text);
    again.reset = true;
    data.apply(again);
    assert!(!data.gap);
}
