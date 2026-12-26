// Modified for tedr: a document-local queue for formula jobs; no media downloads.
use super::rich::{MathMode, Scale};
use gpui::RenderImage;
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("the image could not be decoded")]
    Decode(#[source] image::ImageError),
    #[error("the formula could not be drawn: {0}")]
    Math(String),
    #[error("the formula exceeds the rendering limits")]
    MathLimit,
    #[error("the formula could not be parsed")]
    MathParse(#[source] ratex_parser::ParseError),
    // keep-sorted end
}

/// A visual's identity: a hash of what it draws.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct VisualId(u64);

impl VisualId {
    pub(crate) fn of(content: impl Hash) -> Self {
        let mut hasher = DefaultHasher::new();
        content.hash(&mut hasher);
        Self(hasher.finish())
    }
}

/// What a visual is drawn from.
#[derive(Clone, Debug)]
pub(crate) enum Source {
    Code {
        language: String,
        source: Arc<str>,
    },
    Math {
        source: Arc<str>,
        mode: MathMode,
        scale: Scale,
    },
}
#[derive(Clone)]
pub(crate) struct Drawn {
    pub(crate) texture: Arc<RenderImage>,
    pub(crate) width: f32,
    pub(crate) height: f32,
    /// Distance from the top to the mathematical baseline, when this is math.
    pub(crate) baseline: Option<f32>,
    pub encoded: Option<()>,
}
#[derive(Default)]
pub(crate) struct Visuals(pub HashMap<VisualId, Source>);
impl Visuals {
    pub fn want(&mut self, id: VisualId, source: Source) {
        self.0.insert(id, source);
    }
    #[cfg(test)]
    pub fn wants(&self, id: VisualId) -> bool {
        self.0.contains_key(&id)
    }
}
