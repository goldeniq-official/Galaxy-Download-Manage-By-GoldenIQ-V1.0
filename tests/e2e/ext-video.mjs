// SPDX-License-Identifier: RPL-1.5
// The page video button in real Chromium with the real extension (no GDM needed: the native port is stubbed
// inside the service worker, so nothing reaches the user's GDM):
//  - on by default on every site (owner 2026-12-14, IDM parity; D5's opt-in is gone): the badge counts players
//    with an http(s) or blob: (MSE) source, and streams seen on the network;
//  - a real mouse over a video shows "Download video" in its top-right corner; a real click sends the video's own
//    file for a direct source, and the page address for an MSE (blob:) player; a 160x90 preview gets no button;
//  - turned off for this site in the popup: no button, no streams;
//  - YouTube is never sent and the Chrome build's content script never runs on youtube.com (M-07);
//  - each stream offered in the popup goes to GDM as {t:"video", page: <stream>}.
// node tests/e2e/ext-video.mjs <chrome.exe>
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
/** wait for a condition (bounded) instead of a fixed sleep */
const until = async (f, ms = 10_000) => {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await f()) return true;
    await sleep(100);
  }
  return false;
};

const srv = http.createServer((q, r) => {
  // audio: a 2 MB song in a visible player, a 10 KB page sound in a hidden one (below GDM's 1024 KB min_kb)
  if (q.url === "/song.mp3" || q.url === "/click.mp3") {
    const body = Buffer.alloc(q.url === "/song.mp3" ? 2 * 1024 * 1024 : 10 * 1024);
    r.writeHead(200, { "content-type": "audio/mpeg", "content-length": body.length });
    return r.end(body);
  }
  if (q.url === "/audio") {
    r.writeHead(200, { "content-type": "text/html; charset=utf-8" });
    return r.end(`<!doctype html><title>a</title><style>body{margin:0;padding:120px 40px}</style><audio controls preload="auto" src="/song.mp3" style="width:320px"></audio><audio preload="auto" src="/click.mp3"></audio>`);
  }
  r.writeHead(200, { "content-type": "text/html; charset=utf-8" });
  r.end(`<!doctype html><title>v</title><style>body{margin:0}video{display:block;width:320px;height:180px;margin:0 0 20px}</style><video src="/a.mp4"></video><video><source src="/b.webm"></video><video src="blob:x"></video><video></video><video src="/small.mp4" style="width:160px;height:90px"></video><script>fetch("/hls/master.m3u8?token=t1")</script>`);
});
await new Promise((ok) => srv.listen(0, "127.0.0.1", ok));
const base = `http://127.0.0.1:${srv.address().port}`;
const host = new URL(base).host;

const manifest = JSON.parse(fs.readFileSync(path.join(ext, "manifest.json"), "utf8"));
check(manifest.content_scripts[0].exclude_matches.some((m) => m.includes("youtube.com")), "Chrome build: content script excluded from youtube.com (M-07)");

const prof = fs.mkdtempSync(path.join(os.tmpdir(), "gdm-extv-"));
const ctx = await chromium.launchPersistentContext(prof, { executablePath: exe, headless: false, args: [`--disable-extensions-except=${ext}`, `--load-extension=${ext}`, "--window-position=-2400,0"] });
try {
  let [sw] = ctx.serviceWorkers();
  if (!sw) sw = await ctx.waitForEvent("serviceworker");
  // stub the native port: record what would go to GDM
  await sw.evaluate(() => {
    globalThis.__sent = [];
    chrome.runtime.sendNativeMessage = (_h, m) => (globalThis.__sent.push(m), Promise.resolve({ ok: true, catch: { enabled: true, exts: [], min_kb: 1024, skip: [], force: "ctrl", bypass: "alt", video: true } }));
  });
  // the worker's first hello (before the stub) fails; once it has (it writes "connected"), the next one is asked
  // 5 s later, as when the user starts GDM
  await until(async () => "connected" in (await sw.evaluate(() => chrome.storage.local.get("connected"))), 30000);
  await sleep(5500);
  const page = await ctx.newPage();
  await page.goto(base);
  await sleep(3000);
  const tabId = await sw.evaluate(async (u) => (await chrome.tabs.query({})).find((t) => t.url?.startsWith(u))?.id, base);
  const badge = () => sw.evaluate((id) => chrome.action.getBadgeText({ tabId: id }), tabId);
  const streamsOf = async (id = tabId) => {
    const pg = await ctx.newPage();
    await pg.goto(sw.url().replace("background.js", "popup.html"));
    const r = await pg.evaluate((i) => chrome.runtime.sendMessage({ t: "popup", tab: i }), id);
    await pg.close();
    return r?.streams ?? [];
  };
  const videoSent = async () => (await sw.evaluate(() => globalThis.__sent)).filter((m) => m.t === "video");
  // the button: a <gdm-video> host whose closed shadow root holds it; shown = display block
  const button = (pg = page) => pg.evaluate(() => {
    const h = document.querySelector("gdm-video");
    if (!h || globalThis.getComputedStyle(h).display === "none") return null;
    const r = h.getBoundingClientRect();
    return { x: r.left, y: r.top, w: r.width, h: r.height };
  });
  const box = (i) => page.locator("video").nth(i).boundingBox();
  // on by default: the content script reports players every 2 s; streams arrive with the page's requests
  await until(async () => (await badge()) === String(3 + (await streamsOf()).length) && (await streamsOf()).some((s) => s.kind === "m3u8"));
  const st = await streamsOf();
  const m3u8 = st.find((s) => s.kind === "m3u8");
  check(!!m3u8 && m3u8.url === `${base}/hls/master.m3u8?token=t1`, `on by default: the HLS manifest fetched by the page is offered (${JSON.stringify(st)})`);
  check(m3u8?.from === base + "/", `a stream keeps the page that plays it (${JSON.stringify(m3u8)})`);
  check((await badge()) === String(4 + st.length), `badge = 4 players (3 http(s) + 1 MSE blob:, not the empty one) + ${st.length} streams (got "${await badge()}")`);

  check((await button()) === null, "no button before the mouse is over a video");
  const v0 = await box(0);
  await page.mouse.move(v0.x + 100, v0.y + 120);
  check(await until(async () => !!(await button()), 3000), "the mouse over a video shows the button");
  const b0 = await button();
  check(!!b0 && b0.y >= v0.y && b0.y < v0.y + 30 && b0.x + b0.w <= v0.x + v0.width && b0.x + b0.w > v0.x + v0.width - 30, `the button sits in the video's top-right corner (${JSON.stringify({ b0, v0 })})`);
  await page.mouse.move(b0.x + b0.w / 2, b0.y + b0.h / 2);
  await page.mouse.down();
  await page.mouse.up();
  await until(async () => (await videoSent()).length >= 1, 3000);
  check((await videoSent())[0]?.page === base + "/a.mp4", `a real click on a direct video sends its file (${JSON.stringify(await videoSent())})`);
  {
    const m = (await videoSent())[0];
    check(m.referrer === base + "/" && m.title === "v" && /Mozilla/.test(m.ua), `with its page, the page's title and the browser's User-Agent (${JSON.stringify(m)})`);
  }

  const v2 = await box(2); // blob: (MSE) player
  await page.mouse.move(v2.x + 160, v2.y + 120);
  await until(async () => { const b = await button(); return !!b && b.y >= v2.y && b.y < v2.y + 30; }, 3000);
  const b2 = await button();
  await page.mouse.click(b2.x + b2.w / 2, b2.y + b2.h / 2);
  await until(async () => (await videoSent()).length >= 2, 3000);
  check((await videoSent())[1]?.page === base + "/", "an MSE (blob:) player sends the page address (yt-dlp reads the page)");
  const same = (await videoSent()).length;
  await page.evaluate(() => document.querySelector("gdm-video").dispatchEvent(new globalThis.MouseEvent("click")));
  await sleep(500);
  check((await videoSent()).length === same, "a page script's synthetic click sends nothing");

  await page.locator("video").nth(4).scrollIntoViewIfNeeded();
  await page.mouse.move(600, 5); // empty space right of the players
  check(await until(async () => !(await button()), 4000), "the button goes away after the mouse leaves the video");
  const v4 = await box(4); // a 160x90 preview
  await page.mouse.move(v4.x + 80, v4.y + 45);
  await sleep(800);
  check((await button()) === null, "a small preview (160x90) gets no button");

  // audio (IDM checks <audio> too): the song is offered and gets "Download audio" above its bar; the page sound does not
  const pa = await ctx.newPage();
  await pa.goto(base + "/audio");
  const aTab = await sw.evaluate(async (u) => (await chrome.tabs.query({})).find((t) => t.url === u)?.id, base + "/audio");
  await until(async () => (await streamsOf(aTab)).length > 0, 8000);
  await sleep(1000);
  const as = await streamsOf(aTab);
  check(as.length === 1 && as[0].url === base + "/song.mp3" && as[0].kind === "mp3", `a played audio file from min_kb up is offered, a 10 KB page sound is not (${JSON.stringify(as)})`);
  const ab = await pa.locator("audio").first().boundingBox();
  await pa.mouse.move(ab.x + 100, ab.y + ab.height / 2);
  check(await until(async () => !!(await button(pa)), 3000), "the mouse over a visible audio player shows the button");
  const bb = await button(pa);
  check(!!bb && bb.y + bb.h <= ab.y && bb.x + bb.w <= ab.x + ab.width + 1, `the audio button sits just above the bar (${JSON.stringify({ bb, ab })})`);
  const nA = (await videoSent()).length;
  await pa.mouse.move(bb.x + bb.w / 2, bb.y + bb.h / 2);
  await pa.mouse.down();
  await pa.mouse.up();
  await until(async () => (await videoSent()).length > nA, 3000);
  check((await videoSent())[nA]?.page === base + "/song.mp3", "a click on the audio button sends the audio file");
  await pa.close();

  await page.evaluate(() => window.scrollTo(0, 0));
  await page.mouse.move(600, 5);
  await until(async () => !(await button()), 4000);
  await page.evaluate(() => (document.querySelector("video").style.opacity = "0"));
  const vt = await box(0);
  await page.mouse.move(vt.x + 120, vt.y + 100);
  await sleep(800);
  check((await button()) === null, "a transparent player (opacity 0) gets no button");
  await page.evaluate(() => (document.querySelector("video").style.opacity = ""));

  // turned off while the button is already on screen (another tab of the site, or GDM's Settings): a click sends nothing
  await page.mouse.move(vt.x + 150, vt.y + 90);
  await until(async () => !!(await button()), 3000);
  const shown = await button();
  const before = (await videoSent()).length;
  await sw.evaluate((h) => chrome.storage.local.set({ videoOff: [h] }), host);
  await sleep(300);
  await page.mouse.move(shown.x + shown.w / 2, shown.y + shown.h / 2);
  await page.mouse.down();
  await page.mouse.up();
  await sleep(1000);
  check(!!shown && (await videoSent()).length === before, "turned off after the button showed: its click sends nothing");

  // turned off for this site in the popup (the switch writes videoOff)
  await page.reload();
  await sleep(2500);
  const v0b = await box(0);
  await page.mouse.move(v0b.x + 120, v0b.y + 100);
  await sleep(800);
  check((await button()) === null && (await streamsOf()).length === 0, "turned off for this site: no button and no stream recorded");

  const n0 = (await videoSent()).length;
  const popup = await ctx.newPage();
  await popup.goto(sw.url().replace("background.js", "popup.html"));
  await popup.evaluate(() => chrome.runtime.sendMessage({ t: "video", page: "https://www.youtube.com/watch?v=abc" }));
  await popup.evaluate((u) => chrome.runtime.sendMessage({ t: "video", page: u }), m3u8?.url);
  await until(async () => (await videoSent()).length > n0, 3000);
  const sent = await videoSent();
  check(sent.length === n0 + 1 && sent[n0].page === m3u8?.url && !sent.some((m) => m.page.includes("youtube.com")), `a chosen stream goes to GDM as {t:"video"}, YouTube never (sent: ${JSON.stringify(sent)})`);
} finally {
  await ctx.close();
  fs.rmSync(ext, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  srv.close();
  fs.rmSync(prof, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); // leave nothing behind
}
console.log(fails ? `${fails} FAIL` : "ALL PASS");
process.exit(fails ? 1 : 0);
