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
        self.terminals.go_on(run, None, same, prepare, size, ana())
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
