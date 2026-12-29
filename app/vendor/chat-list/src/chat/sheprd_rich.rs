// Modified for tedr: keep structured text, fences and math, omit remote visuals.
#[path = "rich/sheprd_code.rs"]
mod code;
#[path = "rich/sheprd_fence.rs"]
mod fence;
#[path = "rich/sheprd_math.rs"]
mod math;
#[path = "rich/sheprd_math_input.rs"]
mod math_input;
#[path = "rich/sheprd_parse.rs"]
mod parse;
#[path = "rich/sheprd_quote.rs"]
mod quote;
#[path = "rich/sheprd_size.rs"]
mod size;
pub(super) use code::{CodeText, MAX_CODE_LINES, TAB_WIDTH};
pub(super) use fence::Fence;
pub(super) use math::{PADDING as MATH_PADDING, draw as draw_math};
#[cfg(test)]
pub(super) use math_input::protected_ranges;
#[cfg(test)]
pub(super) use parse::parse;
pub(super) use parse::{Breaks, parse_with};
pub(crate) use size::Size;

use super::visual::{Source, VisualId, Visuals};
use pulldown_cmark::{Alignment, HeadingLevel};
use std::sync::Arc;

pub(super) const MAX_MATH_BYTES: usize = 4_096;
pub(super) const MAX_MATH: usize = 64;
pub(super) const MAX_CODE_BYTES: usize = 32 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Style {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: Option<String>,
    /// A step larger or smaller than the prose, as `:big[text]` asks.
    pub size: Option<Size>,
}

/// How much larger than the text a heading is set. Deeper levels are set
/// at the text's size; their weight sets them apart.
pub(crate) fn heading_scale(level: HeadingLevel) -> f32 {
    match level {
        HeadingLevel::H1 => 1.35,
        HeadingLevel::H2 => 1.18,
        HeadingLevel::H3 => 1.05,
        _ => 1.,
    }
}

/// How much larger than the chat's text a formula is drawn, from the heading
/// and size span it sits in, in whole hundredths so that one scale always
/// names one drawing.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) struct Scale(u16);

impl Scale {
    pub(crate) const ONE: Self = Self(100);

    pub(crate) fn of(heading: Option<HeadingLevel>, size: Option<Size>) -> Self {
        let factor = heading.map_or(1., heading_scale) * size.map_or(1., Size::scale);
        // Steps and heading scales are a few fixed values within 0.85 to 4.05.
        Self((factor * 100.).round() as u16)
    }

    /// The scale as a multiple of the chat's text size.
    pub(crate) fn factor(self) -> f32 {
        f32::from(self.0) / 100.
    }
}

/// How a formula is typeset: within a line, or set apart as its own display.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) enum MathMode {
    Inline,
    Display,
}

#[derive(Clone, Debug)]
pub(crate) enum Inline {
    Text(String, Style),
    Math {
        id: VisualId,
        source: Arc<str>,
        scale: Scale,
    },
    Break,
}

/// What a paragraph block is, which sets its typography and marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Paragraph,
    Heading(HeadingLevel),
    Bullet,
    /// An ordered list item, with the number it was written with.
    Numbered(u32),
    Quote,
    /// A thematic break, which has no content.
    Rule,
}

#[derive(Debug)]
pub(crate) enum Block {
    Paragraph {
        kind: Kind,
        /// Nested list depth; bounded in the view so deep input stays readable.
        indent: usize,
        content: Vec<Inline>,
    },
    Math {
        id: VisualId,
        source: Arc<str>,
    },
    Code {
        id: VisualId,
        language: String,
        source: Arc<str>,
        /// A complete fence within the message's grammar budget.
        highlight: bool,
    },
    Table {
        align: Vec<Alignment>,
        rows: Vec<Vec<Vec<Inline>>>,
    },
}

impl Block {
    #[cfg(test)]

    /// The visuals this block draws: its own code or display formula, or the
    /// inline formulas in its text.
    pub(super) fn visuals(&self) -> impl Iterator<Item = VisualId> + '_ {
        let (own, prose, rows): (_, &[Inline], &[Vec<Vec<Inline>>]) = match self {
            Self::Code { id, .. } | Self::Math { id, .. } => (Some(*id), &[], &[]),
            Self::Paragraph { content, .. } => (None, content, &[]),
            Self::Table { rows, .. } => (None, &[], rows),
        };
        let inline = prose.iter().chain(rows.iter().flatten().flatten());
        own.into_iter().chain(inline.filter_map(|part| match part {
            Inline::Math { id, .. } => Some(*id),
            _ => None,
        }))
    }
}

fn formula(
    source: &str,
    mode: MathMode,
    scale: Scale,
    count: &mut usize,
    visuals: &mut Visuals,
) -> Option<(VisualId, Arc<str>)> {
    if source.len() > MAX_MATH_BYTES || source.trim().is_empty() || *count >= MAX_MATH {
        return None;
    }
    *count += 1;
    let source: Arc<str> = source.into();
    let id = VisualId::of(("math", mode, scale, &source));
    visuals.want(
        id,
        Source::Math {
            source: source.clone(),
            mode,
            scale,
        },
    );
    Some((id, source))
}
#[cfg(test)]
#[path = "rich/sheprd_tests.rs"]
mod tests;
