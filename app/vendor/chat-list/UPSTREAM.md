# Chat list and plain-text rows

[Sheprd](https://github.com/sheprd-labs/sheprd/tree/c0c291e3be4d9d6949743f0d832c0537f51be43d/crates/sheprd-gpui/src/chat), commit `c0c291e3be4d9d6949743f0d832c0537f51be43d`.
Copyright 2026 Fabien Penso. Apache-2.0, see LICENSE and NOTICE.

Source paths below are relative to `crates/sheprd-gpui/src`. For local `src/` paths below, prefix each Rust basename with `sheprd_` (e.g. `src/sheprd_lib.rs`). The host adapters are `timeline/sheprd_view.rs`, `timeline/sheprd_interaction.rs` and `timeline/sheprd_pictures.rs`.

- `chat/list.rs` and `chat/tests/list.rs`: splice calculation and tests. Adapted imports; `EntryId` from `crates/sheprd-chat-protocol/src/model.rs` represents local row IDs only.
- `chat/glide.rs`, `chat/glide/tests.rs`: scroll following, remeasurement and tests. `motion.rs` retains toggle easing with a normal clock.
- `chat/chats/view_sync.rs`, `chat/view.rs`: adapted incremental splice, restart anchor, list processor and scroll watcher in `src/lib.rs` and `app/tedr/src/timeline/view.rs`.
- `chat/view/layout.rs`, `chat/view/layout/bubbles.rs`, `chat/prepared.rs`, `chat/view/entries.rs`, `chat/view/rich/code.rs`: `src/rows.rs` adapts bubble layout, disclosure headers, thought preview and diff tint for plain text.
- `chat/view/entries/questions.rs`: read-only presentation. No terminal attachment or automatic decisions.

## Rich text

- `chat/rich.rs`, `chat/rich/{parse,math,math_input,quote,fence,size,code}.rs`: bounded pulldown-cmark parsing, structured blocks, code expansion, TeX normalization and RaTeX rasterization. Kept the associated fence, quote, code, display math, sizing and prose tests. Removed tests specific to Sheprd URL routing and the review syntax grammar; explicit HTTP links have display styling only.
- `chat/visual.rs`, `terminal_painter/images.rs` and `crates/sheprd-client/src/text.rs`: extracted content identities, math jobs, texture preparation and the control-character filter. No remote media or filesystem access.
- `chat/view/rich.rs` and `chat/view/rich/inline.rs`: adapted paragraph runs, word/formula grouping, markers, headings and table layout to GPUI. The host's `tedr/src/rich.rs` schedules bounded background preparation for nearby rows. `src/chat/syntax.rs` supplies lightweight lexical colors on expanded lines, without the upstream review grammar dependency.
- `src/rows.rs`, `src/chat.rs` and `src/picture.rs` were further modified for tedr's diff metadata, code controls and thumbnail sizing. Design reference: `chat-in-herdr/mods/chat-in-herdr/render/{timeline,code-view,tokens}.js`; the host owns command callbacks and reading-position restoration.

## Selection and image preview

Sheprd, Copyright 2026 Fabien Penso, Apache-2.0. The same pinned commit, LICENSE and NOTICE above apply.

- `chat/selection.rs`, `chat/selection/document.rs`, `chat/view/selection.rs`, `chat/reader.rs`: retained versioned ranges, Unicode hit testing, table and code projection, atomic math, highlight splitting, virtualized drag and the 4 MiB copy ceiling. `src/chat/interaction.rs` and `tedr/src/timeline/interaction.rs` adapt the window callbacks. Continuation chunks do not add paragraph separators. Adapted `chat/selection/tests.rs` and `chat/view/selection/tests.rs` to local projected entries.
- `chat/visual.rs`, `chat/view/viewer.rs`, `chat/tests/viewer.rs`: `src/picture.rs` and `tedr/src/timeline/pictures.rs` retain bounded raster decoding, aspect fit, 2x cap, overlay, navigation and close behavior. Original PNG fixture and scale assertions adapted. Only the first validated inline frame is shown; no file, URL, save or external-open support.
