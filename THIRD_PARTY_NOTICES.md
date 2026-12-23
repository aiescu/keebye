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

## xterm.js

The Terminals window draws its terminals with
[xterm.js](https://github.com/xtermjs/xterm.js) and its add-ons for fitting a
terminal to its pane and for finding links.

- License: MIT
- Copyright (c) 2017-2019, The xterm.js authors (https://github.com/xtermjs/xterm.js)
- Copyright (c) 2014-2016, SourceLair Private Company (https://www.sourcelair.com)
- Copyright (c) 2012-2013, Christopher Jeffrey (https://github.com/chjj/)

```text
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

## ONNX Runtime

The speech models run on
[ONNX Runtime](https://github.com/microsoft/onnxruntime) 1.24.2, which is part
of the app.

- License: [MIT](https://github.com/microsoft/onnxruntime/blob/v1.24.2/LICENSE),
  the terms printed for xterm.js above
- Copyright (c) Microsoft Corporation
- On Windows it uses DirectML. If the build provides `DirectML.dll`, the
  installers place it beside `keebye.exe`. Microsoft publishes that file as a
  [redistributable package](https://www.nuget.org/packages/Microsoft.AI.DirectML/).

## Speech and language models

The app does not contain these models. It downloads the ones you choose from
Hugging Face and does not change them.

- **Parakeet:** [Parakeet TDT 0.6B v3](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3)
  by NVIDIA, [converted to ONNX](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx)
  by istupakov. Both under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/legalcode.en).
- **Canary:** [Canary 1B v2](https://huggingface.co/nvidia/canary-1b-v2)
  by NVIDIA, [converted to ONNX](https://huggingface.co/istupakov/canary-1b-v2-onnx)
  by istupakov. Both under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/legalcode.en).
- **Local AI polish:** [Qwen3 1.7B](https://huggingface.co/Qwen/Qwen3-1.7B),
  Copyright 2024 Alibaba Cloud, under the
  [Apache License 2.0](https://huggingface.co/Qwen/Qwen3-1.7B/blob/main/LICENSE),
  [reduced in size](https://huggingface.co/bartowski/Qwen_Qwen3-1.7B-GGUF) by bartowski.

## Microsoft Visual C++ runtime

- Used in: the Windows installers, which place `msvcp140.dll`,
  `msvcp140_1.dll`, `vcruntime140.dll` and `vcruntime140_1.dll` beside
  `keebye.exe`.
- The files come unmodified from the redistributable folder of Visual Studio on
  the build machine. Copyright Microsoft Corporation. Microsoft lists them as
  [distributable code](https://learn.microsoft.com/en-us/visualstudio/releases/2022/redistribution).

## Desktop app and control icons

Keebye packages icons locally under `public/icons`. Product icons identify
their respective apps and belong to their owners. Their presence does not
imply sponsorship or endorsement.

- Controls use [Material Icons](https://github.com/google/material-design-icons/tree/10ecc14790612ca8fd164e3f4ffe9c16fc50d5b7/png)
  from Google, rounded and outlined PNGs. The [Apache 2.0 license](public/icons/LICENSE-material.txt) is included.
  The symbols add, close-in-full, loop, more and send-several were drawn for Keebye.
- The [ChatGPT](https://openai.com/brand/) icon belongs to OpenAI. The Claude
  icon belongs to Anthropic. ChatGPT, Claude, Chrome, iTerm2, Messages, Notion,
  Safari, Slack, Terminal, Mail, Notes, TextEdit and Visual Studio Code use the
  128 px representations from their respective Mac app bundles.
- [Cursor](https://cursor.com/brand) uses the [PNG app icon](https://cursor.com/marketing-static/apple-touch-icon-light.png)
  from Cursor's website.
- [Lobe Icons](https://github.com/lobehub/lobe-icons) supplies the Claude Code
  and Codex artwork under the [MIT license](public/icons/LICENSE-lobe.txt).
- The [Windows Terminal icon](https://github.com/microsoft/terminal/blob/main/res/terminal/images/Square44x44Logo.targetsize-64.png)
  is unmodified. Copyright Microsoft Corporation, licensed under
  [CC BY-ND 4.0](public/icons/LICENSE-terminal.txt).
- [Google sign-in](https://www.gstatic.com/images/branding/product/2x/googleg_48dp.png),
  [PowerShell](https://github.com/PowerShell/PowerShell/tree/master/assets),
  [Warp](https://www.warp.dev/favicon-128x128.png), [WezTerm](https://wezterm.org/favicon.png),
  [kitty](https://github.com/kovidgoyal/kitty/tree/master/logo), [Ghostty](https://ghostty.org/favicon-32.png),
  [Alacritty](https://github.com/alacritty/alacritty/tree/master/extra/logo/compat),
  [Gemini CLI](https://geminicli.com/icon.png), [OpenCode](https://opencode.ai/favicon-96x96-v3.png),
  [Aider](https://aider.chat/assets/icons/apple-touch-icon.png), [Amp](https://ampcode.com/app-icon.png?v=4)
  and [Droid](https://factory.ai/apple-touch-icon.png) use PNGs from their respective projects.
