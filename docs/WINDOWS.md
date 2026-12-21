# Windows build guide

Keebye is macOS-first. This document covers the **Windows platform layer**: a
cfg-gated port that mirrors the macOS native module interfaces so the app can be
built, run, and iterated on a Windows VM. The macOS build is unchanged.

> Status: **scaffold + core platform layer**. The hotkey hook, paste, focus,
> overlay, tray, STT, and LLM polish are implemented; secure-input detection and
> multi-format clipboard restore are stubbed (see below). The layer was written
> and typechecked on macOS against the real `windows`/`enigo`/`arboard` crates
> for `x86_64-pc-windows-msvc`; the **first native build happens on the VM**.

## Prerequisites (Windows VM)

- **Rust** with the MSVC toolchain below. The pinned ONNX runtime locates its DLL using Cargo’s 1.97.1 build directory layout.
- **Visual Studio Build Tools** with the "Desktop development with C++" workload
  (MSVC compiler + Windows 10/11 SDK). Required to build the native C/C++
  dependencies: `ring` (TLS, via reqwest/updater), `onnxruntime` (STT, via
  `transcribe-rs`/`ort`), and `llama.cpp` (LLM polish, via `llama-cpp-2`).
  CMake is also needed for `llama.cpp` — install it or add it via the VS
  installer.
- **Perl + NASM** — required to build the vendored **OpenSSL** that backs
  SQLCipher (the encrypted history DB, via `rusqlite`'s
  `bundled-sqlcipher-vendored-openssl` feature). Install **Strawberry Perl**
  (`perl` on `PATH`) and **NASM** (`nasm` on `PATH`). The macOS build needs
  neither (Perl ships with the OS; OpenSSL builds without NASM there). The DB
  key is stored in the **Windows Credential Manager** automatically (the
  `keyring` crate's `windows-native` backend) — no extra setup.
- **Node.js** (LTS) for the frontend (`npm`).
- No BlackHole / virtual audio driver is needed: `cpal` captures the default
  input device via WASAPI directly.

## Build & run

In PowerShell, select the tested toolchain for this session. The build script also selects this version.

```powershell
$env:RUSTUP_TOOLCHAIN = "1.97.1-x86_64-pc-windows-msvc"
rustup toolchain install $env:RUSTUP_TOOLCHAIN --profile minimal --no-self-update
npm ci
npm run tauri dev     # dev: Vite dev server + Tauri, hot reload
# or
npm run tauri build   # release installers (NSIS .exe + MSI)
```

For a one-shot release build with prerequisite checks, run the local build
script (from the repo root, in PowerShell) — the Windows counterpart to the
macOS local build, deliberately run on your machine rather than in CI:

```powershell
.\scripts\build-windows.ps1
```

It verifies cargo / npm / cmake / perl / nasm are present (with install hints),
ensures the `x86_64-pc-windows-msvc` target, runs `npm install` + `npm run tauri
build`, and prints the installer paths under
`src-tauri\target\release\bundle\`.

The bundle `targets` is `"all"`, so on Windows `tauri build` emits both an NSIS
installer and an MSI. The updater endpoint is shared with macOS (GitHub
releases); **Windows code-signing is not configured** — the first VM test build
is unsigned (SmartScreen will warn; that's expected for an unsigned build).

## What is implemented on Windows

| Area | Implementation | File |
| --- | --- | --- |
| Global hotkey | `WH_KEYBOARD_LL` low-level keyboard hook on a dedicated message-loop thread, feeding the same `HotkeyMachine`. Swallows the hotkey's own events. ~100 ms `SetTimer` drives the max-utterance tick. | `src/hotkey_tap/windows.rs` |
| Paste keystroke | Synthetic **Ctrl+V** via `enigo` (SendInput). | `src/paste_key/windows.rs` |
| Clipboard snapshot/restore | `arboard` plain-text snapshot → tagged write → guarded restore (ownership proven by text comparison). | `src/pasteboard/windows.rs` |
| Foreground app | `GetForegroundWindow` → `GetWindowThreadProcessId` → `QueryFullProcessImageNameW`, returning the exe name (e.g. `Code.exe`, `WindowsTerminal.exe`) as the bundle-id equivalent. | `src/focus/windows.rs` |
| Terminal chunking | `WindowsTerminal.exe`, `cmd.exe`, `powershell.exe`, `pwsh.exe` added to the terminal set (chunked paste). | `crates/keebye-core/src/inject_plan.rs` |
| Pill overlay | Non-activating (`focusable(false)` → `WS_EX_NOACTIVATE`), always-on-top, transparent, skip-taskbar, click-through `WebviewWindow`. | `src/overlay/windows.rs` |
| Tray, settings, onboarding | Cross-platform Tauri (unchanged). | `src/tray.rs`, `src/windows.rs` |
| Audio / STT / LLM polish / downloader | Cross-platform crates (`cpal` WASAPI, `transcribe-rs`/ONNX, `llama-cpp-2` CPU, `reqwest`). | `src/audio.rs`, `src/stt/`, `src/polish/`, `src/model_fetch.rs` |
| Permissions | No macOS Accessibility/mic gate; reported granted so the app runs. Mic access is granted by the OS at capture time. | `src/app_state.rs` |

### Hotkey mapping (Fn → Right-Ctrl)

Windows has no Fn/Globe key and no Command key, so the persisted hotkey strings
map to Windows virtual keys as:

| Setting (`settings.hotkey`) | Windows key |
| --- | --- |
| `Fn` | **Right-Ctrl** (`VK_RCONTROL`) |
| `LeftCmd` | **Left-Win** (`VK_LWIN`) |
| `RightCmd` | **Right-Win** (`VK_RWIN`) |
| `LeftOption` | **Left-Alt** (`VK_LMENU`) |
| `RightOption` | **Right-Alt** (`VK_RMENU`) |

The accepted strings live in one place, `settings::ACCEPTED_HOTKEYS`; adding a
key means adding a `key_to_vk` arm here too, or the Windows build stops
compiling (the match is exhaustive by design).

The default install hotkey is `RightCmd` → Right-Win. If Right-Win feels wrong on
Windows, change the mapping in `src/hotkey_tap/windows.rs::key_to_vk` (Right-Ctrl
is the safest push-to-talk key).

## What is stubbed / needs owner attention

- **Secure-input detection** (`src/focus/windows.rs`): `secure_input_active`,
  `secure_field_focused`, and `secure_input_culprit` return `false`/`None`.
  Windows has no direct analogue of macOS `IsSecureEventInputEnabled` /
  `AXSecureTextField`, so dictation into a Windows password field currently just
  pastes. A UI-Automation probe of the focused control (e.g. an `ES_PASSWORD`
  edit) could refine this.
- **Ask by voice** (`src/ask.rs`, `src/mcp_stdio.rs`): the loopback listener
  and the `keebye.exe mcp` stdio bridge are plain cross-platform code and
  compile unchanged; nothing is stubbed, and nothing has been run on Windows.
  To check on the VM: release builds use the `windows` subsystem, so
  `keebye.exe mcp` has no console of its own and must be started by an agent
  with stdin/stdout piped (as MCP clients do); the discovery file
  (`%APPDATA%\com.keebye.app\integrations\ask.json`) gets no 0600 mode and
  relies on the profile folder's ACL; secure input is never reported here (see
  above), so a question is not refused for it; and enlarging the pill window
  while a question shows, with clicks reaching its dismiss button, is untested.
- **Clipboard multi-format restore** (`src/pasteboard/windows.rs`): only plain
  **text** is snapshotted and restored. If the user's prior clipboard held an
  image or files, restore falls back to clearing our text. `arboard` has image
  APIs to extend this.
- **Overlay click-through / transparency** (`src/overlay/windows.rs`): the
  `focusable(false)` + `set_ignore_cursor_events(true)` combination is the
  standard non-activating pattern but is unverified on a real display — check
  focus-stealing and click pass-through on the VM.
- **Right-Win as push-to-talk**: swallowed by the hook (returns `1`) so it should
  not open the Start menu, but confirm in practice; remap if needed.
- **Terminal mode** (`src/terminal/windows.rs`): stubbed — `foreground` returns
  `None`, so dictation into Windows Terminal, cmd or PowerShell is plain
  dictation. The macOS arm reads the tty's foreground process group, which has
  no Windows equivalent; a Windows arm would walk the console's process list
  (`GetConsoleProcessList` after `AttachConsole`, or the ConPTY child tree) and
  read the working directory from the shell process.
- **Tap mode** (`src/hotkey_tap/windows.rs`): the `dictation_mode = "tap"`
  trigger is wired like macOS: the hook asks for the trigger before each hotkey
  event and reports every other physical, non-modifier key-down so a shortcut
  on the hotkey is not taken for a tap. Injected keys (`LLKHF_INJECTED`) and
  Shift/Ctrl/Alt/Win do not count. This change could not be compiled from
  macOS (the cross-check stops in `ring`'s C build without the MSVC SDK);
  build and try it on the VM, in particular a shortcut such as Right-Win+E
  during a tap recording. The hook also passes on the machine's notes
  (`on_note`: the hotkey used as a modifier, the press that may end a tap
  recording), added from macOS and likewise not compiled here. There is no
  mouse hook: a click with the hotkey held is not reported, so under the tap
  trigger a quick Alt-click starts a recording that the next tap or Escape
  ends; held past 600 ms (`hotkey::TAP_MAX_HOLD`) its release cancels it.
- **Name hints** (`src/terminal/windows.rs`): no names. The project folder and
  branch come from the terminal read, which is stubbed, so
  `recognition_hints` does nothing on Windows yet.
- **Send to Factory** (`src/dispatch.rs`): stubbed — the gesture is recognised
  (Alt stands in for Option, read with `GetAsyncKeyState` in
  `src/hotkey_tap/windows.rs`), but the send reports "Factory works on macOS and
  Linux" and Settings shows Factory as not found. The Windows tap change was not
  compiled from macOS; build it on the VM.
- **Voice tasks** (`src/factory_tasks.rs`): stubbed with Send to Factory. The
  client and the `tasks_*` commands compile, but `dispatch::tasks_offer`
  reports "Factory works on macOS and Linux", so `tasks_status` says not
  available, every other command rejects with that sentence, and no socket is
  opened. The terminal-folder project hint is absent too (`terminal::focused_cwd`
  is `None`). Not compiled from macOS; build it on the VM.
- **Factory transcriber** (`src/transcriber.rs`): the loopback listener and its
  discovery file work as on macOS, but every authorised `POST /transcribe`
  answers 503 ("can't transcribe for Factory on this computer yet").
- **Windows code-signing**: not configured (unsigned first build).
- **LLM backend**: builds CPU-only llama.cpp (no CUDA/Vulkan). Add the matching
  `llama-cpp-2` feature in `Cargo.toml` (the `cfg(not(target_os = "macos"))`
  block) to enable GPU acceleration later.

Every stub is marked with a `// TODO(windows): ...` comment in the source.

## Known first-build gotchas

- **`ring` / TLS build fails without the Windows SDK.** `ring` (pulled by
  reqwest/updater) compiles C; it needs the MSVC toolchain + Windows SDK headers.
  Install the VS "Desktop development with C++" workload. (This is exactly where
  a cross-compile *from macOS* stops — it is not a code problem.)
- **`llama.cpp` first build is slow** and needs CMake. Expect a multi-minute
  compile on the first `cargo build`.
- **`onnxruntime`** is fetched/built by `transcribe-rs`/`ort` for Windows; ensure
  network access on the first build.
- **`windows` crate version**: pinned to `0.61` to match the version already in
  `Cargo.lock` (avoids a duplicate metapackage). If you bump it, re-verify the
  `Win32_*` feature names in `src-tauri/Cargo.toml`.
- **Module name `windows`**: the crate has a local module `windows` (settings /
  onboarding windows) and, on the Windows target, the extern `windows` crate.
  The local module is referenced as `crate::windows` in `lib.rs` to disambiguate;
  the platform arms use the extern crate as bare `windows::...`.

## Verification done from macOS

- macOS build/clippy/test/fmt: **green** (the hard gate; macOS behavior
  unchanged, native modules only cfg-gated).
- `cargo check --target x86_64-pc-windows-msvc -p keebye`: stops at the `ring`
  native C build (no Windows SDK on macOS) — expected.
- The Windows platform arms (`hotkey_tap/windows.rs`, `focus/windows.rs`,
  `paste_key/windows.rs`, `pasteboard/windows.rs`) were typechecked **and**
  clippy-linted in isolation against the real `windows` 0.61.3, `enigo` 0.3.0,
  and `arboard` 3.6.1 for the MSVC target — clean.
