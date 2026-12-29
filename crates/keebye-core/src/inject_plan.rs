//! Pure decision layer for text insertion.
//!
//! Given the frontmost app and the secure-input state (gathered natively in
//! `src-tauri`), decide *how* to insert a transcript without touching any
//! system state here. The native orchestrator (`injector.rs`) executes the
//! returned [`InjectPlan`]. Keeping the decision pure makes every rule
//! unit-testable and free of platform glue.

use std::time::{Duration, Instant};

/// Snapshot of the insertion target: what app it is and whether the context is
/// secure (password field / secure keyboard entry).
#[derive(Debug, Clone, PartialEq)]
pub struct FocusInfo {
    /// Bundle id of the app the words go to, when known.
    pub bundle_id: Option<String>,
    /// `IsSecureEventInputEnabled()` — some app has locked the event stream.
    pub secure_input_active: bool,
    /// The focused UI element is an `AXSecureTextField` (password field).
    pub secure_field_focused: bool,
    /// Windows only: no control had the focus, or it moved during the check.
    /// The cursor can be in a password field.
    pub focus_unknown: bool,
    /// App holding secure input (from the window-server session dict), when
    /// resolvable. A hint used only to name the culprit in the refusal reason.
    pub culprit: Option<String>,
}

impl FocusInfo {
    /// The same for a draft or an answer to an agent. The words do not go to the
    /// cursor, so no field needs to have it. A known password field still refuses.
    pub fn away_from_the_cursor(self) -> Self {
        Self {
            focus_unknown: false,
            ..self
        }
    }
}

/// What Accessibility says about the control that has the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focused {
    /// The process it belongs to.
    In(i32),
    /// There is none, or the question was refused.
    Unknown,
    /// The app did not answer in time.
    Silent,
}

/// How long an insertion into the front app goes on before the focus is asked
/// for again. Asking at every step would slow down a busy app.
const ASK_AGAIN: Duration = Duration::from_millis(100);

/// The process that gets the words, pinned for one insertion.
///
/// A floating panel such as Spotlight or Raycast takes the keyboard without
/// becoming the front app. The words belong in the panel, not behind it.
#[derive(Debug)]
pub struct Recipient {
    front: Option<i32>,
    pid: Option<i32>,
    own: i32,
}

impl Recipient {
    /// `is_panel` says whether the process that has the keyboard is a floating
    /// panel (see [`is_panel`]). If it is not, the words go to the front app.
    pub fn pin(
        front: Option<i32>,
        focused: Focused,
        own: i32,
        is_panel: impl FnOnce(i32) -> bool,
    ) -> Self {
        let pid = keyboard_owner(front, focused, own, is_panel);
        Self { front, pid, own }
    }

    pub fn pid(&self) -> Option<i32> {
        self.pid
    }

    /// Whether the rest of the words may still go there: the same app is in
    /// front, and no panel has opened or closed since. `asked` is the time
    /// since the focus was last asked for.
    pub fn unchanged(
        &self,
        front: Option<i32>,
        asked: Duration,
        focused: impl FnOnce() -> Focused,
        is_panel: impl FnOnce(i32) -> bool,
    ) -> bool {
        if front != self.front {
            return false;
        }
        // Keebye would answer itself on the asking thread, which its windows
        // are not made for. A panel can close at any step, so always ask.
        if self.pid == Some(self.own) || (self.pid == front && asked < ASK_AGAIN) {
            return true;
        }
        match focused() {
            // Only busy. Keys are bound to `pid`: none can reach another app.
            Focused::Silent => true,
            now => {
                let known = |pid| Some(pid) == self.pid || is_panel(pid);
                keyboard_owner(front, now, self.own, known) == self.pid
            }
        }
    }
}

fn keyboard_owner(
    front: Option<i32>,
    focused: Focused,
    own: i32,
    is_panel: impl FnOnce(i32) -> bool,
) -> Option<i32> {
    match focused {
        Focused::In(pid) if pid > 0 && pid != own && Some(pid) != front && is_panel(pid) => {
            Some(pid)
        }
        _ => front,
    }
}

/// Whether `pid`, which has the keyboard, is a floating panel above the front
/// app. Only an app can be one. A helper process draws a web page or the Save
/// panel in a window of the front app, which hands the keys on itself. An app
/// can lend it a control in the same way, so `front_says` asks the front app
/// for its own. No answer does not rule out a panel: above an app that hangs,
/// it has the keyboard all the same.
pub fn is_panel(pid: i32, is_app: bool, front_says: impl FnOnce() -> Focused) -> bool {
    is_app && front_says() != Focused::In(pid)
}

/// Why an insertion that had started must stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// Another app, another clipboard, or a cancelled recording.
    Changed,
    /// A password field or secure input came up. The words must not be saved,
    /// shown or copied.
    SecureInput,
}

impl Stop {
    /// What to tell the user. `saved` means the words are in History now.
    pub fn message(self, saved: bool) -> &'static str {
        match self {
            Stop::Changed if saved => "The app or clipboard changed. Your words are in History.",
            Stop::Changed => {
                "The app or clipboard changed. Click where the text belongs and dictate again."
            }
            Stop::SecureInput => "Secure input is on. Leave the password field and try again.",
        }
    }
}

/// What to tell the user when the text could not be put in. `saved` means the
/// words are in History now.
pub fn not_inserted(saved: bool) -> &'static str {
    if saved {
        "Could not insert text. Your words are in History."
    } else {
        "Could not insert text. Check clipboard access and try again."
    }
}

/// Checked between the steps of an insertion. Secure input decides, whatever
/// else has changed: a password prompt can bring its own app to the front.
pub fn may_continue(same_target: bool, secure_input: bool) -> Result<(), Stop> {
    if secure_input {
        Err(Stop::SecureInput)
    } else if same_target {
        Ok(())
    } else {
        Err(Stop::Changed)
    }
}

/// How the orchestrator should insert the transcript.
#[derive(Debug, Clone, PartialEq)]
pub enum InjectPlan {
    /// Empty/whitespace text: silent no-op. No clipboard write.
    Skip,
    /// Secure context: refuse. No clipboard write. `reason` names the culprit
    /// app when known.
    Refuse { reason: String },
    /// Paste the whole transcript in one shot.
    PasteWhole,
    /// CLI-safe chunked paste for terminals (some drop large single pastes).
    PasteChunked { max_chunk: usize },
}

/// A terminal emulator Keebye recognises: its id and the name people know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalApp {
    /// macOS bundle id, or Windows process exe name (see
    /// `focus::frontmost_bundle_id`, which returns an exe name like
    /// `"WindowsTerminal.exe"` on Windows).
    pub id: &'static str,
    pub name: &'static str,
    /// Whether `id` is a Windows exe name rather than a macOS bundle id.
    pub windows: bool,
}

/// Terminal emulators: they get chunked pasting, and terminal mode reads what
/// runs in them. The one list both decisions, and the "Works with" panel,
/// are made from.
pub const TERMINAL_APPS: &[TerminalApp] = &[
    // macOS bundle ids.
    TerminalApp {
        id: "com.apple.Terminal",
        name: "Terminal",
        windows: false,
    },
    TerminalApp {
        id: "com.googlecode.iterm2",
        name: "iTerm2",
        windows: false,
    },
    TerminalApp {
        id: "dev.warp.Warp-Stable",
        name: "Warp",
        windows: false,
    },
    TerminalApp {
        id: "com.github.wez.wezterm",
        name: "WezTerm",
        windows: false,
    },
    TerminalApp {
        id: "net.kovidgoyal.kitty",
        name: "kitty",
        windows: false,
    },
    TerminalApp {
        id: "com.mitchellh.ghostty",
        name: "Ghostty",
        windows: false,
    },
    TerminalApp {
        id: "org.alacritty",
        name: "Alacritty",
        windows: false,
    },
    // Windows process exe names.
    TerminalApp {
        id: "WindowsTerminal.exe",
        name: "Windows Terminal",
        windows: true,
    },
    TerminalApp {
        id: "cmd.exe",
        name: "Command Prompt",
        windows: true,
    },
    TerminalApp {
        id: "powershell.exe",
        name: "Windows PowerShell",
        windows: true,
    },
    TerminalApp {
        id: "pwsh.exe",
        name: "PowerShell",
        windows: true,
    },
];

/// Whether `bundle_id` (macOS bundle id / Windows exe name) is a terminal
/// emulator.
pub fn is_terminal(bundle_id: &str) -> bool {
    TERMINAL_APPS.iter().any(|t| t.id == bundle_id)
}

/// The names of the terminal apps recognised on one platform, in list order.
pub fn terminal_names(windows: bool) -> Vec<&'static str> {
    TERMINAL_APPS
        .iter()
        .filter(|t| t.windows == windows)
        .map(|t| t.name)
        .collect()
}

/// Max bytes per paste chunk for terminals.
const TERMINAL_MAX_CHUNK: usize = 2000;

/// Decide how to insert `text` into `target`. Pure; see module docs.
pub fn plan_injection(target: &FocusInfo, text: &str) -> InjectPlan {
    if text.trim().is_empty() {
        return InjectPlan::Skip;
    }

    if target.secure_input_active || target.secure_field_focused || target.focus_unknown {
        let reason = match &target.culprit {
            Some(app) => format!("Secure input is active ({app}). Dictation is blocked."),
            None if target.focus_unknown => {
                "Keebye couldn't tell which field has the cursor. Click into it and dictate again."
                    .to_string()
            }
            None => "A password field is focused. Dictation is blocked.".to_string(),
        };
        return InjectPlan::Refuse { reason };
    }

    let is_terminal = target.bundle_id.as_deref().is_some_and(is_terminal);
    if is_terminal {
        return InjectPlan::PasteChunked {
            max_chunk: TERMINAL_MAX_CHUNK,
        };
    }

    InjectPlan::PasteWhole
}

/// Whether `text` can be typed in place of a paste. A line break or a tab is a
/// key of its own then, which can send a message or leave the field.
pub fn safe_to_type(text: &str) -> bool {
    !text.contains(['\n', '\r', '\t'])
}

/// One step of typing a text on Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keystroke<'a> {
    /// Characters, whatever the keyboard layout.
    Text(&'a str),
    Enter,
    Tab,
}

/// The first step that types `text`, and the text after it. A line break or a
/// tab is one key and not a character as well, or programs would act on it twice.
pub fn next_keystroke(text: &str) -> Option<(Keystroke<'_>, &str)> {
    let at = text.find(['\n', '\r', '\t']).unwrap_or(text.len());
    if at > 0 {
        let (before, rest) = text.split_at(at);
        return Some((Keystroke::Text(before), rest));
    }
    if let Some(rest) = text.strip_prefix('\t') {
        return Some((Keystroke::Tab, rest));
    }
    let rest = text
        .strip_prefix("\r\n")
        .or_else(|| text.strip_prefix(['\n', '\r']))?;
    Some((Keystroke::Enter, rest))
}

/// How long an insertion on Windows waits for keys that the user still holds.
const HELD_KEYS_LIMIT: Duration = Duration::from_secs(1);
/// How often it looks meanwhile.
const HELD_KEYS_LOOK: Duration = Duration::from_millis(10);

/// Wait while `held` says that Shift, Ctrl, Alt or a Windows key is down, which
/// is normally not at all. Windows adds such a key to the ones Keebye sends.
/// With Alt down, Ctrl+V is another shortcut, and the words are lost although
/// the paste seems to have worked. Returns whether it had to wait. What was
/// looked at before is out of date then, and a key can still be down.
pub fn wait_for_release(
    mut held: impl FnMut() -> bool,
    now: impl Fn() -> Instant,
    mut pause: impl FnMut(Duration),
) -> bool {
    if !held() {
        return false;
    }
    let start = now();
    while now().duration_since(start) < HELD_KEYS_LIMIT {
        pause(HELD_KEYS_LOOK);
        if !held() {
            break;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn keystrokes(mut text: &str) -> Vec<Keystroke<'_>> {
        std::iter::from_fn(|| {
            let (step, rest) = next_keystroke(text)?;
            text = rest;
            Some(step)
        })
        .collect()
    }

    #[test]
    fn a_line_break_or_a_tab_is_typed_as_one_key() {
        use Keystroke::{Enter, Tab, Text};
        assert_eq!(keystrokes("a\nb"), [Text("a"), Enter, Text("b")]);
        assert_eq!(
            keystrokes("a\r\nb\rc"),
            [Text("a"), Enter, Text("b"), Enter, Text("c")]
        );
        assert_eq!(
            keystrokes("Iași\t🎙\n\n"),
            [Text("Iași"), Tab, Text("🎙"), Enter, Enter]
        );
        assert_eq!(keystrokes("one line."), [Text("one line.")]);
        assert_eq!(keystrokes(""), []);
    }

    #[test]
    fn each_key_leaves_exactly_the_text_that_is_still_to_come() {
        let mut text = "one\r\n\ttwo";
        for rest in ["\r\n\ttwo", "\ttwo", "two", ""] {
            text = next_keystroke(text).unwrap().1;
            assert_eq!(text, rest);
        }
        assert_eq!(next_keystroke(text), None);
    }

    /// Wait for a key that is up again after `looks` looks. Every pause ends
    /// `late`, as on a busy PC. Returns the answer and the time it took.
    fn wait(looks: usize, late: Duration) -> (bool, Duration) {
        let start = Instant::now();
        let now = Cell::new(start);
        let mut left = looks;
        let waited = wait_for_release(
            || {
                let held = left > 0;
                left = left.saturating_sub(1);
                held
            },
            || now.get(),
            |pause| now.set(now.get() + pause + late),
        );
        (waited, now.get() - start)
    }

    #[test]
    fn an_insertion_waits_until_the_user_lets_go_of_the_shortcut() {
        assert_eq!(wait(0, Duration::ZERO), (false, Duration::ZERO));
        assert_eq!(wait(3, Duration::ZERO), (true, Duration::from_millis(30)));
    }

    #[test]
    fn a_key_that_stays_down_delays_an_insertion_by_one_second() {
        let second = Duration::from_secs(1);
        assert_eq!(wait(usize::MAX, Duration::ZERO), (true, second));
        // The clock counts and not the number of looks.
        let late = Duration::from_millis(90);
        assert_eq!(wait(usize::MAX, late), (true, second));
    }

    #[test]
    fn only_a_single_line_is_typed_in_place_of_a_paste() {
        assert!(safe_to_type("Ne vedem mâine la 10. 🎙"));
        for text in ["Best wishes,\nAna", "a\r\nb", "a\rb", "name\tcity", "end\n"] {
            assert!(!safe_to_type(text), "{text:?}");
        }
    }

    #[test]
    fn every_listed_terminal_is_recognised_and_named_per_platform() {
        for t in TERMINAL_APPS {
            assert!(is_terminal(t.id), "{}", t.id);
            assert!(!t.name.is_empty());
        }
        // The released Warp has this id and not "dev.warp.Warp".
        assert!(is_terminal("dev.warp.Warp-Stable"));
        let mac = terminal_names(false);
        assert!(mac.contains(&"iTerm2") && mac.contains(&"Ghostty"));
        assert!(!mac.contains(&"Windows Terminal"));
        assert!(terminal_names(true).contains(&"Windows Terminal"));
        assert!(!is_terminal("com.apple.TextEdit"));
    }

    const FRONT: i32 = 73;
    const PANEL: i32 = 90;
    const KEEBYE: i32 = 5;

    fn pin(focused: Focused) -> Recipient {
        Recipient::pin(Some(FRONT), focused, KEEBYE, |pid| pid == PANEL)
    }

    fn still(to: &Recipient, focused: Focused) -> bool {
        to.unchanged(Some(FRONT), ASK_AGAIN, || focused, |pid| pid == PANEL)
    }

    #[test]
    fn a_floating_panel_gets_the_words_instead_of_the_app_behind_it() {
        assert_eq!(pin(Focused::In(PANEL)).pid(), Some(PANEL));
        // The Finder can be gone while Spotlight is open.
        let alone = Recipient::pin(None, Focused::In(PANEL), KEEBYE, |_| true);
        assert_eq!(alone.pid(), Some(PANEL));
    }

    #[test]
    fn any_doubt_about_the_keyboard_keeps_the_front_app() {
        for focused in [
            Focused::Unknown,
            Focused::Silent,
            Focused::In(FRONT),
            Focused::In(KEEBYE),
            Focused::In(0),
            Focused::In(-1),
        ] {
            let ask = |pid| panic!("{pid} needs no second question");
            let to = Recipient::pin(Some(FRONT), focused, KEEBYE, ask);
            assert_eq!(to.pid(), Some(FRONT), "{focused:?}");
        }
        // It has ended, or the front app only shows its control.
        assert_eq!(pin(Focused::In(91)).pid(), Some(FRONT));
        let nothing = Recipient::pin(None, Focused::Unknown, KEEBYE, |_| true);
        assert_eq!(nothing.pid(), None);
    }

    #[test]
    fn an_insertion_stops_when_a_panel_closes_opens_or_changes() {
        let panel = pin(Focused::In(PANEL));
        assert!(still(&panel, Focused::In(PANEL)));
        assert!(!still(&panel, Focused::In(FRONT)));
        assert!(!still(&panel, Focused::Unknown));
        let other = || Focused::In(92);
        assert!(!panel.unchanged(Some(FRONT), ASK_AGAIN, other, |_| true));

        let app = pin(Focused::In(FRONT));
        assert!(still(&app, Focused::In(FRONT)));
        assert!(still(&app, Focused::Unknown));
        // Another control of the same window, drawn by a helper process.
        assert!(still(&app, Focused::In(91)));
        assert!(!still(&app, Focused::In(PANEL)));

        for to in [panel, app] {
            let never = || panic!("the app in front has changed already");
            assert!(!to.unchanged(Some(74), ASK_AGAIN, never, |_| true));
            // No answer in time says nothing about the panel or the app.
            assert!(still(&to, Focused::Silent));
        }
    }

    const HELPER: i32 = 91;

    #[test]
    fn a_helper_process_never_gets_the_words_and_never_stops_them() {
        for front_says in [
            Focused::In(HELPER),
            Focused::In(FRONT),
            Focused::In(PANEL),
            Focused::Unknown,
            Focused::Silent,
        ] {
            let judge = |pid| is_panel(pid, false, || front_says);
            let page = Recipient::pin(Some(FRONT), Focused::In(HELPER), KEEBYE, judge);
            assert_eq!(page.pid(), Some(FRONT), "{front_says:?}");
            let app = pin(Focused::In(FRONT));
            for to in [page, app] {
                let page = || Focused::In(HELPER);
                let goes_on = to.unchanged(Some(FRONT), ASK_AGAIN, page, judge);
                assert!(goes_on, "{front_says:?}");
            }
        }
    }

    #[test]
    fn a_floating_panel_gets_the_words_even_above_an_app_that_hangs() {
        let open = || Focused::In(PANEL);
        for front_says in [
            Focused::In(FRONT),
            Focused::In(HELPER),
            Focused::Unknown,
            Focused::Silent,
        ] {
            let judge = |pid| is_panel(pid, true, || front_says);
            let panel = Recipient::pin(Some(FRONT), open(), KEEBYE, judge);
            assert_eq!(panel.pid(), Some(PANEL), "{front_says:?}");
            assert!(panel.unchanged(Some(FRONT), ASK_AGAIN, open, judge));
            // It opened after the words had started for the app behind it.
            let app = pin(Focused::In(FRONT));
            let goes_on = app.unchanged(Some(FRONT), ASK_AGAIN, open, judge);
            assert!(!goes_on, "{front_says:?}");
        }
        // An app can also lend a control to a window of the front app.
        let judge = |pid| is_panel(pid, true, || Focused::In(pid));
        let app = Recipient::pin(Some(FRONT), open(), KEEBYE, judge);
        assert_eq!(app.pid(), Some(FRONT));
        assert!(app.unchanged(Some(FRONT), ASK_AGAIN, open, judge));
    }

    #[test]
    fn a_helper_process_is_known_without_waiting_for_a_busy_front_app() {
        assert!(!is_panel(HELPER, false, || panic!("asked for nothing")));
    }

    #[test]
    fn a_panel_is_asked_at_every_step_and_the_front_app_now_and_then() {
        let closed = || Focused::In(FRONT);
        let panel = pin(Focused::In(PANEL));
        assert!(!panel.unchanged(Some(FRONT), Duration::ZERO, closed, |_| true));

        let never = || panic!("asked too soon");
        let app = pin(Focused::In(FRONT));
        assert!(app.unchanged(Some(FRONT), Duration::ZERO, never, |_| true));
        // Keebye's own window is never asked again, however long it takes.
        let keebye = Recipient::pin(Some(KEEBYE), Focused::In(KEEBYE), KEEBYE, |_| true);
        assert_eq!(keebye.pid(), Some(KEEBYE));
        assert!(keebye.unchanged(Some(KEEBYE), Duration::MAX, never, |_| true));
        assert!(!keebye.unchanged(Some(FRONT), Duration::MAX, never, |_| true));
    }

    #[test]
    fn secure_input_decides_even_when_the_app_changed_as_well() {
        assert_eq!(may_continue(true, false), Ok(()));
        assert_eq!(may_continue(false, false), Err(Stop::Changed));
        assert_eq!(may_continue(true, true), Err(Stop::SecureInput));
        assert_eq!(may_continue(false, true), Err(Stop::SecureInput));
    }

    #[test]
    fn a_stopped_insertion_names_history_only_when_the_words_are_there() {
        assert!(Stop::Changed.message(true).contains("in History"));
        for (stop, saved) in [
            (Stop::Changed, false),
            (Stop::SecureInput, false),
            (Stop::SecureInput, true),
        ] {
            assert!(!stop.message(saved).contains("History"));
        }
        assert!(Stop::SecureInput.message(false).contains("password field"));
    }

    #[test]
    fn words_that_were_not_saved_get_a_way_to_say_them_again() {
        assert_eq!(
            Stop::Changed.message(false),
            "The app or clipboard changed. Click where the text belongs and dictate again."
        );
    }

    #[test]
    fn a_failed_insertion_says_where_the_words_are_or_what_to_check() {
        assert_eq!(
            not_inserted(true),
            "Could not insert text. Your words are in History."
        );
        assert_eq!(
            not_inserted(false),
            "Could not insert text. Check clipboard access and try again."
        );
    }

    fn focus(bundle_id: &str) -> FocusInfo {
        FocusInfo {
            bundle_id: Some(bundle_id.to_string()),
            secure_input_active: false,
            secure_field_focused: false,
            focus_unknown: false,
            culprit: None,
        }
    }

    #[test]
    fn empty_or_whitespace_text_skips() {
        assert_eq!(
            plan_injection(&focus("com.apple.TextEdit"), ""),
            InjectPlan::Skip
        );
        assert_eq!(
            plan_injection(&focus("com.apple.TextEdit"), "   \n\t "),
            InjectPlan::Skip
        );
    }

    #[test]
    fn secure_input_refuses_and_names_culprit() {
        let target = FocusInfo {
            bundle_id: Some("com.apple.TextEdit".to_string()),
            secure_input_active: true,
            secure_field_focused: false,
            focus_unknown: false,
            culprit: Some("Terminal".to_string()),
        };
        match plan_injection(&target, "hello") {
            InjectPlan::Refuse { reason } => assert_eq!(
                reason,
                "Secure input is active (Terminal). Dictation is blocked."
            ),
            other => panic!("expected Refuse, got {other:?}"),
        }
    }

    #[test]
    fn secure_field_refuses_without_culprit() {
        let target = FocusInfo {
            bundle_id: Some("com.apple.Safari".to_string()),
            secure_input_active: false,
            secure_field_focused: true,
            focus_unknown: false,
            culprit: None,
        };
        match plan_injection(&target, "hunter2") {
            InjectPlan::Refuse { reason } => {
                assert_eq!(reason, "A password field is focused. Dictation is blocked.")
            }
            other => panic!("expected Refuse, got {other:?}"),
        }
    }

    #[test]
    fn an_unknown_field_refuses_but_is_not_called_a_password_field() {
        let target = FocusInfo {
            focus_unknown: true,
            ..focus("notepad.exe")
        };
        let reason =
            "Keebye couldn't tell which field has the cursor. Click into it and dictate again."
                .to_string();
        assert_eq!(
            plan_injection(&target, "hello"),
            InjectPlan::Refuse { reason }
        );
    }

    #[test]
    fn a_draft_needs_no_field_with_the_cursor_but_still_respects_a_password() {
        let nowhere = FocusInfo {
            focus_unknown: true,
            ..focus("explorer.exe")
        };
        assert_eq!(
            plan_injection(&nowhere.away_from_the_cursor(), "a draft"),
            InjectPlan::PasteWhole
        );
        for (secure_field_focused, secure_input_active) in [(true, false), (false, true)] {
            let password = FocusInfo {
                secure_field_focused,
                secure_input_active,
                ..focus("chrome.exe")
            };
            assert!(matches!(
                plan_injection(&password.away_from_the_cursor(), "a draft"),
                InjectPlan::Refuse { .. }
            ));
        }
    }

    #[test]
    fn terminal_bundle_pastes_chunked() {
        assert_eq!(
            plan_injection(&focus("com.googlecode.iterm2"), "ls -la"),
            InjectPlan::PasteChunked { max_chunk: 2000 }
        );
    }

    #[test]
    fn normal_app_pastes_whole() {
        assert_eq!(
            plan_injection(&focus("com.apple.TextEdit"), "the quick brown fox"),
            InjectPlan::PasteWhole
        );
    }
}
