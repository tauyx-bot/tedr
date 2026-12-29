use super::*;
use tedr_protocol::timeline::TurnStatus;

// Only observe events appended during this Core lifetime. Old logs may end
// mid-turn after a crash. Never use the file timestamp as an execution signal.
#[derive(Default)]
pub(crate) struct ActivityCursor {
    offset: u64,
    turn: Option<tedr_protocol::ExternalTurn>,
}

impl ActivityCursor {
    fn advance(&mut self, path: &Path, end: u64) -> Result<()> {
        if self.offset == end {
            return Ok(());
        }
        let mut file = fs::File::open(path)?;
        file.seek(SeekFrom::Start(self.offset))?;
        let mut input = BufReader::new(file.take(end - self.offset));
        let mut line = Vec::new();
        loop {
            line.clear();
            let n = orca_lineage::rollout_line(&mut input, &mut line, orca_lineage::LINE_LIMIT)?;
            if n == 0 || line.last() != Some(&b'\n') {
                return Ok(());
            }
            self.offset += n as u64;
            if memchr::memmem::find(&line, b"event_msg").is_none() {
                continue;
            }
            let event: V = serde_json::from_slice(&line)?;
            if event["type"] != "event_msg" {
                continue;
            }
            let p = &event["payload"];
            let Some(status) = orca_codex::task_status(p) else {
                continue;
            };
            let id = p["turn_id"]
                .as_str()
                .or(p["turnId"].as_str())
                .unwrap_or_default();
            if status == TurnStatus::Running {
                if id.is_empty() || self.turn.as_ref().is_some_and(|t| t.id == id) {
                    continue;
                }
                self.turn = Some(tedr_protocol::ExternalTurn {
                    id: id.into(),
                    status,
                });
            } else if let Some(turn) = &mut self.turn
                && turn.status == TurnStatus::Running
                && (id.is_empty() || id == turn.id)
            {
                turn.status = status;
            }
        }
    }
}

pub(crate) fn observe_codex(rows: &mut [V], cursors: &mut HashMap<PathBuf, ActivityCursor>) {
    if !rows.iter().any(|r| r["agent"] == "codex") {
        return;
    }
    let mut next = HashMap::new();
    for row in rows
        .iter_mut()
        .filter(|r| r["agent"] == "codex" && r["archived"] != true)
    {
        row["externalTurn"] = V::Null;
        let Some(path) = row["path"].as_str().map(PathBuf::from) else {
            continue;
        };
        if path.extension().is_none_or(|s| s != "jsonl") {
            continue;
        }
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        let end = meta.len();
        let mut cursor = cursors.remove(&path).unwrap_or_else(|| ActivityCursor {
            offset: end,
            ..Default::default()
        });
        if end < cursor.offset || cursor.advance(&path, end).is_err() {
            cursor = ActivityCursor {
                offset: end,
                ..Default::default()
            };
        }
        if let Some(turn) = &cursor.turn {
            row["externalTurn"] = json!(turn.status);
            row["externalTurnId"] = json!(turn.id);
        }
        next.insert(path, cursor);
    }
    *cursors = next;
}

// Only an explicit native archive flag can hide a record. A failed scan changes nothing.
pub(crate) fn codex_index(home: &Path) -> Result<Vec<V>> {
    let root = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let db = rusqlite::Connection::open_with_flags(
        root.join("state_5.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    db.busy_timeout(std::time::Duration::ZERO)?;
    indexed_threads(&db)
}

fn indexed_threads(db: &rusqlite::Connection) -> Result<Vec<V>> {
    let mut parents = HashMap::<String, String>::new();
    if db.table_exists(None, "thread_spawn_edges")? {
        let mut edges =
            db.prepare("SELECT child_thread_id,parent_thread_id FROM thread_spawn_edges")?;
        for edge in edges.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
            let (child, parent) = edge?;
            parents.insert(child, parent);
        }
    }
    let mut query = db.prepare("SELECT * FROM threads ORDER BY updated_at DESC")?;
    let rows = query.query_map([], |r| {
        let field = |name: &str| r.get::<_, String>(name).ok().filter(|s| !s.is_empty());
        let id = r.get::<_, String>("id")?;
        if r.get::<_, bool>("archived")? {
            return Ok(json!({"agent":"codex","native":id,"archived":true}));
        }
        let source = field("source").map(|v| serde_json::from_str::<V>(&v).unwrap_or(V::String(v)));
        let title = field("title").as_deref().and_then(codex_title).or_else(|| {
            field("first_user_message")
                .as_deref()
                .and_then(codex_title)
                .map(|s| s.chars().take(160).collect())
        });
        Ok(json!({
            "agent":"codex", "native":id, "source":source, "spawnParent":parents.get(&id),
            "threadSource":field("thread_source"), "parentThreadId":field("parent_thread_id"),
            "agentNickname":field("agent_nickname"), "agentRole":field("agent_role"),
            "archived":false,"cwd":field("cwd"),"title":title,
            "updatedAt":r.get::<_,i64>("updated_at")?*1000,"path":field("rollout_path"),
            "settings":{"model":field("model"),"thinking":field("reasoning_effort")}
        }))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[test]
fn codex_prompt_title_repairs_existing_cache() -> Result<()> {
    use crate::runtime::Record;
    let db = rusqlite::Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE threads(id,updated_at,archived,title,first_user_message);")?;
    let broken = "# Files mentioned by the user:\n## pic.png: C:/Temp/pic.png";
    db.execute(
        "INSERT INTO threads VALUES ('a',1,0,?,?)",
        [
            broken,
            &format!("{broken}\nImage attachment: true\n## My request:\n修复标题"),
        ],
    )?;
    let row = Record::from_history(&indexed_threads(&db)?[0]);
    assert_eq!(row.view.title, "修复标题");
    let mut old = row.clone();
    old.view.title = broken.into();
    assert!(old.learn(&row, false));
    assert_eq!(old.view.title, "修复标题");
    Ok(())
}

#[test]
fn codex_children_are_learned_without_changing_the_timestamp() -> Result<()> {
    use crate::runtime::Record;
    let db = rusqlite::Connection::open_in_memory()?;
    db.execute_batch(r#"CREATE TABLE threads(id,updated_at,archived,source);
        CREATE TABLE thread_spawn_edges(child_thread_id,parent_thread_id);
        INSERT INTO threads VALUES ('a',3,0,'{"forked_from":"main"}'),('b',2,0,'cli'),('c',1,0,'{"subagent":{"thread_spawn":{"parent_thread_id":"b"}}}');
        INSERT INTO thread_spawn_edges VALUES ('b','a');"#)?;
    let rows = indexed_threads(&db)?;
    assert!(Record::from_history(&rows[0]).view.relation.is_none());
    for (i, parent) in [(1, "local:codex:a"), (2, "local:codex:b")] {
        let mut old = Record::from_history(&rows[i]);
        old.view.relation = None;
        let found = Record::from_history(&rows[i]);
        assert!(old.learn(&found, false));
        assert!(!old.learn(&found, true));
        assert_eq!(old.view.relation.unwrap().parent.as_deref(), Some(parent));
    }
    Ok(())
}
