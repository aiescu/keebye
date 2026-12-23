//! Whether a coding agent works, told from when it prints.
//!
//! Nothing here has a clock. Every time is passed in, in milliseconds on any
//! steady clock.

/// Output this soon after a key is its echo, not work.
const ECHO: u64 = 400;
/// Output has to go on for this long to count as work. One redraw does not.
const WORK: u64 = 1_500;
/// Both agents move something on the screen every second while they work.
const QUIET: u64 = 4_000;

/// What the output alone tells about an agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    /// Nothing since it started, or since the person went on.
    Nothing,
    Working,
    /// It has worked, and prints nothing now. That can also be a pause.
    Quiet,
}

/// Whether an agent works, told from when it prints.
#[derive(Clone, Debug, Default)]
pub struct Activity {
    typed: Option<u64>,
    since: u64,
    last: Option<u64>,
    worked: bool,
}

impl Activity {
    /// The program printed something at `now`.
    pub fn output(&mut self, now: u64) {
        if self.typed.is_some_and(|at| now.saturating_sub(at) < ECHO) {
            return;
        }
        if self.last.is_none_or(|at| now.saturating_sub(at) > QUIET) {
            self.since = now;
        }
        self.last = Some(now);
        self.worked |= now.saturating_sub(self.since) >= WORK;
    }

    /// The person typed something at `now`.
    pub fn typed(&mut self, now: u64) {
        self.typed = Some(now);
        // They have seen the result and go on.
        if self.at(now) == Doing::Quiet {
            self.worked = false;
        }
    }

    pub fn at(&self, now: u64) -> Doing {
        // A program that only draws its screen again, after a click or a new
        // size, has not gone back to work.
        let works = self.last.is_some_and(|last| {
            now.saturating_sub(last) < QUIET && last.saturating_sub(self.since) >= WORK
        });
        match (works, self.worked) {
            (true, _) => Doing::Working,
            (false, true) => Doing::Quiet,
            (false, false) => Doing::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000_000;

    /// An agent that printed every 100 ms for `length`, until `quiet` ago.
    fn worked(quiet: u64, length: u64) -> Activity {
        let mut activity = Activity::default();
        for at in (NOW - quiet - length..=NOW - quiet).step_by(100) {
            activity.output(at);
        }
        activity
    }

    #[test]
    fn steady_output_is_work_and_ends_with_silence() {
        assert_eq!(worked(100, 3_000).at(NOW), Doing::Working);
        assert_eq!(worked(5_000, 3_000).at(NOW), Doing::Quiet);
        assert_eq!(Activity::default().at(NOW), Doing::Nothing);
    }

    #[test]
    fn a_single_redraw_and_the_echo_of_typing_are_not_work() {
        assert_eq!(worked(100, 300).at(NOW), Doing::Nothing);
        let mut typing = Activity::default();
        for at in (NOW - 6_000..NOW).step_by(200) {
            typing.typed(at);
            typing.output(at + 20);
        }
        assert_eq!(typing.at(NOW), Doing::Nothing);
    }

    #[test]
    fn typing_after_the_work_takes_the_result_as_seen() {
        let mut activity = worked(5_000, 3_000);
        activity.typed(NOW);
        assert_eq!(activity.at(NOW + 10), Doing::Nothing);
    }

    #[test]
    fn an_agent_that_draws_its_screen_again_has_not_gone_back_to_work() {
        let mut activity = worked(60_000, 3_000);
        activity.output(NOW);
        activity.output(NOW + 300);
        assert_eq!(activity.at(NOW + 400), Doing::Quiet);
        for at in (NOW + 1_000..=NOW + 3_000).step_by(500) {
            activity.output(at);
        }
        assert_eq!(activity.at(NOW + 3_200), Doing::Working);
    }
}
