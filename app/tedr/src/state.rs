use tedr_protocol::{Session, Snapshot, Update};

fn directory_key(path: &str) -> String {
    if path.starts_with(r"\\") || path.as_bytes().get(1) == Some(&b':') {
        let path = path.replace('/', "\\").to_lowercase();
        let path = path.trim_end_matches('\\');
        if let Some(unc) = path.strip_prefix(r"\\?\unc\") {
            return format!(r"\\{unc}");
        }
        return path.strip_prefix(r"\\?\").unwrap_or(path).to_owned();
    }
    path.to_owned()
}

#[derive(PartialEq, Debug, Clone, Copy)]
pub enum Link {
    Demo,
    Waiting,
    Live,
    Offline,
    Incompatible,
}

pub struct State {
    pub(crate) relations_changed: bool,
    pub deliveries: Vec<tedr_protocol::Delivery>,
    pub recent: Vec<(String, String)>,
    pub removed: std::collections::HashSet<(String, String)>,
    pub project: Option<String>,
    pub font: u8,
    pub touched: bool,
    pub data: Snapshot,
    pub machine: Option<String>,
    pub sessions: Vec<Session>,
    pub current: Option<Session>,
    pub link: Link,
}

impl State {
    pub fn new(data: Snapshot, link: Link) -> Self {
        let mut view = Self {
            relations_changed: true,
            deliveries: Vec::new(),
            recent: Vec::new(),
            removed: Default::default(),
            project: None,
            font: 15,
            touched: false,
            data,
            machine: None,
            sessions: vec![],
            current: None,
            link,
        };
        view.select(None, None);
        view
    }
    pub fn select(&mut self, machine: Option<&str>, session: Option<&str>) {
        let before = self.machine.clone();
        self.machine = self
            .data
            .machines
            .iter()
            .find(|m| Some(m.id.as_str()) == machine)
            .or(self.data.machines.first())
            .map(|m| m.id.clone());
        if before != self.machine {
            self.project = None;
        }
        let projects = self
            .data
            .projects
            .iter()
            .filter(|p| Some(&p.machine) == self.machine.as_ref())
            .map(|p| (directory_key(&p.path), &p.path))
            .collect::<std::collections::HashMap<_, _>>();
        if !self.removed.is_empty() {
            self.data
                .sessions
                .retain(|s| !self.removed.contains(&(s.machine_id.clone(), s.id.clone())));
        }
        self.sessions = self
            .data
            .sessions
            .iter()
            .filter(|s| s.relation.is_none() && Some(&s.machine_id) == self.machine.as_ref())
            .cloned()
            .collect();
        for s in &mut self.sessions {
            if let Some(path) = projects.get(&directory_key(&s.cwd)) {
                s.cwd.clone_from(path);
            }
        }
        self.sessions.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        let session = session.or_else(|| {
            self.recent
                .iter()
                .find(|(m, _)| Some(m) == self.machine.as_ref())
                .map(|(_, id)| id.as_str())
        });
        let eligible = |s: &&Session| self.project.as_ref().is_none_or(|path| &s.cwd == path);
        self.current = self
            .sessions
            .iter()
            .filter(eligible)
            .find(|s| Some(s.id.as_str()) == session)
            .or_else(|| self.sessions.iter().find(eligible))
            .cloned();
    }
    pub fn choose(&mut self, machine: &str, session: Option<&str>, project: Option<String>) {
        self.touched = true;
        self.project = project;
        self.select(Some(machine), session);
        if let Some(s) = &self.current {
            let key = (machine.to_string(), s.id.clone());
            self.recent.retain(|v| v.0 != machine);
            self.recent.insert(0, key);
            self.recent.truncate(64);
        }
    }
    pub fn recent_sessions(&self) -> Vec<&Session> {
        let projects = self
            .data
            .projects
            .iter()
            .filter(|p| Some(&p.machine) == self.machine.as_ref())
            .map(|p| p.path.as_str())
            .collect::<std::collections::HashSet<_>>();
        self.sessions
            .iter()
            .filter(|s| !projects.contains(s.cwd.as_str()))
            .collect()
    }
    pub fn projects(&self) -> Vec<String> {
        let mut items = self
            .data
            .projects
            .iter()
            .filter(|p| Some(&p.machine) == self.machine.as_ref())
            .collect::<Vec<_>>();
        items.sort_by_key(|p| !p.favorite);
        items.into_iter().map(|p| p.path.clone()).collect()
    }
    pub fn restore(&mut self, prefs: tedr_protocol::drafts::Preferences) {
        self.removed.extend(prefs.removed);
        if self.touched {
            let machine = self.machine.clone();
            let id = self.current.as_ref().map(|s| s.id.clone());
            self.select(machine.as_deref(), id.as_deref());
            return;
        }
        if (13..=18).contains(&prefs.font) {
            self.font = prefs.font;
        }
        self.recent = prefs.recent.into_iter().take(64).collect();
        if prefs.machine.is_some() {
            self.machine = prefs.machine.clone();
            self.project = prefs.project;
            if self.data.machines.is_empty() {
                return;
            }
        }
        self.select(prefs.machine.as_deref(), None);
    }
    pub fn apply(&mut self, update: Update) {
        self.link = match update {
            Update::Delivery(event) => {
                self.deliveries.retain(|e| e.request_id != event.request_id);
                if self.deliveries.len() >= 1024 {
                    self.deliveries.remove(0);
                }
                self.deliveries.push(event);
                self.link
            }
            Update::Snapshot(data) => {
                self.relations_changed |= self.data.sessions.len() != data.sessions.len()
                    || self
                        .data
                        .sessions
                        .iter()
                        .zip(&data.sessions)
                        .any(|(old, new)| {
                            old.machine_id != new.machine_id
                                || old.id != new.id
                                || old.agent != new.agent
                                || old.relation.as_ref().map(|r| &r.parent)
                                    != new.relation.as_ref().map(|r| &r.parent)
                                || (new.relation.is_some() && old.updated_at != new.updated_at)
                        });
                if data.machines.is_empty() {
                    self.data = data;
                    self.sessions.clear();
                    self.current = None;
                    self.link = Link::Waiting;
                    return;
                }
                let machine = self.machine.clone();
                let old = self.current.take();
                self.data = data;
                self.select(machine.as_deref(), old.as_ref().map(|s| s.id.as_str()));
                // An open reader survives removal from the index; it never rejoins the list.
                if self.touched
                    && let Some(mut reader) = old
                    && Some(&reader.machine_id) == self.machine.as_ref()
                    && !self.data.sessions.iter().any(|s| {
                        s.machine_id == reader.machine_id
                            && s.id == reader.id
                            && s.relation.is_some()
                    })
                    && !self.sessions.iter().any(|s| s.id == reader.id)
                {
                    reader.write_state = tedr_protocol::WriteState::Unavailable;
                    reader.write_reason = "此会话已不在活动列表中".into();
                    reader.settings.confirmed = false;
                    reader.capabilities.retain(|c| c == "timeline");
                    reader.actions.clear();
                    reader.approval = None;
                    reader.questionnaire = None;
                    self.current = Some(reader);
                }
                Link::Live
            }
            Update::Disconnected | Update::Restart => Link::Offline,
            Update::Incompatible => Link::Incompatible,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tedr_protocol::Machine;
    fn fixture() -> Snapshot {
        Snapshot {
            catalogs: vec![],
            projects: vec![],
            machines: ["a", "b"]
                .map(|id| Machine {
                    providers: vec![],
                    detail: None,
                    id: id.into(),
                    name: id.into(),
                    online: true,
                })
                .into(),
            sessions: [("a", "1"), ("a", "2"), ("b", "1")]
                .map(|(machine, id)| Session {
                    external_turn: None,
                    external_turn_id: String::new(),
                    relation: None,
                    updated_at: 0,
                    questionnaire: None,
                    approval: None,
                    actions: vec![],
                    settings: Default::default(),
                    write_state: tedr_protocol::WriteState::Writable,
                    write_reason: String::new(),
                    agent: "codex".into(),
                    time: String::new(),
                    machine_id: machine.into(),
                    id: id.into(),
                    title: machine.into(),
                    status: tedr_protocol::SessionStatus::Unknown,
                    cwd: String::new(),
                    capabilities: vec![],
                })
                .into(),
        }
    }
    #[test]
    fn relation_projection_tracks_order_and_parent_not_status() {
        let mut state = State::new(fixture(), Link::Live);
        state.relations_changed = false;
        let mut next = fixture();
        next.sessions[1].status = tedr_protocol::SessionStatus::Working;
        next.sessions[1].updated_at = 3;
        state.apply(Update::Snapshot(next));
        assert!(!state.relations_changed);
        let mut next = fixture();
        next.sessions.swap(0, 1);
        state.apply(Update::Snapshot(next));
        assert!(state.relations_changed);
        state.apply(Update::Snapshot(fixture()));
        state.relations_changed = false;
        let mut next = fixture();
        next.sessions[1].relation = Some(tedr_protocol::SessionRelation {
            parent: Some("1".into()),
            side_chat: false,
            label: None,
        });
        state.apply(Update::Snapshot(next.clone()));
        state.apply(Update::Snapshot(next));
        assert!(state.relations_changed);
    }
    #[test]
    fn late_child_relation_leaves_main_selection_and_recent_list() {
        let mut state = State::new(fixture(), Link::Live);
        state.choose("a", Some("1"), None);
        let mut next = fixture();
        next.sessions[0].relation = Some(tedr_protocol::SessionRelation {
            label: None,
            parent: Some("2".into()),
            side_chat: true,
        });
        state.apply(Update::Snapshot(next));
        assert_eq!(state.current.as_ref().unwrap().id, "2");
        assert!(state.recent_sessions().iter().all(|s| s.id != "1"));
        state.select(Some("b"), Some("1"));
        assert_eq!(state.current.unwrap().id, "1");
    }

    #[test]
    fn project_selection_and_recency_are_machine_scoped() {
        let mut data = fixture();
        data.sessions[0].cwd = "one".into();
        data.sessions[1].cwd = "two".into();
        data.sessions[2].cwd = "two".into();
        let mut s = State::new(data, Link::Live);
        s.choose("a", None, Some("two".into()));
        assert_eq!(s.current.as_ref().unwrap().id, "2");
        s.choose("b", None, None);
        assert!(s.projects().is_empty());
        s.choose("a", None, None);
        assert_eq!(s.current.as_ref().unwrap().id, "2");
        assert_eq!(s.sessions[0].id, "1", "selection must not reorder history");
        s.restore(tedr_protocol::drafts::Preferences {
            machine: Some("b".into()),
            ..Default::default()
        });
        assert_eq!(s.machine.as_deref(), Some("a"));
    }
    #[test]
    fn recent_excludes_only_exact_project_matches_even_when_collapsed() {
        let mut data = fixture();
        data.sessions[0].cwd = r"\\?\C:\Project".into();
        data.sessions[1].cwd = "C:/project/sub".into();
        data.sessions[2].cwd = "one".into();
        data.projects.push(tedr_protocol::drafts::Project {
            machine: "a".into(),
            path: "c:/project/".into(),
            name: "test".into(),
            favorite: false,
            collapsed: true,
        });
        let mut s = State::new(data, Link::Live);
        s.select(Some("a"), None);
        assert_eq!(s.recent_sessions().len(), 1);
        assert_eq!(s.recent_sessions()[0].id, "2");
        s.select(Some("b"), None);
        assert_eq!(s.recent_sessions().len(), 1);
        s.select(Some("a"), None);
        s.data.projects.clear();
        assert_eq!(s.recent_sessions().len(), 2);
    }
    #[test]
    fn removed_topics_stay_removed_after_snapshot() {
        let mut s = State::new(fixture(), Link::Live);
        s.restore(tedr_protocol::drafts::Preferences {
            removed: [("a".into(), "1".into())].into(),
            ..Default::default()
        });
        s.apply(Update::Snapshot(fixture()));
        assert_eq!(s.sessions.len(), 1);
        assert_eq!(s.sessions[0].id, "2");
        assert_eq!(
            directory_key(r"\\?\UNC\Server\Share"),
            directory_key(r"\\server\share")
        );
        assert_ne!(directory_key("/home/A"), directory_key("/home/a"));
    }
    #[test]
    fn pin_order_is_machine_scoped_and_outside_recent_pages() {
        let sample = fixture().sessions[0].clone();
        let rows: Vec<_> = (0..23)
            .map(|i| Session {
                id: i.to_string(),
                updated_at: 100 - i,
                ..sample.clone()
            })
            .collect();
        let mut nav = crate::sidebar::Navigation::default();
        nav.pinned = vec![
            ("b".into(), "0".into()),
            ("a".into(), "22".into()),
            ("a".into(), "2".into()),
        ];
        let (pins, rest) = nav.split_pins(&rows);
        assert_eq!(
            pins.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["22", "2"]
        );
        assert_eq!(rest.len(), 21);
        assert_eq!(rest[0].id, "0");
        assert_eq!(crate::sidebar::recent_limit(&rest, None), 20);
        nav.pinned.clear();
        assert_eq!(nav.split_pins(&rows).1[2].id, "2");
    }
    #[test]
    fn recent_pages_keep_order_when_selecting_and_inserting() {
        for count in [0, 19, 20, 21, 45] {
            let mut data = fixture();
            let sample = data.sessions[0].clone();
            data.sessions = (0..count)
                .rev()
                .map(|n| Session {
                    id: format!("s{n:02}"),
                    updated_at: 100 - n / 2,
                    ..sample.clone()
                })
                .collect();
            let mut state = State::new(data, Link::Live);
            let keys = |s: &State| s.sessions.iter().map(|v| v.id.clone()).collect::<Vec<_>>();
            let before = keys(&state);
            state.choose("a", Some("s12"), None);
            assert_eq!(before, keys(&state));
            let rows = state.recent_sessions();
            let mut cursor = None;
            for end in [20, 40, 60] {
                assert_eq!(
                    crate::sidebar::recent_limit(&rows, cursor.as_ref()),
                    end.min(rows.len())
                );
                if end >= rows.len() {
                    break;
                }
                let next = rows[(end + 20).min(rows.len()) - 1];
                cursor = Some((next.updated_at, next.id.clone()));
            }
        }
    }
    #[test]
    fn restore_before_first_machine_snapshot() {
        let mut s = State::new(
            Snapshot {
                catalogs: vec![],
                projects: vec![],
                machines: vec![],
                sessions: vec![],
            },
            Link::Waiting,
        );
        s.restore(tedr_protocol::drafts::Preferences {
            machine: Some("b".into()),
            project: Some("/srv/project".into()),
            ..Default::default()
        });
        s.apply(Update::Snapshot(fixture()));
        assert_eq!(s.machine.as_deref(), Some("b"));
        assert_eq!(s.project.as_deref(), Some("/srv/project"));
        assert!(s.current.is_none());
    }
    #[test]
    fn scoped_selection() {
        let mut s = State::new(fixture(), Link::Live);
        s.select(Some("b"), Some("1"));
        assert_eq!(s.current.as_ref().unwrap().title, "b");
        assert_eq!(s.sessions.len(), 1);
    }
    #[test]
    fn hidden_reader_does_not_rejoin_index() {
        let mut s = State::new(fixture(), Link::Live);
        s.choose("a", Some("2"), None);
        let mut next = fixture();
        next.sessions.retain(|r| r.id != "2");
        s.apply(Update::Snapshot(next));
        assert_eq!(s.current.as_ref().unwrap().id, "2");
        assert_eq!(
            s.current.as_ref().unwrap().write_state,
            tedr_protocol::WriteState::Unavailable
        );
        assert!(!s.sessions.iter().any(|r| r.id == "2"));
        s.choose("a", Some("1"), None);
        assert_eq!(s.current.as_ref().unwrap().id, "1");
    }
    #[test]
    fn stale_then_recover() {
        let mut s = State::new(fixture(), Link::Live);
        s.select(Some("a"), Some("2"));
        for u in [
            Update::Disconnected,
            Update::Incompatible,
            Update::Snapshot(fixture()),
        ] {
            s.apply(u);
            assert_eq!(s.current.as_ref().unwrap().id, "2");
        }
        assert_eq!(s.link, Link::Live);
        let mut next = fixture();
        next.sessions.clear();
        s.apply(Update::Snapshot(next));
        assert!(s.current.is_none());
    }
}
