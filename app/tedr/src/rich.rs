use crate::Desk;
use chat_list::{Document, Ink};
use gpui::{AppContext, Context, SharedString};
use std::collections::VecDeque;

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
    entries: std::collections::HashMap<Job, Cached>,
    order: VecDeque<Job>,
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
        if self.contains(&job) {
            return;
        }
        let cost = doc.as_ref().map_or(0, Document::texture_bytes);
        while self.entries.len() >= 256 || self.bytes + cost > 32 * 1024 * 1024 {
            let Some(old) = self
                .order
                .pop_front()
                .and_then(|key| self.entries.remove(&key))
            else {
                break;
            };
            self.bytes -= old.cost;
        }
        self.bytes += cost;
        self.order.push_back(job.clone());
        self.entries.insert(job, Cached { doc, cost });
    }
}
impl Desk {
    pub(super) fn prepare_rich(&mut self, cx: &mut Context<Self>) {
        #[cfg(all(windows, not(feature = "automation")))]
        if crate::tray::hidden() {
            return;
        }
        if self.rich.pending.len() >= 2 {
            return;
        }
        let Some(jobs) = self.rich_jobs() else { return };
        for job in jobs {
            if self.rich.pending.contains(&job) {
                continue;
            }
            if self.rich.pending.len() >= 2 {
                self.rich.scanned = None;
                break;
            }
            self.rich.pending.push(job.clone());
            let p = self.p;
            let ink = Ink {
                text: p.text,
                surface: p.hover,
                border: p.border,
                muted: p.muted,
                accent: p.accent,
            };
            cx.spawn(async move |this, cx| {
                let (job, doc) = cx
                    .background_spawn(async move {
                        let doc = Document::prepare(&job.text, job.user, ink);
                        (job, doc)
                    })
                    .await;
                let _ = this.update(cx, |desk, cx| {
                    desk.rich.pending.retain(|j| j != &job);
                    desk.remeasure_rich(&job);
                    desk.rich.insert(job, doc);
                    if let Some(chat) = &mut desk.chat {
                        chat.sync_reading(&desk.rich);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }
}
