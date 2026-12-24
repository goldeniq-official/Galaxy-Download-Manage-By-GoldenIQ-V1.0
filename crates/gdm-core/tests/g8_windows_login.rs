// SPDX-License-Identifier: RPL-1.5
//! IDM parity gap 5: a web server that asks for a Windows login (NTLM / Negotiate) on every connection, with
//! Windows' own SSPI on the server side (the logged-on user, loopback). The job downloads in segments, each on its
//! own authenticated connection; without the grant the job stops with Auth; a redirect to another origin never
//! gets the login.
#![cfg(windows)]
mod common;
use common::*;
use gdm_core::{Fail, Unverified};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const SIZE: usize = 6 << 20;
fn byte(i: usize) -> u8 {
    (i.wrapping_mul(7) % 251) as u8
}

async fn head(s: &mut TcpStream) -> Option<String> {
    let mut b = Vec::new();
    while !b.ends_with(b"\r\n\r\n") {
        let mut c = [0u8; 1];
        if s.read(&mut c).await.ok()? == 0 {
            return None;
        }
        b.push(c[0]);
        if b.len() > 16 * 1024 {
            return None;
        }
    }
    Some(String::from_utf8_lossy(&b).to_string())
}

fn header<'a>(h: &'a str, name: &str) -> Option<&'a str> {
    h.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim()))
}

#[derive(Default)]
struct Seen {
    /// connections that finished a handshake
    logged_in: AtomicUsize,
    /// Authorization headers that reached the OTHER server (must stay 0)
    leaked: AtomicUsize,
    schemes: Mutex<Vec<String>>,
}

/// `offer`: the WWW-Authenticate schemes; `redirect_to`: GET /go answers 302 there without a login
async fn server(offer: &'static [&'static str], seen: Arc<Seen>, redirect_to: Option<String>) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let (seen, redirect_to) = (seen.clone(), redirect_to.clone());
            tokio::spawn(async move {
                let mut ctx: Option<gdm_auth::TestServer> = None;
                let mut in_ = false; // this connection is logged in
                while let Some(h) = head(&mut s).await {
                    let path = h.split_whitespace().nth(1).unwrap_or("/").to_string();
                    if let (Some(to), "/go") = (&redirect_to, path.as_str()) {
                        let r = format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n");
                        if s.write_all(r.as_bytes()).await.is_err() {
                            return;
                        }
                        continue;
                    }
                    if !in_ {
                        let auth = header(&h, "authorization").map(str::to_string);
                        let step = auth.as_deref().and_then(|a| a.split_once(' ')).filter(|(pkg, _)| matches!(*pkg, "Negotiate" | "NTLM")).and_then(
                            |(pkg, tok)| {
                                seen.schemes.lock().unwrap().push(pkg.to_string());
                                let srv = ctx.get_or_insert_with(|| gdm_auth::TestServer::new(pkg).unwrap());
                                srv.step(&gdm_auth::unb64(tok).ok()?).ok()
                            },
                        );
                        let reply = match step {
                            Some(gdm_auth::Step::Continue(t)) => {
                                let pkg = auth.as_deref().unwrap().split(' ').next().unwrap().to_string();
                                format!("HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: {pkg} {}\r\nContent-Length: 4\r\n\r\nnope", gdm_auth::b64(&t))
                            }
                            Some(gdm_auth::Step::Done(_)) => {
                                in_ = true;
                                seen.logged_in.fetch_add(1, Ordering::SeqCst);
                                String::new()
                            }
                            None => {
                                ctx = None;
                                let offers: String = offer.iter().map(|o| format!("WWW-Authenticate: {o}\r\n")).collect();
                                format!("HTTP/1.1 401 Unauthorized\r\n{offers}Content-Length: 4\r\n\r\nnope")
                            }
                        };
                        if !reply.is_empty() {
                            if s.write_all(reply.as_bytes()).await.is_err() {
                                return;
                            }
                            continue;
                        }
                    }
                    // logged in on this connection: the file, with Range
                    let (a, b) = match header(&h, "range").and_then(|r| r.strip_prefix("bytes=")).and_then(|r| r.split_once('-')) {
                        Some((a, b)) => {
                            let a: usize = a.parse().unwrap_or(0);
                            let b: usize = if b.is_empty() { SIZE - 1 } else { b.parse::<usize>().unwrap_or(SIZE - 1).min(SIZE - 1) };
                            (a, b)
                        }
                        None => (0, SIZE - 1),
                    };
                    let body: Vec<u8> = (a..=b).map(byte).collect();
                    let r = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Type: application/octet-stream\r\nContent-Range: bytes {a}-{b}/{SIZE}\r\nContent-Length: {}\r\nETag: \"w1\"\r\n\r\n",
                        body.len()
                    );
                    if s.write_all(r.as_bytes()).await.is_err() || s.write_all(&body).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

/// the other origin of the redirect test: counts any Authorization it receives, then refuses
async fn other_server(seen: Arc<Seen>) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                while let Some(h) = head(&mut s).await {
                    if header(&h, "authorization").is_some() {
                        seen.leaked.fetch_add(1, Ordering::SeqCst);
                    }
                    let r = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: NTLM\r\nContent-Length: 0\r\n\r\n";
                    if s.write_all(r.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

fn expected() -> String {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update((0..SIZE).map(byte).collect::<Vec<u8>>());
    gdm_core::finalize::hex(&h.finalize())
}

#[tokio::test(flavor = "multi_thread")]
async fn windows_login_per_connection_segments_and_no_leak() {
    let t = engine("winlogin", quick());

    // 1. no grant: Auth, and the server never got a token
    let seen = Arc::new(Seen::default());
    let port = server(&["Negotiate", "NTLM"], seen.clone(), None).await;
    let (_, r) = t.get(&format!("http://127.0.0.1:{port}/a.bin")).await;
    assert_eq!(r.unwrap_err(), Fail::Auth);
    assert!(seen.schemes.lock().unwrap().is_empty(), "no login without the user's grant");

    // 2. granted (the logged-on user): Negotiate, every segment on its own logged-in connection
    let seen = Arc::new(Seen::default());
    let port = server(&["Negotiate", "NTLM"], seen.clone(), None).await;
    let url = format!("http://127.0.0.1:{port}/b.bin");
    let id = t.engine.add(t.job(&url)).unwrap();
    t.engine.set_windows(&id, &url, None).unwrap();
    let o = t.engine.run(&id, Unverified::Ask, None).await.unwrap();
    assert_eq!(o.sha256, expected());
    assert!(seen.logged_in.load(Ordering::SeqCst) >= 2, "probe and segments logged in: {}", seen.logged_in.load(Ordering::SeqCst));
    assert!(seen.schemes.lock().unwrap().iter().all(|s| s == "Negotiate"), "Negotiate first: {:?}", seen.schemes.lock().unwrap());

    // 3. a server that offers NTLM only
    let seen = Arc::new(Seen::default());
    let port = server(&["NTLM"], seen.clone(), None).await;
    let url = format!("http://127.0.0.1:{port}/c.bin");
    let id = t.engine.add(t.job(&url)).unwrap();
    t.engine.set_windows(&id, &url, None).unwrap();
    let o = t.engine.run(&id, Unverified::Ask, None).await.unwrap();
    assert_eq!(o.sha256, expected());
    assert!(seen.schemes.lock().unwrap().iter().all(|s| s == "NTLM"));

    // 3b. the grant taken back (Settings), or Basic chosen after it: no token from the next request on
    let seen = Arc::new(Seen::default());
    let port = server(&["NTLM"], seen.clone(), None).await;
    let url = format!("http://127.0.0.1:{port}/d.bin");
    let id = t.engine.add(t.job(&url)).unwrap();
    t.engine.set_windows(&id, &url, None).unwrap();
    t.engine.clear_windows(None, &format!("http://127.0.0.1:{port}"));
    assert_eq!(t.engine.run(&id, Unverified::Ask, None).await.unwrap_err(), Fail::Auth);
    t.engine.set_windows(&id, &url, None).unwrap();
    t.engine.set_authorization(&id, &url, "Basic dTpw").unwrap();
    assert_eq!(t.engine.run(&id, Unverified::Ask, None).await.unwrap_err(), Fail::Auth);
    assert!(seen.schemes.lock().unwrap().is_empty(), "no Windows token after the grant went: {:?}", seen.schemes.lock().unwrap());
    // a run already holding the login (its own copy) sends no further token once it is taken back
    let mut held = Some(Arc::new(gdm_core::net::WinLogin::new(None)));
    let copy = held.clone().unwrap();
    gdm_core::net::revoke_windows(&mut held);
    let policy = Arc::new(gdm_core::net::Policy { allow_private: vec!["127.0.0.1".into()] });
    let c = gdm_core::net::client_single(policy, std::time::Duration::from_secs(10), None, None).unwrap();
    let req = c.get(&url).build().unwrap();
    let r = gdm_core::winauth::send(&c, req, &copy, |e| Fail::Io(e.to_string())).await.unwrap();
    assert_eq!(r.status().as_u16(), 401);
    assert!(seen.schemes.lock().unwrap().is_empty(), "a revoked login sends nothing");

    // 4. the granted server redirects to another origin that also asks: that one never gets a token
    let other = Arc::new(Seen::default());
    let oport = other_server(other.clone()).await;
    let seen = Arc::new(Seen::default());
    let port = server(&["NTLM"], seen.clone(), Some(format!("http://127.0.0.1:{oport}/x.bin"))).await;
    let url = format!("http://127.0.0.1:{port}/go");
    let id = t.engine.add(t.job(&url)).unwrap();
    t.engine.set_windows(&id, &url, None).unwrap();
    let r = tokio::time::timeout(std::time::Duration::from_secs(60), t.engine.run(&id, Unverified::Ask, None)).await.unwrap();
    assert!(r.is_err(), "the other origin refuses: {r:?}");
    assert_eq!(other.leaked.load(Ordering::SeqCst), 0, "no Authorization reached the other origin");
}
