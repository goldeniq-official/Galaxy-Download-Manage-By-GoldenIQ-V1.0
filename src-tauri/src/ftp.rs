// SPDX-License-Identifier: RPL-1.5
//! One run of an `ftp://` / `ftps://` row (App::start runs this instead of the HTTP engine, like a video row).
//! The bytes go to a work folder next to the file; a pause keeps them and the next run continues with REST, but
//! only when the server still reports the size and time (SIZE/MDTM) it had when the download began. The finished
//! file is published like every other download (Mark of the Web, antivirus, name counter).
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
#[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
struct Seen {
    url: String,
    user: Option<String>,
    size: Option<u64>,
    mdtm: Option<String>,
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

        let mut s = Session::open(&u, &policy, login, TIMEOUT).await?;
        let now: Remote = s.stat(&path).await?;
        let seen = Seen { url: job.url.clone(), user, size: now.size, mdtm: now.mdtm.clone() };
        let old: Option<Seen> = std::fs::read(&seen_at).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let mut have = std::fs::metadata(&data).map(|m| m.len()).unwrap_or(0);
        if have > 0 && (!old.as_ref().is_some_and(|o| same_file(o, &seen)) || now.size.is_some_and(|n| have > n)) {
            // another file now, or no proof it is the same one: the old bytes go BEFORE the new record is written,
            // so a failure in between never leaves old bytes under a matching record
            std::fs::remove_file(&data).map_err(|e| format!("Io: {e}"))?;
            have = 0;
        }
        let tmp = work.join("seen.tmp");
        std::fs::write(&tmp, serde_json::to_vec(&seen).unwrap_or_default()).map_err(|e| format!("Io: {e}"))?;
        std::fs::rename(&tmp, &seen_at).map_err(|e| format!("Io: {e}"))?;
        live.total.store(now.size.unwrap_or(0), Relaxed);
        self.save_size(id, now.size, have);

        let (mut r, from) = s.retr(&path, have).await?;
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
        // the hash the user gave (Download window, import, batch): checked like the HTTP engine does; a wrong file
        // is dropped so Restart fetches it again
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
        assert!(h.await.unwrap().contains(&"REST 100000".to_string()));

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
