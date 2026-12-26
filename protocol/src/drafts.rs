use super::{Frame, frame};
use serde_json::json;
use std::{
    env,
    io::{self, BufReader, Read, Write},
    net::{Ipv4Addr, TcpStream},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::Duration,
};
type Row = (String, String, String);
type ResultRows = Result<Vec<Row>, String>;

#[derive(Clone,serde::Serialize, serde::Deserialize, Debug, Default)]
pub struct Project {
    pub machine:String,
    pub path:String,
    pub name:String,
    pub favorite:bool,
    pub collapsed:bool,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Default)]
#[serde(default)]
pub struct Preferences {
    pub agents: std::collections::HashMap<String, String>,
    pub models: std::collections::HashMap<String, String>,
    pub projects: Vec<Project>,
    pub home:bool,
    pub project:Option<String>,
    pub titles:Vec<(String,String,String)>,
    pub collapsed:bool,
    pub machine: Option<String>,
    pub recent: Vec<(String, String)>,
    pub font: u8,
}

pub struct Drafts {
    tx: SyncSender<Row>,
    rx: Receiver<ResultRows>,
    overflow: std::cell::Cell<bool>,
}

fn request(channel: &str, row: Option<&Row>) -> io::Result<Vec<Row>> {
    let token = env::var("TEDR_TOKEN").map_err(|_| io::ErrorKind::PermissionDenied)?;
    let port = env::var("TEDR_PORT")
        .unwrap_or_else(|_| "42871".into())
        .parse::<u16>()
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    socket.set_write_timeout(Some(Duration::from_secs(5)))?;
    let hello = json!({"type":"hello","version":2,"token":token,"channel":channel});
    writeln!(socket, "{hello}")?;
    let mut input = BufReader::new(socket);
    if !matches!(frame(&mut input), Some(Frame::Ready { version: 2 })) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let query = match row {
        Some(row) => json!({"type":"save","row":row}),
        None => json!({"type":"load"}),
    };
    writeln!(input.get_mut(), "{query}")?;
    #[derive(serde::Deserialize)]
    struct Reply {
        rows: Vec<Row>,
    }
    let reply: Reply = serde_json::from_reader(input.take(8 * 1024 * 1024))?;
    Ok(reply.rows)
}

impl Drafts {
    pub fn open() -> Self {
        Self::channel("drafts")
    }
    pub fn preferences() -> Self {
        Self::channel("preferences")
    }
    pub fn save_preferences(&self, prefs: &Preferences) {
        if let Ok(json) = serde_json::to_string(prefs) {
            self.save("desktop", "settings", &json);
        }
    }
    pub fn poll_preferences(&self) -> Option<Result<Preferences, String>> {
        self.poll().map(|rows| {
            let saved = rows?
                .into_iter()
                .find(|(m, k, _)| m == "desktop" && k == "settings");
            match saved {
                Some((_, _, value)) => {
                    serde_json::from_str(&value).map_err(|_| "偏好格式无效".into())
                }
                None => Ok(Preferences::default()),
            }
        })
    }
    fn channel(channel: &'static str) -> Self {
        let (tx, changes) = mpsc::sync_channel::<Row>(32);
        let (events, rx) = mpsc::sync_channel(8);
        thread::spawn(move || {
            loop {
                match request(channel, None) {
                    Ok(rows) => {
                        if events.send(Ok(rows)).is_err() {
                            return;
                        }
                        break;
                    }
                    Err(_) => {
                        if events.send(Err("草稿读取失败，正在重试".into())).is_err() {
                            return;
                        }
                        thread::sleep(Duration::from_secs(2));
                    }
                }
            }
            while let Ok(first) = changes.recv() {
                let mut batch = std::collections::BTreeMap::new();
                for (m, s, text) in std::iter::once(first).chain(changes.try_iter().take(31)) {
                    batch.insert((m, s), text);
                }
                for ((m, s), text) in batch {
                    if request(channel, Some(&(m, s, text))).is_err()
                        && events.send(Err("草稿未保存".into())).is_err()
                    {
                        return;
                    }
                }
            }
        });
        Self {
            tx,
            rx,
            overflow: std::cell::Cell::new(false),
        }
    }
    pub fn save(&self, machine: &str, session: &str, text: &str) {
        if self
            .tx
            .try_send((machine.into(), session.into(), text.into()))
            .is_err()
        {
            self.overflow.set(true);
        }
    }
    pub fn poll(&self) -> Option<ResultRows> {
        if self.overflow.replace(false) {
            return Some(Err("草稿未保存：队列已满".into()));
        }
        self.rx.try_recv().ok()
    }
}
