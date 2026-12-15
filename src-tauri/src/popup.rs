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
    let (h2, l) = (h.clone(), label(i));
    w.on_window_event(move |e| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = e {
            api.prevent_close();
            close(&h2, &l);
        }
    });
    Ok(w)
}

/// the window is hidden before the slot is emptied: emptied first, a new capture could take slot 0 and then be
/// hidden by this call
fn free(h: &AppHandle, i: usize) {
    if let Some(w) = h.get_webview_window(&label(i)) {
        if i == 0 {
            let _ = w.hide();
            // shown by show_quiet, tao still thinks it is hidden and its hide() changes nothing
            #[cfg(windows)]
            if let Ok(hwnd) = w.hwnd() {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindowAsync(
                        windows::Win32::Foundation::HWND(hwnd.0),
                        windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                    );
                }
            }
        } else {
            let _ = w.destroy();
        }
    }
    lock(&SLOTS)[i] = None;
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
    let _ = w.show();
    let _ = w.unminimize();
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

/// tao's show() activates the window (SW_SHOW); a finished download must not take the keyboard from the user
fn show_quiet(w: &WebviewWindow) {
    #[cfg(windows)]
    if let Ok(hwnd) = w.hwnd() {
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindowAsync, SW_SHOWNOACTIVATE};
        // async: posted to the window's own thread, never a cross-thread wait
        unsafe {
            let _ = ShowWindowAsync(windows::Win32::Foundation::HWND(hwnd.0), SW_SHOWNOACTIVATE);
        }
        return;
    }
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
    (x + aw - w - off, y + ah - h - off)
}

/// top-left for a `w`×`h` (physical) window centred on a work area
pub(crate) fn centre((x, y, aw, ah): (i32, i32, i32, i32), w: i32, h: i32) -> (i32, i32) {
    (x + (aw - w) / 2, y + (ah - h) / 2)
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
    }
}
