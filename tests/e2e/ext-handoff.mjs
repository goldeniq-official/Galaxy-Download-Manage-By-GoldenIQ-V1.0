// SPDX-License-Identifier: RPL-1.5
/* global navigator, nameOf, sendLinks, extOf -- they live in the extension's service worker (sw.evaluate) */
// Extension handoff and link-menu rules in real Chromium with the real extension (audit 2026-11-13). The native
// port is stubbed inside the service worker, so nothing reaches the user's GDM:
//  - a caught download carries the browser's User-Agent and cookie; on GDM's ack the browser copy is cancelled;
//  - no ack (first try, fresh hello, one retry with the same hid; up to 20 s while the browser copy is paused):
//    the browser download is resumed and GDM is told to drop a late job ({t:"dup"});
//  - link menu: one message per origin, the cookie only with its own origin's links, every message < 150 KB;
//  - an older GDM that rejects the new fields gets the message again without them;
//  - a malformed %-escape in the URL does not break the catch.
// Clicks hold Ctrl (force, C-04): Playwright saves downloads under a GUID without an extension, so the type rule
// cannot match here; the type rule itself is covered by tests/e2e/c01-sites.mjs in real Edge.
// node tests/e2e/ext-handoff.mjs <chrome.exe>
import { chromium } from "@playwright/test";
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";

const [exe] = process.argv.slice(2);
// a copy without the manifest "key": its own extension id, which the installed GDM's native host does not allow, so
// the worker's first hello (sent before the stub below is in place) cannot start or reach the user's GDM
const ext = fs.mkdtempSync(path.join(os.tmpdir(), "gdm-ext-"));
fs.cpSync(path.resolve("extension", "dist", "chrome"), ext, { recursive: true });
fs.writeFileSync(path.join(ext, "manifest.json"), JSON.stringify({ ...JSON.parse(fs.readFileSync(path.join(ext, "manifest.json"), "utf8")), key: undefined }));
let fails = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"} ${what}`);
  if (!ok) fails++;
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
/** wait for a condition (bounded) instead of a fixed sleep: fixed windows made tests flaky on a busy machine */
const until = async (f, ms = 10_000) => {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await f()) return true;
    await sleep(100);
  }
  return false;
};

const posts = []; // every form the server got: [path, body]
const srv = http.createServer((q, r) => {
  const u = new URL(q.url, "http://x");
  if (u.pathname === "/") {
    r.writeHead(200, { "content-type": "text/html; charset=utf-8" });
    return r.end(`<!doctype html><a id=a href="/f/one.bin">one</a> <a id=b href="/f/two.bin">two</a> <a id=c href="/f/bad%E0.bin">bad</a> <a id=f href="ftp://ftp.example.org/pub/a.iso">ftp</a>
      <form id=p1 method=post action="/post/r1.bin"><input name=q value="a b&c"><input name=q value=2><button id=s1>1</button></form>
      <form id=p2 method=post action="/post/r2.bin"><input name=q value=x><button id=s2>2</button></form>
      <form id=p3 method=post action="/post/r3.bin"><input name=q value=y><button id=s3>3</button></form>
      <form id=p4 method=post enctype="multipart/form-data" action="/post/r4.bin"><input name=t value=z><input type=file name=f id=ff><button id=s4>4</button></form>`);
  }
  if (q.method === "POST") {
    let b = "";
    q.on("data", (c) => (b += c));
    q.on("end", () => posts.push([u.pathname, b.length > 200 ? "(file)" : b]));
  }
  // paced: GDM's (stubbed) answer arrives while the browser is still downloading
  r.writeHead(200, { "content-type": "application/octet-stream", "content-length": 4 * 1024 * 1024 });
  let off = 0;
  const t = setInterval(() => (r.destroyed || off >= 4 * 1024 * 1024 ? (clearInterval(t), r.end()) : (r.write(Buffer.alloc(64 * 1024, 7)), (off += 64 * 1024))), 100);
});
await new Promise((ok) => srv.listen(0, "127.0.0.1", ok));
const base = `http://127.0.0.1:${srv.address().port}`;

const prof = fs.mkdtempSync(path.join(os.tmpdir(), "gdm-exth-"));
const ctx = await chromium.launchPersistentContext(prof, {
  executablePath: exe,
  headless: false,
  acceptDownloads: true,
  args: [`--disable-extensions-except=${ext}`, `--load-extension=${ext}`, "--window-position=-2400,0"],
});
try {
  let [sw] = ctx.serviceWorkers();
  if (!sw) sw = await ctx.waitForEvent("serviceworker");
  // the worker's first hello (sent before any stub) must have failed first: while it is in flight, hello() hands every
  // caller that same answer (single flight), so the first download of the test went uncaught now and then
  await until(async () => "connected" in (await sw.evaluate(() => chrome.storage.local.get("connected"))), 30_000);
  await ctx.addCookies([{ name: "sid", value: "S1", domain: "127.0.0.1", path: "/" }]);
  // stub: `mode` decides the answer to a handoff; every message is recorded
  const stub = (mode) =>
    sw.evaluate((mode) => {
      globalThis.__sent = [];
      const pol = { ok: true, catch: { enabled: mode !== "off", mode: mode.startsWith("post") ? "all" : "list", exts: ["bin"], min_kb: 1, skip: [], force: "ctrl", bypass: "alt", video: false } };
      let polls = 0;
      chrome.runtime.sendNativeMessage = (_h, m) => {
        globalThis.__sent.push(m);
        if (m.t === "hello") return Promise.resolve(pol);
        if (m.t === "handoffpost") return Promise.resolve({ ok: true, id: "jp", state: "waiting" });
        if (m.t === "poststate") return Promise.resolve({ ok: true, ...(mode === "post-refuse" ? { state: "refused", why: "post-refused: http 403" } : { state: ++polls < 3 ? "waiting" : "taken" }) });
        if (m.t === "handoff" && mode === "silent") return new Promise(() => {});
        if (mode === "old" && "ua" in m) return Promise.resolve({ ok: false, error: "rejected" });
        if (mode === "refuse" && m.t === "links") return Promise.resolve({ ok: false, error: "rejected" });
        if (mode === "none" && m.t === "links") return Promise.resolve({ ok: true, count: 0, known: 0 });
        return Promise.resolve({ ok: true, id: "j1", started: true, count: m.urls?.length ?? 0, known: 0 });
      };
      lastHello = 0; // eslint-disable-line no-undef -- the worker's own let
    }, mode);
  const sent = () => sw.evaluate(() => globalThis.__sent);
  const ua = await sw.evaluate(() => navigator.userAgent);
  const page = await ctx.newPage();
  await page.goto(base);
  const state = (name) =>
    sw.evaluate(async (n) => (await chrome.downloads.search({})).filter((d) => d.url.includes(n)).map((d) => d.state), name);

  // 1. ack: handoff carries UA + cookie; the browser copy is cancelled and erased
  await stub("ok");
  await page.click("#a", { modifiers: ["Control"] });
  await until(async () => (await sent()).some((m) => m.t === "handoff") && (await state("one.bin")).length === 0);
  const h = (await sent()).find((m) => m.t === "handoff");
  check(h?.ua === ua && h?.cookie === "sid=S1", `handoff carries the browser UA and cookie (${JSON.stringify(h && { ua: h.ua, cookie: h.cookie })})`);
  check((await state("one.bin")).length === 0, "GDM acked: the browser's own copy is gone");

  // 2. no ack: the paused browser download is resumed, a dup withdraws a late GDM job
  await stub("silent");
  await page.click("#b", { modifiers: ["Control"] });
  await until(async () => (await sent()).some((m) => m.t === "dup"), 25_000);
  const s2 = await sent();
  const hs = s2.filter((m) => m.t === "handoff");
  check(hs.length === 2 && hs[0].hid === hs[1].hid && s2.some((m) => m.t === "dup" && m.hid === hs[0].hid), `no ack: retried once with the same hid, then dup for it (${hs.length} handoffs)`);
  const resumed = () => sw.evaluate(async () => (await chrome.downloads.search({})).filter((d) => d.url.includes("two.bin")).map((d) => (d.state === "complete" ? "complete" : d.paused ? "paused" : d.state)));
  await until(async () => (await resumed()).some((x) => x === "in_progress" || x === "complete"), 5_000);
  check((await resumed()).some((x) => x === "in_progress" || x === "complete"), `no ack: the browser download was resumed (${await resumed()})`);

  // 3. malformed %-escape: still caught (no URIError out of onCreated)
  await stub("ok");
  await page.click("#c", { modifiers: ["Control"] });
  await until(async () => (await sent()).some((m) => m.t === "handoff" && m.url.includes("bad%E0")));
  check((await sent()).some((m) => m.t === "handoff" && m.url.includes("bad%E0")), "a malformed %-escape in the URL is still handed off");
  const nm = await sw.evaluate((u) => nameOf({ filename: "", url: u, finalUrl: u }), `${base}/f/bad%E0.bin`);
  check(nm === "bad%E0.bin", `the name of a URL with a malformed %-escape is kept as is, no URIError (${nm})`);

  // 3b. the catch type = gdm-core name::type_extension (same vectors as n04_type_extension_routes_volumes...)
  const vec = { "archive.tar.gz": "gz", "x.7z.001": "7z", "x.ZIP.002": "zip", "film.mkv.003": "mkv", "x.r00": "rar", "x.R17": "rar", "x.s01": "rar", "x.z01": "zip", "x.part2.rar": "rar", "report.2026": "2026", "x.001": "001", README: "", "setup.exe": "exe", "setup.exe.001": "exe", "pkg.msixbundle": "msixbundle" };
  const got = await sw.evaluate((v) => Object.fromEntries(Object.keys(v).map((k) => [k, extOf(k)])), vec);
  check(JSON.stringify(got) === JSON.stringify(vec), `extension extOf matches the core's type_extension (${JSON.stringify(got)})`);

  // 4. link menu: per origin, cookie only for its origin, chunks under the native cap
  await stub("ok");
  const long = (i) => `${base}/l/${i}/${"x".repeat(1000)}`;
  const urls = [...Array.from({ length: 300 }, (_, i) => long(i)), "http://localhost:9/other.bin"];
  await sw.evaluate((u) => sendLinks(u, null), urls);
  const links = (await sent()).filter((m) => m.t === "links");
  const mine = links.filter((m) => m.urls[0].startsWith(base));
  const other = links.filter((m) => m.urls[0].startsWith("http://localhost:9"));
  check(mine.length >= 2 && mine.every((m) => JSON.stringify(m).length < 160_000) && mine.flatMap((m) => m.urls).length === 300, `300 long links split into ${mine.length} messages under the cap`);
  check(mine.every((m) => m.cookie === "sid=S1" && m.ua === ua), "the page origin's links carry its cookie and the UA");
  check(other.length === 1 && other[0].cookie === null && other[0].urls.every((u) => u.startsWith("http://localhost:9")), "another origin's links never get that cookie");

  // 4b. a click on an ftp:// link (browsers download no FTP): GDM gets it without the browser's cookie. Asked when the
  // pointer reaches the link; with the bypass key, catching off, or GDM refusing it, the click stays the browser's.
  // Each case on a fresh tab: a click the browser keeps opens Windows' FTP handler, which the next case must not see
  const ftpClick = async (mode, modifiers = []) => {
    await stub(mode);
    const t = await ctx.newPage();
    await t.goto(base);
    await sleep(800); // the content script attaches after load
    await t.hover("#f");
    await sleep(800); // "ftpok" answered
    await t.click("#f", { modifiers });
    await sleep(1500);
    await t.close();
    return (await sent()).filter((m) => m.t === "links");
  };
  const fl = await ftpClick("ok");
  check(fl.length === 1 && fl[0].urls[0] === "ftp://ftp.example.org/pub/a.iso" && fl[0].cookie === null && fl[0].referrer === `${base}/`, `an ftp link click goes to GDM, no cookie (${JSON.stringify(fl)})`);
  check((await ftpClick("off")).length === 0, "catching turned off: an ftp link click is the browser's");
  check((await ftpClick("refuse")).length === 2, "a GDM that refuses ftp links (older): asked twice (with and without ua), not taken");
  check((await ftpClick("none")).length === 1, "GDM answered but added nothing (count 0, known 0): not taken");
  check((await ftpClick("ok", ["Alt"])).length === 0, "with the bypass key (Alt) an ftp link is not taken");

  // 4c. a download that is a form's answer (IDM parity): the browser keeps it unless the user allowed the site; then
  // GDM gets the form's bytes ONCE and the browser's copy is cancelled only after GDM says "taken"
  const host = new URL(base).host;
  const submit = async (mode, btn) => {
    await stub(mode);
    await page.goto(base);
    await page.click(btn);
    await sleep(500);
  };
  await submit("post", "#s1");
  await until(async () => (await state("r1.bin")).includes("complete"), 15_000);
  check(!(await sent()).some((m) => m.t === "handoffpost") && (await state("r1.bin")).includes("complete"), "a site not allowed: the browser keeps the form's file, nothing sent to GDM");
  const went = await sw.evaluate(() => chrome.storage.session.get("went"));
  check(went.went?.[0]?.why === "post" && went.went[0].host === host, `listed with its site for the popup's button (${JSON.stringify(went.went?.[0])})`);

  await sw.evaluate((h) => chrome.storage.local.set({ formSites: [h] }), host);
  await submit("post", "#s2");
  await until(async () => (await sent()).some((m) => m.t === "poststate") && (await state("r2.bin")).length === 0, 15_000);
  const hp = (await sent()).filter((m) => m.t === "handoffpost");
  check(hp.length === 1 && Buffer.from(hp[0].body, "base64").toString() === "q=x" && hp[0].ctype === "application/x-www-form-urlencoded" && hp[0].cookie === "sid=S1", `allowed: GDM gets the form once, its bytes and type (${JSON.stringify(hp.map((m) => [m.ctype, m.body]))})`);
  check((await state("r2.bin")).length === 0, "GDM said taken: the browser's copy is gone");

  await submit("post-refuse", "#s3");
  await until(async () => (await sent()).some((m) => m.t === "dup") && (await state("r3.bin")).includes("complete"), 20_000);
  check((await state("r3.bin")).includes("complete") && (await sent()).filter((m) => m.t === "handoffpost").length === 1, "GDM's send refused: the browser's copy finishes, the form went to GDM once");

  await stub("post");
  await page.goto(base);
  fs.writeFileSync(path.join(prof, "up.txt"), "x".repeat(300));
  await page.setInputFiles("#ff", path.join(prof, "up.txt"));
  await page.click("#s4");
  await until(async () => (await state("r4.bin")).includes("complete"), 15_000);
  check(!(await sent()).some((m) => m.t === "handoffpost") && (await state("r4.bin")).includes("complete"), "a form with a file: never leaves the browser, even on an allowed site");
  check(posts.filter(([p]) => p === "/post/r2.bin").length === 1, `the server got the form once from the browser (GDM's own send is stubbed): ${JSON.stringify(posts)}`);

  // 5. an older GDM rejects the new fields: the message is sent again without them
  await stub("old");
  await sw.evaluate((u) => sendLinks(u, null), [`${base}/l/old`]);
  const s5 = (await sent()).filter((m) => m.t === "links");
  check(s5.length === 2 && "ua" in s5[0] && !("ua" in s5[1]) && !("cookie" in s5[1]), "older GDM: retried without ua/cookie");
} finally {
  await ctx.close();
  srv.close();
  for (const d of [ext, prof]) fs.rmSync(d, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); // leave nothing behind
}
console.log(fails ? `${fails} FAILED` : "ALL PASS");
process.exit(fails ? 1 : 0);
