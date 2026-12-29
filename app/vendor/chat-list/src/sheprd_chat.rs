// Modified for tedr from sheprd-gpui/chat/view/rich.rs. Prepared document per list row.
#[cfg(test)]
#[path = "chat/sheprd_baseline.rs"]
mod baseline;
#[path = "chat/sheprd_geometry.rs"]
mod geometry;
#[path = "chat/sheprd_inline.rs"]
mod inline;
#[path = "chat/sheprd_interaction.rs"]
mod interaction;
#[path = "chat/sheprd_selection.rs"]
mod selection;
#[path = "chat/highlight.rs"]
mod syntax;
pub use interaction::{Reading, Selectable};
#[path = "chat/sheprd_rich.rs"]
mod rich;
#[path = "chat/sheprd_visual.rs"]
mod visual;
use geometry::Fragment;
use gpui::{prelude::*, *};
use inline::{Piece, Runs, rise, text_baseline};
use pulldown_cmark::{Alignment, HeadingLevel};
use rich::{Block, Breaks, CodeText, Inline, Kind, Style};
use selection::Cell;
use std::{collections::HashMap, ops::Range};
use visual::{Drawn, Source, VisualId, Visuals};

const RASTER_SIZE: f32 = 14.;
#[derive(Clone, Copy)]
struct RichContext<'a> {
    cwd: &'a str,
    window: &'a Window,
    message: f32,
}

#[derive(Clone, Copy)]
pub struct Ink {
    pub added: u32,
    pub removed: u32,
    pub text: u32,
    pub surface: u32,
    pub border: u32,
    pub muted: u32,
    pub accent: u32,
}
pub struct Document {
    colors: HashMap<VisualId, Vec<syntax::Marks>>,
    blocks: std::sync::Arc<[Block]>,
    drawings: HashMap<VisualId, Drawn>,
    ink: Ink,
}
#[cfg(test)]
#[core::prelude::v1::test]
fn structure_precedes_highlighting() {
    let ink = Ink {
        text: 0,
        surface: 0,
        border: 0,
        muted: 0,
        accent: 0,
        added: 0,
        removed: 0,
    };
    let (doc, finish) = Document::staged(
        "```ts\nlet a = 1;\n```\n\n| x | y |\n| --- | --- |\n| a | b |",
        false,
        ink,
    )
    .unwrap();
    assert!(matches!(
        &doc.blocks[..],
        [Block::Code { .. }, Block::Table { .. }]
    ));
    let ready = finish.unwrap()();
    assert!(std::sync::Arc::ptr_eq(&doc.blocks, &ready.blocks));
}
#[cfg(test)]
#[core::prelude::v1::test]
fn visual_jobs_follow_parser_identity() {
    let ink = Ink {
        text: 0,
        surface: 0,
        border: 0,
        muted: 0,
        accent: 0,
        added: 0,
        removed: 0,
    };
    let repeated = "```rs\nlet x = 1;\n```\n\n".repeat(2);
    let doc = Document::prepare(&repeated, false, ink).unwrap();
    assert_eq!(doc.blocks.len(), 2);
    assert_eq!(doc.colors.len(), 1);
    let (_, inline) = Document::staged("before $x^2$ after", false, ink).unwrap();
    assert!(inline.is_some());
    let (_, open) = Document::staged("```rs\nlet x = 1;", false, ink).unwrap();
    assert!(open.is_none());
    let (entity, finish) = Document::staged("a &amp; b", false, ink).unwrap();
    assert!(finish.is_none());
    let Block::Paragraph { content, .. } = &entity.blocks[0] else {
        panic!("paragraph")
    };
    assert_eq!(prose_spans(content).unwrap().text, "a & b");
    assert!(Document::staged("普通正文", false, ink).is_none());
    let (indented, _) = Document::staged("    let value = 1", false, ink).unwrap();
    assert!(indented.has_code());
}
impl Document {
    pub fn has_code(&self) -> bool {
        self.blocks.iter().any(|b| matches!(b, Block::Code { .. }))
    }
    pub fn prepare(source: &str, user: bool, ink: Ink) -> Option<Self> {
        let (doc, finish) = Self::staged(source, user, ink)?;
        Some(finish.map_or(doc, |finish| finish()))
    }
    pub fn staged(
        source: &str,
        user: bool,
        ink: Ink,
    ) -> Option<(Self, Option<impl FnOnce() -> Self + Send + use<>>)> {
        let mut visuals = Visuals::default();
        let blocks = rich::parse_with(
            source,
            if user { Breaks::Hard } else { Breaks::Soft },
            &mut visuals,
        )?;
        // Preserve the existing plain row only when the parser found no transformation.
        if let [
            Block::Paragraph {
                kind: Kind::Paragraph,
                indent: 0,
                content,
            },
        ] = blocks.as_slice()
            && let [Inline::Text(text, style)] = content.as_slice()
            && text == source
            && *style == Style::default()
        {
            return None;
        }
        let doc = Self {
            blocks: blocks.into(),
            ink,
            colors: HashMap::new(),
            drawings: HashMap::new(),
        };
        if visuals.0.is_empty() {
            return Some((doc, None));
        }
        let blocks = doc.blocks.clone();
        Some((
            doc,
            Some(move || {
                let mut drawings = HashMap::new();
                let mut colors = HashMap::new();
                let mut remaining = 8 * 1024 * 1024usize;
                for (id, value) in visuals.0 {
                    if let Source::Code { language, source } = value {
                        colors.insert(id, syntax::lines(&source, &language));
                        continue;
                    }
                    if let Source::Math {
                        source,
                        mode,
                        scale,
                    } = value
                        && remaining > 0
                    {
                        let result = std::panic::catch_unwind(|| {
                            rich::draw_math(&source, mode, RASTER_SIZE * scale.factor(), ink.text)
                        });
                        if let Ok(Ok(drawn)) = result {
                            let cost = (drawn.width * drawn.height * 16.) as usize;
                            if cost <= remaining {
                                remaining -= cost;
                                drawings.insert(id, drawn);
                            } else {
                                remaining = 0;
                            }
                        }
                    }
                }
                Self {
                    colors,
                    blocks,
                    drawings,
                    ink,
                }
            }),
        ))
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
    fn formula(
        &self,
        id: VisualId,
        source: &str,
        inline: Option<rich::Scale>,
        context: RichContext<'_>,
    ) -> Div {
        let size = context.message * inline.map_or(1., rich::Scale::factor);
        let Some(drawn) = self.drawings.get(&id) else {
            return div()
                .max_w_full()
                .font_family("Consolas")
                .text_size(px(size))
                .child(source.to_owned());
        };
        let scale = context.message / RASTER_SIZE;
        let (width, height) = (drawn.width * scale, drawn.height * scale);
        let picture = img(drawn.texture.clone()).w(px(width)).h(px(height));
        if inline.is_none() {
            return div().min_w_0().max_w_full().child(picture);
        }
        let text = context.window.text_system();
        let font = text.resolve_font(&context.window.text_style().font());
        let line = size * 1.6;
        let prose = text_baseline(
            line,
            text.ascent(font, px(size)).into(),
            text.descent(font, px(size)).into(),
        );
        let baseline = drawn.baseline.unwrap_or(drawn.height) * scale;
        // tedr's atomic selection uses a background, not a border.
        let rise = rise(line, prose, baseline, height, 0.);
        div()
            .flex_none()
            .relative()
            .mx(px(-rich::MATH_PADDING * scale))
            .max_w_full()
            .w(px(width))
            .h(px(rise.height))
            .mb(px(rise.margin_bottom))
            .child(picture.absolute().top(px(rise.top)).left(px(0.)))
    }
    fn linked(
        text: StyledText,
        fragment: Option<Fragment>,
        targets: Vec<(Range<usize>, String)>,
        cwd: &str,
        index: usize,
    ) -> AnyElement {
        if targets.is_empty() {
            return text.into_any_element();
        }
        let targets: Vec<_> = targets
            .into_iter()
            .map(|(range, url)| {
                let web = url.starts_with("https://") || url.starts_with("http://");
                let target = if web
                    || cwd.is_empty()
                    || url.starts_with('/')
                    || url.as_bytes().get(1) == Some(&b':')
                {
                    url
                } else {
                    format!("{}/{}", cwd.trim_end_matches(['/', '\\']), url)
                };
                (range, target, web)
            })
            .collect();
        let ranges = targets.iter().map(|(range, _, _)| range.clone()).collect();
        let tips = targets.clone();
        InteractiveText::new(("rich-link", index), text)
            .tooltip(move |offset, w, cx| {
                let (_, url, web) = tips.iter().find(|(range, _, _)| range.contains(&offset))?;
                let tip = if *web {
                    url.clone()
                } else {
                    format!("复制路径：{url}")
                };
                Some(gpui_component::tooltip::Tooltip::new(tip).build(w, cx))
            })
            .on_click(ranges, move |i, _, cx| {
                if fragment.as_ref().is_none_or(Fragment::allows_link) {
                    let (_, url, web) = &targets[i];
                    if *web {
                        cx.open_url(url);
                    } else {
                        cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                    }
                }
            })
            .into_any_element()
    }
    fn rich_inline(
        &self,
        content: &[Inline],
        fragment: Option<Fragment>,
        context: RichContext<'_>,
    ) -> Div {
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
            let targets = spans
                .iter()
                .filter_map(|(range, s)| Some((range.clone(), s.link.clone()?)))
                .collect();
            return match &fragment {
                Some(f) => f.attach(view, Some(text.layout().clone())),
                None => view,
            }
            .child(Self::linked(text, fragment, targets, context.cwd, 0));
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
                                d.text_size(px(context.message * s.scale()))
                                    .line_height(relative(s.line_height()))
                            })
                            .when(style.code, |d| d.font_family("Consolas"));
                        let item = match &part {
                            Some(f) => f.attach(item, Some(run.layout().clone())),
                            None => item,
                        }
                        .child(Self::linked(
                            run,
                            part,
                            style
                                .link
                                .iter()
                                .map(|url| (0..word.len(), url.clone()))
                                .collect(),
                            context.cwd,
                            offset,
                        ));
                        runs.push(
                            Piece::Word {
                                spaced: word.ends_with(char::is_whitespace),
                            },
                            item.into_any_element(),
                        );
                    }
                }
                Inline::Math { id, source, scale } => {
                    let item = self.formula(*id, source, Some(*scale), context);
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
            .items_baseline()
            .gap_y(px(2.))
            .min_w_0()
            .children(runs.finish())
    }
    fn paragraph(
        &self,
        kind: Kind,
        indent: usize,
        content: &[Inline],
        fragment: Option<Fragment>,
        context: RichContext<'_>,
    ) -> Div {
        let row = div().min_w_0().pl(px(indent.min(6) as f32 * 20.));
        if kind == Kind::Rule {
            return row.h(px(1.)).bg(rgb(self.ink.border));
        }
        let row = row
            .when_some(heading(kind), |row, level| {
                row.font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(context.message * rich::heading_scale(level)))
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
        let inline = self.rich_inline(content, fragment, context);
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
        context: RichContext<'_>,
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
                                    context,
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
    pub fn cards(
        &self,
        window: &Window,
        message: f32,
        scope: Option<&Selectable<'_>>,
        cwd: &str,
        mut card: impl FnMut(
            usize,
            &str,
            std::sync::Arc<str>,
            &dyn Fn(bool, usize, f32) -> Div,
        ) -> AnyElement,
    ) -> Div {
        let context = RichContext {
            window,
            message,
            cwd,
        };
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
                        .paragraph(*kind, *indent, content, fragment, context)
                        .into_any_element(),
                    Block::Table { align, rows } => self
                        .table(align, rows, index, scope, context)
                        .into_any_element(),
                    Block::Math { id, source } => div()
                        .id("formula")
                        .overflow_x_scroll()
                        .py_1()
                        .child(
                            div().flex().child(
                                div()
                                    .when_some(fragment, |v, f| f.atomic(v, &self.ink))
                                    .child(self.formula(*id, source, None, context)),
                            ),
                        )
                        .into_any_element(),
                    Block::Code {
                        id,
                        language,
                        source,
                        highlight,
                    } => card(index, language, source.clone(), &|wrap, limit, size| {
                        let diff = crate::diff::is_diff(language)
                            .then(|| crate::diff::rows(source, rich::MAX_CODE_LINES));
                        let rows = source
                            .lines()
                            .take(limit.min(rich::MAX_CODE_LINES))
                            .enumerate()
                            .map(|(row, line)| {
                                let cell = Cell {
                                    block: index,
                                    row,
                                    column: 0,
                                };
                                let f = scope.and_then(|s| s.fragment(cell));
                                let fallback;
                                let code = match scope.and_then(|s| s.code(cell)) {
                                    Some(code) => code,
                                    None => {
                                        fallback = CodeText::expand(line);
                                        &fallback
                                    }
                                };
                                let line = code.text.clone();
                                let kind =
                                    diff.as_ref().and_then(|rows| rows.get(row)).map(|r| r.kind);
                                let (fill, ink) = crate::diff_colors::diff_colors(&self.ink, kind);
                                let sign = crate::diff_colors::diff_sign(&self.ink, kind, fill)
                                    .map(|color| {
                                        (
                                            0..1,
                                            HighlightStyle {
                                                color: Some(rgb(color).into()),
                                                ..Default::default()
                                            },
                                        )
                                    });
                                let spans = self
                                    .colors
                                    .get(id)
                                    .filter(|_| *highlight)
                                    .and_then(|v| v.get(row))
                                    .into_iter()
                                    .flatten()
                                    .filter_map(|(range, color)| {
                                        Some((
                                            syntax::shown(code, range)?,
                                            HighlightStyle {
                                                color: Some(rgb(*color).into()),
                                                ..Default::default()
                                            },
                                        ))
                                    });
                                let spans = sign.into_iter().chain(spans);
                                let text = match &f {
                                    Some(f) => f.styled(line, spans, &self.ink),
                                    None => StyledText::new(line).with_highlights(spans),
                                };
                                let text = div()
                                    .text_color(rgb(ink))
                                    .when(diff.is_some(), |v| v.px(px(6.)))
                                    .when_some(f, |v, f| f.attach(v, Some(text.layout().clone())))
                                    .child(text);
                                crate::code_block::Row {
                                    fill,
                                    text: text.into_any_element(),
                                }
                            })
                            .collect();
                        crate::code_block::body(
                            &self.ink,
                            size,
                            crate::code_block::Look {
                                wrap,
                                numbers: source.lines().nth(4).is_some(),
                            },
                            rows,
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
