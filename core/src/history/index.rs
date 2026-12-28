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
    let mut query = db.prepare("SELECT * FROM threads ORDER BY updated_at DESC")?;
    let rows = query.query_map([], |r| {
        let field = |name: &str| r.get::<_, String>(name).ok().filter(|s| !s.is_empty());
        let id = r.get::<_, String>("id")?;
        if r.get::<_,bool>("archived")? {
            return Ok(json!({"agent":"codex","native":id,"archived":true}));
        }
        Ok(json!({"agent":"codex","native":id,"archived":false,"cwd":field("cwd"),"title":field("title"),"updatedAt":r.get::<_,i64>("updated_at")?*1000,"path":field("rollout_path"),"settings":{"model":field("model"),"thinking":field("reasoning_effort")}}))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
