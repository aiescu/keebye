# Ask by voice: let a local agent ask you a question

A coding agent configured for MCP (for example, Claude Code or Codex) can call one tool,
`ask_user_by_voice`, with a question. Keebye shows the question above the
pill; you hold your dictation key, speak, release, and what you said goes back
to the agent as the tool's result. It is not typed into the app in front.

Off by default. Nothing listens and no agent can ask until the
`agents_can_ask` setting is on.

## How it fits together

```
agent ── stdio (MCP) ──> keebye mcp ── 127.0.0.1 + token ──> Keebye.app ──> pill, microphone
```

- The agent launches the Keebye binary with the argument `mcp`. That process
  is a small MCP server on stdin/stdout. It has no window and no microphone,
  and it is not a second copy of the app.
- The running app listens on `127.0.0.1` at a random port while the setting is
  on, and writes the port and a random token to
  `~/Library/Application Support/com.keebye.app/integrations/ask.json` (0600).
  The bridge reads that file on every call.
- One question at a time. A second call while one is waiting is refused at once.

## The tool

`ask_user_by_voice`

| Argument | Type | |
| --- | --- | --- |
| `question` | string, 1 to 500 characters | Shown as plain text on one line. |
| `timeout_seconds` | integer, 10 to 600, default 120 | How long to wait for the answer. |

The result is the dictated text. Otherwise it is a tool error (`isError: true`)
with one sentence:

| Sentence | When |
| --- | --- |
| The user dismissed the question. | You pressed × on the question. |
| The question timed out before the user answered. | Nobody answered in `timeout_seconds`. |
| Keebye is busy with another question. | Another question is waiting. |
| Asking by voice is turned off in Keebye. | `agents_can_ask` is off. |
| Keebye is not running. | The setting is on but the app is not there. |
| Keebye cannot take a spoken answer while a password field or secure input is active. | Secure input is on, so the hotkey cannot be heard. |
| The user did not answer the last question. Keebye will not show another for N more seconds; carry on without asking. | The last question was dismissed or timed out less than 30 seconds ago. |
| Keebye has shown the user 6 questions in ten minutes and will not show another for N more seconds; carry on without asking. | Six questions were shown in the last ten minutes. |
| The user dismissed two questions in a row, so Keebye has stopped taking questions until the user allows them again. Do not ask again. | You dismissed two in a row (see below). |

A question that is refused for one of the last three reasons is never shown.

## What you see and do

- The question appears in a card above the pill, with a × to dismiss it.
- The **next plain dictation** is the answer. It gets the same dictionary,
  snippets and polish as any dictation. It is not pasted, and it is saved to
  history only if history is on.
- A question must have been showing for a second and a half before a press of
  the dictation key answers it. A press that was already on its way when the
  question appeared is an ordinary dictation and is typed where you were
  typing.
- Once you are speaking an answer, the question waits for it: it does not time
  out while you talk, however close to the limit you started. If you dismiss
  the question while speaking, or the agent is stopped, the answer has nowhere
  to go. It is not typed into the app in front. The pill says "That question
  is no longer waiting", and with history on the words are saved there.
- A [Factory shortcut](voice-tasks.md) still prepares a desktop draft or a
  coding task and leaves the question unanswered. The built-in task runner
  uses its own review and reply controls. You can use those without MCP.
- Cancelling a recording (Esc) discards that recording only. The question
  stays until it is answered, dismissed or timed out.
- If the agent is stopped while its question is waiting, the question goes away.
- An agent cannot keep asking. After a question you dismissed or let time out,
  none is shown for 30 seconds, and at most six are shown in ten minutes.
- Dismiss two questions in a row (within ten minutes, with no answered
  question between them) and Keebye stops taking questions until you allow
  them again: switch "Agents can ask you" off and on in Integrations → Agent tools, or restart
  Keebye. The pill says so when it happens. Your setting is not changed.
- While a question is showing, the pill's window is taller and the question
  card takes clicks so the × works. Clicks on the card do not reach the app
  underneath until the question ends; clicks anywhere else still do.

## Set-up

1. Turn on `agents_can_ask`. Until the control ships in Settings, quit Keebye,
   set `"agents_can_ask": true` in
   `~/Library/Application Support/com.keebye.app/settings.json`, and start
   Keebye again.
2. Find the binary. For an installed app it is inside the bundle:

   ```bash
   ls /Applications/Keebye.app/Contents/MacOS/
   ```

   The examples below use `/Applications/Keebye.app/Contents/MacOS/keebye`. A
   local dev bundle is `Keebye Dev.app`; a plain `cargo build` leaves it at
   `target/debug/keebye`.
3. Register it with your agent.

### Claude Code

```bash
claude mcp add --transport stdio --scope user keebye -- /Applications/Keebye.app/Contents/MacOS/keebye mcp
```

Everything after `--` is the command Claude Code runs. `--scope user` makes the
tool available in every project; leave it out to add it to the current project
only. Check it with `claude mcp list`, or `/mcp` inside a session.

The same thing as a project file (`.mcp.json` at the project root):

```json
{
  "mcpServers": {
    "keebye": {
      "command": "/Applications/Keebye.app/Contents/MacOS/keebye",
      "args": ["mcp"]
    }
  }
}
```

Claude Code's own limit on a tool call is far longer than the ten minutes a
question can wait, so no timeout setting is needed.

### Codex

```bash
codex mcp add keebye -- /Applications/Keebye.app/Contents/MacOS/keebye mcp
```

Codex stops a tool call after 60 seconds unless told otherwise, which is
shorter than the default two-minute wait for an answer. Raise it in
`~/.codex/config.toml`:

```toml
[mcp_servers.keebye]
command = "/Applications/Keebye.app/Contents/MacOS/keebye"
args = ["mcp"]
tool_timeout_sec = 620
```

Check it with `codex mcp list`, or `/mcp` inside the terminal UI.

### Other agents

Anything that can start a stdio MCP server works: the command is the Keebye
binary, the only argument is `mcp`. Give tool calls at least as long as the
`timeout_seconds` you intend to use.

### What was checked, and what was not

Checked against the vendors' documentation on 2026-11-23: the
`claude mcp add [options] <name> -- <command> [args...]` form, `--transport`,
`--scope`, `.mcp.json`, `claude mcp list`; the `codex mcp add <name> --
<command>` form, the `[mcp_servers.<name>]` table with `command` / `args`,
`tool_timeout_sec` (seconds, default 60), `codex mcp list`.

Not verified: neither command was run against a real Claude Code or Codex
install, the binary's name inside a released bundle (hence the `ls`), and
whether those clients open with the `initialize` handshake or with the
stateless revision. The bridge serves both.

## Protocol

The bridge is written against MCP revision **2026-07-28**. That revision has
no handshake: every request names its version in
`_meta["io.modelcontextprotocol/protocolVersion"]`. Clients built for earlier
revisions open with `initialize`, so both are served:

| The client sends | The bridge |
| --- | --- |
| A request with `2026-07-28` in `_meta` | Answers statelessly, `resultType: "complete"`. |
| A request with an unknown version in `_meta` | `-32022` Unsupported protocol version, with the supported list. |
| `server/discover` | The supported list: `2026-07-28`, `2025-11-25`, `2025-06-18`, `2025-03-26`, `2024-11-05`. |
| `initialize` with `2025-11-25`, `2025-06-18`, `2025-03-26` or `2024-11-05` | Answers with that same version. |
| `initialize` with anything else | Answers with `2025-11-25`; the client goes on or disconnects. |
| No `initialize` and no version | Only `ping` is answered; the rest is `-32600` naming the supported versions. |

Implemented: `initialize`, `notifications/initialized`, `server/discover`,
`ping`, `tools/list`, `tools/call`, `notifications/cancelled`. Malformed JSON
is `-32700`, an unknown method `-32601`, an unknown tool `-32602`, a batch
`-32600`. Cancelling a call, or closing stdin, takes the question off the pill.

## Safety

- Loopback only: the listener binds `127.0.0.1`, answers only requests whose
  `Host` is exactly `127.0.0.1:<port>`, and refuses any request carrying an
  `Origin` header (403), so a web page cannot ask.
- A 32-byte random token, new each time the listener starts, compared in
  constant time, kept in a 0600 file inside a 0700 folder, never logged.
- Requests over 16 KB are refused.
- The bridge reads at most 64 KB per line from the agent and 64 KB of reply
  from the app. A longer line is an error and the session goes on. A call
  that reuses the id of a call still waiting is refused; the first is
  unaffected.
- A dictation is routed to a question only once the question has been showing
  for 1.5 seconds, and the re-ask limits above bound how many dictations an
  agent can be given: together they are what stands between a prompt-injected
  agent and your ordinary dictation.
- The question is untrusted text. It is flattened to one line, cut to 500
  characters and set with `textContent`; it is never interpreted as markup.
- Refused while secure input is active, and an answer is not delivered while a
  password field has focus: the same rule dictation follows.
- The answer goes only to the request that asked. A late answer to a question
  that has ended is never pasted and never given to a later question; it is
  kept in history when history is on.
- Neither the question nor the answer is logged.

### A discovery file left behind

If Keebye crashes, `ask.json` stays, naming a port nobody owns. Keebye
rewrites or removes the file at its next launch. Until then another process
on this Mac could bind that port and wait for an agent's bridge to call it.

The bridge therefore does not send anything secret to a listener it has not
checked. Before each question it posts a fresh random number to `/hello`, and
the listener must answer with the SHA-256 of the token, a colon and that
number. Only the process that wrote the file knows the token. A listener that
does not answer, answers with an error, or answers anything else (including
one that says yes to everything) is treated as "Keebye is not running", and
gets neither the token nor the question.

What remains, plainly:

- The check and the question are two requests. A process that takes over the
  port in the few milliseconds between them (Keebye quitting at exactly that
  moment) receives the bearer token and the question text. The token is
  worthless once the listener it belonged to is gone, but the question is
  whatever the agent wrote.
- A process that binds the stale port learns that a bridge tried to reach
  Keebye, and sees one random number.
- All of this is about other processes running as you. Anything running as
  you can also read `ask.json` (0600 keeps other users out, not your own
  programs) and ask questions itself while Keebye runs; the limits above and
  the question being shown to you before anything is recorded are the
  protection there.

## Trying it without an agent

`src-tauri/examples/ask_probe.rs` plays the client: it starts `keebye mcp`,
opens a session, lists the tools and calls `ask_user_by_voice`.

```bash
cargo build --manifest-path src-tauri/Cargo.toml
cargo run --manifest-path src-tauri/Cargo.toml --example ask_probe -- \
    --question "Which branch should I deploy?" --timeout 60
```

With Keebye running and the setting on, the question appears above the pill;
dictate, and the transcript is printed. `--bin <path>` picks another binary
(for example the installed app's), `--stateless` speaks revision 2026-07-28
instead of the handshake. Every line exchanged is echoed to stderr. Exit
status: 0 answered, 1 tool error, 2 not a valid session.

The automated tests cover the rest without the app: `tests/ask_endpoint.rs`
(the listener), `tests/mcp_stdio.rs` (the protocol, and the built binary
against an in-process listener), `crates/keebye-core/tests/ask_routing.rs`
(where a dictation goes).
