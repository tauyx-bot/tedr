use anyhow::{Result,ensure};
use rusqlite::{Connection,params,OptionalExtension};
use serde::Deserialize;
use tedr_protocol::timeline::Entry;
use serde_json::{Value as V,json};
use std::{path::Path,sync::Arc};
use tokio::sync::Mutex;
mod navigation;

fn protected(old: &V, new: &V) -> bool {
    let settled = |row:&V| Entry::terminal_status(row["turn"]["status"].as_str());
    old["kind"] == new["kind"] && old["turn"]["id"] == new["turn"]["id"] &&
        Entry::stale_snapshot(old["status"].as_str(),new["status"].as_str(),settled(old),settled(new))
}

fn preserve_links(old: &V, new: &mut V) -> Result<bool> {
    let local = old["origin"] != "native" && old["turn"]["id"].as_str().is_some_and(|s| !s.is_empty());
    if !local && old["replayed"] != true && old["linked"] != true { return Ok(false); }
    ensure!(old["kind"] == new["kind"] && old["turn"]["id"] == new["turn"]["id"]
        && old["turn"]["itemId"] == new["turn"]["itemId"] && old["callId"] == new["callId"],
        "历史消息身份冲突");
    if local || old["linked"] == true { new["linked"] = json!(true); }
    if old["replayed"] == true { new["replayed"] = json!(true); }
    Ok(old["replayed"] == true)
}

fn item_key(row: &V) -> Option<(String, String, String)> {
    let turn = row["turn"]["id"].as_str().filter(|s| !s.is_empty())?;
    let item = row["turn"]["itemId"].as_str().filter(|s| !s.is_empty())?;
    let kind = row["kind"].as_str()?;
    matches!(kind, "assistant" | "thinking" | "plan" | "user").then(|| (turn.into(), kind.into(), item.into()))
}

fn save_rows(tx: &Connection, key: &str, rows: Vec<V>, importing: bool) -> Result<Option<Vec<V>>> {
    let mut changes = (!importing || rows.len() <= 100).then(|| Vec::with_capacity(rows.len()));
    let mut lookup = tx.prepare_cached("SELECT body FROM messages WHERE session=? AND id=?")?;
    let mut stmt = tx.prepare_cached("INSERT INTO messages(session,id,body) VALUES(?,?,?) ON CONFLICT(session,id) DO UPDATE SET body=excluded.body")?;
    for mut e in rows {
        let id=e["id"].as_str().ok_or_else(||anyhow::anyhow!("missing id"))?;
        let mut update = None;
        if importing && let Some(old) = lookup.query_row(params![key,id], |r| r.get::<_,String>(0)).optional()? {
            let mut old: V = serde_json::from_str(&old)?;
            if e["updateOnly"] == true {
                if old["kind"] != "tool" || old["callId"] != e["callId"] || old["turn"]["id"] != e["turn"]["id"]
                    || old["status"] == "removed" || old["status"] == e["status"] { continue; }
                old["status"] = e["status"].clone();
                e["kind"] = json!("toolUpdate");
                e["text"] = json!("");
                update = Some(std::mem::replace(&mut e, old.clone()));
            }
            preserve_links(&old, &mut e)?;
            let id = e["id"].as_str();
            if protected(&old, &e) {continue;}
            // A terminal opener can arrive in a later batch than the rows it closes.
            let turn = &e["turn"];
            if e["kind"] == "user" && let Some(scope) = turn["id"].as_str().filter(|s| !s.is_empty())
                && let Some(status @ ("completed" | "failed" | "interrupted")) = turn["status"].as_str() {
                let mut settle = tx.prepare_cached("UPDATE messages SET body=json_set(body,
                    '$.turn.status',?4,'$.turn.durationMs',?5) WHERE session=?1
                    AND seq>(SELECT seq FROM messages WHERE session=?1 AND id=?2)
                    AND body->>'origin'='native' AND body->>'$.turn.id'=?3
                    AND body->>'$.turn.status' IS NULL")?;
                settle.execute(params![key,id,scope,status,turn["durationMs"].as_i64()])?;
                old["turn"]["status"] = json!(status);
                old["turn"]["durationMs"] = turn["durationMs"].clone();
                if old == e {
                    update = Some(json!({"kind":"turnUpdate","id":id,"text":"","turn":turn}));
                } else {
                    changes = None;
                }
            }
        }
        if e["updateOnly"] == true { continue; }
        stmt.execute(params![key,e["id"].as_str(),e.to_string()])?;
        if let Some(batch) = &mut changes { batch.push(update.unwrap_or(e)); }
    }
    Ok(changes)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReplayResult { Changed, Unchanged, Unmatched, Partial }

#[derive(Clone)]
pub struct Store {
    writer: Arc<Mutex<Connection>>,
    pages: Arc<Mutex<Connection>>,
    search: Arc<Mutex<Connection>>,
}
impl Store {
    pub fn open(root:&Path)->Result<Self>{
        std::fs::create_dir_all(root)?;
        let c=Connection::open(root.join("core.sqlite"))?;
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
          CREATE TABLE IF NOT EXISTS kv(bucket TEXT,k TEXT,v TEXT NOT NULL,PRIMARY KEY(bucket,k));
          CREATE TABLE IF NOT EXISTS messages(seq INTEGER PRIMARY KEY,session TEXT NOT NULL,id TEXT NOT NULL,body TEXT NOT NULL,UNIQUE(session,id));
          CREATE INDEX IF NOT EXISTS timeline ON messages(session,seq);
          CREATE INDEX IF NOT EXISTS linked_items ON messages(session,body->>'$.turn.id',body->>'kind',body->>'$.turn.itemId')
            WHERE body->>'linked'=1;")?;
        let reader=||Connection::open_with_flags(root.join("core.sqlite"),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map(|c|Arc::new(Mutex::new(c)));
        Ok(Self{writer:Arc::new(Mutex::new(c)),pages:reader()?,search:reader()?})
    }
    pub async fn query<T:Send+'static>(&self,f:impl FnOnce(&mut Connection)->Result<T>+Send+'static)->Result<T>{
        Self::run(&self.writer,f).await
    }
    async fn run<T:Send+'static>(conn:&Arc<Mutex<Connection>>,f:impl FnOnce(&mut Connection)->Result<T>+Send+'static)->Result<T>{
        let mut db=conn.clone().lock_owned().await;
        tokio::task::spawn_blocking(move||f(&mut db)).await?
    }
    pub async fn put(&self,bucket:&str,key:&str,value:&V)->Result<()>{
        let (b,k,v)=(bucket.to_owned(),key.to_owned(),serde_json::to_string(value)?);
        self.query(move|c|{c.execute("INSERT INTO kv VALUES (?,?,?) ON CONFLICT(bucket,k) DO UPDATE SET v=excluded.v",params![b,k,v])?;Ok(())}).await
    }
    pub async fn get(&self,bucket:&str,key:&str)->Result<V>{
        let (b,k)=(bucket.to_owned(),key.to_owned());
        Self::run(&self.pages,move|c|{let raw:Option<String>=c.query_row("SELECT v FROM kv WHERE bucket=? AND k=?",params![b,k],|r|r.get(0)).optional()?;
            Ok(serde_json::from_str(raw.as_deref().unwrap_or("null"))?)}).await
    }
    pub async fn list(&self,bucket:&str)->Result<Vec<V>>{
        let b=bucket.to_owned();
        Self::run(&self.pages,move|c|{let mut q=c.prepare("SELECT v FROM kv WHERE bucket=? ORDER BY rowid")?;
            let mut result=Vec::new();for item in q.query_map([b],|r|r.get::<_,String>(0))?{result.push(serde_json::from_str(&item?)?);}
            Ok(result)}).await
    }
    pub async fn rows(&self,bucket:&str,row:&V)->Result<V>{
        ensure!(matches!(bucket,"drafts"|"preferences"));
        if row.is_null(){return Ok(V::Array(self.list(bucket).await?))}
        let values=row.as_array().ok_or_else(||anyhow::anyhow!("invalid row"))?;
        ensure!(values.len()==3&&values.iter().all(V::is_string));
        self.put(bucket,&json!([values[0],values[1]]).to_string(),row).await?;Ok(json!([]))
    }
    pub async fn upsert(&self,key:&str,entries:Vec<V>)->Result<Vec<V>>{
        let key=key.to_owned();
        self.query(move|c|{
            let tx=c.transaction()?;
            let saved = save_rows(&tx,&key,entries,false)?.ok_or_else(|| anyhow::anyhow!("未能确认写入的消息"))?;
            tx.commit()?;Ok(saved)
        }).await
    }
    pub async fn any(&self,key:&str)->Result<bool>{
        let key=key.to_owned();
        Self::run(&self.pages,move|c|Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE session=?)",[key],|r|r.get(0))?)).await
    }
    /// Stores rows read from an Agent's own record together with how far it was read.
    pub async fn import(&self,key:&str,mut entries:Vec<V>,mark:V,replace:bool)->Result<Option<Vec<V>>>{
        let key=key.to_owned();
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
    pub(crate) async fn catch_up(&self,key:&str,entries:Vec<Entry>)->Result<ReplayResult>{
        let key=key.to_owned();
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
                        let V::Object(fields) = json!(next) else { unreachable!() };
                        let fields_out = saved.as_object_mut().unwrap();
                        fields_out.remove("blocks");
                        fields_out.extend(fields);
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
            let mut stmt = db.prepare_cached("SELECT body FROM messages WHERE session=?1 AND seq >=
                (SELECT seq FROM messages WHERE session=?1 AND id=?2) ORDER BY seq")?;
            let mut rows = stmt.query_map(params![key,source], |r| r.get::<_, String>(0))?;
            let first = rows.next().transpose()?.ok_or_else(|| anyhow::anyhow!("原消息已不可用"))?;
            let user: Entry = serde_json::from_str(&first)?;
            ensure!(user.kind == "user" && !user.removed(), "只能重新发送用户消息");
            let mut images = Vec::new();
            for row in rows {
                let entry: Entry = serde_json::from_str(&row?)?;
                if entry.turn.id != user.turn.id || entry.call_id.is_some() || entry.output_image()
                    || !matches!(entry.kind.as_str(), "image" | "attachment") { break; }
                if entry.removed() { continue; }
                let image = entry.image.filter(|s| s.starts_with("data:image/"))
                    .ok_or_else(|| anyhow::anyhow!("原附件不可用，请重新选择"))?;
                ensure!(images.len() < 10, "附件过多");
                images.push(image);
            }
            Ok((user.text, images))
        }).await
    }
    pub async fn forget(&self,key:&str)->Result<()>{
        let key=key.to_owned();
        self.query(move|c|{
            let tx=c.transaction()?;
            tx.execute("DELETE FROM messages WHERE session=?",[&key])?;
            tx.execute("DELETE FROM kv WHERE bucket IN ('sessions','native') AND k=?",[&key])?;
            tx.commit()?;Ok(())
        }).await
    }
    pub async fn page(&self,key:&str,before:i64)->Result<(Vec<V>,i64,bool)>{
        let key=key.to_owned();
        Self::run(&self.pages,move|c|{
            let mut stmt=c.prepare_cached("SELECT seq,body FROM messages WHERE session=? AND seq<? ORDER BY seq DESC LIMIT 101")?;
            let mut rows=stmt.query(params![key,before])?;
            let mut result=vec![];let mut last=before;let mut more=false;
            // Reserve room for the envelope and the in-flight reply appended by transport.
            let mut remaining = tedr_protocol::wire::MAX_PAYLOAD - (1 << 20);
            while let Some(row)=rows.next()?{
                let body = row.get_ref(1)?.as_str()?;
                if result.len() == 100 || (!result.is_empty() && body.len() + 1 > remaining) {
                    more = true;
                    break;
                }
                remaining = remaining.saturating_sub(body.len() + 1);
                last = row.get(0)?;
                result.push(serde_json::from_str(body)?);
            }
            result.reverse();Ok((result,last,more))
        }).await
    }
}

#[cfg(test)]mod tests{
    use super::*;
    use ReplayResult::*;
    #[tokio::test]
    async fn image_pages_keep_the_first_unread_row() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(dir.path())?;
        let body = "x".repeat(8 << 20);
        db.upsert("s", ["a", "b"].map(|id| json!({"id":id,"kind":"image","text":"","image":body})).to_vec()).await?;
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
        assert_eq!(db.prompt("s", "u".into()).await?, ("question".into(), vec![image.into()]));
        Ok(())
    }
    #[tokio::test]
    async fn resend_reads_only_the_original_user_group() -> Result<()> {
        use tedr_protocol::timeline::ContentBlock;
        let dir = tempfile::tempdir()?;
        let db = Store::open(dir.path())?;
        let mut user = Entry { id:"u".into(), kind:"user".into(), text:"question".into(), ..Default::default() };
        user.turn.id = "t".into();
        let image = Entry { id:"i".into(), kind:"image".into(), image:Some("data:image/png;base64,AA==".into()),
            turn:user.turn.clone(), ..Default::default() };
        let mut output = image.clone();
        output.blocks.push(ContentBlock::OutputImage);
        let mut tool = image.clone();
        tool.call_id = Some("tool".into());
        let mut other = image.clone();
        other.turn.id = "another".into();
        for excluded in [output, tool, other] {
            db.upsert("s", vec![json!(user), json!(excluded)]).await?;
            assert_eq!(db.prompt("s", "u".into()).await?, ("question".into(),vec![]));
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
        let mut row = Entry { id:"t:c".into(), kind:"tool".into(), call_id:Some("c".into()),
            status:Some("completed".into()), text:"final".into(), ..Default::default() };
        row.turn.id = "t".into();
        let db = Store::open(dir.path())?;
        let mut result = Entry { id:"t:c:result".into(), kind:"result".into(), text:"ok".into(),
            call_id:row.call_id.clone(), turn:row.turn.clone(), ..Default::default() };
        assert_eq!(db.catch_up("s", vec![row.clone(), result.clone()]).await?, Changed);
        drop(db);
        let db = Store::open(dir.path())?;
        let saved = db.page("s", i64::MAX).await?;
        row.status = Some("running".into());
        row.text = "stale".into();
        result.text = "stale".into();
        let diff = Entry { id:"t:c:diff".into(), kind:"diff".into(), ..result.clone() };
        let mut replay = vec![row, result, diff];
        assert_eq!(db.catch_up("s", replay.clone()).await?, Unchanged);
        assert_eq!(db.page("s", i64::MAX).await?, saved);
        let last_seq = || db.query(|c| Ok(c.query_row("SELECT max(seq) FROM messages WHERE session='s'",[],|r| r.get::<_,i64>(0))?));
        let before = last_seq().await?;
        let mut gap = replay.clone();
        gap.swap(1,2);
        assert_eq!(db.catch_up("s", gap).await?, Unchanged);
        assert_eq!(last_seq().await?,before,"a rejected companion must not invalidate pagination");
        let mut next = replay[..2].to_vec();
        for entry in &mut next {
            entry.turn.id = "next".into();
            entry.id = format!("next:{}", entry.kind);
            entry.text = "fresh".into();
        }
        replay.extend(next);
        assert_eq!(db.catch_up("s", replay).await?, Changed);
        let rows = db.page("s", i64::MAX).await?.0;
        assert_eq!(rows.iter().map(|e| &e["text"]).collect::<Vec<_>>(), ["final", "ok", "fresh", "fresh"]);
        Ok(())
    }
    #[tokio::test]
    async fn settled_tool_companions_survive_late_drafts_and_reopen()->Result<()> {
        use tedr_protocol::timeline::{ContentBlock,Entry,TurnStatus};
        let dir=tempfile::tempdir()?;
        let snapshot=|value:&str, status| ["diff","image","resource"].map(|kind| {
            let mut row=Entry{id:kind.into(),kind:kind.into(),call_id:Some("c".into()),..Default::default()};
            row.turn.id="t".into();
            row.turn.status=status;
            match kind {
                "diff"=>{row.name=Some("a.rs".into());row.text=value.into();}
                "image"=>row.image=Some(value.into()),
                _=>row.blocks.push(ContentBlock::Resource{name:"doc".into(),uri:format!("https://example.org/{value}")}),
            }
            row
        }).to_vec();
        let draft=snapshot("draft",None);
        let complete=snapshot("done",Some(TurnStatus::Completed));
        {
            let db=Store::open(dir.path())?;
            assert_eq!(db.catch_up("s",draft.clone()).await?,Changed);
            assert_eq!(db.catch_up("s",complete.clone()).await?,Changed);
        }
        let db=Store::open(dir.path())?;
        assert_eq!(db.catch_up("s",draft).await?,Unchanged);
        let rows=db.page("s",i64::MAX).await?.0.into_iter().map(serde_json::from_value::<Entry>).collect::<serde_json::Result<Vec<_>>>()?;
        assert_eq!(rows,complete);
        Ok(())
    }
    #[tokio::test]
    async fn rebuild_does_not_revive_a_removed_plan() -> Result<()> {
        let dir=tempfile::tempdir()?;
        let db=Store::open(dir.path())?;
        let mut row=json!({"id":"p","kind":"plan","origin":"native","status":"removed","turn":{"id":"t","itemId":"p"}});
        db.upsert("s",vec![row.clone()]).await?;
        row["status"]=json!("running");
        db.import("s",vec![row.clone()],json!({}),true).await?;
        db.import("s",vec![json!({"id":"a","origin":"native","kind":"assistant","text":"done"})],json!({}),true).await?;
        drop(db);
        let db=Store::open(dir.path())?;
        assert_eq!(db.import("s",vec![row.clone()],json!({}),false).await?,Some(vec![]));
        assert_eq!(db.page("s",i64::MAX).await?.0[0]["status"],"removed");
        row["turn"]["id"] = json!("other");
        db.import("s",vec![row],json!({}),true).await?;
        assert_eq!(db.page("s",i64::MAX).await?.0[0]["status"],"running");
        Ok(())
    }
    #[tokio::test]
    async fn empty_rebuild_keeps_the_previous_cursor() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(dir.path())?;
        let old = json!({"offset":100});
        db.import("s", vec![json!({"id":"a","origin":"native"})], old.clone(), false).await?;
        assert!(db.import("s", vec![], json!({"offset":0}), true).await.is_err());
        assert_eq!(db.get("native", "s").await?, old);
        assert!(db.any("s").await?);
        Ok(())
    }

    #[tokio::test]
    async fn local_row_id_does_not_authorize_a_different_turn() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(dir.path())?;
        let mut row = json!({"id":"live","kind":"assistant","turn":{"id":"a","itemId":"m"},"text":"mine"});
        db.upsert("s", vec![row.clone()]).await?;
        let before = db.page("s", i64::MAX).await?;
        row["origin"] = json!("native");
        row["turn"]["id"] = json!("b");
        row["text"] = json!("other");
        for replace in [false, true] {
            assert!(db.import("s", vec![row.clone()], json!({"offset":1}), replace).await.is_err());
            assert_eq!(db.page("s", i64::MAX).await?, before);
            assert!(db.get("native", "s").await?.is_null());
        }
        Ok(())
    }
    #[tokio::test]
    async fn conflicting_import_preserves_replayed_identity_and_cursor() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(dir.path())?;
        let mut row = tedr_protocol::timeline::Entry { id:"a".into(), kind:"assistant".into(), text:"saved".into(), ..Default::default() };
        row.turn.id = "turn".into();
        row.turn.item_id = Some("first".into());
        db.catch_up("s",vec![row.clone()]).await?;
        let old = json!({"offset":1});
        db.put("native","s",&old).await?;
        let before = db.page("s",i64::MAX).await?;
        row.turn.item_id = Some("other".into());
        row.text = "wrong".into();
        for replace in [false,true] {
            let mut conflict = json!(row);
            conflict["origin"] = json!("native");
            let rows = vec![json!({"id":"new","origin":"native"}),conflict];
            assert!(db.import("s",rows,json!({"offset":2}),replace).await.is_err());
            assert_eq!(db.page("s",i64::MAX).await?,before);
            assert_eq!(db.get("native","s").await?,old);
        }
        Ok(())
    }
    #[tokio::test]
    async fn rebuild_without_replay_anchor_preserves_previous_page_and_cursor() -> Result<()> {
        let root = tempfile::tempdir()?;
        let db = Store::open(root.path())?;
        let mut user = tedr_protocol::timeline::Entry {
            id:"replayed".into(),kind:"user".into(),text:"same".into(),..Default::default()
        };
        user.turn.id = "p".into();
        db.catch_up("s",vec![user]).await?;
        let before = db.page("s",i64::MAX).await?;
        let unknown = json!({"id":"cursor:1","origin":"native","kind":"user","text":"same"});
        assert!(db.import("s",vec![unknown],json!({"offset":1}),true).await.is_err());
        assert_eq!(db.page("s",i64::MAX).await?,before);
        assert!(db.get("native","s").await?.is_null());
        Ok(())
    }
    #[tokio::test]
    async fn unchanged_replay_keeps_native_tail_across_rebuild() -> Result<()> {
        use tedr_protocol::timeline::Entry;
        let dir = tempfile::tempdir()?;
        let db = Store::open(dir.path())?;
        let rows = ["user", "assistant"].map(|kind| {
            let mut e = Entry { id:kind.into(), kind:kind.into(), text:"same".into(), ..Default::default() };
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
        db.import("s", vec![native[0].clone()], json!({}), true).await?;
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
            let mut row = Entry { kind:kind.into(), id:kind.into(), text:"same".into(), ..Default::default() };
            row.turn.id = "original".into();
            row.turn.item_id = Some(row.id.clone());
            row
        });
        db.catch_up("s", vec![rows[1].clone()]).await?;
        db.upsert("s", vec![json!({"id":"local","kind":"user","text":"same"})]).await?;
        assert_eq!(db.catch_up("s", rows.to_vec()).await?, Changed);
        drop(db);
        let db = Store::open(dir.path())?;
        assert_eq!(db.catch_up("s", rows.to_vec()).await?, Unmatched);
        let saved = db.page("s",i64::MAX).await?.0;
        assert_eq!(saved.iter().map(|v|v["id"].as_str().unwrap()).collect::<Vec<_>>(), ["user","assistant","local"]);
        Ok(())
    }
    #[tokio::test]
    async fn replay_fills_gaps_without_a_matching_tail_and_rejects_reordering()->Result<()> {
        use tedr_protocol::timeline::Entry;
        let dir=tempfile::tempdir()?;
        let rows=[("q","user"),("cmd","tool"),("out","result"),("a","assistant"),("q2","user"),("a2","assistant")]
            .into_iter().map(|(id,kind)| {
                let mut row=Entry{id:id.into(),kind:kind.into(),text:"same".into(),..Default::default()};
                row.turn.id=if id.ends_with('2'){"second"}else{"first"}.into();
                row.turn.item_id=Some(id.into());
                row
            }).collect::<Vec<_>>();
        {
            let db=Store::open(dir.path())?;
            db.catch_up("s",vec![rows[0].clone(),rows[3].clone(),rows[5].clone()]).await?;
            db.upsert("s",vec![json!({"id":"local","kind":"user","text":"same"})]).await?;
            let mut reversed=rows.clone();
            reversed.swap(3,5);
            assert_eq!(db.catch_up("s",reversed).await?,Unmatched);
            assert_eq!(db.page("s",i64::MAX).await?.0.len(),4);
            let mut partial=rows.clone();
            let mut unknown=rows[0].clone();
            unknown.id="unplaced".into();
            unknown.turn.id="third".into();
            partial.push(unknown);
            assert_eq!(db.catch_up("s",partial).await?,Partial);
        }
        let db=Store::open(dir.path())?;
        assert_eq!(db.catch_up("s",rows).await?,Unmatched);
        let saved=db.page("s",i64::MAX).await?.0;
        assert_eq!(saved.iter().map(|r|r["id"].as_str().unwrap()).collect::<Vec<_>>(),
            ["q","cmd","out","a","q2","a2","local"]);
        Ok(())
    }
    #[tokio::test]
    async fn unknown_local_submission_is_not_a_replay_anchor()->Result<()>{
        let dir=tempfile::tempdir()?;
        let db=Store::open(dir.path())?;
        db.upsert("s",vec![json!({"id":"mine","kind":"user","text":"same"})]).await?;
        let input=tedr_protocol::timeline::Entry{id:"other".into(),kind:"user".into(),text:"same".into(),..Default::default()};
        assert_eq!(db.catch_up("s",vec![input]).await?,Unmatched);
        assert_eq!(db.page("s",i64::MAX).await?.0.len(),1);
        Ok(())
    }
    #[tokio::test]
    async fn replay_corrects_closed_text_and_keeps_removals_across_restart()->Result<()>{
        use tedr_protocol::timeline::{Entry,TurnStatus};
        let dir=tempfile::tempdir()?;
        let row=|id:&str,kind:&str,turn:&str,body:&str| {
            let mut e=Entry{id:id.into(),kind:kind.into(),text:body.into(),..Default::default()};
            e.turn.id=turn.into();e.turn.item_id=Some(id.into());e
        };
        let draft=vec![row("q","user","t","same"),row("p","plan","t","draft"),row("a","assistant","t","wrong long text")];
        {
            let db=Store::open(dir.path())?;
            db.catch_up("s",draft.clone()).await?;
            db.upsert("s",vec![json!({"id":"local","kind":"notice","text":"keep"})]).await?;
        }
        let db=Store::open(dir.path())?;
        let mut final_rows=draft.clone();
        final_rows[1].status=Some("removed".into());
        final_rows[2].turn.status=Some(TurnStatus::Completed);
        final_rows[2].text="done".into();
        final_rows.push(row("q2","user","u","same"));
        assert_eq!(db.catch_up("s",final_rows.clone()).await?,Changed);
        assert_eq!(db.catch_up("s",final_rows).await?,Unchanged);
        assert_eq!(db.catch_up("s",draft).await?,Unmatched);
        let rows=db.page("s",i64::MAX).await?.0;
        assert_eq!(rows.iter().map(|r|r["id"].as_str().unwrap()).collect::<Vec<_>>(),["q","p","a","local","q2"]);
        assert_eq!(rows[1]["status"],"removed");
        assert_eq!(rows[2]["text"],"done");
        Ok(())
    }
    #[tokio::test]
    async fn late_replay_extends_native_stream_without_replacing_local_tail()->Result<()>{
        let dir=tempfile::tempdir()?;
        let db=Store::open(dir.path())?;
        let mut row=tedr_protocol::timeline::Entry{id:"m".into(),kind:"assistant".into(),text:"part".into(),..Default::default()};
        row.turn.id="t".into();row.turn.item_id=Some("item".into());
        assert_eq!(db.catch_up("s",vec![row.clone()]).await?,Changed);
        db.upsert("s",vec![json!({"id":"local","text":"keep"})]).await?;
        row.text="partial".into();
        assert_eq!(db.catch_up("s",vec![row.clone()]).await?,Changed);
        assert_eq!(db.catch_up("s",vec![row.clone()]).await?,Unmatched);
        row.turn.id="other".into();row.text.push('!');
        assert_eq!(db.catch_up("s",vec![row]).await?,Unmatched);
        let rows=db.page("s",i64::MAX).await?.0;
        assert_eq!(rows.len(),2);assert_eq!(rows[0]["text"],"partial");assert_eq!(rows[1]["text"],"keep");
        Ok(())
    }
    #[tokio::test]
    async fn rebuild_joins_exact_native_item_without_crossing_turns()->Result<()>{
        let dir=tempfile::tempdir()?;
        let db=Store::open(dir.path())?;
        let row=|id,turn,body| json!({"id":id,"turn":{"id":turn,"itemId":"a"},"kind":"assistant","text":body});
        db.upsert("local:codex:test",vec![row("before","zero","first"),row("live","one","partial"),row("other","two","distinct")]).await?;
        for id in ["native:4","live","native:5"] {
            let mut native=row(id,"one","corrected");native["origin"]=json!("native");
            db.import("local:codex:test",vec![native],json!({}),true).await?;
            let page = db.page("local:codex:test", i64::MAX).await?.0;
            assert_eq!(page[1]["linked"], true, "lost submission link after {id}");
        }
        let rows=db.page("local:codex:test",i64::MAX).await?.0;
        assert_eq!(rows.len(),3);
        assert_eq!(rows[0]["text"],"first");
        assert_eq!(rows[1]["id"],"live");
        assert_eq!(rows[1]["text"],"corrected");
        assert_eq!(rows[2]["text"],"distinct");
        drop(db);
        let db = Store::open(dir.path())?;
        let mut next = row("native:5", "one", "final");
        next["origin"] = json!("native");
        let delta = db.import("local:codex:test", vec![next], json!({}), false).await?.unwrap();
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
            assert!(db.import("local:codex:test", vec![conflict.clone()], json!({"offset":9}), replace).await.is_err());
            assert_eq!(db.page("local:codex:test", i64::MAX).await?, before);
            assert_eq!(db.get("native", "local:codex:test").await?, json!({}));
        }
        Ok(())
    }
    #[tokio::test]async fn rebuild_orders_native_tools_and_keeps_local_only_records()->Result<()>{
        let dir=tempfile::tempdir()?;let db=Store::open(dir.path())?;
        db.upsert("x",vec![json!({"id":"native:1"}),json!({"id":"tool1"}),json!({"id":"native:2"}),json!({"id":"local-only"})]).await?;
        db.import("x",vec![json!({"id":"native:1"}),json!({"id":"tool1"}),json!({"id":"native:2"})],json!({"version":2}),true).await?;
        let rows=db.page("x",i64::MAX).await?.0;
        assert_eq!(rows.iter().map(|r|r["id"].as_str().unwrap()).collect::<Vec<_>>(),["native:1","tool1","native:2","local-only"]);Ok(())
    }
    #[tokio::test]async fn pages_are_stable_across_edits_and_appends()->Result<()>{
        let dir=tempfile::tempdir()?;let db=Store::open(dir.path())?;
        db.upsert("a",(0..205).map(|i|json!({"id":i.to_string()})).collect()).await?;
        let (tail,cursor,more)=db.page("a",i64::MAX).await?;assert!(more);assert_eq!(tail[0]["id"],"105");
        db.upsert("a",vec![json!({"id":"205"}),json!({"id":"104","text":"edit"})]).await?;
        let (prev,_,_)=db.page("a",cursor).await?;assert_eq!(prev.last().unwrap()["text"],"edit");
        assert!(db.page("b",cursor).await?.0.is_empty());Ok(())
    }
}
