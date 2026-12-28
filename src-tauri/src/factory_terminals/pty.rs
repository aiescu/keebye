//! One program in a pseudo terminal: openpty on a Mac, ConPTY on Windows.
//! Knows nothing of Tauri or of agents. Its output goes to a [`Watch`].
//!
//! Four threads serve a terminal, and each of them blocks while nothing
//! happens:
//! - `read` moves bytes from the terminal into a short, bounded queue. When it
//!   is full, the system's buffer fills up and the program waits.
//! - `write` passes on input in the order it came. A program that does not read
//!   holds up this thread and nobody else.
//! - `wait` waits for the program to end and reports it through the same queue.
//! - `pump` turns the queue into numbered pieces of text, keeps the latest ones
//!   and hands them on. The end is reported after all output.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use keebye_core::delivery::Outcome;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize};

use super::output::{CursorQuestion, Decoder, Kept, Pace, Piece};
use super::tree::Tree;

const READ_BYTES: usize = 16 * 1024;
/// Most reads waiting for the pump: 256 KB.
const READS_WAITING: usize = 16;
/// Most input waiting for a program that does not read.
const INPUT_WAITING: usize = 4 * 1024 * 1024;
/// Between a pasted text and its Return. A program may take a Return that comes
/// with the paste for a line break in it.
const BEFORE_RETURN: Duration = Duration::from_millis(60);
/// After the program ended, its output usually ends too. When something holds
/// the terminal open, this long without output counts as the end.
const LAST_WORDS: Duration = Duration::from_millis(500);
/// Something the program left behind can hold the terminal open or keep
/// printing. Do not wait for it any longer than this.
const LEFT_BEHIND: Duration = Duration::from_secs(3);

const NOT_STARTED: &str = "The program could not be started. Check that it is still installed.";
const NOT_READING: &str = "The program is not reading what you type.";
const NO_INPUT: &str = "This terminal does not take any more input.";
pub(super) const ENDED: &str = "The program in this terminal has ended.";

pub(super) trait Watch: Send + Sync + 'static {
    /// `seq` counts up by one with every call.
    fn output(&self, seq: u64, text: &str);
    /// After the last output. `None` when a signal ended the program.
    fn ended(&self, code: Option<i32>);
}

/// What the page may ask for, brought to a size programs can live with.
pub(super) fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        cols: cols.clamp(10, 1000),
        rows: rows.clamp(2, 500),
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

pub(super) struct Pty {
    tree: Tree,
    kept: Mutex<Kept>,
    input: Input,
    /// `None` once the program has ended.
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    wanted: Mutex<PtySize>,
}

impl Pty {
    /// Starts the program. Output is numbered from `after` + 1.
    pub fn start(
        command: CommandBuilder,
        size: PtySize,
        after: u64,
        watch: Arc<dyn Watch>,
    ) -> Result<Arc<Self>, &'static str> {
        // The library's own message holds the command line and the folder.
        Self::open(command, size, after, watch).map_err(|_| NOT_STARTED)
    }

    fn open(
        command: CommandBuilder,
        size: PtySize,
        after: u64,
        watch: Arc<dyn Watch>,
    ) -> anyhow::Result<Arc<Self>> {
        let pair = portable_pty::native_pty_system().openpty(size)?;
        let reader = pair.master.try_clone_reader()?;
        let writer = writer(pair.master.as_ref())?;
        #[cfg(all(test, target_os = "macos"))]
        let writer = tests::spoiled(writer);
        let mut child = pair.slave.spawn_command(command)?;
        // The program has its own handle. Ours would keep the terminal open.
        drop(pair.slave);
        let tree = match Tree::new(child.as_ref()) {
            Ok(tree) => tree,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.into());
            }
        };
        let pty = Arc::new(Self {
            tree,
            kept: Mutex::new(Kept::starting_after(after)),
            input: Input::start(writer),
            master: Mutex::new(Some(pair.master)),
            wanted: Mutex::new(size),
        });
        pty.follow(reader, child, watch);
        Ok(pty)
    }

    fn follow(
        self: &Arc<Self>,
        reader: Box<dyn Read + Send>,
        child: Box<dyn Child + Send + Sync>,
        watch: Arc<dyn Watch>,
    ) {
        let (sender, receiver) = mpsc::sync_channel(READS_WAITING);
        let news = sender.clone();
        thread::spawn(move || read(reader, &news));
        let program = self.clone();
        thread::spawn(move || {
            let code = program.tree.wait(child);
            let _ = sender.send(News::Exited(code));
        });
        let pump = Pump {
            pty: self.clone(),
            watch,
            piece: Piece::default(),
            decoder: Decoder::default(),
            question: CursorQuestion::new(cfg!(windows)),
            pace: Pace::default(),
        };
        thread::spawn(move || pump.run(&receiver));
    }

    /// Everything kept, and the number of the last event that is part of it.
    /// One lock covers both, so no event is lost or drawn twice.
    pub fn attach(&self) -> (u64, String) {
        let kept = lock(&self.kept);
        (kept.seq(), kept.replay())
    }

    /// Queues the person's keys and returns at once.
    pub fn write(&self, bytes: Vec<u8>) -> Result<(), &'static str> {
        self.input.push(Typed::keys(bytes))
    }

    /// Queues something Keebye sends. Its receipt hears what became of it,
    /// unless this refuses it: then nothing was written.
    pub fn send(&self, message: Message) -> Result<(), &'static str> {
        self.input.push(Typed {
            bytes: message.bytes,
            then_return: message.then_return,
            may: Some(message.may),
            receipt: Receipt(Some(message.told)),
        })
    }

    /// Remembers the size. [`Pty::apply_size`] sets it and may block.
    pub fn want_size(&self, size: PtySize) {
        *lock(&self.wanted) = size;
    }

    /// Of several calls that overtake each other, all set the latest size.
    pub fn apply_size(&self) {
        let master = lock(&self.master);
        let Some(master) = master.as_ref() else {
            return;
        };
        let wanted = *lock(&self.wanted);
        if master.get_size().is_ok_and(|size| size == wanted) {
            return;
        }
        if master.resize(wanted).is_err() {
            eprintln!("keebye: a terminal kept its old size");
        }
    }

    /// Ends the program and everything it started. Blocks for up to a second.
    pub fn stop(&self) {
        self.tree.stop();
        #[cfg(windows)]
        self.close();
    }

    /// On Windows the output ends only when the terminal itself is closed.
    fn close(&self) {
        // Closing can block, so not under the lock.
        let master = lock(&self.master).take();
        drop(master);
    }

    #[cfg(target_os = "macos")]
    pub fn pid(&self) -> i32 {
        self.tree.pid()
    }

    /// See [`Tree::busy`].
    pub fn busy(&self) -> bool {
        self.tree.busy()
    }

    /// Reads something from the terminal device, while it is open.
    #[cfg(target_os = "macos")]
    pub fn device<T>(&self, look: impl FnOnce(&dyn MasterPty) -> Option<T>) -> Option<T> {
        look(lock(&self.master).as_ref()?.as_ref())
    }
}

/// The library's own writer sends a line feed when it is dropped, and that would
/// run a half-typed command.
#[cfg(unix)]
fn writer(master: &dyn MasterPty) -> anyhow::Result<Box<dyn Write + Send>> {
    use std::os::fd::BorrowedFd;
    let fd = master
        .as_raw_fd()
        .ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))?;
    // SAFETY: `master` owns the descriptor and outlives this borrow.
    let own = unsafe { BorrowedFd::borrow_raw(fd) }.try_clone_to_owned()?;
    Ok(Box::new(std::fs::File::from(own)))
}

#[cfg(windows)]
fn writer(master: &dyn MasterPty) -> anyhow::Result<Box<dyn Write + Send>> {
    master.take_writer()
}

/// Something Keebye sends, and who wants to know what became of it.
pub(super) struct Message {
    pub bytes: Vec<u8>,
    /// Press Return after it. Nothing comes between the two.
    pub then_return: bool,
    pub may: May,
    pub told: Told,
}

/// Asked right before the text and again right before its Return, from the
/// thread that writes.
pub(super) type May = Box<dyn Fn() -> bool + Send>;
/// Called once, from the thread that writes.
pub(super) type Told = Box<dyn FnOnce(Outcome) + Send>;

struct Typed {
    bytes: Vec<u8>,
    then_return: bool,
    /// `None` for the person's own keys.
    may: Option<May>,
    receipt: Receipt,
}

impl Typed {
    fn keys(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            then_return: false,
            may: None,
            receipt: Receipt(None),
        }
    }

    fn may(&self) -> bool {
        self.may.as_ref().is_none_or(|may| may())
    }
}

/// Tells what became of something. Whatever is dropped on the way was not sent.
struct Receipt(Option<Told>);

impl Receipt {
    fn tell(&mut self, outcome: Outcome) {
        if let Some(told) = self.0.take() {
            told(outcome);
        }
    }
}

impl Drop for Receipt {
    fn drop(&mut self) {
        self.tell(Outcome::Unsent);
    }
}

struct Input {
    queue: Sender<Typed>,
    waiting: Arc<AtomicUsize>,
}

impl Input {
    fn start(writer: Box<dyn Write + Send>) -> Self {
        let (queue, typed) = mpsc::channel();
        let waiting = Arc::new(AtomicUsize::new(0));
        let left = waiting.clone();
        thread::spawn(move || write(writer, &typed, &left));
        Self { queue, waiting }
    }

    /// Who hears of a refusal here is not told a second time.
    fn push(&self, mut typed: Typed) -> Result<(), &'static str> {
        let bytes = typed.bytes.len();
        if self.waiting.load(Ordering::Relaxed) + bytes > INPUT_WAITING {
            typed.receipt.0 = None;
            return Err(NOT_READING);
        }
        self.waiting.fetch_add(bytes, Ordering::Relaxed);
        self.queue.send(typed).map_err(|refused| {
            let mut typed = refused.0;
            typed.receipt.0 = None;
            NO_INPUT
        })
    }
}

/// Ends when the terminal is gone or nobody can type into it any more.
fn write(mut writer: Box<dyn Write + Send>, queue: &Receiver<Typed>, waiting: &AtomicUsize) {
    for mut typed in queue {
        let written = put_all(writer.as_mut(), &typed);
        waiting.fetch_sub(typed.bytes.len(), Ordering::Relaxed);
        typed.receipt.tell(written.unwrap_or_else(|failed| failed));
        if written.is_err() {
            return;
        }
    }
}

/// The text and its Return. An error ends the terminal's input.
fn put_all(writer: &mut dyn Write, typed: &Typed) -> Result<Outcome, Outcome> {
    if !typed.may() {
        return Ok(Outcome::HeldBack);
    }
    put(writer, &typed.bytes)?;
    if typed.then_return {
        thread::sleep(BEFORE_RETURN);
        // From here on the text stands there without its Return.
        if !typed.may() {
            return Ok(Outcome::Uncertain);
        }
        put(writer, b"\r").map_err(|_| Outcome::Uncertain)?;
    }
    Ok(Outcome::Written)
}

/// Says after a failure whether anything went in.
fn put(writer: &mut dyn Write, bytes: &[u8]) -> Result<(), Outcome> {
    let mut left = bytes;
    while !left.is_empty() {
        match writer.write(left) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Ok(count) if count > 0 => left = &left[count..],
            _ if left.len() == bytes.len() => return Err(Outcome::Unsent),
            _ => return Err(Outcome::Uncertain),
        }
    }
    writer.flush().map_err(|_| Outcome::Uncertain)
}

enum News {
    Output(Vec<u8>),
    /// No more output.
    Closed,
    Exited(Option<i32>),
}

fn read(mut reader: Box<dyn Read + Send>, news: &SyncSender<News>) {
    let mut buffer = vec![0; READ_BYTES];
    loop {
        match reader.read(&mut buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Ok(0) | Err(_) => break,
            Ok(count) => {
                if news.send(News::Output(buffer[..count].to_vec())).is_err() {
                    return;
                }
            }
        }
    }
    let _ = news.send(News::Closed);
}

struct Pump {
    pty: Arc<Pty>,
    watch: Arc<dyn Watch>,
    piece: Piece,
    decoder: Decoder,
    question: CursorQuestion,
    pace: Pace,
}

/// How far the end of a program has come.
#[derive(Default)]
struct End {
    exited: Option<(Instant, Option<i32>)>,
    /// The output has ended.
    closed: bool,
    last_output: Option<Instant>,
    /// When the terminal was closed because its output did not end by itself.
    given_up: Option<Instant>,
}

impl End {
    fn complete(&self) -> bool {
        self.closed && self.exited.is_some()
    }

    /// When to stop waiting for the output of a program that has ended.
    fn due(&self) -> Option<Instant> {
        let (exited, _) = self.exited?;
        if let Some(given_up) = self.given_up {
            return Some(given_up + LEFT_BEHIND);
        }
        let quiet = self.last_output.map_or(exited, |last| last.max(exited)) + LAST_WORDS;
        Some(quiet.min(exited + LEFT_BEHIND))
    }
}

impl Pump {
    fn run(mut self, news: &Receiver<News>) {
        let mut end = End::default();
        while !end.complete() {
            let due = [self.piece.due(), end.due()].into_iter().flatten().min();
            match next(news, due) {
                Ok(Some(News::Output(bytes))) => {
                    let now = Instant::now();
                    end.last_output = Some(now);
                    if self.piece.add(&bytes, now) {
                        self.send_piece();
                    }
                }
                Ok(Some(News::Closed)) => end.closed = true,
                Ok(Some(News::Exited(code))) => end.exited = Some((Instant::now(), code)),
                Ok(None) => {}
                Err(_) => break,
            }
            let now = Instant::now();
            if self.piece.due().is_some_and(|due| due <= now) {
                self.send_piece();
            }
            if end.due().is_some_and(|due| due <= now) {
                // Only on Windows does closing the terminal end the output.
                if end.given_up.is_some() || cfg!(unix) {
                    break;
                }
                self.pty.close();
                end.given_up = Some(now);
            }
        }
        self.finish(end.exited.and_then(|(_, code)| code));
    }

    fn send_piece(&mut self) {
        let bytes = self.piece.take();
        let text = self.decoder.decode(&bytes);
        let (text, asked) = self.question.filter(text);
        if asked {
            let _ = self.pty.write(CursorQuestion::ANSWER.to_vec());
        }
        self.show(&text);
        let pause = self.pace.after(bytes.len());
        if !pause.is_zero() {
            thread::sleep(pause);
        }
    }

    fn show(&self, text: &str) {
        if !text.is_empty() {
            let seq = lock(&self.pty.kept).push(text);
            self.watch.output(seq, text);
        }
    }

    fn finish(mut self, code: Option<i32>) {
        self.send_piece();
        let rest = self.question.finish() + &self.decoder.finish();
        self.show(&rest);
        self.pty.close();
        self.watch.ended(code);
    }
}

/// The next news, or `None` when `due` comes first. Without `due` this sleeps
/// until something happens.
fn next(news: &Receiver<News>, due: Option<Instant>) -> Result<Option<News>, RecvTimeoutError> {
    let Some(due) = due else {
        return news
            .recv()
            .map(Some)
            .map_err(|_| RecvTimeoutError::Disconnected);
    };
    match news.recv_timeout(due.saturating_duration_since(Instant::now())) {
        Ok(news) => Ok(Some(news)),
        Err(RecvTimeoutError::Timeout) => Ok(None),
        Err(gone) => Err(gone),
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "pty_tests.rs"]
pub(super) mod tests;
