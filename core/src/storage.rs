use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value as V, json};
use std::{path::Path, sync::Arc};
use tedr_protocol::timeline::Entry;
use tokio::sync::Mutex;
mod navigation;

fn protected(old: &V, new: &V) -> bool {
    let settled = |row: &V| Entry::terminal_status(row["turn"]["status"].as_str());
    // A rebuilt tombstone may clear stale content without reviving the item.
    if old["status"] == "removed" && new["status"] == "removed" && new["text"] == "" {
        return false;
    }
    old["kind"] == new["kind"]
        && old["turn"]["id"] == new["turn"]["id"]
        && Entry::stale_snapshot(
            old["status"].as_str(),
            new["status"].as_str(),
            settled(old),
            settled(new),
        )
}

fn preserve_links(old: &V, new: &mut V) -> Result<bool> {
    let local =
        old["origin"] != "native" && old["turn"]["id"].as_str().is_some_and(|s| !s.is_empty());
    if !local && old["replayed"] != true && old["linked"] != true {
        return Ok(false);
    }
    ensure!(
        old["kind"] == new["kind"]
            && old["turn"]["id"] == new["turn"]["id"]
            && old["turn"]["itemId"] == new["turn"]["itemId"]
            && old["callId"] == new["callId"],
        "历史消息身份冲突"
    );
    if local || old["linked"] == true {
        new["linked"] = json!(true);
    }
    if old["replayed"] == true {
        new["replayed"] = json!(true);
    }
    Ok(old["replayed"] == true)
}

// Entry omits storage-only fields such as origin, linked and replayed.
fn overlay_entry(saved: &mut V, next: Entry) -> Result<()> {
    let (V::Object(fields), V::Object(next)) = (saved, serde_json::to_value(next)?) else {
        anyhow::bail!("invalid saved entry");
    };
    fields.remove("blocks");
    fields.extend(next);
    Ok(())
}

fn item_key(row: &V) -> Option<(String, String, String)> {
    let turn = row["turn"]["id"].as_str().filter(|s| !s.is_empty())?;
    let item = row["turn"]["itemId"].as_str().filter(|s| !s.is_empty())?;
    let kind = row["kind"].as_str()?;
    matches!(kind, "assistant" | "thinking" | "plan" | "user")
        .then(|| (turn.into(), kind.into(), item.into()))
}

fn save_rows(tx: &Connection, key: &str, rows: Vec<V>, importing: bool) -> Result<Option<Vec<V>>> {
    let mut changes = (!importing || rows.len() <= 100).then(|| Vec::with_capacity(rows.len()));
    let mut lookup = tx.prepare_cached("SELECT body FROM messages WHERE session=? AND id=?")?;
    let mut stmt = tx.prepare_cached("INSERT INTO messages(session,id,body) VALUES(?,?,?) ON CONFLICT(session,id) DO UPDATE SET body=excluded.body")?;
    for mut e in rows {
        let id = e["id"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("missing id"))?;
        let mut update = None;
        if importing
            && let Some(old) = lookup
                .query_row(params![key, id], |r| r.get::<_, String>(0))
                .optional()?
        {
            let mut old: V = serde_json::from_str(&old)?;
            if old == e {
                continue;
            }
            if e["updateOnly"] == true {
                if old["kind"] != "tool"
                    || old["callId"] != e["callId"]
                    || old["turn"]["id"] != e["turn"]["id"]
                    || old["status"] == "removed"
                    || old["status"] == e["status"]
                {
                    continue;
                }
                old["status"] = e["status"].clone();
                e["kind"] = json!("toolUpdate");
                e["text"] = json!("");
                update = Some(std::mem::replace(&mut e, old.clone()));
            }
            preserve_links(&old, &mut e)?;
            let id = e["id"].as_str();
            if protected(&old, &e) {
                continue;
            }
            // A terminal opener can arrive in a later batch than the rows it closes.
            let turn = &e["turn"];
            if e["kind"] == "user"
                && let Some(scope) = turn["id"].as_str().filter(|s| !s.is_empty())
                && let Some(status @ ("completed" | "failed" | "interrupted")) =
                    turn["status"].as_str()
            {
                let mut settle = tx.prepare_cached(
                    "UPDATE messages SET body=json_set(body,
                    '$.turn.status',?4,'$.turn.durationMs',?5) WHERE session=?1
                    AND seq>(SELECT seq FROM messages WHERE session=?1 AND id=?2)
                    AND body->>'origin'='native' AND body->>'$.turn.id'=?3
                    AND body->>'$.turn.status' IS NULL",
                )?;
                settle.execute(params![key, id, scope, status, turn["durationMs"].as_i64()])?;
                old["turn"]["status"] = json!(status);
                old["turn"]["durationMs"] = turn["durationMs"].clone();
                if old == e {
                    update = Some(json!({"kind":"turnUpdate","id":id,"text":"","turn":turn}));
                } else {
                    changes = None;
                }
            }
        }
        if e["updateOnly"] == true {
            continue;
        }
        stmt.execute(params![key, e["id"].as_str(), e.to_string()])?;
        if let Some(batch) = &mut changes {
            batch.push(update.unwrap_or(e));
        }
    }
    Ok(changes)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReplayResult {
    Changed,
    Unchanged,
    Unmatched,
    Partial,
}

#[derive(Clone)]
pub struct Store {
    writer: Arc<Mutex<Connection>>,
    pages: Arc<Mutex<Connection>>,
    search: Arc<Mutex<Connection>>,
}
impl Store {
    pub fn open(root: &Path) -> Result<Self> {
        std::fs::create_dir_all(root)?;
        let c = Connection::open(root.join("core.sqlite"))?;
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
          CREATE TABLE IF NOT EXISTS kv(bucket TEXT,k TEXT,v TEXT NOT NULL,PRIMARY KEY(bucket,k));
          CREATE TABLE IF NOT EXISTS messages(seq INTEGER PRIMARY KEY,session TEXT NOT NULL,id TEXT NOT NULL,body TEXT NOT NULL,UNIQUE(session,id));
          CREATE INDEX IF NOT EXISTS timeline ON messages(session,seq);
          CREATE INDEX IF NOT EXISTS linked_items ON messages(session,body->>'$.turn.id',body->>'kind',body->>'$.turn.itemId')
            WHERE body->>'linked'=1;")?;
        let reader = || {
            Connection::open_with_flags(
                root.join("core.sqlite"),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .map(|c| Arc::new(Mutex::new(c)))
        };
        Ok(Self {
            writer: Arc::new(Mutex::new(c)),
            pages: reader()?,
            search: reader()?,
        })
    }
    pub async fn query<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        Self::run(&self.writer, f).await
    }
    async fn run<T: Send + 'static>(
        conn: &Arc<Mutex<Connection>>,
        f: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let mut db = conn.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || f(&mut db)).await?
    }
    pub async fn put(&self, bucket: &str, key: &str, value: &V) -> Result<()> {
        let (b, k, v) = (
            bucket.to_owned(),
            key.to_owned(),
            serde_json::to_string(value)?,
        );
        self.query(move |c| {
            c.execute(
                "INSERT INTO kv VALUES (?,?,?) ON CONFLICT(bucket,k) DO UPDATE SET v=excluded.v",
                params![b, k, v],
            )?;
            Ok(())
        })
        .await
    }
    pub async fn get(&self, bucket: &str, key: &str) -> Result<V> {
        let (b, k) = (bucket.to_owned(), key.to_owned());
        Self::run(&self.pages, move |c| {
            let raw: Option<String> = c
                .query_row(
                    "SELECT v FROM kv WHERE bucket=? AND k=?",
                    params![b, k],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(serde_json::from_str(raw.as_deref().unwrap_or("null"))?)
        })
        .await
    }
    pub async fn list(&self, bucket: &str) -> Result<Vec<V>> {
        let b = bucket.to_owned();
        Self::run(&self.pages, move |c| {
            let mut q = c.prepare("SELECT v FROM kv WHERE bucket=? ORDER BY rowid")?;
            let mut result = Vec::new();
            for item in q.query_map([b], |r| r.get::<_, String>(0))? {
                result.push(serde_json::from_str(&item?)?);
            }
            Ok(result)
        })
        .await
    }
    pub async fn rows(&self, bucket: &str, row: &V) -> Result<V> {
        ensure!(matches!(bucket, "drafts" | "preferences"));
        if row.is_null() {
            return Ok(V::Array(self.list(bucket).await?));
        }
        let values = row
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("invalid row"))?;
        ensure!(values.len() == 3 && values.iter().all(V::is_string));
        self.put(bucket, &json!([values[0], values[1]]).to_string(), row)
            .await?;
        Ok(json!([]))
    }
    pub async fn upsert(&self, key: &str, entries: Vec<V>) -> Result<Vec<V>> {
        self.write_batch(key, entries, None).await
    }
    pub(crate) async fn write_batch(
        &self,
        key: &str,
        mut entries: Vec<V>,
        prior_tool: Option<Entry>,
    ) -> Result<Vec<V>> {
        let key = key.to_owned();
        self.query(move |c| {
            let tx = c.transaction()?;
            if let Some(mut tool) = prior_tool {
                let Some(body) = tx
                    .query_row(
                        "SELECT body FROM messages WHERE session=? AND id=?",
                        params![key, tool.id],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
                else {
                    return Ok(Vec::new());
                };
                let mut saved: V = serde_json::from_str(&body)?;
                let prior = Entry::deserialize(&saved)?;
                if prior.removed() || !tool.same_item(&prior) {
                    return Ok(Vec::new());
                }
                tool.inherit_tool(&prior);
                tool.turn = prior.turn;
                tool.time = prior.time;
                overlay_entry(&mut saved, tool)?;
                entries.insert(0, saved);
            }
            let saved = save_rows(&tx, &key, entries, false)?
                .ok_or_else(|| anyhow::anyhow!("未能确认写入的消息"))?;
            tx.commit()?;
            Ok(saved)
        })
        .await
    }
    pub async fn any(&self, key: &str) -> Result<bool> {
        let key = key.to_owned();
        Self::run(&self.pages, move |c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE session=?)",
                [key],
                |r| r.get(0),
            )?)
        })
        .await
    }
    /// Stores rows read from an Agent's own record together with how far it was read.
    pub async fn import(
        &self,
        key: &str,
        mut entries: Vec<V>,
        mark: V,
        replace: bool,
    ) -> Result<Option<Vec<V>>> {
        let key = key.to_owned();
        self.query(move|c|{
            let tx=c.transaction()?;
            let mut native_items = std::collections::HashMap::new();
            for (i, row) in entries.iter().enumerate() {
                if let Some(item) = item_key(row) {
                    native_items.entry(item).and_modify(|pos| *pos = None).or_insert(Some(i));
                }
            }
            if !native_items.is_empty() {
                let mut stmt = tx.prepare_cached("SELECT id FROM messages WHERE session=? AND body->>'linked'=1
                    AND body->>'$.turn.id'=? AND body->>'kind'=? AND body->>'$.turn.itemId'=? LIMIT 2")?;
                for ((turn, kind, item), pos) in &native_items {
                    let mut rows = stmt.query(params![key, turn, kind, item])?;
                    if let Some(saved) = rows.next()? {
                        let id: String = saved.get(0)?;
                        let Some(i) = *pos else { anyhow::bail!("原生消息身份不唯一，已保留原记录") };
                        ensure!(rows.next()?.is_none(), "历史消息关联不唯一，已保留原记录");
                        entries[i]["id"] = json!(id);
                    }
                }
            }
            if replace && entries.is_empty() {
                let cached: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE session=?)", [&key], |r| r.get(0))?;
                ensure!(!cached, "原生历史重建为空，已保留本地记录");
            } else if replace {
                // Old tool IDs need their new sequence too. Keep local-only rows by
                // anchoring each to its preceding surviving item, in original order.
                let mut positions=std::collections::HashMap::new();
                for (i,row) in entries.iter().enumerate() {
                    positions.insert(row["id"].as_str().ok_or_else(||anyhow::anyhow!("missing history id"))?.to_owned(),i);
                }
                let mut local = std::collections::HashMap::<usize, Vec<V>>::new();
                let mut replay_anchor = false;
                let mut replay_tail = false;
                {
                    let mut stmt=tx.prepare("SELECT id,body FROM messages WHERE session=? ORDER BY seq")?;
                    let mut rows=stmt.query([&key])?;let mut after=None;
                    while let Some(old)=rows.next()?{
                        let id:String=old.get(0)?;
                        let value:V=serde_json::from_str(&old.get::<_,String>(1)?)?;
                        let exact = positions.get(&id).copied();
                        let item = item_key(&value).and_then(|k| native_items.remove(&k)).flatten();
                        if let Some(i) = exact.or(item.filter(|_| value["origin"] != "native")) {
                            ensure!(entries[i]["id"] == id || exact.is_none(), "历史消息身份冲突");
                            replay_anchor |= preserve_links(&value, &mut entries[i])?;
                            if protected(&value, &entries[i]) { entries[i] = value; }
                            if exact.is_none() {
                                entries[i]["id"]=json!(id);
                                entries[i]["linked"]=json!(true);
                            }
                            after=Some(i);
                            continue;
                        }
                        if value["status"] == "removed" || value["replayed"] == true || value["linked"] == true
                            || (value["origin"] != "native" && !id.starts_with("native:") && !id.starts_with("cursor:")) {
                            replay_tail |= value["replayed"] == true;
                            local.entry(after.map_or(0, |i| i+1)).or_default().push(value);
                        }
                    }
                }
                if !local.is_empty(){
                    ensure!(replay_anchor || !replay_tail,
                        "无法确认重放记录与本地历史的对应关系，已保留原记录");
                    let mut merged = local.remove(&0).unwrap_or_default();
                    for (i, row) in entries.into_iter().enumerate() {
                        merged.push(row);
                        if let Some(saved) = local.remove(&(i+1)) { merged.extend(saved); }
                    }
                    entries=merged;
                }
                tx.execute("DELETE FROM messages WHERE session=?",[&key])?;
            }
            let changes = save_rows(&tx,&key,entries,true)?;
            tx.execute("INSERT INTO kv VALUES ('native',?,?) ON CONFLICT(bucket,k) DO UPDATE SET v=excluded.v",params![key,mark.to_string()])?;
            tx.commit()?;Ok(changes)
        }).await
    }
    pub(crate) async fn catch_up(&self, key: &str, entries: Vec<Entry>) -> Result<ReplayResult> {
        let key = key.to_owned();
        self.query(move|c|{
            let tx=c.transaction()?;
            // Only native rows with matching ownership can prove replay order.
            let latest:Option<i64>=tx.query_row("SELECT max(seq) FROM messages WHERE session=? AND (body->>'origin'='native' OR body->>'kind' IS NOT 'notice')",[&key],|r|r.get(0))?;
            let mut boundary=latest.is_none().then_some(0);
            let mut gaps=std::collections::BTreeMap::new();
            let mut last_anchor = None;
            let mut changed=false;
            // Replay emits the tool before its companions. Keep existing rows as
            // ordering anchors, but reject the whole stale snapshot, including gaps.
            let mut stale = std::collections::HashSet::new();
            {
                let mut lookup=tx.prepare_cached("SELECT seq,body FROM messages WHERE session=? AND id=?")?;
                let mut update=tx.prepare_cached("UPDATE messages SET body=? WHERE seq=?")?;
                let mut seen=std::collections::HashSet::new();
                for (i,row) in entries.iter().enumerate() {
                    if !seen.insert(&row.id) {return Ok(ReplayResult::Unmatched);}
                    let Some((seq,body))=lookup.query_row(params![key,row.id],|r| {
                        Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))
                    }).optional()? else {continue};
                    let mut saved:V=serde_json::from_str(&body)?;
                    if saved["origin"] != "native" || row.turn.id.is_empty() { return Ok(ReplayResult::Unmatched); }
                    let previous = Entry::deserialize(&saved)?;
                    if !row.same_item(&previous) { return Ok(ReplayResult::Unmatched); }
                    let (left, from) = last_anchor.unwrap_or((0, 0));
                    if seq <= left {return Ok(ReplayResult::Unmatched);}
                    if from < i {gaps.insert(seq,from..i);}
                    last_anchor = Some((seq, i + 1));
                    if Some(seq)==latest {boundary=Some(i+1);}
                    if let Some(call) = row.call_id.as_deref() {
                        let scope = (row.turn.id.as_str(), call);
                        if row.kind == "tool" && row.stale_replay(&previous) {
                            stale.insert(scope);
                        }
                        if stale.contains(&scope) { continue; }
                    }
                    if let Some(next) = row.reconcile_replay(&previous) {
                        overlay_entry(&mut saved, next)?;
                        changed = true;
                    } else if saved["replayed"] == true || row != &previous {
                        continue;
                    }
                    // Identical snapshots establish ownership without a visible change.
                    saved["replayed"] = json!(true);
                    update.execute(params![saved.to_string(),seq])?;
                }
            }
            let accepted = |row:&Entry| !row.call_id.as_deref()
                .is_some_and(|call| stale.contains(&(row.turn.id.as_str(), call)));
            gaps.retain(|_,range| entries[range.clone()].iter().any(accepted));
            let insert = |slice:&[Entry]| -> Result<bool> {
                let mut added = false;
                for batch in slice.chunks(256) {
                    let rows: Vec<_> = batch.iter().filter(|row| accepted(row)).map(|row| {
                        let mut v=json!(row);
                        v["origin"]=json!("native");
                        v["replayed"]=json!(true);
                        v
                    }).collect();
                    added |= !rows.is_empty();
                    save_rows(&tx,&key,rows,false)?;
                }
                Ok(added)
            };
            // Insert missing rows before their verified right anchor, including a missing prefix.
            if let Some((&first,_))=gaps.first_key_value() {
                let mut suffix=tx.prepare("SELECT seq FROM messages WHERE session=? AND seq>=? ORDER BY seq")?;
                let seqs=suffix.query_map(params![key,first],|r|r.get::<_,i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                let mut shift=tx.prepare("UPDATE messages SET seq=(SELECT max(seq)+1 FROM messages) WHERE seq=?")?;
                for seq in seqs {
                    if let Some(range)=gaps.remove(&seq) {changed |= insert(&entries[range])?;}
                    shift.execute([seq])?;
                }
            }
            if let Some(start)=boundary {changed |= insert(&entries[start..])?;}
            tx.commit()?;
            let skipped_tail=boundary.is_none() && last_anchor.is_some_and(|(_,end)|end<entries.len());
            Ok(match (changed,boundary) {
                (true,_) if skipped_tail=>ReplayResult::Partial,
                (true,_)=>ReplayResult::Changed,
                (false,None)=>ReplayResult::Unmatched,
                (false,Some(_))=>ReplayResult::Unchanged,
            })
        }).await
    }
    pub(crate) async fn prompt(&self, key: &str, source: String) -> Result<(String, Vec<String>)> {
        let key = key.to_owned();
        Self::run(&self.pages, move |db| {
            let mut stmt = db.prepare_cached(
                "SELECT body FROM messages WHERE session=?1 AND seq >=
                (SELECT seq FROM messages WHERE session=?1 AND id=?2) ORDER BY seq",
            )?;
            let mut rows = stmt.query_map(params![key, source], |r| r.get::<_, String>(0))?;
            let first = rows
                .next()
                .transpose()?
                .ok_or_else(|| anyhow::anyhow!("原消息已不可用"))?;
            let user: Entry = serde_json::from_str(&first)?;
            ensure!(
                user.kind == "user" && !user.removed(),
                "只能重新发送用户消息"
            );
            let mut images = Vec::new();
            for row in rows {
                let entry: Entry = serde_json::from_str(&row?)?;
                if entry.turn.id != user.turn.id
                    || entry.call_id.is_some()
                    || entry.output_image()
                    || !matches!(entry.kind.as_str(), "image" | "attachment")
                {
                    break;
                }
                if entry.removed() {
                    continue;
                }
                let image = entry
                    .image
                    .filter(|s| s.starts_with("data:image/"))
                    .ok_or_else(|| anyhow::anyhow!("原附件不可用，请重新选择"))?;
                ensure!(images.len() < 10, "附件过多");
                images.push(image);
            }
            Ok((user.text, images))
        })
        .await
    }
    pub async fn forget(&self, key: &str) -> Result<()> {
        let key = key.to_owned();
        self.query(move |c| {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM messages WHERE session=?", [&key])?;
            tx.execute(
                "DELETE FROM kv WHERE bucket IN ('sessions','native') AND k=?",
                [&key],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }
    pub async fn page(&self, key: &str, before: i64) -> Result<(Vec<V>, i64, bool)> {
        let key = key.to_owned();
        Self::run(&self.pages,move|c|{
            let mut stmt=c.prepare_cached("SELECT seq,body FROM messages WHERE session=? AND seq<? ORDER BY seq DESC LIMIT 2049")?;
            let mut rows=stmt.query(params![key,before])?;
            let mut result=vec![];let mut last=before;let mut more=false;
            // Reserve room for the envelope and the in-flight reply appended by transport.
            let mut remaining = tedr_protocol::wire::MAX_PAYLOAD - (1 << 20);
            // Keep ordinary pages at 100. Skip through dense tool runs in the same read.
            const READABLE: usize = 24;
            let mut readable = 0;
            while let Some(row)=rows.next()?{
                let body = row.get_ref(1)?.as_str()?;
                if result.len() == 2048 || (result.len() >= 100 && readable >= READABLE) || (!result.is_empty() && body.len() + 1 > remaining) {
                    more = true;
                    break;
                }
                remaining = remaining.saturating_sub(body.len() + 1);
                last = row.get(0)?;
                let value: V = serde_json::from_str(body)?;
                if readable < READABLE && !tedr_protocol::timeline::Entry::activity_kind(
                    value["kind"].as_str().unwrap_or_default(), value["callId"].as_str()) && value["status"] != "removed" {
                    readable += 1;
                }
                result.push(value);
            }
            result.reverse();Ok((result,last,more))
        }).await
    }
}

#[cfg(test)]
mod tests;
