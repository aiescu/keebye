//! Chats with a program that stands in for the agents. No test starts a real
//! one, waits for a real limit or knows a real account.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use keebye_core::account::PRO_PAUSED;
use keebye_core::agent::Access;
use keebye_core::chat::record::{Folder, Head, Row};
use keebye_core::chat::standing::{Cut, State};
use keebye_core::chat::turn::Moment;
use keebye_core::chat::{Action, Item, Tone, Works, MOST_ITEMS};
use keebye_core::owner::Account;
use keebye_core::run_state::{RunState, Why};

use super::desk::{Around, Desk, Message, Place, Told, NOT_KEPT, NOT_SAVED, SIGNED_OUT};
use super::{News, CHAT, CHATS, NEED_PRO};
use crate::db::tests::{meddle, mem_db};
use crate::db::{Db, MOST_CHATS};
use crate::local_agents::{Permit, Program};

/// When a limit of the stand-in resets.
const RESET: i64 = 1_900_000_000;

/// The stand-in for both agents, compiled once.
fn stand_in() -> &'static [u8] {
    static PROGRAM: OnceLock<Vec<u8>> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("keebye-chat-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let source = dir.join("fixture.rs");
        fs::write(&source, include_str!("../local_agents/fixture.rs")).unwrap();
        let program = dir.join(format!("fixture{}", std::env::consts::EXE_SUFFIX));
        let mut rustc = std::process::Command::new("rustc");
        rustc.arg("--edition=2021").arg(&source).arg("-o");
        assert!(rustc.arg(&program).status().unwrap().success());
        let bytes = fs::read(&program).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        bytes
    })
}

/// The app around the chats, as a test wants it.
pub(super) struct Stage {
    root: PathBuf,
    db: Arc<Db>,
    pub who: Mutex<Option<Account>>,
    permit: Mutex<Permit>,
    installed: Mutex<Vec<Works>>,
    front: Mutex<Option<String>>,
    told: Mutex<Vec<(Instant, Row, Vec<Item>)>>,
    /// The same as the page gets it, and what [`super::courses`] adds.
    pub sent: Mutex<Vec<serde_json::Value>>,
    /// How the chats stood last, for the notices.
    stood: Mutex<HashMap<String, RunState>>,
    /// Why the last one of them needs the person.
    why: Mutex<Option<Why>>,
    /// The database is not open yet.
    closed: AtomicBool,
    /// The folder has Git.
    git: AtomicBool,
    /// It will not open at all, for this reason.
    unkept: Mutex<Option<String>>,
    /// Moves only while a chat waits, and not beyond `stop`.
    clock: AtomicI64,
    stop: AtomicI64,
}

struct Seen(Arc<Stage>);

impl Around for Seen {
    fn who(&self) -> Option<Account> {
        self.0.who.lock().unwrap().clone()
    }

    fn permit(&self, _: &Account) -> Permit {
        *self.0.permit.lock().unwrap()
    }

    fn db(&self) -> Option<Arc<Db>> {
        let closed = self.0.closed.load(Ordering::SeqCst);
        (!closed).then(|| self.0.db.clone())
    }

    fn unkept(&self) -> Option<String> {
        self.0.unkept.lock().unwrap().clone()
    }

    fn program(&self, works: Works) -> Option<Program> {
        let installed = self.0.installed.lock().unwrap();
        installed.contains(&works).then(|| Program {
            program: self.0.program(),
            args: Vec::new(),
            path: None,
        })
    }

    fn folder(&self, path: &str) -> Result<Place, String> {
        Ok(Place {
            dir: path.into(),
            git: self.0.git.load(Ordering::SeqCst),
        })
    }

    fn own_folder(&self) -> Result<PathBuf, String> {
        Ok(self.0.own())
    }

    fn now(&self) -> Moment {
        let unix = self.0.clock.load(Ordering::SeqCst);
        Moment {
            unix,
            utc_offset: 0,
            iso: super::iso(unix),
        }
    }

    fn tell(&self, told: Told) {
        self.0.sent.lock().unwrap().push(match &told {
            Told::Chat(row, items, _) => {
                serde_json::json!({ "event": CHAT, "payload": News { row, items } })
            }
            Told::Chats(_) => serde_json::json!({ "event": CHATS, "payload": null }),
        });
        let mut stood = self.0.stood.lock().unwrap();
        match told {
            Told::Chat(row, items, report) => {
                stood.insert(report.id, report.state);
                *self.0.why.lock().unwrap() = report.why;
                let mut all = self.0.told.lock().unwrap();
                all.push((Instant::now(), *row, items));
            }
            Told::Chats(reports) => {
                let all = reports.into_iter();
                *stood = all.map(|report| (report.id, report.state)).collect();
            }
        }
    }

    fn in_front(&self, id: &str) -> bool {
        self.0.front.lock().unwrap().as_deref() == Some(id)
    }

    fn pause(&self, time: Duration) {
        if self.0.clock.load(Ordering::SeqCst) < self.0.stop.load(Ordering::SeqCst) {
            let step = time.as_secs() as i64 * 60;
            self.0.clock.fetch_add(step, Ordering::SeqCst);
        }
        std::thread::park_timeout(Duration::from_millis(1));
    }

    fn stay_awake(&self) -> Option<crate::keep_awake::Guard> {
        None
    }
}

impl Stage {
    pub fn new() -> Arc<Self> {
        let root = std::env::temp_dir().join(format!("keebye-run-{}", uuid::Uuid::new_v4()));
        let stage = Self {
            db: Arc::new(mem_db()),
            who: Mutex::new(Some(Account::new("ana@example.com".into(), Some(3)))),
            permit: Mutex::new(Permit::Open),
            installed: Mutex::new(vec![Works::Claude, Works::Codex]),
            front: Mutex::default(),
            told: Mutex::default(),
            sent: Mutex::default(),
            stood: Mutex::default(),
            why: Mutex::default(),
            closed: AtomicBool::new(false),
            git: AtomicBool::new(true),
            unkept: Mutex::default(),
            clock: AtomicI64::new(RESET - 3_600),
            stop: AtomicI64::new(0),
            root,
        };
        for dir in [stage.project(), stage.own()] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(stage.program(), stand_in()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let may_run = fs::Permissions::from_mode(0o755);
            fs::set_permissions(stage.program(), may_run).unwrap();
        }
        stage.plays("answer");
        Arc::new(stage)
    }

    fn program(&self) -> PathBuf {
        let name = format!("fixture{}", std::env::consts::EXE_SUFFIX);
        self.root.join(name)
    }

    pub fn project(&self) -> PathBuf {
        self.root.join("reviewed repo")
    }

    fn own(&self) -> PathBuf {
        self.root.join("keebye-run-own").join("reviewed repo")
    }

    /// What the stand-in does from now on.
    pub fn plays(&self, scenario: &str) {
        for dir in [self.project(), self.own()] {
            fs::write(dir.join("scenario"), scenario).unwrap();
            fs::write(dir.join("visits"), "").unwrap();
        }
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.project().join(name)).unwrap()
    }

    pub fn desk(self: &Arc<Self>) -> Arc<Desk> {
        Desk::new(Seen(self.clone()))
    }

    fn time_passes(&self) {
        self.stop.store(i64::MAX, Ordering::SeqCst);
    }

    fn last_told(&self) -> (Row, Vec<Item>) {
        let told = self.told.lock().unwrap();
        let (_, row, items) = told.last().unwrap();
        (row.clone(), items.clone())
    }

    fn stood(&self, id: &str) -> Option<RunState> {
        self.stood.lock().unwrap().get(id).copied()
    }

    pub fn may(&self, permit: Permit) {
        *self.permit.lock().unwrap() = permit;
    }

    pub fn signs_in(&self, who: Option<Account>) {
        *self.who.lock().unwrap() = who;
    }

    pub fn message(&self, text: &str) -> Message {
        let path = self.project().to_string_lossy().into_owned();
        Message {
            id: None,
            text: text.into(),
            project: Some(Folder {
                id: path.clone(),
                name: "site".into(),
                path,
                git: true,
            }),
            access: Access::Read,
            keep_going: false,
            works: Works::Claude,
        }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub(super) fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn row(desk: &Desk, id: &str) -> Row {
    let rows = desk.rows().unwrap();
    rows.into_iter().find(|row| row.id == id).unwrap()
}

/// How the chat stands once nothing goes on in it.
fn settled(desk: &Desk, id: &str) -> Row {
    until("settled", || row(desk, id).state != State::Working);
    row(desk, id)
}

fn items(desk: &Desk, id: &str) -> Vec<Item> {
    desk.chat(id, false).unwrap().1
}

/// What was said, by both.
fn words(desk: &Desk, id: &str) -> Vec<String> {
    let said = |item: Item| match item {
        Item::You { text, .. } | Item::Agent { text, .. } => Some(text),
        _ => None,
    };
    items(desk, id).into_iter().filter_map(said).collect()
}

fn buttons(desk: &Desk, id: &str) -> Vec<Action> {
    let button = |item: Item| match item {
        Item::Note { action, .. } => action,
        _ => None,
    };
    items(desk, id).into_iter().filter_map(button).collect()
}

/// A chat from an earlier start of Keebye.
fn kept(id: &str, state: State, at: i64) -> Head {
    Head {
        row: Row {
            id: id.into(),
            title: id.into(),
            project: None,
            works: Works::Claude,
            access: Access::Read,
            state,
            line: String::new(),
            updated_at: super::iso(at),
            keep_going: false,
            retry_at: None,
            seen: true,
            change: 0,
        },
        session: None,
        told: None,
    }
}

fn again(id: &str, stage: &Stage, text: &str) -> Message {
    Message {
        id: Some(id.into()),
        ..stage.message(text)
    }
}

#[test]
fn a_message_gets_its_answer_and_the_next_one_goes_on_from_there() {
    for works in [Works::Claude, Works::Codex] {
        let stage = Stage::new();
        let desk = stage.desk();
        let first = Message {
            works,
            ..stage.message("Explain the form")
        };
        let (started, shown) = desk.send(first).unwrap();
        assert_eq!(started.state, State::Working);
        assert!(started.id.starts_with("c-"));
        assert!(matches!(&shown[0], Item::You { text, .. } if text == "Explain the form"));
        let id = started.id;
        let done = settled(&desk, &id);
        assert_eq!(
            (done.state, &*done.line),
            (State::Ready, "Finished the request.")
        );
        assert_eq!(
            words(&desk, &id),
            ["Explain the form", "Finished the request."]
        );
        assert_eq!(stage.read("start-stdin"), "Explain the form");
        assert!(!stage.read("start-args").contains("Explain the form"));

        desk.send(again(&id, &stage, "And the button?")).unwrap();
        settled(&desk, &id);
        assert_eq!(stage.read("resume-stdin"), "And the button?");
        assert!(stage
            .read("resume-args")
            .contains("019fe8f3-e859-7f6d-90fd-b72a079d5050"));
        assert_eq!(words(&desk, &id).len(), 4);
        until("is saved", || Arc::strong_count(&desk) == 1);
        // All of it is still there after a restart.
        let later = stage.desk();
        assert_eq!(words(&later, &id).len(), 4);
        assert_eq!(row(&later, &id).title, "Explain the form");
    }
}

#[test]
fn new_instructions_reach_an_agent_that_keeps_to_the_first_ones() {
    let stage = Stage::new();
    let desk = stage.desk();
    let first = Message {
        works: Works::Codex,
        ..stage.message("Hello")
    };
    let id = desk.send(first).unwrap().0.id;
    settled(&desk, &id);
    desk.set_own(|own| own.note = "Answer in French.".into())
        .unwrap();
    desk.send(again(&id, &stage, "And now?")).unwrap();
    settled(&desk, &id);
    let told = stage.read("resume-stdin");
    assert!(told.starts_with("Your instructions have changed."));
    assert!(told.contains("Answer in French.") && told.ends_with("And now?"));
    // Once is enough.
    desk.send(again(&id, &stage, "Good")).unwrap();
    settled(&desk, &id);
    assert_eq!(stage.read("resume-stdin"), "Good");
}

#[test]
fn a_conversation_that_its_program_lost_goes_on_from_the_chat() {
    let stage = Stage::new();
    let desk = stage.desk();
    let id = desk.send(stage.message("My dog is Bo")).unwrap().0.id;
    settled(&desk, &id);
    stage.plays("lost");
    desk.send(again(&id, &stage, "Who is my dog?")).unwrap();
    assert_eq!(settled(&desk, &id).state, State::Ready);
    let told = stage.read("start-stdin");
    assert!(told.contains("My dog is Bo") && told.contains("Who is my dog?"));
    assert_eq!(stage.read("visits").lines().count(), 2);
    // It never stopped, so nothing stands there as if it had.
    let all = items(&desk, &id);
    assert!(!all.iter().any(|item| matches!(item, Item::Note { .. })));
    let said =
        |item: &&Item| matches!(item, Item::Step { text, .. } if text == "Read this chat again");
    assert_eq!(all.iter().filter(said).count(), 1);
}

#[test]
fn a_chat_at_its_limit_waits_only_when_the_person_wants_it() {
    let stage = Stage::new();
    let desk = stage.desk();
    stage.plays("limit-once");
    let id = desk.send(stage.message("Read all of it")).unwrap().0.id;
    let stopped = settled(&desk, &id);
    assert_eq!((stopped.state, stopped.retry_at), (State::Limit, None));
    assert_eq!(buttons(&desk, &id), [Action::KeepGoing, Action::OtherAgent]);
    let waiting = desk.options(&id, Access::Read, true, Ok(())).unwrap();
    assert_eq!(waiting.state, State::Limit);
    assert!(waiting
        .retry_at
        .is_some_and(|at| at.starts_with("2030-03-17")));
    assert_eq!(desk.at_work(), 1);
    assert_eq!(buttons(&desk, &id), [Action::KeepGoing, Action::OtherAgent]);
    // It can be called off, and wanted again.
    let off = desk.options(&id, Access::Read, false, Ok(())).unwrap();
    assert_eq!((off.retry_at, desk.at_work()), (None, 0));
    assert_eq!(buttons(&desk, &id), [Action::KeepGoing, Action::OtherAgent]);
    desk.options(&id, Access::Read, true, Ok(())).unwrap();
    stage.time_passes();
    until("goes on", || row(&desk, &id).state == State::Ready);
    assert!(stage.clock.load(Ordering::SeqCst) >= RESET);
    assert!(stage.read("resume-stdin").contains("where you left off"));
    assert_eq!(row(&desk, &id).retry_at, None);
    assert_eq!(buttons(&desk, &id), []);
}

#[test]
fn whoever_turns_the_wait_on_again_and_again_still_waits() {
    let stage = Stage::new();
    let desk = stage.desk();
    stage.plays("limit-once");
    let id = desk.send(stage.message("Read all of it")).unwrap().0.id;
    settled(&desk, &id);
    // Nobody has tried anything in between, so none of these is a failed try.
    for _ in 0..5 {
        let on = desk.options(&id, Access::Read, true, Ok(())).unwrap();
        assert!(on.retry_at.is_some());
        desk.options(&id, Access::Read, false, Ok(())).unwrap();
    }
}

#[test]
fn without_pro_a_chat_may_still_be_held_back() {
    let stage = Stage::new();
    let desk = stage.desk();
    stage.plays("limit-once");
    let message = Message {
        access: Access::Edit,
        keep_going: true,
        ..stage.message("Read all of it")
    };
    let id = desk.send(message).unwrap().0.id;
    until("waits", || row(&desk, &id).retry_at.is_some());
    stage.may(Permit::Paused);
    let refused = || Err(PRO_PAUSED.to_owned());
    let set = |access, keep_going| desk.options(&id, access, keep_going, refused());
    let less = set(Access::Read, true).unwrap();
    assert_eq!((less.access, less.keep_going), (Access::Read, true));
    let less = set(Access::Read, false).unwrap();
    assert_eq!((less.keep_going, less.retry_at), (false, None));
    assert_eq!(desk.at_work(), 0);
    // Nothing that lets it do more.
    for (access, keep_going) in [(Access::Edit, false), (Access::Read, true)] {
        assert_eq!(set(access, keep_going), Err(PRO_PAUSED.into()));
    }
    let kept = row(&desk, &id);
    assert_eq!((kept.access, kept.keep_going), (Access::Read, false));
}

#[test]
fn keep_going_from_the_first_message_needs_nobody_at_the_limit() {
    let stage = Stage::new();
    let desk = stage.desk();
    stage.plays("limit-once");
    let message = Message {
        keep_going: true,
        ..stage.message("Read all of it")
    };
    let id = desk.send(message).unwrap().0.id;
    until("waits", || row(&desk, &id).retry_at.is_some());
    // Three others can work meanwhile.
    stage.time_passes();
    until("goes on", || row(&desk, &id).state == State::Ready);
    assert_eq!(stage.read("visits").lines().count(), 2);
}

#[test]
fn long_work_goes_on_after_the_limit_too() {
    let stage = Stage::new();
    let desk = stage.desk();
    // It says something about each file that it reads, and then the limit comes.
    let file = |n: usize| {
        format!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"t{n}","name":"Read","input":{{"file_path":"{n}.css"}}}}]}}}}
{{"type":"assistant","message":{{"content":[{{"type":"text","text":"File {n} is fine."}}]}}}}"#
        )
    };
    let begins =
        r#"{"type":"system","subtype":"init","session_id":"019fe8f3-e859-7f6d-90fd-b72a079d5050"}"#;
    let ends = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1900000000}}
{"type":"result","subtype":"success","is_error":true,"result":"You've hit your session limit"}"#;
    let files = (0..MOST_ITEMS).map(file).collect::<Vec<_>>().join("\n");
    let script = format!("{begins}\n{files}\n{ends}");
    fs::write(stage.project().join("script"), script).unwrap();
    stage.plays("script");
    let message = Message {
        keep_going: true,
        ..stage.message("Look at every file")
    };
    let id = desk.send(message).unwrap().0.id;
    until("waits", || row(&desk, &id).retry_at.is_some());
    assert_eq!(items(&desk, &id).len(), MOST_ITEMS);
    assert_eq!(words(&desk, &id)[0], "Look at every file");
    stage.plays("answer");
    stage.time_passes();
    until("goes on", || row(&desk, &id).state == State::Ready);
    assert!(stage.read("resume-stdin").contains("where you left off"));
}

#[test]
fn a_chat_does_not_look_busy_when_nothing_can_be_sent() {
    let stage = Stage::new();
    // An earlier start of Keebye has left it without a message of the person.
    let note = Item::Note {
        seq: 1,
        tone: Tone::Problem,
        text: "At a limit.".into(),
        action: Some(Action::KeepGoing),
    };
    let head = kept("c-kept-0001", State::Limit, RESET - 7_200);
    let person = "ana@example.com";
    stage.db.save_chat(person, &head, &[note]).unwrap();
    let desk = stage.desk();
    desk.options(&head.row.id, Access::Read, true, Ok(()))
        .unwrap();
    stage.time_passes();
    until("ends", || desk.at_work() == 0);
    let ended = row(&desk, &head.row.id);
    assert_eq!((ended.state, ended.retry_at), (State::Needs, None));
    let visits = fs::read_to_string(stage.own().join("visits"));
    assert_eq!(visits.unwrap(), "");
}

#[test]
fn a_message_during_the_wait_is_sent_right_away() {
    let stage = Stage::new();
    let desk = stage.desk();
    stage.plays("limit-once");
    let message = Message {
        keep_going: true,
        ..stage.message("Read all of it")
    };
    let id = desk.send(message).unwrap().0.id;
    until("waits", || row(&desk, &id).retry_at.is_some());
    desk.send(again(&id, &stage, "Only the first page"))
        .unwrap();
    assert_eq!(settled(&desk, &id).state, State::Ready);
    assert_eq!(stage.read("resume-stdin"), "Only the first page");
}

#[test]
fn the_other_agent_can_take_over_a_chat_that_waits() {
    let stage = Stage::new();
    let desk = stage.desk();
    stage.plays("limit-once");
    let message = Message {
        keep_going: true,
        ..stage.message("Read all of it")
    };
    let id = desk.send(message).unwrap().0.id;
    until("waits", || row(&desk, &id).retry_at.is_some());
    assert_eq!(buttons(&desk, &id), [Action::KeepGoing, Action::OtherAgent]);
    let now = desk.retry(&id, Some(Works::Codex)).unwrap();
    assert_eq!((now.works, now.retry_at), (Works::Codex, None));
    assert_eq!(settled(&desk, &id).state, State::Ready);
    // The wait is over, too.
    stage.time_passes();
    assert_eq!(desk.at_work(), 0);
    assert_eq!(stage.read("visits").lines().count(), 2);
}

#[test]
fn the_other_agent_hears_what_was_said_so_far() {
    let stage = Stage::new();
    let desk = stage.desk();
    let id = desk.send(stage.message("My dog is Bo")).unwrap().0.id;
    settled(&desk, &id);
    stage.plays("limit-once");
    desk.send(again(&id, &stage, "Who is my dog?")).unwrap();
    assert_eq!(settled(&desk, &id).state, State::Limit);
    let now = desk.retry(&id, Some(Works::Codex)).unwrap();
    assert_eq!((now.works, now.state), (Works::Codex, State::Working));
    assert_eq!(settled(&desk, &id).state, State::Ready);
    let told = stage.read("start-stdin");
    assert!(told.contains("My dog is Bo") && told.contains("Who is my dog?"));
    assert!(stage.read("start-args").starts_with("exec"));
    // The message stands there once.
    assert_eq!(words(&desk, &id).len(), 4);
}

#[test]
fn stop_ends_the_program_and_nothing_comes_after_it() {
    let stage = Stage::new();
    let desk = stage.desk();
    stage.plays("blocked");
    let id = desk.send(stage.message("Wait")).unwrap().0.id;
    until("runs", || stage.read("visits").lines().count() == 1);
    let stopped = desk.stop(&id).unwrap();
    assert_eq!((stopped.state, &*stopped.line), (State::Resting, "Stopped"));
    assert_eq!(desk.at_work(), 0);
    // The program would have slept for much longer.
    until("is let go", || Arc::strong_count(&desk) == 1);
    assert_eq!(row(&desk, &id).state, State::Resting);
    assert_eq!(desk.stop(&id).unwrap().state, State::Resting);
    stage.plays("answer");
    desk.retry(&id, None).unwrap();
    assert_eq!(settled(&desk, &id).state, State::Ready);
    assert_eq!(words(&desk, &id), ["Wait", "Finished the request."]);
}

#[test]
fn three_chats_work_at_once_and_each_on_one_message() {
    let stage = Stage::new();
    let desk = stage.desk();
    stage.plays("blocked");
    let ids: Vec<_> = (0..3)
        .map(|n| desk.send(stage.message(&format!("{n}"))).unwrap().0.id)
        .collect();
    let refused = desk.send(stage.message("One more")).err().unwrap();
    assert!(refused.contains("Three chats"));
    assert_eq!(desk.rows().unwrap().len(), 3);
    let refused = desk.send(again(&ids[0], &stage, "More")).err().unwrap();
    assert!(refused.contains("still working"));
    assert_eq!(words(&desk, &ids[0]), ["0"]);
    desk.stop(&ids[1]).unwrap();
    desk.send(stage.message("One more")).unwrap();
    desk.leave(Cut::Closed);
}

#[test]
fn signing_out_stops_and_hides_the_chats_but_keeps_them() {
    let stage = Stage::new();
    let desk = stage.desk();
    let ana = stage.who.lock().unwrap().clone();
    let quiet = desk.send(stage.message("Hello")).unwrap().0.id;
    settled(&desk, &quiet);
    stage.plays("blocked");
    let id = desk.send(stage.message("Wait")).unwrap().0.id;
    stage.signs_in(None);
    desk.leave(Cut::SignedOut);
    assert_eq!(desk.rows().err().unwrap(), SIGNED_OUT);
    assert_eq!(desk.at_work(), 0);
    until("is let go", || Arc::strong_count(&desk) == 1);
    let ben = Account::new("ben@example.com".into(), Some(4));
    stage.signs_in(Some(ben));
    assert!(desk.rows().unwrap().is_empty());
    assert!(desk.chat(&id, false).is_err());
    stage.signs_in(ana);
    assert_eq!(desk.rows().unwrap().len(), 2);
    assert_eq!(row(&desk, &id).state, State::Resting);
    assert_eq!(buttons(&desk, &id), [Action::Retry]);
    assert_eq!(words(&desk, &quiet).len(), 2);
}

#[test]
fn a_crash_leaves_a_chat_that_does_not_go_on_by_itself() {
    let stage = Stage::new();
    let desk = stage.desk();
    stage.plays("blocked");
    let id = desk.send(stage.message("Wait")).unwrap().0.id;
    until("runs", || stage.read("visits").lines().count() == 1);
    let next = stage.desk();
    let kept = row(&next, &id);
    assert_eq!((kept.state, next.at_work()), (State::Resting, 0));
    assert_eq!(buttons(&next, &id), [Action::Retry]);
    assert_eq!(stage.read("visits").lines().count(), 1);
    desk.leave(Cut::Closed);
}

#[test]
fn another_name_for_the_same_person_disturbs_nothing() {
    let stage = Stage::new();
    let desk = stage.desk();
    stage.plays("pieces");
    let id = desk.send(stage.message("Hello")).unwrap().0.id;
    stage.signs_in(Some(Account::new("user_1".into(), Some(3))));
    assert_eq!(row(&desk, &id).state, State::Working);
    assert_eq!(settled(&desk, &id).state, State::Ready);
    assert_eq!(stage.db.chats("user_1").unwrap().len(), 1);
    assert!(stage.db.chats("ana@example.com").unwrap().is_empty());
}

#[test]
fn a_deleted_chat_is_gone_even_while_it_works() {
    let stage = Stage::new();
    let desk = stage.desk();
    stage.plays("blocked");
    let id = desk.send(stage.message("Wait")).unwrap().0.id;
    desk.delete(&id).unwrap();
    until("is let go", || Arc::strong_count(&desk) == 1);
    assert!(desk.rows().unwrap().is_empty());
    assert!(stage.db.chats("ana@example.com").unwrap().is_empty());
    assert!(desk.delete(&id).is_err());
}

#[test]
fn a_chat_that_cannot_be_read_is_not_written_over() {
    let stage = Stage::new();
    let desk = stage.desk();
    let id = desk.send(stage.message("Hello")).unwrap().0.id;
    settled(&desk, &id);
    until("is saved", || Arc::strong_count(&desk) == 1);
    let later = stage.desk();
    later.rows().unwrap();
    stage.db.remove_chat("ana@example.com", &id).unwrap();
    assert!(later.chat(&id, true).is_err());
    assert!(later.send(again(&id, &stage, "More")).is_err());
    later.save(&id);
    assert!(stage.db.chats("ana@example.com").unwrap().is_empty());
}

#[test]
fn nothing_goes_on_without_pro_or_while_the_login_is_checked() {
    let stage = Stage::new();
    let desk = stage.desk();
    stage.may(Permit::Paused);
    let id = desk.send(stage.message("Hello")).unwrap().0.id;
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(stage.read("visits"), "");
    assert_eq!(row(&desk, &id).state, State::Working);
    stage.may(Permit::Open);
    assert_eq!(settled(&desk, &id).state, State::Ready);

    stage.plays("limit-once");
    let message = Message {
        keep_going: true,
        ..stage.message("Read all of it")
    };
    let id = desk.send(message).unwrap().0.id;
    until("waits", || row(&desk, &id).retry_at.is_some());
    stage.may(Permit::Closed(NEED_PRO));
    until("ends", || row(&desk, &id).state == State::Needs);
    assert_eq!(buttons(&desk, &id), [Action::Pro]);
    assert_eq!((row(&desk, &id).retry_at, desk.at_work()), (None, 0));
    assert_eq!(stage.read("visits").lines().count(), 1);
}

#[test]
fn an_answer_grows_on_the_page_but_not_too_often() {
    let stage = Stage::new();
    let desk = stage.desk();
    stage.plays("pieces");
    let id = desk.send(stage.message("Hello")).unwrap().0.id;
    settled(&desk, &id);
    let told = stage.told.lock().unwrap();
    let seen: Vec<_> = told
        .iter()
        .flat_map(|(_, _, items)| items)
        .filter_map(|item| match item {
            Item::Agent { text, done, .. } => Some((text.as_str(), *done)),
            _ => None,
        })
        .collect();
    assert!(seen.contains(&("Finished ", false)), "{seen:?}");
    assert_eq!(seen.last(), Some(&("Finished the request.", true)));
    let took = told.last().unwrap().0 - told[0].0;
    assert!((told.len() as u128) < 6 + took.as_millis() / 80);
}

#[test]
fn of_two_rows_of_a_chat_the_later_one_can_be_told() {
    let stage = Stage::new();
    let desk = stage.desk();
    let sent = desk.send(stage.message("Hello")).unwrap().0;
    let id = sent.id.clone();
    let done = settled(&desk, &id);
    assert!(sent.change > 0 && done.change > sent.change);
    // Without a change it stays the same, whoever asks.
    assert_eq!(row(&desk, &id), done);
    assert_eq!(desk.chat(&id, false).unwrap().0, done);
    until("told", || stage.last_told().0 == done);
    let named = desk.rename(&id, "The form").unwrap();
    assert!(named.change > done.change);
    assert_eq!(stage.last_told().0, named);
    {
        let told = stage.told.lock().unwrap();
        let changes: Vec<_> = told.iter().map(|(_, row, _)| row.change).collect();
        assert!(changes.is_sorted(), "{changes:?}");
    }
    // The page stays open while somebody else signs in and out again.
    let ana = stage.who.lock().unwrap().clone();
    stage.signs_in(None);
    desk.leave(Cut::SignedOut);
    stage.signs_in(ana);
    assert!(row(&desk, &id).change > named.change);
}

#[test]
fn an_answer_is_new_until_the_person_sees_it() {
    let stage = Stage::new();
    let desk = stage.desk();
    let id = desk.send(stage.message("Hello")).unwrap().0.id;
    assert_eq!(settled(&desk, &id).state, State::Ready);
    // Its page is there, but the person is somewhere else.
    let (read, items) = desk.chat(&id, false).unwrap();
    assert_eq!(
        (read.state, read.seen, items.len()),
        (State::Ready, false, 2)
    );
    assert_eq!(row(&desk, &id), read);
    assert_eq!(stage.stood(&id), Some(RunState::Ready));
    let (read, _) = desk.chat(&id, true).unwrap();
    assert_eq!((read.state, read.seen), (State::Resting, true));
    assert_eq!(row(&desk, &id), read);
    assert_eq!(stage.stood(&id), Some(RunState::Resting));
    *stage.front.lock().unwrap() = Some(id.clone());
    desk.send(again(&id, &stage, "More")).unwrap();
    assert_eq!(settled(&desk, &id).state, State::Resting);
}

#[test]
fn a_chat_needs_the_person_until_they_have_looked() {
    let stage = Stage::new();
    let desk = stage.desk();
    stage.plays("question");
    let id = desk.send(stage.message("Fix the label")).unwrap().0.id;
    assert_eq!(stage.stood(&id), Some(RunState::Working));
    until("asks", || stage.stood(&id) == Some(RunState::NeedsYou));
    assert!(!row(&desk, &id).seen);
    until("is saved", || Arc::strong_count(&desk) == 1);
    // Still so after a restart, and nobody has to open the page for it.
    let later = stage.desk();
    later.follow(stage.who.lock().unwrap().as_ref());
    assert_eq!(stage.stood(&id), Some(RunState::NeedsYou));
    later.chat(&id, false).unwrap();
    assert_eq!(stage.stood(&id), Some(RunState::NeedsYou));
    assert_eq!(later.chat(&id, true).unwrap().0.state, State::Needs);
    assert_eq!(stage.stood(&id), Some(RunState::Resting));
    let kept = row(&stage.desk(), &id);
    assert_eq!((kept.state, kept.seen), (State::Needs, true));
    later.delete(&id).unwrap();
    assert_eq!(stage.stood(&id), None);
}

#[test]
fn a_chat_that_was_just_renamed_is_not_the_next_to_go() {
    let stage = Stage::new();
    for n in 0..MOST_CHATS {
        let mut head = kept(&format!("c-kept-{n}"), State::Ready, RESET - 100_000 + n);
        head.row.seen = n != 1;
        stage.db.save_chat("ana@example.com", &head, &[]).unwrap();
    }
    let desk = stage.desk();
    let ids = |desk: &Desk| -> Vec<String> {
        let rows = desk.rows().unwrap();
        rows.into_iter().map(|row| row.id).collect()
    };
    assert_eq!(ids(&desk).last().unwrap(), "c-kept-0");
    // Whoever only looks at a chat has not touched it.
    desk.chat("c-kept-1", true).unwrap();
    desk.rename("c-kept-0", "Tax papers").unwrap();
    let new = desk.send(stage.message("Hello")).unwrap().0.id;
    settled(&desk, &new);
    until("is saved", || Arc::strong_count(&desk) == 1);
    let listed = ids(&desk);
    assert_eq!(listed[..2], [new, "c-kept-0".into()]);
    assert!(!listed.contains(&"c-kept-1".into()));
    // The list and the file have dropped the same one.
    assert!(listed.iter().all(|id| desk.chat(id, false).is_ok()));
    assert_eq!(ids(&stage.desk()), listed);
}

#[test]
fn chats_come_as_soon_as_the_database_is_open() {
    let stage = Stage::new();
    let desk = stage.desk();
    let id = desk.send(stage.message("Hello")).unwrap().0.id;
    settled(&desk, &id);
    stage.closed.store(true, Ordering::SeqCst);
    let later = stage.desk();
    assert!(later.rows().unwrap().is_empty());
    stage.closed.store(false, Ordering::SeqCst);
    assert_eq!(later.rows().unwrap().len(), 1);
}

#[test]
fn the_folders_of_the_chats_are_known_after_a_restart_to_their_owner_only() {
    let stage = Stage::new();
    let desk = stage.desk();
    let project = stage.project().to_string_lossy().into_owned();
    let papers = stage.root.join("papers").to_string_lossy().into_owned();
    let message = |text: &str, path: Option<&String>| Message {
        project: path.map(|path| Folder {
            id: path.clone(),
            name: "papers".into(),
            path: path.clone(),
            git: false,
        }),
        ..stage.message(text)
    };
    for path in [Some(&papers), Some(&project), None, Some(&papers)] {
        let id = desk.send(message("Hello", path)).unwrap().0.id;
        settled(&desk, &id);
        // The next one is later.
        stage.clock.fetch_add(60, Ordering::SeqCst);
    }
    until("is saved", || Arc::strong_count(&desk) == 1);
    let later = stage.desk();
    // The one used last comes first, and none comes twice.
    assert_eq!(later.folders().unwrap(), [papers, project]);
    let ana = stage.who.lock().unwrap().clone();
    stage.signs_in(Some(Account::new("ben@example.com".into(), Some(4))));
    assert!(later.folders().unwrap().is_empty());
    stage.signs_in(None);
    assert_eq!(later.folders(), Err(SIGNED_OUT.into()));
    stage.signs_in(ana);
    assert_eq!(later.folders().unwrap().len(), 2);
}

#[test]
fn what_could_not_be_read_is_read_again_and_not_written_over() {
    let stage = Stage::new();
    let desk = stage.desk();
    desk.set_own(|own| own.note = "I am a nurse.".into())
        .unwrap();
    let id = desk.send(stage.message("Hello")).unwrap().0.id;
    settled(&desk, &id);
    for table in ["agent_setup", "agent_chats"] {
        meddle(&stage.db, &format!("ALTER TABLE {table} RENAME TO away"));
        let later = stage.desk();
        later.rows().unwrap();
        // Neither the notes nor the choice of the agent are known.
        assert_eq!(later.own(), Err(NOT_KEPT.into()));
        let choose = || later.set_own(|own| own.works = Some(Works::Codex));
        assert_eq!(choose(), Err(NOT_KEPT.into()));
        // The page asks again whenever it is told that something changed.
        let told = stage.sent.lock().unwrap().len();
        later.rows().unwrap();
        assert_eq!(stage.sent.lock().unwrap().len(), told);
        meddle(&stage.db, &format!("ALTER TABLE away RENAME TO {table}"));
        assert_eq!(later.rows().unwrap().len(), 1);
        assert_eq!(choose().unwrap().note, "I am a nurse.");
    }
}

#[test]
fn a_chat_that_could_not_be_saved_says_so_once_and_is_saved_with_the_next_change() {
    let stage = Stage::new();
    let desk = stage.desk();
    let unsaved = |desk: &Desk, id: &str| {
        let said = |item: &Item| matches!(item, Item::Note { text, .. } if text == NOT_SAVED);
        items(desk, id).iter().filter(|item| said(item)).count()
    };
    stage.plays("question");
    let id = desk.send(stage.message("Fix the label")).unwrap().0.id;
    until("asks", || stage.stood(&id) == Some(RunState::NeedsYou));
    meddle(&stage.db, "ALTER TABLE agent_chats RENAME TO away");
    desk.send(again(&id, &stage, "The first one")).unwrap();
    until("said", || unsaved(&desk, &id) == 1);
    let ready = row(&desk, &id);
    assert_eq!((ready.state, ready.seen), (State::Ready, false));
    // The page has it too, below the answer.
    let (_, told) = stage.last_told();
    assert!(
        matches!(&told[..], [Item::Note { tone: Tone::Problem, text, action: None, .. }] if text == NOT_SAVED)
    );
    desk.rename(&id, "The label").unwrap();
    assert_eq!(unsaved(&desk, &id), 1);
    meddle(&stage.db, "ALTER TABLE away RENAME TO agent_chats");
    desk.chat(&id, true).unwrap();
    let later = stage.desk();
    assert_eq!(words(&later, &id).len(), 4);
    assert_eq!(row(&later, &id).title, "The label");
}

#[test]
fn a_question_stays_one_when_the_chat_could_not_be_saved() {
    let stage = Stage::new();
    let desk = stage.desk();
    desk.rows().unwrap();
    stage.plays("question");
    meddle(&stage.db, "ALTER TABLE agent_chats RENAME TO away");
    let id = desk.send(stage.message("Fix the label")).unwrap().0.id;
    let noted = || matches!(items(&desk, &id).last(), Some(Item::Note { .. }));
    until("said", noted);
    assert_eq!(*stage.why.lock().unwrap(), Some(Why::Question));
}

#[test]
fn nobody_hears_that_something_is_kept_when_it_is_not() {
    let stage = Stage::new();
    let desk = stage.desk();
    stage.closed.store(true, Ordering::SeqCst);
    let choose = || desk.set_own(|own| own.works = Some(Works::Codex));
    // Not open yet. What is kept there is not known either.
    assert_eq!(choose(), Err(NOT_KEPT.into()));
    assert_eq!(desk.own().unwrap().works, None);
    // It stays closed until Keebye starts again. So long the choice counts.
    let why = "Keebye could not open your saved history.";
    *stage.unkept.lock().unwrap() = Some(why.into());
    assert_eq!(choose(), Err(why.into()));
    assert_eq!(desk.own().unwrap().works, Some(Works::Codex));
}

#[test]
fn every_way_to_fail_leaves_a_way_on() {
    let stage = Stage::new();
    let desk = stage.desk();
    stage.plays("failure");
    let id = desk.send(stage.message("Hello")).unwrap().0.id;
    assert_eq!(settled(&desk, &id).state, State::Needs);
    assert_eq!(buttons(&desk, &id), [Action::SignIn, Action::Retry]);
    stage.installed.lock().unwrap().clear();
    desk.retry(&id, None).unwrap();
    let left = settled(&desk, &id);
    assert_eq!((left.state, &*left.line), (State::Needs, "Could not start"));
    assert_eq!(buttons(&desk, &id), [Action::Retry]);
    let shown = serde_json::to_string(&items(&desk, &id)).unwrap();
    assert!(!shown.contains("example-private-address"));
}

#[test]
fn without_a_folder_there_is_nothing_to_change() {
    let stage = Stage::new();
    let desk = stage.desk();
    let message = Message {
        project: None,
        access: Access::Edit,
        ..stage.message("What is a mutex?")
    };
    let (started, _) = desk.send(message).unwrap();
    assert_eq!(started.access, Access::Read);
    settled(&desk, &started.id);
    let read = |name: &str| fs::read_to_string(Path::new(&stage.own()).join(name)).unwrap();
    assert_eq!(read("start-stdin"), "What is a mutex?");
    assert!(read("start-args").contains("dontAsk"));
}

#[test]
fn a_folder_that_lost_its_git_is_no_hurdle_and_the_page_hears_of_it() {
    let stage = Stage::new();
    let desk = stage.desk();
    let first = Message {
        works: Works::Codex,
        ..stage.message("Hello")
    };
    let id = desk.send(first).unwrap().0.id;
    assert!(settled(&desk, &id).project.unwrap().git);
    assert!(!stage.read("start-args").contains("--skip-git-repo-check"));
    stage.git.store(false, Ordering::SeqCst);
    desk.send(again(&id, &stage, "And now?")).unwrap();
    assert!(!settled(&desk, &id).project.unwrap().git);
    assert!(stage.read("resume-args").contains("--skip-git-repo-check"));
}

#[test]
fn the_only_agent_is_used_and_two_are_a_question() {
    use super::works;
    use Works::{Claude, Codex};
    for (chosen, found, expected) in [
        (None, &[Claude][..], Some(Claude)),
        (None, &[Codex], Some(Codex)),
        // The chosen one was removed since.
        (Some(Claude), &[Codex], Some(Codex)),
        (None, &[Claude, Codex], None),
        (Some(Codex), &[Claude, Codex], Some(Codex)),
        (Some(Codex), &[], None),
    ] {
        assert_eq!(works(chosen, found), expected);
    }
}

#[test]
fn own_words_have_a_size_and_an_empty_name_is_kee() {
    use super::{own_words, LONG_NAME, LONG_NOTE};
    let words = |name: &str, note: &str| Ok((name.to_owned(), note.to_owned()));
    assert_eq!(own_words(" Kee ", " \n"), words("", ""));
    assert_eq!(own_words("Bo\nB", "a\r\nb\u{7}"), words("Bo B", "a\nb"));
    let long = |count: usize| "ă".repeat(count);
    assert!(own_words(&long(40), &long(2000)).is_ok());
    assert_eq!(own_words(&long(41), ""), Err(LONG_NAME.into()));
    assert_eq!(own_words("", &long(2001)), Err(LONG_NOTE.into()));
}

#[test]
fn the_page_gets_a_chat_in_one_piece() {
    let stage = Stage::new();
    let desk = stage.desk();
    let id = desk.send(stage.message("Hello")).unwrap().0.id;
    settled(&desk, &id);
    let (row, items) = desk.chat(&id, true).unwrap();
    let chat = serde_json::to_value(super::Chat { row, items }).unwrap();
    assert_eq!(chat["id"], id);
    assert_eq!(chat["state"], "resting");
    assert_eq!(chat["keepGoing"], false);
    assert_eq!(chat["retryAt"], serde_json::Value::Null);
    assert_eq!(chat["project"]["name"], "site");
    assert_eq!(chat["items"][0]["kind"], "you");
    let setup = serde_json::to_value(super::AgentSetup {
        name: "Kee".into(),
        note: String::new(),
        works: None,
        found: vec![Works::Codex],
        blocked: None,
        unkept: None,
    });
    let expected =
        r#"{"blocked":null,"found":["codex"],"name":"Kee","note":"","unkept":null,"works":null}"#;
    assert_eq!(setup.unwrap().to_string(), expected);
}

#[test]
fn whoever_cannot_chat_hears_why_and_the_page_need_not_read_it() {
    use super::{blocked_by, NOT_CHECKED};
    let sent = |signed_in, open, has_pro, refusal| {
        serde_json::to_value(blocked_by(signed_in, open, has_pro, refusal)).unwrap()
    };
    let says = |why: &str, text: &str| serde_json::json!({ "why": why, "text": text });
    assert!(sent(true, true, true, NEED_PRO).is_null());
    assert_eq!(
        sent(false, false, false, NEED_PRO),
        says("signedOut", SIGNED_OUT)
    );
    assert_eq!(sent(true, false, false, NEED_PRO), says("pro", NEED_PRO));
    assert_eq!(
        sent(true, false, false, PRO_PAUSED),
        says("paused", PRO_PAUSED)
    );
    // The plan is fine, and the sign-in has run out while nobody was online.
    assert_eq!(
        sent(true, false, true, NEED_PRO),
        says("other", NOT_CHECKED)
    );
}
