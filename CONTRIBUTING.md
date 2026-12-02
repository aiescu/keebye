# Contributing to Keebye

Bug reports, fixes and new terminal or agent integrations are welcome. For
anything larger than a fix, open an issue first so the
approach can be agreed before you write code.

## Set up

Prerequisites: Rust (stable), Node 20 or later, CMake, and the Xcode
command-line tools on a Mac. Windows prerequisites are in
[docs/WINDOWS.md](docs/WINDOWS.md).

```bash
npm install
npx tauri dev                           # dev app (deep links do NOT work in dev on macOS)
npx tauri build --debug --bundles app --config src-tauri/tauri.dev.conf.json   # debug "Keebye Dev.app" (deep links work)
```

The debug bundle is built with `src-tauri/tauri.dev.conf.json`: it has its own
name and bundle identifier, checks no update feed and needs no signing key.

## Tests

```bash
cargo test --workspace --manifest-path src-tauri/Cargo.toml   # Rust
cargo test -p keebye-core                                     # decision logic only (fast)
npm test                                                      # frontend (Vitest)
npm run build                                                 # typecheck and bundle the frontend
```

Run all of them before opening a pull request.

## Sign-in during development

Debug builds honor:

- `KEEBYE_FRONTEND_URL`: login and pricing site (default `https://keebye.com`)
- `KEEBYE_BACKEND_URL`: auth backend (default `https://app.geekbye.com`)
- `KEEBYE_DEV_AUTH_BYPASS=1`: skip sign-in entirely (debug builds only)
- `KEEBYE_DEV_PRO=1`: treat the signed-in account as Pro on this machine
  (debug builds only; nothing is sent to the server or saved)
- `KEEBYE_DEV_PROFILE=<name>`: keep settings, history and the stored session
  under `com.keebye.app.<name>`, apart from an installed Keebye (debug builds
  only)

Without `KEEBYE_DEV_PROFILE` a debug build reads and writes the same settings,
history and Keychain items as the installed app, so set it unless you mean to
share them. Downloaded models are shared either way. A debug bundle also
registers the `keebye://` link, so quit the installed app while you test
sign-in.

## Architecture

- `crates/keebye-core`: every decision the app makes (hotkey and session
  state machines, voice activity detection, dictionary, cleanup, the plan for
  inserting text). No platform dependencies. Put new decisions here, with unit
  tests.
- `src-tauri/`: the shell that connects the core to the system: the dictation
  pipeline (`app_state`, `hotkey_tap`, `stt`, `injector`), sign-in
  (`auth.rs`), windows and the tray. Read the module doc of
  `src-tauri/src/app_state.rs` before changing runtime behavior.
- `src/` and `*.html`: the windows, in TypeScript without a framework (pill
  overlay, settings, onboarding, history, login). The sign-in token never
  enters a webview; authenticated requests are made in Rust.

Native subsystems have runnable probes in `src-tauri/examples/`
(`hotkey_probe`, `focus_probe`, `inject_probe`). Use them when a bug is in a
system API and not in logic.

## Adding a terminal or a coding agent

The lists detection uses are `keebye_core::inject_plan::TERMINAL_APPS` and
`keebye_core::devtext::AGENT_CLIS`. Add the entry, add a test, and update
[docs/compatibility.md](docs/compatibility.md) with what you tested.

## Pull requests

- One change per pull request, with tests for behavior changes.
- Say what you tested and on which OS version.
- Do not include model files or other large binaries.
