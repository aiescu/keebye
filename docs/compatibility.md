# Where Keebye works: terminals and coding agents

Keebye's terminal mode, voice commands and AI Factory recognise the apps
below. The lists are the ones detection uses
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
| Windows Terminal | Windows | Recognised | Not yet: reading the terminal is macOS-only |

## Coding agents (detected by the process running in the terminal)

| Agent | Process | Spoken file names become `@paths` | Voice commands | AI Factory runs it |
|---|---|---|---|---|
| Claude Code | `claude` | Yes | Yes (tested with a stand-in process) | Yes (headless `claude -p`) |
| Codex | `codex` | Yes | Yes | Yes (headless `codex exec`; tested with real runs) |
| Gemini CLI | `gemini` | Yes | Yes | No |
| opencode | `opencode` | Yes | Yes | No |
| Aider | `aider` | Yes | Yes | No |
| Amp | `amp` | Yes | Yes | No |
| Droid | `droid` | Yes | Yes | No |

## Voice commands (off by default: Integrations → Agent tools → "Voice commands in coding agents")

A transcript that is only one of these words becomes a key press:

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
- AI Factory with a real Codex run: the task ended on a question and waited
  as "Needs you", the spoken alert played, and "tell demo repo, yes, apply it"
  was routed to the same task. Codex applied the fix and verified it, and the
  task ended Done with a second alert.

Not yet tested: the other terminals, real Claude Code and Codex approval
prompts (Return is assumed to accept the highlighted "Yes", and Escape to
decline), and everything on Windows.
