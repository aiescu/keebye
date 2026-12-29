//! The work in one chat: a program for one message, and the wait at a usage
//! limit. Each has a thread of its own, which ends as soon as the chat has other
//! work or none.

use std::path::Path;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use keebye_core::agent::{instructions, Access, Facts};
use keebye_core::chat::standing::Standing;
use keebye_core::chat::turn::{End, Moment, Turn};
use keebye_core::chat::{recap, Item, Tone, Works};
use keebye_core::owner::Account;
use keebye_core::task_limit::{resume_prompt, stays_awake, Limit, Next};
use sha2::{Digest, Sha256};

use super::command::{prepare, Order};
use super::desk::{Chat, Desk, Inner, Place};
use crate::local_agents::command::session_id;
use crate::local_agents::exchange::{exchange, STOPPED};
use crate::local_agents::process::{Cancellation, Process};
use crate::local_agents::Permit;

/// How often what an agent writes goes to the page.
const FLUSH: Duration = Duration::from_millis(85);
/// How often a long answer is written down while it comes.
const SAVE: Duration = Duration::from_secs(5);
/// How often a wait looks around.
const WAIT_STEP: Duration = Duration::from_secs(5);

const SYSTEM: &str = if cfg!(windows) { "Windows" } else { "macOS" };

pub(super) enum Start {
    /// The last message of the person.
    Message,
    /// Where a limit cut the last one off.
    GoOn,
    /// The same, but not before this time in Unix seconds.
    Wait(i64),
}

/// The right to work in a chat, until somebody else has it.
pub(super) struct Ticket {
    pub desk: Arc<Desk>,
    pub id: String,
    pub number: u64,
    pub owner: Account,
}

/// What a program gets for one message.
struct Job {
    works: Works,
    project: Option<String>,
    access: Access,
    session: Option<String>,
    instructions: String,
    input: String,
}

/// How one program ended.
struct Done {
    end: End,
    progress: bool,
}

/// Somebody else has the chat now, so there is nothing left to say.
struct Over;

impl Ticket {
    pub fn run(self, start: Start) {
        let work = std::panic::AssertUnwindSafe(|| self.work(start));
        let _ = std::panic::catch_unwind(work);
        // Work that still has the chat never came to its end. The chat would
        // look busy forever.
        if self.with(|_, _| ()).is_ok() {
            self.finish(&End::Failed(None), None);
        }
    }

    fn work(&self, mut start: Start) -> Result<(), Over> {
        loop {
            if let Start::Wait(until) = start {
                self.wait(until)?;
                start = Start::GoOn;
            }
            let _awake = self.desk.around.stay_awake();
            let known = self.with(|_, chat| chat.head.session.is_some())?;
            let Done { end, progress } = self.turn(&start)?;
            start = match end {
                End::Lost if known => {
                    self.begin_anew()?;
                    Start::Message
                }
                End::Limit(limit) => match self.at_limit(limit, progress)? {
                    Some(until) => Start::Wait(until),
                    None => return Ok(()),
                },
                end => {
                    self.finish(&end, None);
                    return Ok(());
                }
            };
        }
    }

    fn finish(&self, end: &End, next: Option<Next>) {
        self.desk.finish(&self.id, self.number, end, next);
    }

    /// Does something with the chat while it is still ours.
    fn with<T>(&self, f: impl FnOnce(&str, &mut Chat) -> T) -> Result<T, Over> {
        self.with_all(|inner| {
            let name = inner.name();
            inner.find(&self.id).map(|chat| f(&name, chat))
        })
    }

    fn with_all<T>(&self, f: impl FnOnce(&mut Inner) -> Option<T>) -> Result<T, Over> {
        let mut inner = self.desk.inner();
        let same = inner.owner().is_some_and(|owner| owner.is(&self.owner));
        let number = inner.find(&self.id).and_then(|chat| chat.work.as_ref());
        if !same || number.map(|work| work.number) != Some(self.number) {
            return Err(Over);
        }
        f(&mut inner).ok_or(Over)
    }

    /// Whoever ends this work can end it through `cancel` from now on.
    fn busy_with(&self, cancel: Cancellation) -> Result<(), Over> {
        self.with(|_, chat| {
            if let Some(work) = &mut chat.work {
                work.cancel = Some(cancel);
            }
        })
    }

    /// Waits while the account has to be checked. `Err` holds why nothing may
    /// start.
    fn until_open(&self) -> Result<Result<(), End>, Over> {
        loop {
            match self.desk.around.permit(&self.owner) {
                Permit::Open => return Ok(Ok(())),
                Permit::Closed(why) => return Ok(Err(End::NoPro(why.into()))),
                Permit::Paused => {
                    self.busy_with(Cancellation::waiting())?;
                    self.desk.around.pause(WAIT_STEP);
                    self.with(|_, _| ())?;
                }
            }
        }
    }

    /// The program does not know the conversation any more.
    fn begin_anew(&self) -> Result<(), Over> {
        self.with(|name, chat| {
            (chat.head.session, chat.head.told) = (None, None);
            let agent = chat.head.row.works.label();
            let text = format!(
                "{agent} no longer has the earlier part of this chat. {name} reads it here again."
            );
            chat.log().note(Tone::Info, &text, None);
            chat.log().think();
        })
    }

    /// Says how the chat goes on after a limit, and when.
    fn at_limit(&self, limit: Limit, progress: bool) -> Result<Option<i64>, Over> {
        let around = &self.desk.around;
        let now = around.now();
        // Looking for the other program takes time, so nobody waits for it.
        let works = self.with(|_, chat| chat.head.row.works)?;
        let other = around.program(works.other()).is_some();
        let next = self.with(|name, chat| {
            if !chat.head.row.keep_going {
                return None;
            }
            chat.limit = Some(limit.clone());
            let next = chat.next_try(&now, progress);
            if let Next::WaitUntil(_) = next {
                // While it waits, the chat stays with its program.
                chat.wait_or_stop(Some(next), name, other, &now);
                if let Some(work) = &mut chat.work {
                    (work.waits, work.cancel) = (true, None);
                }
            }
            Some(next)
        })?;
        if let Some(Next::WaitUntil(until)) = next {
            self.desk.publish_and_save(&self.id);
            return Ok(Some(until));
        }
        self.finish(&End::Limit(limit), next);
        Ok(None)
    }

    /// Returns when it is time and one more chat may work.
    fn wait(&self, until: i64) -> Result<(), Over> {
        let around = &self.desk.around;
        self.busy_with(Cancellation::waiting())?;
        loop {
            let permit = around.permit(&self.owner);
            if let Permit::Closed(why) = permit {
                self.finish(&End::NoPro(why.into()), None);
                return Err(Over);
            }
            let now = around.now().unix;
            let time = now >= until && permit == Permit::Open;
            let goes_on = self.with_all(|inner| {
                let goes_on = time && inner.has_room();
                let chat = inner.find(&self.id)?;
                if goes_on {
                    if let Some(work) = &mut chat.work {
                        (work.waits, work.cancel) = (false, None);
                    }
                    chat.limit = None;
                    chat.log().retire_actions();
                    chat.log().think();
                    chat.stand(|log| Standing::working(log));
                }
                Some(goes_on)
            })?;
            if goes_on {
                self.desk.publish_and_save(&self.id);
                return Ok(());
            }
            let _awake = stays_awake(now, until).then(|| around.stay_awake());
            around.pause(WAIT_STEP);
        }
    }

    /// One program from its start to its end.
    fn turn(&self, start: &Start) -> Result<Done, Over> {
        let quietly = |end| {
            Ok(Done {
                end,
                progress: false,
            })
        };
        if let Err(end) = self.until_open()? {
            return quietly(end);
        }
        let now = self.desk.around.now();
        let job = self.with_all(|inner| job(inner, &self.id, start, &now))?;
        let around = &self.desk.around;
        let folder = match &job.project {
            Some(path) => around.folder(path),
            None => around.own_folder().map(|dir| Place { dir, git: false }),
        };
        let Place { dir, git } = match folder {
            Ok(place) => place,
            Err(why) => return quietly(End::NotStarted(why)),
        };
        // Somebody can begin or delete a repository at any time.
        self.with(|_, chat| {
            if let Some(project) = &mut chat.head.row.project {
                project.git = git;
            }
        })?;
        let Some(program) = around.program(job.works) else {
            let agent = job.works.label();
            let why = format!("{agent} is not on this computer any more. Install it again.");
            return quietly(End::NotStarted(why));
        };
        let ready = prepare(&Order {
            works: job.works,
            program: &program,
            dir: &dir,
            project: job.project.is_some(),
            git,
            access: job.access,
            session: job.session.as_deref(),
            instructions: &job.instructions,
        });
        // The program reads the paper at a moment of its own choice.
        let (mut command, _paper) = match ready {
            Ok(ready) => (ready.command, ready.paper),
            Err(why) => return quietly(End::NotStarted(why)),
        };
        // Looking for the program took a moment.
        if around.permit(&self.owner) != Permit::Open {
            return self.turn(start);
        }
        let Ok(process) = Process::spawn(&mut command) else {
            let agent = job.works.label();
            let why = format!("{agent} did not start. Check that it still works in a terminal.");
            return quietly(End::NotStarted(why));
        };
        self.busy_with(process.cancellation())?;
        self.talk(process, &job, &dir)
    }

    fn talk(&self, process: Process, job: &Job, dir: &Path) -> Result<Done, Over> {
        let around = &self.desk.around;
        let mut turn = Turn::new(job.works, dir);
        let told = mark(&job.instructions);
        let ended = {
            let _page = Page::follow(&self.desk, &self.id);
            let input = || match around.permit(&self.owner) {
                Permit::Open => Ok(job.input.clone()),
                _ => Err(STOPPED.to_owned()),
            };
            exchange(
                process,
                || Ok(None),
                input,
                |line| {
                    let Ok(event) = serde_json::from_slice(line) else {
                        return Ok(());
                    };
                    let now = around.now();
                    self.with(|_, chat| {
                        turn.read(&event, chat.log(), &now);
                        // A name that is none of its own is not used again.
                        if let Some(id) = turn.session().filter(|id| session_id(id)) {
                            chat.head.session = Some(id.to_owned());
                            chat.head.told = Some(told.clone());
                        }
                    })
                    .map_err(|Over| STOPPED.to_owned())
                },
            )
        };
        let now = around.now();
        let end = match ended {
            Ok(ended) => {
                let printed = ended.printed.all();
                self.with(|_, chat| turn.end(chat.log(), &printed, &now))?
            }
            Err::<_, String>(_) => {
                self.with(|_, _| ())?;
                match around.permit(&self.owner) {
                    Permit::Closed(why) => End::NoPro(why.into()),
                    _ => End::Failed(None),
                }
            }
        };
        Ok(Done {
            end,
            progress: turn.progressed(),
        })
    }
}

/// Recognizes instructions without keeping them.
fn mark(instructions: &str) -> String {
    let digest = Sha256::digest(instructions.as_bytes());
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

fn job(inner: &mut Inner, id: &str, start: &Start, now: &Moment) -> Option<Job> {
    let (name, note) = (inner.name(), inner.note().to_owned());
    let chat = inner.find(id)?;
    let row = &chat.head.row;
    let facts = Facts {
        project: row.project.as_ref().map(|project| project.name.clone()),
        access: row.access,
        today: now.day(),
        system: SYSTEM,
        name,
    };
    let instructions = instructions(&note, &facts);
    let (works, access) = (row.works, row.access);
    let project = row.project.as_ref().map(|project| project.path.clone());
    let session = chat.head.session.clone();
    let told = chat.head.told.clone();
    let items = chat.log().items();
    let last = items.iter().rev().find_map(|item| match item {
        Item::You { text, .. } => Some(text.as_str()),
        _ => None,
    })?;
    let mut input = match (&session, start) {
        (Some(_), Start::Message) => last.to_owned(),
        (Some(_), _) => resume_prompt(last, true),
        (None, _) => recap(items)?,
    };
    // It may keep to what it was told when the conversation began.
    let changed = told.is_some_and(|told| told != mark(&instructions));
    if works == Works::Codex && session.is_some() && changed {
        input = format!(
            "Your instructions have changed. These count from now on:\n\n{instructions}\n\nThe message:\n\n{input}"
        );
    }
    Some(Job {
        works,
        project,
        access,
        session,
        instructions,
        input,
    })
}

/// Shows on the page what an agent writes, while it writes.
struct Page {
    over: Option<mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Page {
    fn follow(desk: &Arc<Desk>, id: &str) -> Self {
        let (over, wait) = mpsc::channel::<()>();
        let (desk, id) = (desk.clone(), id.to_owned());
        let show = move || {
            let (mut saved, mut news) = (Instant::now(), false);
            while wait.recv_timeout(FLUSH) == Err(mpsc::RecvTimeoutError::Timeout) {
                news |= desk.publish(&id);
                if news && saved.elapsed() >= SAVE {
                    desk.save(&id);
                    (saved, news) = (Instant::now(), false);
                }
            }
        };
        let thread = std::thread::Builder::new()
            .name("keebye-chat-page".into())
            .spawn(show);
        // Without it the answer comes in one piece at the end.
        Self {
            over: Some(over),
            thread: thread.ok(),
        }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.over = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
