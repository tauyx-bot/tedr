# Chat list and plain-text rows

[Sheprd](https://github.com/sheprd-labs/sheprd/tree/c0c291e3be4d9d6949743f0d832c0537f51be43d/crates/sheprd-gpui/src/chat), commit `c0c291e3be4d9d6949743f0d832c0537f51be43d`.
Copyright 2026 Fabien Penso. Apache-2.0, see LICENSE and NOTICE.

Source paths below are relative to `crates/sheprd-gpui/src`. For local `src/` paths below, prefix each Rust basename with `sheprd_` (e.g. `src/sheprd_lib.rs`). The host adapters are `timeline/sheprd_view.rs`, `timeline/sheprd_interaction.rs` and `timeline/sheprd_pictures.rs`.

- `EntryId` from `crates/sheprd-chat-protocol/src/model.rs` represents local row IDs only. Numeric-order splices are not used.
- chat/glide.rs and chat/glide/tests.rs → src/glide.rs and src/glide/tests.rs. Public exports, scroll notification access and std::time::Instant replace private host bindings. src/motion.rs extracts Toggle and progress from motion.rs.
- chat/view/layout/timeline.rs → src/timeline.rs. Retains the gutter and column; the host maps roles, status, icons and actions. Composer remains tedr's.
- chat/view/scrollbar.rs and browser/tab_scroll.rs → src/scrollbar.rs. Track, measurement and thumb geometry use the upstream code. Host-specific drag routing, colors and grip style replace the Sheprd window/config dependencies.
- timeline/viewport.rs retains row diff and stable identity lookup adapted from [Zeron](https://github.com/zeronsh/zeron/blob/b0e62255daa56530ddb00ba8f9994c13b5d65c10/crates/ui/src/transcript.rs), MIT, Copyright (c) 2026 Wing. No Zeron scroll controller remains.
- `chat/view/jump.rs` → `timeline/sheprd_view.rs`: centered jump button, visibility and rise follow Glide. Uses tedr's icon, tooltip and live subscription callback.
- `chat/prepared.rs`, `chat/view/entries.rs`, `chat/view/rich/code.rs`: `src/rows.rs` adapts disclosure headers, thought preview and diff tint for plain text.
- `chat/view/entries/questions.rs`: read-only presentation. No terminal attachment or automatic decisions.
- `chat/view/entries/previews.rs`, `chat/tests/tool_previews.rs`: host adaptation in `timeline/sheprd_view.rs`, one copy action per plain tool payload, independent path and patch actions. Uses existing GPUI buttons and the original stored message rather than copying each visible chunk.

## Rich text

- `chat/rich.rs`, `chat/rich/{parse,math,math_input,quote,fence,size,code}.rs`: bounded pulldown-cmark parsing, structured blocks, code expansion, TeX normalization and RaTeX rasterization. Kept the associated fence, quote, code, display math, sizing and prose tests. Removed tests specific to Sheprd URL routing and the review syntax grammar; explicit HTTP links have display styling only.
- `chat/visual.rs`, `terminal_painter/images.rs` and `crates/sheprd-client/src/text.rs`: extracted content identities, math jobs, texture preparation and the control-character filter. No remote media or filesystem access.
- `chat/view/rich.rs` and `chat/view/rich/inline.rs`: adapted paragraph runs, word/formula grouping, markers, headings and table layout to GPUI. The host schedules preparation for nearby rows. `src/chat/highlight.rs` bridges gpui-component SyntaxHighlighter spans to the selection renderer.
- `chat/code_block.rs` and `chat/code_block/tests.rs`: `sheprd_code_block.rs` retains the frame, header, numbered body, horizontal scrolling and line number test. Replaced font, palette and controls with host inputs; no stripes.
- `chat/rich/diff.rs` and `chat/rich/diff/tests.rs`: `sheprd_diff.rs` and `sheprd_diff_tests.rs` retain the unified, fragment and apply_patch classifier and tests. Module paths and visibility adapted.
- `chat/view/layout.rs` and `chat/view/layout/bubbles.rs`: desktop `controls/sheprd_composer.rs` adapts ComposerParts and the bubble layout. The original SheprdWindow is not required.
- `src/rows.rs`, `src/chat.rs` and `src/picture.rs` were further modified for tedr's diff metadata, code controls and thumbnail sizing. Design reference: `chat-in-herdr/mods/chat-in-herdr/render/{timeline,code-view,tokens}.js`; the host owns command callbacks and reading-position restoration.

## Selection and image preview

Sheprd, Copyright 2026 Fabien Penso, Apache-2.0. The same pinned commit, LICENSE and NOTICE above apply.

- tedr search: `sheprd_geometry.rs` reports the first highlighted line from committed GPUI text layouts via `Reading::match_line`. Offscreen code lines and table cells can supply this position without becoming mouse targets. Search targets the same GPUI list as Glide.
- `src/sheprd_picture.rs`: list textures are thumbnails (312 × 200 maximum); only the open preview requests the full validated raster. Cached thumbnails share the transcript budget.

- `chat/selection.rs`, `chat/selection/document.rs`, `chat/view/selection.rs`, `chat/reader.rs`: retained versioned ranges, Unicode hit testing, table and code projection, atomic math, highlight splitting, virtualized drag and the 4 MiB copy ceiling. `src/chat/interaction.rs` and `tedr/src/timeline/interaction.rs` adapt the window callbacks. Continuation chunks do not add paragraph separators. Adapted `chat/selection/tests.rs` and `chat/view/selection/tests.rs` to local projected entries.
- `chat/visual.rs`, `chat/view/viewer.rs`, `chat/tests/viewer.rs`: `src/picture.rs` and `tedr/src/timeline/pictures.rs` retain bounded raster decoding, aspect fit, 2x cap, overlay, navigation and close behavior. Original PNG fixture and scale assertions adapted. Only the first validated inline frame is shown; no file, URL, save or external-open support.
