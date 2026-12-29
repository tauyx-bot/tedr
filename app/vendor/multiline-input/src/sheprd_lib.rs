#[path = "sheprd_actions.rs"]
mod actions;
#[path = "sheprd_caret.rs"]
mod caret;
#[path = "sheprd_input.rs"]
mod input;
#[path = "sheprd_multiline_input.rs"]
mod multiline_input;
#[path = "sheprd_text_editing.rs"]
mod text_editing;
#[path = "sheprd_words.rs"]
mod words;

pub use input::ViewInputHandler;
pub use multiline_input::{Changed, MultilineInput};
pub use text_editing::{composition_selection, utf16_slice};

#[derive(Default)]
pub struct IsolatedClipboard(pub Option<String>);
impl gpui::Global for IsolatedClipboard {}

pub fn copy_text(cx: &mut gpui::App, text: String) {
    if cx.has_global::<IsolatedClipboard>() {
        cx.global_mut::<IsolatedClipboard>().0 = Some(text);
    } else {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
    }
}

fn paste_text(cx: &gpui::App) -> Option<String> {
    match cx.try_global::<IsolatedClipboard>() {
        Some(local) => local.0.clone(),
        None => cx.read_from_clipboard().and_then(|item| item.text()),
    }
}

#[derive(Clone, PartialEq)]
pub struct FontConfig {
    pub size: f32,
    pub height: f32,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            size: 14.,
            height: 24.,
        }
    }
}

impl FontConfig {
    fn font(&self) -> gpui::Font {
        gpui::font(".SystemUIFont")
    }

    fn line_height(&self) -> f32 {
        self.height
    }
}

#[derive(Clone, Default, PartialEq)]
pub struct Theme {
    pub foreground: u32,
    pub active: u32,
    pub muted: u32,
    pub cursor: u32,
}
