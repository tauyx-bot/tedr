use crate::timeline::ChatView;
use chat_list::{Document, Ink};
use gpui::{AppContext, Context, SharedString};
use hashlink::LinkedHashMap;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Job {
    pub text: SharedString,
    pub user: bool,
}
struct Cached {
    doc: Option<Document>,
    cost: usize,
}
#[derive(Default)]
pub(crate) struct Cache {
    pub docs: std::rc::Rc<std::cell::RefCell<Documents>>,
    pub scanned: Option<(u64, u64, usize)>,
}
#[derive(Default)]
pub(crate) struct Documents {
    pending: std::collections::HashMap<Job, Vec<(gpui::WeakEntity<ChatView>, u64)>>,
    deferred: Vec<gpui::WeakEntity<ChatView>>,
    entries: LinkedHashMap<Job, Cached>,
    bytes: usize,
}
impl Cache {
    fn insert(&self, job: Job, doc: Option<Document>) {
        self.docs.borrow_mut().insert(job, doc);
    }
    pub fn contains(&self, job: &Job) -> bool {
        let docs = self.docs.borrow();
        // Staged text can be drawn now, but a second reader still needs the final textures.
        docs.entries.contains_key(job) && !docs.pending.contains_key(job)
    }
}
impl Documents {
    #[cfg(test)]
    pub(crate) fn occupancy(&self) -> (usize, usize) {
        (self.entries.len(), self.bytes)
    }
    #[cfg(test)]
    pub(crate) fn outstanding(&self) -> (usize, usize) {
        (
            self.pending.len(),
            self.pending.values().map(Vec::len).sum(),
        )
    }
    pub fn get(&self, body: &SharedString, user: bool) -> Option<&Document> {
        self.entries
            .get(&Job {
                text: body.clone(),
                user,
            })?
            .doc
            .as_ref()
    }
    fn insert(&mut self, job: Job, doc: Option<Document>) {
        let cost = doc.as_ref().map_or(0, Document::texture_bytes);
        if let Some(previous) = self.entries.insert(job, Cached { doc, cost }) {
            self.bytes -= previous.cost;
        }
        self.bytes += cost;
        while (self.entries.len() > 256 || self.bytes > 32 * 1024 * 1024)
            && self.entries.len() > 1
            && let Some((_, old)) = self.entries.pop_front()
        {
            self.bytes -= old.cost;
        }
    }
}
#[test]
fn replacing_and_evicting_documents_releases_the_old_keys() {
    let cache = Cache::default();
    let key = |i: usize| Job {
        text: format!("# {i}").into(),
        user: false,
    };
    for i in 0..256 {
        cache.insert(key(i), None);
    }
    cache.insert(key(0), None);
    cache.insert(key(256), None);
    assert!(cache.contains(&key(0)));
    assert!(!cache.contains(&key(1)));
    let docs = cache.docs.borrow();
    assert!(docs.entries.front().is_some_and(|(k, _)| k == &key(2)));
    assert_eq!(docs.entries.len(), 256);
    assert_eq!(docs.bytes, 0);
}

pub(crate) fn ink(p: crate::Palette) -> Ink {
    Ink {
        text: p.text,
        surface: p.hover,
        border: p.border,
        muted: p.muted,
        accent: p.accent,
        added: p.online,
        removed: 0xc93a3a,
    }
}
impl ChatView {
    pub(crate) fn chat_ink(&self) -> Ink {
        ink(self.p)
    }
    pub(super) fn prepare_rich(&mut self, cx: &mut Context<Self>) {
        #[cfg(all(windows, not(test), not(feature = "automation")))]
        if crate::tray::hidden() {
            return;
        }
        let Some((local, jobs)) = self.rich_jobs() else {
            return;
        };
        let mut changed = false;
        for job in jobs {
            let structured = job.text.len() <= 8192;
            let reader = cx.weak_entity();
            {
                let mut docs = self.rich.docs.borrow_mut();
                if let Some(waiting) = docs.pending.get_mut(&job) {
                    waiting.retain(|(v, _)| v != &reader);
                    waiting.push((reader, local));
                    continue;
                }
                if docs.pending.len() >= if structured { 8 } else { 2 } {
                    self.rich.scanned = None;
                    if !docs.deferred.contains(&reader) {
                        docs.deferred.push(reader);
                    }
                    continue;
                }
            }
            let ink = self.chat_ink();
            let finish = if structured {
                let Some((doc, finish)) = Document::staged(&job.text, job.user, ink) else {
                    self.rich.insert(job, None);
                    continue;
                };
                self.remeasure_rich(&job);
                self.rich.insert(job.clone(), Some(doc));
                changed = true;
                if finish.is_none() {
                    continue;
                }
                finish
            } else {
                None
            };
            let staged = finish.is_some();
            self.rich
                .docs
                .borrow_mut()
                .pending
                .insert(job.clone(), vec![(reader, local)]);
            let shared = std::rc::Rc::downgrade(&self.rich.docs);
            cx.spawn(async move |_, cx| {
                let (job, doc) = cx
                    .background_spawn(async move {
                        let doc = match finish {
                            Some(finish) => Some(finish()),
                            None => Document::prepare(&job.text, job.user, ink),
                        };
                        (job, doc)
                    })
                    .await;
                let Some(shared) = shared.upgrade() else {
                    return;
                };
                let new_structure = !staged && doc.is_some();
                let measure = new_structure || doc.as_ref().is_some_and(|d| d.texture_bytes() != 0);
                let (mut waiting, deferred) = {
                    let mut docs = shared.borrow_mut();
                    let waiting = docs.pending.remove(&job).unwrap_or_default();
                    (waiting, std::mem::take(&mut docs.deferred))
                };
                waiting.retain(|(reader, local)| {
                    reader
                        .read_with(cx, |view, _| view.rich_target(*local, &job))
                        .unwrap_or(false)
                });
                if !waiting.is_empty() {
                    shared.borrow_mut().insert(job.clone(), doc);
                } else if staged {
                    let mut docs = shared.borrow_mut();
                    if let Some(partial) = docs.entries.remove(&job) {
                        docs.bytes -= partial.cost;
                    }
                }
                for (reader, _) in waiting {
                    let _ = reader.update(cx, |view, cx| {
                        if measure {
                            view.remeasure_rich(&job);
                        }
                        if new_structure && let Some(chat) = &mut view.chat {
                            chat.sync_reading(&view.rich);
                        }
                        cx.notify();
                    });
                }
                for reader in deferred {
                    let _ = reader.update(cx, |_, cx| cx.notify());
                }
            })
            .detach();
        }
        if changed && let Some(chat) = &mut self.chat {
            chat.sync_reading(&self.rich);
        }
        if self.rich.scanned.is_none() && self.rich.docs.borrow().pending.is_empty() {
            cx.notify();
        }
    }
}
