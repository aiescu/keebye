# Security

Keebye reads the microphone, watches a hotkey and types into other apps, so
security reports are taken seriously.

## Reporting a problem

Do not open a public issue. Use **Report a vulnerability** on the repository's
[Security tab](https://github.com/aiescu/keebye/security/advisories/new), which
sends the report privately to the maintainers.

Include the Keebye version, your OS version, and the steps to reproduce.

## What is in scope

- Audio or dictated text leaving the computer when it should not.
- Another local process or a web page reaching Keebye's local agent routes.
- Text typed into a field Keebye should refuse (password fields on a Mac).
- Reading the encrypted history or the stored session without the user's OS account.
- Problems in release signing or the update feed.
