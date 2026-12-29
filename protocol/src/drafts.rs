use super::*;
type Row = (String, String, String);
type ResultRows = Result<Vec<Row>, String>;

#[derive(Clone, serde::Serialize, serde::Deserialize, Debug, Default)]
pub struct Project {
    pub machine: String,
    pub path: String,
    pub name: String,
    pub favorite: bool,
    pub collapsed: bool,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Default)]
#[serde(default)]
pub struct Preferences {
    pub desktop: DesktopOptions,
    pub agents: std::collections::HashMap<String, String>,
    pub home: bool,
    pub project: Option<String>,
    pub titles: Vec<(String, String, String)>,
    pub pinned: Vec<(String, String)>,
    pub removed: std::collections::HashSet<(String, String)>,
    pub collapsed: bool,
    pub machine: Option<String>,
    pub recent: Vec<(String, String)>,
    pub font: u8,
}
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
#[serde(default)]
pub struct DesktopOptions {
    pub right_width: Option<f32>,
    pub placement: Option<[i32; 5]>,
    pub disabled: std::collections::HashMap<String, Vec<String>>,
    pub tray: bool,
    pub notify_approval: bool,
    pub notify_question: bool,
    pub notify_error: bool,
    pub autostart: bool,
    pub start_hidden: bool,
}
impl Default for DesktopOptions {
    fn default() -> Self {
        Self {
            right_width: None,
            placement: None,
            disabled: Default::default(),
            tray: true,
            notify_approval: true,
            notify_question: true,
            notify_error: true,
            autostart: false,
            start_hidden: false,
        }
    }
}
impl DesktopOptions {
    pub fn enabled(&self, machine: &str, agent: &str) -> bool {
        !self
            .disabled
            .get(machine)
            .is_some_and(|v| v.iter().any(|a| a == agent))
    }
}

#[test]
fn right_width_round_trips_and_missing_values_use_default() {
    let mut prefs: Preferences = serde_json::from_str(r#"{"desktop":{}}"#).unwrap();
    assert_eq!(prefs.desktop.right_width, None);
    prefs.desktop.right_width = Some(614.);
    let saved = serde_json::to_vec(&prefs).unwrap();
    let restored: Preferences = serde_json::from_slice(&saved).unwrap();
    assert_eq!(restored.desktop.right_width, Some(614.));
}

pub struct Drafts {
    tx: queue::Sender<Row>,
    rx: Receiver<ResultRows>,
    overflow: std::cell::Cell<bool>,
}

async fn request(channel: &str, row: Option<&Row>) -> io::Result<Vec<Row>> {
    Ok(serde_json::from_value(call(channel, json!(row)).await?)?)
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
        let (tx, mut changes) = queue::channel::<Row>(32);
        let (events, rx) = mpsc::channel();
        WORKER
            .get()
            .expect("connect before loading drafts")
            .spawn(async move {
                loop {
                    match request(channel, None).await {
                        Ok(rows) => {
                            if events.send(Ok(rows)).is_err() {
                                return;
                            }
                            break;
                        }
                        Err(_) => {
                            if events.send(Err("草稿读取失败，正在重试".into())).is_err()
                            {
                                return;
                            }
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                    }
                }
                while let Some(first) = changes.recv().await {
                    let mut batch = std::collections::BTreeMap::new();
                    for (m, s, text) in std::iter::once(first)
                        .chain(std::iter::from_fn(|| changes.try_recv().ok()).take(31))
                    {
                        batch.insert((m, s), text);
                    }
                    for ((m, s), text) in batch {
                        if request(channel, Some(&(m, s, text))).await.is_err()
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
