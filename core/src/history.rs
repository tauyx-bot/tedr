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
    paginated: bool,
    segment: String,
    sent: Vec<Sent>,
}
#[derive(Serialize, Deserialize)]
struct Sent {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    turn: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    text: String,
}
impl Mark {
    pub fn sent(&mut self, id: &str, turn: Option<&str>, text: &str) {
        self.sent.push(Sent {
            id: id.into(),
            turn: turn.map(str::to_owned),
            text: if turn.is_some() { String::new() } else { text.trim().into() },
        });
    }
    fn user(&mut self, client: Option<&str>, body: &str) {
        let body = body.trim();
        let found = self.sent.iter().position(|s| match client {
            Some(id) => s.id == id && (!self.native_turn || s.turn.as_ref().is_none_or(|t| *t == self.turn)),
            None if self.native_turn => s.turn.as_ref() == Some(&self.turn),
            None if s.turn.is_some() || s.text.is_empty() => false,
            // Image attachments may add their own text.
            None => s.text == body || body.lines().next() == Some(s.text.as_str()),
        });
        self.own = found.is_some();
        if let Some(i) = found {
            self.sent.remove(i);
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
    let version = match agent { "codex" => 11, "pi" => 10, "cursor" => 6, _ => 3 };
    let mut input = None;
    let mut digest = Sha256::new();
    let valid=match mark.as_ref() {
        Some(m) if m.offset==0=>true,
        Some(m) if m.version == version && cursor => {
            let end: i64 = blobs(path)?.query_row("SELECT coalesce(max(rowid),0) FROM blobs", [], |r| r.get(0))?;
            m.offset <= end as u64
        }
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
    if agent == "codex" {
        // Legacy cursors stored prompt text without a native turn identity.
        for sent in &mut mark.sent {
            sent.text.clear();
        }
    }
    if !valid {mark=Mark{sent:std::mem::take(&mut mark.sent),..Default::default()};}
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
        if !self.mark.own {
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
        if !self.mark.native_turn{self.mark.turn=client.unwrap_or(&id).to_owned();}
        self.mark.user(client, body);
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
            "UserMessage" => self.user(id, it["client_id"].as_str(), &content(&it["content"])),
            "AgentMessage" => self.say(id, "assistant", content(&it["content"])),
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
            "CollabAgentToolCall" => {
                self.tool(&call, text(&it["tool"]), text(&it["prompt"]).into(), status)
            }
            _ => {}
        }
    }
    fn pi_image(&mut self,id:String,block:&V,output:bool) {
        let mime=text(&block["mimeType"]);
        let data=text(&block["data"]);
        if !matches!(mime,"image/png"|"image/jpeg"|"image/gif"|"image/webp") || data.is_empty() || data.starts_with("blob:") || data.len()>4*1024*1024 {return;}
        let mut row=json!({"id":id,"kind":"image","text":"","image":format!("data:{mime};base64,{data}")});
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
                self.user(id.clone(), None, &content(&m["content"]));
                for (n,block) in items(&m["content"]).iter().enumerate() {
                    if block["type"]=="image" {self.pi_image(format!("{id}:image:{n}"),block,false);}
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
                    match text(&b["type"]) {
                        "text" => self.say(id, "assistant", text(&b["text"]).into()),
                        "thinking" => self.say(id, "thinking", b["thinking"].as_str().unwrap_or(text(&b["text"])).into()),
                        "image" => self.pi_image(id,b,true),
                        "toolCall" => self.call(text(&b["id"]), text(&b["name"]), &b["arguments"]),
                        _ => {}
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
        let mut q=db.prepare("SELECT rowid,cast(data as blob) FROM blobs WHERE rowid>? AND length(data)<=4194304 ORDER BY rowid")?;
        let mut rows = q.query([self.mark.offset as i64])?;
        while let Some(row) = rows.next()? {
            let n = row.get::<_, i64>(0)?;
            self.mark.offset = n as u64;
            let Ok(mut raw) = row.get::<_, Vec<u8>>(1) else {
                continue;
            };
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
                    match query {
                        Some(message) => self.user(id, None, message),
                        None if body.trim_start().starts_with("<user_info>") || body.is_empty() => {}
                        None => self.user(id, None, body),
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
mod tests {
    use super::*;
    use std::io::Write;
    fn show(rows: &[V]) -> Vec<String> {
        rows.iter()
            .map(|r| format!("{}:{}", text(&r["kind"]), text(&r["text"])))
            .collect()
    }
    fn item(it: V) -> String {
        format!(
            "{}\n",
            json!({"type":"event_msg","payload":{"type":"item_completed","item":it}})
        )
    }
    #[test]
    fn packed_prefix_tracks_complete_lines_across_rewrites() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("rollout.jsonl");
        let packed = path.with_extension("jsonl.zst");
        let save = |data: &str| -> Result<()> {
            fs::write(&packed, zstd::encode_all(data.as_bytes(), 1)?)?;
            Ok(())
        };
        let user = |body: &str| format!("{}\n", json!({"type":"event_msg",
            "payload":{"type":"user_message","message":body}}));
        let first = user("first");
        let tail = user(&"x".repeat(20000));
        save(&format!("{first}{}", tail.trim_end()))?;
        let initial = read(&path, "codex", None)?;
        assert_eq!(initial.mark.offset, first.len() as u64);
        assert_eq!(show(&initial.rows), ["user:first"]);
        save(&format!("{first}{tail}"))?;
        let next = read(&path, "codex", Some(initial.mark))?;
        assert!(!next.replace);
        assert_eq!(next.rows.len(), 1);
        assert_eq!(next.rows[0]["text"], "x".repeat(20000));
        save(&format!("{}{tail}", user("other")))?;
        let changed = read(&path, "codex", Some(next.mark))?;
        assert!(changed.replace);
        assert_eq!(changed.rows[0]["text"], "other");
        let reopened = read(&path, "codex", Some(changed.mark))?;
        assert!(!reopened.replace && reopened.rows.is_empty());
        Ok(())
    }
    #[test]
    fn legacy_codex_cursor_does_not_claim_external_input_by_first_line() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("rollout.jsonl");
        let mark = serde_json::from_value(json!({"sent":[{"id":"local","text":"same"}]}))?;
        let row = json!({"type":"response_item","payload":{"type":"message","role":"user",
            "content":[{"type":"input_text","text":"same\nexternal"}]}});
        fs::write(&path, format!("{row}\n"))?;
        let news = read(&path, "codex", Some(mark))?;
        assert_eq!(show(&news.rows), ["user:same\nexternal"]);
        assert_eq!(news.mark.sent[0].id, "local");
        assert!(news.mark.sent[0].text.is_empty());
        Ok(())
    }
    #[test]
    fn codex_claims_survive_reopen_and_out_of_order_turns() -> Result<()> {
        let mut mark = Mark::default();
        for i in 0..257 {
            mark.sent(&format!("c{i}"), Some(&format!("t{i}")), "重复输入");
        }
        let saved = serde_json::to_string(&mark)?;
        assert!(!saved.contains("重复输入"));
        let mut mark: Mark = serde_json::from_str(&saved)?;
        mark.native_turn = true;
        mark.turn = "external".into();
        mark.user(None, "重复输入\n附件");
        assert!(!mark.own);
        mark.user(Some("c0"), "重复输入");
        assert!(!mark.own);
        for i in [256, 0] {
            mark.turn = format!("t{i}");
            mark.user(None, "原生包装后的输入");
            assert!(mark.own);
            mark.user(None, "重复输入");
            assert!(!mark.own);
        }
        assert_eq!(mark.sent.len(), 255);
        Ok(())
    }
    #[test]
    fn codex_command_history_preserves_argv_and_exit_status() -> Result<()> {
        let dir=tempfile::tempdir()?;
        let path=dir.path().join("rollout.jsonl");
        fs::write(&path,item(json!({"type":"CommandExecution","id":"c","command":["git","status","--short"],"exit_code":3,"status":"failed"})))?;
        let rows=read(&path,"codex",None)?.rows;
        let entry:tedr_protocol::timeline::Entry=serde_json::from_value(rows[0].clone())?;
        assert_eq!(entry.detail_text(),"git status --short");
        assert!(matches!(entry.blocks[0],tedr_protocol::timeline::ContentBlock::ToolCall{exit_code:Some(3),..}));
        Ok(())
    }
    #[test]
    fn codex_record_keeps_tools_and_skips_own_turns_and_added_context() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("rollout.jsonl");
        let raw = |role: &str, body: &str| {
            format!(
                "{}\n",
                json!({"type":"response_item","payload":{"type":"message","role":role,"content":[{"text":body}]}})
            )
        };
        let user = |id: &str, body: &str| item(json!({"type":"UserMessage","id":"u","client_id":id,"content":[{"text":body}]}));
        fs::write(
            &path,
            [
                raw("user", "<environment_context>x</environment_context>"),
                raw("user", "外部提问"),
                user("ext", "外部提问"),
                item(json!({"type":"CommandExecution","id":"c1","command":["pwsh","-Command","rg foo"],"aggregated_output":"hit","status":"failed"})),
                item(json!({"type":"FileChange","id":"f1","status":"completed","changes":{"a.rs":{"type":"update","unified_diff":"@@ -1 +1 @@\n-a\n+b"}}})),
                raw("assistant", "好了"),
                item(json!({"type":"AgentMessage","id":"m","content":[{"text":"好了"}]})),
            ]
            .concat(),
        )?;
        let first = read(&path, "codex", None)?;
        assert!(first.replace);
        assert_eq!(
            show(&first.rows),
            [
                "user:外部提问",
                "tool:rg foo",
                "result:hit",
                "tool:fileChange",
                "diff:@@ -1 +1 @@\n-a\n+b",
                "assistant:好了"
            ]
        );
        assert_eq!(first.rows[1]["status"], "failed");

        let mut mark = first.mark;
        mark.sent("mine", Some("native-turn"), "同样的话");
        let mut f = fs::File::options().append(true).open(&path)?;
        let answer = |t: &str| item(json!({"type":"AgentMessage","id":"m","content":[{"text":t}]}));
        write!(f, "{}{}", user("mine", "同样的话"), answer("tedr 已显示"))?;
        let own = read(&path, "codex", Some(mark))?;
        assert!(own.rows.is_empty() && !own.replace);
        // The rest of our turn may be flushed later, then another client continues.
        write!(f, "{}{}{}{{\"half", answer("迟到的一条"), user("other", "同样的话"), answer("外部回答"))?;
        let next = read(&path, "codex", Some(own.mark))?;
        assert_eq!(show(&next.rows), ["user:同样的话", "assistant:外部回答"]);
        let last = read(&path, "codex", Some(next.mark))?;
        assert!(last.rows.is_empty());
        // Codex packs idle records: the same content, still found and not read twice.
        let zst = dir.path().join("rollout.jsonl.zst");
        fs::write(&zst, zstd::encode_all(fs::File::open(&path)?, 0)?)?;
        drop(f);
        fs::remove_file(&path)?;
        assert!(signature(&path).is_some());
        assert_eq!(read(&path, "codex", None)?.rows.len(), 11);
        let idle = read(&path, "codex", Some(last.mark))?;
        assert!(idle.rows.is_empty() && !idle.replace);
        // A rewritten record is read again from the start.
        fs::write(&path, user("ext", "新文件"))?;
        let mark = Mark {
            offset: 1 << 20,
            ..Default::default()
        };
        assert!(read(&path, "codex", Some(mark))?.replace);
        Ok(())
    }
    #[test]
    fn old_codex_records_fall_back_to_messages() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("old.jsonl");
        let line = |role: &str, body: &str| {
            format!(
                "{}\n",
                json!({"type":"response_item","payload":{"type":"message","role":role,"content":[{"text":body}]}})
            )
        };
        fs::write(
            &path,
            line("user", "# AGENTS.md instructions for x") + &line("user", "问") + &line("assistant", "答"),
        )?;
        assert_eq!(show(&read(&path, "codex", None)?.rows), ["user:问", "assistant:答"]);
        Ok(())
    }
    #[test]
    fn pi_record_keeps_order_thinking_and_failed_tools() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("pi.jsonl");
        let line = |m: V| format!("{}\n", json!({"type":"message","message":m}));
        fs::write(
            &path,
            line(json!({"role":"user","content":[{"type":"text","text":"问"}]}))
                + &line(json!({"role":"assistant","content":[{"type":"thinking","thinking":"想"},{"type":"text","text":"先看"},{"type":"toolCall","id":"t","name":"bash","arguments":{"command":"ls"}}]}))
                + &line(json!({"role":"toolResult","toolCallId":"t","isError":true,"content":[{"type":"text","text":"无"}]})),
        )?;
        let news = read(&path, "pi", None)?;
        assert_eq!(
            show(&news.rows),
            ["user:问", "thinking:想", "assistant:先看", "tool:ls", "result:无"]
        );
        assert_eq!(news.rows[3]["status"], "failed");
        Ok(())
    }
    #[test]
    fn equal_length_replacement_invalidates_cursor() -> Result<()> {
        let root=tempfile::tempdir()?;
        for agent in ["codex","pi"] {
            let path=root.path().join(format!("{agent}.jsonl"));
            let line=|body:&str|{
                let record=if agent=="pi" {json!({"type":"message","message":{"role":"user","content":body}})} else {json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":body}]}})};
                format!("{record}\n")
            };
            let pad=line(&"x".repeat(5000));
            let record=|body|format!("{pad}{}{pad}",line(body));
            fs::write(&path,record("one"))?;
            let old=read(&path,agent,None)?;
            fs::write(&path,record("two"))?;
            let changed=read(&path,agent,Some(old.mark))?;
            assert!(changed.replace,"{agent}");
            assert_eq!(changed.rows[1]["text"],"two");
            fs::write(&path,record("two")+&line("three"))?;
            let next=read(&path,agent,Some(changed.mark))?;
            assert!(!next.replace);
            assert_eq!(next.rows.len(),1);
            assert_eq!(next.rows[0]["text"],"three");
        }
        Ok(())
    }
    #[test]
    fn partial_line_waits_and_corrupt_line_rejects_the_batch()->Result<()> {
        let root=tempfile::tempdir()?;
        for agent in ["codex","pi"] {
            let path=root.path().join(format!("{agent}.jsonl"));
            let record=if agent=="pi" {json!({"type":"message","message":{"role":"user","content":"ok"}})} else {json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":"ok"}]}})};
            let prefix=format!("{record}\n");
            fs::write(&path,format!("{prefix}{{"))?;
            let first=read(&path,agent,None)?;
            assert_eq!(first.mark.offset,prefix.len() as u64);
            fs::write(&path,format!("{prefix}{{broken\n{record}\n"))?;
            assert!(read(&path,agent,Some(first.mark)).is_err(),"{agent}");
        }
        Ok(())
    }
    #[test]
    fn cursor_index_tracks_store_and_wal_not_just_metadata() -> Result<()> {
        use std::time::Duration;
        let root=tempfile::tempdir()?;
        let base=root.path().join(".cursor");
        let acp=base.join("acp-sessions/active");
        for dir in [&acp,&base.join("chats/terminal"),&base.join("acp-sessions/empty")] {
            fs::create_dir_all(dir)?;
            fs::write(dir.join("meta.json"),json!({"cwd":root.path(),"title":"same","updatedAtMs":1,"hasConversation":!dir.ends_with("empty")}).to_string())?;
            fs::write(dir.join("store.db"),[])?;
        }
        let mut seen=HashMap::new();
        let mut scan=||discover(root.path(),&mut seen).into_iter().filter(|r|r["agent"]=="cursor").collect::<Vec<_>>();
        let first=scan();
        assert_eq!(first.len(),1);
        assert_eq!(first[0]["native"],"active");
        assert!(scan().is_empty());
        for (file,t) in [("store.db",2_000_000_000),("store.db-wal",2_000_000_001)] {
            let f=fs::File::create(acp.join(file))?;
            f.set_modified(UNIX_EPOCH+Duration::from_secs(t))?;
            drop(f);
            let changed=scan();
            assert_eq!(changed.len(),1,"{file}");
            assert_eq!(changed[0]["updatedAt"],t*1000);
            assert!(scan().is_empty());
        }
        Ok(())
    }
    #[test]
    fn cursor_record_reads_only_new_rows() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("store.db");
        let db = rusqlite::Connection::open(&path)?;
        db.execute_batch("CREATE TABLE blobs(id TEXT PRIMARY KEY,data BLOB)")?;
        let add = |v: V| {
            db.execute(
                "INSERT INTO blobs VALUES(?,?)",
                rusqlite::params![v.to_string(), v.to_string().into_bytes()],
            )
        };
        add(json!({"role":"user","content":[{"type":"text","text":"<user_info>x</user_info>"}]}))?;
        add(json!({"role":"user","content":"<transcript_location>internal transcript path</transcript_location>"}))?;
        add(json!({"role":"user","content":"<summary><user_query>old</user_query></summary>\n<transcript_location>internal</transcript_location>"}))?;
        add(json!({"role":"user","content":[{"type":"text","text":"<user_query>\n问\n</user_query>"}]}))?;
        add(json!({"role":"assistant","content":[{"type":"tool-call","toolCallId":"t","toolName":"Shell","args":{"command":"ls"}}]}))?;
        add(json!({"role":"tool","content":[{"type":"tool-result","toolCallId":"t","result":"a.txt"}]}))?;
        let news = read(&path, "cursor", None)?;
        assert_eq!(show(&news.rows), ["user:问", "tool:ls", "result:a.txt"]);
        let mut mark = news.mark;
        mark.sent("r", None, "继续");
        add(json!({"role":"user","content":"<user_query>继续\nC:/a.png</user_query>"}))?;
        add(json!({"role":"assistant","content":[{"type":"text","text":"自己的"}]}))?;
        assert!(read(&path, "cursor", Some(mark))?.rows.is_empty());
        Ok(())
    }
}
