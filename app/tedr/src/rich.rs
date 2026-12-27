use crate::Desk;
use chat_list::{Document, Ink};
use gpui::{AppContext, Context, SharedString};
use std::{collections::VecDeque, time::Duration};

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
    pub(crate) bookmarks: VecDeque<crate::timeline::Bookmark>,
    entries: std::collections::HashMap<Job, Cached>,
    order: VecDeque<Job>,
    pub scanned: Option<(u64,u64,usize)>,
    bytes: usize,
}
impl Cache {
    pub fn contains(&self, job: &Job) -> bool {
        self.entries.contains_key(job)
    }
    pub fn get(&self, body: &SharedString, user: bool) -> Option<&Document> {
        self.entries.get(&Job { text: body.clone(), user })?.doc.as_ref()
    }
    fn insert(&mut self, job: Job, doc: Option<Document>) {
        if self.contains(&job) { return; }
        let cost = doc.as_ref().map_or(0, Document::texture_bytes);
        while self.entries.len() >= 256 || self.bytes + cost > 32 * 1024 * 1024 {
            let Some(old) = self.order.pop_front().and_then(|key| self.entries.remove(&key)) else {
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
    pub(super) fn start_rich(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(24))
                    .await;
                let Ok(Some((jobs, ink))) = this.update(cx, |desk, _| {
                    let jobs = desk.rich_jobs();
                    let p = desk.p;
                    Some((
                        jobs?,
                        Ink {
                            text: p.text,
                            surface: p.hover,
                            border: p.border,
                            muted: p.muted,
                            accent: p.accent,
                        },
                    ))
                }) else {
                    if this.upgrade().is_none() {
                        break;
                    }
                    continue;
                };
                let ready = cx
                    .background_spawn(async move {
                        jobs.into_iter()
                            .map(|job| {
                                let doc = Document::prepare(&job.text, job.user, ink);
                                (job, doc)
                            })
                            .collect::<Vec<_>>()
                    })
                    .await;
                if this
                    .update(cx, |desk, cx| {
                        for (job, doc) in ready {
                            desk.remeasure_rich(&job);
                            desk.rich.insert(job, doc);
                        }
                        if let Some(chat) = &mut desk.chat {
                            chat.sync_reading(&desk.rich);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
}
