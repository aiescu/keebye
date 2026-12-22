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
const SHELL_QUIET: Duration = Duration::from_secs(1);
/// After that the prompt stays in the line for the person to send.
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
    Pasted,
    Done,
}

#[derive(Debug)]
pub(super) struct FirstPrompt {
    pub text: String,
    step: Step,
    tries: u8,
    blocked: bool,
}

impl FirstPrompt {
    pub fn new(text: String) -> Self {
        Self {
            text,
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
            Step::Waiting(Some(_)) | Step::Pasted => true,
            Step::Done => false,
        }
    }

    pub fn look(&mut self, agent: Agent, look: &Look) -> Give {
        if agent == Agent::Shell {
            let ready = look.quiet >= SHELL_QUIET && !look.screen.trim().is_empty();
            if !ready || look.drafting {
                return Give::Nothing;
            }
            self.step = Step::Done;
            return Give::PasteAndReturn;
        }
        match self.step {
            Step::Waiting(since) => self.wait(agent, look, since),
            Step::Pasted => self.send(look),
            Step::Done => Give::Nothing,
        }
    }

    fn wait(&mut self, agent: Agent, look: &Look, since: Option<Instant>) -> Give {
        let ready = look.marks_pastes && !look.asks && takes_prompt(agent, look.screen);
        self.blocked = !ready && look.quiet >= NO_LINE && !look.screen.trim().is_empty();
        if !ready || look.drafting {
            self.step = Step::Waiting(None);
            return Give::Nothing;
        }
        let since = since.unwrap_or(look.now);
        if look.now.duration_since(since) < STAYS {
            self.step = Step::Waiting(Some(since));
            return Give::Nothing;
        }
        self.step = Step::Pasted;
        self.tries += 1;
        Give::Paste
    }

    fn send(&mut self, look: &Look) -> Give {
        if look.drafting {
            // The person goes on with this line.
            self.step = Step::Done;
        } else if !look.asks && shows(look.screen, &self.text) {
            self.step = Step::Done;
            return Give::Return;
        } else if self.tries < TRIES {
            // Something opened just then and took the text.
            self.step = Step::Waiting(None);
        } else {
            self.step = Step::Done;
        }
        Give::Nothing
    }
}

struct Row<'a> {
    text: &'a str,
    /// Stands between the lines that agents draw around their input.
    framed: bool,
    /// Rows with text below it.
    below: usize,
}

fn is_frame(line: &str) -> bool {
    let line = line.trim_start().trim_start_matches(['╭', '╰', '┌', '└']);
    line.starts_with("──") || line.starts_with("━━")
}

/// The text of a row that starts like an input line. The chosen option of a
/// menu starts the same way.
fn after_pointer(line: &str) -> Option<&str> {
    let text = content(line).strip_prefix(['>', '❯', '›'])?;
    (text.is_empty() || text.starts_with(char::is_whitespace)).then(|| text.trim())
}

/// A line without the sides of a box around it.
fn content(line: &str) -> &str {
    line.trim_matches(|c: char| c.is_whitespace() || matches!(c, '│' | '┃'))
}

/// The last such row on the screen.
fn pointed(screen: &str) -> Option<Row<'_>> {
    let lines: Vec<&str> = screen.lines().collect();
    let at = lines
        .iter()
        .rposition(|line| after_pointer(line).is_some())?;
    let below = &lines[at + 1..];
    let frame_above = at > 0 && is_frame(lines[at - 1]);
    let has_text = |line: &&&str| !content(line).is_empty() && !is_frame(line);
    Some(Row {
        text: after_pointer(lines[at])?,
        framed: frame_above && below.first().is_some_and(|line| is_frame(line)),
        below: below.iter().filter(has_text).count(),
    })
}

/// `1. Yes`
fn is_option(text: &str) -> bool {
    let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
    rest.len() < text.len() && rest.starts_with(['.', ')'])
}

/// Whether the agent shows an input line with nothing of the person in it. The
/// agent may suggest something there.
pub(super) fn takes_prompt(agent: Agent, screen: &str) -> bool {
    pointed(screen).is_some_and(|row| {
        // Codex draws no lines around its input, only a status below it.
        let codex = agent == Agent::Codex && row.below <= 2;
        !is_option(row.text) && (row.text.is_empty() || row.framed || codex)
    })
}

/// Whether the input line holds `prompt`. Both agents shorten a long one to
/// "[Pasted …]".
fn shows(screen: &str, prompt: &str) -> bool {
    let start: String = prompt.chars().take_while(|c| *c != '\n').take(8).collect();
    pointed(screen).is_some_and(|row| {
        row.text.starts_with(start.trim_end()) || row.text.to_lowercase().starts_with("[pasted")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODEX: &str =
        ">_ OpenAI Codex\n\n› Ask Codex to do anything\n\n  gpt-5.5 high · ~/garden";
    const CODEX_MENU: &str = "  ✨ Update available! 0.150.0 -> 0.151.0\n\n\
        › 1. Update now (runs `npm install -g @openai/codex`)\n  2. Skip\n\
        \x20 3. Skip until next version\n\n  enter continue · esc skip";
    const CLAUDE: &str =
        "✻ Welcome\n\n──────────\n❯ Try \"fix lint errors\"\n──────────\n  ? for shortcuts";
    const CLAUDE_TRUST: &str =
        "Trust this folder?\n\n~/garden\n\n› No, exit\n  Yes, I trust this folder";

    /// Looks at one agent second after second.
    struct Desk {
        agent: Agent,
        prompt: FirstPrompt,
        now: Instant,
    }

    impl Desk {
        fn new(agent: Agent, text: &str) -> Self {
            Self {
                agent,
                prompt: FirstPrompt::new(text.into()),
                now: Instant::now(),
            }
        }

        fn look(&mut self, screen: &str) -> Give {
            self.now += Duration::from_secs(1);
            let look = Look {
                now: self.now,
                screen,
                quiet: Duration::from_secs(4),
                // The worst case: nobody recognizes the menu.
                asks: false,
                marks_pastes: true,
                drafting: false,
            };
            self.prompt.look(self.agent, &look)
        }

        /// How many looks it takes until something is given.
        fn until_paste(&mut self, screen: &str) -> usize {
            let looks = (1..60).find(|_| self.look(screen) == Give::Paste);
            looks.expect("no paste")
        }
    }

    #[test]
    fn the_input_line_of_each_agent_is_told_from_a_menu() {
        for screen in [CODEX, "› \n\n  gpt-5.5 high"] {
            assert!(takes_prompt(Agent::Codex, screen), "{screen}");
        }
        let boxed = "╭────────╮\n│ > Try something │\n╰────────╯\n  ? for shortcuts";
        let named = "──── garden ──\n❯\u{a0}\n──────────\n  ⏵⏵ auto mode on";
        for screen in [CLAUDE, boxed, named, "❯ "] {
            assert!(takes_prompt(Agent::Claude, screen), "{screen}");
        }
        for agent in [Agent::Claude, Agent::Codex] {
            for screen in [CODEX_MENU, "", "Loading", "❯ 1. Yes\n  2. No", "› 2) No"] {
                assert!(!takes_prompt(agent, screen), "{screen}");
            }
        }
        assert!(!takes_prompt(Agent::Claude, CLAUDE_TRUST));
        // A sent prompt is no input line.
        assert!(!takes_prompt(Agent::Claude, "❯ fix it\n\n● Done."));
    }

    #[test]
    fn a_prompt_goes_in_after_a_while_and_is_sent_once_it_is_seen() {
        let mut desk = Desk::new(Agent::Codex, "update");
        assert_eq!(desk.until_paste(CODEX), 6);
        assert_eq!(
            desk.look(&CODEX.replace("Ask Codex to do anything", "update")),
            Give::Return
        );
        assert!(desk.prompt.done());
        let long = "word ".repeat(9000);
        let mut desk = Desk::new(Agent::Claude, &long);
        desk.until_paste(CLAUDE);
        let shown = CLAUDE.replace("Try \"fix lint errors\"", "[Pasted text #1 +2 lines]");
        assert_eq!(desk.look(&shown), Give::Return);
    }

    #[test]
    fn a_menu_that_comes_after_the_input_line_gets_neither_text_nor_return() {
        for (agent, line, menu) in [
            (Agent::Codex, CODEX, CODEX_MENU),
            (Agent::Claude, CLAUDE, CLAUDE_TRUST),
        ] {
            for seconds in 1..=4 {
                let mut desk = Desk::new(agent, "update");
                for _ in 0..seconds {
                    assert_eq!(desk.look(line), Give::Nothing);
                }
                for _ in 0..30 {
                    assert_eq!(desk.look(menu), Give::Nothing);
                    assert!(desk.prompt.blocked());
                }
                assert!(!desk.prompt.look_again());
                // The person has answered.
                assert_eq!(desk.until_paste(line), 6, "{seconds}");
                assert!(!desk.prompt.blocked());
            }
        }
    }

    #[test]
    fn a_menu_that_opens_right_after_the_paste_gets_no_return() {
        let mut desk = Desk::new(Agent::Claude, "update");
        desk.until_paste(CLAUDE);
        assert_eq!(desk.look(CLAUDE_TRUST), Give::Nothing);
        assert!(!desk.prompt.done());
        // The menu took the text, so it goes in again, but not for ever.
        desk.until_paste(CLAUDE);
        assert_eq!(desk.look(CLAUDE), Give::Nothing);
        assert!(desk.prompt.done());
    }

    #[test]
    fn a_person_who_types_is_not_interrupted() {
        let mut prompt = FirstPrompt::new("update".into());
        let now = Instant::now();
        let look = |seconds, drafting| Look {
            now: now + Duration::from_secs(seconds),
            screen: CODEX,
            quiet: Duration::from_secs(4),
            asks: false,
            marks_pastes: true,
            drafting,
        };
        for seconds in 0..60 {
            assert_eq!(
                prompt.look(Agent::Codex, &look(seconds, true)),
                Give::Nothing
            );
        }
        assert_eq!(prompt.look(Agent::Codex, &look(60, false)), Give::Nothing);
        assert_eq!(prompt.look(Agent::Codex, &look(65, false)), Give::Paste);
        assert_eq!(prompt.look(Agent::Codex, &look(66, true)), Give::Nothing);
        assert!(prompt.done());
    }

    #[test]
    fn nothing_goes_in_before_the_agent_marks_pastes_or_while_it_asks() {
        let now = Instant::now();
        for (asks, marks_pastes) in [(true, true), (false, false)] {
            let mut prompt = FirstPrompt::new("update".into());
            for seconds in 0..60 {
                let look = Look {
                    now: now + Duration::from_secs(seconds),
                    screen: CODEX,
                    quiet: Duration::from_secs(4),
                    asks,
                    marks_pastes,
                    drafting: false,
                };
                assert_eq!(prompt.look(Agent::Codex, &look), Give::Nothing);
            }
        }
    }
}
