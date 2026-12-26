// SPDX-License-Identifier: RPL-1.5
// Pre-release QA inside Windows Sandbox (a clean Windows), run by tests/sandbox/run.ps1. Drives the REAL product
// like a user: GDM Setup, first run, a browser click -> what pops up -> the buttons, the file on disk, failures.
// No npm packages (the repo's node_modules are pnpm junctions that do not resolve in the guest): DevTools over
// Node's own WebSocket. Clicks that matter go through the real Windows mouse (win.ps1), the rest through CDP.
// Every step: PASS / FAIL / BLOCKED (harness could not tell) / NOTE, a real-screen shot, then out/report.md.
import { spawn, spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const IN = "C:\\sbx\\in";
const OUT = "C:\\sbx\\out";
const SHOTS = path.join(OUT, "shots");
const WIN = path.join(HERE, "win.ps1");
const CHROME = process.env.GDM_QA_CHROME; // Playwright's Chromium, or an installed Chrome/Edge (start.ps1 -Browser)
const BP = path.basename(CHROME ?? "chrome.exe", ".exe"); // its process name: chrome or msedge
const BRANDED = process.env.GDM_QA_BRANDED === "1";
const EXT = path.join(IN, "ext");
const DEV_ID = "khgpllebdmknoollimkfkggepiembabi";
const P_GDM = 9339, P_SETUP = 9341, P_BR = 9222;
const HOME = os.homedir();
const LAD = process.env.LOCALAPPDATA;
const INST = path.join(LAD, "Galaxy Download Manager");
fs.mkdirSync(SHOTS, { recursive: true });

// ---------- reporting ----------
const results = [];
let shotN = 0;
let blankShots = 0;
const rec = (status, id, what, detail = "") => {
  const line = `${status.padEnd(7)} ${id.padEnd(5)} ${what}${detail ? ` :: ${detail}` : ""}`;
  console.log(line);
  fs.appendFileSync(path.join(OUT, "results.txt"), line + "\n");
  results.push({ status, id, what, detail: String(detail) });
};
const check = (id, ok, what, detail = "") => (rec(ok ? "PASS" : "FAIL", id, what, detail), ok);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const win = (...a) => spawnSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", WIN, ...a.map(String)], { encoding: "utf8" }).stdout.trim();
const pwsh = (c) => spawnSync("powershell", ["-NoProfile", "-Command", c], { encoding: "utf8" }).stdout.trim();
const shot = (id, name) => {
  const f = path.join(SHOTS, `${String(++shotN).padStart(2, "0")}-${id}-${name}.png`);
  const r = win("shot", f);
  if (r !== "ok") blankShots++;
  return path.basename(f) + (r === "ok" ? "" : " (BLANK: session not visible)");
};
async function until(fn, ms, step = 400) {
  const end = Date.now() + ms;
  for (;;) {
    let v;
    try {
      v = await fn();
    } catch {
      v = null;
    }
    if (v) return v;
    if (Date.now() > end) return null;
    await sleep(step);
  }
}
const sha = (f) => crypto.createHash("sha256").update(fs.readFileSync(f)).digest("hex");
const zone = (f) => pwsh(`Get-Content -LiteralPath '${f.replace(/'/g, "''")}' -Stream Zone.Identifier -ErrorAction SilentlyContinue`);

// ---------- DevTools (CDP) ----------
class Cdp {
  constructor(ws) {
    this.ws = ws;
    this.n = 0;
    this.wait = new Map();
    ws.onmessage = (m) => {
      const d = JSON.parse(m.data);
      const w = d.id && this.wait.get(d.id);
      if (!w) return;
      this.wait.delete(d.id);
      if (d.error) w[1](new Error(d.error.message));
      else w[0](d.result);
    };
    // a send on a closed socket is dropped silently: fail fast instead of waiting out the 20 s timeout
    ws.onclose = () => {
      this.dead = true;
      for (const w of this.wait.values()) w[1](new Error("closed"));
      this.wait.clear();
    };
  }
  static open(url) {
    return new Promise((ok, ko) => {
      const ws = new WebSocket(url);
      ws.onopen = () => ok(new Cdp(ws));
      ws.onerror = () => ko(new Error(`cannot open ${url}`));
    });
  }
  send(method, params = {}, ms = 20000) {
    if (this.dead) return Promise.reject(new Error("closed"));
    const id = ++this.n;
    this.ws.send(JSON.stringify({ id, method, params }));
    return new Promise((ok, ko) => {
      this.wait.set(id, [ok, ko]);
      setTimeout(() => this.wait.delete(id) && ko(new Error(`timeout ${method}`)), ms);
    });
  }
  async eval(expr, ms) {
    const r = await this.send("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true }, ms);
    if (r.exceptionDetails) throw new Error(String(r.exceptionDetails.exception?.description ?? r.exceptionDetails.exception?.value ?? r.exceptionDetails.text));
    return r.result.value;
  }
  close() {
    try {
      this.ws.close();
    } catch {
      /* gone */
    }
  }
}
const list = (port) => fetch(`http://127.0.0.1:${port}/json/list`).then((r) => r.json(), () => null);
async function attach(port, match, ms = 30000) {
  const t = await until(async () => (await list(port))?.find(match), ms);
  return t ? Cdp.open(t.webSocketDebuggerUrl) : null;
}
const isApp = (t) => t.type === "page" && !t.url.startsWith("devtools");
// a selector's box in CSS px, plus the page's scale and size
const box = (c, sel) =>
  c.eval(`(() => { const e = document.querySelector(${JSON.stringify(sel)}); if (!e) return null; e.scrollIntoView({block:"nearest"});
    const r = e.getBoundingClientRect(); const s = getComputedStyle(e);
    return { x: r.x, y: r.y, w: r.width, h: r.height, dpr: devicePixelRatio, iw: innerWidth, ih: innerHeight,
      on: r.width > 0 && r.height > 0 && s.visibility !== "hidden" && r.bottom <= innerHeight + 1 && r.right <= innerWidth + 1 && e.getAttribute("aria-disabled") !== "true" }; })()`);
async function cdpClick(c, sel) {
  const b = await box(c, sel);
  if (!b) throw new Error(`no ${sel}`);
  const x = b.x + b.w / 2, y = b.y + b.h / 2;
  for (const type of ["mousePressed", "mouseReleased"]) await c.send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
}
const osPress = (x, y) => {
  const r = win("click", x, y);
  if (r !== "ok") rec("NOTE", "UX", "the host's mouse was over the Sandbox window during a click", r);
};
// the real Windows mouse on an element: the page's viewport origin on screen comes from the window rectangle
// (a frameless WebView2 window: the client area; Chromium: below its toolbar, equal side borders)
async function osClick(c, sel, proc) {
  // a user clicks the browser forward first (GDM's dialog/window stays over it after a capture)
  if (proc === BP) win("front", BP);
  const b = await until(() => box(c, sel), proc === BP ? 60000 : 5000);
  if (!b) throw new Error(`no ${sel}`);
  if (!b.on) throw new Error(`${sel} is not visible/enabled inside the window (${JSON.stringify(b)})`);
  const w = win("win", proc).split(" ").map(Number);
  if (w.length < 6) throw new Error(`no window for ${proc}`);
  const [wx, wy, ww, wh, cx, cy] = w;
  let ox = cx, oy = cy;
  if (proc === BP) {
    const side = (ww - b.iw * b.dpr) / 2;
    ox = wx + side;
    oy = wy + wh - b.ih * b.dpr - side;
  }
  osPress(Math.round(ox + (b.x + b.w / 2) * b.dpr), Math.round(oy + (b.y + b.h / 2) * b.dpr));
}
const visible = (c, sel) => box(c, sel).then((b) => b?.on ?? false, () => false);

// ---------- fixture web server (deterministic bytes, Range, throttle, cookies, redirects) ----------
const FILES = {
  "gdm-qa-a.zip": 6 << 20,
  "gdm-qa-b.zip": 3 << 20,
  "gdm-qa-c.zip": 2 << 20,
  "gdm-qa-d.zip": 2 << 20,
  "gdm-qa-e.zip": 2 << 20,
  "gdm-qa-f.zip": 2 << 20,
  "gdm-qa-g.zip": 2 << 20,
  "gdm-qa-m1.zip": 2 << 20,
  "gdm-qa-m2.zip": 2 << 20,
  "gdm-qa-m3.zip": 2 << 20,
  "gdm-qa-slow.zip": 24 << 20,
  "gdm-qa-crash.zip": 24 << 20,
  "gdm-qa-net.zip": 24 << 20,
  "gdm-qa-small.zip": 200 << 10,
  "gdm-qa-auth.zip": 2 << 20,
  "gdm-qa-redir.zip": 2 << 20,
  "gdm-qa-later.zip": 2 << 20,
  "gdm-qa-fast.zip": 3 << 20,
  "gdm-qa-dup.zip": 24 << 20,
};
const KHMER = "ឯកសារ-តេស្ត GDM.zip";
const body = (name) => {
  const n = FILES[name] ?? FILES["gdm-qa-c.zip"];
  const b = Buffer.alloc(n);
  let s = crypto.createHash("md5").update(name).digest().readUInt32LE(0) || 1;
  for (let i = 0; i < n; i += 4) {
    s ^= s << 13;
    s ^= s >>> 17;
    s ^= s << 5;
    b.writeUInt32LE(s >>> 0, i);
  }
  return b;
};
const cache = new Map();
const bytesOf = (n) => cache.get(n) ?? (cache.set(n, body(n)), cache.get(n));
const served = []; // [path, range header]
const RATE = { "gdm-qa-slow.zip": 1 << 20, "gdm-qa-crash.zip": 1 << 20, "gdm-qa-net.zip": 768 << 10, "gdm-qa-a.zip": 2 << 20 };
const page = (host) => `<!doctype html><meta charset="utf-8"><title>GDM QA downloads</title>
<style>body{font:18px Segoe UI;margin:24px}a,button{display:block;width:520px;margin:10px 0;padding:14px 18px;background:#1565c0;color:#fff;text-decoration:none;border:0;font:inherit;text-align:left}</style>
<h1>GDM QA</h1>
${Object.keys(FILES)
  .filter((f) => !/auth|redir|m\d/.test(f))
  .map((f) => `<a id="${f.replace(/\W/g, "_")}" href="http://${host}/f/${f}">${f}</a>`)
  .join("\n")}
<a id="khmer" href="http://${host}/cd">Khmer name (Content-Disposition)</a>
<a id="redir" href="http://${host}/redir">Redirect</a>
<a id="auth" href="http://${host}/auth/gdm-qa-auth.zip">Cookie-protected</a>
<button id="many" onclick="for (const f of ['m1','m2','m3']) { const a = document.createElement('a'); a.href='/f/gdm-qa-'+f+'.zip'; a.download = ''; document.body.append(a); a.click(); }">Three files at once</button>
<script>document.cookie = "sess=gdm-qa; path=/";</script>`;
// a Wi-Fi drop as the client sees it: while `outage` is on, open connections go silent (no FIN, no RST) and new
// ones get no answer; connections from before the outage stay dead afterwards (their path is gone)
let outage = false;
let era = 0;
const srv = http.createServer((q, r) => {
  const u = new URL(q.url, "http://x");
  if (outage && u.pathname.includes("gdm-qa-net")) return; // never answered
  served.push([u.pathname, q.headers.range ?? "", q.headers.cookie ?? "", q.headers["user-agent"] ?? ""]);
  if (u.pathname === "/") return r.writeHead(200, { "content-type": "text/html; charset=utf-8" }), r.end(page(q.headers.host));
  if (u.pathname === "/redir") return r.writeHead(302, { location: "/f/gdm-qa-redir.zip" }), r.end();
  let name, extra = {};
  if (u.pathname === "/cd") {
    name = "gdm-qa-c.zip";
    extra = { "content-disposition": `attachment; filename="khmer.zip"; filename*=UTF-8''${encodeURIComponent(KHMER)}` };
  }
  else if (u.pathname.startsWith("/auth/")) {
    if (!/sess=gdm-qa/.test(q.headers.cookie ?? "")) return r.writeHead(403, { "content-type": "text/plain" }), r.end("forbidden: no session cookie");
    name = "gdm-qa-auth.zip";
  } else if (u.pathname.startsWith("/f/")) name = decodeURIComponent(u.pathname.slice(3));
  if (!name || !(name in FILES)) return r.writeHead(404, { "content-type": "text/plain" }), r.end("not found");
  const all = bytesOf(name);
  let a = 0, z = all.length - 1, code = 200;
  const m = /^bytes=(\d+)-(\d*)$/.exec(q.headers.range ?? "");
  if (m) {
    a = +m[1];
    z = m[2] ? Math.min(+m[2], z) : z;
    code = 206;
  }
  r.writeHead(code, {
    "content-type": "application/zip",
    "content-length": z - a + 1,
    "accept-ranges": "bytes",
    etag: `"${name}-v1"`,
    "last-modified": "Sat, 14 Nov 2026 00:00:00 GMT",
    ...(code === 206 ? { "content-range": `bytes ${a}-${z}/${all.length}` } : {}),
    ...extra,
  });
  if (q.method === "HEAD") return r.end();
  // internet-like speed by default (1 MiB/s): over loopback a 2 MB file finished before its dialog could be used
  // small / fast: full loopback speed (the fast one is the old race: done in the browser before GDM took it)
  const rate = RATE[name] ?? (/small|fast/.test(name) ? 0 : 1 << 20);
  if (!rate) return r.end(all.subarray(a, z + 1));
  let p = a;
  const born = era;
  const tick = setInterval(() => {
    if (r.destroyed) return clearInterval(tick);
    if (name === "gdm-qa-net.zip" && (outage || born !== era)) return; // silent: a dead link
    const n = Math.min(rate / 10, z + 1 - p);
    r.write(all.subarray(p, p + n));
    p += n;
    if (p > z) {
      clearInterval(tick);
      r.end();
    }
  }, 100);
  r.on("close", () => clearInterval(tick));
});
await new Promise((ok) => srv.listen(8765, "0.0.0.0", ok));
const want = (name) => crypto.createHash("sha256").update(bytesOf(name)).digest("hex");

// ---------- product handles ----------
let gdm = null; // Cdp to GDM's main window (hidden or not: commands work either way)
const gdmProcs = () => pwsh("@(Get-Process gdm -ErrorAction SilentlyContinue).Count");
const killGdm = () => pwsh("Stop-Process -Name gdm -Force -ErrorAction SilentlyContinue; Start-Sleep 2");
const isDlUrl = (t) => t.url.includes("w=dl");
// the main window by its exact address: a small window made ready at start is about:blank for a moment
const isMain = (u) => /^http:\/\/tauri\.localhost\/(index\.html)?$/.test(u);
async function gdmPage(ms = 30000) {
  gdm?.close();
  const t0 = Date.now();
  gdm = await attach(P_GDM, (t) => isApp(t) && isMain(t.url), ms);
  if (!gdm && ms >= 30000) {
    // slow or stuck? say what runs, wait on, and say how long it took: a start over the limit is a FAIL either way
    const ps = () => pwsh("$c = (Get-CimInstance Win32_Processor).LoadPercentage; \"cpu $c %; free $([int]((Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1KB)) MB; \" + ((Get-CimInstance Win32_Process | Where-Object { $_.Name -like 'gdm*' -or ($_.Name -eq 'msedgewebview2.exe' -and $_.CommandLine -like '*GalaxyDownloadManager*' -and $_.CommandLine -notlike '*--type=*') } | ForEach-Object { \"$($_.Name) $($_.ProcessId) $($_.CreationDate.ToString('HH:mm:ss')) \" + ($_.CommandLine -replace '^.*?\\.exe\"?', '').Substring(0, [Math]::Min(60, ($_.CommandLine -replace '^.*?\\.exe\"?', '').Length)) }) -join ' | ')");
    rec("NOTE", "START", "no main window page yet", `${ps()} ;; pages ${JSON.stringify((await list(P_GDM))?.map((t) => t.url) ?? null)} ;; ${shot("START", "late")}`);
    gdm = await attach(P_GDM, (t) => isApp(t) && isMain(t.url), 180000);
    check("START", false, "GDM's main window is up in time", gdm ? `slow: ${Math.round((Date.now() - t0) / 1000)} s` : `never in ${Math.round((Date.now() - t0) / 1000)} s; ${ps()}`);
  }
  // attached to a page that only begins to load: nothing can be asked of it yet
  if (gdm) await until(() => gdm.eval("!!window.__TAURI_INTERNALS__").catch(() => false), 10000, 250);
  return gdm;
}
const gdmReady = async () => gdm ?? (await gdmPage(5000));
// GDM is gone (killed / quit): every DevTools handle to it is dead
function offGdm() {
  gdm?.close();
  gdm = null;
  for (const c of dlConns.values()) c.close();
  dlConns.clear();
  killGdm();
}
const WAKES = "(Get-ScheduledTask -ErrorAction SilentlyContinue | Where-Object TaskPath -like '*GoldenIQ*').TaskName";
const RUNS = "(Get-Item HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run).Property | ForEach-Object { $_ + '=' + (Get-ItemProperty HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run).$_ } | Where-Object { $_ -match 'gdm' }";
const inv = (cmd, args = {}, ms) => gdm.eval(`window.__TAURI_INTERNALS__.invoke(${JSON.stringify(cmd)}, ${JSON.stringify(args)})`, ms);
// the newest 1000 rows are enough for every QA step (the list API is paged since the million-row change)
const jobs = () => inv("list_page", { lq: { view: "all" }, offset: 0, limit: 1000, count: false }).then((p) => p.rows, () => inv("snapshot", { q: null }).then((s) => s.jobs)); // snapshot: the public 1.0.0 (step U)
const jobBy = async (name) => (await jobs()).find((j) => j.name === name || j.url.endsWith("/" + name));
const fileOf = (j) => path.join(j.dir, j.name);
// a job whose host is private (this fixture: 127.0.0.1 / the LAN address) fails with "Forbidden: host -> ip
// (private ...)" until the user clicks the row's "Allow" (job_allow_private, then it starts again)
async function unblock(j) {
  if (j?.state === "failed" && /private/i.test(j.error_code ?? "")) {
    await inv("job_allow_private", { id: j.id });
    await inv("job_start", { id: j.id, decision: null });
    allowClicks++;
  }
  return j;
}
let allowClicks = 0;
async function finish(name, ms = 90000) {
  return until(async () => {
    const j = await unblock(await jobBy(name));
    return j?.state === "complete" ? j : null;
  }, ms, 700);
}
// Add URL puts the file in the Download info dialog, not started (IDM's flow): Start = info_confirm
async function addStarted(url) {
  const id = await inv("add_url", { url });
  return inv("info_confirm", { id, name: null, category: null, later: false });
}

// ---------- v2 small download windows: dl-0..dl-3, index.html?w=dl, 520x360 CSS px, views A / B / C ----------
const SCALE = (+pwsh("(Get-ItemProperty 'HKCU:\\Control Panel\\Desktop\\WindowMetrics' -ErrorAction SilentlyContinue).AppliedDPI") || 96) / 96;
// GDM's windows on screen (visible, not minimized), physical px; a small window is told apart by its size
const gdmWins = () =>
  win("wins", "gdm")
    .split(";")
    .map((s) => s.trim().split(" ").map(Number))
    .filter((a) => a.length === 6)
    .map(([x, y, w, h, cx, cy]) => ({ x, y, w, h, cx, cy }));
// views A/B/C resize the window (A 520 wide, B/C 460; 274 to 360 tall); the main window starts at 1100x700
const isDl = (r) => r.w <= 600 * SCALE && r.w >= 400 * SCALE && r.h <= 420 * SCALE && r.h >= 220 * SCALE;
const dlShown = () => gdmWins().filter(isDl);
const mainShown = () => gdmWins().some((r) => !isDl(r));
const dlConns = new Map(); // DevTools target id -> Cdp
// what a small window shows; null = its slot is free (hidden dl-0 keeps its old page, so the slot is asked first)
const POP = `(async () => { const id = (await window.__TAURI_INTERNALS__.invoke("tick", { toastAfter: 0 })).job; if (!id) return null;
  const q = (s) => document.querySelector(s);
  const v = q(".pfield") ? "a" : q(".pbar.done") ? "c" : q(".pbig") ? "b" : "";
  return { id, v, name: q(".pname")?.textContent ?? "", title: document.title }; })()`;
const viewOf = (c) => c.eval(POP).catch(() => null);
// every small window that holds a job: [{ c, id, v, name, title }]
async function dlPages() {
  const out = [];
  for (const t of ((await list(P_GDM)) ?? []).filter((t) => t.type === "page" && isDlUrl(t))) {
    let c = dlConns.get(t.id);
    if (!c) {
      c = await Cdp.open(t.webSocketDebuggerUrl).catch(() => null);
      if (!c) continue;
      dlConns.set(t.id, c);
    }
    const s = await viewOf(c);
    if (s) out.push({ c, ...s });
  }
  return out;
}
const hit = (p, m) => (typeof m === "string" ? p.name === m || p.title.includes(m) : m.test(p.name));
const findA = async (m) => (await dlPages()).find((p) => p.v === "a" && hit(p, m));
// the same window (same DevTools target) reaches one of the views `v`; `fix` clicks "Allow" for this PC's address
const waitOn = (c, v, ms = 25000, fix = false) =>
  until(async () => {
    const s = await viewOf(c);
    if (s && fix && (await gdmReady())) await unblock((await jobs()).find((j) => j.id === s.id));
    return s && v.includes(s.v) ? s : null;
  }, ms, fix ? 400 : 150);
const closed = (c) => until(async () => !(await viewOf(c)), 5000, 200);
// a finished window (C) is closed and a progress one (B) hidden, as a user would: four slots are all there are
async function clearDl() {
  for (const p of await dlPages()) {
    // what Close (C) and Hide (B) do; the buttons' classes change with the file type, the command does not
    if (p.v === "c" || p.v === "b") await p.c.eval(`window.__TAURI_INTERNALS__.invoke("popup_close", { id: ${JSON.stringify(p.id)} })`).catch(() => {});
  }
  await sleep(300);
}
// the real Windows mouse on a small window's element (frameless: the client origin is the page's origin)
async function dlClick(c, sel) {
  const b = await until(async () => {
    const x = await box(c, sel);
    return x?.on ? x : null;
  }, 5000, 150);
  if (!b) throw new Error(`${sel} not clickable in the small window (${JSON.stringify(await box(c, sel).catch((e) => e.message))})`);
  const ws = dlShown();
  if (!ws.length) throw new Error(`no small window on screen (${win("list", "gdm")})`);
  // more than one on screen: the one nearest to where this page says it is
  const [sx, sy] = await c.eval("[screenX * devicePixelRatio, screenY * devicePixelRatio]").catch(() => [0, 0]);
  const w = ws.sort((p, q) => Math.hypot(p.cx - sx, p.cy - sy) - Math.hypot(q.cx - sx, q.cy - sy))[0];
  osPress(Math.round(w.cx + (b.x + b.w / 2) * b.dpr), Math.round(w.cy + (b.y + b.h / 2) * b.dpr));
}
const BTN = { download: ".pacts .btn-p", later: ".pacts .btn-s", cancel: ".pacts .btn-g", pause: ".pacts .btn-s", hide: ".pacts .btn-s:last-child", folder: ".pacts button:has(svg)" };
const explorerDirs = () => pwsh("(New-Object -ComObject Shell.Application).Windows() | ForEach-Object { $_.Document.Folder.Self.Path }").split(/\r?\n/).filter(Boolean);
const closeExplorer = () => pwsh("(New-Object -ComObject Shell.Application).Windows() | ForEach-Object { $_.Quit() }");

let br = null; // Cdp to the Chromium tab
let chrome = null;
const BRDL = path.join(HOME, "Downloads", "browser-own"); // where the browser itself would save (fallback)
async function startBrowser() {
  const prof = path.join(os.tmpdir(), `gdm-qa-prof-${Date.now()}`);
  fs.mkdirSync(path.join(prof, "Default"), { recursive: true });
  fs.mkdirSync(BRDL, { recursive: true });
  fs.writeFileSync(path.join(prof, "Default", "Preferences"), JSON.stringify({ download: { default_directory: BRDL, prompt_for_download: false }, profile: { content_settings: { exceptions: { automatic_downloads: { "http://127.0.0.1:8765,*": { setting: 1 } } } } } }));
  // branded Chrome/Edge 137+ ignore --load-extension: DevTools does what "Load unpacked" does, over its pipe only
  const how = BRANDED ? ["--remote-debugging-pipe", "--enable-unsafe-extension-debugging"] : [`--disable-extensions-except=${EXT}`, `--load-extension=${EXT}`];
  chrome = spawn(CHROME, [`--user-data-dir=${prof}`, ...how, `--remote-debugging-port=${P_BR}`, "--no-first-run", "--no-default-browser-check", "--start-maximized", "http://127.0.0.1:8765/"], { stdio: BRANDED ? ["ignore", "ignore", "ignore", "pipe", "pipe"] : "ignore" });
  if (BRANDED) {
    const [to, from] = [chrome.stdio[3], chrome.stdio[4]];
    for (const p of [to, from]) p.on("error", () => {}); // the browser is killed at the end of a step
    const reply = new Promise((ok) => {
      let buf = "";
      from.on("data", (d) => (buf += d).includes("\0") && ok(buf.slice(0, buf.indexOf("\0"))));
    });
    to.write(JSON.stringify({ id: 1, method: "Extensions.loadUnpacked", params: { path: EXT } }) + "\0");
    const r = await Promise.race([reply, sleep(30000).then(() => "no reply in 30 s")]);
    if (!r.includes(DEV_ID)) rec("FAIL", "BR", "the browser loads the unpacked extension", r);
  }
  br = await attach(P_BR, (t) => t.type === "page" && t.url.startsWith("http://127.0.0.1:8765"), 30000);
  // DevTools joined while the first page was still on its way, and Chromium 158 then drops that page (about:blank)
  await until(async () => {
    if (await br.eval("location.port === '8765' && document.readyState === 'complete'").catch(() => false)) return true;
    await br.send("Page.navigate", { url: "http://127.0.0.1:8765/" }).catch(() => {});
    return false;
  }, 15000, 1000);
  return br;
}
async function stopBrowser() {
  br?.close();
  try {
    chrome?.kill();
  } catch {
    /* gone */
  }
  pwsh(`Get-Process ${BP} -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1`);
}
const browserSaved = () => fs.readdirSync(BRDL).filter((f) => !f.endsWith(".crdownload") && !f.endsWith(".tmp"));
const extWorker = async () => (await list(P_BR))?.find((t) => t.type === "service_worker" && t.url.includes(DEV_ID));

// one browser click -> GDM's small window in the capture view (A); returns that window's page, or null.
// `m`: the file name (or a RegExp on it) the window must show. Cold = GDM was not running (bridge starts it).
async function capture(id, linkSel, m, { cold = false } = {}) {
  await clearDl();
  await osClick(br, linkSel, BP);
  const t0 = Date.now();
  // a small fast file can already be in C when the harness first looks; any view of this file counts
  const anyView = async () => (await dlPages()).find((p) => hit(p, m));
  let a = await until(anyView, cold ? 45000 : 6000, 100);
  // a click swallowed by a browser bubble (first run after a restart): click again; GDM keeps one job per link
  if (!a && !cold) {
    rec("NOTE", id, "no window after 6 s: clicked again", win("fg"));
    await osClick(br, linkSel, BP);
    a = await until(anyView, 20000, 100);
  }
  const secs = ((Date.now() - t0) / 1000).toFixed(1);
  if (!a) {
    const ps = (await dlPages()).map((p) => `${p.v}:${p.name}`).join(", ");
    rec("NOTE", id, "after the click", `small windows [${ps}] · on screen ${win("list", "gdm")} · fg ${win("fg")} · gdm processes ${gdmProcs()}`);
    rec("NOTE", id, "screen", shot(id, "no-window"));
  }
  if (!check(id, !!a, `click ${m} in the browser -> GDM's small download window (A) appears`, a ? `${secs} s` : "")) return null;
  if (cold) rec("NOTE", id, "cold start: browser click -> small window shown", `${secs} s`);
  else check(id, +secs <= 2, "the small window is up within 2 s of the click", `${secs} s`);
  check(id, dlShown().length >= 1 && !mainShown(), "the small window is on screen; the MAIN window stays hidden", win("list", "gdm"));
  const fg = win("fg");
  rec(fg.startsWith("gdm|") ? "PASS" : "FAIL", id, "the small window comes over the browser (foreground is GDM)", fg);
  rec("NOTE", id, "window shows", ((await a.c.eval(`document.querySelector("#pop")?.innerText ?? ""`).catch(() => "")) || "").replace(/\s+/g, " ").slice(0, 200));
  rec("NOTE", id, "screen", shot(id, "capture"));
  return a;
}
// Download with the real mouse -> the same window shows progress (B) -> then complete (C); returns the finished job
async function download(id, a) {
  if (a.v === "c") {
    rec("NOTE", id, "the file finished while the capture view was up: the window is already Download complete (C)", "");
    return (await jobs()).find((j) => j.id === a.id && j.state === "complete") ?? null;
  }
  await sleep(500); // C-03: Download takes clicks after 400 ms
  await dlClick(a.c, BTN.download);
  const b = await waitOn(a.c, "bc", 8000);
  check(id, !!b, "Download turns the same window into the progress view (B)", b ? (b.v === "c" ? "already done: straight to C" : "") : JSON.stringify(await viewOf(a.c)));
  if (b?.v === "b") rec("NOTE", id, "progress view", shot(id, "progress"));
  const c = b?.v === "c" ? b : await waitOn(a.c, "c", 90000, true);
  check(id, !!c, "when done, the same window shows 'Download complete' (C)", c ? "" : JSON.stringify(await viewOf(a.c)));
  if (c) rec("NOTE", id, "complete view", shot(id, "complete"));
  const s = c ?? (await viewOf(a.c));
  if (!s || !(await gdmReady())) return null;
  return (await jobs()).find((j) => j.id === s.id && j.state === "complete") ?? null;
}
const captureAndStart = async (id, linkSel, m, o) => {
  const a = await capture(id, linkSel, m, o);
  return a ? download(id, a) : null;
};
function verify(id, j, name, expectName = name) {
  if (!check(id, !!j, `${expectName} finished in GDM`)) return;
  const f = fileOf(j);
  check(id, j.name === expectName, `saved under the right name`, j.name);
  check(id, fs.existsSync(f) && sha(f) === want(name), `bytes on disk are exact (sha-256)`, f);
  check(id, !fs.existsSync(f + ".part") && !fs.existsSync(f + ".part.gdm"), "no partial file left next to it");
  const z = zone(f);
  check(id, /ZoneId=3/.test(z), "Mark of the Web on the file (SmartScreen/Office see it came from the internet)", z.replace(/\s+/g, " "));
  // .crdownload too: the extension pauses the browser's copy first and must cancel it once GDM has the file
  const own = fs.readdirSync(BRDL);
  check(id, own.length === 0, "the browser did not ALSO save a copy (no file, no .crdownload)", own.join(", "));
}

// ================= the run =================
const step = async (id, fn) => {
  try {
    await fn();
  } catch (e) {
    rec("FAIL", id, "step crashed", e.stack?.split("\n").slice(0, 3).join(" | ") ?? e);
    rec("NOTE", id, "screen", shot(id, "crash"));
  }
};
// DevTools ports for the two WebView2 apps: machine policy keyed by exe name (an elevated host ignores the
// WEBVIEW2_* variable). Test only; the Sandbox is thrown away.
for (const [exe, port] of [["gdm.exe", P_GDM], ["gdm-setup.exe", P_SETUP]])
  spawnSync("reg", ["add", "HKLM\\SOFTWARE\\Policies\\Microsoft\\Edge\\WebView2\\AdditionalBrowserArguments", "/v", exe, "/t", "REG_SZ", "/d", `--remote-debugging-port=${port}`, "/f"]);

await step("A", async () => {
  rec("NOTE", "A1", "Windows", pwsh("(Get-CimInstance Win32_OperatingSystem | ForEach-Object { $_.Caption + ' ' + $_.Version })"));
  rec("NOTE", "A1", "WebView2 runtime", pwsh("(Get-ItemProperty 'HKLM:\\SOFTWARE\\WOW6432Node\\Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}' -ErrorAction SilentlyContinue).pv"));
  rec("NOTE", "A1", "screen / work area (physical px) / scale", `${win("screen")} / ${win("area")} / ${pwsh("(Get-ItemProperty 'HKCU:\\Control Panel\\Desktop\\WindowMetrics' -ErrorAction SilentlyContinue).AppliedDPI")} dpi`);
  for (const f of ["gdm-setup.exe", "setup.exe"]) rec("NOTE", "A1", `artifact ${f}`, sha(path.join(IN, f)));
  rec("NOTE", "A1", "built from", fs.readFileSync(path.join(IN, "built.txt"), "utf8").split("\n")[0]);
  check("A2", pwsh("Test-Path C:\\Windows\\System32\\vcruntime140.dll") === "False", "clean machine: no Visual C++ runtime installed (the product must not need it)");
});

// ---- B: GDM Setup, the file people download ----
await step("B", async () => {
  const t0 = Date.now();
  const p = spawn(path.join(IN, "gdm-setup.exe"), [], { stdio: "ignore" });
  const su = await attach(P_SETUP, isApp, 40000);
  if (!check("B1", !!su, "GDM Setup opens its window", `${((Date.now() - t0) / 1000).toFixed(1)} s`)) {
    // a window without DevTools is the harness's problem, no window is the product's: say which
    rec("NOTE", "B1", "screen", shot("B1", "setup-missing"));
    rec("NOTE", "B1", "its processes and window", pwsh("Get-CimInstance Win32_Process | Where-Object { $_.Name -in 'gdm-setup.exe','msedgewebview2.exe' } | ForEach-Object { $_.Name + ' devtools=' + ($_.CommandLine -match 'remote-debugging-port') }; 'title: ' + (Get-Process gdm-setup -ErrorAction SilentlyContinue).MainWindowTitle").replace(/\s+/g, " "));
    return;
  }
  await until(() => visible(su, "#go"), 10000);
  rec("NOTE", "B1", "screen", shot("B1", "setup-welcome"));
  const dir = await su.eval(`document.querySelector("#dir")?.textContent`);
  check("B2", /AppData\\Local/i.test(dir ?? ""), "per-user install folder shown (no admin needed)", dir);
  check("B2", (await su.eval(`document.querySelector("#nopayload")?.hidden`)) === true, "the installer carries the app (no 'empty setup' note)");
  await osClick(su, "#go", "gdm-setup");
  rec("NOTE", "B3", "screen", shot("B3", "setup-running"));
  const done = await until(() => su.eval(`!document.querySelector("#p-done").hidden || !document.querySelector("#p-fail").hidden`), 120000, 700);
  const ok = done && (await su.eval(`!document.querySelector("#p-done").hidden`));
  rec("NOTE", "B3", "screen", shot("B3", "setup-done"));
  if (!check("B3", !!ok, "install finishes on the 'done' page", ok ? `${((Date.now() - t0) / 1000).toFixed(1)} s` : await su.eval(`document.querySelector("#err")?.textContent`))) return;
  rec("NOTE", "B3", "browsers listed by Setup", (await su.eval(`document.querySelector("#browsers")?.innerText`))?.replace(/\s+/g, " "));
  check("B4", fs.existsSync(path.join(INST, "gdm.exe")) && fs.existsSync(path.join(INST, "gdm-bridge.exe")), "gdm.exe + gdm-bridge.exe installed", INST);
  const un = pwsh("Get-ChildItem HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall | ForEach-Object { Get-ItemProperty $_.PSPath } | Where-Object DisplayName -like 'Galaxy*' | ForEach-Object { $_.DisplayName + '|' + $_.DisplayVersion + '|' + $_.Publisher }");
  check("B4", /Galaxy Download Manager\|\d+\.\d+\.\d+\|GoldenIQ/.test(un), "Apps & features entry (name, version, publisher)", un);
  const lnk = pwsh("@(Get-ChildItem \"$env:APPDATA\\Microsoft\\Windows\\Start Menu\" -Recurse -Filter 'Galaxy*.lnk').Count");
  check("B4", +lnk >= 1, "Start menu shortcut");
  // native messaging host: the installer's step (not repaired by this harness)
  for (const k of ["Google\\Chrome", "Microsoft\\Edge", "Mozilla"]) {
    const v = pwsh(`(Get-ItemProperty 'HKCU:\\Software\\${k}\\NativeMessagingHosts\\*' -ErrorAction SilentlyContinue | Where-Object PSChildName -like '*gdm*').'(default)'`);
    const ok2 = v && fs.existsSync(v);
    const m = ok2 ? JSON.parse(fs.readFileSync(v, "utf8")) : {};
    const good = ok2 && fs.existsSync(m.path) && (k === "Mozilla" ? (m.allowed_extensions ?? []).length > 0 : (m.allowed_origins ?? []).includes(`chrome-extension://${DEV_ID}/`));
    check("B5", !!good, `browser link registered for ${k} (manifest + allowed extension + bridge path)`, v || "missing");
  }
  await osClick(su, "#open", "gdm-setup");
  // the host's own mouse can take the pointer away between the move and the press (2026-12-25)
  let opened = await gdmPage(15000);
  if (!opened && p.exitCode === null) {
    rec("NOTE", "B6", "GDM did not start: 'Open GDM' pressed again", shot("B6", "again"));
    await osClick(su, "#open", "gdm-setup");
    opened = await gdmPage(30000);
  }
  check("B6", !!opened, "'Open GDM' on the done page starts GDM");
  check("B6", !!(await until(() => p.exitCode !== null, 10000)), "GDM Setup closes after that");
  su.close();
});

// ---- C: first run ----
await step("C", async () => {
  if (!gdm) await gdmPage();
  await until(() => visible(gdm, ".ob .card"), 15000);
  const [x, y, w, h] = win("win", "gdm").split(" ").map(Number);
  const [ax, ay, aw, ah] = win("area").split(" ").map(Number);
  check("C1", x >= ax && y >= ay && x + w <= ax + aw && y + h <= ay + ah, "the window fits inside the screen (no button below the taskbar)", `window ${x},${y} ${w}x${h} / work area ${ax},${ay} ${aw}x${ah}`);
  for (let s = 1; s <= 3; s++) {
    rec("NOTE", "C2", `onboarding step ${s}`, shot("C2", `onboarding-${s}`));
    const ok = await visible(gdm, ".ob .mfoot .btn-p");
    if (!check("C2", ok, `step ${s}: the main button is visible and reachable`)) break;
    await osClick(gdm, ".ob .mfoot .btn-p", "gdm");
    await sleep(700);
  }
  const main = await until(() => visible(gdm, "#shell .rail"), 10000);
  check("C2", !!main, "onboarding ends in the main window");
  check("C2", (await inv("settings_get")).onboarded === true, "onboarding remembered");
  rec("NOTE", "C2", "main window", shot("C2", "main"));
  // v2: a fresh install starts with Windows, in the tray (owner 2026-12-10)
  const run = pwsh(RUNS);
  check("C5", /gdm\.exe"?\s+--background/i.test(run), "fresh install: 'Start with Windows' is on (HKCU Run entry with --background)", run || "no Run entry");
  check("C5", (await inv("settings_get")).autostart === true, "and Settings shows it on");
  // second launch = the same GDM (single instance)
  spawn(path.join(INST, "gdm.exe"), [], { stdio: "ignore", detached: true }).unref();
  await sleep(5000);
  check("C3", gdmProcs() === "1", "starting GDM again opens the same GDM (one process)", `gdm processes ${gdmProcs()}`);
  // closing the window keeps GDM in the tray
  await osClick(gdm, ".tbar .close, button.close[aria-label]", "gdm").catch(() => cdpClick(gdm, "button.close"));
  await sleep(2000);
  check("C4", gdmProcs() === "1" && win("win", "gdm") === "none", "closing the window keeps GDM running in the tray (no window left on screen)", `procs ${gdmProcs()} visible: ${win("list", "gdm")}`);
  rec("NOTE", "C4", "screen after closing", shot("C4", "closed"));
  spawn(path.join(INST, "gdm.exe"), [], { stdio: "ignore", detached: true }).unref();
  check("C4", !!(await until(() => win("win", "gdm") !== "none", 8000)), "starting GDM from the Start menu shows the window again");
});

// ---- D: browser -> GDM, like a user (v2: a small window per download; the main window stays in the tray) ----
await step("D0", async () => {
  if (!check("D0", !!CHROME && fs.existsSync(CHROME), "test browser present", CHROME)) return;
  // GDM runs in the tray (Start with Windows); C4 left the main window open: the user closes it first
  await gdmReady();
  if (mainShown()) await osClick(gdm, ".tbar .close, button.close[aria-label]", "gdm").catch(() => cdpClick(gdm, "button.close"));
  await sleep(1500);
  check("D0", !mainShown(), "main window closed to the tray before the browser tests", win("list", "gdm"));
  await startBrowser();
  check("D0", !!(await until(extWorker, 15000)), "GDM extension loaded in the browser", DEV_ID);
  rec("NOTE", "D0", "screen", shot("D0", "browser-page"));
});
await step("D1", async () => {
  const a = await capture("D1", "#gdm_qa_a_zip", "gdm-qa-a.zip");
  if (!a) return;
  const j = await download("D1", a);
  verify("D1", j, "gdm-qa-a.zip");
  const hit = served.filter(([p]) => p === "/f/gdm-qa-a.zip");
  check("D1", hit.every(([, , , ua]) => /Chrome\//.test(ua)), "GDM asked with the browser's own User-Agent", hit.map(([, , , ua]) => ua.slice(0, 40)).join(" ; "));
  if (!j) return;
  // "Open folder" in C with the real mouse: Explorer on the file's folder, the small window goes away
  await dlClick(a.c, BTN.folder);
  const want1 = path.resolve(j.dir).toLowerCase();
  const at = await until(() => explorerDirs().find((d) => path.resolve(d).toLowerCase() === want1), 10000, 700);
  check("D1", !!at, "'Open folder' opens Explorer on the file's folder", at || `${explorerDirs().join(", ") || "no Explorer window"} (want ${j.dir})`);
  check("D1", !!(await closed(a.c)), "and the small window closes");
  rec("NOTE", "D1", "screen", shot("D1", "open-folder"));
  closeExplorer();
});
await step("D2", async () => verify("D2", await captureAndStart("D2", "#khmer", /ឯកសារ|khmer/i), "gdm-qa-c.zip", KHMER));
await step("D3", async () => {
  // Cancel in A: no job, no file, no partial file, and the browser does not keep it either
  const a = await capture("D3", "#gdm_qa_b_zip", "gdm-qa-b.zip");
  if (!a) return;
  await sleep(500);
  await dlClick(a.c, BTN.cancel);
  check("D3", !!(await closed(a.c)), "Cancel closes the small window");
  await sleep(4000);
  await gdmReady();
  const j = await jobBy("gdm-qa-b.zip");
  const left = fs.readdirSync(path.join(HOME, "Downloads"), { recursive: true }).filter((f) => String(f).includes("gdm-qa-b"));
  check("D3", !j && !left.length, "Cancel: no job, no file, no partial file anywhere (GDM's or the browser's)", `${j?.state ?? "no job"} ${left.join(",")}`);
});
await step("D3b", async () => {
  // Later in A: the window closes, the job waits in the main queue, nothing downloads
  const a = await capture("D3b", "#gdm_qa_later_zip", "gdm-qa-later.zip");
  if (!a) return;
  await sleep(500);
  await dlClick(a.c, BTN.later);
  check("D3b", !!(await closed(a.c)), "Later closes the small window");
  await sleep(3000);
  await gdmReady();
  const j = await jobBy("gdm-qa-later.zip");
  const q = JSON.stringify(await inv("queue_list"));
  check("D3b", !!j && !["downloading", "complete"].includes(j.state) && q.includes(j.id), "Later: the job is listed, not downloading, and in a queue", `${j?.state} ${j?.done} in queue: ${!!j && q.includes(j.id)}`);
  const own = fs.readdirSync(BRDL).filter((f) => f.includes("gdm-qa-later"));
  check("D3b", !own.length, "the browser did not keep it", own.join(", "));
});
await step("D4", async () => {
  // the same file again after it finished: a new job with a new name, the first file untouched
  await gdmReady();
  const first = await jobBy("gdm-qa-a.zip");
  const before = sha(fileOf(first));
  const a = await capture("D4", "#gdm_qa_a_zip", /^gdm-qa-a/);
  if (!a) return;
  const s = await download("D4", a);
  check("D4", !!s && s.id !== first.id && s.name !== first.name, "a second copy gets a new name, never overwrites", s?.name);
  check("D4", sha(fileOf(first)) === before, "the first file is untouched");
});
await step("D5", async () => verify("D5", await captureAndStart("D5", "#redir", "gdm-qa-redir.zip"), "gdm-qa-redir.zip"));
await step("D6", async () => {
  const j = await captureAndStart("D6", "#auth", "gdm-qa-auth.zip");
  verify("D6", j, "gdm-qa-auth.zip");
  check("D6", served.some(([p, , c]) => p === "/auth/gdm-qa-auth.zip" && /sess=gdm-qa/.test(c)), "the browser's login cookie went with GDM's request");
});
await step("D7", async () => {
  // three downloads at once = three captures = three small windows (all four slots are free after clearDl)
  await clearDl();
  await osClick(br, "#many", BP);
  const ps = await until(async () => {
    const a = (await dlPages()).filter((p) => p.v === "a" && /gdm-qa-m\d/.test(p.name));
    return a.length === 3 ? a : null;
  }, 20000, 300);
  rec("NOTE", "D7", "screen", shot("D7", "three"));
  if (!check("D7", !!ps, "three files at once -> three small windows (A)", (await dlPages()).map((p) => `${p.v}:${p.name}`).join(", "))) return;
  check("D7", !mainShown(), "the main window stays hidden", win("list", "gdm"));
  await sleep(500);
  // the three windows sit on top of each other: Download through DevTools (the real mouse is covered by D1)
  for (const p of ps) await cdpClick(p.c, BTN.download);
  for (const f of ["gdm-qa-m1.zip", "gdm-qa-m2.zip", "gdm-qa-m3.zip"]) {
    const j = await finish(f, 60000);
    check("D7", !!j && sha(fileOf(j)) === want(f), `${f} complete and exact`);
  }
});
await step("D8", async () => {
  await clearDl();
  await osClick(br, "#gdm_qa_small_zip", BP);
  const saved = await until(() => browserSaved().includes("gdm-qa-small.zip"), 15000);
  const mine = (await dlPages()).filter((p) => p.name === "gdm-qa-small.zip");
  check("D8", !!saved && !mine.length, "a file under the 1 MB catch size stays with the browser (no small window)", browserSaved().join(","));
  for (const f of fs.readdirSync(BRDL)) fs.rmSync(path.join(BRDL, f));
});
await step("D9", async () => {
  await stopBrowser();
  await startBrowser();
  check("D9", !!(await until(extWorker, 15000)), "after a browser restart the extension is back");
  verify("D9", await captureAndStart("D9", "#gdm_qa_e_zip", "gdm-qa-e.zip"), "gdm-qa-e.zip");
});
await step("D10", async () => {
  // MV3: Chrome stops an idle service worker; a click must wake it and still be caught
  const w = await extWorker();
  if (w) await fetch(`http://127.0.0.1:${P_BR}/json/close/${w.id}`).catch(() => {});
  await sleep(2000);
  rec("NOTE", "D10", "worker after stop", (await extWorker()) ? "still listed" : "stopped");
  verify("D10", await captureAndStart("D10", "#gdm_qa_f_zip", "gdm-qa-f.zip"), "gdm-qa-f.zip");
});
await step("D20", async () => {
  // the keyboard alone, the window as it came up: Esc = Cancel, Enter = Download, Esc closes "Download complete"
  const key = (k) => pwsh(`Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait('${k}')`);
  const a = await capture("D20", "#gdm_qa_b_zip", "gdm-qa-b.zip");
  if (!a) return;
  await sleep(500);
  key("{ESC}");
  check("D20", !!(await closed(a.c)), "Esc closes the small window");
  await sleep(2000);
  await gdmReady();
  check("D20", !(await jobBy("gdm-qa-b.zip")), "Esc = Cancel: no job");
  const b = await capture("D20", "#gdm_qa_b_zip", "gdm-qa-b.zip");
  if (!b) return;
  await sleep(500);
  key("{ENTER}");
  const c = await waitOn(b.c, "c", 90000, true);
  check("D20", !!c, "Enter = Download, up to 'Download complete'", c ? "" : JSON.stringify(await viewOf(b.c)));
  verify("D20", await jobBy("gdm-qa-b.zip"), "gdm-qa-b.zip");
  key("{ESC}");
  check("D20", !!(await closed(b.c)), "Esc closes 'Download complete'");
});
await step("D22", async () => {
  // Alt alone (Tauri taps it too, to bring a window up): GDM stood still in Windows' menu mode and ate the next click
  const a = await capture("D22", "#gdm_qa_c_zip", "gdm-qa-c.zip");
  if (!a) return;
  await sleep(500);
  pwsh("Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait('%')");
  await gdmReady();
  const up = await Promise.race([inv("list_counts").then(() => true), sleep(5000)]);
  check("D22", up === true, "Alt pressed in the small window: GDM still answers");
  verify("D22", await download("D22", a), "gdm-qa-c.zip");
});
await step("D21", async () => {
  // minimized and back. The "Download complete" window that came up by itself: its [-] made it vanish, and minimized by
  // Windows (Win+M, Win+D) it was opened again off every screen; the main window came back as an 83x28 strip
  const a = await capture("D21", "#gdm_qa_e_zip", /^gdm-qa-e/);
  if (!a) return;
  await sleep(500);
  await dlClick(a.c, BTN.download);
  await waitOn(a.c, "b", 8000);
  await clearDl(); // closed while it downloads; the user goes on in the browser
  win("front", BP);
  const c = await until(async () => (await dlPages()).find((p) => p.v === "c" && /^gdm-qa-e/.test(p.name)), 60000, 500);
  if (!check("D21", !!c && dlShown().length === 1, "its window comes up again when the file is done", win("list", "gdm"))) return;
  check("D21", win("fg").startsWith(`${BP}|`), "without taking the keyboard from the browser", win("fg"));
  rec("NOTE", "D21", "over the browser", shot("D21", "done-over-browser"));
  const min = () => win("list", "gdm").includes(" min");
  await dlClick(c.c, ".wctl button:first-child");
  check("D21", !!(await until(min, 5000, 500)), "[-] puts it on the taskbar", win("list", "gdm"));
  await gdmReady();
  const back = async (what) => {
    await inv("popup_open", { id: c.id });
    check("D21", !!(await until(() => dlShown().length === 1, 5000, 500)), `${what}, then opened from the list: on screen`, win("list", "gdm"));
  };
  await back("minimized with [-]");
  win("front", BP);
  await back("minimized by Windows");
  win("front", BP);
  win("close", "gdm");
  check("D21", !!(await until(() => !win("list", "gdm").includes("Tauri Window"), 5000, 500)), "closed from the taskbar while minimized", win("list", "gdm"));
  await inv("show_main_job", { id: c.id });
  await until(mainShown, 5000, 500);
  win("front", BP);
  win("close", "gdm");
  await sleep(1000);
  await inv("show_main_job", { id: c.id });
  check("D21", !!(await until(mainShown, 5000, 500)), "the main window, minimized by Windows and closed from the taskbar, comes back whole", win("list", "gdm"));
  rec("NOTE", "D21", "main window", shot("D21", "main-back"));
  win("close", "gdm");
  await until(() => !mainShown(), 5000, 500);
});
await step("D23", async () => {
  // a finished file in the list (IDM): dragged out with the real mouse, onto the desktop and onto a queue; Move or
  // rename with the native dialog; Download again
  await clearDl();
  const j = await jobBy("gdm-qa-c.zip");
  if (!check("D23", j?.state === "complete", "a finished file is in the list", j?.state)) return;
  pwsh("(New-Object -ComObject Shell.Application).MinimizeAll()");
  await sleep(1500);
  await inv("show_main_job", { id: j.id });
  await until(mainShown, 5000, 500);
  await sleep(1500);
  const [, , aw, ah] = win("area").split(" ").map(Number);
  win("size", "gdm", aw - 500, ah - 60);
  await sleep(500);
  const m = gdmWins().find((r) => !isDl(r));
  const at = async (sel, dx) => {
    const b = await box(gdm, sel);
    return b && [Math.round(m.cx + (b.x + (dx ?? b.w / 2)) * b.dpr), Math.round(m.cy + (b.y + b.h / 2) * b.dpr)];
  };
  const row = await at(`#row-${j.id}`, 120);
  const spot = [Math.round((m.x + m.w + aw) / 2), Math.round(ah / 2)]; // the desktop beside GDM's window
  const desk = path.join(HOME, "Desktop", j.name);
  fs.rmSync(desk, { force: true });
  win("drag", ...row, ...spot);
  const out = await until(() => fs.existsSync(desk) && sha(desk) === want("gdm-qa-c.zip"), 15000, 500);
  rec("NOTE", "D23", "dragged out", shot("D23", "drag-out"));
  check("D23", !!out, "dragged from the list to the desktop: the file is there, exact", `${row} -> ${spot}, desktop: ${fs.readdirSync(path.join(HOME, "Desktop")).join(",")}`);
  check("D23", fs.existsSync(fileOf(j)), "and GDM's own copy stays where it was");
  const nav = await at(".rail .qnav .nav");
  if (nav) {
    win("drag", ...row, ...nav);
    const q = await until(async () => (await jobBy("gdm-qa-c.zip"))?.queue, 5000, 500);
    check("D23", !!q, "dragged onto a queue in the sidebar: it joins the queue", String(q));
    await inv("queue_put", { ids: [j.id], queue: null });
  }
  check("D23", (await Promise.race([inv("list_counts").then(() => true), sleep(5000)])) === true, "GDM answers after the drags");
  const dir = path.join(HOME, "gdm-qa-moved");
  fs.mkdirSync(dir, { recursive: true });
  const to = path.join(dir, "new name.zip"), old = path.join(dir, "old.zip");
  const r0 = await dialog("job_rename", { id: j.id }, ["{ESC}"]);
  check("D23", r0 === null && fs.existsSync(fileOf(j)), "Move or rename: Esc changes nothing", JSON.stringify(r0));
  const r1 = await dialog("job_rename", { id: j.id }, [to, "{ENTER}"]);
  const j1 = (await jobs()).find((x) => x.id === j.id);
  check("D23", fs.existsSync(to) && sha(to) === want("gdm-qa-c.zip") && !fs.existsSync(fileOf(j)) && fileOf(j1) === to, "Move or rename: the file and the row are at the new place", `${JSON.stringify(r1)} row ${fileOf(j1)}`);
  check("D23", /ZoneId=3/.test(zone(to)), "with its Mark of the Web");
  fs.writeFileSync(old, "someone's older file");
  const r2 = await dialog("job_rename", { id: j.id }, [old, "{ENTER}", "%y"]);
  check("D23", fs.existsSync(old) && sha(old) === want("gdm-qa-c.zip"), "onto a file that is there, after Windows asked: replaced", JSON.stringify(r2));
  const bin = pwsh("(New-Object -ComObject Shell.Application).Namespace(10).Items() | ForEach-Object { $_.Name }");
  check("D23", /old/.test(bin), "and the older file is in the Recycle Bin", bin.replace(/\s+/g, " "));
  check("D23", (await inv("job_again", { id: j.id })) === null, "Download again answers");
  // the main window is open, so its own Download Info asks (never a second window over it)
  const again = await until(async () => (await inv("tick", { toastAfter: 0 })).pending.find((p) => p.id !== j.id && p.url === j.url), 8000);
  check("D23", !!again && !!(await until(() => gdm.eval(`!!document.querySelector(".modal")`), 3000)), "Download again: Download Info asks first", again?.name);
  if (again) await inv("info_cancel", { id: again.id });
  await until(() => gdm.eval(`!document.querySelector(".modal")`), 3000);
  // the tray's queue items, with the real menu
  const active = async () => (await inv("queue_list")).find((q) => q.def.id === "main").state;
  await inv("queue_put", { ids: [j.id], queue: null });
  const t = win("tray", "Stop main queue", "បញ្ឈប់ជួរមេ", 5); // the 5th from the bottom
  if (/^(ok|keys)$/.test(t)) check("D23", !!(await until(async () => (await active()).manual_stop, 5000)), "tray: Stop main queue");
  else rec("NOTE", "D23", "the tray menu could not be read here", t);
  win("close", "gdm");
  await until(() => !mainShown(), 5000, 500);
});
await step("D17", async () => {
  // a 3 MB file at full loopback speed, with the extension's worker asleep (any click after ~30 s idle): the
  // browser must not finish it before GDM takes it. Edge kept 15 of 15 such files until 2026-12-15
  const w = await extWorker();
  if (w) await fetch(`http://127.0.0.1:${P_BR}/json/close/${w.id}`).catch(() => {});
  await sleep(1500);
  rec("NOTE", "D17", "worker before the click", (await extWorker()) ? "up" : "asleep");
  verify("D17", await captureAndStart("D17", "#gdm_qa_fast_zip", "gdm-qa-fast.zip"), "gdm-qa-fast.zip");
});
await step("D18", async () => {
  // the same link clicked twice before it finished: one job, one window, the browser keeps neither
  const a = await capture("D18", "#gdm_qa_dup_zip", "gdm-qa-dup.zip");
  if (!a) return;
  await osClick(br, "#gdm_qa_dup_zip", BP);
  await sleep(5000);
  await gdmReady();
  const js = (await jobs()).filter((j) => j.url.endsWith("/gdm-qa-dup.zip"));
  const ws = (await dlPages()).filter((p) => p.name === "gdm-qa-dup.zip" || p.title.includes("gdm-qa-dup.zip"));
  rec("NOTE", "D18", "screen", shot("D18", "twice"));
  check("D18", js.length === 1, "the same link clicked twice -> one job", js.map((j) => `${j.id} ${j.state}`).join(", "));
  check("D18", ws.length === 1, "and one small window", ws.map((p) => p.v).join(","));
  if (ws[0]?.v === "a") await cdpClick(ws[0].c, BTN.cancel);
  else for (const j of js) await inv("job_remove", { id: j.id, deleteFile: true }).catch(() => {});
  await sleep(3000);
  const left = fs.readdirSync(BRDL).filter((f) => f.includes("gdm-qa-dup"));
  check("D18", !left.length, "the browser kept neither click", left.join(", "));
});
await step("D19", async () => {
  // GDM quit from the tray, then a browser click: the bridge starts GDM, its small window shows (time it)
  await gdmReady();
  const t = win("tray", "Exit", "ចាកចេញ");
  const gone = /^(ok|keys)$/.test(t) && !!(await until(() => gdmProcs() === "0", 15000, 500));
  if (gone || t === "ok") check("D19", gone, "tray Exit closes GDM", `${t}, gdm processes ${gdmProcs()}`);
  else rec("BLOCKED", "D19", "tray Exit through the real tray menu (GDM is killed instead)", t);
  offGdm();
  const a = await capture("D19", "#gdm_qa_d_zip", "gdm-qa-d.zip", { cold: true });
  if (a) verify("D19", await download("D19", a), "gdm-qa-d.zip");
});
await step("D25", async () => {
  // a queue's "when done": its countdown stays on screen for as long as GDM counts (the queue list the page still
  // had took the banner away at once, and nobody could press [Cancel])
  const a = await capture("D25", "#gdm_qa_b_zip", /^gdm-qa-b/, { cold: true });
  if (!a) return;
  await sleep(500);
  const mine = (await viewOf(a.c))?.id;
  await dlClick(a.c, BTN.later);
  await closed(a.c);
  await gdmReady();
  const main = async () => (await inv("queue_list")).find((q) => q.def.id === "main");
  const others = (await main()).jobs.filter((id) => id !== mine);
  if (others.length) await inv("queue_put", { ids: others, queue: null });
  const setDone = async (v) => inv("settings_set", { patch: { queues: (await inv("settings_get")).queues.map((q) => (q.id === "main" ? { ...q, on_done: v } : q)) } });
  await setDone("exit");
  await inv("queue_start", { id: "main" });
  const text = () => gdm.eval(`document.querySelector(".cd b")?.textContent`);
  const first = await until(text, 60000, 250);
  await sleep(5000);
  const later = await text();
  check("D25", !!first && !!later && first !== later, "the queue is done: its countdown shows, stays and counts", `${first ?? "none"} -> ${later ?? "none"}`);
  win("front", "gdm");
  if (later) await cdpClick(gdm, ".cd button");
  else await inv("queue_cancel_action", { id: "main" });
  await sleep(2000);
  check("D25", !(await text()) && (await main()).state.countdown == null, "[Cancel]: the banner is gone and GDM no longer counts");
  await setDone("none");
  await clearDl();
});
await step("D24", async () => {
  // IDM "Options on completion": GDM closes after this download, with a countdown; [Cancel] stops it
  for (const cancel of [true, false]) {
    const a = await capture("D24", "#gdm_qa_b_zip", /^gdm-qa-b/, { cold: true });
    if (!a) return;
    await sleep(500);
    await dlClick(a.c, BTN.download);
    const b = await waitOn(a.c, "b", 8000);
    const id = (await viewOf(a.c))?.id;
    if (b) await a.c.eval(`window.__TAURI_INTERNALS__.invoke("job_after", { id: ${JSON.stringify(id)}, what: "exit" })`).catch((e) => rec("NOTE", "D24", "job_after", e.message));
    await gdmReady();
    const cd = await until(() => gdm.eval(`document.querySelector(".cd b")?.textContent`), 90000, 500);
    if (!check("D24", !!cd, "the download is done: the main window counts down", cd ?? "")) return;
    rec("NOTE", "D24", "countdown", shot("D24", cancel ? "countdown" : "exit"));
    if (cancel) {
      win("front", "gdm");
      await cdpClick(gdm, ".cd button");
      check("D24", !!(await until(() => gdm.eval(`!document.querySelector(".cd")`), 3000)), "[Cancel] takes it away");
      await sleep(3000);
      await clearDl();
    } else {
      check("D24", !!(await until(() => gdmProcs() === "0", 80000, 1000)), "left alone, GDM closes at the end of it", gdmProcs());
      offGdm();
    }
  }
});
await step("D11", async () => {
  // GDM cannot start (broken install): the click must never be lost; the browser keeps the download
  await clearDl();
  offGdm();
  fs.renameSync(path.join(INST, "gdm.exe"), path.join(INST, "gdm.exe.qa-off"));
  try {
    await osClick(br, "#gdm_qa_g_zip", BP);
    const saved = await until(() => browserSaved().includes("gdm-qa-g.zip"), 45000, 700);
    check("D11", !!saved, "GDM unavailable -> the browser saves the file itself (nothing lost)", browserSaved().join(","));
    if (saved) check("D11", sha(path.join(BRDL, "gdm-qa-g.zip")) === want("gdm-qa-g.zip"), "and that copy is exact");
    rec("NOTE", "D11", "screen", shot("D11", "fallback"));
  } finally {
    fs.renameSync(path.join(INST, "gdm.exe.qa-off"), path.join(INST, "gdm.exe"));
    for (const f of fs.readdirSync(BRDL)) fs.rmSync(path.join(BRDL, f));
  }
});
await step("D12", async () => {
  // Pause then Resume in the progress view (B) with the real mouse: the rest comes by Range, the file is exact
  const a = await capture("D12", "#gdm_qa_slow_zip", "gdm-qa-slow.zip", { cold: true }); // D11 left GDM stopped
  if (!a) return;
  await sleep(500);
  await dlClick(a.c, BTN.download);
  await waitOn(a.c, "b", 10000);
  await gdmReady();
  const j = await until(async () => {
    const x = await unblock(await jobBy("gdm-qa-slow.zip"));
    return x && x.done > 4 << 20 && x.done < 20 << 20 ? x : null;
  }, 40000, 300);
  if (!check("D12", !!j, "slow file is downloading", JSON.stringify(await jobBy("gdm-qa-slow.zip")))) return;
  await dlClick(a.c, BTN.pause);
  await sleep(2500);
  const p1 = await jobBy("gdm-qa-slow.zip");
  await sleep(2000);
  const p2 = await jobBy("gdm-qa-slow.zip");
  check("D12", p1.state === "paused" && p1.done === p2.done, "Pause in the small window stops the transfer", `${p1.state} ${p1.done} -> ${p2.done}`);
  rec("NOTE", "D12", "screen", shot("D12", "paused"));
  const n0 = served.length;
  await dlClick(a.c, BTN.pause); // the same button now says Resume
  check("D12", !!(await waitOn(a.c, "c", 60000, true)), "Resume in the same window -> it finishes and shows C");
  verify("D12", await finish("gdm-qa-slow.zip", 10000), "gdm-qa-slow.zip");
  const ranges = served.slice(n0).filter(([p, r]) => p.endsWith("gdm-qa-slow.zip") && r);
  check("D12", ranges.length > 0 && ranges.every(([, r]) => !/^bytes=0-/.test(r) || ranges.length > 1), "Resume continued with Range requests (did not restart from 0)", ranges.map(([, r]) => r).join(" "));
});
await step("D13", async () => {
  // GDM is killed mid-download (crash / power cut of the app): restart, resume, exact file
  const a = await capture("D13", "#gdm_qa_crash_zip", "gdm-qa-crash.zip");
  if (a) {
    await sleep(500);
    await dlClick(a.c, BTN.download);
  }
  await gdmReady();
  const j = await until(async () => {
    const x = await unblock(await jobBy("gdm-qa-crash.zip"));
    return x && x.done > 6 << 20 ? x : null;
  }, 40000, 300);
  if (!check("D13", !!j, "file is downloading before the crash", JSON.stringify(await jobBy("gdm-qa-crash.zip")))) return;
  offGdm();
  spawn(path.join(INST, "gdm.exe"), [], { stdio: "ignore", detached: true }).unref();
  await gdmPage();
  // the page joined while GDM starts may be replaced by the real one: a list that cannot be asked is asked anew, and
  // only an answer without the row counts as lost
  const asked = [];
  const back = await until(async () => {
    try {
      const all = await jobs();
      asked.push(all.length);
      return all.find((x) => x.name === "gdm-qa-crash.zip");
    } catch (e) {
      asked.push(e.message.split("\n")[0]);
      await gdmPage(10000);
      return null;
    }
  }, 60000);
  if (!back || asked.length > 1) rec("NOTE", "D13", "the list after the restart (rows, or why it did not answer)", asked.join(", "));
  check("D13", back && back.done > 0, "after the crash the job is still listed with its progress", `${back?.state} ${back?.done}`);
  rec("NOTE", "D13", "screen", shot("D13", "after-crash"));
  if (back && back.state !== "complete") await inv("job_start", { id: back.id, decision: null }).catch((e) => rec("NOTE", "D13", "resume said", e.message));
  verify("D13", await finish("gdm-qa-crash.zip", 90000), "gdm-qa-crash.zip");
});
await step("D14", async () => {
  // the connection dies mid-download (Wi-Fi drop: silence, no reset) for 20 s, then the network is back
  await clearDl();
  await gdmPage();
  const id = await addStarted("http://127.0.0.1:8765/f/gdm-qa-net.zip");
  const going = await until(async () => ((await jobs()).find((j) => j.id === id)?.done ?? 0) > 3 << 20, 30000, 300);
  if (!check("D14", !!going, "file is downloading before the drop")) return;
  outage = true;
  era++;
  await sleep(20000);
  const mid = (await jobs()).find((j) => j.id === id);
  rec("NOTE", "D14", "during the drop", `${mid?.state} ${mid?.done} ${mid?.error_code ?? ""}`);
  rec("NOTE", "D14", "screen", shot("D14", "offline"));
  outage = false;
  const back = Date.now();
  // a timeline, not a guess: what GDM shows every 5 s after the network is back, with no click (3 minutes)
  const line = [];
  let fin = null;
  while (!fin && Date.now() - back < 180000) {
    const x = (await jobs()).find((j) => j.id === id);
    line.push(`${Math.round((Date.now() - back) / 1000)}s ${x?.state} ${x?.done} ${x?.error_code ?? ""}`.trim());
    if (x?.state === "complete") fin = x;
    else await sleep(5000);
  }
  rec("NOTE", "D14", "timeline after the network came back", line.join(" | "));
  check("D14", !!fin, "after the network comes back the download finishes BY ITSELF (no click)", fin ? `${Math.round((Date.now() - back) / 1000)} s after` : "");
  if (!fin) return;
  check("D14", sha(fileOf(fin)) === want("gdm-qa-net.zip"), "bytes exact after the drop");
  // a job that had no window (started from the main window) still gets C, at the bottom-right, without focus
  const c = await until(async () => (await dlPages()).find((p) => p.id === id && p.v === "c"), 8000, 300);
  // this download was started from the main window, which the test opened: only C itself is checked
  check("D14", !!c, "finished -> 'Download complete' (C) opens by itself", `${win("list", "gdm")} · fg ${win("fg")}`);
  rec("NOTE", "D14", "screen", shot("D14", "done-window"));
});
await step("D15", async () => {
  // what a user sees for a dead link
  const id = await addStarted("http://127.0.0.1:8765/f/missing.zip");
  const j = await until(async () => {
    const x = (await jobs()).find((y) => y.id === id);
    await unblock(x);
    return x && x.state !== "downloading" && x.state !== "queued" && x.error_code && !/private/i.test(x.error_code) ? x : null;
  }, 30000, 700);
  check("D15", !!j, "a 404 link stops with a reason (the row says the file is gone, Open in browser)", `${j?.state} ${j?.error_code}`);
  rec("NOTE", "D15", "screen", shot("D15", "404"));
});
await step("D16", async () => {
  // one real HTTPS download from the internet through a browser click
  await clearDl();
  await br.eval(`location.href = "https://github.com/BurntSushi/ripgrep/releases/download/14.1.1/ripgrep-14.1.1-x86_64-pc-windows-msvc.zip"`);
  const a = await until(() => findA(/^ripgrep-14\.1\.1/), 30000, 300);
  if (!a) {
    const items = await br.eval(`document.title + " | " + location.href`).catch((e) => e.message);
    rec("NOTE", "D16", "browser after the click", `${items} · browser saved: ${browserSaved().join(",") || "nothing"} · fg ${win("fg")}`);
    rec("NOTE", "D16", "screen", shot("D16", "not-caught"));
  }
  if (!check("D16", !!a, "real HTTPS link (GitHub release, redirects to a CDN) -> caught by GDM (small window)")) return;
  rec("NOTE", "D16", "screen", shot("D16", "https"));
  const j = await download("D16", a);
  if (!check("D16", !!j, "real HTTPS download completes")) return;
  const ref = path.join(os.tmpdir(), "rg-ref.zip");
  spawnSync("curl.exe", ["-sSL", "-o", ref, "https://github.com/BurntSushi/ripgrep/releases/download/14.1.1/ripgrep-14.1.1-x86_64-pc-windows-msvc.zip"]);
  check("D16", sha(fileOf(j)) === sha(ref), "same bytes as curl");
  check("D16", /ZoneId=3/.test(zone(fileOf(j))) && /HostUrl=https/.test(zone(fileOf(j))), "Mark of the Web with the source address", zone(fileOf(j)).replace(/\s+/g, " "));
  await br.eval(`location.href = "http://127.0.0.1:8765/"`).catch(() => {});
});

// ---- P: every command no other test calls, through the real app (native dialogs get real keys) ----
// a native dialog blocks its command: send it, wait for the dialog, type `keys`, then read the answer
async function dialog(cmd, args, keys) {
  // a native dialog is open as long as the typing takes, and typing again takes longer than a usual command may
  const p = inv(cmd, args, 240000).then((v) => ({ v }), (e) => ({ e: String(e.message).split("\n")[0] }));
  await sleep(2500);
  // over GDM's window and with the keyboard: it opened behind it, where nobody sees it (2026-12-25)
  const fg = win("fg");
  check("DLG", /^gdm\|(?!Galaxy Download Manager$)/.test(fg), `${cmd}: its native dialog is in front`, fg);
  pwsh(`Add-Type -AssemblyName System.Windows.Forms; ${keys.map((k) => `[System.Windows.Forms.SendKeys]::SendWait('${k}'); Start-Sleep -Milliseconds 600`).join("; ")}`);
  // Esc again if someone at the host clicked elsewhere in the Sandbox meanwhile (the Start menu took it, 2026-12-15)
  if (keys[0] === "{ESC}" && !(await Promise.race([p, sleep(4000)]))) {
    win("front", "gdm"); // the dialog belongs to it
    pwsh("Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait('{ESC}')");
  }
  // SendKeys now and then loses a character ("C:\\Uers"): Windows says "Path does not exist". Close that box, type again
  else if (keys.includes("{ENTER}") && !(await Promise.race([p, sleep(5000)])) && /^gdm\|(?!Galaxy Download Manager$)/.test(win("fg"))) {
    rec("NOTE", "DLG", `${cmd}: still open after Enter, typed again`, shot("DLG", "again"));
    pwsh("Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait('{ENTER}'); Start-Sleep -Milliseconds 800");
    if (/^gdm\|(?!Galaxy Download Manager$)/.test(win("fg")))
      pwsh(`Add-Type -AssemblyName System.Windows.Forms; ${["^a", ...keys].map((k) => `[System.Windows.Forms.SendKeys]::SendWait('${k}'); Start-Sleep -Milliseconds 600`).join("; ")}`);
  }
  const r = await Promise.race([p, sleep(10000).then(() => ({ e: "the dialog stayed open" }))]);
  return r.e ?? r.v;
}
await step("P", async () => {
  if (!gdm) await gdmPage();
  const err = (p) => p.then(() => "no error", (e) => String(e.message).split("\n")[0]);
  const c = await inv("list_counts");
  const js = await jobs();
  check("P1", c.all === js.length && c.unfinished + c.done === c.all, "list_counts agrees with the list", JSON.stringify(c));
  const done = js.find((j) => j.state === "complete");
  const rows = await inv("rows_get", { ids: [done.id] });
  check("P1", rows.length === 1 && rows[0].name === done.name, "rows_get returns the asked row", rows[0]?.name);
  const d = await inv("job_detail", { id: done.id });
  check("P1", d.dir === done.dir && /^[0-9a-f]{64}$/.test(d.sha256 ?? ""), "job_detail: folder and SHA-256", d.sha256);
  await inv("job_desc", { id: done.id, text: "QA ពិពណ៌នា" });
  check("P1", (await inv("rows_get", { ids: [done.id] }))[0].description === "QA ពិពណ៌នា", "job_desc is stored and read back");
  const fc = await inv("folder_check");
  check("P1", fc.fs === "NTFS" && fc.free > 0, "folder_check", JSON.stringify(fc));
  check("P1", (await inv("catch_default")).includes("zip"), "catch_default lists the built-in types");
  const cs = await inv("components_state");
  check("P1", cs.ytdlp === false && cs.ffmpeg === false, "components_state: no video helper on a clean PC", JSON.stringify(cs));
  const bp = await inv("batch_preview", { b: { pattern: "http://127.0.0.1:8765/n*.zip", from: "1", to: "12", width: 3 } });
  check("P1", bp.count === 12 && bp.first[0].endsWith("/n001.zip"), "batch_preview", JSON.stringify(bp.first));

  // pause and connection count on a running job, then the main window shows it
  const first = await inv("add_url", { url: "http://127.0.0.1:8765/f/gdm-qa-slow.zip?p=1", again: true });
  const id = await inv("info_confirm", { id: first, name: "gdm-qa-p.zip", category: null, later: false }); // renamed = a new id
  const run = await until(async () => {
    const j = await unblock((await jobs()).find((x) => x.id === id));
    return j?.state === "downloading" && j.done > 0 ? j : null;
  }, 20000);
  check("P2", !!run, "a job for the pause test is running", run?.state);
  await inv("job_conns", { id, n: 2 });
  await inv("job_pause", { id });
  const ps = await until(async () => (await jobs()).find((x) => x.id === id && x.state === "paused"), 8000);
  check("P2", !!ps, "job_pause pauses it", ps?.state);
  check("P2", /has-progress/.test(await err(inv("job_move", { id }))), "job_move refuses a job with downloaded parts");
  win("front", BP);
  await inv("show_main_job", { id });
  check("P2", !!(await until(() => mainShown(), 8000)), "show_main_job brings the main window up", win("list", "gdm"));

  // logins: the password lands in Credential Manager and leaves it again
  const l = await inv("login_set", { prefix: "http://127.0.0.1:8765/auth/", user: "qa", password: "qa-pass" });
  const creds = () => spawnSync("cmdkey", ["/list"], { encoding: "utf8" }).stdout;
  check("P3", (await inv("login_list")).some((x) => x.id === l.id) && creds().includes(`GDM/site/${l.id}`), "login_set: in the list and in Credential Manager", l.id);
  await inv("login_delete", { id: l.id });
  check("P3", !(await inv("login_list")).length && !creds().includes(`GDM/site/${l.id}`), "login_delete removes both");
  const keepProxy = (await inv("settings_get")).proxy;
  await inv("proxy_login_set", { host: "127.0.0.1:9", user: "qa", password: "qa-pass", windows: false });
  check("P3", (await inv("settings_get")).proxy.user === "qa" && /GDM\/(site\/)?proxy/.test(creds()), "proxy_login_set stores the proxy login");
  await inv("settings_set", { patch: { proxy: keepProxy } });
  check("P3", !!(await until(() => !/GDM\/(site\/)?proxy/.test(creds()), 5000)), "turning the proxy login off removes its password");

  // Grabber: folder, progress and Stop while it runs
  check("P4", /Grabber$/.test(await inv("grab_pick_dir", { pick: false })), "grab_pick_dir: default folder");
  const g = inv("grab_run", { cfg: { start: "http://127.0.0.1:8765/", typed: true, depth: 2, delay_ms: 3000, types: "" }, user: null, password: null }).then((r) => r, (e) => String(e));
  const pr = await until(() => inv("grab_progress"), 8000, 200);
  await inv("grab_cancel");
  const rep = await Promise.race([g, sleep(15000)]);
  check("P4", !!pr && !!rep, "grab_progress reports, grab_cancel ends the run", `${JSON.stringify(pr)} -> ${JSON.stringify(rep)?.slice(0, 120)}`);

  // native dialogs: Esc changes nothing; a typed path is used
  const s0 = await inv("settings_get");
  for (const [cmd, args] of [["pick_download_dir", {}], ["sound_pick", { event: "complete" }], ["export_pick", {}], ["import_pick", {}]]) {
    const r = await dialog(cmd, args, ["{ESC}"]);
    check("P5", r === null, `${cmd}: Esc cancels`, JSON.stringify(r));
  }
  const s1 = await inv("settings_get");
  check("P5", s1.download_dir === s0.download_dir && JSON.stringify(s1.sounds) === JSON.stringify(s0.sounds), "cancelled pickers change no setting");
  const ex = path.join(os.tmpdir(), "gdm-qa-export.json");
  const er = await dialog("export_pick", {}, [ex, "{ENTER}"]);
  check("P5", fs.existsSync(ex) && JSON.parse(fs.readFileSync(ex, "utf8")), "export_pick writes the list to the typed file", JSON.stringify(er));
  const ir = await dialog("import_pick", {}, [ex, "{ENTER}"]);
  check("P5", ir?.count > 0 && ir.has_settings === true, "import_pick reads that file back", `${ir?.count} links, settings ${ir?.has_settings}`);
  rec("NOTE", "P5", "sound_test returns (nobody listens)", String(await inv("sound_test", { event: "complete" })));

  // updater: no signed release is live; a check must end in words, and Restart with nothing staged must not quit GDM
  await inv("update_check");
  const up = (await inv("tick", { toastAfter: 0 }).catch(() => null))?.update;
  rec("NOTE", "P6", "update_check against the live address", JSON.stringify(up));
  await inv("update_restart");
  await sleep(2000);
  check("P6", gdmProcs() === "1" && (await inv("settings_get")).onboarded === true, "update_restart with nothing staged leaves GDM running");

  // the extension popup, in the browser
  const pu = await fetch(`http://127.0.0.1:${P_BR}/json/new?${encodeURIComponent(`chrome-extension://${DEV_ID}/popup.html`)}`, { method: "PUT" }).then((r) => r.json(), () => null);
  const pc = pu && (await attach(P_BR, (t) => t.id === pu.id, 10000));
  if (check("P7", !!pc, "the extension popup opens")) {
    const st = await until(() => pc.eval(`document.getElementById("state").className.includes("ok") && { state: document.getElementById("state").textContent, recent: [...document.querySelectorAll("#recent .meta")].map((x) => x.textContent), want: ["complete","paused","downloading","failed","queued"].map((k) => chrome.i18n.getMessage("st_" + k)) }`), 10000);
    check("P7", !!st, "popup: connected to GDM", st?.state);
    check("P7", st?.recent.length > 0 && st.recent.every((x) => st.want.includes(x)), "popup: recent downloads show their state in words", st?.recent.join(", "));
    const cut = await pc.eval(`[...document.querySelectorAll("li .meta")].filter((x) => x.scrollWidth > x.clientWidth).map((x) => x.textContent)`);
    check("P7", !cut.length, "popup: no state or time is cut beside a long name", cut.join(", "));
    await pc.eval(`document.getElementById("catch").click()`);
    const off = await until(() => pc.eval(`chrome.storage.local.get("paused").then((s) => s.paused === true)`), 5000);
    await pc.eval(`document.getElementById("catch").click()`);
    const on = await until(() => pc.eval(`chrome.storage.local.get("paused").then((s) => s.paused === false)`), 5000);
    check("P7", !!off && !!on, "popup: the catch switch turns catching off and on");
    const f = path.join(SHOTS, "popup.png");
    fs.writeFileSync(f, Buffer.from((await pc.send("Page.captureScreenshot")).data, "base64"));
    rec("NOTE", "P7", "popup", "popup.png");
    pc.close();
    await fetch(`http://127.0.0.1:${P_BR}/json/close/${pu.id}`).catch(() => {});
  }

  // browser help: the extensions page is on the clipboard, the browser and the extension folder open
  closeExplorer();
  pwsh("Set-Clipboard 'before'");
  const pg = await inv("add_extension", { browser: "edge" });
  check("P8", pg === "edge://extensions" && pwsh("Get-Clipboard") === pg, "add_extension(edge): the page address is really on the clipboard", pwsh("Get-Clipboard"));
  const xd = await until(() => explorerDirs().find((x) => x.toLowerCase() === INST.toLowerCase()), 10000, 1000);
  check("P8", !!xd, "and Explorer shows the extension folder", xd || explorerDirs().join(", "));
  rec("NOTE", "P8", "screen", shot("P8", "add-extension"));
  closeExplorer();
  // "Add browser...": the program picked in Windows' dialog; the row turns "connected" when that very program's extension
  // speaks to GDM (it calls itself Chrome), and goes away again
  if (!BRANDED) {
    // Edge, just started above, comes to the front seconds later and would take the keys
    pwsh("Get-Process msedge -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 2");
    win("front", "gdm");
    check("P9", (await dialog("browser_add", {}, ["{ESC}"])) === false, "browser_add: Esc adds nothing");
    const no = await dialog("browser_add", {}, ["C:\\Windows\\regedit.exe", "{ENTER}"]);
    check("P9", no === "not-a-browser", "browser_add refuses a program that is no browser", JSON.stringify(no));
    const yes = await dialog("browser_add", {}, [CHROME, "{ENTER}"]);
    const mine = async () => (await inv("browsers")).find((x) => x.added);
    const b0 = await mine();
    check("P9", yes === true && b0?.installed && b0.available, "browser_add: the picked browser is in the list", JSON.stringify([yes, b0]));
    await stopBrowser();
    await startBrowser();
    check("P9", !!(await until(async () => (await mine())?.connected, 40000, 1000)), "its extension's hello marks that row connected", JSON.stringify(await inv("browsers")));
    const ap = await inv("add_extension", { browser: b0?.key ?? "" });
    check("P9", ap === "chrome://extensions" && pwsh("Get-Clipboard") === ap, "add_extension works for it", ap);
    await sleep(3000);
    closeExplorer();
    await inv("browser_forget", { browser: b0?.key ?? "" });
    check("P9", !(await mine()), "browser_forget takes it off the list");
  }
  check("P8", (await err(inv("open_link", { key: "nope" }))).includes("unknown link"), "open_link refuses an unknown key");
  // a Sandbox has no default browser: a stand-in for one is registered for http and https (HKCU, as a browser's own
  // setup does); it writes down the address Windows gives it
  const got = path.join(OUT, "opened.txt");
  const opened = () => (fs.existsSync(got) ? fs.readFileSync(got, "utf8").trim().split("\n") : []);
  fs.writeFileSync(path.join(OUT, "web.mjs"), `import fs from "node:fs"; fs.appendFileSync(${JSON.stringify(got)}, process.argv[2] + "\\n");`);
  pwsh(`foreach ($s in 'http','https') { $k = "HKCU:\\Software\\Classes\\$s"; New-Item "$k\\shell\\open\\command" -Force | Out-Null; Set-ItemProperty $k 'URL Protocol' ''; Set-ItemProperty $k '(default)' "URL:$s"; Set-ItemProperty "$k\\shell\\open\\command" '(default)' '"C:\\sbx\\node\\node.exe" "C:\\sbx\\out\\web.mjs" "%1"' }`);
  pwsh("try { Start-Process 'https://example.invalid/first' } catch { }");
  const stand = await until(() => opened().includes("https://example.invalid/first"), 8000, 500);
  if (stand) {
    for (const key of ["privacy", "releases", "github"]) {
      const n = opened().length;
      const r = await err(inv("open_link", { key }));
      const u = await until(() => opened()[n], 8000, 300);
      if (r === "no error") check("P8", /^https:\/\/\S+$/.test(u ?? ""), `open_link(${key}) opens its page in the default browser`, u ?? "nothing opened");
      else rec("NOTE", "P8", `open_link(${key})`, r);
    }
    const n = opened().length;
    await inv("job_page", { id: done.id });
    const u = await until(() => opened()[n], 8000, 300);
    check("P8", [done.referrer, done.url, d.referrer].filter(Boolean).includes(u), "job_page opens the page the download came from, in the default browser", `${u} (page ${d.referrer}, link ${done.url})`);
    pwsh("foreach ($s in 'http','https') { Remove-Item \"HKCU:\\Software\\Classes\\$s\" -Recurse -Force }");
  } else rec("NOTE", "P8", "the stand-in browser was not used by Windows", opened().join(","));
  pwsh("Get-Process OpenWith -ErrorAction SilentlyContinue | Stop-Process -Force");
  const edges = () => +pwsh("@(Get-Process msedge -ErrorAction SilentlyContinue).Count");
  const killEdge = () => pwsh("Get-Process msedge -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1");
  // some Sandbox images have no program for a web address (ShellExecute 31), with msedge.exe there or not: ask Windows
  // itself, without GDM
  // (it says so with an error, or with its "Open with" window)
  if (stand) rec("NOTE", "P8", "pages opened", opened().join(" "));
  else if (pwsh("try { Start-Process 'https://example.invalid/' -ErrorAction Stop; Start-Sleep 4; $o = @(Get-Process OpenWith -ErrorAction SilentlyContinue); $o | Stop-Process -Force; if ($o.Count) { 'asks' } else { 'opens' } } catch { 'no: ' + $_ }") !== "opens") {
    rec("NOTE", "P8", "Windows here opens no web address, also without GDM: not tested", String(await err(inv("open_link", { key: "privacy" }))));
  } else {
    killEdge();
    await inv("open_link", { key: "privacy" });
    check("P8", !!(await until(() => edges() > 0, 15000, 1000)), "open_link opens the default browser");
    killEdge();
    await inv("job_page", { id: done.id });
    check("P8", !!(await until(() => edges() > 0, 15000, 1000)), "job_page opens the download's page");
    killEdge();
  }

  // wake to download: one task while it is on; left on here so that G proves the uninstaller removes it
  const qs = (await inv("settings_get")).queues;
  qs[0].wake = true;
  qs[0].schedule = { ...qs[0].schedule, enabled: true, start: "03:00", days: 127 };
  await inv("settings_set", { patch: { queues: qs } });
  const task = await until(() => pwsh(WAKES), 10000, 1000);
  check("P9", /GDM wake/.test(task ?? ""), "wake to download on -> one scheduled task", task ?? "none");
  const wx = pwsh("Export-ScheduledTask -TaskPath '\\GoldenIQ\\' -TaskName 'GDM wake main'");
  check("P9", /<WakeToRun>true/.test(wx) && /PT0S/.test(wx), "Windows took the task as written (wakes the PC, no time limit)", wx.replace(/\s+/g, " ").slice(0, 280));
});

// ---- E: settings that touch Windows ----
await step("E", async () => {
  if (!gdm) await gdmPage();
  await inv("settings_set", { patch: { autostart: true } });
  await sleep(1000);
  // any Run value that starts gdm.exe, whatever its name (the uninstaller removes it by name: record that too)
  const on = pwsh(RUNS);
  check("E1", /gdm\.exe/i.test(on), "'Start with Windows' on -> Run entry", on || `settings say autostart=${(await inv("settings_get")).autostart}`);
  check("E1", !on || on.startsWith("Galaxy Download Manager="), "the Run value has the name the uninstaller removes", on);
  await inv("settings_set", { patch: { autostart: false } });
  await sleep(1000);
  const off = pwsh(RUNS);
  check("E1", !off, "'Start with Windows' off -> Run entry removed", off);
  await inv("settings_set", { patch: { autostart: true } }); // back to the default: G checks the uninstaller removes it
  await inv("settings_set", { patch: { lang: "en" } });
  await gdm.eval("location.reload()").catch(() => {});
  await sleep(2500);
  await gdmPage();
  rec("NOTE", "E2", "English UI", shot("E2", "english"));
  await inv("settings_set", { patch: { lang: "km" } });
  // resources after work, idle
  await sleep(20000);
  const mem = pwsh("$p = @(Get-Process gdm) + @(Get-CimInstance Win32_Process -Filter \"Name='msedgewebview2.exe'\" | Where-Object { $_.CommandLine -like '*GalaxyDownloadManager*' } | ForEach-Object { Get-Process -Id $_.ProcessId }); '{0:N0} MB in {1} processes' -f (($p | Measure-Object WorkingSet64 -Sum).Sum / 1MB), $p.Count");
  rec("NOTE", "E3", "memory when idle (GDM + its WebView2)", mem);
  const cpu = pwsh("$a = (Get-Process gdm).TotalProcessorTime.TotalMilliseconds; Start-Sleep 10; $b = (Get-Process gdm).TotalProcessorTime.TotalMilliseconds; '{0:N2} %' -f (($b - $a) / 100 / [Environment]::ProcessorCount)");
  rec("NOTE", "E3", "gdm.exe CPU when idle (10 s)", cpu);
});

// ---- F: reinstall over a running GDM keeps everything ----
await step("F", async () => {
  if (!gdm) await gdmPage();
  const n = (await jobs()).length;
  const r = spawnSync(path.join(IN, "setup.exe"), ["/S"], { timeout: 180000 });
  check("F1", r.status === 0, "reinstall (silent, same version) while GDM runs", `exit ${r.status}`);
  spawn(path.join(INST, "gdm.exe"), [], { stdio: "ignore", detached: true }).unref();
  await gdmPage(40000);
  const n2 = await until(async () => (await jobs()).length, 15000);
  check("F1", n2 === n, "the download list survives a reinstall", `${n} -> ${n2}`);
  check("F1", (await inv("settings_get")).onboarded === true, "settings survive (no second onboarding)");
});

// ---- G: uninstall while GDM runs in the tray ----
await step("G", async () => {
  const keep = (await jobs()).filter((j) => j.state === "complete").map(fileOf);
  gdm?.close();
  const us = pwsh("(Get-ChildItem HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall | ForEach-Object { Get-ItemProperty $_.PSPath } | Where-Object DisplayName -like 'Galaxy*').UninstallString").replace(/^"([^"]+)".*$/, "$1");
  spawnSync(us, ["/S"], { timeout: 120000 });
  await until(() => !fs.existsSync(path.join(INST, "gdm.exe")), 30000, 1000);
  check("G1", gdmProcs() === "0", "uninstall closes GDM", `gdm processes ${gdmProcs()}`);
  check("G1", !fs.existsSync(path.join(INST, "gdm.exe")) && !fs.existsSync(path.join(INST, "gdm-bridge.exe")), "program files removed", fs.existsSync(INST) ? fs.readdirSync(INST).join(",") : "folder gone");
  const hosts = pwsh("@(Get-ChildItem 'HKCU:\\Software\\Google\\Chrome\\NativeMessagingHosts', 'HKCU:\\Software\\Microsoft\\Edge\\NativeMessagingHosts', 'HKCU:\\Software\\Mozilla\\NativeMessagingHosts' -ErrorAction SilentlyContinue | Where-Object PSChildName -like '*gdm*').Count");
  check("G1", hosts === "0", "browser links removed", hosts);
  check("G1", !pwsh("(Get-ItemProperty HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run -ErrorAction SilentlyContinue).'Galaxy Download Manager'"), "no autostart left");
  check("G1", !pwsh("Get-ChildItem HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall | ForEach-Object { Get-ItemProperty $_.PSPath } | Where-Object DisplayName -like 'Galaxy*'"), "Apps & features entry removed");
  check("G1", !pwsh(WAKES), "the wake task is gone", pwsh(WAKES));
  check("G1", keep.length > 0 && keep.every((f) => fs.existsSync(f)), "the user's downloaded files are kept", `${keep.filter((f) => fs.existsSync(f)).length}/${keep.length}`);
  const data = [path.join(LAD, "GoldenIQ.GalaxyDownloadManager"), path.join(process.env.APPDATA, "GoldenIQ.GalaxyDownloadManager"), path.join(LAD, "GDM")].filter((d) => fs.existsSync(d));
  rec("NOTE", "G1", "data left after uninstall (list/settings for a reinstall)", data.join(", ") || "none");
});

// ---- U: an older build (start.ps1 -Old) is replaced by this one: list, settings and files stay ----
await step("U", async () => {
  const old = path.join(IN, "old.exe");
  if (!fs.existsSync(old)) return rec("NOTE", "U", "no older build given (start.ps1 -Old)");
  for (const d of [path.join(LAD, "GoldenIQ.GalaxyDownloadManager"), path.join(process.env.APPDATA, "GoldenIQ.GalaxyDownloadManager")]) fs.rmSync(d, { recursive: true, force: true });
  if (!check("U1", spawnSync(old, ["/S"], { timeout: 180000 }).status === 0, "the older build installs")) return;
  const start = () => spawn(path.join(INST, "gdm.exe"), [], { stdio: "ignore", detached: true }).unref();
  const size = () => fs.statSync(path.join(INST, "gdm.exe")).size;
  start();
  await gdmPage(40000);
  await inv("settings_set", { patch: { onboarded: true, lang: "en", queues: (await inv("settings_get")).queues.map((q, i) => (i ? q : { ...q, max_active: 2 })) } });
  await addStarted("http://127.0.0.1:8765/f/gdm-qa-c.zip");
  const a = await finish("gdm-qa-c.zip");
  const half = await inv("add_url", { url: "http://127.0.0.1:8765/f/gdm-qa-slow.zip" });
  await inv("info_confirm", { id: half, name: null, category: null, later: false });
  const mid = await until(async () => {
    const j = await unblock((await jobs()).find((x) => x.id === half));
    return j?.done > 2 << 20 ? j : null;
  }, 40000);
  if (!check("U1", !!a && !!mid, "older build: one finished file, one half way", `${a?.state} ${mid?.done}`)) return;
  const was = size();
  check("U2", spawnSync(path.join(IN, "setup.exe"), ["/S"], { timeout: 180000 }).status === 0 && size() !== was, "this build installs over it while it downloads", `${was} -> ${size()}`);
  start();
  await gdmPage(40000);
  const s = await inv("settings_get");
  check("U2", s.onboarded && s.lang === "en" && s.queues[0].max_active === 2, "settings kept");
  const f1 = (await jobs()).find((x) => x.id === a.id);
  check("U2", f1?.state === "complete" && sha(fileOf(f1)) === want("gdm-qa-c.zip"), "the finished file is listed and untouched");
  const m1 = (await jobs()).find((x) => x.id === half);
  check("U2", m1?.done > 0, "the half download kept its progress", `${m1?.state} ${m1?.done}`);
  if (m1?.state !== "downloading") await inv("job_start", { id: half, decision: null });
  const f2 = await until(async () => (await jobs()).find((x) => x.id === half && x.state === "complete"), 60000, 700);
  check("U2", !!f2 && sha(fileOf(f2)) === want("gdm-qa-slow.zip"), "and finishes with the exact bytes");
  offGdm();
});

// ---- V: the real updater: a build numbered lower (start.ps1 -Upd) finds, checks and installs the public release ----
await step("V", async () => {
  const upd = path.join(IN, "upd.exe");
  if (!fs.existsSync(upd)) return rec("NOTE", "V", "no lower-numbered build given (start.ps1 -Upd)");
  for (const d of [path.join(LAD, "GoldenIQ.GalaxyDownloadManager"), path.join(process.env.APPDATA, "GoldenIQ.GalaxyDownloadManager")]) fs.rmSync(d, { recursive: true, force: true });
  if (!check("V1", spawnSync(upd, ["/S"], { timeout: 180000 }).status === 0, "the lower-numbered build installs")) return;
  const ver = () => pwsh(`(Get-Item '${path.join(INST, "gdm.exe")}').VersionInfo.ProductVersion`);
  const from = ver();
  spawn(path.join(INST, "gdm.exe"), [], { stdio: "ignore", detached: true }).unref();
  await gdmPage(40000);
  await inv("settings_set", { patch: { onboarded: true, lang: "en" } });
  const up = () => inv("tick", { toastAfter: 0 }).then((t) => t.update);
  if ((await up()).state === "idle") inv("update_check").catch(() => {}); // answers only when the whole update is downloaded: the state below says when
  const u = await until(async () => {
    const x = await up();
    return x.state === "ready" || x.error ? x : null;
  }, 180000, 500);
  if (!check("V1", u?.state === "ready", "it finds the signed release, downloads it and checks both signatures", `${from} -> ${JSON.stringify(u)?.slice(0, 200)}`)) return;
  rec("NOTE", "V1", "screen", shot("V1", "update-ready"));
  inv("update_restart").catch(() => {}); // GDM exits inside this call
  const now = await until(() => ver() === u.version && gdmProcs() === "1" && ver(), 120000, 1500);
  check("V2", !!now, "Restart installs it and GDM starts again by itself", `${ver()}, gdm processes ${gdmProcs()}`);
  await sleep(4000);
  rec("NOTE", "V2", "screen", shot("V2", "after-update"));
  offGdm();
});

rec("NOTE", "UX", `"Allow" clicks a user needed for downloads from this PC / the local network`, String(allowClicks));
await stopBrowser();
srv.close();
spawnSync("reg", ["delete", "HKLM\\SOFTWARE\\Policies\\Microsoft\\Edge\\WebView2\\AdditionalBrowserArguments", "/f"]);

// ---------- report ----------
const NOT = [
  ["Windows 10", "Sandbox runs the host's Windows 11 build only: needs a Windows 10 VM before release"],
  ["Windows on ARM64", "needs an ARM64 device (the ARM64 build is cross-compiled only)"],
  ["Standard (non-admin) user", "Sandbox runs as an administrator: needs a standard-user account on a VM"],
  ["The extension installed from a store; Firefox", `store items not published yet; this run used ${BRANDED ? `the installed ${BP}` : "Chromium"} with the unpacked extension`],
  ["Display scaling 125-200 %, small and 4K screens", "Sandbox keeps one scale; the window-fit logic has a unit test"],
  ["Reboot / power loss during a download", "Sandbox resets on reboot (the app-kill test D13 covers the app side)"],
  ["SmartScreen / antivirus reputation of the signed installer", "needs the SignPath-signed release build"],
  ["Video downloads (pause keeps progress)", "the Sandbox has no yt-dlp"],
  ["Five captures at once (all four small windows busy -> main-window Download info)", "not driven here"],
];
const count = (s) => results.filter((r) => r.status === s).length;
const md = [
  `# GDM pre-release QA (Windows Sandbox)`,
  ``,
  `PASS ${count("PASS")} · FAIL ${count("FAIL")} · BLOCKED ${count("BLOCKED")} · screenshots ${shotN}${blankShots ? ` (${blankShots} BLANK: the run is INCONCLUSIVE where a shot is blank)` : ""}`,
  ``,
  `| | step | check | detail |`,
  `|---|---|---|---|`,
  ...results.map((r) => `| ${r.status} | ${r.id} | ${r.what.replace(/\|/g, "/")} | ${r.detail.replace(/\|/g, "/").replace(/\n/g, " ").slice(0, 300)} |`),
  ``,
  `## Not tested here (and what is needed)`,
  ...NOT.map(([a, b]) => `- **${a}**: ${b}`),
];
fs.writeFileSync(path.join(OUT, "report.md"), md.join("\n"));
console.log(`DONE PASS ${count("PASS")} FAIL ${count("FAIL")} BLOCKED ${count("BLOCKED")}`);
process.exit(0);
