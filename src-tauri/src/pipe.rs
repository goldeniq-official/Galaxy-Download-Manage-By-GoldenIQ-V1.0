// SPDX-License-Identifier: RPL-1.5
//! Named pipe server for gdm-bridge (ADR-2: no localhost port). B-02: FILE_FLAG_FIRST_PIPE_INSTANCE (a squatter
//! that came first makes GDM refuse to serve and say so), protected DACL user + SYSTEM, remote clients rejected,
//! name carries the user SID. One request per connection, message mode, 256 KiB max.
//! macOS / Linux (P4): a Unix socket in the user's private 0700 folder (gdm_bridge::private_dir), mode 0600; a
//! socket that already answers means another GDM or a squatter, and GDM refuses to serve, as on Windows; the peer
//! must run as this user; CLI messages only from this very executable; each connection has read/write deadlines
//! so a stalled client cannot hold the channel.
use crate::app::{lock, App};
use gdm_bridge::{Envelope, Msg, MAX_MSG};
use serde_json::{json, Value};
use std::sync::Arc;
#[cfg(windows)]
use windows::core::HSTRING;
#[cfg(windows)]
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_MORE_DATA, ERROR_PIPE_CONNECTED, HANDLE};
#[cfg(windows)]
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
#[cfg(windows)]
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
#[cfg(windows)]
use windows::Win32::Storage::FileSystem::{FlushFileBuffers, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
#[cfg(windows)]
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT,
};

#[cfg(windows)]
fn create(name: &str) -> Result<HANDLE, u32> {
    let sid = gdm_bridge::user_sid().ok_or(0u32)?;
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(format!("D:P(A;;GA;;;{sid})(A;;GA;;;SY)")),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .map_err(|_| 1u32)?;
        // the descriptor lives as long as the process (one pipe, created once)
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        let h = CreateNamedPipeW(
            &HSTRING::from(name),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            MAX_MSG,
            MAX_MSG,
            0,
            Some(&sa),
        );
        if h.is_invalid() {
            Err(GetLastError().0)
        } else {
            Ok(h)
        }
    }
}

/// start the server thread; Err = the socket is already served (another GDM, or a squatter: B-02)
#[cfg(unix)]
pub fn serve(app: Arc<App>, rt: tauri::async_runtime::RuntimeHandle) -> Result<(), String> {
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::time::Duration;
    gdm_bridge::private_dir(true).map_err(|e| format!("pipe-taken:{e}"))?;
    let path = gdm_bridge::pipe_name();
    if UnixStream::connect(&path).is_ok() {
        return Err("pipe-taken:served".into());
    }
    let _ = std::fs::remove_file(&path); // a stale socket of a GDM that ended (nobody answered it)
    let l = UnixListener::bind(&path).map_err(|e| format!("pipe-taken:{e}"))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    // the CLI check needs both identities: without our own path no CLI message is ever accepted (never None == None)
    let me = std::env::current_exe().ok().map(|p| gdm_bridge::norm(&p));
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { continue };
            let Some((uid, pid)) = gdm_bridge::peer(&c) else { continue };
            if uid != gdm_bridge::uid() {
                continue; // another user: nothing read, nothing answered
            }
            let _ = c.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = c.set_write_timeout(Some(Duration::from_secs(5)));
            let mut buf = Vec::new();
            let reply = match (&mut c).take(MAX_MSG as u64 + 1).read_to_end(&mut buf) {
                Err(_) => continue,
                Ok(_) if buf.len() > MAX_MSG as usize => json!({"ok": false, "error": "too-large"}),
                Ok(_) => match serde_json::from_slice::<Envelope>(&buf) {
                    Ok(env)
                        if env.msg.validate().is_ok()
                            && (!matches!(env.msg, Msg::Cli { .. })
                                || me.as_ref().is_some_and(|me| gdm_bridge::image_of(pid).is_some_and(|p| &gdm_bridge::norm(&p) == me))) =>
                    {
                        let (a, m, o) = (app.clone(), env.msg, env.origin);
                        rt.block_on(async move { handle(&a, &o, m).await })
                    }
                    _ => json!({"ok": false, "error": "rejected"}),
                },
            };
            let _ = c.write_all(&serde_json::to_vec(&reply).unwrap_or_default());
        }
    });
    Ok(())
}

/// start the server thread; Err = the pipe name is already taken (another GDM, or a squatter: B-02)
#[cfg(windows)]
pub fn serve(app: Arc<App>, rt: tauri::async_runtime::RuntimeHandle) -> Result<(), String> {
    let h = create(&gdm_bridge::pipe_name()).map_err(|e| format!("pipe-taken:{e}"))?;
    let h = h.0 as isize;
    std::thread::spawn(move || {
        let h = HANDLE(h as _);
        let mut buf = vec![0u8; MAX_MSG as usize];
        loop {
            unsafe {
                if let Err(e) = ConnectNamedPipe(h, None) {
                    if e.code() != ERROR_PIPE_CONNECTED.to_hresult() {
                        continue;
                    }
                }
                let mut n = 0u32;
                let reply = match ReadFile(h, Some(&mut buf), Some(&mut n), None) {
                    Err(e) if e.code() == ERROR_MORE_DATA.to_hresult() => json!({"ok": false, "error": "too-large"}),
                    Err(_) => {
                        let _ = DisconnectNamedPipe(h);
                        continue;
                    }
                    Ok(()) => match serde_json::from_slice::<Envelope>(&buf[..n as usize]) {
                        // the engine validates again: the bridge is not a security boundary (B-08)
                        Ok(env) if env.msg.validate().is_ok() && (!matches!(env.msg, Msg::Cli { .. }) || client_is_gdm(h)) => {
                            let (a, mut m, o) = (app.clone(), env.msg, env.origin);
                            if let Msg::Hello { browser, .. } = &mut m {
                                // a fork calls itself Chrome: the program that started the bridge says which it is
                                let mut pid = 0;
                                let _ = windows::Win32::System::Pipes::GetNamedPipeClientProcessId(h, &mut pid);
                                if let Some(k) = gdm_bridge::added::started_by(&gdm_bridge::added::load(&a.data), pid) {
                                    *browser = k;
                                }
                            }
                            let reply = rt.block_on(async move { handle(&a, &o, m).await });
                            // B-09 crash-window test only: hold the reply after the job exists (never set in use)
                            if let Some(ms) = std::env::var("GDM_TEST_REPLY_DELAY_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
                                std::thread::sleep(std::time::Duration::from_millis(ms.min(10_000)));
                            }
                            reply
                        }
                        _ => json!({"ok": false, "error": "rejected"}),
                    },
                };
                let b = serde_json::to_vec(&reply).unwrap_or_default();
                let _ = WriteFile(h, Some(&b), None, None);
                let _ = FlushFileBuffers(h);
                let _ = DisconnectNamedPipe(h);
            }
        }
        #[allow(unreachable_code)]
        unsafe {
            let _ = CloseHandle(h);
        }
    });
    Ok(())
}

/// I-02: a CLI message counts only when the connected client process IS this gdm.exe (same image path), read
/// through the process handle; the origin string alone is never trusted
#[cfg(windows)]
fn client_is_gdm(h: HANDLE) -> bool {
    let mut pid = 0;
    let ok = unsafe { windows::Win32::System::Pipes::GetNamedPipeClientProcessId(h, &mut pid).is_ok() };
    let me = std::env::current_exe().ok();
    ok && me.is_some_and(|me| gdm_bridge::image_of(pid).is_some_and(|img| gdm_bridge::norm(&img) == gdm_bridge::norm(&me)))
}

/// glob with `*` only, case-insensitive (C-01 exception list)
pub fn glob(pat: &str, s: &str) -> bool {
    let (p, s) = (pat.to_ascii_lowercase(), s.to_ascii_lowercase());
    let parts: Vec<&str> = p.split('*').collect();
    let mut pos = 0;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        match s[pos..].find(part) {
            Some(k) if i > 0 || k == 0 => pos += k + part.len(),
            _ => return false,
        }
    }
    p.ends_with('*') || pos == s.len()
}

/// a page address the browser sent that must be shown to the user before GDM looks it up (W-02): LAN form, or an
/// address literal that is not public (lan_host leaves link-local out: 169.254.169.254 is cloud metadata)
fn needs_ask(u: &url::Url) -> bool {
    let ip = match u.host() {
        Some(url::Host::Ipv4(a)) => Some(std::net::IpAddr::V4(a)),
        Some(url::Host::Ipv6(a)) => Some(std::net::IpAddr::V6(a)),
        _ => None,
    };
    gdm_core::net::lan_host(u) || ip.is_some_and(|ip| !gdm_core::net::public(ip))
}

/// the browser's proxy the user sent from the popup (IDM's "get from browser"), waiting for [Use it] in its toast:
/// (toast id, mode, http, socks, bypass). The toast shows exactly this; a newer one replaces it and gets a new id.
pub type BrowserProxy = (String, String, String, String, Vec<String>);
pub static BROWSER_PROXY: std::sync::Mutex<Option<BrowserProxy>> = std::sync::Mutex::new(None);
static PROXY_N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// what the toast shows: the proxy GDM would use, in words
fn proxy_label(mode: &str, http: &str, socks: &str) -> String {
    match (mode, http.is_empty(), socks.is_empty()) {
        ("system", ..) => "Windows".into(),
        (_, false, false) => format!("HTTP {http} · SOCKS5 {socks}"),
        (_, false, true) => format!("HTTP {http}"),
        _ => format!("SOCKS5 {socks}"),
    }
}

/// the browser's session for one job: its Cookie, plus its User-Agent (becomes the job's UA, never a header)
/// how a form's send went, for the extension (it cancels the browser's copy only on "taken")
fn post_reply(g: &crate::post::Gate) -> Value {
    match g {
        crate::post::Gate::Waiting => json!({"ok": true, "state": "waiting"}),
        crate::post::Gate::Taken => json!({"ok": true, "state": "taken"}),
        crate::post::Gate::Refused(why) => json!({"ok": true, "state": "refused", "why": why.chars().take(200).collect::<String>()}),
    }
}

fn browser_creds(cookie: Option<String>, ua: Option<String>) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = cookie.filter(|c| !c.is_empty()).map(|c| ("Cookie".to_string(), c)).into_iter().collect();
    v.extend(ua.filter(|u| !u.trim().is_empty()).map(|u| ("User-Agent".to_string(), u)));
    v
}

/// "download with GDM" links: each link with its credentials; the browser's cookie belongs to the origin of
/// `urls[0]` and only links of that same origin get it (the UA is no secret: every link gets it)
fn link_creds(urls: Vec<String>, cookie: Option<String>, ua: Option<String>) -> Vec<(String, Vec<(String, String)>)> {
    let origin_of = |u: &str| url::Url::parse(u).ok().map(|u| u.origin());
    let home = urls.first().and_then(|u| origin_of(u));
    let (with, ua_only) = (browser_creds(cookie, ua.clone()), browser_creds(None, ua));
    urls.into_iter()
        .map(|u| {
            let c = if home.is_some() && origin_of(&u) == home { with.clone() } else { ua_only.clone() };
            (u, c)
        })
        .collect()
}

/// the popup's recent downloads
fn status(app: &App) -> Value {
    // a private window's downloads are not shown in the popup of a usual one
    let rows = lock(&app.engine.store).recent(5).unwrap_or_default();
    let recent: Vec<Value> = rows.iter().map(|r| json!({"name": r.name, "state": r.state, "done": r.done, "size": r.size})).collect();
    json!({"ok": true, "running": app.running(), "recent": recent})
}

pub async fn handle(app: &Arc<App>, _origin: &str, m: Msg) -> Value {
    match m {
        Msg::Hello { browser, .. } => {
            app.browser_seen(browser.chars().take(if browser.starts_with("exe:") { 1024 } else { 32 }).collect());
            let s = lock(&app.settings).clone();
            json!({"ok": true, "ver": env!("CARGO_PKG_VERSION"), "catch": {
                "enabled": s.catch_enabled, "mode": s.catch_mode, "exts": s.catch_exts, "min_kb": s.catch_min_kb, "skip": s.catch_skip,
                "force": s.force_key, "bypass": s.bypass_key, "video": s.video_hover }})
        }
        Msg::Status {} => status(app),
        Msg::Handoff { hid, url, referrer, name, mime, cookie, ua, private, .. } => {
            let creds = browser_creds(cookie, ua);
            let name = name.map(|n| gdm_core::name::with_mime_ext(n, mime.as_deref().unwrap_or("")));
            // F06: the new link a refresh ticket waits for (checked before the catch rules: the user asked for it)
            if let Some(job) = app.refresh_take(&url, referrer.as_deref(), creds.clone(), private) {
                crate::show_main(app, true);
                return json!({"ok": true, "id": job, "started": false, "refresh": true});
            }
            let s = lock(&app.settings).clone();
            // the engine applies its own policy too (B-04): catching off or an excepted site => browser keeps it
            if !s.catch_enabled || s.catch_skip.iter().any(|p| glob(p, url.split("://").nth(1).unwrap_or(""))) {
                return json!({"ok": false, "error": "not-caught"});
            }
            // admission bound (council G6): a hijacked extension cannot pile up unbounded jobs or mappings
            {
                let mut m = lock(&app.handoff_jobs);
                m.retain(|_, (_, at)| at.elapsed() < std::time::Duration::from_secs(600)); // a dup comes within seconds

                // the same handoff again (the reply was lost, the extension retried): the same answer, no second job.
                // Only for the same link: a reused id for another link is refused below, or the browser would drop a
                // download GDM never took
                if let Some(id) = m.get(&hid).map(|(id, _)| id.clone()).filter(|id| app.engine.job(id).is_ok_and(|j| j.url == url)) {
                    return json!({"ok": true, "id": id, "started": app.is_running(&id)});
                }
                if m.contains_key(&hid) || m.len() >= 1000 || lock(&app.pending).len() >= 200 {
                    return json!({"ok": false, "error": "busy"}); // reused id or too many open proposals
                }
            }
            // a second click on a link GDM already has unfinished: the browser drops its copy (ok + id) and the
            // existing job's window shows; no handoff mapping, so a later Dup never removes the user's job
            if let Some(id) = app.unfinished_from(&url, private) {
                // clicking it again is how people retry: a stopped or failed copy gets the browser's fresh cookie
                // and starts again (one waiting in its Download window is left to the user)
                if !app.is_running(&id) && !lock(&app.pending).contains(&id) {
                    if !creds.is_empty() {
                        let _ = app.engine.refresh_apply(&id, &url, creds);
                    }
                    app.start(&id, gdm_core::Unverified::Ask);
                }
                crate::capture(app, &id);
                return json!({"ok": true, "id": id, "started": app.is_running(&id)});
            }
            // with the Download Info window on, nothing starts until the user presses Download in it (IDM asks
            // first; B-04: a browser catch always passes the user's decision in GDM). Off: it starts at once.
            let allowed = app.handoff_allowed();
            let start = allowed && !s.show_info;
            // a click on a LAN-form host (private IP, NAS, router, .local) on a LAN page: allowed like a typed
            // address. A public page linking into the LAN, or no referrer at all (a page can drop it with
            // no-referrer), still needs Allow: it could replay side-effect links on the router. W-02 keeps every
            // other host and redirect hop checked.
            let lan_url = |s: &str| url::Url::parse(s).is_ok_and(|u| gdm_core::net::lan_host(&u));
            let lan = lan_url(&url) && referrer.as_deref().is_some_and(lan_url);
            match app.add_from(&url, name, referrer, creds, lan, start, private) {
                Ok(id) => {
                    lock(&app.handoff_jobs).insert(hid, (id.clone(), std::time::Instant::now()));
                    if s.show_info || !start {
                        lock(&app.pending).push(id.clone());
                        crate::capture(app, &id);
                    }
                    json!({"ok": true, "id": id, "started": start})
                }
                Err(e) => json!({"ok": false, "error": e}),
            }
        }
        Msg::HandoffPost { hid, url, referrer, name, size, mime, cookie, ua, ctype, body, private } => {
            // the same id again (the extension never resends one, but a duplicate on the wire must not send twice)
            if let Some(g) = crate::post::state(&hid) {
                return post_reply(&g);
            }
            let s = lock(&app.settings).clone();
            if !s.catch_enabled || s.catch_skip.iter().any(|p| glob(p, url.split("://").nth(1).unwrap_or(""))) {
                return json!({"ok": false, "error": "not-caught"});
            }
            let full = {
                let mut m = lock(&app.handoff_jobs);
                m.retain(|_, (_, at)| at.elapsed() < std::time::Duration::from_secs(600));
                m.len() >= 1000
            };
            if full || lock(&app.pending).len() >= 200 || !app.handoff_allowed() {
                return json!({"ok": false, "error": "busy"});
            }
            let Ok(body) = gdm_auth::unb64(&body) else { return json!({"ok": false, "error": "rejected"}) };
            if body.len() > gdm_bridge::MAX_FORM {
                return json!({"ok": false, "error": "rejected"});
            }
            let name = name.map(|n| gdm_core::name::with_mime_ext(n, mime.as_deref().unwrap_or("")));
            let lan_url = |s: &str| url::Url::parse(s).is_ok_and(|u| gdm_core::net::lan_host(&u));
            let lan = lan_url(&url) && referrer.as_deref().is_some_and(lan_url);
            let form = crate::post::Form { ctype, body, size, mime };
            match app.post_add(&hid, &url, name, referrer, browser_creds(cookie, ua), lan, form, private) {
                Ok(id) => {
                    lock(&app.handoff_jobs).insert(hid, (id.clone(), std::time::Instant::now()));
                    json!({"ok": true, "id": id, "state": "waiting"})
                }
                Err(e) => json!({"ok": false, "error": e}),
            }
        }
        Msg::PostState { hid } => match crate::post::state(&hid) {
            Some(g) => post_reply(&g),
            None => json!({"ok": false, "error": "unknown"}),
        },
        Msg::Dup { hid } => {
            let id = lock(&app.handoff_jobs).remove(&hid);
            if let Some((id, _)) = id {
                let _ = app.info_cancel(&id).await;
            }
            json!({"ok": true})
        }
        Msg::Cli { cmd, url, dir, name, add_only, silent, quit_after } => {
            crate::cli::serve(app, &cmd, url, dir, name, add_only, silent, quit_after).await
        }
        Msg::Video { page, cookie, referrer, title, ua, private } => {
            crate::media::remember_page(&page, crate::media::Sent { cookie, referrer, title, ua, private });
            // the user pressed "Download video" on the page or a stream in the popup: the quality list opens at once
            // and looks the video up, like IDM's panel; nothing starts before its Download button. The address comes
            // from the page, so one in LAN form (a router, a NAS) or any address that is not public (169.254.169.254
            // too) asks first in a toast that shows it (W-02); the look-up opened by itself gets no private-network
            // exemption either (media_probe auto), so a public-looking name pointed at the LAN is refused
            if url::Url::parse(&page).is_ok_and(|u| !needs_ask(&u)) {
                crate::show_main_nav(app, format!("video:{}{page}", if private { "private:" } else { "" }), true);
            } else {
                app.push_toast("video-link", if private { "private" } else { "" }, &page);
                crate::show_main(app, true);
            }
            json!({"ok": true})
        }
        Msg::Proxy { mode, http, socks, bypass } => {
            // shown, never applied by itself: the popup could be any extension page's click, and a proxy sees every
            // download; the user reads the address in the toast and presses [Use it] (browser_proxy_use)
            let id = format!("bp{}", PROXY_N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1);
            let label = proxy_label(&mode, &http, &socks);
            *lock(&BROWSER_PROXY) = Some((id.clone(), mode, http, socks, bypass));
            app.push_toast("browser-proxy", &id, &label);
            crate::show_main(app, true);
            json!({"ok": true})
        }
        Msg::Links { urls, referrer, cookie, ua, private } => {
            if lock(&app.pending).len() + urls.len() > 600 {
                return json!({"ok": false, "error": "busy"});
            }
            let (mut ids, mut known) = (vec![], 0);
            for (u, creds) in link_creds(urls, cookie, ua) {
                if app.unfinished_from(&u, private).is_some() {
                    known += 1;
                    continue; // already in the list: never put an existing job in Download Info (Cancel would remove it)
                }
                if let Ok(id) = app.add_from(&u, None, referrer.clone(), creds, false, false, private) {
                    ids.push(id);
                }
            }
            lock(&app.pending).extend(ids.iter().cloned());
            crate::show_main(app, true);
            // count = new rows, known = already in the list: a click GDM took neither way goes back to the browser
            json!({"ok": true, "count": ids.len(), "known": known})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// the toast shows the proxy GDM would use, as it is
    #[test]
    fn browser_proxy_label() {
        assert_eq!(proxy_label("manual", "127.0.0.1:8080", ""), "HTTP 127.0.0.1:8080");
        assert_eq!(proxy_label("manual", "", "[::1]:1080"), "SOCKS5 [::1]:1080");
        assert_eq!(proxy_label("manual", "h:1", "s:2"), "HTTP h:1 · SOCKS5 s:2");
        assert_eq!(proxy_label("system", "", ""), "Windows");
    }

    /// W-02: "Download video" from a page opens the quality list by itself only for a public address; a LAN or
    /// any non-public literal (cloud metadata, loopback, mapped v6) asks first in a toast
    #[test]
    fn video_from_browser_asks_for_private_addresses() {
        let ask = |s: &str| needs_ask(&url::Url::parse(s).unwrap());
        for s in [
            "http://169.254.169.254/latest/meta-data/",
            "http://192.168.1.1/v.mp4",
            "http://10.0.0.5/watch",
            "http://127.0.0.1:8080/",
            "http://[::1]/",
            "http://[::ffff:169.254.169.254]/",
            "http://[fe80::1]/",
            "http://nas/v",
            "http://tv.local/v",
            "http://0x7f.1/",
        ] {
            assert!(ask(s), "{s} must ask first");
        }
        for s in ["https://www.youtube.com/watch?v=x", "https://video.example.org/w", "http://93.184.216.34/v"] {
            assert!(!ask(s), "{s} opens by itself");
        }
    }

    /// IDM parity: link-menu links carry the browser session, but the cookie only reaches links of its own origin;
    /// every link (and a caught download) keeps the browser's UA
    #[test]
    fn links_cookie_stays_with_its_origin() {
        let urls = [
            "https://site.example/a.zip",
            "https://cdn.other.example/b.zip",
            "http://site.example/c.zip",
            "https://site.example:8443/d",
            "https://site.example/e",
        ];
        let got = link_creds(urls.iter().map(|s| s.to_string()).collect(), Some("sid=SECRET".into()), Some("Mozilla/5.0 test".into()));
        let has = |i: usize, k: &str| got[i].1.iter().any(|(kk, _)| kk == k);
        assert_eq!((0..5).filter(|&i| has(i, "Cookie")).collect::<Vec<_>>(), vec![0, 4], "same scheme+host+port only: {got:?}");
        assert!((0..5).all(|i| has(i, "User-Agent")));
        assert_eq!(browser_creds(Some(String::new()), Some(" ".into())), vec![], "empty values are dropped");
        assert_eq!(link_creds(vec!["not a url".into(), "https://x.example/".into()], Some("c=1".into()), None)[1].1, vec![], "no origin, no cookie");
    }

    #[test]
    fn c01_exception_glob() {
        assert!(glob("*.reddit.com/compression-dictionary*", "www.reddit.com/compression-dictionary.dat?x=1"));
        assert!(!glob("*.reddit.com/compression-dictionary*", "www.reddit.com/r/rust/a.zip"));
        assert!(glob("*.tonec.com*", "dl.tonec.com/idm.exe"));
        assert!(!glob("example.com*", "evil.example.com/a"));
        assert!(glob("example.com*", "example.com/a"));
    }
}
