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
    let user = |body: &str| format!("{}\n", json!({"type":"event_msg",
        "payload":{"type":"user_message","message":body}}));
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
    let dir=tempfile::tempdir()?;
    let path=dir.path().join("rollout.jsonl");
    fs::write(&path,item(json!({"type":"CommandExecution","id":"c","command":["git","status","--short"],"exit_code":3,"status":"failed"})))?;
    let rows=read(&path,"codex",None)?.rows;
    let entry:tedr_protocol::timeline::Entry=serde_json::from_value(rows[0].clone())?;
    assert_eq!(entry.detail_text(),"git status --short");
    assert!(matches!(entry.blocks[0],tedr_protocol::timeline::ContentBlock::ToolCall{exit_code:Some(3),..}));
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
    let user = |id: &str, body: &str| item(json!({"type":"UserMessage","id":"u","client_id":id,"content":[{"text":body}]}));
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
    write!(f, "{}{}{}{{\"half", answer("迟到的一条"), user("other", "同样的话"), answer("外部回答"))?;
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
        line("user", "# AGENTS.md instructions for x") + &line("user", "问") + &line("assistant", "答"),
    )?;
    assert_eq!(show(&read(&path, "codex", None)?.rows), ["user:问", "assistant:答"]);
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
            + &line(json!({"role":"assistant","content":[{"type":"thinking","thinking":"想"},{"type":"text","text":"先看"},{"type":"toolCall","id":"t","name":"bash","arguments":{"command":"ls"}}]}))
            + &line(json!({"role":"toolResult","toolCallId":"t","isError":true,"content":[{"type":"text","text":"无"}]})),
    )?;
    let news = read(&path, "pi", None)?;
    assert_eq!(
        show(&news.rows),
        ["user:问", "thinking:想", "assistant:先看", "tool:ls", "result:无"]
    );
    assert_eq!(news.rows[3]["status"], "failed");
    Ok(())
}
#[test]
fn equal_length_replacement_invalidates_cursor() -> Result<()> {
    let root=tempfile::tempdir()?;
    for agent in ["codex","pi"] {
        let path=root.path().join(format!("{agent}.jsonl"));
        let line=|body:&str|{
            let record=if agent=="pi" {json!({"type":"message","message":{"role":"user","content":body}})} else {json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":body}]}})};
            format!("{record}\n")
        };
        let pad=line(&"x".repeat(5000));
        let record=|body|format!("{pad}{}{pad}",line(body));
        fs::write(&path,record("one"))?;
        let old=read(&path,agent,None)?;
        fs::write(&path,record("two"))?;
        let changed=read(&path,agent,Some(old.mark))?;
        assert!(changed.replace,"{agent}");
        assert_eq!(changed.rows[1]["text"],"two");
        fs::write(&path,record("two")+&line("three"))?;
        let next=read(&path,agent,Some(changed.mark))?;
        assert!(!next.replace);
        assert_eq!(next.rows.len(),1);
        assert_eq!(next.rows[0]["text"],"three");
    }
    Ok(())
}
#[test]
fn partial_line_waits_and_corrupt_line_rejects_the_batch()->Result<()> {
    let root=tempfile::tempdir()?;
    for agent in ["codex","pi"] {
        let path=root.path().join(format!("{agent}.jsonl"));
        let record=if agent=="pi" {json!({"type":"message","message":{"role":"user","content":"ok"}})} else {json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":"ok"}]}})};
        let prefix=format!("{record}\n");
        fs::write(&path,format!("{prefix}{{"))?;
        let first=read(&path,agent,None)?;
        assert_eq!(first.mark.offset,prefix.len() as u64);
        fs::write(&path,format!("{prefix}{{broken\n{record}\n"))?;
        assert!(read(&path,agent,Some(first.mark)).is_err(),"{agent}");
    }
    Ok(())
}
#[test]
fn cursor_index_tracks_store_and_wal_not_just_metadata() -> Result<()> {
    use std::time::Duration;
    let root=tempfile::tempdir()?;
    let base=root.path().join(".cursor");
    let acp=base.join("acp-sessions/active");
    for dir in [&acp,&base.join("chats/terminal"),&base.join("acp-sessions/empty")] {
        fs::create_dir_all(dir)?;
        fs::write(dir.join("meta.json"),json!({"cwd":root.path(),"title":"same","updatedAtMs":1,"hasConversation":!dir.ends_with("empty")}).to_string())?;
        fs::write(dir.join("store.db"),[])?;
    }
    let mut seen=HashMap::new();
    let mut scan=||discover(root.path(),&mut seen).into_iter().filter(|r|r["agent"]=="cursor").collect::<Vec<_>>();
    let first=scan();
    assert_eq!(first.len(),1);
    assert_eq!(first[0]["native"],"active");
    assert!(scan().is_empty());
    for (file,t) in [("store.db",2_000_000_000),("store.db-wal",2_000_000_001)] {
        let f=fs::File::create(acp.join(file))?;
        f.set_modified(UNIX_EPOCH+Duration::from_secs(t))?;
        drop(f);
        let changed=scan();
        assert_eq!(changed.len(),1,"{file}");
        assert_eq!(changed[0]["updatedAt"],t*1000);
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
#[test]
fn pi_ambiguous_user_stamp_does_not_consume_a_receipt() -> Result<()> {
    let dir=tempfile::tempdir()?;
    let path=dir.path().join("pi.jsonl");
    let mut out=fs::File::create(&path)?;
    for (id,parent) in [("a",None),("b",Some("a"))] {
        writeln!(out,"{}",json!({"type":"message","id":id,"parentId":parent,
            "message":{"role":"user","timestamp":7,"content":"same"}}))?;
    }
    let mut mark=Mark::default();
    mark.sent("mine",None);
    mark.confirm("mine","pi:7".into());
    let news=read(&path,"pi",Some(mark))?;
    assert_eq!(show(&news.rows),["user:same","user:same"]);
    assert!(news.mark.unmatched);
    assert_eq!(news.mark.sent.len(),1);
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
    writeln!(file,"{}",json!({"type":"session_meta","payload":{"id":"s","history_mode":"paginated"}}))?;
    writeln!(file,"{}",json!({"type":"turn_context","payload":{"turn_id":"t"}}))?;
    write!(file,"{}",item(json!({"type":"UserMessage","id":"q","clientUserMessageId":"mine","text":"ask"})))?;
    let mut mark=Mark::default();
    mark.sent("mine",Some("t"));
    let first = read(&path,"codex",Some(mark))?;
    assert!(first.rows.is_empty());
    write!(file,"{}",item(json!({"type":"AgentMessage","id":"a","text":"answer"})))?;
    let next = read(&path,"codex",serde_json::from_value(json!(first.mark))?)?;
    assert_eq!(show(&next.rows),["assistant:answer"]);
    assert_eq!(next.rows[0]["id"],"mine:assistant:a");
    assert_eq!(next.rows[0]["turn"]["itemId"],"a");
    assert!(read(&path,"codex",Some(next.mark))?.rows.is_empty());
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
    ] { writeln!(out,"{}",json!({"type":"event_msg","payload":frame}))?; }
    let first = read(&path,"codex",None)?;
    let notify = r#"<subagent_notification>{"agent_id":"child","status":{"completed":"ok"}}</subagent_notification>"#;
    write!(out,"{}",item(json!({"type":"UserMessage","text":notify})))?;
    let next = read(&path,"codex",serde_json::from_value(json!(first.mark))?)?;
    assert_eq!(next.rows[0]["id"],first.rows[0]["id"]);
    assert_eq!(show(&next.rows),["tool:review","result:ok"]);
    assert!(next.rows.iter().all(|r|r["turn"]["id"]=="a"));
    assert_eq!(next.rows,read(&path,"codex",None)?.rows);
    Ok(())
}
#[test]
fn cursor_replacement_cannot_reuse_rowid_as_receipt() -> Result<()> {
    let dir=tempfile::tempdir()?;
    let path=dir.path().join("store.db");
    let db=rusqlite::Connection::open(&path)?;
    db.execute_batch("CREATE TABLE blobs(data BLOB)")?;
    let user=|prompt| json!({"role":"user","content":"same","promptId":prompt}).to_string();
    db.execute("INSERT INTO blobs VALUES(?)",[user("mine")])?;
    let mut mark=Mark::default();
    mark.sent("r",None);
    mark.confirm("r","mine".into());
    let first=read(&path,"cursor",Some(mark))?;
    assert!(first.rows.is_empty());
    db.execute("UPDATE blobs SET data=?",[user("external")])?;
    let replaced=read(&path,"cursor",Some(first.mark))?;
    assert!(replaced.replace);
    assert_eq!(show(&replaced.rows),["user:same"]);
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
    add(json!({"role":"user","content":"<transcript_location>internal transcript path</transcript_location>"}))?;
    add(json!({"role":"user","content":"<summary><user_query>old</user_query></summary>\n<transcript_location>internal</transcript_location>"}))?;
    add(json!({"role":"user","content":[{"type":"text","text":"<user_query>\n问\n</user_query>"}]}))?;
    add(json!({"role":"assistant","content":[{"type":"tool-call","toolCallId":"t","toolName":"Shell","args":{"command":"ls"}}]}))?;
    add(json!({"role":"tool","content":[{"type":"tool-result","toolCallId":"t","result":"a.txt"}]}))?;
    let news = read(&path, "cursor", None)?;
    assert_eq!(show(&news.rows), ["user:问", "tool:ls", "result:a.txt"]);
    let mut mark = news.mark;
    mark.sent("r", None);
    mark.confirm("r", "receipt".into());
    add(json!({"role":"user","promptId":"other","content":"<user_query>继续\nC:/a.png</user_query>"}))?;
    let foreign = read(&path,"cursor",Some(mark))?;
    assert_eq!(show(&foreign.rows), ["user:继续\nC:/a.png"]);
    let mark = foreign.mark;
    add(json!({"role":"user","promptId":"receipt","content":"<user_query>继续\nC:/a.png</user_query>"}))?;
    add(json!({"role":"assistant","content":[{"type":"text","text":"自己的"}]}))?;
    assert!(read(&path, "cursor", Some(mark))?.rows.is_empty());
    Ok(())
}
