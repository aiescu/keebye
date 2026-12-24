//! The list of terminals with real programs in it: small shell scripts that
//! stand in for shells and agents.
use super::*;
use crate::factory_runs::instructions::Paper;
use keebye_core::autonomy::{Repeat, Stop, CONTINUE};
use keebye_core::delivery::Delivery;
use keebye_core::owner::Account;
use keebye_core::run_state::{RunKind, RunState, Why};
use portable_pty::CommandBuilder;
use std::sync::atomic::AtomicUsize;
use std::sync::Condvar;
use std::time::Duration;

#[path = "run_tests.rs"]
mod run_tests;

const PATIENCE: Duration = Duration::from_secs(30);
const CONVERSATION: &str = "019fe8f3-e859-7f6d-90fd-b72a079d5050";

/// A page that writes down what it is told.
#[derive(Default)]
struct Notes {
    told: Mutex<Vec<(String, u64, String)>>,
    /// Runs as they were written down, and those that were forgotten.
    runs: Mutex<Vec<(Account, Record)>>,
    forgotten: Mutex<Vec<String>>,
    /// How each terminal stood, one after the other.
    stood: Mutex<Vec<Report>>,
    /// Happens once, while the next report is on its way.
    meanwhile: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    news: Condvar,
}

impl Page for Notes {
    fn output(&self, id: &str, seq: u64, text: &str) {
        self.told
            .lock()
            .unwrap()
            .push((id.into(), seq, text.into()));
        self.news.notify_all();
    }

    fn changed(&self) {
        self.news.notify_all();
    }

    fn remember(&self, owner: &Account, record: Record) {
        self.runs.lock().unwrap().push((owner.clone(), record));
    }

    fn forget(&self, _: &Account, id: &str) {
        self.forgotten.lock().unwrap().push(id.into());
    }

    fn stands(&self, report: Report) {
        let meanwhile = self.meanwhile.lock().unwrap().take();
        if let Some(run) = meanwhile {
            run();
        }
        self.stood.lock().unwrap().push(report);
    }

    fn gone(&self, id: &str) {
        self.stood.lock().unwrap().retain(|report| report.id != id);
    }
}

fn ana() -> Account {
    Account::new("ana@example.com".into(), Some(1))
}

fn ben() -> Account {
    Account::new("ben@example.com".into(), Some(2))
}

/// Who is signed in, for a test to change. Ana has Pro at first.
struct Login {
    who: Mutex<Option<Account>>,
    pro: AtomicBool,
    /// Runs whenever somebody asks for Pro.
    asked: Mutex<Arc<dyn Fn() + Send + Sync>>,
}

impl Accounts for Login {
    fn who(&self) -> Option<Account> {
        self.who.lock().unwrap().clone()
    }

    fn may_work(&self) -> bool {
        let asked = self.asked.lock().unwrap().clone();
        asked();
        self.pro.load(Ordering::Relaxed)
    }
}

impl Login {
    fn when_asked(&self, run: impl Fn() + Send + Sync + 'static) {
        *self.asked.lock().unwrap() = Arc::new(run);
    }

    /// Runs once, when the thread that writes has asked `before` times already.
    fn when_writing(&self, before: usize, run: impl Fn() + Send + Sync + 'static) {
        let asked = AtomicUsize::new(0);
        self.when_asked(move || {
            // Every other thread has a name.
            let writes = std::thread::current().name().is_none();
            if writes && asked.fetch_add(1, Ordering::Relaxed) == before {
                run();
            }
        });
    }
}

struct Desk {
    terminals: Arc<Terminals>,
    notes: Arc<Notes>,
    login: Arc<Login>,
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.terminals.quit();
    }
}

fn script(code: &str) -> Prepare {
    let code = code.to_owned();
    Box::new(move |prompt| {
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", &code]);
        command.cwd(std::env::temp_dir());
        Ok(launch::Ready {
            command,
            name: None,
            paste: prompt.map(keys::prompt),
            paper: None,
            conversation: Some(CONVERSATION.into()),
        })
    })
}

fn about(agent: Agent) -> About {
    About {
        agent,
        access: Access::Ask,
        crew: None,
        project: "/somewhere".into(),
        project_name: "somewhere".into(),
    }
}

impl Desk {
    fn new() -> Self {
        let notes = Arc::new(Notes::default());
        let login = Arc::new(Login {
            who: Mutex::new(Some(ana())),
            pro: AtomicBool::new(true),
            asked: Mutex::new(Arc::new(|| {})),
        });
        let terminals = Terminals::new(notes.clone(), login.clone());
        terminals.follow_account();
        Self {
            terminals,
            notes,
            login,
        }
    }

    /// Somebody else is signed in from now on, or nobody.
    fn sign_in(&self, who: Option<Account>) {
        *self.login.who.lock().unwrap() = who;
        self.terminals.account_changed();
    }

    fn set_pro(&self, pro: bool) {
        self.login.pro.store(pro, Ordering::Relaxed);
        self.terminals.account_changed();
    }

    fn open(&self, agent: Agent, code: &str, prompt: Option<&str>) -> Result<String, String> {
        self.open_with(agent, script(code), prompt)
    }

    fn open_with(
        &self,
        agent: Agent,
        prepare: Prepare,
        prompt: Option<&str>,
    ) -> Result<String, String> {
        let about = about(agent);
        let size = pty::size(80, 24);
        let opened = self.terminals.open(about, prepare, prompt, size, ana())?;
        Ok(opened.id)
    }

    fn live(&self, id: &str) -> Arc<Live> {
        self.terminals.find(id).unwrap()
    }

    fn view(&self, id: &str) -> Terminal {
        self.live(id).view(Some(&ana()))
    }

    fn text(&self, id: &str) -> String {
        let told = self.notes.told.lock().unwrap();
        let own = told.iter().filter(|(from, _, _)| from == id);
        own.map(|(_, _, text)| text.as_str()).collect()
    }

    fn until(&self, what: &str, id: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(self) {
            let late = Instant::now() >= deadline;
            assert!(
                !late,
                "no {what}: {:?} {:?}",
                self.text(id),
                self.terminals.find(id).map(|live| live.view(Some(&ana())))
            );
            let told = self.notes.told.lock().unwrap();
            let _ = self
                .notes
                .news
                .wait_timeout(told, Duration::from_millis(20));
        }
    }

    /// The program can answer before the writer has said that it is done.
    fn until_text(&self, id: &str, needle: &str) {
        self.until(needle, id, |desk| {
            desk.text(id).contains(needle)
                && desk.terminals.find(id).is_ok_and(|live| live.is_idle())
        });
    }

    fn until_ended(&self, id: &str) {
        self.until("end", id, |desk| !desk.view(id).running);
    }

    /// One look, as the clock would take it `later` from now.
    fn look(&self, later: Duration) -> Option<Instant> {
        let mut now = Moment::now();
        now.instant += later;
        now.unix += later.as_secs() as i64;
        self.terminals.look(&now)
    }
}

/// An agent's input line. Shows what is typed or pasted, and what was sent.
const INPUT_LINE: &str = r#"stty raw -echo; exec perl -e '$|=1;
sub line { print "\e[?2004h\e[2J\e[H────\r\n❯ \r\n────\e[2;3H" }
line();
while (sysread(STDIN, $key, 4096)) {
    $key =~ s/\e\[20[01]~//g;
    $sent = $key =~ s/\r$//;
    $text .= $key;
    print $key;
    if ($sent) { line(); print "\e[5;1Hsent:$text.\e[2;3H"; $text = "" }
}'"#;

/// Shows every byte it gets in a readable way.
const ECHO: &str = "stty raw -echo; printf 'ready>'; exec cat -v";

#[test]
fn nine_terminals_run_side_by_side_and_quitting_ends_them_all() {
    let desk = Desk::new();
    let ids: Vec<String> = (0..MAX_TERMINALS)
        .map(|n| {
            let code =
                format!("trap '' HUP; echo number:{n}; seq 1 20000; echo done:{n}; sleep 600");
            desk.open(Agent::Shell, &code, None).unwrap()
        })
        .collect();
    let refused = desk.open(Agent::Shell, "echo no", None);
    assert_eq!(
        refused.unwrap_err(),
        "9 terminals are open. Close one of them first."
    );
    for (n, id) in ids.iter().enumerate() {
        desk.until_text(id, &format!("done:{n}"));
        assert!(desk
            .text(id)
            .starts_with(&format!("number:{n}\r\n1\r\n2\r\n")));
    }
    let programs: Vec<Arc<Live>> = ids.iter().map(|id| desk.live(id)).collect();
    let start = Instant::now();
    desk.terminals.quit();
    let took = start.elapsed();
    for live in &programs {
        while live.running() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!live.running());
    }
    eprintln!("nine stubborn programs ended after {took:?}");
    assert!(took < Duration::from_secs(3), "{took:?}");
}

#[test]
fn closing_makes_room_at_once() {
    let desk = Desk::new();
    let ids: Vec<String> = (0..MAX_TERMINALS)
        .map(|_| {
            desk.open(Agent::Shell, "trap '' HUP; sleep 600", None)
                .unwrap()
        })
        .collect();
    let live = desk.live(&ids[4]);
    desk.terminals.close(&ids[4]).unwrap();
    assert_eq!(desk.terminals.close(&ids[4]).unwrap_err(), GONE);
    desk.open(Agent::Shell, "sleep 600", None).unwrap();
    desk.until("end", &ids[4], |_| !live.running());
}

#[test]
fn a_program_that_starts_while_keebye_quits_ends_too() {
    let desk = Desk::new();
    desk.terminals.quit();
    let start = Instant::now();
    assert_eq!(
        desk.open(Agent::Shell, "sleep 600", None).unwrap_err(),
        GONE
    );
    assert!(start.elapsed() < Duration::from_secs(10));
    assert!(desk.terminals.all().is_empty());
}

#[test]
fn closing_during_the_start_ends_the_program() {
    let desk = Desk::new();
    let about = about(Agent::Shell);
    let page = desk.notes.clone();
    let live = Arc::new(Live::new(
        about,
        script("sleep 600"),
        page,
        desk.login.clone(),
        Arc::default(),
    ));
    live.stop();
    assert!(live.start(pty::size(80, 24), None, ana()).is_err());
    desk.until("end", &live.id, |_| !live.running());
}

#[test]
fn a_failed_start_leaves_no_terminal_and_no_taken_seat() {
    let desk = Desk::new();
    for _ in 0..MAX_TERMINALS + 1 {
        let about = about(Agent::Shell);
        let gone: Prepare = Box::new(|_| Err("The folder is gone.".into()));
        let opened = desk
            .terminals
            .open(about, gone, None, pty::size(80, 24), ana());
        assert_eq!(opened.unwrap_err(), "The folder is gone.");
    }
    assert!(desk.terminals.all().is_empty());
}

#[test]
fn a_restart_keeps_the_terminal_and_goes_on_counting() {
    let desk = Desk::new();
    let id = desk
        .open(
            Agent::Claude,
            "echo hello; read line; exit 3",
            Some("Fix it"),
        )
        .unwrap();
    desk.until_text(&id, "hello");
    let plan = Plan {
        keep_going: true,
        repeat: Some(Repeat {
            prompt: "Again please".into(),
            times: 3,
        }),
    };
    desk.live(&id).set_plan(plan, Some(&ana()));
    assert!(desk.live(&id).restart(pty::size(80, 24), ana()).is_err());
    desk.live(&id).input("\r".into()).unwrap();
    desk.until_ended(&id);
    let ended = desk.view(&id);
    assert_eq!(ended.exit_code, Some(3));
    assert_eq!(
        ended.log.last().map(|entry| entry.what),
        Some(Event::Stopped)
    );
    assert_eq!(desk.live(&id).input("x".into()), Err(pty::ENDED));
    let before = desk.live(&id).attach().seq;

    desk.live(&id).restart(pty::size(100, 30), ana()).unwrap();
    desk.until("second hello", &id, |desk| {
        desk.text(&id).matches("hello").count() == 2
    });
    let again = desk.view(&id);
    assert!(again.running);
    assert_eq!(again.exit_code, None);
    assert_eq!(again.prompt.as_deref(), Some("Fix it"));
    assert!(again.plan.keep_going && again.plan.repeat.is_none());
    let told = desk.notes.told.lock().unwrap();
    let numbers: Vec<u64> = told.iter().map(|(_, seq, _)| *seq).collect();
    assert_eq!(numbers, (1..=numbers.len() as u64).collect::<Vec<_>>());
    drop(told);
    let attached = desk.live(&id).attach();
    assert!(attached.seq > before);
    // Nothing of the old program is drawn again.
    assert_eq!(attached.data, "hello\r\n");
}

#[cfg(target_os = "macos")]
#[test]
fn instructions_lie_on_the_disk_only_while_the_agent_runs() {
    let desk = Desk::new();
    let paths = Arc::new(Mutex::new(Vec::new()));
    let given = paths.clone();
    let prepare: Prepare = Box::new(move |_| {
        let paper = Paper::write("Look closely.").unwrap();
        given.lock().unwrap().push(paper.path().to_owned());
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", "cat \"$0\"; read line"]);
        command.arg(paper.path());
        Ok(launch::Ready {
            command,
            name: None,
            paste: None,
            paper: Some(paper),
            conversation: None,
        })
    });
    let id = desk.open_with(Agent::Claude, prepare, None).unwrap();
    let path = |start: usize| paths.lock().unwrap()[start].clone();
    desk.until_text(&id, "Look closely.");
    assert!(path(0).exists());
    desk.live(&id).input("\r".into()).unwrap();
    desk.until_ended(&id);
    assert!(!path(0).exists());
    // A new start gets its own.
    desk.live(&id).restart(pty::size(80, 24), ana()).unwrap();
    assert!(path(1).exists());
    desk.terminals.close(&id).unwrap();
    desk.until("removal", &id, |_| !path(1).exists());
}

#[test]
fn a_restart_ends_what_the_program_before_left_running() {
    let desk = Desk::new();
    let code = "set -m; sleep 600 & echo \"left:$!.\"";
    let id = desk.open(Agent::Shell, code, None).unwrap();
    desk.until_ended(&id);
    let text = desk.text(&id);
    let left = text.split("left:").nth(1).unwrap().split('.').next();
    let left: i32 = left.unwrap().parse().unwrap();
    assert!(crate::terminal::started(left).is_some());
    desk.live(&id).restart(pty::size(80, 24), ana()).unwrap();
    desk.until("the command's end", &id, |_| {
        crate::terminal::started(left).is_none()
    });
}

#[test]
fn a_question_to_the_terminal_waits_for_the_first_window() {
    let desk = Desk::new();
    // Codex asks where the cursor is and waits for the answer.
    let code = "stty raw -echo; printf '\\033[6n'; dd bs=6 count=1 2>/dev/null | cat -v; read a";
    let id = desk.open(Agent::Codex, code, None).unwrap();
    desk.until_text(&id, "\x1b[6n");
    assert_eq!(desk.live(&id).attach().data, "\x1b[6n");
    desk.live(&id).input("\x1b[1;1R".into()).unwrap();
    desk.until_text(&id, "^[[1;1R");
}

#[test]
fn a_prompt_goes_to_every_terminal_that_can_take_it() {
    let desk = Desk::new();
    let plain = desk.open(Agent::Shell, ECHO, None).unwrap();
    let marked = desk
        .open(
            Agent::Codex,
            &format!("printf '\\033[?2004h'; {ECHO}").replace("ready>", "ready>\\r\\n› "),
            None,
        )
        .unwrap();
    let typing = desk.open(Agent::Shell, ECHO, None).unwrap();
    let ended = desk.open(Agent::Shell, "echo ready\\>", None).unwrap();
    for id in [&plain, &marked, &typing, &ended] {
        desk.until_text(id, "ready>");
    }
    desk.until_ended(&ended);
    desk.live(&typing).input("half".into()).unwrap();

    let ids = [&plain, &marked, &typing, &ended, &"unknown".to_owned()].map(Clone::clone);
    let delivery = desk.terminals.send(&ids, "one\x1b[201~\ntwo\x03\n");
    assert_eq!(delivery.sent, ids[..2]);
    assert_eq!(delivery.skipped, ids[2..]);
    desk.until_text(&plain, "one two^M");
    desk.until_text(&marked, "^[[200~one^Mtwo^[[201~^M");
    assert_eq!(desk.view(&plain).prompt.as_deref(), Some("one\ntwo"));
    assert_eq!(desk.view(&typing).prompt, None);

    desk.live(&typing).input("\r".into()).unwrap();
    assert_eq!(desk.terminals.send(&ids[2..3], "now").sent.len(), 1);
    desk.until_text(&typing, "half^Mnow^M");
}

#[test]
fn continue_now_keeps_the_prompt_for_a_hand_over() {
    let desk = Desk::new();
    let id = desk.open(Agent::Codex, INPUT_LINE, None).unwrap();
    desk.until_text(&id, LINE_READY);
    assert!(desk.live(&id).say("Fix the parser", Some(&ana())));
    desk.until_text(&id, "sent:Fix the parser.");
    assert!(desk.live(&id).say(CONTINUE, Some(&ana())));
    desk.until_text(&id, "sent:Continue");
    assert_eq!(desk.view(&id).prompt.as_deref(), Some("Fix the parser"));
    // The page sends the same words.
    let page = include_str!("../../../src/terminal-plan.ts");
    assert!(page.contains(&format!("CONTINUE = \"{CONTINUE}\"")));
}

#[test]
fn dictated_words_wait_in_the_line_for_the_person() {
    let desk = Desk::new();
    let id = desk.open(Agent::Shell, ECHO, None).unwrap();
    desk.until_text(&id, "ready>");
    desk.live(&id).insert("rm -rf build\nls").unwrap();
    desk.until_text(&id, "rm -rf build ls");
    assert!(!desk.text(&id).contains("^M"));
    // It is a draft now, so nothing is sent on top of it.
    assert!(!desk.live(&id).say("other", Some(&ana())));
}

#[test]
fn a_first_prompt_waits_for_a_quiet_moment() {
    let desk = Desk::new();
    let id = desk.open(Agent::Shell, ECHO, Some("hello\nthere")).unwrap();
    desk.until_text(&id, "ready>");
    assert_eq!(desk.view(&id).prompt.as_deref(), Some("hello\nthere"));
    assert!(desk.look(Duration::ZERO).is_some());
    assert_eq!(desk.text(&id), "ready>");
    desk.look(Duration::from_secs(2));
    desk.until_text(&id, "hello there^M");
    // Only once.
    desk.look(Duration::from_secs(4));
    desk.look(Duration::from_secs(6));
    assert_eq!(desk.text(&id), "ready>hello there^M");
}

/// Refuses whatever `refuses` names in the next terminal. Returns everything
/// that Keebye tried to write there.
fn spoil(refuses: fn(&str) -> bool) -> Arc<Mutex<Vec<String>>> {
    let tried = Arc::new(Mutex::new(Vec::new()));
    let list = tried.clone();
    pty::tests::spoil_next(move |bytes| {
        let text = String::from_utf8_lossy(bytes).into_owned();
        let refused = refuses(&text);
        list.lock().unwrap().push(text);
        if refused {
            Err(pty::tests::broken())
        } else {
            Ok(bytes.len())
        }
    });
    tried
}

impl Desk {
    /// Looks second after second, as the clock would.
    fn look_until(&self, what: &str, id: &str, done: impl Fn(&Self) -> bool) {
        for later in 1..60 {
            if done(self) {
                return;
            }
            self.look(Duration::from_secs(later));
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("no {what}: {:?} {:?}", self.text(id), self.view(id));
    }

    /// Whether the person last heard that it needs them.
    fn needs_person(&self, id: &str) -> bool {
        let stood = self.notes.stood.lock().unwrap();
        let last = stood.iter().rev().find(|report| report.id == id);
        last.is_some_and(|report| report.state == RunState::NeedsYou)
    }

    /// The prompt that needs a look of the person.
    fn draft(&self, id: &str) -> Option<(Delivery, String)> {
        let draft = self.view(id).draft?;
        draft
            .state
            .needs_review()
            .then_some((draft.state, draft.text))
    }
}

#[test]
fn a_first_prompt_that_is_refused_is_kept_and_not_tried_again() {
    let desk = Desk::new();
    let tried = spoil(|text| text.contains("fix it"));
    let id = desk.open(Agent::Shell, ECHO, Some("fix it")).unwrap();
    desk.until_text(&id, "ready>");
    let waiting = desk.view(&id).draft.unwrap();
    assert_eq!(waiting.state, Delivery::Waiting);
    assert!(!desk.needs_person(&id));
    desk.look_until("draft", &id, |desk| desk.draft(&id).is_some());
    let draft = Some((Delivery::Unsent, "fix it".to_owned()));
    assert_eq!(desk.draft(&id), draft);
    for later in 10..30 {
        desk.look(Duration::from_secs(later));
    }
    assert!(desk.needs_person(&id));
    assert_eq!(tried.lock().unwrap().len(), 1);
    assert_eq!(desk.text(&id), "ready>");
    assert_eq!(desk.draft(&id), draft);
}

#[test]
fn a_first_prompt_whose_return_is_refused_stays_in_the_line() {
    let desk = Desk::new();
    let tried = spoil(|text| text == "\r");
    let id = desk
        .open(Agent::Claude, &suggesting(""), Some("update"))
        .unwrap();
    desk.until_text(&id, "drawn0.");
    desk.look_until("draft", &id, |desk| desk.draft(&id).is_some());
    // It stands there for the person, and nobody knows more than that.
    let draft = Some((Delivery::Uncertain, "update".to_owned()));
    assert_eq!(desk.draft(&id), draft);
    assert!(desk.text(&id).contains("❯ update"));
    for later in 60..90 {
        desk.look(Duration::from_secs(later));
    }
    let pasted = "\x1b[200~update\x1b[201~".to_owned();
    assert_eq!(*tried.lock().unwrap(), [pasted, "\r".to_owned()]);
    assert!(!desk.live(&id).say("update", Some(&ana())));
    assert!(!desk.text(&id).contains("SENT["));
}

#[test]
fn a_first_prompt_is_refused_by_a_program_that_reads_nothing() {
    let desk = Desk::new();
    let code = "stty raw -echo; echo ready; exec sleep 600";
    let id = desk.open(Agent::Shell, code, Some("fix it")).unwrap();
    desk.until_text(&id, "ready");
    let live = desk.live(&id);
    while live.input("\r".repeat(1024 * 1024)).is_ok() {}
    assert!(!live.say("something else", Some(&ana())));
    desk.look_until("draft", &id, |desk| desk.draft(&id).is_some());
    // What was refused at once is still where the person wrote it.
    let draft = Some((Delivery::Unsent, "fix it".to_owned()));
    assert_eq!(desk.draft(&id), draft);
    assert!(!live.say("something else", Some(&ana())));
    assert_eq!(desk.draft(&id), draft);
}

#[test]
fn a_prompt_left_by_an_ended_program_is_sent_only_by_the_person() {
    let seen = std::env::temp_dir().join(format!("keebye-again-{}", uuid::Uuid::new_v4()));
    let desk = Desk::new();
    // The first time it ends before it takes a prompt.
    let code = format!(
        "if [ -e '{0}' ]; then {INPUT_LINE}\nfi; touch '{0}'; echo up; read a; exit 3",
        seen.display()
    );
    let id = desk.open(Agent::Codex, &code, Some("update")).unwrap();
    desk.until_text(&id, "up");
    desk.live(&id).input("\r".into()).unwrap();
    desk.until_ended(&id);
    let draft = Some((Delivery::Unsent, "update".to_owned()));
    assert_eq!(desk.draft(&id), draft);
    desk.look(Duration::ZERO);
    assert!(desk.needs_person(&id));

    desk.live(&id).restart(pty::size(80, 24), ana()).unwrap();
    desk.until_text(&id, LINE_READY);
    for later in 1..40 {
        desk.look(Duration::from_secs(later));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!desk.text(&id).contains("update"));
    assert_eq!(desk.draft(&id), draft);

    assert!(desk.live(&id).say("update", Some(&ana())));
    desk.until_text(&id, "sent:update.");
    for later in 40..60 {
        desk.look(Duration::from_secs(later));
    }
    assert_eq!(desk.text(&id).matches("sent:").count(), 1);
    std::fs::remove_file(seen).unwrap();
}

#[test]
fn a_draft_leaves_only_once_it_is_on_its_way_or_discarded() {
    let desk = Desk::new();
    let refuses = |text: &str| text.contains("fix it");
    let tried = spoil(refuses);
    let id = desk.open(Agent::Shell, ECHO, None).unwrap();
    desk.until_text(&id, "ready>");
    assert!(desk.live(&id).say("fix it", Some(&ana())));
    desk.until("draft", &id, |desk| desk.draft(&id).is_some());
    let draft = desk.view(&id).draft.unwrap().id;
    let (live, me) = (desk.live(&id), ana());

    // Nobody else can send or discard it.
    assert!(live.settle_draft(draft, None, Some(&ben())).is_err());
    assert!(live.settle_draft(draft, Some("x"), None).is_err());
    // This terminal has lost its input, so it stays. The thread that wrote
    // needs a moment to end.
    std::thread::sleep(Duration::from_millis(100));
    assert!(live.settle_draft(draft, Some("other"), Some(&me)).is_err());
    assert_eq!(desk.view(&id).draft.unwrap().id, draft);
    assert_eq!(tried.lock().unwrap().len(), 1);

    live.settle_draft(draft, None, Some(&me)).unwrap();
    assert_eq!(desk.view(&id).draft, None);
    // A second click on the same button does nothing more.
    assert!(live.settle_draft(draft, Some("other"), Some(&me)).is_err());
}

#[test]
fn a_draft_is_sent_once_and_not_into_a_line_that_is_taken() {
    let desk = Desk::new();
    let id = desk.open(Agent::Shell, ECHO, Some("fix it")).unwrap();
    desk.until_text(&id, "ready>");
    desk.sign_in(None);
    desk.look(Duration::from_secs(1));
    desk.sign_in(Some(ana()));
    desk.look(Duration::from_secs(2));
    let draft = desk.view(&id).draft.unwrap();
    assert_eq!(draft.state, Delivery::Unsent);
    let (live, me) = (desk.live(&id), ana());

    live.input("half".into()).unwrap();
    assert!(live.settle_draft(draft.id, Some("x"), Some(&me)).is_err());
    assert_eq!(desk.view(&id).draft.as_ref(), Some(&draft));
    live.input("\r".into()).unwrap();
    // The person has changed the words.
    let words = Some("fix all of it");
    live.settle_draft(draft.id, words, Some(&me)).unwrap();
    assert!(live.settle_draft(draft.id, words, Some(&me)).is_err());
    desk.until_text(&id, "half^Mfix all of it^M");
    for later in 3..20 {
        desk.look(Duration::from_secs(later));
        desk.settle();
    }
    assert_eq!(desk.text(&id).matches("fix").count(), 1);
    assert_eq!(desk.view(&id).draft, None);
    assert_eq!(desk.view(&id).prompt.as_deref(), words);
}

#[test]
fn a_draft_sent_from_many_sides_at_once_goes_in_once() {
    let desk = Desk::new();
    let id = desk.open(Agent::Shell, ECHO, Some("fix it")).unwrap();
    desk.until_text(&id, "ready>");
    desk.sign_in(None);
    desk.look(Duration::from_secs(1));
    desk.sign_in(Some(ana()));
    desk.look(Duration::from_secs(2));
    let draft = desk.view(&id).draft.unwrap().id;
    let accepted: usize = std::thread::scope(|scope| {
        let send = || {
            let live = desk.live(&id);
            // Again and again, also after the first one has gone in.
            let tries = (0..50).filter(|_| {
                std::thread::sleep(Duration::from_millis(5));
                live.settle_draft(draft, Some("fix it"), Some(&ana()))
                    .is_ok()
            });
            tries.count()
        };
        let sides: Vec<_> = (0..4).map(|_| scope.spawn(send)).collect();
        sides.into_iter().map(|side| side.join().unwrap()).sum()
    });
    assert_eq!(accepted, 1);
    desk.until_text(&id, "fix it^M");
    assert_eq!(desk.text(&id).matches("fix it").count(), 1);
}

#[test]
fn a_prompt_that_breaks_off_after_it_was_taken_is_never_called_sent() {
    for (refuses, state) in [
        (
            (|text| text.contains("fix it")) as fn(&str) -> bool,
            Delivery::Unsent,
        ),
        // Between the text and its Return.
        (|text| text == "\r", Delivery::Uncertain),
    ] {
        let desk = Desk::new();
        let tried = spoil(refuses);
        let id = desk.open(Agent::Shell, ECHO, None).unwrap();
        desk.until_text(&id, "ready>");
        // The queue takes it, and only then does the writer fail.
        let delivery = desk.terminals.send(std::slice::from_ref(&id), "fix it");
        assert_eq!(delivery.sent, std::slice::from_ref(&id));
        desk.until("draft", &id, |desk| desk.draft(&id).is_some());
        assert_eq!(desk.draft(&id), Some((state, "fix it".to_owned())));
        // Nothing to go on with, because the agent may never have had it.
        assert_eq!(desk.view(&id).prompt, None);
        let count = tried.lock().unwrap().len();
        desk.look(Duration::from_secs(20));
        assert!(!desk.live(&id).say("fix it", Some(&ana())));
        assert_eq!(tried.lock().unwrap().len(), count);
        assert!(!desk.text(&id).contains("^M"));
    }
}

/// An echo that also shows what it was started with.
const STARTED_WITH: &str = "printf 'given[%s]' \"$1\"; ";

/// A program that gets its prompt as an agent would: as an argument, or left
/// to paste. `meanwhile` runs while the start is prepared.
fn as_an_agent(code: &str, meanwhile: impl Fn() + Send + Sync + 'static) -> Prepare {
    let code = format!("{STARTED_WITH}{code}");
    Box::new(move |prompt| {
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", &code]);
        command.cwd(std::env::temp_dir());
        meanwhile();
        Ok(launch::with_prompt(command, prompt.map(keys::prompt)))
    })
}

/// An input line that shortens a long paste as both agents do, and says how
/// many letters were sent.
const SHORTENS: &str = r#"stty raw -echo; exec perl -e '$|=1;
sub line { print "\e[?2004h\e[2J\e[H────\r\n❯ \r\n────\e[2;3H" }
line();
while (sysread(STDIN, $key, 4096)) {
    $text .= $key;
    $text =~ s/\e\[20[01]~//g;
    if ($text =~ s/\r$//) { line(); print "\e[5;1Hsent:", length($text), ".\e[2;3H"; $text = "" }
    else { print "\e[2;3H\e[K", length($text) > 60 ? "[Pasted text]" : $text }
}'"#;

fn more_than_an_argument() -> String {
    "word ".repeat(4 * 1024).trim_end().to_owned()
}

#[test]
fn nothing_starts_once_the_account_has_changed() {
    let long = more_than_an_argument();
    // As an argument, and as a paste because it is one word or too long.
    for prompt in ["Fix tests", "update", &long] {
        for (who, pro) in [(Some(ben()), true), (None, true), (Some(ana()), false)] {
            let desk = Desk::new();
            let ran = std::env::temp_dir().join(format!("keebye-ran-{}", uuid::Uuid::new_v4()));
            let login = desk.login.clone();
            let prepare = as_an_agent(&format!("touch '{}'", ran.display()), move || {
                *login.who.lock().unwrap() = who.clone();
                login.pro.store(pro, Ordering::Relaxed);
            });
            let opened = desk.open_with(Agent::Claude, prepare, Some(prompt));
            let problem = opened.unwrap_err();
            assert!(problem.contains("nothing was started"), "{problem}");
            assert!(desk.terminals.all().is_empty());
            std::thread::sleep(Duration::from_millis(100));
            assert!(!ran.exists());
        }
    }
}

#[test]
fn a_renewed_login_sends_a_first_prompt_once() {
    let long = more_than_an_argument();
    for prompt in ["Fix tests", "update", &long] {
        let desk = Desk::new();
        let login = desk.login.clone();
        // The server tells the ID of the person while the start is prepared.
        let prepare = as_an_agent(SHORTENS, move || {
            *login.who.lock().unwrap() = Some(Account::new("user_1".into(), Some(1)));
        });
        let id = desk.open_with(Agent::Codex, prepare, Some(prompt)).unwrap();
        desk.until_text(&id, LINE_READY);
        for later in 1..20 {
            // And the login is refreshed all the time.
            desk.terminals.account_changed();
            desk.look(Duration::from_secs(later));
            desk.settle();
            std::thread::sleep(Duration::from_millis(100));
        }
        let given = desk.text(&id).contains(&format!("given[{prompt}]"));
        let sent = desk.text(&id).matches("sent:").count();
        let whole = format!("sent:{}.", prompt.len());
        assert_eq!(desk.text(&id).contains(&whole), sent == 1);
        assert_eq!(
            (given, sent),
            if prompt == "Fix tests" {
                (true, 0)
            } else {
                (false, 1)
            }
        );
        assert_eq!(desk.view(&id).draft, None);
    }
}

#[test]
fn a_waiting_prompt_goes_to_nobody_elses_account() {
    for who in [Some(ben()), None] {
        let desk = Desk::new();
        let id = desk.open(Agent::Shell, ECHO, Some("secret plan")).unwrap();
        desk.until_text(&id, "ready>");
        desk.sign_in(who.clone());
        for later in 1..20 {
            desk.look(Duration::from_secs(later));
            desk.settle();
        }
        assert_eq!(desk.text(&id), "ready>");
        // It is kept, and only its writer reads it.
        let seen = desk.live(&id).view(who.as_ref());
        assert_eq!((seen.draft, seen.prompt), (None, None));
        assert!(seen.running);
        assert!(!desk.needs_person(&id));

        // Its writer comes back, and still has to say so again.
        desk.sign_in(Some(Account::new("ana@example.com".into(), Some(7))));
        for later in 20..40 {
            desk.look(Duration::from_secs(later));
            desk.settle();
        }
        assert_eq!(desk.text(&id), "ready>");
        let draft = Some((Delivery::Unsent, "secret plan".to_owned()));
        assert_eq!(desk.draft(&id), draft);
        assert!(desk.needs_person(&id));
    }
}

#[test]
fn a_waiting_prompt_waits_until_pro_is_back() {
    let desk = Desk::new();
    let id = desk.open(Agent::Shell, ECHO, Some("fix it")).unwrap();
    desk.until_text(&id, "ready>");
    desk.set_pro(false);
    for later in 1..20 {
        assert!(desk.look(Duration::from_secs(later)).is_some());
        desk.settle();
    }
    assert_eq!(desk.text(&id), "ready>");
    assert_eq!(desk.view(&id).draft.unwrap().state, Delivery::Waiting);
    desk.set_pro(true);
    for later in 20..40 {
        desk.look(Duration::from_secs(later));
        desk.settle();
    }
    desk.until_text(&id, "fix it^M");
    assert_eq!(desk.text(&id).matches("fix it").count(), 1);
    assert_eq!(desk.view(&id).draft, None);
}

#[test]
fn an_account_that_changes_after_the_text_gives_no_return() {
    for who in [Some(ben()), None] {
        let desk = Desk::new();
        let tried = spoil(|_| false);
        let id = desk
            .open(Agent::Claude, &suggesting(""), Some("update"))
            .unwrap();
        desk.until_text(&id, "drawn0.");
        for later in 1..60 {
            desk.look(Duration::from_secs(later));
            desk.settle();
            if !tried.lock().unwrap().is_empty() {
                break;
            }
        }
        desk.until_text(&id, "❯ update");
        desk.sign_in(who.clone());
        for later in 60..90 {
            desk.look(Duration::from_secs(later));
            desk.settle();
        }
        assert!(!desk.text(&id).contains("SENT["));
        assert_eq!(desk.live(&id).view(who.as_ref()).draft, None);
        // The text stands in the line, which its writer has to know.
        let draft = Some((Delivery::Uncertain, "update".to_owned()));
        assert_eq!(desk.draft(&id), draft);
    }
}

#[test]
fn pro_that_ends_after_the_text_holds_the_return_back() {
    // A shell gets both at once, so the Return is given up.
    let desk = Desk::new();
    let id = desk.open(Agent::Shell, ECHO, Some("fix it")).unwrap();
    desk.until_text(&id, "ready>");
    let login = Arc::downgrade(&desk.login);
    desk.login.when_writing(1, move || {
        let login = login.upgrade().unwrap();
        login.pro.store(false, Ordering::Relaxed);
    });
    desk.look_until("draft", &id, |desk| desk.draft(&id).is_some());
    desk.set_pro(true);
    for later in 60..80 {
        desk.look(Duration::from_secs(later));
        desk.settle();
    }
    assert_eq!(desk.text(&id), "ready>fix it");
    let draft = Some((Delivery::Uncertain, "fix it".to_owned()));
    assert_eq!(desk.draft(&id), draft);

    // An agent gets the Return once its line shows the text, and that can wait.
    let desk = Desk::new();
    let id = desk
        .open(Agent::Claude, &suggesting(""), Some("update"))
        .unwrap();
    desk.until_text(&id, "drawn0.");
    desk.look_until("text", &id, |desk| desk.text(&id).contains("❯ update"));
    desk.set_pro(false);
    for later in 60..90 {
        desk.look(Duration::from_secs(later));
        desk.settle();
    }
    assert!(!desk.text(&id).contains("SENT["));
    desk.set_pro(true);
    for later in 90..120 {
        desk.look(Duration::from_secs(later));
        desk.settle();
    }
    desk.until_text(&id, "SENT[update]");
    assert_eq!(desk.text(&id).matches("SENT[").count(), 1);
}

#[test]
fn a_terminal_that_is_closed_takes_nothing_more() {
    // Closed right before the text, and right before its Return.
    for (questions, written) in [(0, vec![]), (1, vec!["fix it"])] {
        let desk = Desk::new();
        let tried = spoil(|_| false);
        let id = desk.open(Agent::Shell, ECHO, Some("fix it")).unwrap();
        desk.until_text(&id, "ready>");
        let live = desk.live(&id);
        let (all, closing) = (Arc::downgrade(&desk.terminals), Arc::downgrade(&live));
        desk.login.when_writing(questions, move || {
            let live = closing.upgrade().unwrap();
            all.upgrade().unwrap().close(&live.id).unwrap();
            while live.running() {
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        for later in 1..60 {
            desk.look(Duration::from_secs(later));
            std::thread::sleep(Duration::from_millis(20));
            if !live.running() {
                break;
            }
        }
        assert!(!live.running());
        // Long enough for a Return that nobody stopped.
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(*tried.lock().unwrap(), written);
    }
}

#[test]
fn the_account_is_asked_again_between_a_prompt_and_its_return() {
    // The first question comes before the text, the second before the Return.
    for (questions, shown, state) in [
        (0, "ready>", Delivery::Unsent),
        (1, "ready>fix it", Delivery::Uncertain),
    ] {
        let desk = Desk::new();
        let id = desk.open(Agent::Shell, ECHO, None).unwrap();
        desk.until_text(&id, "ready>");
        let (login, asked) = (Arc::downgrade(&desk.login), Mutex::new(0));
        desk.login.when_asked(move || {
            let mut asked = asked.lock().unwrap();
            if *asked == questions {
                let login = login.upgrade().unwrap();
                *login.who.lock().unwrap() = Some(ben());
            }
            *asked += 1;
        });
        assert!(desk.live(&id).say("fix it", Some(&ana())));
        desk.until("draft", &id, |desk| desk.draft(&id).is_some());
        assert_eq!(desk.draft(&id), Some((state, "fix it".to_owned())));
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(desk.text(&id), shown);
    }
}

/// Draws like Codex without lines, and a menu as soon as the file `$MENU` is there.
const ASKING: &str = r#"stty raw -echo; exec perl -e '$|=1;
sub line { print "\e[?2004h\e[2J\e[H› " . join("\r\n  ", split(/\r/, $text)) . "\r\n\r\n  ? for shortcuts" }
line();
while (1) {
    $in = ""; vec($in, 0, 1) = 1;
    if (!select($in, undef, undef, 0.02)) {
        next if $asks || !-e $ENV{MENU};
        $asks = 1;
        print "\e[2J\e[H  Run npm test?\r\n\r\n› 1. Yes, proceed\r\n  2. No\r\n\r\n  enter confirm · esc skip";
        next;
    }
    sysread(STDIN, $key, 4096) or last;
    if ($asks) { print "PRESSED" if $key =~ /\r/; next }
    $key =~ s/\e\[20[01]~//g;
    $sent = $key =~ s/\r$//;
    $text .= $key;
    line();
    if ($sent) { print "\e[9;1HSENT[" . join("|", split(/\r/, $text)) . "]"; $text = "" }
}'"#;

impl Notes {
    fn until_told(&self, needle: &str) {
        let deadline = Instant::now() + PATIENCE;
        let told = || {
            self.told
                .lock()
                .unwrap()
                .iter()
                .any(|one| one.2.contains(needle))
        };
        while !told() {
            assert!(Instant::now() < deadline, "no {needle}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn a_question_that_opens_while_a_prompt_is_on_its_way_gets_no_return() {
    // It opens right before the text, and right before its Return.
    for (asked, state) in [(0, Delivery::Unsent), (1, Delivery::Uncertain)] {
        let desk = Desk::new();
        let menu = std::env::temp_dir().join(format!("keebye-menu-{}", uuid::Uuid::new_v4()));
        let code = format!("export MENU={menu:?}; {ASKING}");
        let id = desk.open(Agent::Codex, &code, None).unwrap();
        desk.until_text(&id, "for shortcuts");
        let (notes, opens) = (Arc::downgrade(&desk.notes), menu.clone());
        desk.login.when_writing(asked, move || {
            std::fs::write(&opens, "").unwrap();
            notes.upgrade().unwrap().until_told("esc skip");
        });
        assert!(desk.live(&id).say("fix it", Some(&ana())));
        desk.until("draft", &id, |desk| desk.draft(&id).is_some());
        assert_eq!(desk.draft(&id), Some((state, "fix it".to_owned())));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!desk.text(&id).contains("PRESSED"));
        std::fs::remove_file(menu).unwrap();
    }
}

#[test]
fn a_prompt_that_is_a_list_is_no_question() {
    const LIST: &str = "1. Fix the parser\n2. Fix the tests";
    let sent = "SENT[1. Fix the parser|2. Fix the tests]";
    let desk = Desk::new();
    let id = desk.open(Agent::Codex, ASKING, None).unwrap();
    desk.until_text(&id, "for shortcuts");
    let notes = Arc::downgrade(&desk.notes);
    desk.login.when_writing(1, move || {
        notes.upgrade().unwrap().until_told("2. Fix the tests");
    });
    assert!(desk.live(&id).say(LIST, Some(&ana())));
    desk.until_text(&id, sent);

    let id = desk.open(Agent::Codex, ASKING, Some(LIST)).unwrap();
    desk.until_text(&id, "for shortcuts");
    desk.look_until("prompt", &id, |desk| desk.text(&id).contains(sent));
}

#[test]
fn autonomous_mode_types_nothing_for_another_account() {
    for at_limit in [true, false] {
        let desk = Desk::new();
        let id = if at_limit {
            desk.after_work(AT_LIMIT, keep_going())
        } else {
            desk.about_to_repeat()
        };
        desk.sign_in(Some(ben()));
        desk.pass_the_reset();
        assert_eq!(desk.sent(&id), Vec::<String>::new());
        let seen = desk.live(&id).view(Some(&ben()));
        assert_eq!(seen.plan, Plan::default());
        assert_eq!(desk.log(&id).last(), Some(&Event::Stopped));
        // The program itself is not touched, and Ana's plan is over for good.
        assert!(seen.running);
        desk.sign_in(Some(ana()));
        desk.pass_the_reset();
        assert_eq!(desk.sent(&id), Vec::<String>::new());
    }
}

#[test]
fn autonomous_mode_goes_on_once_its_own_account_is_back() {
    let desk = Desk::new();
    let id = desk.about_to_repeat();
    for (who, pro) in [(None, true), (Some(ana()), false)] {
        desk.sign_in(who.clone());
        desk.set_pro(pro);
        desk.pass_the_reset();
        assert_eq!(desk.sent(&id), Vec::<String>::new());
        let plan = desk.live(&id).view(who.as_ref()).plan;
        let prompt = plan.repeat.unwrap().prompt;
        // Nobody else reads the prompt meanwhile.
        assert_eq!(prompt, if who.is_some() { "again" } else { "" });
    }
    desk.set_pro(true);
    desk.pass_the_reset();
    assert!(!desk.sent(&id).is_empty());
}

#[test]
fn an_autonomous_key_asks_the_account_itself() {
    let desk = Desk::new();
    let id = desk.about_to_repeat();
    // The look finds the right account, and the writer does not any more.
    let (login, asked) = (Arc::downgrade(&desk.login), Mutex::new(0));
    desk.login.when_asked(move || {
        let writer = std::thread::current().name().is_none();
        let mut asked = asked.lock().unwrap();
        if writer && *asked == 0 {
            let login = login.upgrade().unwrap();
            login.pro.store(false, Ordering::Relaxed);
            *asked += 1;
        }
    });
    desk.pass_the_reset();
    assert_eq!(desk.sent(&id), Vec::<String>::new());
    let view = desk.view(&id);
    assert_eq!((view.phase, view.repeats), (Phase::Watching, 0));
    assert!(desk.log(&id).is_empty());
    // Nothing was used up.
    desk.set_pro(true);
    desk.pass_the_reset();
    assert!(!desk.sent(&id).is_empty());
}

#[test]
fn a_plan_that_is_switched_off_stops_what_is_on_its_way() {
    let desk = Desk::new();
    let id = desk.about_to_repeat();
    let live = Arc::downgrade(&desk.live(&id));
    desk.login.when_asked(move || {
        if std::thread::current().name().is_none() {
            live.upgrade().unwrap().set_plan(Plan::default(), None);
        }
    });
    desk.pass_the_reset();
    assert_eq!(desk.sent(&id), Vec::<String>::new());
    let view = desk.view(&id);
    assert_eq!((view.phase, view.repeats), (Phase::Off, 0));
    assert_eq!(view.prompt, None);
}

#[test]
fn another_account_restarts_a_terminal_without_its_plan() {
    let desk = Desk::new();
    let id = desk
        .open(Agent::Claude, "echo hello; read line", None)
        .unwrap();
    desk.until_text(&id, "hello");
    desk.live(&id).set_plan(keep_going(), Some(&ana()));
    desk.live(&id).input("\r".into()).unwrap();
    desk.until_ended(&id);
    let size = pty::size(80, 24);
    // Ben is not signed in yet.
    let refused = desk.live(&id).restart(size, ben()).unwrap_err();
    assert!(refused.contains("nothing was started"), "{refused}");
    assert!(desk.view(&id).plan.keep_going);
    assert!(desk.live(&id).attach().data.contains("hello"));
    desk.sign_in(Some(ben()));
    desk.live(&id).restart(size, ben()).unwrap();
    let seen = desk.live(&id).view(Some(&ben()));
    assert!(seen.running);
    assert_eq!(seen.plan, Plan::default());
}

#[test]
fn nobody_looks_at_terminals_where_nothing_happens() {
    let desk = Desk::new();
    let shell = desk.open(Agent::Shell, ECHO, None).unwrap();
    desk.until_text(&shell, "ready>");
    assert_eq!(desk.look(Duration::ZERO), None);

    let agent = desk.open(Agent::Claude, ECHO, None).unwrap();
    desk.until_text(&agent, "ready>");
    assert!(desk.look(Duration::ZERO).is_some());
    // A question that stands there while the agent works takes a while.
    assert!(desk.look(Duration::from_secs(5)).is_some());
    assert_eq!(desk.look(Duration::from_secs(7)), None);
    assert_eq!(desk.look(Duration::from_secs(9)), None);
    // Output brings the next look.
    desk.live(&agent).input("x".into()).unwrap();
    desk.until_text(&agent, "ready>x");
    assert!(desk.look(Duration::ZERO).is_some());
}

#[test]
fn autonomous_mode_looks_every_second_until_it_is_switched_off() {
    let desk = Desk::new();
    let id = desk.open(Agent::Claude, ECHO, None).unwrap();
    desk.until_text(&id, "ready>");
    let live = desk.live(&id);
    live.set_plan(
        Plan {
            keep_going: true,
            repeat: None,
        },
        Some(&ana()),
    );
    let hour = Duration::from_secs(3600);
    for later in [hour, 2 * hour] {
        let next = desk.look(later).unwrap();
        let wait = next.duration_since(Instant::now() + later);
        assert!(wait <= Duration::from_secs(1), "{wait:?}");
    }
    // Without an account that may use it, nothing changes, and it goes on
    // where it was.
    let mut now = Moment::now();
    now.instant += 3 * hour;
    let before = live.view(Some(&ana()));
    desk.login.pro.store(false, Ordering::Relaxed);
    assert!(desk.terminals.look(&now).is_some());
    assert_eq!(live.view(Some(&ana())), before);
    live.set_plan(Plan::default(), Some(&ana()));
    assert_eq!(desk.look(4 * hour), None);
    assert_eq!(live.view(Some(&ana())).phase, Phase::Off);
}

#[test]
fn keys_do_not_wait_while_the_account_is_asked() {
    let desk = Desk::new();
    let id = desk.open(Agent::Claude, ECHO, None).unwrap();
    desk.until_text(&id, "ready>");
    let live = desk.live(&id);
    live.set_plan(
        Plan {
            keep_going: true,
            repeat: None,
        },
        Some(&ana()),
    );
    let typed = Arc::new(Mutex::new(None));
    let (terminal, result) = (live.clone(), typed.clone());
    desk.login.when_asked(move || {
        let (live, (done, answer)) = (terminal.clone(), std::sync::mpsc::channel());
        std::thread::spawn(move || done.send(live.input("x".into())));
        *result.lock().unwrap() = answer.recv_timeout(Duration::from_secs(5)).ok();
    });
    desk.terminals.look(&Moment::now());
    desk.login.when_asked(|| {});
    assert_eq!(*typed.lock().unwrap(), Some(Ok(())));
    desk.until_text(&id, "ready>x");
    assert_ne!(live.view(Some(&ana())).phase, Phase::Off);
}

#[test]
fn the_clock_gives_a_first_prompt_by_itself() {
    let desk = Desk::new();
    desk.terminals.watch();
    let id = desk.open(Agent::Shell, ECHO, Some("by itself")).unwrap();
    desk.until_text(&id, "by itself^M");
}

#[test]
fn a_password_prompt_is_noticed() {
    let desk = Desk::new();
    let id = desk
        .open(
            Agent::Shell,
            "echo open; read a; stty -echo; echo secret; read b; stty raw; echo raw; sleep 600",
            None,
        )
        .unwrap();
    let live = desk.live(&id);
    desk.until_text(&id, "open");
    assert!(!live.hides_input());
    live.input("\r".into()).unwrap();
    desk.until_text(&id, "secret");
    assert!(live.hides_input());
    live.input("\r".into()).unwrap();
    desk.until_text(&id, "raw");
    // A program that draws its own line does not hide it.
    assert!(!live.hides_input());
}

#[test]
fn the_program_in_front_is_the_one_the_shell_runs() {
    let desk = Desk::new();
    let id = desk
        .open(Agent::Shell, "set -m; cd /usr; echo here; sleep 600", None)
        .unwrap();
    desk.until_text(&id, "here");
    let live = desk.live(&id);
    desk.until("sleep", &id, |_| {
        live.in_front().is_some_and(|(name, _)| name == "sleep")
    });
    assert_eq!(live.in_front().unwrap().1, PathBuf::from("/usr"));
    // An agent keeps its name whatever its program file is called.
    let agent = desk.open(Agent::Claude, "echo up; read a", None).unwrap();
    desk.until_text(&agent, "up");
    assert_eq!(desk.live(&agent).in_front().unwrap().0, "claude");
}

#[test]
fn quitting_interrupts_agents_and_shells_that_run_something() {
    let desk = Desk::new();
    let at_work = |working, waiting| {
        let expected = quit::AtWork {
            working,
            waiting,
            ..quit::AtWork::default()
        };
        for _ in 0..100 {
            if desk.terminals.at_work() == expected {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(desk.terminals.at_work(), expected);
    };
    at_work(0, 0);
    let code = "set -m; echo idle; read a; sleep 600; echo again; read b";
    let shell = desk.open(Agent::Shell, code, None).unwrap();
    desk.until_text(&shell, "idle");
    at_work(0, 0);
    desk.live(&shell).input("\r".into()).unwrap();
    at_work(1, 0);
    // Ctrl+C ends the command, and the shell is idle again.
    desk.live(&shell).input("\x03".into()).unwrap();
    desk.until_text(&shell, "again");
    at_work(0, 0);
    let agent = desk.open(Agent::Claude, "read a", None).unwrap();
    at_work(1, 0);
    desk.live(&agent).input("\r".into()).unwrap();
    at_work(0, 0);
}

#[test]
fn a_program_of_another_user_still_has_a_pane() {
    let desk = Desk::new();
    // Runs as root, like `sudo`, and asks nobody for a password.
    let id = desk
        .open(Agent::Shell, "set -m; /usr/bin/top -s 60", None)
        .unwrap();
    desk.until_text(&id, "Processes");
    let front = desk.live(&id).in_front();
    assert_eq!(front.map(|(_, cwd)| cwd), Some("/somewhere".into()));
}

/// npm installs an agent as a script for `node`, which starts the real one.
/// The stand-in is built here, because macOS can kill a copy of its own tools.
#[test]
fn an_agent_behind_its_runtime_is_the_program_in_front() {
    let folder = std::env::temp_dir().join(format!("keebye-front-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&folder).unwrap();
    let source = folder.join("agent.rs");
    let waits = "fn main() { println!(\"waiting\"); std::io::stdin().read_line(&mut String::new()).unwrap(); }";
    std::fs::write(&source, waits).unwrap();
    let named = folder.join("claude");
    let built = std::process::Command::new("rustc")
        .current_dir(&folder)
        .arg(&source)
        .arg("-o")
        .arg(&named)
        .status()
        .unwrap();
    assert!(built.success());
    let desk = Desk::new();
    let code = format!(
        "set -m; sh -c \"'{}'; true\"; echo over; read a",
        named.display()
    );
    let id = desk.open(Agent::Shell, &code, None).unwrap();
    let live = desk.live(&id);
    let front = || live.in_front().map(|(name, _)| name);
    // Its own words prove that it runs, before anything is said about it.
    desk.until_text(&id, "waiting");
    desk.until("claude", &id, |_| front().as_deref() == Some("claude"));
    live.input("\r".into()).unwrap();
    desk.until_text(&id, "over");
    desk.until("shell", &id, |_| front().as_deref() != Some("claude"));
    desk.terminals.quit();
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn titles_change_only_when_they_say_something_new() {
    let desk = Desk::new();
    let id = desk
        .open(
            Agent::Claude,
            "printf '\\033]0;✳ Fix tests\\007one'; read a; printf '\\033]0;⠂ Fix tests\\007two'; read a",
            None,
        )
        .unwrap();
    desk.until_text(&id, "one");
    assert_eq!(desk.view(&id).title, "Fix tests");
    desk.live(&id).input("\r".into()).unwrap();
    desk.until_text(&id, "two");
    assert_eq!(desk.view(&id).title, "Fix tests");
}

#[test]
fn a_plan_from_the_page_is_checked() {
    let repeat = |prompt: &str, times| Plan {
        keep_going: false,
        repeat: Some(Repeat {
            prompt: prompt.into(),
            times,
        }),
    };
    assert!(checked(Agent::Shell, Plan::default()).is_ok());
    assert_eq!(
        checked(Agent::Shell, repeat("x", 1)).unwrap_err(),
        ONLY_AGENTS
    );
    let plan = checked(Agent::Claude, repeat("go\x1b[201~\x03 on\n", 900)).unwrap();
    assert_eq!(plan, repeat("go on", MAX_REPEATS));
    let plan = checked(Agent::Codex, repeat("go", 0)).unwrap();
    assert_eq!(plan, repeat("go", 1));
    assert_eq!(
        checked(Agent::Claude, repeat(" \n", 1)).unwrap_err(),
        EMPTY_PROMPT
    );
}

#[test]
fn limits_from_the_page_are_checked() {
    let folder = std::env::temp_dir();
    let check = |command: &str| Limits {
        check: Some(command.into()),
        hours: Some(500),
        ..Limits::default()
    };
    let work = within(Agent::Claude, check(" sh -c true "), &folder).unwrap();
    assert_eq!(work.limits().check.as_deref(), Some("sh -c true"));
    assert_eq!(work.limits().hours, Some(72));
    let refused = |agent, command| within(agent, check(command), &folder).err();
    assert_eq!(refused(Agent::Shell, "sh").as_deref(), Some(ONLY_AGENTS));
    assert!(refused(Agent::Codex, "sh && sh").is_some());
    assert!(refused(Agent::Codex, "./no-such-check").is_some());
}

/// The page of today leaves out what it does not know.
#[test]
fn a_request_to_open_can_name_a_member_a_plan_and_limits() {
    let read = |more: serde_json::Value| {
        let mut request = serde_json::json!({
            "agent": "claude", "project": "p", "access": "ask", "cols": 80, "rows": 24
        });
        let more = more.as_object().unwrap().clone();
        request.as_object_mut().unwrap().extend(more);
        serde_json::from_value::<OpenRequest>(request).unwrap()
    };
    let plain = read(serde_json::json!({}));
    assert!(plain.crew.is_none() && plain.plan.is_none() && plain.limits.is_none());
    let full = read(serde_json::json!({
        "crew": "reader",
        "plan": { "keepGoing": true, "repeat": null },
        "limits": { "hours": 4, "check": "npm test", "tellAgent": true }
    }));
    assert_eq!(full.crew, Some(CrewId::Reader));
    assert_eq!(full.plan, Some(keep_going()));
    let limits = full.limits.unwrap();
    assert_eq!((limits.hours, limits.rounds), (Some(4), None));
    assert!(limits.tell_agent);
}

#[test]
fn the_page_reads_the_names_of_the_contract() {
    let desk = Desk::new();
    let id = desk.open(Agent::Claude, "exit 0", None).unwrap();
    desk.until_ended(&id);
    let shown = serde_json::to_value(desk.view(&id)).unwrap();
    let mut names: Vec<&str> = shown
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    names.sort_unstable();
    let mut expected = [
        "id",
        "agent",
        "crew",
        "name",
        "title",
        "project",
        "projectName",
        "access",
        "running",
        "exitCode",
        "plan",
        "phase",
        "repeats",
        "limits",
        "rounds",
        "endsAt",
        "result",
        "checking",
        "problem",
        "prompt",
        "draft",
        "log",
    ];
    expected.sort_unstable();
    assert_eq!(names, expected);
    assert_eq!(shown["agent"], "claude");
    assert_eq!(shown["exitCode"], 0);
    assert_eq!(shown["phase"], serde_json::json!({ "state": "off" }));
    let entry = LogEntry {
        at: 1,
        what: Event::NeedsYou,
        until: None,
    };
    assert_eq!(
        serde_json::to_value(entry).unwrap(),
        serde_json::json!({ "at": 1, "what": "needsYou", "until": null })
    );
}

/// Midnight in UTC, 21 December 2026.
const MIDNIGHT: i64 = 1_797_811_200;
const HOUR: i64 = 3600;

/// Acts out an agent: takes a line, works, and then does `next`.
fn agent(next: &str) -> String {
    format!(
        "prompt() {{ printf '\\r\\n❯ '; read line; printf 'took:%s.\\r\\n' \"$line\"; \
         printf '✻ Working… (esc to interrupt)\\r\\n'; sleep 0.2; printf '\\033[2J\\033[H'; }}\n{next}"
    )
}

impl Desk {
    /// One look at a chosen time, after the program was quiet for `quiet`
    /// seconds.
    fn look_at(&self, unix: i64, quiet: u64) {
        for live in self.terminals.all() {
            live.look_next();
        }
        let now = Moment {
            instant: Instant::now() + Duration::from_secs(quiet),
            unix,
            utc_offset: 0,
        };
        self.terminals.look(&now);
        self.settle();
    }

    /// Lets the writer say what became of the last act. The looks of a test
    /// are hours apart and follow each other at once.
    fn settle(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let idle = |live: &Arc<Live>| live.is_idle();
        while !self.terminals.all().iter().all(idle) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Looks as the clock would, while the agent works and then rests.
    fn until_seen(&self, id: &str, unix: i64, needle: &str) {
        self.until(needle, id, |desk| {
            desk.look_at(unix, 0);
            desk.text(id).contains(needle)
        });
    }

    /// Looks every 20 seconds from `unix` on, while the program stays quiet.
    /// Returns when the text appeared.
    fn wait_for(&self, id: &str, unix: i64, needle: &str) -> i64 {
        for later in (0..=600).step_by(20) {
            self.look_at(unix + later, 600);
            for _ in 0..5 {
                std::thread::sleep(Duration::from_millis(30));
                if self.text(id).contains(needle) {
                    return unix + later;
                }
            }
        }
        panic!("no {needle}: {:?}", self.text(id));
    }

    fn log(&self, id: &str) -> Vec<Event> {
        self.view(id).log.iter().map(|entry| entry.what).collect()
    }
}

#[test]
fn autonomous_mode_waits_for_the_limit_and_goes_on() {
    let desk = Desk::new();
    let code = agent(
        "prompt; printf \"● You've hit your limit · resets 3pm\\r\\nlimit shown\"; prompt; echo all done; prompt",
    );
    let id = desk.open(Agent::Claude, &code, None).unwrap();
    desk.live(&id).set_plan(
        Plan {
            keep_going: true,
            repeat: None,
        },
        Some(&ana()),
    );
    desk.until_text(&id, "❯");
    let morning = MIDNIGHT + 9 * HOUR;
    desk.look_at(morning, 2);
    desk.live(&id).input("start\r".into()).unwrap();
    desk.until_seen(&id, morning, "limit shown");
    desk.look_at(morning, 8);
    let afternoon = MIDNIGHT + 15 * HOUR;
    let until = Some(afternoon);
    assert_eq!(desk.view(&id).phase, Phase::Waiting { until });
    assert_eq!(desk.view(&id).log[0].until, until);
    let awake = |hours_before: i64, seconds: i64| {
        desk.terminals.need_computer(&Moment {
            unix: afternoon - hours_before * HOUR - seconds,
            ..Moment::now()
        })
    };
    let at_work = quit::AtWork {
        waiting: 1,
        ..quit::AtWork::default()
    };
    assert_eq!(desk.terminals.at_work(), at_work);
    // As for a task: not through the rest of a week.
    assert!(awake(6, 0) && awake(12, 0));
    assert!(!awake(12, 1) && !awake(5 * 24, 0));

    // Not while the person types.
    desk.look_at(afternoon - 60, 600);
    desk.live(&id).input("wait".into()).unwrap();
    for later in (0..600).step_by(20) {
        desk.look_at(afternoon + later, 600);
    }
    assert_eq!(desk.text(&id).matches("took:").count(), 1);
    assert_eq!(desk.view(&id).phase, Phase::NeedsYou);
    desk.live(&id).input("\x15".into()).unwrap();
    desk.until("empty line", &id, |desk| {
        desk.text(&id).ends_with("\x08 \x08")
    });
    let sent = desk.wait_for(&id, afternoon + 600, "took:Continue");
    // It must not fall asleep before the agent answers.
    let just_sent = Moment {
        instant: Instant::now() + Duration::from_secs(600),
        ..Moment::now()
    };
    assert!(desk.terminals.need_computer(&just_sent));
    desk.until_seen(&id, sent, "all done");
    let view = desk.view(&id);
    assert_eq!(view.repeats, 0);
    // Keebye's own words are nothing to go on with in another agent.
    assert_eq!(view.prompt, None);
    let log = [Event::Limit, Event::NeedsYou, Event::Continued];
    assert_eq!(desk.log(&id), log);
}

#[test]
fn a_failed_look_does_not_end_the_clock() {
    let desk = Desk::new();
    let code = agent("prompt; prompt");
    let id = desk.open(Agent::Claude, &code, None).unwrap();
    desk.live(&id).set_plan(keep_going(), Some(&ana()));
    desk.until_text(&id, "❯");
    let now = Moment::now();
    // Stands in for a mistake in reading the screen.
    desk.login.when_asked(|| panic!("a test"));
    let next = desk.terminals.look(&now);
    assert!(next.is_some_and(|next| next > now.instant));
    // Another terminal that wakes the clock does not bring it back at once.
    let looks = Arc::new(Mutex::new(0));
    let count = looks.clone();
    desk.login.when_asked(move || *count.lock().unwrap() += 1);
    assert_eq!(desk.terminals.look(&Moment::now()), next);
    assert_eq!(*looks.lock().unwrap(), 0);
    let later = Moment {
        instant: next.unwrap(),
        ..Moment::now()
    };
    assert!(desk.terminals.look(&later).is_some());
    assert_eq!(*looks.lock().unwrap(), 1);
}

#[test]
fn autonomous_mode_goes_on_a_minute_after_the_reset() {
    let desk = Desk::new();
    let code =
        agent("prompt; printf \"● You've hit your limit · resets 3pm\\r\\n\"; prompt; prompt");
    let id = desk.open(Agent::Claude, &code, None).unwrap();
    desk.live(&id).set_plan(
        Plan {
            keep_going: true,
            repeat: None,
        },
        Some(&ana()),
    );
    desk.until_text(&id, "❯");
    let reset = MIDNIGHT + 15 * HOUR;
    desk.look_at(reset - 40, 2);
    desk.live(&id).input("start\r".into()).unwrap();
    desk.until_seen(&id, reset - 40, "resets 3pm");
    let sent = desk.wait_for(&id, reset - 20, "took:Continue");
    assert!(
        (reset + 60..reset + 120).contains(&sent),
        "{}",
        sent - reset
    );
}

#[test]
fn autonomous_mode_sends_the_prompt_as_often_as_asked() {
    let desk = Desk::new();
    let code = agent("n=0; while :; do prompt; n=$((n+1)); echo \"finished:$n.\"; done");
    let id = desk.open(Agent::Codex, &code, None).unwrap();
    desk.until_text(&id, "❯");
    desk.live(&id).set_plan(
        Plan {
            keep_going: false,
            repeat: Some(Repeat {
                prompt: "one more".into(),
                times: 2,
            }),
        },
        Some(&ana()),
    );
    desk.look_at(MIDNIGHT, 2);
    desk.live(&id).input("first\r".into()).unwrap();
    for n in 1..=3 {
        let now = MIDNIGHT + 60 * n;
        desk.until_seen(&id, now, &format!("finished:{n}."));
        for later in [12, 14, 30] {
            desk.look_at(now + later, 12);
        }
    }
    let view = desk.view(&id);
    assert_eq!(desk.text(&id).matches("took:one more.").count(), 2);
    assert_eq!(view.repeats, 2);
    assert_eq!(view.plan.repeat, None);
    assert_eq!(view.prompt.as_deref(), Some("one more"));
    assert_eq!(
        desk.log(&id),
        [Event::Repeated, Event::Repeated, Event::Finished]
    );
    assert!(!desk.terminals.need_computer(&Moment::now()));
}

#[test]
fn continue_now_gets_past_the_menu_at_the_limit() {
    let desk = Desk::new();
    let menu = "printf \"● You've hit your limit · resets 3pm\\r\\n\\r\\nWhat do you want to do?\\r\\n❯ 1. Stop and wait for limit to reset\\r\\n  2. Upgrade your plan\\r\\nEnter to confirm · Esc to cancel\"";
    let code = agent(&format!(
        "prompt; {menu}; (stty raw -echo; dd bs=1 count=1 2>/dev/null | od -An -c); stty sane; sleep 0.3; printf '\\033[2J\\033[H'; prompt"
    ));
    let id = desk.open(Agent::Claude, &code, None).unwrap();
    desk.live(&id).set_plan(
        Plan {
            keep_going: true,
            repeat: None,
        },
        Some(&ana()),
    );
    desk.until_text(&id, "❯");
    let morning = MIDNIGHT + 9 * HOUR;
    desk.look_at(morning, 2);
    desk.live(&id).input("start\r".into()).unwrap();
    desk.until_seen(&id, morning, "Esc to cancel");
    desk.look_at(morning, 8);
    assert!(matches!(desk.view(&id).phase, Phase::Waiting { .. }));
    // Any other prompt would answer the menu.
    assert!(!desk.live(&id).say("something else", Some(&ana())));
    assert!(desk.live(&id).say(CONTINUE, Some(&ana())));
    // Presses Escape, which the agent shows. It takes a moment to close its menu.
    desk.look_at(morning + 20, 600);
    desk.until("closed menu", &id, |desk| {
        let text = desk.text(&id);
        text.split_once("033")
            .is_some_and(|(_, rest)| rest.contains('❯'))
    });
    let sent = desk.wait_for(&id, morning + 40, "took:Continue");
    assert!(sent < morning + 5 * 60, "{}", sent - morning);
    assert_eq!(desk.log(&id), [Event::Limit, Event::Continued]);
}

const ALLOW: &str =
    "printf 'Do you want to proceed?\\r\\n❯ 1. Yes\\r\\n  2. No\\r\\n\\r\\nEsc to cancel'";
/// Waits for one key.
const KEY: &str = "stty raw -echo; dd bs=1 count=1 2>/dev/null";
/// The end of what [`INPUT_LINE`] draws.
const LINE_READY: &str = "────\x1b[2;3H";

#[test]
fn an_answer_is_no_draft_even_before_the_question_was_noticed() {
    let desk = Desk::new();
    let code = format!("{ALLOW}; {KEY}; {INPUT_LINE}");
    let id = desk.open(Agent::Claude, &code, None).unwrap();
    desk.until_text(&id, "Esc to cancel");
    // Nobody has looked yet.
    assert_eq!(desk.view(&id).phase, Phase::Off);
    assert!(!desk.live(&id).say("no answer", Some(&ana())));
    desk.live(&id).input("y".into()).unwrap();
    desk.until_text(&id, LINE_READY);
    assert!(desk.live(&id).say("next", Some(&ana())));
    desk.until_text(&id, "sent:next.");
    desk.live(&id).input("half".into()).unwrap();
    assert!(!desk.live(&id).say("on top", Some(&ana())));
}

#[test]
fn a_question_is_the_persons_to_answer() {
    let desk = Desk::new();
    let code = format!("{ALLOW}; {KEY}; {INPUT_LINE}");
    let id = desk.open(Agent::Claude, &code, None).unwrap();
    desk.until_text(&id, "Esc to cancel");
    desk.look(Duration::from_secs(8));
    assert_eq!(desk.view(&id).phase, Phase::NeedsYou);
    let overview = Overview {
        open: 1,
        waiting: 0,
    };
    assert_eq!(desk.terminals.overview(), overview);
    assert!(desk.needs_person(&id));
    let delivery = desk.terminals.send(std::slice::from_ref(&id), "Other");
    assert_eq!(delivery.skipped, std::slice::from_ref(&id));
    std::thread::sleep(Duration::from_millis(100));
    assert!(!desk.text(&id).contains(LINE_READY));
    desk.live(&id).input("y".into()).unwrap();
    desk.until_text(&id, LINE_READY);
    desk.look(Duration::from_secs(16));
    assert_eq!(desk.view(&id).phase, Phase::Off);
}

/// Codex's own menu at its start, and the one of Claude Code. The input line is
/// there first, and a Return in either menu would do harm.
#[test]
fn a_first_prompt_waits_behind_a_menu_that_opens_late() {
    let codex = (
        Agent::Codex,
        "› Ask Codex to do anything\\r\\n\\r\\n  ? for shortcuts",
        "  Update available · 0.159.3 → 0.172.0\\r\\n\\r\\n› 1. Update now (runs `npm install -g @openai/codex`)\\r\\n  2. Skip\\r\\n  3. Skip until next version\\r\\n\\r\\n  enter continue · esc skip",
    );
    let claude = (
        Agent::Claude,
        "────\\r\\n❯ \\r\\n────",
        "Trust this folder?\\r\\n\\r\\n❯ No, exit\\r\\n  Yes, I trust this folder\\r\\n\\r\\nenter to confirm · esc to cancel",
    );
    for (agent, line, menu) in [codex, claude] {
        let desk = Desk::new();
        let draw = |what: &str| format!("printf '\\033[?2004h\\033[2J\\033[H{what}\\033[0m'");
        let code = format!(
            "stty raw -echo; {}; sleep 0.5; {}; {KEY}; {INPUT_LINE}",
            draw(line),
            draw(menu)
        );
        let id = desk.open(agent, &code, Some("update")).unwrap();
        let drawn = |times| {
            desk.until("picture", &id, |desk| {
                desk.text(&id).matches("\x1b[0m").count() == times
            })
        };
        drawn(1);
        for later in 1..=3 {
            desk.look(Duration::from_secs(later));
        }
        drawn(2);
        for later in 4..30 {
            desk.look(Duration::from_secs(later));
        }
        assert_eq!(desk.view(&id).phase, Phase::NeedsYou);
        assert!(!desk.live(&id).say("other", Some(&ana())));
        assert_eq!(desk.look(Duration::from_secs(31)), None);
        // The stand-in goes on at the first byte it gets.
        std::thread::sleep(Duration::from_millis(100));
        assert!(!desk.text(&id).contains(LINE_READY));

        desk.live(&id).input("2".into()).unwrap();
        desk.until_text(&id, LINE_READY);
        let mut later = 32;
        while !desk.text(&id).contains("sent:update.") {
            desk.look(Duration::from_secs(later));
            std::thread::sleep(Duration::from_millis(50));
            later += 1;
            assert!(later < 90, "{:?}", desk.text(&id));
        }
        assert!(later > 36, "after {} looks", later - 32);
        assert_eq!(desk.text(&id).matches("sent:").count(), 1);
        assert_eq!(desk.view(&id).phase, Phase::Off);
    }
}

/// An agent that works for a moment on every prompt. The first Escape keeps
/// what is in the line or, with RESTORES, puts the last prompt back. The next
/// one empties it.
const ESCAPES: &str = r#"stty raw -echo; exec perl -e '$|=1; $text = "";
sub line { print "\e[?2004h\e[2J\e[H$ENV{SAYS}\r\n\r\n────\r\n❯ $text\r\n────\r\ndrawn", $drawn++, "." }
line();
while (sysread(STDIN, $key, 4096)) {
    $key =~ s/\e\[20[01]~//g;
    if ($key eq "\e") {
        $text = $escapes++ ? "" : $text eq "" && $ENV{RESTORES} ? "fix it" : $text;
        line();
        next;
    }
    $sent = $key =~ s/\r$//;
    $text .= $key;
    if ($sent) {
        print "\e[2J\e[Hsent:$text.\r\n✻ Working (esc to interrupt)";
        select(undef, undef, undef, 0.3);
        $text = "";
    }
    line();
}'"#;

#[test]
fn nothing_is_added_to_what_escape_left_in_the_line() {
    for (typed, left) in [("half", "half"), ("", "fix it")] {
        let desk = Desk::new();
        let says = "● You\\047ve hit your limit · resets 3pm";
        let code = format!("export RESTORES=1 SAYS=\"$(printf '{says}')\"; {ESCAPES}");
        let id = desk.open(Agent::Claude, &code, None).unwrap();
        desk.live(&id).set_plan(
            Plan {
                keep_going: true,
                repeat: None,
            },
            Some(&ana()),
        );
        desk.until_text(&id, "drawn0.");
        desk.look_at(MIDNIGHT + 9 * HOUR, 8);
        let afternoon = MIDNIGHT + 15 * HOUR;
        let until = Some(afternoon);
        assert_eq!(desk.view(&id).phase, Phase::Waiting { until });

        // One key after the other, or the stand-in reads them as one.
        if !typed.is_empty() {
            desk.live(&id).input(typed.into()).unwrap();
            desk.until_text(&id, "drawn1.");
        }
        let drawn = desk.text(&id).matches("drawn").count();
        desk.live(&id).input("\x1b".into()).unwrap();
        desk.until_text(&id, &format!("❯ {left}\r\n────\r\ndrawn{drawn}."));
        for later in (0..600).step_by(20) {
            desk.look_at(afternoon + later, 600);
        }
        std::thread::sleep(Duration::from_millis(100));
        assert!(!desk.text(&id).contains("sent:"), "{:?}", desk.text(&id));
        assert!(!desk.live(&id).say("other", Some(&ana())));

        // The second Escape empties the line, and the screen shows it.
        desk.live(&id).input("\x1b".into()).unwrap();
        desk.until("empty line", &id, |desk| {
            desk.text(&id)
                .rsplit("❯ ")
                .next()
                .unwrap()
                .starts_with("\r\n")
        });
        desk.wait_for(&id, afternoon + 600, "sent:Continue");
    }
}

#[test]
fn escape_in_an_empty_line_does_not_end_the_repeat() {
    let desk = Desk::new();
    let code = format!("export SAYS='● Done.'; {ESCAPES}");
    let id = desk.open(Agent::Claude, &code, None).unwrap();
    desk.live(&id).set_plan(
        Plan {
            keep_going: false,
            repeat: Some(Repeat {
                prompt: "again".into(),
                times: 1,
            }),
        },
        Some(&ana()),
    );
    desk.until_text(&id, "drawn0.");
    desk.live(&id).input("start\r".into()).unwrap();
    desk.until_seen(&id, MIDNIGHT, "drawn1.");
    desk.live(&id).input("\x1b".into()).unwrap();
    desk.until_text(&id, "drawn2.");
    // At first nobody knows what it did.
    desk.look_at(MIDNIGHT + 1, 1);
    desk.wait_for(&id, MIDNIGHT + 20, "sent:again.");
}

/// An agent that asks `$SAYS` in plain words, or says it, above its input line.
/// To its second prompt and every later one it answers `$NEXT`. A long line wraps and pushes the rest up, as in a small pane. It knows the
/// keys that delete a word, bring back the last prompt or start a new line.
const PANE: &str = r#"stty raw -echo; exec perl -e '$|=1; $n = 0;
sub draw {
    @rows = ("❯ start", split(/\|/, $sends > 1 ? $ENV{NEXT} : $ENV{SAYS}), "────────");
    $left = $text; @in = ();
    while (length($left) > 44) { push @in, substr($left, 0, 44, ""); }
    push @in, $left;
    push @rows, "❯ " . shift(@in); push @rows, "  $_" for @in;
    push @rows, "────────", "  ? for shortcuts";
    splice(@rows, 0, @rows - 14) if @rows > 14;
    print "\e[?2004h\e[2J\e[H" . join("\r\n", @rows) . "\r\ndrawn$n."; $n++;
}
draw();
while (sysread(STDIN, $key, 4096)) {
    $key =~ s/\e\[20[01]~//g;
    if ($key eq "\e\x7f" || $key eq "\x17") { $text =~ s/\s*\S+\s*$//; draw(); next; }
    if ($key eq "\e[A") { $text = "fix the login"; draw(); next; }
    if ($key =~ /^\e/) { draw(); next; }
    if ($key =~ /^\x7f+$/) { substr($text, -length($key)) = ""; draw(); next; }
    if ($key eq "\n" || $key eq "\r" && $text =~ s/\\$//) { $text .= " / "; draw(); next; }
    $sent = $key =~ s/\r$//;
    $text .= $key;
    if ($sent) {
        $sends++;
        print "\e[2J\e[HSENT[$text]\r\n✻ Working (esc to interrupt)";
        select(undef, undef, undef, 0.3); $text = "";
    }
    draw();
}'"#;

const WHICH_ONE: &str = "● Both ways work. Which database should I use?|  - Postgres needs a server.|  - SQLite is one file.|  The rest stays as it is.";
const AT_LIMIT: &str = "● You've hit your limit · resets 3pm";

impl Desk {
    /// The agent got a prompt, worked on it and says `says` now.
    fn after_work(&self, says: &str, plan: Plan) -> String {
        self.after_work_then(says, says, plan)
    }

    /// The same, and it will answer `next` from then on.
    fn after_work_then(&self, says: &str, next: &str, plan: Plan) -> String {
        let code = format!("export SAYS=\"{says}\" NEXT=\"{next}\"; {PANE}");
        self.open_at_work(&code, plan)
    }

    /// The agent has finished, and the next look sends "again" for Ana.
    fn about_to_repeat(&self) -> String {
        let id = self.after_work("● Done.", Plan::default());
        self.live(&id).set_plan(repeating("again"), Some(&ana()));
        assert_eq!(self.sent(&id), Vec::<String>::new());
        id
    }

    fn open_at_work(&self, code: &str, plan: Plan) -> String {
        let id = self.open(Agent::Claude, code, None).unwrap();
        self.live(&id).want_size(pty::size(48, 15));
        self.live(&id).set_plan(plan, Some(&ana()));
        self.until_text(&id, "drawn0.");
        self.look_at(MIDNIGHT, 1);
        self.live(&id).input("start\r".into()).unwrap();
        self.until_seen(&id, MIDNIGHT, "drawn1.");
        self.look_at(MIDNIGHT + 20, 20);
        id
    }

    /// One key or text, and what the agent makes of it.
    fn key(&self, id: &str, keys: &str) {
        let drawn = self.text(id).matches("drawn").count();
        self.live(id).input(keys.into()).unwrap();
        self.until("drawing", id, |desk| {
            desk.text(id).matches("drawn").count() > drawn
        });
    }

    /// Words that Keebye puts in for the person.
    fn dictate(&self, id: &str, words: &str) {
        let drawn = self.text(id).matches("drawn").count();
        self.live(id).insert(words).unwrap();
        self.until("words", id, |desk| {
            desk.text(id).matches("drawn").count() > drawn
        });
    }

    /// Five hours of looks from the reset on.
    fn pass_the_reset(&self) {
        self.pass_hours(MIDNIGHT + 15 * HOUR);
    }

    fn pass_hours(&self, from: i64) {
        for later in (0..5 * HOUR).step_by(20) {
            self.look_at(from + later, 600);
        }
        std::thread::sleep(Duration::from_millis(300));
    }

    /// The same, and what was sent until then.
    fn night(&self, id: &str, from: i64) -> Vec<String> {
        self.pass_hours(from);
        self.sent(id)
    }

    /// What was sent after the first prompt.
    fn sent(&self, id: &str) -> Vec<String> {
        let text = self.text(id);
        let sent = text.split("SENT[").skip(2);
        sent.filter_map(|after| Some(after.split(']').next()?.to_owned()))
            .collect()
    }
}

fn repeating(prompt: &str) -> Plan {
    Plan {
        keep_going: false,
        repeat: Some(Repeat {
            prompt: prompt.into(),
            times: 5,
        }),
    }
}

fn keep_going() -> Plan {
    Plan {
        keep_going: true,
        repeat: None,
    }
}

#[test]
fn what_autonomous_mode_could_not_send_is_no_success_in_the_journal() {
    let refused = |text: &str| text.contains("Continue") || text.contains("again");
    for (refuses, what) in [
        (refused as fn(&str) -> bool, Event::NotSent),
        // The text goes in, and its Return does not.
        (|text| text == "\r", Event::Uncertain),
    ] {
        for (says, plan, words) in [
            (AT_LIMIT, keep_going(), "Continue"),
            ("● Done.", repeating("again"), "again"),
        ] {
            let desk = Desk::new();
            let tried = spoil(refuses);
            let id = desk.after_work(says, plan);
            desk.pass_the_reset();
            let log = desk.log(&id);
            let limit = (says == AT_LIMIT).then_some(Event::Limit);
            let expected: Vec<Event> = limit.into_iter().chain([what, Event::Stopped]).collect();
            assert_eq!(log, expected, "{words}");
            let view = desk.view(&id);
            let reason = Stop::NotSent;
            assert_eq!(view.phase, Phase::Stopped { reason });
            assert_eq!(view.repeats, 0);
            assert_eq!(view.prompt, None);
            assert_eq!(desk.sent(&id), Vec::<String>::new());
            let tried = tried.lock().unwrap();
            let count = tried.iter().filter(|text| text.contains(words)).count();
            assert_eq!(count, 1, "{tried:?}");
            assert!(!desk.terminals.need_computer(&Moment::now()));
        }
    }
}

#[test]
fn a_half_written_answer_is_never_sent_with_a_prompt() {
    let desk = Desk::new();
    let id = desk.after_work(WHICH_ONE, repeating("again"));
    assert_eq!(desk.view(&id).phase, Phase::NeedsYou);
    // Long enough to push the question off the screen.
    let answer = "Use Postgres because we already run one for the other service, ".repeat(6);
    desk.dictate(&id, &answer);
    for later in (40..300).step_by(20) {
        desk.look_at(MIDNIGHT + later, 600);
    }
    let delivery = desk.terminals.send(std::slice::from_ref(&id), "common");
    assert_eq!(delivery.skipped, std::slice::from_ref(&id));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(desk.sent(&id), Vec::<String>::new());
    // The person sends it, and the repeat goes on.
    desk.live(&id).input("\r".into()).unwrap();
    desk.until("the answer to be sent", &id, |desk| {
        desk.sent(&id).len() == 1
    });
}

#[test]
fn nothing_is_added_to_a_new_line_or_an_earlier_prompt() {
    for keys in [
        &["\x1b[A"][..],
        &["first line", "\n"],
        &["first line", "\\", "\r"],
    ] {
        let desk = Desk::new();
        let id = desk.after_work(AT_LIMIT, keep_going());
        for key in keys {
            desk.key(&id, key);
        }
        desk.pass_the_reset();
        assert_eq!(desk.sent(&id), Vec::<String>::new(), "{keys:?}");
        // The page says why it did not go on.
        assert_eq!(desk.view(&id).phase, Phase::NeedsYou, "{keys:?}");
    }
}

#[test]
fn an_answer_taken_back_after_the_work_lets_the_repeat_go_on() {
    let desk = Desk::new();
    let id = desk.after_work_then(WHICH_ONE, "● Done.", repeating("again"));
    desk.key(&id, "Postgres");
    desk.live(&id).input("\r".into()).unwrap();
    desk.until_seen(&id, MIDNIGHT + 40, "● Done.");
    desk.key(&id, "hm");
    desk.look_at(MIDNIGHT + 45, 4);
    desk.key(&id, "\x17");
    assert_eq!(desk.night(&id, MIDNIGHT + 50)[..2], ["Postgres", "again"]);
}

/// Longer than one row of the imitated agent.
const LONG_ANSWER: [&str; 4] = [
    "Use Postgres because we ",
    "already run one for ",
    "the other service ",
    "please",
];

#[test]
fn a_long_text_that_was_sent_is_no_draft() {
    let stopped = "  ⎿  Interrupted · What should Claude do instead?";
    for (says, next, plan, from) in [
        (WHICH_ONE, "● Done.", repeating("again"), 60),
        (stopped, "● Done.", repeating("again"), 60),
        (stopped, AT_LIMIT, keep_going(), 15 * HOUR),
    ] {
        for at_once in [true, false] {
            let desk = Desk::new();
            let id = desk.after_work_then(says, next, plan.clone());
            assert_eq!(desk.view(&id).phase, Phase::NeedsYou);
            if at_once {
                desk.dictate(&id, &LONG_ANSWER.concat());
            } else {
                for part in LONG_ANSWER {
                    desk.key(&id, part);
                    desk.look_at(MIDNIGHT + 30, 1);
                }
            }
            desk.live(&id).input("\r".into()).unwrap();
            desk.until_seen(&id, MIDNIGHT + 40, next);
            desk.look_at(MIDNIGHT + 60, 20);
            let sent = desk.night(&id, MIDNIGHT + from);
            assert!(sent.len() > 1, "{says} {next} {at_once}: {sent:?}");
        }
    }
}

#[test]
fn a_long_draft_sent_after_the_reset_ends_the_wait() {
    let desk = Desk::new();
    let plan = Plan {
        keep_going: true,
        ..repeating("again")
    };
    let id = desk.after_work_then(AT_LIMIT, "● Done.", plan);
    for part in LONG_ANSWER {
        desk.key(&id, part);
    }
    assert_eq!(desk.night(&id, MIDNIGHT + 15 * HOUR), Vec::<String>::new());
    assert_eq!(desk.view(&id).phase, Phase::NeedsYou);
    desk.live(&id).input("\r".into()).unwrap();
    let evening = MIDNIGHT + 21 * HOUR;
    desk.until_seen(&id, evening, "● Done.");
    let sent = desk.night(&id, evening + 60);
    assert_eq!(sent[..2], [LONG_ANSWER.concat().as_str(), "again"]);
}

#[test]
fn nothing_is_added_when_the_start_of_a_long_draft_is_deleted() {
    for typed in [
        "fix the login",
        "fix the login on the settings page and then the logout there",
    ] {
        let desk = Desk::new();
        let id = desk.after_work(AT_LIMIT, keep_going());
        desk.key(&id, typed);
        desk.pass_the_reset();
        assert_eq!(desk.view(&id).phase, Phase::NeedsYou);
        // The keys alone would say that the line is empty after that.
        desk.dictate(
            &id,
            "and please leave the old table alone until I have looked at it myself",
        );
        desk.look_at(MIDNIGHT + 21 * HOUR, 1);
        desk.key(&id, &"\x7f".repeat(typed.len()));
        assert_eq!(desk.night(&id, MIDNIGHT + 22 * HOUR), Vec::<String>::new());
    }
}

#[test]
fn a_number_left_in_the_line_is_a_draft() {
    let desk = Desk::new();
    let id = desk.after_work(AT_LIMIT, keep_going());
    desk.key(&id, "3");
    desk.pass_the_reset();
    assert_eq!(desk.sent(&id), Vec::<String>::new());
    assert_eq!(desk.view(&id).phase, Phase::NeedsYou);
}

#[test]
fn a_suggestion_is_no_draft() {
    let pane = PANE
        .replace(
            "push @rows, \"❯ \" . shift(@in);",
            "$first = shift(@in); push @rows, \"❯ \" . ($first eq \"\" && $sends > 1 ? $ENV{SUGGESTS} : $first);",
        )
        .replace(
            "(esc to interrupt)\";\n        select(undef, undef, undef, 0.3);",
            "(esc to interrupt)\\r\\n────────\\r\\n❯ \\r\\n────────\";\n        select(undef, undef, undef, 1);",
        );
    assert!(pane.contains("SUGGESTS") && pane.contains("undef, 1)"));
    let faint = "\x1b[2mrun the tests\x1b[22m";
    // An arrow beside a suggestion changes nothing. Where no text is faint, only
    // a line that was free for a while tells whose text it is.
    for (suggests, key) in [
        (faint, ""),
        (faint, "\x1b[C"),
        (faint, "\x1b[B"),
        ("run the tests", ""),
    ] {
        let desk = Desk::new();
        let code =
            format!("export SUGGESTS=\"{suggests}\" SAYS=\"{WHICH_ONE}\" NEXT=\"● Done.\"; {pane}");
        let id = desk.open_at_work(&code, repeating("again"));
        desk.key(&id, "Postgres");
        desk.look_at(MIDNIGHT + 30, 1);
        desk.live(&id).input("\r".into()).unwrap();
        desk.until_text(&id, "SENT[Postgres]");
        desk.look_at(MIDNIGHT + 31, 12);
        desk.until_seen(&id, MIDNIGHT + 60, "● Done.");
        if !key.is_empty() {
            desk.live(&id).input(key.into()).unwrap();
        }
        let sent = desk.night(&id, MIDNIGHT + 60);
        assert!(sent.len() > 1, "{suggests:?} {key:?}: {sent:?}");
    }
}

/// An agent that opens a menu over a text that is being written, and shows the
/// text again when the menu is answered.
const MENU_OVER_DRAFT: &str = r#"stty raw -echo; exec perl -e '$|=1; $n=0;
sub line { print "\e[?2004h\e[2J\e[H────\r\n❯ $text\r\n────\r\ndrawn$n."; $n++ }
line(); sysread(STDIN, $key, 4096); $text = $key; line();
select(undef, undef, undef, 0.3);
print "\e[2J\e[HDo you want to proceed?\r\n❯ 1. Yes\r\n  2. No\r\n\r\nEsc to cancel";
sysread(STDIN, $key, 4096);
print "\e[2J\e[H✻ Working (esc to interrupt)"; select(undef, undef, undef, 0.3); line();
while (sysread(STDIN, $key, 4096)) {
    $key =~ s/\e\[20[01]~//g; $sent = $key =~ s/\r$//; $text .= $key;
    if ($sent) { print "SENT[$text]"; $text = ""; }
    line();
}'"#;

#[test]
fn a_menu_answered_before_keebye_saw_it_does_not_hide_the_draft() {
    for looked in [false, true] {
        let desk = Desk::new();
        let id = desk.open(Agent::Claude, MENU_OVER_DRAFT, None).unwrap();
        desk.live(&id).set_plan(repeating("again"), Some(&ana()));
        desk.until_text(&id, "drawn0.");
        desk.look_at(MIDNIGHT, 1);
        desk.live(&id).input("fix the b".into()).unwrap();
        desk.until_text(&id, "Esc to cancel");
        if looked {
            desk.look_at(MIDNIGHT, 8);
            assert_eq!(desk.view(&id).phase, Phase::NeedsYou);
        }
        desk.live(&id).input("\r".into()).unwrap();
        desk.until_seen(&id, MIDNIGHT + 1, "drawn2.");
        assert!(!desk.live(&id).say("common", Some(&ana())), "{looked}");
        desk.pass_hours(MIDNIGHT + 20);
        assert!(!desk.live(&id).say("common", Some(&ana())), "{looked}");
        std::thread::sleep(Duration::from_millis(300));
        assert!(!desk.text(&id).contains("SENT["), "{:?}", desk.text(&id));
    }
}

#[test]
fn a_line_emptied_by_words_does_not_hold_keebye_back() {
    for delete in ["\x1b\x7f", "\x17"] {
        let desk = Desk::new();
        let id = desk.after_work(AT_LIMIT, keep_going());
        assert!(matches!(desk.view(&id).phase, Phase::Waiting { .. }));
        desk.key(&id, "hello");
        desk.key(&id, delete);
        desk.pass_the_reset();
        let sent = desk.sent(&id);
        assert!(sent[0].starts_with("Continue"), "{delete:?}: {sent:?}");
    }
}

/// [`PANE`] as both real agents are: a faint suggestion stands in the empty
/// line. `keys` is what else it does with a key.
fn suggesting(keys: &str) -> String {
    let pane = PANE
        .replace(
            "push @rows, \"❯ \" . shift(@in);",
            "$first = shift(@in); push @rows, \"❯ \" . ($first eq \"\" ? \"\\e[2mTry \\x22fix it\\x22\\e[22m\" : $first);",
        )
        .replace("    $sent = $key", &format!("    {keys}\n    $sent = $key"));
    assert!(pane.contains("\\e[2mTry") && pane.contains(keys));
    format!("export SAYS=\"● Done.\" NEXT=\"● Done.\"; {pane}")
}

#[test]
fn a_text_that_reads_like_a_suggestion_is_a_draft() {
    let takes_over = r#"if ($key eq "\t") { $text = "Try \x22fix it\x22"; draw(); next; }"#;
    for keys in ["\t", "Try \"npm run build\""] {
        let desk = Desk::new();
        let id = desk.open_at_work(&suggesting(takes_over), Plan::default());
        desk.key(&id, keys);
        desk.look_at(MIDNIGHT + 30, 3);
        assert!(!desk.live(&id).say("common", Some(&ana())), "{keys:?}");
        desk.live(&id).set_plan(repeating("again"), Some(&ana()));
        let sent = desk.night(&id, MIDNIGHT + 60);
        assert_eq!(sent, Vec::<String>::new(), "{keys:?}");
        assert_eq!(desk.view(&id).phase, Phase::NeedsYou, "{keys:?}");
    }
}

#[test]
fn a_text_put_aside_that_comes_back_is_a_draft() {
    // It returns by itself after the next prompt.
    let puts_aside = r#"if ($key eq "\x13") { $aside = $text; $text = ""; draw(); next; }"#;
    let pane = suggesting(puts_aside).replace("0.3); $text = \"\";", "0.3); $text = $aside;");
    assert!(pane.contains("$text = $aside"));
    let desk = Desk::new();
    let id = desk.open_at_work(&pane, Plan::default());
    desk.key(&id, "fix the login");
    desk.key(&id, "\x13");
    desk.look_at(MIDNIGHT + 30, 3);
    desk.live(&id).set_plan(repeating("again"), Some(&ana()));
    for minute in 1..4 {
        let now = MIDNIGHT + minute * 60;
        desk.look_at(now, 600);
        // The agent works for a moment, and the clock looks meanwhile.
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(20));
            desk.look_at(now, 0);
        }
    }
    assert_eq!(desk.sent(&id), ["again"]);
    assert_eq!(desk.view(&id).phase, Phase::NeedsYou);
}

#[test]
fn a_text_from_an_outside_editor_is_a_draft() {
    let edits = r#"if ($key eq "\a") { draw(); select(undef, undef, undef, 1); $text = "Rewrite it and"; draw(); next; }"#;
    let desk = Desk::new();
    let id = desk.open_at_work(&suggesting(edits), keep_going());
    desk.key(&id, "\x07");
    for later in 1..15 {
        desk.look_at(MIDNIGHT + 30 + later, later as u64);
    }
    desk.until_text(&id, "Rewrite it and");
    assert!(!desk.live(&id).say("common", Some(&ana())));
    desk.live(&id).set_plan(repeating("again"), Some(&ana()));
    assert_eq!(desk.night(&id, MIDNIGHT + 60), Vec::<String>::new());
    assert_eq!(desk.view(&id).phase, Phase::NeedsYou);
}

#[test]
fn a_first_prompt_that_stands_in_the_line_is_not_the_persons() {
    let desk = Desk::new();
    let id = desk
        .open(Agent::Claude, &suggesting(""), Some("update"))
        .unwrap();
    desk.until_text(&id, "drawn0.");
    let mut later = 0;
    while !desk.text(&id).contains("SENT[update]") {
        later += 1;
        assert!(later < 60, "{:?}", desk.text(&id));
        desk.look(Duration::from_secs(later));
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn two_rows_thrown_away_let_the_repeat_go_on() {
    let throws_away = r#"if ($key eq "\x03") { $text = ""; draw(); next; }"#;
    for keys in [
        &["and the logout", "\n", "\x03"][..],
        &["and", "\\", "\r", "\x03"],
    ] {
        let desk = Desk::new();
        let id = desk.open_at_work(&suggesting(throws_away), keep_going());
        desk.live(&id).set_plan(repeating("again"), Some(&ana()));
        for key in keys {
            desk.key(&id, key);
        }
        let sent = desk.night(&id, MIDNIGHT + 60);
        assert_eq!(sent.first().map(String::as_str), Some("again"), "{keys:?}");
    }
}

#[test]
fn work_is_seen_while_the_person_types_the_next_text() {
    let pane = suggesting("").replace("undef, 0.3)", "undef, 1)");
    assert!(pane.contains("undef, 1)"));
    let desk = Desk::new();
    let id = desk.open(Agent::Claude, &pane, None).unwrap();
    desk.live(&id).set_plan(repeating("again"), Some(&ana()));
    desk.until_text(&id, "drawn0.");
    desk.look_at(MIDNIGHT, 1);
    // Return may only pick the file here, so nobody knows yet that it sent this.
    desk.key(&id, "look at @src/parser.rs");
    desk.live(&id).input("\r".into()).unwrap();
    desk.until_text(&id, "SENT[look");
    desk.live(&id).input("x".into()).unwrap();
    desk.until_seen(&id, MIDNIGHT + 1, "drawn3.");
    desk.key(&id, "\x7f");
    let sent = desk.night(&id, MIDNIGHT + 60);
    assert_eq!(sent.first().map(String::as_str), Some("again"));
}

/// Two rows are deleted again below the agent's question.
#[test]
fn a_text_deleted_below_a_question_leaves_it_open() {
    let desk = Desk::new();
    let code = suggesting("").replace("● Done.", "● Which database should I use?");
    let id = desk.open_at_work(&code, repeating("again"));
    assert_eq!(desk.view(&id).phase, Phase::NeedsYou);
    desk.key(&id, "SQL");
    desk.key(&id, "\n");
    desk.key(&id, &"\x7f".repeat(6));
    assert_eq!(desk.night(&id, MIDNIGHT + 60), Vec::<String>::new());
    assert_eq!(desk.view(&id).phase, Phase::NeedsYou);
}

/// Codex opened a menu without numbers before the first prompt. The chosen row
/// looks like a text in the input line.
#[test]
fn a_menu_at_the_start_is_no_text() {
    let menu = "  Your 2026 Codex Recap\\r\\n\\r\\n› Watch now\\r\\n  Don’t ask again for 2026\\r\\n\\r\\n  ↑↓ choose · enter select · esc dismiss";
    let pane = format!(
        r#"stty raw -echo; exec perl -e '$|=1; $text="";
sub draw {{ $in = $text eq "" ? "\e[2mAsk Codex to do anything\e[22m" : $text;
  print "\e[?2004h\e[2J\e[H• Hello.\r\n\r\n────────\r\n› $in\r\n────────\r\n  ? for shortcuts\r\ndrawn."; }}
print "\e[2mCodex\e[22m\e[2J\e[H{menu}MENU"; sysread(STDIN, $key, 4096);
print "\e[2J\e[H• Starting MCP servers (0s • esc to interrupt)"; select(undef, undef, undef, 1.2); draw();
while (sysread(STDIN, $key, 4096)) {{
    $key =~ s/\e\[20[01]~//g; $sent = $key =~ s/\r$//; $text .= $key;
    if ($sent) {{ print "\e[2J\e[HSENT[$text]\r\n"; $text = ""; }}
    draw();
}}'"#
    );
    let desk = Desk::new();
    let id = desk.open(Agent::Codex, &pane, None).unwrap();
    desk.live(&id).set_plan(repeating("again"), Some(&ana()));
    desk.until_text(&id, "MENU");
    for later in 1..30 {
        desk.look_at(MIDNIGHT + later, later as u64);
    }
    desk.live(&id).input("\r".into()).unwrap();
    for _ in 0..12 {
        std::thread::sleep(Duration::from_millis(100));
        desk.look_at(MIDNIGHT + 40, 0);
    }
    desk.until_text(&id, "drawn.");
    desk.pass_hours(MIDNIGHT + 60);
    assert!(!desk.text(&id).contains("SENT["));
}

/// Works for two seconds like Claude Code, then ends its answer with a
/// question.
const WORKS_AND_ASKS: &str = r#"stty raw -echo; exec perl -e '$|=1;
sub page { print "\e[2J\e[H❯ Fix the login\r\n\r\n$_[0]\r\n\r\n────\r\n❯ \r\n────\e[6;3H" }
for (1..10) { page("✻ Working… ($_ s · esc to interrupt)"); select(undef, undef, undef, 0.2) }
page("● Two files changed. Should I run the tests?");
sleep 600'"#;

#[test]
fn a_terminal_tells_its_own_person_how_the_agent_stands() {
    let desk = Desk::new();
    let id = desk.open(Agent::Claude, WORKS_AND_ASKS, None).unwrap();
    desk.until("question", &id, |desk| {
        desk.look(Duration::ZERO);
        desk.text(&id).contains("Should I")
    });
    let stood = |desk: &Desk| {
        let stood = desk.notes.stood.lock().unwrap();
        stood
            .last()
            .map(|report| (report.state, report.why, report.line.clone()))
    };
    let worked = |report: &Report| report.state == RunState::Working;
    assert!(desk.notes.stood.lock().unwrap().iter().any(worked));
    // A pause is not the end yet.
    desk.look(Duration::from_secs(5));
    assert_eq!(stood(&desk).unwrap().0, RunState::Working);
    let again = desk.look(Duration::from_secs(9)).expect("it can still end");
    assert!(again <= Instant::now() + Duration::from_secs(12));
    desk.look(Duration::from_secs(13));
    let asks = Some((
        RunState::NeedsYou,
        Some(Why::Question),
        Some("Should I run the tests?".to_owned()),
    ));
    assert_eq!(stood(&desk), asks);
    {
        let stood = desk.notes.stood.lock().unwrap();
        let last = stood.last().unwrap();
        assert_eq!((&*last.name, &*last.project), ("Claude Code", "somewhere"));
        assert_eq!((&last.id, last.kind), (&id, RunKind::Terminal));
    }

    // Nobody else hears of it, and its person does again.
    desk.sign_in(Some(ben()));
    desk.look(Duration::from_secs(14));
    assert_eq!(stood(&desk), None);
    desk.sign_in(Some(ana()));
    desk.look(Duration::from_secs(15));
    assert_eq!(stood(&desk), asks);
    desk.terminals.close(&id).unwrap();
    assert_eq!(stood(&desk), None);
}

#[test]
fn a_crew_member_stands_there_under_its_own_name() {
    let desk = Desk::new();
    let about = About {
        crew: Some(CrewId::Reader),
        ..about(Agent::Claude)
    };
    let prepare: Prepare = Box::new(|prompt| {
        Ok(launch::Ready {
            name: Some("Checks my work".into()),
            ..script(ECHO)(prompt)?
        })
    });
    let size = pty::size(80, 24);
    let opened = desk.terminals.open(about, prepare, None, size, ana());
    assert_eq!(opened.unwrap().name.as_deref(), Some("Checks my work"));
    desk.look(Duration::ZERO);
    let stood = desk.notes.stood.lock().unwrap();
    let report = serde_json::to_value(stood.last().unwrap()).unwrap();
    assert_eq!(report["name"], "Checks my work");
    // The page has a figure under this word.
    assert_eq!(report["crew"], "reader");
}

#[test]
fn a_program_that_ended_rests() {
    let desk = Desk::new();
    let id = desk.open(Agent::Claude, "echo bye", None).unwrap();
    desk.until_ended(&id);
    desk.look(Duration::ZERO);
    let stood = desk.notes.stood.lock().unwrap();
    assert_eq!(stood.last().unwrap().state, RunState::Resting);
}

#[test]
fn a_terminal_that_closes_while_its_report_is_on_its_way_is_gone() {
    let desk = Desk::new();
    let id = desk.open(Agent::Shell, ECHO, None).unwrap();
    let (all, own) = (Arc::downgrade(&desk.terminals), id.clone());
    *desk.notes.meanwhile.lock().unwrap() = Some(Box::new(move || {
        all.upgrade().unwrap().close(&own).unwrap();
    }));
    desk.look(Duration::ZERO);
    assert!(desk.terminals.find(&id).is_err());
    assert!(desk.notes.stood.lock().unwrap().is_empty());
}
