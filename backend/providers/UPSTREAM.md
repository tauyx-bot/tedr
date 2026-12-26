# P0 session binding

Algorithm reference: [Alma](https://github.com/yetone/alma/tree/719f797a49d783a2dee2172f484c4da8049fb401/electron/herdr),
MIT, Copyright (c) 2025-2026 yetone. No source files, runtime or fixtures imported.

- `core-machine.ts` (`transcriptPath`), `core-machine.test.ts`: per-machine lookup and file naming.
- `codex-session.ts`, `pi-session.ts`, `transcript.ts`: open rollout evidence, Pi folder layout and first-row identity.
- tedr plan1 P0: require `--no-daemon` for new Codex open-file evidence.

`binding.ts` and `binding-probe.ts` are independent implementations. Use trusted launch/report IDs,
never cwd, recency, title, or terminal output. Reject duplicate filenames rather than choosing by mtime.
The injected open-file observer must already establish exclusive terminal/process ownership. No PID discovery
or agent launch here. Use `Binding.apply` with `Records` to ignore stale completions automatically;
`Binding.select` returns `Evidence | null` for standalone lookups. Revalidate on terminal replacement,
machine reconnect and record rotation before consuming rows.
The remote probe requires Python 3 on Linux/macOS and only returns identity and path via `machine.exec`.

## Codex and Pi transcript extraction

Local names: `alma_transcript.ts`, `alma_transcript-codex.ts`, `alma_transcript-pi.ts` and `../test/alma_transcript.test.ts`. The mapping below uses the original basenames without the `alma_` prefix.

Source: [yetone/alma](https://github.com/yetone/alma/tree/719f797a49d783a2dee2172f484c4da8049fb401/electron/herdr),
commit `719f797a49d783a2dee2172f484c4da8049fb401`, MIT, Copyright (c) 2025-2026 yetone.
The full license and copyright notice accompany these extracts in [TRANSCRIPT-LICENSE.txt](TRANSCRIPT-LICENSE.txt).
All source paths below are relative to `electron/herdr/` at that commit.

- `transcript-codex.ts`: `transcript.ts` citation, context and guardian filters, reduced CodexItem and codexTool;
  `codex-cell.ts` command literal reader through parseCodexCell, excluding output storage/processing. Never evaluates code.
- `transcript-pi.ts`: `transcript.ts` piTool, piAskQuestions and parsePiAskHtml with their local helpers and constants.
- `transcript.ts`: adapted selected Codex/Pi record switch branches, userItems skill handling, codexOutput,
  piResultInput and piResultText. Maps to plain entries rather than retaining tool state across requests.
  Uses stable message IDs or absolute JSONL byte offsets, not timestamps, text hashes or a last-N search.
  Context checks also run per text block. Raster data URLs are checked inline instead of accessing a blob store.
- `../test/transcript.test.ts`: selected behaviors from `codex.test.ts`, `codex-cell.test.ts`, `pi.test.ts`
  and `transcript.test.ts` adapted to node:test with synthetic rows, plus overlap and image validation tests.

Use `parseRows(agent, batch.rows, records.positions)` before reading the next batch. Scope IDs to the
bound recording, merge pages by entry ID, and clear the previous generation on `batch.reset`.
Results may precede their calls on a history page; associate by `callId`. Questions and approvals are
display records only. No upstream runtime, filesystem access, Electron, database or agent control dependencies.
