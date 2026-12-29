//! On-device SQLite store for the dictation history, the runs of the Factory and
//! the chats with Kee.
//!
//! One bundled-SQLite connection behind a `Mutex`, WAL mode, schema versioned via
//! `PRAGMA user_version`. Successful eligible sessions retain sample and word
//! counts alongside text, never audio. Rows are pruned to a bounded retention
//! window on open, after every insert and once a day, so the store
//! stays small and old dictations don't linger. This is a deliberate
//! privacy-first contrast to cloud rivals that retain audio + transcripts
//! server-side; everything here is local and the user can inspect or wipe it.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use keebye_core::metrics::DictationMetrics;
use keebye_core::search::folded;
use rusqlite::Connection;

mod chats;
mod runs;
pub use chats::{OwnAgent, MOST_CHATS};

/// Retention window: rows older than this are pruned (30 days).
const RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// Current schema version stored in `PRAGMA user_version`.
const SCHEMA_VERSION: i64 = 4;

/// A recorded dictation (text only — never audio).
#[derive(Debug, Clone, serde::Serialize)]
pub struct Dictation {
    pub id: i64,
    /// Unix milliseconds.
    pub created_at: i64,
    pub text: String,
    pub engine: String,
    pub language: String,
    pub translated: bool,
    pub target_bundle: Option<String>,
    pub char_count: i64,
}

/// A dictation to record; `id`/`created_at`/`char_count` are assigned on insert.
pub struct NewDictation {
    pub metrics: Option<DictationMetrics>,
    pub text: String,
    pub engine: String,
    pub language: String,
    pub translated: bool,
    pub target_bundle: Option<String>,
}

/// Recent retained capture measurements; unavailable is distinct from empty.
#[derive(Debug, serde::Serialize)]
pub struct HistoryStats {
    pub available: bool,
    /// Why it is unavailable, in words for the user.
    pub problem: Option<String>,
    pub recording_enabled: bool,
    pub period_days: u32,
    pub measured_sessions: u64,
    pub spoken_words: u64,
    pub capture_duration_ms: f64,
    pub wpm: Option<f64>,
    /// Whether the file also holds chats and runs of the account, see [`Db::keeps`].
    pub chats: bool,
    pub runs: bool,
}
impl HistoryStats {
    pub fn unavailable(recording_enabled: bool) -> Self {
        Self {
            available: false,
            problem: None,
            recording_enabled,
            period_days: 30,
            measured_sessions: 0,
            spoken_words: 0,
            capture_duration_ms: 0.0,
            wpm: None,
            chats: false,
            runs: false,
        }
    }
}

/// One dictation as the insights see it.
#[derive(Debug, Clone)]
pub struct ActivityRow {
    /// Unix milliseconds.
    pub created_at: i64,
    pub text: String,
    /// Measured words, on rows recorded with capture metrics.
    pub spoken_word_count: Option<u64>,
    /// 16 kHz samples heard, on the same rows.
    pub capture_samples: Option<u64>,
}

/// The history store: a single connection behind a `Mutex` (the app is a single
/// process; contention is negligible and this keeps `Db` `Send + Sync`).
pub struct Db {
    conn: Mutex<Connection>,
    /// Whether the file is encrypted.
    keyed: bool,
}

impl Db {
    /// Open the history DB unencrypted (plaintext SQLite). Used when the
    /// `history_encrypted` setting is off, and by tests.
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_keyed(path, None)
    }

    /// Open (creating if needed) the history DB at `path`, applying pragmas +
    /// migrations, and pruning expired rows.
    ///
    /// When `key` is `Some`, the connection is keyed for SQLCipher **before any
    /// other statement** (`PRAGMA key`), so the whole file is encrypted at rest.
    /// A wrong or absent key against an already-encrypted file makes `migrate`
    /// fail ("file is not a database") rather than silently creating a new
    /// plaintext DB — the caller must migrate a plaintext file to encrypted
    /// (see [`encrypt_in_place`]) before opening it keyed.
    pub fn open_keyed(path: &Path, key: Option<&str>) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create db dir {}", parent.display()))?;
        }
        let conn = Connection::open(path).with_context(|| format!("open db {}", path.display()))?;
        if let Some(key) = key {
            apply_key(&conn, key)?;
        }
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        // Blank deleted text in the file. SQLCipher does so for keyed DBs only.
        conn.pragma_update(None, "secure_delete", "ON")?;
        migrate(&conn).with_context(|| {
            if key.is_some() {
                "apply schema to encrypted db (wrong key or not an encrypted db?)"
            } else {
                "apply schema"
            }
        })?;
        let db = Db {
            conn: Mutex::new(conn),
            keyed: key.is_some(),
        };
        db.prune()?;
        tidy_log(&db.lock());
        // The history opens, so nobody needs what a conversion left that was cut off.
        for tag in ["enc", "dec"] {
            remove_copy(&tmp_sibling(path, tag));
        }
        Ok(db)
    }

    pub fn stats(&self, recording_enabled: bool) -> Result<HistoryStats> {
        let conn = self.lock();
        let (sessions, words, samples): (u64, u64, u64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(spoken_word_count), 0), COALESCE(SUM(capture_samples), 0)
             FROM dictations WHERE created_at >= ?1 AND capture_samples > 0 AND spoken_word_count > 0",
            [now_ms() - RETENTION_MS], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        Ok(HistoryStats {
            available: true,
            problem: None,
            recording_enabled,
            period_days: 30,
            measured_sessions: sessions,
            spoken_words: words,
            capture_duration_ms: samples as f64 / 16.0,
            wpm: (samples > 0).then(|| 960_000.0 * words as f64 / samples as f64),
            chats: false,
            runs: false,
        })
    }

    /// Whether an account has chats with Kee, and runs of the Factory. They stay
    /// when the history is cleared and when Pro ends.
    pub fn keeps(&self, account: &str) -> Result<(bool, bool)> {
        Ok(self.lock().query_row(
            "SELECT EXISTS (SELECT 1 FROM agent_chats WHERE account = ?1),
                    EXISTS (SELECT 1 FROM factory_runs WHERE account = ?1 AND last_at >= ?2)",
            rusqlite::params![runs::owner(account), now_ms() - RETENTION_MS],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    /// Every retained dictation, oldest first, for the dashboard's insights.
    pub fn activity(&self) -> Result<Vec<ActivityRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT created_at, text, spoken_word_count, capture_samples
             FROM dictations WHERE created_at >= ?1 ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt
            .query_map([now_ms() - RETENTION_MS], |row| {
                Ok(ActivityRow {
                    created_at: row.get(0)?,
                    text: row.get(1)?,
                    spoken_word_count: row.get::<_, Option<i64>>(2)?.map(|n| n.max(0) as u64),
                    capture_samples: row.get::<_, Option<i64>>(3)?.map(|n| n.max(0) as u64),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Record a dictation, returning its new id. Prunes expired rows afterward.
    pub fn record(&self, d: &NewDictation) -> Result<i64> {
        let metrics = d
            .metrics
            .filter(|m| m.capture_samples > 0 && m.spoken_word_count > 0);
        let now = now_ms();
        let char_count = d.text.chars().count() as i64;
        let conn = self.lock();
        conn.execute(
            "INSERT INTO dictations
               (created_at, text, engine, language, translated, target_bundle, char_count, capture_samples, spoken_word_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                now,
                d.text,
                d.engine,
                d.language,
                d.translated as i64,
                d.target_bundle,
                char_count,
                metrics.map(|m| m.capture_samples),
                metrics.map(|m| m.spoken_word_count),
            ],
        )?;
        let id = conn.last_insert_rowid();
        prune_conn(&conn, now, self.keyed)?;
        Ok(id)
    }

    /// Most-recent dictations first, up to `limit` starting at `offset`.
    pub fn list(&self, limit: i64, offset: i64) -> Result<Vec<Dictation>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, created_at, text, engine, language, translated, target_bundle, char_count
             FROM dictations WHERE created_at >= ?3 ORDER BY created_at DESC, id DESC LIMIT ?1 OFFSET ?2",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![limit, offset, now_ms() - RETENTION_MS],
            row_to_dictation,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Substring search over the transcript text, newest first. Letter case does
    /// not matter in any language; SQLite's LIKE ignores it for English only.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Dictation>> {
        let query = folded(query);
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, created_at, text, engine, language, translated, target_bundle, char_count
             FROM dictations WHERE created_at >= ?1 ORDER BY created_at DESC, id DESC",
        )?;
        let mut rows = stmt.query([now_ms() - RETENTION_MS])?;
        let mut found = Vec::new();
        while found.len() < limit {
            let Some(row) = rows.next()? else { break };
            if folded(row.get_ref(2)?.as_str()?).contains(&query) {
                found.push(row_to_dictation(row)?);
            }
        }
        Ok(found)
    }

    /// The most recent dictation, if any (backs "recover last").
    pub fn latest(&self) -> Result<Option<Dictation>> {
        Ok(self.list(1, 0)?.into_iter().next())
    }

    /// Delete one dictation by id. An error means that it is still there. The
    /// answer is whether the file could be cleaned too. If not, its words may
    /// still be in the file, until a later deletion cleans it.
    pub fn delete(&self, id: i64) -> Result<bool> {
        let conn = self.lock();
        conn.execute(
            "DELETE FROM dictations WHERE id = ?1",
            rusqlite::params![id],
        )?;
        let rebuilt = self.keyed || rebuild(&conn);
        Ok(tidy_log(&conn) && rebuilt)
    }

    /// Delete all history, with what earlier versions left in free pages.
    /// Answers like [`Db::delete`].
    pub fn clear(&self) -> Result<bool> {
        let conn = self.lock();
        conn.execute("DELETE FROM dictations", [])?;
        let rebuilt = rebuild(&conn);
        Ok(tidy_log(&conn) && rebuilt)
    }

    /// Prune dictations and runs older than the retention window. The lists leave
    /// them out anyway, but their words are still in the file.
    pub fn prune(&self) -> Result<()> {
        prune_conn(&self.lock(), now_ms(), self.keyed)?;
        self.prune_runs()
    }
}

/// Move the write-ahead log into the DB file and empty it. Until then the log
/// still holds the text of rows that were saved and deleted since.
fn empty_log(conn: &Connection) -> Result<()> {
    let busy: bool = conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
        .context("empty the write-ahead log")?;
    anyhow::ensure!(!busy, "another program is reading the history");
    Ok(())
}

/// [`empty_log`] after the rows are saved or gone: a full disk must not fail
/// that, or make a working history unavailable. Returns whether it worked.
fn tidy_log(conn: &Connection) -> bool {
    empty_log(conn)
        .inspect_err(|e| eprintln!("keebye: could not empty the history log ({e:#})"))
        .is_ok()
}

/// Rebuild an unlocked file after a row is gone. The text can have a second
/// copy, from when SQLite moved its row to another page. Only a rebuilt file is
/// certain to have none. Returns whether it worked.
fn rebuild(conn: &Connection) -> bool {
    conn.execute("VACUUM", [])
        .inspect_err(|e| eprintln!("keebye: could not rebuild the history file ({e})"))
        .is_ok()
}

/// Delete history rows older than `now - RETENTION_MS`.
fn prune_conn(conn: &Connection, now: i64, keyed: bool) -> Result<()> {
    let expired = conn.execute(
        "DELETE FROM dictations WHERE created_at < ?1",
        rusqlite::params![now - RETENTION_MS],
    )?;
    if expired > 0 {
        if !keyed {
            rebuild(conn);
        }
        tidy_log(conn);
    }
    Ok(())
}

fn row_to_dictation(row: &rusqlite::Row<'_>) -> rusqlite::Result<Dictation> {
    Ok(Dictation {
        id: row.get(0)?,
        created_at: row.get(1)?,
        text: row.get(2)?,
        engine: row.get(3)?,
        language: row.get(4)?,
        translated: row.get::<_, i64>(5)? != 0,
        target_bundle: row.get(6)?,
        char_count: row.get(7)?,
    })
}

/// Key a SQLCipher connection. The 64-hex key from [`crate::db_key`] is applied
/// as a passphrase (`PRAGMA key`) — SQLCipher runs its KDF over it, which is a
/// few ms and keeps the call free of raw-SQL quoting. Must run before any other
/// statement on the connection.
fn apply_key(conn: &Connection, key: &str) -> Result<()> {
    conn.pragma_update(None, "key", key)
        .context("apply sqlcipher key")
}

/// True if `path` exists and starts with the plaintext SQLite magic header. A
/// SQLCipher-encrypted file has a random-looking header, so this distinguishes a
/// legacy plaintext DB (needs migrating) from one that is already encrypted.
pub fn is_plaintext_sqlite(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 16];
    if f.read_exact(&mut head).is_err() {
        return false;
    }
    &head == b"SQLite format 3\0"
}

/// True if `path` holds, or may hold, something only its own key can open: any
/// content that is not a plaintext DB. A file that cannot be read counts too.
pub fn is_locked(path: &Path) -> bool {
    match std::fs::metadata(path) {
        Ok(file) => file.len() > 0 && !is_plaintext_sqlite(path),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

/// Convert the plaintext DB at `path` into a SQLCipher-encrypted one keyed by
/// `key`, atomically. Call only on a plaintext file (check
/// [`is_plaintext_sqlite`] first).
pub fn encrypt_in_place(path: &Path, key: &str) -> Result<()> {
    convert(path, None, key, "enc")
}

/// Convert the SQLCipher-encrypted DB at `path` (opened with `key`) back into a
/// plaintext DB, atomically. Used when the user turns the `history_encrypted`
/// setting off. A wrong key fails here (before anything is clobbered).
pub fn decrypt_in_place(path: &Path, key: &str) -> Result<()> {
    convert(path, Some(key), "", "dec")
}

/// Copy the DB at `path` under `new_key` (none is empty) and put the copy in its
/// place. Schema + data are copied via `sqlcipher_export`; `user_version` is
/// re-established by [`migrate`] on the next open, so it need not be copied here.
///
/// Keebye can end at any moment of this. So the file at `path` holds everything
/// until the copy takes its place in one step, and a copy that is found later is
/// never the only one: [`Db::open_keyed`] removes it.
fn convert(path: &Path, key: Option<&str>, new_key: &str, tag: &str) -> Result<()> {
    let tmp = tmp_sibling(path, tag);
    let conn = Connection::open(path).with_context(|| format!("open db {}", path.display()))?;
    if let Some(key) = key {
        apply_key(&conn, key)?;
    }
    // Force a read so a wrong key errors now, before we touch any file.
    conn.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
        .context("read the source (wrong key?)")?;
    // The log goes before the copy comes, so nothing may be left in it.
    empty_log(&conn)?;
    remove_copy(&tmp);
    let copied = copy_to(&conn, &tmp, new_key);
    drop(conn);
    copied
        .and_then(|()| swap_into_place(&tmp, path))
        .inspect_err(|_| remove_copy(&tmp))
}

fn copy_to(conn: &Connection, tmp: &Path, key: &str) -> Result<()> {
    conn.execute(
        "ATTACH DATABASE ?1 AS target KEY ?2",
        rusqlite::params![tmp.to_string_lossy(), key],
    )
    .context("attach the target")?;
    conn.query_row("SELECT sqlcipher_export('target')", [], |_| Ok(()))
        .context("sqlcipher_export to the target")?;
    conn.execute("DETACH DATABASE target", [])
        .context("detach the target")?;
    Ok(())
}

/// Remove a copy that did not take the place of the DB, with its journal. An
/// unlocked one can be read by anyone with access to the folder.
fn remove_copy(tmp: &Path) {
    for file in [tmp.to_path_buf(), sidecar(tmp, "-journal")] {
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                eprintln!("keebye: could not remove {} ({e})", file.display());
            }
            _ => {}
        }
    }
}

/// A sibling temp path `<name>.<tag>-tmp` next to `path`, for staging a migrated DB.
fn tmp_sibling(path: &Path, tag: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(format!(".{tag}-tmp"));
    path.with_file_name(name)
}

/// Atomically replace `dest` with `tmp`, removing `dest`'s now-stale WAL
/// sidecars (`-wal` / `-shm`) so they can't corrupt the freshly migrated file.
fn swap_into_place(tmp: &Path, dest: &Path) -> Result<()> {
    // The power can fail too: the copy has to be on the disk before the rest goes.
    std::fs::OpenOptions::new()
        .write(true)
        .open(tmp)
        .and_then(|file| file.sync_all())
        .with_context(|| format!("save {}", tmp.display()))?;
    let _ = std::fs::remove_file(sidecar(dest, "-wal"));
    let _ = std::fs::remove_file(sidecar(dest, "-shm"));
    std::fs::rename(tmp, dest)
        .with_context(|| format!("replace {} with migrated db", dest.display()))?;
    Ok(())
}

/// Path of a WAL sidecar (`<name><suffix>`) next to a DB file.
fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

/// Apply migrations from the connection's current `PRAGMA user_version`.
fn migrate(conn: &Connection) -> Result<()> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version < 1 {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS dictations (
                 id            INTEGER PRIMARY KEY,
                 created_at    INTEGER NOT NULL,
                 text          TEXT NOT NULL,
                 engine        TEXT NOT NULL,
                 language      TEXT NOT NULL,
                 translated    INTEGER NOT NULL DEFAULT 0,
                 target_bundle TEXT,
                 char_count    INTEGER NOT NULL DEFAULT 0
             );
             CREATE INDEX IF NOT EXISTS idx_dictations_created_at
                 ON dictations(created_at DESC);",
        )?;
    }
    // sqlcipher_export does not preserve user_version. Inspect columns too, so
    // an exported v2 database at version zero can reopen without duplicate ALTERs.
    if version < 2 {
        let columns = conn
            .prepare("PRAGMA table_info(dictations)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if !columns.iter().any(|c| c == "capture_samples") {
            conn.execute_batch("ALTER TABLE dictations ADD COLUMN capture_samples INTEGER;")?;
        }
        if !columns.iter().any(|c| c == "spoken_word_count") {
            conn.execute_batch("ALTER TABLE dictations ADD COLUMN spoken_word_count INTEGER;")?;
        }
    }
    if version < 3 {
        conn.execute_batch(runs::TABLES)?;
    }
    if version < 4 {
        conn.execute_batch(chats::TABLES)?;
        chats::take_over_from_the_crew(conn)?;
    }
    conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Changes the file behind the back of [`Db`].
    pub(crate) fn meddle(db: &Db, sql: &str) {
        db.lock().execute_batch(sql).unwrap();
    }

    pub(crate) fn mem_db() -> Db {
        let conn = Connection::open_in_memory().expect("open in-memory");
        migrate(&conn).expect("migrate");
        Db {
            conn: Mutex::new(conn),
            keyed: false,
        }
    }

    fn sample(text: &str) -> NewDictation {
        NewDictation {
            metrics: None,
            text: text.to_string(),
            engine: "canary".to_string(),
            language: "ro".to_string(),
            translated: false,
            target_bundle: Some("com.apple.dt.Xcode".to_string()),
        }
    }

    #[test]
    fn record_then_list_roundtrips_newest_first() {
        let db = mem_db();
        db.record(&sample("first")).unwrap();
        db.record(&sample("second")).unwrap();
        let all = db.list(10, 0).unwrap();
        assert_eq!(all.len(), 2);
        // Newest first (second inserted has the larger id / created_at).
        assert_eq!(all[0].text, "second");
        assert_eq!(all[1].text, "first");
        assert_eq!(all[0].engine, "canary");
        assert_eq!(all[0].language, "ro");
        assert_eq!(all[0].char_count, 6);
        assert_eq!(db.latest().unwrap().unwrap().text, "second");
    }

    #[test]
    fn delete_and_clear_remove_rows() {
        let db = mem_db();
        let id = db.record(&sample("keep me")).unwrap();
        db.record(&sample("delete me")).unwrap();
        db.delete(id).unwrap();
        let remaining = db.list(10, 0).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].text, "delete me");
        db.clear().unwrap();
        assert!(db.list(10, 0).unwrap().is_empty());
        assert!(db.latest().unwrap().is_none());
    }

    #[test]
    fn search_matches_substring_and_escapes_wildcards() {
        let db = mem_db();
        db.record(&sample("meeting notes")).unwrap();
        db.record(&sample("grocery list")).unwrap();
        db.record(&sample("100% done")).unwrap();
        assert_eq!(db.search("notes", 10).unwrap().len(), 1);
        assert_eq!(db.search("list", 10).unwrap().len(), 1);
        // A literal '%' must not act as a wildcard matching everything.
        assert_eq!(db.search("100%", 10).unwrap().len(), 1);
        assert_eq!(db.search("%", 10).unwrap().len(), 1);
        assert_eq!(db.search("_", 10).unwrap().len(), 0);
        assert_eq!(db.search("\\", 10).unwrap().len(), 0);
        assert_eq!(db.search("nonexistent", 10).unwrap().len(), 0);
        // Newest first, and no more than asked for.
        let newest = db.search("e", 2).unwrap();
        assert_eq!(newest.len(), 2);
        assert_eq!(newest[0].text, "100% done");
    }

    #[test]
    fn search_ignores_case_in_every_language() {
        let db = mem_db();
        for (text, queries) in [
            ("Привет, встреча завтра.", ["привет", "ПРИВЕТ", "ЗАВТРА"]),
            ("Über die Rechnung sprechen.", ["über", "ÜBER", "rechnung"]),
            (
                "Știu că Ședința începe la nouă.",
                ["știu", "ședința", "ÎNCEPE"],
            ),
            ("Αύριο στο γραφείο.", ["αύριο", "ΑΎΡΙΟ", "ΓΡΑΦΕΊΟ"]),
            ("Élodie a payé la facture.", ["élodie", "PAYÉ", "Facture"]),
            (
                "Send the INVOICE today.",
                ["invoice", "Invoice", "send THE"],
            ),
        ] {
            db.record(&sample(text)).unwrap();
            for query in queries {
                let found = db.search(query, 10).unwrap();
                assert_eq!(found.len(), 1, "{query}");
                assert_eq!(found[0].text, text, "{query}");
            }
        }
        assert!(db.search("übermorgen", 10).unwrap().is_empty());
    }

    #[test]
    fn prune_drops_rows_older_than_retention() {
        let db = mem_db();
        // Insert a row with an artificially old created_at (older than 30 days).
        {
            let conn = db.lock();
            let old = now_ms() - RETENTION_MS - 1;
            conn.execute(
                "INSERT INTO dictations (created_at, text, engine, language, translated, char_count)
                 VALUES (?1, 'ancient', 'native', 'en', 0, 7)",
                rusqlite::params![old],
            )
            .unwrap();
        }
        db.record(&sample("fresh")).unwrap(); // record() prunes as a side effect
        let all = db.list(10, 0).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].text, "fresh");
    }

    #[test]
    fn unavailable_and_empty_statistics_are_distinct_and_serialize_null_wpm() {
        let unavailable = serde_json::to_value(HistoryStats::unavailable(false)).unwrap();
        assert_eq!(unavailable["available"], false);
        assert_eq!(unavailable["recording_enabled"], false);
        assert!(unavailable["wpm"].is_null());
        let empty = serde_json::to_value(mem_db().stats(true).unwrap()).unwrap();
        assert_eq!(empty["available"], true);
        assert_eq!(empty["period_days"], 30);
        assert_eq!(empty["measured_sessions"], 0);
        assert_eq!(empty["spoken_words"], 0);
        assert_eq!(empty["capture_duration_ms"], 0.0);
        assert!(empty["wpm"].is_null());
    }

    #[test]
    fn stats_weight_duration_and_follow_deletion_and_privacy_state() {
        let db = mem_db();
        let mut first = sample("one two");
        first.metrics = Some(DictationMetrics {
            capture_samples: 16000,
            spoken_word_count: 2,
        });
        let id = db.record(&first).unwrap();
        let mut second = sample("three four");
        second.metrics = Some(DictationMetrics {
            capture_samples: 48000,
            spoken_word_count: 2,
        });
        db.record(&second).unwrap();
        db.record(&sample("legacy or fallback")).unwrap();
        let stats = db.stats(false).unwrap();
        assert!(stats.available);
        assert!(!stats.recording_enabled);
        assert_eq!(stats.measured_sessions, 2);
        assert_eq!(stats.spoken_words, 4);
        assert_eq!(stats.capture_duration_ms, 4000.0);
        assert_eq!(stats.wpm, Some(60.0));
        db.delete(id).unwrap();
        assert_eq!(db.stats(true).unwrap().wpm, Some(40.0));
        db.clear().unwrap();
        assert_eq!(db.stats(true).unwrap().wpm, None);
    }

    #[test]
    fn activity_lists_every_retained_dictation_with_its_measurement() {
        let db = mem_db();
        let mut measured = sample("one two");
        measured.metrics = Some(DictationMetrics {
            capture_samples: 16000,
            spoken_word_count: 3,
        });
        db.record(&measured).unwrap();
        db.record(&sample("legacy row with five words")).unwrap();
        let rows = db.activity().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.created_at > 0));
        assert_eq!(rows[0].spoken_word_count, Some(3));
        assert_eq!(rows[0].capture_samples, Some(16000));
        assert_eq!(rows[0].text, "one two");
        assert_eq!(rows[1].spoken_word_count, None);
        assert_eq!(rows[1].capture_samples, None);
        db.clear().unwrap();
        assert!(db.activity().unwrap().is_empty());
    }

    #[test]
    fn stats_exclude_expired_rows_without_waiting_for_prune_and_zero_metrics() {
        let db = mem_db();
        let mut row = sample("measured");
        row.metrics = Some(DictationMetrics {
            capture_samples: 16000,
            spoken_word_count: 1,
        });
        let id = db.record(&row).unwrap();
        db.lock()
            .execute(
                "UPDATE dictations SET created_at = ?1 WHERE id = ?2",
                rusqlite::params![now_ms() - RETENTION_MS - 1, id],
            )
            .unwrap();
        assert_eq!(
            db.lock()
                .query_row("SELECT COUNT(*) FROM dictations", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert!(db.list(10, 0).unwrap().is_empty());
        assert_eq!(db.stats(true).unwrap().measured_sessions, 0);
        row.metrics = Some(DictationMetrics {
            capture_samples: 0,
            spoken_word_count: 1,
        });
        db.record(&row).unwrap();
        assert_eq!(db.stats(true).unwrap().wpm, None);
    }

    #[test]
    fn history_reads_hide_expired_rows_without_reopen_or_new_insert() {
        let db = mem_db();
        let old_id = db.record(&sample("old matching text")).unwrap();
        db.record(&sample("fresh matching text")).unwrap();
        db.lock()
            .execute(
                "UPDATE dictations SET created_at = ?1 WHERE id = ?2",
                rusqlite::params![now_ms() - RETENTION_MS - 1000, old_id],
            )
            .unwrap();
        assert_eq!(db.list(1, 0).unwrap()[0].text, "fresh matching text");
        assert!(db.list(1, 1).unwrap().is_empty());
        assert!(db.search("old", 10).unwrap().is_empty());
        assert_eq!(db.search("matching", 10).unwrap().len(), 1);
        assert_eq!(db.latest().unwrap().unwrap().text, "fresh matching text");
        db.lock()
            .execute(
                "UPDATE dictations SET created_at = ?1",
                [now_ms() - RETENTION_MS - 1000],
            )
            .unwrap();
        assert!(db.list(10, 0).unwrap().is_empty());
        assert!(db.search("matching", 10).unwrap().is_empty());
        assert!(db.latest().unwrap().is_none());
        assert_eq!(
            db.lock()
                .query_row("SELECT COUNT(*) FROM dictations", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            2
        );
    }

    #[test]
    fn plaintext_and_encrypted_v1_upgrade_without_inventing_metrics() {
        for encrypted in [false, true] {
            let path = tmp_db(if encrypted {
                "v1_encrypted"
            } else {
                "v1_plain"
            });
            {
                let conn = Connection::open(&path).unwrap();
                if encrypted {
                    apply_key(&conn, KEY).unwrap();
                }
                conn.execute_batch("CREATE TABLE dictations (
                    id INTEGER PRIMARY KEY, created_at INTEGER NOT NULL, text TEXT NOT NULL,
                    engine TEXT NOT NULL, language TEXT NOT NULL, translated INTEGER NOT NULL DEFAULT 0,
                    target_bundle TEXT, char_count INTEGER NOT NULL DEFAULT 0);
                    PRAGMA user_version = 1;").unwrap();
                conn.execute("INSERT INTO dictations (created_at, text, engine, language) VALUES (?1, 'old text', 'native', 'en')", [now_ms()]).unwrap();
            }
            let db = Db::open_keyed(&path, encrypted.then_some(KEY)).unwrap();
            assert_eq!(db.latest().unwrap().unwrap().text, "old text");
            assert_eq!(db.stats(true).unwrap().wpm, None);
            assert_eq!(
                db.lock()
                    .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                    .unwrap(),
                SCHEMA_VERSION
            );
            let mut row = sample("new words");
            row.metrics = Some(DictationMetrics {
                capture_samples: 32000,
                spoken_word_count: 2,
            });
            db.record(&row).unwrap();
            assert_eq!(db.stats(true).unwrap().wpm, Some(60.0));
        }
    }

    #[test]
    fn v2_metrics_survive_encryption_exports_with_reset_schema_version() {
        let path = tmp_db("v2_export_metrics");
        {
            let db = Db::open(&path).unwrap();
            let mut row = sample("some words");
            row.metrics = Some(DictationMetrics {
                capture_samples: 32000,
                spoken_word_count: 2,
            });
            db.record(&row).unwrap();
        }
        encrypt_in_place(&path, KEY).unwrap();
        {
            let db = Db::open_keyed(&path, Some(KEY)).unwrap();
            assert_eq!(db.stats(true).unwrap().wpm, Some(60.0));
            assert_eq!(
                db.lock()
                    .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                    .unwrap(),
                SCHEMA_VERSION
            );
        }
        decrypt_in_place(&path, KEY).unwrap();
        let db = Db::open(&path).unwrap();
        assert_eq!(db.stats(true).unwrap().measured_sessions, 1);
        assert_eq!(db.stats(true).unwrap().capture_duration_ms, 2000.0);
        assert_eq!(
            db.lock()
                .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .unwrap(),
            SCHEMA_VERSION
        );
    }

    // --- Encryption (SQLCipher) ------------------------------------------

    /// A unique temp DB path per test (name-scoped dir), cleaned before use.
    pub(super) fn tmp_db(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("keebye_db_test_{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("keebye.db")
    }

    pub(super) const KEY: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    #[test]
    fn keyed_db_roundtrips_and_is_ciphertext_on_disk() {
        let path = tmp_db("keyed_roundtrip");
        {
            let db = Db::open_keyed(&path, Some(KEY)).unwrap();
            db.record(&sample("secret transcript")).unwrap();
        }
        // On-disk file must not be a plaintext SQLite DB, and must not leak text.
        assert!(
            !is_plaintext_sqlite(&path),
            "encrypted file has no sqlite header"
        );
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            !bytes.windows(17).any(|w| w == b"secret transcript"),
            "plaintext transcript must not appear in the encrypted file"
        );
        // Reopening with the right key reads it back.
        let db = Db::open_keyed(&path, Some(KEY)).unwrap();
        assert_eq!(db.latest().unwrap().unwrap().text, "secret transcript");
        // Search still works over the encrypted DB (pages decrypt in memory).
        assert_eq!(db.search("transcript", 10).unwrap().len(), 1);
    }

    pub(super) const MARKER: &str = "blue heron at noon";

    /// Copies of the marker in the database and its write-ahead log, read as
    /// anyone with access to the folder could. The app never closes its
    /// connection, so neither does a test before it looks.
    pub(super) fn readable_copies(path: &Path) -> usize {
        [path.to_path_buf(), sidecar(path, "-wal")]
            .iter()
            .filter_map(|file| std::fs::read(file).ok())
            .map(|bytes| {
                bytes
                    .windows(MARKER.len())
                    .filter(|window| *window == MARKER.as_bytes())
                    .count()
            })
            .sum()
    }

    /// An unlocked history with the marker in a short dictation, in one too
    /// long for a page, in the database file and in the log.
    fn unlocked_history(path: &Path) -> (Db, Vec<i64>) {
        let db = Db::open(path).unwrap();
        let long = format!("{}{MARKER}", "a long dictation. ".repeat(600));
        let mut ids = vec![
            db.record(&sample(MARKER)).unwrap(),
            db.record(&sample(&long)).unwrap(),
        ];
        db.lock()
            .query_row("PRAGMA wal_checkpoint", [], |_| Ok(()))
            .unwrap();
        ids.push(db.record(&sample(MARKER)).unwrap());
        assert!(readable_copies(path) >= 3);
        (db, ids)
    }

    #[test]
    fn deleted_text_is_gone_from_an_unlocked_file() {
        let path = tmp_db("deleted_text");
        let (db, ids) = unlocked_history(&path);
        db.record(&sample("keep me")).unwrap();
        for id in ids {
            db.delete(id).unwrap();
        }
        assert_eq!(readable_copies(&path), 0);
        assert_eq!(db.latest().unwrap().unwrap().text, "keep me");

        let path = tmp_db("cleared_text");
        let (db, _) = unlocked_history(&path);
        db.clear().unwrap();
        assert_eq!(readable_copies(&path), 0);
        // The store is still usable.
        db.record(&sample("next one")).unwrap();
        assert_eq!(db.list(10, 0).unwrap().len(), 1);
    }

    #[test]
    fn a_deletion_that_cannot_clean_the_file_says_so_and_can_be_repeated() {
        let path = tmp_db("not_cleaned");
        let (db, ids) = unlocked_history(&path);
        // A full disk stops the rebuild, but not the deletion before it. Here
        // it stops at a table that cannot be created again.
        db.lock()
            .execute_batch(
                "CREATE TABLE broken (x);
                 PRAGMA writable_schema = ON;
                 UPDATE sqlite_master SET sql = 'CREATE nonsense' WHERE name = 'broken';",
            )
            .unwrap();
        assert!(!db.delete(ids[0]).unwrap());
        assert_eq!(db.list(10, 0).unwrap().len(), 2);
        assert!(!db.clear().unwrap());
        assert!(db.list(10, 0).unwrap().is_empty());
        // Emptying the log does not depend on the rebuild.
        assert_eq!(std::fs::metadata(sidecar(&path, "-wal")).unwrap().len(), 0);

        db.lock()
            .execute("DELETE FROM sqlite_master WHERE name = 'broken'", [])
            .unwrap();
        assert!(db.clear().unwrap());
        assert_eq!(readable_copies(&path), 0);

        // Another program that reads the file keeps the log from being emptied.
        db.record(&sample(MARKER)).unwrap();
        let reader = Connection::open(&path).unwrap();
        reader
            .execute_batch("BEGIN; SELECT * FROM dictations;")
            .unwrap();
        db.lock().busy_timeout(std::time::Duration::ZERO).unwrap();
        assert!(!db.clear().unwrap());
        assert!(readable_copies(&path) > 0);
        drop(reader);
        assert!(db.clear().unwrap());
        assert_eq!(readable_copies(&path), 0);
    }

    /// SQLite can leave a copy of a row behind when it moves rows to other
    /// pages, so this history has the lengths and the order that did it.
    #[test]
    fn deleted_text_leaves_no_copy_between_the_remaining_rows() {
        let path = tmp_db("moved_rows");
        let db = Db::open(&path).unwrap();
        let mark = |id: i64| format!("<{id:02}>");
        for (id, letters) in (1..).zip([
            679, 690, 789, 239, 592, 85, 441, 342, 41, 931, 419, 663, 449, 691, 653, 713,
        ]) {
            let text = &mark(id).repeat(letters / 4 + 1)[..letters];
            assert_eq!(db.record(&sample(text)).unwrap(), id);
        }
        let mut deleted = Vec::new();
        for id in [12, 5, 8, 15, 4, 16, 7, 9, 11, 14] {
            db.delete(id).unwrap();
            deleted.push(mark(id));
            let bytes = std::fs::read(&path).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            let left: Vec<_> = deleted.iter().filter(|m| text.contains(*m)).collect();
            assert!(left.is_empty(), "still readable: {left:?}");
        }
        assert_eq!(db.list(20, 0).unwrap().len(), 6);
    }

    /// The same for rows that expire one after another.
    #[test]
    fn expired_text_leaves_no_copy_between_the_remaining_rows() {
        let path = tmp_db("moved_rows_expired");
        let db = Db::open(&path).unwrap();
        let mark = |id: i64| format!("<{id:02}>");
        for (id, letters) in (1..).zip([
            659, 734, 374, 823, 208, 983, 624, 41, 132, 575, 39, 257, 699, 677, 711, 764,
        ]) {
            let text = &mark(id).repeat(letters / 4 + 1)[..letters];
            assert_eq!(db.record(&sample(text)).unwrap(), id);
        }
        for id in 1..=16 {
            db.lock()
                .execute(
                    "UPDATE dictations SET created_at = ?1 WHERE id = ?2",
                    [now_ms() - RETENTION_MS - 1000, id],
                )
                .unwrap();
            db.prune().unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            let left: Vec<_> = (1..=id).map(mark).filter(|m| text.contains(m)).collect();
            assert!(left.is_empty(), "still readable: {left:?}");
        }
    }

    #[test]
    fn a_locked_history_stays_locked_and_usable_after_clearing() {
        let path = tmp_db("cleared_locked");
        let db = Db::open_keyed(&path, Some(KEY)).unwrap();
        db.record(&sample(MARKER)).unwrap();
        db.clear().unwrap();
        db.record(&sample("next one")).unwrap();
        drop(db);
        assert!(is_locked(&path));
        let db = Db::open_keyed(&path, Some(KEY)).unwrap();
        let all = db.list(10, 0).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].text, "next one");
    }

    #[test]
    fn expired_text_is_gone_from_an_unlocked_file() {
        let expire = |db: &Db| {
            db.lock()
                .execute(
                    "UPDATE dictations SET created_at = ?1",
                    [now_ms() - RETENTION_MS - 1000],
                )
                .unwrap();
        };
        // With the next dictation, while the app keeps running.
        let path = tmp_db("expired_running");
        let (db, _) = unlocked_history(&path);
        expire(&db);
        db.record(&sample("keep me")).unwrap();
        assert_eq!(readable_copies(&path), 0);
        assert_eq!(db.latest().unwrap().unwrap().text, "keep me");

        // Or at the next start, after it ended without closing its connection.
        let path = tmp_db("expired_text");
        let (db, _) = unlocked_history(&path);
        expire(&db);
        std::mem::forget(db);
        let _db = Db::open(&path).unwrap();
        assert_eq!(readable_copies(&path), 0);
    }

    #[test]
    fn clearing_also_removes_text_an_earlier_version_left_behind() {
        let path = tmp_db("left_behind");
        drop(Db::open(&path).unwrap());
        {
            // Deleting as earlier versions did leaves the words in free pages.
            let conn = Connection::open(&path).unwrap();
            let long = format!("{}{MARKER}", "a long dictation. ".repeat(600));
            conn.execute(
                "INSERT INTO dictations (created_at, text, engine, language) VALUES (?1, ?2, 'native', 'en')",
                rusqlite::params![now_ms(), long],
            )
            .unwrap();
            conn.execute("DELETE FROM dictations", []).unwrap();
        }
        let db = Db::open(&path).unwrap();
        assert_eq!(readable_copies(&path), 1);
        db.clear().unwrap();
        assert_eq!(readable_copies(&path), 0);
    }

    #[test]
    fn wrong_key_fails_to_open() {
        let path = tmp_db("wrong_key");
        {
            let db = Db::open_keyed(&path, Some(KEY)).unwrap();
            db.record(&sample("private")).unwrap();
        }
        let wrong = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
        assert!(
            Db::open_keyed(&path, Some(wrong)).is_err(),
            "a wrong key must not open the encrypted DB"
        );
        // And an unkeyed open of an encrypted file must also fail (never silently
        // replaces it with a fresh plaintext DB).
        assert!(
            Db::open(&path).is_err(),
            "unkeyed open of encrypted DB must fail"
        );
    }

    #[test]
    fn encrypt_in_place_migrates_plaintext_preserving_rows() {
        let path = tmp_db("encrypt_migrate");
        // Seed a plaintext DB with rows.
        {
            let db = Db::open(&path).unwrap();
            db.record(&sample("first note")).unwrap();
            db.record(&sample("second note")).unwrap();
        }
        assert!(is_plaintext_sqlite(&path), "seeded DB is plaintext");

        encrypt_in_place(&path, KEY).unwrap();

        assert!(!is_plaintext_sqlite(&path), "migrated DB is encrypted");
        let db = Db::open_keyed(&path, Some(KEY)).unwrap();
        let all = db.list(10, 0).unwrap();
        assert_eq!(all.len(), 2, "all rows survive migration");
        assert_eq!(all[0].text, "second note");
        assert_eq!(db.search("first", 10).unwrap().len(), 1);
    }

    #[test]
    fn a_conversion_never_drops_rows_that_are_still_in_the_log() {
        // While another program reads the file, the last row stays in the log.
        let path = tmp_db("busy_conversion");
        let (db, _) = unlocked_history(&path);
        let reader = Connection::open(&path).unwrap();
        reader
            .execute_batch("BEGIN; SELECT * FROM dictations;")
            .unwrap();
        db.record(&sample("the last one")).unwrap();
        drop(db);
        assert!(encrypt_in_place(&path, KEY).is_err());
        assert!(!tmp_sibling(&path, "enc").exists());
        drop(reader);
        let db = Db::open(&path).unwrap();
        assert_eq!(db.latest().unwrap().unwrap().text, "the last one");
        assert_eq!(db.list(10, 0).unwrap().len(), 4);
        drop(db);
        encrypt_in_place(&path, KEY).unwrap();
        let db = Db::open_keyed(&path, Some(KEY)).unwrap();
        assert_eq!(db.list(10, 0).unwrap().len(), 4);
    }

    #[test]
    fn decrypt_in_place_reverses_to_plaintext() {
        let path = tmp_db("decrypt_migrate");
        {
            let db = Db::open_keyed(&path, Some(KEY)).unwrap();
            db.record(&sample("roundtrip me")).unwrap();
        }
        assert!(!is_plaintext_sqlite(&path));

        decrypt_in_place(&path, KEY).unwrap();

        assert!(
            is_plaintext_sqlite(&path),
            "decrypted DB is plaintext again"
        );
        let db = Db::open(&path).unwrap();
        assert_eq!(db.latest().unwrap().unwrap().text, "roundtrip me");
    }
}
