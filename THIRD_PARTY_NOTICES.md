# Third-party notices

Keebye includes material adapted from the following projects.

## OpenWhispr

- Source: https://github.com/OpenWhispr/openwhispr
- License: MIT
- Used in: `crates/keebye-core/src/polish_prompt.rs` (local AI cleanup)
  - The cleanup system prompt, adapted from `src/locales/en/prompts.json`
    (`cleanupPrompt`).
  - The `<transcript>` wrapping of the user turn, from
    `src/config/prompts/index.ts` (`wrapCleanupTranscript`).
  - The thinking-tag stripping, ported from `src/helpers/stripThinking.js`.
  - The duplicated-transcript check, ported from `src/utils/cleanupOutput.ts`.
  - Lifecycle and sampling choices (one resident model, prompt-prefix reuse,
    warm-up, temperature 0, thinking disabled, truncated output rejected),
    following `src/helpers/llamaServer.js`, `src/services/localReasoningBridge.js`
    and `src/helpers/audioManager.js`.

```
MIT License

Copyright (c) 2024 OpenWhispr Team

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
