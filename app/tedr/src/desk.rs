use super::*;
impl Desk {
    pub(super) fn new(demo: bool, p: Palette, cx: &mut Context<Self>) -> Self {
        let state = if demo {
            State::new(tedr_protocol::demo(), Link::Demo)
        } else {
            // connect starts the protocol's own socket worker. Never wait on the UI thread.
            let mut rx = tedr_protocol::connect();
            cx.spawn(async move |this, cx| {
                loop {
                    let mut batch = Vec::with_capacity(8);
                    let closed = rx.recv_many(&mut batch, 8).await == 0;
                    if (!batch.is_empty() || closed)
                        && this
                            .update(cx, |desk, cx| {
                                for update in batch {
                                    if matches!(update, Update::Restart) {
                                        cx.quit();
                                        return;
                                    }
                                    if let Update::Snapshot(next) = &update {
                                        for old in desk.state.data.sessions.iter().filter(|s| {
                                            s.relation.is_none()
                                                && s.status == tedr_protocol::SessionStatus::Working
                                        }) {
                                            if next.sessions.iter().any(|s| {
                                                s.id == old.id
                                                    && s.machine_id == old.machine_id
                                                    && s.status
                                                        == tedr_protocol::SessionStatus::Idle
                                            }) {
                                                desk.settings.unread.insert((
                                                    old.machine_id.clone(),
                                                    old.id.clone(),
                                                ));
                                            }
                                        }
                                    }
                                    desk.state.apply(update);
                                    #[cfg(all(windows, not(feature = "automation")))]
                                    if desk.settings.loaded {
                                        crate::tray::refresh(
                                            &desk.state.data,
                                            &desk.settings.options,
                                        );
                                    }
                                }
                                if closed && desk.state.link != Link::Incompatible {
                                    desk.state.apply(Update::Disconnected);
                                }
                                desk.sync(cx);
                            })
                            .is_err()
                    {
                        break;
                    }
                    if closed || this.upgrade().is_none() {
                        break;
                    }
                }
            })
            .detach();
            State::new(
                Snapshot {
                    catalogs: vec![],
                    projects: vec![],
                    machines: vec![],
                    sessions: vec![],
                },
                Link::Waiting,
            )
        };
        let store = drafts::backend(demo, Drafts::open);
        if store.is_some() {
            cx.spawn(async move |this, cx| {
                loop {
                    #[cfg(all(windows, not(feature = "automation")))]
                    let delay = if crate::tray::hidden() { 1500 } else { 80 };
                    #[cfg(any(not(windows), feature = "automation"))]
                    let delay = 80;
                    cx.background_executor()
                        .timer(Duration::from_millis(delay))
                        .await;
                    if this.update(cx, |desk, cx| desk.poll_drafts(cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        let mut desk = Self::reader(state, p, cx);
        desk.preferences = drafts::backend(demo, Drafts::preferences);
        desk.store = store;
        desk.settings.loaded = demo;
        desk.sync(cx);
        desk
    }
    pub(super) fn reader(state: State, p: Palette, cx: &mut Context<Self>) -> Self {
        cx.on_release(|desk, cx| desk.release_chat_images(cx))
            .detach();
        Self {
            right: Default::default(),
            host: None,
            settings: Default::default(),
            nav: Default::default(),
            preferences: None,
            preference_error: false,
            rich: Default::default(),
            bookmarks: Default::default(),
            chat: None,
            controls: Default::default(),
            #[cfg(feature = "automation")]
            layout: None,
            store: None,
            restore: Restore::default(),
            state,
            p,
            drafts: HashMap::new(),
            input: None,
        }
    }
    fn poll_drafts(&mut self, cx: &mut Context<Self>) {
        for item in &mut self.state.deliveries {
            if item.restore.is_none() {
                continue;
            }
            let key = (item.machine_id.clone(), item.session_id.clone());
            let Some(field) = self.drafts.get(&key) else {
                continue;
            };
            if field.read(cx).is_composing() {
                continue;
            }
            if let Some(mut text) = item.restore.take() {
                let current = field.read(cx).text();
                if !current.is_empty() {
                    text.push('\n');
                    text.push_str(current);
                }
                field.update(cx, |input, cx| {
                    input.rewrite(&text, text.len()..text.len(), cx)
                });
            }
        }
        if !self.state.data.machines.is_empty()
            && let Some(result) = self.preferences.as_ref().and_then(Drafts::poll_preferences)
        {
            self.preference_error = result.is_err();
            if let Ok(prefs) = result {
                self.settings.options = prefs.desktop.clone();
                #[cfg(all(windows, not(feature = "automation")))]
                crate::tray::apply_placement(self.settings.options.placement);
                self.settings.loaded = true;
                self.nav.pinned.clone_from(&prefs.pinned);
                #[cfg(all(windows, not(feature = "automation")))]
                crate::tray::refresh(&self.state.data, &self.settings.options);
                if !self.state.touched {
                    self.nav.home = prefs.home || prefs.recent.is_empty();
                    self.nav.collapsed = prefs.collapsed;
                    self.nav.titles = prefs.titles.clone();
                    self.controls.agents = prefs.agents.clone();
                    self.controls.reset_machine();
                }
                self.state.restore(prefs);
                self.sync(cx);
                self.update_font(cx);
            }
            cx.notify();
        }
        let Some(result) = self.store.as_ref().and_then(Drafts::poll) else {
            return;
        };
        match result {
            Ok(rows) => {
                self.restore.load(rows);
                for (key, field) in &self.drafts {
                    if let Some(text) = self.restore.take(key) {
                        Self::restore_field(field, &text, cx);
                    }
                }
            }
            Err(_) => self.restore.failed = true,
        }
        cx.notify();
    }

    fn restore_field(field: &Entity<MultilineInput>, text: &str, cx: &mut Context<Self>) {
        field.update(cx, |input, cx| {
            if input.text().is_empty() && !input.is_composing() {
                input.set_text_quiet(text, cx);
            }
        });
    }

    pub(super) fn save_preferences(&self) {
        if let Some(store) = &self.preferences {
            store.save_preferences(&tedr_protocol::drafts::Preferences {
                desktop: self.settings.options.clone(),
                agents: self.controls.agents.clone(),
                titles: self.nav.titles.clone(),
                pinned: self.nav.pinned.clone(),
                removed: self.state.removed.clone(),
                collapsed: self.nav.collapsed,
                home: self.is_home(),
                project: self.state.project.clone(),
                machine: self.state.machine.clone(),
                recent: self.state.recent.clone(),
                font: self.state.font,
            });
        }
    }
    pub(super) fn update_font(&mut self, cx: &mut Context<Self>) {
        let p = self.p;
        let size = f32::from(self.state.font);
        for input in self.drafts.values() {
            input.update(cx, |field, cx| {
                field.set_appearance(
                    FontConfig {
                        size,
                        height: ui::LINE * size / ui::BODY,
                    },
                    Theme {
                        foreground: p.text,
                        muted: p.muted,
                        active: p.selected,
                        cursor: p.accent,
                    },
                    cx,
                )
            });
        }
        cx.notify();
    }
    pub(super) fn sync(&mut self, cx: &mut Context<Self>) {
        self.sync_page();
        self.sync_controls(cx);
        self.controls.sync_machine(self.state.machine.as_deref());
        self.select_enabled_agent();
        self.sync_chat(cx);
        self.sync_right(cx);
        let p = self.p;
        self.input = None;
        let key = self.composer_key();
        if let Some(key) = key {
            if self.drafts.len() >= 64
                && !self.drafts.contains_key(&key)
                && (self.store.is_none() || self.restore.loaded)
            {
                self.drafts
                    .retain(|key, e| self.controls.busy(key) || !e.read(cx).text().is_empty());
            }
            if self.drafts.len() < 64 || self.drafts.contains_key(&key) {
                let created = !self.drafts.contains_key(&key);
                self.input = Some(
                    self.drafts
                        .entry(key.clone())
                        .or_insert_with(|| {
                            cx.new(|cx| {
                                let mut input = MultilineInput::new(cx);
                                input.reset_history(true);
                                input.set_placeholder_with(|| "输入消息…".into(), cx);
                                input.set_appearance(
                                    FontConfig {
                                        size: f32::from(self.state.font),
                                        height: ui::LINE * f32::from(self.state.font) / ui::BODY,
                                    },
                                    Theme {
                                        foreground: p.text,
                                        muted: p.muted,
                                        active: p.selected,
                                        cursor: p.accent,
                                    },
                                    cx,
                                );
                                input
                            })
                        })
                        .clone(),
                );
                if created
                    && self.store.is_some()
                    && let Some(field) = &self.input
                {
                    if let Some(text) = self.restore.take(&key) {
                        Self::restore_field(field, &text, cx);
                    }
                    cx.subscribe(field, move |desk, field, _: &Changed, cx| {
                        if field.read(cx).is_composing() {
                            return;
                        }
                        // The same editor moves from its draft key to the Agent session.
                        let Some(key) = desk.drafts.iter().find_map(|(key, editor)| {
                            (editor.entity_id() == field.entity_id()).then(|| key.clone())
                        }) else {
                            return;
                        };
                        desk.restore.edit(&key);
                        if let Some(store) = &desk.store {
                            store.save(&key.0, &key.1, field.read(cx).text());
                        }
                    })
                    .detach();
                }
            }
        }
        cx.notify();
    }
}
