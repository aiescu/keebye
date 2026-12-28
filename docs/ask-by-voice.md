# Answer an agent by voice

A coding agent configured for MCP can call `ask_user_by_voice` to show a
question above the pill. Dictate a reply to return it to that caller.
When you translate speech into English, Keebye lets you edit the translation
before sending it.

Ask by voice is an optional Pro integration. Turn it on only for agents you
trust. You can dictate at the cursor, make drafts and give
agents work in the [Factory](terminals.md) without enabling it.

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
| `question` | string, 1 to 500 characters | Shown whole, as plain text. Line breaks become spaces. |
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

- The question appears in a card above the pill, with a × to dismiss it. The
  card grows to show all of it. If very large system text needs more room, the
  card scrolls.
- The **next plain dictation** answers that agent. Ordinary transcription uses
  your dictionary, snippets and cleanup. Translation uses the English result
  directly and asks you to review it.
- A question must have been showing for a second and a half before a press of
  the dictation key answers it. A press that was already on its way when the
  question appeared is an ordinary dictation and is typed where you were
  typing.
- A recording in progress holds the question while you speak and transcribe,
  within the capture limit. The agent can still withdraw its question.
  If that happens, a late answer cannot reach a new question or the cursor.
  With history on, Keebye keeps its words there.
- For an English translation, open **Review reply** in Keebye, check the
  numbers, names and intended action, then choose **Send reply**. Only the
  approved text goes to the agent. With history on, Keebye saves that text.
  Further dictation types at the cursor while the review is open.
- A reply waits for the same review if its recording had to wait for the
  microphone, for example after five idle minutes. Words you say while the
  microphone opens are lost: "do not approve" could arrive as "approve".
- **Record again** discards the draft and keeps the question open. Wait for
  the pill to invite another answer. **Dismiss question** ends the request.
  Escape closes the editor so you can reopen the draft. If the question's time
  runs out during the review, you have up to six more minutes to send the
  reply or record another. If those run out too, the agent leaves or you
  quit Keebye, the draft is not sent. With history on, Keebye keeps its words
  there. If access changes or you pause dictation, Keebye discards the draft.
- The [second shortcut](voice-tasks.md) still prepares a draft or a coding
  task and leaves the question unanswered. Tasks and terminals in the
  Factory ask you in their own pane. They do not need this tool.
- Cancelling a recording (Esc) discards that recording only. The question
  stays until it is answered, dismissed or timed out.
- If the agent is stopped while its question is waiting, the question goes away.
- An agent cannot keep asking. After a question you dismissed or let time out,
  none is shown for 30 seconds, and at most six are shown in ten minutes.
- Dismiss two questions in a row (within ten minutes, with no answered
  question between them) and Keebye stops taking questions until you allow
  them again. Toggle **Ask by voice** in **Integrations → Agent tools** or restart
  Keebye. The pill says so when it happens. Your setting is not changed.
- While a question is showing, the pill's window is taller and the question
  card takes clicks so the × works. Clicks on the card do not reach the app
  underneath until the question ends; clicks anywhere else still do.

## Connect an existing agent

1. In Keebye, open **Integrations → Developer**. Copy the command for your
   coding agent. Keebye uses the executable you launched. Move it to its
   intended location first. Register again if you move it later.
2. Run the command in Terminal on Mac or PowerShell on Windows. The command
   adds a local stdio server named `keebye` and passes it the argument `mcp`.
   Use your existing installation of Claude Code or Codex CLI.
3. In Keebye, turn on **Integrations → Agent tools → Ask by voice**.
4. Use `claude mcp list` or `codex mcp list` to check the registration. Start a
   fresh agent session and ask it to use `ask_user_by_voice` for one decision.
   Check the question before speaking. To disable replies, turn the switch off.

The Claude command uses the user scope, making the tool available across
projects. For one project, omit `--scope user` and run the command in that
project. Other MCP clients can start the same executable with `mcp` as its
only argument.

To take the entry out again, for example before you remove Keebye, run
`claude mcp remove keebye` or `codex mcp remove keebye`.

Give the tool long enough for a reply. For example, to allow a ten-minute
question and 20 seconds of overhead, add `tool_timeout_sec = 620` to the
existing `[mcp_servers.keebye]` section of `~/.codex/config.toml`. Leave the
executable and arguments created by registration in place. An answer you are
still speaking or reviewing when the time is up can take up to six minutes
longer. Use `980` to leave room for that too.

### Local compatibility checks

On macOS, disposable offline profiles registered and listed the Keebye
binary with Claude Code and two Codex CLI builds. All preserved a path
with spaces, an apostrophe and non-ASCII characters. Claude Code reported a
connected server. Separate protocol tests exercised initialization, tool
discovery and the error returned when no app is listening. These checks
used no provider credentials.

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

`serverInfo` carries the version of the Keebye app, because the bridge is part
of the app and is never released on its own.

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
- The question is untrusted text. It is flattened to one line, refused over
  500 characters and set with `textContent`; it is never interpreted as markup.
- Refused while secure input is active, and an answer is not delivered while a
  password field has focus: the same rule dictation follows.
- The answer goes only to the request that asked. A late answer to a question
  that has ended cannot be pasted or reused for a different question.
  An unapproved draft ends with its question. At most its words stay in your
  history on this device.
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

A debug build started without `KEEBYE_DEV_PROFILE` shares the settings and the
`ask.json` of an installed Keebye, so the copy that starts last gets the
questions. To keep them apart, start your copy with `KEEBYE_DEV_PROFILE`,
register its executable with the agent and set the same variable in that entry.

With Keebye running and the setting on, the question appears above the pill;
dictate, and the transcript is printed. `--bin <path>` picks another binary
(for example the installed app's), `--stateless` speaks revision 2026-07-28
instead of the handshake. Every line exchanged is echoed to stderr. Exit
status: 0 answered, 1 tool error, 2 not a valid session.

The automated tests cover the rest without the app: `tests/ask_endpoint.rs`
(the listener), `tests/mcp_stdio.rs` (the protocol, and the built binary
against an in-process listener), `crates/keebye-core/tests/ask_routing.rs`
(where a dictation goes).
