# Third-party notices

Sheprd assets/icons/providers (Codex, Pi and Claude), upstream notice:

# Provider icons

Monochrome provider logos from [CodexBar](https://github.com/steipete/CodexBar)
(`Sources/CodexBar/Resources/ProviderIcon-*.svg`), used under its MIT license
below. The logos themselves remain trademarks of their owners and identify
each service only.

```text
MIT License

Copyright (c) 2026 Peter Steinberger

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

Existing Rust dependencies used for protocol types and codecs: [agent-client-protocol 5.10.0](https://docs.rs/agent-client-protocol/5.10.0/), [agent-client-protocol-schema 1.26.1](https://docs.rs/agent-client-protocol-schema/1.26.1/) and [pi-rpc 0.5.0](https://docs.rs/pi-rpc/0.5.0/), Apache-2.0. No vendored SDK source. See [usage boundaries](core/UPSTREAM.md).

Core uses [similar 2.7.0](https://docs.rs/similar/2.7.0/) (Apache-2.0) for unified diffs, without vendored source.

Orca turn folding, quote formatting, Codex history, Pi RPC, ACP replay and adapted tests, Copyright (c) 2026 Lovecast Inc. [MIT license](core/vendor/orca/LICENSE), [adaptation notes](core/UPSTREAM.md).

Herdr Core `b7a5ad18`, Apache-2.0. Framing and process management: [license](core/vendor/herdr/LICENSE), [sources and modifications](core/UPSTREAM.md).

Cursor provider logo: reproduced from `chat-in-herdr/mods/chat-in-herdr/icons/providers/cursor.svg` to identify Cursor. The mark belongs to its respective owner.

Zeron search position restoration, compact tool summaries, question wizard, attachment labels, right-pane tabs, recent-tab fallback, drag ordering and tests, adapted from zeronsh/zeron b0e62255 (crates/ui/src/shell.rs and shell/tabs.rs).

MIT License

Copyright (c) 2026 Wing

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

The GPUI chat rows, code frame, patch parser, composer layout and tests derive from Sheprd `c0c291e3`, Copyright 2026 Fabien Penso. [Source notes](app/vendor/chat-list/UPSTREAM.md), [Apache-2.0 license](app/vendor/chat-list/LICENSE), [notice](app/vendor/chat-list/NOTICE).

The modified multiline input component in `app/vendor/multiline-input` is derived from [Sheprd](https://github.com/sheprd-labs/sheprd/tree/c0c291e3), Copyright 2026 Fabien Penso, Apache-2.0. See the bundled [license](app/vendor/multiline-input/LICENSE), [notice](app/vendor/multiline-input/NOTICE) and [source notes](app/vendor/multiline-input/UPSTREAM.md).
