use super::*;
#[test]
fn orca_claude_result_outcome() {
    for (reason, cancel) in [
        ("aborted_streaming", true),
        ("aborted_tools", true),
        ("other", false),
    ] {
        let frame = json!({"type":"result","subtype":"error_during_execution","is_error":true,"terminal_reason":reason});
        assert!(
            matches!(Blocks::default().decode(&frame,"s","t"),events::Event::Completed{interrupted,error} if interrupted==cancel && error.is_empty()==cancel)
        );
    }
}
#[test]
fn interleaved_tool_arguments() {
    use events::Event;
    let mut b = Blocks::default();
    let mut stream = |event: V| b.decode(&json!({"type":"stream_event","event":event}), "s", "t");
    stream(json!({"type":"message_start","message":{"id":"msg"}}));
    for (i, id) in [(0, "a"), (1, "b")] {
        stream(
            json!({"type":"content_block_start","index":i,"content_block":{"type":"tool_use","id":id,"name":"Read","input":{}}}),
        );
        stream(
            json!({"type":"content_block_delta","index":i,"delta":{"type":"input_json_delta","partial_json":"{\"file_path\":\""}}),
        );
    }
    for (i, id) in [(1, "b"), (0, "a")] {
        stream(
            json!({"type":"content_block_delta","index":i,"delta":{"type":"input_json_delta","partial_json":format!("{id}.rs\"}}")}}),
        );
        let stop = json!({"type":"content_block_stop","index":i});
        assert!(
            matches!(stream(stop.clone()),Event::Tool(rows) if rows[0].id==id && rows[0].text==format!("{id}.rs"))
        );
        assert!(matches!(stream(stop), Event::Ignore));
    }
}
#[test]
fn init_identity_is_required_even_before_prompt() {
    use events::Event;
    let mut b = Blocks::default();
    for id in [json!("other"), V::Null] {
        assert!(matches!(
            b.decode(
                &json!({"type":"system","subtype":"init","session_id":id}),
                "expected",
                ""
            ),
            Event::IdentityMismatch
        ));
    }
    assert!(matches!(
        b.decode(
            &json!({"type":"result","session_id":"other"}),
            "expected",
            "current"
        ),
        Event::Ignore
    ));
    assert!(matches!(
        b.decode(
            &json!({"type":"system","subtype":"init","session_id":"expected"}),
            "expected",
            ""
        ),
        Event::Config(_)
    ));
}
#[test]
fn nested_tools_keep_original_parent() {
    use events::Event;
    let mut b = Blocks::default();
    let mut calls = vec![];
    for parent in ["alpha", "beta"] {
        b.decode(&json!({"type":"system","subtype":"task_started","task_id":parent,"tool_use_id":parent}),"s","first");
        let child = json!({"type":"assistant","parent_tool_use_id":parent,"message":{"content":[{"type":"tool_use","id":"read","name":"Read","input":{"file_path":"foo"}}]}});
        let Event::Tool(rows) = b.decode(&child, "s", "first") else {
            panic!()
        };
        calls.push(rows[0].id.clone());
    }
    assert_ne!(calls[0], calls[1]);
    b.next_turn();
    let reply = json!({"type":"user","parent_tool_use_id":"alpha","message":{"content":[{"type":"tool_result","tool_use_id":"read","content":"done"}]}});
    let Event::Tool(rows) = b.decode(&reply, "s", "next") else {
        panic!()
    };
    assert!(
        rows.iter()
            .all(|r| r.turn.id == "first" && r.call_id.as_ref() == Some(&calls[0]))
    );
    assert!(matches!(
        b.decode(
            &json!({"type":"user","parent_tool_use_id":"alpha","message":{"content":"private"}}),
            "s",
            "next"
        ),
        Event::Ignore
    ));
}

#[test]
fn task_redelegation_rejects_old_patch() {
    use events::Event;
    let mut b = Blocks::default();
    let start = |call: &str| json!({"type":"system","subtype":"task_started","task_type":"local_agent","task_id":"child","tool_use_id":call});
    let end = |call: &str| json!({"type":"system","subtype":"task_updated","task_id":"child","patch":{"tool_use_id":call,"status":"completed"}});
    b.decode(&start("a"), "s", "first");
    assert!(matches!(
        b.decode(&end("other"), "s", "first"),
        Event::Ignore
    ));
    b.decode(&end("a"), "s", "first");
    b.next_turn();
    b.decode(&json!({"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","name":"SendMessage","id":"b","input":{}}]}}),"s","second");
    assert!(
        matches!(b.decode(&start("b"),"s","second"),Event::Tool(rows) if rows[0].turn.id=="second")
    );
    assert!(matches!(b.decode(&end("a"), "s", "second"), Event::Ignore));
    assert!(
        matches!(b.decode(&end("b"),"s","second"),Event::Tool(rows) if rows[0].status.as_deref()==Some("completed"))
    );
    assert!(matches!(
        b.decode(&start("a"), "s", "second"),
        Event::Ignore
    ));
}

#[test]
fn task_ends_in_original_turn_only_once() {
    use events::Event;
    let mut b = Blocks::default();
    let start = json!({"type":"system","subtype":"task_started","task_id":"child","tool_use_id":"agent","status":"running"});
    assert!(matches!(b.decode(&start,"s","a"),Event::Tool(rows) if rows[0].turn.id=="a"));
    b.next_turn();
    let mut end = json!({"type":"system","subtype":"task_notification","task_id":"child","tool_use_id":"wrong","status":"completed","summary":"done"});
    assert!(matches!(b.decode(&end, "s", "b"), Event::Ignore));
    end["tool_use_id"] = json!("agent");
    let Event::Tool(rows) = b.decode(&end, "s", "b") else {
        panic!()
    };
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|r| r.turn.id == "a" && r.call_id.as_deref() == Some("agent"))
    );
    assert_eq!(rows[1].text, "done");
    assert!(matches!(b.decode(&end, "s", "b"), Event::Ignore));
    assert!(matches!(b.decode(&start, "s", "b"), Event::Ignore));
}
#[test]
fn main_context_excludes_subagents_and_cumulative_usage() {
    use events::Event;
    let mut blocks = Blocks::default();
    let mut parse = |frame| blocks.decode(&frame, "s", "t");
    let init = parse(
        json!({"type":"system","subtype":"init","session_id":"s","model":"gw/main","permissionMode":"manual","cwd":"private"}),
    );
    assert!(matches!(init,Event::Config(v) if v==json!({"model":"gw/main","permission":"manual"})));
    parse(
        json!({"type":"assistant","message":{"id":"m","model":"gw/main","usage":{"input_tokens":10,"cache_read_input_tokens":20,"cache_creation_input_tokens":3,"output_tokens":4}}}),
    );
    parse(
        json!({"type":"assistant","parent_tool_use_id":"task","message":{"id":"a","model":"child","usage":{"input_tokens":500}}}),
    );
    let result = parse(
        json!({"type":"result","subtype":"success","usage":{"input_tokens":999},"modelUsage":{"gw/main":{"contextWindow":8000},"child":{"contextWindow":64000}}}),
    );
    let Event::Batch(rows) = result else { panic!() };
    assert!(
        matches!(rows.as_slice(),[Event::Usage(u),Event::Completed{..}] if u.used==37. && u.limit==8000.)
    );
}
#[test]
fn explicit_session_only() -> Result<()> {
    let file = Path::new("claude");
    let (new, id) = command(file, None)?;
    let (resume, same) = command(file, Some(&id))?;
    assert_eq!(id, same);
    for (cmd, flag) in [(new, "--session-id"), (resume, "--resume")] {
        let args = cmd.get_args().collect::<Vec<_>>();
        assert_eq!(args[args.len() - 2], flag);
        assert_eq!(args.last().unwrap().to_str(), Some(id.as_str()));
        assert_eq!(
            args.iter()
                .filter(|a| *a == &"--resume" || *a == &"--session-id")
                .count(),
            1
        );
    }
    assert!(command(file, Some("--continue")).is_err());
    Ok(())
}
#[test]
fn stream_snapshot_and_result() {
    use events::Event;
    let mut blocks = Blocks::default();
    let mut parse = |v| blocks.decode(&v, "session", "turn");
    parse(json!({"type":"stream_event","event":{"type":"message_start","message":{"id":"m"}}}));
    assert!(
        matches!(parse(json!({"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":" a\n"}}})),Event::Delta{item,text,..} if item=="block:m:1" && text==" a\n")
    );
    assert!(
        matches!(parse(json!({"type":"assistant","message":{"id":"m","content":[{"type":"redacted_thinking","data":"private"},{"type":"text","text":" a\nb"}]}})),Event::TextSnapshots(b) if b==vec![("block:m:1".into(),"assistant"," a\nb".into())])
    );
    assert!(
        matches!(parse(json!({"type":"result","subtype":"success","result":" a\nb"})),Event::Completed{error,..} if error.is_empty())
    );
    assert!(matches!(
        parse(json!({"type":"user","uuid":"other"})),
        Event::Ignore
    ));
    assert!(matches!(
        parse(json!({"type":"user","uuid":"turn"})),
        Event::Receipt(_)
    ));
}

#[test]
fn split_finals_count_non_text_blocks() {
    let mut b = Blocks::default();
    let mut send = |uuid: &str, block: V| {
        b.decode(
            &json!({"type":"assistant","uuid":uuid,"message":{"id":"m","content":[block]}}),
            "s",
            "t",
        )
    };
    assert!(
        matches!(send("a",json!({"type":"redacted_thinking","data":"private"})),events::Event::TextSnapshots(v) if v.is_empty())
    );
    send(
        "b",
        json!({"type":"tool_use","id":"r","name":"Read","input":{}}),
    );
    assert!(
        matches!(send("c",json!({"type":"text","text":"done"})),events::Event::TextSnapshots(v) if v[0].0=="block:m:2")
    );
}

#[test]
fn split_final_keeps_stream_index() {
    use events::Event;
    let mut blocks = Blocks::default();
    let mut parse = |v| blocks.decode(&v, "s", "t");
    parse(json!({"type":"stream_event","event":{"type":"message_start","message":{"id":"m"}}}));
    let delta = json!({"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"How can<dy> can"}}});
    assert!(matches!(parse(delta.clone()),Event::Delta{item,..} if item=="block:m:1"));
    let frame = json!({"type":"assistant","uuid":"final","message":{"id":"m","content":[{"type":"text","text":"How can I help?"}]}});
    assert!(
        matches!(parse(frame.clone()),Event::TextSnapshots(b) if b==vec![("block:m:1".into(),"assistant","How can I help?".into())])
    );
    assert!(matches!(parse(frame), Event::Ignore));
    assert!(matches!(parse(delta), Event::Ignore));
    let code = json!({"type":"assistant","uuid":"another","message":{"id":"other","content":[{"type":"text","text":"`<dy>`"}]}});
    assert!(matches!(parse(code),Event::TextSnapshots(b) if b[0].2=="`<dy>`"));
}

#[tokio::test]
#[ignore = "requires explicitly authorized local Claude Code; no prompts"]
async fn isolated_handshake() -> Result<()> {
    isolated(None).await
}

#[tokio::test]
#[ignore = "requires explicit authorization for one real Magpie DeepSeek prompt"]
async fn isolated_magpie_stream() -> Result<()> {
    let key = std::env::var_os("TEDR_TEST_MAGPIE_KEY")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow::anyhow!("missing isolated test credential"))?;
    isolated(Some(key)).await
}

async fn isolated(key: Option<std::ffi::OsString>) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cwd = tmp.path().join("project");
    std::fs::create_dir(&cwd)?;
    let (mut cmd, session) = command(&executable().unwrap(), None)?;
    cmd.env_clear();
    for key in ["SYSTEMROOT", "PATH", "TEMP", "TMP", "COMSPEC"] {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
    cmd.env("HOME", tmp.path())
        .env("USERPROFILE", tmp.path())
        .env("CLAUDE_CONFIG_DIR", tmp.path().join("config"))
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .env("ANTHROPIC_BASE_URL", "http://192.168.5.188:3425")
        .env(
            "ANTHROPIC_MODEL",
            "bailian-token-plan/deepseek-v4.1-flash-1214",
        )
        .args([
            "--strict-mcp-config",
            "--setting-sources",
            "",
            "--settings",
            r#"{"disableAllHooks":true}"#,
        ]);
    if let Some(secret) = &key {
        let model = "bailian-token-plan/deepseek-v4.1-flash-1214";
        cmd.env("ANTHROPIC_API_KEY", secret)
            .env("CLAUDE_CODE_SUBAGENT_MODEL", model)
            .env("CLAUDE_CODE_DISABLE_1M_CONTEXT", "1")
            .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")
            .args(["--model", model, "--tools", "", "--max-turns", "1"]);
        for alias in ["HAIKU", "SONNET", "OPUS"] {
            cmd.env(format!("ANTHROPIC_DEFAULT_{alias}_MODEL"), model);
        }
    }
    let (pipe, mut events) = Pipe::launch("claude", &cwd, cmd)?;
    let init = pipe.call("claude:initialize", json!({})).await?;
    assert!(init.is_object());
    if key.is_none() {
        return Ok(());
    }
    let turn = Uuid::new_v4().to_string();
    pipe.write(json!({"type":"user","session_id":session,"uuid":turn,"parent_tool_use_id":null,"message":{"role":"user","content":[{"type":"text","text":"hi"}]}})).await?;
    let mut blocks = Blocks::default();
    let mut partial = String::new();
    let mut full = String::new();
    let mut keys = std::collections::HashSet::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while let Some(crate::process::Incoming::Notification(frame, _budget)) =
        tokio::time::timeout_at(deadline, events.recv()).await?
    {
        ensure!(
            frame["type"] != "control_request",
            "unexpected control request"
        );
        if frame["type"] == "assistant" {
            ensure!(
                frame["message"]["model"] == "bailian-token-plan/deepseek-v4.1-flash-1214",
                "unexpected model"
            );
        }
        match blocks.decode(&frame, &session, &turn) {
            events::Event::Delta {
                kind: "assistant",
                item,
                text,
            } => {
                keys.insert(item);
                partial.push_str(&text);
            }
            events::Event::TextSnapshots(rows) => {
                for (item, kind, body) in rows {
                    if kind == "assistant" {
                        ensure!(keys.contains(&item), "unmatched stream");
                        full.push_str(&body);
                    }
                }
            }
            events::Event::Completed { error, .. } => {
                eprintln!(
                    "partial={} full={} equal={} result_equal={} dy_partial={} dy_full={}",
                    partial.len(),
                    full.len(),
                    partial == full,
                    frame["result"] == full,
                    partial.contains("<dy>"),
                    full.contains("<dy>")
                );
                ensure!(error.is_empty() && !full.is_empty(), "Claude round failed");
                ensure!(
                    partial == full && frame["result"] == full,
                    "stream and final mismatch"
                );
                return Ok(());
            }
            _ => (),
        }
    }
    bail!("missing result");
}
