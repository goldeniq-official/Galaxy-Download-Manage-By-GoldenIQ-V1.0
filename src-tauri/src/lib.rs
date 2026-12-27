// SPDX-License-Identifier: RPL-1.5
//! gdm.exe: Tauri v2 shell around gdm-core (ADR-1, one process). Plugins: updater, single-instance,
//! notification, autostart, window-state only; no shell/fs/http/opener (X-02). Every command takes job IDs or
//! plain values, never paths, URLs to open or command lines (X-01).
pub mod app;
#[cfg(windows)]
pub mod browser;
pub mod cli;
pub mod clip;
pub mod components;
pub mod creds;
pub mod droptarget;
pub mod ftp;
pub mod grabproj;
pub mod hook;
pub mod import;
pub mod live;
pub mod media;
pub mod offline;
pub mod os;
pub mod pipe;
pub mod popup;
pub mod post;
pub mod proxy;
pub mod queue;
pub mod quota;
pub mod refresh;
pub mod update;

use app::{lock, App, RowView, Settings};
use gdm_core::store::ListQ;
use gdm_core::Unverified;
use serde::Serialize;
use serde_json::Value;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, State};

static HANDLE: OnceLock<AppHandle> = OnceLock::new();
static UPDATE: Mutex<update::Status> =
    Mutex::new(update::Status { state: update::State::Idle, version: None, security: false, notes_km: None, notes_en: None, error: None });
#[cfg(not(feature = "store"))]
static STAGED: Mutex<Option<(tauri_plugin_updater::Update, Vec<u8>)>> = Mutex::new(None);

type R<T> = Result<T, String>;
type A<'a> = State<'a, Arc<App>>;

/// A window bigger than the screen's work area shrinks to fit and moves fully onto it; one that fits stays where
/// it is (None). Physical pixels: (x, y, w, h) of the window and of the work area.
fn fit_rect(win: (i32, i32, u32, u32), area: (i32, i32, u32, u32)) -> Option<(i32, i32, u32, u32)> {
    let (ax, ay, aw, ah) = area;
    let (w, h) = (win.2.min(aw), win.3.min(ah));
    let x = win.0.clamp(ax, ax + (aw - w) as i32);
    let y = win.1.clamp(ay, ay + (ah - h) as i32);
    ((x, y, w, h) != win).then_some((x, y, w, h))
}

/// 1100x700 does not fit a 1920x1080 laptop at 150% (1280x720 minus the taskbar) or 1366x768 at 125%: the window
/// ran off the bottom and the first-run wizard's buttons could not be reached (Windows Sandbox, 2026-11-14)
fn fit_to_screen(w: &tauri::WebviewWindow) {
    if w.is_minimized().unwrap_or(false) || w.is_maximized().unwrap_or(false) {
        return;
    }
    let Some(m) = w.current_monitor().ok().flatten().or_else(|| w.primary_monitor().ok().flatten()) else { return };
    let (Ok(p), Ok(s)) = (w.outer_position(), w.outer_size()) else { return };
    let a = m.work_area();
    if let Some((x, y, nw, nh)) = fit_rect((p.x, p.y, s.width, s.height), (a.position.x, a.position.y, a.size.width, a.size.height)) {
        // set_size is the inner size: take the frame off, or the window still runs a few pixels past the taskbar
        if (nw, nh) != (s.width, s.height) {
            let i = w.inner_size().unwrap_or(s);
            let (fw, fh) = (s.width.saturating_sub(i.width), s.height.saturating_sub(i.height));
            let _ = w.set_size(tauri::PhysicalSize::new(nw.saturating_sub(fw), nh.saturating_sub(fh)));
        }
        let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
    }
}

/// what the pipe asked for before the windows existed (the pipe opens before Tauri starts): replayed at the
/// end of setup. Some = still starting.
enum Early {
    Main,
    Capture(String),
}
static EARLY: Mutex<Option<Vec<Early>>> = Mutex::new(Some(Vec::new()));
/// one-shot request for the main window, read by its next tick: "add", "settings", "job:<id>" or "video:<page>"
static NAV: Mutex<Option<String>> = Mutex::new(None);

fn too_early(r: Early) -> Option<Early> {
    match lock(&EARLY).as_mut() {
        Some(q) => {
            q.push(r);
            None
        }
        None => Some(r),
    }
}

pub(crate) fn show_main_nav(app: &Arc<App>, nav: String, from_browser: bool) {
    *lock(&NAV) = Some(nav);
    show_main(app, from_browser);
}

/// a single caught or pasted download: its own small window (A); all four busy => the main window's
/// Download Info, as before
pub fn capture(app: &Arc<App>, id: &str) {
    if too_early(Early::Capture(id.to_string())).is_none() {
        return;
    }
    if !HANDLE.get().is_some_and(|h| popup::open_focused(h, id)) {
        show_main(app, true);
    }
}

pub fn show_main(_app: &Arc<App>, from_browser: bool) {
    if too_early(Early::Main).is_none() {
        return;
    }
    if let Some(w) = HANDLE.get().and_then(|h| h.get_webview_window("main")) {
        let _ = w.show();
        let _ = w.unminimize();
        fit_to_screen(&w); // after unminimize: a minimized window reports its parking place, not its size
        if from_browser {
            // come over the browser once (C-03), without staying on top
            let _ = w.set_always_on_top(true);
            let _ = w.set_always_on_top(false);
        }
        let _ = w.set_focus();
    }
}

#[derive(Serialize)]
struct Page {
    rev: u64,
    /// the number of rows in this view; only when asked (`count`)
    total: Option<u64>,
    rows: Vec<RowView>,
}

/// one window of the list (docs/v2/scale.md): the window never holds the whole list. async: it runs off the
/// main thread, on the read-only connection
#[tauri::command]
async fn list_page(app: A<'_>, lq: ListQ, offset: usize, limit: usize, count: bool) -> R<Page> {
    let _ = app.fill_cats(2000); // new rows get their smart folder before the view filters by it
    let rev = app.rev.load(std::sync::atomic::Ordering::Relaxed); // after the fill: never older than the rows
    let rows = app.with_ui(|s| s.page(&lq, offset, limit.min(1000)))?;
    let total = if count { Some(app.count(&lq)?) } else { None };
    Ok(Page { rev, total, rows: app.view_rows(rows) })
}

#[tauri::command]
async fn list_counts(app: A<'_>) -> R<gdm_core::store::Counts> {
    let _ = app.fill_cats(2000);
    app.counts()
}

/// ids for a Shift+click range (at most 100 000, like queue_put)
#[tauri::command]
async fn list_ids(app: A<'_>, lq: ListQ, offset: usize, limit: usize) -> R<Vec<String>> {
    Ok(app.with_ui(|s| s.ids(&lq, offset, limit.min(100_000) as i64))?.into_iter().map(|(id, _)| id).collect())
}

/// rows by id: a download window's own job, a dialog's job, a queue's file names
#[tauri::command]
async fn rows_get(app: A<'_>, w: tauri::WebviewWindow, ids: Vec<String>) -> R<Vec<RowView>> {
    if ids.len() > 1000 {
        return Err("too-many".into());
    }
    for id in &ids {
        own(&w, id)?;
    }
    app.rows_by_id(&ids)
}

/// Delete / Delete with file / Resume / Pause / Add to queue on a selection, in the background: answers at once
/// with the number of rows it applies to. Finished rows leave the list in batched transactions; an unfinished
/// row with downloaded parts is removed only after one confirmation for all of them
#[tauri::command]
async fn bulk(app: A<'_>, sel: app::Sel, action: String, queue: Option<String>) -> R<usize> {
    let rows = app.sel_ids(&sel)?;
    let n = rows.len();
    let app = app.inner().clone();
    let done = |s: &str| s == "complete" || s == "unprotected";
    match action.as_str() {
        "remove" | "removeFile" => {
            let file = action == "removeFile";
            let (fin, open): (Vec<_>, Vec<_>) = rows.into_iter().partition(|(_, s)| done(s) && !file);
            let parts: u64 = open.iter().filter(|(_, s)| !done(s)).filter_map(|(id, _)| app.engine.job(id).ok()).map(|j| j.done).sum();
            if parts > 0 {
                let mb = format!("{:.1} MB", parts as f64 / 1e6);
                let k = open.iter().filter(|(_, s)| !done(s)).count();
                let text = if lock(&app.settings).lang != "en" {
                    format!("លុបការទាញយក {k} ចេញពីបញ្ជី?\n\nផ្នែកដែលបានទាញរួច ({mb}) នឹងត្រូវលុបចោល។")
                } else {
                    format!("Remove {k} downloads from the list?\n\nThe parts already downloaded ({mb}) will be deleted.")
                };
                if !tauri::async_runtime::spawn_blocking(move || os::confirm("Galaxy Download Manager", &text)).await.unwrap_or(false) {
                    return Ok(0);
                }
            }
            tauri::async_runtime::spawn(async move {
                let ids: Vec<String> = fin.into_iter().map(|(id, _)| id).collect();
                let a = app.clone();
                let _ = tauri::async_runtime::spawn_blocking(move || a.forget_finished(&ids)).await;
                for (id, s) in open {
                    let _ = app.remove(&id, file && done(&s)).await;
                }
            });
        }
        "start" => {
            for (id, s) in rows {
                if !done(&s) && !app.is_running(&id) {
                    app.start(&id, Unverified::Ask);
                }
            }
        }
        "pause" => {
            let running: std::collections::HashSet<String> = rows.into_iter().map(|(id, _)| id).filter(|id| app.is_running(id)).collect();
            for id in running {
                app.pause_user(&id).await;
            }
        }
        "queue" => {
            let ids: Vec<String> = rows.into_iter().map(|(id, _)| id).collect();
            tauri::async_runtime::spawn_blocking(move || -> R<()> {
                for chunk in ids.chunks(5000) {
                    app.queue_put(chunk, queue.as_deref())?;
                }
                Ok(())
            })
            .await
            .map_err(|e| e.to_string())??;
        }
        _ => return Err("bad-action".into()),
    }
    Ok(n)
}

#[derive(Serialize)]
struct Tick {
    rev: u64,
    live: Vec<app::LiveView>,
    pending: Vec<RowView>,
    toasts: Vec<app::Toast>,
    update: update::Status,
    banner: Option<String>,
    store_build: bool,
    /// jobs shown in a small window: the main window does not open Download Info for them
    popups: Vec<String>,
    /// the "when done" countdown that runs now, a queue's or a download's ("job"): the banner shows this and nothing
    /// else, so it can never be gone from the screen while the PC still counts
    countdown: Option<queue::Counting>,
    /// a download window (dl-*) only: the job its slot holds now. Every tick carries it, so the window that is
    /// kept hidden between downloads (dl-0) fills as soon as it is given a job: being shown fires no event in it
    job: Option<String>,
    /// main window only, once: "add" | "settings" | "job:<id>"
    nav: Option<String>,
    /// main window only, once: links dropped on the drop target (it adds them like a drop on itself)
    dropped: Vec<String>,
}

#[tauri::command]
fn tick(app: A, w: tauri::WebviewWindow, toast_after: u64) -> R<Tick> {
    popup::gc(w.app_handle(), &app);
    let nav = if w.label() == "main" { lock(&NAV).take() } else { None };
    let dropped = if w.label() == "main" { droptarget::drain() } else { vec![] };
    let pend = lock(&app.pending).clone();
    let pending = if pend.is_empty() { vec![] } else { app.rows_by_id(&pend)? };
    Ok(Tick {
        rev: app.rev.load(std::sync::atomic::Ordering::Relaxed),
        live: app.live(),
        pending,
        toasts: app.toasts_after(toast_after),
        update: lock(&UPDATE).clone(),
        banner: lock(&app.banner)
            .clone()
            .or_else(|| (app.check.load(std::sync::atomic::Ordering::Relaxed) == gdm_core::store::CHECK_FAILED).then(|| "damaged".to_string())),
        store_build: cfg!(feature = "store"),
        popups: popup::jobs(),
        countdown: app.counting(),
        job: popup::job_of(w.label()),
        nav,
        dropped,
    })
}

/// commands from a download window (dl-*) act only on that window's own job (defence in depth)
fn own(w: &tauri::WebviewWindow, id: &str) -> R<()> {
    if popup::may_act(w.label(), id) {
        Ok(())
    } else {
        Err("not-this-window".into())
    }
}

#[tauri::command]
fn popup_close(w: tauri::WebviewWindow, id: Option<String>) {
    popup::release(w.app_handle(), w.label(), id.as_deref());
}

/// the drop target's only command: links dropped on it (none: a double-click) go to the main window, which shows
#[tauri::command]
fn drop_links(app: A, w: tauri::WebviewWindow, urls: Vec<String>) -> R<usize> {
    if w.label() != droptarget::LABEL {
        return Err("not the drop target".into());
    }
    let n = droptarget::take(urls);
    show_main(&app, true);
    Ok(n)
}

#[tauri::command]
fn show_main_job(app: A, id: String) -> R<()> {
    app.engine.job(&id).map_err(|e| e.code())?;
    show_main_nav(app.inner(), format!("job:{id}"), false);
    Ok(())
}

/// async: a window is built off the main thread (a sync command runs on it and would wait for itself)
#[tauri::command]
async fn popup_open(app: A<'_>, h: AppHandle, id: String) -> R<()> {
    app.engine.job(&id).map_err(|e| e.code())?;
    if popup::open_focused(&h, &id) {
        Ok(())
    } else {
        Err("busy".into())
    }
}

/// the folder for this one job, from the native picker; info_confirm takes it back as `dir`
#[tauri::command]
async fn pick_job_dir(app: A<'_>, w: tauri::WebviewWindow, id: String) -> R<Option<String>> {
    own(&w, &id)?;
    let j = app.engine.job(&id).map_err(|e| e.code())?;
    let Some(p) = os::pick_folder(&j.dir) else { return Ok(None) };
    let p = cli::safe_dir(&p.display().to_string())?;
    lock(&app.picked).insert(id, p.clone());
    Ok(Some(p.display().to_string()))
}

/// IDM "Preview" of a zip in the download window: its file names, read from the end of the file
#[tauri::command]
async fn zip_list(app: A<'_>, w: tauri::WebviewWindow, id: String) -> R<Vec<gdm_core::zipls::Entry>> {
    own(&w, &id)?;
    app.engine.zip_list(&id).await.map_err(|e| match e {
        gdm_core::Fail::Io(m) if matches!(m.as_str(), "not-zip" | "too-big" | "no-range" | "bad-range") => m,
        gdm_core::Fail::Http(200) => "no-range".into(), // the server ignored Range: the whole file
        e => e.code(),
    })
}

#[tauri::command]
fn settings_get(app: A) -> Settings {
    lock(&app.settings).clone()
}

/// merge a partial settings object; fields that hold paths or updater state cannot be set from the UI
// async (like popup_open): a sync command runs on the main thread, and building a window there (the drop
// target, a download window) deadlocks on Windows; a file dialog there froze every window and the pipe
#[tauri::command]
async fn settings_set(app: A<'_>, patch: Value) -> R<Settings> {
    // merge reads the settings and apply writes them: two saves at once (async, no longer one after another on
    // the main thread) would each drop the other's change
    let g = lock(&SETTINGS_WRITE);
    let s = app.merge_settings(patch)?;
    let r = apply_settings(app.inner(), s);
    drop(g);
    // every window reads settings again on a rev change: a download window kept the categories and queues it
    // read when it was made, and its "Always put .x in" wrote that old list back over newer Smart Folder edits
    app.bump();
    r
}

/// [Use it] on the "browser's proxy" toast: GDM's proxy becomes what that toast showed (the same id, else
/// "expired"). The proxy login (auth, user, auth_host) stays as it is: it still goes to its own proxy only.
#[tauri::command]
async fn browser_proxy_use(app: A<'_>, id: String) -> R<Settings> {
    let Some((_, mode, http, socks, bypass)) = lock(&pipe::BROWSER_PROXY).take_if(|p| p.0 == id) else {
        return Err("expired".into());
    };
    let mut proxy = serde_json::to_value(&lock(&app.settings).proxy).map_err(|e| e.to_string())?;
    proxy["mode"] = mode.into();
    if proxy["mode"] == "manual" {
        proxy["http"] = http.into();
        proxy["socks"] = socks.into();
        proxy["bypass"] = bypass.into();
    }
    settings_set(app, serde_json::json!({ "proxy": proxy })).await
}

/// held from reading the settings to storing the new ones (settings_set, a restored backup)
static SETTINGS_WRITE: Mutex<()> = Mutex::new(());

fn apply_settings(app: &Arc<App>, s: Settings) -> R<Settings> {
    let autostart = s.autostart;
    // the Run entry is written only when the switch changes: rewriting it on every save (a theme change) undid
    // the user's "Disable" in Task Manager's Startup tab
    let old = std::mem::replace(&mut *lock(&app.settings), s.clone());
    let was = old.autostart;
    app.save_settings()?;
    app.apply_limit();
    // a debug build never rewrites the installed GDM's wake tasks or Run entry (they point at gdm.exe). Only the
    // tasks that changed: running schtasks.exe for every queue on every save flashed a console per queue on
    // every click (owner, 2026-12-14)
    os::sync_wake_tasks(&old.queues, &s.queues);
    if old.queues.iter().any(|q| !s.queues.iter().any(|n| n.id == q.id)) {
        grabproj::forget_queues(app, &s.queues.iter().map(|q| q.id.clone()).collect::<Vec<_>>());
    }
    if old.proxy.auth == "basic" && s.proxy.auth != "basic" {
        creds::delete("proxy"); // proxy login "None": the saved password goes too
    }
    if let Some(h) = HANDLE.get() {
        #[cfg(unix)]
        use tauri_plugin_autostart::ManagerExt;
        let mut failed = None;
        if !cfg!(debug_assertions) && autostart != was {
            #[cfg(windows)]
            let r = os::set_autostart(autostart);
            #[cfg(unix)]
            let r = {
                let al = h.autolaunch();
                if autostart { al.enable() } else { al.disable() }.map_err(|e| e.to_string())
            };
            // the switch must say what Windows does: on failure it goes back and the user is told
            if let Err(e) = r {
                lock(&app.settings).autostart = was;
                app.save_settings()?;
                failed = Some(format!("autostart: {e}"));
            }
        }
        let _ = rebuild_tray(h, app);
        droptarget::sync(h, app);
        if let Some(e) = failed {
            return Err(e);
        }
    }
    Ok(lock(&app.settings).clone())
}

#[derive(Serialize)]
struct QueueView {
    def: queue::Queue,
    state: queue::QState,
    /// the first QUEUE_IDS jobs in queue order; `n` = all of them
    jobs: Vec<String>,
    n: u64,
    hook: Option<hook::Hook>,
}

/// queue_list is polled every 2 s: a queue of a million files sends its count and its first ids only
const QUEUE_IDS: i64 = 1000;

#[tauri::command]
fn queue_list(app: A) -> Vec<QueueView> {
    let st = app.queue_states();
    let hooks = lock(&app.settings).hooks.clone();
    app.queue_defs()
        .into_iter()
        .map(|d| {
            let q = ListQ { view: format!("q:{}", d.id), ..Default::default() };
            // one guard for both reads: two lock() temporaries in one expression wait for each other forever
            let (jobs, n) = {
                let store = lock(&app.engine.store);
                let jobs = store.ids(&q, 0, QUEUE_IDS).unwrap_or_default().into_iter().map(|(id, _)| id).collect();
                (jobs, store.count(&q).unwrap_or(0))
            };
            QueueView { jobs, n, state: st.get(&d.id).cloned().unwrap_or_default(), hook: hooks.get(&d.id).cloned(), def: d }
        })
        .collect()
}

#[tauri::command]
fn queue_put(app: A, w: tauri::WebviewWindow, ids: Vec<String>, queue: Option<String>) -> R<()> {
    if ids.len() > 100_000 {
        return Err("too-many".into());
    }
    for id in &ids {
        own(&w, id)?;
    }
    app.queue_put(&ids, queue.as_deref())
}

#[tauri::command]
fn queue_start(app: A, id: String) -> R<()> {
    app.inner().queue_start_by_hand(&id)
}

#[tauri::command]
async fn queue_stop(app: A<'_>, id: String) -> R<()> {
    app.inner().clone().queue_stop(&id).await;
    Ok(())
}

#[tauri::command]
fn queue_cancel_action(app: A, id: String) {
    app.queue_cancel_action(&id);
}

/// Q-01: the ONLY way a hook is set. The program comes from the native file dialog (never a path string from
/// the WebView); the arguments are a list. `pick: false` keeps the program and changes the arguments only.
#[tauri::command]
async fn hook_set(app: A<'_>, queue: String, pick: bool, args: Vec<String>, clear: bool) -> R<Option<hook::Hook>> {
    // "scan" = the user's own virus scanner, run with {file} after each download (§04 Safety row)
    if queue != "scan" && !app.queue_defs().iter().any(|q| q.id == queue) {
        return Err("no-queue".into());
    }
    if clear {
        lock(&app.settings).hooks.remove(&queue);
        app.save_settings()?;
        return Ok(None);
    }
    let program = if pick {
        let start = std::env::var_os("ProgramFiles").map(std::path::PathBuf::from).unwrap_or_default();
        // Unix programs have no extension (hook::validate checks the executable bit there)
        match os::pick_file(&start, "Program", if cfg!(windows) { "*.exe;*.bat;*.cmd" } else { "*" }) {
            Some(p) => p.display().to_string(),
            None => return Ok(lock(&app.settings).hooks.get(&queue).cloned()),
        }
    } else {
        lock(&app.settings).hooks.get(&queue).map(|h| h.program.clone()).ok_or("no-program")?
    };
    let h = hook::Hook { program, args };
    hook::validate(&h)?;
    // the exact program and argv are confirmed in a native box, never only in the WebView (security review G7)
    let km = lock(&app.settings).lang != "en";
    let ask = match (queue == "scan", km) {
        (true, true) => "ដំណើរការកម្មវិធីនេះលើឯកសារនីមួយៗដែលទាញចប់?",
        (true, false) => "Run this program on every finished download?",
        (false, true) => "ដំណើរការកម្មវិធីនេះពេល queue បញ្ចប់?",
        (false, false) => "Run this program when the queue finishes?",
    };
    let args: String = h.args.iter().enumerate().map(|(i, a)| format!("[{}] \"{a}\"\n", i + 1)).collect();
    let shown = format!("{ask}\n\n\"{}\"\n{args}", h.program);
    if !os::confirm("Galaxy Download Manager", &shown) {
        return Ok(lock(&app.settings).hooks.get(&queue).cloned());
    }
    lock(&app.settings).hooks.insert(queue, h.clone());
    app.save_settings()?;
    Ok(Some(h))
}

/// a custom WAV for an event, from the native file dialog only
#[tauri::command]
async fn sound_pick(app: A<'_>, event: String) -> R<Option<String>> {
    if !matches!(event.as_str(), "complete" | "failed" | "queue" | "qstart" | "qstop") {
        return Err("bad-event".into());
    }
    let start = std::env::var_os("SystemRoot").map(|p| std::path::PathBuf::from(p).join("Media")).unwrap_or_default();
    let Some(p) = os::pick_file(&start, "WAV", "*.wav") else { return Ok(None) };
    let p = p.display().to_string();
    lock(&app.settings).sounds.insert(event, p.clone());
    app.save_settings()?;
    Ok(Some(p))
}

#[tauri::command]
fn sound_test(app: A, event: String) {
    app.play(&event);
}

#[derive(Serialize)]
struct ImportPreview {
    count: usize,
    sample: Vec<import::Item>,
    has_settings: bool,
    /// lines / entries that were not an http(s) download
    skipped: usize,
}

/// Tasks > Import: the file comes from the native dialog; nothing is added before [Add] (I-03 preview)
#[tauri::command]
async fn import_pick(app: A<'_>) -> R<Option<ImportPreview>> {
    let start = app::downloads_dir();
    let Some(p) = os::pick_file(&start, "IDM .ef2, text, GDM .json", "*.ef2;*.txt;*.json") else { return Ok(None) };
    let len = std::fs::metadata(&p).map_err(|e| e.to_string())?.len();
    if len > import::MAX_FILE {
        return Err("too-large".into());
    }
    let bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
    let (items, set, skipped) = import::parse_file(&p.display().to_string(), &bytes)?;
    let pv = ImportPreview { count: items.len(), sample: items.iter().take(50).cloned().collect(), has_settings: set.is_some(), skipped };
    *lock(&app.import_pending) = Some((items, set));
    Ok(Some(pv))
}

#[tauri::command]
async fn import_commit(app: A<'_>, queue: Option<String>, restore_settings: bool) -> R<usize> {
    let Some((items, set)) = lock(&app.import_pending).take() else { return Err("nothing".into()) };
    let ids = app.add_items(&items, queue.as_deref())?;
    if restore_settings {
        if let Some(v) = set {
            let _g = lock(&SETTINGS_WRITE);
            apply_settings(app.inner(), app.restore_settings(v)?)?; // low-risk keys only, queue actions disarmed
        }
    }
    Ok(ids.len())
}

#[tauri::command]
async fn export_pick(app: A<'_>) -> R<Option<String>> {
    let Some(p) = os::pick_save(&app::downloads_dir(), "gdm-export.json") else { return Ok(None) };
    std::fs::write(&p, app.export_json()?).map_err(|e| e.to_string())?;
    Ok(Some(p.display().to_string()))
}

#[derive(Serialize)]
struct BatchPreview {
    count: u64,
    first: Vec<String>,
    needs_confirm: bool,
}

#[tauri::command]
fn batch_preview(b: import::Batch) -> R<BatchPreview> {
    let count = b.count()?;
    Ok(BatchPreview { count, first: b.urls(5)?, needs_confirm: count > import::BATCH_CONFIRM })
}

/// I-04: > 10 000 needs `confirmed`; > 100 000 is refused; one transaction
#[tauri::command]
fn batch_add(app: A, b: import::Batch, confirmed: bool, queue: Option<String>) -> R<usize> {
    let n = b.count()?;
    if n > import::MAX_ITEMS as u64 {
        return Err("too-many".into());
    }
    if n > import::BATCH_CONFIRM && !confirmed {
        return Err("confirm".into());
    }
    let items: Vec<import::Item> = b.urls(n as usize)?.into_iter().map(|url| import::Item { url, ..Default::default() }).collect();
    Ok(app.add_items(&items, queue.as_deref())?.len())
}

// ---------------- site grabber (F09): one project at a time, results stay in the UI until "Add"

static GRAB_STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static GRAB_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static GRAB_PROGRESS: Mutex<Option<gdm_core::grab::Progress>> = Mutex::new(None);
/// the folder chosen with the native picker (X-01: no path ever comes from the WebView)
static GRAB_DIR: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);
/// the wizard's last exploration's pages (start page as typed, pages), for its offline copy at Add; a new
/// exploration replaces them, Add takes them
static GRAB_PAGES: Mutex<Option<(String, Vec<gdm_core::offline::Page>)>> = Mutex::new(None);
/// the login the last exploration used: the files found with it are downloaded with it too (memory only, as for a
/// download caught from the browser)
static GRAB_SESSION: Mutex<Option<Session>> = Mutex::new(None);
type Headers = Vec<(String, String)>;

#[derive(Clone)]
struct Session {
    start: String,
    /// a typed login (Authorization), a browser login's User-Agent: the start page's whole origin
    headers: Headers,
    /// a browser login's cookies: each request of a file gets those of its own path
    cookies: std::sync::Arc<[gdm_core::net::Cookie]>,
}

/// a file of the start page's origin gets the login; any other gets nothing (W-01)
fn session_for(jobs: &mut [gdm_core::NewJob], s: &Session) {
    let Ok(start) = url::Url::parse(&s.start) else { return };
    for j in jobs {
        let Ok(u) = url::Url::parse(&j.url) else { continue };
        if gdm_core::net::origin(&u) == gdm_core::net::origin(&start) {
            j.creds = s.headers.clone();
            // by path for each request, redirects and resumes included (net::Creds::headers_for)
            j.cookies = s.cookies.clone();
        }
    }
}

fn grab_dir() -> std::path::PathBuf {
    lock(&GRAB_DIR).clone().unwrap_or_else(|| app::downloads_dir().join("Grabber"))
}

/// explore the site; `user`/`password` = optional login, sent as Basic to the start page's origin only (W-01).
/// `remember` keeps that login as a site login for the start page's folder (a project explored again later, by
/// hand or on its schedule, uses it); with no login typed, a site login for the start page is used.
#[tauri::command]
async fn grab_run(
    app: A<'_>,
    cfg: gdm_core::grab::Config,
    user: Option<String>,
    password: Option<String>,
    remember: Option<bool>,
    login: Option<u64>,
) -> R<gdm_core::grab::Report> {
    let mut cfg = cfg;
    if cfg.start.len() > gdm_bridge::MAX_URL
        || [&cfg.avoid, &cfg.domains, &cfg.include, &cfg.exclude, &cfg.types, &cfg.file_include, &cfg.file_exclude].iter().any(|s| s.len() > 4096)
    {
        return Err("bad-url".into());
    }
    cfg.typed = true; // the wizard's start page is always typed or pasted by the user
    let user = user.as_deref().map(str::trim).filter(|u| !u.is_empty()).map(str::to_string);
    if let (Some(u), true) = (&user, remember.unwrap_or(false)) {
        let folder = url::Url::parse(cfg.start.trim()).and_then(|s| s.join("./")).map_err(|_| "bad-url".to_string())?;
        app.login_set(folder.as_str(), u, password.as_deref().unwrap_or(""))?;
    }
    (cfg.creds, cfg.creds_path) = grab_login(&app, &cfg.start, user, password)?;
    let start = cfg.start.trim().to_string();
    // a browser login only when the wizard asks for it, by the token Continue gave (never by the address alone);
    // without one, an earlier browser login is let go (council final #1)
    // checked and published under one lock: a Cancel meanwhile leaves no session behind (locks: GRAB_COOKIES, then
    // GRAB_SESSION, as grab_browser_close)
    {
        let mut ck = lock(&GRAB_COOKIES);
        let browser = match login {
            Some(t) => Some(ck.clone().filter(|l| l.token == t && l.start == start).ok_or_else(|| "login-closed".to_string())?),
            None => {
                *ck = None;
                None
            }
        };
        if let Some(l) = browser {
            if !cfg.creds_path.is_empty() {
                // a saved login of a folder is left to the downloads, which put it on by their own folder
                cfg.creds.clear();
                cfg.creds_path.clear();
            }
            cfg.creds.push(("User-Agent".into(), l.ua));
            cfg.cookies = l.cookies.into();
        }
        *lock(&GRAB_PAGES) = None;
        // a typed login (the whole origin) or a browser login: a saved one is put on each download by its own folder
        // when it starts (council: a saved login on the job itself would follow a redirect out of its folder)
        *lock(&GRAB_SESSION) = ((!cfg.creds.is_empty() || !cfg.cookies.is_empty()) && cfg.creds_path.is_empty()).then(|| Session {
            start: start.clone(),
            headers: cfg.creds.clone(),
            cookies: cfg.cookies.clone(),
        });
    }
    let mut rep = grab_crawl(cfg).await?;
    let pages = std::mem::take(&mut rep.saved);
    if !pages.is_empty() {
        *lock(&GRAB_PAGES) = Some((start, pages));
    }
    Ok(rep)
}

/// the Basic login for a crawl and the folder it goes to: the one typed (the start page's origin, W-01), else a
/// saved site login for the start page (only under the folder it was saved for, as for a download)
pub fn grab_login(app: &App, start: &str, user: Option<String>, password: Option<String>) -> R<(Vec<(String, String)>, String)> {
    let (user, password, path) = match user {
        Some(u) => (u, password.unwrap_or_default(), String::new()),
        None => {
            let Some(l) = creds::matching(&lock(&app.settings).site_logins, start).cloned() else { return Ok((vec![], String::new())) };
            let path = url::Url::parse(&l.prefix).map(|p| p.path().to_string()).unwrap_or_default();
            match creds::load(&l.id) {
                Some((u, p)) => (u, p, path),
                None => return Ok((vec![], String::new())),
            }
        }
    };
    if user.len() > 256 || user.contains(':') || user.chars().any(char::is_control) {
        return Err("bad-login".into());
    }
    Ok((vec![("Authorization".into(), creds::basic(&user, &password))], path))
}

/// one crawl at a time (the wizard's or a project round's), with its progress for the UI
pub async fn grab_crawl(cfg: gdm_core::grab::Config) -> R<gdm_core::grab::Report> {
    use std::sync::atomic::Ordering::SeqCst;
    #[cfg(windows)] // only Windows renders pages (elsewhere `mut` failed clippy on unix CI, 2026-12-27)
    let mut cfg = cfg;
    #[cfg(windows)]
    if cfg.run_js {
        cfg.render = browser::renderer(); // closed when the crawl ends (its last copy goes with `cfg`)
    }
    if GRAB_BUSY.swap(true, SeqCst) {
        return Err("busy".into());
    }
    GRAB_STOP.store(false, SeqCst);
    let last = Mutex::new(Instant::now() - Duration::from_secs(1));
    let r = gdm_core::grab::crawl(&cfg, &GRAB_STOP, &|p| {
        let mut l = lock(&last);
        if l.elapsed() >= Duration::from_millis(250) {
            *l = Instant::now();
            *lock(&GRAB_PROGRESS) = Some(p.clone());
        }
    })
    .await;
    GRAB_BUSY.store(false, SeqCst);
    *lock(&GRAB_PROGRESS) = None;
    r
}

#[tauri::command]
fn grab_progress() -> Option<gdm_core::grab::Progress> {
    lock(&GRAB_PROGRESS).clone()
}

#[tauri::command]
fn grab_cancel() {
    grab_cancel_crawl();
}

/// IDM "Enter login and password manually": GDM's own browser window, open while the user logs in
#[cfg(windows)]
static GRAB_BROWSER: Mutex<Option<(String, browser::Browser)>> = Mutex::new(None);
/// the login taken from it: memory only, until the wizard lets it go, another login, or GDM closes
static GRAB_COOKIES: Mutex<Option<BrowserLogin>> = Mutex::new(None);
/// one number per login window: a Continue still reading when its window was closed (or another opened) is dropped
static LOGIN_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Clone)]
struct BrowserLogin {
    /// what the wizard gives `grab_run` to use it
    token: u64,
    start: String,
    cookies: Vec<gdm_core::net::Cookie>,
    ua: String,
}

/// the login page must be the start page's own site (http/https), as typed in the wizard
fn login_page(start: &str, page: &str) -> R<(String, url::Url)> {
    let s = url::Url::parse(start.trim()).map_err(|_| "bad-url".to_string())?;
    let p = if page.trim().is_empty() { s.clone() } else { url::Url::parse(page.trim()).map_err(|_| "bad-login-page".to_string())? };
    if !matches!(s.scheme(), "http" | "https") || start.len() > gdm_bridge::MAX_URL || page.len() > gdm_bridge::MAX_URL {
        return Err("bad-url".into());
    }
    if gdm_core::net::origin(&p) != gdm_core::net::origin(&s) || !p.username().is_empty() || p.password().is_some() {
        return Err("bad-login-page".into());
    }
    Ok((start.trim().to_string(), p))
}

#[tauri::command]
fn grab_browser_open(start: String, page: String) -> R<()> {
    let (start, page) = login_page(&start, &page)?;
    // the login's generation, its cookies and its window change together (locks: GRAB_COOKIES, then GRAB_BROWSER)
    let mut ck = lock(&GRAB_COOKIES);
    LOGIN_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    *ck = None;
    #[cfg(windows)]
    {
        *lock(&GRAB_BROWSER) = Some((start, browser::Browser::open(browser::Kind::Login, Some(page), true)));
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (start, page);
        Err("no-browser".into())
    }
}

/// "open" while the window is there, "closed" once the user closed it, "none" when there is none
#[tauri::command]
fn grab_browser_state() -> &'static str {
    #[cfg(windows)]
    return match lock(&GRAB_BROWSER).as_ref() {
        Some((_, b)) if b.gone() => "closed",
        Some(_) => "open",
        None => "none",
    };
    #[cfg(not(windows))]
    "none"
}

/// "Continue": the login's cookies are taken and the window closes (the token for `grab_run`); None (the window
/// stays) when the site has set none yet
#[tauri::command]
async fn grab_browser_take() -> R<Option<u64>> {
    #[cfg(windows)]
    {
        let (gen, b) = {
            let _ck = lock(&GRAB_COOKIES);
            (LOGIN_GEN.load(std::sync::atomic::Ordering::SeqCst), lock(&GRAB_BROWSER).take().ok_or_else(|| "closed".to_string())?)
        };
        if b.1.gone() {
            return Err("closed".into());
        }
        let start = url::Url::parse(&b.0).map_err(|_| "bad-url".to_string())?;
        let (b, got) = tauri::async_runtime::spawn_blocking(move || {
            let got = b.1.cookies(&start);
            (b, got)
        })
        .await
        .map_err(|e| e.to_string())?;
        // checked and kept under one lock: a Cancel or another login meanwhile wins
        let mut ck = lock(&GRAB_COOKIES);
        if LOGIN_GEN.load(std::sync::atomic::Ordering::SeqCst) != gen {
            return Err("closed".into()); // cancelled meanwhile: nothing is kept, the window closes
        }
        match got {
            Some((cookies, ua)) if !cookies.is_empty() => {
                *ck = Some(BrowserLogin { token: gen, start: b.0.clone(), cookies, ua });
                Ok(Some(gen)) // the window closes here (dropped)
            }
            _ => {
                *lock(&GRAB_BROWSER) = Some(b);
                Ok(None)
            }
        }
    }
    #[cfg(not(windows))]
    Err("no-browser".into())
}

/// the wizard lets the browser login go (Cancel, unticked, closed): its window, its cookies, the files' session
#[tauri::command]
fn grab_browser_close() {
    let mut ck = lock(&GRAB_COOKIES);
    LOGIN_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    *ck = None;
    #[cfg(windows)]
    lock(&GRAB_BROWSER).take();
    *lock(&GRAB_SESSION) = None;
}

pub fn grab_cancel_crawl() {
    GRAB_STOP.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// step 2 "save to": native folder picker; returns the folder to show (default Downloads\Grabber)
#[tauri::command]
async fn grab_pick_dir(pick: bool) -> R<String> {
    if pick {
        if let Some(p) = os::pick_folder(&grab_dir()) {
            gdm_core::fsx::Dir::open(&p).map_err(|e| e.to_string())?; // no junction on the way (N-03)
            *lock(&GRAB_DIR) = Some(p);
        }
    }
    Ok(grab_dir().display().to_string())
}

/// the ticked files become jobs (paused, like IDM's "add checked files"; `start` = put them in the main
/// queue and start it). `keep` = mirror the site's folders (G-03). With a project: a file it already
/// downloads is not added again, and the new downloads are recorded in it.
#[tauri::command]
#[allow(clippy::too_many_arguments)] // one per part of the wizard
fn grab_add(
    app: A,
    files: Vec<gdm_core::grab::Found>,
    start_url: String,
    keep: bool,
    start: bool,
    project: Option<String>,
    place: Option<String>,
    replace: Option<bool>,
) -> R<usize> {
    if files.len() > import::MAX_ITEMS || files.iter().any(|f| f.url.len() > gdm_bridge::MAX_URL || f.referrer.len() > gdm_bridge::MAX_URL) {
        return Err("too-many".into());
    }
    let host = url::Url::parse(&start_url).ok().and_then(|u| u.host_str().map(str::to_string));
    let dir = grab_dir();
    let place = place.unwrap_or_default();
    if place.is_empty() && !dir.exists() {
        // the default Downloads\Grabber: created by handle under a checked Downloads (no junction followed)
        let (Some(parent), Some(leaf)) = (dir.parent(), dir.file_name().and_then(|n| n.to_str())) else { return Err("dir".into()) };
        gdm_core::fsx::Dir::open(parent).and_then(|p| p.subdir(leaf)).map_err(|e| e.to_string())?;
    }
    let _g = grabproj::lock();
    let mut proj = project.map(|id| grabproj::load(&app, &id)).transpose()?;
    let mut files = files;
    if let Some(p) = &proj {
        let have: std::collections::HashSet<&str> =
            p.files.iter().filter(|i| i.job.as_deref().is_some_and(|j| app.engine.job(j).is_ok())).map(|i| i.f.url.as_str()).collect();
        files.retain(|f| !have.contains(f.url.as_str()));
    }
    let (mut jobs, held) = app.grab_jobs(&files, &dir, keep, &place, replace.unwrap_or(false), host.as_deref())?;
    if let Some(s) = lock(&GRAB_SESSION).clone().filter(|s| s.start == start_url.trim()) {
        session_for(&mut jobs, &s);
    }
    let ids = app.engine.add_many(jobs, true).map_err(|e| e.code())?;
    drop(held);
    // the offline copy: the pages of the exploration just made, with every download they may link to
    let pages = lock(&GRAB_PAGES).take_if(|(s, _)| s == start_url.trim()).map(|(_, p)| p);
    let added: Vec<(String, String)> = files.iter().map(|f| f.url.clone()).zip(ids.iter().cloned()).collect();
    let set = proj.as_ref().map(|p| p.id.clone());
    let a2 = app.inner().clone();
    match (pages, set) {
        (Some(pages), set) => {
            let set = set.unwrap_or_else(offline::new_set);
            let mut linked: Vec<(String, String)> =
                proj.as_ref().map(|p| p.files.iter().filter_map(|i| Some((i.f.url.clone(), i.job.clone()?))).collect()).unwrap_or_default();
            linked.extend(added);
            let top = dir.clone();
            let (gen, busy) = (offline::ticket(), offline::hold());
            std::thread::spawn(move || {
                let _b = busy;
                offline::keep(&a2, &set, gen, &top, pages, linked)
            });
        }
        (None, Some(set)) => offline::add_files(&a2, &set, added),
        (None, None) => {}
    }
    if let Some(p) = &mut proj {
        let made: std::collections::HashMap<&str, &String> = files.iter().map(|f| f.url.as_str()).zip(&ids).collect();
        for i in p.files.iter_mut() {
            if let Some(j) = made.get(i.f.url.as_str()) {
                i.job = Some((*j).clone());
            }
        }
        grabproj::save(&app, p)?;
    }
    app.bump();
    if start && !ids.is_empty() {
        app.queue_put(&ids, Some("main"))?;
        app.inner().queue_start("main", None)?;
    }
    Ok(ids.len())
}

#[tauri::command]
fn grab_projects(app: A) -> Vec<grabproj::Summary> {
    grabproj::list(&app)
}

/// a saved project, and its folder becomes the grabber's again (it came from the picker; still no junction)
#[tauri::command]
fn grab_project_open(app: A, id: String) -> R<grabproj::Project> {
    let p = grabproj::load(&app, &id)?;
    if !p.dir.as_os_str().is_empty() && gdm_core::fsx::Dir::open(&p.dir).is_ok() {
        *lock(&GRAB_DIR) = Some(p.dir.clone());
    }
    Ok(p)
}

/// save the wizard as a project (a new one when `id` is None): settings, the files found and their ticks; the
/// downloads it made, its queue and schedule are kept from the saved copy, the folder is the picker's
#[tauri::command]
#[allow(clippy::too_many_arguments)] // one per part of the wizard
fn grab_project_save(
    app: A,
    id: Option<String>,
    name: String,
    cfg: gdm_core::grab::Config,
    keep: bool,
    hide_dup: bool,
    start_now: bool,
    files: Vec<grabproj::Item>,
) -> R<String> {
    let name = name.trim().to_string();
    if name.is_empty() || name.chars().count() > 120 || name.chars().any(char::is_control) {
        return Err("bad-name".into());
    }
    if files.len() > import::MAX_ITEMS || files.iter().any(|f| f.f.url.len() > gdm_bridge::MAX_URL || f.f.referrer.len() > gdm_bridge::MAX_URL) {
        return Err("too-many".into());
    }
    let _g = grabproj::lock();
    let mut p = match &id {
        Some(id) => grabproj::load(&app, id)?,
        None => grabproj::Project::default(),
    };
    let jobs: std::collections::HashMap<String, String> = p.files.iter().filter_map(|i| Some((i.f.url.clone(), i.job.clone()?))).collect();
    p.files = files.into_iter().map(|i| grabproj::Item { job: jobs.get(&i.f.url).cloned(), ..i }).collect();
    let mut cfg = cfg;
    cfg.creds = vec![]; // never a header in the file
    p.name = name;
    p.cfg = cfg;
    p.keep = keep;
    p.hide_dup = hide_dup;
    p.start_now = start_now;
    p.dir = grab_dir();
    grabproj::save(&app, &mut p)?;
    Ok(p.id)
}

#[tauri::command]
fn grab_project_delete(app: A, id: String) -> R<()> {
    let _g = grabproj::lock();
    offline::forget(&app, &id);
    grabproj::delete(&app, &id)
}

/// a project's schedule: its own queue (made by the queue editor) and what a round of it does first
#[tauri::command]
fn grab_project_set(app: A, id: String, queue: Option<String>, round: Option<String>) -> R<()> {
    let _g = grabproj::lock();
    let mut p = grabproj::load(&app, &id)?;
    if let Some(q) = queue {
        if !app.queue_defs().iter().any(|d| d.id == q && d.id != "main" && d.id != "sync") {
            return Err("no-queue".into());
        }
        p.queue = Some(q);
    }
    if let Some(r) = round {
        if !matches!(r.as_str(), "explore-add" | "explore-list" | "checked") {
            return Err("bad-round".into());
        }
        p.round = r;
    }
    grabproj::save(&app, &mut p)
}

#[tauri::command]
fn refresh_start(app: A, id: String) -> R<()> {
    app.refresh_start(&id)
}

#[tauri::command]
fn refresh_paste(app: A, id: String, url: String) -> R<()> {
    if url.len() > gdm_bridge::MAX_URL {
        return Err("bad-url".into());
    }
    app.refresh_paste(&id, &url)
}

#[tauri::command]
async fn refresh_candidate(app: A<'_>, id: String) -> R<Option<refresh::Candidate>> {
    app.inner().clone().refresh_candidate(&id).await
}

#[tauri::command]
async fn refresh_decide(app: A<'_>, id: String, choice: String) -> R<String> {
    app.inner().clone().refresh_decide(&id, &choice).await
}

/// proxy login password: straight to Credential Manager ("GDM/proxy"), never into settings
#[tauri::command]
fn proxy_login_set(app: A, host: String, user: String, password: String, windows: bool) -> R<()> {
    if host.trim().is_empty()
        || host.len() > 256
        || user.len() > 256
        || password.len() > 1024
        || format!("{host}{user}").chars().any(|c| c.is_control())
    {
        return Err("bad-login".into());
    }
    let mut p = lock(&app.settings).proxy.clone();
    // SOCKS5 (RFC 1929) carries at most 255 bytes of each; its usual port is 1080
    let socks = gdm_core::relay::hostport(p.socks.trim(), 1080);
    let is_socks = p.mode == "manual" && !p.socks.trim().is_empty() && gdm_core::relay::hostport(host.trim(), 1080).eq_ignore_ascii_case(&socks);
    if is_socks && (windows || user.is_empty() || user.len() > 255 || password.len() > 255) {
        return Err("bad-login".into());
    }
    if windows {
        creds::delete("proxy");
        p.auth = "windows".into(); // the logged-on user's Windows sign-in (SSPI), nothing stored
    } else {
        creds::save("proxy", &user, &password)?;
        p.auth = "basic".into();
    }
    p.user = user;
    p.auth_host = if is_socks { socks } else { gdm_core::relay::hostport(&host, 80) };
    lock(&app.settings).proxy = p.clone();
    app.save_settings()?;
    proxy::refresh(&p);
    Ok(())
}

#[tauri::command]
/// auto: the quality list opened by itself for a page the browser sent (not typed, not confirmed): its host gets
/// no private-network exemption (W-02)
async fn media_probe(app: A<'_>, url: String, auto: Option<bool>, private: Option<bool>) -> R<media::Probe> {
    if url.len() > gdm_bridge::MAX_URL {
        return Err("bad-url".into());
    }
    app.inner().clone().media_probe(url.trim(), !auto.unwrap_or(false), private.unwrap_or(false)).await
}

#[tauri::command]
fn media_start(app: A, token: String, choice: usize, sub: Option<usize>) -> R<()> {
    app.inner().media_start(&token, choice, sub)
}

#[derive(Serialize)]
struct ComponentState {
    ytdlp: bool,
    ffmpeg: bool,
}

#[tauri::command]
fn components_state(app: A) -> ComponentState {
    ComponentState {
        ytdlp: components::has(&app.data, &components::exe("yt-dlp")),
        ffmpeg: components::has(&app.data, &components::exe("ffmpeg")) && components::has(&app.data, &components::exe("ffprobe")),
    }
}

/// D10 consent given in the UI: fetch the signed components.json, then each component (sha256-checked) that is
/// not installed with the same hashes yet; also "Update video helper". Returns the names it (re)installed.
#[tauri::command]
async fn components_install(app: A<'_>) -> R<Vec<String>> {
    let a = app.inner().clone();
    let c = gdm_core::net::client(Arc::new(Default::default()), false, Duration::from_secs(60))?;
    let get = |u: String, cap: u64| {
        let c = c.clone();
        async move {
            let mut r = c.get(u).send().await.map_err(|e| e.to_string())?;
            if !r.status().is_success() {
                return Err(format!("http {}", r.status()));
            }
            let mut b = Vec::new();
            while let Some(ch) = r.chunk().await.map_err(|e| e.to_string())? {
                if (b.len() + ch.len()) as u64 > cap {
                    return Err("too-large".to_string());
                }
                b.extend_from_slice(&ch);
            }
            Ok(b)
        }
    };
    let body = get(components::MANIFEST_URL.to_string(), 256 * 1024).await?;
    let sig = get(format!("{}.sig", components::MANIFEST_URL), 4096).await?;
    let m = components::verify(&body, &String::from_utf8_lossy(&sig), update::PUBKEY, gdm_core::store::now())?;
    let mut done = vec![];
    for comp in m.components.iter().filter(|c| c.for_this_build() && !components::current(&a.data, c)) {
        let bytes = get(comp.url.clone(), comp.size.min(components::MAX_DOWNLOAD)).await?;
        let (d, cc) = (a.data.clone(), comp.clone());
        tauri::async_runtime::spawn_blocking(move || components::install(&d, &cc, &bytes)).await.map_err(|e| e.to_string())??;
        done.push(comp.name.clone());
    }
    Ok(done)
}

/// Smart Folders' read-only "+ N more types": the built-in table by folder id
#[tauri::command]
fn known_types() -> std::collections::BTreeMap<&'static str, Vec<&'static str>> {
    app::known_types()
}

/// P1 #19 "remember this folder for the category": the folder comes from the native picker only
#[tauri::command]
async fn category_pick_dir(app: A<'_>, id: String, clear: bool) -> R<Option<String>> {
    let cur = lock(&app.settings).categories.iter().find(|c| c.id == id).cloned().ok_or("no-category")?;
    let dir = if clear {
        String::new()
    } else {
        match os::pick_folder(&app.category_dir(&cur)) {
            Some(p) => {
                gdm_core::fsx::Dir::open(&p).map_err(|e| e.to_string())?; // no junction on the way (N-03)
                p.display().to_string()
            }
            None => return Ok(None),
        }
    };
    for c in lock(&app.settings).categories.iter_mut().filter(|c| c.id == id) {
        c.dir = dir.clone();
    }
    app.save_settings()?;
    Ok(Some(dir))
}

/// P1 #26 Properties: a stopped job downloads from a new address (same checks as a refreshed link: the
/// validator is checked on the next run, a changed file stops with "file changed")
#[tauri::command]
fn job_set_url(app: A, id: String, url: String) -> R<()> {
    if url.len() > gdm_bridge::MAX_URL || app.is_running(&id) {
        return Err("bad-url".into());
    }
    app.engine.refresh_apply(&id, url.trim(), vec![]).map_err(|e| e.code())?;
    app.bump();
    Ok(())
}

/// P1 #26 Properties: another folder for a job that has not downloaded anything yet (native picker)
#[tauri::command]
async fn job_move(app: A<'_>, id: String) -> R<Option<String>> {
    let j = app.engine.job(&id).map_err(|e| e.code())?;
    if j.done > 0 || app.is_running(&id) || matches!(j.state.as_str(), "complete" | "unprotected") {
        return Err("has-progress".into());
    }
    let Some(dir) = os::pick_folder(&j.dir) else { return Ok(None) };
    if app::same_dir(&dir, &j.dir) {
        return Ok(None);
    }
    let nid = app.inner().relocate(&id, dir, j.name).await?;
    let _ = app.engine.stopped(&nid);
    app.bump();
    Ok(Some(nid))
}

/// IDM "Move/Rename" of a finished file: the native Save dialog names the place (X-02: never a path from the page)
#[tauri::command]
async fn job_rename(app: A<'_>, id: String) -> R<Option<String>> {
    let (from, j) = finished_path(&app, &id)?;
    if !matches!(j.state.as_str(), "complete" | "unprotected") {
        return Err("not-finished".into());
    }
    if !from.is_file() {
        return Err("missing".into());
    }
    let a = app.inner().clone();
    // the dialog, and a copy to another disk, take as long as they take: not on an async worker
    let to = tauri::async_runtime::spawn_blocking(move || -> R<Option<String>> {
        let Some(to) = os::pick_save(&j.dir, &j.name) else { return Ok(None) };
        cli::safe_dir(&to.parent().unwrap_or(&to).display().to_string())?;
        a.engine.move_done(&id, &to).map_err(|e| match e {
            gdm_core::Fail::Io(m) => m,
            e => e.code(),
        })?;
        a.bump();
        Ok(Some(to.display().to_string()))
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(to)
}

/// IDM "Redownload" of a finished file: a new row for the same address, with the page it came from, and the window
/// that asks first. A video answers with its page (the quality list opens); a form's file cannot be asked for again
#[tauri::command]
fn job_again(app: A, id: String) -> R<Option<String>> {
    let j = app.engine.job(&id).map_err(|e| e.code())?;
    let flags = lock(&app.engine.store).flags(&id)?;
    if flags & gdm_core::store::POST_ONCE != 0 {
        return Err("form-again".into());
    }
    if flags & gdm_core::store::MEDIA != 0 {
        return Ok(Some(if flags & gdm_core::store::PRIVATE != 0 { format!("private:{}", j.url) } else { j.url }));
    }
    if let Some(open) = app.unfinished_from(&j.url, app.is_private(&j.id)) {
        capture(app.inner(), &open);
        return Ok(None);
    }
    // W-02: a grant for the local network stays with the host it was given for (the row's address may have changed)
    let lan = media::lan_ok_for(&j.url, j.allow_private.as_deref());
    let nid = app.add_from(&j.url, None, j.referrer, vec![], lan, false, app.is_private(&j.id))?;
    lock(&app.pending).push(nid);
    Ok(None)
}

#[tauri::command]
fn login_list(app: A) -> Vec<creds::SiteLogin> {
    lock(&app.settings).site_logins.clone()
}

/// P-01: the password goes straight to Credential Manager; it is never returned to the WebView
#[tauri::command]
fn login_set(app: A, prefix: String, user: String, password: String) -> R<creds::SiteLogin> {
    app.login_set(&prefix, &user, &password)
}

/// IDM's "Default" next to the file types: GDM's own list
#[tauri::command]
fn catch_default() -> Vec<String> {
    app::CATCH_EXTS.split(' ').map(String::from).collect()
}

#[tauri::command]
fn login_delete(app: A, id: String) -> R<()> {
    app.login_delete(&id)
}

/// [Use my Windows login] on a row whose own server asked for it (NTLM / Negotiate): that server gets it
#[tauri::command]
fn windows_login_allow(app: A, id: String) -> R<()> {
    app.inner().windows_allow(&id)
}

/// Settings › Site logins: a server no longer gets the Windows login
#[tauri::command]
fn windows_login_forget(app: A, host: String) -> R<()> {
    app.windows_forget(&host)
}

#[tauri::command]
async fn pick_download_dir(app: A<'_>) -> R<Option<String>> {
    let cur = std::path::PathBuf::from(&lock(&app.settings).download_dir);
    let Some(p) = os::pick_folder(&cur) else { return Ok(None) };
    lock(&app.settings).download_dir = p.display().to_string();
    app.save_settings()?;
    Ok(Some(p.display().to_string()))
}

#[derive(Serialize)]
struct FolderCheck {
    fs: String,
    free: u64,
    dir: String,
}

#[tauri::command]
fn folder_check(app: A) -> FolderCheck {
    let dir = lock(&app.settings).download_dir.clone();
    let (fs, free) = os::folder_check(std::path::Path::new(&dir));
    FolderCheck { fs, free, dir }
}

/// [+] / paste / drop: the user typed this URL (W-02: a LAN host is fine without asking)
#[tauri::command]
async fn add_url(app: A<'_>, url: String, again: Option<bool>) -> R<String> {
    let url = url.trim().to_string();
    if url.len() > gdm_bridge::MAX_URL {
        return Err("bad-url".into());
    }
    // the same link is already in the list, not finished: its window, never a second job (unless the user
    // asked for another copy under a new name)
    if let Some(id) = app.unfinished_job(&url).filter(|_| again != Some(true)) {
        capture(app.inner(), &id);
        return Ok(id);
    }
    // nothing starts before the user presses Download in the window that opens next (IDM's Add URL asks too)
    let id = app.add_and_start(&url, None, None, vec![], true, false)?;
    lock(&app.pending).push(id.clone());
    Ok(id)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // one per field the download window sends
async fn info_confirm(
    app: A<'_>,
    w: tauri::WebviewWindow,
    id: String,
    name: Option<String>,
    category: Option<String>,
    later: bool,
    dir: Option<String>,
    remember: Option<bool>,
) -> R<String> {
    own(&w, &id)?;
    // a folder for this job only; the same checks as the CLI's /p (exists, no Startup/Windows/Program Files)
    let dir = dir.filter(|d| !d.is_empty()).map(|d| cli::safe_dir(&d)).transpose()?;
    let picked = lock(&app.picked).remove(&id);
    // IDM "Remember last save path": the smart folder keeps the folder chosen here, if it is the one our picker gave
    if let (Some(true), Some(d), Some(c)) = (remember, &dir, &category) {
        if picked.as_ref() != Some(d) {
            return Err("dir".into());
        }
        gdm_core::fsx::Dir::open(d).map_err(|e| e.to_string())?; // no junction on the way (N-03), as category_pick_dir
        let _g = lock(&SETTINGS_WRITE);
        for x in lock(&app.settings).categories.iter_mut().filter(|x| &x.id == c) {
            x.dir = d.display().to_string();
        }
        app.save_settings()?;
        app.bump();
    }
    app.inner().clone().info_confirm(&id, name, category, later, dir).await
}

#[tauri::command]
async fn info_cancel(app: A<'_>, w: tauri::WebviewWindow, id: String) -> R<()> {
    own(&w, &id)?;
    lock(&app.picked).remove(&id);
    app.inner().clone().info_cancel(&id).await
}

#[tauri::command]
fn job_start(app: A, w: tauri::WebviewWindow, id: String, decision: Option<String>) -> R<()> {
    own(&w, &id)?;
    let d = match decision.as_deref() {
        Some("restart") => Unverified::Restart,
        Some("continue") => Unverified::Continue,
        _ => Unverified::Ask,
    };
    let job = app.engine.job(&id).map_err(|e| e.code())?;
    // a finished download is never "started" again: the engine would refuse and the row would turn Failed
    if job.state == "complete" || job.state == "unprotected" {
        return Ok(());
    }
    app.inner().start(&id, d);
    Ok(())
}

#[tauri::command]
async fn job_pause(app: A<'_>, w: tauri::WebviewWindow, id: String) -> R<()> {
    own(&w, &id)?;
    app.inner().clone().pause_user(&id).await;
    Ok(())
}

#[tauri::command]
async fn job_remove(app: A<'_>, w: tauri::WebviewWindow, id: String, delete_file: bool) -> R<()> {
    own(&w, &id)?;
    // removing an unfinished download deletes its .part: one key press must not throw away hours (IDM asks too)
    let j = app.engine.job(&id).map_err(|e| e.code())?;
    if j.state != "complete" && j.state != "unprotected" && j.done > 0 {
        let mb = format!("{:.1} MB", j.done as f64 / 1e6);
        let text = if lock(&app.settings).lang != "en" {
            format!("លុប \"{}\" ចេញពីបញ្ជី?\n\nផ្នែកដែលបានទាញរួច ({mb}) នឹងត្រូវលុបចោល។", j.name)
        } else {
            format!("Remove \"{}\" from the list?\n\nThe part already downloaded ({mb}) will be deleted.", j.name)
        };
        let yes = tauri::async_runtime::spawn_blocking(move || os::confirm("Galaxy Download Manager", &text)).await.unwrap_or(false);
        if !yes {
            return Ok(());
        }
    }
    app.inner().clone().remove(&id, delete_file).await
}

fn finished_path(app: &App, id: &str) -> R<(std::path::PathBuf, gdm_core::store::Job)> {
    let j = app.engine.job(id).map_err(|e| e.code())?;
    Ok((j.dir.join(&j.name), j))
}

/// X-02: the path comes from the database; only a finished, protected, non-dangerous file opens directly
#[tauri::command]
fn job_open(app: A, w: tauri::WebviewWindow, id: String, with: Option<bool>) -> R<()> {
    own(&w, &id)?;
    let (p, j) = finished_path(&app, &id)?;
    if j.state != "complete" {
        return Err("not-openable".into());
    }
    if with == Some(true) {
        return os::open_with(&p, &j.name); // IDM's "Open with..."
    }
    os::open_file(&p, &j.name)
}

/// the done window's file dragged out (IDM's complete dialog). X-02: the path comes from the database, by id, and
/// only for this window's own finished file
#[tauri::command]
fn job_drag(app: A, w: tauri::WebviewWindow, id: String) -> R<()> {
    own(&w, &id)?;
    let (p, j) = finished_path(&app, &id)?;
    if j.state != "complete" {
        return Err("not-openable".into());
    }
    os::drag_file(&p)
}

#[tauri::command]
fn job_folder(app: A, w: tauri::WebviewWindow, id: String) -> R<()> {
    own(&w, &id)?;
    let (p, j) = finished_path(&app, &id)?;
    let target = if matches!(j.state.as_str(), "complete" | "unprotected") { p } else { j.dir.clone() };
    os::open_folder(&target)
}

/// X-02: the page comes from the job's own referrer (or its URL), looked up by id
#[tauri::command]
fn job_page(app: A, w: tauri::WebviewWindow, id: String) -> R<()> {
    own(&w, &id)?;
    let j = app.engine.job(&id).map_err(|e| e.code())?;
    os::open_web(j.referrer.as_deref().filter(|r| r.starts_with("http")).unwrap_or(&j.url))
}

#[tauri::command]
fn job_desc(app: A, w: tauri::WebviewWindow, id: String, text: String) -> R<()> {
    own(&w, &id)?;
    let t: String = text.chars().take(2000).collect();
    lock(&app.engine.store).set_description(&id, (!t.is_empty()).then_some(t.as_str()))?;
    app.bump();
    Ok(())
}

#[tauri::command]
fn job_conns(app: A, w: tauri::WebviewWindow, id: String, n: usize) {
    if own(&w, &id).is_err() {
        return;
    }
    app.set_conns(&id, n);
}

#[tauri::command]
fn job_limit(app: A, w: tauri::WebviewWindow, id: String, kbps: u64) {
    if own(&w, &id).is_err() {
        return;
    }
    app.set_job_limit(&id, kbps);
}

/// W-02: the user confirmed "download from the local network?" for this job's host
#[tauri::command]
fn job_allow_private(app: A, id: String) -> R<()> {
    let j = app.engine.job(&id).map_err(|e| e.code())?;
    let host = url::Url::parse(&j.url).ok().and_then(|u| u.host_str().map(String::from)).ok_or("bad-url")?;
    app.engine.allow_private(&id, &host).map_err(|e| e.code())?;
    app.inner().start(&id, Unverified::Ask);
    Ok(())
}

#[derive(Serialize)]
struct Detail {
    url: String,
    final_url: Option<String>,
    referrer: Option<String>,
    dir: String,
    sha256: Option<String>,
    segments: Vec<[u64; 3]>,
    history: Vec<(String, Option<String>)>,
    /// how long it was downloading (None = not known)
    secs: Option<i64>,
    /// this download's own speed limit while it runs (0 = none)
    limit_kbps: u64,
    /// what the PC does when this download is done ("none" = nothing)
    after: String,
}

/// IDM "Options on completion" (none = nothing), for this download and this run of GDM
#[tauri::command]
fn job_after(app: A, w: tauri::WebviewWindow, id: String, what: String) -> R<()> {
    own(&w, &id)?;
    if what == "none" {
        lock(&app.after).remove(&id);
    } else if queue::ACTIONS.contains(&what.as_str())
        && !matches!(app.engine.job(&id).map_err(|e| e.code())?.state.as_str(), "complete" | "unprotected")
    {
        lock(&app.after).insert(id, what);
    } else {
        return Err("bad-action".into());
    }
    Ok(())
}

#[tauri::command]
fn job_detail(app: A, w: tauri::WebviewWindow, id: String) -> R<Detail> {
    own(&w, &id)?; // a download window reads only its own job (its URL, referrer, folder)
    let j = app.engine.job(&id).map_err(|e| e.code())?;
    let st = lock(&app.engine.store);
    Ok(Detail {
        url: j.url,
        final_url: j.final_url,
        referrer: j.referrer,
        dir: j.dir.display().to_string(),
        sha256: j.sha256,
        segments: st.segments(&id)?,
        history: st.history(&id)?,
        secs: st.busy_secs(&id)?,
        limit_kbps: app.job_limit(&id),
        after: lock(&app.after).get(&id).cloned().unwrap_or_else(|| "none".into()),
    })
}

#[tauri::command]
async fn pause_all(app: A<'_>) -> R<()> {
    app.inner().clone().pause_all(true).await;
    Ok(())
}

#[tauri::command]
fn resume_all(app: A) -> R<()> {
    app.resume_paused()
}

/// toolbar and tray "Resume all": every download the user paused (one that stopped on an error keeps its reason)

#[tauri::command]
fn open_link(key: String) -> R<()> {
    os::open_link(&key)
}

/// "Install extension" for one browser: Some(extensions page) = no store item yet, GDM started the browser and
/// showed the bundled extension folder (with the page copied; the UI shows the steps); None = it opened the store.
#[tauri::command]
fn add_extension(app: A, browser: String) -> R<Option<&'static str>> {
    let dir = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("extension");
    #[cfg(windows)]
    if let Some(b) = gdm_bridge::added::load(&app.data).into_iter().find(|b| !b.hidden && !b.firefox && b.key() == browser) {
        if let Some(page) = gdm_bridge::browsers::show_unpacked(&b.exe, "chrome://extensions", &dir) {
            return Ok(Some(page));
        }
    }
    let _ = &app;
    if let Some(page) = gdm_bridge::browsers::add_unpacked(&browser, &dir) {
        return Ok(Some(page));
    }
    os::open_link(gdm_bridge::browsers::store_key(&browser)).map(|_| None)
}

#[derive(Serialize)]
struct Browser {
    key: String,
    name: String,
    /// added by the user: can be taken off the list again
    added: bool,
    installed: bool,
    connected: bool,
    available: bool,
}

#[tauri::command]
fn browsers(app: A) -> Vec<Browser> {
    let seen = lock(&app.browsers_seen).clone();
    os::browsers()
        .into_iter()
        .map(|(key, name, installed)| Browser {
            key: key.into(),
            name: name.into(),
            added: false,
            installed,
            connected: seen.contains_key(key),
            available: gdm_bridge::browsers::available(key),
        })
        .chain(gdm_bridge::added::load(&app.data).into_iter().filter(|b| !b.hidden).map(|b| Browser {
            connected: seen.contains_key(&b.key()),
            available: gdm_bridge::browsers::available(if b.firefox { "firefox" } else { "chrome" }),
            installed: b.exe.is_file(),
            key: b.key(),
            name: b.name,
            added: true,
        }))
        .collect()
}

/// IDM's "Add Browser...": the user picks the browser's program in Windows' own dialog. false = the dialog was closed
#[tauri::command]
async fn browser_add(app: A<'_>) -> R<bool> {
    #[cfg(windows)]
    {
        let start = std::env::var_os("ProgramFiles").map(std::path::PathBuf::from).unwrap_or_default();
        let Some(exe) = os::pick_file(&start, "EXE", "*.exe") else { return Ok(false) };
        browser_add_exe(app.inner(), &exe)?;
        register_bridge();
        Ok(true)
    }
    #[cfg(unix)]
    {
        let _ = app;
        Err("not-supported".into())
    }
}

#[cfg(windows)]
pub fn browser_add_exe(app: &App, exe: &std::path::Path) -> R<()> {
    use gdm_bridge::added;
    if gdm_bridge::browsers::known(exe) {
        return Err("browser-known".into());
    }
    let b = added::identify(exe, added::product_name(exe))?;
    let mut v = added::load(&app.data);
    v.retain(|x| x.key() != b.key());
    if v.iter().filter(|x| !x.hidden).count() >= 20 {
        return Err("too-many".into());
    }
    v.push(b);
    added::save(&app.data, &v)
}

#[tauri::command]
fn browser_forget(app: A, browser: String) -> R<()> {
    let mut v = gdm_bridge::added::load(&app.data);
    v.iter_mut().filter(|b| b.key() == browser).for_each(|b| b.hidden = true);
    gdm_bridge::added::save(&app.data, &v)
}

/// GDM writes the browsers' native-messaging entries itself on every start (idempotent): macOS / Linux have no per-user
/// installer step, and on Windows a failed NSIS step (it ignores the exit code) was never repaired, so no browser could
/// reach GDM. A debug bridge refuses to register (main.rs). A run on a GDM_DATA folder (tests, a second copy) leaves the
/// browsers pointing at the installed copy.
fn register_bridge() {
    let bridge = format!("gdm-bridge{}", std::env::consts::EXE_SUFFIX);
    if let Some(b) = std::env::current_exe().ok().filter(|_| std::env::var_os("GDM_DATA").is_none()).and_then(|e| e.parent().map(|d| d.join(&bridge)))
    {
        let mut c = std::process::Command::new(b);
        c.arg("register").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW
        let _ = c.spawn();
    }
}

#[tauri::command]
async fn update_check(app: A<'_>) -> R<()> {
    #[cfg(not(feature = "store"))]
    if let Some(h) = HANDLE.get() {
        check_update(h, app.inner(), true).await;
    }
    let _ = app;
    Ok(())
}

#[tauri::command]
async fn update_restart(app: A<'_>) -> R<()> {
    #[cfg(not(feature = "store"))]
    install_update(app.inner()).await;
    let _ = app;
    Ok(())
}

fn set_update(f: impl FnOnce(&mut update::Status)) {
    f(&mut lock(&UPDATE));
}

#[cfg(not(feature = "store"))]
static CHECKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// single flight (council G6): two overlapping checks could stage a lower version after a higher one
#[cfg(not(feature = "store"))]
async fn check_update(h: &AppHandle, app: &Arc<App>, manual: bool) {
    use std::sync::atomic::Ordering::SeqCst;
    if CHECKING.swap(true, SeqCst) {
        return;
    }
    check_update_inner(h, app, manual).await;
    CHECKING.store(false, SeqCst);
}

#[cfg(not(feature = "store"))]
async fn check_update_inner(h: &AppHandle, app: &Arc<App>, manual: bool) {
    use tauri_plugin_updater::UpdaterExt;
    let (mode, channel, seen) = {
        let s = lock(&app.settings);
        (s.update_mode.clone(), s.update_channel.clone(), s.highest_seen.clone())
    };
    if cfg!(debug_assertions) {
        // a debug build would install the released GDM over the installed one
        return set_update(|u| (u.state, u.error) = (update::State::Idle, Some("debug build: no updates".into())));
    }
    if (mode == "off" && !manual) || matches!(lock(&UPDATE).state, update::State::Downloading | update::State::Ready | update::State::Installing) {
        return;
    }
    set_update(|u| {
        u.state = update::State::Checking;
        u.error = None;
    });
    lock(&app.settings).last_check = gdm_core::store::now();
    let _ = app.save_settings();
    let fetch = async {
        let c = gdm_core::net::client(Arc::new(Default::default()), false, Duration::from_secs(30))?;
        let get = |u: String| {
            let c = c.clone();
            async move {
                let mut r = c.get(u).send().await.map_err(|e| e.to_string())?;
                if !r.status().is_success() {
                    return Err(format!("http {}", r.status()));
                }
                // capped while streaming, not after buffering
                let mut b = Vec::new();
                while let Some(chunk) = r.chunk().await.map_err(|e| e.to_string())? {
                    if b.len() + chunk.len() > 256 * 1024 {
                        return Err("manifest too large".to_string());
                    }
                    b.extend_from_slice(&chunk);
                }
                Ok(b)
            }
        };
        let body = get(update::MANIFEST_URL.to_string()).await?;
        let sig = get(format!("{}.sig", update::MANIFEST_URL)).await?;
        Ok::<_, String>((body, String::from_utf8_lossy(&sig).to_string()))
    };
    let (body, sig) = match fetch.await {
        Ok(v) => v,
        Err(e) => return set_update(|u| (u.state, u.error) = (update::State::Idle, Some(e))),
    };
    let m = match update::verify_manifest(&body, &sig, update::PUBKEY, gdm_core::store::now(), &channel, &seen) {
        Ok(m) => m,
        Err(update::Reject::NotNewer) => return set_update(|u| u.state = update::not_newer_state(&seen)),
        Err(e) => return set_update(|u| (u.state, u.error) = (update::State::Idle, Some(format!("refused: {e:?}")))),
    };
    set_update(|u| {
        u.version = Some(m.version.clone());
        u.security = m.security;
        u.notes_km = m.notes_km.clone();
        u.notes_en = m.notes_en.clone();
        u.state = if mode == "notify" && !manual { update::State::Available } else { update::State::Downloading };
    });
    if mode == "notify" && !manual {
        return;
    }
    let res = async {
        let up = h.updater().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())?.ok_or("no update")?;
        if !m.binds(&update::platform_key(), &up.version, up.download_url.as_str(), &up.signature) {
            return Err(format!("refused: the updater's {} is not the installer the signed manifest names ({})", up.version, m.version));
        }
        set_update(|u| u.state = update::State::Verifying);
        let bytes = up.download(|_, _| {}, || {}).await.map_err(|e| e.to_string())?; // minisign checked by Tauri
        Ok::<_, String>((up, bytes))
    };
    match res.await {
        Ok(staged) => {
            *lock(&STAGED) = Some(staged);
            {
                let mut st = lock(&app.settings);
                if update::vkey(&m.version) > update::vkey(&st.highest_seen) {
                    st.highest_seen = m.version.clone(); // never lowered
                    st.update_failures = 0; // two failed installs stop that version, not every later one
                }
            }
            let _ = app.save_settings();
            set_update(|u| u.state = update::State::Ready);
        }
        Err(e) => set_update(|u| (u.state, u.error) = (update::State::Idle, Some(e))),
    }
}

/// U-02: pause every job (each keeps its last checkpoint), then hand over to the NSIS installer (passive);
/// Tauri exits the process. On failure the old version keeps running with a banner (§07 Failed install).
#[cfg(not(feature = "store"))]
async fn install_update(app: &Arc<App>) {
    let Some((up, bytes)) = lock(&STAGED).take() else { return };
    set_update(|u| u.state = update::State::Installing);
    app.pause_for_update().await;
    #[cfg(windows)]
    let res: Result<(), String> = {
        let _ = up; // Tauri verified the minisign signature of `bytes`; GDM runs them itself (U-06)
        update::stage_and_hold(&app.data.join("updates"), &bytes).and_then(|(held, path)| {
            update::launch_held(&path)?;
            drop(held); // the installer has opened its own image (share READ) before we let go
            std::process::exit(0)
        })
    };
    // macOS / Linux: the bytes Tauri verified (minisign) and GDM bound to its signed manifest replace the .app /
    // AppImage in place; then GDM restarts
    #[cfg(unix)]
    let res: Result<(), String> = up.install(&bytes).map_err(|e| e.to_string()).map(|()| {
        if let Some(h) = HANDLE.get() {
            h.restart();
        }
    });
    if let Err(e) = res {
        let n = {
            let mut s = lock(&app.settings);
            s.update_failures += 1;
            s.update_failures
        };
        let _ = app.save_settings();
        app.resume_interrupted(); // this GDM goes on, and so do its downloads
        set_update(|u| (u.state, u.error) = (update::State::Failed, Some(format!("{e} ({n})"))));
    }
}

fn tray_labels(lang: &str) -> [&'static str; 10] {
    if lang == "en" {
        ["Add link…", "Open GDM", "Pause all", "Resume all", "Speed limit", "Settings", "Exit", "Drop target", "Start main queue", "Stop main queue"]
    } else {
        ["បន្ថែមតំណ…", "បើក GDM", "ផ្អាកទាំងអស់", "បន្តទាំងអស់", "កំណត់ល្បឿន", "ការកំណត់", "ចាកចេញ", "ផ្ទាំងទម្លាក់តំណ", "ចាប់ផ្ដើមជួរមេ", "បញ្ឈប់ជួរមេ"]
    }
}

/// tray menu (v2 mockup e): Add link…, Open GDM | Pause all, Resume all | Start / Stop main queue | Speed limit, Drop target (ticked = on) | Settings, Exit
fn rebuild_tray(h: &AppHandle, app: &App) -> tauri::Result<()> {
    use tauri::menu::{CheckMenuItem, PredefinedMenuItem};
    let (lang, on, drop) = {
        let s = lock(&app.settings);
        (s.lang.clone(), s.limit_on, s.drop_target)
    };
    let l = tray_labels(&lang);
    let menu = Menu::with_items(
        h,
        &[
            &MenuItem::with_id(h, "add", l[0], true, None::<&str>)?,
            &MenuItem::with_id(h, "open", l[1], true, None::<&str>)?,
            &PredefinedMenuItem::separator(h)?,
            &MenuItem::with_id(h, "pause", l[2], true, None::<&str>)?,
            &MenuItem::with_id(h, "resume", l[3], true, None::<&str>)?,
            &PredefinedMenuItem::separator(h)?,
            &MenuItem::with_id(h, "qstart", l[8], true, None::<&str>)?,
            &MenuItem::with_id(h, "qstop", l[9], true, None::<&str>)?,
            &PredefinedMenuItem::separator(h)?,
            &CheckMenuItem::with_id(h, "limit", l[4], true, on, None::<&str>)?,
            &CheckMenuItem::with_id(h, "drop", l[7], true, drop, None::<&str>)?,
            &PredefinedMenuItem::separator(h)?,
            &MenuItem::with_id(h, "settings", l[5], true, None::<&str>)?,
            &MenuItem::with_id(h, "quit", l[6], true, None::<&str>)?,
        ],
    )?;
    if let Some(t) = h.tray_by_id("gdm") {
        t.set_menu(Some(menu))?;
        // I-01: the tray says when the clipboard is being watched
        let tip = match (lock(&app.settings).clipboard, lang == "en") {
            (true, true) => "Galaxy Download Manager (watching the clipboard)",
            (true, false) => "Galaxy Download Manager (កំពុងមើល clipboard)",
            _ => "Galaxy Download Manager",
        };
        t.set_tooltip(Some(tip))?;
    }
    Ok(())
}

/// the main window's behaviour: closing hides it (§07); a WebView2 process failure rebuilds it (council G7,
/// ADR-1: the engine keeps downloading through a WebView crash, the window must come back too)
#[cfg_attr(not(windows), allow(unused_variables))]
fn attach_main(h: &AppHandle, w: &tauri::WebviewWindow) {
    fit_to_screen(w);
    #[cfg(windows)]
    popup::no_alt_menu(w);
    let w2 = w.clone();
    w.on_window_event(move |e| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = e {
            // closing the window is not quitting (§07): GDM stays in the tray
            api.prevent_close();
            // minimized by Windows (Win+D, Win+M) and closed from the taskbar: tao does not know it is minimized,
            // hides it without that bit, and it came back from the tray as an 83x28 strip. Told first, it is restored
            if w2.is_minimized().unwrap_or(false) {
                let _ = w2.minimize();
            }
            let _ = w2.hide();
        }
    });
    // WebView2 only: WKWebView / WebKitGTK reload a crashed web process inside the same view
    #[cfg(windows)]
    let h2 = h.clone();
    #[cfg(windows)]
    let _ = w.with_webview(move |pw| unsafe {
        use webview2_com::ProcessFailedEventHandler;
        let Ok(core) = pw.controller().CoreWebView2() else { return };
        let mut token = 0i64;
        let h3 = h2.clone();
        let _ = core.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, _| {
                let h4 = h3.clone();
                let _ = h3.run_on_main_thread(move || rebuild_main(&h4));
                Ok(())
            })),
            &mut token,
        );
    });
}

#[cfg(windows)]
fn wv_log(h: &AppHandle, m: &str) {
    if let Some(a) = h.try_state::<Arc<App>>() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(a.data.join("webview.log")) {
            let _ = writeln!(f, "{} {m}", gdm_core::store::now());
        }
    }
}

#[cfg(windows)]
static REBUILDS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// a new main window from the same config; it reads all state from the engine again (no job is touched)
#[cfg(windows)]
fn rebuild_main(h: &AppHandle) {
    use std::sync::atomic::Ordering;
    if REBUILDS.fetch_add(1, Ordering::SeqCst) > 20 {
        return; // a WebView that keeps dying: stop trying (downloads continue; the tray still works)
    }
    let visible = h.get_webview_window("main").and_then(|w| w.is_visible().ok()).unwrap_or(false);
    wv_log(h, "process failed: rebuilding the main window");
    if let Some(w) = h.get_webview_window("main") {
        let _ = w.destroy();
    }
    // the label is free only once the old window is gone (destroy is asynchronous)
    let h2 = h.clone();
    std::thread::spawn(move || {
        for _ in 0..50 {
            if h2.get_webview_window("main").is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let h3 = h2.clone();
        let _ = h2.run_on_main_thread(move || {
            let Some(cfg) = h3.config().app.windows.iter().find(|c| c.label == "main").cloned() else { return };
            match tauri::WebviewWindowBuilder::from_config(&h3, &cfg).and_then(|b| b.build()) {
                Ok(w) => {
                    attach_main(&h3, &w); // before show: fits the window to the screen first
                    if visible {
                        let _ = w.show();
                    }
                    wv_log(&h3, "main window rebuilt");
                }
                Err(e) => wv_log(&h3, &format!("rebuild failed: {e}")),
            }
        });
    });
}

/// "exit GDM when the queue is done" and the CLI /q
pub fn request_quit() {
    if let Some(h) = HANDLE.get() {
        if let Some(a) = h.try_state::<Arc<App>>() {
            quit(h, a.inner().clone());
        }
    }
}

/// A panic leaves a line in `crash.log` next to the data (the window app has no console, so it used to vanish
/// with nothing to attach to an issue). At most 256 KiB, then the file starts over as crash.log.old. Only the
/// version, place and message are written, and anything that looks like a link is cut to its host (links may
/// carry tokens).
fn crash_log(path: std::path::PathBuf) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let line = format!(
            "{} GDM {} panic at {}: {}\n",
            chrono::Utc::now().to_rfc3339(),
            env!("CARGO_PKG_VERSION"),
            info.location().map(|l| l.to_string()).unwrap_or_default(),
            // a bug in the redaction must never panic inside the panic hook (that aborts): withhold instead
            std::panic::catch_unwind(|| redact(&msg)).unwrap_or_else(|_| "<message withheld>".into()).chars().take(500).collect::<String>()
        );
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 256 * 1024) {
            let _ = std::fs::rename(&path, path.with_extension("log.old"));
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            use std::io::Write;
            let _ = f.write_all(line.as_bytes());
        }
        prev(info);
    }));
}

/// every http(s) link in a text becomes scheme://host/… (no path, query or user info)
fn redact(s: &str) -> String {
    // a message that names a secret (or a Debug-printed Url / header) is not written at all
    let low = s.to_ascii_lowercase();
    if ["password", "token", "authorization", "cookie", "secret", "query: some", "username:"].iter().any(|k| low.contains(k)) {
        return "<message withheld: may contain a secret>".into();
    }
    // every "scheme://..." anywhere (quoted, in brackets, any scheme) keeps only its host; the link runs to the
    // next whitespace (a comma or quote inside a query must not let the rest of it through)
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("://") {
        // the scheme: the ASCII letters/digits/+.- right before "://" (char-boundary safe: they are all 1 byte)
        let scheme_len = rest[..i].chars().rev().take_while(|c| c.is_ascii_alphanumeric() || "+.-".contains(*c)).count();
        let start = i - scheme_len;
        out.push_str(&rest[..start]);
        let scheme = &rest[start..i];
        let after = &rest[i + 3..];
        let end = after.find(char::is_whitespace).unwrap_or(after.len());
        let authority = after[..end].split(['/', '?', '#']).next().unwrap_or("");
        let host: String = authority // never user:password@, never a trailing quote or bracket
            .rsplit('@')
            .next()
            .unwrap_or("")
            .chars()
            .take_while(|c| c.is_alphanumeric() || ".-:[]".contains(*c))
            .collect();
        out.push_str(&format!("{scheme}://{host}/…"));
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

fn quit(h: &AppHandle, app: Arc<App>) {
    let h = h.clone();
    tauri::async_runtime::spawn(async move {
        #[cfg(not(feature = "store"))]
        if lock(&STAGED).is_some() {
            install_update(&app).await; // §07: "on quit" installs a staged update
        }
        app.pause_quit().await;
        h.exit(0);
    });
}

fn notifier(h: AppHandle, app: &Arc<App>) {
    let a2 = Arc::downgrade(app);
    *lock(&app.notify) = Some(Arc::new(move |t: &app::Toast| {
        use tauri_plugin_notification::NotificationExt;
        // v2: the "Download complete" window instead of the OS notification (push_toast already dropped it when silent)
        let done_view = a2.upgrade().is_some_and(|a| lock(&a.settings).show_done);
        if done_view && matches!(t.kind.as_str(), "complete" | "unprotected") && !t.id.is_empty() && popup::open_done(&h, &t.id) {
            return;
        }
        // the in-app toast shows it only when the window is really in front (minimized still counts as "visible")
        let seen = h
            .get_webview_window("main")
            .is_some_and(|w| w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(true) && w.is_focused().unwrap_or(false));
        if seen {
            return;
        }
        let km = a2.upgrade().map(|a| lock(&a.settings).lang != "en").unwrap_or(true);
        let needs =
            if km { format!("ឯកសារ {} ត្រូវការអ្នក", t.name) } else { format!("{} files need you", t.name) };
        // the same words as the in-app toast (locales toast.*); kinds that need the window to act on are not sent
        let (title, body) = match (t.kind.as_str(), km) {
            ("complete" | "unprotected", true) => ("បានទាញ", t.name.as_str()),
            ("complete" | "unprotected", false) => ("Downloaded", t.name.as_str()),
            ("blocked", true) => ("ត្រូវ antivirus រារាំង", t.name.as_str()),
            ("blocked", false) => ("Blocked by antivirus", t.name.as_str()),
            ("failed", true) => ("ការផ្ទៀងផ្ទាត់មិនត្រូវ", t.name.as_str()),
            ("failed", false) => ("Verification failed", t.name.as_str()),
            ("error", true) => ("មិនអាចធ្វើបានទេ", t.name.as_str()),
            ("error", false) => ("Could not finish", t.name.as_str()),
            ("queue-done", true) => ("ជួរបានបញ្ចប់", ""),
            ("queue-done", false) => ("Queue finished", ""),
            ("queue-needs-you", _) => ("Galaxy Download Manager", needs.as_str()),
            ("info", km) => {
                let msg = match (t.name.as_str(), km) {
                    ("quota-reached", true) => "អស់កូតាទាញយកហើយ៖ ការទាញយកត្រូវផ្អាករហូតដល់ចប់រយៈពេល",
                    ("quota-reached", false) => "Download quota reached: downloads are paused until the period ends",
                    ("action-skipped", true) => "ការបិទ ឬដេកកុំព្យូទ័រត្រូវបានបោះបង់ ព្រោះនៅមានការទាញយកកំពុងដំណើរការ",
                    ("action-skipped", false) => "The shutdown or sleep was cancelled because downloads are still running",
                    _ => return, // e.g. sync waiting on a metered connection: nothing to do about it now
                };
                ("Galaxy Download Manager", msg)
            }
            _ => return,
        };
        let _ = h.notification().builder().title(title).body(body).show();
    }));
}

pub fn run() {
    // I-02: `gdm.exe /d URL ...` is a pipe client of the running GDM (started in the tray if needed), then exits
    let argv: Vec<String> = std::env::args().collect();
    if let Some(m) = cli::parse(&argv) {
        std::process::exit(cli::main(m));
    }
    let background = argv.iter().any(|a| a == "--background");
    let data = app::data_dir();
    crash_log(data.join("crash.log"));
    #[cfg(unix)]
    if let Err(e) = app::private_dir(&data) {
        eprintln!("GDM cannot use its data folder: {e}");
        os::alert(
            "Galaxy Download Manager",
            &format!(
                "GDM មិនអាចប្រើថតទិន្នន័យរបស់វាបានទេ។
GDM cannot use its data folder.

{e}"
            ),
        );
        std::process::exit(1);
    }
    let fresh = !data.join("settings.json").exists();
    let app = match App::open(&data) {
        Ok(a) => a,
        Err(e) => {
            // a windowed build has no console: eprintln alone made GDM vanish without a word
            eprintln!("GDM cannot open its data folder: {e}");
            let text = format!(
                "GDM មិនអាចបើកទិន្នន័យរបស់វាបានទេ ហើយនឹងបិទ។
GDM cannot open its data and will close.

{}
{e}",
                data.display()
            );
            os::alert("Galaxy Download Manager", &text);
            std::process::exit(1);
        }
    };
    // the pipe opens before Tauri and WebView2 start (a cold start took seconds): what arrives before the windows
    // exist waits in EARLY and is replayed at the end of setup
    if let Err(e) = pipe::serve(app.clone(), tauri::async_runtime::handle()) {
        *lock(&app.banner) = Some(e); // B-02: never serve on a pipe someone else owns
    }
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|h, _args, _cwd| {
            if let Some(a) = h.try_state::<Arc<App>>() {
                show_main(a.inner(), false);
            }
        }))
        // remember where the window was and how big, nothing else: the default also restores DECORATIONS, so a
        // state saved by a build with the Windows frame put the native title bar back over GDM's own one
        // (owner 2026-11-14), and VISIBLE would fight the tray start
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(
                    tauri_plugin_window_state::StateFlags::SIZE
                        | tauri_plugin_window_state::StateFlags::POSITION
                        | tauri_plugin_window_state::StateFlags::MAXIMIZED,
                )
                .with_denylist(&["dl-0", "dl-1", "dl-2", "dl-3"])
                .build(),
        )
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, Some(vec!["--background"])));
    #[cfg(not(feature = "store"))]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    builder
        .manage(app.clone())
        .invoke_handler(tauri::generate_handler![
            drop_links,
            list_page,
            list_counts,
            list_ids,
            rows_get,
            bulk,
            tick,
            settings_get,
            settings_set,
            browser_proxy_use,
            pick_download_dir,
            folder_check,
            add_url,
            info_confirm,
            info_cancel,
            job_start,
            job_pause,
            job_remove,
            job_open,
            job_folder,
            job_drag,
            job_page,
            job_desc,
            job_conns,
            job_limit,
            job_allow_private,
            job_detail,
            pause_all,
            resume_all,
            open_link,
            add_extension,
            browsers,
            browser_add,
            browser_forget,
            update_check,
            update_restart,
            queue_list,
            queue_put,
            queue_start,
            queue_stop,
            queue_cancel_action,
            hook_set,
            sound_pick,
            sound_test,
            import_pick,
            import_commit,
            export_pick,
            batch_preview,
            batch_add,
            grab_run,
            grab_progress,
            grab_cancel,
            grab_browser_open,
            grab_browser_state,
            grab_browser_take,
            grab_browser_close,
            grab_pick_dir,
            grab_add,
            grab_projects,
            grab_project_open,
            grab_project_save,
            grab_project_delete,
            grab_project_set,
            refresh_start,
            refresh_paste,
            refresh_candidate,
            refresh_decide,
            login_list,
            login_set,
            catch_default,
            login_delete,
            windows_login_allow,
            windows_login_forget,
            proxy_login_set,
            media_probe,
            media_start,
            components_state,
            components_install,
            category_pick_dir,
            known_types,
            job_set_url,
            job_move,
            job_rename,
            job_again,
            job_after,
            popup_close,
            show_main_job,
            pick_job_dir,
            popup_open,
            zip_list
        ])
        .setup(move |tapp| {
            let h = tapp.handle().clone();
            let _ = HANDLE.set(h.clone());
            notifier(h.clone(), &app);
            // a new install starts with Windows (default on): the Run entry is written once, here; later only
            // when the switch changes (apply_settings). A run on a GDM_DATA folder (tests, a second copy) never
            // takes the real install's Run entry
            // (Windows: also when the entry is gone while the switch says on: an uninstall removed it and kept
            // the settings. Task Manager's "Disable" keeps the entry, so the user's choice there is never undone.)
            #[cfg(windows)]
            let fresh = fresh || !os::autostart_present();
            if fresh && !cfg!(debug_assertions) && std::env::var_os("GDM_DATA").is_none() && lock(&app.settings).autostart {
                #[cfg(windows)]
                let r = os::set_autostart(true);
                #[cfg(unix)]
                let r = {
                    use tauri_plugin_autostart::ManagerExt;
                    h.autolaunch().enable().map_err(|e| e.to_string())
                };
                if r.is_err() {
                    lock(&app.settings).autostart = false;
                }
                let _ = app.save_settings();
            }
            // the wake tasks too: an uninstall removes them, and a task an older GDM wrote had a 5 minute limit
            os::sync_wake_tasks(&[], &lock(&app.settings).queues.clone());
            register_bridge();
            let tray_menu = Menu::with_items(&h, &[&MenuItem::with_id(&h, "open", "GDM", true, None::<&str>)?])?;
            let a2 = app.clone();
            TrayIconBuilder::with_id("gdm")
                .icon(tapp.default_window_icon().cloned().ok_or("no icon")?)
                .tooltip("Galaxy Download Manager")
                .menu(&tray_menu)
                .on_menu_event(move |h, ev| match ev.id().as_ref() {
                    "open" => show_main(&a2, false),
                    "add" => show_main_nav(&a2, "add".into(), false),
                    "settings" => show_main_nav(&a2, "settings".into(), false),
                    "pause" => {
                        let a = a2.clone();
                        tauri::async_runtime::spawn(async move { a.pause_all(true).await });
                    }
                    "qstart" => {
                        let _ = a2.queue_start_by_hand("main");
                    }
                    "qstop" => {
                        let a = a2.clone();
                        tauri::async_runtime::spawn(async move { a.queue_stop("main").await });
                    }
                    "limit" => {
                        {
                            let mut s = lock(&a2.settings);
                            s.limit_on = !s.limit_on;
                            if s.limit_on && s.limit_kbps == 0 {
                                s.limit_kbps = 512;
                            }
                        }
                        let _ = a2.save_settings();
                        a2.apply_limit();
                        a2.bump(); // the window re-reads its settings (the footer pill shows the new state)
                        let _ = rebuild_tray(h, &a2);
                    }
                    "drop" => {
                        {
                            let mut s = lock(&a2.settings);
                            s.drop_target = !s.drop_target;
                        }
                        let _ = a2.save_settings();
                        a2.bump(); // Settings shows the same switch
                        droptarget::sync(h, &a2);
                        let _ = rebuild_tray(h, &a2);
                    }
                    "resume" => {
                        let _ = a2.resume_paused();
                    }
                    "quit" => quit(h, a2.clone()),
                    _ => {}
                })
                .on_tray_icon_event({
                    let a3 = app.clone();
                    move |_, ev| {
                        if matches!(ev, tauri::tray::TrayIconEvent::DoubleClick { .. }) {
                            show_main(&a3, false);
                        }
                    }
                })
                .build(&h)?;
            rebuild_tray(&h, &app)?;
            droptarget::sync(&h, &app);
            if let Some(w) = h.get_webview_window("main") {
                attach_main(&h, &w); // fits the window to the screen before it is first seen
                if !background {
                    let _ = w.show();
                }
            }
            // dl-0 waits hidden, so the first capture shows at once
            let _ = popup::build(&h, 0);
            app.resume_interrupted();
            // I-01: clipboard monitor (reads nothing while off); a URL opens the Download Info dialog, unstarted
            let (ac, ao) = (Arc::downgrade(&app), Arc::downgrade(&app));
            clip::spawn(
                Box::new(move || {
                    ac.upgrade().and_then(|a| {
                        let video = components::has(&a.data, &components::exe("yt-dlp"));
                        let s = lock(&a.settings);
                        s.clipboard.then(|| (s.catch_exts.clone(), video))
                    })
                }),
                Box::new(move |u, is_video| {
                    if let Some(a) = ao.upgrade() {
                        if is_video {
                            // a copied video page: ask in the app (quality flow), never start by itself
                            a.push_toast("video-link", "", &u);
                            return;
                        }
                        if let Some(id) = a.unfinished_job(&u) {
                            capture(&a, &id);
                        } else if let Ok(id) = a.add_and_start(&u, None, None, vec![], false, false) {
                            lock(&a.pending).push(id.clone());
                            capture(&a, &id);
                        }
                    }
                }),
            );
            // queue scheduler: every second (schedules use wall time, countdowns use Instant)
            let aq = app.clone();
            tauri::async_runtime::spawn(async move {
                let mut last = chrono::Utc::now() - chrono::Duration::seconds(90);
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    let now = chrono::Utc::now();
                    aq.quota_tick().await;
                    aq.queue_tick(now, last).await;
                    #[cfg(windows)]
                    if aq.working() {
                        os::stay_awake();
                    }
                    last = now;
                }
            });
            // backups + updater timer (§07: daily, at start after a minute, never more often than 6 h)
            let (a3, h2) = (app.clone(), h.clone());
            tauri::async_runtime::spawn(async move {
                let mut idle_since: Option<Instant> = None;
                let t0 = Instant::now();
                loop {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    let _ = lock(&a3.engine.store).backup_if_due();
                    #[cfg(not(feature = "store"))]
                    {
                        let (mode, last) = {
                            let s = lock(&a3.settings);
                            (s.update_mode.clone(), s.last_check)
                        };
                        let age = gdm_core::store::now() - last;
                        if mode != "off" && t0.elapsed() > Duration::from_secs(60) && age > 6 * 3600 {
                            check_update(&h2, &a3, false).await;
                        }
                        idle_since = if !a3.busy() { idle_since.or(Some(Instant::now())) } else { None };
                        let ready = lock(&UPDATE).state == update::State::Ready;
                        let failures = lock(&a3.settings).update_failures;
                        let state = if ready { update::State::Ready } else { update::State::Idle };
                        if update::may_install(&state, &mode, failures, a3.running(), idle_since.map(|t| t.elapsed())) {
                            install_update(&a3).await;
                        }
                    }
                    #[cfg(feature = "store")]
                    {
                        let _ = (&h2, &mut idle_since, t0);
                        set_update(|u| u.state = update::State::Store);
                    }
                }
            });
            // what the pipe asked for while the windows were being made
            let early = lock(&EARLY).take().unwrap_or_default(); // the lock is let go before the replay takes it again
            for r in early {
                match r {
                    Early::Main => show_main(&app, true),
                    Early::Capture(id) => capture(&app, &id),
                }
            }
            Ok(())
        })
        .run(context())
        .expect("error while running GDM");
}

/// a debug build is its own app: single-instance mutex, WebView2 data and window state follow the identifier,
/// so `pnpm tauri dev` and the installed GDM run side by side instead of the dev window swallowing the
/// installed one (owner 2026-11-14: the browser caught nothing while a dev build ran)
fn context() -> tauri::Context<tauri::Wry> {
    let mut ctx = tauri::generate_context!();
    if cfg!(debug_assertions) {
        ctx.config_mut().identifier.push_str(".dev");
    }
    ctx
}

#[cfg(test)]
mod crash_tests {
    #[test]
    fn a_window_bigger_than_the_screen_fits_and_one_that_fits_stays() {
        let area = (0, 0, 1920, 1032); // 1920x1080 at 150% minus the taskbar, physical
        assert_eq!(super::fit_rect((100, 50, 1650, 1050), area), Some((100, 0, 1650, 1032))); // 1100x700 at 150%
        assert_eq!(super::fit_rect((300, 200, 1100, 700), area), None);
        assert_eq!(super::fit_rect((1500, 900, 1100, 700), area), Some((820, 332, 1100, 700))); // half off-screen
        assert_eq!(super::fit_rect((-50, -20, 3000, 2000), (1920, 0, 1280, 680)), Some((1920, 0, 1280, 680)));
        // 2nd monitor
    }

    #[test]
    fn links_in_a_panic_message_keep_only_their_host() {
        assert_eq!(super::redact("bad https://u:p@x.com/a?t=abc here"), "bad https://x.com/… here");
        assert_eq!(super::redact("in \"https://x.com/a?sig=1\", and (ftp://h:21/f)"), "in \"https://x.com/… and (ftp://h:21/…");
        assert_eq!(super::redact("https://x.com/a,b?sig=1,2 end"), "https://x.com/… end"); // a comma does not end it
        assert_eq!(super::redact("ទាញ៖https://x.com/a?q=1"), "ទាញ៖https://x.com/…"); // Khmer right before: no panic
        assert_eq!(super::redact("Url { scheme: \"https\", query: Some(\"t=1\") }"), "<message withheld: may contain a secret>");
        assert_eq!(super::redact("bad token=xyz"), "<message withheld: may contain a secret>");
        assert_eq!(super::redact("plain text"), "plain text");
    }
}

#[cfg(test)]
mod grab_session_tests {
    /// an exploration's login reaches the files it found on that origin only (W-01); a browser login's cookies go
    /// with their paths, for each request to pick its own (net::Creds::headers_for)
    #[test]
    fn the_explorations_login_goes_with_its_own_files_only() {
        let job = |u: &str| gdm_core::NewJob { url: u.into(), ..Default::default() };
        let mut jobs = vec![
            job("https://e.com/members/a.zip"),
            job("https://e.com/public/b.zip"),
            job("http://e.com/members/c.zip"),
            job("https://cdn.e.com/members/d.zip"),
            job("https://e.com:8443/members/e.zip"),
        ];
        let ck = |n: &str, p: &str| gdm_core::net::Cookie { name: n.into(), value: "1".into(), path: p.into() };
        let s = super::Session {
            start: "https://e.com/members/".into(),
            headers: vec![("User-Agent".to_string(), "Mozilla/5.0 Edg/1".to_string())],
            cookies: vec![ck("site", "/"), ck("m", "/members/")].into(),
        };
        super::session_for(&mut jobs, &s);
        assert!(jobs[..2].iter().all(|j| j.cookies == s.cookies && j.creds == s.headers), "the site's files, any folder");
        assert!(jobs.iter().all(|j| !j.creds.iter().any(|(k, _)| k.eq_ignore_ascii_case("cookie"))), "never a fixed header");
        assert!(jobs[2..].iter().all(|j| j.creds.is_empty() && j.cookies.is_empty()), "another scheme, host or port: nothing");
        let typed = super::Session {
            start: "https://e.com/".into(),
            headers: vec![("Authorization".into(), "Basic eDp5".into())],
            cookies: Default::default(),
        };
        let mut all = vec![job("https://e.com/public/b.zip")];
        super::session_for(&mut all, &typed);
        assert_eq!(all[0].creds, typed.headers, "a typed login: the whole origin, no cookie");
    }

    /// the browser login's page is the start page's own site, never a login inside its address
    #[test]
    fn the_login_page_is_the_start_pages_own_site() {
        let ok = |s: &str, p: &str| super::login_page(s, p).map(|(_, u)| u.to_string());
        assert_eq!(ok(" https://e.com/a/ ", "").unwrap(), "https://e.com/a/", "empty: the start page");
        assert_eq!(ok("https://e.com/a/", "https://e.com/login?next=/a/").unwrap(), "https://e.com/login?next=/a/");
        for (s, p) in [
            ("https://e.com/", "https://login.e.com/"),
            ("https://e.com/", "http://e.com/login"),
            ("https://e.com/", "https://u:p@e.com/login"),
            ("https://e.com/", "file:///C:/x.html"),
            ("ftp://e.com/", ""),
            ("https://e.com/", "javascript:alert(1)"),
        ] {
            assert!(ok(s, p).is_err(), "{s} {p}");
        }
    }
}
