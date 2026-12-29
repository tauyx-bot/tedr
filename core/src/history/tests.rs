use super::*;
use std::io::Write;
fn show(rows: &[V]) -> Vec<String> {
    rows.iter()
        .map(|r| format!("{}:{}", text(&r["kind"]), text(&r["text"])))
        .collect()
}
fn item(it: V) -> String {
    format!(
        "{}\n",
        json!({"type":"event_msg","payload":{"type":"item_completed","item":it}})
    )
}
#[test]
fn packed_prefix_tracks_complete_lines_across_rewrites() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rollout.jsonl");
    let packed = path.with_extension("jsonl.zst");
    let save = |data: &str| -> Result<()> {
        fs::write(&packed, zstd::encode_all(data.as_bytes(), 1)?)?;
        Ok(())
    };
    let user = |body: &str| {
        format!(
            "{}\n",
            json!({"type":"event_msg",
        "payload":{"type":"user_message","message":body}})
        )
    };
    let first = user("first");
    let tail = user(&"x".repeat(20000));
    save(&format!("{first}{}", tail.trim_end()))?;
    let initial = read(&path, "codex", None)?;
    assert_eq!(initial.mark.offset, first.len() as u64);
    assert_eq!(show(&initial.rows), ["user:first"]);
    save(&format!("{first}{tail}"))?;
    let next = read(&path, "codex", Some(initial.mark))?;
    assert!(!next.replace);
    assert_eq!(next.rows.len(), 1);
    assert_eq!(next.rows[0]["text"], "x".repeat(20000));
    save(&format!("{}{tail}", user("other")))?;
    let changed = read(&path, "codex", Some(next.mark))?;
    assert!(changed.replace);
    assert_eq!(changed.rows[0]["text"], "other");
    let reopened = read(&path, "codex", Some(changed.mark))?;
    assert!(!reopened.replace && reopened.rows.is_empty());
    Ok(())
}
#[test]
fn legacy_codex_cursor_does_not_claim_external_input_by_first_line() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rollout.jsonl");
    let mark = serde_json::from_value(json!({"sent":[{"id":"local","text":"same"}]}))?;
    let row = json!({"type":"response_item","payload":{"type":"message","role":"user",
        "content":[{"type":"input_text","text":"same\nexternal"}]}});
    fs::write(&path, format!("{row}\n"))?;
    let news = read(&path, "codex", Some(mark))?;
    assert_eq!(show(&news.rows), ["user:same\nexternal"]);
    assert_eq!(news.mark.sent[0].id, "local");
    assert!(json!(news.mark.sent)[0].get("text").is_none());
    Ok(())
}
#[test]
fn codex_steer_keeps_the_original_reply_namespace() {
    let mut r = Reader::default();
    r.mark.sent("first", Some("turn"));
    r.mark.sent("follow", Some("turn"));
    for _ in 0..2 {
        r.mark.native_turn = true;
        r.mark.turn = "turn".into();
        for id in ["first", "follow"] {
            r.input(id.into(), Some(id), "same", None);
            assert!(r.mark.own);
            assert_eq!(r.mark.linked["turn"], "first");
        }
        r.input("other".into(), Some("other"), "same", None);
        assert!(!r.mark.own);
        r.mark.rebuild();
    }
}
#[test]
fn codex_claims_survive_reopen_and_out_of_order_turns() -> Result<()> {
    let mut mark = Mark::default();
    for i in 0..257 {
        mark.sent(&format!("c{i}"), Some(&format!("t{i}")));
    }
    let saved = serde_json::to_string(&mark)?;
    assert!(!saved.contains("重复输入"));
    let mut mark: Mark = serde_json::from_str(&saved)?;
    mark.native_turn = true;
    mark.turn = "external".into();
    mark.user(None, None);
    assert!(!mark.own);
    mark.user(Some("c0"), None);
    assert!(!mark.own);
    for i in [256, 0] {
        mark.turn = format!("t{i}");
        mark.user(None, None);
        assert!(mark.own);
        mark.user(None, None);
        assert!(!mark.own);
    }
    assert_eq!(mark.sent.len(), 255);
    Ok(())
}
#[test]
fn codex_command_history_preserves_argv_and_exit_status() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rollout.jsonl");
    fs::write(
        &path,
        item(
            json!({"type":"CommandExecution","id":"c","command":["git","status","--short"],"exit_code":3,"status":"failed"}),
        ),
    )?;
    let rows = read(&path, "codex", None)?.rows;
    let entry: tedr_protocol::timeline::Entry = serde_json::from_value(rows[0].clone())?;
    assert_eq!(entry.detail_text(), "git status --short");
    assert!(matches!(
        entry.blocks[0],
        tedr_protocol::timeline::ContentBlock::ToolCall {
            exit_code: Some(3),
            ..
        }
    ));
    Ok(())
}
#[test]
fn codex_record_keeps_tools_and_skips_own_turns_and_added_context() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rollout.jsonl");
    let raw = |role: &str, body: &str| {
        format!(
            "{}\n",
            json!({"type":"response_item","payload":{"type":"message","role":role,"content":[{"text":body}]}})
        )
    };
    let user = |id: &str, body: &str| {
        item(json!({"type":"UserMessage","id":"u","client_id":id,"content":[{"text":body}]}))
    };
    fs::write(
        &path,
        [
            raw("user", "<environment_context>x</environment_context>"),
            raw("user", "外部提问"),
            user("ext", "外部提问"),
            item(json!({"type":"CommandExecution","id":"c1","command":["pwsh","-Command","rg foo"],"aggregated_output":"hit","status":"failed"})),
            item(json!({"type":"FileChange","id":"f1","status":"completed","changes":{"a.rs":{"type":"update","unified_diff":"@@ -1 +1 @@\n-a\n+b"}}})),
            raw("assistant", "好了"),
            item(json!({"type":"AgentMessage","id":"m","content":[{"text":"好了"}]})),
        ]
        .concat(),
    )?;
    let first = read(&path, "codex", None)?;
    assert!(first.replace);
    assert_eq!(
        show(&first.rows),
        [
            "user:外部提问",
            "tool:rg foo",
            "result:hit",
            "tool:fileChange",
            "diff:@@ -1 +1 @@\n-a\n+b",
            "assistant:好了"
        ]
    );
    assert_eq!(first.rows[1]["status"], "failed");

    let mut mark = first.mark;
    mark.sent("mine", Some("native-turn"));
    let mut f = fs::File::options().append(true).open(&path)?;
    let answer = |t: &str| item(json!({"type":"AgentMessage","id":"m","content":[{"text":t}]}));
    write!(f, "{}{}", user("mine", "同样的话"), answer("tedr 已显示"))?;
    let own = read(&path, "codex", Some(mark))?;
    assert!(own.rows.is_empty() && !own.replace);
    // The rest of our turn may be flushed later, then another client continues.
    write!(
        f,
        "{}{}{}{{\"half",
        answer("迟到的一条"),
        user("other", "同样的话"),
        answer("外部回答")
    )?;
    let next = read(&path, "codex", Some(own.mark))?;
    assert_eq!(show(&next.rows), ["user:同样的话", "assistant:外部回答"]);
    let last = read(&path, "codex", Some(next.mark))?;
    assert!(last.rows.is_empty());
    // Codex packs idle records: the same content, still found and not read twice.
    let zst = dir.path().join("rollout.jsonl.zst");
    fs::write(&zst, zstd::encode_all(fs::File::open(&path)?, 0)?)?;
    drop(f);
    fs::remove_file(&path)?;
    assert!(signature(&path).is_some());
    assert_eq!(read(&path, "codex", None)?.rows.len(), 11);
    let idle = read(&path, "codex", Some(last.mark))?;
    assert!(idle.rows.is_empty() && !idle.replace);
    // A rewritten record is read again from the start.
    fs::write(&path, user("ext", "新文件"))?;
    let mark = Mark {
        offset: 1 << 20,
        ..Default::default()
    };
    assert!(read(&path, "codex", Some(mark))?.replace);
    Ok(())
}
#[test]
fn old_codex_records_fall_back_to_messages() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("old.jsonl");
    let line = |role: &str, body: &str| {
        format!(
            "{}\n",
            json!({"type":"response_item","payload":{"type":"message","role":role,"content":[{"text":body}]}})
        )
    };
    fs::write(
        &path,
        line("user", "# AGENTS.md instructions for x")
            + &line("user", "问")
            + &line("assistant", "答"),
    )?;
    assert_eq!(
        show(&read(&path, "codex", None)?.rows),
        ["user:问", "assistant:答"]
    );
    Ok(())
}
#[test]
fn pi_record_keeps_order_thinking_and_failed_tools() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pi.jsonl");
    let line = |m: V| format!("{}\n", json!({"type":"message","message":m}));
    fs::write(
        &path,
        line(json!({"role":"user","content":[{"type":"text","text":"问"}]}))
            + &line(
                json!({"role":"assistant","content":[{"type":"thinking","thinking":"想"},{"type":"text","text":"先看"},{"type":"toolCall","id":"t","name":"bash","arguments":{"command":"ls"}}]}),
            )
            + &line(
                json!({"role":"toolResult","toolCallId":"t","isError":true,"content":[{"type":"text","text":"无"}]}),
            ),
    )?;
    let news = read(&path, "pi", None)?;
    assert_eq!(
        show(&news.rows),
        [
            "user:问",
            "thinking:想",
            "assistant:先看",
            "tool:ls",
            "result:无"
        ]
    );
    assert_eq!(news.rows[3]["status"], "failed");
    Ok(())
}
#[test]
fn equal_length_replacement_invalidates_cursor() -> Result<()> {
    let root = tempfile::tempdir()?;
    for agent in ["codex", "pi"] {
        let path = root.path().join(format!("{agent}.jsonl"));
        let line = |body: &str| {
            let record = if agent == "pi" {
                json!({"type":"message","message":{"role":"user","content":body}})
            } else {
                json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":body}]}})
            };
            format!("{record}\n")
        };
        let pad = line(&"x".repeat(5000));
        let record = |body| format!("{pad}{}{pad}", line(body));
        fs::write(&path, record("one"))?;
        let old = read(&path, agent, None)?;
        fs::write(&path, record("two"))?;
        let changed = read(&path, agent, Some(old.mark))?;
        assert!(changed.replace, "{agent}");
        assert_eq!(changed.rows[1]["text"], "two");
        fs::write(&path, record("two") + &line("three"))?;
        let next = read(&path, agent, Some(changed.mark))?;
        assert!(!next.replace);
        assert_eq!(next.rows.len(), 1);
        assert_eq!(next.rows[0]["text"], "three");
    }
    Ok(())
}
#[test]
fn partial_line_waits_and_corrupt_line_rejects_the_batch() -> Result<()> {
    let root = tempfile::tempdir()?;
    for agent in ["codex", "pi"] {
        let path = root.path().join(format!("{agent}.jsonl"));
        let record = if agent == "pi" {
            json!({"type":"message","message":{"role":"user","content":"ok"}})
        } else {
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":"ok"}]}})
        };
        let prefix = format!("{record}\n");
        fs::write(&path, format!("{prefix}{{"))?;
        let first = read(&path, agent, None)?;
        assert_eq!(first.mark.offset, prefix.len() as u64);
        fs::write(&path, format!("{prefix}{{broken\n{record}\n"))?;
        assert!(read(&path, agent, Some(first.mark)).is_err(), "{agent}");
    }
    Ok(())
}
#[test]
fn cursor_index_tracks_store_and_wal_not_just_metadata() -> Result<()> {
    use std::time::Duration;
    let root = tempfile::tempdir()?;
    let base = root.path().join(".cursor");
    let acp = base.join("acp-sessions/active");
    for dir in [
        &acp,
        &base.join("chats/terminal"),
        &base.join("acp-sessions/empty"),
    ] {
        fs::create_dir_all(dir)?;
        fs::write(dir.join("meta.json"),json!({"cwd":root.path(),"title":"same","updatedAtMs":1,"hasConversation":!dir.ends_with("empty")}).to_string())?;
        fs::write(dir.join("store.db"), [])?;
    }
    let mut seen = HashMap::new();
    let mut scan = || {
        discover(root.path(), &mut seen, None)
            .into_iter()
            .filter(|r| r["agent"] == "cursor")
            .collect::<Vec<_>>()
    };
    let first = scan();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["native"], "active");
    assert!(scan().is_empty());
    for (file, t) in [("store.db", 2_000_000_000), ("store.db-wal", 2_000_000_001)] {
        let f = fs::File::create(acp.join(file))?;
        f.set_modified(UNIX_EPOCH + Duration::from_secs(t))?;
        drop(f);
        let changed = scan();
        assert_eq!(changed.len(), 1, "{file}");
        assert_eq!(changed[0]["updatedAt"], t * 1000);
        assert!(scan().is_empty());
    }
    Ok(())
}
#[test]
fn foreign_turn_does_not_consume_a_later_same_text_submission() {
    let mut mark = Mark::default();
    mark.sent("first", None);
    mark.sent("next", None);
    mark.user(None, None);
    assert!(!mark.own);
    mark.user(None, None);
    assert!(!mark.own);
    mark.sent("last", None);
    mark.user(None, None);
    assert!(!mark.own);
}
#[tokio::test]
async fn codex_interleaved_turns_keep_openers_and_completed_items() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rollout.jsonl");
    let mut out = fs::File::create(&path)?;
    writeln!(
        out,
        "{}",
        json!({"type":"session_meta","payload":{"history_mode":"paginated","id":"s"}})
    )?;
    let mut mark = None;
    let db = crate::storage::Store::open(dir.path())?;
    for payload in [
        json!({"type":"task_started","turn_id":"a","started_at":100}),
        json!({"type":"item_completed","turn_id":"a","item":{"type":"UserMessage","id":"u","text":"first"}}),
        json!({"type":"item_completed","turn_id":"a","item":{"type":"AgentMessage","id":"m","text":"answer"}}),
        json!({"type":"item_started","turn_id":"a","item":{"type":"CommandExecution","id":"c","command":["check"]}}),
        json!({"type":"task_started","turn_id":"b","started_at":102}),
        json!({"type":"item_completed","turn_id":"b","item":{"type":"UserMessage","id":"u","text":"second"}}),
        json!({"type":"item_started","turn_id":"a","item":{"type":"AgentMessage","id":"m","text":"stale"}}),
        json!({"type":"task_complete","turn_id":"a","completed_at":105}),
        json!({"type":"item_started","turn_id":"a","item":{"type":"AgentMessage","id":"m","text":"late"}}),
        json!({"type":"item_completed","turn_id":"a","item":{"type":"CommandExecution","id":"c","command":["check"],"exit_code":1,"aggregated_output":"error"}}),
        json!({"type":"item_completed","item":{"type":"CommandExecution","id":"c","command":["pwd"]}}),
        json!({"type":"task_failed","turn_id":"b","completed_at":109}),
    ] {
        writeln!(out, "{}", json!({"type":"event_msg","payload":payload}))?;
        let news = read(&path, "codex", mark)?;
        let delta = db
            .import("s", news.rows, json!(news.mark), news.replace)
            .await?;
        if matches!(
            payload["type"].as_str(),
            Some("task_complete" | "task_failed")
        ) {
            let delta = delta.expect("settling an older turn must not reset the page");
            assert_eq!(delta.len(), 1);
            assert_eq!(delta[0]["kind"], "turnUpdate");
            assert_eq!(delta[0]["text"], "");
        }
        mark = serde_json::from_value(db.get("native", "s").await?)?;
    }
    let rows = read(&path, "codex", None)?.rows;
    assert_eq!(
        show(&rows),
        [
            "user:first",
            "assistant:answer",
            "tool:check",
            "user:second",
            "result:error",
            "tool:pwd"
        ]
    );
    assert_eq!(rows[2]["status"], "failed");
    assert_eq!(rows[4]["turn"]["id"], "a");
    assert_eq!(rows[5]["turn"]["id"], "b");
    for (i, status, ms) in [
        (0, "completed", 5000),
        (2, "completed", 5000),
        (4, "completed", 5000),
        (3, "failed", 7000),
    ] {
        assert_eq!(rows[i]["turn"]["status"], status);
        assert_eq!(rows[i]["turn"]["durationMs"], ms);
    }
    drop(db);
    let db = crate::storage::Store::open(dir.path())?;
    assert_eq!(db.page("s", i64::MAX).await?.0, rows);
    Ok(())
}
#[test]
fn pi_receipt_is_scoped_to_the_submitted_branch() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pi.jsonl");
    let mut out = fs::File::create(&path)?;
    writeln!(out, "{}", json!({"type":"session","version":3}))?;
    writeln!(
        out,
        "{}",
        json!({"type":"message","id":"a","parentId":null,"message":{"role":"user","content":"old"}})
    )?;
    let mut mark = read(&path, "pi", None)?.mark;
    mark.sent("submission", None);
    writeln!(
        out,
        "{}",
        json!({"type":"message","id":"external","parentId":null,
        "message":{"role":"user","timestamp":6,"content":"outside"}})
    )?;
    let changed = read(&path, "pi", Some(mark))?;
    assert_eq!(changed.mark.pi_leaf.as_deref(), Some("external"));
    let mut mark: Mark = serde_json::from_value(json!(changed.mark))?;
    mark.confirm("submission", "pi:7".into());
    writeln!(
        out,
        "{}",
        json!({"type":"message","id":"other","parentId":null,
        "message":{"role":"user","timestamp":7,"content":"same"}})
    )?;
    let news = read(&path, "pi", Some(mark))?;
    assert!(news.replace && news.mark.unmatched);
    assert_eq!(show(&news.rows), ["user:same"]);
    writeln!(
        out,
        "{}",
        json!({"type":"message","id":"mine","parentId":"a",
        "message":{"role":"user","timestamp":7,"content":"same"}})
    )?;
    let next = read(&path, "pi", Some(news.mark))?;
    assert!(next.replace && !next.mark.unmatched);
    assert_eq!(show(&next.rows), ["user:old"]);
    Ok(())
}
#[test]
fn pi_discarded_branch_does_not_conflict_with_confirmed_entry() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pi.jsonl");
    let mut out = fs::File::create(&path)?;
    writeln!(out, "{}", json!({"type":"session","version":3}))?;
    for id in ["discarded", "confirmed"] {
        writeln!(
            out,
            "{}",
            json!({"type":"message","id":id,"parentId":null,
            "message":{"role":"user","timestamp":7,"content":"same"}})
        )?;
    }
    let mut mark = Mark::default();
    mark.sent("submission", None);
    mark.confirm("submission", "pi:7".into());
    let news = read(&path, "pi", Some(mark))?;
    assert!(news.rows.is_empty());
    assert_eq!(news.mark.pi_leaf.as_deref(), Some("confirmed"));
    assert!(!news.mark.unmatched);
    Ok(())
}
#[test]
fn pi_same_stamp_preserves_confirmed_parent_across_rebuild() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pi.jsonl");
    let mut out = fs::File::create(&path)?;
    writeln!(out, "{}", json!({"type":"session","version":3}))?;
    writeln!(
        out,
        "{}",
        json!({"type":"message","id":"root","parentId":null,
        "message":{"role":"assistant","content":"start","stopReason":"stop"}})
    )?;
    let mut mark = read(&path, "pi", None)?.mark;
    mark.sent("submission", None);
    mark.confirm("submission", "pi:7".into());
    for (id, parent) in [("mine", "root"), ("external", "mine")] {
        writeln!(
            out,
            "{}",
            json!({"type":"message","id":id,"parentId":parent,
            "message":{"role":"user","timestamp":7,"content":"same"}})
        )?;
    }
    writeln!(
        out,
        "{}",
        json!({"type":"message","id":"end","parentId":"external",
        "message":{"role":"assistant","content":"done","stopReason":"stop"}})
    )?;
    let delta = read(&path, "pi", Some(mark))?;
    assert_eq!(show(&delta.rows), ["user:same", "assistant:done"]);
    assert_eq!(delta.rows[0]["id"], "native:pi:external");
    assert!(!delta.mark.unmatched);
    let mut cached: Mark = serde_json::from_value(json!(delta.mark))?;
    cached.version = 0;
    let rebuilt = read(&path, "pi", Some(cached))?;
    assert!(rebuilt.replace);
    assert_eq!(rebuilt.rows[1..], delta.rows);
    Ok(())
}

#[test]
fn pi_ambiguous_user_stamp_does_not_consume_a_receipt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pi.jsonl");
    let mut out = fs::File::create(&path)?;
    for (id, parent) in [("a", None), ("b", Some("a"))] {
        writeln!(
            out,
            "{}",
            json!({"type":"message","id":id,"parentId":parent,
            "message":{"role":"user","timestamp":7,"content":"same"}})
        )?;
    }
    let mut mark = Mark::default();
    mark.sent("mine", None);
    mark.confirm("mine", "pi:7".into());
    let news = read(&path, "pi", Some(mark))?;
    assert_eq!(show(&news.rows), ["user:same", "user:same"]);
    assert!(news.mark.unmatched);
    assert_eq!(news.mark.sent.len(), 1);
    Ok(())
}
#[test]
fn identical_external_input_is_not_a_receipt() {
    let mut mark = Mark::default();
    mark.sent("mine", None);
    mark.user(None, None);
    assert!(!mark.own);
}
#[test]
fn confirmed_input_does_not_mask_missing_codex_snapshots() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rollout.jsonl");
    let mut file = fs::File::create(&path)?;
    writeln!(
        file,
        "{}",
        json!({"type":"session_meta","payload":{"id":"s","history_mode":"paginated"}})
    )?;
    writeln!(
        file,
        "{}",
        json!({"type":"turn_context","payload":{"turn_id":"t"}})
    )?;
    write!(
        file,
        "{}",
        item(json!({"type":"UserMessage","id":"q","clientUserMessageId":"mine","text":"ask"}))
    )?;
    let mut mark = Mark::default();
    mark.sent("mine", Some("t"));
    let first = read(&path, "codex", Some(mark))?;
    assert!(first.rows.is_empty());
    write!(
        file,
        "{}",
        item(json!({"type":"AgentMessage","id":"a","text":"answer"}))
    )?;
    let next = read(&path, "codex", serde_json::from_value(json!(first.mark))?)?;
    assert_eq!(show(&next.rows), ["assistant:answer"]);
    assert_eq!(next.rows[0]["id"], "mine:assistant:a");
    assert_eq!(next.rows[0]["turn"]["itemId"], "a");
    assert!(read(&path, "codex", Some(next.mark))?.rows.is_empty());
    Ok(())
}
#[test]
fn late_helper_result_keeps_parent_after_reopen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rollout.jsonl");
    let mut out = fs::File::create(&path)?;
    for frame in [
        json!({"type":"item_completed","turn_id":"a","item":{"type":"CollabAgentToolCall","id":"spawn","receiverThreadIds":["child"],"prompt":"review"}}),
        json!({"type":"task_complete","turn_id":"a"}),
        json!({"type":"task_started","turn_id":"b"}),
    ] {
        writeln!(out, "{}", json!({"type":"event_msg","payload":frame}))?;
    }
    let first = read(&path, "codex", None)?;
    let notify = r#"<subagent_notification>{"agent_id":"child","status":{"completed":"ok"}}</subagent_notification>"#;
    write!(out, "{}", item(json!({"type":"UserMessage","text":notify})))?;
    let next = read(&path, "codex", serde_json::from_value(json!(first.mark))?)?;
    assert_eq!(next.rows[0]["id"], first.rows[0]["id"]);
    assert_eq!(show(&next.rows), ["tool:review", "result:ok"]);
    assert!(next.rows.iter().all(|r| r["turn"]["id"] == "a"));
    assert_eq!(next.rows, read(&path, "codex", None)?.rows);
    let start = json!({"type":"CollabAgentToolCall","tool":"sendInput","id":"send","receiverThreadIds":["child"],"prompt":"review again","status":"inProgress"});
    writeln!(
        out,
        "{}",
        json!({"type":"event_msg","payload":{"turn_id":"b","type":"item_started","item":start}})
    )?;
    let pending = read(&path, "codex", serde_json::from_value(json!(next.mark))?)?;
    assert_eq!(pending.rows[0]["status"], "running");
    let sent = json!({"type":"CollabAgentToolCall","tool":"sendInput","id":"send","status":"completed","agentsStates":{"child":{"status":"completed","message":"obsolete"}}});
    let failed = json!({"type":"CollabAgentToolCall","tool":"sendInput","id":"retry","receiverThreadIds":["child"],"status":"failed","error":{"message":"rejected"}});
    write!(out, "{}{}", item(sent), item(failed))?;
    let end = read(&path, "codex", serde_json::from_value(json!(pending.mark))?)?;
    assert_eq!(end.rows[0]["id"], pending.rows[0]["id"]);
    assert_eq!(end.rows[0]["blocks"][0]["input"], "review again");
    assert_eq!(
        show(&end.rows),
        [
            "tool:review",
            "result:Sent input",
            "tool:review",
            "result:rejected"
        ]
    );
    for (pair, (call, status)) in end
        .rows
        .as_chunks::<2>()
        .0
        .iter()
        .zip([("send", "completed"), ("retry", "failed")])
    {
        assert_eq!(pair[0]["status"], status);
        assert!(
            pair.iter()
                .all(|r| r["callId"] == call && r["turn"]["id"] == "b")
        );
    }
    assert_eq!(
        [next.rows, end.rows].concat(),
        read(&path, "codex", None)?.rows
    );
    Ok(())
}
#[tokio::test]
async fn cursor_named_history_matches_acp_replay() -> Result<()> {
    use crate::providers::orca_acp_replay::Replay;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("store.db");
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch("CREATE TABLE blobs(data BLOB)")?;
    let mut replay = Replay::default();
    replay.begin(1, "s");
    let mut mark = None;
    let cache = tempfile::tempdir()?;
    let importing = crate::storage::Store::open(cache.path())?;
    let image = json!({"type":"image","mimeType":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="});
    for prompt in ["one", "two", "image-only", "wrapped"] {
        for (role, update, message) in [
            ("user", "user_message_chunk", "q"),
            ("assistant", "agent_message_chunk", "a"),
        ] {
            let mut blocks = if role == "user" && prompt == "image-only" {
                vec![image.clone(), image.clone()]
            } else if role == "user" && prompt == "wrapped" {
                vec![
                    json!({"type":"text","text":"<summary><user_query>old</user_query></summary><transcript_location>internal</transcript_location><user_"}),
                    json!({"type":"text","text":"query>same</user_query>"}),
                    image.clone(),
                    image.clone(),
                ]
            } else if role == "user" {
                vec![
                    json!({"type":"text","text":"internal context","_meta":{"displayText":"sa"}}),
                    json!({"type":"text","text":"me"}),
                    image.clone(),
                    image.clone(),
                ]
            } else {
                vec![
                    json!({"type":"text","text":"first"}),
                    json!({"type":"reasoning","text":"why"}),
                    json!({"type":"text","text":" "}),
                    json!({"type":"reasoning","text":"?"}),
                    json!({"type":"resource","resource":{"uri":"file:///example","text":"inline "}}),
                    json!({"type":"text","text":"last"}),
                    image.clone(),
                    json!({"type":"resource_link","name":"doc","uri":"https://example.org"}),
                ]
            };
            if prompt == "two" && role == "user" {
                blocks[2]["text"] = json!("private image metadata");
                blocks[1] =
                    json!({"type":"resource","resource":{"uri":"file:///private","text":"me"}});
                blocks.rotate_right(2);
            }
            let split = role == "assistant" && prompt == "wrapped";
            let boundary = blocks.len();
            if split {
                blocks.extend_from_within(boundary - 2..);
            }
            for (i, part) in blocks
                .chunks(if split || role == "user" { 1 } else { boundary })
                .enumerate()
            {
                let content = if split && i == 0 {
                    part[0]["text"].clone()
                } else {
                    json!(part)
                };
                let blob =
                    json!({"role":role,"promptId":prompt,"messageId":message,"content":content});
                db.execute("INSERT INTO blobs VALUES(?)", [blob.to_string()])?;
                let news = read(&path, "cursor", mark)?;
                importing
                    .import("s", news.rows, json!(news.mark), news.replace)
                    .await?;
                mark = serde_json::from_value(json!(news.mark))?;
            }
            for mut block in blocks {
                let channel = if block["type"] == "reasoning" {
                    block["type"] = json!("text");
                    "agent_thought_chunk"
                } else {
                    update
                };
                assert!(replay.route(&json!({"method":"session/update","params":{"sessionId":"s",
                    "_meta":{"promptId":prompt},"update":{"sessionUpdate":channel,"messageId":message,"content":block}}})));
            }
        }
    }
    drop(importing);
    let reopened = crate::storage::Store::open(cache.path())?;
    let incremental = reopened.page("s", i64::MAX).await?.0;
    assert_eq!(incremental.len(), 30);
    assert_eq!(incremental[0]["text"], "same");
    assert_eq!(incremental[7]["text"], "same");
    assert_eq!(incremental[21]["text"], "same");
    assert_eq!(incremental[24]["text"], "first inline last");
    assert_eq!(incremental[25]["text"], "why?");
    assert_eq!(incremental, read(&path, "cursor", None)?.rows);
    let rows = incremental
        .iter()
        .cloned()
        .map(serde_json::from_value::<tedr_protocol::timeline::Entry>)
        .collect::<serde_json::Result<Vec<_>>>()?;
    assert_eq!(rows.len(), 30);
    assert_ne!(rows[26].id, rows[28].id);
    assert_ne!(rows[27].id, rows[29].id);
    for (i, turn) in rows.as_chunks::<7>().0.iter().enumerate() {
        assert_eq!(turn[0].text, if i == 2 { "" } else { "same" });
        assert!(turn[1].image.is_some() && !turn[1].output_image());
        assert_ne!(turn[1].id, turn[2].id);
        assert_eq!(turn[3].text, "first inline last");
        assert_eq!(turn[4].text, "why?");
        assert!(turn[5].output_image());
        assert_eq!(turn[6].kind, "resource");
    }
    let mut expected = replay.project().expect("identified replay");
    assert_eq!(expected.len(), rows.len());
    assert_eq!(expected[21].text, "same");
    assert_eq!(rows, expected);
    let mut plan = tedr_protocol::timeline::Entry {
        id: "step".into(),
        kind: "plan".into(),
        text: "steps".into(),
        ..Default::default()
    };
    plan.turn.id = "one".into();
    expected.insert(1, plan);
    for row in &mut expected {
        row.turn.status = Some(tedr_protocol::timeline::TurnStatus::Completed);
    }
    let mut draft = incremental.clone();
    draft[3]["text"] = json!("outdated draft");
    draft[4]["text"] = json!("partial thought");
    for (first, snapshot) in [
        (true, &incremental),
        (false, &incremental),
        (true, &draft),
        (false, &draft),
    ] {
        let root = tempfile::tempdir()?;
        let store = crate::storage::Store::open(root.path())?;
        if first {
            store
                .import("s", snapshot.clone(), json!(mark), true)
                .await?;
            assert_eq!(store.page("s", i64::MAX).await?.0, *snapshot);
        }
        store.catch_up("s", expected.clone()).await?;
        store
            .import("s", snapshot.clone(), json!(mark), true)
            .await?;
        drop(store);
        let reopened = crate::storage::Store::open(root.path())?;
        let saved = reopened
            .page("s", i64::MAX)
            .await?
            .0
            .into_iter()
            .map(serde_json::from_value::<tedr_protocol::timeline::Entry>)
            .collect::<serde_json::Result<Vec<_>>>()?;
        assert_eq!(saved, expected);
    }
    Ok(())
}
#[test]
fn cursor_rechecks_prefix_when_tail_is_unchanged() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("store.db");
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch("CREATE TABLE blobs(data BLOB)")?;
    for (role, body) in [("user", "old"), ("assistant", "tail")] {
        db.execute(
            "INSERT INTO blobs VALUES(?)",
            [json!({"role":role,"content":body}).to_string()],
        )?;
    }
    let first = read(&path, "cursor", None)?;
    db.execute(
        "UPDATE blobs SET data=? WHERE rowid=1",
        [json!({"role":"user","content":"new"}).to_string()],
    )?;
    let next = read(&path, "cursor", Some(first.mark))?;
    assert!(next.replace);
    assert_eq!(show(&next.rows), ["user:new", "assistant:tail"]);
    assert_eq!(next.rows, read(&path, "cursor", None)?.rows);
    assert!(read(&path, "cursor", Some(next.mark))?.rows.is_empty());
    Ok(())
}
#[test]
fn cursor_image_upgrade_reuses_identity_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("store.db");
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch("CREATE TABLE blobs(data BLOB)")?;
    let input = json!({"role":"user","content":[{"type":"text","text":"<image_files>sample.png</image_files>\n<timestamp>123</timestamp>\n<user_query>描述图片</user_query>"}]});
    db.execute("INSERT INTO blobs VALUES(?)", [input.to_string()])?;
    let initial = read(&path, "cursor", None)?;
    let mut mark = initial.mark;
    mark.version = 17;
    let rebuilt = read(&path, "cursor", Some(mark))?;
    assert!(rebuilt.replace);
    assert_eq!(show(&rebuilt.rows), ["user:描述图片"]);
    assert_eq!(rebuilt.rows[0]["id"], initial.rows[0]["id"]);
    let next = read(&path, "cursor", Some(rebuilt.mark))?;
    assert!(!next.replace && next.rows.is_empty());
    Ok(())
}

#[test]
fn cursor_request_receipt_keeps_identical_external_turns() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("store.db");
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch("CREATE TABLE blobs(data BLOB)")?;
    let append = |request: &str| -> Result<()> {
        for v in [
            json!({"role":"user","content":[{"type":"text","text":"<user_query>same</user_query>"}],"providerOptions":{"cursor":{"requestId":request}}}),
            json!({"role":"assistant","content":[{"type":"text","text":"ok"}]}),
        ] {
            db.execute("INSERT INTO blobs VALUES(?)", [v.to_string()])?;
        }
        Ok(())
    };
    append("first")?;
    let mut mark = read(&path, "cursor", None)?.mark;
    mark.sent("local", None);
    mark.confirm("local", "mine".into());
    append("mine")?;
    append("other")?;
    let news = read(&path, "cursor", Some(mark))?;
    assert_eq!(show(&news.rows), ["user:same", "assistant:ok"]);
    assert_eq!(news.rows[0]["id"], "cursor:5");
    assert!(news.mark.sent.is_empty());
    Ok(())
}

#[test]
fn cursor_replacement_cannot_reuse_rowid_as_receipt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("store.db");
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch("CREATE TABLE blobs(data BLOB)")?;
    let user = |prompt| {
        json!({"role":"user","content":"same","promptId":prompt,"messageId":"q"}).to_string()
    };
    db.execute("INSERT INTO blobs VALUES(?)", [user("mine")])?;
    let mut mark = Mark::default();
    mark.sent("r", None);
    mark.confirm("r", "mine".into());
    let first = read(&path, "cursor", Some(mark))?;
    assert!(first.rows.is_empty());
    let photo = json!({"role":"user","promptId":"mine","messageId":"q","content":[{"type":"image","mimeType":"image/png","data":"AA=="}]});
    db.execute("INSERT INTO blobs VALUES(?)", [photo.to_string()])?;
    let next = read(&path, "cursor", Some(first.mark))?;
    assert!(next.rows.is_empty());
    db.execute("INSERT INTO blobs VALUES(?)", [user("second")])?;
    db.execute("INSERT INTO blobs VALUES(?)", [photo.to_string()])?;
    db.execute(
        "INSERT INTO blobs VALUES(?)",
        [json!({"role":"assistant","content":"reply"}).to_string()],
    )?;
    let late = read(&path, "cursor", Some(next.mark))?;
    assert_eq!(show(&late.rows), ["user:same", "assistant:reply"]);
    assert!(late.rows.iter().all(|row| row["turn"]["id"] == "second"));
    db.execute("DELETE FROM blobs WHERE rowid>1", [])?;
    db.execute("UPDATE blobs SET data=?", [user("external")])?;
    let replaced = read(&path, "cursor", Some(late.mark))?;
    assert!(replaced.replace);
    assert_eq!(show(&replaced.rows), ["user:same"]);
    Ok(())
}
#[tokio::test]
async fn cursor_late_result_uses_prompt_without_switching_active_turn() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("store.db");
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch("CREATE TABLE blobs(data BLOB)")?;
    let add = |v: V| db.execute("INSERT INTO blobs VALUES(?)", [v.to_string().into_bytes()]);
    for prompt in ["a", "b"] {
        add(json!({"role":"user","promptId":prompt,"content":"same"}))?;
        add(
            json!({"role":"assistant","content":[{"type":"tool-call","toolName":"Shell","toolCallId":"t"}]}),
        )?;
    }
    let first = read(&path, "cursor", None)?;
    add(
        json!({"role":"tool","_meta":{"promptId":"a"},"content":[{"type":"tool-result","toolCallId":"t","isError":true,"result":"failed"}]}),
    )?;
    add(json!({"role":"assistant","content":"done"}))?;
    let full = read(&path, "cursor", None)?;
    assert_eq!(full.rows[1]["status"], "failed");
    assert_eq!(full.rows[3]["status"], "completed");
    assert_eq!(
        full.rows
            .iter()
            .map(|r| text(&r["turn"]["id"]))
            .collect::<Vec<_>>(),
        ["a", "a", "b", "b", "a", "b"]
    );
    let root = tempfile::tempdir()?;
    let store = crate::storage::Store::open(root.path())?;
    store
        .import("s", first.rows, json!(first.mark), first.replace)
        .await?;
    let delta = read(
        &path,
        "cursor",
        serde_json::from_value(store.get("native", "s").await?)?,
    )?;
    assert_eq!(delta.rows[0]["id"], full.rows[1]["id"]);
    assert_eq!(delta.rows[0]["updateOnly"], true);
    assert_eq!(delta.rows[1..], full.rows[4..]);
    let batch = store
        .import("s", delta.rows, json!(delta.mark), delta.replace)
        .await?
        .unwrap();
    let patch: tedr_protocol::timeline::Entry = serde_json::from_value(batch[0].clone())?;
    assert!(patch.is_patch());
    assert_eq!(patch.status.as_deref(), Some("failed"));
    assert_eq!(patch.turn.id, "a");
    drop(store);
    let reopened = crate::storage::Store::open(root.path())?;
    assert_eq!(reopened.page("s", i64::MAX).await?.0, full.rows);
    Ok(())
}

#[test]
fn cursor_record_reads_only_new_rows() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("store.db");
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch("CREATE TABLE blobs(id TEXT PRIMARY KEY,data BLOB)")?;
    let add = |v: V| {
        db.execute(
            "INSERT INTO blobs VALUES(?,?)",
            rusqlite::params![v.to_string(), v.to_string().into_bytes()],
        )
    };
    add(json!({"role":"user","content":[{"type":"text","text":"<user_info>x</user_info>"}]}))?;
    add(
        json!({"role":"user","content":"<transcript_location>internal transcript path</transcript_location>"}),
    )?;
    add(
        json!({"role":"user","content":"<summary><user_query>old</user_query></summary>\n<transcript_location>internal</transcript_location>"}),
    )?;
    add(
        json!({"role":"user","content":[{"type":"text","text":"<user_query>\n问\n</user_query>"}]}),
    )?;
    add(
        json!({"role":"assistant","content":[{"type":"tool-call","toolCallId":"t","toolName":"Shell","args":{"command":"ls"}}]}),
    )?;
    add(
        json!({"role":"tool","content":[{"type":"tool-result","toolCallId":"t","result":"a.txt"}]}),
    )?;
    let news = read(&path, "cursor", None)?;
    assert_eq!(show(&news.rows), ["user:问", "tool:ls", "result:a.txt"]);
    let mut mark = news.mark;
    mark.sent("r", None);
    mark.confirm("r", "receipt".into());
    add(
        json!({"role":"user","promptId":"other","content":"<user_query>继续\nC:/a.png</user_query>"}),
    )?;
    let foreign = read(&path, "cursor", Some(mark))?;
    assert_eq!(show(&foreign.rows), ["user:继续\nC:/a.png"]);
    let mark = foreign.mark;
    add(
        json!({"role":"user","promptId":"receipt","content":"<user_query>继续\nC:/a.png</user_query>"}),
    )?;
    add(json!({"role":"assistant","content":[{"type":"text","text":"自己的"}]}))?;
    let local = read(&path, "cursor", Some(mark))?;
    assert!(local.rows.is_empty());
    add(json!({"role":"assistant","promptId":"other","content":"迟到的外部回复"}))?;
    add(json!({"role":"user","promptId":"next","content":"下一轮"}))?;
    add(json!({"role":"assistant","promptId":"receipt","content":"已保存的本地回复"}))?;
    add(json!({"role":"assistant","content":"下一轮回复"}))?;
    let late = read(&path, "cursor", Some(local.mark))?;
    assert_eq!(
        show(&late.rows),
        [
            "assistant:迟到的外部回复",
            "user:下一轮",
            "assistant:下一轮回复"
        ]
    );
    Ok(())
}
