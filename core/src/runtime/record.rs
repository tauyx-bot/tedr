use super::*;
use serde::{Deserialize, Serialize};
use tedr_protocol::{Session, SessionStatus, WriteState};

#[derive(Clone, Serialize, Deserialize)]
pub struct Record {
    #[serde(flatten)]
    pub view: Session,
    pub native: String,
    pub path: Option<PathBuf>,
    pub cli: Option<bool>,
    #[cfg(feature = "automation")]
    #[serde(rename = "spawnUs")]
    pub spawn_us: Option<[u128; 3]>,
    #[cfg(feature = "automation")]
    #[serde(rename = "initUs")]
    pub init_us: Option<u128>,
}

impl Record {
    pub fn from_history(record: &V) -> Self {
        let agent = text(&record["agent"]);
        let native = text(&record["native"]);
        let settings = serde_json::from_value(record["settings"].clone()).unwrap_or_default();
        Self {
            native: native.into(),
            path: record["path"].as_str().map(PathBuf::from),
            cli: record["cli"].as_bool(),
            view: Session {
                machine_id: "local".into(),
                id: key(agent, native),
                agent: agent.into(),
                title: text(&record["title"]).into(),
                cwd: text(&record["cwd"]).into(),
                updated_at: record["updatedAt"].as_i64().unwrap_or_default(),
                settings,
                capabilities: vec!["timeline".into()],
                ..Session::default()
            },
            #[cfg(feature = "automation")]
            spawn_us: None,
            #[cfg(feature = "automation")]
            init_us: None,
        }
    }
    pub fn disconnected(&self) -> Self {
        let mut record = self.clone();
        let s = &mut record.view;
        s.write_state = WriteState::Checking;
        s.write_reason.clear();
        s.status = SessionStatus::Idle;
        s.actions.clear();
        s.approval = None;
        s.questionnaire = None;
        s.settings.confirmed = false;
        s.capabilities = vec!["timeline".into()];
        record
    }
}
