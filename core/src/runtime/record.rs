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

fn relation(record: &V) -> Option<tedr_protocol::SessionRelation> {
    if record["agent"] != "codex" {
        return None;
    }
    // Orca non-user origin: only trust unambiguous union tags, never fork metadata.
    let kind = text(&record["threadSource"]);
    if kind.eq_ignore_ascii_case("user") {
        return None;
    }
    let source = &record["source"];
    let (tag, meta) = source
        .as_object()
        .filter(|v| v.len() == 1)
        .and_then(|v| v.iter().next())
        .filter(|(_, v)| v.is_object() || v.is_string())
        .map(|(k, v)| (k.as_str(), v))
        .unwrap_or((text(source), &V::Null));
    let side_chat =
        matches!(tag, "sideChat" | "side_chat") || matches!(kind, "side_chat" | "sideChat");
    let edge = record["spawnParent"].as_str().filter(|s| !s.is_empty());
    if edge.is_none()
        && !side_chat
        && !tag.eq_ignore_ascii_case("subagent")
        && !kind.eq_ignore_ascii_case("subagent")
    {
        return None;
    }
    let meta = meta
        .get("thread_spawn")
        .or_else(|| meta.get("threadSpawn"))
        .unwrap_or(meta);
    let parent = edge
        .or_else(|| meta["parent_thread_id"].as_str())
        .or_else(|| meta["parentThreadId"].as_str())
        .or_else(|| record["parentThreadId"].as_str())
        .filter(|id| !id.is_empty() && *id != record["native"])
        .map(|id| key("codex", id));
    let label = [
        &meta["agent_nickname"],
        &meta["agentNickname"],
        &record["agentNickname"],
        &meta["agent_role"],
        &meta["agentRole"],
        &record["agentRole"],
        &meta["agent_type"],
    ]
    .into_iter()
    .filter_map(V::as_str)
    .map(str::trim)
    .find(|s| !s.is_empty())
    .map(str::to_owned);
    Some(tedr_protocol::SessionRelation {
        parent,
        side_chat,
        label,
    })
}

#[test]
fn explicit_origin_is_required_for_children() {
    for source in [
        json!({"sideChat":null}),
        json!({"subagent":{},"user":{}}),
        json!("cli"),
    ] {
        assert!(
            relation(&json!({"agent":"codex","source":source,"parentThreadId":"fork"})).is_none()
        );
    }
    assert!(
        relation(&json!({"agent":"codex","threadSource":"user","source":"subagent"})).is_none()
    );
    for (kind, side) in [("side_chat", true), ("subagent", false)] {
        let link = relation(&json!({"agent":"codex","threadSource":kind,"parentThreadId":"root"}))
            .unwrap();
        assert_eq!(link.parent.as_deref(), Some("local:codex:root"));
        assert_eq!(link.side_chat, side);
    }
    let live=relation(&json!({"agent":"codex","source":{"subAgent":{"thread_spawn":{"parent_thread_id":"root"}}}})).unwrap();
    assert_eq!(live.parent.as_deref(), Some("local:codex:root"));
}

impl Record {
    pub fn from_history(record: &V) -> Self {
        let agent = text(&record["agent"]);
        let native = text(&record["native"]);
        let settings = Deserialize::deserialize(&record["settings"]).unwrap_or_default();
        Self {
            native: native.into(),
            path: record["path"].as_str().map(PathBuf::from),
            view: Session {
                relation: relation(record),
                machine_id: "local".into(),
                id: key(agent, native),
                agent: agent.into(),
                title: if agent == "codex" {
                    history::codex_title(text(&record["title"])).unwrap_or_default()
                } else {
                    text(&record["title"]).into()
                },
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
        if idle
            && self.view.write_state != WriteState::Writable
            && self.view.agent == "codex"
            && self.path == found.path
            && (self.view.external_turn != found.view.external_turn
                || self.view.external_turn_id != found.view.external_turn_id)
        {
            self.view.external_turn = found.view.external_turn;
            self.view
                .external_turn_id
                .clone_from(&found.view.external_turn_id);
            changed = true;
        }
        if let Some(mut next) = found.view.relation.clone() {
            if let Some(old) = &self.view.relation {
                if next.parent.is_none() {
                    next.parent.clone_from(&old.parent);
                }
                if next.label.is_none() {
                    next.label.clone_from(&old.label);
                }
            }
            if self.view.relation.as_ref() != Some(&next) {
                self.view.relation = Some(next);
                changed = true;
            }
        }
        if self.view.agent == "codex"
            && !found.view.title.is_empty()
            && self.view.title != found.view.title
            && history::codex_title(&self.view.title).as_deref() != Some(self.view.title.as_str())
        {
            self.view.title.clone_from(&found.view.title);
            changed = true;
        }
        if idle && found.view.updated_at > self.view.updated_at {
            self.view.updated_at = found.view.updated_at;
            if !found.view.title.is_empty() {
                self.view.title.clone_from(&found.view.title);
            }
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
