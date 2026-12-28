// Modified for tedr: project local prepared blocks instead of the upstream transcript.
use super::{Caret, Cell, Key, Position, Region};
use crate::{
    EntryId,
    chat::rich::{Block, CodeText, Inline, Kind, MAX_CODE_LINES},
};
use std::{collections::HashMap, ops::Range, rc::Rc, sync::Arc};

enum Text {
    Owned(String),
    Shared(Arc<str>),
    /// A code line as drawn, and the block's source it starts at `start` of,
    /// which copy takes with its original tabs.
    Code {
        line: CodeText,
        source: Arc<str>,
        start: usize,
    },
}

pub(crate) struct Segment {
    position: Position,
    text: Text,
    atoms: Vec<Range<usize>>,
    pub(super) separator: &'static str,
}

impl Segment {
    pub(crate) fn text(&self) -> &str {
        match &self.text {
            Text::Owned(text) => text,
            Text::Shared(text) => text,
            Text::Code { line, .. } => &line.text,
        }
    }

    /// The drawn code line this segment selects, when it is one.
    pub(in crate::chat) fn code(&self) -> Option<&CodeText> {
        match &self.text {
            Text::Code { line, .. } => Some(line),
            _ => None,
        }
    }

    pub(crate) fn atomic(&self) -> &[Range<usize>] {
        &self.atoms
    }

    /// Original byte offset relative to this code line; ordinary prose is an
    /// identity map. A caret inside expanded tab spaces maps to the tab start.
    pub(crate) fn source_offset(&self, offset: usize) -> usize {
        let offset = self
            .text()
            .floor_char_boundary(offset.min(self.text().len()));
        self.code().map_or(offset, |line| line.source(offset))
    }

    pub(super) fn caret(&self, offset: usize) -> usize {
        let offset = self
            .text()
            .floor_char_boundary(offset.min(self.text().len()));
        self.atoms
            .iter()
            .find(|atom| atom.start < offset && offset < atom.end)
            .map_or(offset, |atom| {
                if offset - atom.start < atom.end - offset {
                    atom.start
                } else {
                    atom.end
                }
            })
    }

    pub(super) fn copy(&self, offsets: Range<usize>) -> &str {
        if offsets.is_empty() {
            return "";
        }
        let Text::Code {
            line,
            source,
            start: line_start,
        } = &self.text
        else {
            return &self.text()[offsets];
        };
        let start = self.source_offset(offsets.start);
        let end = line.source_end(offsets.end);
        &source[line_start + start..line_start + end.max(start)]
    }
}

pub(super) struct EntryText {
    pub(super) id: EntryId,
    pub(super) revision: u64,
    pub(super) version: u64,
    pub(super) continuation: bool,
    pub(super) segments: Vec<Segment>,
    positions: HashMap<Position, usize>,
}

/// A segment's place in transcript order: its entry's index, then its own
/// index within the entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Order {
    pub(super) entry: usize,
    pub(super) segment: usize,
}

#[derive(Default)]
pub(crate) struct Document {
    pub(super) entries: Vec<Rc<EntryText>>,
    positions: HashMap<EntryId, usize>,
    epoch: u64,
    version: u64,
}

impl Document {
    pub(crate) fn key(&self, entry: EntryId, region: Region, cell: Cell) -> Option<Key> {
        let projection = self.entries.get(*self.positions.get(&entry)?)?;
        let position = Position { region, cell };
        projection.positions.get(&position)?;
        Some(Key {
            entry,
            revision: projection.version,
            epoch: self.epoch,
            position,
        })
    }

    pub(crate) fn segment(&self, key: Key) -> Option<&Segment> {
        let order = self.order(key)?;
        self.entries.get(order.entry)?.segments.get(order.segment)
    }

    pub(super) fn order(&self, key: Key) -> Option<Order> {
        if key.epoch != self.epoch {
            return None;
        }
        let entry = *self.positions.get(&key.entry)?;
        let projection = self.entries.get(entry)?;
        (projection.version == key.revision).then_some(())?;
        Some(Order {
            entry,
            segment: *projection.positions.get(&key.position)?,
        })
    }

    pub(super) fn ends(&self) -> Option<(Caret, Caret)> {
        let first = self
            .entries
            .iter()
            .find(|entry| !entry.segments.is_empty())?;
        let last = self
            .entries
            .iter()
            .rev()
            .find(|entry| !entry.segments.is_empty())?;
        let caret = |entry: &EntryText, segment: &Segment, offset| Caret {
            key: Key {
                entry: entry.id,
                revision: entry.version,
                epoch: self.epoch,
                position: segment.position,
            },
            offset,
        };
        Some((
            caret(first, first.segments.first()?, 0),
            caret(
                last,
                last.segments.last()?,
                last.segments.last()?.text().len(),
            ),
        ))
    }
    pub(crate) fn sync<'a>(
        &mut self,
        first: usize,
        rows: impl Iterator<Item = (EntryId, u64, &'a str, Option<&'a crate::Document>, bool)>,
    ) {
        let mut cached: HashMap<_, _> = self.entries.drain(first..).map(|e| (e.id, e)).collect();
        for key in cached.keys() {
            self.positions.remove(key);
        }
        for (id, revision, text, rich, continuation) in rows {
            let revision = revision * 2 + u64::from(rich.is_some());
            let projected = match cached.remove(&id) {
                Some(e) if e.revision == revision => e,
                _ => {
                    self.version = self.version.wrapping_add(1);
                    let mut b = Builder {
                        segments: Vec::new(),
                    };
                    if let Some(doc) = rich {
                        b.blocks(Region::Body(0), &doc.blocks);
                    } else if !text.is_empty() {
                        b.plain(Region::Body(0), Cell::default(), text.to_owned());
                    }
                    let positions = b
                        .segments
                        .iter()
                        .enumerate()
                        .map(|(i, s)| (s.position, i))
                        .collect();
                    Rc::new(EntryText {
                        id,
                        revision,
                        version: self.version,
                        continuation,
                        segments: b.segments,
                        positions,
                    })
                }
            };
            self.positions.insert(id, self.entries.len());
            self.entries.push(projected);
        }
    }
}
struct Builder {
    segments: Vec<Segment>,
}
impl Builder {
    fn push(
        &mut self,
        position: Position,
        text: Text,
        atoms: Vec<Range<usize>>,
        separator: &'static str,
    ) {
        self.segments.push(Segment {
            position,
            text,
            atoms,
            separator,
        });
    }

    fn plain(&mut self, region: Region, cell: Cell, text: String) {
        self.push(
            Position { region, cell },
            Text::Owned(text),
            Vec::new(),
            "\n",
        );
    }

    fn blocks(&mut self, region: Region, blocks: &[Block]) {
        for (block, content) in blocks.iter().enumerate() {
            let position = Position {
                region,
                cell: Cell::block(block),
            };
            match content {
                Block::Paragraph { kind, content, .. } => {
                    if *kind != Kind::Rule {
                        self.inline(position, content, "\n\n");
                    }
                }
                Block::Math { source, .. } => self.push(
                    position,
                    Text::Shared(source.clone()),
                    std::iter::once(0..source.len()).collect(),
                    "\n\n",
                ),
                Block::Code { source, .. } => self.code(region, block, source),
                Block::Table { rows, .. } => {
                    for (row, cells) in rows.iter().enumerate() {
                        for (column, content) in cells.iter().enumerate() {
                            self.inline(
                                Position {
                                    cell: Cell { block, row, column },
                                    ..position
                                },
                                content,
                                if column > 0 {
                                    "\t"
                                } else if row > 0 {
                                    "\n"
                                } else {
                                    "\n\n"
                                },
                            );
                        }
                    }
                }
            }
        }
    }

    fn code(&mut self, region: Region, block: usize, source: &Arc<str>) {
        let mut offset = 0;
        for (row, raw) in source
            .split_inclusive('\n')
            .take(MAX_CODE_LINES)
            .enumerate()
        {
            let line = raw
                .strip_suffix('\n')
                .map(|line| line.strip_suffix('\r').unwrap_or(line))
                .unwrap_or(raw);
            self.push(
                Position {
                    region,
                    cell: Cell {
                        block,
                        row,
                        column: 0,
                    },
                },
                Text::Code {
                    line: CodeText::expand(line),
                    source: source.clone(),
                    start: offset,
                },
                Vec::new(),
                if row == 0 { "\n\n" } else { "\n" },
            );
            offset += raw.len();
        }
    }

    fn inline(&mut self, position: Position, content: &[Inline], separator: &'static str) {
        let mut text = String::new();
        let mut atoms = Vec::new();
        for inline in content.iter() {
            match inline {
                Inline::Text(value, _) => text.push_str(value),
                Inline::Math { source, .. } => {
                    let start = text.len();
                    text.push_str(source);
                    atoms.push(start..text.len());
                }
                Inline::Break => text.push('\n'),
            }
        }
        self.push(position, Text::Owned(text), atoms, separator);
    }
}
