<p align="center">
  <img src="src-tauri/icons/128x128@2x.png" alt="Keebye logo" width="96">
</p>

<h1 align="center">Keebye</h1>

<p align="center">
  <strong>Voice dictation for Mac and Windows, built for the terminal and coding agents. The source code is public.</strong><br>
  Hold a key, speak and release to type at the cursor.<br>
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

![Home in Keebye: the dictation key, the speech model that runs on this computer, what else you can do, and the dictations of today](docs/readme/home.png)

## Watch the 2-minute demo

A walkthrough of setup, the dashboard, local AI polish and starting an agent by voice. It was recorded with an earlier version, so some pages look different today.

<p align="center">
  <a href="https://www.youtube.com/watch?v=M7VKhFTTMXw">
    <img alt="Watch Keebye in 4 parts: voice for coding agents, Claude Code and Codex, on YouTube" src="https://img.youtube.com/vi/M7VKhFTTMXw/maxresdefault.jpg" width="720">
  </a>
</p>

## One agent to talk to

![A chat with Kee: a question about two sign-in flows, the answer with a table, and the field for the next message](docs/readme/kee.png)

**Kee** answers in a chat, not in a terminal. Say or write what should get done: a question, a letter, a comparison, or work on the files of a folder. Kee only looks until you allow it to change files. It works through the Claude Code or Codex you already have, with your own account. The [guide to Kee](docs/kee.md) has the details.

## Several agents in one window

![The Factory with four terminals: one agent needs an answer, one is finished, one works and one waits for its limit](docs/readme/factory.png)

The **Factory** opens on Kee and holds up to nine terminals side by side: Claude Code, Codex or a plain shell, each in its own project. The list at the left says who needs you, who is ready and who still works. Speak to the terminal you clicked, or send one prompt to several.

- **Long runs.** At a usage limit Keebye can wait for the reset and let the agent go on. **Work until** ends a run after a number of hours or prompts, and runs your own check, such as `npm test`, after each round.
- **Notices.** A small card at the bottom of the screen says when an agent needs you or is ready.
- **After a restart.** Keebye still knows which agents were open. Each one waits until you press **Continue**.

The [guide to terminals](docs/terminals.md) covers all of this. Kee and the terminals need Pro.

## Send a draft or start a task

A second shortcut takes your words somewhere else, while the ordinary key still types at your cursor.

- **Drafts.** Choose ChatGPT or Claude under **Drafts**. Keebye pastes what you said into the message box of the desktop app. Review it and press Send yourself. A draft that could not be pasted stays in Keebye for another try.
- **Tasks in the background.** Speak or type what should get done. Check the project, the agent and the access, then press **Start task**. An optional second pass reviews the work in the same session.

![Checking a task before it starts: its text, project, agent, access and an optional review](docs/readme/agent.png)

With the right-side keys, hold **Right Option** then **Right Command** on Mac, or **Right Shift** then **Right Ctrl** on Windows. The [shortcut guide](docs/voice-tasks.md) covers hands-free use, CLI permissions and recovery. The screenshots use sample data.

| Terminal mode on Mac | Supported editors and agents |
| --- | --- |
| ![Spoken words become a command to review before pressing Enter](docs/readme/terminal-mode-small.gif) | ![The terminals and coding agents that terminal mode knows](docs/readme/works-with.png) |

## What it does

- **Dictate where you work.** Hold to talk or tap to start and stop. Try an editor, chat box or terminal.
- **Work offline.** The default NVIDIA Parakeet model runs on your computer. Download the model and sign in before going offline.
- **Review a command.** Say “cargo test dash dash workspace” to draft `cargo test --workspace`. You decide when to press Enter. Terminal mode can also resolve spoken filenames in a local project. On Windows it works in terminals you open in Keebye.
- **Give a coding agent instructions.** Dictate directly into its terminal, start an approved task with Claude Code or Codex, or [answer an agent’s questions by voice](docs/ask-by-voice.md).
- **Translate into English.** Choose the language you speak in Canary. Switch between a translation and a transcript from the menu bar or Windows tray.
- **Your vocabulary.** In Home or History, choose **Correct** on a recent dictation. Preview every match, copy the corrected text once or save the spelling to Dictionary. The original entry stays intact.
- **A choice of local models.** In **Settings → Speech**, choose between three Parakeet builds on Free, or two Canary builds as well on Pro. The two versions from December 2026 install separately. You can switch back at any time. [Compare recognition on English, Romanian and technical speech](docs/dictation-quality.md).
- **Keep an encrypted local history.** Review up to 30 days of dictation text. You can turn off saving in Settings.

See the [terminal and agent compatibility notes](docs/compatibility.md) for platform differences.

## Keebye and other dictation apps

If you’re switching tools, start with the terms you dictate most often. Try the same prompts in both apps and compare the project names, punctuation and flags.

| If you use | What to try in Keebye |
| --- | --- |
| [Wispr Flow’s dictionary and corrections](https://docs.wisprflow.ai/articles/4052411709-Teach-Flow-your-words-with-the-dictionary) | Select **Correct** in a recent dictation. Save an unusual spelling after checking its preview. |
| [Superwhisper’s vocabulary and replacements](https://superwhisper.com/docs/get-started/interface-vocabulary) or [OpenWhispr’s dictionary and snippets](https://docs.openwhispr.com/guides/custom-dictionary) | Add the words you say and the exact replacement you want in **Dictionary**. Use a snippet for a longer passage. |
| [Handy’s local Parakeet models](https://github.com/cjpais/Handy) | Compare **Parakeet Standard** and **Parakeet · Dec 2026** on your own recordings, then try dictating a task with its project and permissions visible. |

[Recognition tests](docs/dictation-quality.md) compare specific speech models on shared audio. A desktop app may apply further corrections or formatting.

## Install

Download from [keebye.com](https://keebye.com/#download) or [Releases](https://github.com/aiescu/keebye-releases/releases/latest):

- **Mac:** Apple Silicon, macOS 13.4 or later (`.dmg`).
- **Windows** runs on 64-bit Windows 10 and 11 (`.exe` or `.msi`). See [Windows setup](docs/WINDOWS.md) for input methods, permission checks and terminal limitations.

Check your system before you install. Keebye does not open on a Mac with an Intel processor, on macOS 13.3 or older, or on 32-bit Windows.

Open Keebye, sign in and choose your languages. Allow the microphone and grant Accessibility on Mac. The speech model downloads meanwhile. Try your key and a first dictation in setup, then dictate into an app of your own. This README describes the source branch. Check the installed version for available features.

## Free and Pro

| | Free | Pro |
|---|---|---|
| Dictation in any app, on-device (Parakeet) | Yes | Yes |
| Custom dictionary, snippets, encrypted history | Yes | Yes |
| Paste reviewed drafts in ChatGPT or Claude | Yes | Yes |
| Canary engine: 25 European languages, translation to English | | Yes |
| Local AI polish | | Yes |
| Terminal mode and voice commands (on Windows, in terminals you open in Keebye) | | Yes |
| Answer questions from coding agents by voice | | Yes |
| Start coding agents by voice (beta) | | Yes |
| Kee, the agent you talk to in a chat (beta) | | Yes |
| Up to nine terminals side by side, with autonomous mode (beta) | | Yes |

Sign in to use Free. The desktop app checks your Keebye plan for Pro features. [See plans and pricing](https://keebye.com/#pricing).

## Performance

On public read speech, the three local models produced the following word error rates. Lower is better.

| Model | English · 1,089 recordings | Romanian · 387 recordings |
| --- | ---: | ---: |
| Parakeet Standard | 2.54% | 20.88% |
| Parakeet · Dec 2026 | 2.33% | 13.40% |
| Canary Multilingual with the spoken language selected | 2.69% | 9.23% |

The [full results](docs/dictation-quality.md) include technical dictation, quiet speech and the effect of text cleanup. Read speech and spontaneous prompts differ. Check the words you care about before choosing a model.

## FAQ

<details>
<summary><b>Does my audio leave my computer?</b></summary>

The default Parakeet engine processes audio locally. While the microphone is active, local dictation can include up to half a second of audio held in memory before the shortcut. Sign-in, plan checks, updates and model downloads use the network. Keebye looks for an update when it starts and then once a day, or again after an hour if it could not. It installs one only when you choose to. The app you dictate into receives the resulting text. Developer builds with Cloud explicitly enabled send dictation audio for transcription. See [History and privacy](https://keebye.com/docs/history-and-privacy).
</details>

<details>
<summary><b>Does it work offline?</b></summary>

Yes, with a downloaded local model and a valid sign-in session. The session renews itself while you are online and lasts about a week without a connection. Pro features also need your plan checked online at least every seven days, or sooner when the plan ends. **Account** shows the date that comes first.
</details>

<details>
<summary><b>Is it a Wispr Flow or Superwhisper alternative?</b></summary>

Yes. Keebye combines local dictation and personal spellings with terminal formatting and a separate shortcut for drafts and coding tasks.
</details>

<details>
<summary><b>How is it different from the voice mode in Claude Code?</b></summary>

The same Keebye shortcut works across editors, chats and terminals. You can dictate into an SSH session. Terminal mode can also turn spoken flags and paths into syntax, on Windows only in terminals you open in Keebye.
</details>

<details>
<summary><b>Which languages does it understand?</b></summary>

Parakeet detects the language from speech, including English and Romanian. Canary lets you specify one of 25 source languages and can translate speech into English. On a Mac you can also use Apple's own speech engine, if macOS has an on-device model for your system language. See [Languages and engines](https://keebye.com/docs/languages-and-engines).
</details>

<details>
<summary><b>Does it need a GPU or a fast machine?</b></summary>

The default model runs on the CPU and needs about 671 MB of disk. See [model downloads and storage](src-tauri/README-models.md). Speed varies with the computer and the length of the recording.
</details>

<details>
<summary><b>Why do I need to sign in?</b></summary>

The account holds your plan. The session is stored in the macOS Keychain or Windows Credential Manager together with your plan, its price and its next date. No dictation text or audio is sent with it. **Account** shows what you have and until when, what you dictated in the last 30 days and what is saved on this computer. **Manage plan** opens your billing page on the website.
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
