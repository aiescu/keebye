//! Writes runs down, in the order in which they changed and away from the
//! terminals: a write can wait for the disk, and a key must not.

use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use keebye_core::owner::Account;
use keebye_core::run_record::Record;

use crate::db::Db;

/// How long quitting and the list wait for what is still being written.
const PATIENCE: Duration = Duration::from_secs(2);

/// What a recorder has to ask for anew every time. The account can change, and
/// the database can be locked.
pub(crate) trait Surroundings: Send + 'static {
    fn who(&self) -> Option<Account>;
    fn db(&self) -> Option<Arc<Db>>;
}

enum Job {
    /// The account that opened the run, and the run.
    Keep(Account, Box<Record>),
    Forget(Account, String),
    /// Everything of the account with this name.
    Leave(String),
    /// Everything before it is done.
    Tell(Sender<()>),
}

pub(crate) struct Recorder(Mutex<Sender<Job>>);

impl Recorder {
    pub fn new(around: impl Surroundings) -> Self {
        let (jobs, to_do) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("keebye-runs".into())
            .spawn(move || {
                for job in to_do {
                    carry_out(job, &around);
                }
            });
        if let Err(error) = thread {
            eprintln!("keebye: runs are not kept: {error}");
        }
        Self(Mutex::new(jobs))
    }

    /// Keeps a run of `owner`, while that one is signed in.
    pub fn keep(&self, owner: &Account, record: Record) {
        self.give(Job::Keep(owner.clone(), Box::new(record.fit())));
    }

    /// The person closed the run.
    pub fn forget(&self, owner: &Account, id: &str) {
        self.give(Job::Forget(owner.clone(), id.into()));
    }

    /// The person signed out, and what they had in the Factory goes with them.
    /// It waits its turn, so that nothing written before comes after it.
    pub fn leave(&self, account: String) {
        self.give(Job::Leave(account));
    }

    /// Waits until everything so far is written, but not forever.
    pub fn settle(&self) {
        let (done, wait) = mpsc::channel();
        self.give(Job::Tell(done));
        let _ = wait.recv_timeout(PATIENCE);
    }

    fn give(&self, job: Job) {
        let jobs = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let _ = jobs.send(job);
    }
}

fn carry_out(job: Job, around: &impl Surroundings) {
    // The server can have told more about the person since the run was opened.
    let known = |owner: &Account| around.who().filter(|now| owner.is(now));
    let written = match job {
        Job::Keep(owner, record) => {
            // Somebody who has signed out leaves nothing behind.
            let Some(now) = known(&owner) else {
                return;
            };
            around.db().map(|db| {
                if now.person() != owner.person() {
                    db.remove_runs(owner.person(), std::slice::from_ref(&record.id))?;
                }
                db.save_run(now.person(), &record)
            })
        }
        Job::Forget(owner, id) => {
            let now = known(&owner).unwrap_or(owner);
            around.db().map(|db| db.remove_runs(now.person(), &[id]))
        }
        Job::Leave(account) => around.db().map(|db| db.forget_runs(&account)),
        Job::Tell(done) => {
            let _ = done.send(());
            return;
        }
    };
    if let Some(Err(error)) = written {
        eprintln!("keebye: a run was not written down: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::mem_db;
    use crate::factory_runs::tests::record;
    use keebye_core::run_record::State;

    /// An account that a test signs in and out.
    #[derive(Clone)]
    struct Desk {
        db: Arc<Db>,
        who: Arc<Mutex<Option<Account>>>,
    }

    fn person(name: &str) -> Account {
        Account::new(name.into(), None)
    }

    impl Desk {
        fn new(who: &str) -> Self {
            Self {
                db: Arc::new(mem_db()),
                who: Arc::new(Mutex::new(Some(person(who)))),
            }
        }

        fn sign_in(&self, who: Option<Account>) {
            *self.who.lock().unwrap() = who;
        }
    }

    impl Surroundings for Desk {
        fn who(&self) -> Option<Account> {
            self.who.lock().unwrap().clone()
        }

        fn db(&self) -> Option<Arc<Db>> {
            Some(self.db.clone())
        }
    }

    #[test]
    fn runs_are_written_in_the_order_they_changed() {
        let desk = Desk::new("me");
        let recorder = Recorder::new(desk.clone());
        for state in [State::Working, State::NeedsYou, State::Finished] {
            recorder.keep(
                &person("me"),
                Record {
                    state,
                    ..record("a")
                },
            );
        }
        recorder.keep(&person("me"), record("b"));
        recorder.forget(&person("me"), "b");
        recorder.settle();
        let runs = desk.db.runs("me").unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].state, State::Finished);
    }

    /// A terminal can still be open when its account signs out.
    #[test]
    fn nothing_is_written_for_an_account_that_is_not_signed_in() {
        let desk = Desk::new("me");
        let recorder = Recorder::new(desk.clone());
        for who in [None, Some(person("other"))] {
            desk.sign_in(who);
            recorder.keep(&person("me"), record("a"));
            recorder.settle();
            assert!(desk.db.runs("me").unwrap().is_empty());
            assert!(desk.db.runs("other").unwrap().is_empty());
        }
    }

    #[test]
    fn signing_out_takes_the_runs_along_and_none_comes_back() {
        let desk = Desk::new("me");
        let recorder = Recorder::new(desk.clone());
        recorder.keep(&person("me"), record("a"));
        desk.db.save_run("other", &record("b")).unwrap();
        recorder.settle();
        desk.sign_in(None);
        recorder.leave("me".into());
        recorder.keep(&person("me"), record("a"));
        recorder.settle();
        assert!(desk.db.runs("me").unwrap().is_empty());
        assert_eq!(desk.db.runs("other").unwrap().len(), 1);
    }

    /// Right after a login only the e-mail address may be known.
    #[test]
    fn a_run_follows_its_person_to_a_better_name() {
        let desk = Desk::new("me@example.com");
        let recorder = Recorder::new(desk.clone());
        let early = Account::new("me@example.com".into(), Some(7));
        desk.sign_in(Some(early.clone()));
        recorder.keep(&early, record("a"));
        recorder.settle();
        desk.sign_in(Some(Account::new("user-1".into(), Some(7))));
        recorder.keep(&early, record("a"));
        recorder.settle();
        assert!(desk.db.runs("me@example.com").unwrap().is_empty());
        assert_eq!(desk.db.runs("user-1").unwrap().len(), 1);
        recorder.forget(&early, "a");
        recorder.settle();
        assert!(desk.db.runs("user-1").unwrap().is_empty());
    }
}
