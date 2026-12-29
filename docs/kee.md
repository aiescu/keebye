# Talk to Kee

Kee is the agent of Keebye. You write or say what should get done, and Kee answers in a chat: a question, a letter, a comparison, a plan, or work on the files of a folder. Kee works through the Claude Code or Codex on this computer, with your own sign-in, usage limits and charges. It needs Pro.

Choose **Factory** in the sidebar or in the menu of the tray icon. The Factory opens on Kee.

## Before the first message

Kee needs Claude Code or Codex, installed and signed in.

- With one of them there is nothing to set up.
- With both, Keebye asks once which one Kee should work with.
- When Keebye finds neither, the page has a link to each. Install one, sign in there once, and choose **Check again**.

Keebye looks where Homebrew, npm and the makers' own installers put programs, and in the folders of nvm, fnm, mise, asdf, Volta, pnpm and Bun. On Windows it goes by your `PATH` and also looks where npm and fnm put programs. It does not read the startup files of your shell. If it cannot find an agent that works in your terminal, install that agent again the way its maker shows.

An older Claude Code or Codex may not know everything that Keebye asks it for. The options of a chat were compared with the help of Claude Code 2.1.357 and Codex 0.179.0. Older versions were not tried, so if yours is older and a chat does not start, update it first.

To change it later, choose **with Claude Code** or **with Codex** under the field. The choice counts for new chats. There you can also give Kee another name and write down what it should always know, such as what you do and how you like your texts. What Kee is told besides is the same for everybody and stands in [the source code](../crates/keebye-core/src/agent).

## Write or speak

Write into the field and press Return. Shift+Return begins a new line. To speak, click into the field and hold your ordinary dictation key. Your words appear there, and nothing is sent until you press Return.

While Kee works, you see what it is doing. Afterwards the steps fold up into one line above the answer, and a click on that line opens them again. The round button in the field stops the work. You can leave the chat, close the window or start another chat meanwhile. Up to three chats work at the same time.

**What needs me?** is answered by Keebye itself, from what your chats, terminals and tasks last said. No agent is started for it.

A small card at the bottom of the screen says when Kee is ready or has a question, [as for every agent](terminals.md#when-an-agent-needs-you).

## Choose what it may touch

You choose this for each chat, and it counts from the next message on.

| Choice | What Kee can do |
| --- | --- |
| **No folder** | Answer, search the web and, with Claude Code, open web pages. Kee works in an empty folder of its own. |
| **Only look** | Read the folder you picked and search the web. Nothing is changed. Every new chat with a folder starts with it. |
| **May change files** | Also change files in that folder. Stopping does not undo a change, and Keebye keeps no copy of what was there before, so use a folder that you can restore, for example with Git. |

You pick the folder yourself, from the list or in the dialog of your system. The list has the Git projects that Keebye finds and the folders of your chats. It can be any folder of yours on this computer and needs no Git. Without Git nothing brings back what Kee changed, so make a copy first. Keebye refuses your whole home folder, folders of the system, links, and folders on a network drive, and says so. Terminals and [coding tasks](voice-tasks.md#start-a-coding-task) still need a Git project.

The two agents keep to this in different ways:

- **Claude Code** gets only the tools for reading, searching and, if you allow it, changing files. It cannot run commands, so it cannot run your tests either. With a folder it sees the results of a web search and cannot open the pages, so that a page cannot make it give away what stands in your files.
- **Codex** can run commands inside its own sandbox. The sandbox has no network and keeps Codex from writing outside the folder and the system's folders for temporary files. It does not keep Codex from reading other files on your computer, also in a chat without a folder. Kee is told to leave them alone, and nothing but that holds it back. If that is not enough for you, choose Claude Code. Its web search uses a stored index, not the live pages.

Keebye starts both agents without your own setup for them, as far as their options allow it:

- **Claude Code** ignores the settings files of yours and of the project, your skills and the MCP servers you added. Settings that an organization manages still count.
- **Codex** does not load your `config.toml`, nor the `.rules` files of yours and of the project.

So a model that you chose in these files is not used either. Neither agent promises to leave out files with instructions, such as `CLAUDE.md` or `AGENTS.md`, so these may still count.

Kee is also told never to commit, push, publish, send or pay. Read what Kee changed before you use it.

## When it cannot go on

- **Signed out.** If Claude Code or Codex asks for a sign-in, the chat says so. **Sign in** opens it in a terminal, where you sign in. Keebye never sees that login. **Back to the chat**, over that terminal, leads back. Then choose **Try again**.
- **Too old.** If Claude Code or Codex does not know what Keebye asks it for, the chat says so and leads you to its maker's page about updates. Update it, then choose **Try again**.
- **Usage limit.** The chat says when the limit resets, if the agent named a time. **Keep going after the reset** lets Keebye wait and go on by itself, and **Do not go on** takes that back. It is off until you choose it, Keebye has to stay open, and it gives up when the limit comes back three times in a row with nothing done in between. **Continue with Codex** or **Continue with Claude Code** hands your last message to the other one, together with what was said in the chat. Of a very long chat it gets the newest 128 KB and is told that the rest is missing. That goes to its provider then. Keebye never switches between accounts.
- **After a restart.** If you quit Keebye or sign out while Kee works, the work ends there. The chat says so and offers **Try again**. Nothing starts by itself.

## What leaves your computer

Your messages, your notes and what Kee reads in the folder go to the provider of the agent it works with, as they do when you use that agent yourself. Words that Kee searches for go out as well, and a site whose page Kee opens sees the visit. Keebye's own servers get nothing of a chat.

Your message is handed over in a way that other programs on this computer cannot see. Your notes reach Claude Code in a private file that is deleted afterwards. Codex takes them on its command line, where other programs can read them in the list of running programs while it works.

## Your chats

The chats stand in the list at the left, the newest first. ⌘N (Ctrl+Shift+N on Windows) starts a new one. The menu beside the title of a chat renames or deletes it. Without Pro you can still read, stop, rename and delete your chats.

Keebye keeps the chats on this computer, in the same file as your dictation history, which is encrypted while **Lock saved history** is on. They belong to the account you are signed in with. Signing out hides them, and they are back when you sign in again.

Chats are not deleted after 30 days like dictations. Keebye keeps the 100 chats you used last, and of a very long chat the newest part, up to 400 entries or 1 MB. Your last message always stays. One answer is kept up to 64 KB, and the chat says so when it was longer. A message can have 20,000 characters.

Delete a chat to remove it from that file. Claude Code and Codex also keep their conversations in their own folders. Keebye does not touch those, so delete them there if you want them gone.
