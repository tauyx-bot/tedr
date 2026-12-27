use super::*;

#[test]
fn markdown_tail_preserves_fenced_code_and_previous_identity() {
    let mut t = Transcript::default();
    let text = format!(
        "说明\n\n```rust\n{}\n```\n\n|字段|值|\n|---|---|\n|a|1|\n\n尾部",
        "let a=1;\n".repeat(400)
    );
    t.apply(batch(&text));
    assert_eq!(t.rows.len(), 4);
    let before = (t.rows[1].key, t.rows[1].revision);
    t.apply(batch(&(text.clone() + "新增")));
    assert_eq!((t.rows[1].key, t.rows[1].revision), before);
    assert_eq!(
        t.rows.iter().map(|r| r.body.as_ref()).collect::<String>(),
        text + "新增"
    );
}

fn batch(text: &str) -> Batch {
    Batch {
        own_turn: None,
        prepend: false,
        has_more: None,
        reset: false,
        stale: false,
        reason: None,
        entries: vec![Entry {
            status: None,
            time: None,
            id: "same".into(),
            kind: "assistant".into(),
            text: text.into(),
            call_id: None,
            name: None,
            image: None,
        }],
    }
}

#[test]
fn process_links_results_and_preserves_answer_target() {
    let mut turn = batch("");
    let seed = turn.entries[0].clone();
    turn.entries = ["user", "thinking", "tool", "result", "diff", "assistant"]
        .into_iter()
        .enumerate()
        .map(|(i, k)| {
            let mut e = seed.clone();
            e.id = format!("row-{}", i + 1);
            e.kind = k.into();
            e.text = format!("text-{i}");
            if i == 2 || i == 3 {
                e.call_id = Some("call".into());
            }
            e
        })
        .collect();
    let mut data = Transcript::default();
    data.apply(turn);
    assert_eq!(data.rows.len(), 3);
    assert_eq!(
        data.rows[1].title.as_ref(),
        "思考过程 · 修改 1 个文件 · 调用 1 次工具"
    );
    assert_eq!(data.rows[2].prompt, Some(0));
    data.process("row-2");
    assert!(!data.rows.iter().any(|r| r.id.as_ref() == "row-4"));
    data.toggle("row-3");
    assert!(
        data.rows
            .iter()
            .any(|r| r.id.as_ref() == "row-4" && r.expanded)
    );
    data.toggle("row-5");
    assert!(
        data.rows
            .iter()
            .any(|r| r.id.as_ref() == "row-5" && r.expanded)
    );
}

#[test]
fn collapsed_summary_counts_files_once_even_when_result_arrives_first() {
    let mut b = batch("");
    let e = b.entries.pop().unwrap();
    for (i, k) in ["result", "tool", "tool", "assistant"]
        .into_iter()
        .enumerate()
    {
        b.entries.push(Entry {
            id: format!("part{i}"),
            kind: k.into(),
            text: "a.ts".into(),
            name: Some("edit".into()),
            call_id: Some(if i < 2 { "a" } else { "b" }.into()),
            status: (i == 2).then(|| "error".into()),
            ..e.clone()
        });
    }
    let mut t = Transcript::default();
    t.apply(b);
    assert_eq!(t.rows[0].title.as_ref(), "修改 1 个文件 · 1 项失败");
    assert_eq!(t.rows[0].id.as_ref(), "part1");
}
#[test]
fn image_source_survives_prepend_and_counts_towards_bytes() {
    let mut data = Transcript::default();
    let mut image = batch("");
    let item = &mut image.entries[0];
    item.kind = "image".into();
    let before = bytes(item);
    let url = "data:image/png;base64,AA==";
    item.image = Some(url.into());
    assert_eq!(bytes(item), before + url.len());
    data.apply(image);
    let mut prior = batch("prior");
    prior.entries[0].id = "prior".into();
    prior.prepend = true;
    data.apply(prior);
    assert_eq!(data.source(&data.rows[1]), Some(url));
}

#[test]
fn earlier_page_keeps_newer_duplicate_and_precedes_current_rows() {
    let mut data = Transcript::default();
    data.apply(batch("newer"));
    let key = data.rows[0].key;
    let mut prior = batch("stale copy");
    let mut older = prior.entries[0].clone();
    older.id = "older".into();
    older.text = "first".into();
    prior.entries.insert(0, older);
    prior.prepend = true;
    prior.has_more = Some(true);
    data.apply(prior);
    assert_eq!(data.rows.len(), 2);
    assert_eq!(data.rows[0].body.as_ref(), "first");
    assert_eq!(data.rows[1].body.as_ref(), "newer");
    assert_eq!(data.rows[1].key, key);
    assert!(data.has_more);
}

#[test]
fn transient_stale_preserves_content_until_same_id_recovers() {
    let mut data = Transcript::default();
    data.apply(batch("first"));
    let key = data.rows[0].key;
    data.apply(Batch {
        own_turn: None,
        prepend: false,
        has_more: None,
        reset: true,
        stale: true,
        entries: vec![],
        reason: Some("offline".into()),
    });
    assert_eq!(data.stale.as_deref(), Some("机器离线"));
    assert_eq!(data.rows[0].body.as_ref(), "first");
    data.apply(batch("second"));
    assert!(data.stale.is_none());
    assert_eq!(data.rows.len(), 1);
    assert_eq!(data.rows[0].key, key);
    assert_eq!(data.rows[0].body.as_ref(), "second");
}

#[test]
fn folded_blocks_survive_refresh_and_split_without_losing_unicode() {
    let text = "长文本测试\n".repeat(900);
    let mut update = batch(&text);
    update.entries[0].kind = "thinking".into();
    let mut data = Transcript::default();
    data.apply(update);
    assert_eq!(data.rows.len(), 1);
    data.toggle("same");
    assert!(data.rows.len() > 1);
    assert_eq!(
        data.rows
            .iter()
            .map(|r| r.body.as_ref())
            .collect::<String>(),
        text
    );
    let mut reset = batch("updated");
    reset.entries[0].kind = "thinking".into();
    reset.reset = true;
    data.apply(reset);
    assert!(data.rows[0].expanded);
}
