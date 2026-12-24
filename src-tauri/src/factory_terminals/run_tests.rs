//! What is written down of a run while it goes on, for the time after Keebye was
//! closed.
use super::*;
use keebye_core::run_record::{Record, State};

impl Desk {
    /// The latest that was written down of a run.
    fn kept(&self, id: &str) -> Option<Record> {
        let runs = self.notes.runs.lock().unwrap();
        let own = runs.iter().rev().find(|(_, run)| run.id == id);
        own.map(|(_, run)| run.clone())
    }

    fn until_kept(&self, id: &str, state: State) -> Record {
        let deadline = Instant::now() + PATIENCE;
        loop {
            self.look_at(MIDNIGHT, 0);
            let kept = self.kept(id).unwrap();
            if kept.state == state {
                return kept;
            }
            assert!(Instant::now() < deadline, "no {state:?}: {kept:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Works until it gets a line, then rests at its prompt.
const WORKS: &str = "printf '❯ Fix it\\r\\n✻ Working… (esc to interrupt)\\r\\n'; read line; \
     printf '\\033[2J\\033[H● The key is hunter2.\\r\\n\\r\\n❯ '; read line; exit 0";

#[test]
fn a_run_is_written_down_without_what_the_terminal_showed() {
    let desk = Desk::new();
    let id = desk.open(Agent::Claude, WORKS, Some("Fix it")).unwrap();
    let first = desk.kept(&id).unwrap();
    assert_eq!(first.prompt.as_deref(), Some("Fix it"));
    assert_eq!(first.conversation.as_deref(), Some(CONVERSATION));
    // Nothing was said in it yet, so there is nothing to open again.
    assert!(!first.began);
    assert!(desk.until_kept(&id, State::Working).began);
    desk.live(&id).input("\r".into()).unwrap();
    desk.until_text(&id, "hunter2");
    desk.look_at(MIDNIGHT, 1);
    assert_eq!(desk.until_kept(&id, State::Resting).state, State::Resting);
    desk.live(&id).input("\r".into()).unwrap();
    desk.until_ended(&id);
    assert_eq!(desk.kept(&id).unwrap().state, State::Ended);
    let runs = desk.notes.runs.lock().unwrap();
    for (owner, run) in runs.iter() {
        assert!(*owner == ana());
        assert!(!serde_json::to_string(run).unwrap().contains("hunter2"));
    }
}

#[test]
fn nothing_new_is_not_written_down_again() {
    let desk = Desk::new();
    let id = desk.open(Agent::Claude, WORKS, None).unwrap();
    desk.until_kept(&id, State::Working);
    let count = || desk.notes.runs.lock().unwrap().len();
    let before = count();
    for _ in 0..5 {
        desk.look_at(MIDNIGHT, 0);
    }
    assert_eq!(count(), before);
}

#[test]
fn a_closed_terminal_is_forgotten_for_good() {
    let desk = Desk::new();
    let id = desk.open(Agent::Claude, WORKS, None).unwrap();
    let live = desk.live(&id);
    desk.terminals.close(&id).unwrap();
    let count = desk.notes.runs.lock().unwrap().len();
    desk.until("end", &id, |_| !live.running());
    live.keep();
    assert_eq!(desk.notes.runs.lock().unwrap().len(), count);
    assert_eq!(*desk.notes.forgotten.lock().unwrap(), [id]);
}

#[test]
fn quitting_writes_down_the_work_it_interrupts() {
    let desk = Desk::new();
    let id = desk.open(Agent::Claude, WORKS, None).unwrap();
    let live = desk.live(&id);
    desk.until_kept(&id, State::Working);
    let before = desk.notes.runs.lock().unwrap().len();
    desk.terminals.quit();
    desk.until("end", &id, |_| !live.running());
    let kept = desk.kept(&id).unwrap();
    assert_eq!(kept.state, State::Working);
    assert!(kept.goes_on());
    assert_eq!(desk.notes.runs.lock().unwrap().len(), before + 1);
    assert!(desk.notes.forgotten.lock().unwrap().is_empty());
}

#[test]
fn a_shell_is_no_run() {
    let desk = Desk::new();
    let id = desk.open(Agent::Shell, "exit 0", None).unwrap();
    desk.until_ended(&id);
    desk.terminals.close(&id).unwrap();
    assert!(desk.notes.runs.lock().unwrap().is_empty());
}

#[test]
fn an_agent_that_the_person_only_signs_in_to_is_no_run() {
    let desk = Desk::new();
    let about = About {
        project: String::new(),
        ..about(Agent::Claude)
    };
    let size = pty::size(80, 24);
    let opened = desk
        .terminals
        .open(about, script("exit 0"), None, size, ana());
    let id = opened.unwrap().id;
    desk.until_ended(&id);
    assert!(desk.notes.runs.lock().unwrap().is_empty());
}

#[test]
fn a_new_conversation_in_the_same_terminal_is_not_the_old_one() {
    let desk = Desk::new();
    let code = format!(
        "printf '❯ Fix it\\r\\n✻ Working… (esc to interrupt)\\r\\n'; read line; \
         printf '\\033[2J\\033[H❯ /clear\\r\\n  ⎿  (no content)\\r\\n\\r\\n❯ '; {}",
        "read line"
    );
    let id = desk.open(Agent::Claude, &code, None).unwrap();
    assert!(desk.until_kept(&id, State::Working).conversation.is_some());
    desk.live(&id).input("\r".into()).unwrap();
    desk.until_text(&id, "no content");
    let kept = desk.until_kept(&id, State::Resting);
    assert_eq!((kept.conversation, kept.began), (None, false));
}

#[test]
fn codex_names_its_conversation_when_it_ends() {
    let desk = Desk::new();
    let id = "019fe8f3-1111-7f6d-90fd-b72a079d5050";
    let code = format!("printf 'To continue this session, run:\\r\\n  codex resume {id}\\r\\n'");
    let run = desk.open(Agent::Codex, &code, None).unwrap();
    desk.until_ended(&run);
    let kept = desk.kept(&run).unwrap();
    assert_eq!(kept.conversation.as_deref(), Some(id));
    assert!(kept.began);
}

/// What was sent does not come again after Keebye was closed, and the prompt of
/// somebody else's plan is not kept in this account's run.
#[test]
fn only_the_rest_of_the_owners_plan_is_kept() {
    let desk = Desk::new();
    let id = desk.open(Agent::Claude, INPUT_LINE, None).unwrap();
    desk.until_text(&id, "❯");
    let live = desk.live(&id);
    live.set_plan(repeating("Again"), Some(&ana()));
    let plan = desk.kept(&id).unwrap().plan;
    assert_eq!(plan, repeating("Again"));
    live.set_plan(repeating("Mine"), Some(&ben()));
    assert_eq!(desk.kept(&id).unwrap().plan, Plan::default());
}

/// What an earlier Keebye wrote down.
fn earlier(state: State) -> Record {
    Record {
        id: "earlier".into(),
        crew: None,
        agent: Agent::Claude,
        access: Access::Ask,
        project: "/somewhere".into(),
        project_name: "somewhere".into(),
        conversation: Some(CONVERSATION.into()),
        began: true,
        prompt: Some("Fix it".into()),
        plan: Plan {
            keep_going: true,
            ..repeating("Again")
        },
        limits: None,
        used: 0,
        sent: 0,
        state,
        journal: vec![LogEntry {
            at: 1,
            what: Event::Limit,
            until: None,
        }],
        opened_at: 5,
        last_at: 6,
    }
}

type Asked = Arc<Mutex<Vec<Option<String>>>>;

/// Starts something that waits, and writes down the prompt it was given.
fn asked(prompts: &Asked) -> Prepare {
    let prompts = prompts.clone();
    Box::new(move |prompt| {
        prompts.lock().unwrap().push(prompt.map(Into::into));
        script("sleep 600")(None)
    })
}

impl Desk {
    fn ids(&self) -> Vec<String> {
        self.terminals.list().ids().cloned().collect()
    }

    fn go_on(&self, run: Record, same: bool, prepare: Prepare) -> Result<Terminal, String> {
        let size = pty::size(80, 24);
        self.terminals.go_on(run, same, prepare, size, ana())
    }
}

#[test]
fn a_run_opens_again_with_its_plan_and_its_journal() {
    let desk = Desk::new();
    let prompts = Asked::default();
    let run = earlier(State::Working);
    let terminal = desk.go_on(run.clone(), true, asked(&prompts)).unwrap();
    assert_eq!(terminal.id, run.id);
    assert_eq!(terminal.plan, run.plan);
    assert_eq!(desk.log(&run.id), [Event::Limit, Event::Resumed]);
    // Its first prompt is still the one of the person.
    let kept = desk.kept(&run.id).unwrap();
    assert_eq!(kept.prompt.as_deref(), Some("Fix it"));
    assert_eq!((kept.opened_at, kept.began), (5, true));
    assert_eq!(kept.plan, run.plan);
    assert_eq!(terminal.prompt, None);
}

#[test]
fn only_work_that_was_cut_short_is_told_to_go_on() {
    for (state, goes_on) in [
        (State::Working, true),
        (State::Waiting, true),
        (State::NeedsYou, false),
        (State::Finished, false),
        (State::Resting, false),
        (State::Stopped, false),
        (State::Ended, false),
    ] {
        let desk = Desk::new();
        let prompts = Asked::default();
        desk.go_on(earlier(state), true, asked(&prompts)).unwrap();
        let prompt = goes_on.then(|| CONTINUE.to_owned());
        assert_eq!(*prompts.lock().unwrap(), [prompt], "{state:?}");
    }
}

#[test]
fn a_new_conversation_gets_no_prompt_of_the_old_one() {
    let desk = Desk::new();
    let prompts = Asked::default();
    let run = Record {
        conversation: None,
        ..earlier(State::Working)
    };
    let terminal = desk.go_on(run, false, asked(&prompts)).unwrap();
    assert_eq!(*prompts.lock().unwrap(), [None]);
    assert!(terminal.plan.keep_going && terminal.plan.repeat.is_none());
    assert!(!desk.kept(&terminal.id).unwrap().began);
}

#[test]
fn a_run_whose_limits_cannot_be_read_does_not_go_on_without_them() {
    let desk = Desk::new();
    let prompts = Asked::default();
    let run = Record {
        limits: Some(Limits {
            check: Some("npm test | tee log".into()),
            ..rounds(3)
        }),
        ..earlier(State::Working)
    };
    let terminal = desk.go_on(run, true, asked(&prompts)).unwrap();
    assert!(terminal.limits.is_none());
    assert_eq!(terminal.plan, Plan::default());
    assert_eq!(*prompts.lock().unwrap(), [None]);
}

#[test]
fn a_second_press_opens_nothing() {
    let desk = Desk::new();
    let prompts = Asked::default();
    let press = || desk.go_on(earlier(State::Working), true, asked(&prompts));
    let opened: Vec<bool> = std::thread::scope(|scope| {
        let presses: Vec<_> = (0..4).map(|_| scope.spawn(|| press().is_ok())).collect();
        presses.into_iter().map(|one| one.join().unwrap()).collect()
    });
    assert_eq!(opened.iter().filter(|opened| **opened).count(), 1);
    assert_eq!(press().unwrap_err(), OPEN_ALREADY);
    assert_eq!(desk.ids(), ["earlier"]);
    assert_eq!(prompts.lock().unwrap().len(), 1);
}

#[test]
fn a_run_stays_in_the_list_when_it_could_not_open() {
    let desk = Desk::new();
    let gone: Prepare = Box::new(|_| Err("The folder is gone.".into()));
    let run = || earlier(State::Working);
    assert_eq!(
        desk.go_on(run(), true, gone).unwrap_err(),
        "The folder is gone."
    );
    // Somebody else signed in while the page was open.
    desk.sign_in(Some(ben()));
    let prompts = Asked::default();
    assert!(desk.go_on(run(), true, asked(&prompts)).is_err());
    assert!(desk.notes.runs.lock().unwrap().is_empty());
    assert!(desk.notes.forgotten.lock().unwrap().is_empty());
    assert!(desk.ids().is_empty());
    desk.sign_in(Some(ana()));
    assert!(desk.go_on(run(), true, asked(&prompts)).is_ok());
}

fn rounds(rounds: u32) -> Limits {
    Limits {
        rounds: Some(rounds),
        ..Limits::default()
    }
}

/// Takes a line, works and finishes, again and again.
fn rounds_of_work() -> String {
    agent("n=0; while :; do prompt; n=$((n+1)); echo \"finished:$n.\"; done")
}

impl Desk {
    fn limit(&self, id: &str, limits: Limits) {
        let work = Work::new(limits, Moment::now().unix);
        self.live(id).set_limits(Some(work), Some(&ana()));
    }

    /// Opens an agent that finishes its first round.
    fn after_a_round(&self, plan: Plan, limits: Limits) -> String {
        let id = self.open(Agent::Codex, &rounds_of_work(), None).unwrap();
        self.until_text(&id, "❯");
        self.live(&id).set_plan(plan, Some(&ana()));
        self.limit(&id, limits);
        self.look_at(MIDNIGHT, 2);
        self.live(&id).input("first\r".into()).unwrap();
        self.rest_after(&id, 1);
        id
    }

    /// Lets the agent end its round `n`, and rest.
    fn rest_after(&self, id: &str, n: i64) {
        let now = MIDNIGHT + 60 * n;
        self.until_seen(id, now, &format!("finished:{n}."));
        for later in [12, 14, 30] {
            self.look_at(now + later, 12);
        }
    }
}

#[test]
fn autonomous_mode_stops_after_the_rounds_of_the_person() {
    let desk = Desk::new();
    let id = desk.after_a_round(repeating("one more"), rounds(2));
    desk.rest_after(&id, 2);
    desk.rest_after(&id, 3);
    let view = desk.view(&id);
    let reason = Stop::RoundsDone;
    assert_eq!(view.phase, Phase::Stopped { reason });
    assert_eq!((view.repeats, view.rounds), (2, 3));
    assert_eq!(view.result, Some(Verdict::Finished));
    assert_eq!(desk.text(&id).matches("took:one more.").count(), 2);
    // It is still true after Keebye was closed.
    let kept = desk.kept(&id).unwrap();
    assert_eq!((kept.limits, kept.sent), (Some(rounds(2)), 2));
    assert_eq!(kept.state, State::Stopped);
}

#[test]
fn limits_go_with_the_plan_and_with_their_person() {
    let desk = Desk::new();
    let id = desk.open(Agent::Claude, "sleep 600", None).unwrap();
    let live = desk.live(&id);
    desk.limit(&id, rounds(3));
    assert_eq!(desk.view(&id).limits, Some(rounds(3)));
    assert_eq!(live.view(Some(&ben())).limits, None);
    // Autonomous mode is off, and so is everything about it.
    live.set_plan(Plan::default(), None);
    assert_eq!(desk.view(&id).limits, None);
    assert_eq!(desk.kept(&id).unwrap().limits, None);

    live.set_plan(keep_going(), Some(&ana()));
    desk.limit(&id, rounds(3));
    live.set_limits(None, None);
    let view = desk.view(&id);
    assert_eq!((view.limits, view.plan), (None, keep_going()));
    desk.limit(&id, rounds(3));
    // Somebody else begins with nothing of Ana's.
    live.set_plan(repeating("Mine"), Some(&ben()));
    let view = live.view(Some(&ben()));
    assert_eq!((view.limits, view.plan), (None, repeating("Mine")));
}

#[test]
fn somebody_else_signing_in_ends_the_limits() {
    let desk = Desk::new();
    let id = desk.open(Agent::Claude, "sleep 600", None).unwrap();
    desk.limit(&id, rounds(3));
    desk.sign_in(None);
    desk.look(Duration::from_secs(1));
    assert_eq!(desk.view(&id).limits, Some(rounds(3)));
    desk.sign_in(Some(ben()));
    desk.look(Duration::from_secs(2));
    assert_eq!(desk.view(&id).limits, None);
    assert_eq!(desk.log(&id), [Event::Stopped]);
}

#[test]
fn a_new_start_and_a_new_keebye_keep_the_limits() {
    let desk = Desk::new();
    let run = Record {
        limits: Some(Limits {
            hours: Some(4),
            ..rounds(5)
        }),
        used: 3 * HOUR,
        sent: 2,
        ..earlier(State::Working)
    };
    let opened = desk.go_on(run.clone(), true, asked(&Asked::default()));
    let terminal = opened.unwrap();
    assert_eq!(terminal.limits, run.limits);
    // An hour is left of the four.
    let left = terminal.ends_at.unwrap() / 1000 - Moment::now().unix;
    assert!((HOUR - 60..=HOUR).contains(&left), "{left}");
    let kept = desk.kept(&run.id).unwrap();
    assert_eq!((kept.used, kept.sent), (3 * HOUR, 2));

    let id = desk.open(Agent::Claude, "read line", None).unwrap();
    desk.limit(&id, rounds(3));
    desk.live(&id).input("\r".into()).unwrap();
    desk.until_ended(&id);
    desk.live(&id).restart(pty::size(80, 24), ana()).unwrap();
    assert_eq!(desk.view(&id).limits, Some(rounds(3)));
}

/// A project folder with a check in it.
struct Project(PathBuf);

impl Project {
    fn new(name: &str, check: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("keebye-run-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let project = Self(dir.canonicalize().unwrap());
        project.write("check.sh", &format!("#!/bin/sh\necho x >> runs\n{check}\n"));
        let script = project.0.join("check.sh");
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(script, mode).unwrap();
        project
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap();
    }

    /// How often the check has run.
    fn runs(&self) -> usize {
        let runs = std::fs::read_to_string(self.0.join("runs"));
        runs.map_or(0, |runs| runs.lines().count())
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn checks(command: &str, tell_agent: bool) -> Limits {
    Limits {
        check: Some(command.into()),
        tell_agent,
        ..Limits::default()
    }
}

impl Desk {
    /// An agent in that project that has finished its first round.
    fn finished_in(&self, project: &Project, plan: Plan, limits: Limits) -> String {
        let about = About {
            project: project.0.to_string_lossy().into_owned(),
            ..about(Agent::Codex)
        };
        let size = pty::size(80, 24);
        let prepare = script(&rounds_of_work());
        let opened = self.terminals.open(about, prepare, None, size, ana());
        let id = opened.unwrap().id;
        self.until_text(&id, "❯");
        self.live(&id).set_plan(plan, Some(&ana()));
        self.limit(&id, limits);
        self.look_at(MIDNIGHT, 2);
        self.live(&id).input("first\r".into()).unwrap();
        self.rest_after(&id, 1);
        id
    }

    fn until_log(&self, id: &str, what: Event) {
        self.until("entry", id, |desk| desk.log(id).last() == Some(&what));
    }
}

#[test]
fn a_check_that_passes_makes_finished_work_checked() {
    let desk = Desk::new();
    let project = Project::new("passes", "exit 0");
    let id = desk.finished_in(&project, Plan::default(), checks("./check.sh", true));
    desk.until_log(&id, Event::CheckPassed);
    let view = desk.view(&id);
    assert_eq!(view.result, Some(Verdict::Checked));
    assert_eq!((view.phase, view.checking), (Phase::Watching, false));
    assert_eq!(desk.kept(&id).unwrap().state, State::Checked);
    // It rests, and nothing is checked twice.
    for later in 0..5 {
        desk.look_at(MIDNIGHT + HOUR + later, 60);
    }
    assert_eq!(project.runs(), 1);
    assert_eq!(desk.text(&id).matches("took:").count(), 1);
}

#[test]
fn a_check_that_fails_goes_back_to_the_agent_three_times_at_most() {
    let desk = Desk::new();
    let project = Project::new("fails", "echo hunter2; exit 4");
    let id = desk.finished_in(&project, repeating("one more"), checks("./check.sh", false));
    for round in 2..=3 {
        desk.until_log(&id, Event::CheckFailed);
        desk.look_at(MIDNIGHT + 60 * round - 20, 12);
        desk.rest_after(&id, round);
    }
    desk.until_log(&id, Event::Stopped);
    let view = desk.view(&id);
    let reason = Stop::CheckFailed;
    assert_eq!(view.phase, Phase::Stopped { reason });
    assert_eq!(view.result, Some(Verdict::Finished));
    assert_eq!(project.runs(), 3);
    let text = desk.text(&id);
    let told =
        "took:Keebye ran the check `./check.sh` after your last round. It failed with exit code 4.";
    assert_eq!(text.matches(told).count(), 2, "{text}");
    // The person has not chosen that the agent sees what the check printed.
    assert!(!text.contains("hunter2"));
    // The prompt of the plan waits for a check that passes.
    assert_eq!((view.repeats, view.prompt), (0, None));
    use Event::{CheckFailed, Repair, Stopped};
    assert_eq!(
        desk.log(&id),
        [
            CheckFailed,
            Repair,
            CheckFailed,
            Repair,
            CheckFailed,
            Stopped
        ]
    );
    let kept = serde_json::to_string(&desk.kept(&id).unwrap()).unwrap();
    assert!(!kept.contains("hunter2") && !kept.contains("Find the cause"));
}

#[test]
fn finished_work_is_ready_only_after_the_check() {
    let desk = Desk::new();
    let project = Project::new("first", "until [ -e go ]; do sleep 0.05; done");
    let about = About {
        project: project.0.to_string_lossy().into_owned(),
        ..about(Agent::Claude)
    };
    let code = WORKS_AND_ASKS.replace("Two files changed. Should I run the tests?", "Done.");
    let size = pty::size(80, 24);
    let opened = desk.terminals.open(about, script(&code), None, size, ana());
    let id = opened.unwrap().id;
    desk.limit(&id, checks("./check.sh", true));
    desk.until("result", &id, |desk| {
        desk.look(Duration::ZERO);
        desk.text(&id).contains("Done.")
    });
    let stood = || {
        let stood = desk.notes.stood.lock().unwrap();
        let last = stood.last().unwrap();
        (last.state, last.why, last.line.clone())
    };
    let line = |line: &str| Some(line.to_owned());
    desk.look(Duration::from_secs(13));
    assert!(desk.view(&id).checking);
    assert_eq!(stood(), (RunState::Working, None, line("Your check runs")));
    project.write("go", "");
    desk.until_log(&id, Event::CheckPassed);
    desk.look(Duration::from_secs(14));
    let checked = Some(Why::Checked);
    let passed = (RunState::Ready, checked, line("Your check passed"));
    assert_eq!(stood(), passed);
    // Nobody heard of finished work before that.
    let all = desk.notes.stood.lock().unwrap();
    let early = |report: &Report| report.state == RunState::Ready && report.why != checked;
    assert!(!all.iter().any(early));
}

#[test]
fn a_check_that_cannot_run_says_why_and_stops() {
    let desk = Desk::new();
    let project = Project::new("missing", "exit 0");
    let id = desk.finished_in(&project, keep_going(), checks("./gone.sh", true));
    desk.until_log(&id, Event::Stopped);
    let view = desk.view(&id);
    let reason = Stop::CheckFailed;
    assert_eq!(view.phase, Phase::Stopped { reason });
    assert!(view
        .problem
        .unwrap()
        .starts_with("Keebye cannot find ./gone.sh."));
    assert_eq!(desk.live(&id).view(Some(&ben())).problem, None);
    // Another try begins without the old problem.
    desk.limit(&id, checks("./check.sh", true));
    assert_eq!(desk.view(&id).problem, None);
}

/// Whether a program with this in its command line runs.
fn runs(project: &Project) -> bool {
    let script = project.0.join("child");
    let Ok(child) = std::fs::read_to_string(script) else {
        return false;
    };
    // SAFETY: signal 0 only asks whether the process exists.
    child
        .trim()
        .parse()
        .is_ok_and(|child| unsafe { libc::kill(child, 0) } == 0)
}

const HANGS: &str = "sleep 600 & echo $! > child; wait";

#[test]
fn a_check_ends_when_nobody_waits_for_it_any_more() {
    type Way = fn(&Desk, &str);
    let ways: [(&str, Way); 6] = [
        ("off", |desk, id| {
            desk.live(id).set_plan(Plan::default(), None)
        }),
        ("limits", |desk, id| desk.live(id).set_limits(None, None)),
        ("person", |desk, id| {
            desk.live(id).input("wait\r".into()).unwrap();
        }),
        ("other", |desk, _| desk.sign_in(Some(ben()))),
        ("away", |desk, _| desk.sign_in(None)),
        ("close", |desk, id| desk.terminals.close(id).unwrap()),
    ];
    for (name, way) in ways {
        let desk = Desk::new();
        let project = Project::new(name, HANGS);
        let id = desk.finished_in(&project, keep_going(), checks("./check.sh", true));
        desk.until("check", &id, |_| runs(&project));
        let live = desk.live(&id);
        assert!(live.view(Some(&ana())).checking);
        assert!(live.needs_computer(&Moment::now()));
        way(&desk, &id);
        desk.until(name, &id, |desk| {
            desk.look_at(MIDNIGHT + 200, 0);
            !runs(&project)
        });
        let view = live.view(Some(&ana()));
        assert!(!view.checking, "{name}");
        assert!(
            view.log
                .iter()
                .all(|entry| entry.what != Event::CheckFailed),
            "{name}"
        );
    }
}

#[test]
fn a_check_that_was_cut_short_runs_again_once_its_person_is_back() {
    let desk = Desk::new();
    let project = Project::new("back", "test -f ready || { sleep 600; exit 1; }");
    let id = desk.finished_in(&project, keep_going(), checks("./check.sh", true));
    desk.until("check", &id, |_| project.runs() == 1);
    desk.sign_in(None);
    desk.until("end", &id, |desk| {
        desk.look_at(MIDNIGHT + 200, 0);
        !desk.view(&id).checking
    });
    project.write("ready", "");
    desk.look_at(MIDNIGHT + 201, 1);
    assert_eq!(project.runs(), 1);
    desk.sign_in(Some(ana()));
    desk.look_at(MIDNIGHT + 202, 1);
    desk.until_log(&id, Event::CheckPassed);
    assert_eq!(project.runs(), 2);
}

#[test]
fn quitting_ends_a_check_as_well() {
    let desk = Desk::new();
    let project = Project::new("quit", HANGS);
    let id = desk.finished_in(&project, keep_going(), checks("./check.sh", true));
    desk.until("check", &id, |_| runs(&project));
    desk.terminals.quit();
    // The system may take a moment to clear away a process that has ended.
    for _ in 0..200 {
        if !runs(&project) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!runs(&project));
    assert_eq!(desk.kept(&id).unwrap().state, State::Finished);
}

#[test]
fn a_repeat_on_its_way_does_not_come_again_after_the_end() {
    // Keebye quits, or the program ends, before the Return has gone in.
    for ends in [false, true] {
        let desk = Desk::new();
        let id = desk.about_to_repeat();
        desk.limit(&id, rounds(20));
        let before = desk.kept(&id).unwrap();
        let live = Arc::downgrade(&desk.live(&id));
        desk.login.when_writing(1, move || {
            let live = live.upgrade().unwrap();
            if ends {
                live.stop();
                while live.running() {
                    std::thread::sleep(Duration::from_millis(5));
                }
            } else {
                live.keep();
            }
        });
        let less = |run: Record| {
            let times = run.plan.repeat.map(|repeat| repeat.times);
            (times, run.sent) == (Some(4), before.sent + 1)
        };
        let from = MIDNIGHT + 60;
        for later in (0..HOUR).step_by(20) {
            desk.look_at(from + later, 600);
            desk.settle();
            if desk.text(&id).contains("again") {
                break;
            }
        }
        desk.until("record", &id, |desk| less(desk.kept(&id).unwrap()));
    }
}
