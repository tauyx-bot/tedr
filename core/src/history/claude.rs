use super::*;
use anyhow::ensure;

#[cfg(test)]
#[test]
fn branch_replay_and_damage() -> Result<()> {
    use std::io::Write;
    let dir = tempfile::tempdir()?;
    let project = dir.path().join(".claude/projects/encoded");
    fs::create_dir_all(&project)?;
    let session = uuid::Uuid::new_v4().to_string();
    let path = project.join(format!("{session}.jsonl"));
    let mut f = fs::File::create(&path)?;
    let row = |id: &str, parent: Option<&str>, role: &str, body: &str| json!({"type":role,"uuid":id,"parentUuid":parent,"sessionId":session,"cwd":dir.path(),"message":{"role":role,"content":[{"type":"text","text":body}]}});
    writeln!(f, "{}", row("u", None, "user", "same"))?;
    writeln!(f, "{}", row("a", Some("u"), "assistant", "old"))?;
    let mut found = vec![];
    discover(dir.path(), &mut HashMap::new(), &mut found);
    assert_eq!(found[0]["cwd"], json!(dir.path()));
    let first = read(&path, "claude", None)?;
    assert_eq!(first.rows.len(), 2);
    write!(f, "{}", row("v", Some("a"), "user", "same"))?;
    let partial = read(&path, "claude", Some(first.mark))?;
    assert!(partial.rows.is_empty());
    writeln!(f)?;
    let more = read(&path, "claude", Some(partial.mark))?;
    assert_eq!(more.rows.len(), 1);
    assert_eq!(more.rows[0]["id"], "v");
    writeln!(f, "{}", row("b", Some("u"), "assistant", "new"))?;
    let switched = read(&path, "claude", Some(more.mark))?;
    assert!(switched.replace);
    assert_eq!(switched.rows.len(), 2);
    assert_eq!(switched.rows[1]["text"], "new");
    let again = read(&path, "claude", Some(switched.mark))?;
    assert!(again.rows.is_empty());
    writeln!(
        f,
        "{}",
        json!({"type":"system","subtype":"compact_boundary","uuid":"c","sessionId":session,"parentUuid":null,"logicalParentUuid":"b"})
    )?;
    writeln!(
        f,
        "{}",
        json!({"type":"user","isCompactSummary":true,"message":{"content":"internal summary"},"uuid":"summary","sessionId":session,"parentUuid":"c"})
    )?;
    let compact = read(&path, "claude", Some(again.mark))?;
    assert!(!compact.replace);
    assert_eq!(compact.rows.len(), 1);
    assert_eq!(compact.rows[0]["kind"], "compaction");
    let full = read(&path, "claude", None)?;
    assert_eq!(full.rows.len(), 3);
    assert_eq!(full.rows[2], compact.rows[0]);
    writeln!(f, "{}", row("bad", Some("missing"), "assistant", "broken"))?;
    assert!(read(&path, "claude", Some(compact.mark)).is_err());
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn tool_import_preserves_parameters() -> Result<()> {
    use crate::storage::Store;
    use std::io::Write;
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path())?;
    let path = dir.path().join("test.jsonl");
    let mut file = fs::File::create(&path)?;
    let row = |uuid: &str, parent: Option<&str>, role: &str, content: V| json!({"type":role,"uuid":uuid,"parentUuid":parent,"sessionId":"test","message":{"role":role,"content":content}});
    writeln!(file, "{}", row("u", None, "user", json!("check")))?;
    writeln!(
        file,
        "{}",
        row(
            "a",
            Some("u"),
            "assistant",
            json!([{"type":"tool_use","id":"r","name":"Read","input":{"file_path":"a.txt"}}])
        )
    )?;
    let first = read(&path, "claude", None)?;
    db.import("incremental", first.rows, json!(first.mark), first.replace)
        .await?;
    writeln!(
        file,
        "{}",
        row(
            "b",
            Some("a"),
            "user",
            json!([{"type":"tool_result","tool_use_id":"r","content":"done"}])
        )
    )?;
    let next = read(&path, "claude", Some(first.mark))?;
    db.import("incremental", next.rows, json!(next.mark), next.replace)
        .await?;
    let again = read(&path, "claude", Some(next.mark))?;
    assert!(again.rows.is_empty());
    let full = read(&path, "claude", None)?;
    db.import("full", full.rows, json!(full.mark), full.replace)
        .await?;
    for key in ["full", "incremental"] {
        let (rows, _, _) = db.page(key, i64::MAX).await?;
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1]["name"], "Read");
        assert_eq!(rows[1]["status"], "completed");
        assert_eq!(rows[1]["text"], "a.txt");
        assert_eq!(rows[2]["text"], "done");
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn images_keep_message_ownership() {
    let mut reader = Reader::default();
    let image = json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgo="}});
    let bad =
        json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"!"}});
    reader.claude_row(&json!({"type":"user","uuid":"u","message":{"content":[image,bad,{"type":"text","text":"check"}]}}));
    reader.claude_row(&json!({"type":"user","uuid":"r","message":{"content":[{"type":"tool_result","tool_use_id":"call","content":[image]}]}}));
    assert_eq!(reader.rows[0]["text"], "check");
    let images = reader
        .rows
        .iter()
        .filter(|v| v["kind"] == "image")
        .collect::<Vec<_>>();
    assert_eq!(images.len(), 2);
    assert_eq!(images[0]["id"], "u:image:0");
    assert_eq!(images[1]["callId"], "call");
    assert_eq!(
        images[1]["blocks"],
        json!([tedr_protocol::timeline::ContentBlock::OutputImage])
    );
}

#[cfg(test)]
#[test]
fn split_message_and_external_repeat_keep_identity() -> Result<()> {
    use std::io::Write;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("s.jsonl");
    let mut file = fs::File::create(&path)?;
    let row = |id: &str, parent: Option<&str>, role: &str, content: V| json!({"sessionId":"s","uuid":id,"parentUuid":parent,"type":role,"message":{"role":role,"id":"m","content":content}});
    writeln!(file, "{}", row("u", None, "user", json!("same")))?;
    writeln!(
        file,
        "{}",
        row(
            "a",
            Some("u"),
            "assistant",
            json!([{"type":"thinking","thinking":"visible"}])
        )
    )?;
    let first = read(&path, "claude", None)?;
    let saved = serde_json::from_value(json!(first.mark))?;
    writeln!(
        file,
        "{}",
        row(
            "b",
            Some("a"),
            "assistant",
            json!([{"type":"text","text":"answer"}])
        )
    )?;
    writeln!(
        file,
        "{}",
        row("external", Some("b"), "user", json!("same"))
    )?;
    let more = read(&path, "claude", Some(saved))?;
    assert_eq!(more.rows[0]["id"], "u:assistant:block:m:1");
    assert_eq!(more.rows[0]["turn"]["itemId"], "block:m:1");
    let full = read(&path, "claude", None)?;
    assert_eq!([first.rows, more.rows].concat(), full.rows);
    let mut mark = Mark::default();
    mark.sent("u", None);
    let local = read(&path, "claude", Some(mark))?;
    assert_eq!(local.rows.len(), 1);
    assert_eq!(local.rows[0]["id"], "external");
    Ok(())
}

#[cfg(test)]
#[test]
fn orca_interruption_requires_native_marker() {
    let mut reader = Reader::default();
    let mut row =
        json!({"type":"user","uuid":"a","message":{"content":"[Request interrupted by user]"}});
    reader.claude_row(&row);
    row["uuid"] = json!("b");
    row["interruptedMessageId"] = json!("a");
    reader.claude_row(&row);
    assert_eq!(reader.rows[0]["kind"], "user");
    assert_eq!(reader.rows[1]["kind"], "notice");
    assert_eq!(reader.mark.turn, "a");
}

fn prompt(row: &V) -> Option<String> {
    if row["type"] != "user"
        || row["isMeta"] == true
        || row["isCompactSummary"] == true
        || !text(&row["interruptedMessageId"]).trim().is_empty()
        || row["isSidechain"] == true
        || !row["sourceToolAssistantUUID"].is_null()
    {
        return None;
    }
    let blocks = &row["message"]["content"];
    if items(blocks).iter().any(|b| b["type"] == "tool_result") {
        return None;
    }
    let body = content(blocks);
    (!body.is_empty() || items(blocks).iter().any(|b| b["type"] == "image")).then_some(body)
}

pub(super) fn discover(home: &Path, seen: &mut HashMap<PathBuf, u64>, out: &mut Vec<V>) {
    #[cfg(any(test, feature = "automation"))]
    let config = home.join(".claude");
    #[cfg(not(any(test, feature = "automation")))]
    let config = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".claude"));
    let mut paths = vec![];
    files(&config.join("projects"), 1, &mut paths);
    for path in paths {
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.extension().is_none_or(|ext| ext != "jsonl") || uuid::Uuid::parse_str(id).is_err() {
            continue;
        }
        let updated = mtime(&path);
        if seen.get(&path) == Some(&updated) {
            continue;
        }
        let Ok(file) = fs::File::open(&path) else {
            continue;
        };
        let mut cwd = String::new();
        let mut title = None;
        let mut custom = None;
        for line in BufReader::new(file.take(16 << 20))
            .lines()
            .map_while(Result::ok)
        {
            let Ok(v) = serde_json::from_str::<V>(&line) else {
                continue;
            };
            if v["sessionId"] != id || v["isSidechain"] == true {
                continue;
            }
            if cwd.is_empty() {
                cwd = text(&v["cwd"]).into();
            }
            if v["type"] == "custom-title" {
                custom = v["customTitle"].as_str().map(str::to_owned);
            }
            if title.is_none() {
                title = prompt(&v);
            }
        }
        if let Some(title) = custom.or(title) {
            out.push(json!({"agent":"claude","native":id,"path":path,"cwd":cwd,"title":title.chars().take(100).collect::<String>(),"updatedAt":updated}));
            seen.insert(path, updated);
        }
    }
}

fn line(file: &mut impl BufRead, buf: &mut Vec<u8>) -> Result<bool> {
    buf.clear();
    file.take((16 << 20) + 1).read_until(b'\n', buf)?;
    ensure!(buf.len() <= 16 << 20, "Claude 历史记录过大");
    Ok(buf.last() == Some(&b'\n'))
}

impl Reader {
    pub(super) fn claude_file(&mut self, file: &mut fs::File, path: &Path) -> Result<()> {
        let session = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let mut f = BufReader::new(file);
        let mut buf = Vec::new();
        loop {
            let start = self.mark.offset;
            f.seek(SeekFrom::Start(start))?;
            let mut offset = start;
            let mut nodes = HashMap::new();
            let mut leaf = self.mark.claude_leaf.clone();
            let mut switched = false;
            while line(&mut f, &mut buf)? {
                let at = offset;
                offset += buf.len() as u64;
                let Some(v) = record_line(&buf, at)? else {
                    continue;
                };
                if v["isSidechain"] == true
                    || !matches!(
                        text(&v["type"]),
                        "user" | "assistant" | "system" | "progress" | "attachment"
                    )
                {
                    continue;
                }
                ensure!(v["sessionId"] == session, "Claude 历史会话身份不符");
                let id = text(&v["uuid"]);
                ensure!(!id.is_empty(), "Claude 历史缺少 UUID");
                let parent = match v.get("parentUuid") {
                    Some(V::Null) | None if !v["logicalParentUuid"].is_null() => {
                        let logical = text(&v["logicalParentUuid"]);
                        ensure!(!logical.is_empty(), "Claude 逻辑父节点无效");
                        Some(logical.into())
                    }
                    Some(V::Null) => None,
                    Some(V::String(s)) if !s.is_empty() => Some(s.clone()),
                    _ => anyhow::bail!("Claude 父节点无效"),
                };
                if start != 0 && (parent != leaf || self.mark.claude_leaf.as_deref() == Some(id)) {
                    switched = true;
                    break;
                }
                ensure!(
                    nodes.insert(id.to_owned(), (parent, at)).is_none(),
                    "Claude 历史 UUID 重复"
                );
                leaf = Some(id.into());
            }
            if switched {
                self.mark.rebuild();
                self.replace = true;
                continue;
            }
            let mut cursor = leaf.clone();
            let mut branch = Vec::new();
            while cursor != self.mark.claude_leaf {
                let Some((parent, at)) = cursor.and_then(|id| nodes.remove(&id)) else {
                    anyhow::bail!("Claude 历史父节点缺失或循环")
                };
                branch.push(at);
                cursor = parent;
            }
            ensure!(!self.replace || !branch.is_empty(), "Claude 历史被截断");
            for at in branch.into_iter().rev() {
                f.seek(SeekFrom::Start(at))?;
                ensure!(line(&mut f, &mut buf)?, "Claude 历史读取时发生变化");
                let v = serde_json::from_slice::<V>(&buf)?;
                self.claude_row(&v);
            }
            self.mark.claude_leaf = leaf;
            self.mark.offset = offset;
            return Ok(());
        }
    }

    fn claude_row(&mut self, v: &V) {
        let id = text(&v["uuid"]);
        if v["type"] == "user" && !text(&v["interruptedMessageId"]).trim().is_empty() {
            self.push(
                json!({"id":id,"kind":"notice","text":"已中断","turn":{"status":"interrupted"}}),
            );
            return;
        }
        if v["type"] == "system" && v["subtype"] == "compact_boundary" {
            self.push(json!(crate::providers::claude::compaction(id)));
            return;
        }
        if v["isCompactSummary"] == true {
            return;
        }
        if let Some(body) = prompt(v) {
            self.mark.claude_blocks.clear();
            self.user(id.into(), Some(id), &body);
            for (index, block) in items(&v["message"]["content"])
                .iter()
                .filter(|b| b["type"] == "image")
                .enumerate()
            {
                if let Some(uri) = crate::providers::claude::image(block) {
                    self.image(format!("{id}:image:{index}"), uri, false);
                }
            }
            return;
        }
        if v["isMeta"] == true {
            return;
        }
        let message = &v["message"];
        let mid = message["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(id);
        for b in items(&message["content"]) {
            let mut index = 0;
            if v["type"] == "assistant" {
                let next = self.mark.claude_blocks.entry(mid.into()).or_default();
                index = *next;
                *next += 1;
            }
            match text(&b["type"]) {
                ty @ ("text" | "thinking") if v["type"] == "assistant" => {
                    let body = text(&b[ty]);
                    if body.trim().is_empty() {
                        continue;
                    }
                    let kind = if ty == "text" {
                        "assistant"
                    } else {
                        "thinking"
                    };
                    let item = crate::providers::claude::block_id(mid, index);
                    let key = format!("{}:{kind}:{item}", self.mark.turn);
                    self.push(json!({"id":key,"kind":kind,"text":body,"turn":{"itemId":item}}));
                }
                "tool_use" | "tool_result" => {
                    for row in crate::providers::claude::tool(b, v) {
                        let mut entry = json!(row);
                        if row.kind == "tool" && !self.mark.own {
                            let key =
                                tedr_protocol::timeline::tool_row_id(&self.mark.turn, &row.id);
                            if b["type"] == "tool_result" {
                                if let Some(&at) = self.positions.get(&key) {
                                    self.rows[at]["status"] = entry["status"].take();
                                    continue;
                                }
                                entry["updateOnly"] = json!(true);
                            } else {
                                self.positions.insert(key, self.rows.len());
                            }
                        }
                        self.push(entry);
                    }
                }
                _ => (),
            }
        }
    }
}
