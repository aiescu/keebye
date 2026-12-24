# Write to Kee

Kee is the agent in Keebye. You write or dictate what should get done, and Kee answers in a chat, without a terminal. Kee works through the Claude Code or Codex that is installed on your computer, with your own sign-in, usage limits and charges. Sending a message needs Pro.

If only one of the two is installed, Kee uses it. With both you choose once and can change it later. A chat stays with the agent it began with until you continue it with the other one. If that agent is signed out, **Sign in** opens it in a terminal, and you sign in there. Keebye never sees that login.

You can give Kee another name and notes that count in every chat, such as how you like to be written to. What Kee is told besides is the same for everybody and stands in [the source code](../crates/keebye-core/src/agent).

## What Kee may touch

You choose this for each chat, and it counts from the next message on.

| Choice | What Kee can do |
| --- | --- |
| No project | Answer and search the web. Kee works in an empty folder of its own. |
| **Only look** | Read the project folder and search the web. Nothing is changed. |
| **May change files** | Also change files in the project folder. Keebye keeps no copy of what was there before, so use a folder that you can restore, for example with Git. |

The two agents keep to this in different ways:

- **Claude Code** gets only the tools for reading, searching and, if you allow it, changing files. It cannot run commands, so it cannot run your tests either. It sees the results of a web search and cannot open the pages.
- **Codex** can run commands inside its own sandbox. The sandbox has no network and keeps Codex from writing outside the project folder and the system's folders for temporary files. It does not keep Codex from reading other files on your computer. Kee is told to leave them alone unless you name them. Its web search uses a stored index, not the live pages.

Your own settings, rules and connected services for these agents do not count in a chat, so a model you chose there is not used either. Kee is also told never to commit, push, publish, send or pay. Read what Kee changed before you use it.

## While Kee works

The chat shows the answer as it is written, and in short lines what Kee does. You can stop it at any time. Up to three chats work at the same time, each on one message.

A card at the bottom of the screen says when Kee is ready or needs you, as it does [for a terminal](terminals.md#when-an-agent-needs-you). A chat counts under **Needs you** until you have opened it.

**At the usage limit** the chat says so, and when the limit resets if the agent gave a time. You decide what happens next:

- **Keep going after the reset** lets Keebye wait and go on with the same message. It is off until you turn it on. Keebye has to stay open, and it gives up when the limit comes back three times in a row with nothing done in between.
- **Continue with the other agent** hands your last message to the other one, if it is installed, together with what was said in the chat. That goes to its provider then.

Keebye does not switch between accounts of one provider.

If you quit Keebye or sign out while Kee works, the work ends there. The chat says so and offers **Try again**. Nothing starts by itself.

## What leaves your computer

Your messages, your notes and what Kee reads in the project go to the provider of the agent that works, as they do when you use that agent yourself. Words that Kee searches for go out as well. Keebye's own servers get nothing of a chat.

Your message is handed over in a way that other programs on this computer cannot see. Your notes reach Claude Code in a private file that is deleted afterwards. Codex takes them on its command line, where other programs can read them in the list of running programs while it works.

## Where chats are kept

Chats stay on this computer, in the same file as your dictation history, which is encrypted while **Lock saved history** is on. They belong to the account you are signed in with. Signing out hides them, and they are there again when you sign back in.

Chats are not deleted after 30 days like dictations. Keebye keeps the 100 chats you used last, and of a very long chat the newest part, up to 400 entries or 1 MB. A message can have 20,000 characters.

Delete a chat to remove it from that file. Claude Code and Codex also keep their conversations in their own folders. Keebye does not touch those, so delete them there if you want them gone.
