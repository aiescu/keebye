# Release checks

Some things about a release can only be seen by a person at a real computer. This page lists them. Copy the table for each release, fill in one line for each check and publish only when no field is empty and no check has failed.

## Before the checks

1. Build from one exact commit and write its whole number down.
2. A maintainer starts the [Windows job](../.github/workflows/windows-client.yml) by hand under **Actions**, **Windows client checks**, **Run workflow**, and enters that number. The job tests and builds, but it signs and publishes nothing. Save its log and the hashes from its summary. The hashes belong to its own unsigned installers. A build made elsewhere or signed later has other hashes.
3. Put exactly the files of the release into one folder and run `node scripts/check-release.mjs path/to/folder` on a Mac. It compares the version in the code, in the files and in the update feed with the last release, and it checks the signature of the update. It cannot read the version inside an `.msi`: compare that hash with the one `scripts/build-windows.ps1` printed when it built the file. Keep the list of hashes.
4. Use these files for every check below. Compare the hash first, with `shasum -a 256 <file>` on a Mac or `Get-FileHash <file>` in PowerShell. If a file changes, its checks start again.

Use a new user account of the operating system or a clean virtual machine, so that no model and no settings are there yet. Another build on the same account shares its downloaded models. Dictate made-up sentences and keep recordings, names and account details out of the notes.

## The first dictation

Several checks use these steps.

1. Copy the word "before" somewhere, so that it is on the clipboard.
2. Install Keebye as a new user would and open it with a double click.
3. Sign in. The browser has to lead back to Keebye.
4. Go through setup. Allow what the system asks for, press the key where setup asks for it and read the practice sentence. The speech model downloads meanwhile.
5. Stay on the last page of setup. Open an empty document in TextEdit or Notepad. Hold the key, say "The quick brown fox jumps over the lazy dog" and release it.
6. Paste once by hand.

Expected: Keebye opens without an error about a missing or damaged file. The sentence appears once at the cursor, and the last page of setup says that it arrived in TextEdit or Notepad. The paste by hand gives "before".

## The table

Fill in the version and commit under **Build**, the exact system version and computer under **System**, "passed" or what went wrong under **Result**, and who checked it and when under **Name**.

| Check | Steps | Expected | Build | System | Result | Name |
| --- | --- | --- | --- | --- | --- | --- |
| Windows 10, `.exe` | On a 64-bit PC without developer tools, do the first dictation with the `.exe`. Then choose **Check for updates** in Settings. Quit Keebye and uninstall it in the Windows settings. | As above. While the feed lists no Windows build, Settings says that updates are installed by hand. After the uninstall Keebye is gone from the Start menu. | | | | |
| Windows 10, `.msi` | The same with the `.msi`, on a clean system. | The same. | | | | |
| Windows 11, `.exe` | The same with the `.exe`. | The same. | | | | |
| Windows 11, `.msi` | The same with the `.msi`, on a clean system. | The same. | | | | |
| Mac with macOS 13.4 | On Apple silicon, download the `.dmg` with a browser, so that macOS checks it like any download. Do the first dictation. Quit, open Keebye again and dictate once more. | As above, both times. macOS names the developer and does not call the app damaged. | | | | |
| Mac with the current macOS | The same. Then turn on **Reduce motion** in the system settings, open every section of Keebye with the keyboard alone and close the window again. | The same. Nothing slides or grows, the focus is always visible, and no step needs the mouse. | | | | |
| Mac before 13.4 | Try to open the app on macOS 13.3 or older. | macOS says which version Keebye needs. Keebye does not start and stop without a word. | | | | |
| Two displays, Mac | Connect two displays with different scaling. Move the Keebye window to the second one, open the terminals and go back. Dictate into a text on each display. Then unplug the second display while the window is on it. | The window grows and shrinks on the display where it is, completely visible. The words go to the right text. The recording pill is at the bottom of the main display. After unplugging, the window can still be reached. | | | | |
| Two displays, Windows | The same with 100% and 150% scaling. | The same. | | | | |
| First dictation offline | On a new account, sign in and download the model in setup, then quit Keebye before you dictate. Turn off every network connection, open Keebye and dictate the sentence. | The sentence appears. Keebye asks for no sign-in and downloads nothing. | | | | |
| Interrupted download | On a new account, turn the network off in the middle of the download and wait about a minute. Read the message, turn the network on and choose **Try again**. | The page says that the download stopped and what to do. Trying again goes on from where it stopped, and the first dictation works. | | | | |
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

Version 0.2.0 looks at the update feed each time it starts, installs what it finds without asking and restarts. It also runs on macOS 11 to 13.3, where newer versions do not open. The feed cannot tell these Macs apart. So decide before you change `latest.json` what these Macs should get, and write the decision down with the release. One way is to give newer versions a feed of their own and leave the old one as it is.

1. Publish the notes first ([those for 0.3.0](release-notes-0.3.0.md)). They and the text in `latest.json` say which systems the release needs. For example: "Needs a Mac with Apple silicon and macOS 13.4 or later, or 64-bit Windows 10 or 11. On an older macOS, stay on 0.2.0."
2. Publish the files, download each one again and compare the hashes.
3. Change `latest.json` last, when every line of the table is filled in.

If something is wrong after that, put the previous `latest.json` back and take the download links down. Then publish a corrected build with a higher version. Never replace a published file under the same version.
