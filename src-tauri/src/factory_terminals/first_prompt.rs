//! A first prompt that waits until the agent can take it.
//!
//! At the start an agent may ask whether to trust the folder or to update
//! itself, and it may draw its input line first and the menu over it a moment
//! later. A Return in there would answer. So the prompt goes in only after the
//! input line stood there for a while, and the Return only once the prompt is
//! seen in it.

use std::time::{Duration, Instant};

use keebye_core::autonomy::Agent;

/// How long the input line has to stay before the prompt goes in.
const STAYS: Duration = Duration::from_secs(5);
/// Without an input line for this long, the person has to do something.
const NO_LINE: Duration = Duration::from_secs(3);
const SHELL_STILL: Duration = Duration::from_secs(1);
/// How long the agent has to show the prompt. After that the person sends it.
const DRAWN: Duration = Duration::from_secs(10);
/// A menu can take the text away, but this is not done for ever.
const TRIES: u8 = 2;

#[derive(Debug, PartialEq, Eq)]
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

#[derive(Debug)]
enum Step {
    /// Since when the input line is there.
    Waiting(Option<Instant>),
    /// With what the input line showed before.
    Pasted(Instant, String),
    Done,
}

#[derive(Debug)]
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

    pub fn done(&self) -> bool {
        matches!(self.step, Step::Done)
    }

    /// Whether to look again although nothing is printed.
    pub fn look_again(&self) -> bool {
        match self.step {
            Step::Waiting(None) => !self.blocked,
            Step::Waiting(Some(_)) | Step::Pasted(..) => true,
            Step::Done => false,
        }
    }

    pub fn look(&mut self, agent: Agent, look: &Look) -> Give {
        let still = self.still_for(look);
        if agent == Agent::Shell {
            let ready = still >= SHELL_STILL && !look.screen.trim().is_empty();
            if !ready || look.drafting {
                return Give::Nothing;
            }
            self.step = Step::Done;
            return Give::PasteAndReturn;
        }
        let open = look.marks_pastes && !look.asks;
        let line = input_line(agent, look.screen).filter(|_| open);
        self.blocked = line.is_none() && still >= NO_LINE && !look.screen.trim().is_empty();
        let (step, give) = match &self.step {
            Step::Waiting(since) => self.wait(look, *since, line),
            Step::Pasted(at, before) => self.send(agent, look, *at, before, line),
            Step::Done => (Step::Done, Give::Nothing),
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

    fn wait(&self, look: &Look, since: Option<Instant>, line: Option<&str>) -> (Step, Give) {
        let Some(line) = line.filter(|_| !look.drafting) else {
            return (Step::Waiting(None), Give::Nothing);
        };
        let since = since.unwrap_or(look.now);
        if look.now.duration_since(since) < STAYS {
            return (Step::Waiting(Some(since)), Give::Nothing);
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
            return (Step::Done, Give::Nothing);
        }
        if !look.asks && shows(agent, look.screen, &self.text) {
            return (Step::Done, Give::Return);
        }
        let step = match line {
            // Something opened just then and took the text.
            None if self.tries < TRIES => Step::Waiting(None),
            Some(line) if line == before && look.now.duration_since(at) < DRAWN => {
                Step::Pasted(at, line.to_owned())
            }
            _ => Step::Done,
        };
        (step, Give::Nothing)
    }
}

/// A row that starts like an input line. The chosen option of a menu starts the
/// same way.
struct Row<'a> {
    text: &'a str,
    /// Agents draw a line above and below their input.
    line_above: bool,
    line_below: bool,
    /// How many rows with text stand below it.
    below: usize,
}

/// The last such row on the screen.
fn pointed(screen: &str) -> Option<Row<'_>> {
    let lines: Vec<&str> = screen.lines().collect();
    let (at, text) = lines
        .iter()
        .enumerate()
        .rev()
        .find_map(|(at, line)| Some((at, after_pointer(line)?)))?;
    let below = &lines[at + 1..];
    let has_text = |line: &&&str| !content(line).is_empty() && !is_line(line);
    Some(Row {
        text,
        line_above: at > 0 && is_line(lines[at - 1]),
        line_below: below.first().is_some_and(|line| is_line(line)),
        below: below.iter().filter(has_text).count(),
    })
}

fn after_pointer(line: &str) -> Option<&str> {
    let text = content(line).strip_prefix(['>', '❯', '›'])?;
    (text.is_empty() || text.starts_with(char::is_whitespace)).then(|| text.trim())
}

/// A row without the sides of a box around it.
fn content(line: &str) -> &str {
    line.trim_matches(|c: char| c.is_whitespace() || matches!(c, '│' | '┃'))
}

fn is_line(line: &str) -> bool {
    let line = line.trim_start().trim_start_matches(['╭', '╰', '┌', '└']);
    line.starts_with("──") || line.starts_with("━━")
}

/// `1. Yes`
fn is_option(text: &str) -> bool {
    let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
    rest.len() < text.len() && rest.starts_with(['.', ')'])
}

/// What the agent's input line shows, if it is there: nothing, or something
/// that the agent suggests.
fn input_line(agent: Agent, screen: &str) -> Option<&str> {
    let row = pointed(screen)?;
    let lined = row.line_above && row.line_below;
    // An older Codex draws no lines, only a status below.
    let codex = agent == Agent::Codex && row.below <= 2;
    let open = !is_option(row.text) && (row.text.is_empty() || lined || codex);
    open.then_some(row.text)
}

/// Whether a prompt can go in now.
pub(super) fn takes_prompt(agent: Agent, screen: &str) -> bool {
    input_line(agent, screen).is_some()
}

/// Whether nothing of the person is in the input line. What an agent suggests
/// there looks like a text of theirs, so only the known ones count.
pub(super) fn is_empty(agent: Agent, screen: &str) -> bool {
    let lined = pointed(screen).is_some_and(|row| row.line_above && row.line_below);
    input_line(agent, screen).is_some_and(|text| {
        let suggested =
            text == "Ask Codex to do anything" || text.starts_with("Try \"") && text.ends_with('"');
        suggested || lined && text.is_empty()
    })
}

/// Whether the input line holds `prompt`. Both agents shorten a long one to
/// "[Pasted …]".
fn shows(agent: Agent, screen: &str, prompt: &str) -> bool {
    let start: String = prompt.chars().take_while(|c| *c != '\n').take(8).collect();
    pointed(screen).is_some_and(|row| {
        let input = row.line_above || agent == Agent::Codex && !is_option(row.text);
        let pasted = row.text.to_lowercase().starts_with("[pasted");
        input && (pasted || row.text.starts_with(start.trim_end()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Pieces of what the agents drew in December 2026.
    const CODEX: &str = "  >_ OpenAI Codex (v0.179.0)\n\n\
        ────────────────\n› Ask Codex to do anything\n────────────────\n  ? for shortcuts";
    const CODEX_OLDER: &str =
        "  >_ OpenAI Codex (v0.159.3)\n\n› Ask Codex to do anything\n\n\n  ? for shortcuts";
    const CODEX_UPDATE: &str = "  Update available · 0.159.3 → 0.172.0\n\n\
        › 1. Update now (runs `npm install -g @openai/codex`)\n  2. Skip\n\
        \x20 3. Skip until next version\n\n  enter continue · esc skip";
    const CODEX_HOOKS: &str = "  Hooks need review\n  6 hooks are new or changed.\n\n\
        › 1. Review hooks\n  2. Trust all and continue\n\
        \x20 3. Continue without trusting (hooks won't run)\n\n  enter confirm · esc skip";
    const CLAUDE: &str = "  Claude Code v2.1.356\n\n\
        ────────────────\n❯ Try \"write a test for <filepath>\"\n────────────────\n\
        \x20 ⏸ manual mode on · ? for shortcuts · ← 2 agents";
    const CLAUDE_TRUST: &str = "────────────────\n Trust this folder?\n\n\
        \x20❯ No, exit\n   Yes, I trust this folder\n\n enter to confirm · esc to cancel";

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
    fn the_input_line_of_each_agent_is_told_from_a_menu() {
        for screen in [CODEX, CODEX_OLDER, "› \n\n  ? for shortcuts"] {
            assert!(takes_prompt(Agent::Codex, screen), "{screen}");
        }
        let boxed = "╭────────╮\n│ > Try something │\n╰────────╯\n  ? for shortcuts";
        let named = "──── garden ──\n❯\u{a0}\n──────────\n  ⏵⏵ auto mode on";
        for screen in [CLAUDE, boxed, named, "❯ "] {
            assert!(takes_prompt(Agent::Claude, screen), "{screen}");
        }
        for agent in [Agent::Claude, Agent::Codex] {
            for screen in [CODEX_UPDATE, CODEX_HOOKS, "", "Loading", "› 2) No"] {
                assert!(!takes_prompt(agent, screen), "{screen}");
            }
        }
        assert!(!takes_prompt(Agent::Claude, CLAUDE_TRUST));
        // A sent prompt is no input line.
        assert!(!takes_prompt(Agent::Claude, "❯ fix it\n\n● Done."));
    }

    #[test]
    fn a_line_with_a_text_of_the_person_is_not_empty() {
        let shows = |text| CLAUDE.replace("Try \"write a test for <filepath>\"", text);
        assert!(is_empty(Agent::Codex, CODEX) && is_empty(Agent::Codex, CODEX_OLDER));
        assert!(is_empty(Agent::Claude, CLAUDE) && is_empty(Agent::Claude, &shows("")));
        // The last one is a draft of two lines.
        for text in ["fix it", "Try it again", "\n  two"] {
            assert!(!is_empty(Agent::Claude, &shows(text)), "{text}");
        }
        assert!(!is_empty(Agent::Claude, CLAUDE_TRUST));
    }

    #[test]
    fn a_prompt_goes_in_after_a_while_and_is_sent_once_it_is_seen() {
        let mut desk = Desk::new(Agent::Codex, "update");
        assert_eq!(desk.until_paste(CODEX), 6);
        // A slow agent has not drawn it yet.
        desk.gives_nothing(CODEX, 3);
        let shown = CODEX.replace("Ask Codex to do anything", "update");
        assert_eq!(desk.look(&shown), Give::Return);
        assert!(desk.prompt.done());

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
            assert!(!desk.prompt.done());
            // The menu took the text, so it goes in again, but not for ever.
            desk.until_paste(CLAUDE);
            desk.gives_nothing(CLAUDE_TRUST, 1);
            assert!(desk.prompt.done());
        }
    }

    #[test]
    fn a_prompt_that_never_shows_up_as_it_was_is_left_to_the_person() {
        let mut desk = Desk::new(Agent::Claude, "update");
        desk.until_paste(CLAUDE);
        desk.gives_nothing(&CLAUDE.replace("Try", "something else"), 1);
        assert!(desk.prompt.done());
        let mut desk = Desk::new(Agent::Claude, "update");
        desk.until_paste(CLAUDE);
        desk.gives_nothing(CLAUDE, 60);
        assert!(desk.prompt.done());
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
        assert!(desk.prompt.done());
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
