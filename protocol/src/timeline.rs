use super::*;
mod fold;
mod orca_quote;
pub use fold::{project_turns, reply_text};
pub use orca_quote::append_quote;

/// The same native tool ID may be reused by the next prompt.
pub fn tool_row_id(turn: &str, local: &str) -> String {
    format!("activity:{}:{turn}:{local}", turn.len())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolClass<'a> {
    Command,
    Read,
    Search,
    Edit,
    Fetch,
    Tasks,
    SubAgent,
    Other(&'a str),
}
impl<'a> ToolClass<'a> {
    pub fn of(name: &'a str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "exec" | "execute" | "bash" | "shell" | "commandexecution" | "exec_command" => {
                Self::Command
            }
            "read" | "read_file" => Self::Read,
            "search" | "grep" | "glob" | "websearch" | "web_search" => Self::Search,
            "write" | "edit" | "write_file" | "edit_file" | "apply_patch" | "filechange" => {
                Self::Edit
            }
            "fetch" | "webfetch" | "web_fetch" => Self::Fetch,
            "todo" | "todowrite" | "update_plan" => Self::Tasks,
            "subagent" | "send_input" => Self::SubAgent,
            _ => Self::Other(name),
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum MessagePhase {
    Commentary,
    FinalAnswer,
    #[default]
    #[serde(other)]
    Unknown,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TurnStatus {
    Running,
    Waiting,
    Completed,
    Interrupted,
    Failed,
    Unconfirmed,
}
impl TurnStatus {
    fn settled(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Interrupted)
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct TurnMeta {
    pub id: String,
    pub phase: MessagePhase,
    pub status: Option<TurnStatus>,
    pub duration_ms: Option<u64>,
    pub item_id: Option<String>,
}
impl TurnMeta {
    pub fn label(&self) -> String {
        match self.duration_ms.map(|ms| ms.div_ceil(1000)) {
            Some(s) if s >= 60 && s % 60 == 0 => format!("用时 {}分钟", s / 60),
            Some(s) if s >= 60 => format!("用时 {}分钟{}秒", s / 60, s % 60),
            Some(s) if s > 0 => format!("用时 {s}秒"),
            _ => "查看过程".into(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    OutputImage,
    InlineImage {
        data: String,
    },
    PlanStep {
        title: String,
        state: StepState,
    },
    ToolCall {
        name: String,
        input: Option<String>,
        exit_code: Option<i64>,
    },
    Resource {
        name: String,
        uri: String,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Pending,
    InProgress,
    Completed,
}

impl Entry {
    /// Keep the original text intact for copy; display the first line only once.
    pub fn failure_parts(&self) -> Option<(String, &str)> {
        if self.kind != "error" {
            return None;
        }
        let text = self.text.trim();
        let first = text.lines().next()?;
        let mut chars = first.chars();
        let mut summary: String = chars.by_ref().take(120).collect();
        if chars.next().is_some() {
            summary.push('…');
            return Some((summary, text));
        }
        let details = text[first.len()..].trim_start_matches(['\r', '\n']);
        (!details.is_empty()).then_some((summary, details))
    }
    pub fn implementation_plan(&self) -> Option<&str> {
        if self.kind != "user" {
            return None;
        }
        let mut lines = self.text.trim_start().lines();
        if lines.next()?.trim() != "PLEASE IMPLEMENT THIS PLAN:" {
            return None;
        }
        let heading = lines
            .find(|s| !s.trim().is_empty())?
            .trim()
            .trim_start_matches('#')
            .trim();
        (!heading.is_empty()).then_some(heading)
    }
    pub fn tool_class(&self) -> ToolClass<'_> {
        ToolClass::of(self.name.as_deref().unwrap_or(""))
    }
    /// Expanded body and copy action share the original invocation, not its title.
    pub fn detail_text(&self) -> &str {
        if self.kind == "tool"
            && let Some(ContentBlock::ToolCall {
                input: Some(input), ..
            }) = self.blocks.first()
            && !input.trim().is_empty()
        {
            return input;
        }
        &self.text
    }
    fn tool_kind(kind: &str, call: Option<&str>) -> bool {
        matches!(kind, "tool" | "result" | "diff")
            || (matches!(kind, "image" | "resource") && call.is_some_and(|id| !id.is_empty()))
    }
    pub fn activity_kind(kind: &str, call: Option<&str>) -> bool {
        kind == "thinking" || Self::tool_kind(kind, call)
    }
    pub fn tool_activity(&self) -> bool {
        Self::tool_kind(&self.kind, self.call_id.as_deref())
    }
    pub fn removed(&self) -> bool {
        self.status.as_deref() == Some("removed")
    }
    pub fn process_activity(&self) -> bool {
        !self.removed() && Self::activity_kind(&self.kind, self.call_id.as_deref())
    }
    pub fn is_patch(&self) -> bool {
        matches!(self.kind.as_str(), "turnUpdate" | "toolUpdate")
    }

    /// The opener can be outside the loaded page. Never insert it as a new row.
    pub fn settle_turn(&mut self, update: &Self) -> bool {
        if self.turn.id.is_empty()
            || self.turn.id != update.turn.id
            || (self.turn.status.is_some() && self.id != update.id)
            || !update.settled()
            || (self.settled()
                && (self.turn.status != update.turn.status
                    || self.turn.duration_ms.is_some()
                    || update.turn.duration_ms.is_none()))
        {
            return false;
        }
        self.turn.status = update.turn.status;
        self.turn.duration_ms = update.turn.duration_ms;
        true
    }

    pub fn same_item(&self, previous: &Self) -> bool {
        self.id == previous.id
            && self.kind == previous.kind
            && self.turn.id == previous.turn.id
            && self.turn.item_id == previous.turn.item_id
            && self.call_id == previous.call_id
    }

    pub fn terminal_status(status: Option<&str>) -> bool {
        matches!(status, Some("completed" | "failed" | "interrupted"))
    }

    fn settled(&self) -> bool {
        self.turn.status.is_some_and(TurnStatus::settled)
    }

    pub fn stale_replay(&self, previous: &Self) -> bool {
        Self::stale_snapshot(
            previous.status.as_deref(),
            self.status.as_deref(),
            previous.settled(),
            self.settled(),
        )
    }

    pub fn stale_snapshot(
        old: Option<&str>,
        new: Option<&str>,
        was_settled: bool,
        settled: bool,
    ) -> bool {
        old == Some("removed")
            || (new != Some("removed")
                && ((was_settled && !settled)
                    || (Self::terminal_status(old) && new == Some("running"))))
    }

    /// Only an explicitly settled snapshot can shorten a streamed reply.
    pub fn reconcile_replay(&self, previous: &Self) -> Option<Self> {
        if !self.same_item(previous) || self == previous || self.stale_replay(previous) {
            return None;
        }
        if self.removed() {
            return Some(self.clone());
        }
        let mut next = self.clone();
        match self.kind.as_str() {
            "user" if self.settled() => {
                next = previous.clone();
                next.turn.status = self.turn.status;
            }
            "assistant" | "thinking" => {
                if self.text.is_empty()
                    || (!self.settled() && !self.text.starts_with(&previous.text))
                {
                    return None;
                }
                next = previous.clone();
                next.text.clone_from(&self.text);
                next.turn.status = self.turn.status.or(previous.turn.status);
                if self.turn.phase != MessagePhase::Unknown {
                    next.turn.phase.clone_from(&self.turn.phase);
                }
            }
            "tool" => next.inherit_tool(previous),
            "diff" if self.name == previous.name && !self.text.is_empty() => {}
            "image" if self.image.as_deref().is_some_and(|data| !data.is_empty()) => {}
            "resource"
                if self
                    .blocks
                    .iter()
                    .any(|b| matches!(b, ContentBlock::Resource { .. })) => {}
            "plan" | "result" | "compaction" => {}
            _ => return None,
        }
        (next != *previous).then_some(next)
    }
    pub fn output_image(&self) -> bool {
        self.kind == "image" && self.blocks.contains(&ContentBlock::OutputImage)
    }
    /// Keep selection, clipboard and rendering on the same safe projection.
    pub fn prepare_for_reading(&mut self) {
        match self.kind.as_str() {
            "plan" if !self.blocks.is_empty() => {
                self.text = self
                    .blocks
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::PlanStep { title, state } => {
                            Some(format!("{}：{title}", state.label()))
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            "assistant" | "user" | "plan" | "resource" | "error" | "approval" | "question"
            | "approval_diff" | "diff" | "tool" | "result" | "thinking" | "notice"
            | "attachment" | "image" | "compaction" => {}
            _ => {
                self.kind = "unsupported".into();
                self.text = "暂不支持此消息类型".into();
                self.blocks.clear();
                self.image = None;
                self.name = None;
                self.offset = None;
            }
        }
    }
    pub fn inherit_tool(&mut self, previous: &Self) {
        if self.text.is_empty() || self.name.as_deref() == Some(self.text.as_str()) {
            self.text.clone_from(&previous.text);
        }
        if self.name.as_deref().is_none_or(str::is_empty) {
            self.name.clone_from(&previous.name);
        }
        if previous.status.as_deref() != Some("running")
            && self.status.as_deref() == Some("running")
        {
            self.status.clone_from(&previous.status);
        }
        if let (
            Some(ContentBlock::ToolCall {
                name,
                input,
                exit_code,
            }),
            Some(ContentBlock::ToolCall {
                name: old,
                input: args,
                exit_code: code,
            }),
        ) = (self.blocks.first_mut(), previous.blocks.first())
        {
            if name.is_empty() {
                name.clone_from(old);
            }
            if input.is_none() {
                input.clone_from(args);
            }
            if exit_code.is_none() {
                *exit_code = *code;
            }
        }
    }
}
impl StepState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Completed => "已完成",
            Self::InProgress => "进行中",
            Self::Pending => "待处理",
        }
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<ContentBlock>,
    #[serde(default)]
    pub turn: TurnMeta,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryIssue {
    AuthRequired,
    NoAgentSession,
    RecordNotFound,
    MachineChanged,
    AssociationChanged,
    UnknownSession,
    Offline,
    RecordReplaced,
    HistoryRefreshFailed,
    HistoryUnmatched,
    ReplayLimit,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Batch {
    #[serde(rename = "ownTurn")]
    pub own_turn: Option<String>,
    #[serde(default)]
    pub prepend: bool,
    #[serde(rename = "hasMore")]
    pub has_more: Option<bool>,
    pub reset: bool,
    pub stale: bool,
    pub entries: Vec<Entry>,
    pub reason: Option<HistoryIssue>,
}

impl Batch {
    /// Folds a later update into this one; hands it back when it has to be applied alone.
    fn absorb(&mut self, next: Batch) -> Option<Batch> {
        let alone = |b: &Batch| b.prepend || b.stale;
        if alone(self)
            || alone(&next)
            || next.reset
            || (self.own_turn.is_some() && next.own_turn.is_some())
        {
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
    rx: tokio::sync::mpsc::UnboundedReceiver<Batch>,
    held: Option<Batch>,
}
impl Timeline {
    pub fn open(machine: &str, session: &str, mode: WatchMode) -> Self {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let n = id();
        send(Command::Watch(
            n,
            json!({"method":"watch","sub":n,"data":{"machineId":machine,"sessionId":session,"mode":mode}}),
            tx,
        ));
        Self {
            n,
            rx,
            held: Default::default(),
        }
    }
    pub fn subscription(&self) -> u64 {
        self.n
    }
    pub fn history(sub: u64) -> bool {
        send(Command::Frame(json!({"method":"history","sub":sub})))
    }
    /// Everything that arrived since the last call, so a slow frame never builds a backlog.
    pub async fn next(&mut self) -> Option<Batch> {
        let mut batch = match self.held.take() {
            Some(b) => b,
            None => self.rx.recv().await?,
        };
        while let Ok(next) = self.rx.try_recv() {
            if let Some(next) = batch.absorb(next) {
                self.held = Some(next);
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
        blocks: vec![],
        turn: Default::default(),
        status: None,
        time: None,
        id: id.into(),
        kind: "assistant".into(),
        text: text.into(),
        call_id: None,
        name: None,
        image: None,
        offset,
    };
    let batch = |reset, entries| Batch {
        own_turn: None,
        prepend: false,
        has_more: None,
        reset,
        stale: false,
        entries,
        reason: None,
    };
    let mut all = batch(true, vec![entry("a", "一", None)]);
    assert!(
        all.absorb(batch(false, vec![entry("a", "二", Some(3))]))
            .is_none()
    );
    assert!(
        all.absorb(batch(false, vec![entry("tool", "", None)]))
            .is_none()
    );
    assert!(
        all.absorb(batch(false, vec![entry("b", "x", Some(0))]))
            .is_none()
    );
    assert_eq!(
        all.entries
            .iter()
            .map(|e| (e.id.as_str(), e.text.as_str()))
            .collect::<Vec<_>>(),
        [("a", "一二"), ("tool", ""), ("b", "x")]
    );
    assert!(all.absorb(batch(true, vec![])).is_some());
}
