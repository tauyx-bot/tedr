use crate::Desk;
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
    pending: Vec<Job>,
    entries: LinkedHashMap<Job, Cached>,
    pub scanned: Option<(u64, u64, usize)>,
    bytes: usize,
}
impl Cache {
    pub fn contains(&self, job: &Job) -> bool {
        self.entries.contains_key(job)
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
    let mut cache = Cache::default();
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
    assert!(cache.entries.front().is_some_and(|(k, _)| k == &key(2)));
    assert_eq!(cache.entries.len(), 256);
    assert_eq!(cache.bytes, 0);
}

impl Desk {
    pub(crate) fn chat_ink(&self) -> Ink {
        let p = self.p;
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
    pub(super) fn prepare_rich(&mut self, cx: &mut Context<Self>) {
        #[cfg(all(windows, not(feature = "automation")))]
        if crate::tray::hidden() {
            return;
        }
        let Some((local, jobs)) = self.rich_jobs() else {
            return;
        };
        let mut changed = false;
        for job in jobs {
            if self.rich.pending.contains(&job) {
                continue;
            }
            let structured = job.text.len() <= 8192;
            if self.rich.pending.len() >= if structured { 8 } else { 2 } {
                self.rich.scanned = None;
                continue;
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
            self.rich.pending.push(job.clone());
            cx.spawn(async move |this, cx| {
                let (job, doc) = cx
                    .background_spawn(async move {
                        let doc = match finish {
                            Some(finish) => Some(finish()),
                            None => Document::prepare(&job.text, job.user, ink),
                        };
                        (job, doc)
                    })
                    .await;
                let _ = this.update(cx, |desk, cx| {
                    desk.rich.pending.retain(|j| j != &job);
                    if !desk.rich_target(local, &job) {
                        // Finish a shared provisional document without touching the active list.
                        if staged && desk.rich.contains(&job) {
                            desk.rich.insert(job, doc);
                        }
                        desk.rich.scanned = None;
                        cx.notify();
                        return;
                    }
                    let new_structure = !staged && doc.is_some();
                    if new_structure || doc.as_ref().is_some_and(|d| d.texture_bytes() != 0) {
                        desk.remeasure_rich(&job);
                    }
                    desk.rich.insert(job, doc);
                    if new_structure && let Some(chat) = &mut desk.chat {
                        chat.sync_reading(&desk.rich);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        if changed && let Some(chat) = &mut self.chat {
            chat.sync_reading(&self.rich);
        }
        if self.rich.scanned.is_none() && self.rich.pending.is_empty() {
            cx.notify();
        }
    }
}
