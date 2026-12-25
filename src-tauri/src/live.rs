// SPDX-License-Identifier: RPL-1.5
//! Recording a live HLS stream: the playlist is read again and again and every new segment is appended, until the
//! stream ends, until the user presses [Stop and save], or until nothing new comes any more. What was recorded is then
//! joined by ffmpeg like any HLS video. `<file>.live` says how far a part is, so a pause (or a power loss) goes on from
//! there, with a gap for what the site no longer keeps.
//!
//! Whatever goes wrong once something is recorded ends the recording and saves it: an error only when there is nothing.
use crate::app::App;
use crate::media::{send_headers, Manifest, Net, Src};
use gdm_core::seg::Live;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// the playlist is read but brings nothing new for this long: the stream is over (some never write their end mark)
const QUIET: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 60 });
/// the network or the server is away for this long: save what there is
const AWAY: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 300 });
const MAX_LIVE: u64 = 20 << 30;

/// how far a part is; written after its bytes are on the disk
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
struct At {
    /// media sequence number of the next segment
    next: Option<u64>,
    bytes: u64,
    /// the init segment (fragmented MP4) is the file's first `init` bytes; 0 = none (MPEG-TS, bare sound)
    init: u64,
    /// the stream's discontinuity number: past one, fragmented MP4 has another clock and cannot be appended
    disc: Option<u64>,
    /// the quality picked from a master playlist (its bandwidth), kept for the whole recording
    band: Option<u64>,
    done: bool,
}

fn at_path(dir: &Path, file: &str) -> PathBuf {
    dir.join(format!("{file}.live"))
}

fn load(dir: &Path, file: &str) -> At {
    let on_disk = std::fs::metadata(dir.join(file)).map(|m| m.len()).unwrap_or(0);
    let mut a: At = match std::fs::read(at_path(dir, file)) {
        Err(_) => At::default(), // nothing was recorded yet
        // unreadable: nobody knows where to go on, so what is there is saved as it is
        Ok(b) => serde_json::from_slice(&b).unwrap_or(At { bytes: on_disk, done: true, ..At::default() }),
    };
    if on_disk < a.bytes {
        a.bytes = on_disk; // the disk lost some: what is left is still a recording
    }
    if a.bytes < a.init || a.bytes == 0 {
        a = At { done: a.done, ..At::default() };
    }
    a
}

fn save(dir: &Path, file: &str, a: &At) -> Result<(), String> {
    let (to, tmp) = (at_path(dir, file), dir.join(format!("{file}.live.tmp")));
    let write = || {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec(a)?)?;
        f.sync_all()?; // a power loss must not leave an empty record next to hours of recording
        drop(f);
        std::fs::rename(&tmp, &to)
    };
    write().map_err(|e: std::io::Error| e.to_string())
}

async fn until(stop: impl Fn() -> bool) {
    while !stop() {
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// the row's own page, for a new look-up when the stream's address expires
pub struct Page<'a> {
    pub url: &'a str,
    pub from: Option<&'a str>,
    pub lan_ok: bool,
    pub private: bool,
}

pub fn is_live(m: &Manifest) -> bool {
    m.parts.iter().any(|p| matches!(p.src, Src::Live { .. }))
}

impl App {
    /// records every part of a live row at the same time; returns the part files
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn media_live(
        &self,
        id: &str,
        page: &Page<'_>,
        net: &Net,
        dir: &Path,
        m: &mut Manifest,
        limit: Option<Arc<gdm_core::limiter::JobLimit>>,
        live: &Live,
    ) -> Result<Vec<PathBuf>, String> {
        if !m.parts.iter().all(|p| matches!(p.src, Src::Live { .. })) {
            return Err("live".into()); // one part on air, the other a finished file: not one stream
        }
        let bytes: Vec<AtomicU64> = m.parts.iter().map(|p| AtomicU64::new(load(dir, &p.file).bytes)).collect();
        let sum = || bytes.iter().map(|b| b.load(Relaxed)).sum::<u64>();
        live.total.store(0, Relaxed);
        live.ranged.store(true, Relaxed);
        live.stop.store(false, Relaxed);
        live.rec.store(true, Relaxed);
        let mut looked_up_at = None;
        let end = loop {
            // one part cannot go on alone: when one fails, the others stop too
            let over = AtomicBool::new(false);
            let parts = m.parts.iter().zip(&bytes).map(|(p, n)| {
                let (net, limit, over) = (net.with(&p.headers), limit.clone(), &over);
                async move {
                    let Src::Live { url } = &p.src else { return Err("live".to_string()) };
                    let r = record(&net, dir, &p.file, url, limit.as_deref(), &|| live.stop.load(Relaxed) || over.load(Relaxed), n).await;
                    if r.as_ref().map_or(true, |ended| !ended) {
                        over.store(true, Relaxed);
                    }
                    r.map(|_| ())
                }
            });
            let mut parts: Vec<_> = parts.map(Box::pin).collect();
            let show = async {
                for n in 0..u64::MAX {
                    live.written.store(sum(), Relaxed);
                    live.conns.store(1, Relaxed);
                    if n % 10 == 0 {
                        self.save_done(id, None, sum());
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            };
            // at most two parts (check_manifest)
            let all = async {
                match parts.as_mut_slice() {
                    [a] => a.await,
                    [a, b] => {
                        let (a, b) = tokio::join!(a, b);
                        a.and(b)
                    }
                    _ => Err("media-manifest".into()),
                }
            };
            let r = tokio::select! { r = all => r, () = show => Ok(()) };
            drop(parts);
            match r {
                // the address expired: once more only when the last look-up brought something
                Err(e) if e.starts_with("expired") && looked_up_at != Some(sum()) && !live.stop.load(Relaxed) => {
                    looked_up_at = Some(sum());
                    let fresh = tokio::select! {
                        r = Box::pin(self.live_again(page, m, dir)) => r,
                        () = until(|| live.stop.load(Relaxed)) => Ok(false),
                    };
                    match fresh {
                        Ok(true) => {}
                        Ok(false) => break Ok(()),
                        Err(e) => break Err(e),
                    }
                }
                Err(e) if e.starts_with("expired") => break Err("media-expired".into()),
                r => break r,
            }
        };
        live.rec.store(false, Relaxed);
        live.conns.store(0, Relaxed);
        if bytes.iter().any(|b| b.load(Relaxed) == 0) {
            return Err(end.err().unwrap_or_else(|| "live-empty".into()));
        }
        // from here a pause and Resume only join and save what is there
        for p in &m.parts {
            let at = load(dir, &p.file);
            // a segment that was half written when the disk failed
            std::fs::OpenOptions::new().write(true).open(dir.join(&p.file)).and_then(|f| f.set_len(at.bytes)).map_err(|e| e.to_string())?;
            save(dir, &p.file, &At { done: true, ..at })?;
        }
        self.save_done(id, Some(sum()), sum());
        live.written.store(sum(), Relaxed);
        Ok(m.parts.iter().map(|p| dir.join(&p.file)).collect())
    }

    /// new addresses for the same qualities; false = the page is no longer live (what it has now is another video, with
    /// other numbers: nothing of it is appended)
    async fn live_again(&self, page: &Page<'_>, m: &mut Manifest, dir: &Path) -> Result<bool, String> {
        let info = self.probe_info(page.url, page.lan_ok, page.from, page.private).await?;
        if !info.is_live {
            return Ok(false);
        }
        for p in &mut m.parts {
            let f = info.formats.iter().find(|f| f.id == p.format).ok_or("media-expired")?;
            p.headers = send_headers(&f.http_headers);
            p.src = Src::Live { url: f.url.clone() };
        }
        crate::media::save_json(&dir.join("job.json"), m)?;
        Ok(true)
    }
}

/// one part until it ends: Ok(true) = the stream itself ended; Ok(false) = stopped, or it cannot go on. "expired…" = the
/// address needs a new look-up; another error = nothing could be read at all.
async fn record(
    net: &Net,
    dir: &Path,
    file: &str,
    url: &str,
    limit: Option<&gdm_core::limiter::JobLimit>,
    stop: &(dyn Fn() -> bool + Send + Sync),
    count: &AtomicU64,
) -> Result<bool, String> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
    let io = |e: std::io::Error| e.to_string();
    let mut at = load(dir, file);
    count.store(at.bytes, Relaxed);
    if at.done {
        return Ok(true);
    }
    let mut f = tokio::fs::OpenOptions::new().create(true).read(true).write(true).truncate(false).open(dir.join(file)).await.map_err(io)?;
    f.set_len(at.bytes).await.map_err(io)?; // a segment that was being written when it stopped
    let mut keys = std::collections::HashMap::<String, Arc<Vec<u8>>>::new();
    let mut init_since = None::<Instant>; // it does not come although the list does
    let mut init_seen = None::<(String, Option<(u64, u64)>)>;
    let held = AtomicU64::new(0); // `segment` counts what waits for its turn: here every one has it
    let mut fails = (0u64, 0u32); // a segment that never comes must not hold up the ones after it
    let (mut fresh, mut read) = (Instant::now(), Instant::now());
    // what an error means here: a recording that has something is ended and saved
    macro_rules! end {
        ($e:expr) => {{
            let e: String = $e;
            return if at.bytes == 0 || e.starts_with("expired") { Err(e) } else { Ok(false) };
        }};
    }
    // a step the user's stop interrupts at once; what it had is dropped (nothing is written inside)
    macro_rules! step {
        ($f:expr) => {
            tokio::select! { r = $f => r, () = until(stop) => return Ok(false) }
        };
    }
    loop {
        let list = match step!(App::live_playlist(net, url, at.band)) {
            Ok(l) => l,
            Err(e) if e.starts_with("net:") => {
                if read.elapsed() > AWAY {
                    end!(e);
                }
                step!(tokio::time::sleep(Duration::from_secs(2)));
                continue;
            }
            Err(e) => end!(e),
        };
        read = Instant::now();
        at.band = list.band;
        if let Some(i) = list.init.as_ref().filter(|i| init_seen.as_ref() != Some(&(i.url.clone(), i.range))) {
            let key = match step!(key_of(net, i, &mut keys)) {
                Ok(k) => k,
                Err(e) => end!(e),
            };
            let b = match step!(App::segment(net, i, key.as_ref(), limit, &held, || true)) {
                Ok((b, _)) => b,
                Err(e) if e.starts_with("net:") && init_since.get_or_insert_with(Instant::now).elapsed() < AWAY => {
                    step!(tokio::time::sleep(Duration::from_secs(2)));
                    continue;
                }
                Err(e) => end!(e),
            };
            if at.bytes == 0 {
                f.rewind().await.map_err(io)?;
                f.write_all(&b).await.map_err(io)?;
                (at.bytes, at.init) = (b.len() as u64, b.len() as u64);
            } else {
                // another init: other settings of the picture, which one file cannot hold
                let mut had = vec![0; at.init as usize];
                f.rewind().await.map_err(io)?;
                f.read_exact(&mut had).await.map_err(io)?;
                if had != b {
                    return Ok(false);
                }
            }
            (init_seen, init_since) = (Some((i.url.clone(), i.range)), None);
        } else if list.init.is_none() && at.init > 0 {
            return Ok(false);
        }
        f.seek(std::io::SeekFrom::Start(at.bytes)).await.map_err(io)?;
        // ponytail: one segment at a time, enough for a stream that is made in real time; several at once if a long
        // window ever has to be caught up faster
        // from now on: the newest three, as a player does (some sites keep hours in the list)
        let next = at.next.unwrap_or_else(|| list.segs.get(list.segs.len().saturating_sub(3)).map_or(0, |s| s.0));
        for (seq, disc, s) in list.segs.iter().filter(|s| s.0 >= next) {
            if at.init > 0 && at.disc.is_some_and(|d| d != *disc) {
                return Ok(false);
            }
            let r = match step!(key_of(net, s, &mut keys)) {
                Ok(key) => step!(App::segment(net, s, key.as_ref(), limit, &held, || true)),
                Err(e) => Err(e),
            };
            let b = match r {
                Ok((b, _)) => b,
                Err(e) if e.starts_with("expired") => return Err(e),
                Err(_) => {
                    fails = if fails.0 == *seq { (*seq, fails.1 + 1) } else { (*seq, 1) };
                    if fails.1 < 3 {
                        break; // the list is read again first
                    }
                    at.next = Some(seq + 1); // a gap
                    continue;
                }
            };
            // room for these bytes, for the joined file (picture and sound) next to them and for the 1 GB nobody may take
            let room = gdm_core::fsx::free_space(dir).saturating_sub(gdm_core::seg::RESERVE);
            let len = at.bytes + b.len() as u64;
            if len > MAX_LIVE || 2 * len > room {
                end!("too-large".into());
            }
            f.write_all(&b).await.map_err(io)?;
            f.flush().await.map_err(io)?;
            f.sync_data().await.map_err(io)?;
            at.bytes = len;
            at.next = Some(seq + 1);
            at.disc = Some(*disc);
            save(dir, file, &at)?;
            count.store(at.bytes, Relaxed);
            fresh = Instant::now();
        }
        let all = list.segs.last().is_none_or(|s| at.next.is_some_and(|n| n > s.0));
        if list.ended && all {
            return Ok(true);
        }
        if fresh.elapsed() > QUIET.max(list.target * 5) {
            end!("live-empty".into());
        }
        step!(tokio::time::sleep((list.target / 2).clamp(Duration::from_millis(if cfg!(test) { 100 } else { 1000 }), Duration::from_secs(10))));
    }
}

/// the segment's key, fetched once while the stream keeps using it
async fn key_of(
    net: &Net,
    s: &crate::media::Seg,
    keys: &mut std::collections::HashMap<String, Arc<Vec<u8>>>,
) -> Result<Option<(Arc<Vec<u8>>, [u8; 16])>, String> {
    let Some((k, iv)) = &s.key else { return Ok(None) };
    if !keys.contains_key(k) {
        let b = App::fetch_key(net, k).await?;
        keys.clear(); // a stream that changes its key every minute runs for hours
        keys.insert(k.clone(), Arc::new(b));
    }
    Ok(Some((keys[k].clone(), *iv)))
}

/// the start of a part's own clock, for two parts that began at another segment each
pub(crate) fn offset(video: &str, audio: &str) -> Option<f64> {
    let (v, a): (f64, f64) = (video.trim().parse().ok()?, audio.trim().parse().ok()?);
    let d = a - v;
    (d.is_finite() && d.abs() <= 60.0).then_some(d) // more is another clock, not another segment
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(first: usize, n: usize, more: &str) -> Vec<u8> {
        let segs: String = (first..first + n).map(|i| format!("#EXTINF:0.2,\nl{i}.ts\n")).collect();
        format!("#EXTM3U\n#EXT-X-TARGETDURATION:0.2\n#EXT-X-MEDIA-SEQUENCE:{first}\n{segs}{more}").into_bytes()
    }
    fn seg(i: usize) -> Vec<u8> {
        [&[0x47, 0, 1, 2][..], &vec![i as u8; 1000 + i]].concat()
    }
    fn want(r: impl IntoIterator<Item = usize>) -> Vec<u8> {
        r.into_iter().flat_map(seg).collect()
    }

    /// the window moves on, a stale list changes nothing, a segment that is gone is a gap, and the end mark ends it;
    /// a second run (after a pause) goes on behind the bytes that were safe and never repeats one
    #[tokio::test(flavor = "multi_thread")]
    async fn follows_the_window_and_goes_on_after_a_pause() {
        let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
        for i in (0..12).filter(|i| *i != 7) {
            fx.add_blob(&format!("l{i}.ts"), seg(i));
        }
        let d = std::env::temp_dir().join(format!("gdm-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        fx.add_blob("live.m3u8", list(0, 3, ""));
        let url = fx.url("/static/live.m3u8");
        let net = Net::new(&url, true).unwrap();
        let n = AtomicU64::new(0);
        let len = |r: std::ops::Range<usize>| want(r).len() as u64;
        // stopped once 5 are there
        let first = async {
            let stop = || n.load(Relaxed) >= len(0..5);
            record(&net, &d, "video.ts", &url, None, &stop, &n).await
        };
        let feed = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            fx.add_blob("live.m3u8", list(2, 3, ""));
        };
        assert_eq!(tokio::join!(first, feed).0, Ok(false));
        assert_eq!(std::fs::read(d.join("video.ts")).unwrap(), want(0..5));
        // half a segment was on its way to the disk when the power went
        std::fs::OpenOptions::new().append(true).open(d.join("video.ts")).unwrap().write_all(&[1; 77]).unwrap();
        fx.add_blob("live.m3u8", list(1, 3, "")); // an old copy of the list
        let go = record(&net, &d, "video.ts", &url, None, &|| false, &n);
        let feed = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            fx.add_blob("live.m3u8", list(5, 5, "#EXT-X-ENDLIST\n")); // 7 is a 404
        };
        assert_eq!(tokio::join!(go, feed).0, Ok(true));
        assert_eq!(std::fs::read(d.join("video.ts")).unwrap(), want((0..10).filter(|i| *i != 7)));
        // a new recording begins at the newest three
        assert_eq!(record(&net, &d, "new.ts", &url, None, &|| false, &n).await, Ok(true));
        assert_eq!(std::fs::read(d.join("new.ts")).unwrap(), want([8, 9]));
        // its record is damaged: what is there is kept, never cut to nothing
        std::fs::write(d.join("new.ts.live"), b"\0\0").unwrap();
        assert_eq!(record(&net, &d, "new.ts", &url, None, &|| false, &n).await, Ok(true));
        assert_eq!(n.load(Relaxed), len(8..10));
        // no end mark: nothing new for a while is the end too; nothing at all is an error
        fx.add_blob("live.m3u8", list(5, 5, ""));
        assert_eq!(record(&net, &d, "video.ts", &url, None, &|| false, &n).await, Ok(false));
        fx.add_blob("live.m3u8", list(5, 0, ""));
        assert!(record(&net, &d, "audio.ts", &url, None, &|| false, &n).await.is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sound_and_picture_that_began_apart() {
        assert_eq!(offset("100.0", "98.5\n"), Some(-1.5));
        assert_eq!((offset("1.4", "95443.7"), offset("N/A", "1")), (None, None));
    }
}
