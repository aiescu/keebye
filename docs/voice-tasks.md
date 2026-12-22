# Give a task to the assistant you already use

Factory is built into Keebye. Use your Keebye sign-in and the chat app or coding tool you already have. Your ordinary dictation key still types at the cursor. The Factory shortcut chooses a separate destination.

| Destination | When you finish speaking | What you decide |
| --- | --- | --- |
| ChatGPT or Claude | Keebye tries to paste a draft into the selected desktop app. These destinations work on Free. | Check the conversation and the text. Send it yourself. |
| Coding task | Keebye opens a task for review. This destination requires Pro and a supported coding CLI on this computer. | Check the project, agent, task and file access. Choose **Start task** to run it. |

## Set up the shortcut

1. Open **Factory** in Keebye, choose a destination and turn Factory on. The shortcut is optional.
2. Keep the keys shown or choose the right-side preset. The preset also sets your ordinary dictation key.
3. Press the modifier first. Use the same **Hold** or **Tap** setting as ordinary dictation. The pill shows the destination before you finish.

**Hold to talk.** Hold both keys while you speak. Release the dictation key to finish.

**Tap to start.** Hold the modifier, tap the dictation key, then let go of the modifier. Speak hands-free. Tap just the dictation key again to finish. The destination stays the same.

Press **Esc** during recording to cancel.

| Preset | Ordinary dictation | Factory |
| --- | --- | --- |
| Mac | Right Command | Hold Right Option, then press Right Command |
| Windows | Right Ctrl | Hold Right Shift, then press Right Ctrl |

A new Windows installation starts with Right Windows for ordinary dictation. The preset changes it to Right Ctrl. If a different voice app uses the same keys, choose another combination under **Settings**. Pressing a modifier midway through a recording cannot turn that recording into a task.

## Draft a message

Open the desktop app and put the cursor in the message box of the conversation you intend to use. On Windows, use the Microsoft Store app. For example, hold the Factory keys and say “Turn my notes into a short update for the team.” Keebye checks the target before pasting. It never presses Enter for you.

If the app is closed, focus is ambiguous, or the clipboard cannot be replaced safely, look under **Factory → Unsent drafts**. Check the message box first, then retry. If the text already appeared, discard the extra draft. You can also copy the text yourself. The explicit Copy action replaces your clipboard.

Keebye keeps up to eight unsent drafts in memory for 15 minutes. Turning Factory off, signing out or quitting clears them. Dictation history, clipboard managers and the receiving app have separate retention settings.

## Start a coding task

1. Sign in to your existing Claude Code or Codex CLI. Its provider, usage limits and charges still apply.
2. Choose **Coding task**. **Automatic** prefers Claude Code when both are available. You can choose a specific agent or address one by name at the start of the task. If you ask for a missing agent, Keebye asks you to resolve that choice.
3. Dictate a task or type it and select **Draft task**. For a first run, try “Review the changes to the sign-in form and tell me which cases need tests.” You have room for 4,000 characters.
4. Check the project **path**. Choose **Browse…** to select a local Git checkout or linked worktree. A folder selected this way is available for this session. If the folder or its Git metadata is replaced, choose it again.
5. Check the access level. **Read only** asks the agent to inspect the project. **Edit files** permits local changes. You can narrow a proposed edit to a review. Some changes need a second confirmation. Keebye does not offer a permission to publish, push or create a pull request.
6. If useful, request one more review. Select **Start task**. You can follow activity, respond to a question and stop a running task in **Tasks**. Stopping cannot undo edits the agent already made.

If you translate a task into English, check the names, numbers and meaning before you start. Keebye keeps the whole translation and uses the agent you selected in Settings. It can suggest the focused terminal’s verified checkout. Otherwise, choose the project yourself. If the translated task names a different agent, correct the wording or make a new draft with that agent selected.

**Easy start** saves a reusable request. Choose a project or leave it open for a suggestion. The resulting task still needs review. Another voice draft waits while you edit the current one.

### What the extra review means

The agent is asked to implement the requested change, check it, and fix relevant failures within its permissions. A separate review can resume the same session once for up to ten minutes. It keeps the same project, agent and access. **Settings → Review each coding task** preselects the option on future drafts. You can change it on each draft.

| Agent | Access during the run |
| --- | --- |
| Claude Code | Restricted file tools. It can inspect files and, when allowed, edit them. It cannot run shell tests in this mode. |
| Codex | The CLI runs with read-only or workspace-write sandboxing. The agent can run available checks within that sandbox. |

An agent's completion message is not proof of a passing test. Check the activity for actual command results and review the diff before you use it. If the agent needs a decision, cannot continue, or lacks a session to resume, review what it reports. A desktop chat draft does not start a persistent background run.

## Privacy and troubleshooting

- Local speech recognition keeps the audio on the computer. Sending a chat or starting a coding agent may share text, files and project context with the provider. Use only a trusted checkout and CLI. Review what they can access.
- Keebye starts the CLI in the reviewed project and passes the prompt through standard input. It stops on reported file writes outside the approved scope. CLI permissions and operating system protections still matter.
- Turning Factory off stops active tasks and clears pending work. The CLI may keep its own logs or sessions.
- To dictate into a terminal you already have open, focus it and use the ordinary dictation key. See [terminal support](compatibility.md). [Ask by voice](ask-by-voice.md) is a separate, optional tool that lets an agent ask you a question.
