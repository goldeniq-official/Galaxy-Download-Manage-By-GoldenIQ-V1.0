// SPDX-License-Identifier: RPL-1.5
//! A download from a form (POST): sent once, never again, never kept (src/post.rs)
use gdm_app::app::{lock, App};
use gdm_app::post::{is_post, state, Form, Gate};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::io::{AsyncBufReadExt, AsyncReadExt};

/// a form endpoint that records every request (method, Range, body) and answers each with `reply(n)`
async fn server(reply: fn(usize) -> Vec<u8>) -> (u16, Arc<Mutex<Vec<String>>>) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let log = Arc::new(Mutex::new(vec![]));
    let lg = log.clone();
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            let lg = lg.clone();
            tokio::spawn(async move {
                let (r, mut w) = s.into_split();
                let mut r = tokio::io::BufReader::new(r);
                let mut head = String::new();
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    if line == "\r\n" {
                        break;
                    }
                    head.push_str(&line);
                }
                let n: usize =
                    head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
                let mut body = vec![0u8; n];
                r.read_exact(&mut body).await.unwrap();
                let first = head.lines().next().unwrap_or("").to_string();
                let range = head.lines().any(|l| l.to_ascii_lowercase().starts_with("range:"));
                let k = {
                    let mut g = lg.lock().unwrap();
                    g.push(format!("{first} range={range} body={}", String::from_utf8_lossy(&body)));
                    g.len()
                };
                let _ = w.write_all(&reply(k)).await;
                tokio::time::sleep(Duration::from_millis(300)).await; // a cut comes after the extension read "taken"
            });
        }
    });
    (port, log)
}

fn zip(_: usize) -> Vec<u8> {
    let body = vec![7u8; 200_000];
    let mut v =
        format!("HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
    v.extend(body);
    v
}
fn html(_: usize) -> Vec<u8> {
    b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 13\r\nConnection: close\r\n\r\n<p>expired</p".to_vec()
}
fn cut(_: usize) -> Vec<u8> {
    let mut v = b"HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: 200000\r\nConnection: close\r\n\r\n".to_vec();
    v.extend(vec![7u8; 50_000]); // the connection ends at a quarter
    v
}
fn unsized_short(_: usize) -> Vec<u8> {
    let mut v = b"HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nConnection: close\r\n\r\n".to_vec();
    v.extend(vec![7u8; 50_000]); // no length: only the browser's size shows it is a quarter
    v
}
fn gzip(_: usize) -> Vec<u8> {
    b"HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Encoding: gzip\r\nContent-Length: 4\r\nConnection: close\r\n\r\n\x1f\x8b\x08\x00"
        .to_vec()
}
fn moved(_: usize) -> Vec<u8> {
    b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /again\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
}

fn form(size: Option<u64>) -> Form {
    Form {
        ctype: "application/x-www-form-urlencoded".into(),
        body: b"q=a+b%26c&token=SENTINEL-77".to_vec(),
        size,
        mime: Some("application/zip".into()),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_form_is_sent_once_never_again_and_never_kept() {
    let d = std::env::temp_dir().join(format!("gdm-post-run-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let a = App::open(&d.join("data")).unwrap();
    lock(&a.settings).download_dir = d.join("dl").display().to_string();
    let url = |p: u16| format!("http://127.0.0.1:{p}/export");
    let wait = |hid: &'static str| async move {
        for _ in 0..200 {
            match state(hid) {
                Some(Gate::Waiting) | None => tokio::time::sleep(Duration::from_millis(25)).await,
                Some(g) => return g,
            }
        }
        panic!("no answer for {hid}");
    };

    // the file: one POST, the form's exact bytes, no Range; taken; published
    let (port, log) = server(zip).await;
    let id = a.post_add("h1", &url(port), Some("r.zip".into()), None, vec![], true, form(Some(200_000)), false).unwrap();
    assert_eq!(wait("h1").await, Gate::Taken);
    for _ in 0..200 {
        if a.engine.job(&id).is_ok_and(|j| j.state == "complete") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let j = a.engine.job(&id).unwrap();
    assert_eq!(j.state, "complete", "{:?}", j.error_code);
    assert_eq!(std::fs::read(j.dir.join(&j.name)).unwrap().len(), 200_000);
    assert_eq!(*log.lock().unwrap(), ["POST /export HTTP/1.1 range=false body=q=a+b%26c&token=SENTINEL-77".to_string()]);
    assert!(is_post(&a.engine, &id));
    // a second HandoffPost with the same id: refused, never sent
    assert!(a.post_add("h1", &url(port), None, None, vec![], true, form(None), false).is_err());
    assert_eq!(log.lock().unwrap().len(), 1, "never a second POST");

    // an expired token (a web page instead of the file): refused, the row goes, the browser keeps its copy
    let (port, log) = server(html).await;
    let id = a.post_add("h2", &url(port), None, None, vec![], true, form(None), false).unwrap();
    assert!(matches!(wait("h2").await, Gate::Refused(w) if w.contains("text/html")));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(a.engine.job(&id).is_err(), "the refused row is removed");
    assert_eq!(log.lock().unwrap().len(), 1);

    // a redirect that would send the form again (307): not followed
    let (port, log) = server(moved).await;
    a.post_add("h3", &url(port), None, None, vec![], true, form(None), false).unwrap();
    assert!(matches!(wait("h3").await, Gate::Refused(w) if w.contains("307")));
    assert_eq!(log.lock().unwrap().len(), 1, "the 307 target never got the form");

    // another size than the browser's copy: refused before anything is written
    let (port, _) = server(zip).await;
    a.post_add("h4", &url(port), None, None, vec![], true, form(Some(5)), false).unwrap();
    assert!(matches!(wait("h4").await, Gate::Refused(w) if w.contains("200000 bytes")));

    // the connection breaks after GDM's copy started: no retry, the row says why
    let (port, log) = server(cut).await;
    let id = a.post_add("h5", &url(port), None, None, vec![], true, form(None), false).unwrap();
    assert_eq!(wait("h5").await, Gate::Taken);
    for _ in 0..200 {
        if a.engine.job(&id).is_ok_and(|j| j.state == "failed") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(a.engine.job(&id).unwrap().error_code.unwrap().starts_with("post-broken"));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(log.lock().unwrap().len(), 1, "no retry of a form");
    // Resume / Retry: the form is gone, nothing is sent, the row says to send it again on the page
    a.start(&id, gdm_core::Unverified::Ask);
    for _ in 0..200 {
        if a.engine.job(&id).is_ok_and(|j| j.error_code.as_deref().is_some_and(|c| c.starts_with("post-again"))) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(a.engine.job(&id).unwrap().state, "paused");
    assert!(a.engine.job(&id).unwrap().error_code.unwrap().starts_with("post-again"));
    assert_eq!(log.lock().unwrap().len(), 1, "never a second POST");

    // broken before the extension read "taken": the browser still has its copy, so it keeps it and this row goes
    let (port, _) = server(cut).await;
    let rid = a.post_add("h6", &url(port), None, None, vec![], true, form(None), false).unwrap();
    for _ in 0..200 {
        if a.engine.job(&rid).is_err() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(a.engine.job(&rid).is_err(), "the row goes");
    assert!(matches!(state("h6"), Some(Gate::Refused(_))), "the browser keeps its copy");

    // no length announced, and it ends short of the browser's size: never a complete file
    let (port, _) = server(unsized_short).await;
    let sid = a.post_add("h7", &url(port), None, None, vec![], true, form(Some(200_000)), false).unwrap();
    assert_eq!(wait("h7").await, Gate::Taken);
    for _ in 0..200 {
        if a.engine.job(&sid).is_ok_and(|j| j.state == "failed") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(a.engine.job(&sid).unwrap().error_code.unwrap().contains("50000 of 200000"));

    // a packed answer (gzip) would be saved packed: the browser keeps it
    let (port, _) = server(gzip).await;
    a.post_add("h8", &url(port), None, None, vec![], true, form(None), false).unwrap();
    assert!(matches!(wait("h8").await, Gate::Refused(w) if w.contains("gzip")));

    // too slow, the extension gives up (Dup removes the row): the browser keeps it and the slot is free again
    let mute = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); // takes the request, never answers
    let mid = a.post_add("h9", &url(mute.local_addr().unwrap().port()), None, None, vec![], true, form(None), false).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(state("h9"), Some(Gate::Waiting));
    a.remove(&mid, false).await.unwrap();
    assert!(matches!(state("h9"), Some(Gate::Refused(w)) if w == "removed"));

    // moved to another folder (Change folder): still a form's row, still never fetched with a GET
    std::fs::create_dir_all(d.join("other")).unwrap();
    let moved = a.relocate(&id, d.join("other"), "moved.zip".into()).await.unwrap();
    assert!(is_post(&a.engine, &moved));

    // the form's bytes are nowhere on disk (database, logs)
    drop(a);
    let mut stack = vec![d.join("data")];
    while let Some(p) = stack.pop() {
        for e in std::fs::read_dir(&p).unwrap().flatten() {
            if e.path().is_dir() {
                stack.push(e.path());
            } else {
                let b = std::fs::read(e.path()).unwrap_or_default();
                assert!(!b.windows(11).any(|w| w == b"SENTINEL-77"), "the form leaked into {}", e.path().display());
            }
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}
