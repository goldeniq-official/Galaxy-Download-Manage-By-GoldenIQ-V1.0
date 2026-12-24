// SPDX-License-Identifier: RPL-1.5
//! GDM's own browser for the site grabber (IDM parity): the window a user logs in with ("Enter login and password
//! manually"), and the closed one that runs a page's scripts ("Process Javascript").
//!
//! WebView2 on a thread of its own, in a Win32 window of its own: no Tauri, no IPC, no host objects. Each browser
//! is an empty InPrivate profile in a folder of its own, deleted after. The closed browser has no network: every
//! request is answered by GDM (the page GDM already fetched, else an empty 403), and the network it would use is a
//! closed port (council 2026-12-24: best-effort, two layers). Its links go through the crawler's own rules.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::{w, Interface, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_62 as windows;

/// the closed browser: no proxy bypass for loopback, WebRTC only through the (dead) proxy, no DNS prefetch
const CLOSED_ARGS: &str = "--proxy-server=127.0.0.1:9 --proxy-bypass-list=<-loopback> \
--force-webrtc-ip-handling-policy=disable_non_proxied_udp --dns-prefetch-disable --disable-features=msSmartScreenProtection";
/// the document a page's scripts made, cut in the page (never a bigger answer than this)
const DOM_MAX: usize = 4 << 20;
const DOM: &str = "(() => { const e = document.documentElement; const h = e ? e.outerHTML : ''; \
return h.length > 4194304 ? h.slice(0, 4194304) : h; })()";

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// a window the user logs in with (it browses as a browser does)
    Login,
    /// a closed browser that only runs pages GDM hands it
    Closed,
}

/// a browser login: its cookies for the start page's origin, each with its path, and the browser's User-Agent
pub type Login = (Vec<gdm_core::net::Cookie>, String);

enum Cmd {
    Render(url::Url, String, tokio::sync::oneshot::Sender<Option<String>>),
    Cookies(url::Url, mpsc::Sender<Option<Login>>),
}

/// one browser; dropping it closes its window and deletes its folder
pub struct Browser {
    tx: mpsc::Sender<Cmd>,
    gone: Arc<AtomicBool>,
    /// a page was sent and its answer not taken yet (renderer)
    busy: Arc<AtomicBool>,
}

impl Browser {
    /// starts at once; the window shows when the browser is ready (`first`: the page it opens)
    pub fn open(kind: Kind, first: Option<url::Url>, visible: bool) -> Browser {
        let (tx, rx) = mpsc::channel();
        let gone = Arc::new(AtomicBool::new(false));
        let g = gone.clone();
        let started = std::thread::Builder::new().name("gdm-browser".into()).spawn(move || {
            run(kind, first, visible, rx, &g);
        });
        if started.is_err() {
            gone.store(true, Ordering::SeqCst);
        }
        Browser { tx, gone, busy: Arc::default() }
    }

    /// the window was closed (by the user), or the browser failed
    pub fn gone(&self) -> bool {
        self.gone.load(Ordering::SeqCst)
    }

    /// the Cookie header for `start` (its host's cookies, HttpOnly too) and the browser's User-Agent
    pub fn cookies(&self, start: &url::Url) -> Option<Login> {
        let (t, r) = mpsc::channel();
        self.tx.send(Cmd::Cookies(start.clone(), t)).ok()?;
        r.recv_timeout(Duration::from_secs(20)).ok().flatten()
    }
}

/// the crawler's "Process Javascript" browser: one closed browser, made again after a page it could not finish
pub fn renderer() -> gdm_core::grab::Renderer {
    // busy: a page was sent and its answer not taken yet; one the crawler stopped waiting for leaves it set, and
    // that browser (maybe still stuck in a script) is not given the next page
    let cur: Arc<Mutex<Option<Browser>>> = Arc::default();
    gdm_core::grab::Renderer(Some(Arc::new(move |u: url::Url, html: String| {
        let (t, r) = tokio::sync::oneshot::channel();
        let busy = {
            let mut cur = cur.lock().unwrap_or_else(|e| e.into_inner());
            let b = match cur.take() {
                Some(b) if !b.gone() && !b.busy.load(Ordering::SeqCst) => cur.insert(b),
                _ => cur.insert(Browser::open(Kind::Closed, None, false)),
            };
            b.busy.store(true, Ordering::SeqCst);
            let _ = b.tx.send(Cmd::Render(u, html, t));
            b.busy.clone()
        };
        Box::pin(async move {
            let got = r.await.ok().flatten();
            busy.store(false, Ordering::SeqCst);
            got
        })
    })))
}

/// a cookie of the browser goes to `host` as the browser would send it to the start page's origin: a host-only
/// cookie to its own host, a domain cookie to its domain and below; Secure ones over https only; none expired
/// (`expires` < 0: for this session). Paths are not kept apart (RFC 6265 §8.5: not a security boundary).
pub fn cookie_ok(host: &str, https: bool, domain: &str, secure: bool, expires: f64, now: f64) -> bool {
    let host = host.to_ascii_lowercase();
    let d = domain.to_ascii_lowercase();
    let fits = match d.strip_prefix('.') {
        Some(d) => !d.is_empty() && (host == d || host.ends_with(&format!(".{d}"))),
        None => host == d,
    };
    fits && (https || !secure) && (expires < 0.0 || expires > now)
}

// ---------------------------------------------------------------- the browser's own thread

thread_local! {
    static VIEW: RefCell<Option<ICoreWebView2Controller>> = const { RefCell::new(None) };
    static CLOSED: Cell<bool> = const { Cell::new(false) };
}

#[derive(Default)]
struct State {
    /// the page GDM serves for the one navigation it allows (closed browser)
    pending: Option<(url::Url, Vec<u8>)>,
    allow: Option<url::Url>,
    /// the navigation GDM allowed: only its end counts (a page's own navigation, cancelled, ends too)
    nav: Option<u64>,
    loaded: Option<bool>,
    failed: bool,
}

struct View {
    hwnd: HWND,
    controller: ICoreWebView2Controller,
    core: ICoreWebView2,
    st: Rc<RefCell<State>>,
}

fn folder() -> std::path::PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let top = std::env::temp_dir().join("gdm-grab-web");
    let me = format!("{}-", std::process::id());
    // folders of an earlier run (that ended before it could delete them) go now
    if let Ok(rd) = std::fs::read_dir(&top) {
        for e in rd.flatten() {
            if !e.file_name().to_string_lossy().starts_with(&me) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    top.join(format!("{me}{}", N.fetch_add(1, Ordering::SeqCst)))
}

fn run(kind: Kind, first: Option<url::Url>, visible: bool, rx: mpsc::Receiver<Cmd>, gone: &AtomicBool) {
    let dir = folder();
    let made = unsafe { make(kind, visible, &dir) };
    if let Ok(v) = &made {
        if let Some(u) = first {
            unsafe {
                let _ = v.core.Navigate(&HSTRING::from(u.as_str()));
            }
        }
        loop {
            pump(Instant::now() + Duration::from_millis(50));
            if CLOSED.with(Cell::get) || v.st.borrow().failed {
                break;
            }
            match rx.try_recv() {
                Ok(Cmd::Render(u, html, reply)) => {
                    let out = unsafe { render(v, u, html) };
                    let broken = out.is_none();
                    if broken {
                        // marked before the crawler hears of it: its next page goes to a new browser, never this one
                        gone.store(true, Ordering::SeqCst);
                    }
                    let _ = reply.send(out);
                    if broken {
                        break;
                    }
                }
                Ok(Cmd::Cookies(u, reply)) => {
                    let _ = reply.send(unsafe { cookies(v, &u) });
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
    }
    // no more work from here (a new browser takes the next page), only the closing
    gone.store(true, Ordering::SeqCst);
    drop(rx);
    if let Ok(v) = made {
        VIEW.with(|x| x.borrow_mut().take());
        unsafe {
            let _ = v.controller.Close();
            let _ = DestroyWindow(v.hwnd);
        }
        drop(v);
    }
    // the browser's processes let go of the folder a moment after
    let until = Instant::now() + Duration::from_secs(10);
    while dir.exists() && std::fs::remove_dir_all(&dir).is_err() && Instant::now() < until {
        pump(Instant::now() + Duration::from_millis(200));
    }
}

/// window messages until `until` (WebView2 answers through them)
fn pump(until: Instant) {
    loop {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        unsafe {
            MsgWaitForMultipleObjects(None, false, left.as_millis().min(20) as u32, QS_ALLINPUT);
        }
    }
}

fn wait<T>(rx: &mpsc::Receiver<T>, until: Instant) -> Option<T> {
    loop {
        if let Ok(v) = rx.try_recv() {
            return Some(v);
        }
        if Instant::now() >= until || CLOSED.with(Cell::get) {
            return None;
        }
        pump(Instant::now() + Duration::from_millis(10));
    }
}

extern "system" fn wndproc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        WM_SIZE => {
            VIEW.with(|v| {
                if let Ok(v) = v.try_borrow() {
                    if let Some(c) = v.as_ref() {
                        let mut r = RECT::default();
                        unsafe {
                            let _ = GetClientRect(h, &mut r);
                            let _ = c.SetBounds(r);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            CLOSED.with(|c| c.set(true)); // the thread closes the browser and its window
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(h, m, wp, lp) },
    }
}

fn take(p: PWSTR) -> String {
    take_pwstr(p)
}

unsafe fn make(kind: Kind, visible: bool, dir: &std::path::Path) -> windows::core::Result<View> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let inst = GetModuleHandleW(None)?;
        let class = w!("GDMGrabBrowser");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: inst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&wc); // 0 when it is already there: fine
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("Galaxy Download Manager"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1024,
            768,
            None,
            None,
            Some(inst.into()),
            None,
        )?;
        let fail = |e: webview2_com::Error| windows::core::Error::new(windows::core::HRESULT(-1), format!("{e:?}"));

        let options = CoreWebView2EnvironmentOptions::default();
        if kind == Kind::Closed {
            options.set_additional_browser_arguments(CLOSED_ARGS.to_string());
        }
        let options: ICoreWebView2EnvironmentOptions = options.into();
        let folder = HSTRING::from(dir.as_os_str());
        let (tx, rx) = mpsc::channel();
        CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
            Box::new(move |h| {
                CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &folder, &options, &h).map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |e, env| {
                e?;
                let _ = tx.send(env);
                Ok(())
            }),
        )
        .map_err(fail)?;
        let env = rx.recv().ok().flatten().ok_or_else(|| windows::core::Error::from_hresult(windows::core::HRESULT(-1)))?;

        let env10: ICoreWebView2Environment10 = env.cast()?;
        let copts = env10.CreateCoreWebView2ControllerOptions()?;
        copts.SetIsInPrivateModeEnabled(true)?;
        let (tx, rx) = mpsc::channel();
        CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
            Box::new(move |h| env10.CreateCoreWebView2ControllerWithOptions(hwnd, &copts, &h).map_err(webview2_com::Error::WindowsError)),
            Box::new(move |e, c| {
                e?;
                let _ = tx.send(c);
                Ok(())
            }),
        )
        .map_err(fail)?;
        let controller = rx.recv().ok().flatten().ok_or_else(|| windows::core::Error::from_hresult(windows::core::HRESULT(-1)))?;
        let mut r = RECT::default();
        let _ = GetClientRect(hwnd, &mut r);
        controller.SetBounds(r)?;
        controller.SetIsVisible(true)?;
        VIEW.with(|v| *v.borrow_mut() = Some(controller.clone()));
        let core = controller.CoreWebView2()?;

        let s = core.Settings()?;
        s.SetAreDevToolsEnabled(false)?;
        s.SetIsWebMessageEnabled(false)?;
        s.SetAreHostObjectsAllowed(false)?;
        if kind == Kind::Closed {
            s.SetAreDefaultScriptDialogsEnabled(false)?; // alert() and the like answer at once, nobody waits
            s.SetAreDefaultContextMenusEnabled(false)?;
        }
        if let Ok(s4) = s.cast::<ICoreWebView2Settings4>() {
            let _ = s4.SetIsPasswordAutosaveEnabled(false);
            let _ = s4.SetIsGeneralAutofillEnabled(false);
        }

        let st: Rc<RefCell<State>> = Rc::default();
        let mut token = 0i64;
        // never another window: a login page's new window opens in this one, a closed page's nowhere
        let c2 = core.clone();
        core.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(move |_, a| {
                if let Some(a) = a {
                    a.SetHandled(true)?;
                    if kind == Kind::Login {
                        let mut p = PWSTR::null();
                        a.Uri(&mut p)?;
                        let u = take(p);
                        if url::Url::parse(&u).is_ok_and(|u| matches!(u.scheme(), "http" | "https")) {
                            let _ = c2.Navigate(&HSTRING::from(u));
                        }
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        // nothing is downloaded, no permission given, no other program started, no certificate error passed
        core.cast::<ICoreWebView2_4>()?.add_DownloadStarting(
            &DownloadStartingEventHandler::create(Box::new(|_, a| {
                if let Some(a) = a {
                    a.SetCancel(true)?;
                    a.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        core.add_PermissionRequested(
            &PermissionRequestedEventHandler::create(Box::new(|_, a| {
                if let Some(a) = a {
                    a.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        core.cast::<ICoreWebView2_18>()?.add_LaunchingExternalUriScheme(
            &LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, a| {
                if let Some(a) = a {
                    a.SetCancel(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        core.cast::<ICoreWebView2_14>()?.add_ServerCertificateErrorDetected(
            &ServerCertificateErrorDetectedEventHandler::create(Box::new(|_, a| {
                if let Some(a) = a {
                    a.SetAction(COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_CANCEL)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        // web pages only; the closed browser goes only where GDM sends it, once
        let s2 = st.clone();
        core.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, a| {
                if let Some(a) = a {
                    let mut p = PWSTR::null();
                    a.Uri(&mut p)?;
                    let u = url::Url::parse(&take(p)).ok();
                    let ok = match kind {
                        Kind::Login => u.as_ref().is_some_and(|u| matches!(u.scheme(), "http" | "https") || u.as_str() == "about:blank"),
                        // only the address GDM sends it to, once (another navigation does not use it up)
                        Kind::Closed => {
                            let mut s = s2.borrow_mut();
                            let mine = u.is_some() && s.allow == u;
                            if mine {
                                s.allow = None;
                            }
                            mine
                        }
                    };
                    if !ok {
                        a.SetCancel(true)?;
                    } else if kind == Kind::Closed {
                        let mut id = 0u64;
                        a.NavigationId(&mut id)?;
                        s2.borrow_mut().nav = Some(id);
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        let s3 = st.clone();
        core.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, a| {
                let (mut ok, mut id) = (windows::core::BOOL(0), 0u64);
                if let Some(a) = a {
                    a.IsSuccess(&mut ok)?;
                    a.NavigationId(&mut id)?;
                }
                let mut s = s3.borrow_mut();
                if kind == Kind::Login || s.nav == Some(id) {
                    s.loaded = Some(ok.as_bool());
                }
                Ok(())
            })),
            &mut token,
        )?;
        let s4 = st.clone();
        core.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, _| {
                s4.borrow_mut().failed = true;
                Ok(())
            })),
            &mut token,
        )?;
        match kind {
            Kind::Login => {
                // the address the user is on, where the page cannot draw over it: the window's title
                core.add_SourceChanged(
                    &SourceChangedEventHandler::create(Box::new(move |c, _| {
                        if let Some(c) = c {
                            let mut p = PWSTR::null();
                            c.Source(&mut p)?;
                            let host = url::Url::parse(&take(p)).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
                            let _ = SetWindowTextW(hwnd, &HSTRING::from(format!("{host} - Galaxy Download Manager")));
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            Kind::Closed => {
                // every request of every kind (workers included) is answered here: the page GDM fetched, else 403
                core.cast::<ICoreWebView2_22>()?.AddWebResourceRequestedFilterWithRequestSourceKinds(
                    w!("*"),
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                )?;
                let (s5, e2) = (st.clone(), env.clone());
                core.add_WebResourceRequested(
                    &WebResourceRequestedEventHandler::create(Box::new(move |_, a| {
                        let Some(a) = a else { return Ok(()) };
                        let req = a.Request()?;
                        let (mut p, mut m) = (PWSTR::null(), PWSTR::null());
                        req.Uri(&mut p)?;
                        req.Method(&mut m)?;
                        let mut ctx = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
                        a.ResourceContext(&mut ctx)?;
                        let (u, m) = (url::Url::parse(&take(p)).ok(), take(m));
                        let page = {
                            let mut s = s5.borrow_mut();
                            let mine = ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT
                                && m.eq_ignore_ascii_case("GET")
                                && s.pending.as_ref().is_some_and(|(pu, _)| Some(pu) == u.as_ref());
                            if mine {
                                s.pending.take().map(|(_, b)| b)
                            } else {
                                None
                            }
                        };
                        let resp = match page {
                            Some(b) => {
                                let stream = SHCreateMemStream(Some(&b));
                                e2.CreateWebResourceResponse(stream.as_ref(), 200, w!("OK"), w!("Content-Type: text/html; charset=utf-8"))?
                            }
                            None => e2.CreateWebResourceResponse(None, 403, w!("Forbidden"), w!(""))?,
                        };
                        a.SetResponse(&resp)?;
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
        }
        if visible {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
        Ok(View { hwnd, controller, core, st })
    }
}

/// one page: GDM's copy is served for its own address, its scripts run for half a second after it loaded (five
/// seconds at most), then the document they made is read
unsafe fn render(v: &View, mut u: url::Url, html: String) -> Option<String> {
    u.set_fragment(None); // a request never carries one: the page would not be found
    unsafe {
        {
            let mut s = v.st.borrow_mut();
            s.pending = Some((u.clone(), html.into_bytes()));
            s.allow = Some(u.clone());
            s.nav = None;
            s.loaded = None;
        }
        v.core.Navigate(&HSTRING::from(u.as_str())).ok()?;
        let until = Instant::now() + Duration::from_secs(5);
        while v.st.borrow().loaded.is_none() && Instant::now() < until && !v.st.borrow().failed {
            pump(Instant::now() + Duration::from_millis(20));
        }
        if v.st.borrow().loaded != Some(true) {
            return None;
        }
        pump(Instant::now() + Duration::from_millis(500));
        let (tx, rx) = mpsc::channel();
        v.core
            .ExecuteScript(
                &HSTRING::from(DOM),
                &ExecuteScriptCompletedHandler::create(Box::new(move |e, json| {
                    let _ = tx.send(e.ok().map(|_| json));
                    Ok(())
                })),
            )
            .ok()?;
        let json = wait(&rx, Instant::now() + Duration::from_secs(3)).flatten()?;
        if json.len() > DOM_MAX * 6 + 2 {
            return None;
        }
        serde_json::from_str::<String>(&json).ok()
    }
}

unsafe fn cookies(v: &View, start: &url::Url) -> Option<Login> {
    unsafe {
        let cm = v.core.cast::<ICoreWebView2_2>().ok()?.CookieManager().ok()?;
        let (tx, rx) = mpsc::channel();
        // every cookie of this (empty, private) profile: the login's own; filtered below to the start page's host
        cm.GetCookies(
            w!(""),
            &GetCookiesCompletedHandler::create(Box::new(move |e, list| {
                let _ = tx.send(e.ok().and(list));
                Ok(())
            })),
        )
        .ok()?;
        let list = wait(&rx, Instant::now() + Duration::from_secs(10)).flatten()?;
        let host = start.host_str()?;
        let https = start.scheme() == "https";
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        let mut n = 0u32;
        list.Count(&mut n).ok()?;
        let mut out: Vec<gdm_core::net::Cookie> = vec![];
        for i in 0..n {
            let Ok(c) = list.GetValueAtIndex(i) else { continue };
            let s = |f: &dyn Fn(*mut PWSTR) -> windows::core::Result<()>| {
                let mut p = PWSTR::null();
                f(&mut p).ok().map(|_| take(p))
            };
            let (name, value, domain, path) = (s(&|p| c.Name(p)), s(&|p| c.Value(p)), s(&|p| c.Domain(p)), s(&|p| c.Path(p)));
            let (mut secure, mut session, mut expires) = (windows::core::BOOL(0), windows::core::BOOL(0), 0f64);
            // what decides where a cookie goes must be read, or the cookie is left out (never sent by mistake)
            let (Some(name), Some(value), Some(domain), Some(path), true, true, true) =
                (name, value, domain, path, c.IsSecure(&mut secure).is_ok(), c.IsSession(&mut session).is_ok(), c.Expires(&mut expires).is_ok())
            else {
                continue;
            };
            let expires = if session.as_bool() { -1.0 } else { expires };
            // a header value is visible ASCII: anything else would make the whole request (or Add) fail
            let plain = |t: &str, extra: &[char]| t.bytes().all(|b| (0x20..0x7f).contains(&b)) && !t.contains(extra);
            if cookie_ok(host, https, &domain, secure.as_bool(), expires, now)
                && !name.is_empty()
                && plain(&name, &['=', ';', ' '])
                && plain(&value, &[';'])
                && plain(&path, &[';'])
            {
                out.push(gdm_core::net::Cookie { name, value, path });
            }
        }
        // the whole header: "name=value" each, "; " between
        if out.iter().map(|c| c.name.len() + c.value.len() + 3).sum::<usize>() > 32 * 1024 + 2 {
            return None;
        }
        let s2: ICoreWebView2Settings2 = v.core.Settings().ok()?.cast().ok()?;
        let mut ua = PWSTR::null();
        s2.UserAgent(&mut ua).ok()?;
        Some((out, take(ua)))
    }
}

#[cfg(test)]
mod tests {
    use super::cookie_ok;

    #[test]
    fn a_browser_cookie_goes_where_the_browser_would_send_it() {
        let now = 1_000.0;
        assert!(cookie_ok("www.e.com", true, "www.e.com", true, -1.0, now), "host-only, its own host");
        assert!(!cookie_ok("e.com", true, "www.e.com", false, -1.0, now), "host-only: not its parent");
        assert!(!cookie_ok("a.www.e.com", true, "www.e.com", false, -1.0, now), "host-only: not below");
        assert!(cookie_ok("www.e.com", true, ".e.com", false, -1.0, now), "domain cookie: below");
        assert!(cookie_ok("e.com", true, ".e.com", false, -1.0, now), "domain cookie: itself");
        assert!(!cookie_ok("evil-e.com", true, ".e.com", false, -1.0, now), "a name that only ends the same");
        assert!(!cookie_ok("idp.other.com", true, ".e.com", false, -1.0, now), "another site (the login's provider)");
        assert!(!cookie_ok("e.com", false, "e.com", true, -1.0, now), "Secure: never over http");
        assert!(!cookie_ok("e.com", true, "e.com", false, 999.0, now), "expired");
        assert!(cookie_ok("e.com", true, "e.com", false, 2_000.0, now));
        assert!(!cookie_ok("e.com", true, ".", false, -1.0, now));
    }
}
