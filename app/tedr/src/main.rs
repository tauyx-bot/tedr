#![cfg_attr(
    all(windows, not(feature = "automation")),
    windows_subsystem = "windows"
)]

#[cfg(feature = "automation")]
mod automation;
mod controls;
mod desktop;
mod drafts;
mod rich;
mod sidebar;
mod state;
mod timeline;
use drafts::{Key as DraftKey, Restore};
use gpui::*;
use multiline_input::{Changed, FontConfig, MultilineInput, Theme};
use state::{Link, State};
use std::{collections::HashMap, sync::mpsc::TryRecvError, time::Duration};
use tedr_protocol::drafts::Drafts;
use tedr_protocol::{Session, Snapshot, Update};
use tedr_theme::{self as ui, Palette};

struct DesktopAssets;

fn agent_icon(agent: &str) -> &'static str {
    match agent {
        "pi" => "icons/pi.svg",
        "cursor" => "icons/cursor.svg",
        "codex" => "icons/codex.svg",
        _ => "icons/terminal.svg",
    }
}
impl AssetSource for DesktopAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if path == "icons/codex.svg" {
            return Ok(Some(std::borrow::Cow::Borrowed(include_bytes!(
                "../sheprd_codex.svg"
            ))));
        }
        if path == "icons/pi.svg" {
            return Ok(Some(std::borrow::Cow::Borrowed(include_bytes!(
                "../sheprd_pi.svg"
            ))));
        }
        if path == "icons/cursor.svg" {
            return Ok(Some(std::borrow::Cow::Borrowed(include_bytes!(
                "../cursor.svg"
            ))));
        }
        gpui_kit_assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let mut assets = gpui_kit_assets::AllAssets.list(path)?;
        if path.trim_end_matches('/') == "icons" {
            assets.extend([
                "icons/cursor.svg".into(),
                "icons/codex.svg".into(),
                "icons/pi.svg".into(),
            ]);
        }
        Ok(assets)
    }
}

fn main() {
    #[cfg(not(feature = "automation"))]
    let _instance = {
        let path = std::env::temp_dir().join("tedr-desktop.lock");
        let Ok(file) = std::fs::File::options().create(true).write(true).open(path) else {
            return;
        };
        if file.try_lock().is_err() {
            return;
        }
        file
    };
    #[cfg(feature = "automation")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--compare-png")) {
        if let Err(error) = automation::compare_png() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    let auto = cfg!(feature = "automation");
    if auto && std::env::var_os("TEDR_RUST_HOME").is_none(){
        eprintln!("automation requires an isolated TEDR_RUST_HOME");
        return;
    }
    if !auto && std::env::args_os().any(|arg| arg == "--automation") {
        return;
    }
    let demo = !auto && std::env::args_os().any(|arg| arg == "--demo");
    gpui_platform::application()
        .with_assets(DesktopAssets)
        .run(move |cx: &mut App| {
            gpui_component::init(cx);
            gpui_component::Theme::change(gpui_component::ThemeMode::Light, None, cx);
            gpui_component::Theme::update(cx, |theme| {
                theme.background = rgb(0xffffff).into();
                theme.sidebar = rgb(ui::SIDE).into();
                theme.sidebar_accent = rgb(ui::ACTIVE).into();
                theme.primary = rgb(ui::BLUE).into();
                theme.primary_hover = rgb(0x3459d9).into();
                theme.primary_active = rgb(0x294abf).into();
            });
            let bounds = Bounds::centered(
                None,
                if auto {
                    size(px(1280.), px(788.))
                } else {
                    size(px(1200.), px(780.))
                },
                cx,
            );
            let mut options = WindowOptions {
                show: !auto,
                focus: !auto,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(if auto {
                    bounds.size
                } else {
                    size(px(700.), px(460.))
                }),
                ..Default::default()
            };
            if auto && cfg!(windows) {
                // GPUI maps Dialog without a resizing frame to WS_POPUP on Windows.
                options.kind = WindowKind::Dialog;
                options.titlebar = None;
                options.is_resizable = false;
                options.is_minimizable = false;
            }
            let opening = cx.open_window(options, move |window, cx| {
                window.set_window_title("tedr");
                let theme = gpui_component::Theme::global(cx);
                let color = |c: Hsla| u32::from(c.to_rgb()) >> 8;
                let palette = Palette {
                    canvas: color(theme.background),
                    sidebar: color(theme.sidebar),
                    text: color(theme.foreground),
                    selected: color(theme.sidebar_accent),
                    hover: color(theme.muted),
                    muted: color(theme.muted_foreground),
                    accent: color(theme.primary),
                    online: color(theme.success),
                    warning: color(theme.warning),
                    border: color(theme.border),
                };
                let desk = cx.new(|cx| Desk::new(demo, palette, cx));
                #[cfg(feature = "automation")]
                if auto {
                    desk.update(cx, |d, _| d.layout = Some(Default::default()));
                }
                cx.new(|cx| gpui_component::Root::new(desk, window, cx))
            });
            cx.spawn(async move |cx| match opening.await {
                Ok(handle) if auto => {
                    #[cfg(feature = "automation")]
                    automation::run(handle.into(), cx).await;
                    #[cfg(not(feature = "automation"))]
                    let _ = handle;
                }
                Ok(_) => cx.update(|cx| cx.activate(true)),
                Err(err) => {
                    eprintln!("窗口创建失败: {err}");
                    cx.update(|cx| cx.quit())
                }
            })
            .detach();
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
        });
}

struct Desk {
    reading_positions:Vec<tedr_protocol::drafts::ReadingPosition>,
    nav: sidebar::Navigation,
    preferences: Option<Drafts>,
    preference_error: bool,
    rich: rich::Cache,
    chat: Option<timeline::Chat>,
    controls: controls::Controls,
    #[cfg(feature = "automation")]
    layout: Option<automation::Layout>,
    state: State,
    p: Palette,
    drafts: HashMap<DraftKey, Entity<MultilineInput>>,
    store: Option<Drafts>,
    restore: Restore,
    input: Option<Entity<MultilineInput>>,
}
impl Desk {
    fn new(demo: bool, p: Palette, cx: &mut Context<Self>) -> Self {
        let state = if demo {
            State::new(tedr_protocol::demo(), Link::Demo)
        } else {
            // connect starts the protocol's own socket worker. Never wait on the UI thread.
            let rx = tedr_protocol::connect();
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(40))
                        .await;
                    let mut batch = Vec::new();
                    let mut closed = false;
                    for _ in 0..8 {
                        match rx.try_recv() {
                            Ok(u) => batch.push(u),
                            Err(TryRecvError::Empty) => break,
                            Err(TryRecvError::Disconnected) => {
                                closed = true;
                                break;
                            }
                        }
                    }
                    if (!batch.is_empty() || closed)
                        && this
                            .update(cx, |desk, cx| {
                                for update in batch {
                                    if matches!(update, Update::Restart) {
                                        cx.quit();
                                        return;
                                    }
                                    desk.state.apply(update);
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
                    cx.background_executor()
                        .timer(Duration::from_millis(80))
                        .await;
                    if this.update(cx, |desk, cx| desk.poll_drafts(cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        let mut desk = Self {
            reading_positions:Vec::new(),
            nav: Default::default(),
            preferences: drafts::backend(demo, Drafts::preferences),
            preference_error: false,
            rich: Default::default(),
            chat: None,
            controls: Default::default(),
            #[cfg(feature = "automation")]
            layout: None,
            store,
            restore: Restore::default(),
            state,
            p,
            drafts: HashMap::new(),
            input: None,
        };
        Self::start_rich(cx);
        desk.sync(cx);
        desk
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
                if !self.state.touched {
                    self.nav.home = prefs.home || prefs.recent.is_empty();
                    self.reading_positions=prefs.reading.clone();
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

    fn save_preferences(&self) {
        if let Some(store) = &self.preferences {
            store.save_preferences(&tedr_protocol::drafts::Preferences {
                reading:self.reading_positions.clone(),
                agents: self.controls.agents.clone(),
                titles: self.nav.titles.clone(),
                collapsed: self.nav.collapsed,
                home: self.is_home(),
                project: self.state.project.clone(),
                machine: self.state.machine.clone(),
                recent: self.state.recent.clone(),
                font: self.state.font,
            });
        }
    }
    fn update_font(&mut self, cx: &mut Context<Self>) {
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
    fn sync(&mut self, cx: &mut Context<Self>) {
        self.sync_page();
        self.sync_controls(cx);
        self.controls.sync_machine(self.state.machine.as_deref());
        self.sync_chat(cx);
        let p = self.p;
        self.input = None;
        let key = self
            .state
            .current
            .as_ref()
            .map(|s| (s.machine_id.clone(), s.id.clone()))
            .or_else(|| self.state.machine.clone().map(|m| (m, "new:".into())));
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
