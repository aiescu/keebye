# Run several terminals at once

The Factory is Keebye's window for agents. Open up to nine terminals side by side, each in a project folder you pick: Claude Code, Codex or a plain shell. The agents are the ones you already installed, with your own sign-in, usage limits and charges. Opening a terminal needs Pro.

Choose **Factory** in the sidebar or in the menu of the tray icon. The Keebye window grows into it. The arrow at the top left, or ⌘[ (Ctrl+Shift+B on Windows), takes you back to the main window. Going back or closing the window keeps the terminals running. Open them again and they are as you left them. If one is still running when you choose **Quit Keebye** in the menu, a coding task is still open or a chat is not finished, it asks you first. On a Mac, a shell that waits for your next command does not count, even if it still has a command in the background. Quitting ends them, with every command they started in the background. Logging out and shutting down end them without a question.

The list at the left has every terminal and every [task in the background](voice-tasks.md#start-a-coding-task), sorted by what it needs: **Needs you**, **Ready**, **Working**, **Waiting for a limit** and **Resting**. Choose a line to go there. A task opens as a pane beside the terminals. In a narrow window the list shrinks to its icons, then to a button at the top.

When you open Keebye again, it knows which agents were open. Nothing starts by itself: each one waits for **Continue** or **Remove**. Continue opens the agent again in the same folder and, if Keebye knows its conversation, in the same conversation. An agent that was working or waiting for its limit is then told to go on. Your press on **Continue** sends that one prompt even if the hours or prompts you allowed are used up. Nothing else follows by itself then. One that had finished or had asked you something only opens. Codex names its conversation only when you leave it yourself, so after quitting Keebye it usually begins a new one in the same folder, and Keebye says so beforehand. Shells are not in this list.

## Open a terminal

With nothing open, one click on Claude Code, Codex or a shell starts it in the project folder shown there. For every other choice:

1. Choose **New**, then the agent and the project folder. **Terminal** opens it here, **Background** drafts a [coding task](voice-tasks.md#start-a-coding-task) instead.
2. Choose the access. **Asks first** makes the agent ask before it changes a file or runs a command, also when your own settings for that agent say otherwise. **Works on its own** lets it continue without asking, inside the agent's own safety rules. Keebye has no switch that turns those rules off.
3. Add a first prompt if you like, and open it.

An agent can also start as a member of the crew, such as the Second Reader. Press its figure below the list, or choose it under **New**. Keebye then gives it a short set of working instructions and your own notes for that member. **How it works** shows both before you start it, and lets you give it a name of your own. They count for this start alone: Keebye writes nothing into your project or into the agent's own settings. Claude Code reads them from a private file that is deleted when it ends. Codex gets them as it starts, in place of any `developer_instructions` in your own settings, and other programs on this computer can see them in the list of running programs. The Second Reader and the Planner **only read**: Claude Code gets no tools that edit files and asks before it runs a command that could change something, unless your own settings allow that command, and Codex cannot write at all.

Click a terminal and dictate with your ordinary key: the words go into that terminal. The line at the top says which key to hold and where your words go, or why you cannot dictate right now. You press Enter yourself, or say so when **Voice commands** are on. To give several agents the same prompt, choose **Send to several** and pick who receives it. An agent that needs you starts without a tick, so that a prompt for all does not go to one that asked you something.

## A prompt that did not arrive

A prompt you send through Keebye goes in once. If the terminal does not take it, or Keebye cannot tell whether it did, the terminal shows **Review draft**, also after its program has ended. There you can read the prompt, change it, and send or discard it. With the keyboard, F6 leads there.

- **Prompt not sent** means that nothing reached the terminal.
- **Not sure the prompt arrived** means that the program may have taken the prompt or a part of it. It can also stand in the input line without having been sent. Look at the terminal first.

Keebye cannot see whether an agent has read a prompt, so it never says so. It does not send one a second time by itself, and starting a terminal again does not send it either. A draft stays in memory on this computer until you send it, discard it, close the terminal or quit Keebye.

A prompt belongs to the account you were signed in with. If you sign out or someone else signs in before it has gone in, it is not sent. Only you see it again once you are back, and you decide. The usual renewal of your sign-in changes nothing. Without Pro, a first prompt that still waits for its agent goes in once Pro is back.

## Autonomous mode

Autonomous mode is a switch for each agent terminal. It is off until you turn it on.

**Keep going at the usage limit.** When the agent stops at its usage limit, Keebye reads the reset time from the terminal, waits until a minute after it and tells the agent to continue in the same conversation. If the terminal names no time, Keebye tries after 30 minutes and then every hour. You can switch this on after the agent has stopped as well. When you begin a new conversation with `/clear` or `/new` instead, Keebye stops waiting. It sends nothing there, no repeated prompt either, until you have sent a prompt yourself. In a pane so low that the agent's name is out of sight, Keebye cannot tell the two apart. Switch the mode off there first.

**Send the prompt again.** When the agent has finished, Keebye sends the same prompt again, as many more times as you pick (1 to 50). If it has already finished when you switch this on, it gets the prompt right away. After a command such as `/model`, which starts no work, that takes up to three minutes. The panel shows how many it has sent. After the last one this switch goes off, and **Keep going at the usage limit** stays as you set it.

**Work until.** You can set how far an agent goes on by itself: a number of hours, a number of prompts that Keebye may send, and a check. Once the hours are over, or all prompts are sent, nothing new is sent. A round that is under way may end. Without a number of prompts it is 10. Hours count while Keebye is open. The limits belong to autonomous mode and go when you switch it off.

The check is one command that you write, such as `npm test`. Keebye runs it itself in the project folder each time the agent has finished, for at most 10 minutes. **Finished** means that the agent says so. **Checked** means that your check passed afterwards. The next prompt of the plan is only sent after a check that passed. If the check fails, Keebye tells the agent to find the cause and repair it, with the last lines of the output only if you chose that. After three failures in a row it stops. It also stops when the check cannot run at all. A check that is running ends when you send something to the agent, sign out, close the terminal or quit.

The check runs the project's own code with your rights and outside the agent's safety rules, so set one only in a project you trust. No shell reads it: signs such as `|`, `&&` or `$` are refused, and for several steps you name a script of your project. It runs with `CI=1`, so that test programs end instead of waiting for changes.

Keebye never answers a menu or a permission prompt. It also does not send the prompt again when it sees that the agent's last words ask you something. The terminal shows **Needs you** and waits. Keebye recognizes most questions, not all. A friendly ending such as "Let me know what you think" does not count as one, unless the answer clearly offers a plan or a choice, or the agent says what it does after your reply. So for long runs, end your prompt with a sentence like "Do not ask me anything, decide yourself and write down what you chose." The terminal also waits when a text you have not sent stands in the input line, so that nothing is added to it. Once you send or delete that text, it goes on. Keebye also waits after you stop the agent with Escape. The list of what autonomous mode did, with the times, is in the same place as its switch.

It stops by itself when:

- the agent reaches its limit three times in a row without finishing work in between (12 times if it names no time),
- it has continued 20 times without finished work,
- the agent reports a spending limit, because waiting does not help there,
- a prompt of its own did not reach the terminal, or may not have reached it,
- the hours or the prompts you set are used up, or your check failed three times in a row,
- the program ends.

It never sends such a prompt a second time by itself, because the agent may have received it. Once you get the agent to work again after a limit or such a prompt, it watches again.

It pauses while you are signed out or without Pro, and goes on afterwards. When someone else signs in, it is switched off for good, and they cannot read your prompts. The terminals themselves keep running, and what they show stays visible.

While autonomous mode is working or waits up to 12 hours, Keebye keeps the computer from going to sleep on its own, on battery too. Before a longer wait it lets the computer sleep and goes on after it wakes. The screen may turn off at any time, and closing the lid of a laptop still puts it to sleep.

Every prompt Keebye sends counts toward your plan or your bill like one you type. Read your provider's terms before you leave agents running for hours.

## When the limit is far away

A waiting terminal offers **Continue with Codex** or **Continue with Claude Code**. It opens a new terminal with the other agent, the same project and access, the limits you set under **Work until**, and your last prompt, for you to check and start. The hours count from the new start. A member of the crew goes on in the same role, and one that only reads still only reads. Once it is open, autonomous mode is off in the terminal that waited, so the two do not do the same work. Nothing is handed over by itself. Keebye does not switch between accounts of one provider, because both providers' terms rule out getting around their limits.

## When an agent needs you

A small card at the bottom of the screen says when an agent in a terminal, or a coding task, needs an answer, has stopped at its usage limit or is ready. It names only the agent and the project. **Open** takes you there, and **Later** puts the card away. It never takes the keyboard. It waits while you dictate, and it does not appear for the terminal you are working in.

If you set a check under **Work until**, the agent counts as ready only once the check has passed. The card also says when the agent has stopped because the check failed three times or could not run.

Agents that need you at the same time share one card. After **Later**, Keebye shows no other card for 30 seconds, and it shows at most six in ten minutes. When you put away two in a row, it stays quiet until you open the Factory.

Choose under **Settings → Notices** whether you want **Everything**, **Only when something needs me** or **Off**. Without **Show figures** the card has only names and buttons. **Show the question on the card** adds the agent's question. It is off at first, because anyone who sees your screen can read it. **Play a soft tone** adds one short tone when an agent needs you, at most every 30 seconds. It is off at first.

## Privacy

Keebye reads the text of its own terminals to notice a limit, a question or the end of the work. That text stays in memory on this computer and is gone when the terminal closes. Keebye never reads an agent's sign-in or keys. A first prompt of several words is handed to the agent on its command line as it starts, so other programs on this computer can read it in the list of running programs as long as the agent runs. A single word, or a prompt longer than 16 KB, is typed into the terminal instead. What you send to an agent goes to its provider, as in any other terminal.

For each terminal with an agent, Keebye writes down a short record on this computer: which agent, the folder, your first prompt, the agent's ID of the conversation, how autonomous mode was set and what happened when, never what the terminal showed. The record belongs to your account and lies in the same file as your dictation history, which is encrypted while **Lock saved history** is on. It is deleted when you close the terminal or remove the run from the list of open runs, when you sign out, and after 30 days.
