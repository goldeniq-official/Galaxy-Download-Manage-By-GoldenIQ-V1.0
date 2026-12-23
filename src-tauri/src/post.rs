// SPDX-License-Identifier: RPL-1.5
//! A download that came from a form (POST, IDM parity), on a site the user let GDM take them from. The browser has
//! already sent the form once; GDM sends it ONE more time and never again: no probe, no Range, no retry, no
//! resume, no redirect followed, a client of its own with no connection reused (`net::client_once`). The browser's
//! copy stays paused until GDM's copy has started on disk (`Gate::Taken`); anything else before that and the
//! browser keeps its copy (the row goes). The form lives in memory only, for that one send: a pause, a broken
//! connection or a restart leaves a row that says to send the form again on the page.
use crate::app::{lock, App};
use gdm_core::store::POST_ONCE;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

const TIMEOUT: Duration = Duration::from_secs(30);
/// forms waiting for their answer at one time (a page cannot pile up sends)
const MAX_OPEN: usize = 8;

/// what the browser sent: the form's type and bytes, and what its own copy looked like (to compare GDM's answer)
pub struct Form {
    pub ctype: String,
    pub body: Vec<u8>,
    pub size: Option<u64>,
    pub mime: Option<String>,
}

impl Drop for Form {
    fn drop(&mut self) {
        for b in self.body.iter_mut() {
            // SAFETY: a valid &mut u8; volatile so the wipe of a form (it may hold a token) is not optimised away
            unsafe { std::ptr::write_volatile(b, 0) };
        }
    }
}

impl std::fmt::Debug for Form {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Form({}, {} bytes)", self.ctype, self.body.len())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Gate {
    Waiting,
    /// GDM's copy is on disk and running: the browser's copy may go
    Taken,
    /// the browser keeps its copy (why: for the popup)
    Refused(String),
}

struct Open {
    job: String,
    gate: Gate,
    at: Instant,
    /// the extension has read `Taken` (and cancels its copy): before that, a failure still gives the browser its copy
    told: bool,
}

fn forms() -> &'static Mutex<HashMap<String, Form>> {
    static F: OnceLock<Mutex<HashMap<String, Form>>> = OnceLock::new();
    F.get_or_init(Default::default)
}

fn gates() -> &'static Mutex<HashMap<String, Open>> {
    static G: OnceLock<Mutex<HashMap<String, Open>>> = OnceLock::new();
    G.get_or_init(Default::default)
}

/// the answer for a handoff id (a repeated HandoffPost or a PostState): never a second send
pub fn state(hid: &str) -> Option<Gate> {
    lock(gates()).get_mut(hid).map(|o| {
        o.told |= o.gate == Gate::Taken;
        o.gate.clone()
    })
}

fn set_gate(job: &str, g: Gate) {
    for o in lock(gates()).values_mut().filter(|o| o.job == job) {
        if o.gate == Gate::Waiting {
            o.gate = g.clone();
        }
    }
}

/// the send failed or the row went before the extension read `Taken`: the browser keeps its copy (true = so)
fn fail_gate(job: &str, why: &str) -> bool {
    let mut hit = false;
    for o in lock(gates()).values_mut().filter(|o| o.job == job && (o.gate == Gate::Waiting || (o.gate == Gate::Taken && !o.told))) {
        o.gate = Gate::Refused(why.into());
        hit = true;
    }
    hit
}

fn gate_of(job: &str) -> Option<Gate> {
    lock(gates()).values().find(|o| o.job == job).map(|o| o.gate.clone())
}

/// the send ended before GDM's copy started: the browser keeps its copy, so this row is removed after its run
pub fn refused(job: &str) -> bool {
    matches!(gate_of(job), Some(Gate::Refused(_)))
}

pub fn is_post(engine: &gdm_core::Engine, id: &str) -> bool {
    lock(&engine.store).conn.query_row("SELECT flags & ?2 FROM jobs WHERE id = ?1", (id, POST_ONCE), |r| r.get::<_, i64>(0)).is_ok_and(|f| f != 0)
}

pub fn work_dir(job_dir: &Path, id: &str) -> PathBuf {
    job_dir.join(format!(".gdm-post-{id}"))
}

/// removing a form's row deletes what it fetched and its form
pub fn forget(engine: &gdm_core::Engine, id: &str) {
    lock(forms()).remove(id);
    fail_gate(id, "removed"); // a Dup or the user ended it first: the browser keeps its copy, the slot is free
    if let Ok(j) = engine.job(id) {
        let _ = std::fs::remove_dir_all(work_dir(&j.dir, id));
    }
}

impl App {
    /// HandoffPost: a row for the form's file, its form kept for the one send, and the send started now (the Download
    /// window does not hold it: a form's answer may not wait). Never matched with another row of that address.
    #[allow(clippy::too_many_arguments)] // one per field of the browser's HandoffPost
    pub fn post_add(
        self: &Arc<Self>,
        hid: &str,
        url: &str,
        name: Option<String>,
        referrer: Option<String>,
        creds: Vec<(String, String)>,
        typed: bool,
        form: Form,
    ) -> Result<String, String> {
        {
            let mut g = lock(gates());
            g.retain(|_, o| o.at.elapsed() < Duration::from_secs(600));
            if g.contains_key(hid) {
                return Err("busy".into()); // the same id again is answered by `state`, never sent twice
            }
            if g.values().filter(|o| o.gate == Gate::Waiting).count() >= MAX_OPEN {
                return Err("busy".into());
            }
        }
        let u = url::Url::parse(url).map_err(|_| "bad-url".to_string())?;
        let guess = name.clone().unwrap_or_else(|| gdm_core::name::file_name(None, &u));
        let dir = self.category_dir(&self.category_for_url(&guess, url));
        std::fs::create_dir_all(&dir).map_err(|e| format!("dir: {e}"))?;
        let id = self.engine.add(gdm_core::NewJob { url: url.into(), dir, name, referrer, creds, sha256: None, typed }).map_err(|e| e.code())?;
        // ponytail: two statements (add, then the flag); a crash between them leaves a queued row without it, which
        // nothing starts by itself. A failed flag write never leaves a row that a start would fetch with GET
        let flagged = lock(&self.engine.store).conn.execute("UPDATE jobs SET flags = flags | ?2 WHERE id = ?1", (&id, POST_ONCE));
        if let Err(e) = flagged {
            let _ = self.engine.remove(&id, false);
            return Err(e.to_string());
        }
        lock(forms()).insert(id.clone(), form);
        lock(gates()).insert(hid.to_string(), Open { job: id.clone(), gate: Gate::Waiting, at: Instant::now(), told: false });
        self.start(&id, gdm_core::Unverified::Ask);
        self.bump();
        Ok(id)
    }

    pub async fn post_run(
        self: &Arc<Self>,
        id: &str,
        limit: Option<Arc<gdm_core::limiter::JobLimit>>,
        live: Arc<gdm_core::seg::Live>,
    ) -> Result<gdm_core::Outcome, gdm_core::Fail> {
        let set = |state: &str, err: Option<&str>| {
            let _ = lock(&self.engine.store).set_state(id, state, err);
        };
        // the form goes out once: taken from memory before anything is sent
        let Some(form) = lock(forms()).remove(id) else {
            if let Ok(j) = self.engine.job(id) {
                let _ = std::fs::remove_dir_all(work_dir(&j.dir, id));
            }
            set("paused", Some("post-again: the form is not sent twice"));
            return Err(gdm_core::Fail::Io("post-again".into()));
        };
        set("downloading", None);
        self.bump();
        let r = self.post_steps(id, form, limit, &live).await;
        live.conns.store(0, Relaxed);
        match r {
            Ok(o) => Ok(o),
            Err(e) if fail_gate(id, &e) => {
                // before the extension let its copy go: the browser keeps its own and this row goes (after the run)
                Err(gdm_core::Fail::Io(e))
            }
            Err(e) if e == "blocked" => {
                set("blocked", Some("Blocked: antivirus"));
                Err(gdm_core::Fail::Blocked(e))
            }
            Err(e) => {
                set("failed", Some(&format!("post-broken: {e}")));
                Err(gdm_core::Fail::Io(e))
            }
        }
    }

    async fn post_steps(
        self: &Arc<Self>,
        id: &str,
        mut form: Form,
        limit: Option<Arc<gdm_core::limiter::JobLimit>>,
        live: &gdm_core::seg::Live,
    ) -> Result<gdm_core::Outcome, String> {
        let job = self.engine.job(id).map_err(|e| e.code())?;
        let u = url::Url::parse(&job.url).map_err(|_| "bad-url".to_string())?;
        let policy = Arc::new(gdm_core::net::Policy { allow_private: job.allow_private.iter().filter(|h| !h.is_empty()).cloned().collect() });
        policy.check_url(&u).map_err(|e| format!("Forbidden: {}", e.0))?;
        let creds = self.engine.creds_of(id);
        let ua = creds.iter().find(|(k, _)| k.eq_ignore_ascii_case("user-agent")).map(|(_, v)| v.clone());
        let c = gdm_core::net::client_once(policy, TIMEOUT, ua.as_deref())?;
        let mut rq = c
            .post(u.clone())
            .header(gdm_core::reqwest::header::CONTENT_TYPE, form.ctype.as_str())
            .header(gdm_core::reqwest::header::ACCEPT_ENCODING, "identity")
            .body(std::mem::take(&mut form.body));
        for (k, v) in creds.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("user-agent")) {
            rq = rq.header(k.as_str(), v.as_str());
        }
        if let Some(r) = &job.referrer {
            rq = rq.header(gdm_core::reqwest::header::REFERER, r.as_str());
        }
        let mut r = tokio::time::timeout(TIMEOUT, rq.send()).await.map_err(|_| "Timeout: no answer".to_string())?.map_err(|e| format!("net: {e}"))?;
        let len = check(&r, &form)?;
        let want = len.or(form.size); // equal when both are known (`check`)
        live.total.store(len.unwrap_or(0), Relaxed);
        live.conns.store(1, Relaxed);
        self.save_size(id, len, 0);

        let work = work_dir(&job.dir, id);
        std::fs::create_dir_all(&work).map_err(|e| format!("Io: {e}"))?;
        let data = work.join("data");
        let f = tokio::fs::File::create(&data).await.map_err(|e| format!("Io: {e}"))?;
        let mut f = tokio::io::BufWriter::with_capacity(1 << 20, f);
        let mut at = 0u64;
        let mut saved = Instant::now();
        loop {
            let ch = tokio::time::timeout(TIMEOUT, r.chunk())
                .await
                .map_err(|_| "Timeout: the answer stopped".to_string())?
                .map_err(|e| format!("net: {e}"))?;
            let Some(ch) = ch else { break };
            if let Some(l) = &limit {
                l.take(ch.len() as u64).await;
            }
            f.write_all(&ch).await.map_err(|e| format!("Io: {e}"))?;
            at += ch.len() as u64;
            live.written.store(at, Relaxed);
            if want.is_some_and(|n| at > n) {
                return Err("net: more bytes than the browser's copy has".into());
            }
            if gate_of(id) == Some(Gate::Waiting) {
                // the first bytes are on disk: the browser's copy may go now
                f.flush().await.map_err(|e| format!("Io: {e}"))?;
                set_gate(id, Gate::Taken);
            }
            if saved.elapsed() > Duration::from_secs(2) {
                self.save_size(id, len, at);
                saved = Instant::now();
            }
        }
        f.flush().await.map_err(|e| format!("Io: {e}"))?;
        f.into_inner().sync_all().await.map_err(|e| format!("Io: {e}"))?;
        if at == 0 {
            return Err("post-refused: an empty answer".into()); // the browser never reports a size of 0: it keeps it
        }
        if let Some(n) = want.filter(|n| at != *n) {
            return Err(format!("net: the answer ended at {at} of {n}"));
        }
        self.save_size(id, Some(at), at);
        if let Some(want) = &job.sha256_expected {
            let got = std::fs::File::open(&data).and_then(|f| gdm_core::finalize::sha_handle(&f)).map_err(|e| format!("Io: {e}"))?;
            if !got.eq_ignore_ascii_case(want) {
                let _ = std::fs::remove_file(&data);
                return Err("HashMismatch: HashMismatch".into());
            }
        }
        let out = work.join(&job.name);
        std::fs::rename(&data, &out).map_err(|e| format!("Io: {e}"))?;
        let o = self.publish(id, &out, &gdm_core::finalize::clean_url(&job.url))?;
        let _ = std::fs::remove_dir_all(&work);
        Ok(o)
    }
}

/// GDM's answer is the file the browser got, as far as the head can tell: 200 only (a redirect, a 202 "being made",
/// a 204, a range answer: no), no web page or error document unless the browser's own copy was one, and the size
/// the browser saw when both are known. Returns the announced length.
fn check(r: &gdm_core::reqwest::Response, form: &Form) -> Result<Option<u64>, String> {
    let s = r.status().as_u16();
    if s != 200 {
        return Err(format!("post-refused: http {s}"));
    }
    let h = r.headers();
    if h.contains_key(gdm_core::reqwest::header::CONTENT_RANGE) {
        return Err("post-refused: a part of a file".into());
    }
    let ct = h
        .get(gdm_core::reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let page = |m: &str| {
        matches!(m, "text/html" | "application/xhtml+xml" | "application/json" | "text/xml" | "application/xml" | "application/problem+json")
    };
    let theirs = form.mime.as_deref().map(|m| m.split(';').next().unwrap_or("").trim().to_ascii_lowercase()).unwrap_or_default();
    if page(&ct) && !page(&theirs) {
        return Err(format!("post-refused: the site answered with {ct}"));
    }
    let enc = h.get(gdm_core::reqwest::header::CONTENT_ENCODING).and_then(|v| v.to_str().ok()).unwrap_or("identity").trim().to_ascii_lowercase();
    if enc != "identity" {
        return Err(format!("post-refused: a {enc} answer")); // GDM would save the packed bytes; the browser unpacks
    }
    let len = r.content_length();
    if let (Some(a), Some(b)) = (len, form.size) {
        if a != b {
            return Err(format!("post-refused: {a} bytes, the browser's copy has {b}"));
        }
    }
    Ok(len)
}
