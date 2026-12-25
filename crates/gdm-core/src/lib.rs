// SPDX-License-Identifier: RPL-1.5
//! Galaxy Download Manager download core. Independent of Tauri (ADR-1) so it can become gdm-engine.exe.
//!
//! `Engine::open` -> `Engine::add` (reserves a unique name, N-04) -> `Engine::run` (download, checkpoint,
//! finalise). Every byte offset that reaches SQLite or the sidecar was flushed first (E-04).
pub use reqwest;
pub mod charset;
pub mod failpoint;
pub mod filetypes;
pub mod finalize;
pub mod fsx;
pub mod ftp;
pub mod ftpseg;
pub mod grab;
pub mod http;
pub mod limiter;
#[cfg(target_vendor = "apple")]
mod macacl;
pub mod name;
pub mod net;
pub mod offline;
pub mod relay;
pub mod sched;
pub mod seg;
pub mod sidecar;
pub mod store;
pub mod sysproxy;
pub mod winauth;
pub mod zipls;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// why a job stopped; `code()` is what the database and the UI see
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// validator changed / 200 under If-Range (E-02): pause and ask, keep the old .part
    FileChanged,
    /// 416 (E-02)
    SizeChanged,
    /// text/html instead of the file (R-03)
    Html,
    /// multipart/byteranges was never requested
    Multipart,
    /// Content-Range does not match the request (E-01)
    BadContentRange,
    /// more bytes than declared (E-03)
    LongBody,
    /// unknown length reached the cap (E-03): ask
    SizeExceeded,
    /// not enough free space (E-03, keeps a 1 GB reserve)
    DiskFull,
    /// the file is 4 GiB or more and the folder is on FAT/FAT32: another folder (or exFAT/NTFS) is needed
    Fat32TooBig,
    Auth,
    Gone,
    Http(u16),
    Timeout,
    /// network policy (W-02, scheme, https -> http)
    Forbidden(String),
    /// certificate / TLS failure (W-03): never retried into success
    Tls(String),
    TooManyRetries(String),
    /// resume without a strong validator after a restart (E-02): the user decides, default restart
    NeedsDecision(String),
    /// antivirus / policy removed or refused the file (N-05): never Complete
    Blocked(String),
    HashMismatch,
    /// junction / symlink / path swap (N-03)
    Reparse(String),
    Io(String),
    /// the user's proxy: "proxy-unavailable" (GDM's relay is not running), "proxy-unreachable", "proxy-auth".
    /// Never retried by going direct.
    Proxy(String),
}

/// a download through the user's proxy that failed because of the proxy says so, instead of a generic error
fn proxy_fail(f: Fail) -> Fail {
    match &f {
        Fail::Io(m) if m == relay::UNAVAILABLE => Fail::Proxy(m.clone()),
        Fail::Io(_) | Fail::Timeout | Fail::TooManyRetries(_) | Fail::Http(403 | 407 | 502) => {
            match relay::global().and_then(|r| r.recent_refusal(std::time::Duration::from_secs(60))) {
                Some(code) => Fail::Proxy(code.into()),
                None => f,
            }
        }
        _ => f,
    }
}

impl Fail {
    pub fn code(&self) -> String {
        let s = format!("{self:?}");
        s.split(['(', ' ']).next().unwrap_or("Io").to_string()
    }
}
impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

/// E-02 resume policy for a job without a strong validator
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Unverified {
    /// short break in the same session (< 10 min, no restart): continue with seam checks
    SameSession,
    /// after a restart: stop with NeedsDecision (default answer in the UI: restart)
    #[default]
    Ask,
    /// the user chose [continue (unverified)]
    Continue,
    /// the user chose [restart]
    Restart,
}

/// `sha256sum` style text: "<hex>  name" lines or a bare hex; the line for `name` wins, a bare single hash
/// counts only when there is exactly one
pub fn parse_sha256_file(text: &str, name: &str) -> Option<String> {
    let hex64 = |t: &str| t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit());
    let mut bare = vec![];
    for l in text.lines().take(200) {
        let mut it = l.split_whitespace();
        let Some(h) = it.next().map(|h| h.trim_start_matches('\\')) else { continue };
        if !hex64(h) {
            continue;
        }
        match it.next().map(|n| n.trim_start_matches('*')) {
            Some(n) if n.rsplit(['/', '\\']).next() == Some(name) => return Some(h.to_ascii_lowercase()),
            Some(_) => {}
            None => bare.push(h.to_ascii_lowercase()),
        }
    }
    (bare.len() == 1).then(|| bare.remove(0))
}

/// result of probing a refreshed link (R-01)
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct RefreshCheck {
    pub size: Option<u64>,
    pub same_size: bool,
    /// same strong validator and size: resume is safe
    pub strong: bool,
    /// None = nothing committed to compare; Some(true) = 3 spots match (a hint, not proof)
    pub seam: Option<bool>,
}

#[derive(Clone, Debug, Default)]
pub struct NewJob {
    pub url: String,
    pub dir: PathBuf,
    /// None => from the URL, then from the server's first response (`name::server_name`) when the job runs
    pub name: Option<String>,
    pub referrer: Option<String>,
    /// Cookie and/or Authorization (nothing else) for the URL's own origin only (W-01); memory only, never persisted
    pub creds: Vec<(String, String)>,
    /// a browser login's cookies (site grabber), for the URL's own origin, each by its path; memory only
    pub cookies: Arc<[net::Cookie]>,
    pub sha256: Option<String>,
    /// the user typed this URL (a LAN NAS is fine without asking, W-02)
    pub typed: bool,
    /// the user wants a file already there under this name replaced: the very file there now (its file id), and only
    /// while it still is that one when the download is done; else the new file gets a counter name
    pub replace: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub name: String,
    pub path: PathBuf,
    pub sha256: String,
    pub protection: finalize::Protection,
    pub unverified: bool,
    pub transfer: seg::Done,
}

pub struct Engine {
    /// P1 #10: look for `<url>.sha256` on the same origin before downloading (on by default)
    pub hash_sidecar: std::sync::atomic::AtomicBool,
    pub store: Mutex<store::Store>,
    pub report: store::OpenReport,
    pub cfg: seg::Config,
    pub global: Arc<limiter::Bucket>,
    /// creds per job live only here (never in SQLite or the sidecar)
    creds: Mutex<std::collections::HashMap<String, net::Creds>>,
    /// one execution per job at a time
    running: Mutex<std::collections::HashSet<String>>,
    /// F11: connection limits shared by all jobs
    pub conns: Mutex<ConnPolicy>,
}

/// L-02 total connection cap + per-server profiles (IDM "Exceptions") + caps learned from 429/503
#[derive(Debug)]
pub struct ConnPolicy {
    pub total: Arc<tokio::sync::Semaphore>,
    pub total_n: usize,
    /// (host pattern with `*`, max connections)
    pub profiles: Vec<(String, usize)>,
    /// global User-Agent ("" = GDM's own) and per-site ones (host pattern, UA): P1 #8
    pub user_agent: String,
    pub site_agents: Vec<(String, String)>,
    hosts: std::collections::HashMap<String, (Arc<tokio::sync::Semaphore>, Arc<std::sync::atomic::AtomicUsize>)>,
}

pub const TOTAL_CONNS: usize = 48;

impl Default for ConnPolicy {
    fn default() -> Self {
        ConnPolicy {
            total: Arc::new(tokio::sync::Semaphore::new(TOTAL_CONNS)),
            total_n: TOTAL_CONNS,
            profiles: vec![],
            user_agent: String::new(),
            site_agents: vec![],
            hosts: Default::default(),
        }
    }
}

/// `*` wildcard, case-insensitive, whole host
pub fn host_match(pat: &str, host: &str) -> bool {
    let (p, h) = (pat.trim().to_ascii_lowercase(), host.to_ascii_lowercase());
    match p.strip_prefix("*.") {
        Some(rest) => h == rest || h.ends_with(&format!(".{rest}")),
        None => p == h || p == "*",
    }
}

impl ConnPolicy {
    /// change the total cap and profiles (Settings); running connections keep their permits
    pub fn set(&mut self, total: usize, profiles: Vec<(String, usize)>) {
        let total = total.clamp(1, 512);
        if total != self.total_n {
            self.total = Arc::new(tokio::sync::Semaphore::new(total));
            self.total_n = total;
        }
        if profiles != self.profiles {
            self.profiles = profiles;
            self.hosts.clear();
        }
    }

    /// the job's config: cap = min(job cap, profile, learned); slots = total + this host's
    /// UA: a per-site setting > the browser's UA (caught downloads) > the global setting > GDM's own
    pub fn for_host(&mut self, host: &str, mut cfg: seg::Config, browser_ua: Option<&str>) -> seg::Config {
        let prof = self.profiles.iter().find(|(p, _)| host_match(p, host)).map(|(_, n)| (*n).clamp(1, seg::MAX_CONNS));
        let (sem, learned) = self
            .hosts
            .entry(host.to_ascii_lowercase())
            .or_insert_with(|| {
                (Arc::new(tokio::sync::Semaphore::new(prof.unwrap_or(seg::MAX_CONNS * 4))), Arc::new(std::sync::atomic::AtomicUsize::new(0)))
            })
            .clone();
        let l = learned.load(std::sync::atomic::Ordering::Relaxed);
        cfg.cap = cfg.cap.min(prof.unwrap_or(usize::MAX)).min(if l > 0 { l } else { usize::MAX }).max(1);
        cfg.slots = vec![self.total.clone(), sem];
        cfg.user_agent = self
            .site_agents
            .iter()
            .find(|(p, _)| host_match(p, host))
            .map(|(_, ua)| ua.clone())
            .or_else(|| browser_ua.map(str::to_string))
            .or_else(|| (!self.user_agent.is_empty()).then(|| self.user_agent.clone()));
        cfg.learned = Some(learned);
        cfg
    }
}

struct RunGuard<'a>(&'a Engine, String);
impl Drop for RunGuard<'_> {
    fn drop(&mut self) {
        self.0.running.lock().unwrap_or_else(|p| p.into_inner()).remove(&self.1);
    }
}

fn s(e: impl std::fmt::Display) -> Fail {
    Fail::Io(e.to_string())
}

fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    format!("{t:x}-{:x}-{:x}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))
}

fn fid_str(id: (u32, u64)) -> String {
    format!("{:08x}:{:016x}", id.0, id.1)
}

impl Engine {
    /// open (or create) the database: quick_check, restore from backup if corrupt, migrate, daily backup,
    /// then recover jobs from sidecars found in the known download folders (D-01)
    pub fn open(db: &Path, cfg: seg::Config) -> Result<Engine, Fail> {
        let (st, report) = store::Store::open(db).map_err(Fail::Io)?;
        let e = Engine {
            hash_sidecar: std::sync::atomic::AtomicBool::new(true),
            store: Mutex::new(st),
            report,
            cfg,
            global: limiter::Bucket::new(0),
            creds: Default::default(),
            running: Default::default(),
            conns: Default::default(),
        };
        if e.report.restored_from.is_some() || e.report.quarantined.is_some() {
            e.recover_sidecars(&[])?;
        }
        Ok(e)
    }

    fn st(&self) -> std::sync::MutexGuard<'_, store::Store> {
        self.store.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// scan every known download folder for `*.part.gdm` and re-create jobs the database lost. `extra`: folders
    /// the app knows of (download folder, category folders) that a restored backup may not list yet
    pub fn recover_sidecars(&self, extra: &[PathBuf]) -> Result<Vec<String>, Fail> {
        let mut dirs = self.st().dirs().map_err(Fail::Io)?;
        dirs.extend(extra.iter().cloned());
        let mut seen = std::collections::HashSet::new();
        let mut got = vec![];
        for d in dirs {
            let Ok(dh) = fsx::Dir::open(&d) else { continue };
            let d = dh.path.clone();
            if !seen.insert(d.clone()) {
                continue;
            }
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for ent in rd.flatten() {
                let leaf = ent.file_name().to_string_lossy().to_string();
                if !leaf.ends_with(".part.gdm") {
                    continue;
                }
                let Ok(raw) = dh.read_small(&leaf, sidecar::MAX) else { continue };
                let Some(sc) = sidecar::decode(&raw) else { continue }; // untrusted: anything odd is ignored
                if sidecar::leaf(&sc.name) != leaf {
                    continue;
                }
                let mut st = self.st();
                if st.job(&sc.job).map_err(Fail::Io)?.is_some() {
                    continue;
                }
                let dir_id = st.dir_id(&d).map_err(Fail::Io)?;
                let j = store::Job {
                    id: sc.job.clone(),
                    url: sc.url.clone(),
                    final_url: Some(sc.final_url.clone()),
                    referrer: None,
                    name: sc.name.clone(),
                    dir: d.clone(),
                    dir_id,
                    state: "paused".into(),
                    size: Some(sc.total),
                    done: 0,
                    validator: sc.validator.clone(),
                    sha256_expected: None,
                    sha256: None,
                    epoch: sc.epoch,
                    unverified: sc.validator.is_none(),
                    protection: None,
                    error_code: Some("Recovered".into()),
                    file_id: Some(sc.fid.clone()),
                    allow_private: None,
                    target: None,
                    replaces: None,
                };
                // the recovered job keeps exactly its own name (its .part is on disk): no counter
                let name = st.insert_job(&j, &|_| false).map_err(Fail::Io)?;
                if name != sc.name {
                    // another job in the list holds the name: the row just made would be an empty "x (1)" that
                    // downloads from zero under a new name, never this .part
                    st.delete_jobs(std::slice::from_ref(&sc.job)).map_err(Fail::Io)?;
                    continue;
                }
                st.save_checkpoint(&sc.job, &sc.final_url, sc.validator.as_deref(), Some(sc.total), sc.epoch, &sc.segs).map_err(Fail::Io)?;
                st.set_file_id(&sc.job, &sc.fid).map_err(Fail::Io)?;
                got.push(sc.job);
            }
        }
        Ok(got)
    }

    /// create a job: validate the URL, sanitize the name, reserve it (N-04). Nothing is downloaded yet.
    pub fn add(&self, nj: NewJob) -> Result<String, Fail> {
        self.add_with_flags(nj, 0)
    }

    /// `add` with `jobs.flags` set as the row is made (`store::POST_ONCE`: a form's file is never a GET row)
    pub fn add_with_flags(&self, nj: NewJob, flags: i64) -> Result<String, Fail> {
        let mut v = self.add_inner(vec![nj], false, flags)?;
        v.pop().ok_or_else(|| Fail::Io("add".into()))
    }

    /// batch / import (I-03, I-04): every job validated first, then all inserted in one transaction.
    /// `paused`: the jobs wait for the user (import, batch: nothing starts by itself, whatever the count)
    pub fn add_many(&self, list: Vec<NewJob>, paused: bool) -> Result<Vec<String>, Fail> {
        self.add_inner(list, paused, 0)
    }

    fn add_inner(&self, list: Vec<NewJob>, paused: bool, flags: i64) -> Result<Vec<String>, Fail> {
        let mut dirs: std::collections::HashMap<PathBuf, fsx::Dir> = Default::default();
        let mut jobs = Vec::with_capacity(list.len());
        let mut creds = vec![];
        for nj in list {
            let url = url::Url::parse(&nj.url).map_err(|e| Fail::Forbidden(format!("bad URL: {e}")))?;
            if !url.username().is_empty() || url.password().is_some() {
                return Err(Fail::Forbidden("credentials in the URL are not stored; use the login fields".into()));
            }
            // ftp/ftps rows are run by the app's FTP runner (gdm_core::ftp), never by the HTTP engine
            let ftp = matches!(url.scheme(), "ftp" | "ftps");
            if !matches!(url.scheme(), "http" | "https") && !ftp {
                return Err(Fail::Forbidden(format!("scheme {}", url.scheme())));
            }
            // a browser's cookie or User-Agent means nothing to an FTP server and is not kept for one (an FTP
            // login is a saved site login)
            let nj = NewJob { creds: if ftp { vec![] } else { nj.creds }, ..nj };
            for (k, v) in &nj.creds {
                // W-01: only the two credential headers reqwest also strips on a cross-host redirect; any other
                // header would follow a redirect to another origin. The browser's User-Agent is no secret: it becomes
                // the job's UA (Creds::new), never a header. W-04: CR/LF/NUL refused before anything is kept.
                if !k.eq_ignore_ascii_case("cookie") && !k.eq_ignore_ascii_case("authorization") && !k.eq_ignore_ascii_case("user-agent") {
                    return Err(Fail::Forbidden(format!("credential header {k} not allowed")));
                }
                reqwest::header::HeaderValue::from_str(v).map_err(|_| Fail::Forbidden("bad header value".into()))?;
            }
            let name = nj.name.as_deref().map(name::sanitize).unwrap_or_else(|| name::file_name(None, &url));
            if !dirs.contains_key(&nj.dir) {
                let dh = fsx::Dir::open(&nj.dir).map_err(|e| Fail::Reparse(e.to_string()))?;
                dirs.insert(nj.dir.clone(), dh);
            }
            let dirh = &dirs[&nj.dir];
            let old = nj.replace.then(|| dirh.open_locked(&name).ok()).flatten().and_then(|f| fsx::file_id(&f).ok());
            let replaces = old.map(|i| format!("{:08x}:{:016x}", i.0, i.1));
            let id = new_id();
            let dir_id = self.st().dir_id(&dirh.path).map_err(Fail::Io)?;
            // the same rule as a header (W-04): plain visible ASCII, no ; in a value
            let plain = |t: &str, extra: &[char]| t.bytes().all(|b| (0x20..0x7f).contains(&b)) && !t.contains(extra);
            if nj
                .cookies
                .iter()
                .any(|c| c.name.is_empty() || !plain(&c.name, &['=', ';', ' ']) || !plain(&c.value, &[';']) || !plain(&c.path, &[';']))
            {
                return Err(Fail::Forbidden("bad cookie".into()));
            }
            if !nj.creds.is_empty() || (!ftp && !nj.cookies.is_empty()) {
                let mut c = net::Creds::new(net::origin(&url), nj.creds);
                if !ftp {
                    c.cookies = nj.cookies;
                }
                creds.push((id.clone(), c));
            }
            jobs.push(store::Job {
                id,
                url: url.to_string(),
                final_url: None,
                // a page that is no web address is no page: Windows would refuse the finished file's mark with it
                referrer: nj.referrer.filter(|r| url::Url::parse(r).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.has_host())),
                name,
                dir: dirh.path.clone(),
                dir_id,
                state: if paused { "paused".into() } else { "queued".into() },
                size: None,
                done: 0,
                validator: None,
                sha256_expected: nj.sha256,
                sha256: None,
                epoch: 0,
                unverified: false,
                protection: None,
                error_code: None,
                file_id: None,
                allow_private: nj.typed.then(|| url.host_str().unwrap_or("").to_string()),
                target: None,
                replaces,
            });
        }
        let by_path: std::collections::HashMap<PathBuf, &fsx::Dir> = dirs.values().map(|d| (d.path.clone(), d)).collect();
        let taken = |j: &store::Job, n: &str| {
            let old = j.replaces.is_some() && n == j.name; // the file there is the one to replace
            by_path.get(&j.dir).is_some_and(|d| (d.exists(n) && !old) || d.exists(&format!("{n}.part")) || d.exists(&sidecar::leaf(n)))
        };
        self.st().insert_jobs(&jobs, &taken, flags).map_err(Fail::Io)?;
        let mut c = self.creds.lock().unwrap_or_else(|p| p.into_inner());
        for (id, cr) in creds {
            c.insert(id, cr);
        }
        Ok(jobs.into_iter().map(|j| j.id).collect())
    }

    /// the user confirmed "download from the local network?" for this job's host (W-02). A job recovered from
    /// a sidecar never carries this intent: it is asked again.
    pub fn allow_private(&self, id: &str, host: &str) -> Result<(), Fail> {
        self.st().conn.execute("UPDATE jobs SET allow_private = ?2 WHERE id = ?1", [id, host]).map(|_| ()).map_err(s)
    }

    pub fn job(&self, id: &str) -> Result<store::Job, Fail> {
        self.st().job(id).map_err(Fail::Io)?.ok_or_else(|| Fail::Io(format!("no job {id}")))
    }

    /// download (or resume) and finalise one job
    pub async fn run(&self, id: &str, unverified: Unverified, limit: Option<Arc<limiter::JobLimit>>) -> Result<Outcome, Fail> {
        self.run_live(id, unverified, limit, None).await
    }

    /// `run` with a live progress view for the UI. Dropping the future pauses the job: nothing past the last
    /// checkpoint is claimed (E-04); call `stopped` afterwards so the list does not show "downloading".
    pub async fn run_live(
        &self,
        id: &str,
        unverified: Unverified,
        limit: Option<Arc<limiter::JobLimit>>,
        live: Option<Arc<seg::Live>>,
    ) -> Result<Outcome, Fail> {
        if !self.running.lock().unwrap_or_else(|p| p.into_inner()).insert(id.to_string()) {
            return Err(Fail::Io("this job is already running".into()));
        }
        let _guard = RunGuard(self, id.to_string());
        let r = self.run_inner(id, unverified, limit, live).await.map_err(proxy_fail);
        if let Err(f) = &r {
            let state = match f {
                Fail::Blocked(_) => "blocked",
                Fail::NeedsDecision(_)
                | Fail::FileChanged
                | Fail::SizeChanged
                | Fail::SizeExceeded
                | Fail::DiskFull
                | Fail::Fat32TooBig
                | Fail::Auth
                | Fail::Gone => "paused",
                _ => "failed",
            };
            let _ = self.st().set_state(id, state, Some(&format!("{}: {f}", f.code())));
        }
        r
    }

    /// crash after the final rename, before "complete" was recorded: the published file is ours only when it is
    /// the recorded target, the same file object, the recorded size and the hash recorded before the rename
    fn reconcile(&self, job: &store::Job, dir: &fsx::Dir) -> Result<Option<Outcome>, Fail> {
        let (Some(target), Some(want_id), Some(want_sha)) = (job.target.clone(), job.file_id.clone(), job.sha256.clone()) else { return Ok(None) };
        let f = match dir.open_locked(&target) {
            Ok(f) => f,
            Err(fsx::FsError::NotFound) => return Ok(None),
            Err(e) => return Err(Fail::Io(format!("published file: {e}"))),
        };
        let len = f.metadata().map_err(s)?.len();
        if fsx::file_id(&f).map(fid_str).ok() != Some(want_id) || Some(len) != job.size {
            return Err(Fail::NeedsDecision(format!("{target} is not the file this job published")));
        }
        let sha = finalize::sha_handle(&f).map_err(s)?;
        if sha != want_sha {
            return Err(Fail::NeedsDecision(format!("{target} changed after it was published (sha256 differs)")));
        }
        let zone = fsx::zone_identifier(dir, &target);
        let prot = match fsx::os_protected(&f, zone.as_deref()) {
            Ok(()) => finalize::Protection::Protected,
            Err(why) => finalize::Protection::Unprotected(why),
        };
        let (state, p) = if prot == finalize::Protection::Protected { ("complete", "protected") } else { ("unprotected", "unprotected") };
        let _ = dir.delete(&sidecar::leaf(&job.name));
        if let Some(want) = &job.replaces {
            finalize::leftover(dir, &job.name, want);
        }
        self.st().finish(&job.id, state, &target, &sha, p).map_err(Fail::Io)?;
        let transfer = seg::Done {
            total: len,
            final_url: job.final_url.clone().unwrap_or_default(),
            validator: job.validator.clone(),
            ranged: true,
            peak_conns: 0,
            transfer: Default::default(),
            flushes: 0,
            flush_time: Default::default(),
            disposition: None,
            content_type: String::new(),
        };
        Ok(Some(Outcome { path: dir.path.join(&target), name: target, sha256: sha, protection: prot, unverified: job.unverified, transfer }))
    }

    async fn run_inner(
        &self,
        id: &str,
        unverified: Unverified,
        limit: Option<Arc<limiter::JobLimit>>,
        live: Option<Arc<seg::Live>>,
    ) -> Result<Outcome, Fail> {
        if self.st().read_only {
            return Err(Fail::Io("database is from a newer GDM: read-only".into()));
        }
        let job = self.job(id)?;
        if job.state == "complete" || job.state == "unprotected" {
            return Err(Fail::Io("already finished".into()));
        }
        let dir = fsx::Dir::open(&job.dir).map_err(|e| Fail::Reparse(e.to_string()))?;
        let part = format!("{}.part", job.name);
        let side = sidecar::leaf(&job.name);
        let url = url::Url::parse(&job.url).map_err(s)?;
        // a recorded publication intent survives errors (e.g. rename done, then the "complete" write failed):
        // reconcile on the intent, whatever state a failed run left behind
        if job.target.is_some() && !dir.exists(&part) {
            if let Some(o) = self.reconcile(&job, &dir)? {
                return Ok(o);
            }
        }
        let mut job = job;
        // not only on the first run: a pause or crash before the lookup's reply must not skip it (SIDECAR_CHECKED)
        let flags: i64 = self.st().conn.query_row("SELECT flags FROM jobs WHERE id = ?1", [id], |r| r.get(0)).map_err(s)?;
        let check_sidecar =
            job.sha256_expected.is_none() && flags & store::SIDECAR_CHECKED == 0 && self.hash_sidecar.load(std::sync::atomic::Ordering::Relaxed);
        let segs = self.st().segments(id).map_err(Fail::Io)?;
        let mut resume = (!segs.is_empty() && job.size.is_some()).then(|| seg::Snapshot {
            epoch: job.epoch,
            final_url: job.final_url.clone().unwrap_or_else(|| job.url.clone()),
            validator: job.validator.clone(),
            total: job.size,
            segs,
        });
        let progress = resume.as_ref().is_some_and(|r| r.segs.iter().any(|s| s[2] > s[0]));
        // Restart is the user's "Start over", with or without a validator: after FileChanged, SizeChanged or
        // HashMismatch the job has one, and resuming under it only stopped with the same error again
        if matches!(unverified, Unverified::Restart) {
            resume = None;
        } else if progress && job.validator.is_none() && matches!(unverified, Unverified::Ask) {
            return Err(Fail::NeedsDecision("no strong validator: restart (default) or continue unverified".into()));
        }
        // The .part (N-03, N-10). A job that never created one must not adopt a file it finds there, except an
        // empty single-link file (its own crash between create and recording the file id: nothing to lose).
        let mut opened = dir.open_rw(&part);
        for _ in 0..50 {
            // a cancelled run's writer thread may still be closing its handle
            if !matches!(opened, Err(fsx::FsError::Busy)) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            opened = dir.open_rw(&part);
        }
        let file = match (opened, job.file_id.as_deref()) {
            (Ok(f), Some(want)) => {
                if fsx::file_id(&f).map(fid_str).map_err(s)? != want {
                    return Err(Fail::NeedsDecision("the .part is a different file than the one this job created".into()));
                }
                f
            }
            (Ok(f), None) => {
                if f.metadata().map_err(s)?.len() != 0 {
                    return Err(Fail::NeedsDecision("a .part this job did not create is in the folder".into()));
                }
                resume = None;
                f
            }
            (Err(fsx::FsError::NotFound), _) => {
                resume = None;
                self.forget(id, &dir, &side, job.epoch + 1)?; // before a new file replaces the old claims
                let f = dir.create_new(&part).map_err(|e| Fail::Reparse(e.to_string()))?;
                failpoint::hit("after_part_created");
                f
            }
            (Err(fsx::FsError::Reparse(m)), _) => return Err(Fail::Reparse(m)),
            (Err(e), _) => return Err(Fail::Io(e.to_string())),
        };
        if resume.is_none() && job.done > 0 {
            self.forget(id, &dir, &side, job.epoch + 1)?; // old offsets are gone BEFORE anything is truncated
        }
        let fid = fsx::file_id(&file).map_err(s)?;
        self.st().set_file_id(id, &fid_str(fid)).map_err(Fail::Io)?;
        self.st().set_state(id, "downloading", None).map_err(Fail::Io)?;
        let creds = self.creds_for(&job);
        let policy = Arc::new(net::Policy { allow_private: job.allow_private.iter().filter(|h| !h.is_empty()).cloned().collect() });
        let free = fsx::free_space(&dir.path);
        let limit = limit.or_else(|| {
            (self.global.rate() > 0).then(|| Arc::new(limiter::JobLimit { job: limiter::Bucket::new(0), queue: None, global: self.global.clone() }))
        });
        let mut cp = |snap: &seg::Snapshot| -> Result<(), Fail> {
            let segs = sidecar::compact(&snap.segs);
            if let Some(total) = snap.total {
                let sc = sidecar::Sidecar {
                    v: 1,
                    job: id.to_string(),
                    url: finalize::clean_url(&job.url),
                    final_url: finalize::clean_url(&snap.final_url),
                    name: job.name.clone(),
                    validator: snap.validator.clone(),
                    total,
                    epoch: snap.epoch,
                    fid: fid_str(fid),
                    segs: segs.clone(),
                };
                if let Some(raw) = sidecar::encode(&sc) {
                    dir.write_atomic(&side, &raw).map_err(s)?;
                }
            }
            failpoint::hit("after_sidecar");
            self.st().save_checkpoint(id, &snap.final_url, snap.validator.as_deref(), snap.total, snap.epoch, &segs).map_err(Fail::Io)
        };
        let file = Arc::new(file);
        let rq = seg::Request { url, creds, policy, file: file.clone(), free, resume, limit, checkpoint: &mut cp, live };
        let cfg =
            self.conns.lock().unwrap_or_else(|p| p.into_inner()).for_host(rq.url.host_str().unwrap_or(""), self.cfg.clone(), rq.creds.ua.as_deref());
        // the `.sha256` check runs beside the download (it is only needed at finalisation), so it no longer delays the
        // first byte by a whole connection; it holds a connection slot like any connection (per-host limits stay exact)
        let slots = cfg.slots.clone();
        let sidecar = async {
            if !check_sidecar {
                return Ok(None);
            }
            let mut permits = Vec::with_capacity(slots.len());
            for sl in slots {
                permits.push(sl.acquire_owned().await.map_err(s)?);
            }
            let h = self.sidecar_hash(&job).await;
            self.st()
                .conn
                .execute(
                    "UPDATE jobs SET sha256_expected = COALESCE(?2, sha256_expected), flags = flags | ?3 WHERE id = ?1",
                    rusqlite::params![id, h, store::SIDECAR_CHECKED],
                )
                .map_err(s)?;
            Ok::<_, Fail>(h)
        };
        let (found, done) = tokio::join!(sidecar, seg::download(rq, cfg));
        let done = done?;
        if let Some(h) = found? {
            job.sha256_expected = Some(h);
        }
        let final_url = url::Url::parse(&done.final_url).or_else(|_| url::Url::parse(&job.url)).map_err(s)?;
        let named = name::server_name(&job.name, &url::Url::parse(&job.url).map_err(s)?, &final_url, done.disposition.as_deref(), &done.content_type);
        // an error text sent as "200 OK" is not the file (a published hash decides better, in finalize). Its bytes
        // are forgotten: the next run starts over instead of finding the same words complete.
        // A picture's old .gif address may lead to an SVG, which is text and says so (w3.org).
        if job.sha256_expected.is_none() && !done.content_type.starts_with("image/svg") {
            use std::io::{Read, Seek};
            let mut body = Vec::with_capacity(name::WORDS);
            let mut f: &std::fs::File = &file;
            f.rewind().and_then(|_| f.take(name::WORDS as u64).read_to_end(&mut body)).map_err(s)?;
            // but a self-extracting archive starts with a long script: a zip has its end record
            let mut tail = Vec::with_capacity(name::WORDS);
            let end = f.metadata().map_err(s)?.len().saturating_sub(name::WORDS as u64);
            f.seek(std::io::SeekFrom::Start(end)).and_then(|_| f.take(name::WORDS as u64).read_to_end(&mut tail)).map_err(s)?;
            if name::words_not_file(named.as_deref().unwrap_or(&job.name), &body) && !tail.windows(4).any(|w| w == b"PK\x05\x06") {
                let epoch = self.job(id)?.epoch + 1;
                self.forget(id, &dir, &side, epoch)?;
                return Err(Fail::Html);
            }
        }
        drop(file); // the writer thread has exited: this was the last handle
        failpoint::hit("before_finalizing");
        self.st().set_state(id, "finalizing", None).map_err(Fail::Io)?;
        let name = match named {
            Some(n) => self.claim_name(&job, &dir, &n)?,
            None => job.name.clone(),
        };
        let fin = {
            let (dir, part, exp, url, refr, repl) =
                (&dir, part.clone(), job.sha256_expected.clone(), job.url.clone(), job.referrer.clone(), job.replaces.clone());
            let total = done.total;
            let mut intent = |target: &str, sha: &str| self.st().set_intent(id, target, sha).map_err(Fail::Io);
            tokio::task::block_in_place(|| {
                finalize::finalize(dir, &part, &name, total, exp.as_deref(), &url, refr.as_deref(), Some(fid), repl.as_deref(), &mut intent)
            })?
        };
        let (state, prot) = match &fin.protection {
            finalize::Protection::Protected => ("complete", "protected"),
            finalize::Protection::Unprotected(_) => ("unprotected", "unprotected"),
        };
        // the sidecar goes first: after a crash here the job is still "finalizing" and reconcile() finishes it
        let _ = dir.delete(&side);
        failpoint::hit("before_finish");
        self.st().finish(id, state, &fin.name, &fin.sha256, prot).map_err(Fail::Io)?;
        failpoint::hit("after_finish");
        self.creds.lock().unwrap_or_else(|p| p.into_inner()).remove(id);
        Ok(Outcome {
            path: dir.path.join(&fin.name),
            name: fin.name,
            sha256: fin.sha256,
            protection: fin.protection,
            unverified: done.validator.is_none(),
            transfer: done,
        })
    }

    /// sync queue check (Q-05): one conditional GET (If-None-Match with a strong ETag, else If-Modified-Since,
    /// plus Range 0-0 so a changed file costs a few bytes). 304 => unchanged, nothing read. 2xx => changed:
    /// the job is prepared to download again and replace only its own published file. No validator at all =>
    /// compare the total size (a weaker signal, recorded in history).
    pub async fn sync_check(&self, id: &str) -> Result<bool, Fail> {
        let job = self.job(id)?;
        if job.state != "complete" && job.state != "unprotected" {
            return Ok(false);
        }
        let url = url::Url::parse(job.final_url.as_deref().unwrap_or(&job.url)).map_err(s)?;
        let policy = Arc::new(net::Policy { allow_private: job.allow_private.iter().filter(|h| !h.is_empty()).cloned().collect() });
        policy.check_url(&url).map_err(|e| Fail::Forbidden(e.0))?;
        let creds = self.creds_for(&job);
        // the browser's UA and a Digest login too, as the download itself sends them (headers_for, not for_url)
        let c = self.side_client(&url, policy, 30, &creds).map_err(Fail::Io)?;
        let mut rq = c.get(url.clone()).header("Range", "bytes=0-0");
        match job.validator.as_deref() {
            Some(v) if v.starts_with('"') => rq = rq.header("If-None-Match", v),
            Some(v) => rq = rq.header("If-Modified-Since", v),
            None => {}
        }
        for (k, v) in creds.headers_for(&url) {
            rq = rq.header(k.as_str(), v.as_str());
        }
        let r = net::send(rq, &creds).await.map_err(|e| Fail::Io(e.to_string()))?;
        let st = r.status().as_u16();
        let changed = match st {
            304 => false,
            200..=299 => match job.validator {
                Some(_) => true,
                None => http::content_range(r.headers()).and_then(|c| c.2).or(r.content_length()) != job.size,
            },
            401 | 403 => return Err(Fail::Auth),
            404 | 410 => return Err(Fail::Gone),
            _ => return Err(Fail::Http(st)),
        };
        drop(r); // never read a body here
        let mut stg = self.st();
        stg.conn
            .execute(
                "INSERT INTO history(job_id, at, event, detail) VALUES (?1, ?2, 'sync-check', ?3)",
                rusqlite::params![id, store::now(), st.to_string()],
            )
            .map_err(s)?;
        if changed {
            stg.prepare_resync(id).map_err(Fail::Io)?;
        }
        Ok(changed)
    }

    /// IDM "Preview" of a zip before it downloads: the names in its central directory, read with Range requests
    /// from the end of the file (the job's own cookie and login, the same address checks as a download)
    pub async fn zip_list(&self, id: &str) -> Result<Vec<zipls::Entry>, Fail> {
        let job = self.job(id)?;
        let url = url::Url::parse(job.final_url.as_deref().unwrap_or(&job.url)).map_err(s)?;
        let policy = Arc::new(net::Policy { allow_private: job.allow_private.iter().filter(|h| !h.is_empty()).cloned().collect() });
        policy.check_url(&url).map_err(|e| Fail::Forbidden(e.0))?;
        let creds = self.creds_for(&job);
        // the browser's UA and a Digest login too, as the download itself sends them (headers_for, not for_url)
        let c = self.side_client(&url, policy, 30, &creds).map_err(Fail::Io)?;
        let get = |range: String| {
            let mut rq = c.get(url.clone()).header("Range", range).header("Accept-Encoding", "identity");
            for (k, v) in creds.headers_for(&url) {
                rq = rq.header(k.as_str(), v.as_str());
            }
            net::send(rq, &creds)
        };
        // (bytes, where they start, size of the whole file); anything but 206 is no preview (a 200 would be the
        // whole file). A server sending more than the range it names, or more than `max`, is cut off, never buffered.
        let fetch = |range: String, max: u64| async move {
            let mut r = get(range).await.map_err(|e| Fail::Io(e.to_string()))?;
            match r.status().as_u16() {
                206 => {}
                401 | 403 => return Err(Fail::Auth),
                404 | 410 => return Err(Fail::Gone),
                c => return Err(Fail::Http(c)),
            }
            let Some((a, b, Some(total))) = http::content_range(r.headers()) else { return Err(Fail::Io("no-range".into())) };
            let want = b - a + 1;
            if want > max {
                return Err(Fail::Io("too-big".into()));
            }
            let mut body = Vec::with_capacity(want as usize);
            while let Some(ch) = r.chunk().await.map_err(|e| Fail::Io(e.to_string()))? {
                if body.len() + ch.len() > want as usize {
                    return Err(Fail::Io("bad-range".into()));
                }
                body.extend_from_slice(&ch);
            }
            Ok::<_, Fail>((body, a, total))
        };
        // the size is known from the capture: an ordinary range; else the last bytes (a suffix range)
        let first = match job.size {
            Some(n) if n > 0 => format!("bytes={}-", n.saturating_sub(zipls::TAIL)),
            _ => format!("bytes=-{}", zipls::TAIL),
        };
        let (tail, tail_start, total) = fetch(first, zipls::TAIL).await?;
        // the end record is the file's last bytes: a part that stops short of the end is not the end
        if tail_start + tail.len() as u64 != total {
            return Err(Fail::Io("bad-range".into()));
        }
        let (start, len) = zipls::locate(&tail, tail_start).ok_or_else(|| Fail::Io("not-zip".into()))?;
        if len > zipls::MAX_CD {
            return Err(Fail::Io("too-big".into()));
        }
        if start >= tail_start {
            let a = (start - tail_start) as usize;
            return Ok(zipls::entries(tail.get(a..a + len as usize).unwrap_or(&[])));
        }
        if len == 0 {
            return Ok(vec![]);
        }
        let (cd, at, _) = fetch(format!("bytes={start}-{}", start + len - 1), zipls::MAX_CD).await?;
        if at != start {
            return Err(Fail::Io("bad-range".into()));
        }
        Ok(zipls::entries(&cd))
    }

    /// R-01: is the new link the same file? One probe (Range 0-0) for size + validator; if the strong validator
    /// matches the job's and the size too => `same`, resume. Otherwise a 3-point seam check against the bytes on
    /// disk (start, middle, end of what was committed) is only a HINT ("probably the same, not verified"); the
    /// UI defaults to [start over] in a new job and keeps the old .part.
    pub async fn refresh_check(&self, id: &str, new_url: &str, creds: &[(String, String)]) -> Result<RefreshCheck, Fail> {
        let job = self.job(id)?;
        let url = url::Url::parse(new_url).map_err(|e| Fail::Forbidden(format!("bad URL: {e}")))?;
        let policy = Arc::new(net::Policy { allow_private: job.allow_private.iter().filter(|h| !h.is_empty()).cloned().collect() });
        policy.check_url(&url).map_err(|e| Fail::Forbidden(e.0))?;
        let mut creds = net::Creds::new(net::origin(&url), creds.to_vec());
        creds.referrer = job.referrer.clone();
        let c = self.side_client(&url, policy, 30, &creds).map_err(Fail::Io)?;
        let hdrs = |mut rq: reqwest::RequestBuilder| {
            for (k, v) in creds.headers_for(&url) {
                rq = rq.header(k, v);
            }
            net::send(rq.header("Accept-Encoding", "identity"), &creds)
        };
        let r = hdrs(c.get(url.clone()).header("Range", "bytes=0-0")).await.map_err(|e| Fail::Io(e.to_string()))?;
        let st = r.status().as_u16();
        if !(200..300).contains(&st) {
            return Err(match st {
                401 | 403 => Fail::Auth,
                404 | 410 => Fail::Gone,
                c => Fail::Http(c),
            });
        }
        if http::content_type(r.headers()).starts_with("text/html") {
            return Err(Fail::Html); // R-03: a login page, not the file
        }
        let size = http::content_range(r.headers()).and_then(|c| c.2).or(r.content_length().filter(|_| st == 200));
        let validator = http::validator(r.headers());
        drop(r);
        let same_size = size.is_some() && size == job.size;
        let strong = same_size && validator.is_some() && validator == job.validator && validator.as_deref().is_some_and(|v| v.starts_with('"'));
        // seam: up to 3 committed spots, 4 KiB each
        let segs = self.st().segments(id).map_err(Fail::Io)?;
        let committed: Vec<(u64, u64)> = segs.iter().filter(|s| s[2] > s[0]).map(|s| (s[0], s[2])).collect();
        let mut spots = vec![];
        if let (Some(f), Some(l)) = (committed.first(), committed.last()) {
            spots.push(f.0);
            let mid = committed[committed.len() / 2];
            spots.push(mid.0 + (mid.1 - mid.0) / 2);
            spots.push(l.1.saturating_sub(4096).max(l.0));
        }
        let mut seam = None;
        if same_size && !spots.is_empty() {
            let dir = fsx::Dir::open(&job.dir).map_err(|e| Fail::Reparse(e.to_string()))?;
            let leaf = format!("{}.part", job.name);
            let mut opened = dir.open_locked(&leaf);
            for _ in 0..50 {
                // a cancelled run's writer thread may still be closing its handle
                if !matches!(opened, Err(fsx::FsError::Busy)) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                opened = dir.open_locked(&leaf);
            }
            let part = opened.map_err(|e| Fail::Io(e.to_string()))?;
            let mut ok = true;
            for a in spots {
                let in_seg = committed.iter().find(|(s, e)| a >= *s && a < *e).map(|(_, e)| *e).unwrap_or(a);
                let b = (a + 4096).min(in_seg);
                if b <= a {
                    continue;
                }
                let r = hdrs(c.get(url.clone()).header("Range", format!("bytes={a}-{}", b - 1))).await.map_err(|e| Fail::Io(e.to_string()))?;
                if r.status().as_u16() != 206 {
                    ok = false;
                    break;
                }
                let body = net::read_max(r, 4096).await.map_err(|e| Fail::Io(e.to_string()))?;
                let mut disk = vec![0u8; (b - a) as usize];
                if body.len() != disk.len() || fsx::read_at(&part, &mut disk, a).ok() != Some(disk.len()) || body[..] != disk[..] {
                    ok = false;
                    break;
                }
            }
            seam = Some(ok);
        }
        Ok(RefreshCheck { size, same_size, strong, seam })
    }

    /// the user confirmed the refreshed link for this job (credentials replace the old ones, same origin only)
    pub fn refresh_apply(&self, id: &str, new_url: &str, creds: Vec<(String, String)>) -> Result<(), Fail> {
        let url = url::Url::parse(new_url).map_err(|e| Fail::Forbidden(format!("bad URL: {e}")))?;
        if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() {
            return Err(Fail::Forbidden("bad URL".into()));
        }
        for (_, v) in &creds {
            reqwest::header::HeaderValue::from_str(v).map_err(|_| Fail::Forbidden("bad header value".into()))?;
        }
        self.st().set_url(id, url.as_str()).map_err(Fail::Io)?;
        let mut c = self.creds.lock().unwrap_or_else(|p| p.into_inner());
        c.remove(id);
        if !creds.is_empty() {
            c.insert(id.to_string(), net::Creds::new(net::origin(&url), creds));
        }
        Ok(())
    }

    /// a site login applies to this job: `Authorization` for the job URL's origin only (memory, never persisted);
    /// a browser Cookie the job already has is kept
    pub fn set_authorization(&self, id: &str, url: &str, value: &str) -> Result<(), Fail> {
        let u = url::Url::parse(url).map_err(|e| Fail::Forbidden(format!("bad URL: {e}")))?;
        reqwest::header::HeaderValue::from_str(value).map_err(|_| Fail::Forbidden("bad header value".into()))?;
        let mut c = self.creds.lock().unwrap_or_else(|p| p.into_inner());
        let e = c.entry(id.to_string()).or_insert_with(|| net::Creds { origin: Some(net::origin(&u)), ..Default::default() });
        if e.origin != Some(net::origin(&u)) {
            return Err(Fail::Forbidden("login for another origin".into()));
        }
        e.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("authorization"));
        e.headers.push(("Authorization".into(), value.to_string()));
        e.digest = None; // Basic again: an older Digest or Windows login (an old grant) must not win over it
        net::revoke_windows(&mut e.windows);
        Ok(())
    }

    /// a site login met a 401: what does the server ask for? (one GET Range 0-0 without credentials)
    pub async fn auth_challenge(&self, id: &str) -> Option<String> {
        let job = self.job(id).ok()?;
        let url = url::Url::parse(&job.url).ok()?;
        let policy = Arc::new(net::Policy { allow_private: job.allow_private.iter().filter(|h| !h.is_empty()).cloned().collect() });
        policy.check_url(&url).ok()?;
        let c = net::client(policy, true, std::time::Duration::from_secs(30)).ok()?;
        let r = c.get(url).header("Range", "bytes=0-0").send().await.ok()?;
        (r.status().as_u16() == 401)
            .then(|| r.headers().get_all("www-authenticate").iter().filter_map(|v| v.to_str().ok()).collect::<Vec<_>>().join(", "))
    }

    /// switch a job's site login to Digest for its origin (password in memory for this session only)
    pub fn set_digest(&self, id: &str, url: &str, challenge: gdm_auth::Challenge, user: &str, pass: &str) -> Result<(), Fail> {
        let u = url::Url::parse(url).map_err(|e| Fail::Forbidden(format!("bad URL: {e}")))?;
        let cnonce = gdm_auth::new_cnonce().map_err(Fail::Io)?;
        let mut c = self.creds.lock().unwrap_or_else(|p| p.into_inner());
        let e = c.entry(id.to_string()).or_insert_with(|| net::Creds { origin: Some(net::origin(&u)), ..Default::default() });
        if e.origin != Some(net::origin(&u)) {
            return Err(Fail::Forbidden("login for another origin".into()));
        }
        e.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("authorization"));
        e.digest = Some(Arc::new(net::Digest { challenge, user: user.into(), pass: pass.into(), nc: Default::default(), cnonce }));
        net::revoke_windows(&mut e.windows);
        Ok(())
    }

    /// a job's own web server asks for a Windows login (NTLM / Negotiate): `user` None = the logged-on user (the
    /// user allowed this server), Some = a site login's name and password (memory only). Its origin only.
    pub fn set_windows(&self, id: &str, url: &str, user: Option<(String, String)>) -> Result<(), Fail> {
        let u = url::Url::parse(url).map_err(|e| Fail::Forbidden(format!("bad URL: {e}")))?;
        let mut c = self.creds.lock().unwrap_or_else(|p| p.into_inner());
        let e = c.entry(id.to_string()).or_insert_with(|| net::Creds { origin: Some(net::origin(&u)), ..Default::default() });
        if e.origin != Some(net::origin(&u)) {
            return Err(Fail::Forbidden("login for another origin".into()));
        }
        e.digest = None;
        net::revoke_windows(&mut e.windows);
        e.windows = Some(Arc::new(net::WinLogin::new(user)));
        Ok(())
    }

    /// the user took a Windows login grant back (or a job's own server no longer has one): every job of that
    /// origin (`None` = this job only) stops sending it from its next request
    pub fn clear_windows(&self, id: Option<&str>, url: &str) {
        let Ok(u) = url::Url::parse(url) else { return };
        let o = Some(net::origin(&u));
        for (k, e) in self.creds.lock().unwrap_or_else(|p| p.into_inner()).iter_mut() {
            if e.origin == o && id.is_none_or(|i| i == k) {
                net::revoke_windows(&mut e.windows);
            }
        }
    }

    /// a file GDM produced itself (a muxed video) appears in the list as finished, with its hash
    pub fn record_finished(&self, source: &str, dir: &Path, name: &str, sha256: &str) -> Result<String, Fail> {
        let id = new_id();
        let mut st = self.st();
        let dir_id = st.dir_id(dir).map_err(Fail::Io)?;
        let size = std::fs::metadata(dir.join(name)).map(|m| m.len()).ok();
        let j = store::Job {
            id: id.clone(),
            url: finalize::clean_url(source),
            final_url: None,
            referrer: None,
            name: name.into(),
            dir: dir.to_path_buf(),
            dir_id,
            state: "queued".into(),
            size,
            done: size.unwrap_or(0),
            validator: None,
            sha256_expected: None,
            sha256: None,
            epoch: 0,
            unverified: false,
            protection: None,
            error_code: None,
            file_id: None,
            allow_private: None,
            target: None,
            replaces: None,
        };
        let got = st.insert_job(&j, &|_| false).map_err(Fail::Io)?;
        let held = fsx::Dir::open(dir).ok();
        let zone = held.as_ref().and_then(|d| fsx::zone_identifier(d, name));
        #[cfg(windows)]
        let protected = finalize::zone_internet(zone.as_deref());
        #[cfg(unix)]
        let protected = held.as_ref().and_then(|d| d.open_locked(name).ok()).is_some_and(|f| fsx::os_protected(&f, zone.as_deref()).is_ok());
        let prot = if protected { "protected" } else { "unprotected" };
        st.finish(&id, if prot == "protected" { "complete" } else { "unprotected" }, &got, sha256, prot).map_err(Fail::Io)?;
        Ok(id)
    }

    /// P1 #10: `<url>.sha256` from the SAME origin (no redirect elsewhere counts), <= 4 KiB, text; the first
    /// 64-hex token, and when the line names a file it must be this file's name. Anything else => None.
    async fn sidecar_hash(&self, job: &store::Job) -> Option<String> {
        let mut u = url::Url::parse(&job.url).ok()?;
        let leaf = u.path_segments()?.next_back()?.to_string();
        if leaf.is_empty() || leaf.to_ascii_lowercase().ends_with(".sha256") {
            return None;
        }
        u.set_path(&format!("{}.sha256", u.path()));
        u.set_query(None);
        let policy = Arc::new(net::Policy { allow_private: job.allow_private.iter().filter(|h| !h.is_empty()).cloned().collect() });
        policy.check_url(&u).ok()?; // IP literals never reach the resolver: check before sending (W-02)
                                    // the job's own credentials (cookie / site login) for the same origin: a protected folder needs them too
        let creds = self.creds_for(job);
        let c = self.side_client(&u, policy, 5, &creds).ok()?;
        let mut rq = c.get(u.clone());
        for (k, v) in creds.headers_for(&u) {
            rq = rq.header(k, v);
        }
        let r = tokio::time::timeout(std::time::Duration::from_secs(5), net::send(rq, &creds)).await.ok()?.ok()?;
        if r.status().as_u16() != 200 || net::origin(r.url()) != net::origin(&u) || r.content_length().is_some_and(|n| n > 4096) {
            return None;
        }
        let b = tokio::time::timeout(std::time::Duration::from_secs(5), net::read_max(r, 4096)).await.ok()?.ok()?;
        if b.len() > 4096 {
            return None;
        }
        parse_sha256_file(&String::from_utf8_lossy(&b), &leaf)
    }

    /// the client for a job's side requests (its .sha256, a zip's list, a sync check, a new address): the same
    /// User-Agent as its download, the user's own setting first
    fn side_client(&self, url: &url::Url, policy: Arc<net::Policy>, secs: u64, creds: &net::Creds) -> Result<reqwest::Client, String> {
        let cfg = self.conns.lock().unwrap_or_else(|p| p.into_inner()).for_host(url.host_str().unwrap_or(""), self.cfg.clone(), creds.ua.as_deref());
        net::client_ua(policy, true, std::time::Duration::from_secs(secs), cfg.user_agent.as_deref(), creds.jar())
    }

    /// what every request of a job is sent with: its in-memory credentials and the page it was found on
    fn creds_for(&self, job: &store::Job) -> net::Creds {
        let mut c = self.creds.lock().unwrap_or_else(|p| p.into_inner()).get(&job.id).cloned().unwrap_or_default();
        c.referrer = job.referrer.clone();
        c
    }

    /// the in-memory credentials of a job (to carry them to a re-added job; never persisted)
    pub fn creds_of(&self, id: &str) -> Vec<(String, String)> {
        let c = self.creds.lock().unwrap_or_else(|p| p.into_inner());
        let Some(c) = c.get(id) else { return vec![] };
        c.headers.iter().cloned().chain(c.ua.clone().map(|u| ("User-Agent".to_string(), u))).collect()
    }

    /// what a moved or renamed job takes along: the browser's Cookie and User-Agent headers and a browser login's
    /// cookies, read together and only while they belong to `url`'s origin (the address may have been refreshed to
    /// another site meanwhile: then nothing goes along). A typed or saved login is applied again by `start`.
    pub fn carried(&self, id: &str, url: &str) -> (Vec<(String, String)>, Arc<[net::Cookie]>) {
        let c = self.creds.lock().unwrap_or_else(|p| p.into_inner());
        let Some(c) = c.get(id).filter(|c| url::Url::parse(url).is_ok_and(|u| c.origin.as_ref() == Some(&net::origin(&u)))) else {
            return Default::default();
        };
        let h =
            c.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("cookie")).cloned().chain(c.ua.clone().map(|u| ("User-Agent".to_string(), u)));
        (h.collect(), c.cookies.clone())
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.running.lock().unwrap_or_else(|p| p.into_inner()).contains(id)
    }

    /// after a cancelled (paused) run: a job left "downloading" becomes "paused"; "finalizing" stays so the
    /// next run reconciles the publication intent
    pub fn stopped(&self, id: &str) -> Result<(), Fail> {
        let j = self.job(id)?;
        if j.state == "downloading" || j.state == "queued" {
            self.st().set_state(id, "paused", None).map_err(Fail::Io)?;
        }
        Ok(())
    }

    /// remove a job from the list. An unfinished job's own .part and sidecar are deleted (a .part that is not
    /// the file this job created is left alone, N-03); a finished file goes to the Recycle Bin only when asked
    /// and only when it is still the file this job published.
    /// IDM "Move/Rename": a finished file goes to `to` (a path the user chose in the native Save dialog, which asked
    /// before replacing a file there), on this disk or another; the row follows it. Blocking: another disk = a copy
    pub fn move_done(&self, id: &str, to: &Path) -> Result<(), Fail> {
        let job = self.job(id)?;
        if !matches!(job.state.as_str(), "complete" | "unprotected") {
            return Err(Fail::Io("not-finished".into()));
        }
        let e = |x: fsx::FsError| Fail::Io(x.to_string());
        let leaf = to.file_name().and_then(|n| n.to_str()).ok_or_else(|| Fail::Io("bad-name".into()))?;
        let dir = fsx::Dir::open(to.parent().unwrap_or(to)).map_err(e)?;
        let (from, to) = (job.dir.join(&job.name), dir.path.join(leaf));
        if !from.is_file() {
            return Err(Fail::Io("missing".into()));
        }
        if from == to {
            return Ok(());
        }
        let id_at = |p: &Path| std::fs::File::open(p).ok().and_then(|f| fsx::file_id(&f).ok()).map(fid_str);
        let is = Some(id_at(&from).ok_or_else(|| Fail::Io("file-busy".into()))?);
        // a file put in the place of GDM's own meanwhile is moved, but never becomes GDM's (Delete with file)
        let ours = is == job.file_id;
        // the file there goes to the Recycle Bin, never lost for good (only the letter case changes: it is this very one)
        if to.exists() && id_at(&to) != is {
            fsx::recycle(&to).map_err(e)?;
        }
        fsx::move_file(&from, &to).map_err(e)?;
        let new = if ours { id_at(&to) } else { job.file_id };
        // a disk without Mark-of-the-Web (FAT, exFAT, a USB stick) drops it: Open must not trust the file any more
        let marked = std::fs::File::open(&to).is_ok_and(|f| fsx::os_protected(&f, fsx::zone_identifier(&dir, leaf).as_deref()).is_ok());
        if let Err(m) = self.st().set_place(id, &dir.path, leaf, new.as_deref(), marked) {
            let _ = fsx::move_file(&to, &from); // the row still names the old place: the file goes back to it
            return Err(Fail::Io(m));
        }
        Ok(())
    }

    pub fn remove(&self, id: &str, delete_file: bool) -> Result<(), Fail> {
        if self.is_running(id) {
            return Err(Fail::Io("pause the job first".into()));
        }
        let job = self.job(id)?;
        if let Ok(dir) = fsx::Dir::open(&job.dir) {
            let open = |leaf: &str| {
                let mut r = dir.open_locked(leaf);
                for _ in 0..50 {
                    // a cancelled run's writer thread may still be closing its handle
                    if !matches!(r, Err(fsx::FsError::Busy)) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    r = dir.open_locked(leaf);
                }
                r
            };
            let ours = |leaf: &str| match (open(leaf), job.file_id.as_deref()) {
                (Ok(f), Some(want)) => fsx::file_id(&f).map(fid_str).ok().as_deref() == Some(want),
                _ => false,
            };
            if job.state == "complete" || job.state == "unprotected" {
                if delete_file && ours(&job.name) {
                    fsx::recycle(&dir.path.join(&job.name)).map_err(|e| Fail::Io(e.to_string()))?;
                }
            } else {
                let part = format!("{}.part", job.name);
                if ours(&part) {
                    dir.delete(&part).map_err(|e| Fail::Io(e.to_string()))?;
                }
                let _ = dir.delete(&sidecar::leaf(&job.name));
            }
        }
        self.creds.lock().unwrap_or_else(|p| p.into_inner()).remove(id);
        self.st().delete_job(id).map_err(Fail::Io)
    }

    /// N-04 for a server-given name: the first of "n", "n (1)" ... that no file, .part or other job holds,
    /// reserved for this job now; none free => the job keeps its own name
    fn claim_name(&self, job: &store::Job, dir: &fsx::Dir, want: &str) -> Result<String, Fail> {
        for n in 0..100 {
            let cand = if n == 0 { want.to_string() } else { name::with_counter(want, n) };
            // the job's own name in other letter case ("vc_redist.x64.exe" -> "VC_redist.x64.exe"): the .part found
            // there is this job's own, and the name is already reserved for it (names are keyed without case)
            if store::name_key(&cand) == store::name_key(&job.name) {
                return Ok(cand);
            }
            if dir.exists(&cand) || dir.exists(&format!("{cand}.part")) || dir.exists(&sidecar::leaf(&cand)) {
                continue;
            }
            let st = self.st();
            let key = store::name_key(&cand);
            let p = rusqlite::params![job.dir_id, key, job.id];
            st.conn.execute("INSERT OR IGNORE INTO names(dir_id, name_key, job_id) VALUES (?1, ?2, ?3)", p).map_err(s)?;
            let owner: String = st
                .conn
                .query_row("SELECT job_id FROM names WHERE dir_id = ?1 AND name_key = ?2", rusqlite::params![job.dir_id, key], |r| r.get(0))
                .map_err(s)?;
            if owner == job.id {
                return Ok(cand);
            }
        }
        Ok(job.name.clone())
    }

    /// drop every committed offset of a job (database first, then its sidecar) before its bytes are replaced
    fn forget(&self, id: &str, dir: &fsx::Dir, side: &str, epoch: u64) -> Result<(), Fail> {
        self.st().reset(id, epoch).map_err(Fail::Io)?;
        let _ = dir.delete(side);
        failpoint::hit("after_reset");
        Ok(())
    }
}
