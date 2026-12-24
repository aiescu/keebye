//! The runs of the Factory, in the same file as the history. Each belongs to
//! the account that opened it, and goes when that account does.

use anyhow::{Context, Result};
use keebye_core::crew::CrewId;
use keebye_core::run_record::Record;
use rusqlite::Connection;
use sha2::{Digest, Sha256};

use super::{now_ms, rebuild, tidy_log, Db};

/// Runs kept for an account. The ones not touched for longest go first.
const MOST_RUNS: i64 = 40;

/// The tables of schema version 3.
pub(super) const TABLES: &str = "
    CREATE TABLE IF NOT EXISTS factory_runs (
        id      TEXT PRIMARY KEY,
        account TEXT NOT NULL,
        last_at INTEGER NOT NULL,
        record  TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS idx_factory_runs_account
        ON factory_runs(account, last_at DESC);
    CREATE TABLE IF NOT EXISTS factory_crew (
        account TEXT NOT NULL,
        crew    TEXT NOT NULL,
        name    TEXT NOT NULL,
        note    TEXT NOT NULL,
        PRIMARY KEY (account, crew)
    );";

/// What a person changed about a crew member. Empty where they did not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnCrew {
    pub name: String,
    pub note: String,
}

fn key(id: CrewId) -> String {
    let id = serde_json::to_value(id).unwrap_or_default();
    id.as_str().unwrap_or_default().to_owned()
}

/// Whose a row is. An account is known by its email address, which has no place
/// in a file that the person may leave without encryption.
pub(super) fn owner(account: &str) -> String {
    format!("{:x}", Sha256::digest(account))
}

impl Db {
    /// Keeps a run, in place of what was kept of it before.
    pub fn save_run(&self, account: &str, record: &Record) -> Result<()> {
        let account = &owner(account);
        let text = serde_json::to_string(record).context("write a run")?;
        let mut conn = self.lock();
        let all = conn.transaction()?;
        // An ID of another account's run is left alone.
        all.execute(
            "INSERT INTO factory_runs (id, account, last_at, record) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET last_at = ?3, record = ?4 WHERE account = ?2",
            rusqlite::params![record.id, account, record.last_at, text],
        )?;
        all.execute(
            "DELETE FROM factory_runs WHERE account = ?1 AND id NOT IN
               (SELECT id FROM factory_runs WHERE account = ?1
                ORDER BY last_at DESC, id LIMIT ?2)",
            rusqlite::params![account, MOST_RUNS],
        )?;
        all.commit()?;
        Ok(())
    }

    /// The runs of an account, the latest first. One that a newer version of
    /// Keebye wrote differently is left out.
    pub fn runs(&self, account: &str) -> Result<Vec<Record>> {
        let account = &owner(account);
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT record FROM factory_runs
             WHERE account = ?1 AND last_at >= ?2 ORDER BY last_at DESC, id",
        )?;
        let texts = stmt
            .query_map(
                rusqlite::params![account, now_ms() - super::RETENTION_MS],
                |row| row.get::<_, String>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let read = |text: &String| serde_json::from_str(text).ok();
        Ok(texts.iter().filter_map(read).collect())
    }

    /// Forgets these runs of an account.
    pub fn remove_runs(&self, account: &str, ids: &[String]) -> Result<()> {
        let account = &owner(account);
        let mut conn = self.lock();
        let all = conn.transaction()?;
        let mut gone = 0;
        for id in ids {
            gone += all.execute(
                "DELETE FROM factory_runs WHERE account = ?1 AND id = ?2",
                [account, id],
            )?;
        }
        all.commit()?;
        self.tidy(&conn, gone);
        Ok(())
    }

    /// Forgets every run of an account.
    pub fn forget_runs(&self, account: &str) -> Result<()> {
        let account = &owner(account);
        self.forget("DELETE FROM factory_runs WHERE account = ?1", &[&account])
    }

    /// The person's own name and notes for a crew member.
    pub fn own_crew(&self, account: &str, id: CrewId) -> Result<OwnCrew> {
        let account = &owner(account);
        let conn = self.lock();
        let mut stmt =
            conn.prepare("SELECT name, note FROM factory_crew WHERE account = ?1 AND crew = ?2")?;
        let mut rows = stmt.query_map([account, &key(id)], |row| {
            Ok(OwnCrew {
                name: row.get(0)?,
                note: row.get(1)?,
            })
        })?;
        Ok(rows.next().transpose()?.unwrap_or_default())
    }

    pub fn save_own_crew(&self, account: &str, id: CrewId, own: &OwnCrew) -> Result<()> {
        let account = &owner(account);
        // Nothing of the words before stays in the file.
        self.forget(
            "DELETE FROM factory_crew WHERE account = ?1 AND crew = ?2",
            &[&account, &key(id)],
        )?;
        if *own != OwnCrew::default() {
            self.lock().execute(
                "INSERT INTO factory_crew (account, crew, name, note) VALUES (?1, ?2, ?3, ?4)",
                [account, &key(id), &own.name, &own.note],
            )?;
        }
        Ok(())
    }

    /// Forgets runs that nobody has touched for as long as the history lasts.
    pub(super) fn prune_runs(&self) -> Result<()> {
        self.forget(
            "DELETE FROM factory_runs WHERE last_at < ?1",
            &[&(now_ms() - super::RETENTION_MS)],
        )
    }

    pub(super) fn forget(&self, delete: &str, which: &[&dyn rusqlite::ToSql]) -> Result<()> {
        let conn = self.lock();
        let gone = conn.execute(delete, which)?;
        self.tidy(&conn, gone);
        Ok(())
    }

    /// Leaves nothing of what was deleted in the files.
    pub(super) fn tidy(&self, conn: &Connection, gone: usize) {
        if gone > 0 {
            if !self.keyed {
                rebuild(conn);
            }
            tidy_log(conn);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{mem_db, readable_copies, tmp_db, KEY, MARKER};
    use super::super::{apply_key, decrypt_in_place, encrypt_in_place, RETENTION_MS};
    use super::*;
    use keebye_core::autonomy::{Agent, Plan};
    use keebye_core::crew::{Access, CrewId};
    use keebye_core::run_record::State;

    fn run(id: &str, last_at: i64) -> Record {
        Record {
            id: id.into(),
            crew: Some(CrewId::Planner),
            agent: Agent::Claude,
            access: Access::Read,
            project: "/code/site".into(),
            project_name: "site".into(),
            conversation: None,
            began: true,
            prompt: Some(MARKER.into()),
            plan: Plan::default(),
            limits: None,
            used: 0,
            sent: 0,
            state: State::Working,
            journal: Vec::new(),
            opened_at: last_at,
            last_at,
        }
    }

    fn ids(db: &Db, account: &str) -> Vec<String> {
        let runs = db.runs(account).unwrap();
        runs.into_iter().map(|run| run.id).collect()
    }

    #[test]
    fn a_run_is_kept_once_with_its_latest_state() {
        let db = mem_db();
        let now = now_ms();
        db.save_run("me", &run("a", now - 5)).unwrap();
        db.save_run("me", &run("b", now - 3)).unwrap();
        let later = Record {
            state: State::Finished,
            ..run("a", now)
        };
        db.save_run("me", &later).unwrap();
        assert_eq!(ids(&db, "me"), ["a", "b"]);
        assert_eq!(db.runs("me").unwrap()[0], later);
    }

    #[test]
    fn a_run_belongs_to_the_account_that_opened_it() {
        let db = mem_db();
        let now = now_ms();
        db.save_run("me", &run("a", now)).unwrap();
        db.save_run("other", &run("b", now)).unwrap();
        // Not even its ID gives another account a hand in it.
        let taken = Record {
            state: State::Ended,
            ..run("a", now + 1)
        };
        db.save_run("other", &taken).unwrap();
        db.remove_runs("other", &["a".into()]).unwrap();
        assert_eq!(db.runs("me").unwrap(), [run("a", now)]);
        assert_eq!(ids(&db, "other"), ["b"]);
        assert!(ids(&db, "").is_empty());
        db.forget_runs("me").unwrap();
        assert!(ids(&db, "me").is_empty());
        assert_eq!(ids(&db, "other"), ["b"]);
    }

    /// The file is only encrypted while the person wants that.
    #[test]
    fn the_email_address_of_an_account_is_not_in_the_file() {
        let db = mem_db();
        let (me, own) = ("me@example.com", OwnCrew::default());
        db.save_run(me, &run("a", now_ms())).unwrap();
        let named = OwnCrew {
            name: "Owl".into(),
            ..own
        };
        db.save_own_crew(me, CrewId::Reader, &named).unwrap();
        assert_eq!(ids(&db, me), ["a"]);
        assert_eq!(db.own_crew(me, CrewId::Reader).unwrap(), named);
        for table in ["factory_runs", "factory_crew"] {
            let query = format!("SELECT account FROM {table}");
            let conn = db.lock();
            let account: String = conn.query_row(&query, [], |row| row.get(0)).unwrap();
            assert!(!account.contains("me") && !account.contains('@'));
        }
    }

    #[test]
    fn one_run_or_all_can_be_forgotten() {
        let db = mem_db();
        let now = now_ms();
        for id in ["a", "b", "c"] {
            db.save_run("me", &run(id, now)).unwrap();
        }
        db.remove_runs("me", &["b".into(), "unknown".into()])
            .unwrap();
        assert_eq!(ids(&db, "me"), ["a", "c"]);
        db.remove_runs("me", &["a".into(), "c".into()]).unwrap();
        assert!(ids(&db, "me").is_empty());
    }

    #[test]
    fn a_persons_own_words_for_the_crew_belong_to_their_account() {
        let db = mem_db();
        let own = |name: &str, note: &str| OwnCrew {
            name: name.into(),
            note: note.into(),
        };
        let reader = |account| db.own_crew(account, CrewId::Reader).unwrap();
        assert_eq!(reader("me"), OwnCrew::default());
        for (account, name) in [("me", "Owl"), ("me", "Old owl"), ("other", "Hawk")] {
            db.save_own_crew(account, CrewId::Reader, &own(name, "Look twice."))
                .unwrap();
        }
        assert_eq!(reader("me"), own("Old owl", "Look twice."));
        assert_eq!(reader("other").name, "Hawk");
        assert_eq!(
            db.own_crew("me", CrewId::Writer).unwrap(),
            OwnCrew::default()
        );
        db.save_own_crew("other", CrewId::Reader, &OwnCrew::default())
            .unwrap();
        assert_eq!(reader("other"), OwnCrew::default());
        db.save_run("me", &run("a", now_ms())).unwrap();
        db.remove_runs("me", &["a".into()]).unwrap();
        assert_eq!(reader("me").name, "Old owl");
        db.forget_runs("me").unwrap();
        assert_eq!(reader("me").name, "Old owl");
    }

    #[test]
    fn only_the_latest_runs_are_kept_and_none_for_longer_than_the_history() {
        let db = mem_db();
        let now = now_ms();
        for n in 0..MOST_RUNS + 5 {
            db.save_run("me", &run(&format!("run {n:02}"), now + n))
                .unwrap();
        }
        let kept = ids(&db, "me");
        assert_eq!(kept.len() as i64, MOST_RUNS);
        assert_eq!(kept.last().unwrap(), "run 05");
        let db = mem_db();
        db.save_run("me", &run("old", now - RETENTION_MS - 1000))
            .unwrap();
        db.save_run("me", &run("new", now)).unwrap();
        assert_eq!(ids(&db, "me"), ["new"]);
        db.prune_runs().unwrap();
        let count = "SELECT COUNT(*) FROM factory_runs";
        let left: i64 = db.lock().query_row(count, [], |row| row.get(0)).unwrap();
        assert_eq!(left, 1);
    }

    #[test]
    fn a_run_that_cannot_be_read_hides_no_other() {
        let db = mem_db();
        db.save_run("me", &run("a", now_ms())).unwrap();
        let strange = r#"{"id":"b","state":"dreaming"}"#;
        db.lock()
            .execute(
                "INSERT INTO factory_runs VALUES ('b', 'me', ?1, ?2)",
                rusqlite::params![now_ms(), strange],
            )
            .unwrap();
        assert_eq!(ids(&db, "me"), ["a"]);
    }

    /// The database of the version before this one, with a dictation in it.
    #[test]
    fn a_history_of_version_two_gets_a_place_for_runs() {
        for key in [None, Some(KEY)] {
            let path = tmp_db(if key.is_some() {
                "runs_v2_locked"
            } else {
                "runs_v2_open"
            });
            {
                let conn = Connection::open(&path).unwrap();
                if let Some(key) = key {
                    apply_key(&conn, key).unwrap();
                }
                conn.execute_batch(
                    "CREATE TABLE dictations (
                        id INTEGER PRIMARY KEY, created_at INTEGER NOT NULL, text TEXT NOT NULL,
                        engine TEXT NOT NULL, language TEXT NOT NULL,
                        translated INTEGER NOT NULL DEFAULT 0, target_bundle TEXT,
                        char_count INTEGER NOT NULL DEFAULT 0,
                        capture_samples INTEGER, spoken_word_count INTEGER);
                     PRAGMA user_version = 2;",
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO dictations (created_at, text, engine, language)
                     VALUES (?1, 'kept words', 'native', 'en')",
                    [now_ms()],
                )
                .unwrap();
            }
            let db = Db::open_keyed(&path, key).unwrap();
            assert_eq!(db.latest().unwrap().unwrap().text, "kept words");
            assert!(ids(&db, "me").is_empty());
            db.save_run("me", &run("a", now_ms())).unwrap();
            drop(db);
            let db = Db::open_keyed(&path, key).unwrap();
            assert_eq!(ids(&db, "me"), ["a"]);
        }
    }

    #[test]
    fn runs_survive_locking_and_unlocking_and_are_not_readable_while_locked() {
        let path = tmp_db("runs_locked");
        let db = Db::open(&path).unwrap();
        db.save_run("me", &run("a", now_ms())).unwrap();
        drop(db);
        encrypt_in_place(&path, KEY).unwrap();
        let db = Db::open_keyed(&path, Some(KEY)).unwrap();
        assert_eq!(ids(&db, "me"), ["a"]);
        db.save_run("me", &run("b", now_ms() + 1)).unwrap();
        assert_eq!(readable_copies(&path), 0);
        drop(db);
        decrypt_in_place(&path, KEY).unwrap();
        assert_eq!(ids(&Db::open(&path).unwrap(), "me"), ["b", "a"]);
    }

    #[test]
    fn a_forgotten_run_is_gone_from_an_unlocked_file() {
        let path = tmp_db("runs_forgotten");
        let db = Db::open(&path).unwrap();
        db.save_run("me", &run("a", now_ms())).unwrap();
        db.save_run("me", &run("b", now_ms())).unwrap();
        assert!(readable_copies(&path) > 0);
        db.remove_runs("me", &["a".into(), "b".into()]).unwrap();
        assert_eq!(readable_copies(&path), 0);
    }
}
