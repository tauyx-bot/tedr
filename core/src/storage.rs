use anyhow::{Result,ensure};
use rusqlite::{Connection,params,OptionalExtension};
use serde_json::{Value as V,json};
use std::{path::Path,sync::{Arc,Mutex}};

#[derive(Clone)]
pub struct Store(Arc<Mutex<Connection>>);
impl Store {
    pub fn open(root:&Path)->Result<Self>{
        std::fs::create_dir_all(root)?;
        let c=Connection::open(root.join("core.sqlite"))?;
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
          CREATE TABLE IF NOT EXISTS kv(bucket TEXT,k TEXT,v TEXT NOT NULL,PRIMARY KEY(bucket,k));
          CREATE TABLE IF NOT EXISTS messages(seq INTEGER PRIMARY KEY,session TEXT NOT NULL,id TEXT NOT NULL,body TEXT NOT NULL,UNIQUE(session,id));
          CREATE INDEX IF NOT EXISTS timeline ON messages(session,seq);")?;
        Ok(Self(Arc::new(Mutex::new(c))))
    }
    pub async fn query<T:Send+'static>(&self,f:impl FnOnce(&mut Connection)->Result<T>+Send+'static)->Result<T>{
        let db=self.0.clone();
        tokio::task::spawn_blocking(move||f(&mut *db.lock().map_err(|_|anyhow::anyhow!("storage unavailable"))?)).await?
    }
    pub async fn put(&self,bucket:&str,key:&str,value:&V)->Result<()>{
        let (b,k,v)=(bucket.to_owned(),key.to_owned(),serde_json::to_string(value)?);
        self.query(move|c|{c.execute("INSERT INTO kv VALUES (?,?,?) ON CONFLICT(bucket,k) DO UPDATE SET v=excluded.v",params![b,k,v])?;Ok(())}).await
    }
    pub async fn get(&self,bucket:&str,key:&str)->Result<V>{
        let (b,k)=(bucket.to_owned(),key.to_owned());
        self.query(move|c|{let raw:Option<String>=c.query_row("SELECT v FROM kv WHERE bucket=? AND k=?",params![b,k],|r|r.get(0)).optional()?;
            Ok(serde_json::from_str(raw.as_deref().unwrap_or("null"))?)}).await
    }
    pub async fn list(&self,bucket:&str)->Result<Vec<V>>{
        let b=bucket.to_owned();
        self.query(move|c|{let mut q=c.prepare("SELECT v FROM kv WHERE bucket=? ORDER BY rowid")?;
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
            {let mut stmt=tx.prepare_cached("INSERT INTO messages(session,id,body) VALUES(?,?,?) ON CONFLICT(session,id) DO UPDATE SET body=excluded.body")?;
            for e in entries {let id=e["id"].as_str().ok_or_else(||anyhow::anyhow!("missing id"))?;
                stmt.execute(params![key,id,e.to_string()])?;}}
            tx.commit()?;Ok(())
        }).await
    }
    pub async fn page(&self,key:&str,before:i64)->Result<(Vec<V>,i64,bool)>{
        let key=key.to_owned();
        self.query(move|c|{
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
    #[tokio::test]async fn pages_are_stable_across_edits_and_appends()->Result<()>{
        let dir=tempfile::tempdir()?;let db=Store::open(dir.path())?;
        db.upsert("a",(0..205).map(|i|json!({"id":i.to_string()})).collect()).await?;
        let (tail,cursor,more)=db.page("a",i64::MAX).await?;assert!(more);assert_eq!(tail[0]["id"],"105");
        db.upsert("a",vec![json!({"id":"205"}),json!({"id":"104","text":"edit"})]).await?;
        let (prev,_,_)=db.page("a",cursor).await?;assert_eq!(prev.last().unwrap()["text"],"edit");
        assert!(db.page("b",cursor).await?.0.is_empty());Ok(())
    }
}
