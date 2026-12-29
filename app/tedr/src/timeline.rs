mod actions;
mod cards;
mod model;
mod navigation;
mod sheprd_interaction;
mod sheprd_pictures;
mod sheprd_view;
mod viewport;
mod zeron_groups;
use crate::{Desk, Link};
use gpui::*;
use model::Transcript;
use std::collections::HashSet;
use std::time::Duration;
use tedr_protocol::timeline::Timeline;

#[derive(Default)]
struct Display {
    wrap: bool,
    code: HashSet<String>,
    menu: Option<SharedString>,
    copied: Option<String>,
}

pub(crate) struct Bookmark {
    view: Option<Box<(Transcript, sheprd_pictures::Pictures)>>,
    groups: HashSet<String>,
    expanded: HashSet<String>,
    display: Display,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Blank,
    Engaging,
    Active,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Paging {
    Idle,
    Loading,
    Failed,
}

pub(super) struct Chat {
    live: Option<Transcript>,
    subscription: u64,
    paging: Paging,
    nav: navigation::Navigator,
    loading_hint: bool,
    phase: Phase,
    local_id: u64,
    display: Display,
    restore: Option<Bookmark>,
    #[cfg(feature = "automation")]
    measure: (usize, f64),
    reading: chat_list::Reading,
    focus: FocusHandle,
    pictures: sheprd_pictures::Pictures,
    key: (String, String),
    data: Transcript,
    poll: Option<Task<()>>,
    active: bool,
    mode: tedr_protocol::WatchMode,
}

impl Chat {
    fn new(key: (String, String), phase: Phase, cx: &mut Context<Desk>) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            phase,
            local_id: NEXT.fetch_add(1, Ordering::Relaxed),
            key,
            loading_hint: false,
            nav: Default::default(),
            restore: None,
            display: Default::default(),
            live: None,
            subscription: 0,
            paging: Paging::Idle,
            #[cfg(feature = "automation")]
            measure: (0, 0.),
            focus: cx.focus_handle(),
            reading: Default::default(),
            pictures: Default::default(),
            data: Default::default(),
            poll: None,
            active: false,
            mode: tedr_protocol::WatchMode::ReadOnly,
        }
    }

    fn request_older(&mut self) {
        if self.paging != Paging::Loading {
            self.paging = if Timeline::history(self.subscription) {
                Paging::Loading
            } else {
                Paging::Failed
            };
        }
    }

    pub(crate) fn engage(&mut self, text: String) -> Option<u64> {
        if self.phase != Phase::Blank {
            return None;
        }
        self.phase = Phase::Engaging;
        self.data.begin_prompt(self.local_id, text);
        Some(self.local_id)
    }

    pub(crate) fn owns_send(&self, id: u64) -> bool {
        self.local_id == id && self.phase == Phase::Engaging
    }

    pub(crate) fn reject(&mut self) {
        self.phase = Phase::Blank;
        self.data = Transcript::default();
    }
}

impl Desk {
    #[cfg(test)]
    pub(crate) fn fixture_chat(&mut self, cx: &mut Context<Self>) -> ListState {
        use tedr_protocol::timeline::{Batch, Entry};
        let s = self.state.current.as_ref().unwrap();
        let mut chat = Chat::new((s.machine_id.clone(), s.id.clone()), Phase::Active, cx);
        chat.data.apply(Batch {
            reset: true,
            stale: false,
            has_more: Some(false),
            own_turn: None,
            reason: None,
            prepend: false,
            entries: (0..60)
                .map(|i| Entry {
                    id: i.to_string(),
                    text: format!("{} message {i}", s.id),
                    kind: if i % 2 == 0 { "user" } else { "assistant" }.into(),
                    ..Default::default()
                })
                .collect(),
        });
        chat.sync_reading(&self.rich);
        let list = chat.data.feed.list.clone();
        self.chat = Some(chat);
        list
    }
    pub(crate) fn pending_send(
        &mut self,
        key: &(String, String),
        id: &str,
        text: Option<&String>,
        cx: &mut Context<Self>,
    ) {
        let Some(c) = self
            .chat
            .as_mut()
            .filter(|c| &c.key == key && c.phase == Phase::Active)
        else {
            return;
        };
        if text.is_some() {
            c.resume_live();
        }
        c.data.pending_send(id, text);
        c.sync_reading(&self.rich);
        cx.notify();
    }
    pub(crate) fn engaging(&self) -> bool {
        self.chat
            .as_ref()
            .is_some_and(|c| c.phase == Phase::Engaging)
    }

    pub(crate) fn bind_chat(&mut self, machine: &str, id: &str) {
        let Some(chat) = self
            .chat
            .as_mut()
            .filter(|c| c.phase == Phase::Engaging && c.key.0 == machine)
        else {
            return;
        };
        let key = (machine.to_owned(), id.to_owned());
        if let Some(field) = self.drafts.remove(&chat.key) {
            self.drafts.insert(key.clone(), field);
        }
        chat.key = key;
    }
    pub(super) fn mark_read(&mut self) {
        if let Some(chat) = &self.chat
            && chat.data.loaded
            && chat.data.feed.following()
        {
            self.settings.unread.remove(&chat.key);
        }
    }
    pub(super) fn copy_last_answer(&mut self, cx: &mut Context<Self>) {
        if let Some(chat) = &self.chat {
            let busy = self.state.current.as_ref().is_some_and(|s| {
                matches!(
                    s.status,
                    tedr_protocol::SessionStatus::Working | tedr_protocol::SessionStatus::Blocked
                )
            });
            if let Some(parts) = chat
                .data
                .rows
                .iter()
                .rev()
                .skip_while(|r| busy && r.kind.as_ref() != "user")
                .find_map(|r| r.answer.as_deref())
            {
                self.copy_chat("last-answer".into(), chat.data.answer(parts), cx);
            }
        }
    }
    pub(crate) fn release_chat_images(&mut self, cx: &mut App) {
        if let Some(chat) = self.chat.take() {
            chat.pictures.release(cx);
        }
        for (_, mark) in self.bookmarks.drain() {
            if let Some(view) = mark.view {
                view.1.release(cx);
            }
        }
    }

    pub(crate) fn remember_chat(&mut self, cx: &mut Context<Self>) {
        let Some(mut chat) = self.chat.take() else {
            return;
        };
        chat.leave_navigation();
        if chat.phase != Phase::Active || !chat.data.loaded {
            chat.pictures.release(cx);
            return;
        }
        chat.pictures.suspend(cx);
        chat.display.menu = None;
        chat.display.copied = None;
        let cache = &mut self.bookmarks;
        let cacheable = !chat.data.pending_prompt() && chat.data.sending.is_none();
        let mark = Bookmark {
            groups: chat.data.groups.clone(),
            expanded: chat.data.expanded.clone(),
            display: chat.display,
            view: if cacheable {
                Some(Box::new((chat.data, chat.pictures)))
            } else {
                chat.pictures.release(cx);
                None
            },
        };
        if let Some(view) = cache.insert(chat.key, mark).and_then(|b| b.view) {
            view.1.release(cx);
        }
        let mut budget = 48usize * 1024 * 1024;
        for (i, mark) in cache.values_mut().rev().enumerate() {
            if let Some(view) = &mark.view {
                let cost = view.0.size * 2 + view.0.rows.len() * 512 + view.1.bytes();
                if i >= 6 || cost > budget {
                    if let Some(evicted) = mark.view.take() {
                        evicted.1.release(cx);
                    }
                } else {
                    budget -= cost;
                }
            }
        }
        if cache.len() > 32 {
            cache.pop_front();
        }
    }
    #[cfg(feature = "automation")]
    pub(super) fn last_batch(&self) -> (usize, f64) {
        self.chat.as_ref().map_or((0, 0.), |chat| chat.measure)
    }
    #[cfg(feature = "automation")]
    pub(super) fn selected_text(&self) -> Option<String> {
        self.chat.as_ref()?.reading.text()
    }
    #[cfg(feature = "automation")]
    pub(super) fn timeline_rows(&self) -> usize {
        self.chat.as_ref().map_or(0, |chat| chat.data.rows.len())
    }
    #[cfg(feature = "automation")]
    pub(super) fn reading_metrics(&self) -> serde_json::Value {
        let Some(c) = &self.chat else {
            return serde_json::Value::Null;
        };
        let list = &c.data.feed.list;
        serde_json::json!({"gap": f32::from(c.data.feed.gap()),
            "loaded":c.data.loaded,"stale":c.data.stale.is_some(),"follow":c.data.feed.following(),"more":c.data.has_more,
            "active":c.key.1,"top":list.logical_scroll_top().item_ix,"first":c.data.edge_id(-1),"last":c.data.edge_id(1)})
    }

    pub(super) fn pause_reader(&mut self, cx: &mut App) {
        if let Some(chat) = self.chat.as_mut()
            && chat.active
        {
            chat.pictures.suspend(cx);
            chat.active = false;
            chat.poll = None;
            chat.reading.release();
        }
    }
    pub(super) fn sync_chat(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.state.current else {
            if let Some(key) = self.composer_key() {
                if self
                    .chat
                    .as_ref()
                    .is_some_and(|c| c.key == key && c.phase != Phase::Active)
                {
                    return;
                }
                self.remember_chat(cx);
                self.chat = Some(Chat::new(key, Phase::Blank, cx));
                return;
            }
            self.remember_chat(cx);
            return;
        };
        let key = (s.machine_id.clone(), s.id.clone());
        let capable = s.capabilities.iter().any(|v| v == "timeline");
        let mode = if self.host.is_some()
            || !self.settings.loaded
            || !self.settings.options.enabled(&key.0, &s.agent)
            || (s.write_state == tedr_protocol::WriteState::Unavailable
                && !self.state.sessions.iter().any(|row| row.id == s.id))
        {
            tedr_protocol::WatchMode::ReadOnly
        } else {
            tedr_protocol::WatchMode::Interactive
        };
        #[cfg(feature = "automation")]
        let mode = if std::env::var_os("TEDR_AUDIT_READ_ONLY").is_some() {
            tedr_protocol::WatchMode::ReadOnly
        } else {
            mode
        };
        if self.chat.as_ref().is_some_and(|c| c.key != key) {
            self.remember_chat(cx);
        }
        let online = self.state.link == Link::Live
            && self
                .state
                .data
                .machines
                .iter()
                .any(|m| m.id == key.0 && m.online);
        if !online || !capable {
            if let Some(chat) = &mut self.chat {
                chat.poll = None;
                chat.active = false;
                use tedr_protocol::timeline::HistoryIssue;
                chat.data.stale = Some(if online {
                    HistoryIssue::UnknownSession
                } else {
                    HistoryIssue::Offline
                });
            }
            return;
        }
        let cache = &mut self.bookmarks;
        let chat = self.chat.get_or_insert_with(|| {
            let mut chat = Chat::new(key.clone(), Phase::Active, cx);
            chat.restore = cache.remove(&key);
            if let Some(view) = chat.restore.as_mut().and_then(|b| b.view.take()) {
                (chat.data, chat.pictures) = *view;
                chat.data.feed.jump();
                chat.nav.dirty = true;
            }
            chat
        });
        if chat.active && chat.mode == mode {
            return;
        }
        chat.sync_reading(&self.rich);
        chat.poll = None;
        chat.mode = mode;
        chat.active = true;
        let mut stream = Timeline::open(&key.0, &key.1, mode);
        let sub = stream.subscription();
        chat.subscription = sub;
        chat.paging = Paging::Idle;
        if !chat.data.loaded {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let _ = this.update(cx, |d, cx| {
                    if let Some(c) = d
                        .chat
                        .as_mut()
                        .filter(|c| c.subscription == sub && !c.data.loaded)
                    {
                        c.loading_hint = true;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        chat.poll = Some(cx.spawn(async move |this, cx| {
            while let Some(batch) = stream.next().await {
                if !matches!(
                    this.update(cx, |desk, cx| {
                        let Some(chat) = desk
                            .chat
                            .as_mut()
                            .filter(|c| c.subscription == sub && c.active)
                        else {
                            return false;
                        };
                        {
                            if batch.prepend && batch.stale && batch.entries.is_empty() {
                                chat.paging = Paging::Failed;
                                cx.notify();
                                return true;
                            }
                            if batch.reset || batch.prepend {
                                chat.paging = Paging::Idle;
                            }
                            if batch.reset {
                                chat.nav.dirty = true;
                            } else if !batch.prepend {
                                for e in batch.entries.iter().filter(|e| e.kind == "user") {
                                    chat.append_outline(e);
                                }
                            }
                            let browsing = chat.live.is_some();
                            if let Some(live) = &mut chat.live {
                                if batch.own_turn.is_none() {
                                    live.apply(batch);
                                    if live.gap {
                                        chat.active = false;
                                        desk.sync_chat(cx);
                                        return false;
                                    }
                                    if chat.nav.dirty {
                                        desk.fetch_index(false, cx);
                                    }
                                    return true;
                                }
                                chat.resume_live();
                            }
                            #[cfg(feature = "automation")]
                            let measure = (
                                batch.entries.iter().map(|entry| entry.text.len()).sum(),
                                std::time::Instant::now(),
                            );
                            if let Some(mark) = chat.restore.as_mut() {
                                chat.data.groups.clone_from(&mark.groups);
                                chat.data.expanded.clone_from(&mark.expanded);
                            }
                            if batch.prepend && chat.data.exceeds_window(&batch.entries) {
                                chat.enter_history(batch.has_more.unwrap_or(false));
                            }
                            chat.data.preserve_reading =
                                !chat.data.feed.following() || chat.reading.active();
                            chat.data.apply(batch);
                            if chat.phase == Phase::Engaging && !chat.data.pending_prompt() {
                                chat.phase = Phase::Active;
                            }
                            if chat.data.gap {
                                chat.active = false;
                                desk.sync_chat(cx);
                                return false;
                            }
                            if chat.data.loaded
                                && let Some(mark) = chat.restore.take()
                            {
                                chat.display = mark.display;
                            }
                            chat.sync_from(
                                &desk.rich,
                                if browsing { 0 } else { chat.data.changed_from },
                            );
                            chat.pictures.retain(&chat.data, cx);
                            #[cfg(feature = "automation")]
                            {
                                chat.measure =
                                    (measure.0, measure.1.elapsed().as_secs_f64() * 1000.);
                            }
                            cx.notify();
                        }
                        if chat.nav.dirty {
                            desk.fetch_index(false, cx);
                        }
                        true
                    }),
                    Ok(true)
                ) {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
            }
        }));
    }
    fn retry_chat(&mut self, cx: &mut Context<Self>) {
        if let Some(chat) = self
            .chat
            .as_mut()
            .filter(|c| c.active && c.paging == Paging::Failed && c.live.is_none())
        {
            chat.request_older();
            cx.notify();
            return;
        }
        if let Some(chat) = self
            .chat
            .as_mut()
            .filter(|c| c.active && c.data.stale.is_some())
        {
            chat.poll = None;
            chat.active = false;
            chat.data.stale = None;
            self.sync_chat(cx);
            cx.notify();
        }
    }
}
