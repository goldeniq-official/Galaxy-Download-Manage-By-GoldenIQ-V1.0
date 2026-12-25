// SPDX-License-Identifier: RPL-1.5
//! SQLite store (§08 data, D-01, D-02, N-04). WAL + synchronous=NORMAL. Migrations run in one transaction
//! each, after a backup, and are tracked in `user_version`; a database from a newer GDM opens read-only.
//! `quick_check` at open; a corrupt database is quarantined with its -wal/-shm and the newest backup that
//! passes `quick_check` is restored. Backups: `VACUUM INTO` a temporary file, check it, rename; keep 7.
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const KEEP_BACKUPS: usize = 7;
pub const BACKUP_EVERY: Duration = Duration::from_secs(24 * 3600);

const MIGRATIONS: &[&str] = &[
    // 1: G5 core schema
    r#"
    CREATE TABLE dirs(id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE);
    CREATE TABLE jobs(
        id TEXT PRIMARY KEY, url TEXT NOT NULL, final_url TEXT, referrer TEXT, name TEXT NOT NULL,
        dir_id INTEGER NOT NULL REFERENCES dirs(id), state TEXT NOT NULL, size INTEGER, done INTEGER NOT NULL DEFAULT 0,
        validator TEXT, sha256_expected TEXT, sha256 TEXT, epoch INTEGER NOT NULL DEFAULT 0,
        unverified INTEGER NOT NULL DEFAULT 0, protection TEXT, error_code TEXT, file_id TEXT,
        allow_private TEXT, created_at INTEGER NOT NULL, finished_at INTEGER, flags INTEGER NOT NULL DEFAULT 0);
    CREATE TABLE segments(
        job_id TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE, start INTEGER NOT NULL, end_excl INTEGER NOT NULL,
        committed INTEGER NOT NULL, PRIMARY KEY(job_id, start),
        CHECK(start < end_excl AND start <= committed AND committed <= end_excl));
    CREATE TABLE names(dir_id INTEGER NOT NULL, name_key TEXT NOT NULL, job_id TEXT NOT NULL, UNIQUE(dir_id, name_key));
    CREATE TABLE history(id INTEGER PRIMARY KEY, job_id TEXT NOT NULL, at INTEGER NOT NULL, event TEXT NOT NULL, detail TEXT);
    CREATE INDEX history_job ON history(job_id);
    "#,
    // 2: finalisation intent (council G5): the name the file is being published under, recorded with its
    //    hash before the rename, so a crash between rename and "complete" is reconciled, never re-downloaded
    "ALTER TABLE jobs ADD COLUMN target TEXT;",
    // 3: G6 UI: description (Properties, P1 #26) and full-text search over name/url/description (D-03).
    //    trigram: Khmer has no spaces between words, so word tokenizers cannot find a substring
    r#"
    ALTER TABLE jobs ADD COLUMN description TEXT;
    CREATE VIRTUAL TABLE jobs_fts USING fts5(name, url, description, content='jobs', content_rowid='rowid', tokenize='trigram');
    INSERT INTO jobs_fts(rowid, name, url, description) SELECT rowid, name, url, description FROM jobs;
    CREATE TRIGGER jobs_fts_ai AFTER INSERT ON jobs BEGIN
        INSERT INTO jobs_fts(rowid, name, url, description) VALUES (new.rowid, new.name, new.url, new.description); END;
    CREATE TRIGGER jobs_fts_ad AFTER DELETE ON jobs BEGIN
        INSERT INTO jobs_fts(jobs_fts, rowid, name, url, description) VALUES ('delete', old.rowid, old.name, old.url, old.description); END;
    CREATE TRIGGER jobs_fts_au AFTER UPDATE OF name, url, description ON jobs BEGIN
        INSERT INTO jobs_fts(jobs_fts, rowid, name, url, description) VALUES ('delete', old.rowid, old.name, old.url, old.description);
        INSERT INTO jobs_fts(rowid, name, url, description) VALUES (new.rowid, new.name, new.url, new.description); END;
    "#,
    // 4: G7 queues (F08). queue = queue id (NULL = not in a queue), qpos = order inside it; replaces = file id
    //    of the published file a sync re-download may replace (only that file object); queue_claims = one row
    //    per scheduled occurrence that was started (Q-03: a key runs once, claimed in the same database)
    r#"
    ALTER TABLE jobs ADD COLUMN queue TEXT;
    ALTER TABLE jobs ADD COLUMN qpos INTEGER;
    ALTER TABLE jobs ADD COLUMN replaces TEXT;
    ALTER TABLE jobs ADD COLUMN retries INTEGER NOT NULL DEFAULT 0;
    CREATE INDEX jobs_queue ON jobs(queue, qpos);
    CREATE TABLE queue_claims(queue TEXT NOT NULL, key TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY(queue, key));
    "#,
    // 5: G7 refresh address (F06, R-01/R-02): a ticket per job, 10 minutes, bound to the browser that will
    //    see the new link and to the page's site; it lives here (not in the extension's worker, R-02)
    r#"
    CREATE TABLE refresh_tickets(job_id TEXT PRIMARY KEY, browser TEXT NOT NULL, site TEXT NOT NULL, expires INTEGER NOT NULL);
    "#,
    // 6: millions of rows (docs/v2/scale.md). The list is paged, sorted, filtered and counted in SQL: cat = smart
    //    folder id (NULL = not worked out yet: the app fills it from ext + host, and again when the folders change).
    //    Every sort has an index ([cat,] key, state): the view's filter is read from the index and a page deep in
    //    the list is a walk over index entries, never a sort. Partial indexes hold the few unfinished rows. A new
    //    name or address clears cat.
    r#"
    ALTER TABLE jobs ADD COLUMN cat TEXT;
    ALTER TABLE jobs ADD COLUMN ext TEXT;
    ALTER TABLE jobs ADD COLUMN host TEXT;
    CREATE INDEX jobs_added ON jobs(created_at, state);
    CREATE INDEX jobs_name ON jobs(name COLLATE NOCASE, state);
    CREATE INDEX jobs_size ON jobs(size, state);
    CREATE INDEX jobs_prog ON jobs((CASE WHEN state IN ('complete', 'unprotected') THEN 2.0 WHEN size > 0 THEN done * 1.0 / size ELSE 0 END), state);
    CREATE INDEX jobs_cat ON jobs(cat, state);
    CREATE INDEX jobs_kind ON jobs(ext, host);
    CREATE INDEX jobs_open ON jobs(created_at) WHERE state NOT IN ('complete', 'unprotected');
    CREATE INDEX jobs_open_url ON jobs(url) WHERE state NOT IN ('complete', 'unprotected', 'blocked');
    CREATE TRIGGER jobs_cat_au AFTER UPDATE OF name, url ON jobs BEGIN UPDATE jobs SET cat = NULL WHERE rowid = new.rowid; END;
    "#,
];

/// the smart folder's sort indexes (made after migration 6 fills cat, see `cat_indexes`)
const CAT_INDEXES: &[(&str, &str)] = &[
    ("jobs_cat_added", "cat, created_at, state"),
    ("jobs_cat_name", "cat, name COLLATE NOCASE, state"),
    ("jobs_cat_size", "cat, size, state"),
    ("jobs_cat_prog", "cat, (CASE WHEN state IN ('complete', 'unprotected') THEN 2.0 WHEN size > 0 THEN done * 1.0 / size ELSE 0 END), state"),
];

/// a database larger than this is checked (`quick_check`) and backed up daily on a background thread after it
/// opens: on 1M rows both take seconds. A failed background check leaves a marker, and the next start checks
/// before opening (and restores the newest good backup, D-01)
pub const INLINE_CHECK_MAX: u64 = 64 * 1024 * 1024;

/// background integrity check of a large database: 0 running / not needed, 1 ok, 2 failed
pub const CHECK_FAILED: u8 = 2;

const DONE: &str = "('complete', 'unprotected')";
const PROG: &str = "(CASE WHEN state IN ('complete', 'unprotected') THEN 2.0 WHEN size > 0 THEN done * 1.0 / size ELSE 0 END)";

/// what the list shows: `view` = all | unfinished | done | cat:<id> | q:<queue id>; `q` = search text;
/// `sort` = name | size | progress | added | speed | eta (speed/eta: downloading rows first, then newest)
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
pub struct ListQ {
    #[serde(default)]
    pub view: String,
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub sort: Option<String>,
    #[serde(default)]
    pub desc: bool,
}

/// sidebar numbers: every row, unfinished, finished, per smart folder (NULL cat counted as "")
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct Counts {
    pub all: u64,
    pub unfinished: u64,
    pub done: u64,
    pub cats: std::collections::BTreeMap<String, u64>,
}

type Sql = (String, Vec<rusqlite::types::Value>);

impl ListQ {
    /// WHERE clause and its values (search text and ids are always bound, never spliced)
    fn filter(&self) -> Sql {
        use rusqlite::types::Value;
        let mut w = vec!["1".to_string()];
        let mut v: Vec<Value> = vec![];
        match self.view.as_str() {
            "unfinished" => w.push(format!("state NOT IN {DONE}")),
            "done" => w.push(format!("state IN {DONE}")),
            s if s.starts_with("cat:") => {
                w.push("cat = ?".into());
                v.push(Value::Text(s[4..].into()));
            }
            s if s.starts_with("q:") => {
                w.push("queue = ?".into());
                v.push(Value::Text(s[2..].into()));
            }
            _ => {}
        }
        if let Some(q) = self.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
            // trigram FTS from 3 characters (Khmer has no spaces between words); shorter: a LIKE scan
            if q.chars().count() >= 3 {
                w.push("rowid IN (SELECT rowid FROM jobs_fts WHERE jobs_fts MATCH ?)".into());
                v.push(Value::Text(format!("\"{}\"", q.replace('"', "\"\""))));
            } else {
                w.push("(name LIKE ? ESCAPE '!' OR url LIKE ? ESCAPE '!' OR description LIKE ? ESCAPE '!')".to_string());
                let p = format!("%{}%", q.replace('!', "!!").replace('%', "!%").replace('_', "!_"));
                v.extend([Value::Text(p.clone()), Value::Text(p.clone()), Value::Text(p)]);
            }
        }
        (w.join(" AND "), v)
    }

    /// ORDER BY: a queue keeps its own order; ties break by rowid so pages never overlap
    fn order(&self) -> String {
        if self.view.starts_with("q:") {
            return "qpos, rowid".into();
        }
        let d = if self.desc { "DESC" } else { "ASC" };
        // ..., state, rowid: the same column order as the indexes, so SQLite walks them instead of sorting
        let key = match self.sort.as_deref() {
            Some("name") => "name COLLATE NOCASE".to_string(),
            Some("size") => "size".into(),
            Some("progress") => PROG.into(),
            Some("added") => "created_at".into(),
            // no sort (and speed/eta below the downloading rows): newest first, IDM's "added"
            _ => return "created_at DESC, state DESC, rowid DESC".into(),
        };
        format!("{key} {d}, state {d}, rowid {d}")
    }

    /// speed/eta: the downloading rows come first (the window orders them by live speed)
    fn live_first(&self) -> bool {
        !self.view.starts_with("q:") && matches!(self.sort.as_deref(), Some("speed" | "eta"))
    }
}
pub const SCHEMA: i64 = MIGRATIONS.len() as i64;

/// `jobs.flags` bit: the `<url>.sha256` lookup finished (found or not). Unset = it still has to run before the file
/// may be published (a pause or crash before its reply leaves it unset)
pub const SIDECAR_CHECKED: i64 = 1;
/// jobs.flags: the file came from a form (POST) that GDM sent once; it is never sent again by itself and never
/// turned into a GET (a new address from Refresh clears it: that one is a plain link)
pub const POST_ONCE: i64 = 2;
/// jobs.flags: the row is a video whose `url` is its web page (downloading it again looks the page up again)
pub const MEDIA: i64 = 4;
/// `jobs.flags`: it came from a private window of the browser
pub const PRIVATE: i64 = 8;

#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub id: String,
    pub url: String,
    pub final_url: Option<String>,
    pub referrer: Option<String>,
    pub name: String,
    pub dir: PathBuf,
    pub dir_id: i64,
    pub state: String,
    pub size: Option<u64>,
    pub done: u64,
    pub validator: Option<String>,
    pub sha256_expected: Option<String>,
    pub sha256: Option<String>,
    pub epoch: u64,
    pub unverified: bool,
    pub protection: Option<String>,
    pub error_code: Option<String>,
    pub file_id: Option<String>,
    pub allow_private: Option<String>,
    pub target: Option<String>,
    pub replaces: Option<String>,
}

/// one row of the main list (the UI never sees file ids, intents or validators)
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub url: String,
    pub dir: String,
    pub state: String,
    pub size: Option<u64>,
    pub done: u64,
    pub unverified: bool,
    pub protection: Option<String>,
    pub error_code: Option<String>,
    pub sha256: Option<String>,
    pub description: Option<String>,
    pub created_at: i64,
    pub finished_at: Option<i64>,
    pub queue: Option<String>,
    pub qpos: Option<i64>,
    pub retries: u32,
    /// smart folder id (None = not worked out yet)
    pub cat: Option<String>,
    /// when it last began to download (IDM "Last try date"); None = never
    pub tried_at: Option<i64>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct OpenReport {
    pub restored_from: Option<PathBuf>,
    pub quarantined: Option<PathBuf>,
    pub read_only: bool,
    pub migrated_from: Option<i64>,
    pub backup_made: Option<PathBuf>,
}

pub struct Store {
    pub conn: Connection,
    pub path: PathBuf,
    pub read_only: bool,
    /// a large database's background quick_check: 0 running or not needed, 1 ok, CHECK_FAILED
    pub check: std::sync::Arc<std::sync::atomic::AtomicU8>,
}

fn recheck_marker(db: &Path) -> PathBuf {
    PathBuf::from(format!("{}.recheck", db.display()))
}

const COLS: &str = "j.id, j.name, j.url, d.path, j.state, j.size, j.done, j.unverified, j.protection, j.error_code, j.sha256, j.description, j.created_at, j.finished_at, j.queue, j.qpos, j.retries, j.cat, \
    (SELECT MAX(h.at) FROM history h WHERE h.job_id = j.id AND h.event = 'downloading')";

fn map_row(r: &rusqlite::Row) -> rusqlite::Result<Row> {
    Ok(Row {
        id: r.get(0)?,
        name: r.get(1)?,
        url: r.get(2)?,
        dir: r.get(3)?,
        state: r.get(4)?,
        size: r.get::<_, Option<i64>>(5)?.map(|v| v as u64),
        done: r.get::<_, i64>(6)? as u64,
        unverified: r.get(7)?,
        protection: r.get(8)?,
        error_code: r.get(9)?,
        sha256: r.get(10)?,
        description: r.get(11)?,
        created_at: r.get(12)?,
        finished_at: r.get(13)?,
        queue: r.get(14)?,
        qpos: r.get(15)?,
        retries: r.get::<_, i64>(16)? as u32,
        cat: r.get(17)?,
        tried_at: r.get(18)?,
    })
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn quick_ok(c: &Connection) -> bool {
    c.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).is_ok_and(|s| s == "ok")
}

fn backup_dir(db: &Path) -> PathBuf {
    db.with_file_name("backups")
}

/// newest first
pub fn backups(db: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(backup_dir(db))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("gdm-") && n.ends_with(".db")))
        .collect();
    v.sort();
    v.reverse();
    v
}

fn sidecars(db: &Path) -> [PathBuf; 3] {
    let s = db.to_string_lossy();
    [db.to_path_buf(), PathBuf::from(format!("{s}-wal")), PathBuf::from(format!("{s}-shm"))]
}

impl Store {
    pub fn open(db: &Path) -> Result<(Store, OpenReport), String> {
        let mut rep = OpenReport::default();
        if let Some(d) = db.parent() {
            std::fs::create_dir_all(d).map_err(err)?;
        }
        // a small database (or one whose last background check failed) is checked before it is used; a large one
        // opens at once and is checked on a background thread (INLINE_CHECK_MAX)
        let marker = recheck_marker(db);
        let inline = marker.exists() || std::fs::metadata(db).map_or(true, |m| m.len() <= INLINE_CHECK_MAX);
        let conn = match Self::try_open(db, inline) {
            Ok(Some(c)) => c,
            // busy, locked, no access, disk error: the file is not proven corrupt and is never moved away (a second
            // GDM starting while the first one holds the database used to quarantine the live list)
            Err(e) => return Err(format!("database not available: {e}")),
            Ok(None) => {
                // D-01: quarantine db + wal + shm together, then restore the newest backup that checks out
                let tag = format!("corrupt-{}", now());
                for p in sidecars(db) {
                    if p.exists() {
                        std::fs::rename(&p, format!("{}.{tag}", p.display())).map_err(err)?;
                    }
                }
                rep.quarantined = Some(PathBuf::from(format!("{}.{tag}", db.display())));
                for b in backups(db) {
                    let ok = Connection::open_with_flags(&b, OpenFlags::SQLITE_OPEN_READ_ONLY).is_ok_and(|c| quick_ok(&c));
                    if ok && std::fs::copy(&b, db).is_ok() {
                        rep.restored_from = Some(b);
                        break;
                    }
                }
                Self::try_open(db, true)?.ok_or("database unusable after restore")?
            }
        };
        if inline {
            let _ = std::fs::remove_file(&marker);
        }
        let mut st = Store { conn, path: db.to_path_buf(), read_only: false, check: Default::default() };
        let v: i64 = st.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(err)?;
        if v > SCHEMA {
            // D-02: written by a newer GDM: never migrate down, never write
            st.read_only = true;
            rep.read_only = true;
            st.conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
            return Ok((st, rep));
        }
        if v > 0 && v < SCHEMA {
            rep.backup_made = Some(st.backup()?);
        }
        for (i, m) in MIGRATIONS.iter().enumerate().skip(v as usize) {
            let tx = st.conn.transaction().map_err(err)?;
            tx.execute_batch(m).map_err(err)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64).map_err(err)?;
            tx.commit().map_err(err)?;
        }
        if v != SCHEMA {
            rep.migrated_from = Some(v);
        }
        if inline {
            if rep.backup_made.is_none() {
                rep.backup_made = st.backup_if_due()?;
            }
        } else {
            let (path, check) = (st.path.clone(), st.check.clone());
            std::thread::spawn(move || {
                let ok = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).is_ok_and(|c| quick_ok(&c));
                if !ok {
                    // D-01 at the next start: check first, quarantine and restore the newest good backup
                    let _ = std::fs::write(recheck_marker(&path), b"quick_check failed");
                    check.store(CHECK_FAILED, std::sync::atomic::Ordering::Relaxed);
                    return;
                }
                check.store(1, std::sync::atomic::Ordering::Relaxed);
                if let Ok(Some(conn)) = Self::try_open(&path, false) {
                    let _ = Store { conn, path, read_only: false, check }.backup_if_due();
                }
            });
        }
        Ok((st, rep))
    }

    /// a second, read-only connection to the same database (the list reads through it)
    pub fn reader(&self) -> Result<Store, String> {
        let conn = Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(err)?;
        conn.pragma_update(None, "cache_size", -32000i64).map_err(err)?;
        Ok(Store { conn, path: self.path.clone(), read_only: true, check: self.check.clone() })
    }

    /// Ok(Some) usable, Ok(None) proven corrupt (SQLite says corrupt / not a database, or quick_check fails),
    /// Err anything else (busy, locked, permission, I/O): only Ok(None) may lead to quarantine (D-01)
    fn try_open(db: &Path, check: bool) -> Result<Option<Connection>, String> {
        let corrupt =
            |e: &rusqlite::Error| matches!(e.sqlite_error_code(), Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase));
        let step = |r: rusqlite::Result<()>| -> Result<bool, String> {
            match r {
                Ok(()) => Ok(true),
                Err(e) if corrupt(&e) => Ok(false),
                Err(e) => Err(e.to_string()),
            }
        };
        let c = match Connection::open(db) {
            Ok(c) => c,
            Err(e) if corrupt(&e) => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        c.busy_timeout(Duration::from_secs(10)).map_err(err)?;
        // cache 32 MB (default 2 MB): a million rows' index pages thrashed it (filling the smart folder column
        // took 16 min on a hard disk)
        for (k, v) in [("journal_mode", "WAL"), ("synchronous", "NORMAL"), ("foreign_keys", "ON")] {
            if !step(c.pragma_update(None, k, v))? {
                return Ok(None);
            }
        }
        c.pragma_update(None, "cache_size", -32000i64).map_err(err)?;
        if !check {
            return Ok(Some(c));
        }
        match c.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)) {
            Ok(s) if s == "ok" => Ok(Some(c)),
            Ok(_) => Ok(None),
            Err(e) if corrupt(&e) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    /// VACUUM INTO a temporary file, quick_check it, then publish under its final name; keep 7
    pub fn backup(&self) -> Result<PathBuf, String> {
        let d = backup_dir(&self.path);
        std::fs::create_dir_all(&d).map_err(err)?;
        // fixed-width nanoseconds: the name sorts by time (two backups in one second must not swap order)
        let mut t = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        while d.join(format!("gdm-{t:024}.db")).exists() {
            t += 1;
        }
        let name = format!("gdm-{t:024}.db");
        let fin = d.join(&name);
        let tmp = d.join(format!("{name}.tmp"));
        let _ = std::fs::remove_file(&tmp);
        self.conn.execute("VACUUM INTO ?1", params![tmp.to_string_lossy()]).map_err(err)?;
        let ok = Connection::open_with_flags(&tmp, OpenFlags::SQLITE_OPEN_READ_ONLY).is_ok_and(|c| quick_ok(&c));
        if !ok {
            let _ = std::fs::remove_file(&tmp);
            return Err("backup failed quick_check".into());
        }
        std::fs::rename(&tmp, &fin).map_err(err)?;
        for old in backups(&self.path).into_iter().skip(KEEP_BACKUPS) {
            let _ = std::fs::remove_file(old);
        }
        Ok(fin)
    }

    /// daily: a backup when the newest one is older than 24 h (or there is none)
    pub fn backup_if_due(&self) -> Result<Option<PathBuf>, String> {
        if self.read_only {
            return Ok(None);
        }
        let due = backups(&self.path)
            .first()
            .and_then(|b| std::fs::metadata(b).ok()?.modified().ok())
            .is_none_or(|t| t.elapsed().unwrap_or_default() >= BACKUP_EVERY);
        if due {
            self.backup().map(Some)
        } else {
            Ok(None)
        }
    }

    pub fn dir_id(&self, dir: &Path) -> Result<i64, String> {
        let p = dir.to_string_lossy().to_string();
        self.conn.execute("INSERT OR IGNORE INTO dirs(path) VALUES (?1)", params![p]).map_err(err)?;
        self.conn.query_row("SELECT id FROM dirs WHERE path = ?1", params![p], |r| r.get(0)).map_err(err)
    }

    pub fn dirs(&self) -> Result<Vec<PathBuf>, String> {
        let mut q = self.conn.prepare("SELECT path FROM dirs").map_err(err)?;
        let v = q.query_map([], |r| r.get::<_, String>(0)).map_err(err)?.flatten().map(PathBuf::from).collect();
        Ok(v)
    }

    /// N-04: reserve a unique name (case-insensitive like Windows) and insert the job in ONE transaction.
    /// `taken(name)` reports a file already on disk (final name or its .part).
    pub fn insert_job(&mut self, j: &Job, taken: &dyn Fn(&str) -> bool) -> Result<String, String> {
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(err)?;
        let name = Self::insert_tx(&tx, j, taken)?;
        tx.commit().map_err(err)?;
        Ok(name)
    }

    /// I-04: many jobs in ONE transaction (a batch of 10 000 is one commit, all or nothing)
    /// `flags` (`jobs.flags`) are written in the same transaction: a row never exists without them (POST_ONCE)
    pub fn insert_jobs(&mut self, jobs: &[Job], taken: &dyn Fn(&Job, &str) -> bool, flags: i64) -> Result<Vec<String>, String> {
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(err)?;
        let mut names = Vec::with_capacity(jobs.len());
        for j in jobs {
            names.push(Self::insert_tx(&tx, j, &|n| taken(j, n))?);
            if flags != 0 {
                tx.execute("UPDATE jobs SET flags = ?2 WHERE id = ?1", params![j.id, flags]).map_err(err)?;
            }
        }
        tx.commit().map_err(err)?;
        Ok(names)
    }

    fn insert_tx(tx: &rusqlite::Transaction, j: &Job, taken: &dyn Fn(&str) -> bool) -> Result<String, String> {
        let mut chosen = None;
        for n in 0..10_000u32 {
            let cand = if n == 0 { j.name.clone() } else { crate::name::with_counter(&j.name, n) };
            if taken(&cand) {
                continue;
            }
            if n == 0 && j.replaces.is_some() {
                // the name's file is to be replaced: a finished download that still holds the name gives it up
                tx.execute(
                    "DELETE FROM names WHERE dir_id = ?1 AND name_key = ?2 AND job_id IN (SELECT id FROM jobs WHERE state IN ('complete', 'unprotected'))",
                    params![j.dir_id, name_key(&j.name)],
                )
                .map_err(err)?;
            }
            if tx
                .execute("INSERT OR IGNORE INTO names(dir_id, name_key, job_id) VALUES (?1, ?2, ?3)", params![j.dir_id, name_key(&cand), j.id])
                .map_err(err)?
                == 1
            {
                chosen = Some(cand);
                break;
            }
        }
        let name = chosen.ok_or("no free name")?;
        tx.execute(
            "INSERT INTO jobs(id, url, final_url, referrer, name, dir_id, state, size, done, validator, sha256_expected, epoch, unverified, allow_private, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![j.id, j.url, j.final_url, j.referrer, name, j.dir_id, j.state, j.size.map(|s| s as i64), j.done as i64, j.validator, j.sha256_expected, j.epoch as i64, j.unverified, j.allow_private, now()],
        ).map_err(err)?;
        if j.replaces.is_some() && name == j.name {
            tx.execute("UPDATE jobs SET replaces = ?2 WHERE id = ?1", params![j.id, j.replaces]).map_err(err)?;
        }
        tx.execute("INSERT INTO history(job_id, at, event) VALUES (?1, ?2, 'added')", params![j.id, now()]).map_err(err)?;
        Ok(name)
    }

    pub fn job(&self, id: &str) -> Result<Option<Job>, String> {
        self.conn.query_row(
            "SELECT j.id, j.url, j.final_url, j.referrer, j.name, d.path, j.dir_id, j.state, j.size, j.done, j.validator, j.sha256_expected, j.sha256,
                    j.epoch, j.unverified, j.protection, j.error_code, j.file_id, j.allow_private, j.target, j.replaces
             FROM jobs j JOIN dirs d ON d.id = j.dir_id WHERE j.id = ?1",
            params![id],
            |r| Ok(Job {
                id: r.get(0)?, url: r.get(1)?, final_url: r.get(2)?, referrer: r.get(3)?, name: r.get(4)?,
                dir: PathBuf::from(r.get::<_, String>(5)?), dir_id: r.get(6)?, state: r.get(7)?,
                size: r.get::<_, Option<i64>>(8)?.map(|v| v as u64), done: r.get::<_, i64>(9)? as u64, validator: r.get(10)?,
                sha256_expected: r.get(11)?, sha256: r.get(12)?, epoch: r.get::<_, i64>(13)? as u64, unverified: r.get(14)?,
                protection: r.get(15)?, error_code: r.get(16)?, file_id: r.get(17)?, allow_private: r.get(18)?, target: r.get(19)?, replaces: r.get(20)?,
            }),
        ).optional().map_err(err)
    }

    pub fn job_ids(&self) -> Result<Vec<String>, String> {
        let mut q = self.conn.prepare("SELECT id FROM jobs ORDER BY created_at, id").map_err(err)?;
        let v = q.query_map([], |r| r.get(0)).map_err(err)?.flatten().collect();
        Ok(v)
    }

    pub fn segments(&self, id: &str) -> Result<Vec<[u64; 3]>, String> {
        let mut q = self.conn.prepare("SELECT start, end_excl, committed FROM segments WHERE job_id = ?1 ORDER BY start").map_err(err)?;
        let v = q
            .query_map(params![id], |r| Ok([r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64, r.get::<_, i64>(2)? as u64]))
            .map_err(err)?
            .flatten()
            .collect();
        Ok(v)
    }

    /// E-04: called only after FlushFileBuffers succeeded for every offset in `segs`
    pub fn save_checkpoint(
        &mut self,
        id: &str,
        final_url: &str,
        validator: Option<&str>,
        total: Option<u64>,
        epoch: u64,
        segs: &[[u64; 3]],
    ) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(err)?;
        tx.execute("DELETE FROM segments WHERE job_id = ?1", params![id]).map_err(err)?;
        {
            let mut ins = tx.prepare_cached("INSERT INTO segments(job_id, start, end_excl, committed) VALUES (?1, ?2, ?3, ?4)").map_err(err)?;
            for s in segs {
                ins.execute(params![id, s[0] as i64, s[1] as i64, s[2] as i64]).map_err(err)?;
            }
        }
        let done: u64 = segs.iter().map(|s| s[2] - s[0]).sum();
        tx.execute(
            "UPDATE jobs SET final_url = ?2, validator = ?3, size = ?4, epoch = ?5, done = ?6, unverified = ?7 WHERE id = ?1",
            params![id, final_url, validator, total.map(|t| t as i64), epoch as i64, done as i64, validator.is_none()],
        )
        .map_err(err)?;
        tx.commit().map_err(err)
    }

    pub fn set_state(&self, id: &str, state: &str, error: Option<&str>) -> Result<(), String> {
        self.conn.execute("UPDATE jobs SET state = ?2, error_code = ?3 WHERE id = ?1", params![id, state, error]).map_err(err)?;
        self.conn.execute("INSERT INTO history(job_id, at, event, detail) VALUES (?1, ?2, ?3, ?4)", params![id, now(), state, error]).map_err(err)?;
        Ok(())
    }

    pub fn set_file_id(&self, id: &str, fid: &str) -> Result<(), String> {
        self.conn.execute("UPDATE jobs SET file_id = ?2 WHERE id = ?1", params![id, fid]).map(|_| ()).map_err(err)
    }

    /// finalisation intent: state, target name and hash, written before the rename (one statement)
    pub fn set_intent(&self, id: &str, target: &str, sha256: &str) -> Result<(), String> {
        self.conn
            .execute("UPDATE jobs SET state = 'finalizing', target = ?2, sha256 = ?3 WHERE id = ?1", params![id, target, sha256])
            .map(|_| ())
            .map_err(err)
    }

    /// one transaction: final state, name, hash, protection, history, and the published name's reservation
    /// (INSERT OR IGNORE: never takes another job's reservation)
    pub fn finish(&mut self, id: &str, state: &str, name: &str, sha256: &str, protection: &str) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(err)?;
        tx.execute(
            "UPDATE jobs SET state = ?2, name = ?3, target = ?3, sha256 = ?4, protection = ?5, finished_at = ?6, error_code = NULL WHERE id = ?1",
            params![id, state, name, sha256, protection, now()],
        )
        .map_err(err)?;
        tx.execute("INSERT INTO history(job_id, at, event, detail) VALUES (?1, ?2, ?3, ?4)", params![id, now(), state, sha256]).map_err(err)?;
        tx.execute(
            "INSERT OR IGNORE INTO names(dir_id, name_key, job_id) SELECT dir_id, ?2, id FROM jobs WHERE id = ?1",
            params![id, name_key(name)],
        )
        .map_err(err)?;
        tx.commit().map_err(err)
    }

    /// forget every committed offset (new epoch) BEFORE the .part is truncated or replaced (council G5)
    pub fn reset(&mut self, id: &str, epoch: u64) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(err)?;
        tx.execute("DELETE FROM segments WHERE job_id = ?1", params![id]).map_err(err)?;
        tx.execute("UPDATE jobs SET done = 0, epoch = ?2 WHERE id = ?1", params![id, epoch as i64]).map_err(err)?;
        tx.commit().map_err(err)
    }

    /// the newest `limit` rows (CLI list, export, the extension's status)
    pub fn list(&self, q: Option<&str>, limit: usize) -> Result<Vec<Row>, String> {
        self.page(&ListQ { q: q.map(String::from), ..Default::default() }, 0, limit)
    }

    /// the browser popup's recent downloads: never one of a private window
    pub fn recent(&self, limit: usize) -> Result<Vec<Row>, String> {
        let ids =
            self.rowids(&format!("SELECT rowid FROM jobs WHERE flags & {PRIVATE} = 0 ORDER BY created_at DESC, rowid DESC"), &[], limit as i64, 0)?;
        self.rows_at(&ids)
    }

    /// one page of the list: rowids from the indexes first (cheap to skip), then the rows themselves
    pub fn page(&self, lq: &ListQ, offset: usize, limit: usize) -> Result<Vec<Row>, String> {
        let ids = self.page_rowids(lq, offset, limit)?;
        self.rows_at(&ids)
    }

    fn page_rowids(&self, lq: &ListQ, offset: usize, limit: usize) -> Result<Vec<i64>, String> {
        let (w, v) = lq.filter();
        let mut out = vec![];
        let (mut offset, mut limit) = (offset as i64, limit as i64);
        let mut rest = w.clone();
        if lq.live_first() {
            let live = self.rowids(
                &format!("SELECT rowid FROM jobs WHERE {w} AND state NOT IN {DONE} AND state = 'downloading' ORDER BY created_at DESC, rowid DESC"),
                &v,
                -1,
                0,
            )?;
            let n = live.len() as i64;
            out.extend(live.into_iter().skip(offset as usize).take(limit as usize));
            limit -= out.len() as i64;
            offset = (offset - n).max(0);
            rest = format!("{w} AND state <> 'downloading'");
        }
        if limit > 0 {
            out.extend(self.rowids(&format!("SELECT rowid FROM jobs WHERE {rest} ORDER BY {}", lq.order()), &v, limit, offset)?);
        }
        Ok(out)
    }

    fn rowids(&self, sql: &str, v: &[rusqlite::types::Value], limit: i64, offset: i64) -> Result<Vec<i64>, String> {
        let mut st = self.conn.prepare_cached(&format!("{sql} LIMIT ? OFFSET ?")).map_err(err)?;
        let v = v.iter().cloned().chain([limit.into(), offset.into()]);
        let r = st.query_map(rusqlite::params_from_iter(v), |r| r.get(0)).map_err(err)?.collect::<Result<_, _>>().map_err(err);
        r
    }

    fn rows_at(&self, rowids: &[i64]) -> Result<Vec<Row>, String> {
        let mut st =
            self.conn.prepare_cached(&format!("SELECT {COLS} FROM jobs j JOIN dirs d ON d.id = j.dir_id WHERE j.rowid = ?1")).map_err(err)?;
        rowids.iter().filter_map(|id| st.query_row(params![id], map_row).optional().transpose()).collect::<Result<_, _>>().map_err(err)
    }

    /// rows by job id, in the given order (unknown ids are left out)
    pub fn rows(&self, ids: &[String]) -> Result<Vec<Row>, String> {
        let mut st = self.conn.prepare_cached(&format!("SELECT {COLS} FROM jobs j JOIN dirs d ON d.id = j.dir_id WHERE j.id = ?1")).map_err(err)?;
        ids.iter().filter_map(|id| st.query_row(params![id], map_row).optional().transpose()).collect::<Result<_, _>>().map_err(err)
    }

    pub fn count(&self, lq: &ListQ) -> Result<u64, String> {
        let (w, v) = lq.filter();
        let mut st = self.conn.prepare_cached(&format!("SELECT COUNT(*) FROM jobs WHERE {w}")).map_err(err)?;
        st.query_row(rusqlite::params_from_iter(v), |r| r.get::<_, i64>(0)).map(|n| n as u64).map_err(err)
    }

    /// (id, state) of the matching rows in list order, `limit` -1 = all (bulk actions, Shift+click ranges)
    pub fn ids(&self, lq: &ListQ, offset: usize, limit: i64) -> Result<Vec<(String, String)>, String> {
        let (w, v) = lq.filter();
        let sql = format!("SELECT id, state FROM jobs WHERE {w} ORDER BY {} LIMIT ? OFFSET ?", lq.order());
        let mut st = self.conn.prepare_cached(&sql).map_err(err)?;
        let v = v.into_iter().chain([limit.into(), (offset as i64).into()]);
        let r = st.query_map(rusqlite::params_from_iter(v), |r| Ok((r.get(0)?, r.get(1)?))).map_err(err)?.collect::<Result<_, _>>().map_err(err);
        r
    }

    /// ids in a given state set, e.g. the interrupted ones at start or the paused ones for Resume all
    pub fn ids_where(&self, cond: &str) -> Result<Vec<String>, String> {
        let mut st = self.conn.prepare(&format!("SELECT id FROM jobs WHERE {cond}")).map_err(err)?;
        let r = st.query_map([], |r| r.get(0)).map_err(err)?.collect::<Result<_, _>>().map_err(err);
        r
    }

    /// the sidebar's numbers: one GROUP BY over the (cat, state) index
    pub fn counts(&self) -> Result<Counts, String> {
        let mut st = self.conn.prepare_cached(&format!("SELECT cat, state IN {DONE}, COUNT(*) FROM jobs GROUP BY cat, state")).map_err(err)?;
        let mut c = Counts::default();
        let rows = st.query_map([], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, bool>(1)?, r.get::<_, i64>(2)? as u64))).map_err(err)?;
        for x in rows {
            let (cat, done, n) = x.map_err(err)?;
            c.all += n;
            if done {
                c.done += n;
            } else {
                c.unfinished += n;
            }
            *c.cats.entry(cat.unwrap_or_default()).or_default() += n;
        }
        Ok(c)
    }

    /// rows whose smart folder is not worked out yet: (rowid, name, url), at most `n`
    pub fn uncategorized(&self, n: usize) -> Result<Vec<(i64, String, String)>, String> {
        let mut st = self.conn.prepare_cached("SELECT rowid, name, url FROM jobs WHERE cat IS NULL LIMIT ?1").map_err(err)?;
        let r = st.query_map(params![n as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(err)?.collect::<Result<_, _>>().map_err(err);
        r
    }

    /// at least `n` rows without a smart folder (cheap: stops at n)
    pub fn uncategorized_over(&self, n: usize) -> Result<bool, String> {
        let sql = "SELECT COUNT(*) FROM (SELECT 1 FROM jobs WHERE cat IS NULL LIMIT ?1)";
        self.conn.query_row(sql, params![n as i64], |r| r.get::<_, i64>(0)).map(|c| c as usize >= n).map_err(err)
    }

    /// the smart folder sort indexes: dropped before a large fill (keeping them up to date row by row took 23 min
    /// on a million rows, building them is a sort of seconds) and made again after; made if missing
    pub fn cat_indexes(&self, on: bool) -> Result<(), String> {
        for (name, cols) in CAT_INDEXES {
            let sql = if on { format!("CREATE INDEX IF NOT EXISTS {name} ON jobs({cols})") } else { format!("DROP INDEX IF EXISTS {name}") };
            self.conn.execute_batch(&sql).map_err(err)?;
        }
        Ok(())
    }

    /// (rowid, ext, host, cat) in one transaction
    pub fn set_cats(&mut self, v: &[(i64, String, Option<String>, String)]) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(err)?;
        {
            let mut st = tx.prepare_cached("UPDATE jobs SET ext = ?2, host = ?3, cat = ?4 WHERE rowid = ?1").map_err(err)?;
            for (id, ext, host, cat) in v {
                st.execute(params![id, ext, host, cat]).map_err(err)?;
            }
        }
        tx.commit().map_err(err)
    }

    /// the distinct (ext, host) pairs: the smart folder of a row depends on nothing else
    pub fn kinds(&self) -> Result<Vec<(String, Option<String>)>, String> {
        let mut st = self.conn.prepare("SELECT ext, host FROM jobs WHERE ext IS NOT NULL GROUP BY ext, host").map_err(err)?;
        let r = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(err)?.collect::<Result<_, _>>().map_err(err);
        r
    }

    /// the smart folders changed: rows of these (ext, host) pairs move to their new folder; returns rows moved
    pub fn recat(&mut self, v: &[(String, Option<String>, String)]) -> Result<usize, String> {
        let tx = self.conn.transaction().map_err(err)?;
        let mut n = 0;
        {
            let mut st = tx.prepare_cached("UPDATE jobs SET cat = ?3 WHERE ext = ?1 AND host IS ?2 AND cat IS NOT ?3").map_err(err)?;
            for (ext, host, cat) in v {
                n += st.execute(params![ext, host, cat]).map_err(err)?;
            }
        }
        tx.commit().map_err(err)?;
        Ok(n)
    }

    /// forget many finished jobs in ONE transaction (their files stay; nothing on disk to clean up)
    pub fn delete_jobs(&mut self, ids: &[String]) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(err)?;
        for sql in ["DELETE FROM names WHERE job_id = ?1", "DELETE FROM history WHERE job_id = ?1", "DELETE FROM jobs WHERE id = ?1"] {
            let mut st = tx.prepare_cached(sql).map_err(err)?;
            for id in ids {
                st.execute(params![id]).map_err(err)?;
            }
        }
        tx.commit().map_err(err)
    }

    /// a finished file the user moved or renamed: the row, its name reservation and its file identity follow it.
    /// `marked`: Windows still knows there that it came from the Internet; without it the row stops saying so
    pub fn set_place(&mut self, id: &str, dir: &Path, name: &str, file_id: Option<&str>, marked: bool) -> Result<(), String> {
        let d = self.dir_id(dir)?;
        let tx = self.conn.transaction().map_err(err)?;
        tx.execute("UPDATE jobs SET dir_id = ?2, name = ?3, target = ?3, file_id = ?4 WHERE id = ?1", params![id, d, name, file_id]).map_err(err)?;
        if !marked {
            tx.execute("UPDATE jobs SET state = 'unprotected', protection = 'unprotected' WHERE id = ?1 AND state = 'complete'", params![id])
                .map_err(err)?;
        }
        tx.execute("DELETE FROM names WHERE job_id = ?1", params![id]).map_err(err)?;
        tx.execute("INSERT OR IGNORE INTO names(dir_id, name_key, job_id) VALUES (?1, ?2, ?3)", params![d, name_key(name), id]).map_err(err)?;
        tx.commit().map_err(err)
    }

    pub fn flags(&self, id: &str) -> Result<i64, String> {
        self.conn.query_row("SELECT flags FROM jobs WHERE id = ?1", params![id], |r| r.get(0)).map_err(err)
    }

    pub fn set_description(&self, id: &str, text: Option<&str>) -> Result<(), String> {
        self.conn.execute("UPDATE jobs SET description = ?2 WHERE id = ?1", params![id, text]).map(|_| ()).map_err(err)
    }

    /// forget a job: rows, segments (cascade), its name reservation and history
    pub fn delete_job(&mut self, id: &str) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(err)?;
        tx.execute("DELETE FROM names WHERE job_id = ?1", params![id]).map_err(err)?;
        tx.execute("DELETE FROM history WHERE job_id = ?1", params![id]).map_err(err)?;
        tx.execute("DELETE FROM jobs WHERE id = ?1", params![id]).map_err(err)?;
        tx.commit().map_err(err)
    }

    /// seconds a finished job was really downloading: not the time it waited for the user, a queue or a pause. None
    /// when one run has no known end (GDM or the PC stopped in it)
    pub fn busy_secs(&self, id: &str) -> Result<Option<i64>, String> {
        let mut q = self.conn.prepare("SELECT event, at FROM history WHERE job_id = ?1 ORDER BY id").map_err(err)?;
        let v: Vec<(String, i64)> = q.query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(err)?.flatten().collect();
        let (mut sum, mut from) = (Some(0), None);
        for (event, at) in v {
            match event.as_str() {
                "sync-changed" => (sum, from) = (Some(0), None), // a new file
                "added" | "refreshed" | "sync-check" => {}
                "downloading" => {
                    if from.replace(at).is_some() {
                        sum = None;
                    }
                }
                _ => sum = sum.map(|n| n + from.take().map_or(0, |f: i64| (at - f).max(0))),
            }
        }
        Ok(sum)
    }

    pub fn history(&self, id: &str) -> Result<Vec<(String, Option<String>)>, String> {
        let mut q = self.conn.prepare("SELECT event, detail FROM history WHERE job_id = ?1 ORDER BY id").map_err(err)?;
        let v = q.query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(err)?.flatten().collect();
        Ok(v)
    }
}

impl Store {
    /// put jobs at the end of a queue (None = take them out of every queue), in the given order
    pub fn set_queue(&mut self, ids: &[String], queue: Option<&str>) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(err)?;
        let base: i64 = tx.query_row("SELECT COALESCE(MAX(qpos), 0) FROM jobs WHERE queue IS ?1", params![queue], |r| r.get(0)).map_err(err)?;
        for (i, id) in ids.iter().enumerate() {
            let pos = base + 1 + i as i64;
            tx.execute("UPDATE jobs SET queue = ?2, qpos = ?3, retries = 0 WHERE id = ?1", params![id, queue, queue.map(|_| pos)]).map_err(err)?;
        }
        tx.commit().map_err(err)
    }

    pub fn queue_of(&self, id: &str) -> Option<String> {
        self.conn.query_row("SELECT queue FROM jobs WHERE id = ?1", params![id], |r| r.get(0)).ok().flatten()
    }

    /// queue order: ids by qpos
    pub fn queue_jobs(&self, queue: &str) -> Result<Vec<String>, String> {
        let mut q = self.conn.prepare_cached("SELECT id FROM jobs WHERE queue = ?1 ORDER BY qpos, rowid").map_err(err)?;
        let v = q.query_map(params![queue], |r| r.get(0)).map_err(err)?.flatten().collect();
        Ok(v)
    }

    /// the queue's unfinished rows in queue order (the scheduler's view of a queue, every second)
    pub fn queue_open(&self, queue: &str) -> Result<Vec<Row>, String> {
        let mut q = self
            .conn
            .prepare_cached(&format!("SELECT rowid FROM jobs WHERE queue = ?1 AND state NOT IN {DONE} ORDER BY qpos, rowid"))
            .map_err(err)?;
        let ids: Vec<i64> = q.query_map(params![queue], |r| r.get(0)).map_err(err)?.collect::<Result<_, _>>().map_err(err)?;
        self.rows_at(&ids)
    }

    /// a failed job moves to the end of its queue with one more retry counted (IDM, §22)
    pub fn requeue_failed(&mut self, id: &str) -> Result<u32, String> {
        let tx = self.conn.transaction().map_err(err)?;
        tx.execute(
            "UPDATE jobs SET retries = retries + 1, qpos = (SELECT COALESCE(MAX(qpos), 0) + 1 FROM jobs WHERE queue = (SELECT queue FROM jobs WHERE id = ?1)) WHERE id = ?1",
            params![id],
        )
        .map_err(err)?;
        let n: i64 = tx.query_row("SELECT retries FROM jobs WHERE id = ?1", params![id], |r| r.get(0)).map_err(err)?;
        tx.commit().map_err(err)?;
        Ok(n as u32)
    }

    /// Q-03: claim a scheduled occurrence once; false = it was already claimed (started before)
    pub fn claim(&self, queue: &str, key: &str) -> Result<bool, String> {
        let n =
            self.conn.execute("INSERT OR IGNORE INTO queue_claims(queue, key, at) VALUES (?1, ?2, ?3)", params![queue, key, now()]).map_err(err)?;
        Ok(n == 1)
    }

    pub fn last_claim(&self, queue: &str) -> Result<Option<String>, String> {
        self.conn.query_row("SELECT MAX(key) FROM queue_claims WHERE queue = ?1", params![queue], |r| r.get(0)).map_err(err)
    }

    /// sync queue: the finished job downloads again; the new file may replace only the published file object
    /// recorded here (its file id), never another file that took the name meanwhile. The expected hash came from
    /// the old file's `.sha256` sidecar: it is dropped and read again for the new file
    pub fn prepare_resync(&mut self, id: &str) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(err)?;
        tx.execute(
            "UPDATE jobs SET replaces = file_id, state = 'queued', target = NULL, sha256 = NULL, file_id = NULL, done = 0, epoch = epoch + 1,
                    protection = NULL, error_code = NULL, finished_at = NULL, sha256_expected = NULL, flags = flags & ~1 WHERE id = ?1 AND state IN ('complete', 'unprotected')",
            params![id],
        )
        .map_err(err)?;
        tx.execute("DELETE FROM segments WHERE job_id = ?1", params![id]).map_err(err)?;
        tx.execute("INSERT INTO history(job_id, at, event) VALUES (?1, ?2, 'sync-changed')", params![id, now()]).map_err(err)?;
        tx.commit().map_err(err)
    }
}

impl Store {
    pub fn ticket_put(&self, job: &str, browser: &str, site: &str, expires: i64) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO refresh_tickets(job_id, browser, site, expires) VALUES (?1, ?2, ?3, ?4)",
                params![job, browser, site, expires],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// the newest live ticket for this browser and site (expired ones are deleted first); `private`: only a
    /// download of the same kind of window, so the sessions of the two never mix
    pub fn ticket_match(&self, browser: &str, site: &str, private: bool, now: i64) -> Result<Option<String>, String> {
        self.conn.execute("DELETE FROM refresh_tickets WHERE expires <= ?1", params![now]).map_err(err)?;
        self.conn
            .query_row(
                "SELECT job_id FROM refresh_tickets WHERE (browser = ?1 OR browser = '*') AND site = ?2 \
                 AND EXISTS (SELECT 1 FROM jobs j WHERE j.id = job_id AND (j.flags & ?3 != 0) = ?4) ORDER BY expires DESC LIMIT 1",
                params![browser, site, PRIVATE, private],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)
    }

    pub fn ticket_drop(&self, job: &str) -> Result<(), String> {
        self.conn.execute("DELETE FROM refresh_tickets WHERE job_id = ?1", params![job]).map(|_| ()).map_err(err)
    }

    pub fn clear_validator(&self, id: &str) -> Result<(), String> {
        self.conn.execute("UPDATE jobs SET validator = NULL, unverified = 1 WHERE id = ?1", params![id]).map(|_| ()).map_err(err)
    }

    /// the job downloads from a new address from now on (refresh confirmed)
    pub fn set_url(&self, id: &str, url: &str) -> Result<(), String> {
        self.conn
            .execute("UPDATE jobs SET url = ?2, final_url = ?2, error_code = NULL, flags = flags & ~?3 WHERE id = ?1", params![id, url, POST_ONCE])
            .map_err(err)?;
        self.conn.execute("INSERT INTO history(job_id, at, event, detail) VALUES (?1, ?2, 'refreshed', NULL)", params![id, now()]).map_err(err)?;
        Ok(())
    }
}

/// Windows compares names case-insensitively: NFC + Unicode lower case (approximates the NTFS upcase table;
/// a collision the key misses still fails safely at create time with CREATE_NEW)
pub fn name_key(n: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    n.nfc().collect::<String>().to_lowercase()
}
