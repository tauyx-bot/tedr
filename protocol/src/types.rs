use super::{Catalog, Delivery, Machine, Session, Snapshot, drafts::Project};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Event {
    Snapshot(Snapshot),
    Patch {
        sessions: Vec<Session>,
        catalogs: Option<Vec<Catalog>>,
        projects: Option<Vec<Project>>,
        machines: Option<Vec<Machine>>,
    },
    Delivery(Delivery),
    #[serde(other)]
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MachineId(pub String);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MachineConfig {
    pub id: String,
    pub alias: String,
    pub address: std::net::Ipv4Addr,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub paused: bool,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Default)]
pub enum MachineStatus {
    #[default]
    Disconnected,
    Bootstrap,
    Connecting,
    Online,
    Reconnecting,
    Offline,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MachineDetail {
    pub config: MachineConfig,
    pub status: MachineStatus,
    pub error: Option<String>,
    pub build: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum Management {
    ShutdownLocal,
    ListSshHosts,
    Resolve(String),
    TestMachine(MachineConfig),
    SaveMachine(MachineConfig),
    RemoveMachine(String),
    ReconnectMachine(String),
    UpdateMachine(String),
    InspectAgents,
    RefreshModels(String),
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum Managed {
    Hosts(Vec<String>),
    Address(String),
    Info(String),
    Saved,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Default)]
pub enum WatchMode {
    ReadOnly,
    #[default]
    Interactive,
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SessionId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RequestId(pub String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Codex,
    Pi,
    Cursor,
    Claude,
}
impl std::str::FromStr for Provider {
    type Err = ();
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "codex" => Ok(Self::Codex),
            "pi" => Ok(Self::Pi),
            "cursor" => Ok(Self::Cursor),
            "claude" => Ok(Self::Claude),
            _ => Err(()),
        }
    }
}
impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Pi => "pi",
            Self::Cursor => "cursor",
            Self::Claude => "claude",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WriteState {
    #[default]
    Checking,
    Writable,
    Occupied,
    Unavailable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SessionStatus {
    #[default]
    Idle,
    Working,
    Blocked,
    Error,
    Finished,
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeliveryState {
    Queued,
    Submitted,
    Confirmed,
    Unconfirmed,
    Failed,
}

#[test]
fn control_requires_a_known_action_and_its_payload() {
    for action in ["send", "unknown", "run", "answer"] {
        assert!(
            serde_json::from_value::<crate::control::Request>(
                serde_json::json!({"machineId":"local","type":action})
            )
            .is_err()
        );
    }
}
