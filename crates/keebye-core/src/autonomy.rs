//! What autonomous mode does next in an agent's terminal.
//!
//! Everything is read from the text on the screen. Nothing here has a clock:
//! the time, the local offset and how long the screen has been quiet are
//! passed in with every look.

use serde::{Deserialize, Serialize};

/// The program in the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Agent {
    Claude,
    Codex,
    Shell,
}

/// The same prompt again, after each finished piece of work.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Repeat {
    pub prompt: String,
    /// How often Keebye sends it, 1 to 50.
    pub times: u32,
}

/// What the person switched on for one terminal.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// Wait for the limit to reset, then continue.
    pub keep_going: bool,
    pub repeat: Option<Repeat>,
    /// Hand over to the next account first, when there is one.
    pub switch_account: bool,
}

/// Why autonomous mode ended by itself.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Stop {
    /// The prompt was sent as often as the person asked for.
    RepeatsDone,
    /// Three limits in a row, or six continuations, without finished work.
    TooManyLimits,
    /// The agent's program ended.
    AgentClosed,
    /// A spending limit or empty credits: waiting does not help.
    AccountProblem,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Phase {
    Off,
    /// The agent works or sits at its prompt.
    Watching,
    /// At the limit. Unix seconds, `None` when the screen names no time.
    Waiting {
        until: Option<i64>,
    },
    /// A question or permission prompt is open.
    NeedsYou,
    Stopped {
        reason: Stop,
    },
}

/// One look at the terminal.
#[derive(Clone, Copy, Debug)]
pub struct Seen<'a> {
    /// Unix seconds.
    pub now: i64,
    /// Seconds east of UTC, for the times on the screen.
    pub utc_offset: i32,
    /// `Screen::text`.
    pub screen: &'a str,
    /// Milliseconds since the program last wrote something.
    pub quiet_ms: u64,
    /// The person typed something here and has not pressed Return yet.
    pub drafting: bool,
    /// Another account of the person is ready to take over.
    pub other_account: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Nothing,
    /// Paste the text, then press Return.
    Say(String),
    /// Write these characters as they are: a key press.
    Press(&'static str),
    /// Go on with the same conversation under the next account.
    SwitchAccount,
}

/// Autonomous mode for one terminal.
#[derive(Clone, Debug)]
pub struct Autonomy {
    agent: Agent,
    plan: Plan,
    phase: Phase,
    sent: u32,
}

impl Autonomy {
    pub fn new(agent: Agent, plan: Plan) -> Self {
        let mut autonomy = Self {
            agent,
            plan: Plan::default(),
            phase: Phase::Off,
            sent: 0,
        };
        autonomy.set_plan(plan);
        autonomy
    }

    /// Takes a new plan and starts counting from zero.
    pub fn set_plan(&mut self, plan: Plan) {
        let wanted = plan.keep_going || plan.repeat.is_some() || plan.switch_account;
        let on = wanted && self.agent != Agent::Shell;
        self.plan = plan;
        self.phase = if on { Phase::Watching } else { Phase::Off };
        self.sent = 0;
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// How many prompts Keebye sent on its own under this plan.
    pub fn sent(&self) -> u32 {
        self.sent
    }

    /// The program in the terminal ended.
    pub fn closed(&mut self) {
        if self.phase != Phase::Off {
            self.phase = Phase::Stopped {
                reason: Stop::AgentClosed,
            };
        }
    }

    /// Looks at the terminal and says what to do now. Call it about once a
    /// second; it answers `Nothing` nearly always.
    pub fn observe(&mut self, _seen: &Seen) -> Act {
        Act::Nothing
    }
}

/// What an agent's message says ran out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitKind {
    /// The account's usage. It comes back at the reset time.
    Account,
    /// One model only. The account still works.
    Model,
    /// Money or credits. Waiting does not help.
    Pay,
}

const MODELS: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];

const ACCOUNT_LIMITS: [&str; 12] = [
    "you've hit your limit",
    "you've hit your usage limit",
    "you've hit your 5-hour limit",
    "you've hit your session limit",
    "you've hit your weekly limit",
    "you've reached your usage limit",
    "usage limit reached",
    "5-hour limit reached",
    "session limit reached",
    "weekly limit reached",
    "new messages wait for your usage limit to reset",
    "/upgrade to increase your usage limit",
];

const PAY_LIMITS: [&str; 10] = [
    "spend limit",
    "out of extra usage",
    "out of usage credits",
    "out of credits",
    "monthly limit",
    "monthly usage limit",
    "credit balance is too low",
    "shared budget",
    "individual usage limit",
    "usage credit limit",
];

/// The limit a message names. Only for text that is known to be the agent's
/// own report, such as the text of an error result: a sentence that merely
/// mentions a limit looks the same.
pub fn limit_in(text: &str) -> Option<LimitKind> {
    let text = plain(text);
    if text.contains("usage limit reached · wrapping up") {
        return None;
    }
    let rest = without_model_limits(&text);
    let names = |limits: &[&str]| limits.iter().any(|limit| rest.contains(limit));
    if names(&ACCOUNT_LIMITS) || has_limit_menu(&rest) {
        Some(LimitKind::Account)
    } else if rest != text {
        Some(LimitKind::Model)
    } else if names(&PAY_LIMITS) {
        Some(LimitKind::Pay)
    } else {
        None
    }
}

/// "Weekly limit reached" is about the account, "Opus weekly limit reached"
/// is not, so the second kind has to go before anyone looks for the first.
fn without_model_limits(text: &str) -> String {
    let mut text = text.to_owned();
    for model in MODELS {
        for phrase in [
            format!("you've hit your {model} limit"),
            format!("you've reached your {model} limit"),
            format!("{model} limit reached"),
            format!("{model} weekly limit reached"),
        ] {
            text = text.replace(&phrase, "");
        }
    }
    const FROM: &str = "usage limit for ";
    const TO: &str = "switch to another model";
    if let Some((before, after)) = text.split_once(FROM) {
        if let Some((name, after)) = after.split_once(TO) {
            if name.chars().count() <= 60 {
                return format!("{before}{after}");
            }
        }
    }
    text
}

/// The menu Claude Code opens at the limit. It can be the only sign of it.
fn has_limit_menu(text: &str) -> bool {
    text.split("what do you want to do?").skip(1).any(|after| {
        let options: String = after.chars().take(240).collect();
        let options = options.split('?').next().unwrap_or_default();
        options.contains("wait for limit to reset") || options.contains("continue automatically")
    })
}

/// One line in lower case, without escape sequences and with one spelling for
/// the quotes and dots that differ between versions of the agents.
fn plain(text: &str) -> String {
    let mut line = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => skip_escape(&mut chars),
            '’' => line.push('\''),
            '∙' | '•' => line.push('·'),
            _ => line.extend(c.to_lowercase()),
        }
    }
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn skip_escape(chars: &mut std::str::Chars) {
    match chars.next() {
        Some('[') => {
            chars.find(|c| ('@'..='~').contains(c));
        }
        Some(']') => {
            if chars.find(|c| matches!(c, '\x07' | '\x1b')) == Some('\x1b') {
                chars.next();
            }
        }
        Some(' '..='/') => {
            chars.next();
        }
        _ => {}
    }
}

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// The last second of the year 9999, so that no sum below can overflow.
const LAST_SECOND: i64 = 253_402_300_799;

/// When the limit in a message resets, in unix seconds. Agents print the
/// local time, so a zone in brackets is ignored. The answer lies in the past
/// when the time on the screen has just gone by.
pub fn reset_in(text: &str, now: i64, utc_offset: i32) -> Option<i64> {
    let now = now.clamp(0, LAST_SECOND);
    let offset = i64::from(utc_offset).clamp(-DAY, DAY);
    let text = plain(text);
    if let Some(at) = unix_time(&text) {
        return Some(at);
    }
    let words: Vec<&str> = text
        .split([' ', ',', '('])
        .filter(|word| !word.is_empty())
        .collect();
    let named: Vec<&[&str]> = (0..words.len())
        .filter_map(|i| after_cue(&words, i))
        .collect();
    let wait = named.iter().find_map(|words| duration(words));
    let time = || named.iter().find_map(|words| moment(words, now + offset));
    wait.map(|wait| now + wait)
        .or_else(|| time().map(|local| local - offset))
}

/// `usage limit reached|1730000000`
fn unix_time(text: &str) -> Option<i64> {
    let (_, after) = text.split_once("limit reached|")?;
    let digits = after.split(|c: char| !c.is_ascii_digit()).next()?;
    (digits.len() == 10).then(|| digits.parse().ok()).flatten()
}

/// The words after "resets", "automatically at" or "try again at".
fn after_cue<'a>(words: &'a [&'a str], at: usize) -> Option<&'a [&'a str]> {
    let rest = &words[at + 1..];
    let next = rest.first().copied().unwrap_or_default();
    match words[at] {
        "reset" | "resets" => {}
        "automatically" if next == "at" || next == "in" => {}
        "again" if at > 0 && words[at - 1] == "try" && (next == "at" || next == "in") => {}
        _ => return None,
    }
    Some(if next == "at" { &rest[1..] } else { rest })
}

/// `in 1d 2h 30m`, also with the units written out.
fn duration(words: &[&str]) -> Option<i64> {
    let mut words = words.strip_prefix(&["in"])?.iter().copied();
    let mut total = 0;
    while let Some(word) = words.next() {
        let word = word.trim_end_matches(['.', ')']);
        let digits = word.len() - word.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let (count, unit) = word.split_at(digits);
        let unit = if unit.is_empty() {
            words.next().unwrap_or_default()
        } else {
            unit
        };
        let seconds = match unit.trim_end_matches(['.', ')']) {
            "d" | "day" | "days" => DAY,
            "h" | "hr" | "hrs" | "hour" | "hours" => HOUR,
            "m" | "min" | "mins" | "minute" | "minutes" => 60,
            _ => break,
        };
        // Four digits are plenty; more is not a waiting time.
        let Some(count) = count.parse::<i64>().ok().filter(|count| *count <= 9999) else {
            break;
        };
        total += count * seconds;
    }
    (total > 0).then_some(total)
}

const WEEKDAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];
const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// Where a name stands in the list, written out or cut to three letters or more.
fn named(word: &str, names: &[&str]) -> Option<i64> {
    let index = names
        .iter()
        .position(|name| word.len() >= 3 && name.starts_with(word))?;
    i64::try_from(index).ok()
}

/// `3pm`, `Mon 9am`, `1 Nov`, `Dec 24th, 2026 3:14 PM` as local seconds.
fn moment(words: &[&str], local: i64) -> Option<i64> {
    let (mut weekday, mut month, mut day, mut year, mut time) = (None, None, None, None, None);
    for (i, raw) in words.iter().enumerate() {
        let word = raw.trim_end_matches(['.', ';', ')']);
        if let Some(clock) = clock_time(word, words.get(i + 1).copied().unwrap_or_default()) {
            time = Some(clock);
            break;
        } else if let Some(found) = named(word, &WEEKDAYS) {
            weekday = Some(found);
        } else if let Some(found) = named(word, &MONTHS) {
            month = Some(found + 1);
        } else if let Some(number) = day_or_year(word) {
            if number > 31 {
                year = Some(number);
            } else {
                day = Some(number);
            }
        } else if word != "at" {
            break;
        }
        if word != *raw {
            break;
        }
    }
    let today = local.div_euclid(DAY);
    let midnight = time.unwrap_or(0);
    match (month, day) {
        (Some(month), Some(day)) => Some(on_date(year, month, day, local) * DAY + midnight),
        (None, None) => match weekday {
            Some(weekday) => {
                // 1 January 1970 was a Thursday.
                let ahead = (weekday - (today + 3)).rem_euclid(7);
                let at = (today + ahead) * DAY + midnight;
                Some(if at <= local { at + 7 * DAY } else { at })
            }
            None => Some(next_time(local, time?)),
        },
        _ => None,
    }
}

/// The next such time of day. One that is more than 18 hours away has just
/// gone by: no message names a time that far ahead without its day.
fn next_time(local: i64, time: i64) -> i64 {
    let today = local.div_euclid(DAY) * DAY + time;
    let next = if today <= local { today + DAY } else { today };
    if next - local > 18 * HOUR {
        next - DAY
    } else {
        next
    }
}

/// Seconds since midnight for `3pm`, `3:45 pm` and `15:45`.
fn clock_time(word: &str, next: &str) -> Option<i64> {
    let half = |text: &str| match text.trim_end_matches(['.', ';', ')']) {
        "am" => Some(0),
        "pm" => Some(12),
        _ => None,
    };
    let digits = word.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let after = &word[digits.len()..];
    let half = if after.is_empty() {
        half(next)
    } else {
        Some(half(after)?)
    };
    let (hour, minute) = match digits.split_once(':') {
        Some((hour, minute)) if minute.len() == 2 => (hour, minute.parse::<i64>().ok()?),
        Some(_) => return None,
        None if half.is_none() => return None,
        None => (digits, 0),
    };
    let hour: i64 = hour.parse().ok()?;
    let hour = match half {
        Some(half) if (1..=12).contains(&hour) => hour % 12 + half,
        None if (0..24).contains(&hour) => hour,
        _ => return None,
    };
    (0..60)
        .contains(&minute)
        .then_some(hour * HOUR + minute * 60)
}

/// `24`, `24th` or `2026`.
fn day_or_year(word: &str) -> Option<i64> {
    let digits = ["st", "nd", "rd", "th"]
        .iter()
        .find_map(|end| word.strip_suffix(end))
        .unwrap_or(word);
    let number = digits.parse().ok()?;
    matches!(number, 1..=31 | 1970..=9998).then_some(number)
}

/// The day number of a date. Without a year it is the next such date, or
/// yesterday's, which has only just passed.
fn on_date(year: Option<i64>, month: i64, day: i64, local: i64) -> i64 {
    if let Some(year) = year {
        return day_number(year, month, day);
    }
    let yesterday = local.div_euclid(DAY) - 1;
    let about_now = 1970 + yesterday * 400 / 146_097;
    let mut dates = (about_now - 1..).map(|year| day_number(year, month, day));
    dates.find(|date| *date >= yesterday).unwrap_or(yesterday)
}

/// Days from 1 January 1970 to a date of the Gregorian calendar.
fn day_number(year: i64, month: i64, day: i64) -> i64 {
    // Counting from March puts the leap day at the end of the year.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let leap_days = year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    year * 365 + leap_days + (month * 153 + 2) / 5 + day - 1 - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 22 December 2026, a Tuesday, 14:00 in Bucharest.
    const EET: i32 = 2 * 3600;
    const NOW: i64 = 1_797_940_800;

    /// Local time in Bucharest as unix seconds.
    fn local(year: i64, month: i64, day: i64, hour: i64, minute: i64) -> i64 {
        day_number(year, month, day) * DAY + hour * HOUR + minute * 60 - i64::from(EET)
    }

    /// Month, day, hour and minute on the local clock of 2026.
    type Reset = Option<(i64, i64, i64, i64)>;

    /// What both agents print at the account's limit, and the reset it names.
    const ACCOUNT: &[(&str, Reset)] = &[
        ("You've hit your limit · resets in 2h", Some((12, 22, 16, 0))),
        ("You’ve hit your limit · resets 3pm (Europe/Bucharest)", Some((12, 22, 15, 0))),
        ("You've hit your usage limit", None),
        (
            "You've hit your 5-hour limit · resets 5:30am (Europe/Bucharest)",
            Some((12, 23, 5, 30)),
        ),
        ("You've hit your session limit · resets 3:45pm", Some((12, 22, 15, 45))),
        ("You've hit your weekly limit · resets Mon 12:00am", Some((12, 28, 0, 0))),
        (
            "Usage limit reached · continuing automatically at 5:30am · esc to cancel",
            Some((12, 23, 5, 30)),
        ),
        (
            "Usage limit reached · limit resets 3:45pm\nContinuing automatically at 3:45pm · esc to cancel",
            Some((12, 22, 15, 45)),
        ),
        (
            "Usage limit reached again · set to continue automatically at 9pm",
            Some((12, 22, 21, 0)),
        ),
        ("5-hour limit reached ∙ resets 3pm", Some((12, 22, 15, 0))),
        ("Session limit reached ∙ resets 3pm", Some((12, 22, 15, 0))),
        ("Weekly limit reached ∙ resets Mon 9am", Some((12, 28, 9, 0))),
        (
            "Your limit will reset at 3pm. New messages wait for your usage limit to reset.",
            Some((12, 22, 15, 0)),
        ),
        ("/upgrade to increase your usage limit.", None),
        (
            "\x1b[31mYou've hit your\x1b[0m\r\n  limit · resets in 2h",
            Some((12, 22, 16, 0)),
        ),
        (
            "What do you want to do?\n❯ 1. Stop and wait for limit to reset\n  2. Don’t continue automatically\n  3. Switch to usage credits\n  4. Upgrade your plan\nEnter to confirm · Esc to cancel",
            None,
        ),
        (
            "What do you want to do?\n❯ 1. Wait here, then continue automatically at 5:30am\n  2. Upgrade your plan",
            Some((12, 23, 5, 30)),
        ),
        (
            "What do you want to do?\n  1. Adjust monthly spend limit\n❯ 2. Wait for limit to reset\n  3. Upgrade to Max or Ultra for higher session limits every month",
            None,
        ),
        (
            "You’ve hit your usage limit. Upgrade to Plus to continue using Codex (https://chatgpt.com/explore/plus), or try again at 3:14 PM.",
            Some((12, 22, 15, 14)),
        ),
        (
            "You’ve hit your usage limit. Visit https://chatgpt.com/codex/settings/usage to purchase more credits or try again at Dec 24th, 2026 3:14 PM.",
            Some((12, 24, 15, 14)),
        ),
        (
            "You’ve hit your usage limit. To get more access now, send a request to your admin or try again at 3:14 PM.",
            Some((12, 22, 15, 14)),
        ),
        ("You’ve hit your usage limit. Try again at 3:14 PM.", Some((12, 22, 15, 14))),
        (
            "Usage limit reached. You've reached your usage limit. Increase your limits to continue using codex.",
            None,
        ),
    ];

    const MODEL: &[&str] = &[
        "You've hit your Opus limit · resets Mon 9am",
        "You've hit your Sonnet limit · resets 3:45pm",
        "You've reached your Fable limit.",
        "Fable limit reached · continuing on Sonnet 5",
        "Fable weekly limit reached ∙ resets Mon 9am",
        "Opus weekly limit reached ∙ resets Mon 9am",
        "Opus limit reached ∙ now using Sonnet",
        "You’ve hit your usage limit for gpt-5.3-codex. Switch to another model now, or try again at 3:14 PM.",
    ];

    const PAY: &[&str] = &[
        "You've hit your monthly spend limit. See Usage in Settings",
        "You've hit your org's monthly spend limit",
        "You're out of extra usage · resets 1 Nov",
        "Usage credit limit reached",
        "You're out of credits. Your workspace is out of credits. Add credits to continue using Codex.",
        "Credit balance is too low",
    ];

    const HARMLESS: &[&str] = &[
        "",
        "Usage limit reached · wrapping up · limit resets 3:45pm · clau.de/wrap-up",
        "You've hit your fast limit · resets in 2h",
        "Implemented the rate limit reached handler in src/api.ts",
        "Your Claude Code trial has ended.\nWhat do you want to do?\n❯ 1. Upgrade your plan\n  2. Exit",
        "What do you want to do? Tell me and I will wait for your answer.",
        "API Error: Server is temporarily limiting requests (not your usage limit)",
        "Your usage limit has reset",
        "Usage limit reset · Continuing automatically",
        "Usage limit available again · continuing now",
        "Approaching rate limits",
    ];

    #[test]
    fn a_message_names_the_limit_it_is_about() {
        for (text, _) in ACCOUNT {
            assert_eq!(limit_in(text), Some(LimitKind::Account), "{text}");
        }
        assert_eq!(
            limit_in("Claude AI usage limit reached|1730000000"),
            Some(LimitKind::Account)
        );
        for text in MODEL {
            assert_eq!(limit_in(text), Some(LimitKind::Model), "{text}");
        }
        for text in PAY {
            assert_eq!(limit_in(text), Some(LimitKind::Pay), "{text}");
        }
        for text in HARMLESS {
            assert_eq!(limit_in(text), None, "{text}");
        }
    }

    #[test]
    fn a_message_names_its_reset_time() {
        assert_eq!(NOW, local(2026, 12, 22, 14, 0));
        for (text, reset) in ACCOUNT {
            let reset =
                reset.map(|(month, day, hour, minute)| local(2026, month, day, hour, minute));
            assert_eq!(reset_in(text, NOW, EET), reset, "{text}");
        }
    }

    #[test]
    fn every_way_to_write_a_reset_time_is_read() {
        for (text, reset) in [
            ("usage limit reached|1730000000", Some(1_730_000_000)),
            ("usage limit reached|17300", None),
            ("resets in 45m", Some(NOW + 45 * 60)),
            ("resets in 1d 2h 30m", Some(NOW + 26 * HOUR + 30 * 60)),
            (
                "resets in 2 hours 5 minutes.",
                Some(NOW + 2 * HOUR + 5 * 60),
            ),
            ("try again in 3h", Some(NOW + 3 * HOUR)),
            ("resets in a moment", None),
            ("resets in 99999999999999999999h", None),
            ("resets 3 pm", Some(local(2026, 12, 22, 15, 0))),
            ("RESETS 3:45 PM", Some(local(2026, 12, 22, 15, 45))),
            ("resets at 15:45", Some(local(2026, 12, 22, 15, 45))),
            ("resets 12am", Some(local(2026, 12, 23, 0, 0))),
            ("resets 12:30am", Some(local(2026, 12, 23, 0, 30))),
            ("resets 12:05pm", Some(local(2026, 12, 22, 12, 5))),
            ("resets Friday at 9am", Some(local(2026, 12, 25, 9, 0))),
            ("resets Sat", Some(local(2026, 12, 26, 0, 0))),
            ("resets 24 Dec 9am", Some(local(2026, 12, 24, 9, 0))),
            (
                "resets December 24 at 9:15 am",
                Some(local(2026, 12, 24, 9, 15)),
            ),
            ("resets Jan 1st, 2027, 3pm", Some(local(2027, 1, 1, 15, 0))),
            ("resets Feb 29th, 2028", Some(local(2028, 2, 29, 0, 0))),
            ("resets 13pm", None),
            ("resets 0am", None),
            ("resets 3:75pm", None),
            ("resets 25:10", None),
            ("resets 24", None),
            ("resets Dec", None),
            ("resets soon", None),
            ("wait for limit to reset 2. don't continue", None),
            ("the test starts at 3pm", None),
        ] {
            assert_eq!(reset_in(text, NOW, EET), reset, "{text}");
        }
    }

    #[test]
    fn a_time_that_has_just_passed_is_not_tomorrow() {
        let reads = |text, now| reset_in(text, now, EET);
        let three = local(2026, 12, 22, 15, 0);
        assert_eq!(reads("resets 3pm", three - 1), Some(three));
        assert_eq!(reads("resets 3pm", three + 60), Some(three));
        assert_eq!(reads("resets 3pm", three + 5 * HOUR), Some(three));
        // Half a day later it can only be the next one.
        assert_eq!(reads("resets 3pm", three + 12 * HOUR), Some(three + DAY));
        // Just before midnight, just after it, and across it.
        let midnight = local(2026, 12, 23, 0, 0);
        assert_eq!(reads("resets 12am", midnight - 60), Some(midnight));
        assert_eq!(reads("resets 12am", midnight + 60), Some(midnight));
        assert_eq!(reads("resets 11:59pm", midnight + 60), Some(midnight - 60));
        assert_eq!(reads("resets 1am", midnight - 60), Some(midnight + HOUR));
    }

    #[test]
    fn a_day_of_the_week_or_a_date_is_the_next_such_day() {
        let tuesday = local(2026, 12, 22, 9, 0);
        assert_eq!(reset_in("resets Tue 9am", tuesday - 60, EET), Some(tuesday));
        assert_eq!(
            reset_in("resets Tue 9am", tuesday + 60, EET),
            Some(tuesday + 7 * DAY)
        );
        assert_eq!(
            reset_in("resets Mon 9am", NOW, EET),
            Some(local(2026, 12, 28, 9, 0))
        );
        assert_eq!(
            reset_in("resets 2 Jan 9am", NOW, EET),
            Some(local(2027, 1, 2, 9, 0))
        );
        assert_eq!(
            reset_in("resets 1 Nov", NOW, EET),
            Some(local(2027, 11, 1, 0, 0))
        );
        // The day itself: it has just begun, nobody means next year.
        assert_eq!(
            reset_in("resets 22 Dec", NOW, EET),
            Some(local(2026, 12, 22, 0, 0))
        );
    }

    #[test]
    fn the_local_offset_decides_which_moment_a_time_is() {
        let utc = |hour, minute| local(2026, 12, 22, hour, minute) + i64::from(EET);
        assert_eq!(reset_in("resets 3pm", NOW, 0), Some(utc(15, 0)));
        assert_eq!(
            reset_in("resets 6pm", NOW, 5 * 3600 + 1800),
            Some(utc(12, 30))
        );
        assert_eq!(reset_in("resets 11am", NOW, -5 * 3600), Some(utc(16, 0)));
        assert_eq!(
            reset_in("resets in 2h", NOW, -5 * 3600),
            Some(NOW + 2 * HOUR)
        );
    }

    #[test]
    fn dates_agree_with_the_calendar() {
        assert_eq!(day_number(1970, 1, 1), 0);
        assert_eq!(day_number(2000, 2, 29), 11_016);
        assert_eq!(day_number(2000, 3, 1), 11_017);
        assert_eq!(day_number(2100, 3, 1) - day_number(2100, 2, 28), 1);
        for (text, now) in [
            ("resets 31 Dec 11pm", day_number(2027, 1, 1) * DAY),
            ("resets 1 Jan 1am", day_number(2026, 12, 31) * DAY),
        ] {
            let at = reset_in(text, now, 0).unwrap();
            assert!((at - now).abs() <= 25 * HOUR, "{text}");
        }
    }

    #[test]
    fn a_strange_clock_or_text_does_no_harm() {
        for now in [i64::MIN, -1, 0, i64::MAX] {
            for offset in [i32::MIN, 0, i32::MAX] {
                for text in [
                    "resets 3pm",
                    "resets Mon 9am",
                    "resets 31 Dec 11:59pm",
                    "resets Dec 31 9998",
                    "resets in 9999d",
                    "limit reached|9999999999",
                    "resets é 3é pm in é2h",
                    "\x1b",
                    "\x1b[",
                    "\x1b]",
                ] {
                    let _ = (limit_in(text), reset_in(text, now, offset));
                }
            }
        }
    }
}
