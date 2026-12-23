//! Dictation into one of Factory's terminals ([`factory_terminals`]).
//!
//! The pane that has the keyboard when a recording starts is pinned to it. Its
//! words go straight to that pane's program, without the clipboard and without
//! simulated keys, and only while the same pane still has the keyboard. In any
//! other case nothing is typed and the words stay in History.
//!
//! The terminals window reports which pane has the keyboard. So no window is
//! asked for its focused control here: Keebye would have to answer itself.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use keebye_core::devtext::{target_for, Context, Target};
use keebye_core::inject_plan::{plan_injection, FocusInfo, InjectPlan, Stop};
use keebye_core::voice_command::{Key, VoiceCommand};
use tauri::{AppHandle, Emitter, Manager};

use super::{lock_settings, AppInjector, CapturePermit, ReasonPayload};
use crate::factory_terminals::{self, Pane, PaneKey};
use crate::focus;
use crate::injector::InjectionOutcome;
use crate::terminal::{self, Foreground, Place, Reading};

/// History "target" for words and commands that went to a pane.
pub(super) const HISTORY_TARGET: &str = "Keebye terminal";

const NO_KEY: &str = "This terminal, its program or your access changed. No key was pressed.";

/// What dictation needs of the terminals window. The tests bring their own.
pub(super) trait Terminals {
    /// The pane that has the keyboard, while its program runs.
    fn focused(&self) -> Option<Pane>;
    /// Only its ID. That takes no search through the programs of the computer.
    fn focused_id(&self) -> Option<String>;
    /// Whether what is typed into the pane `id` now can be a password.
    fn secret(&self, id: &str) -> bool;
    fn type_words(&self, pane: &Pane, text: &str) -> bool;
    fn press(&self, pane: &Pane, key: PaneKey) -> bool;
}

impl Terminals for AppHandle {
    // Without a terminal, dictation has nothing to ask the window for.
    fn focused(&self) -> Option<Pane> {
        factory_terminals::any_running().then(|| factory_terminals::focused_pane(self))?
    }

    fn focused_id(&self) -> Option<String> {
        factory_terminals::any_running().then(|| factory_terminals::focused_id(self))?
    }

    fn secret(&self, id: &str) -> bool {
        focus::secure_input_active() || factory_terminals::hides_input(id)
    }

    fn type_words(&self, pane: &Pane, text: &str) -> bool {
        factory_terminals::type_words(self, pane, text)
    }

    fn press(&self, pane: &Pane, key: PaneKey) -> bool {
        factory_terminals::press(self, pane, key)
    }
}

/// Whether the pane with the keyboard is at a password prompt, where a press
/// is refused. The app asks this four times a second.
pub(super) fn at_password(terminals: &impl Terminals) -> bool {
    let id = terminals.focused_id();
    id.is_some_and(|id| terminals.secret(&id))
}

/// The pane one recording belongs to.
pub(super) struct Pinned {
    pub(super) pane: Pane,
    reading: Option<mpsc::Receiver<Reading>>,
    commands: bool,
}

impl Pinned {
    pub(super) fn new(pane: Pane) -> Self {
        Self {
            pane,
            reading: None,
            commands: false,
        }
    }

    /// Look up the project's names and files while the user speaks.
    pub(super) fn read(&mut self, list_files: bool, commands: bool) {
        let at = Foreground {
            process: self.pane.process.clone(),
            cwd: self.pane.cwd.clone(),
        };
        let (tx, rx) = mpsc::channel();
        // Without the thread the channel is closed, which `finish` handles.
        let _ = thread::Builder::new()
            .name("keebye-terminal".into())
            .spawn(move || tx.send(terminal::reading(at, list_files)));
        self.reading = Some(rx);
        self.commands = commands;
    }

    /// What shapes the words, and what a spoken command would go to. A lookup
    /// that takes longer than `grace` costs the file names only: which program
    /// runs here is known since the start.
    pub(super) fn finish(&mut self, grace: Duration) -> (Option<Reading>, Option<Target>) {
        let Some(reading) = self.reading.take() else {
            return (None, None);
        };
        let target = target_for(&self.pane.process);
        let reading = reading.recv_timeout(grace).unwrap_or_else(|_| Reading {
            context: Context {
                target,
                files: Vec::new(),
            },
            place: Place::default(),
        });
        (Some(reading), self.commands.then_some(target))
    }
}

/// The insertion target as the plan sees it (see [`plan_injection`]).
pub(super) fn focus_info(to: &impl Terminals, pane: &Pane) -> FocusInfo {
    FocusInfo {
        bundle_id: Some(HISTORY_TARGET.into()),
        secure_input_active: false,
        secure_field_focused: to.secret(&pane.id),
        focus_unknown: false,
        culprit: None,
    }
}

/// Type `text` into the pane pinned to this recording, if it still has the
/// keyboard. `None` when no pane is involved: the words go to the app in front.
///
/// A recording that started elsewhere never ends in a pane either. The
/// clipboard way would let a line break run a command there.
pub(super) fn insert(
    to: &impl Terminals,
    pinned: Option<Pane>,
    text: &str,
    active: impl FnOnce() -> bool,
    refused: impl FnOnce(String),
) -> Option<InjectionOutcome> {
    let now = to.focused();
    // A password prompt decides, whatever else has changed.
    let involved = || pinned.iter().chain(&now);
    let place = involved()
        .find(|pane| to.secret(&pane.id))
        .or_else(|| involved().next())?;
    match plan_injection(&focus_info(to, place), text) {
        InjectPlan::Skip => return Some(InjectionOutcome::Skipped),
        InjectPlan::Refuse { reason } => {
            refused(reason);
            return Some(InjectionOutcome::Refused);
        }
        InjectPlan::PasteWhole | InjectPlan::PasteChunked { .. } => {}
    }
    let typed = now
        .filter(|now| pinned.is_some_and(|pinned| pinned.id == now.id))
        .is_some_and(|pane| active() && to.type_words(&pane, text));
    Some(match typed {
        true => InjectionOutcome::Inserted,
        false => InjectionOutcome::Stopped(Stop::Changed),
    })
}

/// Press the key of a spoken command in the pinned pane, if it still has the
/// keyboard and runs the program the command was meant for.
pub(super) fn press(
    to: &impl Terminals,
    pinned: &Pane,
    key: Key,
    allowed: impl FnOnce() -> bool,
) -> bool {
    let key = match key {
        Key::Return => PaneKey::Return,
        Key::Escape => PaneKey::Escape,
    };
    allowed()
        && to
            .focused()
            .is_some_and(|now| now.id == pinned.id && now.process == pinned.process)
        && !to.secret(&pinned.id)
        && to.press(pinned, key)
}

impl AppInjector {
    /// [`insert`] for this recording, with the target for History.
    pub(super) fn type_in_pane(
        &self,
        pinned: Option<Pane>,
        text: &str,
        recording: CapturePermit,
    ) -> Option<(InjectionOutcome, Option<String>)> {
        let active = || recording.active(&self.app);
        let outcome = insert(&self.app, pinned, text, active, |reason| {
            self.refuse(reason);
        })?;
        Some((outcome, Some(HISTORY_TARGET.into())))
    }

    /// [`press`], as long as the same account may still use voice commands.
    pub(super) fn press_in_pane(
        &self,
        pinned: &Pane,
        command: VoiceCommand,
        recording: CapturePermit,
        translated: bool,
    ) -> InjectionOutcome {
        let pressed = press(&self.app, pinned, command.key, || {
            let auth = self.app.state::<crate::auth::AuthState>();
            // Not held while the terminals window is asked.
            let switched_on = lock_settings(&self.settings).voice_commands;
            !translated
                && switched_on
                && recording.active(&self.app)
                && auth.capabilities().agent_tools
                && auth.task_session_epoch() == Some(recording.account)
        });
        if pressed {
            return InjectionOutcome::Inserted;
        }
        self.refuse(NO_KEY.into());
        InjectionOutcome::Refused
    }

    fn refuse(&self, reason: String) {
        let _ = self.app.emit("inject-refused", ReasonPayload { reason });
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use keebye_core::devtext;
    use std::cell::{Cell, RefCell};

    /// Terminals without a window or a program. Notes what reaches them.
    #[derive(Default)]
    pub(crate) struct Fake {
        pub(crate) focused: RefCell<Option<Pane>>,
        /// IDs of the panes that hide what is typed.
        pub(crate) secret: RefCell<Vec<&'static str>>,
        pub(crate) got: RefCell<Vec<String>>,
        /// The program ended, or does not take anything any more.
        pub(crate) deaf: Cell<bool>,
        /// Somebody asked for the program in front, which takes a while.
        pub(crate) searched: Cell<bool>,
    }

    impl Terminals for Fake {
        fn focused(&self) -> Option<Pane> {
            self.searched.set(true);
            self.focused.borrow().clone()
        }
        fn focused_id(&self) -> Option<String> {
            self.focused.borrow().as_ref().map(|pane| pane.id.clone())
        }
        fn secret(&self, id: &str) -> bool {
            self.secret.borrow().contains(&id)
        }
        fn type_words(&self, pane: &Pane, text: &str) -> bool {
            self.note(format!("{}: {text}", pane.id))
        }
        fn press(&self, pane: &Pane, key: PaneKey) -> bool {
            self.note(format!("{}: [{key:?}]", pane.id))
        }
    }

    impl Fake {
        pub(crate) fn at(pane: Pane) -> Self {
            Self {
                focused: RefCell::new(Some(pane)),
                ..Self::default()
            }
        }
        fn note(&self, what: String) -> bool {
            let heard = !self.deaf.get();
            if heard {
                self.got.borrow_mut().push(what);
            }
            heard
        }
    }

    pub(crate) fn pane(id: &str, process: &str) -> Pane {
        Pane {
            id: id.into(),
            process: process.into(),
            cwd: std::env::temp_dir().join("keebye-pane-tests-no-such-folder"),
        }
    }

    /// Insert "ls -la" and return the outcome and the reason of a refusal.
    fn say(
        to: &Fake,
        pinned: Option<Pane>,
        active: bool,
    ) -> (Option<InjectionOutcome>, Option<String>) {
        let reason = Cell::new(None);
        let outcome = insert(to, pinned, "ls -la", || active, |r| reason.set(Some(r)));
        (outcome, reason.take())
    }

    const CHANGED: (Option<InjectionOutcome>, Option<String>) =
        (Some(InjectionOutcome::Stopped(Stop::Changed)), None);

    #[test]
    fn a_look_for_a_password_prompt_needs_no_search_for_the_program() {
        let to = Fake::at(pane("a", "sudo"));
        assert!(!at_password(&to));
        to.secret.replace(vec!["a"]);
        assert!(at_password(&to));
        to.focused.take();
        assert!(!at_password(&to));
        assert!(!to.searched.get());
    }

    #[test]
    fn words_go_once_and_unchanged_to_the_pane_the_recording_started_in() {
        let to = Fake::at(pane("a", "zsh"));
        assert_eq!(
            say(&to, Some(pane("a", "zsh")), true),
            (Some(InjectionOutcome::Inserted), None)
        );
        assert_eq!(*to.got.borrow(), ["a: ls -la"]);

        // The pane's program may change meanwhile. The words run nothing.
        to.focused.replace(Some(pane("a", "claude")));
        assert_eq!(
            say(&to, Some(pane("a", "zsh")), true).0,
            Some(InjectionOutcome::Inserted)
        );
        let prose = insert(&to, Some(pane("a", "claude")), "Fix it. ", || true, |_| {});
        assert_eq!(prose, Some(InjectionOutcome::Inserted));
        assert_eq!(*to.got.borrow(), ["a: ls -la", "a: ls -la", "a: Fix it. "]);
    }

    #[test]
    fn without_a_pane_the_words_take_their_usual_way() {
        let to = Fake::default();
        assert_eq!(say(&to, None, true), (None, None));
        assert!(to.got.borrow().is_empty());
    }

    #[test]
    fn words_never_reach_another_pane_or_a_pane_that_lost_the_keyboard() {
        for (pinned, now) in [
            // The person clicked into the pane beside it.
            (Some("a"), Some("b")),
            // Another app, another window or another field, or the program ended.
            (Some("a"), None),
            // The recording started in another app.
            (None, Some("b")),
        ] {
            let to = Fake::default();
            to.focused.replace(now.map(|id| pane(id, "zsh")));
            let pinned = pinned.map(|id| pane(id, "zsh"));
            assert_eq!(say(&to, pinned, true), CHANGED);
            assert!(to.got.borrow().is_empty());
        }
    }

    #[test]
    fn a_cancelled_recording_or_a_program_that_has_gone_takes_no_words() {
        let to = Fake::at(pane("a", "zsh"));
        assert_eq!(say(&to, Some(pane("a", "zsh")), false), CHANGED);
        to.deaf.set(true);
        assert_eq!(say(&to, Some(pane("a", "zsh")), true), CHANGED);
        assert!(to.got.borrow().is_empty());
    }

    #[test]
    fn a_password_prompt_refuses_the_words_even_after_a_change_of_pane() {
        for (secret, now) in [("a", Some("a")), ("a", Some("b")), ("b", Some("b"))] {
            let to = Fake::default();
            to.focused.replace(now.map(|id| pane(id, "sudo")));
            to.secret.replace(vec![secret]);
            let (outcome, reason) = say(&to, Some(pane("a", "sudo")), true);
            // Refused words are never saved (`record_session_history`).
            assert_eq!(outcome, Some(InjectionOutcome::Refused));
            assert!(reason.is_some_and(|r| r.contains("password")));
            assert!(to.got.borrow().is_empty());
        }
    }

    #[test]
    fn nothing_said_types_nothing() {
        let to = Fake::at(pane("a", "zsh"));
        let outcome = insert(&to, Some(pane("a", "zsh")), " \n", || true, |_| {});
        assert_eq!(outcome, Some(InjectionOutcome::Skipped));
        assert!(to.got.borrow().is_empty());
    }

    #[test]
    fn a_command_presses_its_key_in_the_program_it_was_meant_for() {
        let to = Fake::at(pane("a", "claude"));
        // Changing folders does not make it another program.
        let mut pinned = pane("a", "claude");
        pinned.cwd = "/elsewhere".into();
        assert!(press(&to, &pinned, Key::Return, || true));
        assert!(press(&to, &pinned, Key::Escape, || true));
        assert_eq!(*to.got.borrow(), ["a: [Return]", "a: [Escape]"]);
    }

    #[test]
    fn a_command_presses_nothing_once_anything_changed() {
        let pinned = pane("a", "claude");
        for now in [
            // Claude Code has quit: Return would run what the shell holds.
            Some(pane("a", "zsh")),
            Some(pane("b", "claude")),
            None,
        ] {
            let to = Fake::default();
            to.focused.replace(now);
            assert!(!press(&to, &pinned, Key::Return, || true));
            assert!(to.got.borrow().is_empty());
        }
        let to = Fake::at(pinned.clone());
        assert!(!press(&to, &pinned, Key::Return, || false));
        to.secret.replace(vec!["a"]);
        assert!(!press(&to, &pinned, Key::Return, || true));
        assert!(to.got.borrow().is_empty());
        to.secret.take();
        to.deaf.set(true);
        assert!(!press(&to, &pinned, Key::Return, || true));
    }

    /// What a pane running `process` makes of the words.
    fn shaped(process: &str) -> (String, bool, Option<Target>) {
        let mut pinned = Pinned::new(pane("a", process));
        pinned.read(true, true);
        let (reading, target) = pinned.finish(Duration::from_secs(20));
        let context = reading.expect("a pane is always read").context;
        let (text, prose) = devtext::apply("Git push dash dash force.", &context);
        (text, prose, target)
    }

    #[test]
    fn a_shell_gets_commands_and_an_agent_gets_sentences() {
        for shell in ["zsh", "-zsh", "bash", "fish", "powershell", "pwsh", "cmd"] {
            let command = ("git push --force".to_string(), false, Some(Target::Shell));
            assert_eq!(shaped(shell), command, "{shell}");
        }
        let said = "Git push dash dash force.".to_string();
        for agent in ["claude", "codex"] {
            let sentence = (said.clone(), true, Some(Target::Agent));
            assert_eq!(shaped(agent), sentence, "{agent}");
        }
        assert_eq!(shaped("vim"), (said, true, Some(Target::Other)));
    }

    #[test]
    fn a_slow_lookup_costs_file_names_but_never_the_kind_of_program() {
        let (_never_answers, reading) = mpsc::channel();
        let mut pinned = Pinned {
            reading: Some(reading),
            commands: true,
            pane: pane("a", "zsh"),
        };
        let (reading, target) = pinned.finish(Duration::ZERO);
        let context = reading.expect("known without the lookup").context;
        assert_eq!((context.target, context.files.len()), (Target::Shell, 0));
        assert_eq!(target, Some(Target::Shell));
    }

    #[test]
    fn with_the_switches_off_a_pane_gets_plain_words() {
        let mut pinned = Pinned::new(pane("a", "zsh"));
        let (reading, target) = pinned.finish(Duration::ZERO);
        assert!(reading.is_none() && target.is_none());
        // Terminal mode without voice commands.
        pinned.read(true, false);
        let (reading, target) = pinned.finish(Duration::from_secs(20));
        assert!(reading.is_some() && target.is_none());
    }
}
