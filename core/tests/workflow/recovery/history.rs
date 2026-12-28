use super::*;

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
