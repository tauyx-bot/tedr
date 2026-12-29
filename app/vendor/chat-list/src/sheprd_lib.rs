pub(crate) const MAX_CODE_BYTES: usize = 32 * 1024;
#[path = "sheprd_chat.rs"]
mod chat;
#[path = "sheprd_code_block.rs"]
pub mod code_block;
#[path = "sheprd_diff.rs"]
mod diff;
#[path = "sheprd_diff_colors.rs"]
mod diff_colors;
#[path = "sheprd_notifications.rs"]
mod notifications;
#[path = "sheprd_picture.rs"]
pub mod picture;
#[path = "sheprd_terminal_painter.rs"]
mod terminal_painter;
pub use chat::{Document, Ink, Reading, Selectable};
#[path = "sheprd_rows.rs"]
pub mod rows;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryId(pub u64);

pub mod glide;
mod motion;
pub mod scrollbar;
pub mod sheprd_bubbles;
pub mod sheprd_list;
