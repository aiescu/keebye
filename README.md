<p align="center">
  <img src="src-tauri/icons/128x128@2x.png" alt="Keebye logo" width="96">
</p>

<h1 align="center">Keebye</h1>

<p align="center">
  <strong>Voice dictation for Mac and Windows, built for the terminal and coding agents. The source code is public.</strong><br>
  Hold a key, speak, release: the text is typed into whatever app has focus.<br>
  NVIDIA Parakeet transcribes your speech on your computer.
</p>

<p align="center">
  <a href="https://github.com/aiescu/keebye-releases/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/aiescu/keebye-releases?label=download"></a>
  <a href="https://github.com/aiescu/keebye-releases/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/aiescu/keebye-releases/total"></a>
  <a href="https://github.com/aiescu/keebye"><img alt="GitHub stars" src="https://img.shields.io/github/stars/aiescu/keebye"></a>
  <img alt="macOS and Windows" src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows-informational">
</p>

<p align="center">
  <a href="https://keebye.com/#download"><strong>Download</strong></a> ·
  <a href="https://keebye.com/docs/getting-started">Docs</a> ·
  <a href="https://keebye.com">Website</a> ·
  <a href="https://github.com/aiescu/keebye/issues">Issues</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

<p align="center">
  <b>Dictate into</b><br>
  <img alt="Claude Code" src="https://img.shields.io/badge/Claude%20Code-D97757?logo=claude&logoColor=white">
  <img alt="Codex" src="https://img.shields.io/badge/Codex-111111">
  <img alt="Gemini CLI" src="https://img.shields.io/badge/Gemini%20CLI-8E75B2?logo=googlegemini&logoColor=white">
  <img alt="opencode, Aider, Amp, Droid" src="https://img.shields.io/badge/%2B%20opencode%2C%20Aider%2C%20Amp%2C%20Droid-555555">
  <br>
  <img alt="Terminal" src="https://img.shields.io/badge/Terminal-2D2D2D">
  <img alt="iTerm2" src="https://img.shields.io/badge/iTerm2-000000?logo=iterm2&logoColor=white">
  <img alt="Warp" src="https://img.shields.io/badge/Warp-01A4FF?logo=warp&logoColor=white">
  <img alt="Ghostty" src="https://img.shields.io/badge/Ghostty-3551F3">
  <img alt="kitty, WezTerm, Alacritty" src="https://img.shields.io/badge/%2B%20kitty%2C%20WezTerm%2C%20Alacritty-555555">
  <img alt="SSH and tmux" src="https://img.shields.io/badge/SSH%20%2B%20tmux-4EAA25">
  <img alt="Any app with a text field" src="https://img.shields.io/badge/%2B%20any%20app%20with%20a%20text%20field-555555">
</p>

![Keebye presentation: terminal mode turns spoken commands into real syntax, then setup in a minute with languages, hotkey and on-device models](docs/readme/presentation.gif)

## Watch the 2-minute demo

A walkthrough of setup, the dashboard, local AI cleanup and starting an agent by voice.

<p align="center">
  <a href="https://www.youtube.com/watch?v=M7VKhFTTMXw">
    <img alt="Watch Keebye in 4 parts: voice for coding agents, Claude Code and Codex, on YouTube" src="https://img.youtube.com/vi/M7VKhFTTMXw/maxresdefault.jpg" width="720">
  </a>
</p>

## Features

| Terminal mode: spoken commands become real syntax | Start Claude Code or Codex on a task you speak (beta) |
|:---:|:---:|
| ![Keebye terminal mode: say "git push dash dash force with lease" and it types git push --force-with-lease](docs/readme/terminal-mode-small.gif) | ![Keebye AI Factory: type or speak a task, check the draft, then start it on Claude Code or Codex](docs/readme/ai-factory.gif) |
| **Works in the terminals and agents you already use** | **Text appears as soon as you release the key** |
| ![Keebye integrations: terminal mode switched on for Terminal, iTerm2, Warp, WezTerm, kitty, Ghostty, Alacritty, Claude Code and Codex](docs/readme/works-with.gif) | ![Keebye speed: a one-minute dictation is typed 0.6 seconds after releasing the key on an M2 Mac](docs/readme/speed.gif) |

## What it does

- **Push-to-talk dictation in any app.** Hold a key (or tap to start and tap to stop), speak, and the text lands where your cursor is: an editor, a chat box, Slack, a terminal.
- **Speech-to-text on your computer.** The default engine is NVIDIA Parakeet, about 25 times faster than real time on an M2 MacBook Air. Works offline once the model is downloaded. No telemetry.
- **Terminal mode.** Say "git push dash dash force with lease" and get `git push --force-with-lease`. Say a file name and get its real path. Works over SSH and inside tmux, and never presses Enter for you.
- **Voice for coding agents.** Dictate prompts into Claude Code, Codex, Gemini CLI and others; a file name you say, such as "session dot r s", becomes an `@path` when a file with that name exists in the project. Agents can also ask you a question and take a spoken answer through an MCP tool.
- **Start an agent by voice (beta).** Speak a task and Keebye hands it to Claude Code or Codex running on your own machine and subscription.
- **Your vocabulary.** In Home or History, choose **Correct** on a recent dictation. Preview every match, copy the corrected text once or save the spelling to Dictionary. The original entry stays intact.
- **A choice of local models.** Keep Standard or try the December 2026 Parakeet export in **Settings → Speech**. Each has its own files. [Compare recognition on English, Romanian and technical speech](docs/dictation-quality.md).
- **Private history.** Dictations are kept as text in an encrypted local database and deleted after 30 days. Password fields are refused on a Mac.

Every supported terminal and agent, with what has been tested: [docs/compatibility.md](docs/compatibility.md).

## Keebye and other dictation apps

| | Keebye | Wispr Flow | Superwhisper | Handy | OpenWhispr |
|---|---|---|---|---|---|
| Source code is public | Yes | No | No | Yes | Yes |
| Where speech is processed | Your computer | Their cloud | Your computer or cloud | Your computer | Your computer or cloud |
| Turns spoken commands into shell syntax | Yes | No | No | No | No |
| Starts your own Claude Code or Codex by voice | Yes (beta) | No | No | No | No |
| Platforms | macOS, Windows | macOS, Windows, mobile | macOS, Windows, mobile | macOS, Windows, Linux | macOS, Windows, Linux |

Based on each product's public website and repository in late November 2026. Products change; check their pages for current details. Longer comparisons: [keebye.com/compare](https://keebye.com/compare).

## Install

Download from [keebye.com](https://keebye.com/#download) or [Releases](https://github.com/aiescu/keebye-releases/releases/latest):

- **Mac:** Apple Silicon, macOS 11 or later (`.dmg`).
- **Windows:** Windows 10 or 11, 64-bit (`.exe` or `.msi`). The Windows build is early: automatic updates, the password-field check and reading the terminal are not there yet.

Open Keebye, sign in, grant the microphone and accessibility permissions, pick your key and dictate. The [getting started guide](https://keebye.com/docs/getting-started) walks through it.

## Free and Pro

| | Free | Pro |
|---|---|---|
| Dictation in any app, on-device (Parakeet) | Yes | Yes |
| Custom dictionary, snippets, encrypted history | Yes | Yes |
| Paste reviewed drafts in ChatGPT or Claude | Yes | Yes |
| Canary engine: 25 European languages, translation to English | | Yes |
| Local AI cleanup | | Yes |
| Terminal mode | | Yes |
| Voice commands and questions from coding agents | | Yes |
| Start coding agents by voice (beta) | | Yes |

Sign in to use Free. The desktop app checks your Keebye plan for Pro features. [See plans and pricing](https://keebye.com/#pricing).

## Performance

Measured on a MacBook Air (M2, 16 GB) with the default engine, on 25 short test clips:

| | Result |
|---|---|
| Time to transcribe a 3.4-second clip | 0.14 s |
| Same, limited to the efficiency cores | 0.7 to 1.6 s |
| English word errors | about 3 to 4 in 100 words |

The [short-clip benchmark](docs/stt-accuracy.md) uses synthetic voices. For results from 1,531 human recordings, see [Dictation quality](docs/dictation-quality.md). Results vary by recording, language and vocabulary.

## FAQ

<details>
<summary><b>Does my audio leave my computer?</b></summary>

The default Parakeet engine processes audio locally. While the microphone is active, local dictation can include up to half a second of audio held in memory before the shortcut. Sign-in, plan checks, updates and model downloads use the network. The app you dictate into receives the resulting text. Developer builds with Cloud explicitly enabled send dictation audio for transcription. See [History and privacy](https://keebye.com/docs/history-and-privacy).
</details>

<details>
<summary><b>Does it work offline?</b></summary>

Yes, with a downloaded local model and a valid sign-in session.
</details>

<details>
<summary><b>Is it a Wispr Flow or Superwhisper alternative?</b></summary>

For dictating into apps, yes. The difference is the focus: Keebye's source code is public, it keeps speech on your computer, and is built around the terminal and coding agents rather than email and chat.
</details>

<details>
<summary><b>How is it different from the voice mode in Claude Code?</b></summary>

Keebye works in every app and every agent, not one session, and it works when the agent runs on another machine over SSH. Terminal mode also shapes what you say into commands and paths.
</details>

<details>
<summary><b>Which languages does it understand?</b></summary>

Parakeet detects the language from speech, including English and Romanian. Canary lets you specify one of 25 source languages and can translate speech into English. On a Mac you can also use Apple's own speech engine in your system language. See [Languages and engines](https://keebye.com/docs/languages-and-engines).
</details>

<details>
<summary><b>Does it need a GPU or a fast machine?</b></summary>

No. The default model runs on the CPU and needs about 671 MB of disk ([what is downloaded and from where](src-tauri/README-models.md)). It has been measured on an M2 MacBook Air; older and slower machines have not been measured yet.
</details>

<details>
<summary><b>Why do I need to sign in?</b></summary>

The account holds your plan. The session is stored in the macOS Keychain or Windows Credential Manager, and no dictation text or audio is sent with it.
</details>

## Build from source

Requires Rust (stable), Node 20 or later, CMake, and the Xcode command-line tools on a Mac.

```bash
npm install
KEEBYE_DEV_AUTH_BYPASS=1 KEEBYE_DEV_PROFILE=dev npx tauri dev
```

`KEEBYE_DEV_AUTH_BYPASS=1` skips sign-in, and `KEEBYE_DEV_PROFILE=dev` keeps the development build's settings and history apart from an installed Keebye. Both work in debug builds only.

Keebye is a [Tauri 2](https://tauri.app) app: Rust for audio, speech and text insertion, TypeScript for the windows. [CONTRIBUTING.md](CONTRIBUTING.md) covers the architecture, tests and local sign-in; [docs/WINDOWS.md](docs/WINDOWS.md) covers the Windows build.

## Contributing and support

- **Questions, ideas and bugs:** [open an issue](https://github.com/aiescu/keebye/issues). For a bug, include your OS version, the app you dictated into and what was typed.
- **Code:** read [CONTRIBUTING.md](CONTRIBUTING.md) first.
- **Security problems:** report them privately as described in [SECURITY.md](SECURITY.md).

If Keebye saves you typing, a star helps other people find it.

## License

No license has been chosen yet. Until one is published in this repository, the code is here to read and build for yourself, and all rights are reserved. Third-party components are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
