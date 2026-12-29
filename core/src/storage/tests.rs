use super::*;
use ReplayResult::*;
#[tokio::test]
async fn late_tool_keeps_history_identity() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    let mut row = json!({"kind":"tool","id":"t:call","callId":"call","text":"run","name":"shell","time":"12:42",
        "turn":{"id":"t","status":"completed"},"status":"completed","origin":"native","linked":true,"replayed":true});
    db.upsert("s", vec![row.clone()]).await?;
    let update = json!({"kind":"tool","id":"t:call","callId":"call","text":"","turn":{"id":"t"},"status":"failed"});
    db.write_batch("s", vec![], Some(serde_json::from_value(update)?))
        .await?;
    row["status"] = json!("failed");
    drop(db);
    let saved = Store::open(dir.path())?.page("s", i64::MAX).await?.0;
    assert_eq!(saved.len(), 1);
    for key in ["origin", "linked", "replayed"] {
        assert_eq!(saved[0][key], row[key], "{key}");
    }
    assert_eq!(Entry::deserialize(&saved[0])?, Entry::deserialize(&row)?);
    Ok(())
}
#[tokio::test]
async fn image_pages_keep_the_first_unread_row() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    let body = "x".repeat(8 << 20);
    db.upsert(
        "s",
        ["a", "b"]
            .map(|id| json!({"id":id,"kind":"image","text":"","image":body}))
            .to_vec(),
    )
    .await?;
    let (latest, before, more) = db.page("s", i64::MAX).await?;
    assert!(more);
    assert_eq!(latest.len(), 1);
    assert_eq!(latest[0]["id"], "b");
    let (earlier, _, more) = db.page("s", before).await?;
    assert!(!more);
    assert_eq!(earlier.len(), 1);
    assert_eq!(earlier[0]["id"], "a");
    Ok(())
}
#[tokio::test]
async fn resend_restores_images_across_the_page_boundary_after_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    let image = "data:image/png;base64,AA==";
    let mut rows = vec![
        json!({"id":"u","kind":"user","text":"question","turn":{"id":"t"}}),
        json!({"id":"i","kind":"image","text":"","image":image,"turn":{"id":"t"}}),
        json!({"id":"follow","kind":"user","text":"question","turn":{"id":"t"}}),
        json!({"id":"other","kind":"image","text":"","image":"data:image/png;base64,AQ==","turn":{"id":"t"}}),
    ];
    rows.extend((0..97).map(|i| json!({"id":format!("r{i}"),"kind":"assistant","text":"reply"})));
    db.upsert("s", rows).await?;
    drop(db);
    let db = Store::open(dir.path())?;
    let (latest, before, more) = db.page("s", i64::MAX).await?;
    assert!(more);
    assert_eq!(latest[0]["id"], "i");
    let (earlier, _, more) = db.page("s", before).await?;
    assert!(!more);
    assert_eq!(earlier[0]["id"], "u");
    assert_eq!(
        db.prompt("s", "u".into()).await?,
        ("question".into(), vec![image.into()])
    );
    Ok(())
}
#[tokio::test]
async fn resend_reads_only_the_original_user_group() -> Result<()> {
    use tedr_protocol::timeline::ContentBlock;
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    let mut user = Entry {
        id: "u".into(),
        kind: "user".into(),
        text: "question".into(),
        ..Default::default()
    };
    user.turn.id = "t".into();
    let image = Entry {
        id: "i".into(),
        kind: "image".into(),
        image: Some("data:image/png;base64,AA==".into()),
        turn: user.turn.clone(),
        ..Default::default()
    };
    let mut output = image.clone();
    output.blocks.push(ContentBlock::OutputImage);
    let mut tool = image.clone();
    tool.call_id = Some("tool".into());
    let mut other = image.clone();
    other.turn.id = "another".into();
    for excluded in [output, tool, other] {
        db.upsert("s", vec![json!(user), json!(excluded)]).await?;
        assert_eq!(
            db.prompt("s", "u".into()).await?,
            ("question".into(), vec![])
        );
    }
    assert!(db.prompt("foreign", "u".into()).await.is_err());
    assert!(db.prompt("s", "i".into()).await.is_err());
    let mut invalid = image;
    invalid.image = Some("C:/Temp/untrusted.png".into());
    db.upsert("s", vec![json!(invalid)]).await?;
    assert!(db.prompt("s", "u".into()).await.is_err());
    Ok(())
}
#[tokio::test]
async fn replay_after_restart_cannot_reset_a_closed_tool_in_an_open_turn() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut row = Entry {
        id: "t:c".into(),
        kind: "tool".into(),
        call_id: Some("c".into()),
        status: Some("completed".into()),
        text: "final".into(),
        ..Default::default()
    };
    row.turn.id = "t".into();
    let db = Store::open(dir.path())?;
    let mut result = Entry {
        id: "t:c:result".into(),
        kind: "result".into(),
        text: "ok".into(),
        call_id: row.call_id.clone(),
        turn: row.turn.clone(),
        ..Default::default()
    };
    assert_eq!(
        db.catch_up("s", vec![row.clone(), result.clone()]).await?,
        Changed
    );
    drop(db);
    let db = Store::open(dir.path())?;
    let saved = db.page("s", i64::MAX).await?;
    row.status = Some("running".into());
    row.text = "stale".into();
    result.text = "stale".into();
    let diff = Entry {
        id: "t:c:diff".into(),
        kind: "diff".into(),
        ..result.clone()
    };
    let mut replay = vec![row, result, diff];
    assert_eq!(db.catch_up("s", replay.clone()).await?, Unchanged);
    assert_eq!(db.page("s", i64::MAX).await?, saved);
    let last_seq = || {
        db.query(|c| {
            Ok(
                c.query_row("SELECT max(seq) FROM messages WHERE session='s'", [], |r| {
                    r.get::<_, i64>(0)
                })?,
            )
        })
    };
    let before = last_seq().await?;
    let mut gap = replay.clone();
    gap.swap(1, 2);
    assert_eq!(db.catch_up("s", gap).await?, Unchanged);
    assert_eq!(
        last_seq().await?,
        before,
        "a rejected companion must not invalidate pagination"
    );
    let mut next = replay[..2].to_vec();
    for entry in &mut next {
        entry.turn.id = "next".into();
        entry.id = format!("next:{}", entry.kind);
        entry.text = "fresh".into();
    }
    replay.extend(next);
    assert_eq!(db.catch_up("s", replay).await?, Changed);
    let rows = db.page("s", i64::MAX).await?.0;
    assert_eq!(
        rows.iter().map(|e| &e["text"]).collect::<Vec<_>>(),
        ["final", "ok", "fresh", "fresh"]
    );
    Ok(())
}
#[tokio::test]
async fn settled_tool_companions_survive_late_drafts_and_reopen() -> Result<()> {
    use tedr_protocol::timeline::{ContentBlock, Entry, TurnStatus};
    let dir = tempfile::tempdir()?;
    let snapshot = |value: &str, status| {
        ["diff", "image", "resource"]
            .map(|kind| {
                let mut row = Entry {
                    id: kind.into(),
                    kind: kind.into(),
                    call_id: Some("c".into()),
                    ..Default::default()
                };
                row.turn.id = "t".into();
                row.turn.status = status;
                match kind {
                    "diff" => {
                        row.name = Some("a.rs".into());
                        row.text = value.into();
                    }
                    "image" => row.image = Some(value.into()),
                    _ => row.blocks.push(ContentBlock::Resource {
                        name: "doc".into(),
                        uri: format!("https://example.org/{value}"),
                    }),
                }
                row
            })
            .to_vec()
    };
    let draft = snapshot("draft", None);
    let complete = snapshot("done", Some(TurnStatus::Completed));
    {
        let db = Store::open(dir.path())?;
        assert_eq!(db.catch_up("s", draft.clone()).await?, Changed);
        assert_eq!(db.catch_up("s", complete.clone()).await?, Changed);
    }
    let db = Store::open(dir.path())?;
    assert_eq!(db.catch_up("s", draft).await?, Unchanged);
    let rows = db
        .page("s", i64::MAX)
        .await?
        .0
        .into_iter()
        .map(serde_json::from_value::<Entry>)
        .collect::<serde_json::Result<Vec<_>>>()?;
    assert_eq!(rows, complete);
    Ok(())
}
#[tokio::test]
async fn rebuild_does_not_revive_a_removed_plan() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    let mut row = json!({"id":"p","kind":"plan","origin":"native","status":"removed","turn":{"id":"t","itemId":"p"}});
    db.upsert("s", vec![row.clone()]).await?;
    row["status"] = json!("running");
    db.import("s", vec![row.clone()], json!({}), true).await?;
    db.import(
        "s",
        vec![json!({"id":"a","origin":"native","kind":"assistant","text":"done"})],
        json!({}),
        true,
    )
    .await?;
    drop(db);
    let db = Store::open(dir.path())?;
    assert_eq!(
        db.import("s", vec![row.clone()], json!({}), false).await?,
        Some(vec![])
    );
    assert_eq!(db.page("s", i64::MAX).await?.0[0]["status"], "removed");
    row["turn"]["id"] = json!("other");
    db.import("s", vec![row], json!({}), true).await?;
    assert_eq!(db.page("s", i64::MAX).await?.0[0]["status"], "running");
    Ok(())
}
#[tokio::test]
async fn empty_rebuild_keeps_the_previous_cursor() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    let old = json!({"offset":100});
    db.import(
        "s",
        vec![json!({"id":"a","origin":"native"})],
        old.clone(),
        false,
    )
    .await?;
    assert!(
        db.import("s", vec![], json!({"offset":0}), true)
            .await
            .is_err()
    );
    assert_eq!(db.get("native", "s").await?, old);
    assert!(db.any("s").await?);
    Ok(())
}

#[tokio::test]
async fn local_row_id_does_not_authorize_a_different_turn() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    let mut row =
        json!({"id":"live","kind":"assistant","turn":{"id":"a","itemId":"m"},"text":"mine"});
    db.upsert("s", vec![row.clone()]).await?;
    let before = db.page("s", i64::MAX).await?;
    row["origin"] = json!("native");
    row["turn"]["id"] = json!("b");
    row["text"] = json!("other");
    for replace in [false, true] {
        assert!(
            db.import("s", vec![row.clone()], json!({"offset":1}), replace)
                .await
                .is_err()
        );
        assert_eq!(db.page("s", i64::MAX).await?, before);
        assert!(db.get("native", "s").await?.is_null());
    }
    Ok(())
}
#[tokio::test]
async fn conflicting_import_preserves_replayed_identity_and_cursor() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    let mut row = tedr_protocol::timeline::Entry {
        id: "a".into(),
        kind: "assistant".into(),
        text: "saved".into(),
        ..Default::default()
    };
    row.turn.id = "turn".into();
    row.turn.item_id = Some("first".into());
    db.catch_up("s", vec![row.clone()]).await?;
    let old = json!({"offset":1});
    db.put("native", "s", &old).await?;
    let before = db.page("s", i64::MAX).await?;
    row.turn.item_id = Some("other".into());
    row.text = "wrong".into();
    for replace in [false, true] {
        let mut conflict = json!(row);
        conflict["origin"] = json!("native");
        let rows = vec![json!({"id":"new","origin":"native"}), conflict];
        assert!(
            db.import("s", rows, json!({"offset":2}), replace)
                .await
                .is_err()
        );
        assert_eq!(db.page("s", i64::MAX).await?, before);
        assert_eq!(db.get("native", "s").await?, old);
    }
    Ok(())
}
#[tokio::test]
async fn rebuild_without_replay_anchor_preserves_previous_page_and_cursor() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Store::open(root.path())?;
    let mut user = tedr_protocol::timeline::Entry {
        id: "replayed".into(),
        kind: "user".into(),
        text: "same".into(),
        ..Default::default()
    };
    user.turn.id = "p".into();
    db.catch_up("s", vec![user]).await?;
    let before = db.page("s", i64::MAX).await?;
    let unknown = json!({"id":"cursor:1","origin":"native","kind":"user","text":"same"});
    assert!(
        db.import("s", vec![unknown], json!({"offset":1}), true)
            .await
            .is_err()
    );
    assert_eq!(db.page("s", i64::MAX).await?, before);
    assert!(db.get("native", "s").await?.is_null());
    Ok(())
}
#[tokio::test]
async fn unchanged_replay_keeps_native_tail_across_rebuild() -> Result<()> {
    use tedr_protocol::timeline::Entry;
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    let rows = ["user", "assistant"].map(|kind| {
        let mut e = Entry {
            id: kind.into(),
            kind: kind.into(),
            text: "same".into(),
            ..Default::default()
        };
        e.turn.id = "p".into();
        e.turn.item_id = Some(e.id.clone());
        e
    });
    let native = rows.each_ref().map(|r| {
        let mut v = json!(r);
        v["origin"] = json!("native");
        v
    });
    db.import("s", native.to_vec(), json!({}), true).await?;
    assert_eq!(db.catch_up("s", rows.to_vec()).await?, Unchanged);
    db.import("s", vec![native[0].clone()], json!({}), true)
        .await?;
    drop(db);
    let db = Store::open(dir.path())?;
    let saved = db.page("s", i64::MAX).await?.0;
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[1]["id"], "assistant");
    assert_eq!(db.catch_up("s", rows.to_vec()).await?, Unchanged);
    Ok(())
}
#[tokio::test]
async fn replay_restores_missing_prefix_without_displacing_local_tail() -> Result<()> {
    use tedr_protocol::timeline::Entry;
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    let rows = ["user", "assistant"].map(|kind| {
        let mut row = Entry {
            kind: kind.into(),
            id: kind.into(),
            text: "same".into(),
            ..Default::default()
        };
        row.turn.id = "original".into();
        row.turn.item_id = Some(row.id.clone());
        row
    });
    db.catch_up("s", vec![rows[1].clone()]).await?;
    db.upsert("s", vec![json!({"id":"local","kind":"user","text":"same"})])
        .await?;
    assert_eq!(db.catch_up("s", rows.to_vec()).await?, Changed);
    drop(db);
    let db = Store::open(dir.path())?;
    assert_eq!(db.catch_up("s", rows.to_vec()).await?, Unmatched);
    let saved = db.page("s", i64::MAX).await?.0;
    assert_eq!(
        saved
            .iter()
            .map(|v| v["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["user", "assistant", "local"]
    );
    Ok(())
}
#[tokio::test]
async fn replay_fills_gaps_without_a_matching_tail_and_rejects_reordering() -> Result<()> {
    use tedr_protocol::timeline::Entry;
    let dir = tempfile::tempdir()?;
    let rows = [
        ("q", "user"),
        ("cmd", "tool"),
        ("out", "result"),
        ("a", "assistant"),
        ("q2", "user"),
        ("a2", "assistant"),
    ]
    .into_iter()
    .map(|(id, kind)| {
        let mut row = Entry {
            id: id.into(),
            kind: kind.into(),
            text: "same".into(),
            ..Default::default()
        };
        row.turn.id = if id.ends_with('2') { "second" } else { "first" }.into();
        row.turn.item_id = Some(id.into());
        row
    })
    .collect::<Vec<_>>();
    {
        let db = Store::open(dir.path())?;
        db.catch_up("s", vec![rows[0].clone(), rows[3].clone(), rows[5].clone()])
            .await?;
        db.upsert("s", vec![json!({"id":"local","kind":"user","text":"same"})])
            .await?;
        let mut reversed = rows.clone();
        reversed.swap(3, 5);
        assert_eq!(db.catch_up("s", reversed).await?, Unmatched);
        assert_eq!(db.page("s", i64::MAX).await?.0.len(), 4);
        let mut partial = rows.clone();
        let mut unknown = rows[0].clone();
        unknown.id = "unplaced".into();
        unknown.turn.id = "third".into();
        partial.push(unknown);
        assert_eq!(db.catch_up("s", partial).await?, Partial);
    }
    let db = Store::open(dir.path())?;
    assert_eq!(db.catch_up("s", rows).await?, Unmatched);
    let saved = db.page("s", i64::MAX).await?.0;
    assert_eq!(
        saved
            .iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["q", "cmd", "out", "a", "q2", "a2", "local"]
    );
    Ok(())
}
#[tokio::test]
async fn unknown_local_submission_is_not_a_replay_anchor() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    db.upsert("s", vec![json!({"id":"mine","kind":"user","text":"same"})])
        .await?;
    let input = tedr_protocol::timeline::Entry {
        id: "other".into(),
        kind: "user".into(),
        text: "same".into(),
        ..Default::default()
    };
    assert_eq!(db.catch_up("s", vec![input]).await?, Unmatched);
    assert_eq!(db.page("s", i64::MAX).await?.0.len(), 1);
    Ok(())
}
#[tokio::test]
async fn replay_corrects_closed_text_and_keeps_removals_across_restart() -> Result<()> {
    use tedr_protocol::timeline::{Entry, TurnStatus};
    let dir = tempfile::tempdir()?;
    let row = |id: &str, kind: &str, turn: &str, body: &str| {
        let mut e = Entry {
            id: id.into(),
            kind: kind.into(),
            text: body.into(),
            ..Default::default()
        };
        e.turn.id = turn.into();
        e.turn.item_id = Some(id.into());
        e
    };
    let draft = vec![
        row("q", "user", "t", "same"),
        row("p", "plan", "t", "draft"),
        row("a", "assistant", "t", "wrong long text"),
    ];
    {
        let db = Store::open(dir.path())?;
        db.catch_up("s", draft.clone()).await?;
        db.upsert(
            "s",
            vec![json!({"id":"local","kind":"notice","text":"keep"})],
        )
        .await?;
    }
    let db = Store::open(dir.path())?;
    let mut final_rows = draft.clone();
    final_rows[1].status = Some("removed".into());
    final_rows[2].turn.status = Some(TurnStatus::Completed);
    final_rows[2].text = "done".into();
    final_rows.push(row("q2", "user", "u", "same"));
    assert_eq!(db.catch_up("s", final_rows.clone()).await?, Changed);
    assert_eq!(db.catch_up("s", final_rows).await?, Unchanged);
    assert_eq!(db.catch_up("s", draft).await?, Unmatched);
    let rows = db.page("s", i64::MAX).await?.0;
    assert_eq!(
        rows.iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["q", "p", "a", "local", "q2"]
    );
    assert_eq!(rows[1]["status"], "removed");
    assert_eq!(rows[2]["text"], "done");
    Ok(())
}
#[tokio::test]
async fn late_replay_extends_native_stream_without_replacing_local_tail() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    let mut row = tedr_protocol::timeline::Entry {
        id: "m".into(),
        kind: "assistant".into(),
        text: "part".into(),
        ..Default::default()
    };
    row.turn.id = "t".into();
    row.turn.item_id = Some("item".into());
    assert_eq!(db.catch_up("s", vec![row.clone()]).await?, Changed);
    db.upsert("s", vec![json!({"id":"local","text":"keep"})])
        .await?;
    row.text = "partial".into();
    assert_eq!(db.catch_up("s", vec![row.clone()]).await?, Changed);
    assert_eq!(db.catch_up("s", vec![row.clone()]).await?, Unmatched);
    row.turn.id = "other".into();
    row.text.push('!');
    assert_eq!(db.catch_up("s", vec![row]).await?, Unmatched);
    let rows = db.page("s", i64::MAX).await?.0;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["text"], "partial");
    assert_eq!(rows[1]["text"], "keep");
    Ok(())
}
#[tokio::test]
async fn rebuild_joins_exact_native_item_without_crossing_turns() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    let row = |id, turn, body| json!({"id":id,"turn":{"id":turn,"itemId":"a"},"kind":"assistant","text":body});
    db.upsert(
        "local:codex:test",
        vec![
            row("before", "zero", "first"),
            row("live", "one", "partial"),
            row("other", "two", "distinct"),
        ],
    )
    .await?;
    for id in ["native:4", "live", "native:5"] {
        let mut native = row(id, "one", "corrected");
        native["origin"] = json!("native");
        db.import("local:codex:test", vec![native], json!({}), true)
            .await?;
        let page = db.page("local:codex:test", i64::MAX).await?.0;
        assert_eq!(page[1]["linked"], true, "lost submission link after {id}");
    }
    let rows = db.page("local:codex:test", i64::MAX).await?.0;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["text"], "first");
    assert_eq!(rows[1]["id"], "live");
    assert_eq!(rows[1]["text"], "corrected");
    assert_eq!(rows[2]["text"], "distinct");
    drop(db);
    let db = Store::open(dir.path())?;
    let mut next = row("native:5", "one", "final");
    next["origin"] = json!("native");
    let delta = db
        .import("local:codex:test", vec![next], json!({}), false)
        .await?
        .unwrap();
    assert_eq!(delta[0]["id"], "live");
    let rows = db.page("local:codex:test", i64::MAX).await?.0;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1]["text"], "final");
    let mut duplicate = rows[1].clone();
    duplicate["id"] = json!("also-live");
    db.upsert("local:codex:test", vec![duplicate]).await?;
    let before = db.page("local:codex:test", i64::MAX).await?;
    let conflict = row("native:6", "one", "ambiguous");
    for replace in [false, true] {
        assert!(
            db.import(
                "local:codex:test",
                vec![conflict.clone()],
                json!({"offset":9}),
                replace
            )
            .await
            .is_err()
        );
        assert_eq!(db.page("local:codex:test", i64::MAX).await?, before);
        assert_eq!(db.get("native", "local:codex:test").await?, json!({}));
    }
    Ok(())
}
#[tokio::test]
async fn rebuild_orders_native_tools_and_keeps_local_only_records() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    db.upsert(
        "x",
        vec![
            json!({"id":"native:1"}),
            json!({"id":"tool1"}),
            json!({"id":"native:2"}),
            json!({"id":"local-only"}),
        ],
    )
    .await?;
    db.import(
        "x",
        vec![
            json!({"id":"native:1"}),
            json!({"id":"tool1"}),
            json!({"id":"native:2"}),
        ],
        json!({"version":2}),
        true,
    )
    .await?;
    let rows = db.page("x", i64::MAX).await?.0;
    assert_eq!(
        rows.iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["native:1", "tool1", "native:2", "local-only"]
    );
    Ok(())
}
#[tokio::test]
async fn folded_tool_tail_reaches_readable_history() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    let mut rows = vec![json!({"id":"prompt","kind":"user","text":"question"})];
    rows.extend((0..1600).map(|i| json!({"id":i.to_string(),"kind":"tool","text":"check"})));
    db.upsert("a", rows).await?;
    let (page, _, more) = db.page("a", i64::MAX).await?;
    assert_eq!(page[0]["id"], "prompt");
    assert_eq!(page.len(), 1601);
    assert!(!more);
    Ok(())
}
#[tokio::test]
async fn pages_are_stable_across_edits_and_appends() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    db.upsert("a", (0..205).map(|i| json!({"id":i.to_string()})).collect())
        .await?;
    let (tail, cursor, more) = db.page("a", i64::MAX).await?;
    assert!(more);
    assert_eq!(tail[0]["id"], "105");
    db.upsert(
        "a",
        vec![json!({"id":"205"}), json!({"id":"104","text":"edit"})],
    )
    .await?;
    let (prev, _, _) = db.page("a", cursor).await?;
    assert_eq!(prev.last().unwrap()["text"], "edit");
    assert!(db.page("b", cursor).await?.0.is_empty());
    Ok(())
}
