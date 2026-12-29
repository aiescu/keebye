# Give a task to the assistant you already use

Your ordinary dictation key types at the cursor. Keebye has a second shortcut, which drafts in a chat app or gives a task to the **Factory**, the window for your agents and for tasks in the background. It works with the chat app or coding tool you already have.

| Destination | When you finish speaking | What you decide |
| --- | --- | --- |
| ChatGPT or Claude | Keebye tries to paste a draft into the selected desktop app. These destinations work on Free. | Check the conversation and the text. Send it yourself. |
| Coding task | The Factory opens with the task, for you to check. This requires Pro and a supported coding CLI on this computer. | Check the project, agent, task and file access. Choose **Start task** to run it. |

## Set up the shortcut

1. For ChatGPT or Claude, open **Drafts** in Keebye, choose the app and turn the shortcut on. For coding tasks, turn on **Settings → Speak a task**. The keys do one of the two at a time. Both are optional.
2. Keep the keys shown or choose the right-side preset. The preset also sets your ordinary dictation key.
3. Press the modifier first. Use the same **Hold** or **Tap** setting as ordinary dictation. The pill shows the destination before you finish.

**Hold to talk.** Hold both keys while you speak. Release the dictation key to finish.

**Tap to start.** Hold the modifier, tap the dictation key, then let go of the modifier. Speak hands-free. Tap just the dictation key again to finish. The destination stays the same.

Press **Esc** during recording to cancel.

| Preset | Ordinary dictation | Second shortcut |
| --- | --- | --- |
| Mac | Right Command | Hold Right Option, then press Right Command |
| Windows | Right Ctrl | Hold Right Shift, then press Right Ctrl |

A new installation already starts with the key for ordinary dictation in this table. If a different voice app uses the same keys, choose another combination under **Settings**. Pressing a modifier midway through a recording cannot turn that recording into a task.

## Draft a message

Open the desktop app and put the cursor in the message box of the conversation you intend to use. On Windows, use the Microsoft Store app. For example, hold the keys of the second shortcut and say “Turn my notes into a short update for the team.” Keebye checks the target before pasting. It never presses Enter for you.

If the app is closed, focus is ambiguous, or the clipboard cannot be replaced safely, look under **Drafts → Unsent drafts**. Check the message box first, then retry. If the draft says Keebye cannot put back what you last copied, copy some plain text before you retry. If the text already appeared, discard the extra draft. You can also copy the text yourself. The explicit Copy action replaces your clipboard.

Keebye keeps up to eight unsent drafts in memory for 15 minutes. Turning the second shortcut off, signing out or quitting clears them. Dictation history, clipboard managers and the receiving app have separate retention settings.

## Start a coding task

1. Sign in to your existing Claude Code or Codex CLI. Its provider, usage limits and charges still apply.
2. Open the **Factory** from the sidebar or the tray. Choose **New terminal**, then **Background**. Which agent works is set under **Settings → Run tasks on**. **Automatic** prefers Claude Code when both are available. You can choose a specific agent or address one by name at the start of the task. If you ask for a missing agent, Keebye asks you to resolve that choice.
3. Dictate a task or type it and select **Draft task**. For a first run, try “Review the changes to the sign-in form and tell me which cases need tests.” You have room for 4,000 characters.
4. Check the project **path**. Choose **Browse…** to select a local Git checkout or linked worktree. A folder selected this way is available for this session. If the folder or its Git metadata is replaced, choose it again. If you use the second shortcut in a Keebye terminal, its folder is the suggested project when it is a Git checkout.
5. Check the access level before you start. Keebye guesses it from your words and is sometimes wrong. “Can you fix the login test?” is **Edits files** and permits local changes. “Can you explain the login test?” is **Only reads** and asks the agent to inspect the project. So does any other task that does not clearly ask for a change in English, or that rules changes out. Clear **Limit to reading** to allow local changes, or select it to narrow a proposed edit to a review. Some changes need a second confirmation. Keebye does not offer a permission to publish, push or create a pull request.
6. Choose whether to add a review. For an editable task that can run local checks, you can also allow repairs. Select **Start task**. The task gets a pane of its own, where you can follow its activity, answer a question and stop it. The list at the left shows what every task needs, and a small card at the bottom of the screen says [when it needs you](terminals.md#when-an-agent-needs-you). Closing the pane leaves the task running. The pane keeps the agent’s whole final message, up to 64 KB, and a long one scrolls. Stopping cannot undo edits the agent already made.

If you translate a task into English, check the names, numbers and meaning before you start. Keebye keeps the whole translation and uses the agent you selected in Settings. It can suggest the focused terminal’s verified checkout. Otherwise, choose the project yourself. If the translated task names a different agent, correct the wording or make a new draft with that agent selected.

**Easy start** saves a reusable request. Choose a project or leave it open for a suggestion. The resulting task still needs review. Another voice draft waits while you edit the current one. A draft you have not started stays when you close its pane or the window. Signing out or quitting Keebye clears it.

### When your agent reaches its usage limit

A task that ends at your account's usage limit says so, and when the limit resets if the agent gave a time. Its conversation is kept. **Continue now** goes on in the same project, with the same agent and access.

Select **Keep going at the usage limit** on the task to let Keebye wait for you. It is off at first and remembers your last choice. One minute after the reset, Keebye continues the same conversation. The task shows **Waiting** and the time, and you can choose **Continue now** or **Stop**. If the agent gave no time, Keebye tries again after 30 minutes and then every hour.

Keebye stops waiting and tells you why when:

- you reached a spending limit, which only a purchase or a new billing period lifts
- one model's limit has no reset time, or the reset is more than 8 days away
- the limit comes back 3 times in a row with nothing done in between, or 12 times when the agent gave no time
- it has continued the task 20 times

While such a task works, or waits for up to 12 hours, Keebye keeps the computer from going to sleep by itself. Before a longer wait, such as for a weekly limit, it may sleep. Closing the lid or choosing Sleep puts it to sleep at any time. The task goes on after you wake it. If Keebye has to check your login or your Pro plan first, the task waits for that and says so. If Pro has ended, the task stops and tells you why. Signing out or quitting Keebye ends the wait. Turning the second shortcut off does not. **Quit Keebye** in the menu asks first.

If the other agent is installed too, **Continue with Codex** or **Continue with Claude Code** drafts the task for it, with a note to look at the current state first. You review and start that draft. Starting it stops the task that waits.

### Send a prompt several times, or run a task again

**Send this prompt** repeats the task up to 10 times in the same conversation, for example to find and fix one more problem each round. The task shows the round. A question, a failure or **Stop** ends the rounds early, and a review follows only the last round. Every round uses your provider's limits.

**Run again** on a finished, failed or stopped task puts the same text, project, agent and access in a new draft.

A task that may edit files always needs a second confirmation before it keeps going or repeats. Waiting, repeating and continuing never give an agent more access than you confirmed.

### What the extra review means

The agent receives your request and instructions to check its work and address failures within its permissions. An optional review resumes the same session with the same project, agent and access. **Settings → Review each coding task** preselects one extra review. You can opt out on any draft.

For an editable Codex task, select a project and turn on review to see **If checks fail, allow up to two more fixes and retest**. Each task starts with retries off. Keebye looks for a recognized local check that failed during review. The agent must also report a defect it can fix within the permissions you granted. Only then can Keebye ask that same session to repair the defect and rerun the check. The review and both repairs share **10 minutes total**, in addition to the initial task. Every turn can use provider credits.

If the review runs out of time or the agent stops early, the task is still **Done**, and it says **Review did not finish**. If a repair stops early, it says **A local check still failed**, as it does when the repairs did not help. Open its activity to see why.

Keebye stops requesting repairs when the check passes, the agent needs input, access changes or a run is incomplete. It checks for missing tools, connection failures and skipped suites. A failure message without a recorded local check cannot trigger a repair. Replying to a question does not start another review cycle.

For a test suite, Keebye looks for a successful exit and a positive test count or individual passing results after the last change. A quiet lint, type or compile check can succeed without printing a count. An unrecognized result stays unverified. A prior failure can only clear when the same command runs successfully.

| Agent | Access during the run |
| --- | --- |
| Claude Code | Restricted file tools. It can inspect files and, when allowed, edit them. It cannot run shell tests in this mode. |
| Codex | The CLI runs with read-only or workspace-write sandboxing. The agent can run available checks within that sandbox. |

Codex does not load your `config.toml` for a task, nor the `.rules` files of yours and of the project. These could let a command run outside the sandbox. A model or a provider that you chose in `config.toml` is not used either.

An agent's completion message is not proof of a passing test. Check the activity for actual command results and review the diff before you use it. If the agent needs a decision, cannot continue, or lacks a session to resume, review what it reports. A desktop chat draft does not start a persistent background run.

## Privacy and troubleshooting

- Local speech recognition keeps the audio on the computer. Sending a chat or starting a coding agent may share text, files and project context with the provider. Use only a trusted checkout and CLI. Review what they can access.
- Keebye starts the CLI in the reviewed project and passes the prompt through standard input. It stops on reported file writes outside the approved scope. CLI permissions and operating system protections still matter.
- Signing out stops active tasks and clears pending work. Turning the second shortcut off leaves tasks alone. The CLI may keep its own logs or sessions.
- To work with an agent yourself, or with several side by side, open them as [terminals in the Factory](terminals.md).
- To go back and forth with one agent in a chat, [write to Kee](kee.md).
- To dictate into a terminal you already have open, focus it and use the ordinary dictation key. In a Keebye terminal, stay in the same pane until the words appear. See [terminal support](compatibility.md). [Ask by voice](ask-by-voice.md) is a separate, optional tool that lets an agent ask you a question.
