#![cfg_attr(
    all(windows, not(feature = "automation")),
    windows_subsystem = "windows"
)]

#[cfg(feature = "automation")]
mod automation;
mod controls;
#[cfg(test)]
mod headless;

fn diagnostic(
    id: impl Into<gpui::ElementId>,
    text: impl Into<gpui::SharedString>,
) -> gpui_component::label::Label {
    gpui_component::label::Label::new(text.into())
        .id(id)
        .selectable(true)
}
mod desk;
mod desktop;
mod drafts;
#[cfg(all(windows, not(feature = "automation")))]
mod placement;
mod rich;
mod right;
mod settings;
mod sidebar;
mod state;
mod timeline;
#[cfg(all(windows, not(feature = "automation")))]
mod tray;
mod update;
use drafts::{Key as DraftKey, Restore};
use gpui::*;
use multiline_input::{Changed, FontConfig, MultilineInput, Theme};
use state::{Link, State};
use std::{collections::HashMap, time::Duration};
use tedr_protocol::drafts::Drafts;
use tedr_protocol::{Session, Snapshot, Update};
use tedr_theme::{self as ui, Palette};

struct DesktopAssets;

fn agent_icon(agent: &str) -> &'static str {
    match agent {
        "pi" => "icons/pi.svg",
        "cursor" => "icons/cursor.svg",
        "claude" => "icons/claude.svg",
        "codex" => "icons/codex.svg",
        _ => "icons/terminal.svg",
    }
}
impl AssetSource for DesktopAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if path == "icons/tedr.svg" {
            return Ok(Some(std::borrow::Cow::Borrowed(include_bytes!(
                "../assets/brand/tedr.svg"
            ))));
        }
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
        if path == "icons/claude.svg" {
            return Ok(Some(std::borrow::Cow::Borrowed(include_bytes!(
                "../sheprd_claude.svg"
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
                "icons/claude.svg".into(),
                "icons/codex.svg".into(),
                "icons/pi.svg".into(),
            ]);
        }
        Ok(assets)
    }
}

fn main() {
    #[cfg(all(windows, not(feature = "automation")))]
    if std::env::args().nth(1).as_deref() == Some("--apply-built-update") {
        if let Err(err) = update::apply() {
            eprintln!("更新失败：{err}");
        }
        return;
    }
    #[cfg(not(feature = "automation"))]
    let _instance = {
        let restarting = std::env::args().any(|a| a == "--restart-desktop");
        let deadline =
            std::time::Instant::now() + Duration::from_secs(if restarting { 10 } else { 0 });
        match update::desktop_lock(deadline) {
            Ok(file) => file,
            Err(e) => {
                #[cfg(windows)]
                if e.kind() == std::io::ErrorKind::WouldBlock {
                    tray::activate_existing();
                    return;
                }
                eprintln!("桌面实例锁不可用：{e}");
                return;
            }
        }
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
    if auto && std::env::var("TEDR_NATIVE_UI_TEST").as_deref() != Ok("1") {
        eprintln!("Native UI tests require a dedicated desktop. Use cargo test -p tedr headless.");
        std::process::exit(2);
    }
    if auto && std::env::var_os("TEDR_RUST_HOME").is_none() {
        eprintln!("automation requires an isolated TEDR_RUST_HOME");
        return;
    }
    if !auto && std::env::args_os().any(|arg| arg == "--automation") {
        return;
    }
    let demo = !auto && std::env::args_os().any(|arg| arg == "--demo");
    let hidden = cfg!(all(windows, not(feature = "automation")))
        && std::env::args_os().any(|arg| arg == "--hidden");
    gpui_platform::application()
        .with_assets(DesktopAssets)
        .run(move |cx: &mut App| {
            #[cfg(feature = "automation")]
            cx.set_global(multiline_input::IsolatedClipboard::default());
            gpui_component::init(cx);
            let copy = Keystroke::parse("ctrl-c").unwrap();
            cx.intercept_keystrokes(move |event, w, cx| {
                if event.keystroke.key != copy.key || event.keystroke.modifiers != copy.modifiers {
                    return;
                }
                let text = gpui_base::TextSelection::selected_text(w, cx);
                if !text.is_empty() {
                    multiline_input::copy_text(cx, text);
                    cx.stop_propagation();
                    w.prevent_default();
                }
            })
            .detach();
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
                if auto && std::env::var_os("TEDR_TEST_DEFAULT_WINDOW").is_none() {
                    size(px(1280.), px(788.))
                } else {
                    size(px(1200.), px(780.))
                },
                cx,
            );
            let mut options = WindowOptions {
                show: !auto && !hidden,
                focus: !auto && !hidden,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(700.), px(460.))),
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
                #[cfg(all(windows, not(feature = "automation")))]
                tray::install(window, cx, &desk);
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
                Ok(_) => {
                    if !hidden {
                        cx.update(|cx| cx.activate(true))
                    }
                }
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
    right: right::Pane,
    host: Option<WeakEntity<Desk>>,
    settings: settings::SettingsPage,
    nav: sidebar::Navigation,
    preferences: Option<Drafts>,
    preference_error: bool,
    rich: rich::Cache,
    bookmarks: hashlink::LinkedHashMap<(String, String), timeline::Bookmark>,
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
