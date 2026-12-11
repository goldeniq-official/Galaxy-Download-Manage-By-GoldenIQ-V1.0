// SPDX-License-Identifier: RPL-1.5
//! Scale: 1,000,000 finished + 1,000 unfinished jobs (docs/v2/scale.md). Ignored by default; run with
//! `GDM_SCALE_DIR=D:/gdm-scale cargo test --release -p gdm-core --test scale -- --ignored --nocapture`.
use gdm_core::store::{self, ListQ, Store};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const EXTS: &[&str] = &["mp4", "zip", "exe", "pdf", "jpg", "mp3", "iso", "docx", "mkv", "rar", "png", "msi", "7z", "txt", "apk"];

fn dir() -> PathBuf {
    PathBuf::from(std::env::var("GDM_SCALE_DIR").unwrap_or_else(|_| "D:/gdm-scale".into()))
}

/// a v5 database (the schema before v6) with `done` finished + `open` unfinished jobs
fn seed(path: &Path, done: i64, open: i64) {
    if path.exists() {
        return;
    }
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let c = rusqlite::Connection::open(&tmp).unwrap();
    c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=OFF;").unwrap();
    for m in V5 {
        c.execute_batch(m).unwrap();
    }
    c.pragma_update(None, "user_version", 5).unwrap();
    for (i, d) in ["D:/Downloads", "D:/Downloads/Video", "D:/Downloads/Programs", "D:/Downloads/Music", "D:/Downloads/Compressed"].iter().enumerate()
    {
        c.execute("INSERT INTO dirs(id, path) VALUES (?1, ?2)", rusqlite::params![i as i64 + 1, d]).unwrap();
    }
    let tx = c.unchecked_transaction().unwrap();
    {
        let mut j = tx
            .prepare("INSERT INTO jobs(id, url, name, dir_id, state, size, done, created_at, finished_at, sha256) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)")
            .unwrap();
        let mut n = tx.prepare("INSERT INTO names(dir_id, name_key, job_id) VALUES (?1, ?2, ?3)").unwrap();
        let mut h = tx.prepare("INSERT INTO history(job_id, at, event) VALUES (?1, ?2, ?3)").unwrap();
        for i in 0..done + open {
            let ext = EXTS[(i as usize * 7) % EXTS.len()];
            let name = if i % 100 == 3 {
                format!("ឯកសារមេរៀនគណិតវិទ្យា-{i}.{ext}")
            } else {
                format!("file-{i:07}-release.{ext}")
            };
            let url = format!("https://cdn{}.example.com/path/{i}/{name}", i % 97);
            let unfinished = i >= done;
            let state = if !unfinished { "complete" } else { ["paused", "failed", "queued"][(i % 3) as usize] };
            let size = 1_000 + (i * 7919) % 5_000_000_000;
            let dir = 1 + i % 5;
            let id = format!("{:016x}-scale-{i:x}", 0x1800_0000_0000_0000u64 + i as u64);
            let at = 1_700_000_000 + i;
            j.execute(rusqlite::params![
                id,
                url,
                name,
                dir,
                state,
                size,
                if unfinished { size / 3 } else { size },
                at,
                (!unfinished).then_some(at + 60),
                (!unfinished).then(|| format!("{:064x}", i))
            ])
            .unwrap();
            n.execute(rusqlite::params![dir, name.to_lowercase(), id]).unwrap();
            h.execute(rusqlite::params![id, at, "added"]).unwrap();
            if !unfinished {
                h.execute(rusqlite::params![id, at + 60, "complete"]).unwrap();
            }
        }
    }
    tx.commit().unwrap();
    c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
    drop(c);
    std::fs::rename(&tmp, path).unwrap();
}

const V5: &[&str] = &[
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
    "ALTER TABLE jobs ADD COLUMN target TEXT;",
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
    r#"
    ALTER TABLE jobs ADD COLUMN queue TEXT;
    ALTER TABLE jobs ADD COLUMN qpos INTEGER;
    ALTER TABLE jobs ADD COLUMN replaces TEXT;
    ALTER TABLE jobs ADD COLUMN retries INTEGER NOT NULL DEFAULT 0;
    CREATE INDEX jobs_queue ON jobs(queue, qpos);
    CREATE TABLE queue_claims(queue TEXT NOT NULL, key TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY(queue, key));
    "#,
    "CREATE TABLE refresh_tickets(job_id TEXT PRIMARY KEY, browser TEXT NOT NULL, site TEXT NOT NULL, expires INTEGER NOT NULL);",
];

fn med(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

fn time<T>(n: usize, mut f: impl FnMut() -> T) -> Duration {
    med((0..n)
        .map(|_| {
            let t = Instant::now();
            std::hint::black_box(f());
            t.elapsed()
        })
        .collect())
}

/// what the app does for the smart folder column, with a fixed ext -> folder table (the app uses its settings)
fn fill(st: &mut Store) {
    let bulk = st.uncategorized_over(50_000).unwrap();
    if bulk {
        st.cat_indexes(false).unwrap();
    }
    loop {
        let todo = st.uncategorized(500).unwrap();
        if todo.is_empty() {
            break;
        }
        let v: Vec<_> = todo
            .into_iter()
            .map(|(id, name, url)| {
                let ext = gdm_core::name::type_extension(&name);
                let host = url::Url::parse(&url).ok().and_then(|u| u.host_str().map(String::from));
                let cat = match ext.as_str() {
                    "mp4" | "mkv" => "video",
                    "zip" | "rar" | "7z" => "compressed",
                    "exe" | "msi" | "iso" | "apk" => "programs",
                    "mp3" => "music",
                    "pdf" | "docx" | "txt" => "documents",
                    _ => "general",
                };
                (id, ext, host, cat.to_string())
            })
            .collect();
        st.set_cats(&v).unwrap();
    }
    st.cat_indexes(true).unwrap();
}

fn lq(view: &str, q: Option<&str>, sort: Option<&str>, desc: bool) -> ListQ {
    ListQ { view: view.into(), q: q.map(String::from), sort: sort.map(String::from), desc }
}

/// v5 -> v6: a backup first, every row, name reservation, history and search entry kept; a newer schema still
/// opens read-only (D-02)
#[test]
fn v6_migration_keeps_every_row() {
    let d = std::env::temp_dir().join(format!("gdm-scale-mig-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let db = d.join("gdm.db");
    seed(&db, 2000, 30);
    let (st, rep) = Store::open(&db).unwrap();
    assert_eq!(rep.migrated_from, Some(5));
    assert!(rep.backup_made.is_some(), "a backup before the migration");
    let n = |sql: &str| st.conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(n("SELECT COUNT(*) FROM jobs"), 2030);
    assert_eq!(n("SELECT COUNT(*) FROM names"), 2030);
    assert_eq!(n("SELECT COUNT(*) FROM history"), 4030);
    assert_eq!(n("SELECT COUNT(*) FROM jobs WHERE cat IS NULL"), 2030, "the app fills the smart folder after");
    assert_eq!(n("PRAGMA user_version"), store::SCHEMA);
    st.cat_indexes(true).unwrap();
    assert_eq!(n("SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name LIKE 'jobs_cat_%'"), 4, "the smart folder sort indexes");
    assert_eq!(st.count(&lq("all", Some("គណិតវិទ្យា"), None, false)).unwrap(), 21, "search still works");
    // a backup of the old database exists and still opens as v5
    let b = store::backups(&db).into_iter().next().unwrap();
    let old = rusqlite::Connection::open(&b).unwrap();
    assert_eq!(old.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 5);
    drop((st, old));
    // a newer GDM's database opens read-only and is never migrated down
    rusqlite::Connection::open(&db).unwrap().pragma_update(None, "user_version", store::SCHEMA + 1).unwrap();
    let (st, rep) = Store::open(&db).unwrap();
    assert!(rep.read_only && st.read_only);
    assert_eq!(st.count(&lq("all", None, None, false)).unwrap(), 2030, "and still lists");
    drop(st);
    let _ = std::fs::remove_dir_all(&d);
}

/// paging, every sort, views, search (Khmer, Latin, short), counts, ids, the speed/eta order, batched forget
#[test]
fn list_paging_sort_search_counts() {
    let d = std::env::temp_dir().join(format!("gdm-scale-list-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let db = d.join("gdm.db");
    seed(&db, 3000, 30);
    let (mut st, _) = Store::open(&db).unwrap();
    fill(&mut st);
    st.conn.execute("UPDATE jobs SET state = 'downloading' WHERE rowid IN (3005, 3010)", []).unwrap();
    st.conn.execute("UPDATE jobs SET queue = 'main', qpos = 3030 - rowid WHERE rowid > 3020", []).unwrap();
    let all = lq("all", None, None, false);
    assert_eq!(st.count(&all).unwrap(), 3030);
    for sort in [None, Some("name"), Some("size"), Some("progress"), Some("added"), Some("speed"), Some("eta")] {
        for desc in [false, true] {
            let q = lq("all", None, sort, desc);
            let mut seen = std::collections::HashSet::new();
            let mut prev: Option<gdm_core::store::Row> = None;
            for p in 0..31 {
                for r in st.page(&q, p * 100, 100).unwrap() {
                    if let (Some(a), Some("name" | "size" | "added")) = (&prev, sort) {
                        let ok = match sort.unwrap() {
                            "name" => (a.name.to_lowercase() <= r.name.to_lowercase()) != desc || a.name.to_lowercase() == r.name.to_lowercase(),
                            "size" => (a.size <= r.size) != desc || a.size == r.size,
                            _ => (a.created_at <= r.created_at) != desc || a.created_at == r.created_at,
                        };
                        assert!(ok, "{sort:?} desc={desc}: {} then {}", a.name, r.name);
                    }
                    assert!(seen.insert(r.id.clone()), "a row on two pages ({sort:?} {desc})");
                    prev = Some(r);
                }
            }
            assert_eq!(seen.len(), 3030, "{sort:?} {desc}: every row exactly once");
        }
    }
    let first = st.page(&lq("all", None, Some("speed"), false), 0, 3).unwrap();
    assert_eq!(first.iter().filter(|r| r.state == "downloading").count(), 2, "downloading rows first");
    let prog = st.page(&lq("all", None, Some("progress"), false), 0, 1).unwrap();
    assert_ne!(prog[0].state, "complete", "least progress first");
    assert_eq!(st.count(&lq("unfinished", None, None, false)).unwrap(), 30);
    assert_eq!(st.count(&lq("done", None, None, false)).unwrap(), 3000);
    let video = st.count(&lq("cat:video", None, None, false)).unwrap();
    let c = st.counts().unwrap();
    assert_eq!((c.all, c.unfinished, c.done), (3030, 30, 3000));
    assert_eq!(c.cats["video"], video);
    assert_eq!(c.cats.values().sum::<u64>(), 3030);
    assert_eq!(st.page(&lq("cat:video", None, None, false), 0, 5000).unwrap().len() as u64, video);
    // a queue keeps its own order
    let qrows = st.page(&lq("q:main", None, Some("name"), false), 0, 100).unwrap();
    assert_eq!(qrows.len(), 10);
    assert!(qrows.windows(2).all(|w| w[0].qpos < w[1].qpos));
    assert_eq!(st.queue_open("main").unwrap().len(), 10);
    // search: Khmer substring (no spaces between words), Latin, address, 2 characters, quotes are data
    assert_eq!(st.count(&lq("all", Some("គណិតវិទ្យា"), None, false)).unwrap(), 31);
    assert_eq!(st.page(&lq("all", Some("គណិតវិទ្យា"), Some("name"), false), 0, 100).unwrap().len(), 31);
    let naive = st.page(&all, 0, 5000).unwrap().into_iter().filter(|r| r.name.contains("file-00012") || r.url.contains("file-00012")).count();
    assert_eq!(naive, 99);
    assert_eq!(st.count(&lq("all", Some("file-00012"), None, false)).unwrap(), 99);
    assert_eq!(st.count(&lq("all", Some("FILE-00012"), None, false)).unwrap(), 99, "case does not matter");
    assert_eq!(st.count(&lq("done", Some("cdn42.example"), None, false)).unwrap(), 31);
    assert_eq!(st.count(&lq("all", Some("ឯក"), None, false)).unwrap(), 31);
    assert_eq!(st.count(&lq("all", Some("\"; DROP TABLE jobs; --"), None, false)).unwrap(), 0);
    assert_eq!(st.count(&lq("all", Some("1%"), None, false)).unwrap(), 0, "LIKE wildcards escaped");
    // ids for bulk actions, in list order; batched forget
    let ids = st.ids(&lq("done", None, None, false), 0, -1).unwrap();
    assert_eq!(ids.len(), 3000);
    let v: Vec<String> = ids.iter().take(2500).map(|(id, _)| id.clone()).collect();
    st.delete_jobs(&v).unwrap();
    assert_eq!(st.counts().unwrap().all, 530);
    let n = |sql: &str| st.conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(n("SELECT COUNT(*) FROM history"), 530 + 500, "history goes with the job");
    assert_eq!(n("SELECT COUNT(*) FROM names"), 530);
    assert_eq!(st.count(&lq("all", Some("file-0001"), None, false)).unwrap(), 0, "search entries go too");
    // a new name or address clears the smart folder (the app works it out again)
    let id = &st.ids(&all, 0, 1).unwrap()[0].0;
    st.conn.execute("UPDATE jobs SET name = 'renamed.mkv' WHERE id = ?1", [id]).unwrap();
    assert_eq!(st.uncategorized(10).unwrap().len(), 1);
    // folders changed: kinds + recat move only the rows of that type
    fill(&mut st);
    let kinds = st.kinds().unwrap();
    let moved: Vec<_> = kinds.into_iter().filter(|(e, _)| e == "pdf").map(|(e, h)| (e, h, "general".to_string())).collect();
    let n_pdf = st.count(&lq("cat:documents", None, None, false)).unwrap();
    assert!(st.recat(&moved).unwrap() > 0);
    assert!(st.count(&lq("cat:documents", None, None, false)).unwrap() < n_pdf);
    drop(st);
    let _ = std::fs::remove_dir_all(&d);
}

fn plan(st: &Store, sql: &str) -> String {
    let mut q = st.conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
    q.query_map([], |r| r.get::<_, String>(3)).unwrap().flatten().collect::<Vec<_>>().join(" | ")
}

/// the 1M-row targets (docs/v2/scale.md). Medians of 5 (the PC is shared with a long test run)
#[test]
#[ignore]
fn scale_1m() {
    let root = dir();
    let seedp = root.join("seed-v5.db");
    seed(&seedp, 1_000_000, 1_000);
    let w = root.join("work-v6").join("gdm.db");
    if std::env::var_os("GDM_SCALE_FRESH").is_some() || !w.exists() {
        let _ = std::fs::remove_dir_all(w.parent().unwrap());
        std::fs::create_dir_all(w.parent().unwrap()).unwrap();
        std::fs::copy(&seedp, &w).unwrap();
        let t = Instant::now();
        let (mut st, rep) = Store::open(&w).unwrap();
        println!("migration v5 -> v6 (backup + indexes): {:?} ({:?})", t.elapsed(), rep.migrated_from);
        let t = Instant::now();
        fill(&mut st);
        println!("smart folder fill, 1M rows (background thread in the app): {:?}", t.elapsed());
        st.conn.execute_batch("PRAGMA optimize;").unwrap();
    }
    let open = time(5, || Store::open(&w).unwrap());
    println!("open warm (no inline quick_check above {} MiB): {open:?}", store::INLINE_CHECK_MAX >> 20);
    let (st, _) = Store::open(&w).unwrap();
    let st = st.reader().unwrap();
    let qc = time(1, || st.conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).unwrap());
    println!("quick_check (background): {qc:?}");
    let mut worst = Duration::ZERO;
    let mut check = |what: &str, d: Duration| {
        println!("{what}: {d:?}");
        worst = worst.max(d);
    };
    let all = lq("all", None, None, false);
    check("count all (sidebar cache)", time(5, || st.count(&all).unwrap()));
    check("counts GROUP BY", time(5, || st.counts().unwrap()));
    for sort in [None, Some("name"), Some("size"), Some("progress"), Some("added"), Some("speed")] {
        for (off, tag) in [(0, "top"), (500_000, "middle"), (1_000_800, "end")] {
            check(&format!("page 100 sort {sort:?} {tag}"), time(5, || st.page(&lq("all", None, sort, true), off, 100).unwrap()));
        }
    }
    for view in ["unfinished", "done", "cat:video", "cat:music"] {
        check(&format!("page {view} top"), time(5, || st.page(&lq(view, None, None, false), 0, 100).unwrap()));
        check(
            &format!("page {view} end"),
            time(5, || st.page(&lq(view, None, None, false), 199_900.min(st.count(&lq(view, None, None, false)).unwrap() as usize), 100).unwrap()),
        );
        check(&format!("count {view}"), time(5, || st.count(&lq(view, None, None, false)).unwrap()));
        check(&format!("page {view} by name end"), time(5, || st.page(&lq(view, None, Some("name"), false), 900, 100).unwrap()));
    }
    // search: a name or address people look for answers within the bound; a word every row has (here every name
    // has "release", every address "example") is a trigram list of a million entries: reported, not bounded (it
    // runs off the UI thread, the window waits for the keys to stop and keeps the newest answer)
    let mut slow = Duration::ZERO;
    for (q, bounded) in [("គណិតវិទ្យា", true), ("file-0999", true), ("ឯក", false), ("cdn42.example", false), ("release.mkv", false), ("ab", false)]
    {
        let p = time(5, || st.page(&lq("all", Some(q), None, false), 0, 100).unwrap());
        let n = st.count(&lq("all", Some(q), None, false)).unwrap();
        let c = time(5, || st.count(&lq("all", Some(q), None, false)).unwrap());
        if bounded {
            check(&format!("search {q} page"), p);
            check(&format!("search {q} count ({n})"), c);
        } else {
            println!("search {q} (matches {n}): page {p:?}, count {c:?}");
            slow = slow.max(p).max(c);
        }
    }
    assert!(slow < Duration::from_secs(1), "common-word search {slow:?}");
    let ids: Vec<String> = st.page(&all, 0, 4).unwrap().into_iter().map(|r| r.id).collect();
    check("rows by id (tick pending / download window)", time(5, || st.rows(&ids).unwrap()));
    check("queue_open(main)", time(5, || st.queue_open("main").unwrap()));
    let url = st.page(&lq("unfinished", None, None, false), 0, 1).unwrap()[0].url.clone();
    let sql =
        "SELECT id FROM jobs WHERE url = ?1 AND state NOT IN ('complete', 'unprotected', 'blocked') ORDER BY created_at DESC, rowid DESC LIMIT 1";
    check("unfinished_job(url)", time(5, || st.conn.query_row(sql, [&url], |r| r.get::<_, String>(0)).unwrap()));
    println!("plan unfinished_job: {}", plan(&st, &sql.replace("?1", "'x'")));
    let cond = "state NOT IN ('complete', 'unprotected') AND state = 'paused' AND (error_code IS NULL OR error_code = 'User')";
    check("resume all ids", time(5, || st.ids_where(cond).unwrap()));
    let t = Instant::now();
    let every = st.ids(&lq("done", None, None, false), 0, -1).unwrap().len();
    println!("ids of every finished row (Ctrl+A -> Delete resolves): {every} in {:?}", t.elapsed());
    let t = Instant::now();
    let k = st.kinds().unwrap().len();
    println!("kinds ({k} pairs, smart folders changed): {:?}", t.elapsed());
    println!("WORST list operation: {worst:?}");
    assert!(open < Duration::from_millis(300), "open {open:?}");
    assert!(worst < Duration::from_millis(100), "every list operation < 100 ms, worst {worst:?}");
}

/// Delete finished on 1M rows: batches of 2 000 in their own transactions (run alone: it empties the copy)
#[test]
#[ignore]
fn scale_1m_forget_batches() {
    let root = dir();
    let w = root.join("work-v6").join("gdm.db");
    let (mut st, _) = Store::open(&w).unwrap();
    let ids: Vec<String> = st.ids(&lq("done", None, None, false), 0, 20_000).unwrap().into_iter().map(|(id, _)| id).collect();
    let mut per = vec![];
    for c in ids.chunks(2000) {
        let t = Instant::now();
        st.delete_jobs(c).unwrap();
        per.push(t.elapsed());
    }
    println!("forget 2 000 finished rows per transaction: median {:?}, max {:?}", med(per.clone()), per.iter().max().unwrap());
}
