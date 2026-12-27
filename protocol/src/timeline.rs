use super::*;
mod fold;
pub use fold::visible_replies;

/// The same native tool ID may be reused by the next prompt.
pub fn tool_row_id(turn: &str, local: &str) -> String {
    format!("activity:{}:{turn}:{local}", turn.len())
}
#[derive(Clone,Debug,Default,Serialize,Deserialize,PartialEq,Eq,Hash)]
#[serde(rename_all="snake_case")]
pub enum MessagePhase {Commentary,FinalAnswer,#[default] #[serde(other)] Unknown}
#[derive(Clone,Copy,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
pub enum TurnStatus {Running,Waiting,Completed,Interrupted,Failed,Unconfirmed}
#[derive(Clone,Debug,Default,Serialize,Deserialize,PartialEq)]
#[serde(default,rename_all="camelCase")]
pub struct TurnMeta {
    pub id:String,
    pub phase:MessagePhase,
    pub status:Option<TurnStatus>,
    pub duration_ms:Option<u64>,
    pub item_id:Option<String>,
}
impl TurnMeta {
    pub fn label(&self)->String{
        match self.duration_ms.map(|ms|ms.div_ceil(1000)){
            Some(s) if s>=60 && s%60==0=>format!("用时 {}分钟",s/60),
            Some(s) if s>=60=>format!("用时 {}分钟{}秒",s/60,s%60),
            Some(s) if s>0=>format!("用时 {s}秒"),
            _=>"查看过程".into(),
        }
    }
}
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    #[serde(default)] pub turn:TurnMeta,
    pub status: Option<String>,
    pub time: Option<String>,
    pub id: String,
    pub kind: String,
    pub text: String,
    pub call_id: Option<String>,
    pub name: Option<String>,
    pub image: Option<String>,
    /// Set while streaming: `text` continues the entry from this byte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,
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

impl Batch {
    /// Folds a later update into this one; hands it back when it has to be applied alone.
    fn absorb(&mut self, next: Batch) -> Option<Batch> {
        let alone = |b: &Batch| b.prepend || b.stale;
        if alone(self) || alone(&next) || next.reset || (self.own_turn.is_some() && next.own_turn.is_some()) {
            return Some(next);
        }
        self.own_turn = self.own_turn.take().or(next.own_turn);
        for entry in next.entries {
            if let Some(last) = self.entries.last_mut()
                && last.id == entry.id
                && entry.offset == Some(last.offset.unwrap_or(0) + last.text.len())
            {
                last.text.push_str(&entry.text);
            } else {
                self.entries.push(entry);
            }
        }
        None
    }
}

    pub struct Timeline {
        n: u64,
        rx: Receiver<Batch>,
        held: std::cell::Cell<Option<Batch>>,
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
            Self { n, rx, held: Default::default() }
        }
        pub fn history(&self) -> bool {
            send(Command::Frame(json!({"method":"history","sub":self.n})))
        }
        /// Everything that arrived since the last call, so a slow frame never builds a backlog.
        pub fn poll(&self) -> Option<Batch> {
            let mut batch = self.held.take().or_else(|| self.rx.try_recv().ok())?;
            while let Ok(next) = self.rx.try_recv() {
                if let Some(next) = batch.absorb(next) {
                    self.held.set(Some(next));
                    break;
                }
            }
            Some(batch)
        }
    }
    impl Drop for Timeline {
        fn drop(&mut self) {
            send(Command::Stop(self.n));
        }
    }

#[test]
fn waiting_updates_merge_in_order() {
    let entry = |id: &str, text: &str, offset| Entry {
        turn:Default::default(),
        status: None, time: None, id: id.into(), kind: "assistant".into(), text: text.into(),
        call_id: None, name: None, image: None, offset,
    };
    let batch = |reset, entries| Batch {
        own_turn: None, prepend: false, has_more: None, reset, stale: false, entries, reason: None,
    };
    let mut all = batch(true, vec![entry("a", "一", None)]);
    assert!(all.absorb(batch(false, vec![entry("a", "二", Some(3))])).is_none());
    assert!(all.absorb(batch(false, vec![entry("tool", "", None)])).is_none());
    assert!(all.absorb(batch(false, vec![entry("b", "x", Some(0))])).is_none());
    assert_eq!(all.entries.iter().map(|e| (e.id.as_str(), e.text.as_str())).collect::<Vec<_>>(),
        [("a", "一二"), ("tool", ""), ("b", "x")]);
    assert!(all.absorb(batch(true, vec![])).is_some());
}
