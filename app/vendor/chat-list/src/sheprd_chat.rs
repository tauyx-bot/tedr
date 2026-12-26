// Modified for tedr from sheprd-gpui/chat/view/rich.rs. Prepared document per list row.
#[path = "chat/sheprd_geometry.rs"]
mod geometry;
#[path = "chat/sheprd_inline.rs"]
mod inline;
#[path = "chat/sheprd_interaction.rs"]
mod interaction;
#[path = "chat/sheprd_selection.rs"]
mod selection;
#[path = "chat/sheprd_syntax.rs"]
mod syntax;
pub use interaction::{Reading, Selectable};
#[path = "chat/sheprd_rich.rs"]
mod rich;
#[path = "chat/sheprd_visual.rs"]
mod visual;
use geometry::Fragment;
use gpui::{prelude::*, *};
use inline::{Piece, Runs};
use pulldown_cmark::{Alignment, HeadingLevel};
use rich::{Block, Breaks, CodeText, Inline, Kind, Style};
use selection::Cell;
use std::{collections::HashMap, ops::Range};
use visual::{Drawn, Source, VisualId, Visuals};

#[derive(Clone, Copy)]
pub struct Ink {
    pub text: u32,
    pub surface: u32,
    pub border: u32,
    pub muted: u32,
    pub accent: u32,
}
pub struct Document {
    colors: HashMap<usize, Vec<syntax::Marks>>,
    blocks: Vec<Block>,
    drawings: HashMap<VisualId, Drawn>,
    ink: Ink,
}
impl Document {
    pub fn prepare(source: &str, user: bool, ink: Ink) -> Option<Self> {
        let mut visuals = Visuals::default();
        let blocks = rich::parse_with(
            source,
            if user { Breaks::Hard } else { Breaks::Soft },
            &mut visuals,
        )?;
        let mut drawings = HashMap::new();
        let mut remaining = 8 * 1024 * 1024usize;
        for (id, value) in visuals.0 {
            if let Source::Math {
                source,
                mode,
                scale,
            } = value
                && remaining > 0
            {
                let result = std::panic::catch_unwind(|| {
                    rich::draw_math(&source, mode, 14. * scale.factor(), ink.text)
                });
                if let Ok(Ok(drawn)) = result {
                    let cost = (drawn.width * drawn.height * 16.) as usize;
                    if cost <= remaining {
                        remaining -= cost;
                        drawings.insert(id, drawn);
                    } else {
                        break;
                    }
                }
            }
        }
        let mut colors = HashMap::new();
        for (index, block) in blocks.iter().enumerate() {
            if let Block::Code {
                language,
                source,
                highlight: true,
                ..
            } = block
            {
                let lines = source
                    .lines()
                    .take(rich::MAX_CODE_LINES)
                    .map(|s| {
                        syntax::marks(&CodeText::expand(s).text, language, ink.surface < 0x808080)
                    })
                    .collect();
                colors.insert(index, lines);
            }
        }
        Some(Self {
            colors,
            blocks,
            drawings,
            ink,
        })
    }
    pub fn texture_bytes(&self) -> usize {
        self.drawings
            .values()
            .map(|d| (d.width * d.height * 16.) as usize)
            .sum()
    }
    fn style(&self, style: &Style) -> HighlightStyle {
        HighlightStyle {
            font_weight: if style.size.is_some_and(rich::Size::heavy) {
                Some(FontWeight::BOLD)
            } else {
                style.bold.then_some(FontWeight::SEMIBOLD)
            },
            font_style: style.italic.then_some(FontStyle::Italic),
            color: style.link.as_ref().map(|_| rgb(self.ink.accent).into()),
            strikethrough: style.strike.then_some(StrikethroughStyle {
                thickness: px(1.),
                ..Default::default()
            }),
            background_color: style.code.then(|| rgb(self.ink.border).into()),
            ..Default::default()
        }
    }
    fn formula(&self, id: VisualId, source: &str) -> AnyElement {
        match self.drawings.get(&id) {
            Some(d) => img(d.texture.clone())
                .w(px(d.width))
                .h(px(d.height))
                .flex_none()
                .into_any_element(),
            None => div()
                .font_family("Consolas")
                .child(source.to_owned())
                .into_any_element(),
        }
    }
    fn rich_inline(&self, content: &[Inline], fragment: Option<Fragment>) -> Div {
        if let Some(Prose { text, spans }) = prose_spans(content) {
            let highlights = spans
                .iter()
                .map(|(range, style)| (range.clone(), self.style(style)));
            let fonts = spans
                .iter()
                .filter(|(_, s)| s.code)
                .map(|(range, _)| (range.clone(), SharedString::from("Consolas")));
            let text = match &fragment {
                Some(f) => f.styled(text, highlights, &self.ink),
                None => StyledText::new(text).with_highlights(highlights),
            }
            .with_font_family_overrides(fonts);
            let view = div()
                .debug_selector(|| "chat-prose".into())
                .w_full()
                .min_w_0();
            return match fragment {
                Some(f) => f.attach(view, Some(text.layout().clone())),
                None => view,
            }
            .child(text);
        }
        let mut runs = Runs::default();
        let mut offset = 0;
        for part in content {
            match part {
                Inline::Text(text, style) => {
                    for word in text.split_inclusive(char::is_whitespace) {
                        let part = fragment
                            .as_ref()
                            .map(|f| f.range(offset..offset + word.len()));
                        offset += word.len();
                        let marks = [(0..word.len(), self.style(style))];
                        let run = match &part {
                            Some(f) => f.styled(word.to_owned(), marks, &self.ink),
                            None => StyledText::new(word.to_owned()).with_highlights(marks),
                        };
                        let item = div()
                            .max_w_full()
                            .when_some(style.size, |d, s| {
                                d.text_size(px(14. * s.scale()))
                                    .line_height(relative(s.line_height()))
                            })
                            .when(style.code, |d| d.font_family("Consolas"));
                        let item = match part {
                            Some(f) => f.attach(item, Some(run.layout().clone())),
                            None => item,
                        }
                        .child(run);
                        runs.push(
                            Piece::Word {
                                spaced: word.ends_with(char::is_whitespace),
                            },
                            item.into_any_element(),
                        );
                    }
                }
                Inline::Math { id, source, .. } => {
                    let item = div().flex_none().child(self.formula(*id, source));
                    let item = match &fragment {
                        Some(f) => f
                            .range(offset..offset + source.len())
                            .atomic(item, &self.ink),
                        None => item,
                    };
                    offset += source.len();
                    runs.push(Piece::Math, item.into_any_element())
                }
                Inline::Break => {
                    offset += 1;
                    runs.push(Piece::Break, div().w_full().into_any_element())
                }
            }
        }
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .min_w_0()
            .children(runs.finish())
    }
    fn paragraph(
        &self,
        kind: Kind,
        indent: usize,
        content: &[Inline],
        fragment: Option<Fragment>,
    ) -> Div {
        let row = div().min_w_0().pl(px(indent.min(6) as f32 * 20.));
        if kind == Kind::Rule {
            return row.h(px(1.)).bg(rgb(self.ink.border));
        }
        let row = row
            .when_some(heading(kind), |row, level| {
                row.font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(14. * rich::heading_scale(level)))
                    .line_height(relative(1.3))
            })
            .when(kind == Kind::Quote, |r| {
                r.px(px(12.))
                    .py(px(7.))
                    .rounded(px(4.))
                    .bg(rgb(self.ink.surface))
                    .border_l_2()
                    .border_color(rgb(self.ink.accent))
            });
        let marker = match kind {
            Kind::Bullet => Some("•".to_owned()),
            Kind::Numbered(n) => Some(format!("{n}.")),
            _ => None,
        };
        let inline = self.rich_inline(content, fragment);
        if let Some(marker) = marker {
            row.flex()
                .gap(px(8.))
                .child(div().flex_none().child(marker))
                .child(inline.flex_1())
        } else {
            row.child(inline)
        }
    }
    fn table(
        &self,
        align: &[Alignment],
        rows: &[Vec<Vec<Inline>>],
        block: usize,
        scope: Option<&Selectable<'_>>,
    ) -> Stateful<Div> {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let widths: Vec<_> = (0..columns)
            .map(|column| {
                let length = rows
                    .iter()
                    .filter_map(|row| row.get(column))
                    .map(|cell| {
                        cell.iter()
                            .map(|inline| match inline {
                                Inline::Text(text, _) => text.chars().count(),
                                Inline::Math { source, .. } => source.chars().count(),
                                Inline::Break => 0,
                            })
                            .sum::<usize>()
                    })
                    .max()
                    .unwrap_or(0);
                (length as f32 * 14. * 0.5 + 24.).clamp(100., 260.)
            })
            .collect();
        let width: f32 = widths.iter().sum();
        div()
            .id("table-scroll")
            .min_w_0()
            .overflow_x_scroll()
            .rounded(px(5.))
            .border_1()
            .border_color(rgb(self.ink.border))
            .children(rows.iter().enumerate().map(|(row_index, row)| {
                div()
                    .flex()
                    .w_full()
                    .min_w(px(width))
                    .when(row_index == 0, |r| {
                        r.bg(rgb(self.ink.surface))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(row_index > 0, |r| {
                        r.border_t_1().border_color(rgb(self.ink.border))
                    })
                    .children(row.iter().enumerate().map(|(column, content)| {
                        div()
                            .id(("cell", row_index * columns + column))
                            .flex_grow(1.)
                            .flex_shrink_0()
                            .flex_basis(px(widths[column]))
                            .min_w(px(widths[column]))
                            .px(px(10.))
                            .py(px(7.))
                            .when(column > 0, |c| {
                                c.border_l_1().border_color(rgb(self.ink.border))
                            })
                            .child(
                                self.rich_inline(
                                    content,
                                    scope
                                        .and_then(|s| {
                                            s.fragment(Cell {
                                                block,
                                                row: row_index,
                                                column,
                                            })
                                        })
                                        .map(|f| {
                                            if matches!(
                                                align.get(column),
                                                Some(Alignment::Center | Alignment::Right)
                                            ) {
                                                f.aligned()
                                            } else {
                                                f
                                            }
                                        }),
                                )
                                .when(align.get(column) == Some(&Alignment::Center), |c| {
                                    c.text_align(TextAlign::Center)
                                })
                                .when(align.get(column) == Some(&Alignment::Right), |c| {
                                    c.text_align(TextAlign::Right)
                                }),
                            )
                    }))
            }))
    }
    pub fn view(&self) -> Div {
        self.selectable_view(None)
    }
    pub fn selectable_view(&self, scope: Option<&Selectable<'_>>) -> Div {
        self.cards(scope, |_, _, _, body| {
            body(false, rich::MAX_CODE_LINES)
                .text_size(px(13.))
                .into_any_element()
        })
    }
    pub fn cards(
        &self,
        scope: Option<&Selectable<'_>>,
        mut card: impl FnMut(
            usize,
            &str,
            std::sync::Arc<str>,
            &dyn Fn(bool, usize) -> Stateful<Div>,
        ) -> AnyElement,
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(10.))
            .children(self.blocks.iter().enumerate().map(|(index, block)| {
                let fragment = scope.and_then(|s| s.fragment(Cell::block(index)));
                let body = match block {
                    Block::Paragraph {
                        kind,
                        indent,
                        content,
                    } => self
                        .paragraph(*kind, *indent, content, fragment)
                        .into_any_element(),
                    Block::Table { align, rows } => {
                        self.table(align, rows, index, scope).into_any_element()
                    }
                    Block::Math { id, source } => div()
                        .id("formula")
                        .overflow_x_scroll()
                        .py_1()
                        .child(
                            div().flex().child(
                                div()
                                    .when_some(fragment, |v, f| f.atomic(v, &self.ink))
                                    .child(self.formula(*id, source)),
                            ),
                        )
                        .into_any_element(),
                    Block::Code {
                        language, source, ..
                    } => card(index, language, source.clone(), &|wrap, limit| {
                        div()
                            .id(("code-scroll", index))
                            .min_w_0()
                            .w_full()
                            .when(!wrap, |v| v.overflow_x_scroll().whitespace_nowrap())
                            .font_family("Consolas")
                            .line_height(relative(1.55))
                            .children(
                                source
                                    .split_inclusive('\n')
                                    .take(limit.min(rich::MAX_CODE_LINES))
                                    .enumerate()
                                    .map(|(row, line)| {
                                        let line =
                                            CodeText::expand(line.trim_end_matches(['\r', '\n']))
                                                .text;
                                        let f = scope.and_then(|s| {
                                            s.fragment(Cell {
                                                block: index,
                                                row,
                                                column: 0,
                                            })
                                        });
                                        let spans = self
                                            .colors
                                            .get(&index)
                                            .and_then(|v| v.get(row))
                                            .into_iter()
                                            .flatten()
                                            .map(|(range, color)| {
                                                (
                                                    range.clone(),
                                                    HighlightStyle {
                                                        color: Some(rgb(*color).into()),
                                                        ..Default::default()
                                                    },
                                                )
                                            });
                                        let text = match &f {
                                            Some(f) => f.styled(line, spans, &self.ink),
                                            None => StyledText::new(line).with_highlights(spans),
                                        };
                                        div()
                                            .min_h(px(20.))
                                            .when_some(f, |v, f| {
                                                f.attach(v, Some(text.layout().clone()))
                                            })
                                            .child(text)
                                    }),
                            )
                    }),
                };
                div().id(("chat-rich", index)).min_w_0().child(body)
            }))
    }
}
fn heading(kind: Kind) -> Option<HeadingLevel> {
    match kind {
        Kind::Heading(level) => Some(level),
        _ => None,
    }
}

/// Byte ranges are shared by style, font and link handling, including Unicode.
/// Mixed formulas use the inline-atom layout; normal text stays one element.
struct Prose<'a> {
    text: String,
    spans: Vec<(Range<usize>, &'a Style)>,
}

fn prose_spans(content: &[Inline]) -> Option<Prose<'_>> {
    // One shaped run has one text size, so sized spans lay out by word too.
    if content.iter().any(|part| {
        matches!(
            part,
            Inline::Math { .. } | Inline::Text(_, Style { size: Some(_), .. })
        )
    }) {
        return None;
    }
    let mut text = String::new();
    let mut spans = Vec::new();
    for part in content {
        match part {
            Inline::Text(value, style) => {
                let start = text.len();
                text.push_str(value);
                if start != text.len() {
                    spans.push((start..text.len(), style));
                }
            }
            Inline::Break => text.push('\n'),
            Inline::Math { .. } => return None,
        }
    }
    Some(Prose { text, spans })
}
