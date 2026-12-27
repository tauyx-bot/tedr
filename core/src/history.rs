use crate::providers::{items,text};
use serde_json::{json,Value as V};
use std::{path::{Path,PathBuf},fs,io::{BufRead,BufReader,Read},time::UNIX_EPOCH};
use anyhow::Result;

fn files(dir:&Path,depth:usize,output:&mut Vec<PathBuf>){
    let Ok(entries)=fs::read_dir(dir) else{return};
    for f in entries.flatten(){let Ok(ty)=f.file_type() else{continue};
        if ty.is_dir()&&depth>0{files(&f.path(),depth-1,output)}else if ty.is_file(){output.push(f.path());}
    }
}
pub fn content(v:&V)->String{
    if let Some(s)=v.as_str(){return s.to_owned()}
    items(v).iter().filter_map(|b|b["text"].as_str()).collect::<Vec<_>>().join("\n")
}
pub fn discover(home:&Path)->Vec<V>{
    let mut out=vec![];
    let codex=std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(||home.join(".codex"));
    if let Ok(c)=rusqlite::Connection::open_with_flags(codex.join("state_5.sqlite"),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY){
        if let Ok(mut q)=c.prepare("SELECT id,cwd,title,updated_at*1000,rollout_path FROM threads WHERE archived=0 ORDER BY updated_at DESC"){
            if let Ok(rows)=q.query_map([],|r|Ok(json!({"agent":"codex","native":r.get::<_,String>(0)?,"cwd":r.get::<_,String>(1)?,"title":r.get::<_,String>(2)?,"updatedAt":r.get::<_,i64>(3)?,"path":r.get::<_,String>(4)?}))){out.extend(rows.flatten());}
        }
    }
    let pi=std::env::var_os("PI_CODING_AGENT_DIR").map(PathBuf::from).unwrap_or_else(||home.join(".pi/agent"));
    let mut list=vec![];files(&pi.join("sessions"),3,&mut list);
    for path in list.into_iter().filter(|p|p.extension().is_some_and(|x|x=="jsonl")){
        let Ok(f)=fs::File::open(&path) else{continue};let mut cwd=String::new();let mut title=String::new();
        for line in BufReader::new(f.take(131072)).lines().map_while(Result::ok){
            let Ok(v)=serde_json::from_str::<V>(&line)else{continue};
            match text(&v["type"]){"session"=>cwd=text(&v["cwd"]).into(),"session_info"=>title=text(&v["name"]).into(),"message" if v["message"]["role"]=="user"&&title.is_empty()=>title=content(&v["message"]["content"]),_=>{}}
        }
        if !cwd.is_empty(){out.push(json!({"agent":"pi","native":path,"path":path,"title":title.chars().take(100).collect::<String>(),"cwd":cwd,"updatedAt":mtime(&path)}));}
    }
    for dir in ["acp-sessions","chats"]{
        let mut files_found=vec![];files(&home.join(".cursor").join(dir),4,&mut files_found);
        for p in files_found.into_iter().filter(|p|p.file_name().is_some_and(|v|v=="meta.json")){
            let Some(v)=fs::read(&p).ok().and_then(|b|serde_json::from_slice::<V>(&b).ok()) else{continue};
            if v["hasConversation"]==false{continue;}
            let parent=p.parent().unwrap();let id=parent.file_name().unwrap().to_string_lossy();
            out.push(json!({"agent":"cursor","native":id,"cwd":text(&v["cwd"]),"title":text(&v["title"]),"cli":dir=="chats","path":parent.join("store.db"),"updatedAt":v["updatedAtMs"].as_u64().unwrap_or_else(||mtime(&p))}));
        }
    }
    out
}
fn mtime(path:&Path)->u64{fs::metadata(path).and_then(|v|v.modified()).ok().and_then(|v|v.duration_since(UNIX_EPOCH).ok()).map(|v|v.as_millis() as u64).unwrap_or(0)}
pub fn preview(path:&Path)->Result<Vec<V>>{
    if path.extension().is_some_and(|x|x=="db"){return cursor_preview(path);}
    let mut result=vec![];
    for (i,line) in BufReader::new(fs::File::open(path)?).lines().enumerate(){
        let Ok(v)=serde_json::from_str::<V>(&line?) else{continue};
        let m=match text(&v["type"]){"message"=>&v["message"],"response_item" if v["payload"]["type"]=="message"=>&v["payload"],_=>continue};
        let role=text(&m["role"]);if !matches!(role,"user"|"assistant"){continue;}
        let body=content(&m["content"]);if body.is_empty(){continue;}
        result.push(json!({"id":format!("native:{i}"),"kind":role,"text":body}));
    }
    Ok(result)
}

fn cursor_preview(path:&Path)->Result<Vec<V>>{
    let db=rusqlite::Connection::open_with_flags(path,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut q=db.prepare("SELECT rowid,cast(data as text) FROM blobs WHERE hex(substr(data,1,1))='7B' AND length(data)<=4194304 ORDER BY rowid")?;
    let mut rows=q.query([])?;let mut out=vec![];
    while let Some(row)=rows.next()?{
        let Ok(raw)=row.get::<_,String>(1)else{continue};let Ok(v)=serde_json::from_str::<V>(&raw)else{continue};
        let role=text(&v["role"]);if !matches!(role,"user"|"assistant"){continue;}
        let mut body=content(&v["content"]);
        if let Some((_,tail))=body.split_once("<user_query>")&&let Some((message,_))=tail.split_once("</user_query>"){body=message.trim().into();}
        if body.is_empty()||body.starts_with("<user_info>"){continue;}
        out.push(json!({"id":format!("cursor:{}",row.get::<_,i64>(0)?),"kind":role,"text":body}));
    }Ok(out)
}
