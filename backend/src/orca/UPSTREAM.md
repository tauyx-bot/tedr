# Orca backend extracts

Source: [stablyai/orca](https://github.com/stablyai/orca/tree/bab3c9a4af65e9963174912a6e5bc40e41728bee), MIT, Copyright (c) 2026 Lovecast Inc. See LICENSE. The generated ACP schema carries its own Apache-2.0 notice. Use `npm ci --ignore-scripts` in `backend` to install the locked Zod dependency.

[SOURCES.md](SOURCES.md) maps every original file. `module` means the upstream runtime functions were retained, not a byte-identical copy. Imports use .ts paths, TypeScript parameter properties are expanded for Node strip-only mode, and host-only type declarations are narrowed to the fields used here. `session-options/option-types.ts` is local type glue. No dependency on the reference checkout.

- Cursor dialect, model catalog, question validation, select parsing and tool normalization are called from the existing JSON-RPC adapter. A proposed plan is presented to the user; its acceptance reply is never sent automatically. CLI resume remains a separate store. No shared process pool or relay.
- Pi's RPC model projection, option observations and settings writes run over tedr's existing line transport. The live catalog projection is narrowed to the model list. Pi's command and transport host are not imported.
- Catalog TTL, backoff, pick updates and snapshot rules are applied to tedr SQLite preferences. Host-specific probe error classifiers are not used. The catalog service, desktop subscription debounce and idle ownership are tedr integration code, not Orca's runtime.
- Codex imports model pagination without service tiers and the identity-specific resume retry branches. A bounded delay replaces Orca's private close registry. No unarchive, writer takeover, account switching or replacement threads.
- Tests: `backend/test/orca-models.test.ts` adapts the notice cases from `src/main/acp/acp-dialects/cursor-dialect.test.ts`. Additional adapter tests use tedr's mock transport and Node test runner, not Orca's Electron/Vitest harness.
