//! Real programs in real terminals: small shell scripts, never an agent.
use super::*;
use crate::terminal::started;
use std::cell::RefCell;
use std::sync::Condvar;

/// Generous: the test computer may be busy with other work.
const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Told {
    pieces: Vec<(u64, String)>,
    end: Option<Option<i32>>,
}

/// Writes down what a terminal tells.
#[derive(Default)]
struct Notes {
    told: Mutex<Told>,
    news: Condvar,
}

impl Watch for Notes {
    fn output(&self, seq: u64, text: &str) {
        let mut told = lock(&self.told);
        assert!(told.end.is_none(), "output after the end");
        told.pieces.push((seq, text.to_owned()));
        self.news.notify_all();
    }

    fn ended(&self, code: Option<i32>) {
        assert!(lock(&self.told).end.replace(code).is_none(), "ended twice");
        self.news.notify_all();
    }
}

impl Notes {
    fn until<T>(&self, what: &str, look: impl Fn(&Told) -> Option<T>) -> T {
        let deadline = Instant::now() + PATIENCE;
        let mut told = lock(&self.told);
        loop {
            if let Some(found) = look(&told) {
                return found;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "no {what}; got {:?}", text_of(&told));
            told = self.news.wait_timeout(told, left).unwrap().0;
        }
    }

    fn until_text(&self, needle: &str) -> String {
        self.until(needle, |told| {
            Some(text_of(told)).filter(|text| text.contains(needle))
        })
    }

    fn until_end(&self) -> Option<i32> {
        self.until("end", |told| told.end)
    }

    fn text(&self) -> String {
        text_of(&lock(&self.told))
    }
}

fn text_of(told: &Told) -> String {
    told.pieces.iter().map(|(_, text)| text.as_str()).collect()
}

fn script(code: &str) -> CommandBuilder {
    let mut command = CommandBuilder::new("/bin/sh");
    command.args(["-c", code]);
    command.cwd(std::env::temp_dir());
    command
}

fn run(code: &str) -> (Arc<Pty>, Arc<Notes>) {
    let notes = Arc::new(Notes::default());
    let pty = Pty::start(script(code), size(80, 24), 0, notes.clone()).unwrap();
    (pty, notes)
}

/// Lets bytes through, or fails like a terminal that is gone.
type Spoil = Box<dyn FnMut(&[u8]) -> io::Result<usize> + Send>;

/// A writer that takes the first `takes` writes and then no more. Whatever it
/// took goes on to the terminal behind it, if there is one.
pub(in crate::factory_terminals) struct Spoiled {
    behind: Box<dyn Write + Send>,
    /// Asked before each write.
    takes: Spoil,
}

impl Write for Spoiled {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = (self.takes)(bytes)?;
        self.behind.write_all(&bytes[..count])?;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.behind.flush()
    }
}

thread_local! {
    static SPOIL: RefCell<Option<Spoil>> = const { RefCell::new(None) };
}

/// The next terminal this thread starts asks `takes` before each write.
pub(in crate::factory_terminals) fn spoil_next(
    takes: impl FnMut(&[u8]) -> io::Result<usize> + Send + 'static,
) {
    SPOIL.with(|spoil| *spoil.borrow_mut() = Some(Box::new(takes)));
}

pub(super) fn spoiled(behind: Box<dyn Write + Send>) -> Box<dyn Write + Send> {
    match SPOIL.with(|spoil| spoil.borrow_mut().take()) {
        Some(takes) => Box::new(Spoiled { behind, takes }),
        None => behind,
    }
}

pub(in crate::factory_terminals) fn broken() -> io::Error {
    io::ErrorKind::BrokenPipe.into()
}

/// A message, and what will be told about it.
fn message(text: &str, then_return: bool) -> (Message, Receiver<Outcome>) {
    let (told, outcome) = mpsc::channel();
    let message = Message {
        bytes: text.into(),
        then_return,
        may: Box::new(|| true),
        told: Box::new(move |outcome| told.send(outcome).unwrap()),
    };
    (message, outcome)
}

/// An input without a program: what `takes` lets through ends up in the list.
fn in_memory(
    mut takes: impl FnMut(&[u8]) -> io::Result<usize> + Send + 'static,
) -> (Input, Arc<Mutex<Vec<u8>>>) {
    let taken = Arc::new(Mutex::new(Vec::new()));
    let list = taken.clone();
    let writer = Spoiled {
        behind: Box::new(io::sink()),
        takes: Box::new(move |bytes| {
            let count = takes(bytes)?;
            lock(&list).extend_from_slice(&bytes[..count]);
            Ok(count)
        }),
    };
    (Input::start(Box::new(writer)), taken)
}

impl Input {
    fn send(&self, text: &str, then_return: bool) -> Receiver<Outcome> {
        self.send_if(text, then_return, || true)
    }

    fn send_if(
        &self,
        text: &str,
        then_return: bool,
        may: impl Fn() -> bool + Send + 'static,
    ) -> Receiver<Outcome> {
        let (message, outcome) = message(text, then_return);
        self.push(Typed {
            bytes: message.bytes,
            then_return: message.then_return,
            may: Some(Box::new(may)),
            receipt: Receipt(Some(message.told)),
        })
        .unwrap();
        outcome
    }
}

/// The number a script printed after `name`, followed by a dot.
fn number(text: &str, name: &str) -> i32 {
    let rest = text.split(name).nth(1).unwrap();
    rest.split('.').next().unwrap().trim().parse().unwrap()
}

fn gone_soon(pid: i32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if started(pid).is_none() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn output_comes_in_order_and_the_exit_code_after_it() {
    let (pty, notes) = run("echo one; echo two; exit 3");
    assert_eq!(notes.until_end(), Some(3));
    assert_eq!(notes.text(), "one\r\ntwo\r\n");
    let told = lock(&notes.told);
    let numbers: Vec<u64> = told.pieces.iter().map(|(seq, _)| *seq).collect();
    assert_eq!(numbers, (1..=numbers.len() as u64).collect::<Vec<_>>());
    assert_eq!(
        pty.attach(),
        (numbers.len() as u64, "one\r\ntwo\r\n".into())
    );
}

#[test]
fn exit_codes_are_the_programs_own_and_a_signal_has_none() {
    for (code, expected) in [
        ("exit 0", Some(0)),
        ("exit 255", Some(255)),
        ("kill -KILL $$", None),
    ] {
        assert_eq!(run(code).1.until_end(), expected, "{code}");
    }
}

#[test]
fn a_program_that_is_missing_is_reported_without_its_command_line() {
    let mut command = CommandBuilder::new("/nowhere/private-name");
    command.cwd(std::env::temp_dir());
    let problem = Pty::start(command, size(80, 24), 0, Arc::new(Notes::default()));
    assert_eq!(problem.err(), Some(NOT_STARTED));
}

#[test]
fn numbers_go_on_after_a_restart() {
    let notes = Arc::new(Notes::default());
    let pty = Pty::start(script("echo again"), size(80, 24), 41, notes.clone()).unwrap();
    notes.until_end();
    assert_eq!(lock(&notes.told).pieces[0].0, 42);
    assert!(pty.attach().0 >= 42);
}

#[test]
fn five_thousand_keys_arrive_in_the_order_they_were_typed() {
    let keys: Vec<String> = (0..5000).map(|n| format!("{n},")).collect();
    let truth = keys.concat();
    let (pty, notes) = run(&format!(
        "stty raw -echo; printf ready:; head -c {}",
        truth.len()
    ));
    notes.until_text("ready:");
    for key in keys {
        pty.write(key.into_bytes()).unwrap();
    }
    assert_eq!(notes.until_end(), Some(0));
    assert_eq!(notes.text(), format!("ready:{truth}"));
}

#[test]
fn a_character_printed_in_two_halves_is_shown_whole() {
    let (_pty, notes) = run(r"printf 'a\342\202'; sleep 0.2; printf '\254b\360\237'");
    notes.until_end();
    assert_eq!(notes.text(), "a€b\u{fffd}");
}

#[test]
fn a_return_is_not_part_of_the_text_before_it() {
    // Measured where it is written: a busy computer may read both at once.
    let writes = Arc::new(Mutex::new(Vec::new()));
    let seen = writes.clone();
    let (input, _) = in_memory(move |bytes| {
        lock(&seen).push((bytes.to_vec(), Instant::now()));
        Ok(bytes.len())
    });
    let outcome = input.send("hello", true);
    assert_eq!(outcome.recv_timeout(PATIENCE), Ok(Outcome::Written));
    let writes = lock(&writes);
    let [(text, first), (key, second)] = writes.as_slice() else {
        panic!("{writes:?}");
    };
    assert_eq!(
        (text.as_slice(), key.as_slice()),
        (&b"hello"[..], &b"\r"[..])
    );
    assert!(second.duration_since(*first) >= BEFORE_RETURN);
}

#[test]
fn a_message_is_written_only_when_its_return_is_too() {
    let (input, taken) = in_memory(|bytes| Ok(bytes.len()));
    let outcome = input.send("fix it", true);
    assert_eq!(outcome.recv_timeout(PATIENCE), Ok(Outcome::Written));
    assert_eq!(*lock(&taken), b"fix it\r");
    // It is told once.
    assert!(outcome.recv_timeout(PATIENCE).is_err());

    // A terminal can take a text in pieces.
    let (input, taken) = in_memory(|bytes| Ok(bytes.len().min(2)));
    let outcome = input.send("fix it", true);
    assert_eq!(outcome.recv_timeout(PATIENCE), Ok(Outcome::Written));
    assert_eq!(*lock(&taken), b"fix it\r");
}

#[test]
fn a_writer_that_fails_says_whether_anything_went_in() {
    // How many bytes go in before it fails, and what that means.
    for (room, taken_text, expected) in [
        (0, "", Outcome::Unsent),
        (3, "fix", Outcome::Uncertain),
        // Between the text and its Return.
        (6, "fix it", Outcome::Uncertain),
    ] {
        let mut room = room;
        let (input, taken) = in_memory(move |bytes| {
            let count = bytes.len().min(room);
            room -= count;
            if count == 0 {
                Err(broken())
            } else {
                Ok(count)
            }
        });
        let outcome = input.send("fix it", true);
        assert_eq!(outcome.recv_timeout(PATIENCE), Ok(expected), "{taken_text}");
        assert_eq!(*lock(&taken), taken_text.as_bytes());
    }
}

#[test]
fn a_message_is_asked_about_before_its_text_and_before_its_return() {
    // How often it is allowed, and what goes in.
    for (allowed, taken_text, expected) in [
        (0, "", Outcome::HeldBack),
        (1, "fix it", Outcome::Uncertain),
        (2, "fix it\r", Outcome::Written),
    ] {
        let (input, taken) = in_memory(|bytes| Ok(bytes.len()));
        let asked = AtomicUsize::new(0);
        let may = move || asked.fetch_add(1, Ordering::Relaxed) < allowed;
        let outcome = input.send_if("fix it", true, may);
        assert_eq!(outcome.recv_timeout(PATIENCE), Ok(expected));
        assert_eq!(*lock(&taken), taken_text.as_bytes());
        // The terminal still takes the keys of the person.
        input.push(Typed::keys(b"x".to_vec())).unwrap();
        let after = input.send("", false);
        assert_eq!(after.recv_timeout(PATIENCE), Ok(Outcome::Written));
        assert_eq!(*lock(&taken), format!("{taken_text}x").as_bytes());
    }
}

#[test]
fn what_waits_behind_a_failed_write_was_not_sent() {
    let (reached, at_writer) = mpsc::channel();
    let (open, gate) = mpsc::channel::<()>();
    let (input, taken) = in_memory(move |_| {
        reached.send(()).unwrap();
        let _ = gate.recv();
        Err(broken())
    });
    let first = input.send("one", true);
    at_writer.recv_timeout(PATIENCE).unwrap();
    // The queue has taken these, and the writer dies before their turn.
    let behind = [input.send("two", true), input.send("three", false)];
    drop(open);
    for outcome in [&first, &behind[0], &behind[1]] {
        assert_eq!(outcome.recv_timeout(PATIENCE), Ok(Outcome::Unsent));
    }
    assert!(lock(&taken).is_empty());
    // From now on it is refused at once, and nobody is told a second time.
    let deadline = Instant::now() + PATIENCE;
    loop {
        let (message, outcome) = message("four", true);
        let typed = Typed {
            bytes: message.bytes,
            then_return: true,
            may: None,
            receipt: Receipt(Some(message.told)),
        };
        if input.push(typed) == Err(NO_INPUT) {
            assert!(outcome.recv_timeout(PATIENCE).is_err());
            break;
        }
        assert!(Instant::now() < deadline);
    }
}

#[test]
fn a_program_learns_the_size_and_the_latest_one_wins() {
    let (pty, notes) = run("stty size; trap 'stty size' WINCH; while :; do sleep 0.05; done");
    notes.until_text("24 80");
    pty.want_size(size(90, 30));
    pty.want_size(size(5000, 1));
    pty.apply_size();
    notes.until_text("2 1000");
    assert!(!notes.text().contains("30 90"));
    pty.stop();
    // Afterwards it is ignored.
    notes.until_end();
    pty.apply_size();
}

fn resident_bytes() -> u64 {
    // SAFETY: the call fills at most `size` bytes of the plain structure.
    unsafe {
        let mut info: libc::proc_taskinfo = std::mem::zeroed();
        let size = size_of::<libc::proc_taskinfo>() as i32;
        let target = (&mut info as *mut libc::proc_taskinfo).cast();
        let pid = std::process::id() as i32;
        assert_eq!(
            libc::proc_pidinfo(pid, libc::PROC_PIDTASKINFO, 0, target, size),
            size
        );
        info.pti_resident_size
    }
}

/// A piece can grow by one read past its limit.
const PIECE_LIMIT: usize = super::super::output::PIECE_BYTES + READ_BYTES;

#[derive(Default)]
struct Count(AtomicUsize);

impl Watch for Count {
    fn output(&self, _: u64, text: &str) {
        self.0.fetch_add(text.len(), Ordering::Relaxed);
    }
    fn ended(&self, _: Option<i32>) {}
}

#[test]
fn a_flood_waits_for_the_page_instead_of_filling_memory() {
    let count = Arc::new(Count::default());
    let before = resident_bytes();
    let start = Instant::now();
    let pty = Pty::start(script("exec yes"), size(80, 24), 0, count.clone()).unwrap();
    thread::sleep(Duration::from_secs(1));
    let grown = resident_bytes().saturating_sub(before);
    let shown = count.0.load(Ordering::Relaxed);
    let most = start.elapsed().as_millis() as usize / 16 * PIECE_LIMIT + PIECE_LIMIT;
    assert!(shown > 0 && shown <= most, "{shown} of at most {most}");
    assert!(grown < 64 * 1024 * 1024, "{grown} bytes more in memory");
    assert!(pty.attach().1.len() <= super::super::output::KEPT_BYTES);
    let asked = Instant::now();
    pty.stop();
    assert!(asked.elapsed() < Duration::from_secs(5));
    eprintln!("yes: {shown} bytes shown, {grown} more in memory");
}

#[test]
fn a_window_that_opens_during_a_flood_misses_and_repeats_nothing() {
    // Raw, because a Mac prints some line ends twice when its buffer is full.
    let (pty, notes) = run("stty raw; seq 1 150000");
    let mut attached = Vec::new();
    while lock(&notes.told).end.is_none() {
        attached.push(pty.attach());
        thread::sleep(Duration::from_millis(3));
    }
    let truth: String = (1..=150_000).map(|n| format!("{n}\n")).collect();
    assert!(notes.text() == truth, "{} bytes", notes.text().len());
    let told = lock(&notes.told);
    assert!(attached.len() > 5);
    for (seq, kept) in attached {
        // What the page shows: the kept text, then every later event.
        let later = told.pieces.iter().filter(|(number, _)| *number > seq);
        let shown: String = std::iter::once(kept.as_str())
            .chain(later.map(|(_, text)| text.as_str()))
            .collect();
        assert!(truth.ends_with(&shown), "attached at {seq}");
        let before = truth.len() - shown.len();
        assert!(before == 0 || kept.len() > 128 * 1024, "attached at {seq}");
    }
}

#[test]
fn a_program_that_ignores_the_hang_up_ends_all_the_same() {
    let (pty, notes) = run("trap '' HUP TERM INT; echo pid:$$.; while :; do sleep 1; done");
    let pid = number(&notes.until_text("."), "pid:");
    let start = Instant::now();
    pty.stop();
    let took = start.elapsed();
    assert_eq!(notes.until_end(), None);
    assert!(gone_soon(pid));
    eprintln!("stubborn program ended after {took:?}");
    pty.stop();
}

#[test]
fn a_program_gets_the_chance_to_say_goodbye() {
    let (pty, notes) =
        run("trap 'echo saved; exit 5' HUP; echo ready; while :; do sleep 0.05; done");
    notes.until_text("ready");
    pty.stop();
    assert_eq!(notes.until_end(), Some(5));
    assert!(notes.text().contains("saved"));
}

/// Ctrl+Z in Claude Code: it says so and stops itself, as if a shell were there
/// to go on with.
const SUSPENDS_ITSELF: &str = r#"stty raw -echo; exec perl -e '$|=1;
$SIG{HUP}=$SIG{TERM}="IGNORE" if $ARGV[0]; $SIG{CONT}=sub { print "awake." }; print "pid:$$.";
while (1) { sysread(STDIN, $key, 1) or next; print "got:$key."; kill STOP => $$ if $key eq "\x1a" }' "#;

#[test]
fn an_agent_that_suspends_itself_goes_on() {
    let (pty, notes) = run(SUSPENDS_ITSELF);
    notes.until_text("pid:");
    for again in 1..=3 {
        pty.write(b"\x1a".to_vec()).unwrap();
        notes.until("another time awake", |told| {
            (text_of(told).matches("awake.").count() >= again).then_some(())
        });
    }
    pty.write(b"y".to_vec()).unwrap();
    notes.until_text("got:y.");
    pty.stop();
    notes.until_end();
}

#[test]
fn a_terminal_whose_agent_suspended_itself_can_be_closed() {
    // The second one ignores the hang-up as well.
    for stubborn in ["", "1"] {
        let (pty, notes) = run(&format!("{SUSPENDS_ITSELF} {stubborn}"));
        let agent = number(&notes.until_text("."), "pid:");
        pty.write(b"\x1a".to_vec()).unwrap();
        notes.until_text("got:\x1a.");
        thread::sleep(Duration::from_millis(100));
        let (told, closed) = mpsc::channel();
        let closing = thread::spawn(move || {
            pty.stop();
            let _ = told.send(());
        });
        let in_time = closed.recv_timeout(Duration::from_secs(5)).is_ok();
        // Lets the test end also when closing hangs.
        // SAFETY: a plain call for a process that this test has started.
        unsafe { libc::kill(agent, libc::SIGKILL) };
        closing.join().unwrap();
        assert!(in_time, "closing still waits, stubborn {stubborn:?}");
        assert!(gone_soon(agent));
    }
}

#[test]
fn a_job_that_was_paused_in_a_shell_stays_paused() {
    let notes = Arc::new(Notes::default());
    let mut command = CommandBuilder::new("/bin/sh");
    command.arg("-i");
    command.env("PS1", "prompt>");
    command.cwd(std::env::temp_dir());
    let pty = Pty::start(command, size(200, 24), 0, notes.clone()).unwrap();
    notes.until_text("prompt>");
    // The words in two parts: the shell shows the typed command as well.
    let job = r#"perl -e '$|=1; $SIG{CONT}=sub { print "a"."wake." }; print "rea"."dy."; sleep 1 while 1'"#;
    pty.write(format!("{job}\n").into_bytes()).unwrap();
    notes.until_text("ready.");
    pty.write(b"\x1a".to_vec()).unwrap();
    notes.until_text("Stopped");
    thread::sleep(Duration::from_millis(300));
    assert!(!notes.text().contains("awake."));
    pty.write(b"fg\n".to_vec()).unwrap();
    notes.until_text("awake.");
    pty.stop();
    notes.until_end();
}

/// Starts a helper in a session of its own, where no hang-up reaches it.
const HELPER: &str = r#"perl -MPOSIX -e '$SIG{HUP}="IGNORE"; fork && exit 0 if $ARGV[0]; setsid(); $|=1; print "helper:$$."; sleep 600' "#;

#[test]
fn helpers_in_a_session_of_their_own_end_with_the_terminal() {
    // One parent ends at the hang-up and leaves an orphan, one stays.
    for parent in ["", "trap '' HUP;"] {
        let (pty, notes) = run(&format!("{parent} {HELPER} & wait; sleep 600"));
        let helper = number(&notes.until_text("."), "helper:");
        assert!(started(helper).is_some());
        pty.stop();
        assert!(gone_soon(helper), "parent {parent:?}");
        notes.until_end();
    }
}

#[test]
fn a_command_whose_own_shell_has_ended_ends_with_the_terminal() {
    let (pty, notes) = run("set -m; (sleep 600 & echo \"left:$!.\"); echo ready; sleep 600");
    let left = number(&notes.until_text("ready"), "left:");
    assert!(started(left).is_some());
    pty.stop();
    assert!(gone_soon(left));
    notes.until_end();
}

#[test]
fn a_command_left_by_an_ended_program_ends_with_the_terminal() {
    // The second one ignores the hang-up.
    for start in ["sleep 600", "nohup sleep 600 >/dev/null 2>&1"] {
        let (pty, notes) = run(&format!("set -m; {start} & echo \"left:$!.\"; exit 3"));
        assert_eq!(notes.until_end(), Some(3));
        let left = number(&notes.text(), "left:");
        assert!(started(left).is_some(), "{start}");
        pty.stop();
        assert!(gone_soon(left), "{start}");
    }
}

#[test]
fn closing_never_runs_a_half_typed_command() {
    let file = std::env::temp_dir().join(format!("keebye-half-{}", uuid::Uuid::new_v4()));
    let notes = Arc::new(Notes::default());
    let mut command = CommandBuilder::new("/bin/sh");
    command.arg("-i");
    command.env("PS1", "prompt>");
    command.cwd(std::env::temp_dir());
    let pty = Pty::start(command, size(200, 24), 0, notes.clone()).unwrap();
    notes.until_text("prompt>");
    let typed = format!("touch {}", file.display());
    pty.write(typed.clone().into_bytes()).unwrap();
    notes.until_text(&typed);
    pty.stop();
    notes.until_end();
    drop(pty);
    thread::sleep(Duration::from_millis(100));
    assert!(!file.exists());
}

#[test]
fn a_program_that_does_not_read_holds_up_nobody() {
    let (pty, notes) = run("stty raw -echo; echo ready; exec sleep 600");
    notes.until_text("ready");
    let start = Instant::now();
    let mut accepted = 0;
    while pty.write(vec![b'x'; 1024 * 1024]).is_ok() {
        accepted += 1;
    }
    assert_eq!(accepted, 4);
    // A prompt is refused as well, and nothing is told about it later.
    let (message, outcome) = message("fix it", true);
    assert_eq!(pty.send(message), Err(NOT_READING));
    assert!(outcome.recv_timeout(PATIENCE).is_err());
    assert!(start.elapsed() < Duration::from_secs(2));
    pty.stop();
    notes.until_end();
}

#[test]
fn something_left_running_does_not_keep_an_ended_terminal_open() {
    let (_pty, notes) = run("trap '' HUP; sleep 20 & echo bye; exit 4");
    let start = Instant::now();
    assert_eq!(notes.until_end(), Some(4));
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(notes.text(), "bye\r\n");
}
