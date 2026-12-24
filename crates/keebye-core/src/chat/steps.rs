//! What the agent does between its words, one line for steps of the same kind:
//! "Reading settings.css" and in the end "Read 4 files".

use super::{Icon, Log, Progress};
use crate::excerpt::{clip, shorten};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    Read,
    Change,
    /// Through the files.
    Search,
    Web,
    /// One page of the web.
    Open,
    Run,
    /// A tool that Keebye does not know.
    Use,
    /// A list of steps, with how far it is.
    Plan,
}

/// Most characters of a file name, a command or a search in the line.
const MOST_WHAT: usize = 60;
/// Most bytes behind the line.
const MOST_DETAIL: usize = 4096;

/// The steps of one turn.
#[derive(Debug, Default)]
pub struct Steps(Vec<Group>);

#[derive(Debug)]
struct Group {
    seq: u32,
    doing: Doing,
    parts: Vec<Part>,
}

#[derive(Debug)]
struct Part {
    id: String,
    /// A file, a command, a search. Empty as long as it is not known.
    what: String,
    /// The same at full length, when that says more.
    whole: Option<String>,
    state: Progress,
    /// Why it failed.
    why: String,
}

impl Steps {
    /// A step begins, or more is known about the one with this `id`.
    pub fn begin(
        &mut self,
        log: &mut Log,
        id: &str,
        doing: Doing,
        what: &str,
        whole: Option<&str>,
    ) {
        let what = shorten(what, MOST_WHAT);
        let whole = whole
            .map(str::trim)
            .filter(|whole| !whole.is_empty() && *whole != what)
            .map(str::to_owned);
        if let Some((group, at)) = self.find(id) {
            let part = &mut group.parts[at];
            (part.what, part.whole) = (what, whole);
            return group.show(log);
        }
        let part = Part {
            id: id.to_owned(),
            what,
            whole,
            // A plan is said, it does not run.
            state: if doing == Doing::Plan {
                Progress::Done
            } else {
                Progress::Running
            },
            why: String::new(),
        };
        let same = |group: &&mut Group| {
            group.doing == doing && doing != Doing::Plan && log.is_among_last_steps(group.seq)
        };
        if let Some(group) = self.0.iter_mut().find(same) {
            group.parts.push(part);
            return group.show(log);
        }
        let mut group = Group {
            seq: 0,
            doing,
            parts: vec![part],
        };
        group.seq = log.step(None, group.icon(), group.line(), None, group.state());
        group.show(log);
        self.0.push(group);
    }

    /// The step is over. `why` says how it failed.
    pub fn end(&mut self, log: &mut Log, id: &str, why: Option<&str>) {
        if let Some((group, at)) = self.find(id) {
            let part = &mut group.parts[at];
            part.state = match why {
                Some(_) => Progress::Failed,
                None => Progress::Done,
            };
            part.why = shorten(why.unwrap_or_default(), MOST_WHAT * 2);
            group.show(log);
        }
    }

    /// The turn went well, so nothing runs any more.
    pub fn settle(&mut self, log: &mut Log) {
        for mut group in self.0.drain(..) {
            let mut late = false;
            for part in &mut group.parts {
                if part.state == Progress::Running {
                    part.state = Progress::Done;
                    late = true;
                }
            }
            if late {
                group.show(log);
            }
        }
    }

    fn find(&mut self, id: &str) -> Option<(&mut Group, usize)> {
        self.0.iter_mut().find_map(|group| {
            let at = group.parts.iter().position(|part| part.id == id)?;
            Some((group, at))
        })
    }
}

impl Group {
    fn icon(&self) -> Icon {
        match self.doing {
            Doing::Read => Icon::Read,
            Doing::Change => Icon::Edit,
            Doing::Search => Icon::Search,
            Doing::Web | Doing::Open => Icon::Web,
            Doing::Run | Doing::Use => Icon::Run,
            Doing::Plan => Icon::Think,
        }
    }

    fn state(&self) -> Progress {
        let any = |state| self.parts.iter().any(|part| part.state == state);
        if any(Progress::Running) {
            Progress::Running
        } else if any(Progress::Done) {
            Progress::Done
        } else {
            Progress::Failed
        }
    }

    /// How many files, commands or searches. A file that was read twice is one.
    fn count(&self) -> usize {
        let twice = |at: usize| {
            let same = |part: &Part| {
                part.whole.as_ref().unwrap_or(&part.what)
                    == self.parts[at]
                        .whole
                        .as_ref()
                        .unwrap_or(&self.parts[at].what)
            };
            matches!(self.doing, Doing::Read | Doing::Change) && self.parts[..at].iter().any(same)
        };
        (0..self.parts.len()).filter(|at| !twice(*at)).count()
    }

    fn line(&self) -> String {
        let state = self.state();
        // While it works, the line follows it.
        let now = self.parts.iter().rfind(|part| part.state == state);
        match (state, now, self.count()) {
            (Progress::Running, Some(part), _) | (_, Some(part), 1) => {
                one(self.doing, state, &part.what)
            }
            (_, _, count) => many(self.doing, state, count),
        }
    }

    fn detail(&self) -> Option<String> {
        if let [part] = &self.parts[..] {
            if part.why.is_empty() {
                return part.whole.as_deref().map(|whole| clip(whole, MOST_DETAIL));
            }
        }
        let line = |part: &Part| {
            let whole = part.whole.as_ref().unwrap_or(&part.what);
            match part.why.as_str() {
                "" => whole.clone(),
                why => format!("{whole}: {why}"),
            }
        };
        let lines: Vec<_> = self.parts.iter().map(line).collect();
        Some(clip(&lines.join("\n"), MOST_DETAIL))
    }

    fn show(&self, log: &mut Log) {
        log.step(
            Some(self.seq),
            self.icon(),
            self.line(),
            self.detail(),
            self.state(),
        );
    }
}

fn one(doing: Doing, state: Progress, what: &str) -> String {
    use {Doing::*, Progress::*};
    let named = !what.is_empty();
    let (verb, unnamed) = match (doing, state) {
        (Read, Running) => ("Reading ", "a file"),
        (Read, Done) => ("Read ", "a file"),
        (Read, Failed) => ("Could not read ", "a file"),
        (Change, Running) => ("Changing ", "a file"),
        (Change, Done) => ("Changed ", "a file"),
        (Change, Failed) => ("Could not change ", "a file"),
        (Search, Running) if named => ("Searching for ", ""),
        (Search, Running) => ("Searching ", "the files"),
        (Search, Done) if named => ("Searched for ", ""),
        (Search, Done) => ("Searched ", "the files"),
        (Search, Failed) if named => ("Could not search for ", ""),
        (Search, Failed) => ("Could not search ", "the files"),
        (Web, Running) if named => ("Searching the web for ", ""),
        (Web, Running) => ("Searching ", "the web"),
        (Web, Done) if named => ("Searched the web for ", ""),
        (Web, Done) => ("Searched ", "the web"),
        (Web, Failed) if named => ("Could not search the web for ", ""),
        (Web, Failed) => ("Could not search ", "the web"),
        (Open, Running) => ("Opening ", "a page"),
        (Open, Done) => ("Opened ", "a page"),
        (Open, Failed) => ("Could not open ", "a page"),
        (Run, Running) => ("Running ", "a command"),
        (Run, Done) => ("Ran ", "a command"),
        (Run, Failed) => ("This command failed: ", "no name"),
        (Use, Running) => ("Using ", "a tool"),
        (Use, Done) => ("Used ", "a tool"),
        (Use, Failed) => ("Could not use ", "a tool"),
        (Plan, _) => ("Plan: ", "no steps yet"),
    };
    format!("{verb}{}", if named { what } else { unnamed })
}

fn many(doing: Doing, state: Progress, count: usize) -> String {
    let failed = state == Progress::Failed;
    match doing {
        Doing::Read if failed => format!("Could not read {count} files"),
        Doing::Read => format!("Read {count} files"),
        Doing::Change if failed => format!("Could not change {count} files"),
        Doing::Change => format!("Changed {count} files"),
        Doing::Search if failed => format!("{count} searches failed"),
        Doing::Search => format!("Searched the files {count} times"),
        Doing::Web if failed => format!("{count} web searches failed"),
        Doing::Web => format!("Searched the web {count} times"),
        Doing::Open if failed => format!("Could not open {count} pages"),
        Doing::Open => format!("Opened {count} pages"),
        Doing::Run if failed => format!("{count} commands failed"),
        Doing::Run => format!("Ran {count} commands"),
        Doing::Use if failed => format!("Could not use {count} tools"),
        Doing::Use | Doing::Plan => format!("Used {count} tools"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{Item, Tone};

    const AT: &str = "2026-12-24T09:00:00Z";

    /// The steps in `log`: number, line, detail, state.
    fn shown(log: &Log) -> Vec<(u32, &str, Option<&str>, Progress)> {
        let step = |item| match item {
            &Item::Step {
                seq,
                ref text,
                ref detail,
                state,
                ..
            } => Some((seq, text.as_str(), detail.as_deref(), state)),
            _ => None,
        };
        log.items().iter().filter_map(step).collect()
    }

    #[test]
    fn files_that_are_read_after_another_are_one_line() {
        let (mut log, mut steps) = (Log::default(), Steps::default());
        log.you("Look around", AT);
        log.think();
        steps.begin(&mut log, "a", Doing::Read, "", None);
        assert_eq!(
            shown(&log),
            [(2, "Reading a file", None, Progress::Running)]
        );
        steps.begin(&mut log, "a", Doing::Read, "a.css", Some("src/a.css"));
        let line = (2, "Reading a.css", Some("src/a.css"), Progress::Running);
        assert_eq!(shown(&log), [line]);
        steps.end(&mut log, "a", None);
        let line = (2, "Read a.css", Some("src/a.css"), Progress::Done);
        assert_eq!(shown(&log), [line]);

        for id in ["b", "c"] {
            steps.begin(&mut log, id, Doing::Read, "b.css", None);
        }
        assert_eq!(shown(&log)[0].1, "Reading b.css");
        steps.end(&mut log, "b", None);
        assert_eq!(shown(&log)[0].3, Progress::Running);
        steps.end(&mut log, "c", None);
        let all = Some("src/a.css\nb.css\nb.css");
        assert_eq!(shown(&log), [(2, "Read 2 files", all, Progress::Done)]);
    }

    #[test]
    fn each_kind_of_step_has_its_line_until_the_agent_speaks() {
        let (mut log, mut steps) = (Log::default(), Steps::default());
        for (id, doing, what) in [
            ("1", Doing::Search, "\"pill\""),
            ("2", Doing::Read, "a.css"),
            ("3", Doing::Search, "\"tray\""),
            ("4", Doing::Read, "b.css"),
        ] {
            steps.begin(&mut log, id, doing, what, None);
            steps.end(&mut log, id, None);
        }
        let lines: Vec<_> = shown(&log).iter().map(|step| step.1).collect();
        assert_eq!(lines, ["Searched the files 2 times", "Read 2 files"]);

        log.answer("Found it.", AT);
        steps.begin(&mut log, "5", Doing::Read, "c.css", None);
        assert_eq!(shown(&log).last().unwrap().1, "Reading c.css");
        assert_eq!(shown(&log).len(), 3);
        // What was still running above the words finds its line.
        steps.end(&mut log, "4", Some("gone"));
        assert_eq!(shown(&log)[1].2, Some("a.css\nb.css: gone"));
    }

    #[test]
    fn a_line_has_failed_when_nothing_in_it_went_well() {
        let (mut log, mut steps) = (Log::default(), Steps::default());
        steps.begin(&mut log, "1", Doing::Run, "cargo test", None);
        steps.end(&mut log, "1", Some("Exit 101"));
        let line = (
            1,
            "This command failed: cargo test",
            Some("cargo test: Exit 101"),
            Progress::Failed,
        );
        assert_eq!(shown(&log), [line]);
        steps.begin(&mut log, "2", Doing::Run, "cargo fmt", None);
        steps.end(&mut log, "2", None);
        assert_eq!(shown(&log)[0].1, "Ran 2 commands");
        assert_eq!(shown(&log)[0].3, Progress::Done);
    }

    #[test]
    fn what_never_reported_its_end_is_done_with_the_turn() {
        let (mut log, mut steps) = (Log::default(), Steps::default());
        steps.begin(&mut log, "1", Doing::Web, "tauri tray", None);
        steps.settle(&mut log);
        assert_eq!(shown(&log)[0].1, "Searched the web for tauri tray");
        assert_eq!(shown(&log)[0].3, Progress::Done);
        steps.end(&mut log, "unknown", None);
        log.note(Tone::Info, "Bye", None);
        assert_eq!(shown(&log).len(), 1);
    }

    #[test]
    fn a_plan_says_how_far_it_is_and_never_runs() {
        let (mut log, mut steps) = (Log::default(), Steps::default());
        steps.begin(&mut log, "p", Doing::Plan, "0 of 2 done", Some("One\nTwo"));
        steps.begin(&mut log, "p", Doing::Plan, "1 of 2 done", Some("One\nTwo"));
        let line = (1, "Plan: 1 of 2 done", Some("One\nTwo"), Progress::Done);
        assert_eq!(shown(&log), [line]);
        log.note(Tone::Info, "It keeps its place", None);
        assert_eq!(log.items().len(), 2);
    }

    #[test]
    fn a_long_command_is_short_in_the_line_and_cut_behind_it() {
        let (mut log, mut steps) = (Log::default(), Steps::default());
        let long = "echo ăș ".repeat(2000);
        steps.begin(&mut log, "1", Doing::Run, &long, Some(&long));
        let (_, text, detail, _) = shown(&log)[0];
        assert!(text.chars().count() <= MOST_WHAT + 20 && text.ends_with('…'));
        assert!(detail.unwrap().len() <= MOST_DETAIL);
    }
}
