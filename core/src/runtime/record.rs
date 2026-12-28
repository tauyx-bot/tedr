use super::*;
use serde::{Deserialize, Serialize};
use tedr_protocol::{Session, SessionStatus, WriteState};

#[derive(Clone, Serialize, Deserialize)]
pub struct Record {
    #[serde(flatten)]
    pub view: Session,
    pub native: String,
    pub path: Option<PathBuf>,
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
    pub(crate) fn learn(&mut self, found: &Self, idle: bool) -> bool {
        let mut changed = false;
        if idle && found.view.updated_at > self.view.updated_at {
            self.view.updated_at = found.view.updated_at;
            self.view.title.clone_from(&found.view.title);
            changed = true;
        }
        if !found.view.cwd.is_empty() && (self.view.cwd.is_empty() || changed) {
            self.view.cwd.clone_from(&found.view.cwd);
            changed = true;
        }
        if self.path.is_none() && found.path.is_some() {
            self.path.clone_from(&found.path);
            changed = true;
        }
        let settings = &mut self.view.settings;
        let native = &found.view.settings;
        if !settings.confirmed && native.model.is_some() {
            if settings.model.is_none() {
                settings.model.clone_from(&native.model);
                changed = true;
            }
            if settings.model == native.model
                && settings.thinking.is_none()
                && native.thinking.is_some()
            {
                settings.thinking.clone_from(&native.thinking);
                changed = true;
            }
        }
        changed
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
