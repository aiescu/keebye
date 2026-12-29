# Release checks

Some things about a release can only be seen by a person at a real computer. This page lists them. Copy the table for each release, fill in one line for each check and publish only when no field is empty and no check has failed.

## Build the files

The Windows installers come from a Windows PC, see [WINDOWS.md](WINDOWS.md). The files for Macs come from a Mac with Apple silicon and the tools that [CONTRIBUTING.md](../CONTRIBUTING.md) names. The maintainers keep the certificate and the keys. None of them is in this repository, and none belongs in a file of it.

| Variable | What it holds |
| --- | --- |
| `APPLE_SIGNING_IDENTITY` | The name of the Developer ID Application certificate in the keychain |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | The account that sends the app to Apple for notarization, with an app-specific password |
| `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | The key for updates. It has to belong to the `pubkey` in `src-tauri/tauri.conf.json`: installed apps refuse an update with another signature. |

```bash
npm ci
npx tauri build --bundles app,dmg
```

The `.dmg` is then in `target/release/bundle/dmg`. `Keebye.app.tar.gz` and `Keebye.app.tar.gz.sig` are in `target/release/bundle/macos`. Write `latest.json` by hand, with the text from the release notes and the whole content of the `.sig` file:

```json
{
  "version": "0.3.0",
  "notes": "Needs a Mac with Apple silicon and macOS 13.4 or later. …",
  "pub_date": "2027-01-15T10:00:00Z",
  "platforms": {
    "darwin-aarch64": {
      "signature": "…",
      "url": "https://github.com/aiescu/keebye-releases/releases/download/v0.3.0/Keebye.app.tar.gz"
    }
  }
}
```

## Before the checks

1. Build from one exact commit and write its whole number down.
2. A maintainer starts the [Windows job](../.github/workflows/windows-client.yml) by hand under **Actions**, **Windows client checks**, **Run workflow**, and enters that number. The job tests and builds, but it signs and publishes nothing. Save its log and the hashes from its summary. The hashes belong to its own unsigned installers. A build made elsewhere or signed later has other hashes.
3. Put exactly the files of the release into one folder and run `node scripts/check-release.mjs path/to/folder` on a Mac. It compares the version in the code, in the files and in the update feed with the last release, and it checks the signature of the update. It cannot read the version inside an `.msi`: compare that hash with the one `scripts/build-windows.ps1` printed when it built the file. Keep the list of hashes.
4. Use these files for every check below. Compare the hash first, with `shasum -a 256 <file>` on a Mac or `Get-FileHash <file>` in PowerShell. If a file changes, its checks start again.

You need no knowledge of Keebye. Three words come up often: the **pill** is the small dark bar that rises at the bottom of the main display while you dictate, the **main window** is the one with **Home** in its sidebar, and the **Factory** is the window with terminals and tasks. The Keebye menu is in the menu bar of a Mac, or behind the Keebye icon in the notification area of Windows.

Use a new user account of the operating system or a clean virtual machine, so that no model and no settings are there yet. Another build on the same account shares its downloaded models. Dictate made-up sentences and keep recordings, names and account details out of the notes.

## The first dictation

Several checks use these steps.

1. Copy the word "before" somewhere, so that it is on the clipboard.
2. Install Keebye as a new user would and open it with a double click.
3. Sign in. The browser has to lead back to Keebye.
4. Go through setup. Allow what the system asks for, press the key where setup asks for it and read the practice sentence. The speech model downloads meanwhile.
5. Stay on the last page of setup. Open an empty document in TextEdit or Notepad. Hold the key, say "The quick brown fox jumps over the lazy dog" and release it.
6. Paste once by hand.

Expected: Keebye opens without an error about a missing or damaged file. The pill rises when the key goes down and is gone after the sentence. The sentence appears once at the cursor, and the last page of setup says that it arrived in TextEdit or Notepad. The paste by hand gives "before".

## The Factory

Do this after the first dictation. It needs a Keebye account with Pro and Claude Code, installed, signed in and with some usage to spare. Prepare a small Git project that you can throw away, with one test that passes with one command, such as `npm test`.

1. **Kee.** Choose **Factory** in the sidebar. If both agents are installed, it asks once which one Kee should work with. Choose the project in the field and leave **Only look**. Hold the key, say "Which tests does this project have?" and release it. The words appear in the field once. Press Return. The steps come while Kee works, then the answer as formatted text, and `git status` shows no changed file. Choose **May change files** and write "Add how to run them as one line to the README." Afterwards only the README has changed. If Codex is installed too, do the same in a new chat with Codex. Then start a new chat, choose a folder without Git in the dialog, and ask what is in it, with each agent. In the same dialog your home folder is refused, with a sentence that says what to do. Ask **What needs me?** in a new chat: the answer is there at once and no chat is added.
2. **Terminal.** Choose **New chat**, then **Claude Code** in the line below the examples. Click into the terminal, hold the key, say "List the files of this project" and release it. The words appear there once, and nothing is sent until you press Enter.
3. **Long run.** Choose **New terminal**, **Claude Code** and **Works on its own**, with the prompt "Add one small test. Do not ask me anything." Turn on **Send the prompt again**, 3 times. Turn on **Work until**, with 1 hour, 2 prompts and your test command as the check. Open it. After each round the terminal says **Checking**, then **Checked**. Keebye sends the prompt twice more, not three times, and then stops.
4. **Notice.** While that run works, write in TextEdit or Notepad. When the run is ready, a small card at the bottom of the screen names the agent and the project, and your typing is not interrupted. **Open** leads to that terminal. Then ask Kee for something that takes a minute and go back to the editor: the card names Kee, and **Open** leads to the chat. Ask Claude Code in the first terminal to ask you a question, and go back to the editor: the card now says that it needs you, and **Later** puts it away.
5. **Restart.** Open one more Claude Code terminal, so that there are three, and choose **Quit Keebye** in the Keebye menu. It asks first. Open Keebye and the Factory again. It says **3 runs were open**, and nothing starts by itself. **Continue** opens one of them in the same conversation. **Remove** takes another one off the list. The chat with Kee is there with everything that was said, and for a new chat the list of folders still has the one without Git.
6. **Sign out.** Choose your name at the bottom of the sidebar, then **Sign out**. It asks once more. The sign-in window opens, and holding the key only brings **Sign in to dictate** in the pill. Sign in again: history, dictionary, shortcut and the chat with Kee are as before, and the run that was left on the list is gone.

## The table

Fill in the version and commit under **Build**, the exact system version and computer under **System**, "passed" or what went wrong under **Result**, and who checked it and when under **Name**.

| Check | Steps | Expected | Build | System | Result | Name |
| --- | --- | --- | --- | --- | --- | --- |
| Windows 10, `.exe` | On a 64-bit PC without developer tools, do the first dictation with the `.exe`. Then choose **Check for updates** in Settings. Quit Keebye and uninstall it in the Windows settings. | As above. While the feed lists no Windows build, Settings says that updates are installed by hand. After the uninstall Keebye is gone from the Start menu. | | | | |
| Windows 10, `.msi` | The same with the `.msi`, on a clean system. | The same. | | | | |
| Windows 11, `.exe` | The same with the `.exe`. | The same. | | | | |
| Windows 11, `.msi` | The same with the `.msi`, on a clean system. | The same. | | | | |
| Mac with macOS 13.4 | On Apple silicon, download the `.dmg` with a browser, so that macOS checks it like any download. Do the first dictation. Quit, open Keebye again and dictate once more. | As above, both times. macOS names the developer and does not call the app damaged. | | | | |
| Mac with the current macOS | The same. Then turn on **Reduce motion** in the system settings, open every section of Keebye with the keyboard alone and close the window again. | The same. Nothing slides or grows, the pill only fades, the focus is always visible, and no step needs the mouse. | | | | |
| Mac before 13.4 | Try to open the app on macOS 13.3 or older. | macOS says which version Keebye needs. Keebye does not start and stop without a word. | | | | |
| Two displays, Mac | Connect two displays with different scaling. Move the Keebye window to the second one, open the terminals and go back. Dictate into a text on each display. Make the other display the main one and dictate again. Then unplug the second display while the window is on it. | The window grows and shrinks on the display where it is, completely visible. The words go to the right text. The recording pill is at the bottom of the main display, after the change as well. After unplugging, the window can still be reached. | | | | |
| Two displays, Windows | The same with 100% and 150% scaling. | The same. | | | | |
| First dictation offline | On a new account, sign in and download the model in setup, then quit Keebye before you dictate. Turn off every network connection, open Keebye and dictate the sentence. | The sentence appears. Keebye asks for no sign-in and downloads nothing. | | | | |
| Interrupted download | On a new account, turn the network off in the middle of the download and wait about a minute. Read the message, turn the network on and choose **Try again**. | The page says that the download stopped and what to do. Trying again goes on from where it stopped, and the first dictation works. | | | | |
| The Factory, Mac | Do the steps of the section above. | As written there. | | | | |
| The Factory, Windows | The same, in PowerShell where a step names a command. Then choose **Shell** under **New terminal**. | The same. PowerShell opens in the project folder. | | | | |
| Older agents | Write the versions that `claude --version` and `codex --version` print under **System**. For 0.3.0 the options of a chat were compared with the help of 2.1.357 and 0.179.0, and no oldest version is known. If you have a computer with an older one, send Kee a message there with each agent. | Kee answers, or the chat says that this agent is too old for Keebye, with a button that leads to its update. If a version works or does not, write it down here and in [the guide](kee.md#before-the-first-message). | | | | |
| Real usage limit | Needs Pro and an agent account whose limit you may use up. Open an agent terminal in a test project, turn on **Keep going at the usage limit** and give it work until it reaches the limit. Leave it alone until after the reset. | The terminal says when it goes on. About a minute after the reset the agent continues in the same conversation, once. Keebye answers no menu and no permission question. | | | | |
| Upgrade from 0.2.0, Mac | See below. | See below. | | | | |
| Upgrade from 0.2.0, Windows | See below. | See below. | | | | |

## Upgrade from 0.2.0

Use a test account of the operating system, never your own.

1. Install 0.2.0. Choose another shortcut, add two dictionary entries and dictate three made-up sentences. On an account with Pro, choose Canary.
2. Quit Keebye and copy its data folder, `~/Library/Application Support/com.keebye.app` or `%APPDATA%\com.keebye.app`, to another place.
3. Install the new build over the old one and open it. For the Canary part, use an account that has gone back to Free.

Expected: the three sentences are in History, and the shortcut and both dictionary entries still work. Setup does not start again. Without Pro, dictation uses Parakeet and the Canary choice stays saved for later.

Do not open the upgraded data with 0.2.0 again. To go back in a test, delete the data folder first and put the copy in its place.

## Publishing

Version 0.2.0 looks at the update feed each time it starts, installs what it finds without asking and restarts. Newer versions look when they start and then once a day, show what they find in the Keebye menu and on **Settings**, and leave the installing to the person. Version 0.2.0 also runs on macOS 11 to 13.3, where newer versions do not open. The feed cannot tell these Macs apart. So decide before you publish what these Macs should get, and write the decision down with the release. One way is to give newer versions a feed of their own and leave the old one as it is.

1. Publish the notes first ([those for 0.3.0](release-notes-0.3.0.md)). They and the text in `latest.json` say which systems the release needs. For example: "Needs a Mac with Apple silicon and macOS 13.4 or later, or 64-bit Windows 10 or 11. On an older macOS, stay on 0.2.0."
2. Create the release `v0.3.0` in `aiescu/keebye-releases` with all files, and mark it as a **pre-release**. Installed apps read `latest.json` from the release that GitHub calls the latest, and a pre-release never is. So nothing reaches them yet. A normal release would start the update everywhere at once.
3. Download each file again from that release and compare the hashes. Open `releases/latest` in the browser: it still shows the previous version.
4. When every line of the table is filled in, take the mark away and make the release the latest. From this moment 0.2.0 updates itself at its next start, and newer versions show the update the next time they look. The website comes after this step, because its deployment refuses a pre-release.

If something is wrong after that, make the previous release the latest again and take the download links down. Then publish a corrected build with a higher version. Never replace a published file under the same version.
