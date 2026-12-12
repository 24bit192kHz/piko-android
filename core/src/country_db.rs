//! The local "account based in" database: lowercased handle → country, where
//! it came from and when the shared cache and X were last asked. Same file and
//! schema as the Java original's `piko_countries.db`, and the same memory
//! caches and retry windows, so a database written by either side reads the
//! same. The Java `CountryStore` becomes a thin JNI facade over this.

use rusqlite::{params, Connection, OptionalExtension};
use std::sync::Mutex;

use crate::lru::LruMap;

/// The shared cache grows all the time: an account it did not know is asked about again after an hour.
pub const CLOUD_RETRY_MS: i64 = 3_600_000;
pub const X_RETRY_MS: i64 = 30 * 86_400_000;
const MEMORY_CAP: usize = 5_000;
const MISS_CAP: usize = 4_000;
/// The database version (SQLite user_version), the same number the Java helper uses.
pub const SCHEMA_VERSION: i64 = 2;

/// One account. `country` is `None` while unknown.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Record {
    pub country: Option<String>,
    pub source: Option<String>, // "x" (X said so), "cloud" (shared cache)
    pub accurate: bool,
    pub cloud_asked_at: i64,
    pub x_asked_at: i64,
    pub x_answered_at: i64,
    pub contributed_at: i64,
    pub contributed_country: Option<String>,
}

/// `CountryStore.normalize`: trim, lowercase, strip `@`, and require 1–20
/// letters/digits/underscores. Returns `None` for anything else.
pub fn normalize(handle: &str) -> Option<String> {
    let h = handle.trim().to_lowercase();
    let h = h.strip_prefix('@').unwrap_or(&h);
    let n = h.len();
    if n == 0 || n > 20 {
        return None;
    }
    if !h.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    Some(h.to_string())
}

pub struct CountryDb {
    conn: Mutex<Connection>,
    memory: LruMap<String, Record>,
    misses: LruMap<String, ()>,
    followers: std::collections::HashSet<String>,
    /// Posts deleted from this app (the delete X confirmed), for their pages (newest kept).
    deleted: std::collections::HashSet<i64>,
}

/// Android's DeletedQuotes CAP.
const DELETED_CAP: i64 = 500;

impl CountryDb {
    /// Opens (creating if needed) the same database file the Java helper used.
    pub fn open(path: &str) -> rusqlite::Result<CountryDb> {
        let conn = Connection::open(path)?;
        // Reads don't wait for the writer (the Java helper uses WAL too).
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.execute(
            "CREATE TABLE IF NOT EXISTS countries (h TEXT PRIMARY KEY, co TEXT, src TEXT, \
             acc INTEGER, cq INTEGER, xq INTEGER, xa INTEGER, ct INTEGER, cco TEXT)",
            [],
        )?;
        // Accounts that follow you (learned from X's responses), for the country filter's exceptions.
        conn.execute("CREATE TABLE IF NOT EXISTS followers (h TEXT PRIMARY KEY)", [])?;
        conn.execute("CREATE TABLE IF NOT EXISTS deleted_posts (id INTEGER PRIMARY KEY, t INTEGER)", [])?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap_or(0);
        if version < SCHEMA_VERSION {
            if version < 2 {
                // Before version 2 every X lookup went to a client that answers 404, and each failure
                // counted as "X knows nothing" for 30 days: ask X and the shared cache again about every
                // unknown account. (Same step and version number as the Java helper's onUpgrade.)
                conn.execute("UPDATE countries SET xq = 0, cq = 0 WHERE co IS NULL", [])?;
            }
            conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        let followers = {
            let mut set = std::collections::HashSet::new();
            if let Ok(mut stmt) = conn.prepare("SELECT h FROM followers") {
                if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                    set.extend(rows.filter_map(Result::ok));
                }
            }
            set
        };
        let deleted = {
            let mut set = std::collections::HashSet::new();
            if let Ok(mut stmt) = conn.prepare("SELECT id FROM deleted_posts") {
                if let Ok(rows) = stmt.query_map([], |r| r.get::<_, i64>(0)) {
                    set.extend(rows.filter_map(Result::ok));
                }
            }
            set
        };
        Ok(CountryDb {
            conn: Mutex::new(conn),
            memory: LruMap::new(MEMORY_CAP),
            misses: LruMap::new(MISS_CAP),
            followers,
            deleted,
        })
    }

    fn select_record(conn: &Connection, h: &str) -> Option<Record> {
        conn.query_row(
            "SELECT co, src, acc, cq, xq, xa, ct, cco FROM countries WHERE h = ?1",
            params![h],
            |row| {
                Ok(Record {
                    country: row.get(0)?,
                    source: row.get(1)?,
                    accurate: row.get::<_, i64>(2)? != 0,
                    cloud_asked_at: row.get(3)?,
                    x_asked_at: row.get(4)?,
                    x_answered_at: row.get(5)?,
                    contributed_at: row.get(6)?,
                    contributed_country: row.get(7)?,
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    fn save(conn: &Connection, h: &str, rec: &Record) {
        let _ = conn.execute(
            "INSERT OR REPLACE INTO countries (h, co, src, acc, cq, xq, xa, ct, cco) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                h,
                rec.country,
                rec.source,
                rec.accurate as i64,
                rec.cloud_asked_at,
                rec.x_asked_at,
                rec.x_answered_at,
                rec.contributed_at,
                rec.contributed_country
            ],
        );
    }

    fn edit(&mut self, h: &str) -> Record {
        if let Some(rec) = self.memory.get(&h.to_string()) {
            return rec.clone();
        }
        if let Some(rec) = Self::select_record(&self.conn.lock().unwrap(), h) {
            self.misses.remove(&h.to_string());
            self.memory.insert(h.to_string(), rec.clone());
            return rec;
        }
        let rec = Record {
            accurate: true,
            ..Default::default()
        };
        self.misses.remove(&h.to_string());
        self.memory.insert(h.to_string(), rec.clone());
        rec
    }

    /// The record for a handle (memory, then the database), or `None` if it was
    /// never seen. Mirrors `CountryStore.get`.
    pub fn get(&mut self, handle: &str) -> Option<Record> {
        let h = normalize(handle)?;
        if let Some(rec) = self.memory.get(&h) {
            return Some(rec.clone());
        }
        if self.misses.contains(&h) {
            return None;
        }
        let rec = Self::select_record(&self.conn.lock().unwrap(), &h);
        match rec {
            Some(r) => {
                self.memory.insert(h.clone(), r.clone());
                Some(r)
            }
            None => {
                self.misses.insert(h, ());
                None
            }
        }
    }

    /// The known country of a handle, or `None`. Never touches the network.
    pub fn country(&mut self, handle: &str) -> Option<String> {
        self.get(handle).and_then(|r| r.country)
    }

    /// Puts a handle's record into the memory cache (used by bulk pushes).
    /// The known country of a handle, read-only (memory, then the database; no caching).
    pub fn peek_country(&self, handle: &str) -> Option<String> {
        let h = normalize(handle)?;
        if let Some(rec) = self.memory.peek(&h) {
            return rec.country.clone();
        }
        Self::select_record(&self.conn.lock().unwrap(), &h).and_then(|r| r.country)
    }

    pub fn put_memory(&mut self, handle: &str, rec: Record) {
        if let Some(h) = normalize(handle) {
            self.misses.remove(&h);
            self.memory.insert(h, rec);
        }
    }

    /// X's own answer. Returns whether the known country changed, mirroring
    /// `CountryStore.putFromX`.
    pub fn put_from_x(&mut self, handle: &str, country: Option<&str>, accurate: bool) -> bool {
        let Some(h) = normalize(handle) else { return false };
        let mut rec = self.edit(&h);
        let now = now_ms();
        rec.x_asked_at = now;
        let mut changed = false;
        if let Some(country) = country {
            if !country.is_empty() {
                changed = rec.country.as_deref() != Some(country);
                rec.country = Some(country.to_string());
                rec.source = Some("x".to_string());
                rec.accurate = accurate;
                rec.x_answered_at = now;
            }
        }
        Self::save(&self.conn.lock().unwrap(), &h, &rec);
        self.memory.insert(h, rec);
        changed
    }

    /// The shared cache's answer; a known country is never replaced by an
    /// unknown one and X's own answer is never overwritten. Mirrors
    /// `CountryStore.putFromCloud`.
    pub fn put_from_cloud(&mut self, handle: &str, country: Option<&str>, accurate: bool) -> bool {
        let Some(h) = normalize(handle) else { return false };
        let mut rec = self.edit(&h);
        rec.cloud_asked_at = now_ms();
        let mut changed = false;
        if let Some(country) = country {
            if !country.is_empty() && rec.source.as_deref() != Some("x") {
                changed = rec.country.as_deref() != Some(country);
                rec.country = Some(country.to_string());
                rec.source = Some("cloud".to_string());
                rec.accurate = accurate;
            }
        }
        Self::save(&self.conn.lock().unwrap(), &h, &rec);
        self.memory.insert(h, rec);
        changed
    }

    pub fn mark_contributed(&mut self, handle: &str, country: &str) {
        let Some(h) = normalize(handle) else { return };
        let mut rec = self.edit(&h);
        rec.contributed_at = now_ms();
        rec.contributed_country = Some(country.to_string());
        Self::save(&self.conn.lock().unwrap(), &h, &rec);
        self.memory.insert(h, rec);
    }

    pub fn mark_x_asked(&mut self, handle: &str) {
        self.mark_x_asked_at(handle, now_ms());
    }

    /// When X counts as asked: an error answer is retried after an hour instead of in 30 days.
    pub fn mark_x_asked_at(&mut self, handle: &str, at: i64) {
        let Some(h) = normalize(handle) else { return };
        let mut rec = self.edit(&h);
        rec.x_asked_at = at;
        Self::save(&self.conn.lock().unwrap(), &h, &rec);
        self.memory.insert(h, rec);
    }

    /// Whether the shared cache should be asked about a handle now.
    pub fn needs_cloud(&mut self, handle: &str, now: i64) -> bool {
        match self.get(handle) {
            None => true,
            Some(rec) => rec.country.is_none() && now - rec.cloud_asked_at >= CLOUD_RETRY_MS,
        }
    }

    /// Whether X should be asked about a handle now.
    pub fn needs_x(&mut self, handle: &str, now: i64) -> bool {
        match self.get(handle) {
            Some(rec) => {
                rec.country.is_none() && rec.cloud_asked_at > 0 && now - rec.x_asked_at >= X_RETRY_MS
            }
            None => false,
        }
    }

    pub fn count(&self) -> i32 {
        self.conn.lock().unwrap()
            .query_row("SELECT COUNT(*) FROM countries WHERE co IS NOT NULL", [], |r| r.get(0))
            .unwrap_or(0)
    }

    pub fn clear(&mut self) {
        self.memory.clear();
        self.misses.clear();
        let _ = self.conn.lock().unwrap().execute("DELETE FROM countries", []);
    }

    /// Remembers that an account follows you. Returns whether it is new.
    pub fn add_follower(&mut self, handle: &str) -> bool {
        let Some(h) = normalize(handle) else { return false };
        if !self.followers.insert(h.clone()) {
            return false;
        }
        let _ = self.conn.lock().unwrap().execute("INSERT OR IGNORE INTO followers (h) VALUES (?1)", params![h]);
        true
    }

    /// A post deleted from this app (kept across launches, the newest 500).
    pub fn add_deleted(&mut self, id: i64) {
        if !self.deleted.insert(id) {
            return;
        }
        let conn = self.conn.lock().unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
        let _ = conn.execute("INSERT OR REPLACE INTO deleted_posts (id, t) VALUES (?1, ?2)", params![id, now]);
        let _ = conn.execute(
            "DELETE FROM deleted_posts WHERE id NOT IN (SELECT id FROM deleted_posts ORDER BY t DESC LIMIT ?1)",
            params![DELETED_CAP],
        );
    }

    pub fn is_deleted(&self, id: i64) -> bool {
        self.deleted.contains(&id)
    }

    pub fn is_follower(&self, handle: &str) -> bool {
        normalize(handle).is_some_and(|h| self.followers.contains(&h))
    }

    pub fn follower_count(&self) -> i32 {
        self.followers.len() as i32
    }

    /// All handles with a known country, for the initial memory warm-up.
    pub fn all_known(&self) -> Vec<(String, String)> {
        let conn = self.conn.lock().unwrap();
        let Ok(mut stmt) = conn.prepare("SELECT h, co FROM countries WHERE co IS NOT NULL")
        else {
            return Vec::new();
        };
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)));
        match rows {
            Ok(iter) => iter.filter_map(Result::ok).collect(),
            Err(_) => Vec::new(),
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_v1_unknowns_and_learns_followers() {
        let dir = std::env::temp_dir().join(format!("piko-core-test3-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("c.db");
        let _ = std::fs::remove_file(&path);
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch("CREATE TABLE countries (h TEXT PRIMARY KEY, co TEXT, src TEXT, acc INTEGER, cq INTEGER, xq INTEGER, xa INTEGER, ct INTEGER, cco TEXT); \
                INSERT INTO countries VALUES ('u', NULL, NULL, 1, 5, 6, 0, 0, NULL); \
                INSERT INTO countries VALUES ('k', 'Yemen', 'x', 1, 5, 6, 7, 0, NULL); PRAGMA user_version = 1;").unwrap();
        }
        let mut db = CountryDb::open(path.to_str().unwrap()).unwrap();
        let u = db.get("u").unwrap();
        assert_eq!((u.cloud_asked_at, u.x_asked_at), (0, 0));
        let k = db.get("k").unwrap();
        assert_eq!((k.cloud_asked_at, k.x_asked_at), (5, 6));
        assert!(db.add_follower("@Fan"));
        assert!(!db.add_follower("fan"));
        assert!(db.is_follower("FAN"));
        assert_eq!(db.follower_count(), 1);
    }

    /// A fresh database per test (tests run in parallel).
    fn tmpdb() -> CountryDb {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("piko-core-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        CountryDb::open(dir.join("c.db").to_str().unwrap()).unwrap()
    }

    #[test]
    fn normalizes_handles() {
        assert_eq!(normalize("  @Alice_01 "), Some("alice_01".to_string()));
        assert_eq!(normalize("no-hyphens"), None);
        assert_eq!(normalize(""), None);
        assert_eq!(normalize(&"x".repeat(21)), None);
    }

    #[test]
    fn x_and_cloud_sources() {
        let mut db = tmpdb();
        assert!(db.put_from_x("alice", Some("Saudi Arabia"), true));
        assert_eq!(db.country("alice").as_deref(), Some("Saudi Arabia"));
        // Cloud does not overwrite X's answer.
        assert!(!db.put_from_cloud("alice", Some("France"), false));
        assert_eq!(db.country("alice").as_deref(), Some("Saudi Arabia"));
        // Cloud fills an unknown handle.
        assert!(db.put_from_cloud("bob", Some("France"), false));
        assert_eq!(db.country("bob").as_deref(), Some("France"));
        assert!(!db.needs_cloud("bob", now_ms()));
    }

    #[test]
    fn misses_are_remembered() {
        let mut db = tmpdb();
        assert!(db.get("carol").is_none());
        assert!(db.get("carol").is_none()); // from the misses cache
        db.put_from_x("carol", None, true);
        assert!(db.get("carol").is_some()); // x asked, still unknown country
    }

    #[test]
    fn persists_across_reopen() {
        let dir = std::env::temp_dir().join(format!("piko-core-test2-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("c.db");
        {
            let mut db = CountryDb::open(path.to_str().unwrap()).unwrap();
            db.put_from_x("dave", Some("Yemen"), true);
        }
        let mut db = CountryDb::open(path.to_str().unwrap()).unwrap();
        assert_eq!(db.country("dave").as_deref(), Some("Yemen"));
    }
}
