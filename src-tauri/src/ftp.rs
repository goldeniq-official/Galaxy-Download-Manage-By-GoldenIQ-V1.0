// SPDX-License-Identifier: RPL-1.5
//! One run of an `ftp://` / `ftps://` row (App::start runs this instead of the HTTP engine, like a video row).
//! The bytes go to a work folder next to the file; a pause keeps them and the next run continues with REST, but
//! only when the server still reports the size and time (SIZE/MDTM) it had when the download began. The finished
//! A bigger file comes over several connections (gdm_core::ftpseg) when the server proves it can: SIZE, MDTM and
//! REST. A server that cannot, and a file begun with one connection, go on with one.
//! The finished file is published like every other download (Mark of the Web, antivirus, name counter).
use crate::app::{lock, App};
use gdm_core::ftp::{self, Remote, Session};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const TIMEOUT: Duration = Duration::from_secs(30);

pub fn is_ftp(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "ftp" | "ftps"))
}

pub fn work_dir(job_dir: &Path, id: &str) -> PathBuf {
    job_dir.join(format!(".gdm-ftp-{id}"))
}

/// removing an FTP row deletes what it fetched so far
pub fn forget(engine: &gdm_core::Engine, id: &str) {
    if let Ok(j) = engine.job(id) {
        let _ = std::fs::remove_dir_all(work_dir(&j.dir, id));
    }
}

/// what the kept bytes were fetched from: the address, the login name (never the password) and the server's size
/// and time for the file
#[derive(serde::Serialize, serde::Deserialize, PartialEq, Clone, Debug)]
struct Seen {
    url: String,
    user: Option<String>,
    size: Option<u64>,
    mdtm: Option<String>,
}

/// a download over several connections: what `parts.dat` was fetched from and which of its bytes are on the disk
#[derive(serde::Serialize, serde::Deserialize)]
struct Parts {
    seen: Seen,
    segs: Vec<gdm_core::ftpseg::Seg>,
}

/// written whole, then renamed
fn write_json<T: serde::Serialize>(at: &Path, v: &T) -> Result<(), String> {
    let tmp = at.with_extension("tmp");
    let io = |e: std::io::Error| format!("Io: {e}");
    let mut f = std::fs::File::create(&tmp).map_err(io)?;
    std::io::Write::write_all(&mut f, &serde_json::to_vec(v).map_err(|e| format!("Io: {e}"))?).map_err(io)?;
    f.sync_data().map_err(io)?; // a power loss never leaves an empty record under the real name
    drop(f);
    std::fs::rename(&tmp, at).map_err(io)
}

/// removed, or was not there
fn wipe(p: &Path) -> Result<(), String> {
    match std::fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Io: {e}")),
        _ => Ok(()),
    }
}

/// the bytes kept belong to the file the server has now: same address and login, same size and time, both known.
/// An unknown time or size cannot prove it, so the download starts over (a wrong seam is worse than a second
/// download). SIZE + MDTM stay a weak proof: the same size written in the same second is not told apart.
fn same_file(old: &Seen, now: &Seen) -> bool {
    old.size.is_some() && old.mdtm.is_some() && old == now
}

impl App {
    pub async fn ftp_run(
        self: &Arc<Self>,
        id: &str,
        limit: Option<Arc<gdm_core::limiter::JobLimit>>,
        live: Arc<gdm_core::seg::Live>,
    ) -> Result<gdm_core::Outcome, gdm_core::Fail> {
        let set = |state: &str, err: Option<&str>| {
            let _ = lock(&self.engine.store).set_state(id, state, err);
        };
        set("downloading", None);
        self.bump();
        match self.ftp_steps(id, limit, &live).await {
            Ok(o) => Ok(o),
            Err(e) if e == "blocked" => {
                set("blocked", Some("Blocked: antivirus"));
                Err(gdm_core::Fail::Blocked(e))
            }
            Err(e) => {
                // a login the server refused waits for the user, like Auth over HTTP; anything else is a failure
                let paused = e.starts_with("ftp-login") || e.starts_with("ftp-insecure-login") || e.starts_with("Forbidden");
                set(if paused { "paused" } else { "failed" }, Some(&e));
                Err(gdm_core::Fail::Io(e))
            }
        }
    }

    async fn ftp_steps(
        self: &Arc<Self>,
        id: &str,
        limit: Option<Arc<gdm_core::limiter::JobLimit>>,
        live: &gdm_core::seg::Live,
    ) -> Result<gdm_core::Outcome, String> {
        let job = self.engine.job(id).map_err(|e| e.code())?;
        let u = url::Url::parse(&job.url).map_err(|_| "ftp-path".to_string())?;
        let path = ftp::path_of(&u)?;
        let policy = gdm_core::net::Policy { allow_private: job.allow_private.iter().filter(|h| !h.is_empty()).cloned().collect() };
        let login = crate::creds::matching(&lock(&self.settings).site_logins, &job.url).cloned();
        let user = login.as_ref().map(|l| l.user.clone());
        let login = match login {
            Some(l) => Some(crate::creds::load(&l.id).ok_or("ftp-login: the saved password is missing")?),
            None => None,
        };
        let work = work_dir(&job.dir, id);
        std::fs::create_dir_all(&work).map_err(|e| format!("Io: {e}"))?;
        let (data, seen_at) = (work.join("data"), work.join("seen.json"));

        let mut s = Session::open(&u, &policy, login.clone(), TIMEOUT).await?;
        let now: Remote = s.stat(&path).await?;
        let seen = Seen { url: job.url.clone(), user, size: now.size, mdtm: now.mdtm.clone() };

        let (list_at, parts_at) = (work.join("parts.json"), work.join("parts.dat"));
        let cfg = lock(&self.engine.conns).for_host(u.host_str().unwrap_or(""), self.engine.cfg.clone(), None);
        let kept: Option<Parts> = std::fs::read(&list_at).ok().and_then(|b| serde_json::from_slice(&b).ok());
        // a record is used only for the very same file, with the bytes it speaks of
        let kept = kept
            .filter(|p| same_file(&p.seen, &seen))
            .map(|p| p.segs)
            .filter(|g| now.size.is_some_and(|n| gdm_core::ftpseg::valid(g, n) && std::fs::metadata(&parts_at).is_ok_and(|m| m.len() == n)));
        let begun = std::fs::metadata(&data).is_ok_and(|m| m.len() > 0);
        let big = now.mdtm.is_some() && now.size.is_some_and(|n| n >= gdm_core::ftpseg::MIN_FILE);
        if kept.is_some() || (big && !begun && cfg.cap > 1) {
            let size = now.size.unwrap_or(0);
            match gdm_core::ftpseg::tail(&mut s, &path, size).await {
                Ok(proof) => {
                    let conns = cfg.cap.min(gdm_core::ftpseg::MAX);
                    let io = |e: std::io::Error| format!("Io: {e}");
                    let (f, segs) = match kept {
                        Some(g) => (std::fs::OpenOptions::new().read(true).write(true).open(&parts_at).map_err(io)?, g),
                        None => {
                            // an older record goes before the file it spoke of
                            wipe(&list_at)?;
                            let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&parts_at).map_err(io)?;
                            gdm_core::fsx::set_sparse(&f, true); // the last range is written at once, nothing is zeroed up to it
                            f.set_len(size).map_err(io)?;
                            (f, gdm_core::ftpseg::fresh(size, conns))
                        }
                    };
                    let f = Arc::new(f);
                    let mut save = |g: &[gdm_core::ftpseg::Seg]| {
                        self.save_size(id, now.size, g.iter().map(|s| s[2] - s[0]).sum());
                        write_json(&list_at, &Parts { seen: seen.clone(), segs: g.to_vec() })
                    };
                    let src =
                        gdm_core::ftpseg::Source { url: &u, path: &path, policy: &policy, login: login.clone(), timeout: TIMEOUT, remote: &now };
                    let r = gdm_core::ftpseg::run(&src, s, &proof, f.clone(), segs, conns, &cfg.slots, limit.clone(), live, &mut save).await;
                    match r {
                        Ok(()) => {
                            gdm_core::fsx::set_sparse(&f, false);
                            f.sync_all().map_err(io)?;
                            drop(f);
                            return self.ftp_done(&job, id, &work, &parts_at);
                        }
                        // REST held at first and not later: nothing of it is used, one connection from the start
                        Err(e) if e == "ftp-norest" => lock(&live.segs).clear(),
                        Err(e) => {
                            drop(f);
                            if e.starts_with("ftp-changed") {
                                wipe(&list_at)?; // Retry starts over
                                wipe(&parts_at)?;
                            }
                            return Err(e);
                        }
                    }
                }
                // no REST here: one connection from the start, and what was kept is no use
                Err(e) if e == "ftp-norest" => drop(s),
                Err(e) => return Err(e),
            }
            wipe(&list_at)?;
            wipe(&parts_at)?;
            s = Session::open(&u, &policy, login.clone(), TIMEOUT).await?;
            if s.stat(&path).await? != now {
                return Err("ftp-changed: another file on this connection".into());
            }
        } else {
            // another file now: ranges kept from the old one go
            wipe(&list_at)?;
            wipe(&parts_at)?;
        }
        let old: Option<Seen> = std::fs::read(&seen_at).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let mut have = std::fs::metadata(&data).map(|m| m.len()).unwrap_or(0);
        if have > 0 && (!old.as_ref().is_some_and(|o| same_file(o, &seen)) || now.size.is_some_and(|n| have > n)) {
            // another file now, or no proof it is the same one: the old bytes go BEFORE the new record is written,
            // so a failure in between never leaves old bytes under a matching record
            std::fs::remove_file(&data).map_err(|e| format!("Io: {e}"))?;
            have = 0;
        }
        write_json(&seen_at, &seen)?;
        live.total.store(now.size.unwrap_or(0), Relaxed);
        self.save_size(id, now.size, have);

        // the last kept bytes are asked for again and must be the same: a server that says 350 to REST and sends
        // something else (the file from its start) would otherwise be glued to them
        let kept = if have > 0 { Some(std::fs::File::open(&data).map_err(|e| format!("Io: {e}"))?) } else { None };
        let (mut r, from) = match &kept {
            None => s.retr(&path, 0).await?,
            Some(f) => match gdm_core::ftpseg::resume_at(&mut s, &path, f, 0, have).await {
                Ok(r) => (r, have),
                // no REST, or other bytes: from the start, on a new connection
                Err(e) if e == "ftp-norest" || e.starts_with("ftp-changed") => {
                    drop(s); // a server may allow one login only
                    s = Session::open(&u, &policy, login, TIMEOUT).await?;
                    if s.stat(&path).await? != now {
                        return Err("ftp-changed: another file on this connection".into());
                    }
                    s.retr(&path, 0).await?
                }
                Err(e) => return Err(e),
            },
        };
        drop(kept);
        let f = tokio::fs::OpenOptions::new().create(true).write(true).truncate(false).open(&data).await.map_err(|e| format!("Io: {e}"))?;
        f.set_len(from).await.map_err(|e| format!("Io: {e}"))?; // no REST on the server: from the start
        let mut f = tokio::io::BufWriter::with_capacity(1 << 20, f);
        tokio::io::AsyncSeekExt::seek(&mut f, std::io::SeekFrom::Start(from)).await.map_err(|e| format!("Io: {e}"))?;
        live.conns.store(1, Relaxed);
        let mut at = from;
        live.written.store(at, Relaxed);
        let mut buf = vec![0u8; 64 * 1024];
        let mut saved = std::time::Instant::now();
        loop {
            let n = match tokio::time::timeout(TIMEOUT, r.read(&mut buf)).await.map_err(|_| "Timeout: ftp data".to_string())? {
                Ok(n) => n,
                // an FTPS server that closes the data channel without close_notify (common): taken as the end only
                // when SIZE is known, which the byte count below must then match (no proof of a whole file else)
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof && now.size.is_some() => 0,
                Err(e) => return Err(format!("net: {e}")),
            };
            if n == 0 {
                break;
            }
            if let Some(l) = &limit {
                l.take(n as u64).await;
            }
            f.write_all(&buf[..n]).await.map_err(|e| format!("Io: {e}"))?;
            at += n as u64;
            live.written.store(at, Relaxed);
            if now.size.is_some_and(|t| at > t) {
                // a server that said 350 to REST and still sent the whole file: Retry starts over
                drop(f);
                let _ = std::fs::remove_file(&data);
                return Err("ftp-changed: more bytes than SIZE".into());
            }
            if saved.elapsed() > Duration::from_secs(2) {
                f.flush().await.map_err(|e| format!("Io: {e}"))?;
                self.save_size(id, now.size, at);
                saved = std::time::Instant::now();
            }
        }
        f.flush().await.map_err(|e| format!("Io: {e}"))?;
        f.into_inner().sync_all().await.map_err(|e| format!("Io: {e}"))?;
        live.conns.store(0, Relaxed);
        s.done(r).await?; // 226: the server says the whole file was sent
        if now.size.is_some_and(|t| at != t) {
            return Err(format!("net: ftp file ended at {at} of {}", now.size.unwrap_or(0)));
        }
        self.save_size(id, Some(at), at);
        self.ftp_done(&job, id, &work, &data)
    }

    /// every byte is in `data`: the hash, then the file is published and the work folder goes
    fn ftp_done(&self, job: &gdm_core::store::Job, id: &str, work: &Path, data: &Path) -> Result<gdm_core::Outcome, String> {
        // the hash the user gave (Download window, import, batch): checked like the HTTP engine does; a wrong file
        // is dropped so Restart fetches it again
        if let Some(want) = &job.sha256_expected {
            let got = std::fs::File::open(data).and_then(|f| gdm_core::finalize::sha_handle(&f)).map_err(|e| format!("Io: {e}"))?;
            if !got.eq_ignore_ascii_case(want) {
                let _ = wipe(&work.join("parts.json")); // before the bytes it calls whole
                let _ = std::fs::remove_file(data);
                return Err("HashMismatch: HashMismatch".into());
            }
        }
        let out = work.join(&job.name);
        std::fs::rename(data, &out).map_err(|e| format!("Io: {e}"))?;
        let o = self.publish(id, &out, &gdm_core::finalize::clean_url(&job.url))?;
        let _ = std::fs::remove_dir_all(work);
        Ok(o)
    }

    pub(crate) fn save_size(&self, id: &str, size: Option<u64>, done: u64) {
        let st = lock(&self.engine.store);
        let _ = st.conn.execute("UPDATE jobs SET size = ?2, done = ?3 WHERE id = ?1", (id, size.map(|s| s as i64), done as i64));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_only_with_proof_of_the_same_file() {
        let seen = |s: Option<u64>, m: Option<&str>| Seen { url: "ftp://h/a".into(), user: None, size: s, mdtm: m.map(Into::into) };
        let now = seen;
        assert!(!same_file(&seen(Some(9), Some("2026")), &Seen { url: "ftp://h/b".into(), ..seen(Some(9), Some("2026")) }), "another address");
        assert!(!same_file(&seen(Some(9), Some("2026")), &Seen { user: Some("u".into()), ..seen(Some(9), Some("2026")) }), "another login");
        assert!(same_file(&seen(Some(9), Some("2026")), &now(Some(9), Some("2026"))));
        assert!(!same_file(&seen(Some(9), Some("2026")), &now(Some(9), Some("2027"))));
        assert!(!same_file(&seen(Some(9), Some("2026")), &now(Some(10), Some("2026"))));
        assert!(!same_file(&seen(Some(9), None), &now(Some(9), None)));
        assert!(!same_file(&seen(None, Some("2026")), &now(None, Some("2026"))));
        assert!(is_ftp("ftp://h/f") && is_ftp("ftps://h/f") && !is_ftp("https://h/f"));
    }

    /// a one-session FTP server: anonymous, one file `pub/a.bin` with the given MDTM; returns the commands seen
    async fn server(body: Vec<u8>, mdtm: &'static str) -> (u16, tokio::task::JoinHandle<Vec<String>>) {
        use tokio::io::AsyncBufReadExt;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let h = tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            let (r, mut w) = s.into_split();
            let mut r = tokio::io::BufReader::new(r);
            let (mut seen, mut rest, mut data) = (vec![], 0usize, None);
            w.write_all(b"220 ready\r\n").await.unwrap();
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                    break;
                }
                let line = line.trim_end().to_string();
                seen.push(line.clone());
                let (c, arg) = line.split_once(' ').unwrap_or((&line, ""));
                let reply = match c {
                    "USER" => "230 in".to_string(),
                    "TYPE" => "200 ok".into(),
                    "SIZE" => format!("213 {}", body.len()),
                    "MDTM" => format!("213 {mdtm}"),
                    "REST" => {
                        rest = arg.parse().unwrap();
                        "350 ok".into()
                    }
                    "EPSV" => {
                        rest = 0;
                        let d = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                        let p = d.local_addr().unwrap().port();
                        data = Some(d);
                        format!("229 x (|||{p}|)")
                    }
                    "RETR" => {
                        w.write_all(b"150 go\r\n").await.unwrap();
                        let (mut d, _) = data.take().unwrap().accept().await.unwrap();
                        d.write_all(&body[rest..]).await.unwrap();
                        drop(d);
                        "226 done".into()
                    }
                    _ => "502 no".into(),
                };
                w.write_all(format!("{reply}\r\n").as_bytes()).await.unwrap();
            }
            seen
        });
        (port, h)
    }

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Fault {
        None,
        /// REST is not known
        NoRest,
        /// 350 to REST, and the file from its start; from this login on
        Lies(usize),
        /// REST is honoured near the file's end only (the proof), else 350 and the file from its start
        LiesLater,
        /// from this login on: another file with the same SIZE and MDTM
        Other(usize),
        /// more logins at once than this are refused
        Max(usize),
        /// the data connections of the first logins end after 1 MiB
        Cuts(usize),
        /// the first whole transfer up to the file's end gets 426 instead of 226
        No226,
    }

    #[derive(Default)]
    struct Seen2 {
        logins: usize,
        now: usize,
        peak: usize,
        /// data transfers begun (a tail proof included)
        retrs: usize,
        said426: bool,
    }

    /// an FTP server for any number of logins, with one fault; `slow` = the pause after every 256 KiB sent
    async fn many(body: Vec<u8>, fault: Fault, slow: Duration) -> (u16, Arc<std::sync::Mutex<Seen2>>) {
        use tokio::io::AsyncBufReadExt;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let log = Arc::new(std::sync::Mutex::new(Seen2::default()));
        let (body, log2) = (Arc::new(body), log.clone());
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                let (body, log) = (body.clone(), log2.clone());
                tokio::spawn(async move {
                    let (n, now) = {
                        let mut g = lock(&log);
                        g.logins += 1;
                        g.now += 1;
                        g.peak = g.peak.max(g.now);
                        (g.logins, g.now)
                    };
                    let (r, mut w) = s.into_split();
                    let mut r = tokio::io::BufReader::new(r);
                    let (mut rest, mut data) = (0usize, None);
                    let _ = w.write_all(b"220 ready\r\n").await;
                    loop {
                        let mut line = String::new();
                        if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                            break;
                        }
                        let line = line.trim_end().to_string();
                        let (c, arg) = line.split_once(' ').unwrap_or((&line, ""));
                        let reply = match c {
                            "USER" if matches!(fault, Fault::Max(m) if now > m) => "530 too many".to_string(),
                            "USER" => "230 in".into(),
                            "TYPE" | "NOOP" => "200 ok".into(),
                            "SIZE" => format!("213 {}", body.len()),
                            "MDTM" => "213 20261223000000".into(),
                            "REST" if fault == Fault::NoRest => "502 no".into(),
                            "REST" => {
                                let at: usize = arg.parse().unwrap();
                                let later = fault == Fault::LiesLater && at + 100_000 < body.len();
                                rest = if later || matches!(fault, Fault::Lies(from) if n >= from) { 0 } else { at };
                                "350 ok".into()
                            }
                            "EPSV" => {
                                rest = 0;
                                let d = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                                let p = d.local_addr().unwrap().port();
                                data = Some(d);
                                format!("229 x (|||{p}|)")
                            }
                            "RETR" => {
                                lock(&log).retrs += 1;
                                let _ = w.write_all(b"150 go\r\n").await;
                                let (mut d, _) = data.take().unwrap().accept().await.unwrap();
                                let mut end = body.len();
                                if matches!(fault, Fault::Cuts(k) if n <= k) {
                                    end = end.min(rest + (1 << 20));
                                }
                                let mut ok = true;
                                for part in body[rest..end].chunks(256 * 1024) {
                                    let other: Vec<u8>;
                                    let part = if matches!(fault, Fault::Other(from) if n >= from) {
                                        other = part.iter().map(|b| b ^ 0x55).collect();
                                        &other
                                    } else {
                                        part
                                    };
                                    if d.write_all(part).await.is_err() {
                                        ok = false;
                                        break;
                                    }
                                    if !slow.is_zero() {
                                        tokio::time::sleep(slow).await;
                                    }
                                }
                                drop(d);
                                let whole = ok && body.len() - rest > 100_000;
                                if fault == Fault::No226 && whole && !std::mem::replace(&mut lock(&log).said426, true) {
                                    "426 aborted".into()
                                } else if ok {
                                    "226 done".into()
                                } else {
                                    "426 closed".into()
                                }
                            }
                            _ => "502 no".into(),
                        };
                        if w.write_all(format!("{reply}\r\n").as_bytes()).await.is_err() {
                            break;
                        }
                    }
                    lock(&log).now -= 1;
                });
            }
        });
        (port, log)
    }

    /// not periodic: bytes put in a wrong place never look right
    fn noise(n: usize) -> Vec<u8> {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut v = Vec::with_capacity(n + 8);
        while v.len() < n {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            v.extend_from_slice(&x.to_le_bytes());
        }
        v.truncate(n);
        v
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_big_file_comes_over_several_connections_and_is_right_whatever_the_server_does() {
        let d = std::env::temp_dir().join(format!("gdm-ftp-many-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let a = App::open(&d.join("data")).unwrap();
        let dl = d.join("dl");
        std::fs::create_dir_all(&dl).unwrap();
        let body = noise((24 << 20) + 12_345);
        let slow = Duration::from_millis(5);
        for fault in [
            Fault::None,
            Fault::NoRest,
            Fault::Lies(1),
            Fault::Lies(2),
            Fault::Lies(4),
            Fault::LiesLater,
            Fault::Other(3),
            Fault::Max(1),
            Fault::Max(3),
            Fault::Cuts(6),
            Fault::No226,
        ] {
            let (port, log) = many(body.clone(), fault, slow).await;
            let url = format!("ftp://127.0.0.1:{port}/pub/a.bin");
            let id = a.engine.add(gdm_core::NewJob { url, dir: dl.clone(), typed: true, ..Default::default() }).unwrap();
            let mut tries = 0;
            let o = loop {
                match a.ftp_run(&id, None, Arc::default()).await {
                    Ok(o) => break o,
                    Err(e) if tries < 4 => {
                        tries += 1;
                        eprintln!("{fault:?}: {e:?}");
                    }
                    Err(e) => panic!("{fault:?}: {e:?}"),
                }
            };
            assert!(std::fs::read(&o.path).unwrap() == body, "{fault:?}: wrong bytes");
            assert!(!work_dir(&dl, &id).exists(), "{fault:?}");
            let peak = lock(&log).peak;
            match fault {
                Fault::None => assert!(peak >= 4 && tries == 0, "{peak} connections"),
                Fault::NoRest | Fault::Lies(1) => assert!(peak <= 2 && tries == 0, "{fault:?}: {peak}, {tries} retries"),
                // a login that fails costs nothing but itself
                Fault::Lies(_) | Fault::LiesLater | Fault::Other(_) | Fault::Cuts(_) | Fault::No226 => assert_eq!(tries, 0, "{fault:?}"),
                Fault::Max(_) => {}
            }
        }

        // a pause in the middle keeps the ranges; the next run asks only for the rest, on as many connections
        let (port, _) = many(body.clone(), Fault::None, Duration::from_millis(400)).await;
        let url = format!("ftp://127.0.0.1:{port}/pub/a.bin");
        let id = a.engine.add(gdm_core::NewJob { url, dir: dl.clone(), typed: true, ..Default::default() }).unwrap();
        let live: Arc<gdm_core::seg::Live> = Arc::default();
        assert!(tokio::time::timeout(Duration::from_millis(3200), a.ftp_run(&id, None, live.clone())).await.is_err(), "still running");
        let w = work_dir(&dl, &id);
        let p: Parts = serde_json::from_slice(&std::fs::read(w.join("parts.json")).unwrap()).unwrap();
        let kept: u64 = p.segs.iter().map(|s| s[2] - s[0]).sum();
        assert!(kept > 1 << 20 && kept < body.len() as u64, "{kept}");
        assert_eq!(a.engine.job(&id).unwrap().done, kept);
        let bytes = std::fs::read(w.join("parts.dat")).unwrap();
        for [from, _, to] in &p.segs {
            assert!(bytes[*from as usize..*to as usize] == body[*from as usize..*to as usize], "a kept range holds other bytes");
        }
        let o = a.ftp_run(&id, None, Arc::default()).await.unwrap();
        assert!(std::fs::read(&o.path).unwrap() == body);

        drop(a);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ftp_row_downloads_resumes_and_starts_over_when_the_file_changed() {
        let d = std::env::temp_dir().join(format!("gdm-ftp-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let a = App::open(&d.join("data")).unwrap();
        let dl = d.join("dl");
        std::fs::create_dir_all(&dl).unwrap();
        let body: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let add = |port: u16, typed: bool| {
            let url = format!("ftp://127.0.0.1:{port}/pub/a.bin");
            a.engine.add(gdm_core::NewJob { url, dir: dl.clone(), typed, ..Default::default() }).unwrap()
        };

        // a private server nobody allowed: refused before any login, waiting for [Allow]
        let (port, h) = server(body.clone(), "20261223000000").await;
        let id = add(port, false);
        a.ftp_run(&id, None, Arc::default()).await.unwrap_err();
        let j = a.engine.job(&id).unwrap();
        assert_eq!(j.state, "paused");
        assert!(j.error_code.as_deref().unwrap_or("").starts_with("Forbidden: ") && j.error_code.unwrap().contains("(private"));
        h.abort();

        // a whole download, published under the row's name
        let (port, h) = server(body.clone(), "20261223000000").await;
        let id = add(port, true);
        let o = a.ftp_run(&id, None, Arc::default()).await.unwrap();
        assert_eq!(std::fs::read(&o.path).unwrap(), body);
        assert_eq!(a.engine.job(&id).unwrap().done, body.len() as u64);
        assert!(!work_dir(&dl, &id).exists(), "the work folder is gone");
        assert!(!h.await.unwrap().iter().any(|c| c.starts_with("REST")));

        // a paused row: the kept bytes continue with REST when SIZE and MDTM are the same
        let (port, h) = server(body.clone(), "20261223000000").await;
        let id = add(port, true);
        let w = work_dir(&dl, &id);
        std::fs::create_dir_all(&w).unwrap();
        std::fs::write(w.join("data"), &body[..100_000]).unwrap();
        std::fs::write(
            w.join("seen.json"),
            format!(r#"{{"url":"ftp://127.0.0.1:{port}/pub/a.bin","user":null,"size":300000,"mdtm":"20261223000000"}}"#),
        )
        .unwrap();
        let o = a.ftp_run(&id, None, Arc::default()).await.unwrap();
        assert_eq!(std::fs::read(&o.path).unwrap(), body);
        assert!(h.await.unwrap().contains(&"REST 34464".to_string()));

        // the server has other bytes there now although SIZE and MDTM are the same: from the start, not glued
        let (port, h) = many(body.clone(), Fault::None, Duration::ZERO).await;
        let id = add(port, true);
        let w = work_dir(&dl, &id);
        std::fs::create_dir_all(&w).unwrap();
        std::fs::write(w.join("data"), vec![0xEEu8; 100_000]).unwrap();
        std::fs::write(
            w.join("seen.json"),
            format!(r#"{{"url":"ftp://127.0.0.1:{port}/pub/a.bin","user":null,"size":300000,"mdtm":"20261223000000"}}"#),
        )
        .unwrap();
        let o = a.ftp_run(&id, None, Arc::default()).await.unwrap();
        assert_eq!(std::fs::read(&o.path).unwrap(), body);
        assert_eq!(lock(&h).logins, 2);

        // the file changed on the server (other MDTM): the kept bytes are not glued to it
        let (port, h) = server(body.clone(), "20261224000000").await;
        let id = add(port, true);
        let w = work_dir(&dl, &id);
        std::fs::create_dir_all(&w).unwrap();
        std::fs::write(w.join("data"), vec![0xEEu8; 100_000]).unwrap();
        std::fs::write(
            w.join("seen.json"),
            format!(r#"{{"url":"ftp://127.0.0.1:{port}/pub/a.bin","user":null,"size":300000,"mdtm":"20261223000000"}}"#),
        )
        .unwrap();
        let o = a.ftp_run(&id, None, Arc::default()).await.unwrap();
        assert_eq!(std::fs::read(&o.path).unwrap(), body);
        assert!(!h.await.unwrap().iter().any(|c| c.starts_with("REST")));

        // a hash given with the link: a wrong file is not published
        let (port, _h) = server(body.clone(), "20261223000000").await;
        let url = format!("ftp://127.0.0.1:{port}/pub/a.bin");
        let id = a.engine.add(gdm_core::NewJob { url, dir: dl.clone(), typed: true, sha256: Some("00".repeat(32)), ..Default::default() }).unwrap();
        a.ftp_run(&id, None, Arc::default()).await.unwrap_err();
        let j = a.engine.job(&id).unwrap();
        assert_eq!((j.state.as_str(), j.error_code.as_deref()), ("failed", Some("HashMismatch: HashMismatch")));
        assert!(!work_dir(&dl, &id).join("data").exists());

        drop(a);
        let _ = std::fs::remove_dir_all(&d);
    }
}
