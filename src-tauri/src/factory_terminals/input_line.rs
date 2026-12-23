//! An agent's input line, as far as its screen shows it.

use std::ops::Range;

use keebye_core::autonomy::Agent;
use keebye_core::screen::Screen;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Line {
    /// No input line is to be seen: a menu is open, or the agent is starting.
    Unseen,
    /// Nothing is in it, or only what the agent suggests.
    Free,
    Written,
}

/// The rows an input line takes up. A long text needs more than one.
struct Input {
    rows: Range<usize>,
    /// Both agents draw a line above and below it.
    lined: bool,
}

fn find(agent: Agent, rows: &[&str]) -> Option<Input> {
    let last = rows
        .iter()
        .rposition(|row| after_pointer(row).is_some())
        .map(|at| at..at + 1)?;
    let lines: Vec<usize> = (0..rows.len()).filter(|at| is_line(rows[*at])).collect();
    let pairs = lines.windows(2).rev().map(|pair| pair[0] + 1..pair[1]);
    // A menu below it takes the keys. A row of the text itself can start like
    // the chosen option of a menu.
    let lined = pairs
        .take_while(|between| last.start < between.end)
        .find(|between| {
            rows[between.clone()]
                .first()
                .is_some_and(|row| after_pointer(row).is_some())
        });
    if let Some(rows) = lined {
        return Some(Input { rows, lined: true });
    }
    // An older Codex draws no lines, only a status below.
    let text = after_pointer(rows[last.start])?;
    let below = rows[last.end..].iter();
    let below = below.filter(|row| !content(row).is_empty() && !is_line(row));
    let codex = agent == Agent::Codex && below.count() <= 2;
    let open = !is_option(text) && (text.is_empty() || codex);
    open.then_some(Input {
        rows: last,
        lined: false,
    })
}

/// A row that starts like an input line. A sent prompt and the chosen option of
/// a menu start the same way.
fn after_pointer(row: &str) -> Option<&str> {
    let text = content(row).strip_prefix(['>', '❯', '›', '»'])?;
    (text.is_empty() || text.starts_with(char::is_whitespace)).then(|| text.trim())
}

/// A row without the sides of a box around it.
fn content(row: &str) -> &str {
    row.trim_matches(|c: char| c.is_whitespace() || matches!(c, '│' | '┃'))
}

/// Agents draw from the left edge. A line in a text of the person is indented.
fn is_line(row: &str) -> bool {
    let row = row.trim_start_matches(['╭', '╰', '┌', '└']);
    row.starts_with("──") || row.starts_with("━━")
}

/// `1. Yes`
fn is_option(text: &str) -> bool {
    let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
    rest.len() < text.len() && rest.starts_with(['.', ')'])
}

/// Whether keys go into the input line, and not to a menu.
pub(super) fn has_line(agent: Agent, screen: &str) -> bool {
    find(agent, &split(screen)).is_some()
}

/// The first row of the input line, if a prompt can go in there now.
pub(super) fn first_row(agent: Agent, screen: &str) -> Option<&str> {
    let rows = split(screen);
    let input = find(agent, &rows)?;
    after_pointer(rows[input.rows.start]).filter(|text| !is_option(text))
}

/// What is in the input line. Agents write their suggestions faintly.
pub(super) fn line(agent: Agent, screen: &Screen) -> Line {
    let (text, bright) = (screen.text(), screen.bright_text());
    let rows = split(&text);
    let Some(input) = find(agent, &rows) else {
        return Line::Unseen;
    };
    let first = after_pointer(rows[input.rows.start]).unwrap_or_default();
    // Programs can be told to use no colours, and then nothing is faint.
    let known =
        first == "Ask Codex to do anything" || first.starts_with("Try \"") && first.ends_with('"');
    let known = known && input.rows.len() == 1 && !screen.knows_faint();
    let written = split(&bright)[input.rows]
        .iter()
        .enumerate()
        .any(|(at, row)| {
            let pointer = after_pointer(row).filter(|_| at == 0);
            !pointer.unwrap_or(content(row)).is_empty()
        });
    if written && !known {
        Line::Written
    } else if input.lined || !first.is_empty() {
        Line::Free
    } else {
        Line::Unseen
    }
}

/// Whether the input line holds `prompt`. Both agents shorten a long one to
/// "[Pasted …]".
pub(super) fn shows(agent: Agent, screen: &str, prompt: &str) -> bool {
    let rows = split(screen);
    let start: String = prompt.chars().take_while(|c| *c != '\n').take(8).collect();
    let at = find(agent, &rows)
        .map(|input| input.rows.start)
        .or_else(|| {
            // The text can be longer than the rest of the screen.
            let at = rows.iter().rposition(|row| after_pointer(row).is_some())?;
            let lined = at > 0 && is_line(rows[at - 1]);
            let codex = agent == Agent::Codex && !is_option(after_pointer(rows[at])?);
            (lined || codex).then_some(at)
        });
    at.and_then(|at| after_pointer(rows[at]))
        .is_some_and(|text| {
            let pasted = text.to_lowercase().starts_with("[pasted");
            pasted || text.starts_with(start.trim_end())
        })
}

fn split(screen: &str) -> Vec<&str> {
    screen.split('\n').collect()
}

/// Pieces of what the agents drew in December 2026.
#[cfg(test)]
pub(super) mod drawn {
    pub const CODEX: &str = "  >_ OpenAI Codex (v0.179.0)\n\n\
        ────────────────\n› Ask Codex to do anything\n────────────────\n  ? for shortcuts";
    /// With the effort "ultra".
    pub const CODEX_ULTRA: &str = "› fix it\n\n• Done.\n\n\
        ────────────────\n» Ask Codex to do anything\n────────────────\n\
        \x20 GPT-6.3-Astra ultra fast · ~/a-long-name/\n  notes · Fix it\n\
        \x20 ← for agents · ? for shortcuts";
    pub const CODEX_OLDER: &str =
        "  >_ OpenAI Codex (v0.159.3)\n\n› Ask Codex to do anything\n\n\n  ? for shortcuts";
    pub const CODEX_UPDATE: &str = "  Update available · 0.159.3 → 0.172.0\n\n\
        › 1. Update now (runs `npm install -g @openai/codex`)\n  2. Skip\n\
        \x20 3. Skip until next version\n\n  enter continue · esc skip";
    pub const CODEX_HOOKS: &str = "  Hooks need review\n  6 hooks are new or changed.\n\n\
        › 1. Review hooks\n  2. Trust all and continue\n\
        \x20 3. Continue without trusting (hooks won't run)\n\n  enter confirm · esc skip";
    pub const CLAUDE: &str = "  Claude Code v2.1.356\n\n\
        ────────────────\n❯ Try \"write a test for <filepath>\"\n────────────────\n\
        \x20 ⏸ manual mode on · ? for shortcuts · ← 2 agents";
    pub const CLAUDE_TRUST: &str = "────────────────\n Trust this folder?\n\n\
        \x20❯ No, exit\n   Yes, I trust this folder\n\n enter to confirm · esc to cancel";
}

#[cfg(test)]
mod tests {
    use super::drawn::*;
    use super::*;

    fn takes_prompt(agent: Agent, screen: &str) -> bool {
        first_row(agent, screen).is_some()
    }

    #[test]
    fn the_input_line_of_each_agent_is_told_from_a_menu() {
        for screen in [CODEX, CODEX_ULTRA, CODEX_OLDER, "› \n\n  ? for shortcuts"] {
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

    /// What an agent's screen shows after `output`.
    fn read(agent: Agent, output: &str) -> Line {
        let mut screen = Screen::new(44, 16);
        screen.feed(&output.replace('\n', "\r\n"));
        line(agent, &screen)
    }

    const TRY: &str = "Try \"write a test for <filepath>\"";
    const ASK: &str = "Ask Codex to do anything";

    #[test]
    fn a_suggestion_is_told_from_a_text_of_the_person() {
        for (agent, screen, suggestion) in [
            (Agent::Claude, CLAUDE, TRY),
            (Agent::Codex, CODEX, ASK),
            (Agent::Codex, CODEX_ULTRA, ASK),
            (Agent::Codex, CODEX_OLDER, ASK),
        ] {
            let shows = |text: &str| read(agent, &screen.replace(suggestion, text));
            assert_eq!(shows(suggestion), Line::Free);
            for faint in ["Try", "run the tests"] {
                let faint = format!("\x1b[2m{faint}\x1b[22m");
                assert_eq!(shows(&faint), Line::Free, "{faint:?}");
            }
            for text in ["fix it", "3", "Try it again", "/co\x1b[2mmpact\x1b[22m"] {
                assert_eq!(shows(text), Line::Written, "{text:?}");
            }
        }
        assert_eq!(read(Agent::Claude, &CLAUDE.replace(TRY, "")), Line::Free);
    }

    #[test]
    fn a_text_of_several_rows_is_read_to_its_end() {
        let long = "Use Postgres because we already run one for the other service, please";
        for (agent, screen, suggestion) in [
            (Agent::Claude, CLAUDE, TRY),
            (Agent::Codex, CODEX, ASK),
            (Agent::Codex, CODEX_ULTRA, ASK),
        ] {
            for text in [
                long,
                "\n  two",
                "one\n\n  three",
                "this\n  > is quoted\n  here",
                "1. the login\n  2. the logout",
                "above\n────────\n  below",
                "\n  ────────\n  below",
            ] {
                let screen = screen.replace(suggestion, text);
                assert_eq!(read(agent, &screen), Line::Written, "{text}");
                assert!(has_line(agent, &screen), "{text}");
            }
            let faint = screen.replace(suggestion, &format!("\x1b[2m{long}\x1b[22m"));
            assert_eq!(read(agent, &faint), Line::Free);
        }
        assert!(shows(
            Agent::Claude,
            &CLAUDE.replace(TRY, "this\n  > is quoted"),
            "this\n> is quoted"
        ));
    }

    #[test]
    fn a_menu_is_no_input_line() {
        let above = |menu: &str| format!("{CLAUDE}\n\nDo you want to proceed?\n{menu}");
        for (agent, screen) in [
            (Agent::Codex, CODEX_UPDATE.to_owned()),
            (Agent::Codex, CODEX_HOOKS.to_owned()),
            (Agent::Claude, CLAUDE_TRUST.to_owned()),
            (Agent::Claude, above("❯ 1. Yes\n  2. No")),
            (Agent::Claude, above("❯ Yes\n  No")),
            (Agent::Claude, "❯ fix it\n\n● Done.".to_owned()),
            (Agent::Claude, "Loading".to_owned()),
        ] {
            assert!(!has_line(agent, &screen), "{screen}");
            assert_eq!(read(agent, &screen), Line::Unseen, "{screen}");
        }
        // Without lines an empty row can also be the start of a longer text.
        assert_eq!(read(Agent::Claude, "❯ "), Line::Unseen);
    }
}
