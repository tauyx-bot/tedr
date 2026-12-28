use anyhow::{Result,ensure};
use rusqlite::{Connection,params,OptionalExtension};
use serde_json::{Value as V,json};
use std::{path::Path,sync::Arc};
use tokio::sync::Mutex;
mod navigation;

fn protected(old: &V, new: &V) -> bool {
    let terminal = |s:&V| matches!(s.as_str(),Some("completed"|"failed"|"interrupted"));
    old["kind"] == new["kind"] && old["turn"]["id"] == new["turn"]["id"] && (
        old["status"] == "removed" || (new["status"] != "removed" && (
            (terminal(&old["status"]) && new["status"] == "running") ||
            (terminal(&old["turn"]["status"]) && matches!(new["turn"]["status"].as_str(),Some("running"|"waiting")))
        )))
}

fn save_rows(tx: &Connection, key: &str, rows: Vec<V>, importing: bool) -> Result<Vec<V>> {
    let mut changes = Vec::new();
    let mut lookup = tx.prepare_cached("SELECT body FROM messages WHERE session=? AND id=?")?;
    let mut stmt = tx.prepare_cached("INSERT INTO messages(session,id,body) VALUES(?,?,?) ON CONFLICT(session,id) DO UPDATE SET body=excluded.body")?;
    for e in rows {
        let id=e["id"].as_str().ok_or_else(||anyhow::anyhow!("missing id"))?;
        if importing && let Some(old) = lookup.query_row(params![key,id], |r| r.get::<_,String>(0)).optional()?
            && protected(&serde_json::from_str(&old)?, &e) {continue;}
        stmt.execute(params![key,id,e.to_string()])?;
        if importing { changes.push(e); }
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
          CREATE INDEX IF NOT EXISTS timeline ON messages(session,seq);")?;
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
    pub async fn upsert(&self,key:&str,entries:Vec<V>)->Result<()>{
        let key=key.to_owned();
        self.query(move|c|{
            let tx=c.transaction()?;
            save_rows(&tx,&key,entries,false)?;
            tx.commit()?;Ok(())
        }).await
    }
    pub async fn any(&self,key:&str)->Result<bool>{
        let key=key.to_owned();
        Self::run(&self.pages,move|c|Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE session=?)",[key],|r|r.get(0))?)).await
    }
    /// Stores rows read from an Agent's own record together with how far it was read.
    pub async fn import(&self,key:&str,mut entries:Vec<V>,mark:V,replace:bool)->Result<Vec<V>>{
        let key=key.to_owned();
        self.query(move|c|{
            let tx=c.transaction()?;
            if replace && entries.is_empty() {
                let cached: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE session=?)", [&key], |r| r.get(0))?;
                ensure!(!cached, "原生历史重建为空，已保留本地记录");
            } else if replace {
                // Old tool IDs need their new sequence too. Keep local-only rows by
                // anchoring each to its preceding surviving item, in original order.
                let mut positions=std::collections::HashMap::new();
                let identity = |row:&V| -> Option<(String,String,String)> {
                    let turn=row["turn"]["id"].as_str().filter(|s|!s.is_empty())?;
                    let item=row["turn"]["itemId"].as_str().filter(|s|!s.is_empty())?;
                    let kind=row["kind"].as_str()?;
                    matches!(kind,"assistant"|"thinking"|"plan"|"user").then(||(turn.into(),kind.into(),item.into()))
                };
                let mut native_items=std::collections::HashMap::new();
                for (i,row) in entries.iter().enumerate() {
                    if let Some(key)=identity(row) {
                        native_items.entry(key).and_modify(|pos|*pos=None).or_insert(Some(i));
                    }
                }
                for (i,row) in entries.iter().enumerate(){positions.insert(row["id"].as_str().ok_or_else(||anyhow::anyhow!("missing history id"))?.to_owned(),i);}
                let mut local=Vec::new();
                {
                    let mut stmt=tx.prepare("SELECT id,body FROM messages WHERE session=? ORDER BY seq")?;
                    let mut rows=stmt.query([&key])?;let mut after=None;
                    while let Some(old)=rows.next()?{
                        let id:String=old.get(0)?;
                        let value:V=serde_json::from_str(&old.get::<_,String>(1)?)?;
                        if let Some(&i)=positions.get(&id) {
                            if protected(&value, &entries[i]) { entries[i] = value; }
                            after=Some(i);
                            continue;
                        }
                        if (value["origin"]!="native" || value["linked"]==true) && let Some(i)=identity(&value).and_then(|key|native_items.remove(&key)).flatten() {
                            entries[i]["id"]=json!(id);
                            if protected(&value, &entries[i]) { entries[i] = value; }
                            entries[i]["linked"]=json!(true);
                            after=Some(i);
                            continue;
                        }
                        if value["linked"]==true || (value["origin"]!="native"&&!id.starts_with("native:")&&!id.starts_with("cursor:")){local.push((after,value));}
                    }
                }
                if !local.is_empty(){
                    let mut buckets=std::collections::BTreeMap::<usize,Vec<V>>::new();
                    for (after,row) in local {buckets.entry(after.map_or(0,|i|i+1)).or_default().push(row);}
                    let mut merged=buckets.remove(&0).unwrap_or_default();
                    for (i,row) in entries.into_iter().enumerate(){merged.push(row);if let Some(saved)=buckets.remove(&(i+1)){merged.extend(saved);}}
                    entries=merged;
                }
                tx.execute("DELETE FROM messages WHERE session=?",[&key])?;
            }
            let changes = save_rows(&tx,&key,entries,true)?;
            tx.execute("INSERT INTO kv VALUES ('native',?,?) ON CONFLICT(bucket,k) DO UPDATE SET v=excluded.v",params![key,mark.to_string()])?;
            tx.commit()?;Ok(changes)
        }).await
    }
    pub(crate) async fn catch_up(&self,key:&str,entries:Vec<tedr_protocol::timeline::Entry>)->Result<ReplayResult>{
        let key=key.to_owned();
        self.query(move|c|{
            let tx=c.transaction()?;
            // Only native rows with matching ownership can prove replay order.
            let latest:Option<i64>=tx.query_row("SELECT max(seq) FROM messages WHERE session=? AND (body->>'origin'='native' OR body->>'kind' IS NOT 'notice')",[&key],|r|r.get(0))?;
            let mut boundary=latest.is_none().then_some(0);
            let mut gaps=std::collections::BTreeMap::new();
            let mut previous=None;
            let mut changed=false;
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
                    if saved["origin"]!="native" || row.turn.id.is_empty() || saved["kind"]!=row.kind
                        || saved["turn"]["id"]!=row.turn.id || saved["turn"]["itemId"]!=json!(row.turn.item_id)
                        || saved["callId"]!=json!(row.call_id) { return Ok(ReplayResult::Unmatched); }
                    if let Some((left,from))=previous {
                        if seq<=left {return Ok(ReplayResult::Unmatched);}
                        if from<i {gaps.insert(seq,from..i);}
                    }
                    previous=Some((seq,i+1));
                    if Some(seq)==latest {boundary=Some(i+1);}
                    if let Some(next)=row.reconcile_replay(&serde_json::from_value(saved.clone())?) {
                        let next=json!(next);
                        if protected(&saved,&next) { continue; }
                        saved.as_object_mut().unwrap().remove("blocks");
                        saved.as_object_mut().unwrap().extend(next.as_object().unwrap().clone());
                        update.execute(params![saved.to_string(),seq])?;
                        changed=true;
                    }
                }
            }
            let insert = |slice:&[tedr_protocol::timeline::Entry]| -> Result<bool> {
                for batch in slice.chunks(256) {
                    let rows=batch.iter().map(|row| {let mut v=json!(row);v["origin"]=json!("native");v}).collect();
                    save_rows(&tx,&key,rows,false)?;
                }
                Ok(!slice.is_empty())
            };
            // Only shift the suffix when replay proves both sides of a gap.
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
            let skipped_tail=boundary.is_none() && previous.is_some_and(|(_,end)|end<entries.len());
            Ok(match (changed,boundary) {
                (true,_) if skipped_tail=>ReplayResult::Partial,
                (true,_)=>ReplayResult::Changed,
                (false,None)=>ReplayResult::Unmatched,
                (false,Some(_))=>ReplayResult::Unchanged,
            })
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
            while let Some(row)=rows.next()?{
                if result.len()==100{more=true;break;}
                last=row.get(0)?;result.push(serde_json::from_str(&row.get::<_,String>(1)?)?);
            }
            result.reverse();Ok((result,last,more))
        }).await
    }
}

#[cfg(test)]mod tests{
    use super::*;
    use ReplayResult::*;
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
        drop(db);
        let db=Store::open(dir.path())?;
        assert!(db.import("s",vec![row],json!({}),false).await?.is_empty());
        assert_eq!(db.page("s",i64::MAX).await?.0[0]["status"],"removed");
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
        for id in ["native:4","native:5"] {
            let mut native=row(id,"one","corrected");native["origin"]=json!("native");
            db.import("local:codex:test",vec![native],json!({}),true).await?;
        }
        let rows=db.page("local:codex:test",i64::MAX).await?.0;
        assert_eq!(rows.len(),3);
        assert_eq!(rows[0]["text"],"first");
        assert_eq!(rows[1]["id"],"live");
        assert_eq!(rows[1]["text"],"corrected");
        assert_eq!(rows[2]["text"],"distinct");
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
