//! Keeping the entry list's measured rows in step with the transcript: a
//! streamed chunk remeasures one row, a new entry appends one, a truncation
//! drops rows from the front, and anything else starts the list over.

use crate::EntryId;
use std::ops::Range;

/// One edit of the list: the rows in `range` become `count` new rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Splice {
    pub(crate) range: Range<usize>,
    pub(crate) count: usize,
}

/// How to bring a list showing `old` to `new`, both entry ids with their
/// revisions; `None` when only a reset will do.
pub(crate) fn splices(old: &[(EntryId, u64)], new: &[(EntryId, u64)]) -> Option<Vec<Splice>> {
    let Some(&(first, _)) = new.first() else {
        return old.is_empty().then(Vec::new);
    };
    if let Some(&(old_first, _)) = old.first()
        && first != old_first
        && new.iter().any(|(id, _)| *id == old_first)
    {
        // Older entries were prepended ahead of the first row we already held.
        let prepended = new.iter().position(|(id, _)| *id == old_first)?;
        if old.len() > new.len() - prepended
            || old
                .iter()
                .zip(&new[prepended..])
                .any(|(old, new)| old.0 != new.0)
        {
            return None;
        }
        let mut splices = vec![
            Splice {
                range: 0..0,
                count: prepended,
            },
            // The old first row no longer carries the top history header.
            Splice {
                range: prepended..prepended + 1,
                count: 1,
            },
        ];
        splices.extend(
            old.iter()
                .zip(&new[prepended..])
                .enumerate()
                .skip(1)
                .filter(|(_, (old, new))| old.1 != new.1)
                .map(|(index, _)| Splice {
                    range: prepended + index..prepended + index + 1,
                    count: 1,
                }),
        );
        let tail = prepended + old.len();
        if new.len() > tail {
            splices.push(Splice {
                range: tail..tail,
                count: new.len() - tail,
            });
        }
        return Some(splices);
    }
    // Entries before the first kept one were truncated away.
    let dropped = old
        .iter()
        .position(|(id, _)| *id == first)
        .unwrap_or(old.len());
    let kept = &old[dropped..];
    if kept.len() > new.len() || kept.iter().zip(new).any(|(old, new)| old.0 != new.0) {
        return None;
    }
    let mut splices = Vec::new();
    if dropped > 0 {
        splices.push(Splice {
            range: 0..dropped,
            count: 0,
        });
    }
    splices.extend(
        kept.iter()
            .zip(new)
            .enumerate()
            .filter(|(_, (old, new))| old.1 != new.1)
            .map(|(index, _)| Splice {
                range: index..index + 1,
                count: 1,
            }),
    );
    if new.len() > kept.len() {
        splices.push(Splice {
            range: kept.len()..kept.len(),
            count: new.len() - kept.len(),
        });
    }
    Some(splices)
}

// chat/chats/view_sync.rs: the host projects a changed suffix, not a second transcript.
use crate::glide::{Glide, splice_in_place};
use gpui::{ListOffset, ListState};
type Key = (EntryId, u64);

/// chat/chats/view_sync.rs: redraw the matching entry without rebuilding the list.
pub fn remeasure(list: &ListState, mut keys: impl Iterator<Item = EntryId>, id: EntryId) {
    if let Some(index) = keys.position(|entry| entry == id) {
        splice_in_place(list, index..index + 1, 1);
    }
}

// chat/chats/history.rs: the host owns request availability and seek state.
pub fn near_history(list: &ListState, glide: &Glide) -> bool {
    glide.stopped() && list.item_count() != 0 && list.logical_scroll_top().item_ix <= 24
}

pub fn sync_view(
    list: &ListState,
    glide: &mut Glide,
    base: usize,
    old: &[Key],
    new: &[Key],
    snapshot: bool,
    replacement: impl FnOnce(usize) -> Option<EntryId>,
) {
    if !snapshot
        && list.item_count() != 0
        && let Some(edits) = splices(old, new)
    {
        if old.last() != new.last() {
            glide.note_output();
        }
        for Splice { range, count } in edits {
            if range.is_empty() && base + range.start == list.item_count() {
                glide.note_added_rows(count);
            }
            splice_in_place(list, base + range.start..base + range.end, count);
        }
        return;
    }
    let top = list.logical_scroll_top();
    let place = glide
        .stopped()
        .then(|| {
            if top.item_ix < base {
                return Some(top.item_ix);
            }
            let (reading, _) = old.get(top.item_ix - base)?;
            let locate = |key| new.iter().position(|(id, _)| *id == key).map(|i| base + i);
            locate(*reading).or_else(|| replacement(top.item_ix).and_then(locate))
        })
        .flatten();
    list.reset(base + new.len());
    if let Some(item_ix) = place {
        let same = item_ix < base
            || old
                .get(top.item_ix - base)
                .is_some_and(|k| k.0 == new[item_ix - base].0);
        list.scroll_to(ListOffset {
            item_ix,
            offset_in_item: if same {
                top.offset_in_item
            } else {
                gpui::px(0.)
            },
        });
        if old.last() != new.last() {
            glide.note_output();
        }
    } else {
        glide.reset(list);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(pairs: &[(u64, u64)]) -> Vec<(EntryId, u64)> {
        pairs
            .iter()
            .map(|&(id, revision)| (EntryId(id), revision))
            .collect()
    }

    #[test]
    fn a_new_entry_appends_a_row() {
        assert_eq!(
            splices(&keys(&[(1, 0)]), &keys(&[(1, 0), (2, 3)])),
            Some(vec![Splice {
                range: 1..1,
                count: 1
            }])
        );
        assert_eq!(
            splices(&[], &keys(&[(1, 0), (2, 0)])),
            Some(vec![Splice {
                range: 0..0,
                count: 2
            }])
        );
    }

    #[test]
    fn a_streamed_chunk_remeasures_its_row() {
        assert_eq!(
            splices(&keys(&[(1, 0), (2, 1)]), &keys(&[(1, 0), (2, 2)])),
            Some(vec![Splice {
                range: 1..2,
                count: 1
            }])
        );
        assert_eq!(
            splices(&keys(&[(1, 0)]), &keys(&[(1, 0)])),
            Some(Vec::new())
        );
    }

    #[test]
    fn a_truncation_drops_rows_from_the_front() {
        assert_eq!(
            splices(&keys(&[(1, 0), (2, 0), (3, 0)]), &keys(&[(3, 0), (4, 1)])),
            Some(vec![
                Splice {
                    range: 0..2,
                    count: 0
                },
                Splice {
                    range: 1..1,
                    count: 1
                }
            ])
        );
    }

    #[test]
    fn prepending_older_entries_splices_the_front_and_remeasures_old_first() {
        assert_eq!(
            splices(
                &keys(&[(5, 0), (6, 1)]),
                &keys(&[(2, 0), (3, 0), (4, 0), (5, 0), (6, 2), (7, 0)])
            ),
            Some(vec![
                Splice {
                    range: 0..0,
                    count: 3,
                },
                Splice {
                    range: 3..4,
                    count: 1,
                },
                Splice {
                    range: 4..5,
                    count: 1,
                },
                Splice {
                    range: 5..5,
                    count: 1,
                },
            ])
        );
    }

    #[test]
    fn anything_else_starts_over() {
        assert_eq!(
            splices(&keys(&[(1, 0), (2, 0)]), &keys(&[(1, 0), (3, 0)])),
            None
        );
        assert_eq!(splices(&keys(&[(1, 0), (2, 0)]), &keys(&[(1, 0)])), None);
        assert_eq!(splices(&keys(&[(1, 0)]), &[]), None);
        assert_eq!(splices(&[], &[]), Some(Vec::new()));
    }
    #[test]
    fn unordered_prepend_and_tail_eviction() {
        let a = (EntryId(7), 0);
        let b = (EntryId(2), 0);
        let c = (EntryId(90), 0);
        assert_eq!(
            splices(&[a, b], &[c, a, b]).unwrap()[0],
            Splice {
                range: 0..0,
                count: 1
            }
        );
        assert!(splices(&[a, b], &[c, a]).is_none());
        let list = ListState::new(0, gpui::ListAlignment::Top, gpui::px(400.));
        let mut glide = Glide::new(&list);
        sync_view(&list, &mut glide, 0, &[], &[a, b], true, |_| None);
        glide.user_scrolled();
        list.scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: gpui::px(7.),
        });
        sync_view(&list, &mut glide, 0, &[a, b], &[c, a], false, |_| None);
        assert_eq!(list.logical_scroll_top().item_ix, 1);
        assert_eq!(list.logical_scroll_top().offset_in_item, gpui::px(7.));
    }
}
