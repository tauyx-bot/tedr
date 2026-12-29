//! Reads the records Agents keep themselves. Never writes to them.
use crate::providers::events::{command_text, tool_call, tool_input, tool_result, tool_status};
use crate::providers::{items, text};
use anyhow::Result;
mod claude;
mod index;
mod orca_codex;
pub(crate) use index::{codex_index, observe_codex};
pub(crate) use orca_codex::codex_title;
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
pub fn discover(home: &Path, seen: &mut HashMap<PathBuf, u64>, initial: Option<Vec<V>>) -> Vec<V> {
    let mut out = initial.unwrap_or_else(|| codex_index(home).unwrap_or_default());
    claude::discover(home, seen, &mut out);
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
        let time = mtime(&path);
        if seen.get(&path) == Some(&time) {
            continue;
        }
        let Ok(f) = fs::File::open(&path) else {
            continue;
        };
        let mut cwd = String::new();
        let mut title = String::new();
        let mut input = Vec::new();
        if f.take(131072).read_to_end(&mut input).is_err() {
            continue;
        }
        for line in input.split(|b| *b == b'\n') {
            let Ok(v) = serde_json::from_slice::<V>(line) else {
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
            out.push(json!({"agent":"pi","native":path,"path":path,"title":title.chars().take(100).collect::<String>(),"cwd":cwd,"updatedAt":time}));
        }
        seen.insert(path, time);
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
            let times = [
                (&p, mtime(&p)),
                (&store, mtime(&store)),
                (&wal, mtime(&wal)),
            ];
            if times
                .iter()
                .all(|(path, time)| seen.get(*path) == Some(time))
            {
                continue;
            }
            let Some(v) = fs::read(&p)
                .ok()
                .and_then(|b| serde_json::from_slice::<V>(&b).ok())
            else {
                continue;
            };
            let activity = times[1].1.max(times[2].1);
            for (path, time) in times {
                seen.insert(path.clone(), time);
            }
            if v["hasConversation"] == false {
                continue;
            }
            let id = parent.file_name().unwrap_or_default().to_string_lossy();
            let updated = if activity == 0 {
                v["updatedAtMs"].as_u64().unwrap_or(times[0].1)
            } else {
                activity
            };
            out.push(json!({"agent":"cursor","native":id,"cwd":text(&v["cwd"]),"title":text(&v["title"]),"path":store,"updatedAt":updated}));
        }
    }
    out
}

/// Codex compresses records it has not used for a while, and unpacks them on resume.
fn packed(path: &Path) -> Option<PathBuf> {
    if path.extension().is_some_and(|ext| ext == "zst") {
        return Some(path.to_owned());
    }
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
    checkpoint: Option<[u8; 32]>,
    /// The turn being read was sent by tedr.
    own: bool,
    version: u32,
    turn: String,
    started: Option<u64>,
    native_turn: bool,
    pi_leaf: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    claude_leaf: Option<String>,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    claude_blocks: HashMap<String, u64>,
    pi_owner: Option<String>,
    pi_notify: Option<String>,
    pi_tree: bool,
    pi_index: usize,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pi_files: HashMap<String, u64>,
    journal: orca_codex::Journal,
    suspended: HashMap<String, (orca_codex::Journal, Option<u64>, bool)>,
    settled: HashMap<String, (tedr_protocol::timeline::TurnStatus, Option<u64>)>,
    helpers: crate::providers::orca_codex_helpers::Helpers,
    paginated: bool,
    segment: String,
    sent: Vec<Sent>,
    linked: HashMap<String, String>,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    cursor_media: HashMap<String, usize>,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    cursor_parts: HashMap<String, Vec<i64>>,
    pub unmatched: bool,
}
#[derive(Serialize, Deserialize)]
struct Sent {
    id: String,
    turn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pi_parent: Option<String>,
    #[serde(default)]
    receipt: Option<String>,
}
impl Mark {
    pub fn sent(&mut self, id: &str, turn: Option<&str>) {
        self.sent.push(Sent {
            id: id.into(),
            turn: turn.map(str::to_owned),
            receipt: None,
            pi_parent: self
                .pi_leaf
                .clone()
                .filter(|_| self.pi_tree && turn.is_none()),
        });
    }
    pub fn confirm(&mut self, id: &str, receipt: String) {
        if let Some(s) = self
            .sent
            .iter_mut()
            .find(|s| s.id == id && s.receipt.is_none())
        {
            s.receipt = Some(if let Some(parent) = s.pi_parent.take() {
                format!("{receipt}:{parent}")
            } else {
                receipt
            });
        }
    }
    fn rebuild(&mut self) {
        *self = Self {
            sent: std::mem::take(&mut self.sent),
            linked: std::mem::take(&mut self.linked),
            ..Default::default()
        };
    }
    fn link_key(&self, client: Option<&str>, receipt: Option<&str>) -> String {
        match client {
            Some(id)
                if self.native_turn
                    && self.linked.get(&self.turn).is_some_and(|first| first != id) =>
            {
                format!("steer:{}:{}:{id}", self.turn.len(), self.turn)
            }
            None if !self.native_turn => format!("{}:{}", self.turn, receipt.unwrap_or_default()),
            _ => self.turn.clone(),
        }
    }
    fn user(&mut self, client: Option<&str>, receipt: Option<&str>) {
        let mut matches = self.sent.iter().enumerate().filter(|(_, s)| {
            if let Some(id) = client {
                s.id == id && (!self.native_turn || s.turn.as_ref().is_none_or(|t| *t == self.turn))
            } else if self.native_turn {
                s.turn.as_ref() == Some(&self.turn)
            } else {
                s.turn.is_none() && receipt.is_some() && s.receipt.as_deref() == receipt
            }
        });
        let found = matches
            .next()
            .map(|(i, _)| i)
            .filter(|_| matches.next().is_none());
        self.own = found.is_some();
        if let Some(i) = found {
            let sent = self.sent.remove(i);
            self.linked.insert(self.link_key(client, receipt), sent.id);
            if self.sent.is_empty() {
                self.unmatched = false;
            }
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
            bytes = &bytes[i + 1..];
        }
        self.digest.update(bytes);
        Ok(n)
    }
}

fn record_line(line: &[u8], offset: u64) -> Result<Option<V>> {
    if line.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    serde_json::from_slice(line)
        .map(Some)
        .map_err(|_| anyhow::anyhow!("历史记录损坏，字节位置 {offset}"))
}

mod preview;
pub(crate) use preview::tail_preview;

/// Reads what was added since `mark`, or everything when there is none.
pub fn read(path: &Path, agent: &str, mark: Option<Mark>) -> Result<News> {
    let cursor = path.extension().is_some_and(|x| x == "db");
    let packed = packed(path);
    let mut branch = if matches!(agent, "pi" | "claude") {
        Some(if let Some(archive) = &packed {
            // Pi's active branch index seeks back to selected records.
            let mut file = tempfile::tempfile()?;
            std::io::copy(&mut unpack(archive)?, &mut file)?;
            file.rewind()?;
            file
        } else {
            fs::File::open(path)?
        })
    } else {
        None
    };
    let open = || -> Result<Box<dyn Read>> {
        Ok(match &packed {
            Some(packed) => Box::new(unpack(packed)?),
            None => Box::new(fs::File::open(path)?),
        })
    };
    let version = match agent {
        "codex" => 23,
        "pi" => 22,
        "cursor" => 18,
        "claude" => 4,
        _ => 3,
    };
    let mut input = None;
    let mut digest = Sha256::new();
    let valid = match mark.as_ref() {
        Some(m) if m.offset == 0 => true,
        Some(m) if m.version == version && cursor => true,
        Some(m) if m.version == version && m.checkpoint.is_some() => {
            let file: &mut dyn Read = match branch.as_mut() {
                Some(file) => file,
                None => input.insert(open()?).as_mut(),
            };
            let n = std::io::copy(&mut file.take(m.offset), &mut digest)?;
            let matches = n == m.offset && Some(digest.clone().finalize().into()) == m.checkpoint;
            if !matches {
                input = None;
                digest.reset();
            }
            matches
        }
        _ => false,
    };
    let mut mark = mark.unwrap_or_default();
    if !valid {
        mark.rebuild();
    }
    let mut reader = Reader {
        replace: !valid,
        mark,
        ..Default::default()
    };
    if agent == "codex" && reader.mark.offset == 0 {
        reader.ancestors(packed.as_deref().unwrap_or(path))?;
    }
    if cursor {
        reader.cursor(path)?;
    } else if let Some(mut file) = branch {
        let start = reader.mark.offset;
        if agent == "claude" {
            reader.claude_file(&mut file, path)?;
        } else {
            reader.pi_file(&mut file)?;
        }
        let from = if reader.replace {
            digest.reset();
            0
        } else {
            start
        };
        file.seek(SeekFrom::Start(from))?;
        let len = reader.mark.offset - from;
        let n = std::io::copy(&mut file.by_ref().take(len), &mut digest)?;
        anyhow::ensure!(n == len, "历史读取期间文件已截断");
        reader.mark.checkpoint = Some(digest.finalize().into());
    } else {
        let input = match input {
            Some(file) => file,
            None => open()?,
        };
        let mut file = JournalRead {
            input,
            complete: digest.clone(),
            digest,
        };
        anyhow::ensure!(agent == "codex", "未知历史格式");
        reader.codex_lines(BufReader::new(&mut file))?;
        reader.mark.checkpoint = Some(file.complete.finalize().into());
    }
    reader.mark.version = version;
    if reader.replace && reader.rows.is_empty() && reader.mark.offset > 0 && cursor {
        anyhow::bail!("Cursor 记录中没有可识别的消息");
    }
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
fn cursor_blob(raw: &[u8]) -> Option<V> {
    if !raw.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        return serde_json::from_slice(raw).ok();
    }
    let mut decoded = Vec::new();
    zstd::stream::read::Decoder::new(raw)
        .ok()?
        .take(4194305)
        .read_to_end(&mut decoded)
        .ok()?;
    if decoded.len() > 4194304 {
        return None;
    }
    serde_json::from_slice(&decoded).ok()
}
fn cursor_request(v: &V) -> Option<&str> {
    v["providerOptions"]["cursor"]["requestId"]
        .as_str()
        .filter(|s| !s.is_empty())
}

// Some Cursor versions emit no user_message_chunk. Bind only a single native
// request written between submission and completion of this ACP prompt.
pub(crate) struct CursorWindow(PathBuf, i64);
impl CursorWindow {
    pub async fn begin(path: PathBuf) -> Option<Self> {
        tokio::task::spawn_blocking(move || {
            let start = if path.try_exists().ok()? {
                blobs(&path)
                    .ok()?
                    .query_row("SELECT coalesce(max(rowid),0) FROM blobs", [], |r| r.get(0))
                    .ok()?
            } else {
                0
            };
            Some(Self(path, start))
        })
        .await
        .ok()?
    }
    pub async fn receipt(self, expected: String) -> Option<String> {
        tokio::task::spawn_blocking(move || {
            let db=blobs(&self.0).ok()?;
            let mut stmt=db.prepare("SELECT cast(data as blob) FROM blobs WHERE rowid>? AND length(data)<=4194304 ORDER BY rowid").ok()?;
            let mut rows=stmt.query([self.1]).ok()?;
            let mut found=None;
            while let Some(row)=rows.next().ok()? {
                let Some(v)=cursor_blob(row.get_ref(0).ok()?.as_blob().ok()?) else {continue};
                if v["role"]!="user" {continue;}
                let Some(request)=cursor_request(&v) else {continue};
                let body=cursor_input(&v["content"],false);
                if found.is_some() || crate::providers::cursor::visible_input(&body)!=Some(expected.trim()) {return None;}
                found=Some(request.to_owned());
            }
            found
        }).await.ok()?
    }
}
fn cursor_blocks(content: &V) -> &[V] {
    if content.is_string() {
        std::slice::from_ref(content)
    } else {
        items(content)
    }
}
fn cursor_input(content: &V, named: bool) -> String {
    cursor_blocks(content)
        .iter()
        .filter_map(|b| {
            b.as_str()
                .or_else(|| crate::providers::cursor::user_text(b))
        })
        .collect::<Vec<_>>()
        .join(if named { "" } else { "\n" })
}
fn cursor_prose(block: &V) -> Option<(&'static str, &str)> {
    if let Some(s) = block.as_str() {
        return Some(("assistant", s));
    }
    match text(&block["type"]) {
        "text" => Some(("assistant", text(&block["text"]))),
        "reasoning" => Some(("thinking", text(&block["text"]))),
        "resource" => Some(("assistant", block["resource"]["text"].as_str()?)),
        _ => None,
    }
}
pub(crate) fn cut(mut s: String) -> String {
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

#[derive(Default)]
struct Reader {
    positions: HashMap<String, usize>,
    rows: Vec<V>,
    mark: Mark,
    replace: bool,
}
impl Reader {
    fn push(&mut self, mut row: V) {
        if !self.mark.own || (self.mark.native_turn && row["callId"].is_string()) {
            row["origin"] = json!("native");
            if !self.mark.turn.is_empty() {
                row["turn"]["id"] = json!(self.mark.turn);
                if row["callId"].is_string() {
                    row["id"] = json!(tedr_protocol::timeline::tool_row_id(
                        &self.mark.turn,
                        text(&row["id"])
                    ));
                }
                if self.mark.native_turn
                    && (row["callId"].is_string()
                        || matches!(text(&row["kind"]), "plan" | "thinking"))
                {
                    return self.codex_snapshot(row);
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
    fn begin_input(&mut self, id: &str, client: Option<&str>, receipt: Option<&str>) {
        if !self.mark.native_turn {
            self.mark.turn = client.unwrap_or(id).to_owned();
        }
        let key = self.mark.link_key(client, receipt);
        if let Some(submission) = self.mark.linked.get(&key)
            && client.is_none_or(|c| c == submission)
            && (client.is_some() || !self.mark.own)
        {
            self.mark.own = true;
            return;
        }
        self.mark.user(client, receipt);
    }
    fn input(&mut self, id: String, client: Option<&str>, body: &str, receipt: Option<&str>) {
        self.begin_input(&id, client, receipt);
        let id = client.map_or(id, str::to_owned);
        self.push(json!({"id":id,"kind":"user","text":body.trim()}));
    }
    fn tool(&mut self, call: &str, name: &str, body: String, status: &str, input: Option<String>) {
        self.push(json!(tool_call(
            call,
            name,
            cut(body),
            status,
            input.map(cut),
            None
        )));
    }
    fn result(&mut self, call: &str, body: String) {
        if let Some(row) = tool_result(call, cut(body)) {
            self.push(json!(row));
        }
    }
    fn diff(&mut self, call: &str, n: usize, path: &str, body: String) {
        self.push(json!({"id":format!("{call}:diff:{n}"),"callId":call,"kind":"diff","name":path,"text":cut(body)}));
    }

    fn codex_lines(&mut self, mut file: impl BufRead) -> Result<()> {
        let mut line = vec![];
        loop {
            line.clear();
            let n = orca_lineage::rollout_line(&mut file, &mut line, orca_lineage::LINE_LIMIT)?;
            // The writer may be in the middle of the last line.
            if n == 0 || line.last() != Some(&b'\n') {
                return Ok(());
            }
            let id = format!("native:{}", self.mark.offset);
            let record = record_line(&line, self.mark.offset)?;
            self.mark.offset += n as u64;
            if let Some(v) = record {
                self.codex(id, &v);
            }
        }
    }
    fn item(&mut self, id: String, it: &V) {
        let call = it["id"].as_str().unwrap_or(&id).to_owned();
        let status = it["status"].as_str().unwrap_or("completed");
        match text(&it["type"]) {
            "Reasoning" | "reasoning" | "Plan" | "plan" => {
                let (id, kind, body) = if matches!(text(&it["type"]), "Plan" | "plan") {
                    (
                        format!("{}:plan:{call}", self.mark.turn),
                        "plan",
                        text(&it["text"]).to_owned(),
                    )
                } else {
                    (id, "thinking", crate::providers::codex::reasoning(it))
                };
                if !body.trim().is_empty() {
                    self.push(json!({"id":id,"kind":kind,"text":body,"turn":{"itemId":it["id"].as_str()}}));
                } else if kind == "plan"
                    && status == "completed"
                    && it["text"] == ""
                    && it["id"].is_string()
                {
                    self.push(json!({"id":id,"kind":kind,"text":"","status":"removed","turn":{"itemId":it["id"]}}));
                }
            }
            "CommandExecution" | "commandExecution" | "command_execution" => {
                for mut row in crate::providers::codex::command(it, &call, status) {
                    row.text = cut(row.text);
                    self.push(json!(row));
                }
            }
            "FileChange" => {
                self.tool(&call, "fileChange", "fileChange".into(), status, None);
                for (n, (path, change)) in
                    it["changes"].as_object().into_iter().flatten().enumerate()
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
                    None,
                );
                self.result(&call, content(&it["result"]["content"]));
            }
            "ImageView" => self.tool(&call, "imageView", text(&it["path"]).into(), status, None),
            _ => {}
        }
    }
    fn image(&mut self, id: String, image: String, output: bool) {
        let mut row = json!({"id":id,"kind":"image","text":"","image":image});
        if output {
            row["blocks"] = json!([tedr_protocol::timeline::ContentBlock::OutputImage]);
        }
        self.push(row);
    }
    fn pi(&mut self, id: String, v: &V, args: &V, receipt: Option<&str>) {
        if v["type"] == "custom_message" && v["display"] == true {
            self.say(id, "notice", content(&v["content"]));
            return;
        }
        if matches!(text(&v["type"]), "compaction" | "branch_summary") {
            let kind = if v["type"] == "compaction" {
                "compaction"
            } else {
                "notice"
            };
            self.say(id, kind, text(&v["summary"]).into());
            return;
        }
        if v["type"] != "message" {
            return;
        }
        let m = &v["message"];
        match text(&m["role"]) {
            "user" => {
                self.input(id.clone(), None, &content(&m["content"]), receipt);
                for (n, block) in items(&m["content"]).iter().enumerate() {
                    if let Some(("image", image)) = crate::providers::pi::block(block) {
                        self.image(format!("{id}:image:{n}"), image, false);
                    }
                }
            }
            "custom" | "hookMessage" if m["display"] == true => {
                self.say(id.clone(), "notice", content(&m["content"]))
            }
            "fileMention" => {
                for (n, file) in items(&m["files"]).iter().enumerate() {
                    if let Some(path) = file["path"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        self.say(
                            format!("{id}:mention:{n}"),
                            "attachment",
                            format!("@{path}"),
                        );
                    }
                }
            }
            "bashExecution" | "pythonExecution" => {
                let (name, source) = if m["role"] == "bashExecution" {
                    ("bash", text(&m["command"]))
                } else {
                    ("python", text(&m["code"]))
                };
                let exit = m["exitCode"].as_i64();
                let status = if m["cancelled"] == true {
                    "interrupted"
                } else {
                    tool_status("completed", exit, false)
                };
                self.push(json!(tool_call(
                    &id,
                    name,
                    source.into(),
                    status,
                    None,
                    exit
                )));
                self.result(&id, text(&m["output"]).into());
            }
            "assistant" if m["content"].is_string() => {
                self.say(id.clone(), "assistant", content(&m["content"]))
            }
            "assistant" => {
                for (n, b) in items(&m["content"]).iter().enumerate() {
                    let id = format!("{id}:{n}");
                    match crate::providers::pi::block(b) {
                        Some(("image", image)) => self.image(id, image, true),
                        Some((kind, body)) => self.say(id, kind, body),
                        None if b["type"] == "toolCall" => {
                            self.call(text(&b["id"]), text(&b["name"]), &b["arguments"])
                        }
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
                for mut row in crate::providers::pi::companions(m, args, m) {
                    if row.kind == "diff" && m["toolName"] != "write" {
                        row.text = cut(row.text);
                    }
                    self.push(json!(row));
                }
            }
            _ => {}
        }
    }
    fn call(&mut self, call: &str, name: &str, args: &V) {
        let body = ["command", "cmd", "path", "file_path", "pattern", "query"]
            .iter()
            .find_map(|k| command_text(&args[*k]))
            .unwrap_or_else(|| {
                args.as_str()
                    .map_or_else(|| args.to_string(), str::to_owned)
            });
        self.tool(call, name, body, "completed", tool_input(args));
    }
    fn failed(&mut self, call: &str) {
        if call.is_empty() {
            return;
        }
        if let Some(row) = self.rows.iter_mut().rev().find(|r| {
            r["kind"] == "tool" && r["callId"] == call && r["turn"]["id"] == self.mark.turn
        }) {
            row["status"] = json!("failed");
        } else if !self.replace && !self.mark.turn.is_empty() {
            self.push(
                json!({"id":call,"callId":call,"kind":"tool","status":"failed","updateOnly":true}),
            );
        }
    }
    // Named ACP streams keep their first position. Only native rowids cross batches.
    fn cursor_chunk(
        &mut self,
        db: &rusqlite::Connection,
        (turn, item): (&str, &str),
        kind: &str,
        n: i64,
        body: &str,
    ) -> Result<()> {
        let key = crate::providers::orca_acp_replay::stream_key(turn, kind, item);
        let parts = self.mark.cursor_parts.entry(key.clone()).or_default();
        let pos = if let Some(&pos) = self.positions.get(&key) {
            pos
        } else {
            let mut prior = String::new();
            if !parts.is_empty() {
                let mut query =
                    db.prepare_cached("SELECT cast(data as blob) FROM blobs WHERE rowid=?")?;
                for &part in parts.iter() {
                    let old = query
                        .query_row([part], |r| Ok(cursor_blob(r.get_ref(0)?.as_blob()?)))?
                        .ok_or_else(|| anyhow::anyhow!("Cursor 历史片段不可读"))?;
                    if kind == "user" {
                        prior.push_str(&cursor_input(&old["content"], true));
                        continue;
                    }
                    for (channel, chunk) in cursor_blocks(&old["content"])
                        .iter()
                        .filter_map(cursor_prose)
                    {
                        if channel == kind {
                            prior.push_str(chunk);
                        }
                    }
                }
            }
            let pos = self.rows.len();
            self.rows.push(json!({"id":format!("{key}:0"),"origin":"native","kind":kind,"text":prior,"turn":{"id":turn,"itemId":item}}));
            self.positions.insert(key, pos);
            pos
        };
        if parts.last() != Some(&n) {
            parts.push(n);
        }
        if let V::String(s) = &mut self.rows[pos]["text"] {
            s.push_str(body);
        }
        Ok(())
    }
    fn cursor(&mut self, path: &Path) -> Result<()> {
        let db = blobs(path)?;
        let db = db.unchecked_transaction()?;
        let mut digest = Sha256::new();
        let hash = |digest: &mut Sha256, n: i64, bytes: &[u8]| {
            digest.update(n.to_le_bytes());
            digest.update((bytes.len() as u64).to_le_bytes());
            digest.update(bytes);
        };
        let mut q = db.prepare("SELECT rowid,cast(data as blob) FROM blobs WHERE rowid>? AND rowid<=? AND length(data)<=4194304 ORDER BY rowid")?;
        if self.mark.offset > 0 {
            let mut prefix = q.query([0, self.mark.offset as i64])?;
            while let Some(row) = prefix.next()? {
                hash(&mut digest, row.get(0)?, row.get_ref(1)?.as_blob()?);
            }
            if Some(digest.clone().finalize().into()) != self.mark.checkpoint {
                digest.reset();
                self.mark.rebuild();
                self.replace = true;
            }
        }
        let mut rows = q.query([self.mark.offset as i64, i64::MAX])?;
        while let Some(row) = rows.next()? {
            let n = row.get::<_, i64>(0)?;
            self.mark.offset = n as u64;
            let raw = row.get_ref(1)?.as_blob()?;
            hash(&mut digest, n, raw);
            let Some(v) = cursor_blob(raw) else {
                continue;
            };
            let id = format!("cursor:{n}");
            let prompt = v["promptId"]
                .as_str()
                .or(v["_meta"]["promptId"].as_str())
                .filter(|s| !s.is_empty());
            let message = v["messageId"].as_str().filter(|s| !s.is_empty());
            let named = prompt.zip(message);
            let before = self.rows.len();
            let role = text(&v["role"]);
            let mut active = prompt
                .filter(|p| role != "user" && *p != self.mark.turn)
                .map(|p| {
                    let turn = std::mem::replace(&mut self.mark.turn, p.to_owned());
                    // Cursor links are cursor:<rowid>:<promptId>; the prompt itself may contain ':'.
                    let linked = self.mark.linked.keys().any(|key| {
                        key.strip_prefix("cursor:")
                            .and_then(|k| k.split_once(':'))
                            .is_some_and(|(_, prompt)| prompt == p)
                    });
                    let own = std::mem::replace(&mut self.mark.own, linked);
                    (turn, own)
                });
            match role {
                "user" => {
                    let body = cursor_input(&v["content"], named.is_some());
                    let mut media = items(&v["content"])
                        .iter()
                        .filter_map(crate::providers::cursor::media)
                        .peekable();
                    if body.is_empty() && media.peek().is_none() {
                        continue;
                    }
                    if let Some(scope @ (turn, item)) = named {
                        let key = crate::providers::orca_acp_replay::stream_key(turn, "user", item);
                        if let Some(first) = self
                            .mark
                            .cursor_parts
                            .get(&key)
                            .and_then(|parts| parts.first())
                        {
                            active = Some((std::mem::take(&mut self.mark.turn), self.mark.own));
                            self.mark.own = self
                                .mark
                                .linked
                                .contains_key(&format!("cursor:{first}:{turn}"));
                        } else {
                            self.begin_input(&id, None, prompt);
                            if self.mark.own {
                                self.mark.cursor_parts.insert(key, vec![n]);
                            }
                        }
                        turn.clone_into(&mut self.mark.turn);
                        if !self.mark.own {
                            self.cursor_chunk(&db, scope, "user", n, &body)?;
                        }
                    } else {
                        let Some(body) = crate::providers::cursor::visible_input(&body) else {
                            continue;
                        };
                        if body.is_empty() && media.peek().is_none() {
                            continue;
                        }
                        self.input(
                            id.clone(),
                            None,
                            body,
                            prompt.or_else(|| cursor_request(&v)),
                        );
                        if let Some(prompt) = prompt {
                            prompt.clone_into(&mut self.mark.turn);
                            if let Some(user) = self.rows.get_mut(before) {
                                user["turn"]["id"] = json!(prompt);
                            }
                        }
                    }
                    for (i, mut row) in media.enumerate() {
                        if row.output_image() {
                            row.blocks.clear();
                        }
                        row.id = format!("{id}:media:{i}");
                        self.push(json!(row));
                    }
                }
                "assistant" | "tool" => {
                    for (i, b) in cursor_blocks(&v["content"]).iter().enumerate() {
                        let id = if v["content"].is_string() {
                            id.clone()
                        } else {
                            format!("{id}:{i}")
                        };
                        let call = text(&b["toolCallId"]);
                        if let Some((kind, body)) = cursor_prose(b) {
                            if let Some(scope) = named {
                                if !body.is_empty() && !self.mark.own {
                                    self.cursor_chunk(&db, scope, kind, n, body)?;
                                }
                            } else {
                                self.say(id, kind, body.into());
                            }
                            continue;
                        }
                        match text(&b["type"]) {
                            "tool-call" => self.call(call, text(&b["toolName"]), &b["args"]),
                            "image" | "resource_link" | "resource" => {
                                if let Some(mut row) = crate::providers::cursor::media(b) {
                                    row.id = id;
                                    self.push(json!(row));
                                }
                            }
                            "tool-result" => {
                                if b["isError"] == true {
                                    self.failed(call);
                                }
                                self.result(call, content(&b["result"]));
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            if let Some(previous) = active {
                (self.mark.turn, self.mark.own) = previous;
            }
            if let Some((turn, item)) = named {
                for row in &mut self.rows[before..] {
                    let kind = text(&row["kind"]);
                    if !matches!(kind, "image" | "resource") {
                        continue;
                    }
                    row["id"] = json!(crate::providers::orca_acp_replay::message_id(
                        &mut self.mark.cursor_media,
                        turn,
                        kind,
                        item
                    ));
                    row["turn"] = json!({"id":turn,"itemId":item});
                }
            }
        }
        self.rows.retain_mut(|row| {
            if row["kind"] != "user" || !row["turn"]["itemId"].is_string() {
                return true;
            }
            let Some(body) = crate::providers::cursor::visible_input(text(&row["text"])) else {
                return false;
            };
            if body.is_empty() && !text(&row["text"]).is_empty() {
                return false;
            }
            row["text"] = json!(body);
            true
        });
        self.mark.checkpoint = Some(digest.finalize().into());
        Ok(())
    }
}

#[cfg(test)]
mod tests;
