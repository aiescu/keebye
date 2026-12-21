# Terminals and coding agents

For a desktop draft in ChatGPT or Claude, or a reviewed task in a local project, see [Factory](voice-tasks.md). Neither requires an open terminal.

For ordinary dictation into an open terminal, Keebye looks up the apps below
(`keebye_core::inject_plan::TERMINAL_APPS` and `keebye_core::devtext::AGENT_CLIS`),
and the dashboard's "Works with" panel shows them through `supported_targets()`.

## Terminals

| Terminal | Platform | Terminal mode | Voice commands |
|---|---|---|---|
| Terminal | macOS | Recognised; tested 25 Nov 2026 | Tested 25 Nov 2026 |
| iTerm2 | macOS | Recognised | Recognised, not tested |
| Warp | macOS | Recognised | Recognised, not tested |
| WezTerm | macOS | Recognised | Recognised, not tested |
| kitty | macOS | Recognised | Recognised, not tested |
| Ghostty | macOS | Recognised | Recognised, not tested |
| Alacritty | macOS | Recognised | Recognised, not tested |
| Windows Terminal, Command Prompt, Windows PowerShell, PowerShell | Windows | Plain dictation with terminal paste handling | No |

On Windows, Keebye recognises the foreground executable for paste handling. It cannot infer the active shell project, process or agent. Choose a project in Factory to start a coding task.

## Coding agents in a Mac terminal

| Agent | Process | Spoken file names become `@paths` | Voice commands | Can start from Factory on Mac or Windows |
|---|---|---|---|---|
| Claude Code | `claude` | Yes | Yes (tested with a stand-in process) | Yes (headless `claude -p`) |
| Codex | `codex` | Yes | Yes | Yes (headless `codex exec`) |
| Gemini CLI | `gemini` | Yes | Yes | No |
| opencode | `opencode` | Yes | Yes | No |
| Aider | `aider` | Yes | Yes | No |
| Amp | `amp` | Yes | Yes | No |
| Droid | `droid` | Yes | Yes | No |

## Optional voice commands

Under **Integrations → Agent tools**, choose **Voice commands in coding agents** to enable this feature on a Mac. It starts off. A complete ordinary dictation containing only one of these words can become a key press. A saved snippet with the same trigger takes precedence. Translated text, Factory drafts and answers to agent questions cannot press these keys.

| Said | Key | Where |
|---|---|---|
| send, submit, enter | Return | An agent, or a shell prompt |
| approve, allow | Return | An agent only |
| deny, reject | Escape | An agent only |
| stop, cancel, interrupt | Escape | An agent only |

Anything longer ("send it to Bob") is dictated as text. The password-field and
secure-input checks run first, as for dictation.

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

These results apply to the terminals and prompts described above. An agent's highlighted option determines what Return will do. Check the selection before speaking. For current native Windows tests and their limits, see the [Windows build guide](WINDOWS.md).
