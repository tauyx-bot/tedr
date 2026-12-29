use super::*;
#[tokio::test]
async fn resend_uses_saved_user_images_on_all_protocols() -> Result<()> {
    use base64::Engine;
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut b = Backend::launch(root).await?;
    for (i, agent) in tedr_core::runtime::AGENTS.into_iter().enumerate() {
        ready(&mut b, root, agent).await?;
        let id = create(&mut b, root, agent, i as u64 + 1).await?;
        let path = root.join("input.png");
        std::fs::write(
            &path,
            base64::engine::general_purpose::STANDARD.decode(PNG)?,
        )?;
        let caption = "（图片）";
        b.call(json!({"type":"send","sessionId":id,"text":caption,"images":[[path,path]]}))
            .await?;
        idle(&mut b, &id).await?;
        std::fs::remove_file(path)?;
        drop(b);
        let db = Store::open(root)?;
        let stored = db.page(&id, i64::MAX).await?.0;
        let source = stored.iter().position(|r| r["text"] == caption).unwrap();
        let image = &stored[source + 1]["image"];
        assert_eq!(image, &format!("data:image/png;base64,{PNG}"), "{agent}");
        // The source prompt is the final row of the previous page.
        let padding = (stored.len() - source - 1..100)
            .map(|n| json!({"id":format!("later-{n}"),"kind":"notice","text":"later","turn":{"id":"other"}}))
            .collect();
        db.upsert(&id, padding).await?;
        let (latest, before, more) = db.page(&id, i64::MAX).await?;
        assert!(more);
        assert_eq!(latest[0]["image"], *image);
        let earlier = db.page(&id, before).await?.0;
        assert_eq!(earlier.last(), Some(&stored[source]));
        drop(db);
        b = Backend::launch(root).await?;
        let first = b.watch(&id, 100 + i as u64).await?;
        state(&mut b, &id, |s| s["writeState"] == "writable").await?;
        assert_eq!(entries(&first), latest);
        b.call(json!({"type":"resend","sessionId":id,"source":stored[source]["id"]}))
            .await?;
        idle(&mut b, &id).await?;
        let page = b.watch(&id, 200 + i as u64).await?;
        let db = Store::open(root)?;
        let (latest, before, _) = db.page(&id, i64::MAX).await?;
        assert_eq!(entries(&page), latest);
        let mut all = db.page(&id, before).await?.0;
        all.extend(latest);
        let pairs = all
            .windows(2)
            .filter(|pair| pair[0]["text"] == caption)
            .collect::<Vec<_>>();
        assert_eq!(pairs.len(), 2);
        assert_ne!(pairs[0][0]["id"], pairs[1][0]["id"]);
        assert_eq!(pairs[0][1]["image"], pairs[1][1]["image"]);
    }
    Ok(())
}

#[tokio::test]
async fn all_protocols_preserve_turns_across_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut b = Backend::launch(root).await?;
    let mut saved = vec![];
    for (i, agent) in tedr_core::runtime::AGENTS.into_iter().enumerate() {
        ready(&mut b, root, agent).await?;
        let id = create(&mut b, root, agent, i as u64 + 1).await?;
        say(&mut b, &id, "turn-contract").await?;
        idle(&mut b, &id).await?;
        say(&mut b, &id, "turn-contract").await?;
        idle(&mut b, &id).await?;
        let page = b.watch(&id, 100 + i as u64).await?;
        let entries = entries(&page);
        let at = entries
            .iter()
            .position(|v| v["text"] == "turn-contract")
            .unwrap();
        let turns = &entries[at..];
        let size = turns.len() / 2;
        assert!(size > 0 && turns.len() == 2 * size, "{agent}: {turns:?}");
        assert_ne!(turns[0]["turn"]["id"], turns[size]["turn"]["id"]);
        for turn in turns.chunks_exact(size) {
            if matches!(agent, "codex" | "cursor") {
                assert_eq!(turn[1]["kind"], "plan");
                if agent == "cursor" {
                    assert_eq!(
                        turn[1]["blocks"],
                        json!([{"type":"plan_step","title":"检查并验证","state":"completed"}])
                    );
                } else {
                    assert!(turn[1]["text"].as_str().unwrap().ends_with("检查并验证"));
                }
                assert!(!turn[1]["text"].as_str().unwrap().contains("草稿"));
            }
            if agent == "codex" {
                assert_eq!(turn[2]["kind"], "notice");
                assert_eq!(turn[2]["text"], "上下文压缩 · 1200 → 400 tokens");
                assert_eq!(turn[2]["turn"]["id"], turn[0]["turn"]["id"]);
                for (row, text) in turn[3..5].iter().zip(["检查输入", "检查输出"]) {
                    assert_eq!(row["kind"], "thinking");
                    assert_eq!(row["text"], text);
                }
            }
            let mut expected = vec!["user"];
            match agent {
                "codex" => expected.extend(["plan", "notice", "thinking", "thinking"]),
                "cursor" => expected.push("plan"),
                _ => {}
            }
            let rows = &turn[expected.len()..];
            expected.extend(["assistant", "tool", "result", "tool"]);
            if agent == "pi" {
                expected.extend(["diff", "tool", "diff", "image"]);
            } else {
                expected.push("result");
            }
            expected.push("assistant");
            assert!(
                turn.iter()
                    .map(|e| e["kind"].as_str().unwrap())
                    .eq(expected),
                "{agent}: {turn:?}"
            );
            assert_eq!(rows[0]["text"], "开始检查");
            assert_eq!(rows[1]["status"], "failed");
            assert_eq!(rows[2]["text"], "未通过");
            assert_eq!(rows[2]["callId"], rows[1]["callId"]);
            if agent == "pi" {
                assert_eq!(rows[4]["name"], "a.rs");
                assert_eq!(rows[4]["text"], "-old\n+new");
                assert_eq!(rows[4]["callId"], "fix");
                assert_eq!(rows[6]["callId"], "add");
                assert_eq!(rows[6]["name"], "b.rs");
                assert_eq!(
                    rows[6]["text"],
                    "--- b.rs\n+++ b.rs\n@@ -0,0 +1,2 @@\n+one\n+two\n\\ No newline at end of file\n"
                );
            } else {
                assert_eq!(rows[3]["callId"], "verify");
                assert_eq!(rows[3]["status"], "completed");
                assert_eq!(rows[4]["callId"], "verify");
                assert_eq!(rows[4]["text"], "已通过");
            }
            assert_eq!(rows.last().unwrap()["text"], "校验完成");
            assert_eq!(turn[0]["turn"]["status"], "completed");
            assert!(
                turn.iter()
                    .all(|e| e["turn"]["id"] == turn[0]["turn"]["id"])
            );
            if agent == "codex" {
                assert_eq!(rows[1]["blocks"][0]["exit_code"], 1);
                assert_eq!(rows[3]["blocks"][0]["exit_code"], 0);
                assert_eq!(rows[0]["turn"]["phase"], "commentary");
                assert_eq!(rows[5]["turn"]["phase"], "final_answer");
            }
        }
        compare_native_turns(agent, turns).await?;
        saved.push((id, entries.to_vec()));
    }
    drop(b);
    let mut b = Backend::launch(root).await?;
    for (i, (id, rows)) in saved.into_iter().enumerate() {
        assert_eq!(entries(&b.watch(&id, i as u64 + 1).await?), rows);
    }
    Ok(())
}

async fn compare_native_turns(agent: &str, live: &[V]) -> Result<()> {
    let mut records = vec![];
    let mut parent = V::Null;
    for turn in ["a", "b"] {
        match agent {
            "codex" => {
                let event = |p: V| json!({"type":"event_msg","payload":p});
                records.push(event(json!({"type":"task_started","turn_id":turn})));
                records.push(event(json!({"type":"item_completed","turn_id":turn,"item":{"type":"UserMessage","id":"q","text":"turn-contract"}})));
                records.push(event(json!({"type":"item_started","turn_id":turn,"item":{"type":"Plan","id":"steps","text":"计划草稿"}})));
                for item in [
                    json!({"type":"Plan","id":"steps","text":"检查并验证"}),
                    json!({"type":"ContextCompaction","id":"cc"}),
                    json!({"type":"Reasoning","id":"why","summary_text":["检查输入"]}),
                    json!({"type":"Reasoning","id":"why2","summary_text":["检查输出"]}),
                    json!({"type":"AgentMessage","id":"first","phase":"commentary","text":"开始检查"}),
                    if turn == "a" {
                        json!({"type":"CommandExecution","id":"inspect","command":["检查"],"exit_code":1,"aggregated_output":"未通过"})
                    } else {
                        json!({"type":"commandExecution","id":"inspect","command":"检查","exitCode":1,"aggregatedOutput":"未通过"})
                    },
                    json!({"type":"CommandExecution","id":"verify","command":["复查"],"exit_code":0,"aggregated_output":"已通过"}),
                    json!({"type":"AgentMessage","id":"last","phase":"final_answer","text":"校验完成"}),
                ] { records.push(event(json!({"type":"item_completed","turn_id":turn,"item":item}))); }
                records.push(event(json!({"type":"task_complete","turn_id":turn})));
            }
            "pi" => {
                for message in [
                    json!({"role":"user","content":"turn-contract"}),
                    json!({"role":"assistant","stopReason":"toolUse","content":[{"type":"text","text":"开始检查"},{"type":"toolCall","id":"inspect","name":"bash","arguments":{"command":"检查"}}]}),
                    json!({"role":"toolResult","toolCallId":"inspect","isError":true,"content":[{"type":"text","text":"未通过"}]}),
                    json!({"role":"assistant","stopReason":"toolUse","content":[{"type":"toolCall","id":"fix","name":"edit","arguments":{"path":"a.rs"}}]}),
                    json!({"role":"toolResult","toolName":"edit","toolCallId":"fix","details":{"patch":"-old\n+new"},"content":[]}),
                    json!({"role":"assistant","stopReason":"toolUse","content":[{"type":"toolCall","id":"add","name":"write","arguments":{"path":"b.rs","content":"one\ntwo"}}]}),
                    json!({"role":"toolResult","toolName":"write","toolCallId":"add","content":[{"type":"image","mimeType":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="}]}),
                    json!({"role":"assistant","stopReason":"stop","content":"校验完成"}),
                ] {
                    let id = format!("p{}",records.len());
                    records.push(json!({"type":"message","id":id,"parentId":parent,"message":message}));
                    parent = json!(id);
                }
            }
            "claude" => {
                for message in [
                    json!({"role":"user","content":"turn-contract"}),
                    json!({"role":"assistant","id":"first","content":[{"type":"text","text":"开始检查"},{"type":"tool_use","id":"inspect","name":"Bash","input":{"command":"检查"}}]}),
                    json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"inspect","is_error":true,"content":"未通过"}]}),
                    json!({"role":"assistant","id":"retry","content":[{"type":"tool_use","id":"verify","name":"Bash","input":{"command":"复查"}}]}),
                    json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"verify","content":"已通过"}]}),
                    json!({"role":"assistant","id":"last","content":[{"type":"text","text":"校验完成"}]}),
                ] {
                    let id=format!("c{}",records.len());
                    records.push(json!({"type":message["role"],"uuid":id,"parentUuid":parent,"sessionId":"session","message":message}));
                    parent=json!(id);
                }
            }
            _ => records.extend([
                json!({"role":"user","promptId":turn,"messageId":"q","content":"turn-contract"}),
                json!({"role":"assistant","promptId":turn,"messageId":"first","content":[{"type":"text","text":"开始检查"},{"type":"tool-call","toolCallId":"inspect","toolName":"execute","args":{"command":"检查"}}]}),
                json!({"role":"tool","promptId":turn,"content":[{"type":"tool-result","toolCallId":"inspect","isError":true,"result":"未通过"}]}),
                json!({"role":"assistant","promptId":turn,"messageId":"retry","content":[{"type":"tool-call","toolCallId":"verify","toolName":"execute","args":{"command":"复查"}}]}),
                json!({"role":"tool","promptId":turn,"content":[{"type":"tool-result","toolCallId":"verify","isError":false,"result":"已通过"}]}),
                json!({"role":"assistant","promptId":turn,"messageId":"last","content":"校验完成"}),
            ]),
        }
    }
    let full = native_roundtrip(agent, records).await?;
    let common = |rows: &[V]| {
        rows.iter()
            .filter(|r| agent != "cursor" || r["kind"] != "plan")
            .map(|r| {
                if r["kind"] == "tool" {
                    let tool: tedr_protocol::timeline::Entry =
                        serde_json::from_value(r.clone()).unwrap();
                    json!([
                        tool.kind,
                        tool.call_id,
                        tool.name,
                        tool.status,
                        tool.detail_text(),
                        r["blocks"][0]["exit_code"]
                    ])
                } else if r["kind"] == "notice" {
                    assert!(r["text"].as_str().unwrap().contains("压缩"));
                    json!(["notice", "compaction"])
                } else if matches!(r["kind"].as_str(), Some("diff" | "result" | "image")) {
                    history::companion_fields(r)
                } else if agent == "codex" && r["kind"] != "user" {
                    let row: tedr_protocol::timeline::Entry =
                        serde_json::from_value(r.clone()).unwrap();
                    json!([row.kind, row.turn.item_id, row.turn.phase, row.text])
                } else {
                    json!([r["kind"], r["text"]])
                }
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(common(&full), common(live), "{agent} live");
    for source in [live, full.as_slice()] {
        use tedr_protocol::timeline::{Entry, append_quote, project_turns, reply_text};
        let mut rows = source
            .iter()
            .cloned()
            .map(serde_json::from_value::<Entry>)
            .collect::<serde_json::Result<Vec<_>>>()?;
        for row in &mut rows {
            row.prepare_for_reading();
        }
        let folds = project_turns(0, rows.len(), |i| &rows[i]);
        assert_eq!(folds.len(), 2, "{agent}");
        assert_ne!(folds[0].key, folds[1].key);
        for fold in folds {
            let turn = &rows[fold.start..fold.end];
            assert!(
                turn.iter()
                    .all(|r| r.turn.id == turn[0].turn.id && !r.turn.id.is_empty())
            );
            assert!(fold.process.is_some() && !fold.running && fold.notice.is_none());
            let parts = fold.answer.as_deref().unwrap();
            assert!(parts.iter().all(|&i| !fold.folds(i, &rows[i])));
            let answer = reply_text(parts.iter().map(|&i| &rows[i]));
            assert_eq!(answer, "校验完成", "{agent}");
            assert_eq!(append_quote("草稿", &answer), "草稿\n\n> 校验完成\n\n");
        }
    }
    Ok(())
}
