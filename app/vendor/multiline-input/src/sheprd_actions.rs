// Modified for tedr: only field actions and modifiers.
use gpui::{KeyDownEvent, Keystroke, Modifiers};
gpui::actions!(tedr_input, [Cut, Copy, Paste, SelectAll]);
const CTRL_SHORTCUTS: bool = !cfg!(target_os = "macos");
pub(crate) fn history_key(key: &Keystroke) -> bool {
    key.key == "z"
        && edit_modifiers(Modifiers {
            shift: false,
            ..key.modifiers
        })
}

pub(crate) fn edit_key(key: &str) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke {
            modifiers: Modifiers {
                platform: !CTRL_SHORTCUTS,
                control: CTRL_SHORTCUTS,
                shift: CTRL_SHORTCUTS,
                ..Modifiers::default()
            },
            key: key.into(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    }
}

pub(crate) fn edit_modifiers(modifiers: Modifiers) -> bool {
    !modifiers.alt
        && !modifiers.function
        && ((modifiers.platform && !modifiers.control && !modifiers.shift)
            || (CTRL_SHORTCUTS && modifiers.control && !modifiers.platform))
}

/// Whether a field moves or deletes by word on an arrow, Backspace, or
/// Delete: Option on macOS, Ctrl on the other desktops. Shift extends.
pub(crate) fn word_modifiers(modifiers: Modifiers) -> bool {
    let (word, other) = if cfg!(target_os = "macos") {
        (modifiers.alt, modifiers.control)
    } else {
        (modifiers.control, modifiers.alt)
    };
    word && !other && !modifiers.platform && !modifiers.function
}
