// SPDX-License-Identifier: RPL-1.5
//! IDM's drop target (owner 2026-12-14, IDM parity): a small always-on-top tile that takes links dragged from a
//! browser while GDM's main window is hidden or behind it. The tile only collects links: the main window takes
//! them through its next tick and runs the same code as a drop on itself (Download Info, or Add video for a video
//! page), so there is one add path. One switch (Settings › General, tray) opens and closes it through `sync`.
use crate::app::App;
use crate::lock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager, WebviewWindow};

pub const LABEL: &str = "drop";
/// logical px: room for the 32 px icon and a fill that says "drop here"
const SIZE: f64 = 56.0;
/// links waiting for the main window (bounded: a page cannot pile them up)
static LINKS: Mutex<Vec<String>> = Mutex::new(Vec::new());
const MAX: usize = 50;
static MOVES: AtomicU64 = AtomicU64::new(0);

/// open or close the tile to match the setting (startup, Settings, tray: the same path)
pub fn sync(h: &AppHandle, app: &Arc<App>) {
    let on = lock(&app.settings).drop_target;
    match (on, h.get_webview_window(LABEL)) {
        (true, None) => {
            if let Err(e) = build(h, app) {
                eprintln!("drop target: {e}");
            }
        }
        (false, Some(w)) => {
            let _ = w.destroy();
        }
        _ => {}
    }
}

fn build(h: &AppHandle, app: &Arc<App>) -> tauri::Result<()> {
    let w = tauri::WebviewWindowBuilder::new(h, LABEL, tauri::WebviewUrl::App("index.html?w=drop".into()))
        .title("GDM")
        .inner_size(SIZE, SIZE)
        .decorations(false)
        // the tile's rounded corners are its own (CSS); no frame or shadow drawn round it (owner rule 8)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .focused(false)
        .visible(false)
        // the WebView gets the HTML5 drop (the browser's link), like the main window (dragDropEnabled: false)
        .disable_drag_drop_handler()
        .build()?;
    // created with WS_CAPTION, Windows widens it to its minimum (136 px at 100 %): an invisible strip beside the
    // tile would take the clicks meant for what lies under it. A resize after creation is not clamped (measured)
    let _ = w.set_size(tauri::LogicalSize::new(SIZE, SIZE));
    let pos = lock(&app.settings).drop_pos;
    place(&w, pos);
    let _ = w.show();
    let app2 = app.clone();
    w.on_window_event(move |e| {
        if let tauri::WindowEvent::Moved(p) = e {
            remember(&app2, p.x, p.y);
        }
    });
    Ok(())
}

/// where the user left it, if that spot is still wholly on a screen (a monitor may have been unplugged or its
/// resolution or scale changed since); else the bottom-right of the primary screen's work area, above the tray
fn place(w: &WebviewWindow, saved: Option<(i32, i32)>) {
    let mons = w.available_monitors().unwrap_or_default();
    let fits = |x: i32, y: i32| {
        mons.iter().any(|m| {
            let (a, side) = (m.work_area(), (SIZE * m.scale_factor()) as i32);
            x >= a.position.x
                && y >= a.position.y
                && x + side <= a.position.x + a.size.width as i32
                && y + side <= a.position.y + a.size.height as i32
        })
    };
    let at = match saved {
        Some((x, y)) if fits(x, y) => Some((x, y)),
        _ => w.primary_monitor().ok().flatten().map(|m| {
            let (a, s) = (m.work_area(), m.scale_factor());
            let (side, gap) = ((SIZE * s) as i32, (24.0 * s) as i32);
            (a.position.x + a.size.width as i32 - side - gap, a.position.y + a.size.height as i32 - side - gap)
        }),
    };
    if let Some((x, y)) = at {
        let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
    }
}

/// a drag fires Moved for every step: the place is kept at once, written once the tile has rested 500 ms
fn remember(app: &Arc<App>, x: i32, y: i32) {
    lock(&app.settings).drop_pos = Some((x, y));
    let n = MOVES.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    // ponytail: one short sleeping thread per move event; a timer wheel if this ever shows up in a profile
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if MOVES.load(Ordering::SeqCst) == n {
            let _ = app.save_settings();
        }
    });
}

/// the links dropped on the tile: http(s) only, bounded in length and number (they come from a web page)
pub fn take(urls: Vec<String>) -> usize {
    let mut q = lock(&LINKS);
    let before = q.len();
    for u in urls {
        if q.len() >= MAX {
            break;
        }
        let ok = u.len() <= 8192 && url::Url::parse(&u).is_ok_and(|x| matches!(x.scheme(), "http" | "https") && x.host().is_some());
        if ok && !q.contains(&u) {
            q.push(u);
        }
    }
    q.len() - before
}

/// for the main window's tick: the links to add, once
pub fn drain() -> Vec<String> {
    std::mem::take(&mut *lock(&LINKS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_links_are_taken_bounded() {
        drain();
        let n = take(vec![
            "https://example.com/a.zip".into(),
            "javascript:alert(1)".into(),
            "file:///C:/Windows/win.ini".into(),
            "https://example.com/a.zip".into(),
            format!("https://example.com/{}", "x".repeat(9000)),
            "http://example.org/v".into(),
        ]);
        assert_eq!(n, 2);
        assert_eq!(drain(), vec!["https://example.com/a.zip".to_string(), "http://example.org/v".to_string()]);
        assert!(drain().is_empty());
        assert_eq!(take((0..80).map(|i| format!("https://e.com/{i}")).collect()), MAX);
        drain();
    }
}
