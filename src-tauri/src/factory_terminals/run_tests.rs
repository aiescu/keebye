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
