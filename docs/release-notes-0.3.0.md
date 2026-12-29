# Keebye 0.3.0

The text for the release page. Publish it before the update feed changes, see [Checks before a release](release-checks.md#publishing).

**Needs a Mac with Apple silicon and macOS 13.4 or later, or 64-bit Windows 10 or 11.** On an older macOS, stay on 0.2.0.

## New

- **Setup** asks for your languages, shows how loud the microphone is, opens the right page of System Settings on a Mac and ends with a first dictation of your own.
- **Kee** (Pro) is an agent you talk to like in a chat. Ask a question, have a text written, or let it work in a folder. It only looks until you allow changes, and it works through the Claude Code or Codex you already have.
- **Factory** (Pro) is the window for Kee, for up to nine terminals and for tasks in the background. A list says what needs you, what is ready and what still works. Claude Code and Codex run with your own accounts.
- **Longer runs.** An agent can go on when its usage limit resets, get the prompt again when it has finished, or work until a time, a number of prompts or a check that passes.
- **Notices** at the bottom of the screen say when an agent needs you or is ready. You can turn them off in Settings.
- **Home** shows in short scenes what else you can do, from asking Kee to teaching Keebye a name. You can hide them there and bring them back in Settings.
- **Account** has a new page. It says what you have and until when, how much you dictated in the last 30 days and into which apps, and what is saved on this computer.
- **Invite friends** has a new page too.

## Changed

- **Updates** no longer install themselves. Keebye looks for one when it starts and once a day. When there is one, the Keebye menu names it, Settings has a small mark, and you install it when it suits you.
- The download of the speech model goes on where it stopped. If it fails, Keebye says why and offers to try again.
- A background task with Codex no longer reads your `config.toml`, so a model or a provider you chose there is not used. If you reach Codex only through a provider of your own, run it in a terminal of the Factory.
- New users on Windows start with Right Ctrl. If you already use Keebye, your key stays.
- The recording pill is on the screen only while you dictate, or when Keebye has something to tell you. It rises from below and stays above a large Dock.

## Going back

Settings, dictionary and history of 0.2.0 are taken over. Do not open them with 0.2.0 again afterwards. If you may want to go back, copy the data folder before you update.

## Text for `latest.json`

> Needs a Mac with Apple silicon and macOS 13.4 or later. New setup, the agent Kee, the Factory, longer runs and notices.
