//! The chats with Kee, in the same file as the history. Each belongs to the
//! account that wrote it, and signing out hides them. One goes when the person
//! deletes it, or when it is the oldest of more than [`MOST_CHATS`].

use anyhow::{Context, Result};
use keebye_core::chat::record::Head;
use keebye_core::chat::{Item, Works};

use super::runs::owner;
use super::{now_ms, Db};

/// Chats kept for an account. The ones not touched for longest go first.
pub const MOST_CHATS: i64 = 100;

/// The tables of schema version 4.
pub(super) const TABLES: &str = "
    CREATE TABLE IF NOT EXISTS agent_chats (
        id      TEXT PRIMARY KEY,
        account TEXT NOT NULL,
        last_at INTEGER NOT NULL,
        head    TEXT NOT NULL,
        items   TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS idx_agent_chats_account
        ON agent_chats(account, last_at DESC);
    CREATE TABLE IF NOT EXISTS agent_setup (
        account TEXT PRIMARY KEY,
        name    TEXT NOT NULL,
        note    TEXT NOT NULL,
        works   TEXT
    );";

/// Version 3 had five helpers, each with a name and notes of the person. Kee
/// goes on as the first of them, the Lookout. The words for the other four go.
pub(super) fn take_over_from_the_crew(conn: &rusqlite::Connection) -> Result<()> {
    let crew = "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'factory_crew'";
    if !conn.prepare(crew)?.exists([])? {
        return Ok(());
    }
    conn.execute_batch(
        "INSERT OR IGNORE INTO agent_setup (account, name, note)
             SELECT account, name, note FROM factory_crew WHERE crew = 'lookout';
         DROP TABLE factory_crew;",
    )?;
    super::rebuild(conn);
    Ok(())
}

/// How a person wants Kee. Empty where they changed nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnAgent {
    pub name: String,
    pub note: String,
    /// The program that works in new chats.
    pub works: Option<Works>,
}

impl Db {
    /// Keeps a chat, in place of what was kept of it before. It counts from when
    /// it was touched, as in the list: looking at an old chat saves it too.
    pub fn save_chat(&self, account: &str, head: &Head, items: &[Item]) -> Result<()> {
        let account = &owner(account);
        let row = serde_json::to_string(head).context("write a chat")?;
        let items = serde_json::to_string(items).context("write a chat")?;
        let mut conn = self.lock();
        let all = conn.transaction()?;
        // An ID of another account's chat is left alone.
        all.execute(
            "INSERT INTO agent_chats (id, account, last_at, head, items)
             VALUES (?1, ?2, coalesce(strftime('%s', ?3) * 1000, ?4), ?5, ?6)
             ON CONFLICT(id) DO UPDATE
             SET last_at = excluded.last_at, head = excluded.head, items = excluded.items
             WHERE account = ?2",
            rusqlite::params![
                head.row.id,
                account,
                head.row.updated_at,
                now_ms(),
                row,
                items
            ],
        )?;
        let gone = all.execute(
            "DELETE FROM agent_chats WHERE account = ?1 AND id NOT IN
               (SELECT id FROM agent_chats WHERE account = ?1
                ORDER BY last_at DESC, rowid DESC LIMIT ?2)",
            rusqlite::params![account, MOST_CHATS],
        )?;
        all.commit()?;
        self.tidy(&conn, gone);
        Ok(())
    }

    /// The chats of an account without their items, the latest first. One that
    /// a newer version of Keebye wrote differently is left out.
    pub fn chats(&self, account: &str) -> Result<Vec<Head>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT head FROM agent_chats WHERE account = ?1 ORDER BY last_at DESC, rowid DESC",
        )?;
        let texts = stmt
            .query_map([owner(account)], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let read = |text: &String| serde_json::from_str(text).ok();
        Ok(texts.iter().filter_map(read).collect())
    }

    /// What stands in a chat. An item that cannot be read hides no other.
    pub fn chat_items(&self, account: &str, id: &str) -> Result<Vec<Item>> {
        let text: String = self.lock().query_row(
            "SELECT items FROM agent_chats WHERE account = ?1 AND id = ?2",
            [&owner(account), id],
            |row| row.get(0),
        )?;
        let items: Vec<serde_json::Value> = serde_json::from_str(&text)?;
        let read = |item| serde_json::from_value(item).ok();
        Ok(items.into_iter().filter_map(read).collect())
    }

    pub fn remove_chat(&self, account: &str, id: &str) -> Result<()> {
        self.forget(
            "DELETE FROM agent_chats WHERE account = ?1 AND id = ?2",
            &[&owner(account), &id],
        )
    }

    /// The server has told more about a person, who goes by another name from
    /// now on. What they kept under that name already stays.
    pub fn move_chats(&self, from: &str, to: &str) -> Result<()> {
        let names = [&owner(from), &owner(to)];
        let mut conn = self.lock();
        let all = conn.transaction()?;
        all.execute(
            "UPDATE agent_chats SET account = ?2 WHERE account = ?1",
            names,
        )?;
        all.execute(
            "UPDATE OR IGNORE agent_setup SET account = ?2 WHERE account = ?1",
            names,
        )?;
        all.commit()?;
        Ok(())
    }

    pub fn own_agent(&self, account: &str) -> Result<OwnAgent> {
        let conn = self.lock();
        let mut stmt =
            conn.prepare("SELECT name, note, works FROM agent_setup WHERE account = ?1")?;
        let mut rows = stmt.query_map([owner(account)], |row| {
            let works: Option<String> = row.get(2)?;
            Ok(OwnAgent {
                name: row.get(0)?,
                note: row.get(1)?,
                works: works.and_then(|works| serde_json::from_value(works.into()).ok()),
            })
        })?;
        Ok(rows.next().transpose()?.unwrap_or_default())
    }

    pub fn save_own_agent(&self, account: &str, own: &OwnAgent) -> Result<()> {
        let account = &owner(account);
        let works = own.works.map(serde_json::to_value).transpose()?;
        let works = works.as_ref().and_then(|works| works.as_str());
        // Nothing of the words before stays in the file.
        self.forget("DELETE FROM agent_setup WHERE account = ?1", &[&account])?;
        self.lock().execute(
            "INSERT OR REPLACE INTO agent_setup (account, name, note, works)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![account, own.name, own.note, works],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{mem_db, readable_copies, tmp_db, KEY, MARKER};
    use super::super::{apply_key, encrypt_in_place};
    use super::*;
    use keebye_core::agent::Access;
    use keebye_core::chat::record::Row;
    use keebye_core::chat::standing::State;
    use keebye_core::chat::Log;
    use rusqlite::Connection;

    fn chat(id: &str) -> Head {
        Head {
            row: Row {
                id: id.into(),
                title: "A chat".into(),
                project: None,
                works: Works::Claude,
                access: Access::Read,
                state: State::Ready,
                line: "Done.".into(),
                updated_at: "2026-12-24T09:00:00Z".into(),
                keep_going: false,
                retry_at: None,
                seen: true,
                change: 0,
            },
            session: None,
            told: None,
        }
    }

    fn items(text: &str) -> Vec<Item> {
        let mut log = Log::default();
        log.you(text, "2026-12-24T09:00:00Z");
        log.items().to_vec()
    }

    fn ids(db: &Db, account: &str) -> Vec<String> {
        let chats = db.chats(account).unwrap();
        chats.into_iter().map(|chat| chat.row.id).collect()
    }

    #[test]
    fn a_chat_is_kept_once_and_the_latest_stands_first() {
        let db = mem_db();
        db.save_chat("me", &chat("c-1"), &items("Hello")).unwrap();
        db.save_chat("me", &chat("c-2"), &[]).unwrap();
        assert_eq!(ids(&db, "me"), ["c-2", "c-1"]);
        // The person has looked at it, and then written in it.
        db.save_chat("me", &chat("c-1"), &items("Hello")).unwrap();
        assert_eq!(ids(&db, "me"), ["c-2", "c-1"]);
        let mut later = chat("c-1");
        later.row.updated_at = "2026-12-24T09:00:01Z".into();
        db.save_chat("me", &later, &items("More")).unwrap();
        assert_eq!(ids(&db, "me"), ["c-1", "c-2"]);
        assert_eq!(db.chats("me").unwrap()[0], later);
        assert_eq!(db.chat_items("me", "c-1").unwrap(), items("More"));
        assert!(db.chat_items("me", "c-3").is_err());
    }

    #[test]
    fn chats_follow_a_person_who_gets_another_name() {
        let db = mem_db();
        let named = |name: &str| OwnAgent {
            name: name.into(),
            ..OwnAgent::default()
        };
        db.save_chat("me@example.com", &chat("c-1"), &items("Hi"))
            .unwrap();
        db.save_chat("user_1", &chat("c-2"), &[]).unwrap();
        db.save_own_agent("me@example.com", &named("Bo")).unwrap();
        db.move_chats("me@example.com", "user_1").unwrap();
        assert!(ids(&db, "me@example.com").is_empty());
        assert_eq!(ids(&db, "user_1").len(), 2);
        assert_eq!(db.chat_items("user_1", "c-1").unwrap(), items("Hi"));
        assert_eq!(db.own_agent("user_1").unwrap(), named("Bo"));
        // A name that was chosen there before is not overwritten.
        db.save_own_agent("me@example.com", &named("Al")).unwrap();
        db.move_chats("me@example.com", "user_1").unwrap();
        assert_eq!(db.own_agent("user_1").unwrap(), named("Bo"));
    }

    #[test]
    fn a_chat_belongs_to_the_account_that_wrote_it() {
        let db = mem_db();
        db.save_chat("me@example.com", &chat("c-1"), &items("Mine"))
            .unwrap();
        // Not even its ID gives another account a hand in it.
        db.save_chat("other", &chat("c-1"), &items("Taken"))
            .unwrap();
        db.remove_chat("other", "c-1").unwrap();
        assert!(ids(&db, "other").is_empty());
        assert!(db.chat_items("other", "c-1").is_err());
        assert_eq!(
            db.chat_items("me@example.com", "c-1").unwrap(),
            items("Mine")
        );
        // Signing out takes the runs along, not the chats. Nor does clearing the
        // history, and the page of the account can say that they are there.
        db.forget_runs("me@example.com").unwrap();
        db.clear().unwrap();
        assert_eq!(ids(&db, "me@example.com"), ["c-1"]);
        assert_eq!(db.keeps("me@example.com").unwrap(), (true, false));
        let query = "SELECT account FROM agent_chats";
        let account: String = db.lock().query_row(query, [], |row| row.get(0)).unwrap();
        assert!(!account.contains("me") && !account.contains('@'));
    }

    #[test]
    fn only_the_latest_chats_are_kept() {
        let db = mem_db();
        db.save_chat("other", &chat("c-other"), &[]).unwrap();
        for n in 0..MOST_CHATS + 3 {
            db.save_chat("me", &chat(&format!("c-{n}")), &[]).unwrap();
        }
        let kept = ids(&db, "me");
        assert_eq!(kept.len() as i64, MOST_CHATS);
        assert_eq!(kept.last().unwrap(), "c-3");
        assert_eq!(ids(&db, "other"), ["c-other"]);
    }

    #[test]
    fn what_cannot_be_read_hides_nothing_else() {
        let db = mem_db();
        db.save_chat("me", &chat("c-1"), &items("Hello")).unwrap();
        db.save_chat("me", &chat("c-2"), &[]).unwrap();
        let change = "UPDATE agent_chats SET head = '{\"id\":7}' WHERE id = 'c-2';
             UPDATE agent_chats SET items = json_insert(items, '$[#]', 'new') WHERE id = 'c-1'";
        db.lock().execute_batch(change).unwrap();
        assert_eq!(ids(&db, "me"), ["c-1"]);
        assert_eq!(db.chat_items("me", "c-1").unwrap(), items("Hello"));
    }

    #[test]
    fn how_a_person_wants_kee_belongs_to_their_account() {
        let db = mem_db();
        assert_eq!(db.own_agent("me").unwrap(), OwnAgent::default());
        let own = OwnAgent {
            name: "Owl".into(),
            note: "Short answers.".into(),
            works: Some(Works::Codex),
        };
        db.save_own_agent("me", &own).unwrap();
        assert_eq!(db.own_agent("me").unwrap(), own);
        assert_eq!(db.own_agent("other").unwrap(), OwnAgent::default());
        let own = OwnAgent { works: None, ..own };
        db.save_own_agent("me", &own).unwrap();
        assert_eq!(db.own_agent("me").unwrap(), own);
    }

    /// The database of the version before this one, with a dictation in it.
    #[test]
    fn a_history_of_version_three_gets_a_place_for_chats() {
        for key in [None, Some(KEY)] {
            let locked = key.is_some();
            let path = tmp_db(if locked {
                "chats_v3_locked"
            } else {
                "chats_v3"
            });
            {
                let conn = Connection::open(&path).unwrap();
                if let Some(key) = key {
                    apply_key(&conn, key).unwrap();
                }
                super::super::migrate(&conn).unwrap();
                conn.execute_batch(
                    "DROP TABLE agent_chats; DROP TABLE agent_setup;
                     PRAGMA user_version = 3;",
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
            db.save_chat("me", &chat("c-1"), &items("Hello")).unwrap();
            drop(db);
            let db = Db::open_keyed(&path, key).unwrap();
            assert_eq!(db.chat_items("me", "c-1").unwrap(), items("Hello"));
        }
    }

    #[test]
    fn kee_takes_over_what_the_person_told_the_lookout() {
        for key in [None, Some(KEY)] {
            let locked = key.is_some();
            let path = tmp_db(if locked { "crew_locked" } else { "crew" });
            {
                let conn = Connection::open(&path).unwrap();
                if let Some(key) = key {
                    apply_key(&conn, key).unwrap();
                }
                super::super::migrate(&conn).unwrap();
                conn.execute_batch(
                    "DROP TABLE agent_chats; DROP TABLE agent_setup;
                     CREATE TABLE factory_crew (
                         account TEXT NOT NULL,
                         crew    TEXT NOT NULL,
                         name    TEXT NOT NULL,
                         note    TEXT NOT NULL,
                         PRIMARY KEY (account, crew)
                     );
                     PRAGMA user_version = 3;",
                )
                .unwrap();
                for (account, crew, name, note) in [
                    ("me", "lookout", "Owl", "Be short."),
                    ("me", "reader", "Hawk", MARKER),
                    ("other", "writer", "", MARKER),
                ] {
                    conn.execute(
                        "INSERT INTO factory_crew VALUES (?1, ?2, ?3, ?4)",
                        [&owner(account), crew, name, note],
                    )
                    .unwrap();
                }
            }
            let db = Db::open_keyed(&path, key).unwrap();
            let own = OwnAgent {
                name: "Owl".into(),
                note: "Be short.".into(),
                works: None,
            };
            assert_eq!(db.own_agent("me").unwrap(), own);
            assert_eq!(db.own_agent("other").unwrap(), OwnAgent::default());
            assert_eq!(readable_copies(&path), 0);
            let left = db.lock().prepare("SELECT * FROM factory_crew").is_ok();
            assert!(!left);
        }
    }

    #[test]
    fn a_deleted_chat_and_a_locked_one_cannot_be_read_in_the_file() {
        let path = tmp_db("chats_deleted");
        let db = Db::open(&path).unwrap();
        db.save_chat("me", &chat("c-1"), &items(MARKER)).unwrap();
        assert!(readable_copies(&path) > 0);
        db.remove_chat("me", "c-1").unwrap();
        assert_eq!(readable_copies(&path), 0);
        db.save_chat("me", &chat("c-2"), &items(MARKER)).unwrap();
        drop(db);
        encrypt_in_place(&path, KEY).unwrap();
        assert_eq!(readable_copies(&path), 0);
        let db = Db::open_keyed(&path, Some(KEY)).unwrap();
        assert_eq!(db.chat_items("me", "c-2").unwrap(), items(MARKER));
    }
}
