// SPDX-License-Identifier: RPL-1.5
// The selection button in real Chromium with the real extension (IDM parity: select text that holds links, a small
// "Download links (N)" shows by the mouse, a click sends them). No GDM needed: the native port is stubbed inside the
// service worker, so nothing reaches the user's GDM.
//  - a real mouse selection over links shows the button by the mouse, inside the window;
//  - a real click sends the selected http(s) links once each (not javascript:, not links outside the selection);
//  - a selection without links, a page script's synthetic click, Escape, and "don't catch on this site" give nothing.
// node tests/e2e/ext-select.mjs <chrome.exe>
import { chromium } from "@playwright/test";
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";

const [exe] = process.argv.slice(2);
// a copy without the manifest "key": its own extension id, which the installed GDM's native host does not allow
const ext = fs.mkdtempSync(path.join(os.tmpdir(), "gdm-ext-"));
fs.cpSync(path.resolve("extension", "dist", "chrome"), ext, { recursive: true });
fs.writeFileSync(path.join(ext, "manifest.json"), JSON.stringify({ ...JSON.parse(fs.readFileSync(path.join(ext, "manifest.json"), "utf8")), key: undefined }));
let fails = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"} ${what}`);
  if (!ok) fails++;
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (f, ms = 10_000) => {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await f()) return true;
    await sleep(100);
  }
  return false;
};

const srv = http.createServer((_q, r) => {
  r.writeHead(200, { "content-type": "text/html; charset=utf-8" });
  r.end(`<!doctype html><title>s</title><style>body{margin:40px;font:16px sans-serif}p{width:640px}</style>
<p id="links">Files: <a href="/a.zip">a</a>, <a href="/b.zip">b</a>, <a href="/a.zip">a again</a>, <a href="javascript:void 0">js</a> end.</p>
<p id="plain">Plain words with no link at all in this line.</p>
<p><a href="/outside.zip">outside</a></p>`);
});
await new Promise((ok) => srv.listen(0, "127.0.0.1", ok));
const base = `http://127.0.0.1:${srv.address().port}`;
const host = new URL(base).host;

const prof = fs.mkdtempSync(path.join(os.tmpdir(), "gdm-exts-"));
const ctx = await chromium.launchPersistentContext(prof, { executablePath: exe, headless: false, args: [`--disable-extensions-except=${ext}`, `--load-extension=${ext}`, "--window-position=-2400,0"] });
try {
  let [sw] = ctx.serviceWorkers();
  if (!sw) sw = await ctx.waitForEvent("serviceworker");
  await sw.evaluate(() => {
    globalThis.__sent = [];
    chrome.runtime.sendNativeMessage = (_h, m) => (globalThis.__sent.push(m), Promise.resolve({ ok: true, catch: { enabled: true, exts: [], min_kb: 1024, skip: [], force: "ctrl", bypass: "alt", video: true } }));
  });
  // the first hello (before the stub) fails; the next one is asked 5 s later, as when the user starts GDM
  await until(async () => "connected" in (await sw.evaluate(() => chrome.storage.local.get("connected"))), 30000);
  await sleep(5500);
  const page = await ctx.newPage();
  await page.goto(base);
  await sleep(800);
  const linksSent = async () => (await sw.evaluate(() => globalThis.__sent)).filter((m) => m.t === "links");
  const button = () => page.evaluate(() => {
    const h = document.querySelector("gdm-links");
    if (!h || globalThis.getComputedStyle(h).display === "none") return null;
    const r = h.getBoundingClientRect();
    return { x: r.left, y: r.top, w: r.width, h: r.height };
  });
  // a real mouse selection across a paragraph, ending where the mouse is let go
  const select = async (sel) => {
    const b = await page.locator(sel).boundingBox();
    await page.mouse.move(b.x + 1, b.y + b.height / 2);
    await page.mouse.down();
    await page.mouse.move(b.x + b.width - 2, b.y + b.height / 2, { steps: 8 });
    await page.mouse.up();
    return { x: b.x + b.width - 2, y: b.y + b.height / 2 };
  };

  check((await button()) === null, "no button before a selection");
  const at = await select("#links");
  check(await until(async () => !!(await button()), 3000), "a selection holding links shows the button");
  const bt = await button();
  const vw = await page.evaluate(() => [globalThis.innerWidth, globalThis.innerHeight]);
  check(!!bt && bt.x >= 0 && bt.y >= 0 && bt.x + bt.w <= vw[0] && bt.y + bt.h <= vw[1] && Math.abs(bt.y - at.y) < 60 && Math.abs(bt.x - at.x) < 120, `the button sits by the mouse, inside the window (${JSON.stringify({ bt, at })})`);
  await page.mouse.click(bt.x + bt.w / 2, bt.y + bt.h / 2);
  await until(async () => (await linksSent()).length >= 1, 3000);
  const sent = await linksSent();
  check(sent.length === 1 && JSON.stringify(sent[0].urls) === JSON.stringify([`${base}/a.zip`, `${base}/b.zip`]) && sent[0].referrer === base + "/", `a real click sends the selected http(s) links once each (${JSON.stringify(sent)})`);
  check((await button()) === null, "the button goes away after its click");

  await select("#plain");
  await sleep(600);
  check((await button()) === null, "a selection without links shows nothing");

  await select("#links");
  await until(async () => !!(await button()), 3000);
  await page.evaluate(() => document.querySelector("gdm-links").dispatchEvent(new globalThis.MouseEvent("click")));
  await sleep(500);
  check((await linksSent()).length === 1, "a page script's synthetic click sends nothing");
  await page.keyboard.press("Escape");
  check(await until(async () => !(await button()), 2000), "Escape hides the button");

  // a click on empty space clears the selection (pressing on selected text would drag it, not select anew)
  const clear = () => page.mouse.click(10, 10);
  await clear();
  await select("#links");
  check(await until(async () => !!(await button()), 3000), "a new selection after Escape shows the button again (control for the next check)");
  await page.keyboard.press("Escape");
  await clear();
  await sw.evaluate((h) => chrome.storage.local.set({ sites: [h] }), host);
  await select("#links");
  await sleep(800);
  check((await button()) === null, "turned off for this site (\"don't catch on this site\"): no button");
} finally {
  await ctx.close();
  fs.rmSync(ext, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  srv.close();
  fs.rmSync(prof, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); // leave nothing behind
}
console.log(fails ? `${fails} FAIL` : "ALL PASS");
process.exit(fails ? 1 : 0);
