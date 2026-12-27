// SPDX-License-Identifier: RPL-1.5
//! E-07: a connection that goes silent is replaced after `Config::stall`, not after the 60 s read timeout: measured
//! against Cloudflare (2026-12-26) one silent connection held a finished-looking download at the end for 20 s.
mod common;
use common::*;
use gdm_core::seg::Config;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SIZE: usize = 24 << 20;
fn byte(i: usize) -> u8 {
    (i % 251) as u8 ^ (i >> 16) as u8
}
/// the file, made once before the clock starts: made per request (a debug build, a slow runner) it kept the server
/// silent for longer than `stall`, so healthy connections were replaced again and again (12 s on macos-15-intel)
fn file() -> &'static [u8] {
    static F: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    F.get_or_init(|| (0..SIZE).map(byte).collect())
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// the second request gets its head and 100 000 bytes, then nothing more
    SilentBody,
    /// the second request never gets an answer
    SilentHead,
    /// the second connection gives 100 KB/s, the others all they can
    SlowOne,
    /// every request is answered only after 1.2 s
    SlowHead,
}

fn serve(mut s: TcpStream, mode: Mode, n: usize) -> std::io::Result<()> {
    let mut b = Vec::new();
    let mut one = [0u8; 1024];
    while !b.windows(4).any(|w| w == b"\r\n\r\n") {
        let k = s.read(&mut one)?;
        if k == 0 {
            return Ok(());
        }
        b.extend_from_slice(&one[..k]);
    }
    let head = String::from_utf8_lossy(&b).to_ascii_lowercase();
    let r = head.split("range: bytes=").nth(1).and_then(|r| r.split("\r\n").next()).unwrap_or("0-").to_string();
    let (from, to) = r.split_once('-').unwrap();
    let from: usize = from.parse().unwrap();
    let to = to.parse::<usize>().map_or(SIZE, |t| t + 1);
    let hold = || std::thread::sleep(Duration::from_secs(40));
    if n == 1 && mode == Mode::SilentHead {
        hold();
        return Ok(());
    }
    if mode == Mode::SlowHead {
        std::thread::sleep(Duration::from_millis(1200));
    }
    write!(
        s,
        "HTTP/1.1 206 Partial Content\r\nContent-Type: application/octet-stream\r\nETag: \"x\"\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{}/{SIZE}\r\nConnection: close\r\n\r\n",
        to - from,
        to - 1
    )?;
    let body = &file()[from..to];
    if n == 1 && mode == Mode::SilentBody {
        s.write_all(&body[..100_000])?;
        hold();
        return Ok(());
    }
    if n == 1 && mode == Mode::SlowOne {
        for c in body.chunks(20_000) {
            s.write_all(c)?;
            std::thread::sleep(Duration::from_millis(200));
        }
        return Ok(());
    }
    for c in body.chunks(256 << 10) {
        s.write_all(c)?;
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

/// one at a time: these are times, and six downloads at once on a slow runner (4 cores, debug build) kept every one
/// waiting for the CPU past `stall`, so healthy connections were replaced too (macos-15-intel, 2026-12-27)
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn run(tag: &str, mode: Mode, query: &str, cfg: Config) -> Duration {
    let _one = ONE.lock().await;
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/f.bin{query}", l.local_addr().unwrap());
    let n = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let n = n.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || serve(s, mode, n));
        }
    });
    let t = engine(tag, cfg);
    file();
    let t0 = Instant::now();
    let (_, r) = t.get(&url).await;
    let took = t0.elapsed();
    let o = r.unwrap();
    assert!(std::fs::read(&o.path).unwrap() == file(), "every byte right");
    took
}

fn cfg() -> Config {
    Config { stall: Duration::from_millis(500), retries: 1, ..Config::default() }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_connection_is_replaced() {
    let took = run("stall-body", Mode::SilentBody, "", cfg()).await;
    assert!(took < Duration::from_secs(10), "{took:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_without_an_answer_is_asked_again() {
    let took = run("stall-head", Mode::SilentHead, "", cfg()).await;
    assert!(took < Duration::from_secs(10), "{took:?}");
}

/// between the two ends of SlowOne, one test at a time on 2 or 4 cores: shared, 4.4-4.7 s; held by the slow
/// connection, 16.3-16.9 s (paced by the server, not by the machine). At 200 KB/s the two were 5-8 s and 9-11 s,
/// too close: 8 s failed both ways (2026-12-27/28)
const SHARED_BY: Duration = Duration::from_secs(10);

/// the last piece of a slow connection is shared with the idle ones, even below the usual 1 MiB (it took up to 10 s)
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_connection_does_not_hold_the_end() {
    let took = run("stall-tail", Mode::SlowOne, "", cfg()).await;
    assert!(took < SHARED_BY, "{took:?}");
}

/// not for a signed link: one that has run out answers the new request with 403, and the job that was about to finish fails
#[tokio::test(flavor = "multi_thread")]
async fn a_signed_link_keeps_its_last_connection() {
    let took = run("stall-tail-signed", Mode::SlowOne, "?Expires=1&Signature=x", cfg()).await;
    assert!(took > SHARED_BY, "{took:?}");
}

/// a signed link that nothing can renew: its connection may be the last one it gets, so it is waited for longer
#[tokio::test(flavor = "multi_thread")]
async fn a_signed_link_is_given_more_time() {
    let took = run("stall-signed", Mode::SilentBody, "?Expires=1&Signature=x", cfg()).await;
    assert!(took >= Duration::from_secs(2) && took < Duration::from_secs(12), "{took:?}");
}

/// a server that is slow to answer is waited for (longer each time), never given up
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_server_still_finishes() {
    run("stall-slow", Mode::SlowHead, "", Config { stall: Duration::from_millis(200), ..cfg() }).await;
}
