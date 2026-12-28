//! What must survive crashes, restarts, slow Agents and other clients.
use super::*;

#[tokio::test]
async fn helper_results_stay_in_parent_turn_after_restart() -> Result<()> {
    let dir=tempfile::tempdir()?;
    let root=dir.path();
    let mut b=Backend::launch(root).await?;
    ready(&mut b,root,"codex").await?;
    let id=create(&mut b,root,"codex",1).await?;
    say(&mut b,&id,"helper-results").await?;
    idle(&mut b,&id).await?;
    let page=b.watch(&id,100).await?;
    let saved=entries(&page);
    let start=saved.iter().position(|v|v["text"]=="helper-results").unwrap();
    let rows=&saved[start..];
    assert_eq!(rows.iter().map(|r|&r["text"]).collect::<Vec<_>>(),["helper-results","检查导入","检查配置","导入正常","配置正常","检查完成"]);
    assert!(rows.iter().all(|v|v["turn"]["id"]==rows[0]["turn"]["id"]));
    for i in [1,2] {
        assert_eq!(rows[i]["name"],"subagent");
        assert_eq!(rows[i]["status"],"completed");
        assert_eq!(rows[i]["callId"],rows[i+2]["callId"]);
    }
    drop(b);
    let mut reopened=Backend::launch(root).await?;
    assert_eq!(entries(&reopened.watch(&id,101).await?),saved);
    Ok(())
}

#[tokio::test]
async fn retry_reuses_draft_position_except_after_steer_or_async() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut b = Backend::launch(root).await?;
    ready(&mut b, root, "codex").await?;
    let id = create(&mut b, root, "codex", 1).await?;
    for (i, case) in ["explicit","silent","steer","async"].iter().enumerate() {
        let prompt = format!("retry-write-{case}");
        say(&mut b, &id, &prompt).await?;
        idle(&mut b, &id).await?;
        let page = b.watch(&id, 100 + i as u64).await?;
        let all = entries(&page);
        let start = all.iter().rposition(|r| r["text"] == prompt).unwrap();
        let rows = &all[start+1..];
        let expected = match *case {
            "steer" => vec!["Checking files.","Partial reply","Final answer"],
            "async" => vec!["Checking files.","Partial reply continued","Async note"],
            _ => vec!["Checking files.","Final answer"],
        };
        assert_eq!(rows.iter().map(|r|&r["text"]).collect::<Vec<_>>(),expected,"{case}");
        if rows.len()==2 {
            assert_eq!(rows[1]["turn"]["itemId"],"final");
            assert!(rows[1]["id"].as_str().unwrap().ends_with(":draft"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn interrupted_retry_keeps_partial_reply() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut b = Backend::launch(root).await?;
    ready(&mut b, root, "codex").await?;
    let id = create(&mut b, root, "codex", 1).await?;
    for (i, case) in ["announced-empty","announced-reasoning","silent-empty","silent-reasoning"].iter().enumerate() {
        let prompt = format!("retry-stop-{case}");
        say(&mut b, &id, &prompt).await?;
        idle(&mut b, &id).await?;
        let page = b.watch(&id, 100 + i as u64).await?;
        let all = entries(&page);
        let start = all.iter().rposition(|r| r["text"] == prompt).unwrap();
        let rows = &all[start..];
        assert_eq!(rows[0]["turn"]["status"], "interrupted");
        assert_eq!(rows.iter().filter(|r|r["kind"]=="assistant").map(|r|&r["text"]).collect::<Vec<_>>(),["Partial reply"]);
        assert!(rows.iter().all(|r| r["status"] != "removed" && r["kind"] != "error"));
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
        let size = match agent { "pi" => 4, "codex" => 6, _ => 5 };
        assert_eq!(turns.len(), 2 * size, "{agent}: {turns:?}");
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
            }
            let rows = turn
                .iter()
                .filter(|r| r["kind"] != "plan" && r["kind"] != "notice")
                .collect::<Vec<_>>();
            assert_eq!(
                rows.iter()
                    .map(|e| e["kind"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                ["user", "assistant", "tool", "assistant"],
                "{agent}: {rows:?}"
            );
            assert_eq!(rows[1]["text"], "开始检查");
            assert_eq!(rows[2]["status"], "failed");
            assert_eq!(rows[3]["text"], "校验完成");
            assert_eq!(rows[0]["turn"]["status"], "completed");
            assert!(
                rows.iter()
                    .all(|e| e["turn"]["id"] == rows[0]["turn"]["id"])
            );
            if agent == "codex" {
                assert_eq!(rows[1]["turn"]["phase"], "commentary");
                assert_eq!(rows[3]["turn"]["phase"], "final_answer");
            }
        }
        saved.push((id, entries.to_vec()));
    }
    drop(b);
    let mut b = Backend::launch(root).await?;
    for (i, (id, rows)) in saved.into_iter().enumerate() {
        assert_eq!(entries(&b.watch(&id, i as u64 + 1).await?), rows);
    }
    Ok(())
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
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut b = Backend::launch(root).await?;
    ready(&mut b, root, "codex").await?;
    let id = create(&mut b, root, "codex", 1).await?;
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
    say(&mut b, &id, "crash").await?;
    let s = state(&mut b, &id, |s| s["status"] == "error").await?;
    assert_eq!(s["writeState"], "unavailable");
    drop(b);
    let mut b = Backend::launch(root).await?;
    let shown = texts(&b.watch(&id, 3).await?);
    assert_eq!(
        shown.last().map(String::as_str),
        Some("assistant:崩溃前已经输出的内容")
    );
    // The lost turn must not leak into the next one.
    b.call(json!({"type":"check","sessionId":id})).await?;
    say(&mut b, &id, "之后").await?;
    b.wait(|v| has(v, 3, "模拟回复 42：之后")).await?;
    Ok(())
}
#[tokio::test]
async fn unnamed_text_blocks_stay_around_their_tools() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut b = Backend::launch(root).await?;
    ready(&mut b, root, "pi").await?;
    let id = create(&mut b, root, "pi", 1).await?;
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
    let mut b = Backend::launch(root).await?;
    ready(&mut b, root, "codex").await?;
    let id = create(&mut b, root, "codex", 1).await?;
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
    let mut b = Backend::launch(root).await?;
    ready(&mut b, root, "codex").await?;
    let id = create(&mut b, root, "codex", 1).await?;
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
    let mut b = Backend::launch(root).await?;
    ready(&mut b, root, "codex").await?;
    let id = create(&mut b, root, "codex", 1).await?;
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
    let mut b = Backend::launch(dir.path()).await?;
    ready(&mut b,dir.path(),"cursor").await?;
    let id=create(&mut b,dir.path(),"cursor",1).await?;
    let set=|v:&str| json!({"type":"setting","op":"set_model","value":v,"sessionId":id});
    b.call(set("reasoner")).await?;
    assert!(b.call(set("unconfirmed")).await.is_err());
    drop(b);
    let mut b=Backend::launch(dir.path()).await?;
    b.call(json!({"type":"check","sessionId":id})).await?;
    state(&mut b,&id,|s|s["settings"]["model"]=="fixture").await?;
    Ok(())
}

#[tokio::test]
async fn cursor_permission_selection_and_interrupt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut b = Backend::launch(dir.path()).await?;
    ready(&mut b, dir.path(), "cursor").await?;
    let id = create(&mut b, dir.path(), "cursor", 1).await?;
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
    }
    Ok(())
}

#[tokio::test]
async fn pi_extension_before_idle_reply() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut b = Backend::launch(root).await?;
    ready(&mut b, root, "pi").await?;
    let id = create(&mut b, root, "pi", 1).await?;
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
        assert!(turn.iter().all(|e| e["turn"]["id"] == turn[0]["turn"]["id"]));
        if n == 1 { assert_eq!(turn[2]["text"], "resumed"); }
    }
    Ok(())
}
#[tokio::test]
async fn pi_turn_failure_survives_until_settlement() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut b = Backend::launch(root).await?;
    ready(&mut b, root, "pi").await?;
    let id = create(&mut b, root, "pi", 1).await?;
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
        assert!(all[i..].iter().any(|r| r["text"] == "部分结果"));
        assert!(!all[i..].iter().any(|r| r["status"] == "running"));
        if matches!(prompt,"pi-recovered"|"pi-failed") {
            let summaries = all[i..].iter().filter(|r| r["kind"] == "compaction").collect::<Vec<_>>();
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
    std::fs::write(
        folder.join(format!("rollout-2026-10-27T00-00-00-{parent}.jsonl")),
        prefix,
    )?;
    b.wait(|v| has(v, 71, "recovered")).await?;
    assert_eq!(db.page(key, i64::MAX).await?.0.len(), 1);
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
    let receipt = json!({"type":"message","message":{"role":"user","timestamp":9001,"content":"桌面继续"}});
    add(format!("{receipt}\n") + &line("assistant", "模拟回复 42：桌面继续"))?;
    sleep(Duration::from_millis(3500)).await;
    let shown = [
        "user:第一问",
        "assistant:第一答",
        "user:命令行继续",
        "assistant:命令行的回答",
        "user:桌面继续",
        "assistant:模拟回复 42：桌面继续",
    ];
    assert_eq!(texts(&b.watch(&id, 2).await?), shown);
    drop(b);
    let mut b = Backend::launch(root).await?;
    assert_eq!(texts(&b.watch(&id, 3).await?), shown);
    Ok(())
}
