// SPDX-License-Identifier: RPL-1.5
//! The grabber's offline copy on disk (IDM "convert links to local for offline browsing"). The pages a crawl
//! explored are kept in the data folder (`grabber\pages\<set>\`, one set per project or per wizard Add) with
//! where each one is saved. The saved pages are written again from those originals, never from an earlier
//! copy: at Add (links to files that are not downloaded yet stay web links), a few seconds after each of the
//! set's downloads ends, and before a queue's action when done (sleep, shutdown...). A file's name is only sure
//! once it is downloaded (the server's name, a counter when the name was taken). A page never takes a name
//! that a download holds or a file on disk has that is not one of its own pages (its file id is recorded), and a
//! page goes live only whole, with its Mark of the Web already on it.
use crate::app::{lock, App};
use gdm_core::offline::{self, Page};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Serialize, Deserialize, Clone)]
struct Saved {
    url: String,
    asked: String,
    /// its original, in the set's folder
    raw: String,
    /// where it is saved
    dir: PathBuf,
    leaf: String,
    /// the file id of the page as GDM last wrote it: anything else under that name is not replaced
    #[serde(default)]
    fid: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Set {
    /// which exploration made it: an older one finishing late never replaces a newer one
    gen: u64,
    top: PathBuf,
    pages: Vec<Saved>,
    /// url -> download (job id)
    files: Vec<(String, String)>,
}

/// held from reading a set to writing it and its pages
static LOCK: Mutex<()> = Mutex::new(());
/// download -> its set (read from the sets once)
static OWNER: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
/// sets with a download that ended since they were written; sets with a write already waiting
static DIRTY: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static WAITING: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// writes in progress (a queue's action when done waits for them)
static BUSY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static TICKET: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// a write in progress, counted from before its thread starts until it ends
pub struct Busy;

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

pub fn hold() -> Busy {
    BUSY.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Busy
}

/// taken when an exploration's pages are handed over (before any thread is started): the order of explorations
/// (always larger than the last one in this run; from the clock, so also larger than an earlier run's)
pub fn ticket() -> u64 {
    use std::sync::atomic::Ordering::SeqCst;
    let now = chrono::Utc::now().timestamp_micros().max(0) as u64 * 1000;
    let mut last = TICKET.load(SeqCst);
    loop {
        let next = now.max(last + 1);
        match TICKET.compare_exchange(last, next, SeqCst, SeqCst) {
            Ok(_) => return next,
            Err(l) => last = l,
        }
    }
}

/// "g-<n>" (a project) or "w-<n>" (a wizard Add): the id names a folder, so nothing else may reach it
fn valid(set: &str) -> bool {
    set.strip_prefix("g-").or(set.strip_prefix("w-")).is_some_and(|n| !n.is_empty() && n.len() <= 20 && n.bytes().all(|b| b.is_ascii_digit()))
}

fn root(app: &App) -> PathBuf {
    app.data.join("grabber").join("pages")
}

fn folder(app: &App, set: &str) -> Result<PathBuf, String> {
    valid(set).then(|| root(app).join(set)).ok_or_else(|| "bad-id".into())
}

fn load(app: &App, set: &str) -> Option<Set> {
    serde_json::from_slice(&std::fs::read(folder(app, set).ok()?.join("set.json")).ok()?).ok()
}

fn store(app: &App, set: &str, s: &Set) -> Result<(), String> {
    store_in(&folder(app, set)?, s)
}

fn store_in(f: &Path, s: &Set) -> Result<(), String> {
    let f = f.to_path_buf();
    std::fs::create_dir_all(&f).map_err(|e| e.to_string())?;
    let tmp = f.join("set.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(s).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, f.join("set.json")).map_err(|e| e.to_string())
}

/// a set id for a wizard Add that is not a project
pub fn new_set() -> String {
    format!("w-{}", ticket())
}

/// the file object, its size and when it was last written: an edited, replaced or new file differs
fn fid_of(f: &std::fs::File) -> Option<String> {
    let m = f.metadata().ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    gdm_core::fsx::file_id(f).ok().map(|(v, i)| format!("{v:08x}:{i:016x}:{}:{t}", m.len()))
}

/// `leaf` in `d` becomes `bytes`, whole and already marked as from the Internet, only if nothing is under that
/// name or the file there is the page GDM wrote (`mine`); returns the new file's id
fn publish(d: &gdm_core::fsx::Dir, leaf: &str, bytes: &[u8], from: &str, mine: Option<&str>) -> Result<String, String> {
    let here = d.exists(leaf);
    if here && (mine.is_none() || d.open_locked(leaf).ok().and_then(|f| fid_of(&f)).as_deref() != mine) {
        return Err("not-ours".into());
    }
    let tmp = format!("{leaf}.{}.gdm-tmp", ticket());
    let f = d.create_new(&tmp).map_err(|e| e.to_string())?;
    let r = (|| {
        use std::io::Write;
        (&f).write_all(bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        gdm_core::fsx::rename(&f, d, &tmp, leaf, here).map_err(|e| e.to_string())
    })();
    drop(f); // its stream opens only once the file is closed
    if let Err(e) = r {
        let _ = d.delete(&tmp);
        return Err(e);
    }
    // Mark of the Web, as every download has (N-05); a disk without streams (FAT) has none. ponytail: written just
    // after the page goes live, so it is missing for a moment
    #[cfg(windows)]
    if let Ok(z) = d.create_new(&format!("{leaf}:Zone.Identifier")) {
        use std::io::Write;
        // the address without its query or login (a token in it stays off the disk), as for downloads
        let host = gdm_core::finalize::clean_url(from);
        let _ = (&z).write_all(format!("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl={host}\r\n").as_bytes());
    }
    #[cfg(not(windows))]
    let _ = from;
    d.open_locked(leaf).ok().and_then(|f| fid_of(&f)).ok_or_else(|| "no-id".to_string())
}

fn own(set: &str, files: &[(String, String)]) {
    let mut o = lock(&OWNER);
    if let Some(m) = o.as_mut() {
        for (_, j) in files {
            m.insert(j.clone(), set.to_string());
        }
    }
}

/// the pages of a new exploration (with the downloads they may link to): kept, named, written
pub fn keep(app: &App, set: &str, gen: u64, top: &Path, pages: Vec<Page>, files: Vec<(String, String)>) -> Result<usize, String> {
    // the folder's real path, as the engine keeps its downloads' and `write` checks them: a system link on the
    // way (macOS /var and /tmp, Silverblue's /home) made every page "not where it was named", none was written
    let top = &gdm_core::fsx::Dir::open(top).map(|d| d.path).unwrap_or_else(|_| top.to_path_buf());
    {
        let _g = lock(&LOCK);
        let old = load(app, set).unwrap_or_default();
        if old.gen > gen || (set.starts_with("g-") && crate::grabproj::load(app, set).is_err()) {
            return Ok(0); // a newer exploration was kept meanwhile, or the project was deleted
        }
        let mine: HashMap<(PathBuf, String), Option<String>> =
            old.pages.iter().map(|p| ((p.dir.clone(), p.leaf.to_lowercase()), p.fid.clone())).collect();
        // the names downloads hold, per folder
        let mut taken: HashSet<(PathBuf, String)> = HashSet::new();
        for (_, j) in &files {
            if let Ok(j) = app.engine.job(j) {
                taken.insert((j.dir.clone(), j.name.to_lowercase()));
            }
        }
        // the new originals are staged beside the old ones, which go only once the new set is whole
        let f = folder(app, set)?;
        let new = f.with_extension("new");
        let _ = std::fs::remove_dir_all(&new);
        std::fs::create_dir_all(&new).map_err(|e| e.to_string())?;
        let mut s = Set { gen, top: top.to_path_buf(), pages: vec![], files };
        let mut seen = HashSet::new();
        for (i, p) in pages.into_iter().enumerate() {
            let Ok(u) = url::Url::parse(&p.url) else { continue };
            if !seen.insert(p.url.clone()) {
                continue;
            }
            let dir = gdm_core::grab::mirror_dirs(&u).iter().fold(top.to_path_buf(), |d, s| d.join(s));
            let first = offline::page_leaf(&u);
            let (stem, ext) = first.rsplit_once('.').unwrap_or((&first, "html"));
            let leaf = (1..1000)
                .map(|n| if n == 1 { first.clone() } else { format!("{stem}_{n}.{ext}") })
                .find(|l| {
                    let k = (dir.clone(), l.to_lowercase());
                    !taken.contains(&k) && (mine.contains_key(&k) || !dir.join(l).exists())
                })
                .ok_or("no-name")?;
            let fid = mine.get(&(dir.clone(), leaf.to_lowercase())).cloned().flatten();
            taken.insert((dir.clone(), leaf.to_lowercase()));
            let raw = format!("{i}.html");
            if let Err(e) = std::fs::write(new.join(&raw), p.html.as_bytes()) {
                let _ = std::fs::remove_dir_all(&new);
                return Err(e.to_string());
            }
            s.pages.push(Saved { url: p.url, asked: p.asked, raw, dir, leaf, fid });
        }
        if let Err(e) = store_in(&new, &s) {
            let _ = std::fs::remove_dir_all(&new);
            return Err(e);
        }
        // the old set steps aside, the new one takes its place, then the old one goes (put back if that fails)
        let old_dir = f.with_extension("old");
        let _ = std::fs::remove_dir_all(&old_dir);
        let had = f.exists();
        if had {
            std::fs::rename(&f, &old_dir).map_err(|e| e.to_string())?;
        }
        if let Err(e) = std::fs::rename(&new, &f) {
            if had {
                let _ = std::fs::rename(&old_dir, &f);
            }
            return Err(e.to_string());
        }
        let _ = std::fs::remove_dir_all(&old_dir);
        own(set, &s.files);
    }
    write(app, set)
}

/// downloads added to a set (a project's Add without exploring again): their links become local when they end
pub fn add_files(app: &App, set: &str, files: Vec<(String, String)>) {
    let _g = lock(&LOCK);
    let Some(mut s) = load(app, set) else { return };
    let have: HashSet<String> = s.files.iter().map(|f| f.1.clone()).collect();
    let new: Vec<(String, String)> = files.into_iter().filter(|f| !have.contains(&f.1)).collect();
    own(set, &new);
    s.files.extend(new);
    let _ = store(app, set, &s);
}

/// a project deleted: its pages' originals go (the saved pages stay, like its downloads)
pub fn forget(app: &App, set: &str) {
    let _g = lock(&LOCK);
    if let Ok(f) = folder(app, set) {
        let _ = std::fs::remove_dir_all(f);
    }
}

/// the saved pages written again from their originals; links to downloads that ended become local
pub fn write(app: &App, set: &str) -> Result<usize, String> {
    let _b = hold();
    let _g = lock(&LOCK);
    if let Some(d) = lock(&DIRTY).as_mut() {
        d.remove(set);
    }
    let Some(mut s) = load(app, set) else { return Ok(0) };
    let f = folder(app, set)?;
    let key = |u: &str| {
        url::Url::parse(u).map(|mut u| {
            u.set_fragment(None);
            u.to_string()
        })
    };
    let mut at: HashMap<String, PathBuf> = HashMap::new();
    // downloaded files that may be stylesheets, with the address each really came from
    let mut sheets: HashMap<PathBuf, url::Url> = HashMap::new();
    let mut open = 0;
    for (url, j) in &s.files {
        match app.engine.job(j) {
            Ok(j) if j.state == "complete" || j.state == "unprotected" => {
                let p = j.dir.join(&j.name);
                for u in [Some(url.as_str()), j.final_url.as_deref()].into_iter().flatten() {
                    if let Ok(k) = key(u) {
                        at.insert(k, p.clone());
                    }
                }
                if let Ok(from) = url::Url::parse(j.final_url.as_deref().unwrap_or(url)) {
                    sheets.insert(p, from);
                }
            }
            Ok(_) => open += 1,
            Err(_) => {}
        }
    }
    // a page whose name holds someone else's file now is not linked to (nor written, below)
    for p in &s.pages {
        let path = p.dir.join(&p.leaf);
        let ours = !path.exists() || std::fs::File::open(&path).ok().and_then(|f| fid_of(&f)).is_some_and(|id| Some(id) == p.fid);
        if !ours {
            continue;
        }
        for u in [&p.url, &p.asked] {
            if let Ok(k) = key(u) {
                at.insert(k, path.clone());
            }
        }
    }
    let top = match gdm_core::fsx::Dir::open(&s.top) {
        Ok(t) => t,
        Err(e) => {
            lock(&DIRTY).get_or_insert_with(HashSet::new).insert(set.to_string()); // tried again later
            return Err(e.to_string());
        }
    };
    let (mut n, mut failed) = (0, 0);
    let mut fids = vec![None; s.pages.len()];
    for (i, p) in s.pages.iter().enumerate() {
        let Ok(u) = url::Url::parse(&p.url) else { continue };
        let Ok(html) = std::fs::read(f.join(&p.raw)) else {
            failed += 1;
            continue;
        };
        let Ok(chain) = gdm_core::grab::mirror(&top, &u) else {
            failed += 1;
            continue;
        };
        let d = chain.last().unwrap_or(&top);
        if d.path != p.dir {
            failed += 1;
            continue; // the folder is not where it was named (moved, or a junction now): nothing written
        }
        let local = |u: &url::Url| at.get(u.as_str()).and_then(|t| offline::rel_path(&p.dir, t));
        // a downloaded stylesheet (text, 1 MB at most) is put into the page
        let sheet = |u: &url::Url| {
            let t = at.get(u.as_str())?;
            let from = sheets.get(t)?;
            let b = (std::fs::metadata(t).ok()?.len() <= 1 << 20).then(|| std::fs::read(t).ok()).flatten()?;
            (!b.contains(&0)).then(|| (String::from_utf8_lossy(&b).into_owned(), from.clone()))
        };
        // one page that trips the converter never stops the others
        let Ok(out) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| offline::render(&String::from_utf8_lossy(&html), &u, &local, &sheet)))
        else {
            failed += 1;
            continue;
        };
        match publish(d, &p.leaf, out.as_bytes(), &p.url, p.fid.as_deref()) {
            Ok(id) => {
                n += 1;
                fids[i] = Some(id);
            }
            Err(e) if e == "not-ours" => {} // the user's file, or a download, has that name now: left alone
            Err(_) => failed += 1,
        }
    }
    for (p, id) in s.pages.iter_mut().zip(fids) {
        if id.is_some() {
            p.fid = id;
        }
    }
    if store(app, set, &s).is_err() {
        failed += 1; // the new file ids are not kept: written again (and kept) next time
    }
    if failed > 0 {
        lock(&DIRTY).get_or_insert_with(HashSet::new).insert(set.to_string()); // tried again later
    } else if set.starts_with("w-") && open == 0 {
        let _ = std::fs::remove_dir_all(&f); // a wizard Add whose downloads all ended needs its originals no more
    }
    Ok(n)
}

/// a download ended: its set is written again a few seconds later (once for a burst of downloads)
pub fn job_done(app: &Arc<App>, job: &str) {
    let set = {
        let mut o = lock(&OWNER);
        let m = o.get_or_insert_with(|| {
            let mut m = HashMap::new();
            for e in std::fs::read_dir(root(app)).into_iter().flatten().flatten() {
                let id = e.file_name().to_string_lossy().into_owned();
                if let Some(s) = load(app, &id) {
                    for (_, j) in s.files {
                        m.insert(j, id.clone());
                    }
                }
            }
            m
        });
        match m.get(job) {
            Some(s) => s.clone(),
            None => return,
        }
    };
    lock(&DIRTY).get_or_insert_with(HashSet::new).insert(set.clone());
    if !lock(&WAITING).get_or_insert_with(HashSet::new).insert(set.clone()) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        if let Some(w) = lock(&WAITING).as_mut() {
            w.remove(&set);
        }
        let _ = tokio::task::spawn_blocking(move || {
            if lock(&DIRTY).as_ref().is_some_and(|d| d.contains(&set)) {
                let _ = write(&app, &set);
            }
        })
        .await;
    });
}

/// a download of a set ended since the set was written
pub fn pending() -> bool {
    BUSY.load(std::sync::atomic::Ordering::SeqCst) > 0 || lock(&DIRTY).as_ref().is_some_and(|d| !d.is_empty())
}

/// every set with a download that ended is written now, after any write already going (before a queue's action
/// when done)
pub fn flush(app: &App) {
    // every write handed over first (a thread that has not taken the lock yet included), two minutes at most
    let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while BUSY.load(std::sync::atomic::Ordering::SeqCst) > 0 && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    drop(lock(&LOCK));
    let sets: Vec<String> = lock(&DIRTY).as_ref().map(|d| d.iter().cloned().collect()).unwrap_or_default();
    for s in sets {
        let _ = write(app, &s);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn set_ids_never_name_another_folder() {
        for bad in ["", "g-", "w-", "x-1", "w-1/../g", "g-1a", "w-123456789012345678901"] {
            assert!(!super::valid(bad), "{bad}");
        }
        assert!(super::valid("g-3") && super::valid("w-1766570000000"));
    }
}
