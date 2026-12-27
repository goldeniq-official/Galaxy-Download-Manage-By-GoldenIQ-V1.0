// SPDX-License-Identifier: RPL-1.5
//! v2 small download windows (contract §1): a pool dl-0..dl-3, slot -> job id. dl-0 is made hidden at start and
//! only ever hidden; the others are made on demand and destroyed when freed. Window work is never done while
//! SLOTS is locked (a build from another thread waits for the main thread, which may be waiting for SLOTS).
use crate::app::{lock, App};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager, WebviewWindow};

pub const N: usize = 4;
/// one size for every view (src/Popup.tsx POP_W/POP_H, owner 2026-12-14)
const W: f64 = 520.0;
const H: f64 = 388.0;
const GAP: f64 = 24.0;
static SLOTS: Mutex<[Option<String>; N]> = Mutex::new([None, None, None, None]);
/// jobs info_confirm is re-creating under a new id: gc leaves their windows alone until `rebind`
static MOVING: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn label(i: usize) -> String {
    format!("dl-{i}")
}

fn slot_of(label: &str) -> Option<usize> {
    label.strip_prefix("dl-")?.parse().ok().filter(|i| *i < N)
}

pub fn job_of(label: &str) -> Option<String> {
    slot_of(label).and_then(|i| lock(&SLOTS)[i].clone())
}

/// job ids that have a window now (the main window leaves their Download Info to it)
pub fn jobs() -> Vec<String> {
    lock(&SLOTS).iter().flatten().cloned().collect()
}

fn slot_with(job: &str) -> Option<usize> {
    lock(&SLOTS).iter().position(|j| j.as_deref() == Some(job))
}

/// the job's own slot, else the first free one whose old window is gone (a destroy is asynchronous)
fn take(h: &AppHandle, job: &str) -> Option<usize> {
    let mut s = lock(&SLOTS);
    let i = s
        .iter()
        .position(|j| j.as_deref() == Some(job))
        .or_else(|| (0..N).find(|&i| s[i].is_none() && (i == 0 || h.get_webview_window(&label(i)).is_none())))?;
    s[i] = Some(job.to_string());
    Some(i)
}

pub fn build(h: &AppHandle, i: usize) -> tauri::Result<WebviewWindow> {
    let w = tauri::WebviewWindowBuilder::new(h, label(i), tauri::WebviewUrl::App("index.html?w=dl".into()))
        .title("Galaxy Download Manager")
        .inner_size(W, H)
        .decorations(false)
        .resizable(false)
        .maximizable(false)
        .visible(false)
        .focused(false)
        .disable_drag_drop_handler()
        .background_color(tauri::window::Color(4, 6, 12, 255))
        .build()?;
    #[cfg(windows)]
    no_alt_menu(&w);
    let (h2, l) = (h.clone(), label(i));
    w.on_window_event(move |e| {
        // Expanding More can put the action row below the taskbar even when
        // the new height alone fits the monitor. Keep the existing origin
        // whenever possible, including on monitors with negative coordinates.
        if let tauri::WindowEvent::Resized(_) = e {
            if let Some(window) = h2.get_webview_window(&l).filter(|w| w.is_visible().unwrap_or(false)) {
                crate::fit_to_screen(&window);
            }
        }
        if let tauri::WindowEvent::CloseRequested { api, .. } = e {
            api.prevent_close();
            close(&h2, &l);
        }
    });
    Ok(w)
}

/// the window is hidden before the slot is emptied: emptied first, a new capture could take slot 0 and then be
/// hidden by this call. All of it on the main thread at once: what the main thread does itself runs at once, before
/// anything queued for it, so a hide still in the queue could reach a window just shown for another job
fn free(h: &AppHandle, i: usize) {
    if i > 0 {
        if let Some(w) = h.get_webview_window(&label(i)) {
            let _ = w.destroy();
        }
        lock(&SLOTS)[i] = None;
        return;
    }
    let (h2, job) = (h.clone(), lock(&SLOTS)[0].clone());
    let _ = h.run_on_main_thread(move || {
        if lock(&SLOTS)[0] != job {
            return;
        }
        if let Some(w) = h2.get_webview_window(&label(0)) {
            #[cfg(windows)]
            use windows::Win32::UI::WindowsAndMessaging::*;
            // never hidden while minimized: tao's hide() and show() write the style without that bit, and the next
            // capture then stayed at -32000, off every screen
            #[cfg(windows)]
            native(&w, |me| unsafe {
                if IsIconic(me).as_bool() {
                    let _ = ShowWindow(me, SW_SHOWNOACTIVATE);
                }
            });
            let _ = w.hide();
            // shown by show_quiet, tao still thinks it is hidden and its hide() changes nothing
            #[cfg(windows)]
            native(&w, |me| unsafe {
                let _ = ShowWindow(me, SW_HIDE);
            });
        }
        lock(&SLOTS)[0] = None;
    });
}

/// popup_close: frees the slot, the job goes on. `job`: what the window showed; a late close from a window that
/// was given another job since then changes nothing
pub fn release(h: &AppHandle, label: &str, job: Option<&str>) {
    if let Some(i) = slot_of(label) {
        // no job named (a window that showed none): only a slot still empty. dl-0 is shown for a new job before
        // its next tick tells it which, and an Esc then freed the new job's window
        if lock(&SLOTS)[i].as_deref() == job {
            free(h, i);
        }
    }
}

/// a download window may act only on the job it shows; the main window on any
pub fn may_act(label: &str, id: &str) -> bool {
    slot_of(label).is_none() || job_of(label).as_deref() == Some(id)
}

/// X / Esc: the capture view (job still waiting in Download Info) cancels like [Cancel]; any other view hides
pub fn close(h: &AppHandle, label: &str) {
    let Some(i) = slot_of(label) else { return };
    let job = lock(&SLOTS)[i].clone();
    free(h, i);
    if let (Some(id), Some(a)) = (job, h.try_state::<Arc<App>>()) {
        if lock(&a.pending).contains(&id) {
            let a = a.inner().clone();
            tauri::async_runtime::spawn(async move {
                let _ = a.info_cancel(&id).await;
            });
        }
    }
}

pub fn hold(id: &str) {
    lock(&MOVING).push(id.to_string());
}

/// info_confirm gave the job a new id (renamed or moved): its window follows
pub fn rebind(old: &str, new: &str) {
    lock(&MOVING).retain(|m| m != old);
    for j in lock(&SLOTS).iter_mut().filter(|j| j.as_deref() == Some(old)) {
        *j = Some(new.to_string());
    }
}

/// on every tick: slots whose job is gone (removed in the main window, a queue...) are freed
pub fn gc(h: &AppHandle, app: &App) {
    let held: Vec<(usize, String)> = lock(&SLOTS).iter().enumerate().filter_map(|(i, j)| j.clone().map(|j| (i, j))).collect();
    for (i, id) in held {
        if !lock(&MOVING).contains(&id) && app.engine.job(&id).is_err() && lock(&SLOTS)[i].as_deref() == Some(id.as_str()) {
            free(h, i);
        }
    }
}

fn window(h: &AppHandle, i: usize) -> Option<WebviewWindow> {
    h.get_webview_window(&label(i)).or_else(|| build(h, i).ok())
}

/// capture view (A) or a double-click in the main list: centred on the monitor under the cursor, over the
/// browser once, focused. false = all slots busy.
pub fn open_focused(h: &AppHandle, job: &str) -> bool {
    let Some(i) = take(h, job) else { return false };
    let Some(w) = window(h, i) else {
        free(h, i);
        return false;
    };
    if !w.is_visible().unwrap_or(false) {
        let m = h.cursor_position().ok().and_then(|p| h.monitor_from_point(p.x, p.y).ok().flatten()).or_else(|| h.primary_monitor().ok().flatten());
        if let Some(m) = m {
            let s = m.scale_factor();
            let (x, y) = centre(area(&m), (W * s) as i32, (H * s) as i32);
            let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
        }
    }
    let _ = w.unminimize(); // before show(), see `free`
    let _ = w.show();
    let _ = w.set_always_on_top(true);
    let _ = w.set_always_on_top(false);
    let _ = w.set_focus();
    true
}

/// complete view (C): a job that still shows its window keeps it (where the user left it); otherwise a free slot at
/// the bottom-right of the work area of the screen with the mouse, cascaded 24 px per slot, shown without taking focus. false = all slots busy.
pub fn open_done(h: &AppHandle, job: &str) -> bool {
    if let Some(i) = slot_with(job) {
        if let Some(w) = h.get_webview_window(&label(i)).filter(|w| w.is_visible().unwrap_or(false)) {
            // a minimized window counts as visible: the progress shown minimized (settings) comes back up when
            // the file is done, where it was, without taking the keyboard
            if w.is_minimized().unwrap_or(false) {
                show_quiet(&w);
            }
            return true;
        }
    }
    let Some(i) = take(h, job) else { return false };
    let Some(w) = window(h, i) else {
        free(h, i);
        return false;
    };
    // the screen the user works on (the mouse), like the capture window; the primary one only as a fallback
    if let Some(m) =
        h.cursor_position().ok().and_then(|p| h.monitor_from_point(p.x, p.y).ok().flatten()).or_else(|| h.primary_monitor().ok().flatten())
    {
        let s = m.scale_factor();
        let (x, y) = corner(area(&m), (W * s) as i32, (H * s) as i32, ((GAP + GAP * i as f64) * s) as i32);
        let _ = w.set_size(tauri::LogicalSize::new(W, H));
        let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
    }
    show_quiet(&w);
    true
}

/// Alt alone is no command here: these windows have no menu, yet Windows went into its menu mode for one, all of GDM
/// stood still until the next click, and that click was lost. Tauri itself taps Alt when Windows does not let it bring
/// a window to the front. Alt+Space (a key in `l`) and Alt+F4 stay
#[cfg(windows)]
pub fn no_alt_menu(w: &WebviewWindow) {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{SC_KEYMENU, WM_SYSCOMMAND};
    unsafe extern "system" fn sub(h: HWND, m: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
        if m == WM_SYSCOMMAND && w.0 & 0xFFF0 == SC_KEYMENU as usize && l.0 == 0 {
            return LRESULT(0);
        }
        unsafe { DefSubclassProc(h, m, w, l) }
    }
    native(w, |me| unsafe {
        let _ = SetWindowSubclass(me, Some(sub), 1, 0);
    });
}

/// a Win32 call on the window's own thread, in order with tauri's own calls on it (ShowWindowAsync was not in order: a
/// late hide could reach the window after the next capture had shown it)
#[cfg(windows)]
fn native(w: &WebviewWindow, f: impl FnOnce(windows::Win32::Foundation::HWND) + Send + 'static) {
    if let Ok(me) = w.hwnd() {
        let me = me.0 as isize;
        let _ = w.run_on_main_thread(move || f(windows::Win32::Foundation::HWND(me as *mut _)));
    }
}

/// tao's show() activates the window (SW_SHOW); a finished download must not take the keyboard from the user, nor
/// cover the small window they are in: it came up over the [Download] button of the next file, on a laptop's screen
fn show_quiet(w: &WebviewWindow) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN};
        use windows::Win32::UI::WindowsAndMessaging::*;
        let h = w.app_handle().clone();
        native(w, move |me| unsafe {
            let front = GetForegroundWindow();
            let over = (0..N).filter_map(|i| h.get_webview_window(&label(i))?.hwnd().ok()).any(|o| o.0 == front.0 && front != me);
            if !over || IsIconic(me).as_bool() {
                let _ = ShowWindow(me, SW_SHOWNOACTIVATE);
            }
            // Windows puts a window shown without the keyboard under the one another program has in front: the user in
            // the browser never saw it. Topmost for a moment brings it up, still without the keyboard; not over a film,
            // a game or a presentation on the whole screen
            let full = SHQueryUserNotificationState().is_ok_and(|s| [QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, QUNS_PRESENTATION_MODE].contains(&s));
            let after = if over {
                vec![front]
            } else if full {
                vec![]
            } else {
                vec![HWND_TOPMOST, HWND_NOTOPMOST]
            };
            for a in after {
                let _ = SetWindowPos(me, Some(a), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        });
    }
    #[cfg(not(windows))]
    let _ = w.show();
}

/// a monitor's work area as (x, y, width, height) in physical px; a screen left of or above the primary one has a
/// negative x or y, and every screen has its own scale
pub(crate) fn area(m: &tauri::Monitor) -> (i32, i32, i32, i32) {
    let a = m.work_area();
    (a.position.x, a.position.y, a.size.width as i32, a.size.height as i32)
}

/// top-left for a `w`×`h` (physical) window `off` px in from the bottom-right of a work area
pub(crate) fn corner((x, y, aw, ah): (i32, i32, i32, i32), w: i32, h: i32, off: i32) -> (i32, i32) {
    (x + (aw - w - off).max(0), y + (ah - h - off).max(0))
}

/// top-left for a `w`×`h` (physical) window centred on a work area
pub(crate) fn centre((x, y, aw, ah): (i32, i32, i32, i32), w: i32, h: i32) -> (i32, i32) {
    (x + (aw - w).max(0) / 2, y + (ah - h).max(0) / 2)
}

#[cfg(test)]
mod tests {
    use super::{centre, corner};

    #[test]
    fn only_pool_labels_have_slots() {
        assert_eq!((super::slot_of("dl-0"), super::slot_of("dl-3")), (Some(0), Some(3)));
        assert_eq!((super::slot_of("dl-4"), super::slot_of("main"), super::slot_of("dl-x")), (None, None, None));
    }

    /// layouts that exist on real desks: one 1080p screen at 100 %, a 4K screen at 150 % left of it (negative x),
    /// a screen above (negative y); the window lands wholly inside the screen it was asked for
    #[test]
    fn windows_land_inside_the_asked_screen() {
        let screens = [
            (0, 0, 1920, 1040, 1.0),        // primary, taskbar 40 px
            (-3840, -200, 3840, 2100, 1.5), // left, 4K at 150 %
            (0, -1440, 2560, 1440, 1.25),   // above
        ];
        for (x, y, aw, ah, s) in screens {
            let a = (x, y, aw, ah);
            let (w, h) = ((520.0 * s) as i32, (388.0 * s) as i32);
            for slot in 0..4 {
                let off = ((24.0 + 24.0 * slot as f64) * s) as i32;
                let (px, py) = corner(a, w, h, off);
                assert!(px >= x && py >= y && px + w <= x + aw && py + h <= y + ah, "slot {slot} on {a:?}");
                assert_eq!((x + aw - (px + w), y + ah - (py + h)), (off, off), "same gap right and bottom");
            }
            let (cx, cy) = centre(a, w, h);
            assert!((x + aw - (cx + w) - (cx - x)).abs() <= 1 && (y + ah - (cy + h) - (cy - y)).abs() <= 1, "centred on {a:?}");
        }
        assert_eq!(corner((-3840, -200, 3840, 2100), 780, 582, 36), (-816, 1282));
        assert_eq!(corner((-600, 40, 600, 400), 520, 388, 96), (-600, 40));
        assert_eq!(centre((30, -320, 500, 320), 520, 388), (30, -320));
    }
}
