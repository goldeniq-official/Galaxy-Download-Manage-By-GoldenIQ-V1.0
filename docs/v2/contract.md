# GDM v2: work contract

Owner request (GoldenIQ, 2026-12-10): GDM must feel like IDM in daily use and beat it on robustness.
Approved mockups: `design/mockups/v2/` (a, b, c, d, e, akm). Owner chose: the "Download complete" view
opens every time, and can be turned off.

## 1. Small download windows (A → B → C)

- A browser capture never opens the main window. It opens a small window with the capture view (A).
- After **Download**, the same window becomes the progress view (B). When the job completes it becomes the
  complete view (C).
- Labels: a pool `dl-0` … `dl-3`. Rust keeps `slot → job id`. `dl-0` is created hidden at startup, so the
  first capture shows at once. Others are created on demand and closed when freed.
- URL: `index.html?w=dl`. The page calls `popup_job()` to learn its job id (it may change when the slot is
  reused; the page re-asks on every `focus`/`visibilitychange` and when `popup_job` returns a new id).
- Placement: A is centred on the monitor under the cursor and takes focus (over the browser once:
  always-on-top true then false). B stays where A was. C for a job that had no window (started from the main
  window or a queue) takes a free slot at the bottom-right of the work area, stacked 24 px, **without focus**.
  All slots busy: C falls back to the existing OS notification.
- Close (X or Esc): A = `info_cancel` (job removed, as Cancel). B = window hides, download continues, slot freed.
  C = dismiss. **Later** = `info_confirm(later=true)`, window closes.
- Settings (new, default `true`): `show_progress` (A becomes B; off = window closes after Download) and
  `show_done` (C opens; off = OS notification only).
- All four slots busy when a new capture arrives: that capture falls back to today's info Modal in the main
  window (council: four undecided A windows must not block anything). The multi-link batch ("download all
  links") keeps using the main window.
- A slot is freed when its window closes, hides, or its job is removed from anywhere (main window, queue).
  On every `tick` Rust drops slots whose job no longer exists.
- The main window is shown only by: tray Open, tray double-click, single-instance relaunch, `show_main_job`.

### Commands (Rust → used by React)

| command | args | returns |
|---|---|---|
| `popup_job` | – (uses the calling window's label) | `string \| null` |
| `popup_close` | – | `void` (frees the slot, hides/closes the calling window; does not cancel) |
| `show_main_job` | `id` | `void` (shows main, selects the job) |
| `pick_job_dir` | `id` | `string \| null` (folder picker for this job only) |
| `popup_open` | `id` | `void` (opens a slot for this job in its current view, focused; used by double-click in the main list) |
| `info_confirm` | `id, name, category, later, dir: string \| null` | `string` (new optional `dir`) |

Existing commands the popup also uses: `tick`, `snapshot`, `settings_get`, `info_cancel`, `job_start`,
`job_pause`, `job_remove`, `job_open`, `job_folder`, `job_detail`, `queue_list`, and for B's collapsed
"More" (per-file settings that used to sit in the main window's detail pane, which v2 removes):
`job_conns`, `job_limit`, `job_desc`, `job_page`.

Capability `src-tauri/capabilities/popup.json`: windows `dl-*`, only the commands above plus
`core:window:allow-start-dragging`, `allow-minimize`, `allow-close`. `main.json` stays main-only and gains the
new commands it needs (`show_main_job`, `pick_job_dir`).

`window_state` must not track `dl-*`.

## 2. State

The popup uses the existing 500 ms `tick` poll and `snapshot` (same as main). No new event system.

## 3. One look

- Radius: the v1 look is kept (owner 2026-12-11: "keep the original flavour, fix only what did not fit"). `--r-win: 20px`
  (modals, cards, toasts), `--r-box: 14px` (menus, tips, panels inside a window), `--r-ctl: 12px` (every button, icon-only ones too (a 24 px one is round by that radius; the 34 px Settings close was the one circle, 2026-12-14),
  field, chip, nav item, table row and menu item: one value, the mismatch the owner reported), `--r-xs: 4px` (checkbox,
  kbd, file-type tags, scrollbars). Pills (`--r-pill`) only for the owner's signature shapes: title-bar window
  buttons, segmented tabs, toggles, status banners, the speed chip and progress bars; the main panel's
  24 px shell curve (`--r-shell`, top-left).
- Owner rule 8: no glow, no outline, border, ring or keyline; state by fill/brightness only.
- Khmer and English for every new string (`src/locales/{en,km}.json`).

## 4. Ownership (one agent per area, separate worktree)

| agent | owns |
|---|---|
| R (Rust windows + startup) | `src-tauri/**`, `crates/gdm-bridge/**`, `crates/gdm-core/src/store.rs` |
| U (React UI) | `src/**` except `Settings.tsx`, `Queues.tsx`; `design/tokens.css` |
| S (Settings) | `src/Settings.tsx`, `src/Queues.tsx` and their locale keys (prefix `settings.`/`queues.`) |
| E (extension) | `extension/**` |
| F (engine file support) | `crates/gdm-core/**` except `store.rs`, `crates/gdm-media/**` |

A change outside your area: write it in your report instead of making it.

## 5. Smart Folders (owner request 2026-12-11, name chosen by the lead: "Smart Folders" / "ថតឆ្លាត")

Owner: a place, very easy to find, to see and edit every file-type rule (exe → Programs ...): add a type to a
folder, remove a type so it belongs to no folder, change a folder's location away from Downloads, create new
folders with their own types, full control. When a download is caught, the folder choice splits into "Smart
folder" (default, picked automatically) and "Choose folder". Mockups: design/mockups/v2/smart-folders*.png.

- It is the existing `categories` model, renamed in the UI (no second system). `general` stays first and
  is shown as "Other / ផ្សេងៗ" (files no smart folder takes); it cannot be deleted; types cannot be added
  to it (it takes whatever is not in another folder).
- Sidebar: section "Smart Folders" with a manage (gear) and a new (+) button; entry "Manage smart folders"
  opens the manager view in the main window's content area (not Settings). Settings › Downloads keeps one
  link to it instead of the old table.
- Manager: one card per folder: icon, name (rename inline), folder path + Change folder (native picker,
  category_pick_dir) + Reset to default (clear), file types as chips with × (remove → the type now goes
  to Other), "+ Add type" input (accepts "mkv", ".mkv", "mkv, mp4"), site rules as chips in the same row,
  ⋯ menu: Rename, Delete (custom folders only; its types go to Other). A type lives in ONE folder: adding it
  to another moves it and shows "moved from X · Undo". "New smart folder": name, icon from a fixed set,
  folder (default Downloads\<name>), types.
- Capture window A: segmented "Smart folder | Choose folder". Smart folder: the auto-picked folder with a
  dropdown of all smart folders; when the user picks a different one, a checkbox (off by default) "Always
  put .<ext> files in <folder>" which, if ticked at Download, moves that type to that folder. Choose folder:
  the existing per-job picker.
- Backend validation (settings merge): ids unique and [a-z0-9-]{1,32}; general first and present; at most
  64 folders; names 1..40 chars; an extension in at most one folder (first wins on save); sub sanitized as
  today; dir only via the native picker (as today). New custom folders get sub = sanitized name.
