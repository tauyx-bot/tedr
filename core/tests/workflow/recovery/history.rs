use super::*;

#[tokio::test]
async fn pi_handled_steer_does_not_claim_the_next_receipt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut b, id) = fresh(dir.path(), "pi").await?;
    say(&mut b, &id, "wait-steer").await?;
    b.wait(|v| has(v, 1, "before")).await?;
    for input in ["pi-handled", "follow"] {
        say(&mut b, &id, input).await?;
        let queued = b
            .wait(|v| v["delivery"] == "queued" && v["preview"] == input)
            .await?;
        b.call(json!({"type":"queue","op":"steer","queueId":queued["requestId"],"sessionId":id}))
            .await?;
    }
    idle(&mut b, &id).await?;
    let page = b.watch(&id, 2).await?;
    let rows = entries(&page);
    assert_eq!(rows.last().unwrap()["text"], "after");
    let mark = Store::open(dir.path())?.get("native", &id).await?;
    let claims = mark["sent"].as_array().unwrap();
    assert!(!claims.iter().any(|s| s["id"] == rows[4]["id"]));
    assert!(
        claims
            .iter()
            .any(|s| s["id"] == rows[5]["id"] && s["receipt"] == "pi:22")
    );
    Ok(())
}

#[tokio::test]
async fn queued_steer_keeps_one_turn_and_both_replies() -> Result<()> {
    for agent in ["codex", "pi", "cursor"] {
        let dir = tempfile::tempdir()?;
        let (mut b, id) = fresh(dir.path(), agent).await?;
        say(&mut b, &id, "wait-steer").await?;
        b.wait(|v| has(v, 1, "before")).await?;
        say(&mut b, &id, "follow").await?;
        let queued = b.wait(|v| v["delivery"] == "queued").await?;
        let mut action =
            json!({"type":"queue","op":"steer","queueId":queued["requestId"],"sessionId":id});
        let result = b.call(action.clone()).await;
        if agent == "cursor" {
            assert!(result.is_err());
            action["op"] = json!("remove");
            b.call(action).await?;
            continue;
        }
        result?;
        assert!(b.call(action).await.is_err());
        idle(&mut b, &id).await?;
        let page = b.watch(&id, 2).await?;
        assert_eq!(
            &texts(&page)[2..],
            [
                "user:wait-steer",
                "assistant:before",
                "user:follow",
                "assistant:after"
            ]
        );
        let rows = &entries(&page)[2..];
        assert_eq!(rows[0]["turn"]["status"], "completed");
        assert_eq!(rows[2]["id"], queued["requestId"]);
        let records = if agent == "codex" {
            let item = |item: V| json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":"active","item":item}});
            vec![
                json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"active"}}),
                item(
                    json!({"type":"UserMessage","id":"q1","clientUserMessageId":rows[0]["id"],"content":[{"text":"wait-steer"}]}),
                ),
                item(
                    json!({"type":"AgentMessage","id":"first","phase":"commentary","text":"before"}),
                ),
                item(
                    json!({"type":"UserMessage","id":"q2","clientUserMessageId":rows[2]["id"],"content":[{"text":"follow"}]}),
                ),
                item(
                    json!({"type":"AgentMessage","id":"last","phase":"final_answer","text":"after"}),
                ),
                json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":"active"}}),
            ]
        } else {
            vec![
                json!({"type":"message","id":"q1","parentId":null,"message":{"role":"user","timestamp":11,"content":"wait-steer"}}),
                json!({"type":"message","id":"first","parentId":"q1","message":{"role":"assistant","content":"before"}}),
                json!({"type":"message","id":"q2","parentId":"first","message":{"role":"user","timestamp":22,"content":"follow"}}),
                json!({"type":"message","id":"last","parentId":"q2","message":{"role":"assistant","stopReason":"stop","content":"after"}}),
            ]
        };
        let path = dir.path().join("steer.jsonl");
        let header = if agent == "codex" {
            json!({"type":"session_meta","payload":{"history_mode":"paginated","id":"s"}})
        } else {
            json!({"type":"session","version":3})
        };
        std::fs::write(
            &path,
            std::iter::once(&header)
                .chain(&records)
                .map(|r| format!("{r}\n"))
                .collect::<String>(),
        )?;
        let native = native_roundtrip(agent, records).await?;
        assert_eq!(native.len(), rows.len());
        for (live, saved) in rows.iter().zip(native) {
            assert_eq!(live["kind"], saved["kind"]);
            assert_eq!(live["text"], saved["text"]);
            if agent == "codex" {
                assert_eq!(live["turn"]["id"], saved["turn"]["id"]);
                if live["kind"] == "user" {
                    assert_eq!(live["id"], saved["id"]);
                }
            }
        }
        assert!(
            rows.iter()
                .all(|r| r["turn"]["id"] == rows[0]["turn"]["id"])
        );
        drop(b);
        let db = Store::open(dir.path())?;
        let mark = serde_json::from_value(db.get("native", &id).await?)?;
        let news = tedr_core::history::read(&path, agent, mark)?;
        db.import(&id, news.rows, json!(news.mark), news.replace)
            .await?;
        let merged = db.page(&id, i64::MAX).await?.0;
        assert_eq!(merged.len(), entries(&page).len(), "{agent}");
        for (live, saved) in entries(&page).iter().zip(&merged) {
            for key in ["id", "kind", "text", "blocks", "image", "status"] {
                assert_eq!(live[key], saved[key], "{agent} {key}");
            }
            for key in ["id", "itemId", "phase"] {
                assert_eq!(live["turn"][key], saved["turn"][key], "{agent} {key}");
            }
            if saved["turn"]["status"] != live["turn"]["status"] {
                assert_eq!(saved["turn"]["status"], "completed");
                assert_eq!(saved["linked"], true);
            }
        }
        drop(db);
        let mut b = Backend::launch(dir.path()).await?;
        let reopened = b.watch(&id, 3).await?;
        assert_eq!(entries(&reopened), merged);
        check_next_turn(&mut b, &id, &reopened).await?;
    }
    Ok(())
}

#[tokio::test]
async fn cursor_transport_notice_survives_restart() -> Result<()> {
    for (prompt, status, answer) in [
        ("cursor-failed", "failed", "partial"),
        ("cursor-recovered", "completed", "partial answer"),
    ] {
        let dir = tempfile::tempdir()?;
        let (mut b, id) = fresh(dir.path(), "cursor").await?;
        say(&mut b, &id, prompt).await?;
        let expected = if status == "failed" { "error" } else { "idle" };
        state(&mut b, &id, |s| s["status"] == expected).await?;
        let page = b.watch(&id, 2).await?;
        let saved = entries(&page);
        let start = saved.iter().position(|r| r["text"] == prompt).unwrap();
        let rows = &saved[start..];
        assert_eq!(rows[0]["turn"]["status"], status, "{rows:?}");
        assert_eq!(rows[1]["text"], answer);
        assert_eq!(rows.len(), 2 + usize::from(status == "failed"));
        if status == "failed" {
            assert_eq!(rows[2]["kind"], "error");
            assert!(
                rows[2]["text"]
                    .as_str()
                    .unwrap()
                    .contains("Connection stalled repeatedly")
            );
        }
        drop(b);
        let mut b = Backend::launch(dir.path()).await?;
        assert_eq!(entries(&b.watch(&id, 3).await?), saved);
        check_next_turn(&mut b, &id, &page).await?;
    }
    Ok(())
}

#[tokio::test]
async fn cursor_compaction_survives_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut b, id) = fresh(dir.path(), "cursor").await?;
    say(&mut b, &id, "cursor-compact").await?;
    idle(&mut b, &id).await?;
    let page = b.watch(&id, 2).await?;
    let saved = entries(&page);
    let start = saved
        .iter()
        .position(|r| r["text"] == "cursor-compact")
        .unwrap();
    let rows = &saved[start..];
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1]["kind"], "compaction");
    assert_eq!(rows[1]["text"], "summary");
    assert_eq!(rows[1]["blocks"].as_array().unwrap().len(), 2);
    assert_eq!(rows[1]["blocks"][0]["uri"], "https://example.org/summary");
    assert_eq!(rows[1]["blocks"][1]["type"], "inline_image");
    assert_eq!(
        rows[1]["blocks"][1]["data"],
        "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
    );
    assert_eq!(rows[1]["status"], "completed");
    assert!(rows[1]["name"].is_null());
    assert_eq!(rows[2]["text"], "answer");
    drop(b);
    let mut b = Backend::launch(dir.path()).await?;
    assert_eq!(entries(&b.watch(&id, 3).await?), saved);
    check_next_turn(&mut b, &id, &page).await
}

#[tokio::test]
async fn pi_background_wake_after_idle_is_independent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut b, id) = fresh(dir.path(), "pi").await?;
    b.watch(&id, 89).await?;
    say(&mut b, &id, "pi-late-wake").await?;
    idle(&mut b, &id).await?;
    b.call(json!({"type":"setting","op":"set_thinking","value":"high","sessionId":id}))
        .await?;
    tokio::time::timeout(
        Duration::from_secs(3),
        b.wait(|v| entries(v).iter().any(|row| row["text"] == "resumed")),
    )
    .await??;
    idle(&mut b, &id).await?;
    let page = b.watch(&id, 90).await?;
    let saved = entries(&page);
    let rows = &saved[saved
        .iter()
        .position(|r| r["text"] == "pi-late-wake")
        .unwrap()..];
    assert_eq!(rows[0]["turn"]["status"], "completed");
    assert_eq!(rows[1]["kind"], "notice");
    assert_ne!(rows[1]["turn"]["id"], rows[0]["turn"]["id"]);
    assert_eq!(rows.len(), 3, "unexpected wake echo: {rows:?}");
    let answer = &rows[2];
    assert_eq!(answer["kind"], "assistant");
    assert_eq!(answer["text"], "resumed");
    assert!(answer["turn"]["id"].as_str().is_some_and(|s| !s.is_empty()));
    assert_ne!(answer["turn"]["id"], rows[0]["turn"]["id"]);
    drop(b);
    let path = dir.path().join("wake.jsonl");
    let records = [
        json!({"type":"session","version":3}),
        json!({"type":"message","id":"q","parentId":null,"message":{"role":"user","timestamp":9001,"content":"pi-late-wake"}}),
        json!({"type":"custom_message","id":"notice","parentId":"q","customType":"subagent-notify","display":true,"content":"Background review done"}),
        json!({"type":"message","id":"wake","parentId":"notice","message":{"role":"user","timestamp":8,"content":"wake"}}),
        json!({"type":"message","id":"a","parentId":"wake","message":{"role":"assistant","content":"resumed","stopReason":"stop"}}),
    ];
    // Without live receipts the native user row has no automatic-input marker.
    let native = native_roundtrip("pi", records.to_vec()).await?;
    assert_eq!(native.len(), 4);
    assert_eq!(native[1]["kind"], "notice");
    assert_eq!(native[1]["text"], rows[1]["text"]);
    assert_eq!(native[2]["kind"], "user");
    assert_eq!(native[2]["text"], "wake");
    assert_eq!(native[3]["text"], answer["text"]);
    assert_eq!(native[3]["turn"]["id"], native[2]["turn"]["id"]);
    assert_ne!(native[3]["turn"]["id"], native[0]["turn"]["id"]);
    std::fs::write(
        &path,
        records.iter().map(|r| format!("{r}\n")).collect::<String>(),
    )?;
    let db = Store::open(dir.path())?;
    for _ in 0..2 {
        let mark = serde_json::from_value(db.get("native", &id).await?)?;
        let news = tedr_core::history::read(&path, "pi", mark)?;
        db.import(&id, news.rows, json!(news.mark), news.replace)
            .await?;
        assert_eq!(db.page(&id, i64::MAX).await?.0.len(), saved.len());
    }
    drop(db);
    let mut b = Backend::launch(dir.path()).await?;
    assert_eq!(entries(&b.watch(&id, 91).await?), saved);
    check_next_turn(&mut b, &id, &page).await
}

#[tokio::test]
async fn pi_background_wake_before_idle_preserves_the_parent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut b, id) = fresh(dir.path(), "pi").await?;
    say(&mut b, &id, "pi-wake").await?;
    idle(&mut b, &id).await?;
    let page = b.watch(&id, 90).await?;
    let saved = entries(&page);
    let start = saved.iter().position(|r| r["text"] == "pi-wake").unwrap();
    let rows = &saved[start..];
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["turn"]["status"], "completed");
    assert_eq!(rows[1]["kind"], "notice");
    assert_eq!(rows[1]["text"], "Background review done");
    assert_eq!(rows[2]["kind"], "assistant");
    assert_eq!(rows[2]["text"], "resumed");
    assert!(
        rows.iter()
            .all(|r| r["turn"]["id"] == rows[0]["turn"]["id"])
    );
    drop(b);
    let mut b = Backend::launch(dir.path()).await?;
    assert_eq!(entries(&b.watch(&id, 91).await?), saved);
    check_next_turn(&mut b, &id, &page).await
}

#[tokio::test]
async fn interrupt_invalidates_pending_choices() -> Result<()> {
    for (agent, prompt) in [("codex", "parallel"), ("pi", "pi-confirm")] {
        let dir = tempfile::tempdir()?;
        let (mut b, id) = fresh(dir.path(), agent).await?;
        say(&mut b, &id, prompt).await?;
        let ask = state(&mut b, &id, |s| s["status"] == "blocked").await?;
        let reject = &ask["actions"][1][0];
        assert!(reject.is_string());
        b.call(json!({"type":"interrupt","sessionId":id})).await?;
        tokio::time::timeout(Duration::from_secs(4), idle(&mut b, &id)).await??;
        assert!(
            b.call(json!({"type":"choose","sessionId":id,"choice":reject}))
                .await
                .is_err()
        );
        let page = b.watch(&id, 2).await?;
        let row = entries(&page).iter().find(|r| r["text"] == prompt).unwrap();
        assert_eq!(row["turn"]["status"], "interrupted");
        assert!(!entries(&page).iter().any(|r| r["text"] == "declined"));
    }
    Ok(())
}

#[tokio::test]
async fn cursor_sessionless_question_settles_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut b, id) = fresh(dir.path(), "cursor").await?;
    for interrupt in [false, true] {
        tokio::time::timeout(Duration::from_secs(4), say(&mut b, &id, "ask-multiple")).await??;
        let ask = state(&mut b, &id, |s| s["status"] == "blocked").await?;
        let form = &ask["questionnaire"];
        assert_eq!(form["questions"][0]["multiSelect"], true);
        let answer = json!({"type":"answer","sessionId":id,"askId":form["id"],"answers":{"scope":["第一","第二"]}});
        let action = if interrupt {
            json!({"type":"interrupt","sessionId":id})
        } else {
            answer.clone()
        };
        b.call(action).await?;
        idle(&mut b, &id).await?;
        assert!(b.call(answer).await.is_err());
        let page = b.watch(&id, 2 + u64::from(interrupt)).await?;
        let row = entries(&page)
            .iter()
            .rfind(|r| r["text"] == "ask-multiple")
            .unwrap();
        assert_eq!(
            row["turn"]["status"],
            if interrupt {
                "interrupted"
            } else {
                "completed"
            }
        );
    }
    Ok(())
}

#[tokio::test]
async fn cursor_user_chunks_end_anonymous_replies_without_echo() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut b, id) = fresh(dir.path(), "cursor").await?;
    say(&mut b, &id, "prompt-boundary").await?;
    idle(&mut b, &id).await?;
    let page = b.watch(&id, 2).await?;
    assert_eq!(
        &texts(&page)[2..],
        [
            "user:prompt-boundary",
            "assistant:before",
            "assistant:during",
            "assistant:after"
        ]
    );
    drop(b);
    let mut b = Backend::launch(dir.path()).await?;
    assert_eq!(entries(&b.watch(&id, 3).await?), entries(&page));
    Ok(())
}

#[tokio::test]
async fn external_duplicate_after_native_receipt() -> Result<()> {
    for agent in ["codex", "cursor"] {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let (mut b, id) = fresh(root, agent).await?;
        let initial = b.watch(&id, 2).await?;
        let local = &entries(&initial)[0];
        assert_eq!(local["text"], "你好");
        drop(b);
        let mut records = vec![];
        for (turn, reply) in [
            (
                if agent == "cursor" {
                    "mine"
                } else {
                    local["turn"]["id"].as_str().unwrap()
                },
                "模拟回复 42：你好",
            ),
            ("external", "来自外部"),
        ] {
            if agent == "cursor" {
                records
                    .push(json!({"role":"user","promptId":turn,"messageId":"q","content":"你好"}));
                records.push(
                    json!({"role":"assistant","promptId":turn,"messageId":"a","content":reply}),
                );
            } else {
                let client = if turn == "external" {
                    json!("other")
                } else {
                    local["id"].clone()
                };
                records.push(
                    json!({"type":"event_msg","payload":{"type":"task_started","turn_id":turn}}),
                );
                for item in [
                    json!({"type":"UserMessage","id":"q","clientUserMessageId":client,"text":"你好"}),
                    json!({"type":"AgentMessage","id":"a","text":reply}),
                ] {
                    records.push(json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":turn,"item":item}}));
                }
                records.push(
                    json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":turn}}),
                );
            }
        }
        let path = root.join(if agent == "cursor" {
            "store.db"
        } else {
            "rollout.jsonl"
        });
        let full = roundtrip_at(agent, records, path.clone()).await?;
        let db = Store::open(root)?;
        for _ in 0..2 {
            let mark = serde_json::from_value(db.get("native", &id).await?)?;
            let news = tedr_core::history::read(&path, agent, mark)?;
            db.import(&id, news.rows, json!(news.mark), news.replace)
                .await?;
        }
        drop(db);
        let mut b = Backend::launch(root).await?;
        let page = b.watch(&id, 3).await?;
        assert_eq!(
            texts(&page),
            [
                "user:你好",
                "assistant:模拟回复 42：你好",
                "user:你好",
                "assistant:来自外部"
            ],
            "{agent}"
        );
        assert_eq!(texts(&page), texts(&json!({"data":{"entries":full}})));
        assert_eq!(entries(&page)[0]["id"], local["id"]);
        assert_ne!(entries(&page)[2]["id"], local["id"]);
    }
    Ok(())
}

#[tokio::test]
async fn settings_after_rejection_and_disconnect() -> Result<()> {
    for (agent, model, prefix) in [
        ("codex", "fixture", ""),
        ("pi", "fixture/deepseek-test", "fixture/"),
    ] {
        let dir = tempfile::tempdir()?;
        let (mut b, id) = fresh(dir.path(), agent).await?;
        b.call(json!({"type":"setting","sessionId":id,"op":"set_thinking","value":"high"}))
            .await?;
        let set = |v: &str| json!({"type":"setting","sessionId":id,"op":"set_model","value":format!("{prefix}{v}")});
        // Codex rejects explicitly; Pi acks but reports the previous model in get_state.
        assert!(b.call(set("rejected")).await.is_err());
        let actual = state(&mut b, &id, |_| true).await?;
        assert_eq!(actual["settings"]["model"], model);
        assert_eq!(actual["settings"]["thinking"], "high");
        let restored = reconnect_settings(b, dir.path(), &id, set("disconnect"), model).await?;
        assert_eq!(restored["model"], model);
        assert_eq!(restored["thinking"], "medium");
    }
    Ok(())
}

pub(super) async fn reconnect_settings(
    mut b: Backend,
    root: &Path,
    id: &str,
    request: V,
    model: &str,
) -> Result<V> {
    assert!(b.call(request).await.is_err());
    let lost = state(&mut b, id, |s| s["writeState"] == "unavailable").await?;
    assert_eq!(lost["settings"]["model"], model);
    assert_ne!(lost["settings"]["confirmed"], true);
    drop(b);
    let mut b = Backend::launch(root).await?;
    b.call(json!({"type":"check","sessionId":id})).await?;
    let mut restored = state(&mut b, id, |s| {
        s["writeState"] == "writable" && s["status"] == "idle"
    })
    .await?;
    assert_eq!(restored["settings"]["confirmed"], true);
    Ok(restored["settings"].take())
}

#[tokio::test]
async fn disconnect_before_ack_never_replays_the_prompt() -> Result<()> {
    for agent in tedr_core::runtime::AGENTS {
        let dir = tempfile::tempdir()?;
        let (mut b, id) = fresh(dir.path(), agent).await?;
        let before = b.watch(&id, 2).await?;
        let response = b
            .request(
                "control",
                json!({
                    "type":"send", "machineId":"local", "sessionId":id,
                    "requestId":"lost", "text":"disconnect-before-ack"
                }),
            )
            .await?;
        if agent == "claude" {
            assert_eq!(response["delivery"], "submitted");
            state(&mut b, &id, |s| s["status"] == "error").await?;
        } else {
            assert_eq!(response["error"], "unconfirmed", "{agent}: {response}");
        }
        drop(b);
        let mut b = Backend::launch(dir.path()).await?;
        let reopened = b.watch(&id, 1).await?;
        if agent == "claude" {
            let (row, prior) = entries(&reopened).split_last().unwrap();
            assert_eq!(prior, entries(&before));
            assert_eq!(row["text"], "disconnect-before-ack");
            assert_eq!(row["turn"]["status"], "unconfirmed");
        } else {
            assert_eq!(entries(&reopened), entries(&before), "{agent}");
        }
        check_next_turn(&mut b, &id, &reopened).await?;
    }
    Ok(())
}

pub(super) fn companion_fields(row: &V) -> V {
    if row["kind"] == "image" {
        let image: tedr_protocol::timeline::Entry = serde_json::from_value(row.clone()).unwrap();
        assert!(image.output_image());
        assert_eq!(image.call_id.as_deref(), Some("add"));
        assert!(
            image
                .image
                .unwrap()
                .starts_with("data:image/png;base64,iVBOR")
        );
    }
    json!(["kind", "callId", "name", "text", "image", "blocks"].map(|key| &row[key]))
}

pub(super) fn check_crash_rows(agent: &str, rows: &[V]) {
    if agent == "codex" {
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1]["kind"], "notice");
        assert!(
            rows[1]["text"]
                .as_str()
                .unwrap()
                .starts_with("已压缩上下文")
        );
        assert_eq!(rows[1]["turn"]["id"], rows[0]["turn"]["id"]);
    } else {
        assert_eq!(rows.len(), 2);
    }
}

pub(super) async fn check_next_turn(b: &mut Backend, id: &str, before: &V) -> Result<()> {
    b.call(json!({"type":"check","sessionId":id})).await?;
    say(b, id, "之后").await?;
    idle(b, id).await?;
    let after = b.watch(id, 4).await?;
    let (old, new) = entries(&after).split_at(entries(before).len());
    assert_eq!(old, entries(before));
    assert_eq!(new.len(), 2, "{new:?}");
    assert_eq!(new[0]["text"], "之后");
    assert_eq!(new[1]["text"], "模拟回复 42：之后");
    assert_eq!(new[0]["turn"]["status"], "completed");
    assert_ne!(new[0]["turn"]["id"], old.last().unwrap()["turn"]["id"]);
    Ok(())
}

#[tokio::test]
async fn completed_empty_plan_remains_removed_after_replay() -> Result<()> {
    let plan = |event, body| json!({"type":"event_msg","payload":{"turn_id":"t","type":event,"item":{"type":"Plan","id":"p","text":body}}});
    let mut records = vec![
        json!({"type":"turn_context","payload":{"turn_id":"t"}}),
        plan("item_started", "draft"),
        plan("item_completed", ""),
    ];
    for stale in [false, true] {
        if stale {
            records.push(plan("item_completed", "stale"));
        }
        let rows = native_roundtrip("codex", records.clone()).await?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["status"], "removed");
        assert_eq!(rows[0]["text"], "");
    }
    Ok(())
}

pub(super) async fn native_roundtrip(agent: &str, records: Vec<V>) -> Result<Vec<V>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join(if agent == "cursor" {
        "store.db"
    } else {
        "session.jsonl"
    });
    roundtrip_at(agent, records, path).await
}

async fn roundtrip_at(
    agent: &str,
    mut records: Vec<V>,
    path: std::path::PathBuf,
) -> Result<Vec<V>> {
    use std::io::Write;
    use tedr_core::history::read;
    let dir = tempfile::tempdir()?;
    let db = if agent == "cursor" {
        let db = rusqlite::Connection::open(&path)?;
        db.execute_batch("CREATE TABLE blobs(data BLOB)")?;
        Some(db)
    } else if agent == "claude"
        || agent == "pi" && records.first().is_some_and(|r| r["type"] == "session")
    {
        None
    } else {
        records.insert(
            0,
            if agent == "pi" {
                json!({"type":"session","version":3})
            } else {
                json!({"type":"session_meta","payload":{"history_mode":"paginated","id":"s"}})
            },
        );
        None
    };
    let store = Store::open(dir.path())?;
    let mut records = records.into_iter().peekable();
    while let Some(record) = records.next() {
        if let Some(db) = &db {
            db.execute("INSERT INTO blobs VALUES(?)", [record.to_string()])?;
        } else {
            writeln!(
                std::fs::OpenOptions::new()
                    .append(true)
                    .create(true)
                    .open(&path)?,
                "{record}"
            )?;
        }
        let mark = serde_json::from_value(store.get("native", agent).await?)?;
        let news = read(&path, agent, mark)?;
        let cursor = json!(news.mark);
        store
            .import(agent, news.rows.clone(), cursor.clone(), news.replace)
            .await?;
        if records.peek().is_none() {
            let before = store.page(agent, i64::MAX).await?.0;
            store
                .import(agent, news.rows, cursor.clone(), news.replace)
                .await?;
            assert_eq!(
                store.page(agent, i64::MAX).await?.0,
                before,
                "{agent} replay"
            );
            assert_eq!(store.get("native", agent).await?, cursor);
        }
    }
    let full = read(&path, agent, None)?.rows;
    assert_eq!(
        store.page(agent, i64::MAX).await?.0,
        full,
        "{agent} incremental"
    );
    drop(store);
    assert_eq!(
        Store::open(dir.path())?.page(agent, i64::MAX).await?.0,
        full,
        "{agent} restart"
    );
    drop(db);
    verify_rebuild(dir.path(), &path, agent, &full).await?;
    if let Some(split) = full.iter().position(|r| r["kind"] == "result") {
        let store = Store::open(dir.path())?;
        let remaining = full.len() - split + 1; // includes the local-only tail
        let padding = (remaining..100)
            .map(|i| json!({"id":format!("tail-{i}"),"kind":"notice"}))
            .collect();
        store.upsert(agent, padding).await?;
        let (latest, before, more) = store.page(agent, i64::MAX).await?;
        assert!(more);
        assert_eq!(latest.first(), full.get(split));
        let (mut earlier, _, more) = store.page(agent, before).await?;
        assert!(!more);
        earlier.extend(latest.into_iter().take(remaining - 1));
        assert_eq!(earlier, full, "{agent} paginated history");
        return Ok(earlier);
    }
    Ok(full)
}

async fn verify_rebuild(root: &Path, path: &Path, agent: &str, full: &[V]) -> Result<()> {
    let db = Store::open(root)?;
    let current = db.get("native", agent).await?;
    let original = std::fs::read(path)?;
    let resume = || tedr_core::history::read(path, agent, serde_json::from_value(current.clone())?);
    if agent == "cursor" {
        std::fs::write(path, &original[..32])?;
    } else {
        use std::io::Write;
        let mut tail = std::fs::OpenOptions::new().append(true).open(path)?;
        tail.write_all(b"{broken")?;
        let pending = resume()?;
        assert_eq!(json!(pending.mark), current);
        assert!(pending.rows.is_empty());
        tail.write_all(b"\n")?;
    }
    assert!(resume().is_err(), "{agent} damaged history");
    assert_eq!(db.get("native", agent).await?, current);
    assert_eq!(db.page(agent, i64::MAX).await?.0, full);
    std::fs::write(path, original)?;
    assert!(resume()?.rows.is_empty());
    let mut old = current.clone();
    old["version"] = json!(1);
    db.put("native", agent, &old).await?;
    let local = json!({"id":"local","kind":"user","text":"only here"});
    let mut outdated = full[0].clone();
    outdated["text"] = json!("stale cache");
    db.upsert(agent, vec![outdated, local.clone()]).await?;
    let before = db.page(agent, i64::MAX).await?;
    let rebuild = || tedr_core::history::read(path, agent, serde_json::from_value(old.clone())?);
    let news = rebuild()?;
    assert!(news.replace);
    assert_eq!(news.rows, full);
    db.query(|c| {
        c.execute_batch(
            "CREATE TEMP TRIGGER fail_mark BEFORE UPDATE ON kv
            WHEN NEW.bucket='native' BEGIN SELECT RAISE(ABORT,'cursor interrupted'); END;",
        )?;
        Ok(())
    })
    .await?;
    for replace in [false, true] {
        let error = db
            .import(agent, news.rows.clone(), json!(news.mark), replace)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("cursor interrupted"), "{error}");
        assert_eq!(db.page(agent, i64::MAX).await?, before);
        assert_eq!(db.get("native", agent).await?, old);
    }
    drop(db);
    let db = Store::open(root)?;
    assert_eq!(db.page(agent, i64::MAX).await?, before);
    assert_eq!(db.get("native", agent).await?, old);
    let news = rebuild()?;
    db.import(agent, news.rows, json!(news.mark), news.replace)
        .await?;
    let restored = db.page(agent, i64::MAX).await?.0;
    assert_eq!(restored.split_last(), Some((&local, full)));
    assert_eq!(db.get("native", agent).await?, current);
    Ok(())
}

#[tokio::test]
async fn streamed_whitespace_matches_restored_prose() -> Result<()> {
    let expected = "alpha beta\n\n    中文";
    for agent in ["codex", "pi", "cursor"] {
        let dir = tempfile::tempdir()?;
        let (mut b, id) = fresh(dir.path(), agent).await?;
        let initial = b.watch(&id, 4).await?;
        say(&mut b, &id, "whitespace").await?;
        idle(&mut b, &id).await?;
        let page = b.watch(&id, 2).await?;
        let (prefix, live) = entries(&page).split_at(entries(&initial).len());
        assert_eq!(prefix, entries(&initial));
        assert_eq!(live.len(), 2, "{agent}: {live:?}");
        assert_eq!(live[1]["text"], expected, "{agent} live");
        drop(b);
        let mut reopened = Backend::launch(dir.path()).await?;
        assert_eq!(entries(&reopened.watch(&id, 3).await?), entries(&page));
        let records = match agent {
            "codex" => vec![
                json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t"}}),
                json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":"t","item":{"type":"UserMessage","id":"q","text":"whitespace"}}}),
                json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":"t","item":{"type":"AgentMessage","id":"a","text":expected}}}),
                json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":"t"}}),
            ],
            "pi" => vec![
                json!({"type":"message","id":"q","parentId":null,"message":{"role":"user","content":"whitespace"}}),
                json!({"type":"message","id":"a","parentId":"q","message":{"role":"assistant","stopReason":"stop","content":expected}}),
            ],
            _ => vec![
                json!({"role":"user","promptId":"t","messageId":"q","content":"whitespace"}),
                json!({"role":"assistant","promptId":"t","messageId":"a","content":expected}),
            ],
        };
        let full = native_roundtrip(agent, records).await?;
        assert_eq!(full.len(), live.len());
        for (a, b) in full.iter().zip(live) {
            assert_eq!((&a["kind"], &a["text"]), (&b["kind"], &b["text"]));
        }
    }
    Ok(())
}

#[tokio::test]
async fn broken_parent_keeps_cached_rows_then_recovers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let folder = root.join("sessions");
    std::fs::create_dir_all(&folder)?;
    let parent = uuid::Uuid::new_v4().to_string();
    let path = folder.join("child.jsonl");
    let key = "local:codex:child";
    let prefix = format!(
        "{}\n",
        json!({"ordinal":0,"type":"session_meta","payload":{"id":parent,"history_mode":"paginated"}})
    );
    let head = json!({"ordinal":1,"type":"session_meta","payload":{"id":"child","history_mode":"paginated","history_base":{"thread_id":parent,"end_byte_offset":prefix.len(),"end_ordinal_exclusive":1}}});
    let answer = json!({"ordinal":2,"type":"event_msg","payload":{"type":"item_completed","turn_id":"new","item":{"type":"AgentMessage","id":"a","text":"recovered"}}});
    std::fs::write(&path, format!("{head}\n{answer}\n"))?;
    let db = Store::open(root)?;
    let mut record = indexed(root, "codex", "child");
    record["path"] = json!(path);
    db.put("sessions", key, &record).await?;
    db.upsert(
        key,
        vec![json!({"id":"native:cached","origin":"native","kind":"assistant","text":"cached"})],
    )
    .await?;
    db.put("native", key, &json!({"version":1,"offset":1}))
        .await?;
    let mut b = Backend::launch(root).await?;
    b.send(json!({"method":"watch","sub":71,"data":{"machineId":"local","sessionId":key,"mode":tedr_protocol::WatchMode::ReadOnly}})).await?;
    b.wait(|v| has(v, 71, "cached")).await?;
    b.wait(|v| v["sub"] == 71 && v["data"]["reason"] == "history_refresh_failed")
        .await?;
    assert_eq!(db.get("native", key).await?["version"], 1);
    assert_eq!(db.page(key, i64::MAX).await?.0[0]["text"], "cached");
    std::fs::remove_file(&path)?;
    b.wait(|v| v["sub"] == 71 && v["data"]["reason"] == "record_not_found")
        .await?;
    assert_eq!(db.get("native", key).await?["version"], 1);
    assert_eq!(db.page(key, i64::MAX).await?.0[0]["text"], "cached");
    std::fs::write(&path, format!("{head}\n{answer}\n"))?;
    std::fs::write(
        folder.join(format!("rollout-2026-10-27T00-00-00-{parent}.jsonl")),
        prefix,
    )?;
    b.wait(|v| has(v, 71, "recovered")).await?;
    assert_eq!(db.page(key, i64::MAX).await?.0.len(), 1);
    Ok(())
}
#[tokio::test]
async fn pi_external_fork_replaces_only_the_discarded_branch() -> Result<()> {
    use std::io::Write;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let folder = root.join(".pi").join("agent").join("sessions").join("p");
    std::fs::create_dir_all(&folder)?;
    let path = folder.join("fork.jsonl");
    let mut file = std::fs::File::create(&path)?;
    writeln!(file, "{}", json!({"type":"session","version":3,"cwd":root}))?;
    let mut append = |id: &str, parent: Option<&str>, role: &str, body: &str| {
        writeln!(
            file,
            "{}",
            json!({"type":"message","id":id,"parentId":parent,
            "message":{"role":role,"content":[{"type":"text","text":body}]}})
        )
    };
    append("u", None, "user", "第一问")?;
    append("old", Some("u"), "assistant", "旧回答")?;
    let id = format!("local:pi:{}", path.display());
    let mut b = Backend::launch(root).await?;
    state(&mut b, &id, |s| s["title"] == "第一问").await?;
    let first = b.watch(&id, 1).await?;
    assert_eq!(texts(&first), ["user:第一问", "assistant:旧回答"]);
    append("new", Some("u"), "assistant", "新回答")?;
    append("next", Some("new"), "user", "追问")?;
    b.wait(|v| has(v, 1, "追问")).await?;
    let current = b.watch(&id, 2).await?;
    assert_eq!(
        texts(&current),
        ["user:第一问", "assistant:新回答", "user:追问"]
    );
    assert_eq!(entries(&first)[0]["id"], entries(&current)[0]["id"]);
    drop(b);
    let mut reopened = Backend::launch(root).await?;
    assert_eq!(entries(&reopened.watch(&id, 3).await?), entries(&current));
    Ok(())
}

#[tokio::test]
async fn turns_from_other_clients_appear_without_restart() -> Result<()> {
    use std::io::Write;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let folder = root.join(".pi").join("agent").join("sessions").join("p");
    std::fs::create_dir_all(&folder)?;
    let line = |role: &str, body: &str| {
        format!(
            "{}\n",
            json!({"type":"message","message":{"role":role,"content":[{"type":"text","text":body}]}})
        )
    };
    let path = folder.join("a.jsonl");
    std::fs::write(
        &path,
        format!("{}\n", json!({"type":"session","cwd":root}))
            + &line("user", "第一问")
            + &line("assistant", "第一答"),
    )?;
    let add = |text: String| -> Result<()> {
        std::fs::File::options()
            .append(true)
            .open(&path)?
            .write_all(text.as_bytes())?;
        Ok(())
    };
    let id = format!("local:pi:{}", path.display());
    let mut b = Backend::launch(root).await?;
    state(&mut b, &id, |s| s["title"] == "第一问").await?;
    assert_eq!(
        texts(&b.watch(&id, 1).await?),
        ["user:第一问", "assistant:第一答"]
    );
    state(&mut b, &id, |s| s["writeState"] == "writable").await?;
    add(line("user", "命令行继续") + &line("assistant", "命令行的回答"))?;
    b.wait(|v| has(v, 1, "命令行的回答")).await?;
    // Pi records our own turn too; it must not show twice.
    say(&mut b, &id, "桌面继续").await?;
    b.wait(|v| has(v, 1, "模拟回复 42：桌面继续")).await?;
    idle(&mut b, &id).await?;
    let receipt =
        json!({"type":"message","message":{"role":"user","timestamp":9001,"content":"桌面继续"}});
    add(format!("{receipt}\n") + &line("assistant", "模拟回复 42：桌面继续"))?;
    let external =
        json!({"type":"message","message":{"role":"user","timestamp":9002,"content":"桌面继续"}});
    add(format!("{external}\n") + &line("assistant", "外部同文回复"))?;
    b.wait(|v| has(v, 1, "外部同文回复")).await?;
    let shown = [
        "user:第一问",
        "assistant:第一答",
        "user:命令行继续",
        "assistant:命令行的回答",
        "user:桌面继续",
        "assistant:模拟回复 42：桌面继续",
        "user:桌面继续",
        "assistant:外部同文回复",
    ];
    assert_eq!(texts(&b.watch(&id, 2).await?), shown);
    drop(b);
    let mut b = Backend::launch(root).await?;
    assert_eq!(texts(&b.watch(&id, 3).await?), shown);
    let records = std::fs::read_to_string(&path)?
        .lines()
        .map(serde_json::from_str)
        .collect::<serde_json::Result<_>>()?;
    let rows = native_roundtrip("pi", records).await?;
    assert_eq!(texts(&json!({"data":{"entries":rows}})), shown);
    Ok(())
}
