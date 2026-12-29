use super::*;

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
        Ok(json!({
            "agent":"codex", "native":id, "source":source, "spawnParent":parents.get(&id),
            "threadSource":field("thread_source"), "parentThreadId":field("parent_thread_id"),
            "agentNickname":field("agent_nickname"), "agentRole":field("agent_role"),
            "archived":false,"cwd":field("cwd"),"title":field("title"),
            "updatedAt":r.get::<_,i64>("updated_at")?*1000,"path":field("rollout_path"),
            "settings":{"model":field("model"),"thinking":field("reasoning_effort")}
        }))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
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
