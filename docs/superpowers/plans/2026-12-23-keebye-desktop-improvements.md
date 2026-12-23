# Keebye desktop improvement plan

> Follow-up to [desktop PR #2](https://github.com/aiescu/keebye/pull/2). Review snapshot [0c2f5e6](https://github.com/aiescu/keebye/tree/0c2f5e698d650c423d20c995d654ab2a3e3b6d0a) on 23 December 2026. This draft contains proposed work only. File references below refer to that snapshot.

**Goal** A new user can install the advertised release, dictate once, recover from an interruption and tell whether an agent received a prompt.

**Architecture** Keep decisions in `keebye-core`, system operations in the Tauri shell and feedback in the TypeScript windows. Preserve ordinary dictation, explicit confirmation for coding tasks and the existing permission checks of each agent.

**Stack** Rust, Tauri 2, TypeScript, xterm.js, native terminals, Vitest and platform packaging tests.

## Release decision

Hold publication until D1–D4 have evidence on the actual release candidate. Start the D5 walkthrough and D6 documentation in parallel. Resolve any first-run blocker before publishing. Finalize instructions against the tested candidate. Coordinate any edits with the author of #2. The public README work in #1 is separate. Follow [CONTRIBUTING.md](../../../CONTRIBUTING.md) for implementation proposals. Recheck the latest branch before opening a change.

| Order | Owner | Deliverable | Evidence to keep |
| --- | --- | --- | --- |
| D1 | Release engineer | Distinct version and working speech models | Release manifest, clean and cached install results |
| D2 | Desktop engineer | Accurate prompt delivery status | Rejected write and recovery tests |
| D3 | Desktop engineer | Deliberate continuation after interruptions | Session transition and permission tests |
| D4 | Platform QA | Native Mac and Windows release checks | Build IDs, OS, installer and results for each case |
| D5 | Product and desktop | Clear first run, feature access and recovery | Account and microphone walkthrough |
| D6 | Maintainer | Consistent support and release documentation | Tested upgrade guidance, accessible help |

### D1 · Make the installer version and model bundle verifiable

**Observed.** The [latest published release at review](https://github.com/aiescu/keebye-releases/releases/tag/v0.2.0) is 0.2.0. In #2, `src-tauri/tauri.conf.json` and `package.json` still say 0.2.0. The Rust shell package says 0.1.0 and `src-tauri/src/mcp_stdio.rs` reports its package version. An unchanged release number cannot distinguish an upgrade.

The default Parakeet encoder in [the base manifest](https://github.com/aiescu/keebye/blob/5a0b0fd9a2c73c0b27535c6f7870d131602bb6d0/src-tauri/src/model_fetch.rs#L297-L306) expects 652,183,999 bytes from a moving branch. On December 23 that URL advertised 636,386,400 bytes. [The pinned manifest in #2](https://github.com/aiescu/keebye/blob/0c2f5e698d650c423d20c995d654ab2a3e3b6d0a/src-tauri/src/model_fetch.rs#L306-L349) advertised the expected size. This was an HTTP metadata check. Full download, integrity and inference still require a packaged run.

- [ ] Choose a new release version greater than 0.2.0. Check the Tauri config, `package.json`, `package-lock.json`, `src-tauri/Cargo.toml`, `Cargo.lock`, bundled app, installer names and update feed. Decide whether the MCP server uses a separate version and document it if so. Keep library versions independent.
- [ ] Add a release check beside `tests/mac-version.test.ts`. Compare the candidate bundle version to the previous published tag and verify each proposed artifact belongs to the candidate. A fixture with both versions set to 0.2.0 must fail. Do not silently relabel a previous binary.
- [ ] Retain the revision pins and existing integrity checks. Run `cargo test --locked -p keebye model_fetch` and `cargo test --locked -p keebye --test model_fetch`. For a live test use `src-tauri/tests/model_download_live.rs` with `KEEBYE_FRESH_DIR` set to a new scratch path. Run `cargo test --locked -p keebye --test model_download_live -- --ignored` with the default model first. Exercise a clean model directory, a valid cached model, interrupted transfers, a server ignoring Range, a truncated file and a same-size damaged file. A bad model must remain unusable. Show a localized cause where available and a retry action in `src/onboarding.ts` and `src/settings.ts`.
- [ ] Use a fresh OS user or clean VM on each supported platform. A separate debug profile still shares downloaded models. Confirm an empty model directory without changing a real installation. Finish the default download, dictate a known sentence in a scratch editor, relaunch offline and repeat. Check the optional Parakeet and Canary variants independently. Record version, sizes, pass/fail and elapsed time. Keep recordings and personal content out of the evidence.
- [ ] If the full candidate is delayed, evaluate a small model-pin maintenance release separately. Never recommend disabling verification. Coordinate the publication of release notes, direct downloads and `latest.json` only after install tests pass.

### D2 · Recover a deferred prompt when terminal input fails

**Code finding.** [The deferred first-prompt path](https://github.com/aiescu/keebye/blob/0c2f5e698d650c423d20c995d654ab2a3e3b6d0a/src-tauri/src/factory_terminals/terminal.rs#L317-L349) advances its state, discards the result of the terminal write and can call `typing.sent()` or clear `unsent`. [The input queue](https://github.com/aiescu/keebye/blob/0c2f5e698d650c423d20c995d654ab2a3e3b6d0a/src-tauri/src/factory_terminals/pty.rs#L258-L285) can refuse input or lose its writer. A successful enqueue alone cannot prove execution. The user-visible failure frequency is unknown.

- [ ] In `src-tauri/src/factory_terminals/first_prompt.rs`, `pty_tests.rs` and `tests.rs` add deterministic tests alongside `a_first_prompt_waits_for_a_quiet_moment`. Use an in-memory writer and synthetic text. Force a rejected paste, a rejected Return after a visible paste and a program exit before delivery.
- [ ] In `terminal.rs` handle each write result before recording a successful send. Preserve a recoverable draft on refusal. If the paste succeeded and Return failed, leave the visible line for review. Avoid automatic replay after partial or uncertain delivery. Keep terminal I/O in `src/terminal-view.ts`.
- [ ] In `src/terminal-state.ts` and `src/terminal-pane.ts`, expose a keyboard-accessible “Review draft” action even for a running shell with no status label or an ended pane. Announce unsent or uncertain delivery without reading the draft aloud. Test keyboard focus, exit and restart in `tests/terminals.test.ts` and `tests/terminal-state.test.ts`. Restart alone must never resend.
- [ ] Simulate a writer failing after enqueue, including between paste and Return in a combined write. Distinguish queued, written and uncertain delivery. Surface the writer failure to the terminal state without claiming that the agent executed the prompt. Check the same outcome for automatic continuation keys in `carry_out`. Show that a failed send never produces a success entry. Run `cargo test --locked -p keebye factory_terminals` and `npm test -- tests/terminals.test.ts tests/terminal-view.test.ts`. Require exactly one accepted submission for a manual recovery and zero automatic duplicate submissions.

### D3 · Make pending and autonomous work predictable

**Verification gap.** The terminal monitor checks current eligibility in `src-tauri/src/factory_terminals.rs`. The clock pauses observation when eligibility is missing. In `factory_terminals/terminal.rs`, `give_prompt` is evaluated separately. [The terminal guide](https://github.com/aiescu/keebye/blob/0c2f5e698d650c423d20c995d654ab2a3e3b6d0a/docs/terminals.md) says automation can resume. [The launch path](https://github.com/aiescu/keebye/blob/0c2f5e698d650c423d20c995d654ab2a3e3b6d0a/src-tauri/src/factory_terminals/launch.rs#L134-L141) can pass a prompt containing whitespace up to 16 KiB as a process argument. The shell fixture in `tests.rs` exercises deferred paste. A check at paste time alone would miss the first case.

- [ ] Delay preparation after `admit_work` in a deterministic test. Try “Fix tests” as an argument and a single word or oversized input as a paste. Change the account during the delay. Revalidate the initiating account and eligibility immediately before process launch or restart, and before each deferred action. Require no new process or write after a switch and exactly one submission on same-account renewal. Check list and reattach paths for prior drafts. Document that command arguments may be visible in local process listings. Use synthetic text only.

- [ ] Use the existing fake terminal and clock in `src-tauri/src/factory_terminals/tests.rs`. Let the input line settle, then sign out, switch test accounts, lose Pro or close the project before the first send. Repeat between paste and Return. Test a normal renewal of the same session separately.
- [ ] Preserve the session identity already available in `src-tauri/src/factory_tasks.rs` through deferred actions. Recheck it when committing the action. On identity change, stop deferred submission, including a queued Return. Keep the previous draft private and require a new explicit decision from its owner. Do not replay a prior user's prompt, close an unrelated shell or treat a routine refresh as a new user.
- [ ] In `crates/keebye-core/src/autonomy.rs` cover a usage limit followed by a question, a consent prompt, a disconnect and an explicit stop. Use recorded or synthetic fixtures before any supervised provider test. Always wait for the user at a permission prompt. Record attempts separately from accepted sends. Keep automation off by default.
- [ ] Run `cargo test --locked -p keebye-core autonomy`, `cargo test --locked -p keebye factory_terminals` and `npm test -- tests/terminal-state.test.ts tests/terminals.test.ts`. Verify an interrupted session cannot generate a second billable prompt. A real provider limit remains unverified until observed with permission in ordinary use.

### D4 · Validate the actual packages and the upgrade path

**Observed.** The last Windows run cited in #2 predates the reviewed head. `.github/workflows/windows-client.yml` currently listens to pushes to a specific branch that also change that workflow file. An ordinary feature commit does not trigger it. [The live updater feed](https://github.com/aiescu/keebye-releases/releases/latest/download/latest.json) listed only `darwin-aarch64` at review.

- [ ] Reproduce the macOS failure with `cargo test --locked -p keebye --lib factory_terminals::tests::an_agent_behind_its_runtime_is_the_program_in_front -- --exact --test-threads=1`. The [test fixture](https://github.com/aiescu/keebye/blob/0c2f5e698d650c423d20c995d654ab2a3e3b6d0a/src-tauri/src/factory_terminals/tests.rs#L559-L573) copies a system binary to stand in for a nested agent. It received signal 9 in the suite and in isolation here. Confirm the helper is alive before asserting process detection. If needed, use a small test-built helper that waits for input. Keep the nested-process assertion and repeat in the full workspace. This failure alone does not establish a problem with real agents.
- [ ] Give maintainers a repeatable, manual Windows validation entry point for the exact candidate SHA. Reuse the existing read-only job without signing or publishing. Run `scripts/build-windows.ps1` and `scripts/check-windows-package.ps1 -BuildProfile release` in the GitHub-hosted Windows job. The checker requires that environment. Keep the job log and artifact hashes.
- [ ] Separately install and launch each matching MSI and EXE on clean Windows 10 and 11 x64 systems. Match the build ID and file hashes to the candidate, then record the OS and launch result for each combination. Verify runtime dependencies, clipboard restoration, hotkeys and manual update guidance.
- [ ] Check an Apple Silicon Mac at macOS 13.4 and a current macOS version. Include a release build with Xcode 27 on macOS 27 to cover the library load regression described in `Cargo.toml`. Verify cold launch, bundled speech runtime, microphone and Accessibility prompts, browser sign-in return, one and two displays, reduced motion and keyboard-only recovery. Test the distribution bundle. The local debug helper alone cannot establish release behavior.
- [ ] Validate an upgrade from 0.2.0 with synthetic history, dictionary and shortcuts. Check the transition to Free for a previous Canary selection. Verify unsupported systems receive a clear compatibility warning before installing. Confirm the Windows manual path and the Mac update check in `src-tauri/src/updater.rs` and `src/settings.ts`.
- [ ] Publish a compatibility note and recovery instructions before changing the feed. Keep a disposable pre-upgrade copy for testing. If a candidate fails, pause distribution and ship a corrected higher version. Avoid directing users to reopen a migrated profile in 0.2.0.

### D5 · Give Free and Pro users an unmistakable first success

- [ ] Compare `src-tauri/src/entitlements.rs`, `src-tauri/src/auth.rs`, `src/onboarding.ts` and `src/settings.ts`. Verify Free Parakeet, dictionary, snippets, ordinary terminal text and reviewed chat drafts. Check Pro Canary, translation, local AI cleanup, terminal mode and coding tasks separately. Keep cloud speech out of release promises while it is disabled.
- [ ] Test a denied microphone, an idle microphone waking, missing speech files and a changed insertion target. Present one actionable next step. Keep the existing warning for missing first words and require review for uncertain agent input. When History is off, verify every recovery message names a destination that actually exists.
- [ ] Test paid verification going stale, an expired subscription and reconnecting. Explain why a Pro feature is unavailable and where to refresh access. Distinguish the sign-in lifetime from the seven-day maximum cached Pro proof, which can expire sooner.
- [ ] Run `npm test -- tests/onboarding.test.ts tests/settings.test.ts tests/pill.test.ts tests/history.test.ts` and `cargo test --locked -p keebye entitlements`. Record the time from the first launch to one correct insertion and the stage at which a tester needed help. Use a manual QA record without product telemetry.

### D6 · Make the help text match the shipped behavior

- [ ] Reconcile `README.md`, `docs/WINDOWS.md`, `docs/terminals.md` and `docs/voice-tasks.md` with D1–D5. Show which features require Pro, the five-minute recording limit, Windows terminal distinctions, supported versions and the difference between hiding a window and quitting.
- [ ] Explain which data stays local and when a reviewed prompt reaches an external agent. Distinguish Keebye sign-out from OS logout. State what happens to unsent drafts, running terminals and automatic retries. Keep invitation copy in preview while `src-tauri/src/insights.rs` reports `poc: true` and zero invitations.
- [ ] Have a new tester follow only the published instructions. Confirm download, first dictation, interruption recovery and safe stop. Provide the tested version, requirements, filenames and feature matrix to the website maintainer.

## Sign-off

Use a fresh worktree at the final implementation head. Reproduce each issue before the change, commit one focused fix and repeat the focused tests. Run the full checks below. Record skipped tests, OS-specific exceptions and evidence links. Never treat a packaged Windows check as complete from a Mac compile.

```sh
npm ci
npm test
npm run build
cargo test --locked -p keebye-core
cargo test --locked --workspace --manifest-path src-tauri/Cargo.toml
git diff --check
git status -sb
```

At the review snapshot, the frontend build passed, 1,401 frontend tests passed with one skipped and 744 Rust core tests passed. The full macOS workspace rerun with three test threads had 1,573 passes, one failure (D4) and 19 ignored tests. Two other initial failures involving inherited environment and shell startup did not recur on that run. Recheck both under normal CI conditions. These checks do not exercise installed audio, real provider responses or signed distribution. Every open release check needs a named owner and a recorded result before publication.
