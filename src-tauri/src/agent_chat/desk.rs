//! The chats of the person who is signed in, and the work that goes on in them.
//!
//! One thread looks after each chat that works, and one program runs for each
//! message. Who asks for something here has already been let in. The account is
//! compared again right before a program gets a message, because the person can
//! sign out in between.
//!
//! The order of the locks is `saving` or `telling` first, then `inner`. What the
//! app is asked for (`Around`) can wait for other locks, so nobody holds one of
//! these while asking. Only `telling` stays locked while the page is told.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use keebye_core::agent::{Access, NAME};
use keebye_core::chat::record::{reopen, Folder, Head, Row, PREFIX};
use keebye_core::chat::standing::{self, after, interrupted, Cut, Standing, State, Who};
use keebye_core::chat::turn::{End, Moment};
use keebye_core::chat::{title, Item, Log, Tone, Works};
use keebye_core::owner::Account;
use keebye_core::run_state::{of_chat, Report, RunKind};
use keebye_core::task_limit::{Limit, Next, Tries};

use super::work::{Start, Ticket};
use crate::db::{Db, OwnAgent};
use crate::local_agents::process::Cancellation;
use crate::local_agents::{Permit, Program};

pub(super) const SIGNED_OUT: &str = "Sign in to use Kee. It is part of Keebye Pro.";
const GONE: &str = "This chat is no longer in the list.";
const EMPTY: &str = "Write or say something first.";
const LONG: &str = "This message is too long. Use up to 20,000 characters.";
const BUSY: &str = "Kee is still working in this chat. Stop it first, or wait for its answer.";
const TOO_MANY: &str = "Three chats are working already. Stop one, or wait until one is done.";
const NOTHING_TO_REPEAT: &str = "There is no message in this chat to try again.";
const NO_THREAD: &str = "Keebye could not start the work. Try again in a moment.";
const NOT_READ: &str = "This chat could not be opened. Try again in a moment.";
const NOT_DELETED: &str = "This chat could not be deleted. Try again in a moment.";
pub(super) const NOT_KEPT: &str =
    "Keebye cannot open its saved data right now. Try again in a moment.";

pub(super) const NOT_SAVED: &str =
    "Keebye could not save this chat just now. It tries again with the next change in it.";

/// Most characters of one message.
const MOST_MESSAGE: usize = 20_000;
/// Chats that work at the same time. One that waits for its limit is not one.
const MOST_AT_ONCE: usize = 3;

/// What the page gets to hear.
pub(super) enum Told {
    /// How a chat stands, and what is new in it.
    Chat(Box<Row>, Vec<Item>, Report),
    /// A chat came or went, or another person signed in. How all of them
    /// stand.
    Chats(Vec<Report>),
}

/// The app, as the chats know it.
pub(super) trait Around: Send + Sync + 'static {
    fn who(&self) -> Option<Account>;
    /// Whether work of `owner` may go on right now.
    fn permit(&self, owner: &Account) -> Permit;
    fn db(&self) -> Option<Arc<Db>>;
    /// Why there will be no database until Keebye starts again.
    fn unkept(&self) -> Option<String>;
    /// Looks the program up anew. It can be updated or removed at any time.
    fn program(&self, works: Works) -> Option<Program>;
    /// The folder of a chat, checked again.
    fn folder(&self, path: &str) -> Result<Place, String>;
    /// Kee's own empty folder.
    fn own_folder(&self) -> Result<PathBuf, String>;
    fn now(&self) -> Moment;
    fn tell(&self, told: Told);
    /// The person looks at this chat right now.
    fn in_front(&self, id: &str) -> bool;
    /// Sleeps for this long, or until the thread is unparked.
    fn pause(&self, time: Duration);
    /// Keeps the computer awake until the value is dropped.
    fn stay_awake(&self) -> Option<crate::keep_awake::Guard>;
}

/// Where a chat works.
pub(super) struct Place {
    pub dir: PathBuf,
    pub git: bool,
}

/// A message, as the page sends it.
pub(super) struct Message {
    /// `None` starts a chat.
    pub id: Option<String>,
    pub text: String,
    /// Only a new chat takes one.
    pub project: Option<Folder>,
    pub access: Access,
    pub keep_going: bool,
    /// Which program works in a new chat.
    pub works: Works,
}

pub(super) struct Desk {
    pub(super) around: Box<dyn Around>,
    inner: Mutex<Inner>,
    /// Two threads must not tell of one chat in the wrong order.
    telling: Mutex<()>,
    /// Nor write it down.
    saving: Mutex<()>,
    count: AtomicU64,
    /// Counts the changes of all rows. It outlives a sign-out, like the page.
    changes: AtomicU64,
}

#[derive(Default)]
pub(super) struct Inner {
    owner: Option<Account>,
    /// What the database has of them is here. It opens a moment after the app,
    /// and what could not be read is read again at the next look.
    loaded: bool,
    /// The latest first.
    chats: Vec<Chat>,
    own: OwnAgent,
}

pub(super) struct Chat {
    pub head: Head,
    /// `None` until somebody needs it. See [`Desk::load`].
    log: Option<Log>,
    pub work: Option<Work>,
    pub tries: Tries,
    /// The limit at which it stands.
    pub limit: Option<Limit>,
    /// The row as somebody got it last. See [`Desk::shown`].
    shown: Option<Row>,
    /// The number of the row that all pages were told of.
    told: u64,
    /// It could not be written down the last time, and says so.
    unsaved: bool,
}

/// Something goes on in a chat.
pub(super) struct Work {
    pub number: u64,
    /// Ends the program, or the wait.
    pub cancel: Option<Cancellation>,
    /// At a usage limit until its reset.
    pub waits: bool,
}

impl Chat {
    fn new(head: Head, log: Option<Log>) -> Self {
        Self {
            head,
            log,
            shown: None,
            told: 0,
            unsaved: false,
            work: None,
            tries: Tries::default(),
            limit: None,
        }
    }

    /// Everybody who changes a chat has loaded it first.
    pub fn log(&mut self) -> &mut Log {
        self.log.get_or_insert_default()
    }

    /// What stands in the chat and how it stands, to change both together.
    pub fn stand(&mut self, how: impl FnOnce(&mut Log) -> Standing) {
        let standing = how(self.log());
        self.head.row.stands(standing);
    }

    fn report(&self, name: &str, now: &Moment) -> Report {
        let row = &self.head.row;
        let items = self.log.as_ref().map_or(&[][..], Log::items);
        // A note without a button only tells something.
        let told = |item: &&Item| matches!(item, Item::Note { action: None, .. });
        let last = items.iter().rev().find(|item| !told(item));
        let asks = matches!(last, Some(Item::Agent { .. }));
        let (standing, line) = of_chat(row, asks, now.unix, now.utc_offset);
        let project = row.project.as_ref().map(|project| project.name.clone());
        Report {
            id: row.id.clone(),
            kind: RunKind::Chat,
            name: name.to_owned(),
            project: project.unwrap_or_default(),
            state: standing.state,
            line,
            since_ms: now.unix * 1_000,
            why: standing.why,
        }
    }

    /// It has a program at work, or is about to. One that waits for its limit
    /// has not.
    fn works(&self) -> bool {
        self.work.as_ref().is_some_and(|work| !work.waits)
    }

    fn allow(&mut self, access: Access, keep_going: bool) {
        // Without a folder there is nothing to change.
        self.head.row.access = match self.head.row.project {
            Some(_) => access,
            None => Access::Read,
        };
        self.head.row.keep_going = keep_going;
    }
}

impl Inner {
    /// What the person calls the agent.
    pub fn name(&self) -> String {
        match self.own.name.as_str() {
            "" => NAME.into(),
            name => name.into(),
        }
    }

    pub fn note(&self) -> &str {
        &self.own.note
    }

    pub fn owner(&self) -> Option<&Account> {
        self.owner.as_ref()
    }

    pub fn find(&mut self, id: &str) -> Option<&mut Chat> {
        self.chats.iter_mut().find(|chat| chat.head.row.id == id)
    }

    /// Whether one more chat may work.
    pub fn has_room(&self) -> bool {
        self.chats.iter().filter(|chat| chat.works()).count() < MOST_AT_ONCE
    }

    /// As many as the database keeps.
    fn drop_oldest(&mut self) {
        let most = crate::db::MOST_CHATS as usize;
        if self.chats.len() > most && self.chats.last().is_some_and(|chat| chat.work.is_none()) {
            self.chats.pop();
        }
    }

    /// The chat was touched, so it stands first.
    fn touch(&mut self, id: &str, now: &Moment) {
        if let Some(at) = self.chats.iter().position(|chat| chat.head.row.id == id) {
            self.chats[at].head.row.updated_at = now.iso.clone();
            self.chats[..=at].rotate_right(1);
        }
    }

    fn belongs_to(&self, who: &Account) -> bool {
        self.owner
            .as_ref()
            .is_some_and(|owner| owner.is(who) && owner.person() == who.person())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl Desk {
    pub fn new(around: impl Around) -> Arc<Self> {
        Arc::new(Self {
            around: Box::new(around),
            inner: Mutex::default(),
            telling: Mutex::default(),
            saving: Mutex::default(),
            count: AtomicU64::new(0),
            changes: AtomicU64::new(0),
        })
    }

    pub(super) fn inner(&self) -> MutexGuard<'_, Inner> {
        lock(&self.inner)
    }

    /// Does something with the chats of whoever is signed in.
    pub fn open<T>(
        &self,
        f: impl FnOnce(&mut Inner, &Moment) -> Result<T, String>,
    ) -> Result<T, String> {
        let who = self.around.who();
        self.follow(who.as_ref());
        let who = who.ok_or(SIGNED_OUT)?;
        let now = self.around.now();
        let mut inner = self.inner();
        if !inner.belongs_to(&who) {
            return Err(SIGNED_OUT.into());
        }
        f(&mut inner, &now)
    }

    /// The same for one chat, with everything that stands in it.
    fn open_chat<T>(
        &self,
        id: &str,
        f: impl FnOnce(&mut Chat, &Moment) -> Result<T, String>,
    ) -> Result<T, String> {
        self.load(id)?;
        self.open(|inner, now| f(inner.find(id).ok_or(GONE)?, now))
    }

    /// Reads what stands in a chat, unless that is known. A chat that cannot be
    /// read is left alone, or the next answer would replace all of it.
    fn load(&self, id: &str) -> Result<(), String> {
        let db = self.around.db();
        self.open(|inner, _| {
            let person = inner.owner.as_ref().map(|owner| owner.person().to_owned());
            let chat = inner.find(id).ok_or(GONE)?;
            if chat.log.is_none() {
                let kept = db.zip(person);
                let items = kept.and_then(|(db, person)| db.chat_items(&person, id).ok());
                chat.log = Some(Log::load(items.ok_or(NOT_READ)?));
            }
            Ok(())
        })
    }

    /// The row of a chat for whoever asks. It gets a new number when it is not
    /// the one that was given away last.
    fn shown(&self, chat: &mut Chat) -> Row {
        let row = &mut chat.head.row;
        if chat.shown.as_ref() != Some(row) {
            row.change = self.changes.fetch_add(1, Ordering::Relaxed) + 1;
            chat.shown = Some(row.clone());
        }
        row.clone()
    }

    /// Tells how all chats stand, after whatever is being told of one.
    pub fn tell_all(&self) {
        let _telling = lock(&self.telling);
        self.tell_again();
    }

    /// The same for somebody who asks while they are being told something.
    pub fn tell_again(&self) {
        let now = self.around.now();
        let reports = {
            let inner = self.inner();
            let name = inner.name();
            let report = |chat: &Chat| chat.report(&name, &now);
            inner.chats.iter().map(report).collect()
        };
        self.around.tell(Told::Chats(reports));
    }

    /// Makes sure that the chats here belong to `who`.
    pub fn follow(&self, who: Option<&Account>) {
        let same = {
            let mut inner = self.inner();
            let same = match who {
                Some(who) => inner.belongs_to(who),
                None => inner.owner.is_none(),
            };
            if same {
                inner.owner = who.cloned();
            }
            if same && (inner.loaded || who.is_none()) {
                return;
            }
            same
        };
        let db = self.around.db();
        if same && db.is_none() {
            return;
        }
        let renamed = who.is_some_and(|who| self.rename_owner(who, db.as_deref()));
        if !renamed {
            self.leave(Cut::SignedOut);
        }
        let read = who.is_some_and(|who| self.take_in(who, db.as_deref()));
        // Whoever hears it looks again.
        if read || !same {
            self.tell_all();
        }
    }

    /// The server can tell more about a person within their login. What goes on
    /// in the chats goes on. Returns whether that is what happened.
    fn rename_owner(&self, who: &Account, db: Option<&Db>) -> bool {
        let _saving = lock(&self.saving);
        let mut inner = self.inner();
        let Some(owner) = inner.owner.clone().filter(|owner| owner.is(who)) else {
            return false;
        };
        let moved = db.map(|db| db.move_chats(owner.person(), who.person()));
        if let Some(Err(error)) = moved {
            eprintln!("keebye: the chats did not move along: {error}");
        }
        inner.owner = Some(who.clone());
        true
    }

    /// Adds what the database has of `who` to what is known already. Returns
    /// whether all of it could be read.
    fn take_in(&self, who: &Account, db: Option<&Db>) -> bool {
        let kept = db.and_then(|db| db.chats(who.person()).ok());
        let own = db.and_then(|db| db.own_agent(who.person()).ok());
        let read = kept.is_some() && own.is_some();
        let mut cut_off = Vec::new();
        {
            let mut inner = self.inner();
            if inner.owner.is_some() && !inner.belongs_to(who) {
                return false;
            }
            inner.owner = Some(who.clone());
            inner.loaded = read;
            if let Some(own) = own {
                inner.own = own;
            }
            let name = inner.name();
            for mut head in kept.unwrap_or_default() {
                let id = head.row.id.clone();
                if inner.find(&id).is_some() {
                    continue;
                }
                let mut log = None;
                if head.was_cut_off() {
                    let items = db.and_then(|db| db.chat_items(who.person(), &id).ok());
                    let readable = items.is_some();
                    let reopened = reopen(&mut head, items.unwrap_or_default(), &name);
                    if readable {
                        log = Some(reopened);
                        cut_off.push(id);
                    }
                }
                inner.chats.push(Chat::new(head, log));
            }
            let at = |chat: &Chat| std::cmp::Reverse(chat.head.row.updated_at.clone());
            inner.chats.sort_by_key(at);
        }
        for id in cut_off {
            self.save(&id);
        }
        read
    }

    /// Ends all work, because the person signs out or Keebye closes. The chats
    /// stay in the database and nowhere else.
    pub fn leave(&self, cut: Cut) {
        let db = self.around.db();
        let _saving = lock(&self.saving);
        let mut left = std::mem::take(&mut *self.inner());
        let name = left.name();
        let mut ended = Vec::new();
        for chat in &mut left.chats {
            let Some(work) = chat.work.take() else {
                continue;
            };
            if let Some(cancel) = work.cancel {
                cancel.stop();
            }
            let cut = match cut {
                Cut::Closed if work.waits => Cut::ClosedWaiting,
                cut => cut,
            };
            chat.stand(|log| interrupted(log, &name, cut));
            ended.push(&*chat);
        }
        for chat in ended {
            if let Some((owner, db)) = left.owner.as_ref().zip(db.as_deref()) {
                chat.keep(owner, db);
            }
        }
    }

    /// Writes a chat down as it is now, or says in it that this was not possible.
    pub fn save(&self, id: &str) {
        let Some(db) = self.around.db() else {
            return;
        };
        let saving = lock(&self.saving);
        // A copy, so that nobody waits for the disk.
        let kept = {
            let mut inner = self.inner();
            let owner = inner.owner.clone();
            let copy = |chat: &mut Chat| Chat::new(chat.head.clone(), chat.log.clone());
            owner.zip(inner.find(id).map(copy))
        };
        let Some((owner, chat)) = kept else {
            return;
        };
        let saved = chat.keep(&owner, &db);
        drop(saving);
        if self.failed_to_save(id, !saved) {
            self.publish(id);
        }
    }

    /// Returns whether the chat has a note about it now. It gets one until it
    /// is saved again, and none during work, which ends with a save.
    fn failed_to_save(&self, id: &str, failed: bool) -> bool {
        let mut inner = self.inner();
        let Some(chat) = inner.find(id) else {
            return false;
        };
        if !failed {
            chat.unsaved = false;
        } else if !chat.works() && !std::mem::replace(&mut chat.unsaved, true) {
            chat.log().note(Tone::Problem, NOT_SAVED, None);
            return true;
        }
        false
    }

    /// Tells the page what is new in a chat, if anything is.
    /// Returns whether it was.
    pub fn publish(&self, id: &str) -> bool {
        let now = self.around.now();
        let _telling = lock(&self.telling);
        let told = {
            let mut inner = self.inner();
            let name = inner.name();
            let Some(chat) = inner.find(id) else {
                return false;
            };
            if chat.head.row.state == State::Working {
                if let Some(log) = &chat.log {
                    chat.head.row.line = Standing::working(log).line;
                }
            }
            let items = chat.log.as_mut().map(Log::take_changed);
            let items = items.unwrap_or_default();
            let row = self.shown(chat);
            if items.is_empty() && chat.told == row.change {
                return false;
            }
            chat.told = row.change;
            Told::Chat(Box::new(row), items, chat.report(&name, &now))
        };
        self.around.tell(told);
        true
    }

    /// The page can show it, and it survives a crash.
    pub fn publish_and_save(&self, id: &str) {
        self.publish(id);
        self.save(id);
    }

    // --- What the person does -------------------------------------------------

    pub fn rows(&self) -> Result<Vec<Row>, String> {
        self.open(|inner, _| {
            let rows = inner.chats.iter_mut().map(|chat| self.shown(chat));
            Ok(rows.collect())
        })
    }

    /// Where the chats of the person work, each folder once and the one used
    /// last first.
    pub fn folders(&self) -> Result<Vec<String>, String> {
        self.open(|inner, _| {
            let mut paths: Vec<String> = Vec::new();
            for project in inner
                .chats
                .iter()
                .filter_map(|c| c.head.row.project.as_ref())
            {
                if !paths.contains(&project.path) {
                    paths.push(project.path.clone());
                }
            }
            Ok(paths)
        })
    }

    /// A chat to look at. Once the person has `seen` it, nothing in it is new
    /// any more.
    pub fn chat(&self, id: &str, seen: bool) -> Result<(Row, Vec<Item>), String> {
        let (news, chat) = self.open_chat(id, |chat, _| {
            let news = seen && !std::mem::replace(&mut chat.head.row.seen, true);
            if seen && chat.head.row.state == State::Ready {
                chat.head.row.state = State::Resting;
            }
            let items = chat.log().items().to_vec();
            Ok((news, (self.shown(chat), items)))
        })?;
        if news {
            self.publish_and_save(id);
        }
        Ok(chat)
    }

    /// The person writes. `None` as the ID starts a chat.
    pub fn send(self: &Arc<Self>, message: Message) -> Result<(Row, Vec<Item>), String> {
        let text = message.text.trim().replace('\0', "");
        if text.is_empty() {
            return Err(EMPTY.into());
        }
        if text.chars().count() > MOST_MESSAGE {
            return Err(LONG.into());
        }
        let (access, keep_going) = (message.access, message.keep_going);
        let (id, new) = match message.id {
            Some(id) => {
                self.load(&id)?;
                (id, None)
            }
            None => {
                let id = format!("{PREFIX}{}", uuid::Uuid::new_v4());
                let row = Row {
                    id: id.clone(),
                    title: title(&text),
                    project: message.project,
                    works: message.works,
                    access: Access::Read,
                    state: State::Resting,
                    line: String::new(),
                    updated_at: String::new(),
                    keep_going: false,
                    retry_at: None,
                    seen: true,
                    change: 0,
                };
                let head = Head {
                    row,
                    session: None,
                    told: None,
                };
                (id, Some(Chat::new(head, Some(Log::default()))))
            }
        };
        let is_new = new.is_some();
        self.begin(&id, Start::Message, |inner, now| {
            if let Some(chat) = new {
                inner.chats.insert(0, chat);
                inner.drop_oldest();
            }
            let chat = inner.find(&id).ok_or(GONE)?;
            chat.allow(access, keep_going);
            // Something new, so it may run into a limit again.
            (chat.tries, chat.limit) = (Tries::default(), None);
            chat.log().you(&text, &now.iso);
            Ok(())
        })?;
        if is_new {
            self.tell_all();
        }
        self.open_chat(&id, |chat, _| {
            let items = chat.log().items().to_vec();
            Ok((self.shown(chat), items))
        })
    }

    /// Starts to look after a chat that is loaded. `first` comes right before,
    /// once nothing speaks against it. A wait for a limit ends with it.
    fn begin(
        self: &Arc<Self>,
        id: &str,
        start: Start,
        first: impl FnOnce(&mut Inner, &Moment) -> Result<(), String>,
    ) -> Result<Row, String> {
        let number = self.count.fetch_add(1, Ordering::Relaxed) + 1;
        let waits = matches!(start, Start::Wait(_));
        let (row, owner, waited) = self.open(|inner, now| {
            let owner = inner.owner.clone().ok_or(SIGNED_OUT)?;
            if inner.find(id).is_some_and(|chat| chat.works()) {
                return Err(BUSY.to_owned());
            }
            if !waits && !inner.has_room() {
                return Err(TOO_MANY.into());
            }
            first(inner, now)?;
            let chat = inner.find(id).ok_or(GONE)?;
            let waited = chat.work.replace(Work {
                number,
                cancel: None,
                waits,
            });
            chat.head.row.seen = true;
            if !waits {
                chat.log().retire_actions();
                chat.log().think();
                chat.stand(|log| Standing::working(log));
            }
            inner.touch(id, now);
            let row = inner.find(id).map(|chat| self.shown(chat));
            Ok((row.ok_or(GONE)?, owner, waited))
        })?;
        if let Some(cancel) = waited.and_then(|work| work.cancel) {
            cancel.stop();
        }
        self.publish_and_save(id);
        let ticket = Ticket {
            desk: self.clone(),
            id: id.to_owned(),
            number,
            owner,
        };
        let spawned = std::thread::Builder::new()
            .name("keebye-chat".into())
            .spawn(move || ticket.run(start));
        if spawned.is_err() {
            self.finish(id, number, &End::NotStarted(NO_THREAD.into()), None);
        }
        Ok(row)
    }

    /// The work with this number is over. `next` says what happens at a limit.
    pub fn finish(&self, id: &str, number: u64, end: &End, next: Option<Next>) {
        let who = self.around.who();
        let now = self.around.now();
        let in_front = self.around.in_front(id);
        let others = |works: Works| self.around.program(works.other()).is_some();
        // Only a limit offers the other program, and looking for it takes time.
        let works = self.inner().find(id).map(|chat| chat.head.row.works);
        let other = matches!(end, End::Limit(_)) && works.is_some_and(others);
        {
            let mut inner = self.inner();
            if !inner
                .owner()
                .zip(who.as_ref())
                .is_some_and(|(a, b)| a.is(b))
            {
                // Signing out ends the work in its own way.
                return;
            }
            let name = inner.name();
            let Some(chat) = inner.find(id) else {
                return;
            };
            if chat.work.as_ref().map(|work| work.number) != Some(number) {
                return;
            }
            chat.work = None;
            chat.limit = match end {
                End::Limit(limit) => Some(limit.clone()),
                _ => None,
            };
            if *end == End::Answered {
                chat.tries = Tries::default();
            }
            let who = Who {
                works: chat.head.row.works,
                name: &name,
                other,
            };
            chat.stand(|log| after(log, end, next, who, &now));
            chat.head.row.seen = in_front;
            if in_front && chat.head.row.state == State::Ready {
                chat.head.row.state = State::Resting;
            }
            inner.touch(id, &now);
        }
        self.publish_and_save(id);
    }

    /// Ends the work in a chat because the person wants that.
    pub fn stop(&self, id: &str) -> Result<Row, String> {
        let name = self.open(|inner, _| Ok(inner.name()))?;
        let (row, work) = self.open_chat(id, |chat, _| {
            let work = chat.work.take();
            if work.is_some() {
                chat.stand(|log| standing::stopped(log, &name));
            }
            Ok((self.shown(chat), work))
        })?;
        if let Some(work) = work {
            if let Some(cancel) = work.cancel {
                cancel.stop();
            }
            self.publish_and_save(id);
        }
        Ok(row)
    }

    /// The last message again, with the other program when `works` names it.
    pub fn retry(self: &Arc<Self>, id: &str, works: Option<Works>) -> Result<Row, String> {
        let (other, at_limit) = self.open_chat(id, |chat, _| {
            let asked = |item: &Item| matches!(item, Item::You { .. });
            if !chat.log().items().iter().any(asked) {
                return Err(NOTHING_TO_REPEAT.into());
            }
            let other = works.filter(|works| *works != chat.head.row.works);
            Ok((other, chat.limit.is_some()))
        })?;
        let start = match other {
            // Its own conversation has the message already.
            None if at_limit => Start::GoOn,
            _ => Start::Message,
        };
        self.begin(id, start, |inner, _| {
            let chat = inner.find(id).ok_or(GONE)?;
            if let Some(works) = other {
                chat.head.row.works = works;
                // The other program knows nothing of this conversation.
                (chat.head.session, chat.head.told) = (None, None);
            }
            // The person has a hand in it again.
            (chat.tries, chat.limit) = (Tries::default(), None);
            Ok(())
        })
    }

    /// What counts from the next message on. Waiting for a limit begins or ends
    /// at once. `more` says whether the chat may be let do more than now. Less
    /// is always possible.
    pub fn options(
        self: &Arc<Self>,
        id: &str,
        access: Access,
        keep_going: bool,
        more: Result<(), String>,
    ) -> Result<Row, String> {
        let (name, works) = self.open(|inner, _| {
            let works = inner.find(id).ok_or(GONE)?.head.row.works;
            Ok((inner.name(), works))
        })?;
        let other = self.around.program(works.other()).is_some();
        let (row, waited, until) = self.open_chat(id, |chat, now| {
            let row = &chat.head.row;
            let turned = row.keep_going != keep_going;
            if turned && keep_going || access == Access::Edit && row.access == Access::Read {
                more?;
            }
            chat.allow(access, keep_going);
            let (mut waited, mut until) = (None, None);
            let waits = chat.work.as_ref().is_some_and(|work| work.waits);
            if turned && !keep_going && waits {
                waited = chat.work.take();
                chat.wait_or_stop(None, &name, other, now);
            }
            if turned && keep_going && chat.work.is_none() && chat.head.row.state == State::Limit {
                // The person has a hand in it, so earlier tries do not count.
                chat.tries = Tries::default();
                let next = chat.next_try(now, false);
                chat.wait_or_stop(Some(next), &name, other, now);
                if let Next::WaitUntil(at) = next {
                    until = Some(at);
                }
            }
            Ok((self.shown(chat), waited, until))
        })?;
        if let Some(cancel) = waited.and_then(|work| work.cancel) {
            cancel.stop();
        }
        self.publish_and_save(id);
        match until {
            Some(until) => self.begin(id, Start::Wait(until), |_, _| Ok(())),
            None => Ok(row),
        }
    }

    pub fn rename(&self, id: &str, called: &str) -> Result<Row, String> {
        let called = title(called);
        self.load(id)?;
        let row = self.open(|inner, now| {
            // Whoever names a chat wants to keep it, so it is not the next to go.
            inner.touch(id, now);
            let chat = inner.find(id).ok_or(GONE)?;
            chat.head.row.title = called;
            Ok(self.shown(chat))
        })?;
        self.publish_and_save(id);
        Ok(row)
    }

    /// Deletes a chat for good. The program's own files about it stay.
    pub fn delete(&self, id: &str) -> Result<(), String> {
        let db = self.around.db();
        // Out of the list first. After that nobody writes it down again.
        let (person, mut chat) = self.open(|inner, _| {
            let person = inner.owner.as_ref().map(|owner| owner.person().to_owned());
            let is_it = |chat: &Chat| chat.head.row.id == id;
            let at = inner.chats.iter().position(is_it).ok_or(GONE)?;
            Ok((person.ok_or(SIGNED_OUT)?, inner.chats.remove(at)))
        })?;
        if let Some(cancel) = chat.work.take().and_then(|work| work.cancel) {
            cancel.stop();
        }
        let gone = {
            let _saving = lock(&self.saving);
            db.map_or(Ok(()), |db| db.remove_chat(&person, id))
        };
        if gone.is_err() {
            let mut inner = self.inner();
            let same = |owner: &Account| owner.person() == person;
            if inner.owner.as_ref().is_some_and(same) {
                chat.head.row.stands(Standing::default());
                inner.chats.push(chat);
            }
        }
        self.tell_all();
        gone.map_err(|_| NOT_DELETED.into())
    }

    pub fn own(&self) -> Result<OwnAgent, String> {
        let kept = self.around.db().is_some();
        self.open(|inner, _| match kept && !inner.loaded {
            true => Err(NOT_KEPT.into()),
            false => Ok(inner.own.clone()),
        })
    }

    /// Changes how the person wants Kee. Where nothing can be kept it counts
    /// until Keebye closes, and the answer is the reason.
    pub fn set_own(&self, change: impl FnOnce(&mut OwnAgent)) -> Result<OwnAgent, String> {
        let (db, unkept) = (self.around.db(), self.around.unkept());
        let own = self.open(|inner, _| {
            if db.is_some() && !inner.loaded {
                // It would replace what nobody has read.
                return Err(NOT_KEPT.into());
            }
            let mut own = inner.own.clone();
            change(&mut own);
            if let Some((db, owner)) = db.zip(inner.owner()) {
                let kept = db.save_own_agent(owner.person(), &own);
                kept.map_err(|_| NOT_KEPT)?;
            } else if unkept.is_none() {
                return Err(NOT_KEPT.into());
            }
            inner.own = own.clone();
            Ok(own)
        })?;
        // The list and the notices call it by its new name.
        self.tell_all();
        unkept.map_or(Ok(own), Err)
    }

    /// Chats that work or wait, for whoever wants to end Keebye.
    pub fn at_work(&self) -> usize {
        let inner = self.inner();
        let busy = |chat: &&Chat| chat.work.is_some();
        inner.chats.iter().filter(busy).count()
    }
}

impl Chat {
    /// Returns whether everything in it is written down.
    fn keep(&self, owner: &Account, db: &Db) -> bool {
        let Some(log) = &self.log else {
            return true;
        };
        let kept = db.save_chat(owner.person(), &self.head, log.items());
        if let Err(error) = &kept {
            eprintln!("keebye: a chat was not written down: {error}");
        }
        kept.is_ok()
    }

    /// What to do at the limit where the chat stands. After a restart nobody
    /// knows any more when that one resets.
    pub fn next_try(&mut self, now: &Moment, progress: bool) -> Next {
        let unknown = || Limit {
            kind: keebye_core::autonomy::LimitKind::Account,
            resets_at: None,
        };
        let limit = self.limit.get_or_insert_with(unknown).clone();
        self.tries.next(&limit, now.unix, progress)
    }

    /// Says at a limit what happens next.
    pub fn wait_or_stop(&mut self, next: Option<Next>, name: &str, other: bool, now: &Moment) {
        let Some(limit) = self.limit.clone() else {
            return;
        };
        let who = Who {
            works: self.head.row.works,
            name,
            other,
        };
        let end = End::Limit(limit);
        self.stand(|log| after(log, &end, next, who, now));
        if let Some(Next::WaitUntil(until)) = next {
            self.head.row.retry_at = Some(super::iso(until));
        }
    }
}
