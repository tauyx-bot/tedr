#![allow(clippy::unwrap_used)]

use super::WeakInputHandler;
// Modified for tedr: test the vendored field without the host window.
use crate::MultilineInput;
use gpui::{
    AppContext, Bounds, ClipboardItem, InputHandler, TestAppContext, TextInputConfiguration, point,
    px, size,
};

#[path = "tests/sheprd_lifecycle.rs"]
mod lifecycle;
