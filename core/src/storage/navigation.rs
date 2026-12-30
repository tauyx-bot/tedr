use super::*;

#[tokio::test]
#[ignore = "isolated SQLite timing fixture"]
async fn baseline_history() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    static SQL: AtomicUsize = AtomicUsize::new(0);
    let root = tempfile::tempdir()?;
    let db = Store::open(root.path())?;
    for n in [100, 10_000, 100_000] {
        let key = n.to_string();
        let write = std::time::Instant::now();
        db.query(move |c| {
            c.execute("WITH RECURSIVE ids(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM ids WHERE i<?1)
                INSERT INTO messages(session,id,body) SELECT CAST(?1 AS TEXT),CAST(i AS TEXT),json_object('id',CAST(i AS TEXT),'kind',CASE i%10 WHEN 1 THEN 'user' ELSE 'assistant' END,'text',CASE i WHEN ?1 THEN 'needle' ELSE 'test' END) FROM ids",[n])?;
            Ok(())
        }).await?;
        let write_us = write.elapsed().as_micros();
        let start = std::time::Instant::now();
        let (page, _, more) = db.page(&key, i64::MAX).await?;
        let page_us = start.elapsed().as_micros();
        assert_eq!(page.len(), 100);
        assert_eq!(page[99]["id"], key);
        assert_eq!(more, n > 100);
        let start = std::time::Instant::now();
        let outline = db.outline(key.clone(), String::new(), 0).await?;
        let outline_us = start.elapsed().as_micros();
        assert_eq!(outline["hits"][0][1], "1");
        let start = std::time::Instant::now();
        let hits = db.outline(key.clone(), "needle".into(), 0).await?;
        let search_us = start.elapsed().as_micros();
        assert_eq!(hits["hits"][0][1], key);
        let start = std::time::Instant::now();
        let window = db.locate(key.clone(), key.clone(), 0).await?;
        let locate_us = start.elapsed().as_micros();
        assert_eq!(
            window["entries"].as_array().unwrap().last().unwrap()["id"],
            key
        );
        eprintln!(
            "baseline history={n} page_us={page_us} outline_us={outline_us} search_us={search_us} locate_us={locate_us} write_us={write_us}"
        );
        if n == 100_000 {
            let disk: i64 = db
                .query(|c| {
                    Ok(c.query_row(
                        "SELECT page_count*page_size FROM pragma_page_count,pragma_page_size",
                        [],
                        |r| r.get(0),
                    )?)
                })
                .await?;
            eprintln!("baseline sqlite allocated_bytes={disk}");
            db.query(|c|{
                c.execute("UPDATE messages SET body=json_set(body,'$.text','中文 Hit') WHERE session='100000' AND id IN ('1','50000')",[])?;
                Ok(())
            }).await?;
            for (label, q, count) in [
                ("mixed", "中文 hIT", 2),
                ("none", "missing", 0),
                ("many", "test", 256),
            ] {
                let start = std::time::Instant::now();
                let hits = db.outline(key.clone(), q.into(), 0).await?;
                let us = start.elapsed().as_micros();
                assert_eq!(hits["hits"].as_array().unwrap().len(), count);
                assert_eq!(hits["more"], count == 256);
                if count == 2 {
                    assert_eq!(hits["hits"][0][1], "1");
                    assert_eq!(hits["hits"][1][1], "50000");
                }
                eprintln!("baseline query_{label} search_us={us}");
            }
        }
    }
    for conn in [&db.pages, &db.search] {
        conn.lock().await.trace_v2(
            rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
            Some(|_| {
                SQL.fetch_add(1, Relaxed);
            }),
        );
    }
    let key = "100000";
    db.page(key, i64::MAX).await?;
    let page = SQL.swap(0, Relaxed);
    db.outline(key.into(), String::new(), 0).await?;
    let outline = SQL.swap(0, Relaxed);
    db.outline(key.into(), "needle".into(), 0).await?;
    let search = SQL.swap(0, Relaxed);
    db.locate(key.into(), key.into(), 0).await?;
    let locate = SQL.swap(0, Relaxed);
    eprintln!("baseline statements page={page} outline={outline} search={search} locate={locate}");
    assert_eq!([page, outline, search, locate], [1, 1, 1, 5]);
    Ok(())
}

#[tokio::test]
async fn busy_writer_does_not_block_readers() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Store::open(root.path())?;
    db.upsert("a", vec![json!({"id":"1","text":"hello","kind":"user"})])
        .await?;
    let _writer = db.writer.lock().await;
    let (page, search) = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        tokio::try_join!(
            db.page("a", i64::MAX),
            db.outline("a".into(), "HELLO".into(), 0)
        )
    })
    .await??;
    assert_eq!(page.0[0]["id"], search["hits"][0][1]);
    Ok(())
}

#[tokio::test]
async fn search_reopened_history_matches_literal_text_only() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Store::open(root.path())?;
    db.upsert(
        "a",
        vec![
            json!({"id":"header","kind":"assistant","text":"路径 C:\\file\n100%_\"ABC\""}),
            json!({"id":"metadata","kind":"notice","text":"ABC"}),
            json!({"id":"ABC","kind":"user","text":"100xy"}),
        ],
    )
    .await?;
    db.query(|c|{
        c.execute(r#"INSERT INTO messages(session,id,body) VALUES('a','escaped','{"id":"escaped","kind":"user","text":"\u4e2d\u6587"}')"#,[])?;
        Ok(())
    }).await?;
    drop(db);
    let db = Store::open(root.path())?;
    for q in [
        "%",
        "_",
        "100%_",
        "\"abc\"",
        "aBc",
        "C:\\file",
        "file\n100",
        "路径",
        "中",
    ] {
        let result = db.outline("a".into(), q.into(), 0).await?;
        assert_eq!(result["hits"].as_array().unwrap().len(), 1, "{q}");
        assert_eq!(
            result["hits"][0][1],
            if q == "中" { "escaped" } else { "header" }
        );
    }
    let (page, hits) = tokio::try_join!(
        db.page("a", i64::MAX),
        db.outline("a".into(), "中文".into(), 0)
    )?;
    assert_eq!(page.0.last().unwrap()["id"], hits["hits"][0][1]);
    Ok(())
}

#[tokio::test]
async fn outline_only_lists_user_messages_including_attachments() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    db.upsert(
        "a",
        vec![
            json!({"id":"9","kind":"user","text":"# 第一条"}),
            json!({"id":"2","kind":"assistant","text":"忽略".repeat(4096)}),
            json!({"id":"1","kind":"user"}),
        ],
    )
    .await?;
    let result = db.outline("a".into(), String::new(), 0).await?;
    let hits = result["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0][2], "第一条");
    assert_eq!(hits[1][2], "（附件）");
    Ok(())
}

#[tokio::test]
async fn search_summary_uses_the_sqlite_match_in_mixed_text() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    db.upsert(
        "a",
        vec![
            json!({"id":"1","kind":"assistant","text":"Äbc"}),
            json!({"id":"2","kind":"assistant","text":format!("Äbc{}中文äBC", "段落".repeat(100))}),
        ],
    )
    .await?;
    let result = db.outline("a".into(), "äbc".into(), 0).await?;
    let hits = result["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0][1], "2");
    assert!(hits[0][2].as_str().unwrap().ends_with("中文äBC"));
    Ok(())
}

#[tokio::test]
async fn older_search_result_can_be_located() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    db.upsert(
        "a",
        (1..=300)
            .map(
                |i| json!({"id":i.to_string(),"kind":"assistant","text":format!("第 {i} 条回答") }),
            )
            .collect(),
    )
    .await?;
    let result = db.outline("a".into(), "第 2 条回答".into(), 0).await?;
    assert_eq!(result["hits"][0][1], "2");
    let first = db.outline("a".into(), "回答".into(), 0).await?;
    let hits = first["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 256);
    assert_eq!(first["more"], true);
    assert_eq!(hits[255][1], "256");
    let after = hits[255][0].as_i64().unwrap();
    let next = db.outline("a".into(), "回答".into(), after).await?;
    assert_eq!(next["hits"][0][1], "257");
    assert_eq!(next["hits"].as_array().unwrap().len(), 44);
    assert_eq!(next["more"], false);
    let window = db.locate("a".into(), "2".into(), 0).await?;
    assert_eq!(window["entries"][1]["id"], "2");
    assert_eq!(window["newer"], true);
    let next = db.locate("a".into(), "101".into(), 1).await?;
    assert_eq!(next["entries"][0]["id"], "101");
    Ok(())
}

#[tokio::test]
async fn cached_prompt_skips_broken_envelopes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    db.upsert("s",vec![json!({"id":"a","kind":"user","text":"# Files mentioned by the user:\n## a.png: C:/Temp/a.png"}),json!({"id":"b","kind":"user","text":"# Context from my IDE:\r\n## My request for Codex:\r\n检查 C:/project/a.rs"})]).await?;
    assert_eq!(
        db.first_prompt("s".into()).await?.as_deref(),
        Some("检查 C:/project/a.rs")
    );
    Ok(())
}

const PROMPTS: &str = "SELECT seq,id,json_extract(body,'$.text'),1 FROM messages
    WHERE session=?1 AND seq>?2 AND json_extract(body,'$.kind')='user' ORDER BY seq LIMIT 257";
// LIKE only rejects candidates. Escaped JSON may not contain the literal text.
// BLOB instr returns a one-based byte position even for multibyte text.
const SEARCH: &str = r"SELECT seq,id,json_extract(body,'$.text'),
    instr(CAST(lower(json_extract(body,'$.text')) AS BLOB),CAST(lower(?3) AS BLOB)) AS hit
    FROM messages WHERE session=?1 AND seq>?2 AND
    (body LIKE ?4 ESCAPE '\' OR instr(CAST(body AS BLOB),x'5c')) AND
    json_extract(body,'$.kind') IN ('user','assistant','thinking','plan','tool','result','diff','error')
    AND hit>0 ORDER BY seq LIMIT 257";

#[tokio::test]
async fn navigation_uses_session_range_without_sorting() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Store::open(root.path())?;
    let conn = db.search.lock().await;
    for sql in [PROMPTS, SEARCH] {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
        let mut rows = stmt.raw_query();
        let mut details = Vec::new();
        while let Some(row) = rows.next()? {
            details.push(row.get::<_, String>(3)?);
        }
        assert!(
            details
                .iter()
                .any(|s| s.contains("SEARCH messages USING INDEX timeline")),
            "{details:?}"
        );
        assert!(
            !details.iter().any(|s| s.contains("TEMP B-TREE")),
            "{details:?}"
        );
    }
    Ok(())
}

impl Store {
    pub(crate) async fn first_prompt(&self, key: String) -> Result<Option<String>> {
        Self::run(&self.search, move |db| {
            let mut stmt = db.prepare_cached("SELECT json_extract(body,'$.text') FROM messages WHERE session=? AND json_extract(body,'$.kind')='user' ORDER BY seq")?;
            let mut rows = stmt.query([key])?;
            while let Some(row) = rows.next()? {
                if let Some(title) = row.get_ref(0)?.as_str_or_null()?.and_then(crate::history::codex_title) {
                    return Ok(Some(title.chars().take(160).collect()));
                }
            }
            Ok(None)
        }).await
    }

    pub async fn outline(&self, key: String, query: String, after: i64) -> Result<V> {
        ensure!(query.len() <= 4096);
        Self::run(&self.search, move |db| {
            let sql = if query.is_empty() { PROMPTS } else { SEARCH };
            let mut stmt = db.prepare_cached(sql)?;
            let mut rows = if query.is_empty() {
                stmt.query(params![key, after])?
            } else {
                let pattern = format!(
                    "%{}%",
                    query
                        .replace('\\', "\\\\")
                        .replace('%', "\\%")
                        .replace('_', "\\_")
                );
                stmt.query(params![key, after, query, pattern])?
            };
            let mut hits = Vec::new();
            let mut more = false;
            while let Some(row) = rows.next()? {
                if hits.len() == 256 {
                    more = true;
                    break;
                }
                let text = row.get_ref(2)?.as_str_or_null()?.unwrap_or_default();
                let hit = usize::try_from(row.get::<_, i64>(3)? - 1)?;
                let start = text.floor_char_boundary(hit.saturating_sub(30));
                let summary: String = text[start..]
                    .chars()
                    .take(140)
                    .filter(|c| !matches!(c, '`' | '#' | '*'))
                    .collect();
                let summary = summary.split_whitespace().collect::<Vec<_>>().join(" ");
                hits.push((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    if summary.is_empty() {
                        "（附件）".to_owned()
                    } else {
                        summary
                    },
                ));
            }
            Ok(json!({"ok":true,"type":"outline","hits":hits,"more":more}))
        })
        .await
    }

    pub async fn locate(&self, key: String, anchor: String, direction: i8) -> Result<V> {
        Self::run(&self.pages,move |db| {
            let tx = db.transaction()?;
            let seq:i64 = tx.query_row("SELECT seq FROM messages WHERE session=? AND id=?",params![key,anchor],|r|r.get(0))?;
            let mut entries = Vec::<V>::new();
            let mut size = 0usize;
            let mut more = [false;2];
            for (side, sql) in ["SELECT body FROM messages WHERE session=? AND seq<? ORDER BY seq DESC LIMIT 101",
                "SELECT body FROM messages WHERE session=? AND seq>=? ORDER BY seq LIMIT 101"].into_iter().enumerate() {
                let mut stmt = tx.prepare(sql)?;
                let mut rows = stmt.query(params![key,seq])?;
                let limit = match (direction.signum(),side) { (1,0) => 0, (-1,1) => 1, (0,0) => 25, _ => 100 };
                let mut taken = 0;
                while let Some(row) = rows.next()? {
                    let body:String = row.get(0)?;
                    if taken == limit || (size + body.len() > (side + 1)*2*1024*1024 && !(side == 1 && taken == 0)) {
                        more[side] = true; break;
                    }
                    size += body.len();
                    entries.push(serde_json::from_str(&body)?);
                    taken += 1;
                }
                if side == 0 { entries.reverse(); }
            }
            Ok(json!({"ok":true,"type":"located","entries":entries,"older":more[0],"newer":more[1]}))
        }).await
    }
}
