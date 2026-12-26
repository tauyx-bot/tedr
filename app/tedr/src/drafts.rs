use std::collections::{HashMap, HashSet};

pub type Key = (String, String);
pub type Rows = Vec<(String, String, String)>;

pub fn backend<T>(demo: bool, open: impl FnOnce() -> T) -> Option<T> {
    (!demo).then(open)
}

#[derive(Default)]
pub struct Restore {
    // A cleared field is an edit too. Keep its key until the initial load arrives.
    edited: HashSet<Key>,
    waiting: HashMap<Key, String>,
    pub loaded: bool,
    pub failed: bool,
}

impl Restore {
    pub fn edit(&mut self, key: &Key) {
        self.waiting.remove(key);
        if !self.loaded {
            self.edited.insert(key.clone());
        }
    }

    pub fn load(&mut self, rows: Rows) {
        if self.loaded {
            return;
        }
        self.failed = false;
        for (machine, session, text) in rows {
            let key = (machine, session);
            if !text.is_empty() && !self.edited.contains(&key) {
                if self.waiting.len() >= 4096 {
                    self.failed = true;
                    break;
                }
                self.waiting.insert(key, text);
            }
        }
        self.edited.clear();
        self.loaded = true;
    }

    pub fn take(&mut self, key: &Key) -> Option<String> {
        self.waiting.remove(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_never_opens_backend() {
        assert_eq!(backend(true, || -> bool { panic!("unexpected TCP") }), None);
        assert_eq!(backend(false, || true), Some(true));
    }

    #[test]
    fn late_load_skips_edits_including_clear_and_scopes_by_machine() {
        let mut restore = Restore::default();
        let a: Key = ("a".into(), "1".into());
        let b: Key = ("b".into(), "1".into());
        restore.edit(&a);
        restore.edit(&a); // user cleared the field
        restore.load(vec![
            (a.0.clone(), a.1.clone(), "old".into()),
            (b.0.clone(), b.1.clone(), "中文\n草稿".into()),
        ]);
        assert_eq!(restore.take(&a), None);
        assert_eq!(restore.take(&b).as_deref(), Some("中文\n草稿"));
        assert_eq!(restore.take(&b), None);
    }

    #[test]
    fn duplicate_load_cannot_restore_stale_text() {
        let mut restore = Restore::default();
        let key: Key = ("a".into(), "s".into());
        let rows = vec![(key.0.clone(), key.1.clone(), "old".into())];
        restore.load(rows.clone());
        restore.edit(&key);
        restore.load(rows);
        assert_eq!(restore.take(&key), None);
    }
}
