// SPDX-License-Identifier: RPL-1.5
// Typed wrappers around GDM's Tauri commands. Every command takes a job id or a plain value (X-01, X-02).
// Outside Tauri (Playwright UI tests, `vite --mode test`) a scripted mock backend answers instead.
import { invoke as tauriInvoke } from "@tauri-apps/api/core";

export interface Row {
  id: string;
  name: string;
  url: string;
  dir: string;
  state: string;
  size: number | null;
  done: number;
  unverified: boolean;
  protection: string | null;
  error_code: string | null;
  sha256: string | null;
  description: string | null;
  created_at: number;
  finished_at: number | null;
  /** when it last began to download; null = never */
  tried_at?: number | null;
  category: string;
  dangerous: boolean;
  ext: string;
  queue: string | null;
  qpos: number | null;
  retries: number;
}
export interface Live { id: string; done: number; total: number; speed: number; conns: number; segs: [number, number, number][]; resumable: boolean; rec?: boolean }
export interface Toast { n: number; kind: string; id: string; name: string; dangerous: boolean }
export interface UpdateStatus { state: string; version: string | null; security: boolean; notes_km: string | null; notes_en: string | null; error: string | null }
/** popups: jobs shown in a download window (dl-*), the main window's Info dialog skips them;
 *  nav: one-shot request for the main window ("add", "settings", "job:<id>") from the tray or a download window */
export interface Tick { rev: number; live: Live[]; pending: Row[]; toasts: Toast[]; update: UpdateStatus; banner: string | null; store_build: boolean; popups: string[]; countdown: { id: string; action: string; left: number } | null; job: string | null; nav: string | null; dropped: string[] }
export interface Category { id: string; name_km: string; name_en: string; sub: string; exts: string[]; sites: string[]; dir: string; icon: string }
export interface Settings {
  lang: string; theme: string; onboarded: boolean; download_dir: string; max_conns: number; limit_on: boolean; limit_kbps: number;
  catch_enabled: boolean; catch_mode: "all" | "list"; catch_exts: string[]; catch_min_kb: number; catch_skip: string[]; force_key: string; bypass_key: string;
  show_info: boolean; video_hover: boolean; clipboard: boolean; update_mode: string; update_channel: string; silent: boolean;
  autostart: boolean; columns: string[]; grab_templates: GrabTemplate[]; categories: Category[]; show_progress: boolean; progress_min: boolean; show_done: boolean; drop_target: boolean; drop_pos: [number, number] | null;
  queues: Queue[]; total_conns: number; host_limits: HostLimit[]; quota_mb: number; quota_hours: number;
  proxy: Proxy; sounds: Partial<Record<SoundEvent, string>>; windows_logins: string[];
  user_agent: string; site_agents: { host: string; ua: string }[]; hash_sidecar: boolean;
  /** read-only here: written only by hook_set (queue ids and "scan") */
  hooks?: Record<string, Hook>;
}
export interface Schedule { enabled: boolean; start: string | null; stop: string | null; days: number; date: string | null; every_min: number | null }
export interface Queue {
  id: string; name: string; sync: boolean; max_active: number; retries: number; schedule: Schedule;
  on_done: "none" | "exit" | "sleep" | "hibernate" | "shutdown"; force: boolean; run_hook: boolean;
  speed_kbps: number; quota_mb: number; quota_hours: number; wake: boolean; sync_metered: boolean;
}
export interface QState { active: boolean; manual_stop: boolean; key: string | null; gen: number; countdown: number | null; action: string | null }
export interface Hook { program: string; args: string[] }
/** jobs: the first 1 000 in queue order; n: all of them */
export interface QueueView { def: Queue; state: QState; jobs: string[]; n: number; hook: Hook | null }
/** view: all | unfinished | done | cat:<id> | q:<queue id>; sort: name | size | progress | speed | eta | added */
export interface ListQ { view: string; q: string | null; sort: string | null; desc: boolean }
export interface Counts { all: number; unfinished: number; done: number; cats: Record<string, number> }
/** rows a bulk action applies to: the ids picked, or a whole list view but the ones Ctrl+clicked off */
export type Sel = { k: "ids"; ids: string[] } | { k: "all"; lq: ListQ; except: string[] };
export type BulkAction = "remove" | "removeFile" | "start" | "pause" | "queue";
export interface HostLimit { host: string; conns: number }
export interface Proxy { mode: "none" | "system" | "manual"; http: string; socks: string; bypass: string[]; auth: "none" | "basic" | "windows"; user: string; auth_host: string }
export type SoundEvent = "complete" | "failed" | "queue" | "qstart" | "qstop";
export interface ImportItem { url: string; name: string; referrer: string; description: string }
export interface ImportPreview { count: number; sample: ImportItem[]; has_settings: boolean; skipped: number }
export interface Batch { pattern: string; from: string; to: string; width: number }
// F09 site grabber (G9)
export interface GrabConfig {
  start: string; avoid: string; depth: number; other_depth: number; domains: string; subdomains: boolean; no_parent: boolean;
  include: string; exclude: string; robots: boolean; js: boolean; delay_ms: number; types: string;
  /** IDM "Process Javascript": each page's scripts run in a closed browser; links they build on the start site are added */
  run_js: boolean;
  /** bytes, 0 = no limit (IDM step 4 Advanced); files from the start site only */
  min_size: number; max_size: number; files_site_only: boolean;
  /** globs for files alone; when one is set, include / exclude steer only the pages */
  file_include: string; file_exclude: string;
  /** step 2: "" = the folder, "auto" = each file's own Smart Folder, else a Smart Folder's id; replace = files already there */
  place: string; replace: boolean;
  limits?: { pages: number; requests: number; secs: number };
  /** step 2: save the pages too, links made local (IDM "convert links ... for offline browsing") */
  offline: boolean;
}
/** a template of the user's own: the wizard without start page, folder and login */
export interface GrabTemplate { name: string; cfg: GrabConfig; keep: boolean; hide_dup: boolean; start_now: boolean }
export interface GrabFound { url: string; referrer: string; name: string; size: number | null; dup: boolean }
/** a saved grabber project (IDM "Grabber projects"); `job` = the download a file became */
export interface GrabItem extends GrabFound { on: boolean; job?: string | null }
export interface GrabProject { id: string; name: string; cfg: GrabConfig; dir: string; keep: boolean; hide_dup: boolean; start_now: boolean; files: GrabItem[]; queue: string | null; round: string }
export interface GrabSummary { id: string; name: string; start: string; files: number; on: number; queue: string | null; round: string }
export interface GrabReport { files: GrabFound[]; pages: number; requests: number; bytes: number; stop: string; skipped: { url: string; reason: string }[] }
export interface GrabProgress { pages: number; requests: number; files: number; bytes: number; url: string }
export interface BatchPreview { count: number; first: string[]; needs_confirm: boolean }
export interface RefreshCheck { size: number | null; same_size: boolean; strong: boolean; seam: boolean | null }
export interface Candidate { url: string; check: RefreshCheck | null; error: string | null }
export interface SiteLogin { id: string; prefix: string; user: string }
export interface MediaChoice { label: string; height: number | null; container: string; est_size: number | null }
export interface MediaSub { name: string; lang: string; auto: boolean }
export interface Probe { token: string; title: string; live?: boolean; choices: MediaChoice[]; subs: MediaSub[] }
export interface Detail { url: string; final_url: string | null; referrer: string | null; dir: string; sha256: string | null; segments: [number, number, number][]; history: [string, string | null][]; secs: number | null; limit_kbps: number; after: string }
/** available: GDM can add its extension there today (false = no store item yet: "coming soon") */
export interface Browser { key: string; name: string; installed: boolean; connected: boolean; available: boolean; added?: boolean }
export interface FolderCheck { fs: string; free: number; dir: string }

type Args = Record<string, unknown>;
/** the job this download window shows: popup_close frees the window only while it still holds that job */
let boundJob: string | null = null;
let backend: ((cmd: string, args: Args) => Promise<unknown>) | null = null;

export const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

async function call<T>(cmd: string, args: Args = {}): Promise<T> {
  if (inTauri) return tauriInvoke<T>(cmd, args);
  if (!backend && import.meta.env.MODE === "test") backend = (await import("./mock")).mock;
  if (!backend) throw new Error("GDM backend not available");
  return backend(cmd, args) as Promise<T>;
}

export const api = {
  listPage: (lq: ListQ, offset: number, limit: number, count: boolean) => call<{ rev: number; total: number | null; rows: Row[] }>("list_page", { lq, offset, limit, count }),
  listCounts: () => call<Counts>("list_counts"),
  listIds: (lq: ListQ, offset: number, limit: number) => call<string[]>("list_ids", { lq, offset, limit }),
  rowsGet: (ids: string[]) => call<Row[]>("rows_get", { ids }),
  /** answers with the number of rows; the work goes on in the background (the list shrinks as it goes) */
  bulk: (sel: Sel, action: BulkAction, queue: string | null = null) => call<number>("bulk", { sel, action, queue }),
  tick: (toastAfter: number) => call<Tick>("tick", { toastAfter }),
  settingsGet: () => call<Settings>("settings_get"),
  settingsSet: (patch: Partial<Settings>) => call<Settings>("settings_set", { patch }),
  /** [Use it] on the "browser's proxy" toast: GDM's proxy becomes what that toast (id) showed */
  browserProxyUse: (id: string) => call<Settings>("browser_proxy_use", { id }),
  pickDownloadDir: () => call<string | null>("pick_download_dir"),
  folderCheck: () => call<FolderCheck>("folder_check"),
  addUrl: (url: string, again = false) => call<string>("add_url", { url, again }),
  infoConfirm: (id: string, name: string | null, category: string | null, later: boolean, dir: string | null = null, remember = false) =>
    call<string>("info_confirm", { id, name, category, later, dir, remember }).then((nid) => ((boundJob = boundJob === id ? nid : boundJob), nid)),
  infoCancel: (id: string) => call<void>("info_cancel", { id }),
  start: (id: string, decision?: "restart" | "continue") => call<void>("job_start", { id, decision: decision ?? null }),
  pause: (id: string) => call<void>("job_pause", { id }),
  remove: (id: string, deleteFile: boolean) => call<void>("job_remove", { id, deleteFile }),
  open: (id: string, withApp = false) => call<void>("job_open", { id, with: withApp }),
  folder: (id: string) => call<void>("job_folder", { id }),
  /** the done window's file dragged out to Explorer or an app (Windows; the mouse button must still be down) */
  drag: (id: string) => call<void>("job_drag", { id }),
  page: (id: string) => call<void>("job_page", { id }),
  desc: (id: string, text: string) => call<void>("job_desc", { id, text }),
  conns: (id: string, n: number) => call<void>("job_conns", { id, n }),
  limit: (id: string, kbps: number) => call<void>("job_limit", { id, kbps }),
  allowPrivate: (id: string) => call<void>("job_allow_private", { id }),
  detail: (id: string) => call<Detail>("job_detail", { id }),
  pauseAll: () => call<void>("pause_all"),
  resumeAll: () => call<void>("resume_all"),
  openLink: (key: string) => call<void>("open_link", { key }),
  addExtension: (browser: string) => call<string | null>("add_extension", { browser }),
  browsers: () => call<Browser[]>("browsers"),
  browserAdd: () => call<boolean>("browser_add"),
  browserForget: (browser: string) => call<void>("browser_forget", { browser }),
  updateCheck: () => call<void>("update_check"),
  updateRestart: () => call<void>("update_restart"),
  // G7: queues + scheduler (F08), import/export/batch (I-0x), refresh address, logins, proxy, sounds, video (F07)
  queueList: () => call<QueueView[]>("queue_list"),
  queuePut: (ids: string[], queue: string | null) => call<void>("queue_put", { ids, queue }),
  queueStart: (id: string) => call<void>("queue_start", { id }),
  queueStop: (id: string) => call<void>("queue_stop", { id }),
  queueCancelAction: (id: string) => call<void>("queue_cancel_action", { id }),
  hookSet: (queue: string, pick: boolean, args: string[], clear: boolean) => call<Hook | null>("hook_set", { queue, pick, args, clear }),
  soundPick: (event: SoundEvent) => call<string | null>("sound_pick", { event }),
  soundTest: (event: SoundEvent) => call<void>("sound_test", { event }),
  importPick: () => call<ImportPreview | null>("import_pick"),
  importCommit: (queue: string | null, restoreSettings: boolean) => call<number>("import_commit", { queue, restoreSettings }),
  exportPick: () => call<string | null>("export_pick"),
  batchPreview: (b: Batch) => call<BatchPreview>("batch_preview", { b }),
  batchAdd: (b: Batch, confirmed: boolean, queue: string | null) => call<number>("batch_add", { b, confirmed, queue }),
  /** `login`: the token of a browser login (grabBrowserTake) to use; none = no browser login (an earlier one is let go) */
  grabRun: (cfg: GrabConfig, user: string | null, password: string | null, remember = false, login: number | null = null) =>
    call<GrabReport>("grab_run", { cfg, user, password, remember, login }),
  grabProgress: () => call<GrabProgress | null>("grab_progress"),
  grabCancel: () => call<void>("grab_cancel"),
  /** IDM "Enter login and password manually": GDM's own browser window at the login page (the start page's site) */
  grabBrowserOpen: (start: string, page: string) => call<void>("grab_browser_open", { start, page }),
  grabBrowserState: () => call<"open" | "closed" | "none">("grab_browser_state"),
  /** a token: the login was taken and the window closed; null: no login in it yet (it stays open) */
  grabBrowserTake: () => call<number | null>("grab_browser_take"),
  grabBrowserClose: () => call<void>("grab_browser_close"),
  grabPickDir: (pick: boolean) => call<string>("grab_pick_dir", { pick }),
  grabAdd: (files: GrabFound[], startUrl: string, keep: boolean, start: boolean, project: string | null = null, place = "", replace = false) => call<number>("grab_add", { files, startUrl, keep, start, project, place, replace }),
  grabProjects: () => call<GrabSummary[]>("grab_projects"),
  grabProjectOpen: (id: string) => call<GrabProject>("grab_project_open", { id }),
  grabProjectSave: (id: string | null, name: string, cfg: GrabConfig, keep: boolean, hideDup: boolean, startNow: boolean, files: GrabItem[]) =>
    call<string>("grab_project_save", { id, name, cfg, keep, hideDup, startNow, files }),
  grabProjectDelete: (id: string) => call<void>("grab_project_delete", { id }),
  grabProjectSet: (id: string, queue: string | null, round: string | null) => call<void>("grab_project_set", { id, queue, round }),
  refreshStart: (id: string) => call<void>("refresh_start", { id }),
  refreshPaste: (id: string, url: string) => call<void>("refresh_paste", { id, url }),
  refreshCandidate: (id: string) => call<Candidate | null>("refresh_candidate", { id }),
  refreshDecide: (id: string, choice: "resume" | "continue" | "restart" | "cancel") => call<string>("refresh_decide", { id, choice }),
  loginList: () => call<SiteLogin[]>("login_list"),
  loginSet: (prefix: string, user: string, password: string) => call<SiteLogin>("login_set", { prefix, user, password }),
  catchDefault: () => call<string[]>("catch_default"),
  loginDelete: (id: string) => call<void>("login_delete", { id }),
  windowsLoginAllow: (id: string) => call<void>("windows_login_allow", { id }),
  windowsLoginForget: (host: string) => call<void>("windows_login_forget", { host }),
  proxyLoginSet: (host: string, user: string, password: string, windows: boolean) => call<void>("proxy_login_set", { host, user, password, windows }),
  componentsState: () => call<{ ytdlp: boolean; ffmpeg: boolean }>("components_state"),
  /** the helpers updated or installed now; empty = already up to date */
  componentsInstall: () => call<string[]>("components_install"),
  mediaProbe: (url: string, auto = false, priv = false) => call<Probe>("media_probe", { url, ...(auto ? { auto } : {}), ...(priv ? { private: true } : {}) }),
  /** sub: an index into the probe's subtitle tracks, put into the video file */
  mediaStart: (token: string, choice: number, sub?: number) => call<void>("media_start", sub == null ? { token, choice } : { token, choice, sub }),
  categoryPickDir: (id: string, clear: boolean) => call<string | null>("category_pick_dir", { id, clear }),
  /** the built-in table's types by smart folder id (read-only) */
  knownTypes: () => call<Record<string, string[]>>("known_types"),
  jobSetUrl: (id: string, url: string) => call<void>("job_set_url", { id, url }),
  /** IDM "Move/Rename" of a finished file (native Save dialog): its new path; null = cancelled */
  jobRename: (id: string) => call<string | null>("job_rename", { id }),
  /** IDM "Redownload": a new row and its window; a page address back = a video, its quality list opens */
  jobAgain: (id: string) => call<string | null>("job_again", { id }),
  /** IDM "Options on completion" of one download: none | exit | sleep | hibernate | shutdown */
  jobAfter: (id: string, what: string) => call<void>("job_after", { id, what }),
  jobMove: (id: string) => call<string | null>("job_move", { id }),
  // v2 download windows (docs/v2/contract.md §1)
  /** a download window: the job tick says it holds (popup_close names it) */
  bindJob: (id: string | null) => void (boundJob = id),
  popupClose: () => call<void>("popup_close", { id: boundJob }),
  showMainJob: (id: string) => call<void>("show_main_job", { id }),
  /** the drop target only: links dropped on it go to the main window (none: just show it) */
  dropLinks: (urls: string[]) => call<number>("drop_links", { urls }),
  pickJobDir: (id: string) => call<string | null>("pick_job_dir", { id }),
  /** IDM "Preview": the names in a zip, read from the end of the file before it downloads */
  zipList: (id: string) => call<{ name: string; size: number }[]>("zip_list", { id }),
  popupOpen: (id: string) => call<void>("popup_open", { id }),
};

/** a Tauri command error is a plain string code ("drm", "confirm", ...); anything else becomes its message */
export const errText = (e: unknown) => (typeof e === "string" ? e : e instanceof Error ? e.message : String(e));
/** a WAV path or program path is shown by its file name only */
export const fileName = (p: string) => p.split(/[\\/]/).pop() ?? p;

/** the links in a drop (text/uri-list, else plain text) or a paste, one per line, at most `max` */
export function droppedLinks(uriList: string, text: string, max = 50): string[] {
  const lines = (uriList || text).split(/\r?\n/).map((l) => l.trim());
  return [...new Set(lines.filter((l) => /^(https?|ftps?):\/\/\S+$/i.test(l)))].slice(0, max);
}
