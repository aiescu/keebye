# Terminals and coding agents

Some work needs no terminal at all: a draft for the ChatGPT or Claude desktop app, and a task that runs in the background. See [Drafts and tasks](voice-tasks.md).

For ordinary dictation into an open terminal, Keebye looks up the apps below
(`keebye_core::inject_plan::TERMINAL_APPS` and `keebye_core::devtext::AGENT_CLIS`),
and **Integrations → Terminal mode** lists them under **Where it works**.

## Terminals

| Terminal | Platform | Terminal mode | Voice command detection |
|---|---|---|---|
| Terminal | macOS | Recognised | Recognised |
| iTerm2 | macOS | Recognised | Recognised, not tested |
| Warp | macOS | Recognised | Recognised, not tested |
| WezTerm | macOS | Recognised | Recognised, not tested |
| kitty | macOS | Recognised | Recognised, not tested |
| Ghostty | macOS | Recognised | Recognised, not tested |
| Alacritty | macOS | Recognised | Recognised, not tested |
| Windows Terminal, Command Prompt, Windows PowerShell, PowerShell | Windows | Plain dictation with terminal paste handling | No |

On Windows, Keebye recognises the foreground executable for paste handling. It cannot infer the active shell project, process or agent. Open the project in the Factory instead, as a terminal or as a task in the background.

## Keebye's own terminals

In a terminal that you opened in Keebye, on a Mac or on Windows, your words go straight to the program in the pane where you started speaking, without the clipboard and without pressing Return. If that pane no longer has the keyboard when the words are ready, nothing is typed and the words stay in History. On Windows, Keebye knows only what the pane was opened with: an agent you start inside a shell still counts as a shell, and a hidden password prompt cannot be noticed.

## Coding agents in a Mac terminal

| Agent | Process | Spoken file names become `@paths` | Voice commands | Keebye can start it in the Factory, on Mac and Windows |
|---|---|---|---|---|
| Claude Code | `claude` | Yes | Yes (tested with a stand-in process) | Yes, in a terminal or in the background (`claude -p`) |
| Codex | `codex` | Yes | Yes | Yes, in a terminal or in the background (`codex exec`) |
| Gemini CLI | `gemini` | Yes | Yes | No |
| opencode | `opencode` | Yes | Yes | No |
| Aider | `aider` | Yes | Yes | No |
| Amp | `amp` | Yes | Yes | No |
| Droid | `droid` | Yes | Yes | No |

## Optional voice commands

Under **Integrations → Agent tools**, choose **Voice commands** to enable this feature. On Windows it works only in a terminal you open in Keebye. It starts off. A complete ordinary dictation containing only one of these words can become a key press. A saved snippet with the same trigger takes precedence. Translated text, drafts, spoken tasks and answers to agent questions cannot press these keys.

| Said | Key | Where |
|---|---|---|
| send, submit, enter | Return | An agent, or a shell prompt |
| approve, allow | Return | An agent only |
| deny, reject | Escape | An agent only |
| stop, cancel, interrupt | Escape | An agent only |

Anything longer ("send it to Bob") is dictated as text. The password-field and
secure-input checks run first, as for dictation. If the recording had to wait
for the microphone, for example after five idle minutes, the word is typed as
text instead of pressing its key: delete it and say it again.

For voice commands, keep one terminal session open in the app and leave the
cursor in its main text area. Keebye checks the terminal app, focused control,
terminal device and foreground process again before pressing a key. It checks
the identity of the control without reading its contents. Both key events go
to the original application process.

If several tabs, windows or panes provide separate terminal devices, Keebye
can still use the most recently typed session for formatting hints. That
hint alone cannot identify the recipient of a key. A recognised command
is refused if the session is ambiguous, focus changes or the terminal
doesn't expose a text area through Accessibility. If Keebye couldn't identify
a terminal when recording began, words are ordinary dictation.

The same process can display a different prompt while you speak. Check the
highlighted choice before saying “approve”. Use the keyboard if the agent
is still changing its prompt.

## What was tested on 25 Nov 2026 (macOS, Terminal)

- A process named `claude` in a Terminal window was detected as an agent in
  the right project and branch. "Approve." pressed Return, "deny" pressed
  Escape, "Send" pressed Return, and "send it to bob" pressed nothing. The
  process received exactly `0d 1b 0d`.
- At a zsh prompt, "send" maps to Return and "approve" to nothing.
- A previous task runner test with a real Codex session ended on a question and waited
  as "Needs you", the spoken alert played, and "tell demo repo, yes, apply it"
  was routed to the same task. Codex applied the fix and verified it, and the
  task ended Done with a second alert.

These results predate the checks for a single terminal session and stable
focus. The current checks have automated tests with simulated processes,
controls and keystrokes. For native Windows tests and their limits, see
the [Windows build guide](WINDOWS.md).
