//! Reads the records Agents keep themselves. Never writes to them.
use crate::providers::{items, text};
use crate::providers::events::{command_text, tool_input};
use anyhow::Result;
mod orca_codex;
mod orca_lineage;
mod pi_branch;
use serde::{Deserialize, Serialize};
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

/// Longest tool output kept from a record; the timeline page has to fit in one frame.
const OUTPUT: usize = 32 * 1024;

fn files(dir: &Path, depth: usize, output: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for f in entries.flatten() {
        let Ok(ty) = f.file_type() else { continue };
        if ty.is_dir() && depth > 0 {
            files(&f.path(), depth - 1, output)
        } else if ty.is_file() {
            output.push(f.path());
        }
    }
}
pub fn content(v: &V) -> String {
    if let Some(s) = v.as_str() {
        return s.to_owned();
    }
    items(v)
        .iter()
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
fn mtime(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|v| v.modified())
        .ok()
        .and_then(|v| v.duration_since(UNIX_EPOCH).ok())
        .map(|v| v.as_millis() as u64)
        .unwrap_or(0)
}

/// Lists sessions. `seen` holds file times from the last pass, so unchanged files are not reopened.
pub fn discover(home: &Path, seen: &mut HashMap<PathBuf, u64>) -> Vec<V> {
    let mut out = vec![];
    let mut fresh = |path: &Path| {
        let time = mtime(path);
        seen.insert(path.to_owned(), time) != Some(time)
    };
    let codex = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    if let Ok(c) = rusqlite::Connection::open_with_flags(
        codex.join("state_5.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) && let Ok(mut q) = c.prepare("SELECT id,cwd,title,updated_at*1000,rollout_path FROM threads WHERE archived=0 ORDER BY updated_at DESC")
        && let Ok(rows) = q.query_map([], |r| {
            Ok(json!({"agent":"codex","native":r.get::<_,String>(0)?,"cwd":r.get::<_,String>(1)?,"title":r.get::<_,String>(2)?,"updatedAt":r.get::<_,i64>(3)?,"path":r.get::<_,String>(4)?}))
        })
    {
        out.extend(rows.flatten());
    }
    // Joined part by part: Pi reports its own paths with the platform's separator.
    let pi = std::env::var_os("PI_CODING_AGENT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".pi").join("agent"));
    let mut list = vec![];
    files(&pi.join("sessions"), 3, &mut list);
    for path in list
        .into_iter()
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
    {
        if !fresh(&path) {
            continue;
        }
        let Ok(f) = fs::File::open(&path) else {
            continue;
        };
        let mut cwd = String::new();
        let mut title = String::new();
        for line in BufReader::new(f.take(131072)).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<V>(&line) else {
                continue;
            };
            match text(&v["type"]) {
                "session" => cwd = text(&v["cwd"]).into(),
                "session_info" => title = text(&v["name"]).into(),
                "message" if v["message"]["role"] == "user" && title.is_empty() => {
                    title = content(&v["message"]["content"])
                }
                _ => {}
            }
        }
        if !cwd.is_empty() {
            out.push(json!({"agent":"pi","native":path,"path":path,"title":title.chars().take(100).collect::<String>(),"cwd":cwd,"updatedAt":mtime(&path)}));
        }
    }
    {
        let mut found = vec![];
        files(&home.join(".cursor").join("acp-sessions"), 4, &mut found);
        for p in found
            .into_iter()
            .filter(|p| p.file_name().is_some_and(|v| v == "meta.json"))
        {
            let Some(parent) = p.parent() else { continue };
            let store = parent.join("store.db");
            let wal = parent.join("store.db-wal");
            let times = [(&p, mtime(&p)), (&store, mtime(&store)), (&wal, mtime(&wal))];
            if times.iter().all(|(path, time)| seen.get(*path) == Some(time)) {
                continue;
            }
            let Some(v) = fs::read(&p)
                .ok()
                .and_then(|b| serde_json::from_slice::<V>(&b).ok())
            else {
                continue;
            };
            let activity = times[1].1.max(times[2].1);
            for (path,time) in times { seen.insert(path.clone(),time); }
            if v["hasConversation"] == false {
                continue;
            }
            let id = parent.file_name().unwrap_or_default().to_string_lossy();
            let updated = if activity == 0 { v["updatedAtMs"].as_u64().unwrap_or_else(||mtime(&p)) } else { activity };
            out.push(json!({"agent":"cursor","native":id,"cwd":text(&v["cwd"]),"title":text(&v["title"]),"path":store,"updatedAt":updated}));
        }
    }
    out
}

/// Codex compresses records it has not used for a while, and unpacks them on resume.
fn packed(path: &Path) -> Option<PathBuf> {
    let mut name = path.as_os_str().to_owned();
    name.push(".zst");
    Some(PathBuf::from(name)).filter(|p| !path.exists() && p.exists())
}

/// Changes whenever the record may have grown.
pub fn signature(path: &Path) -> Option<[u64; 4]> {
    let packed = packed(path);
    let path = packed.as_deref().unwrap_or(path);
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    let wal = PathBuf::from(wal);
    let size = |p: &Path| fs::metadata(p).map(|m| m.len());
    Some([
        size(path).ok()?,
        mtime(path),
        size(&wal).unwrap_or(0),
        mtime(&wal),
    ])
}

/// How far a record was read, and which of its turns tedr already shows from its own stream.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Mark {
    /// Next unread byte, or the last row read from a Cursor database.
    offset: u64,
    checkpoint: Option<[u8;32]>,
    /// The turn being read was sent by tedr.
    own: bool,
    version:u32,
    turn:String,
    started:Option<u64>,
    native_turn:bool,
    pi_leaf: Option<String>,
    pi_tree: bool,
    pi_index: usize,
    journal: orca_codex::Journal,
    helpers: crate::providers::orca_codex_helpers::Helpers,
    paginated: bool,
    segment: String,
    sent: Vec<Sent>,
    linked: HashMap<String, String>,
    pub unmatched: bool,
}
#[derive(Serialize, Deserialize)]
struct Sent {
    id: String,
    turn: Option<String>,
    #[serde(default)]
    receipt: Option<String>,
}
impl Mark {
    pub fn sent(&mut self, id: &str, turn: Option<&str>) {
        self.sent.push(Sent { id: id.into(), turn: turn.map(str::to_owned), receipt: None });
    }
    pub fn confirm(&mut self, id: &str, receipt: String) {
        if let Some(s) = self.sent.iter_mut().find(|s| s.id == id && s.receipt.is_none()) {
            s.receipt = Some(receipt);
        }
    }
    fn rebuild(&mut self) {
        *self = Self { sent: std::mem::take(&mut self.sent), linked: std::mem::take(&mut self.linked), ..Default::default() };
    }
    fn link_key(&self, client: Option<&str>, receipt: Option<&str>) -> String {
        if self.native_turn || client.is_some() { self.turn.clone() }
        else { format!("{}:{}", self.turn, receipt.unwrap_or_default()) }
    }
    fn user(&mut self, client: Option<&str>, receipt: Option<&str>) {
        let mut matches = self.sent.iter().enumerate().filter(|(_,s)| {
            if let Some(id) = client {
                s.id == id && (!self.native_turn || s.turn.as_ref().is_none_or(|t| *t == self.turn))
            } else if self.native_turn { s.turn.as_ref() == Some(&self.turn) }
            else { receipt.is_some() && s.receipt.as_deref() == receipt }
        });
        let found = matches.next().map(|(i,_)| i).filter(|_| matches.next().is_none());
        self.own = found.is_some();
        if let Some(i) = found {
            let sent = self.sent.remove(i);
            self.linked.insert(self.link_key(client, receipt), sent.id);
            if self.sent.is_empty() { self.unmatched = false; }
        } else if !self.native_turn && client.is_none() && !self.sent.is_empty() {
            self.unmatched = true;
        }
    }
}
pub struct News {
    pub rows: Vec<V>,
    pub mark: Mark,
    /// The rows are the whole record and take the place of what was stored.
    pub replace: bool,
}

// Hash physical JSONL bytes before oversized lines are condensed. A partial
// final line belongs to the next import, even across decoder buffer boundaries.
struct JournalRead<R> {
    input: R,
    digest: Sha256,
    complete: Sha256,
}
impl<R: Read> Read for JournalRead<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.input.read(buf)?;
        let mut bytes = &buf[..n];
        if let Some(i) = bytes.iter().rposition(|b| *b == b'\n') {
            self.digest.update(&bytes[..=i]);
            self.complete = self.digest.clone();
            bytes = &bytes[i+1..];
        }
        self.digest.update(bytes);
        Ok(n)
    }
}

fn record_line(line:&[u8],offset:u64)->Result<Option<V>> {
    if line.iter().all(u8::is_ascii_whitespace) {return Ok(None);}
    serde_json::from_slice(line).map(Some).map_err(|_|anyhow::anyhow!("历史记录损坏，字节位置 {offset}"))
}

#[test]
fn preview_matches_complete_tail() -> Result<()> {
    let dir=tempfile::tempdir()?;
    let path=dir.path().join("session.jsonl");
    let mut lines=String::from("{\"type\":\"session_meta\",\"payload\":{}}\n");
    for i in 0..1200 {
        lines.push_str(&json!({"type":"event_msg","payload":{"type":"user_message","message":format!("{i} {}","a".repeat(960))}}).to_string());
        lines.push('\n');
    }
    lines.push_str("{\"partial\":");
    fs::write(&path,lines)?;
    let tail=tail_preview(&path)?;
    assert!(tail.len()>=30);
    let all=read(&path,"codex",None)?.rows;
    assert_eq!(all[all.len()-tail.len()..],tail);
    Ok(())
}

// Disposable first paint only. Never commit the partial parser's checkpoint.
pub(crate) fn tail_preview(path:&Path)->Result<Vec<V>> {
    if path.extension().is_none_or(|s|s!="jsonl") || packed(path).is_some() {return Ok(vec![]);}
    let mut file=BufReader::new(fs::File::open(path)?);
    let end=file.get_ref().metadata()?.len();
    if end<1024*1024 {return Ok(vec![]);}
    let mut header=Vec::new();
    file.by_ref().take(65536).read_until(b'\n',&mut header)?;
    let meta:V=serde_json::from_slice(&header)?;
    if meta["type"]!="session_meta" || !meta["payload"]["history_base"].is_null() {return Ok(vec![]);}
    for len in [65536,262144,1048576] {
        let start=end-len;
        file.seek(SeekFrom::Start(start))?;
        let skip=file.by_ref().take(len).skip_until(b'\n')? as u64;
        let mut reader=Reader{replace:false,mark:Default::default(),rows:vec![]};
        reader.mark.offset=start+skip;
        reader.codex_lines(file.by_ref().take(len-skip))?;
        let n=reader.rows.len();
        if n<30 && len<1048576 {continue;}
        if let Some(first)=reader.rows.iter().enumerate().skip(n.saturating_sub(100)).find(|(_,e)|e["kind"]=="user").map(|(i,_)|i) {
            return Ok(reader.rows.split_off(first));
        }
    }
    Ok(vec![])
}

/// Reads what was added since `mark`, or everything when there is none.
pub fn read(path: &Path, agent: &str, mark: Option<Mark>) -> Result<News> {
    let cursor = path.extension().is_some_and(|x| x == "db");
    let packed = packed(path);
    let mut pi = if agent == "pi" {
        Some(if let Some(archive) = &packed {
            // Pi's active branch index seeks back to selected records.
            let mut file = tempfile::tempfile()?;
            std::io::copy(&mut unpack(archive)?, &mut file)?;
            file.rewind()?;
            file
        } else { fs::File::open(path)? })
    } else { None };
    let open = || -> Result<Box<dyn Read>> {
        Ok(match &packed {
            Some(packed) => Box::new(unpack(packed)?),
            None => Box::new(fs::File::open(path)?),
        })
    };
    let version = match agent { "codex" => 13, "pi" => 12, "cursor" => 7, _ => 3 };
    let mut input = None;
    let mut digest = Sha256::new();
    let valid=match mark.as_ref() {
        Some(m) if m.offset==0=>true,
        Some(m) if m.version == version && cursor => true,
        Some(m) if m.version == version && m.checkpoint.is_some() => {
            let file: &mut dyn Read = match pi.as_mut() {
                Some(file) => file,
                None => input.insert(open()?).as_mut(),
            };
            let n = std::io::copy(&mut file.take(m.offset), &mut digest)?;
            let matches = n == m.offset && Some(digest.clone().finalize().into()) == m.checkpoint;
            if !matches { input = None; digest.reset(); }
            matches
        },
        _=>false,
    };
    let mut mark=mark.unwrap_or_default();
    if !valid { mark.rebuild(); }
    let mut reader = Reader {
        replace: !valid,
        mark,
        rows: vec![],
    };
    if agent=="codex" && reader.mark.offset==0 {
        reader.ancestors(packed.as_deref().unwrap_or(path))?;
    }
    if cursor {
        reader.cursor(path)?;
    } else if let Some(mut file) = pi {
        let start = reader.mark.offset;
        reader.pi_file(&mut file)?;
        let from = if reader.replace { digest.reset(); 0 } else { start };
        file.seek(SeekFrom::Start(from))?;
        let len = reader.mark.offset - from;
        let n = std::io::copy(&mut file.by_ref().take(len), &mut digest)?;
        anyhow::ensure!(n == len, "历史读取期间文件已截断");
        reader.mark.checkpoint = Some(digest.finalize().into());
    } else {
        let input = match input { Some(file) => file, None => open()? };
        let mut file = JournalRead { input, complete: digest.clone(), digest };
        anyhow::ensure!(agent == "codex", "未知历史格式");
        reader.codex_lines(BufReader::new(&mut file))?;
        reader.mark.checkpoint = Some(file.complete.finalize().into());
    }
    reader.mark.version=version;
    if reader.replace && reader.rows.is_empty() && reader.mark.offset>0 && cursor {anyhow::bail!("Cursor 记录中没有可识别的消息");}
    Ok(News {
        rows: reader.rows,
        mark: reader.mark,
        replace: reader.replace,
    })
}
fn unpack(path: &Path) -> Result<impl Read> {
    Ok(zstd::stream::read::Decoder::new(fs::File::open(path)?)?)
}
fn blobs(path: &Path) -> Result<rusqlite::Connection> {
    Ok(rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?)
}
fn cut(mut s: String) -> String {
    if s.len() > OUTPUT {
        s.truncate(s.floor_char_boundary(OUTPUT));
        s.push_str("\n…（输出过长，已截断）");
    }
    s
}
fn signed(sign: char, body: &str) -> String {
    body.lines()
        .map(|l| format!("{sign}{l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

struct Reader {
    rows: Vec<V>,
    mark: Mark,
    replace: bool,
}
impl Reader {
    fn push(&mut self, mut row: V) {
        if !self.mark.own || (self.mark.native_turn && row["callId"].is_string()) {
            row["origin"]=json!("native");
            if !self.mark.turn.is_empty(){
                row["turn"]["id"]=json!(self.mark.turn);
                if row["callId"].is_string() {
                    row["id"]=json!(tedr_protocol::timeline::tool_row_id(&self.mark.turn,text(&row["id"])));
                }
            }
            self.rows.push(row);
        }
    }
    fn say(&mut self, id: String, kind: &str, body: String) {
        if !body.trim().is_empty() {
            self.push(json!({"id":id,"kind":kind,"text":body}));
        }
    }
    fn user(&mut self, id: String, client: Option<&str>, body: &str) {
        self.input(id, client, body, None);
    }
    fn input(&mut self, id: String, client: Option<&str>, body: &str, receipt: Option<&str>) {
        if !self.mark.native_turn{self.mark.turn=client.unwrap_or(&id).to_owned();}
        let key = self.mark.link_key(client, receipt);
        if let Some(submission) = self.mark.linked.get(&key)
            && client.is_none_or(|c| c == submission) && !self.mark.own {
            self.mark.own = true;
            return;
        }
        self.mark.user(client, receipt);
        let body = if body.trim().is_empty() {
            "（图片）"
        } else {
            body
        };
        self.say(
            client.map_or(id, str::to_owned),
            "user",
            body.trim().to_owned(),
        );
    }
    fn tool(&mut self, call: &str, name: &str, body: String, status: &str) {
        self.tool_input(call, name, body, status, None, None);
    }
    fn tool_input(&mut self, call: &str, name: &str, body: String, status: &str, input: Option<String>, exit_code: Option<i64>) {
        let block = tedr_protocol::timeline::ContentBlock::ToolCall {
            name: name.into(), input: input.filter(|s|s != &body).map(cut), exit_code,
        };
        self.push(json!({"id":call,"callId":call,"kind":"tool","name":name,"text":cut(body),"status":status,"blocks":[block]}));
    }
    fn result(&mut self, call: &str, body: String) {
        if !body.is_empty() {
            self.push(json!({"id":format!("{call}:result"),"callId":call,"kind":"result","text":cut(body)}));
        }
    }
    fn diff(&mut self, call: &str, n: usize, path: &str, body: String) {
        self.push(json!({"id":format!("{call}:diff:{n}"),"callId":call,"kind":"diff","name":path,"text":cut(body)}));
    }

    fn codex_lines(&mut self, mut file: impl BufRead) -> Result<()> {
        let mut line = vec![];
        loop {
            line.clear();
            let n = orca_lineage::rollout_line(&mut file,&mut line,orca_lineage::LINE_LIMIT)?;
            // The writer may be in the middle of the last line.
            if n == 0 || line.last() != Some(&b'\n') {
                return Ok(());
            }
            let id = format!("native:{}", self.mark.offset);
            let record=record_line(&line,self.mark.offset)?;
            self.mark.offset += n as u64;
            if let Some(v) = record {
                self.codex(id, &v);
            }
        }
    }
    fn item(&mut self, id: String, it: &V) {
        let call = it["id"].as_str().unwrap_or(&id).to_owned();
        let status = it["status"].as_str().unwrap_or("completed");
        let lines = |v: &V| {
            items(v)
                .iter()
                .filter_map(V::as_str)
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        match text(&it["type"]) {
            "Reasoning" => {
                let summary = lines(&it["summary_text"]);
                let body = if summary.is_empty() {
                    lines(&it["raw_content"])
                } else {
                    summary
                };
                self.say(id, "thinking", body);
            }
            "Plan" | "plan" => self.say(format!("{}:plan:{call}", self.mark.turn), "plan", text(&it["text"]).into()),
            "CommandExecution" => {
                let args = items(&it["command"]);
                let command = match args {
                    [_, .., flag, script] if matches!(text(flag), "-c" | "-lc" | "-Command" | "-command" | "/c") => text(script).to_owned(),
                    _ => command_text(&it["command"]).unwrap_or_default(),
                };
                let exit = it["exit_code"].as_i64().or(it["exitCode"].as_i64());
                self.tool_input(&call, "commandExecution", command, status, None, exit);
                self.result(&call, text(&it["aggregated_output"]).into());
            }
            "FileChange" => {
                self.tool(&call, "fileChange", "fileChange".into(), status);
                for (n, (path, change)) in it["changes"].as_object().into_iter().flatten().enumerate()
                {
                    let body = match text(&change["type"]) {
                        "add" => signed('+', text(&change["content"])),
                        "delete" => signed('-', text(&change["content"])),
                        _ => text(&change["unified_diff"]).to_owned(),
                    };
                    self.diff(&call, n, path, body);
                }
            }
            "McpToolCall" => {
                self.tool(
                    &call,
                    text(&it["tool"]),
                    it["arguments"].to_string(),
                    status,
                );
                self.result(&call, content(&it["result"]["content"]));
            }
            "ImageView" => self.tool(&call, "imageView", text(&it["path"]).into(), status),
            _ => {}
        }
    }
    fn pi_image(&mut self,id:String,image:String,output:bool) {
        let mut row=json!({"id":id,"kind":"image","text":"","image":image});
        if output {row["blocks"]=json!([tedr_protocol::timeline::ContentBlock::OutputImage]);}
        self.push(row);
    }
    fn pi(&mut self, id: String, v: &V) {
        if v["type"]=="custom_message" && v["display"]==true {
            self.say(id,"notice",content(&v["content"]));
            return;
        }
        if matches!(text(&v["type"]),"compaction"|"branch_summary") {
            let kind = if v["type"] == "compaction" { "compaction" } else { "notice" };
            self.say(id,kind,text(&v["summary"]).into());
            return;
        }
        if v["type"] != "message" {
            return;
        }
        let m = &v["message"];
        match text(&m["role"]) {
            "user" => {
                let stamp = m["timestamp"].as_u64().map(|ts| format!("pi:{ts}"));
                self.input(id.clone(), None, &content(&m["content"]), stamp.as_deref());
                for (n,block) in items(&m["content"]).iter().enumerate() {
                    if let Some(("image",image))=crate::providers::pi::block(block) {self.pi_image(format!("{id}:image:{n}"),image,false);}
                }
            }
            "custom"|"hookMessage" if m["display"]==true => self.say(id.clone(),"notice",content(&m["content"])),
            "fileMention" => {
                for (n,file) in items(&m["files"]).iter().enumerate() {
                    if let Some(path)=file["path"].as_str().map(str::trim).filter(|s|!s.is_empty()) {
                        self.say(format!("{id}:mention:{n}"),"attachment",format!("@{path}"));
                    }
                }
            }
            "bashExecution"|"pythonExecution" => {
                let (name,source)=if m["role"]=="bashExecution" {("bash",text(&m["command"]))}else{("python",text(&m["code"]))};
                let exit=m["exitCode"].as_i64();
                let status=if m["cancelled"]==true {"interrupted"}else if exit.is_some_and(|code|code!=0){"failed"}else{"completed"};
                self.push(json!({"id":id,"kind":"tool","callId":id,"name":name,"text":source,"status":status,"blocks":[tedr_protocol::timeline::ContentBlock::ToolCall{name:name.into(),input:Some(source.into()),exit_code:exit}]}));
                self.result(&id,text(&m["output"]).into());
            }
            "assistant" if m["content"].is_string() => {
                self.say(id.clone(), "assistant", content(&m["content"]))
            }
            "assistant" => {
                for (n, b) in items(&m["content"]).iter().enumerate() {
                    let id = format!("{id}:{n}");
                    match crate::providers::pi::block(b) {
                        Some(("image",image)) => self.pi_image(id,image,true),
                        Some((kind,body)) => self.say(id,kind,body),
                        None if b["type"]=="toolCall" => self.call(text(&b["id"]), text(&b["name"]), &b["arguments"]),
                        None => {}
                    }
                }
            }
            "toolResult" => {
                let call = text(&m["toolCallId"]);
                if m["isError"] == true {
                    self.failed(call);
                }
                self.result(call, content(&m["content"]));
                if let Some(diff) = m["details"]["diff"].as_str() {
                    self.diff(call, 0, text(&m["details"]["path"]), diff.into());
                }
            }
            _ => {}
        }
        if m["role"]=="assistant" && m["stopReason"]=="aborted" {
            self.say(format!("{id}:aborted"),"notice","已中断".into());
        }
    }
    fn call(&mut self, call: &str, name: &str, args: &V) {
        let body = ["command", "cmd", "path", "file_path", "pattern", "query"]
            .iter()
            .find_map(|k| command_text(&args[*k]))
            .unwrap_or_else(|| args.as_str().map_or_else(||args.to_string(),str::to_owned));
        self.tool_input(call, name, body, "completed", tool_input(args), None);
    }
    fn failed(&mut self, call: &str) {
        if let Some(row) = self.rows.iter_mut().rev().find(|r| r["kind"] == "tool" && r["callId"] == call && r["turn"]["id"] == self.mark.turn) {
            row["status"] = json!("failed");
        }
    }
    fn cursor(&mut self, path: &Path) -> Result<()> {
        let db = blobs(path)?;
        let db = db.unchecked_transaction()?;
        if self.mark.offset > 0 {
            use rusqlite::OptionalExtension;
            let checkpoint = db.query_row("SELECT cast(data as blob) FROM blobs WHERE rowid=? AND length(data)<=4194304",
                [self.mark.offset as i64], |r| r.get::<_,Vec<u8>>(0)).optional()?.map(|bytes| Sha256::digest(bytes).into());
            if checkpoint.is_none() || checkpoint != self.mark.checkpoint {
                self.mark.rebuild();
                self.replace = true;
            }
        }
        let mut q=db.prepare("SELECT rowid,cast(data as blob) FROM blobs WHERE rowid>? AND length(data)<=4194304 ORDER BY rowid")?;
        let mut rows = q.query([self.mark.offset as i64])?;
        while let Some(row) = rows.next()? {
            let n = row.get::<_, i64>(0)?;
            self.mark.offset = n as u64;
            let Ok(mut raw) = row.get::<_, Vec<u8>>(1) else {
                continue;
            };
            self.mark.checkpoint = Some(Sha256::digest(&raw).into());
            if raw.starts_with(&[0x28,0xb5,0x2f,0xfd]){
                let Ok(decoder)=zstd::stream::read::Decoder::new(raw.as_slice()) else{continue};
                let mut decoded=Vec::new();
                if decoder.take(4194305).read_to_end(&mut decoded).is_err() || decoded.len()>4194304{continue;}
                raw=decoded;
            }
            let Ok(v) = serde_json::from_slice::<V>(&raw) else {
                continue;
            };
            let id = format!("cursor:{n}");
            match text(&v["role"]) {
                "user" => {
                    let body = content(&v["content"]);
                    let body = body.trim();
                    // A compacted prompt may quote earlier user_query blocks inside its summary.
                    let body = body.strip_prefix("<summary>")
                        .and_then(|s| s.rsplit_once("</summary>"))
                        .map(|(_,tail)|tail.trim_start())
                        .filter(|s|s.starts_with("<transcript_location>") && s.contains("</transcript_location>"))
                        .unwrap_or(body);
                    let body = if let Some((context, tail)) = body.strip_prefix("<transcript_location>").and_then(|s|s.split_once("</transcript_location>"))
                        && !context.is_empty() { tail.trim() } else {body};
                    let query = body
                        .split_once("<user_query>")
                        .and_then(|(_, tail)| tail.split_once("</user_query>"))
                        .map(|(message, _)| message.trim());
                    let receipt = v["promptId"].as_str().or(v["_meta"]["promptId"].as_str());
                    match query {
                        Some(message) => self.input(id, None, message, receipt),
                        None if body.trim_start().starts_with("<user_info>") || body.is_empty() => {}
                        None => self.input(id, None, body, receipt),
                    }
                }
                "assistant" if v["content"].is_string() => {
                    self.say(id, "assistant", content(&v["content"]))
                }
                "assistant" | "tool" => {
                    for (i, b) in items(&v["content"]).iter().enumerate() {
                        let id = format!("{id}:{i}");
                        let call = text(&b["toolCallId"]);
                        match text(&b["type"]) {
                            "text" => self.say(id, "assistant", text(&b["text"]).into()),
                            "reasoning" => self.say(id, "thinking", text(&b["text"]).into()),
                            "tool-call" => self.call(call, text(&b["toolName"]), &b["args"]),
                            "tool-result" => self.result(call, content(&b["result"])),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
