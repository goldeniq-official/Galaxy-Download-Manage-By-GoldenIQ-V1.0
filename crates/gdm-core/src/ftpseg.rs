// SPDX-License-Identifier: RPL-1.5
//! One FTP file over several connections (IDM parity). FTP has no If-Range and no ETag, so every byte that is not
//! read from the start of the file is trusted only after a proof:
//! - each connection (its own login) must report the SIZE and MDTM the download began with, and must show that it
//!   honours REST: the last bytes of the file, asked for by REST, are exactly those bytes and then the end. A
//!   server that says 350 and sends from the start is found out before one of its bytes is written;
//! - a range that already has bytes is asked for a little earlier and the repeated bytes must equal the disk's;
//! - where two ranges meet, the stream of the first is read a little further, and the second must hold the same
//!   bytes; a server that honoured REST once and not later is found out there, from the file's start onwards;
//! - the last range counts as whole only after the server's 226, and SIZE + MDTM are asked again at the end.
//!
//! SIZE + MDTM remain a weak proof (the same size written in the same second is not told apart), as for a resume.
//!
//! All connections live in one task: dropping `run` (a pause) stops them at once, and no write is left behind
//! (a write runs to its end inside one poll).
use crate::ftp::{Io, Remote, Session};
use crate::limiter::JobLimit;
use crate::net::Policy;
use crate::seg::Live;
use futures_util::{stream::FuturesUnordered, StreamExt};
use std::collections::HashMap;
use std::fs::File;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use url::Url;

/// smaller files are not worth more logins
pub const MIN_FILE: u64 = 8 << 20;
/// a range is not split below this
const MIN_SPLIT: u64 = 2 << 20;
/// bytes repeated to check that a range goes on where the disk stops
pub const OVERLAP: u64 = 64 * 1024;
const TAIL: u64 = 4096;
/// bytes compared on each side of the place where two ranges meet
const SEAM: u64 = 4096;
/// more connections than this get an address banned by common server settings
pub const MAX: usize = 8;

/// [start, end exclusive, written up to]
pub type Seg = [u64; 3];

/// where the file is and who asks
pub struct Source<'a> {
    pub url: &'a Url,
    pub path: &'a str,
    pub policy: &'a Policy,
    pub login: Option<(String, String)>,
    pub timeout: Duration,
    /// SIZE (known) and MDTM (known) when the download began
    pub remote: &'a Remote,
}

struct State {
    segs: Vec<Seg>,
    /// a connection works on it
    held: Vec<bool>,
    active: usize,
    target: usize,
    /// where a range ended -> what its own stream sent next
    seams: HashMap<u64, Vec<u8>>,
}

fn lk(s: &Mutex<State>) -> MutexGuard<'_, State> {
    s.lock().unwrap_or_else(|p| p.into_inner())
}

/// the kept ranges of an earlier run: they cover the file once, without a gap
pub fn valid(segs: &[Seg], size: u64) -> bool {
    let mut at = 0;
    let mut segs = segs.to_vec();
    segs.sort_unstable();
    segs.iter().all(|&[a, b, w]| {
        let ok = a == at && a < b && (a..=b).contains(&w);
        at = b;
        ok
    }) && at == size
        && segs.len() <= 4096
}

pub fn fresh(size: u64, conns: usize) -> Vec<Seg> {
    let n = (conns as u64).clamp(1, (size / MIN_SPLIT).max(1));
    (0..n).map(|i| [size * i / n, size * (i + 1) / n, size * i / n]).collect()
}

impl State {
    /// a range nobody works on, else the second half of the biggest rest
    fn claim(&mut self) -> Option<usize> {
        let open = |s: &Seg| s[2] < s[1];
        if let Some(i) = (0..self.segs.len()).find(|&i| !self.held[i] && open(&self.segs[i])) {
            self.held[i] = true;
            return Some(i);
        }
        let i = (0..self.segs.len()).max_by_key(|&i| self.segs[i][1] - self.segs[i][2])?;
        let [_, end, at] = self.segs[i];
        if end - at < 2 * MIN_SPLIT || self.segs.len() >= 4096 {
            return None;
        }
        let mid = at + (end - at) / 2;
        self.segs[i][1] = mid;
        self.segs.push([mid, end, mid]);
        self.held.push(true);
        Some(self.segs.len() - 1)
    }

    fn done(&self) -> u64 {
        self.segs.iter().map(|s| s[2] - s[0]).sum()
    }
}

/// the server honours REST on this connection: the file's last bytes, and nothing after them
pub async fn tail(s: &mut Session, path: &str, size: u64) -> Result<Vec<u8>, String> {
    let n = TAIL.min(size);
    let (mut r, from) = s.retr(path, size - n).await?;
    if from != size - n {
        return Err("ftp-norest".into());
    }
    let mut v = vec![];
    let mut part = [0u8; 4096];
    while v.len() as u64 <= n {
        match read(&mut r, &mut part, s.timeout()).await? {
            0 => break,
            k => v.extend_from_slice(&part[..k]),
        }
    }
    if v.len() as u64 != n {
        return Err("ftp-norest".into());
    }
    s.done(r).await?;
    Ok(v)
}

/// one read; an FTPS server that ends the data channel without close_notify (common) counts as the end: every
/// caller compares the byte count with a known size
async fn read(r: &mut Box<dyn Io>, buf: &mut [u8], timeout: Duration) -> Result<usize, String> {
    match tokio::time::timeout(timeout, r.read(buf)).await.map_err(|_| "Timeout: ftp data".to_string())? {
        Ok(n) => Ok(n),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(0),
        Err(e) => Err(format!("net: {e}")),
    }
}

/// a stream that goes on at `at`, for a file whose bytes from `start` to `at` are on the disk: the last of them are
/// asked for again and must be the same
pub async fn resume_at(s: &mut Session, path: &str, f: &File, start: u64, at: u64) -> Result<Box<dyn Io>, String> {
    let back = (at - start).min(OVERLAP);
    let (mut r, from) = s.retr(path, at - back).await?;
    if from != at - back {
        return Err("ftp-norest".into());
    }
    let mut net = vec![];
    fill(&mut r, &mut net, back, s.timeout()).await?;
    if net != kept(f, from, back)? {
        return Err("ftp-changed: other bytes than the kept ones".into());
    }
    Ok(r)
}

/// reads until `v` holds `want` bytes
async fn fill(r: &mut Box<dyn Io>, v: &mut Vec<u8>, want: u64, timeout: Duration) -> Result<(), String> {
    let mut n = v.len();
    v.resize(want as usize, 0);
    while n < v.len() {
        match read(r, &mut v[n..], timeout).await? {
            0 => return Err("net: ftp data ended early".into()),
            k => n += k,
        }
    }
    Ok(())
}

fn kept(f: &File, at: u64, len: u64) -> Result<Vec<u8>, String> {
    let mut disk = vec![0u8; len as usize];
    let mut n = 0;
    while n < disk.len() {
        match crate::fsx::read_at(f, &mut disk[n..], at + n as u64).map_err(|e| format!("Io: {e}"))? {
            0 => return Err("ftp-changed: the kept bytes are missing".into()),
            k => n += k,
        }
    }
    Ok(disk)
}

/// every place where two ranges meet holds what ONE stream sends across it. A range that ended in this run brought
/// that along; for one kept from an earlier run it is asked for now. "ftp-norest" when one differs
async fn seams(src: &Source<'_>, mut s: Session, st: State, f: &File, size: u64) -> Result<(), String> {
    for [a, ..] in st.segs.into_iter().filter(|g| g[0] > 0) {
        let (from, net) = match st.seams.get(&a) {
            Some(v) => (a, v.clone()),
            None => {
                let at = a.saturating_sub(SEAM);
                let (mut r, from) = s.retr(src.path, at).await?;
                if from != at {
                    return Err("ftp-norest".into());
                }
                let mut v = vec![];
                fill(&mut r, &mut v, (a - at + SEAM).min(size - at), src.timeout).await?;
                if s.cut(r).await.is_err() {
                    drop(s);
                    s = Session::open(src.url, src.policy, src.login.clone(), src.timeout).await?;
                }
                (at, v)
            }
        };
        if net != kept(f, from, net.len() as u64)? {
            return Err("ftp-norest".into());
        }
    }
    Ok(())
}

fn write_all(f: &File, mut buf: &[u8], mut at: u64) -> Result<(), String> {
    tokio::task::block_in_place(|| {
        while !buf.is_empty() {
            let n = crate::fsx::write_at(f, buf, at).map_err(|e| format!("Io: {e}"))?;
            if n == 0 {
                return Err("Io: nothing written".into());
            }
            buf = &buf[n..];
            at += n as u64;
        }
        Ok(())
    })
}

/// a connection counts while this lives; its range is free again when it ends, whatever ends it
struct Seat<'a> {
    st: &'a Mutex<State>,
    seg: Option<usize>,
}

impl Drop for Seat<'_> {
    fn drop(&mut self) {
        let mut s = lk(self.st);
        s.active -= 1;
        if let Some(i) = self.seg {
            s.held[i] = false;
        }
    }
}

async fn worker(
    src: &Source<'_>,
    st: &Mutex<State>,
    file: &File,
    proof: &[u8],
    limit: Option<Arc<JobLimit>>,
    mut ready: Option<Session>,
    _permits: Vec<OwnedSemaphorePermit>,
) -> Result<(), String> {
    let mut seat = Seat { st, seg: None }; // `active` was raised when this was made
    let size = src.remote.size.unwrap_or(0);
    let mut buf = vec![0u8; 128 * 1024];
    loop {
        let i = {
            let mut s = lk(st);
            // the user asked for fewer connections: this one goes at the end of its range
            match if s.active > s.target { None } else { s.claim() } {
                Some(i) => i,
                None => return Ok(()),
            }
        };
        seat.seg = Some(i);
        let mut s = match ready.take() {
            Some(s) => s,
            None => {
                let mut s = Session::open(src.url, src.policy, src.login.clone(), src.timeout).await?;
                if s.stat(src.path).await? != *src.remote {
                    return Err("ftp-changed: another file on this connection".into());
                }
                if tail(&mut s, src.path, size).await? != proof {
                    return Err("ftp-changed: another file on this connection".into());
                }
                s
            }
        };
        let [start, _, mut at] = lk(st).segs[i];
        // SIZE and MDTM are the same here, so other bytes mean a REST that was not honoured: one connection then
        let mut r =
            resume_at(&mut s, src.path, file, start, at).await.map_err(|e| if e.starts_with("ftp-changed") { "ftp-norest".into() } else { e })?;
        loop {
            let n = read(&mut r, &mut buf, src.timeout).await?;
            if n > 0 {
                if let Some(l) = &limit {
                    l.take(n as u64).await;
                }
            }
            // no await from here to the new position: another connection may take this range's second half only
            // before or after this block
            let end = lk(st).segs[i][1];
            if n == 0 && at < size {
                return Err(format!("net: ftp file ended at {at} of {size}"));
            }
            if at + n as u64 > size {
                return Err("ftp-norest".into()); // more bytes than SIZE: sent from another place than asked
            }
            let take = (n as u64).min(end - at);
            write_all(file, &buf[..take as usize], at)?;
            at += take;
            if at < end {
                lk(st).segs[i][2] = at;
                continue;
            }
            if end < size {
                lk(st).segs[i][2] = at;
                let mut next = buf[take as usize..n].to_vec();
                next.truncate(SEAM as usize);
                if fill(&mut r, &mut next, SEAM.min(size - end), src.timeout).await.is_ok() {
                    lk(st).seams.insert(end, next);
                }
                // the stream would go on into another range: it is cut, and this proven login asks for the next one
                if s.cut(r).await.is_ok() {
                    ready = Some(s);
                }
                break;
            }
            // the file's end: one byte short until the server has closed the data and said 226
            lk(st).segs[i][2] = at - 1;
            if n == 0 {
                s.done(r).await?;
                lk(st).segs[i][2] = at;
                ready = Some(s);
                break;
            }
        }
        seat.seg = None;
        lk(st).held[i] = false;
    }
}

/// fetches what `segs` lacks into `file` (its full length already). `first` = the connection that gave `remote` and
/// `proof` (its `tail`). `save` keeps the ranges whose bytes are on the disk (every 2 s, after a flush). Returns
/// once every byte is there and the server still has the same file; the caller flushes and publishes.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    src: &Source<'_>,
    first: Session,
    proof: &[u8],
    file: Arc<File>,
    segs: Vec<Seg>,
    conns: usize,
    slots: &[Arc<Semaphore>],
    limit: Option<Arc<JobLimit>>,
    live: &Live,
    save: &mut (dyn FnMut(&[Seg]) -> Result<(), String> + Send),
) -> Result<(), String> {
    let size = src.remote.size.filter(|n| *n > 0).ok_or("ftp-norest")?;
    if !valid(&segs, size) {
        return Err("Io: bad ranges".into());
    }
    let held = vec![false; segs.len()];
    let st = Mutex::new(State { segs, held, active: 0, target: conns.clamp(1, MAX), seams: HashMap::new() });
    let mut first = Some(first);
    let mut want = live.want_conns.load(Relaxed);
    if want > 0 {
        lk(&st).target = want.clamp(1, MAX);
    }
    live.total.store(size, Relaxed);
    live.ranged.store(true, Relaxed);
    loop {
        let before = lk(&st).done();
        let mut why: Option<String> = None;
        let mut team = FuturesUnordered::new();
        let mut flush: Option<(tokio::task::JoinHandle<std::io::Result<()>>, Vec<Seg>)> = None;
        let mut flushed = tokio::time::Instant::now();
        let mut tick = tokio::time::interval(Duration::from_millis(200));
        let mut more = true;
        loop {
            // the first connection always runs; each further one needs a free place under the user's limits
            while std::mem::take(&mut more) {
                let alone = {
                    let s = lk(&st);
                    if s.active >= s.target {
                        break;
                    }
                    s.active == 0
                };
                let permits: Option<Vec<_>> = slots.iter().map(|s| s.clone().try_acquire_owned().ok()).collect();
                let permits = match permits {
                    Some(p) => p,
                    None if alone => vec![],
                    None => break,
                };
                lk(&st).active += 1;
                team.push(worker(src, &st, &file, proof, limit.clone(), first.take(), permits));
                more = true;
            }
            tokio::select! {
                r = team.next() => match r {
                    None => break,
                    Some(Ok(())) => {}
                    Some(Err(e)) => {
                        if e.starts_with("Io:") || e.starts_with("Forbidden") {
                            return Err(e);
                        }
                        why.get_or_insert(e); // the others go on, and take its range over
                    }
                },
                _ = tick.tick() => {
                    let (snap, done, active) = { let s = lk(&st); (s.segs.clone(), s.done(), s.active) };
                    live.written.store(done, Relaxed);
                    live.conns.store(active, Relaxed);
                    let w = live.want_conns.load(Relaxed);
                    if w != want {
                        want = w;
                        lk(&st).target = if w == 0 { conns } else { w }.clamp(1, MAX);
                        more = true;
                    }
                    *live.segs.lock().unwrap_or_else(|p| p.into_inner()) = snap.clone();
                    if flush.is_none() && flushed.elapsed() >= Duration::from_secs(2) {
                        // the positions are taken before the flush: nothing written later is called safe
                        let f = file.clone();
                        flush = Some((tokio::task::spawn_blocking(move || f.sync_data()), snap));
                    }
                },
                r = async { (&mut flush.as_mut().expect("checked").0).await }, if flush.is_some() => {
                    r.map_err(|e| format!("Io: {e}"))?.map_err(|e| format!("Io: {e}"))?;
                    if let Some((_, snap)) = flush.take() {
                        save(&snap)?;
                    }
                    flushed = tokio::time::Instant::now();
                },
            }
        }
        drop(team);
        if let Some((h, _)) = flush.take() {
            let _ = h.await;
        }
        let f = file.clone();
        tokio::task::spawn_blocking(move || f.sync_data()).await.map_err(|e| format!("Io: {e}"))?.map_err(|e| format!("Io: {e}"))?;
        let mut s = lk(&st);
        live.written.store(s.done(), Relaxed);
        live.conns.store(0, Relaxed);
        save(&s.segs)?;
        if s.done() == size {
            break;
        }
        // every connection ended before the file did: again while that brings bytes, with fewer connections
        if s.done() < before + (1 << 20) {
            return Err(why.unwrap_or_else(|| "net: ftp connections ended".into()));
        }
        s.target = (s.target / 2).max(1);
    }
    // the file changed on the server meanwhile: its parts are of two files
    let mut s = Session::open(src.url, src.policy, src.login.clone(), src.timeout).await?;
    if s.stat(src.path).await? != *src.remote {
        return Err("ftp-changed: another file at the end".into());
    }
    seams(src, s, st.into_inner().unwrap_or_else(|p| p.into_inner()), &file, size).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_cover_the_file_once() {
        for (size, n) in [(MIN_FILE, 8), (100_000_001, 8), (9 << 20, 3), (1, 8)] {
            let mut st = State { segs: fresh(size, n), held: vec![], active: 0, target: 8, seams: HashMap::new() };
            assert!(valid(&st.segs, size), "{size}/{n}");
            st.held = vec![false; st.segs.len()];
            while st.claim().is_some() {}
            assert!(valid(&st.segs, size), "split: {size}/{n}");
        }
        assert!(!valid(&[[0, 5, 0], [6, 9, 6]], 9), "a gap");
        assert!(!valid(&[[0, 5, 6], [5, 9, 5]], 9), "written past its end");
        assert!(!valid(&[[0, 5, 0]], 9) && !valid(&[], 9));
    }
}
