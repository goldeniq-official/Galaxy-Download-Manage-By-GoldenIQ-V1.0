// SPDX-License-Identifier: RPL-1.5
// Scripted backend for UI tests only (`vite --mode test`); never part of the production bundle.
// ?scene=states|empty|info|batch|xss|big&onboarded=0|1&lang=km|en&theme=dark|light
// v2 download window: ?w=dl&mockState=a|az|b|c|c2 (capture, a zip's capture, progress, complete; c2 = a document without a checksum)
// v2 follow-ups: &browsers=0 (no browser said hello) &missing=1 (Open finds no file) &outdated=1 &skipped=N &limit=N
// scale (docs/v2/scale.md): ?scene=huge&n=1000000 = a million finished rows made up by index, never held in an array
// G7: &countdown=1 (a queue's shutdown countdown starts) &comp=0 (video components not installed) &refresh=strong|html
import type { Candidate, Hook, ListQ, Queue, QState, Row, Sel, Settings, SiteLogin, SoundEvent } from "./api";

const P = new URLSearchParams(location.search);
const now = 1_790_000_000;
const MB = 1024 * 1024;

const cats = [
  ["general", "ផ្សេងៗ", "Other", "", "", "folder"],
  ["compressed", "ឯកសារបង្ហាប់", "Compressed", "Compressed", "zip rar 7z gz", "file-zip"],
  ["documents", "ឯកសារ", "Documents", "Documents", "pdf doc docx", "file-doc"],
  ["music", "តន្ត្រី", "Music", "Music", "mp3 wav m4a", "file-audio"],
  ["programs", "កម្មវិធី", "Programs", "Programs", "exe msi iso", "app-window"],
  ["video", "វីដេអូ", "Video", "Video", "mp4 mkv webm avi mov flv ts m4v mpg mpeg wmv 3gp ogv vob", "file-video"],
  ["images", "រូបភាព", "Images", "Images", "jpg jpeg png gif webp svg", "file-image"],
].map(([id, name_km, name_en, sub, exts, icon]) => ({ id, name_km, name_en, sub, exts: exts.split(" ").filter(Boolean), sites: id === "video" ? ["*.lectures.example.edu"] : [], dir: "", icon }));
// ?scene=sf: the Smart Folders mockup (a moved Programs folder, a custom folder with a site rule)
if (P.get("scene") === "sf") {
  cats[4].dir = "D:\\Software";
  cats.push({ id: "f-1", name_km: "មេរៀន YouTube", name_en: "YouTube lessons", sub: "YouTube lessons", exts: ["srt"], sites: ["youtube.com"], dir: "", icon: "hash" });
}

let settings: Settings = {
  lang: P.get("lang") ?? "km",
  theme: P.get("theme") ?? "dark",
  onboarded: P.get("onboarded") !== "0",
  download_dir: "C:\\Users\\user\\Downloads",
  max_conns: 8,
  limit_on: false,
  limit_kbps: 0,
  catch_enabled: true,
  catch_mode: "all",
  catch_exts: ["zip", "exe", "iso", "mp4"],
  catch_min_kb: 1024,
  catch_skip: ["*.reddit.com/compression-dictionary*"],
  force_key: "ctrl",
  bypass_key: "alt",
  show_info: true,
  show_progress: true,
  progress_min: false,
  show_done: true,
  drop_target: false,
  drop_pos: null,
  video_hover: true,
  clipboard: false,
  update_mode: "auto",
  update_channel: "stable",
  silent: false,
  autostart: false,
  columns: [],
  grab_templates: [],
  categories: cats,
  queues: [],
  total_conns: 48,
  host_limits: [{ host: "*.sourceforge.net", conns: 2 }],
  quota_mb: 0,
  quota_hours: 1,
  proxy: { mode: "none", http: "", socks: "", bypass: ["<local>"], auth: "none", user: "", auth_host: "" },
  sounds: { complete: "system:SystemAsterisk", failed: "", queue: "C:\\Windows\\Media\\chimes.wav" },
  user_agent: "",
  site_agents: [{ host: "*.mirror.example.net", ua: "Wget/1.25" }],
  hash_sidecar: true,
  windows_logins: [],
};
const queueDef = (id: string, name: string, sync: boolean, extra: Partial<Queue> = {}): Queue => ({
  id, name, sync, max_active: 1, retries: 10, schedule: { enabled: false, start: null, stop: null, days: 0, date: null, every_min: null },
  on_done: "none", force: false, run_hook: false, speed_kbps: 0, quota_mb: 0, quota_hours: 1, wake: false, sync_metered: false, ...extra,
});
settings.queues = [
  queueDef("main", "", false, { max_active: 2, schedule: { enabled: true, start: "23:00", stop: "06:00", days: 127, date: null, every_min: null }, on_done: "shutdown", run_hook: true }),
  queueDef("sync", "", true, { schedule: { enabled: true, start: "08:00", stop: null, days: 31, date: null, every_min: 120 } }),
  queueDef("q-1", "មេរៀនយប់", false),
];
if (P.get("scene") === "showcase") settings.queues.pop(); // README shots: English-only queue names

/** like the backend's pick_category: a site pattern first, then the type, else Other */
const catOf = (n: string, url = "") => {
  const e = n.split(".").pop()!.toLowerCase();
  const host = /^https?:\/\/([^/]+)/.exec(url)?.[1] ?? "";
  const site = (p: string) => (p.startsWith("*.") ? host === p.slice(2) || host.endsWith(p.slice(1)) : host === p);
  const all = settings.categories;
  return (all.find((c) => c.sites.some(site)) ?? all.find((c) => c.exts.includes(e)))?.id ?? "general";
};
const DANGER = ["exe", "msi", "bat", "cmd", "ps1", "js", "vbs", "scr", "lnk"];
let seq = 0;
function row(name: string, state: string, size: number | null, done: number, extra: Partial<Row> = {}): Row {
  const ext = name.includes(".") ? name.split(".").pop()!.toLowerCase() : "";
  return {
    id: "m" + ++seq, name, url: `https://dl.example.org/${encodeURIComponent(name)}`, dir: settings.download_dir, state, size, done,
    unverified: false, protection: state === "complete" ? "protected" : null, error_code: null, sha256: state === "complete" ? "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08" : null,
    description: null, created_at: now - seq * 60, finished_at: null, category: catOf(name, extra.url), dangerous: DANGER.includes(ext), ext, queue: null, qpos: null, retries: 0, ...extra,
  };
}

// X-01 test payloads: plain strings rendered as text; nothing here is ever evaluated
const XSS = [
  `<img src=x onerror="window.__xss=1">.zip`, `"><script>window.__xss=1</script>.exe`, `<svg onload=window.__xss=1>.iso`, `javascript:window.__xss=1//.pdf`,
  `<iframe srcdoc="<script>parent.__xss=1</script>">.mp4`, `{{constructor.constructor('window.__xss=1')()}}.zip`, `<a href=javascript:window.__xss=1>x</a>.zip`,
  `<body onload=window.__xss=1>.zip`, `<details open ontoggle=window.__xss=1>.zip`, `<math><mi xlink:href="javascript:window.__xss=1">x</mi></math>.zip`,
  `<style>@import'javascript:window.__xss=1'</style>.zip`, `<video><source onerror=window.__xss=1></video>.mp4`, `<input autofocus onfocus=window.__xss=1>.zip`,
  `<marquee onstart=window.__xss=1>.zip`, `<object data=javascript:window.__xss=1>.zip`, `<embed src=javascript:window.__xss=1>.zip`,
  `<form action=javascript:window.__xss=1><button>x</button></form>.zip`, `<isindex action=javascript:window.__xss=1>.zip`, `<link rel=import href=data:text/html,<script>window.__xss=1</script>>.zip`,
  `<meta http-equiv=refresh content="0;url=javascript:window.__xss=1">.zip`, `<base href=javascript:window.__xss=1//>.zip`, `<table background=javascript:window.__xss=1>.zip`,
  `<div style="background:url(javascript:window.__xss=1)"r=eval(atob('d2luZG93Ll9feHNzPTE='))>.zip`,
  `<svg><animate onbegin=window.__xss=1 attributeName=x dur=1s>.zip`, `<audio src onloadstart=window.__xss=1>.mp3`, `<keygen autofocus onfocus=window.__xss=1>.zip`,
  `<textarea autofocus onfocus=window.__xss=1>.zip`, `<select autofocus onfocus=window.__xss=1>.zip`,
];

// ?dropped=<url>: the first tick hands the main window a link dropped on the drop target
let dropPending = P.get("dropped");
const dropOnce = () => {
  const d = dropPending;
  dropPending = null;
  return d ? [d] : [];
};
const POP = P.get("w") === "dl" ? (P.get("mockState") ?? "a") : "";
function popScene(): Row[] {
  const km = (settings.lang === "km" && POP === "a") || POP === "c2";
  const zip = POP === "az";
  const name = zip ? "khmer-fonts-2026.zip" : km ? "សៀវភៅណែនាំ-គណិតវិទ្យា-ថ្នាក់ទី១២.pdf" : "vscode-setup-x64-1.96.2.exe";
  const size = zip ? 7.4 * MB : km ? 18 * MB : 104.6 * MB;
  const url = zip ? "https://fonts.example.org/" + name : km ? "https://moeys.gov.kh/files/" + encodeURIComponent(name) : "https://update.code.visualstudio.com/1.96.2/win32-x64/" + name;
  // A asks first (2e40323): the job waits, paused at 0 bytes, until Download; it never downloads while asking
  const c = POP.startsWith("c");
  const done = c ? size : POP === "b" ? 49.2 * MB : 0;
  const r = row(name, c ? "complete" : POP === "b" ? "downloading" : "paused", size, done, { url });
  if (c) Object.assign(r, { finished_at: r.created_at + 11 }, POP === "c" ? { sha256: "a3f1" + "0".repeat(56) + "9c02" } : { sha256: null });
  if (c && P.get("unprot") === "1") Object.assign(r, { state: "unprotected", protection: "unprotected" });
  return [r];
}

function scene(): Row[] {
  if (POP) return popScene();
  switch (P.get("scene")) {
    case "empty":
      return [];
    case "xss":
      return XSS.map((n, i) => row(n, i % 2 ? "complete" : "paused", 1000 + i, i % 2 ? 1000 + i : 10, { url: `https://e.com/${i}?q=<script>window.__xss=1</script>`, description: n }));
    case "showcase": // README screenshots: ordinary downloads, no error states
      return [
        row("system-image-x64.iso", "downloading", 5.9 * 1024 * MB, 3.7 * 1024 * MB),
        row("project-assets-2026.zip", "downloading", 410 * MB, 150 * MB),
        row("សៀវភៅណែនាំ-គណិតវិទ្យា-ថ្នាក់ទី១២.pdf", "complete", 18 * MB, 18 * MB),
        row("annual-report-2026.pdf", "complete", 4 * MB, 4 * MB),
        row("setup-tool-x64.exe", "complete", 28 * MB, 28 * MB),
        row("lecture-recording-week-08.mp4", "complete", 860 * MB, 860 * MB),
        row("dataset-2026-q3.zip", "paused", 2.4 * 1024 * MB, 900 * MB),
        row("podcast-episode-112.mp3", "paused", 58 * MB, 12 * MB),
      ];
    case "v2": { // design/mockups/v2/d.png; "Added" is relative to today
      const at = (min: number) => ({ created_at: Math.floor(Date.now() / 1000) - min * 60 });
      return [
        row("vscode-setup-x64-1.96.2.exe", "downloading", 104.6 * MB, 49.2 * MB, at(1)),
        row("lecture-week-08-1080p.mp4", "downloading", 860 * MB, 542 * MB, at(8)),
        row("dataset-2026-q3.zip", "paused", 2.4 * 1024 * MB, 760 * MB, at(30)),
        row("android-studio-2026.1.iso", "queued", 1.2 * 1024 * MB, 0, { queue: "main", qpos: 1, ...at(60) }),
        row("សៀវភៅណែនាំ-គណិតវិទ្យា-ថ្នាក់ទី១២.pdf", "complete", 18 * MB, 18 * MB, { ...at(1500) }),
        row("podcast-episode-112.mp3", "complete", 58 * MB, 58 * MB, { ...at(1500) }),
        row("project-assets-2026.7z", "complete", 410 * MB, 410 * MB, { ...at(4400) }),
        row("trailer-4k.webm", "complete", 312 * MB, 312 * MB, { ...at(5900) }),
        row("annual-report-2026.pdf", "failed", 4 * MB, 0, { error_code: "Gone: Gone", ...at(7300) }),
      ];
    }
    case "ftp":
      return [
        row("debian-13.iso", "paused", 700 * MB, 0, { url: "ftp://ftp.example.org/pub/debian-13.iso", error_code: "ftp-insecure-login" }),
        row("course-pack.zip", "paused", 40 * MB, 10 * MB, { url: "ftps://files.example.edu/course-pack.zip", error_code: "ftp-login: 530" }),
        row("old-driver.exe", "failed", null, 0, { url: "ftp://ftp.example.org/old-driver.exe", error_code: "ftp-missing" }),
        row("quarterly-figures.xlsx", "paused", null, 0, { url: "http://share.corp.example/finance/quarterly-figures.xlsx", error_code: "Auth: windows-login" }),
        row("sales-export.csv", "paused", 9 * MB, 3 * MB, { url: "https://reports.example.com/export", error_code: "post-again: the form is not sent twice" }),
        row("statement-2026.pdf", "failed", 2 * MB, MB, { url: "https://bank.example.com/statement", error_code: "post-broken: net: the answer ended at 1048576 of 2097152" }),
      ];
    case "big":
      return Array.from({ length: 10_000 }, (_, i) => row(i % 97 === 0 ? `មេរៀនគណិតវិទ្យា-${i}.pdf` : `setup-tool-${i}.zip`, "complete", 1_000_000 + i, 1_000_000 + i));
    default:
      return [
        row("ubuntu-24.04.3-desktop-amd64.iso", "downloading", 5.9 * 1024 * MB, 3.7 * 1024 * MB),
        row("វគ្គសិក្សា Python មេរៀនទី៣ - អថេរ និងប្រភេទទិន្នន័យ.mp4", "downloading", 1.2 * 1024 * MB, 340 * MB),
        row("ubuntu-24.04.3-desktop-amd64.iso.zip", "finalizing", 5.9 * 1024 * MB, 5.9 * 1024 * MB),
        row("សៀវភៅណែនាំ-គណិតវិទ្យា-ថ្នាក់ទី១២.pdf", "complete", 18 * MB, 18 * MB, { unverified: true }),
        row("VLC-3.0.22-win64.exe", "unprotected", 44 * MB, 44 * MB, { protection: "unprotected" }),
        row("free-crack-installer.exe", "blocked", 2 * MB, 2 * MB, { error_code: "Blocked: Blocked(\"removed\")" }),
        row("dataset-2026-q3.zip", "paused", 2.4 * 1024 * MB, 900 * MB, { error_code: "FileChanged: FileChanged" }),
        row("មេរៀន-ភាសាអង់គ្លេស-វគ្គ៤.mp4", "paused", 860 * MB, 300 * MB, { error_code: "NeedsDecision: NeedsDecision(\"no strong validator\")" }),
        row("backup-nas.7z", "failed", null, 0, { error_code: 'Forbidden: Forbidden("192.168.1.20 -> 192.168.1.20 (private or special address)")' }),
        row("driver.msi", "failed", null, 0, { error_code: 'Tls: Tls("invalid peer certificate")' }),
        row("report-q3.pdf", "paused", 4 * MB, 2 * MB, { error_code: "Html: Html" }),
        row("node-v24.11.0-x64.msi", "complete", 31 * MB, 31 * MB),
        row("podcast-ep-112.mp3", "paused", 58 * MB, 12 * MB),
      ];
  }
}

const jobs: Row[] = scene();
// default scene: three files wait in the Main queue, one in Synchronization, one in the user queue
if (!P.get("scene") || P.get("scene") === "states")
  for (const [name, q, pos] of [["dataset-2026-q3.zip", "main", 1], ["podcast-ep-112.mp3", "main", 2], ["report-q3.pdf", "main", 3], ["node-v24.11.0-x64.msi", "sync", 1], ["មេរៀន-ភាសាអង់គ្លេស-វគ្គ៤.mp4", "q-1", 1]] as const) {
    const j = jobs.find((x) => x.name === name);
    if (j) Object.assign(j, { queue: q, qpos: pos });
  }
const qstate: Record<string, QState> = {};
const qs = (id: string) => (qstate[id] ??= { active: false, manual_stop: false, key: null, gen: 0, countdown: null, action: null });
const hooks: Record<string, Hook> = { main: { program: "C:\\Tools\\after-download.bat", args: ["{folder}"] } };
let logins: SiteLogin[] = [{ id: "l-1", prefix: "https://files.example.edu/course/", user: "student01" }];
const comps = { ytdlp: P.get("comp") !== "0", ffmpeg: P.get("comp") !== "0" };
const t0 = Date.now();
// scheduled backend toasts: tick returns those after toastAfter
const toastsOut: { n: number; kind: string; id: string; name: string; dangerous: boolean }[] = [];
const afterOf: Record<string, string> = {};
// countdown=1 (the main queue's) | job (one download's): only the tick tells of it
let counting = P.get("countdown") && (P.get("countdown") === "job" ? "job" : "main");
if (counting) toastsOut.push({ n: 1, kind: "countdown", id: counting, name: "shutdown", dangerous: false });
if (P.get("videolink") === "1") toastsOut.push({ n: 2, kind: "video-link", id: "", name: "https://video.example.org/watch?v=abc", dangerous: false });
// bproxy=1: the popup sent the browser's proxy (pipe Msg::Proxy): a toast shows it, [Use it] applies that one only
if (P.get("bproxy") === "1") toastsOut.push({ n: 3, kind: "browser-proxy", id: "bp1", name: "HTTP 127.0.0.1:8080", dangerous: false });
// videoask=N: "Download video" pressed in the browser, the one-shot nav the N-th tick reads (the backend takes it once)
let ticks = 0;
const navOnce = () => (++ticks === Number(P.get("videoask") ?? 0) ? `video:${P.get("priv") ? "private:" : ""}https://video.example.org/watch?v=abc` : null);
// the mockups' numbers: 9.2 MB/s while A waits; B at 47 % with 8 connections at 9.8 MB/s
const POP_FILL = [100, 92, 71, 64, 40, 22, 9, 0];
function popLive(j: Row) {
  const total = j.size ?? 0;
  const part = total / 8;
  const segs = POP_FILL.map((p, i): [number, number, number] => [i * part, (i + 1) * part, i * part + (part * p) / 100]);
  return { id: j.id, done: j.done, total, speed: (POP === "b" ? 9.8 : settings.lang === "km" ? 3.4 : 9.2) * MB, conns: 8, segs, resumable: true, rec: P.get("rec") === "1" };
}
let refreshPolls = 0;
let pendingImport = 0;
const fail = (code: string) => Promise.reject(code); // Tauri rejects with the command's error string
type B = { pattern: string; from: string; to: string; width: number };
function batchCount(b: B): number {
  if (b.pattern.split("*").length !== 2 || !/^https?:\/\//i.test(b.pattern)) throw "bad-pattern";
  const num = /^\d+$/.test(b.from) && /^\d+$/.test(b.to);
  if (!num && !(/^[a-z]$/i.test(b.from) && /^[a-z]$/i.test(b.to))) throw "bad-range";
  const [a, z] = num ? [Number(b.from), Number(b.to)] : [b.from.charCodeAt(0), b.to.charCodeAt(0)];
  if (z < a) throw "bad-range";
  return z - a + 1;
}
function batchUrls(b: B, n: number): string[] {
  const num = /^\d+$/.test(b.from);
  const a = num ? Number(b.from) : b.from.charCodeAt(0);
  return Array.from({ length: n }, (_, i) => b.pattern.replace("*", num ? String(a + i).padStart(b.width, "0") : String.fromCharCode(a + i)));
}
const pending: string[] = POP.startsWith("a") ? [jobs[0].id] : P.get("scene") === "info" || P.get("info") === "1" ? [jobs[0].id] : P.get("scene") === "batch" ? jobs.slice(0, 5).map((j) => j.id) : [];
let rev = 1;
/** saved grabber projects (empty at start: the scenes and their screenshots stay as they are) */
let grabBrowser: { page: string; opened: number } | null = null;
let grabLogin = 0;
let grabProjects: { id: string; name: string; cfg: Record<string, unknown>; keep: boolean; hide_dup: boolean; start_now: boolean; files: { url: string; on: boolean }[]; queue: string | null; round: string }[] = [];
const calls: [string, unknown][] = [];

const HUGE = P.get("scene") === "huge" ? Number(P.get("n") ?? 1_000_000) : 0;
const HEXT = ["mp4", "zip", "exe", "pdf", "mp3"];
function hugeRow(i: number): Row {
  const name = i % 100 === 3 ? `ឯកសារមេរៀន-${i}.${HEXT[i % 5]}` : `file-${String(i).padStart(7, "0")}.${HEXT[i % 5]}`;
  const ext = HEXT[i % 5];
  return {
    id: "h" + i, name, url: `https://cdn.example.com/${i}/${encodeURIComponent(name)}`, dir: settings.download_dir, state: "complete", size: 1000 + i, done: 1000 + i,
    unverified: false, protection: "protected", error_code: null, sha256: null, description: null, created_at: now - i, finished_at: null,
    category: catOf(name), dangerous: ext === "exe", ext, queue: null, qpos: null, retries: 0,
  };
}
const hugeHits: Record<string, number[]> = {};
/** the rows of a view in list order: indexes for the huge scene, rows otherwise */
function listOf(lq: ListQ): { n: number; at: (i: number) => Row } {
  const q = (lq.q ?? "").toLowerCase();
  if (HUGE) {
    if (!q) return { n: HUGE, at: hugeRow };
    const hits = (hugeHits[q] ??= Array.from({ length: HUGE }, (_, i) => i).filter((i) => hugeRow(i).name.toLowerCase().includes(q)));
    return { n: hits.length, at: (i) => hugeRow(hits[i]) };
  }
  let r = jobs.filter((j) => !q || j.name.toLowerCase().includes(q) || j.url.toLowerCase().includes(q));
  const done = (j: Row) => j.state === "complete" || j.state === "unprotected";
  if (lq.view === "done") r = r.filter(done);
  else if (lq.view === "unfinished") r = r.filter((j) => !done(j));
  else if (lq.view.startsWith("cat:")) r = r.filter((j) => j.category === lq.view.slice(4));
  else if (lq.view.startsWith("q:")) r = r.filter((j) => j.queue === lq.view.slice(2)).sort((a, b) => (a.qpos ?? 0) - (b.qpos ?? 0));
  if (lq.sort && !lq.view.startsWith("q:")) {
    const key = (j: Row): number | string =>
      lq.sort === "name" ? j.name.toLowerCase() : lq.sort === "size" ? (j.size ?? -1) : lq.sort === "progress" ? (done(j) ? 2 : j.size ? j.done / j.size : 0) : lq.sort === "added" ? j.created_at : j.state === "downloading" ? 0 : 1;
    const dir = lq.sort === "speed" || lq.sort === "eta" ? 1 : lq.desc ? -1 : 1;
    r = [...r].sort((a, b) => {
      const x = key(a), y = key(b);
      return (x < y ? -1 : x > y ? 1 : 0) * dir;
    });
  }
  return { n: r.length, at: (i) => r[i] };
}
function selOf(sel: Sel): Row[] {
  if (sel.k === "ids") return sel.ids.flatMap((id) => jobs.find((j) => j.id === id) ?? []);
  const l = listOf(sel.lq);
  const out: Row[] = [];
  for (let i = 0; i < Math.min(l.n, 10_000); i++) if (!sel.except.includes(l.at(i).id)) out.push(l.at(i));
  return out;
}
(window as unknown as { __calls: typeof calls }).__calls = calls;
/** tests change the jobs like the engine does; `fail` = that many rows_get calls fail */
const hook = { jobs: [] as Row[], bump: () => void rev++, fail: 0, beforePage: null as null | ((offset: number) => Promise<void>) };
(window as unknown as { __mock: typeof hook }).__mock = hook;

const addedB: string[] = [];

export async function mock(cmd: string, args: Record<string, unknown>): Promise<unknown> {
  calls.push([cmd, args]);
  await new Promise((r) => setTimeout(r, 25)); // like real IPC: the UI must render before the first answers arrive
  switch (cmd) {
    case "settings_get":
      return { ...settings, hooks: { ...hooks } };
    case "drop_links":
      return (args.urls as string[]).length;
    case "browser_proxy_use":
      if (args.id !== "bp1") return fail("expired");
      settings = { ...settings, proxy: { ...settings.proxy, mode: "manual", http: "127.0.0.1:8080", socks: "", bypass: ["<local>"] } };
      return settings;
    case "settings_set":
      settings = { ...settings, ...(args.patch as Partial<Settings>) };
      if ((args.patch as Partial<Settings>).categories) {
        if (settings.categories.length > 64) return fail("too-many");
        if (settings.categories.some((c) => !c.name_en.trim())) return fail("bad-name");
        for (const j of jobs) j.category = catOf(j.name, j.url);
        rev++;
      }
      return settings;
    case "list_page": {
      await hook.beforePage?.(Number(args.offset));
      const l = listOf(args.lq as ListQ);
      const off = Number(args.offset);
      const rows = Array.from({ length: Math.max(0, Math.min(Number(args.limit), l.n - off)) }, (_, i) => l.at(off + i));
      return { rev, total: args.count ? l.n : null, rows };
    }
    case "list_ids": {
      const l = listOf(args.lq as ListQ);
      const off = Number(args.offset);
      return Array.from({ length: Math.max(0, Math.min(Number(args.limit), l.n - off)) }, (_, i) => l.at(off + i).id);
    }
    case "list_counts": {
      if (HUGE) return { all: HUGE, unfinished: 0, done: HUGE, cats: { video: HUGE / 5, compressed: HUGE / 5, programs: HUGE / 5, documents: HUGE / 5, music: HUGE / 5 } };
      const c = { all: jobs.length, unfinished: 0, done: 0, cats: {} as Record<string, number> };
      for (const j of jobs) {
        if (j.state === "complete" || j.state === "unprotected") c.done++;
        else c.unfinished++;
        c.cats[j.category] = (c.cats[j.category] ?? 0) + 1;
      }
      return c;
    }
    case "rows_get":
      hook.jobs = jobs;
      // lib.rs own(): a download window asks for its own job only, and one foreign id refuses the whole call
      if (POP && (args.ids as string[]).some((id) => id !== jobs[0]?.id)) throw "not-this-window";
      if (hook.fail > 0) {
        hook.fail--;
        throw "busy";
      }
      return (args.ids as string[]).flatMap((id) => (HUGE && id.startsWith("h") ? [hugeRow(Number(id.slice(1)))] : (jobs.find((j) => j.id === id) ?? []))).map((r) => ({ ...r })); // copies, like IPC: a window must fetch to see a change
    case "bulk": {
      const rows = selOf(args.sel as Sel);
      if (args.action === "remove" || args.action === "removeFile") for (const r of rows) if (jobs.includes(r)) jobs.splice(jobs.indexOf(r), 1);
      if (args.action === "queue") for (const r of rows) Object.assign(r, { queue: args.queue ?? null, qpos: args.queue ? 99 : null });
      rev++;
      const sel = args.sel as Sel;
      return sel.k === "all" && HUGE ? HUGE - sel.except.length : rows.length;
    }
    case "tick": {
      const live = jobs
        .filter((j) => j.state === "downloading")
        .map((j) => (POP ? popLive(j) : { id: j.id, done: j.done, total: j.size ?? 0, speed: 8.4 * MB, conns: 6, segs: [[0, (j.size ?? 0) / 2, j.done / 2], [(j.size ?? 0) / 2, j.size ?? 0, (j.size ?? 0) / 2 + j.done / 2]], resumable: true, rec: P.get("rec") === "1" }));
      return {
        rev, live, pending: jobs.filter((j) => pending.includes(j.id)), countdown: counting ? { id: counting, action: "shutdown", left: Math.max(0, 60 - Math.floor((Date.now() - t0) / 1000)) } : null, popups: POP ? jobs.map((j) => j.id) : [], job: POP ? jobs[0]?.id ?? null : null, nav: navOnce(), dropped: dropOnce(), toasts: toastsOut.filter((x) => x.n > Number(args.toastAfter ?? 0)), banner: null, store_build: false,
        update: { state: P.get("update") ?? "idle", version: "0.9.1", security: P.get("update") === "ready", notes_km: null, notes_en: null, error: null },
      };
    }
    case "browsers":
      return [
        { key: "chrome", name: "Chrome", installed: true, connected: P.get("browsers") !== "0", available: true },
        { key: "edge", name: "Edge", installed: true, connected: false, available: true },
        { key: "firefox", name: "Firefox", installed: true, connected: false, available: false },
        // &browsers=all: every browser GDM knows (gdm-bridge browsers.rs), for the onboarding step 2 height
        ...(P.get("browsers") === "all"
          ? ["Brave", "Vivaldi", "Opera"].map((name) => ({ key: name.toLowerCase(), name, installed: true, connected: false, available: true }))
          : []),
        ...addedB.map((name) => ({ key: "exe:" + name, name, installed: true, connected: false, available: true, added: true })),
      ];
    case "browser_add":
      if (P.get("badexe")) return fail("not-a-browser");
      addedB.push("Cốc Cốc");
      return true;
    case "browser_forget":
      addedB.length = 0;
      return null;
    case "add_extension":
      return args.browser === "firefox" ? null : args.browser === "edge" ? "edge://extensions" : "chrome://extensions";
    case "folder_check":
      return { fs: "NTFS", free: 120 * 1024 * MB, dir: settings.download_dir };
    case "job_after":
      afterOf[String(args.id)] = String(args.what);
      return null;
    case "job_rename": {
      const j = jobs.find((x) => x.id === args.id)!;
      if (P.get("missing") === "1") return fail("missing");
      j.name = "renamed.zip";
      j.dir = "D:\\Other";
      rev++;
      return j.dir + "\\" + j.name;
    }
    case "job_again":
      return P.get("again") === "video" ? "https://video.test/watch?v=1" : P.get("again") === "form" ? fail("form-again") : null;
    case "job_detail": {
      const j = jobs.find((x) => x.id === args.id)!;
      return { url: j.url, final_url: j.url, referrer: null, dir: j.dir, sha256: j.sha256, segments: [], history: [], secs: j.finished_at ? j.finished_at - j.created_at : null, limit_kbps: Number(P.get("limit") ?? 0), after: afterOf[j.id] ?? "none" };
    }
    case "info_confirm":
    case "info_cancel": {
      pending.splice(0, pending.length, ...pending.filter((p) => p !== args.id));
      // like app.info_confirm: Download starts the waiting job, Later leaves it paused
      const j = cmd === "info_confirm" && !args.later ? jobs.find((x) => x.id === args.id) : undefined;
      if (j) {
        j.state = "downloading";
        rev++;
      }
      return args.id;
    }
    case "add_url": {
      const dup = jobs.find((j) => j.url === args.url && j.state !== "complete");
      if (dup) return dup.id;
      // nothing starts before Download in the window (lib.rs add_url, 2e40323)
      const r = row(String(args.url).split("/").pop() || "file", "paused", 10 * MB, 0, { url: String(args.url) });
      jobs.unshift(r);
      pending.push(r.id);
      rev++;
      return r.id;
    }
    case "job_remove": {
      const i = jobs.findIndex((j) => j.id === args.id);
      if (i >= 0) jobs.splice(i, 1);
      rev++;
      return null;
    }
    case "queue_list": {
      return settings.queues.map((def) => ({
        def, state: qs(def.id), hook: hooks[def.id] ?? null,
        jobs: jobs.filter((j) => j.queue === def.id).sort((a, b) => (a.qpos ?? 0) - (b.qpos ?? 0)).map((j) => j.id),
        n: jobs.filter((j) => j.queue === def.id).length,
      }));
    }
    case "queue_put": {
      const q = args.queue as string | null;
      let pos = Math.max(0, ...jobs.filter((j) => q && j.queue === q).map((j) => j.qpos ?? 0));
      for (const id of args.ids as string[]) {
        const j = jobs.find((x) => x.id === id);
        if (j) Object.assign(j, { queue: q, qpos: q ? ++pos : null });
      }
      rev++;
      return null;
    }
    case "queue_start":
      Object.assign(qs(String(args.id)), { active: true, manual_stop: false });
      return null;
    case "queue_stop":
      Object.assign(qs(String(args.id)), { active: false, manual_stop: true });
      return null;
    case "queue_cancel_action":
      if (args.id === counting) counting = null;
      return null;
    case "hook_set": {
      const q = String(args.queue);
      if (args.clear) {
        delete hooks[q];
        return null;
      }
      if (!args.pick && !hooks[q]) return fail("no-program");
      if ((args.args as string[]).some((a) => /[&|<>^%]/.test(a))) return fail("batch-metachar");
      hooks[q] = { program: args.pick ? "C:\\Tools\\after-download.bat" : hooks[q].program, args: args.args as string[] };
      return hooks[q];
    }
    case "sound_pick":
      settings.sounds = { ...settings.sounds, [args.event as SoundEvent]: "C:\\Windows\\Media\\tada.wav" };
      return "C:\\Windows\\Media\\tada.wav";
    case "import_pick":
      pendingImport = 3;
      return {
        count: 3, has_settings: true, skipped: Number(P.get("skipped") ?? 0),
        sample: [
          { url: "https://dl.example.org/lecture-01.mp4", name: "lecture-01.mp4", referrer: "https://school.example.org/", description: "មេរៀនទី១" },
          { url: "https://dl.example.org/lecture-02.mp4", name: "lecture-02.mp4", referrer: "", description: "" },
          { url: "https://mirror.example.net/tools/7z2501-x64.exe", name: "7z2501-x64.exe", referrer: "", description: "" },
        ],
      };
    case "import_commit": {
      if (!pendingImport) return fail("nothing");
      for (const n of ["lecture-01.mp4", "lecture-02.mp4", "7z2501-x64.exe"]) jobs.push(row(n, "paused", null, 0, { queue: (args.queue as string | null) ?? null }));
      rev++;
      const n = pendingImport;
      pendingImport = 0;
      return n;
    }
    case "export_pick":
      return "C:\\Users\\user\\Downloads\\gdm-export.json";
    case "grab_pick_dir":
      return "C:\\Users\\user\\Downloads\\Grabber";
    case "grab_progress":
      return { pages: 3, requests: 4, files: 2, bytes: 20480, url: "https://example.com/gallery/page2.html" };
    case "grab_cancel":
      return null;
    // the browser login: "nologin" in the page = the site set no cookie yet; "closes" = the user closes the window
    case "grab_browser_open": {
      const page = String(args.page || args.start);
      if (new URL(page).origin !== new URL(String(args.start)).origin) return fail("bad-login-page");
      grabBrowser = { page, opened: Date.now() };
      return null;
    }
    case "grab_browser_state":
      return !grabBrowser ? "none" : grabBrowser.page.includes("closes") && Date.now() - grabBrowser.opened > 800 ? "closed" : "open";
    case "grab_browser_take":
      if (!grabBrowser) return fail("closed");
      if (grabBrowser.page.includes("nologin")) return null;
      grabBrowser = null;
      return ++grabLogin;
    case "grab_browser_close":
      grabBrowser = null;
      return null;
    case "grab_run": {
      const start = String((args.cfg as { start: string }).start);
      if (!/^https?:\/\//.test(start)) return fail("bad-url");
      await new Promise((r) => setTimeout(r, 600));
      const f = (name: string, dup = false, size: number | null = null) => ({ url: new URL(name, start).href, referrer: start, name: name.split("/").pop()!, size, dup });
      return { files: [f("photo-1.jpg"), f("photo-2.jpg"), f("sub/photo-1.jpg", true), f("album.zip", false, 52_428_800)], pages: 3, requests: 4, bytes: 20480, stop: "done", skipped: [{ url: start + "logout", reason: "avoid" }] };
    }
    case "grab_projects":
      return grabProjects.map((p) => ({ id: p.id, name: p.name, start: (p.cfg as { start: string }).start, files: p.files.length, on: p.files.filter((f) => f.on).length, queue: p.queue, round: p.round }));
    case "grab_project_open": {
      const p = grabProjects.find((x) => x.id === args.id);
      return p ? { ...p, dir: "C:\\Users\\user\\Downloads\\Grabber" } : fail("no-project");
    }
    case "grab_project_save": {
      const name = String(args.name).trim();
      if (!name) return fail("bad-name");
      const old = grabProjects.find((x) => x.id === args.id);
      const p = { id: old?.id ?? `g-${grabProjects.length + 1}`, name, cfg: args.cfg as Record<string, unknown>, keep: !!args.keep, hide_dup: !!args.hideDup, start_now: !!args.startNow, files: args.files as { url: string; on: boolean }[], queue: old?.queue ?? null, round: old?.round ?? "explore-add" };
      grabProjects = [...grabProjects.filter((x) => x.id !== p.id), p];
      return p.id;
    }
    case "grab_project_set": {
      const p = grabProjects.find((x) => x.id === args.id);
      if (!p) return fail("no-project");
      if (args.queue) p.queue = String(args.queue);
      if (args.round) p.round = String(args.round);
      return null;
    }
    case "grab_project_delete":
      grabProjects = grabProjects.filter((x) => x.id !== args.id);
      return null;
    case "grab_add": {
      const files = args.files as { url: string; name: string }[];
      for (const x of files) jobs.push(row(x.name, args.start ? "queued" : "paused", null, 0, { url: x.url }));
      rev++;
      return files.length;
    }
    case "batch_preview":
    case "batch_add": {
      const b = args.b as B;
      let n: number;
      try {
        n = batchCount(b);
      } catch (e) {
        return fail(String(e));
      }
      if (cmd === "batch_preview") return { count: n, first: batchUrls(b, Math.min(5, n)), needs_confirm: n > 10_000 };
      if (n > 100_000) return fail("too-many");
      if (n > 10_000 && !args.confirmed) return fail("confirm");
      for (const u of batchUrls(b, Math.min(n, 50))) jobs.push(row(u.split("/").pop() || "file", "paused", null, 0, { url: u, queue: (args.queue as string | null) ?? null }));
      rev++;
      return n;
    }
    case "refresh_start":
    case "refresh_paste":
      refreshPolls = 0;
      return null;
    case "refresh_candidate": {
      if (++refreshPolls < 2) return null;
      const j = jobs.find((x) => x.id === args.id)!;
      const c: Candidate =
        P.get("refresh") === "html"
          ? { url: "https://dl.example.org/login?next=" + encodeURIComponent(j.name), check: null, error: "Html" }
          : { url: j.url + "?token=a81f3c9e", check: { size: j.size, same_size: true, strong: P.get("refresh") === "strong", seam: true }, error: null };
      return c;
    }
    case "refresh_decide":
      return args.choice === "restart" ? "m" + ++seq : args.id;
    case "login_list":
      return logins;
    case "catch_default":
      return ["zip", "rar", "7z", "exe", "msi", "iso", "mp4", "mkv", "mp3", "pdf"];
    case "login_set": {
      const prefix = String(args.prefix);
      const user = String(args.user);
      if (!/^(https?|ftps?):\/\/\S+$/i.test(prefix) || !user) return fail("bad-login");
      // Same prefix edits the existing login, just as App::login_set does.
      const old = logins.find((x) => x.prefix === prefix);
      let n = 1;
      while (logins.some((x) => x.id === "l-" + n)) n++;
      const l = { id: old?.id ?? "l-" + n, prefix, user };
      logins = old ? logins.map((x) => x === old ? l : x) : [...logins, l];
      return l;
    }
    case "windows_login_allow": {
      const j = jobs.find((x) => x.id === args.id);
      if (j) {
        settings.windows_logins = [...settings.windows_logins, new URL(j.url).origin];
        Object.assign(j, { state: "downloading", error_code: null });
        rev++;
      }
      return null;
    }
    case "windows_login_forget":
      settings = { ...settings, windows_logins: settings.windows_logins.filter((h) => h !== args.host) };
      return null;
    case "login_delete":
      logins = logins.filter((l) => l.id !== args.id);
      return null;
    case "proxy_login_set":
      settings.proxy = { ...settings.proxy, auth: args.windows ? "windows" : "basic", user: String(args.user), auth_host: String(args.host) };
      return null;
    case "components_state":
      return { ...comps };
    case "components_install":
      await new Promise((r) => setTimeout(r, 400));
      if (comps.ytdlp && comps.ffmpeg && P.get("outdated") !== "1") return [];
      comps.ytdlp = comps.ffmpeg = true;
      return ["yt-dlp"];
    case "media_probe": {
      const u = String(args.url);
      await new Promise((r) => setTimeout(r, 300));
      if (!comps.ytdlp || !comps.ffmpeg) return fail("need-component");
      if (u.includes("drm")) return fail("drm");
      if (u.includes("outdated")) return fail("ytdlp-outdated");
      if (u.includes("live-other")) return fail("live");
      for (const why of ["login", "site-refused", "geo", "gone", "offline"]) if (u.endsWith("/" + why)) return fail(why);
      if (u.includes("none")) return fail("no-formats");
      return {
        token: "t-1", title: "វគ្គសិក្សា Python មេរៀនទី៤ - Loop",
        live: u.includes("live"),
        choices: [
          { label: "1080p", height: 1080, container: "mp4", est_size: u.includes("live") ? null : 412 * MB },
          { label: "720p", height: 720, container: "mp4", est_size: 198 * MB },
          { label: "480p", height: 480, container: "webm", est_size: 96 * MB },
          { label: "audio", height: null, container: "m4a", est_size: null },
        ],
        subs: P.get("nosubs") ? [] : [
          { name: "English", lang: "en", auto: false },
          { name: "ខ្មែរ", lang: "km", auto: false },
          { name: "Japanese (Original)", lang: "ja", auto: true },
        ],
      };
    }
    case "known_types":
      return {
        images: ["avif", "bmp", "cr2", "dng", "exr", "heic", "ico", "jp2", "jxl", "pcx", "psd", "tga", "tif", "tiff", "xcf"],
        documents: ["csv", "epub", "ipynb", "json", "md", "odt", "rtf", "srt", "txt", "xml"],
        video: ["m4s", "mxf"],
      };
    case "category_pick_dir": {
      const dir = args.clear ? "" : "D:\\Lectures";
      settings.categories = settings.categories.map((c) => (c.id === args.id ? { ...c, dir } : c));
      return dir;
    }
    case "job_set_url": {
      const j = jobs.find((x) => x.id === args.id);
      if (!j || !/^https?:\/\/\S+$/i.test(String(args.url))) return fail("bad-url");
      j.url = String(args.url);
      rev++;
      return null;
    }
    case "job_open": {
      // refuses what the app refuses (lib.rs job_open, os.rs open_file): a mock that always said yes hid dead buttons
      const j = jobs.find((x) => x.id === args.id);
      if (j && j.state !== "complete") return fail("not-openable");
      if (j?.dangerous) return fail("dangerous");
      return P.get("missing") === "1" ? fail("missing") : null;
    }
    case "job_folder":
    case "job_drag":
      return P.get("missing") === "1" ? fail("missing") : null;
    case "pick_job_dir":
      return "D:\\Setup";
    case "zip_list":
      return P.get("zipErr")
        ? fail("no-range")
        : [
            { name: "Kantumruy Pro/KantumruyPro-Regular.ttf", size: 412_300 },
            { name: "Kantumruy Pro/KantumruyPro-Bold.ttf", size: 418_900 },
            { name: "Battambang/Battambang-Regular.ttf", size: 236_100 },
            { name: "OFL.txt", size: 4_400 },
          ];
    case "job_move": {
      const j = jobs.find((x) => x.id === args.id);
      if (!j || j.done > 0) return fail("has-progress");
      j.dir = "D:\\Other";
      rev++;
      return j.id;
    }
    default:
      return null;
  }
}
