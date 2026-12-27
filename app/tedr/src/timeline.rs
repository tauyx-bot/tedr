mod actions;
mod cards;
mod model;
mod zeron_groups;
mod zeron_viewport;
use zeron_viewport::ViewportAnchor;
mod sheprd_interaction;
mod sheprd_pictures;
mod sheprd_view;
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
    key: (String, String),
    anchor: Option<ViewportAnchor>,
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

pub(super) struct Chat {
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
    mode:tedr_protocol::WatchMode,
}

impl Chat {
    fn new(key: (String, String), phase: Phase, cx: &mut Context<Desk>) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            phase, local_id: NEXT.fetch_add(1, Ordering::Relaxed), key,
            restore: None, display: Default::default(),
            #[cfg(feature = "automation")]
            measure: (0, 0.),
            focus: cx.focus_handle(), reading: Default::default(), pictures: Default::default(),
            data: Default::default(), poll: None, active: false,
            mode: tedr_protocol::WatchMode::ReadOnly,
        }
    }

    pub(crate) fn engage(&mut self, text: String) -> Option<u64> {
        if self.phase != Phase::Blank { return None; }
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
    pub(crate) fn engaging(&self) -> bool {
        self.chat.as_ref().is_some_and(|c| c.phase == Phase::Engaging)
    }

    pub(crate) fn bind_chat(&mut self, machine: &str, id: &str) {
        let Some(chat) = self.chat.as_mut().filter(|c| c.phase == Phase::Engaging && c.key.0 == machine) else { return };
        let key = (machine.to_owned(), id.to_owned());
        if let Some(field) = self.drafts.remove(&chat.key) {
            self.drafts.insert(key.clone(), field);
        }
        chat.key = key;
    }
    pub(super) fn mark_read(&mut self){
        if let Some(chat)=&self.chat && chat.data.loaded && chat.data.feed.following(){self.settings.unread.remove(&chat.key);}
    }
    pub(super) fn copy_last_answer(&mut self,cx:&mut Context<Self>){
        if let Some(chat)=&self.chat {
            let busy=self.state.current.as_ref().is_some_and(|s|matches!(s.status,tedr_protocol::SessionStatus::Working|tedr_protocol::SessionStatus::Blocked));
            if let Some(range)=chat.data.rows.iter().rev().skip_while(|r|busy&&r.kind.as_ref()!="user").find_map(|r|r.answer){
                self.copy_chat("last-answer".into(),chat.data.answer(range),cx);
            }
        }
    }
    fn checkpoint(&mut self){
        let Some(chat)=self.chat.as_ref().filter(|c|c.data.loaded&&c.restore.is_none())else{return};
        let offset=chat.data.feed.list.logical_scroll_top();
        let Some(row)=chat.data.rows.get(offset.item_ix)else{return};
        let index=self.reading_positions.iter().position(|p|p.machine==chat.key.0&&p.session==chat.key.1);
        if chat.data.feed.following(){
            if let Some(i)=index{self.reading_positions.remove(i);self.save_preferences();}
            return;
        }
        if index.is_some_and(|i|{let p=&self.reading_positions[i];p.block==row.key.0&&(p.offset-f32::from(offset.offset_in_item)).abs()<0.5}){return;}
        let pos=tedr_protocol::drafts::ReadingPosition{machine:chat.key.0.clone(),session:chat.key.1.clone(),block:row.key.0,message:row.id.to_string(),index:offset.item_ix,offset:offset.offset_in_item.into(),groups:chat.data.groups.iter().cloned().collect(),expanded:chat.data.expanded.iter().cloned().collect()};
        if let Some(i)=index{self.reading_positions.remove(i);}
        self.reading_positions.insert(0,pos);self.reading_positions.truncate(32);self.save_preferences();
    }
    pub(crate) fn remember_chat(&mut self, cx: &mut Context<Self>) {
        self.checkpoint();
        let Some(mut chat) = self.chat.take() else {
            return;
        };
        chat.pictures.release(cx);
        if chat.phase != Phase::Active || !chat.data.loaded {
            return;
        }
        let top = chat.data.feed.list.logical_scroll_top();
        let anchor =
            ViewportAnchor::capture(&chat.data.rows, top).filter(|_| !chat.data.feed.following());
        chat.display.menu = None;
        chat.display.copied = None;
        let cache = &mut self.rich.bookmarks;
        cache.retain(|b| b.key != chat.key);
        cache.push_back(Bookmark {
            key: chat.key,
            anchor,
            groups: chat.data.groups,
            expanded: chat.data.expanded,
            display: chat.display,
        });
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

    pub(super) fn sync_chat(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.state.current else {
            if let Some(key) = self.composer_key() {
                if self.chat.as_ref().is_some_and(|c| c.key == key && c.phase != Phase::Active) {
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
        let mode=if !self.settings.loaded||!self.settings.options.enabled(&key.0,&s.agent){tedr_protocol::WatchMode::ReadOnly}else{tedr_protocol::WatchMode::Interactive};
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
                chat.data.stale = Some(
                    if online {
                        "当前会话不再提供记录"
                    } else {
                        "连接中断，显示上次记录"
                    }
                    .into(),
                );
            }
            return;
        }
        let cache = &mut self.rich.bookmarks;
        let chat = self.chat.get_or_insert_with(|| {
            let mut chat = Chat::new(key.clone(), Phase::Active, cx);
            chat.restore = cache
                .iter()
                .position(|b| b.key == key)
                .and_then(|i| cache.remove(i)).or_else(||self.reading_positions.iter().find(|p|p.machine==key.0&&p.session==key.1).map(|p|Bookmark{key:key.clone(),anchor:Some(ViewportAnchor::from_saved(p)),groups:p.groups.iter().cloned().collect(),expanded:p.expanded.iter().cloned().collect(),display:Default::default()}));
            chat
        });
        if chat.active && chat.mode==mode {
            return;
        }
        chat.poll=None;
        chat.mode=mode;
        chat.active = true;
        let stream = Timeline::open(&key.0, &key.1,mode);
        chat.poll = Some(cx.spawn(async move |this, cx| {
            let mut loading_history = false;
            let mut saved=std::time::Instant::now();
            loop {
                #[cfg(all(windows,not(feature="automation")))]
                if crate::tray::hidden(){
                    cx.background_executor().timer(Duration::from_millis(500)).await;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(32))
                    .await;
                let batch = stream.poll();
                if !matches!(
                    this.update(cx, |desk, cx| {
                        let Some(chat) = desk.chat.as_mut().filter(|c| c.key == key && c.active)
                        else {
                            return false;
                        };
                        if let Some(batch) = batch {
                            #[cfg(feature = "automation")]
                            let measure = (
                                batch.entries.iter().map(|entry| entry.text.len()).sum(),
                                std::time::Instant::now(),
                            );
                            if batch.reset || batch.prepend || batch.stale {
                                loading_history = false;
                            }
                            if let Some(mark) = chat.restore.as_mut() {
                                chat.data.groups.clone_from(&mark.groups);
                                chat.data.expanded.clone_from(&mark.expanded);
                            }
                            let own = batch.own_turn.clone();
                            chat.data.preserve_reading=!chat.data.feed.following()||chat.reading.active()||chat.reading.text().is_some();
                            chat.data.apply(batch);
                            if chat.phase == Phase::Engaging && !chat.data.pending_prompt() {
                                chat.phase = Phase::Active;
                            }
                            if chat.data.gap {
                                chat.active = false;
                                desk.sync_chat(cx);
                                return false;
                            }
                            if let Some(id) = own
                                && let Some(row) = chat
                                    .data
                                    .rows
                                    .iter()
                                    .find(|r| r.kind.as_ref() == "user" && r.id.as_ref() == id)
                            {
                                chat.data.feed.on_own_send(row.key);
                            }
                            if chat.data.loaded
                                && let Some(mut mark) = chat.restore.take()
                            {
                                chat.display = std::mem::take(&mut mark.display);
                                if let Some(anchor) = &mark.anchor {
                                    if let Some(top) =
                                        anchor.resolve_exact(&chat.data.rows).or_else(|| {
                                            (!chat.data.has_more)
                                                .then(|| anchor.resolve(&chat.data.rows))
                                                .flatten()
                                        })
                                    {
                                        chat.data.feed.hold();
                                        chat.data.feed.list.scroll_to(top);
                                    } else if chat.data.has_more
                                        && chat.data.stale.is_none()
                                        && stream.history()
                                    {
                                        loading_history = true;
                                        mark.display = std::mem::take(&mut chat.display);
                                        chat.restore = Some(mark);
                                    }
                                }
                            }
                            chat.sync_reading(&desk.rich);
                            chat.pictures.retain(&chat.data, cx);
                            #[cfg(feature = "automation")]
                            {
                                chat.measure =
                                    (measure.0, measure.1.elapsed().as_secs_f64() * 1000.);
                            }
                            cx.notify();
                        }
                        if !loading_history
                            && chat.data.has_more
                            && chat.data.stale.is_none()
                            && !chat.data.feed.following()
                            && chat.data.feed.list.logical_scroll_top().item_ix < 12
                        {
                            loading_history = stream.history();
                        }
                        chat.load_picture(cx);
                        if saved.elapsed()>=Duration::from_millis(350){desk.checkpoint();saved=std::time::Instant::now();}
                        true
                    }),
                    Ok(true)
                ) {
                    break;
                }
            }
        }));
    }
    fn retry_chat(&mut self, cx: &mut Context<Self>) {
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
