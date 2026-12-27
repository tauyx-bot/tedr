//! What must survive crashes, restarts, slow Agents and other clients.
use super::*;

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
        let size = if agent == "pi" { 4 } else { 5 };
        assert_eq!(turns.len(), 2 * size, "{agent}: {turns:?}");
        assert_ne!(turns[0]["turn"]["id"], turns[size]["turn"]["id"]);
        for turn in turns.chunks_exact(size) {
            if agent != "pi" {
                assert_eq!(turn[1]["kind"], "plan");
                assert!(turn[1]["text"].as_str().unwrap().ends_with("检查并验证"));
                assert!(!turn[1]["text"].as_str().unwrap().contains("草稿"));
            }
            let rows = turn
                .iter()
                .filter(|r| r["kind"] != "plan")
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
async fn idle(b: &mut Backend, id: &str) -> Result<()> {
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
    add(line("user", "桌面继续") + &line("assistant", "模拟回复 42：桌面继续"))?;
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
