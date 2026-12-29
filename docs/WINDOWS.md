# Windows desktop client

Keebye builds for 64-bit Windows on x86-64. The desktop app uses Tauri and WebView2, WASAPI for microphone input, and ONNX Runtime for local speech recognition. Local AI polish uses llama.cpp on the CPU and needs a processor with AVX2, FMA, F16C and BMI2. Other PCs keep standard cleanup. The Mac and Windows apps share the speech pipeline, dashboard and onboarding.

## Build the app

Install Rust through rustup, Visual Studio Build Tools with **Desktop development with C++** and a Windows SDK, CMake, Node.js LTS, Strawberry Perl and NASM. Make sure `npm`, `cmake`, `perl` and `nasm` are on PATH. The native dependencies include llama.cpp, TLS and SQLCipher with vendored OpenSSL. The encrypted history key uses Windows Credential Manager.

From the repository root in PowerShell, run one of these commands.

```powershell
# Debug build with embedded web assets and a separate app identifier
.\scripts\build-windows.ps1 -Dev

# Local release build
.\scripts\build-windows.ps1
```

The script selects the 1.97.1 MSVC toolchain for the build. This matters because the pinned version of `ort-sys` looks for the output directory using that version of Cargo's layout. It installs the locked frontend dependencies, builds the binary, discovers any runtime libraries alongside it and passes those resources to the bundler. It adds the Visual C++ runtime from the Visual Studio redistributable folder, because Windows does not include it, and stops if Visual Studio does not have those files. Use the script to avoid leaving dependencies out of the installers.

The workspace keeps the app’s debug checks enabled and compiles the
`llama-cpp-sys-2` build script with its release runtime selection. This
avoids linking the Visual Studio debug CRT into the development installer.
The package check inspects the actual executable and opens it from a clean
extraction directory.

The output includes an NSIS executable and an MSI. Look in the Cargo target directory under `debug\bundle` or `release\bundle`. The script prints the paths with their SHA-256 hashes and respects `CARGO_TARGET_DIR`. These local installers are unsigned and do not produce signed updater artifacts. While the update feed lists no Windows build, **Check for updates** in Settings says that updates are installed by hand and offers the download page. Windows may show a SmartScreen warning. Use a disposable machine for installation tests.

On Windows the installer has to close a running Keebye. Settings refuses to install an update while a coding task is running or waiting for an answer, or while a chat is not finished, because it would end halfway.

For frontend development with hot reload, use a separate development profile. Quit any other running copy before testing global shortcuts or sign-in callbacks.

```powershell
$env:RUSTUP_TOOLCHAIN = "1.97.1-x86_64-pc-windows-msvc"
rustup toolchain install $env:RUSTUP_TOOLCHAIN --profile minimal --no-self-update
$env:KEEBYE_DEV_PROFILE = "windows-local"
npm ci
npm run tauri dev
```

## Dictation, drafts and tasks

On first launch, sign in, choose your languages and allow microphone access in Windows. The local speech model downloads meanwhile. Use a blank editor to check ordinary dictation first. Hold the selected key, speak and release. Tap mode and a custom key combination are available in Settings.

If Windows blocks access, choose **Open settings** and check **Microphone access** and **Let desktop apps access your microphone**. A policy set by your organization can prevent changes. When Windows has no decision to report, Keebye checks the device when you first record. Windows has no separate macOS Accessibility grant. See [Microsoft’s microphone permissions guide](https://support.microsoft.com/en-us/windows/privacy/turn-on-app-permissions-for-your-microphone-in-windows).

| Saved preset | Windows key |
| --- | --- |
| `RightCmd` | Right Windows |
| `LeftCmd` | Left Windows |
| `Fn` | Right Ctrl, the key of a new installation |
| `RightOption` | Right Alt |
| `LeftOption` | Left Alt |

While dictation is on, the preset key belongs to Keebye. A press that comes while it is still transcribing, loading or updating does nothing. It does not start a recording later, and it does not reach Windows, where a lone tap would open the Start menu or a menu bar. When dictation is off or you are signed out, Windows gets the whole press.

Keebye does not notice mouse clicks on Windows. If Alt is your dictation key, a quick Alt+click in Tap mode starts a recording that stays on. Tap again to end it and insert what it heard, or press Escape to discard it. The same happens in Hold mode if the press is shorter than 0.4 seconds.

The optional [second shortcut](voice-tasks.md) drafts in ChatGPT or Claude, or gives a task to the Factory. With its preset, **Right Ctrl** alone still types at the cursor. For a draft or a task, hold **Right Shift** first and then press **Right Ctrl**. The hook checks the physical side of each key. It ignores AltGr combinations and the keys that Keebye sends itself. Check the keys in your keyboard layout before relying on them.

A Right Windows or Right Ctrl key that PowerToys, AutoHotkey or the on-screen keyboard sends works like a real one, so you can remap another key if your keyboard has neither. Alt and Left Windows have to be real keys, because other programs send those for their own shortcuts. The Ctrl of such a shortcut can look like Right Ctrl. Keebye knows it by its missing scan code and ignores it. If your remapping tool leaves out the scan code as well, remap to Right Windows instead.

When a PC is very busy, Windows can stop passing keys to Keebye, and it does not say so. Keebye notices this while you use the keyboard and sets the shortcut up again. If the shortcut does nothing, keep trying it for up to a minute. That also ends a recording, unless Windows stopped while you held the shortcut down. Then the recording goes on to the five-minute limit, and Keebye inserts what it heard.

The shortcut does nothing in front of an app that runs as administrator, because Windows keeps your keys from Keebye there and would not let it paste either. To dictate into that app, start it without administrator rights.

- **Desktop drafts** target an open Microsoft Store version of ChatGPT or Claude. Select the conversation and focus its message box. Keebye checks the package, window and focused editor. It leaves an unsent draft in Keebye if it cannot establish a safe target. Sending is up to you.
- **Coding tasks** use a local Git project and a supported CLI. Choose the project, check its full path and permission level, then start the task. This path is independent of terminal process detection. They need [Git for Windows](https://git-scm.com/), because Keebye does not use the Git inside GitHub Desktop or Visual Studio. Git refuses a project that belongs to another Windows account, or one on a drive that does not record owners. Keebye does not use the exceptions in your Git settings (`safe.directory`). Copy such a project into your own user folder instead.
- **Terminals** get ordinary dictation and terminal paste handling. In a terminal you open in Keebye, **Terminal mode** turns words into terminal syntax and **Voice commands** can press Enter or answer an agent. Both are under **Integrations** and need Pro. In other terminals Keebye cannot read the active shell project or agent, so neither setting applies there. **Spell project names right** appears only in the Mac app.
- **Ask by voice** uses the separate [MCP tool](ask-by-voice.md). Run `keebye.exe mcp` with piped input and output. Access to the discovery file relies on your Windows user profile permissions.

## Text insertion

The default path sends the Ctrl+V shortcut using its Windows virtual key, even when your keyboard layout does not include a Latin V. Windows checks native password controls, queries UI Automation for password fields and refuses insertion if no field has the cursor or if focus changes during the check. Your words are not saved in History then, because the cursor can be in a password field. A draft or an answer to an agent does not go to the cursor, so Keebye only refuses it while a password field has the focus. Ordinary dictation can continue using native checks if UI Automation is unavailable. Some custom editors expose incomplete information. Keep private input out of dictation.

Windows adds the keys that you hold to the ones Keebye sends. With Alt down, Ctrl+V is another shortcut and pastes nothing. Keebye therefore waits until Shift, Ctrl, Alt and the Windows keys are up before it pastes or types. If one of them stays down for a second, your words are left on the clipboard for you to paste, and Keebye says so. If the first lines have already arrived, only the rest is left there. A desktop draft stays in Keebye instead.

Desktop drafts require a writable editor and a restorable clipboard. The Windows clipboard checks the available formats and sequence before replacement. A new copy, even of identical words, cancels restoration. Keebye also checks for new copies before each write and after checking focus, including between chunks of a long terminal paste. Desktop drafts decline rich, ambiguous or oversized clipboard contents.

Ordinary dictation saves what you had copied, including pictures, files and formatted text, and puts it back after the paste. A live link to an Office document is not saved. Some copies cannot be saved at all, such as mail attachments, anything above 64 MB, or a copy that its app takes too long to deliver. Keebye then types a single line instead of pasting it and leaves the clipboard alone. It still pastes text with line breaks or tabs, and tells you that your copied item was replaced. Select typed input if the clipboard must not be touched unless typing fails. A line break is then typed as Enter, which sends the message in many chat apps.

Dictated text and the item that Keebye puts back are marked so that Windows leaves them out of its clipboard history (Windows key+V) and clipboard sync.

## Verification

The [native Windows workflow](../.github/workflows/windows-client.yml) exercises the following on a disposable GitHub-hosted Windows machine. A maintainer starts it by hand and gives it the whole number of one commit. It can only read the repository, and it neither signs nor publishes anything. At the end it notes the commit and the hashes of the installers it built.

- Build the web UI, run its tests, and compile and test Rust code for x86-64 MSVC.
- Run a local helper process that holds the standard error pipe open after the parent exits. Check that the job responds to its deadline and cancellation, and verify that the optional preview stores credentials separately.
- Open hidden native controls to check editor and password properties, paste text and verify clipboard ownership. The clipboard test is opt-in and reserved for the disposable runner.
- Drive a simulated Right Shift and Right Ctrl press through the keyboard hook and transcribe a recorded Romanian sentence with Parakeet. Check that the hidden editor receives one draft. Simulate a change of focus or clipboard contents to confirm neither case inserts text. Press Right Ctrl alone or add Shift late and verify that the English fixture stays in ordinary dictation.
- Download and verify both Parakeet exports and both Canary exports, including a cached second fetch. Compare the CPU's default and precision-preserving int8 arithmetic on the same English recording. Replay speech twice in fresh processes, switch a Romanian phrase to English translation and back, and check the results on the CPU.
- Run Romanian dictation, English dictation, Romanian-to-English translation and Romanian dictation again on each loaded Canary model. Check the optimized path for the first export and the native 16-slice cache for December. Compare each turn with the corresponding reference decoder.
- Build unsigned debug and optimized installers. Inspect the NSIS archive and extract the MSI without registering the client. A separate speech test executable runs beside the extracted DLLs, with Cargo output removed from PATH. Both installers must contain every Visual C++ runtime file that the app or a DLL beside it imports. The extracted app itself must list the voice tool over a redirected standard input and output connection and reach the sign-in window without importing a debug runtime.

A native test runner cannot establish how a microphone, overlay or a signed-in third-party editor will behave on a particular PC. On a test desktop, check permissions, physical hotkeys and AltGr, focus during the overlay, the installer and uninstaller, and a draft in each intended chat app. Check that the selected chat receives text once and that the message stays unsent. [Release checks](release-checks.md) has the table to fill in before a release.
