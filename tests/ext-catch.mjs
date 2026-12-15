// SPDX-License-Identifier: RPL-1.5
// The extension's catch decision and onCreated state machine, without a browser: background.ts runs in a node vm
// with a fake `chrome` (timers 100x faster). node tests/ext-catch.mjs
import fs from "node:fs";
import vm from "node:vm";
import { webcrypto } from "node:crypto";
import ts from "typescript";

const src = fs.readFileSync(new URL("../extension/src/background.ts", import.meta.url), "utf8");
const js = ts.transpileModule(src, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None } }).outputText.replace(/^export \{\};\s*$/m, "");
let fails = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"} ${what}`);
  if (!ok) fails++;
};
const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));
const POL = { enabled: true, exts: ["zip", "exe"], min_kb: 100, skip: [], force: "ctrl", bypass: "alt" };

/** answer(msg, n) gives GDM's reply to the n-th message of that type (undefined = never answers) */
function world({ answer = () => ({ ok: true }), session = {}, pauseFails = false, resumeFails = false, resumeStuck = false, pol = POL, up = () => true } = {}) {
  const st = {}; // id -> state the fake browser reports
  const items = {};
  const log = [];
  const ev = () => ({ fns: [], addListener(f) { this.fns.push(f); } });
  const count = {};
  const ok = () => Promise.resolve();
  const chrome = {
    runtime: {
      id: "me",
      getManifest: () => ({ version: "1" }),
      sendNativeMessage: (_h, m) => {
        log.push(m.t === "handoff" ? `handoff:${m.hid}` : m.quiet ? `${m.t}:quiet` : m.t);
        count[m.t] = (count[m.t] ?? 0) + 1;
        const r = m.t === "hello" ? (up(m) ? { ok: true, catch: pol } : { ok: false, error: "offline" }) : answer(m, count[m.t]);
        return r === undefined ? new Promise(() => {}) : Promise.resolve(r);
      },
      onMessage: ev(), onInstalled: ev(), onStartup: ev(),
    },
    storage: {
      local: { get: async () => ({}), set: ok },
      session: { get: async () => ({ ...session }), set: async (v) => Object.assign(session, v) },
      onChanged: ev(),
    },
    action: { setBadgeText: (b) => (log.push(`badge:${b.text}`), ok()) },
    tabs: { query: async () => [], onRemoved: ev(), onUpdated: ev() },
    webRequest: { onBeforeRequest: ev(), onHeadersReceived: ev() },
    contextMenus: { onClicked: ev(), removeAll() {}, create() {} },
    cookies: { getAll: async () => [] },
    i18n: { getMessage: (k) => k },
    downloads: {
      onCreated: ev(),
      onDeterminingFilename: ev(),
      search: async ({ id }) => [{ ...items[id], id, ...(st[id] ?? { state: "in_progress" }) }],
      pause: (id) => (log.push(`pause:${id}`), pauseFails ? Promise.reject(new Error("done")) : ok()),
      resume: (id) => (log.push(`resume:${id}`), (st[id] = resumeFails ? { state: "interrupted", canResume: false } : resumeStuck ? { state: "in_progress", paused: true } : { state: "in_progress" }), ok()),
      cancel: (id) => (log.push(`cancel:${id}`), (st[id] = { state: "interrupted" }), ok()),
      download: async (o) => (log.push(`download:${o.url}`), 99),
      erase: (q) => (log.push(`erase:${q.id}`), ok()),
    },
  };
  const ctx = vm.createContext({ chrome, navigator: { userAgent: "UA" }, crypto: webcrypto, URL, console, setTimeout: (f, ms) => setTimeout(f, (ms ?? 0) / 100), BUILD: "chrome" });
  vm.runInContext(js, ctx);
  const click = (url, key = null) => chrome.runtime.onMessage.fns[0]({ t: "click", url, key }, { id: "me" });
  const net = (url, method) => chrome.webRequest.onBeforeRequest.fns[0]({ tabId: 1, url, method });
  const create = (it) => chrome.downloads.onCreated.fns[0]((items[it.id] = it));
  // Chromium's question "what name?": the download cannot finish before the answer
  const name = (it) => chrome.downloads.onDeterminingFilename.fns[0](it, () => log.push(`named:${it.id}`));
  return { ctx, log, session, click, net, create, name, items, chrome };
}
const dl = (o) => ({ id: 1, url: "https://h.test/f/a.zip", finalUrl: "", filename: "a.zip", referrer: "", mime: "application/zip", fileSize: 0, totalBytes: 0, state: "in_progress", incognito: false, ...o });

// ---- decide(): "" = catch, else the reason ----
{
  const w = world();
  const d = (o) => w.ctx.decide(dl(o));
  check((await d({})) === "", "listed type, method never seen: treated as a GET and caught");
  w.net("https://h.test/p", "POST");
  check((await d({ url: "https://h.test/p", finalUrl: "https://h.test/p", filename: "p.zip" })) === "post", "a POST that serves the file: left to the browser");
  w.net("https://cdn.test/f.zip", "GET");
  check((await d({ url: "https://h.test/p", finalUrl: "https://cdn.test/f.zip" })) === "", "POST form redirected to a GET file: the final URL decides, caught");
  check((await d({ filename: "blob", mime: "application/octet-stream" })) === "", "no extension + octet-stream, size unknown: caught");
  check((await d({ filename: "blob", mime: "application/octet-stream", totalBytes: 50 * 1024 })) === "small", "no extension + octet-stream below the minimum: not caught");
  check((await d({ filename: "page", mime: "text/html" })) === "type", "no extension + text/html: not caught");
  check((await d({ filename: "download.php", mime: "application/x-msdownload" })) === "", "script name + binary mime: caught");
  check((await d({ filename: "doc.pdf", mime: "application/pdf" })) === "type", "a known type not in the list: still not caught");
  check((await d({ filename: "x.zip", totalBytes: 10 })) === "small", "listed type below the minimum: not caught");
  check((await d({ url: "blob:https://h.test/1" })) === "local", "blob: left to the browser (shown)");
  w.click("https://h.test/f/k.pdf", "ctrl");
  check((await d({ url: "https://h.test/f/k.pdf", filename: "k.pdf", mime: "application/pdf" })) === "", "Ctrl click forces an unlisted type");
  w.click("https://h.test/f/alt.zip", "alt");
  check((await d({ url: "https://h.test/f/alt.zip" })) === "bypass", "Alt click: browser");
}

// ---- catch mode "all" (the default since v2): every file, never a page ----
{
  const w = world({ pol: { ...POL, mode: "all" } });
  const d = (o) => w.ctx.decide(dl(o));
  for (const [f, mime] of [["report.docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"], ["photo.png", "image/png"], ["linux.torrent", "application/x-bittorrent"], ["model.gguf", "application/octet-stream"], ["w.safetensors", ""], ["nb.ipynb", "application/x-ipynb+json"], ["data.csv", "text/csv"]])
    check((await d({ filename: f, mime })) === "", `every file: unlisted ${f} caught`);
  check((await d({ filename: "blob", mime: "application/octet-stream" })) === "", "no extension + octet-stream: caught");
  check((await d({ filename: "download.php", mime: "application/zip" })) === "", "script name + a file type: caught");
  for (const [f, mime] of [["page.html", "text/html"], ["page", "text/html; charset=utf-8"], ["download.php", "text/html"], ["app.js", "text/javascript"], ["site.css", "text/css"], ["api", "application/json"], ["feed", "application/rss+xml"], ["x.xhtml", "application/xhtml+xml"], ["data.json", ""], ["x.zip", "text/html"]])
    check((await d({ filename: f, mime })) === "type", `a page or page resource is not caught: ${f} (${mime || "no mime"})`);
  check((await d({ filename: "big.iso", mime: "application/octet-stream", totalBytes: 50 * 1024 })) === "small", "below the minimum size: not caught");
  check((await d({ url: "data:application/zip;base64,AA", filename: "a.zip" })) === "local", "data: left to the browser");
  check((await d({ url: "blob:https://h.test/1", filename: "a.png", mime: "image/png" })) === "local", "blob: left to the browser");
  check((await d({ incognito: true })) === "other", "private window: left to the browser");
  // M-07 (Chrome build): YouTube, its embedded player, short links and media hosts never reach GDM
  for (const u of ["https://r3---sn-x.googlevideo.com/videoplayback?id=1", "https://www.youtube.com/x.zip", "https://youtu.be/abc", "https://www.youtube-nocookie.com/embed/x"])
    check((await d({ url: u, filename: "v.mp4", mime: "video/mp4" })) === "other", `M-07: ${new URL(u).host} left to the browser`);
  check((await d({ url: "https://cdn.h.test/v.mp4", referrer: "https://www.youtube.com/watch?v=1", filename: "v.mp4", mime: "video/mp4" })) === "other", "M-07: a file whose page is YouTube left to the browser");
  check((await d({ url: "https://notyoutube.com/v.mp4", filename: "v.mp4", mime: "video/mp4" })) === "", "M-07 matches hosts, not look-alikes: notyoutube.com caught");
  w.click("https://h.test/f/alt.png", "alt");
  check((await d({ url: "https://h.test/f/alt.png", filename: "alt.png", mime: "image/png" })) === "bypass", "bypass key: browser");
  w.click("https://h.test/f/page.html", "ctrl");
  check((await d({ url: "https://h.test/f/page.html", filename: "page.html", mime: "text/html" })) === "", "force key catches even a page");
  const ws = world({ pol: { ...POL, mode: "all", skip: ["h.test/f/*"] } });
  check((await ws.ctx.decide(dl({ filename: "a.png", mime: "image/png" }))) === "skip", "GDM's excepted site: not caught");
  const wl = world({ pol: { ...POL, mode: "list" } });
  check((await wl.ctx.decide(dl({ filename: "a.png", mime: "image/png" }))) === "type", "mode list keeps IDM's listed-types-only behaviour");
}
{
  const w = world({ pol: { ...POL, mode: "all" } });
  await w.ctx.hello();
  await w.create(dl({ id: 2, url: "https://h.test/f/photo.png", filename: "/dl/photo.png", mime: "image/png" }));
  await w.create(dl({ id: 3, url: "https://h.test/p.html", filename: "/dl/p.html", mime: "text/html" }));
  await w.create(dl({ id: 4, url: "https://h.test/view.html?f=x", filename: "", mime: "" }));
  check(w.log.includes("pause:2") && w.log.some((x) => x.startsWith("handoff")), `mode all: an unlisted image is paused and handed to GDM (${w.log.join(" ")})`);
  check(!w.log.includes("pause:3"), "mode all: the browser's own .html name is left without a pause");
  check(w.log.includes("pause:4"), "mode all: before the browser names it, a URL ending in .html is not judged");
}

// ---- onCreated ----
{
  const w = world();
  await w.create(dl({}));
  const L = w.log;
  check(L[0] === "pause:1" && L.indexOf("pause:1") < L.findIndex((x) => x.startsWith("handoff")), `paused before GDM is asked (${L.join(" ")})`);
  check(L.includes("cancel:1") && L.includes("erase:1") && !L.includes("resume:1"), "GDM acked: cancelled and erased, never resumed");
  check(JSON.stringify(w.session.handled) === "[1]" && JSON.stringify(w.session.holding) === "[]", "handled kept in storage.session, nothing left held");
  await w.create(dl({}));
  check(L.filter((x) => x === "pause:1").length === 1, "the same id is never handled twice");

  const w2 = world({ session: { ...w.session } });
  await w2.create(dl({}));
  check(w2.log.every((x) => !x.startsWith("pause") && !x.startsWith("handoff")), "a restarted worker does not handle it again");
}
{
  const w = world({ answer: (m) => (m.t === "handoff" ? { ok: false, error: "nope" } : { ok: true }) });
  await w.create(dl({}));
  check(w.log.includes("resume:1") && w.session.went?.[0]?.why === "refused" && w.log.includes("badge:↓"), "GDM refused: resumed, reason listed, badge set");
}
{
  const w = world({ answer: (m, n) => (m.t === "handoff" ? (n === 1 ? undefined : { ok: true }) : { ok: true }) });
  await w.create(dl({}));
  const hs = w.log.filter((x) => x.startsWith("handoff"));
  const h2 = w.log.lastIndexOf(hs[1]);
  check(hs.length === 2 && hs[0] === hs[1] && w.log.lastIndexOf("hello", h2) > w.log.indexOf(hs[0]), `no answer: fresh hello, retried once with the same hid (${w.log.join(" ")})`);
  check(w.log.includes("cancel:1") && !w.log.includes("resume:1"), "retry acked: browser copy cancelled");
}
{
  const w = world({ answer: (m) => (m.t === "handoff" ? undefined : { ok: true }) });
  await w.create(dl({}));
  check(w.log.filter((x) => x.startsWith("handoff")).length === 2 && w.log.includes("resume:1") && w.log.includes("dup") && w.session.went?.[0]?.why === "noanswer", "never answered: resumed, dup sent, reason listed");
}
{
  const w = world({ pauseFails: true });
  await w.create(dl({}));
  check(!w.log.some((x) => x.startsWith("handoff")) && w.session.went?.[0]?.why === "done", "already finished (pause fails): left to the browser, reason listed");
}
{
  const w = world();
  w.click("https://h.test/f/a.zip", "alt");
  await w.create(dl({}));
  check(!w.log.some((x) => x.startsWith("pause")) && !w.session.went?.length, "Alt click: never paused, not listed (the user's choice)");
}
{
  const w = world();
  await w.ctx.hello(); // a fresh policy is known
  await w.create(dl({ id: 2, totalBytes: 10 }));
  await w.create(dl({ id: 3, url: "https://h.test/f/doc.pdf", filename: "/dl/doc.pdf", mime: "application/pdf" }));
  await w.create(dl({ id: 4, url: "https://h.test/get.php?f=1", filename: "", mime: "" }));
  await w.create(dl({ id: 5, url: "https://h.test/view.html?f=x.zip", filename: "", mime: "" }));
  check(!w.log.includes("pause:2") && !w.log.includes("pause:3") && !w.session.went?.length, `fresh policy: small or unlisted type left to the browser without a pause, silently (${w.log.join(" ")})`);
  check(w.log.includes("pause:4"), "a script name may still be a file: paused and GDM asked");
  check(w.log.includes("pause:5"), "no browser name yet: a URL ending in .html may be a zip, so it is paused, not judged by the URL");
}
{
  const w = world({ resumeFails: true, answer: (m) => (m.t === "handoff" ? { ok: false } : { ok: true }) });
  await w.create(dl({}));
  check(w.log.includes("download:https://h.test/f/a.zip") && w.session.went?.[0]?.why === "restarted", `resume failed on a GET: restarted in the browser, listed (${w.log.join(" ")})`);
  await w.create(dl({ id: 99 }));
  check(!w.log.includes("pause:99") && w.session.went.length === 1, "the restarted download is left to the browser silently");
}
{
  const w = world({ resumeStuck: true, answer: (m) => (m.t === "handoff" ? { ok: false } : { ok: true }) });
  await w.create(dl({}));
  check(w.log.includes("download:https://h.test/f/a.zip") && w.session.went?.[0]?.why === "restarted", `resume left it paused: restarted in the browser, never stranded (${w.log.join(" ")})`);
}
{
  let w;
  w = world({ resumeFails: true, answer: (m) => (m.t === "handoff" ? (w.net("https://h.test/f/a.zip", "POST"), { ok: false }) : { ok: true }) });
  await w.create(dl({}));
  check(!w.log.some((x) => x.startsWith("download")) && w.session.went?.[0]?.why === "lost-resume", "resume failed on a POST: never replayed, the user is told (lost-resume)");
}
{
  const w = world({ session: { holding: [7] } });
  await tick();
  check(w.log.includes("resume:7") && JSON.stringify(w.session.holding) === "[]", "a worker that died holding a download resumes it on start");
}

{
  // a small file on a fast line must not finish before GDM decides (Edge, worker asleep: 15 of 15 were lost)
  let reply;
  const w = world({ answer: (m) => (m.t === "handoff" ? new Promise((r) => (reply = r)) : { ok: true }) });
  const done = w.create(dl({ filename: "" }));
  const held = w.name(dl({ filename: "a.zip" }));
  await tick();
  check(held === true && reply && !w.log.includes("named:1"), `the name is held while GDM decides, and GDM gets it (${w.log.join(" ")})`);
  reply({ ok: true });
  await done;
  check(w.log.indexOf("cancel:1") > 0 && w.log.indexOf("cancel:1") < w.log.indexOf("named:1"), `GDM has it: cancelled before the name is let go (${w.log.join(" ")})`);
}
{
  const w = world();
  w.click("https://h.test/f/a.zip", "alt");
  const done = w.create(dl({ filename: "" }));
  w.name(dl({}));
  await done;
  await tick();
  check(w.log.includes("named:1") && w.name(dl({})) === undefined, "left to the browser: the name is answered at once, and never held again");
}
{
  const w = world({ session: { holding: [7, 8] } });
  w.items[7] = dl({ id: 7, filename: "" });
  w.items[8] = dl({ id: 8, url: "https://h.test/f/b.zip" });
  await tick(60);
  check(w.log.filter((x) => x.startsWith("download:")).join() === "download:https://h.test/f/a.zip" && w.log.includes("cancel:7") && !w.log.includes("cancel:8"), `a worker that died holding a name: that download starts again, a named one just goes on (${w.log.join(" ")})`);
}

// E3: a page loading (video/selection button) or the browser starting asks quietly: the bridge does not start a
// GDM the user quit. A download still asks plainly (and so starts it), even right after a quiet "offline".
{
  const w = world({ up: (m) => !m.quiet });
  const on = await new Promise((r) => w.chrome.runtime.onMessage.fns.forEach((f) => f({ t: "vhover" }, { id: "me", tab: { id: 1, url: "https://h.test/" } }, r)));
  check(w.log[0] === "hello:quiet" && on.on === false && !w.log.some((x) => x.startsWith("badge:!")), `E3: a page load asks quietly, no "!" while GDM is quit (${w.log.join(" ")})`);
  check((await w.ctx.decide(dl({}))) === "" && w.log.includes("hello"), `E3: a download right after asks plainly and is caught (${w.log.join(" ")})`);
  const v = world({ up: () => false });
  await new Promise((r) => v.chrome.runtime.onMessage.fns.forEach((f) => f({ t: "vhover" }, { id: "me", tab: { id: 1, url: "https://h.test/" } }, r)));
  await new Promise((r) => v.chrome.runtime.onMessage.fns.forEach((f) => f({ t: "vhover" }, { id: "me", tab: { id: 1, url: "https://h.test/" } }, r)));
  check(v.log.filter((x) => x === "hello:quiet").length === 1, `E3: quiet asks wait 5 s after "offline" (${v.log.join(" ")})`);
  const o = world({ up: (m) => !m.quiet, answer: () => ({ ok: true }) });
  o.chrome.runtime.sendNativeMessage = ((f) => (h, m) => (m.quiet ? Promise.resolve({ ok: false, error: "rejected" }) : f(h, m)))(o.chrome.runtime.sendNativeMessage);
  check(!!(await o.ctx.hello(true, true)), "E3: a GDM before E3 refuses the field: asked again without it");
}

// E5: a stream seen before the worker slept is still listed in the popup after it wakes
{
  const session = {};
  const w = world({ session });
  w.chrome.webRequest.onBeforeRequest.fns.forEach((f) => f({ tabId: 3, type: "media", url: "https://cdn.test/v/master.m3u8", documentUrl: "https://h.test/watch" }));
  await tick();
  const v = world({ session });
  const r = await new Promise((res) => v.chrome.runtime.onMessage.fns.forEach((f) => f({ t: "popup", tab: 3 }, { id: "me" }, res)));
  check(r.streams?.[0]?.url === "https://cdn.test/v/master.m3u8", `E5: streams survive a worker restart (${JSON.stringify(r.streams)})`);
}

console.log(fails ? `${fails} FAILED` : "ALL PASS");
process.exit(fails ? 1 : 0);
