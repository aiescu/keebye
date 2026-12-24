//! A first prompt that waits until the agent can take it.
//!
//! At the start an agent may ask whether to trust the folder or to update
//! itself, and it may draw its input line first and the menu over it a moment
//! later. A Return in there would answer. So the prompt goes in only after the
//! input line stood there for a while, and the Return only once the prompt is
//! seen in it.

use std::time::{Duration, Instant};

use keebye_core::autonomy::Agent;

use super::input_line::{first_row, shows};

/// How long the input line has to stay before the prompt goes in.
const STAYS: Duration = Duration::from_secs(5);
/// Without an input line for this long, the person has to do something.
const NO_LINE: Duration = Duration::from_secs(3);
const SHELL_STILL: Duration = Duration::from_secs(1);
/// How long the agent has to show the prompt. After that the person sends it.
const DRAWN: Duration = Duration::from_secs(10);
/// A menu can take the text away, but this is not done for ever.
const TRIES: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Give {
    Nothing,
    /// Put the text in and leave it there.
    Paste,
    Return,
    /// Both at once, for a shell.
    PasteAndReturn,
}

/// What is known at one look.
pub(super) struct Look<'a> {
    pub now: Instant,
    pub screen: &'a str,
    /// Since the last output.
    pub quiet: Duration,
    /// A question is open.
    pub asks: bool,
    pub marks_pastes: bool,
    pub drafting: bool,
}

#[derive(Clone, Debug)]
enum Step {
    /// Since when the input line is there.
    Waiting(Option<Instant>),
    /// With what the input line showed before.
    Pasted(Instant, String),
    Done(End),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    /// Return was given.
    Sent,
    /// The person went on with the text themselves.
    Taken,
    /// The text went in and never showed up as it was.
    Lost,
}

#[derive(Clone, Debug)]
pub(super) struct FirstPrompt {
    pub text: String,
    /// The screen at the last look, and since when it shows that.
    looked: Option<(String, Instant)>,
    step: Step,
    tries: u8,
    blocked: bool,
}

impl FirstPrompt {
    pub fn new(text: String) -> Self {
        Self {
            text,
            looked: None,
            step: Step::Waiting(None),
            tries: 0,
            blocked: false,
        }
    }

    /// Whether the person has to answer something before it can go on.
    pub fn blocked(&self) -> bool {
        self.blocked
    }

    /// How it ended, once nothing is left to do.
    pub fn end(&self) -> Option<End> {
        match self.step {
            Step::Done(end) => Some(end),
            Step::Waiting(_) | Step::Pasted(..) => None,
        }
    }

    /// Whether its text went in and waits for its Return.
    pub fn pasted(&self) -> bool {
        matches!(self.step, Step::Pasted(..))
    }

    /// Whether to look again although nothing is printed.
    pub fn look_again(&self) -> bool {
        match self.step {
            Step::Waiting(None) => !self.blocked,
            Step::Waiting(Some(_)) | Step::Pasted(..) => true,
            Step::Done(_) => false,
        }
    }

    pub fn look(&mut self, agent: Agent, look: &Look) -> Give {
        let still = self.still_for(look);
        if agent == Agent::Shell {
            let ready = still >= SHELL_STILL && !look.screen.trim().is_empty();
            if !ready || look.drafting {
                return Give::Nothing;
            }
            self.step = Step::Done(End::Sent);
            return Give::PasteAndReturn;
        }
        let open = look.marks_pastes && !look.asks;
        let line = first_row(agent, look.screen).filter(|_| open);
        self.blocked = line.is_none() && still >= NO_LINE && !look.screen.trim().is_empty();
        let (step, give) = match &self.step {
            Step::Waiting(since) => self.wait(agent, look, *since, line),
            Step::Pasted(at, before) => self.send(agent, look, *at, before, line),
            Step::Done(end) => (Step::Done(*end), Give::Nothing),
        };
        self.step = step;
        self.tries += u8::from(give == Give::Paste);
        give
    }

    /// How long the screen has shown the same. Codex writes its window title
    /// every second while it waits, so its output never stops.
    fn still_for(&mut self, look: &Look) -> Duration {
        let since = match &self.looked {
            Some((screen, since)) if screen == look.screen => *since,
            _ => look.now,
        };
        self.looked = Some((look.screen.to_owned(), since));
        look.now.duration_since(since).max(look.quiet)
    }

    fn wait(
        &self,
        agent: Agent,
        look: &Look,
        since: Option<Instant>,
        line: Option<&str>,
    ) -> (Step, Give) {
        let Some(line) = line.filter(|_| !look.drafting) else {
            return (Step::Waiting(None), Give::Nothing);
        };
        let since = since.unwrap_or(look.now);
        if look.now.duration_since(since) < STAYS {
            return (Step::Waiting(Some(since)), Give::Nothing);
        }
        // An agent can show the text again once its menu is answered.
        if self.tries > 0 && shows(agent, look.screen, &self.text) {
            return (Step::Done(End::Sent), Give::Return);
        }
        (Step::Pasted(look.now, line.to_owned()), Give::Paste)
    }

    fn send(
        &self,
        agent: Agent,
        look: &Look,
        at: Instant,
        before: &str,
        line: Option<&str>,
    ) -> (Step, Give) {
        if look.drafting {
            // The person goes on with this line.
            return (Step::Done(End::Taken), Give::Nothing);
        }
        if !look.asks && shows(agent, look.screen, &self.text) {
            return (Step::Done(End::Sent), Give::Return);
        }
        let step = match line {
            // Something opened just then and took the text.
            None if self.tries < TRIES => Step::Waiting(None),
            Some(line) if line == before && look.now.duration_since(at) < DRAWN => {
                Step::Pasted(at, line.to_owned())
            }
            _ => Step::Done(End::Lost),
        };
        (step, Give::Nothing)
    }
}

#[cfg(test)]
mod tests {
    use super::super::input_line::drawn::*;
    use super::*;

    /// Looks at one agent second after second.
    struct Desk {
        agent: Agent,
        prompt: FirstPrompt,
        now: Instant,
        quiet: Duration,
        asks: bool,
        marks_pastes: bool,
        drafting: bool,
    }

    impl Desk {
        fn new(agent: Agent, text: &str) -> Self {
            Self {
                agent,
                prompt: FirstPrompt::new(text.into()),
                now: Instant::now(),
                // A window title that is written all the time.
                quiet: Duration::from_millis(200),
                // The worst case: nobody recognizes the menu.
                asks: false,
                marks_pastes: true,
                drafting: false,
            }
        }

        fn look(&mut self, screen: &str) -> Give {
            self.now += Duration::from_secs(1);
            let look = Look {
                now: self.now,
                screen,
                quiet: self.quiet,
                asks: self.asks,
                marks_pastes: self.marks_pastes,
                drafting: self.drafting,
            };
            self.prompt.look(self.agent, &look)
        }

        /// How many looks it takes until the text goes in.
        fn until_paste(&mut self, screen: &str) -> usize {
            let looks = (1..60).find(|_| self.look(screen) == Give::Paste);
            looks.expect("no paste")
        }

        fn gives_nothing(&mut self, screen: &str, looks: usize) {
            for _ in 0..looks {
                assert_eq!(self.look(screen), Give::Nothing, "{screen}");
            }
        }
    }

    #[test]
    fn a_prompt_goes_in_after_a_while_and_is_sent_once_it_is_seen() {
        let mut desk = Desk::new(Agent::Codex, "update");
        assert_eq!(desk.until_paste(CODEX), 6);
        // A slow agent has not drawn it yet.
        desk.gives_nothing(CODEX, 3);
        let shown = CODEX.replace("Ask Codex to do anything", "update");
        assert_eq!(desk.look(&shown), Give::Return);
        assert_eq!(desk.prompt.end(), Some(End::Sent));

        let long = "word ".repeat(9000);
        let mut desk = Desk::new(Agent::Claude, &long);
        desk.until_paste(CLAUDE);
        let shown = CLAUDE.replace("Try", "[Pasted text #1 +2 lines]");
        assert_eq!(desk.look(&shown), Give::Return);
    }

    #[test]
    fn a_menu_that_comes_after_the_input_line_gets_neither_text_nor_return() {
        for (agent, line, menu) in [
            (Agent::Codex, CODEX_OLDER, CODEX_UPDATE),
            (Agent::Codex, CODEX, CODEX_HOOKS),
            (Agent::Codex, CODEX_ULTRA, CODEX_HOOKS),
            (Agent::Claude, CLAUDE, CLAUDE_TRUST),
        ] {
            for seconds in 1..=4 {
                let mut desk = Desk::new(agent, "update");
                desk.gives_nothing(line, seconds);
                desk.gives_nothing(menu, 30);
                assert!(desk.prompt.blocked());
                assert!(!desk.prompt.look_again());
                // The person has answered.
                assert_eq!(desk.until_paste(line), 6, "{seconds}");
                assert!(!desk.prompt.blocked());
            }
        }
    }

    #[test]
    fn a_menu_that_opens_right_after_the_paste_gets_no_return() {
        // The prompt could even be the start of an option.
        for text in ["update", "No"] {
            let mut desk = Desk::new(Agent::Claude, text);
            desk.until_paste(CLAUDE);
            desk.gives_nothing(CLAUDE_TRUST, 1);
            assert_eq!(desk.prompt.end(), None);
            // The menu took the text, so it goes in again, but not for ever.
            desk.until_paste(CLAUDE);
            desk.gives_nothing(CLAUDE_TRUST, 1);
            assert_eq!(desk.prompt.end(), Some(End::Lost));
        }
    }

    #[test]
    fn a_text_that_comes_back_after_a_menu_is_not_put_in_again() {
        let mut desk = Desk::new(Agent::Claude, "update");
        desk.until_paste(CLAUDE);
        desk.gives_nothing(CLAUDE_TRUST, 1);
        let back = CLAUDE.replace("Try \"write a test for <filepath>\"", "update");
        desk.gives_nothing(&back, 5);
        assert_eq!(desk.look(&back), Give::Return);
        assert_eq!(desk.prompt.end(), Some(End::Sent));
    }

    #[test]
    fn a_prompt_that_never_shows_up_as_it_was_is_left_to_the_person() {
        let mut desk = Desk::new(Agent::Claude, "update");
        desk.until_paste(CLAUDE);
        desk.gives_nothing(&CLAUDE.replace("Try", "something else"), 1);
        assert_eq!(desk.prompt.end(), Some(End::Lost));
        let mut desk = Desk::new(Agent::Claude, "update");
        desk.until_paste(CLAUDE);
        assert!(desk.prompt.pasted());
        desk.gives_nothing(CLAUDE, 60);
        assert_eq!(desk.prompt.end(), Some(End::Lost));
    }

    #[test]
    fn a_person_who_types_is_not_interrupted() {
        let mut desk = Desk::new(Agent::Codex, "update");
        desk.drafting = true;
        desk.gives_nothing(CODEX, 60);
        desk.drafting = false;
        assert_eq!(desk.until_paste(CODEX), 6);
        desk.drafting = true;
        desk.gives_nothing(CODEX, 1);
        assert_eq!(desk.prompt.end(), Some(End::Taken));
    }

    #[test]
    fn nothing_goes_in_before_the_agent_marks_pastes_or_while_it_asks() {
        for (asks, marks_pastes) in [(true, true), (false, false)] {
            let mut desk = Desk::new(Agent::Codex, "update");
            (desk.asks, desk.marks_pastes) = (asks, marks_pastes);
            desk.gives_nothing(CODEX, 60);
            assert!(desk.prompt.blocked());
        }
    }
}
