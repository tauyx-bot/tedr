use super::*;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub status: Option<String>,
    pub time: Option<String>,
    pub id: String,
    pub kind: String,
    pub text: String,
    pub call_id: Option<String>,
    pub name: Option<String>,
    pub image: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Batch {
    #[serde(rename="ownTurn")]
    pub own_turn:Option<String>,
    #[serde(default)]
    pub prepend: bool,
    #[serde(rename = "hasMore")]
    pub has_more: Option<bool>,
    pub reset: bool,
    pub stale: bool,
    pub entries: Vec<Entry>,
    pub reason: Option<String>,
}

    pub struct Timeline {
        n: u64,
        rx: Receiver<Batch>,
    }
    impl Timeline {
        pub fn open(machine: &str, session: &str,mode:WatchMode) -> Self {
            let (tx, rx) = mpsc::channel();
            let n = id();
            send(Command::Watch(
                n,
                json!({"method":"watch","sub":n,"data":{"machineId":machine,"sessionId":session,"mode":mode}}),
                tx,
            ));
            Self { n, rx }
        }
        pub fn history(&self) -> bool {
            send(Command::Frame(json!({"method":"history","sub":self.n})))
        }
        pub fn poll(&self) -> Option<Batch> {
            self.rx.try_recv().ok()
        }
    }
    impl Drop for Timeline {
        fn drop(&mut self) {
            send(Command::Stop(self.n));
        }
    }
