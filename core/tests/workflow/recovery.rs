//! What must survive crashes, restarts, slow Agents and other clients.
use super::*;

#[tokio::test]
async fn helper_results_stay_in_parent_turn_after_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut b, id) = fresh(root, "codex").await?;
    say(&mut b, &id, "helper-results").await?;
    idle(&mut b, &id).await?;
    let page = b.watch(&id, 100).await?;
    let saved = entries(&page);
    let start = saved
        .iter()
        .position(|v| v["text"] == "helper-results")
        .unwrap();
    let rows = &saved[start..];
    assert_eq!(
        rows.iter().map(|r| &r["text"]).collect::<Vec<_>>(),
        [
            "helper-results",
            "检查导入",
            "检查配置",
            "导入正常",
            "配置正常",
            "检查完成"
        ]
    );
    assert!(
        rows.iter()
            .all(|v| v["turn"]["id"] == rows[0]["turn"]["id"])
    );
    for i in [1, 2] {
        assert_eq!(rows[i]["name"], "subagent");
        assert_eq!(rows[i]["status"], "completed");
        assert_eq!(rows[i]["callId"], rows[i + 2]["callId"]);
    }
    drop(b);
    let mut reopened = Backend::launch(root).await?;
    assert_eq!(entries(&reopened.watch(&id, 101).await?), saved);
    Ok(())
}

#[tokio::test]
async fn retry_reuses_draft_position_except_after_steer_or_async() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut b, id) = fresh(root, "codex").await?;
    for (i, case) in ["explicit", "silent", "steer", "async"].iter().enumerate() {
        let prompt = format!("retry-write-{case}");
        say(&mut b, &id, &prompt).await?;
        idle(&mut b, &id).await?;
        let page = b.watch(&id, 100 + i as u64).await?;
        let all = entries(&page);
        let start = all.iter().rposition(|r| r["text"] == prompt).unwrap();
        let rows = &all[start + 1..];
        let expected = match *case {
            "steer" => vec!["Checking files.", "Partial reply", "Final answer"],
            "async" => vec!["Checking files.", "Partial reply continued", "Async note"],
            _ => vec!["Checking files.", "Final answer"],
        };
        assert_eq!(
            rows.iter().map(|r| &r["text"]).collect::<Vec<_>>(),
            expected,
            "{case}"
        );
        if rows.len() == 2 {
            assert_eq!(rows[1]["turn"]["itemId"], "final");
            assert!(rows[1]["id"].as_str().unwrap().ends_with(":draft"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn interrupted_retry_keeps_partial_reply() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut b, id) = fresh(root, "codex").await?;
    for (i, case) in [
        "announced-empty",
        "announced-reasoning",
        "silent-empty",
        "silent-reasoning",
        "announced-failed",
    ]
    .iter()
    .enumerate()
    {
        let prompt = format!("retry-stop-{case}");
        say(&mut b, &id, &prompt).await?;
        state(&mut b, &id, |s| {
            s["status"] == "idle" || s["status"] == "error"
        })
        .await?;
        let page = b.watch(&id, 100 + i as u64).await?;
        let all = entries(&page);
        let start = all.iter().rposition(|r| r["text"] == prompt).unwrap();
        let rows = &all[start..];
        let failed = case.ends_with("failed");
        let mut records = vec![
            json!({"type":"task_started","turn_id":"t"}),
            json!({"type":"item_completed","turn_id":"t","item":{"type":"UserMessage","id":"q","text":prompt}}),
            json!({"type":"item_completed","turn_id":"t","item":{"type":"AgentMessage","id":"draft","text":"Partial reply"}}),
        ];
        if case.ends_with("reasoning") {
            records.push(json!({"type":"item_completed","turn_id":"t","item":{"type":"Reasoning","id":"think","summary_text":["Thinking"]}}));
        }
        records.push(if failed {
            json!({"type":"task_complete","turn_id":"t","error":{"message":"retry exhausted"}})
        } else {
            json!({"type":"turn_aborted","turn_id":"t","reason":"interrupted"})
        });
        let history = native_roundtrip(
            "codex",
            records
                .into_iter()
                .map(|p| json!({"type":"event_msg","payload":p}))
                .collect(),
        )
        .await?;
        for source in [rows, history.as_slice()] {
            assert_eq!(
                source[0]["turn"]["status"],
                if failed { "failed" } else { "interrupted" },
                "{case}"
            );
            assert_eq!(
                source
                    .iter()
                    .filter(|r| r["kind"] == "assistant")
                    .map(|r| &r["text"])
                    .collect::<Vec<_>>(),
                ["Partial reply"]
            );
            assert!(source.iter().all(|r| r["status"] != "removed"));
            let errors = source
                .iter()
                .filter(|r| r["kind"] == "error")
                .map(|r| &r["text"])
                .collect::<Vec<_>>();
            if failed {
                assert_eq!(errors, ["retry exhausted"]);
            } else {
                assert!(errors.is_empty());
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn resend_uses_saved_user_images_on_all_three_protocols() -> Result<()> {
    use base64::Engine;
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut b = Backend::launch(root).await?;
    for (i, agent) in ["codex", "pi", "cursor"].into_iter().enumerate() {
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
async fn three_protocols_preserve_turns_across_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut b = Backend::launch(root).await?;
    let mut saved = vec![];
    for (i, agent) in ["codex", "pi", "cursor"].into_iter().enumerate() {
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
            if agent != "pi" {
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

use history::native_roundtrip;

async fn fresh(root: &Path, agent: &str) -> Result<(Backend, String)> {
    let mut b = Backend::launch(root).await?;
    ready(&mut b, root, agent).await?;
    let id = create(&mut b, root, agent, 1).await?;
    Ok((b, id))
}

async fn ready(b: &mut Backend, root: &Path, agent: &str) -> Result<()> {
    b.call(json!({"type":"models","provider":agent,"cwd":root}))
        .await?;
    b.wait(|v| {
        v["catalogs"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|r| r["agent"] == agent && !r["models"][0]["id"].is_null())
        })
    })
    .await?;
    Ok(())
}
async fn create(b: &mut Backend, root: &Path, agent: &str, sub: u64) -> Result<String> {
    let model = if agent == "pi" {
        "fixture/deepseek-test"
    } else {
        "fixture"
    };
    let r = b
        .call(json!({"type":"run","argv":[agent,"--model",model,"你好"],"cwd":root}))
        .await?;
    let id = r["sessionId"].as_str().unwrap().to_owned();
    b.watch(&id, sub).await?;
    idle(b, &id).await?;
    Ok(id)
}
/// The session's newest state, however many updates arrived before it.
async fn state(b: &mut Backend, id: &str, f: impl Fn(&V) -> bool) -> Result<V> {
    let last = |b: &Backend| {
        b.events
            .iter()
            .rev()
            .filter_map(|v| v["sessions"].as_array())
            .find_map(|rows| rows.iter().find(|s| s["id"] == id))
            .cloned()
    };
    for _ in 0..200 {
        b.request("ping", V::Null).await?;
        if let Some(s) = last(b)
            && f(&s)
        {
            return Ok(s);
        }
        sleep(Duration::from_millis(25)).await;
    }
    anyhow::bail!("state not reached: {:?}", last(b))
}
pub(super) async fn idle(b: &mut Backend, id: &str) -> Result<()> {
    state(b, id, |s| s["status"] == "idle").await?;
    Ok(())
}
async fn say(b: &mut Backend, id: &str, text: &str) -> Result<()> {
    b.call(json!({"type":"send","sessionId":id,"text":text}))
        .await?;
    Ok(())
}
fn texts(v: &V) -> Vec<String> {
    entries(v)
        .iter()
        .map(|e| {
            format!(
                "{}:{}",
                e["kind"].as_str().unwrap_or(""),
                e["text"].as_str().unwrap_or("")
            )
        })
        .collect()
}
fn indexed(root: &Path, agent: &str, native: &str) -> V {
    tedr_core::runtime::fresh(&json!({"cwd":root,"agent":agent,"native":native}))
}

#[tokio::test]
async fn anonymous_history_does_not_disable_cursor() -> Result<()> {
    cached_cursor_history("anonymous-history", "history_unmatched").await
}

#[tokio::test]
async fn limited_replay_preserves_cached_cursor_history() -> Result<()> {
    cached_cursor_history("overflow-history", "replay_limit").await
}

async fn cached_cursor_history(native: &str, reason: &str) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let id = &format!("local:cursor:{native}");
    let db = Store::open(root)?;
    db.put("sessions", id, &indexed(root, "cursor", native))
        .await?;
    db.upsert(
        id,
        vec![json!({"id":"cached","kind":"user","text":"original"})],
    )
    .await?;
    for attempt in 0..2 {
        let mut b = Backend::launch(root).await?;
        b.call(json!({"type":"check","sessionId":id})).await?;
        state(&mut b, id, |s| s["writeState"] == "writable").await?;
        let page = b.watch(id, 9).await?;
        assert_eq!(entries(&page).len(), 1);
        assert_eq!(entries(&page)[0]["id"], "cached");
        if page["data"]["reason"] != reason {
            b.wait(|v| v["sub"] == 9 && v["data"]["reason"] == reason)
                .await?;
        }
        if attempt == 1 {
            say(&mut b, id, "继续").await?;
            idle(&mut b, id).await?;
            assert!(has(&b.watch(id, 10).await?, 10, "模拟回复 42：继续"));
        }
    }
    Ok(())
}
#[tokio::test]
async fn acp_load_drains_before_response_and_reopens_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let id = "local:cursor:long-replay";
    Store::open(root)?
        .put("sessions", id, &indexed(root, "cursor", "long-replay"))
        .await?;
    for _ in 0..2 {
        let mut b = Backend::launch(root).await?;
        timeout(
            Duration::from_secs(5),
            b.call(json!({"type":"check","sessionId":id})),
        )
        .await??;
        let page = b.watch(id, 9).await?;
        assert_eq!(entries(&page).last().unwrap()["text"], "replay-299");
        let restored = state(&mut b, id, |s| s["status"] == "idle").await?;
        assert_eq!(restored["settings"]["model"], "reasoner");
        assert_eq!(restored["settings"]["thinking"], "high");
        assert_eq!(restored["settings"]["reasoning"], json!([]));
        let count = Store::open(root)?
            .query(move |db| {
                Ok(
                    db.query_row("SELECT count(*) FROM messages WHERE session=?", [id], |r| {
                        r.get::<_, i64>(0)
                    })?,
                )
            })
            .await?;
        assert_eq!(count, 300);
    }
    Ok(())
}
#[tokio::test]
async fn order_and_partial_replies_survive_crash_and_restart() -> Result<()> {
    for agent in ["codex", "pi", "cursor"] {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let (mut b, id) = fresh(root, agent).await?;
        if agent == "codex" {
            say(&mut b, &id, "mixed").await?;
            idle(&mut b, &id).await?;
            let shown = texts(&b.watch(&id, 2).await?);
            assert_eq!(
                shown[2..],
                [
                    "user:mixed",
                    "assistant:先看一下代码",
                    "tool:rg foo",
                    "result:hit",
                    "assistant:最终答案"
                ]
            );
        }
        say(&mut b, &id, "crash").await?;
        let s = state(&mut b, &id, |s| s["status"] == "error").await?;
        assert_eq!(s["writeState"], "unavailable");
        drop(b);
        let mut b = Backend::launch(root).await?;
        let page = b.watch(&id, 3).await?;
        let saved = entries(&page);
        let rows = &saved[saved.iter().rposition(|r| r["text"] == "crash").unwrap()..];
        let prompt = &rows[0];
        let partial = rows.last().unwrap();
        history::check_crash_rows(agent, rows);
        assert_eq!(prompt["turn"]["status"], "failed", "{agent}");
        assert_eq!(partial["turn"]["id"], prompt["turn"]["id"]);
        assert_eq!(partial["kind"], "assistant");
        assert_eq!(partial["text"], "崩溃前已经输出的内容");
        history::check_next_turn(&mut b, &id, &page).await?;
    }
    Ok(())
}
#[tokio::test]
async fn unnamed_text_blocks_stay_around_their_tools() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut b, id) = fresh(root, "pi").await?;
    say(&mut b, &id, "blocks").await?;
    idle(&mut b, &id).await?;
    let page = b.watch(&id, 2).await?;
    assert_eq!(
        texts(&page)[2..],
        [
            "user:blocks",
            "assistant:先看",
            "tool:bash",
            "assistant:结论"
        ]
    );
    // This tool never reported its end, and the turn is over.
    assert_eq!(entries(&page)[4]["status"], "interrupted");
    Ok(())
}
#[tokio::test]
async fn streaming_sends_each_byte_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut b, id) = fresh(root, "codex").await?;
    b.events.clear();
    say(&mut b, &id, "flood 300").await?;
    let end = b.wait(|v| has(v, 1, "FLOOD-END")).await?;
    b.events.push(end);
    let (mut text, mut frames) = (String::new(), 0);
    for v in b.events.iter().filter(|v| v["sub"] == 1) {
        for e in entries(v).iter().filter(|e| e["kind"] == "assistant") {
            assert_eq!(e["offset"], text.len(), "gap or repeat");
            text.push_str(e["text"].as_str().unwrap());
            frames += 1;
        }
    }
    assert!(text.contains("第299段") && frames < 260, "{frames} frames");
    // Joining in the middle of a reply shows all of it.
    idle(&mut b, &id).await?;
    b.events.clear();
    say(&mut b, &id, "flood 100").await?;
    b.wait(|v| has(v, 1, "第50段")).await?;
    let page = b.watch(&id, 2).await?;
    let last = texts(&page).pop().unwrap();
    assert!(last.starts_with("assistant:第0段") && last.contains("第50段"));
    Ok(())
}
#[tokio::test]
async fn failed_queued_message_returns_its_text() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut b, id) = fresh(root, "codex").await?;
    for text in ["hold", "reject", "后面的消息"] {
        say(&mut b, &id, text).await?;
    }
    b.call(json!({"type":"interrupt","sessionId":id})).await?;
    let resume = json!({"type":"choose","choice":"resume","sessionId":id});
    state(&mut b, &id, |s| s["actions"][0][0] == "resume").await?;
    b.call(resume.clone()).await?;
    let failed = b.wait(|v| v["delivery"] == "failed").await?;
    assert_eq!(
        (&failed["restore"], &failed["error"]),
        (&json!("reject"), &json!("rejected"))
    );
    // The session stays usable and the rest of the queue waits.
    let s = state(&mut b, &id, |s| s["actions"][0][0] == "resume").await?;
    assert_eq!(s["writeState"], "writable");
    b.call(resume).await?;
    b.wait(|v| has(v, 1, "模拟回复 42：后面的消息")).await?;
    Ok(())
}
#[tokio::test]
async fn simultaneous_and_unsupported_requests_keep_the_turn() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut b, id) = fresh(root, "codex").await?;
    say(&mut b, &id, "parallel").await?;
    for command in ["one", "two"] {
        let s = state(&mut b, &id, |s| s["approval"]["command"] == command).await?;
        assert_eq!(s["status"], "blocked");
        b.call(json!({"type":"choose","choice":s["actions"][1][0],"sessionId":id}))
            .await?;
    }
    idle(&mut b, &id).await?;
    say(&mut b, &id, "unsupported").await?;
    b.wait(|v| has(v, 1, "已跳过不支持的请求")).await?;
    idle(&mut b, &id).await?;
    Ok(())
}
#[tokio::test]
async fn slow_agents_block_neither_the_connection_nor_stop() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let db = Store::open(root)?;
    db.put(
        "sessions",
        "local:codex:slow",
        &indexed(root, "codex", "slow"),
    )
    .await?;
    drop(db);
    let mut b = Backend::launch(root).await?;
    b.watch("local:codex:slow", 1).await?;
    sleep(Duration::from_millis(400)).await;
    b.send(json!({"method":"unwatch","sub":1})).await?;
    let start = Instant::now();
    b.watch("local:codex:slow", 2).await?;
    b.request("ping", V::Null).await?;
    ensure!(
        start.elapsed() < Duration::from_secs(1),
        "blocked {:?}",
        start.elapsed()
    );

    ready(&mut b, root, "cursor").await?;
    let id = create(&mut b, root, "cursor", 3).await?;
    let start = Instant::now();
    b.send(json!({"method":"control","id":"slow","data":{"type":"send","machineId":"local","requestId":"slow","sessionId":id,"text":"slow-answer"}}))
        .await?;
    sleep(Duration::from_millis(300)).await;
    b.call(json!({"type":"interrupt","sessionId":id})).await?;
    ensure!(
        start.elapsed() < Duration::from_secs(2),
        "stop waited {:?}",
        start.elapsed()
    );
    let sent = b.wait(|v| v["id"] == "slow").await?;
    assert_eq!(sent["data"]["ok"], true);
    idle(&mut b, &id).await?;
    Ok(())
}
#[tokio::test]
async fn cursor_setting_requires_actual_readback() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut b, id) = fresh(dir.path(), "cursor").await?;
    let set = |v: &str| json!({"type":"setting","op":"set_model","value":v,"sessionId":id});
    b.call(set("reasoner")).await?;
    b.call(json!({"type":"setting","op":"set_thinking","value":"high","sessionId":id}))
        .await?;
    let selected = state(&mut b, &id, |s| s["settings"]["thinking"] == "high").await?;
    assert_eq!(selected["settings"]["model"], "reasoner");
    assert_eq!(selected["settings"]["reasoning"], json!(["low", "high"]));
    assert!(b.call(set("unconfirmed")).await.is_err());
    let actual = state(&mut b, &id, |_| true).await?;
    assert_eq!(actual["settings"]["model"], "fixture");
    assert!(actual["settings"]["thinking"].is_null());
    assert_eq!(actual["settings"]["reasoning"], json!([]));
    b.call(set("reasoner")).await?;
    let reopened =
        history::reconnect_settings(b, dir.path(), &id, set("disconnect"), "reasoner").await?;
    assert_eq!(reopened["model"], "fixture");
    assert!(reopened["thinking"].is_null());
    Ok(())
}

#[tokio::test]
async fn cursor_previous_prompt_cannot_write_into_the_next_turn() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut b, id) = fresh(dir.path(), "cursor").await?;
    for msg in ["background-a", "background-b", "background-c"] {
        say(&mut b, &id, msg).await?;
        idle(&mut b, &id).await?;
    }
    let refused = b.request("control",json!({"type":"send","machineId":"local","sessionId":id,"requestId":"late-reject","text":"background-reject"})).await?;
    assert_eq!(refused["error"], "rejected", "{refused}");
    idle(&mut b, &id).await?;
    let page = b.watch(&id, 2).await?;
    let rows = entries(&page);
    let owner = |msg: &str| rows.iter().find(|r| r["text"] == msg).unwrap()["turn"]["id"].clone();
    let a = owner("background-a");
    for prompt in ["background-b", "background-c"] {
        let second = owner(prompt);
        assert_ne!(a, second);
        assert_eq!(
            rows.iter()
                .filter(|r| r["turn"]["id"] == second && r["kind"] != "tool")
                .map(|r| &r["text"])
                .collect::<Vec<_>>(),
            [prompt, "current"]
        );
    }
    assert_eq!(owner("old result"), a);
    assert_eq!(owner("other result"), a);
    assert_eq!(owner("New task"), owner("background-b"));
    assert!(rows.iter().all(|r| {
        r["text"] != "late"
            && !r["text"]
                .as_str()
                .unwrap_or_default()
                .contains("isBackground")
    }));
    assert!(rows.iter().any(|r| r["turn"]["id"] == a
        && r["callId"] == "task"
        && r["name"] == "Task"
        && r["blocks"][0]["input"] == "revised"
        && r["status"] == "completed"));
    drop(b);
    let mut reopened = Backend::launch(dir.path()).await?;
    assert_eq!(entries(&reopened.watch(&id, 1).await?), rows);
    Ok(())
}

#[tokio::test]
async fn cursor_permission_selection_and_interrupt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut b, id) = fresh(dir.path(), "cursor").await?;
    let mut saved = Vec::new();
    for interrupt in [false, true] {
        say(&mut b, &id, "ask-permission").await?;
        let ask = state(&mut b, &id, |s| s["status"] == "blocked").await?;
        assert_eq!(ask["actions"][0][1], "拒绝");
        let action = if interrupt {
            json!({"type":"interrupt","sessionId":id})
        } else {
            json!({"type":"choose","sessionId":id,"choice":ask["actions"][0][0]})
        };
        b.call(action).await?;
        idle(&mut b, &id).await?;
        let page = b.watch(&id, 2 + u64::from(interrupt)).await?;
        saved = entries(&page).to_vec();
        let prompts = saved
            .iter()
            .filter(|r| r["text"] == "ask-permission")
            .collect::<Vec<_>>();
        assert_eq!(prompts.len(), 1 + usize::from(interrupt));
        assert_eq!(prompts[0]["turn"]["status"], "completed");
        if interrupt {
            assert_ne!(prompts[0]["turn"]["id"], prompts[1]["turn"]["id"]);
            assert_eq!(prompts[1]["turn"]["status"], "interrupted");
        }
    }
    drop(b);
    let mut reopened = Backend::launch(dir.path()).await?;
    assert_eq!(entries(&reopened.watch(&id, 1).await?), saved);
    Ok(())
}

#[tokio::test]
async fn pi_confirm_survives_pending_idle_reply() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut b, id) = fresh(dir.path(), "pi").await?;
    say(&mut b, &id, "pi-confirm").await?;
    let ask = state(&mut b, &id, |s| {
        matches!(s["status"].as_str(), Some("blocked" | "idle"))
    })
    .await?;
    assert_eq!(ask["status"], "blocked");
    assert_eq!(ask["actions"][1][1], "拒绝");
    b.call(json!({"type":"choose","sessionId":id,"choice":ask["actions"][1][0]}))
        .await?;
    idle(&mut b, &id).await?;
    let page = b.watch(&id, 2).await?;
    let rows = entries(&page);
    assert_eq!(rows[0]["turn"]["status"], "completed");
    assert_eq!(rows.iter().filter(|r| r["text"] == "declined").count(), 1);
    Ok(())
}

#[tokio::test]
async fn pi_extension_before_idle_reply() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut b, id) = fresh(root, "pi").await?;
    say(&mut b, &id, "pi-handled").await?;
    idle(&mut b, &id).await?;
    for (n, prompt) in ["pi-note", "pi-resume"].into_iter().enumerate() {
        say(&mut b, &id, prompt).await?;
        idle(&mut b, &id).await?;
        let page = b.watch(&id, 50 + n as u64).await?;
        let all = entries(&page);
        let start = all.iter().rposition(|e| e["text"] == prompt).unwrap();
        let turn = &all[start..];
        assert_eq!(turn.len(), n + 2, "{turn:?}");
        assert_eq!(turn[1]["kind"], "notice");
        assert_eq!(turn[1]["text"], "Indexed");
        assert_eq!(turn[0]["turn"]["status"], "completed");
        assert!(
            turn.iter()
                .all(|e| e["turn"]["id"] == turn[0]["turn"]["id"])
        );
        if n == 1 {
            assert_eq!(turn[2]["text"], "resumed");
        }
    }
    say(&mut b, &id, "pi-compact").await?;
    idle(&mut b, &id).await?;
    let page = b.watch(&id, 52).await?;
    let rows = entries(&page);
    let start = rows
        .iter()
        .rposition(|e| e["text"] == "pi-compact")
        .unwrap();
    assert_eq!(rows[start]["turn"]["status"], "completed");
    assert_eq!(rows[start + 1]["kind"], "compaction");
    assert_eq!(rows.len(), start + 2);
    Ok(())
}
#[tokio::test]
async fn pi_turn_failure_survives_until_settlement() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (mut b, id) = fresh(root, "pi").await?;
    for (n, (prompt, expected, reason)) in [
        ("pi-error", "failed", "initial failure"),
        ("pi-recovered", "completed", ""),
        ("pi-failed", "failed", "retry exhausted"),
        ("pi-aborted", "interrupted", ""),
    ]
    .into_iter()
    .enumerate()
    {
        say(&mut b, &id, prompt).await?;
        state(&mut b, &id, |s| {
            s["status"] == "idle" || s["status"] == "error"
        })
        .await?;
        let page = b.watch(&id, 60 + n as u64).await?;
        let all = entries(&page);
        let i = all.iter().rposition(|r| r["text"] == prompt).unwrap();
        assert_eq!(all[i]["turn"]["status"], expected, "{prompt}");
        let mut records = vec![
            json!({"type":"message","id":"u","parentId":null,"message":{"role":"user","content":prompt}}),
            json!({"type":"message","id":"a","parentId":"u","message":{"role":"assistant","content":[{"type":"text","text":"部分结果"}],
                "stopReason":if prompt=="pi-aborted" {"aborted"} else {"error"},"errorMessage":"initial failure"}}),
        ];
        if matches!(prompt, "pi-recovered" | "pi-failed") {
            records.push(json!({"type":"message","id":"retry","parentId":"a","message":{"role":"assistant","content":[],
                "stopReason":if prompt=="pi-recovered" {"stop"} else {"error"},"errorMessage":"retry exhausted"}}));
        }
        let history = native_roundtrip("pi", records).await?;
        assert_eq!(history[0]["turn"]["status"], expected, "{prompt}");
        assert_eq!(history[1]["text"], "部分结果");
        let errors = |rows: &[V]| {
            rows.iter()
                .filter(|r| r["kind"] == "error")
                .map(|r| r["text"].clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(errors(&history), errors(&all[i..]), "{prompt}");
        assert!(all[i..].iter().any(|r| r["text"] == "部分结果"));
        assert!(!all[i..].iter().any(|r| r["status"] == "running"));
        if matches!(prompt, "pi-recovered" | "pi-failed") {
            let summaries = all[i..]
                .iter()
                .filter(|r| r["kind"] == "compaction")
                .collect::<Vec<_>>();
            assert_eq!(summaries.len(), 1);
            assert_eq!(summaries[0]["text"], "压缩摘要");
            assert_eq!(summaries[0]["turn"]["id"], all[i]["turn"]["id"]);
        }
        assert_eq!(
            all[i..]
                .iter()
                .find(|r| r["kind"] == "error")
                .and_then(|r| r["text"].as_str())
                .unwrap_or(""),
            reason
        );
    }
    Ok(())
}

#[path = "recovery/history.rs"]
mod history;
