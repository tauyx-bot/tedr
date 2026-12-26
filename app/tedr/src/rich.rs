use crate::Desk;
use chat_list::{Document, Ink};
use gpui::{AppContext, Context, SharedString};
use std::{collections::VecDeque, time::Duration};

#[derive(Clone, PartialEq)]
pub(crate) struct Job {
    pub text: SharedString,
    pub user: bool,
}
struct Cached {
    job: Job,
    doc: Option<Document>,
    cost: usize,
}
#[derive(Default)]
pub(crate) struct Cache {
    pub(crate) bookmarks: VecDeque<crate::timeline::Bookmark>,
    entries: VecDeque<Cached>,
    bytes: usize,
}
impl Cache {
    pub fn contains(&self, job: &Job) -> bool {
        self.entries.iter().any(|e| e.job == *job)
    }
    pub fn get(&self, body: &SharedString, user: bool) -> Option<&Document> {
        self.entries
            .iter()
            .rev()
            .find(|e| e.job.user == user && e.job.text == *body)?
            .doc
            .as_ref()
    }
    fn insert(&mut self, job: Job, doc: Option<Document>) {
        let cost = doc.as_ref().map_or(0, Document::texture_bytes);
        while self.entries.len() >= 256 || self.bytes + cost > 32 * 1024 * 1024 {
            let Some(old) = self.entries.pop_front() else {
                break;
            };
            self.bytes -= old.cost;
        }
        self.bytes += cost;
        self.entries.push_back(Cached { job, doc, cost });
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
                            surface: if p.canvas == tedr_theme::DARK.canvas {
                                0x1e1f23
                            } else {
                                0xf7f8fa
                            },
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
