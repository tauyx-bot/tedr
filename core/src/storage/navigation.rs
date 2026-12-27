use super::*;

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
    let window = db.locate("a".into(), "2".into(), 0).await?;
    assert_eq!(window["entries"][1]["id"], "2");
    assert_eq!(window["newer"], true);
    let next = db.locate("a".into(), "101".into(), 1).await?;
    assert_eq!(next["entries"][0]["id"], "101");
    Ok(())
}

impl Store {
    pub async fn outline(&self, key: String, query: String, after: i64) -> Result<V> {
        ensure!(query.len() <= 4096);
        Self::run(&self.search,move |db| {
            let mut stmt = db.prepare("SELECT seq,id,json_extract(body,'$.text') FROM messages
                WHERE session=?1 AND seq>?2 AND ((?3='' AND json_extract(body,'$.kind')='user') OR
                (?3<>'' AND json_extract(body,'$.kind') IN ('user','assistant','thinking','plan','tool','result','diff','error')
                AND instr(lower(json_extract(body,'$.text')),lower(?3))>0)) ORDER BY seq LIMIT 257")?;
            let mut rows = stmt.query(params![key,after,query])?;
            let mut hits = Vec::new();
            let mut more = false;
            while let Some(row) = rows.next()? {
                if hits.len() == 256 { more = true; break; }
                let text = row.get::<_,Option<String>>(2)?.unwrap_or_default();
                let start = if query.is_empty() {0} else {
                    text.floor_char_boundary(text.to_ascii_lowercase().find(&query.to_ascii_lowercase()).unwrap_or(0).saturating_sub(30))
                };
                let summary:String = text[start..].chars().take(140).filter(|c| !matches!(c,'`'|'#'|'*')).collect();
                let summary = summary.split_whitespace().collect::<Vec<_>>().join(" ");
                hits.push((row.get::<_,i64>(0)?, row.get::<_,String>(1)?, if summary.is_empty() {"（附件）".to_owned()} else {summary}));
            }
            Ok(json!({"ok":true,"type":"outline","hits":hits,"more":more}))
        }).await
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
