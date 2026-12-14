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
        if job.is_none_or(|j| lock(&SLOTS)[i].as_deref() == Some(j)) {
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
            let (a, s) = (m.work_area(), m.scale_factor());
            let (pw, ph) = ((W * s) as i32, (H * s) as i32);
            let x = a.position.x + (a.size.width as i32 - pw) / 2;
            let y = a.position.y + (a.size.height as i32 - ph) / 2;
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
        if h.get_webview_window(&label(i)).is_some_and(|w| w.is_visible().unwrap_or(false)) {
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
        let (a, s) = (m.work_area(), m.scale_factor());
        let off = ((GAP + GAP * i as f64) * s) as i32;
        let x = a.position.x + a.size.width as i32 - (W * s) as i32 - off;
        let y = a.position.y + a.size.height as i32 - (H * s) as i32 - off;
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

#[cfg(test)]
mod tests {
    #[test]
    fn only_pool_labels_have_slots() {
        assert_eq!((super::slot_of("dl-0"), super::slot_of("dl-3")), (Some(0), Some(3)));
        assert_eq!((super::slot_of("dl-4"), super::slot_of("main"), super::slot_of("dl-x")), (None, None, None));
    }
}
