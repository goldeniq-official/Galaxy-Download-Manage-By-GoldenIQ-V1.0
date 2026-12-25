// SPDX-License-Identifier: RPL-1.5
// Private windows in real Chromium with the real extension (IDM parity): nothing of a private window reaches GDM until
// the user turns "Allow in Incognito" on; then a download there is caught, with that window's own cookie and never
// the usual window's. The native port is stubbed, so nothing reaches the user's GDM.
// node tests/e2e/ext-private.mjs <chrome.exe>
import { chromium } from "@playwright/test";
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";

const [exe] = process.argv.slice(2);
const ext = fs.mkdtempSync(path.join(os.tmpdir(), "gdm-ext-")); // without "key": another id than the installed one's
fs.cpSync(path.resolve("extension", "dist", "chrome"), ext, { recursive: true });
fs.writeFileSync(path.join(ext, "manifest.json"), JSON.stringify({ ...JSON.parse(fs.readFileSync(path.join(ext, "manifest.json"), "utf8")), key: undefined }));
let fails = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"} ${what}`);
  if (!ok) fails++;
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (f, ms = 15_000) => {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await f()) return true;
    await sleep(100);
  }
  return false;
};
const files = []; // the Cookie header each file request came with
const srv = http.createServer((q, r) => {
  const u = new URL(q.url, "http://x");
  if (u.pathname === "/usual" || u.pathname === "/private") {
    // the page starts its own download, as a "your download begins" page does
    r.writeHead(200, { "content-type": "text/html", "set-cookie": `sid=${u.pathname.slice(1)}; Path=/` });
    return r.end(`<!doctype html><title>x</title><a id=a href="/f${u.pathname}.bin">file</a><script>setTimeout(() => document.getElementById("a").click(), 1500)</script>`);
  }
  if (u.pathname === "/plain") return r.writeHead(200, { "content-type": "text/html" }).end("<!doctype html><title>x</title><video></video><a href=/x.zip>x</a>");
  if (u.pathname.startsWith("/f/")) files.push([u.pathname, q.headers.cookie ?? ""]);
  r.writeHead(200, { "content-type": "application/octet-stream", "content-length": 4 << 20, "content-disposition": `attachment; filename=${path.basename(u.pathname)}` });
  let off = 0;
  const t = setInterval(() => (r.destroyed || off >= 4 << 20 ? (clearInterval(t), r.end()) : (r.write(Buffer.alloc(65536, 7)), (off += 65536))), 100);
});
await new Promise((ok) => srv.listen(0, "127.0.0.1", ok));
const base = `http://127.0.0.1:${srv.address().port}`;
const prof = fs.mkdtempSync(path.join(os.tmpdir(), "gdm-extp-"));
const launch = async () => {
  const c = await chromium.launchPersistentContext(prof, {
    executablePath: exe,
    headless: false,
    acceptDownloads: true,
    args: [`--disable-extensions-except=${ext}`, `--load-extension=${ext}`, "--window-position=-2400,0"],
  });
  return [c, c.serviceWorkers()[0] ?? (await c.waitForEvent("serviceworker"))];
};
let [ctx, sw] = await launch();
try {
  const id = new URL(sw.url()).host;
  const stub = async () => {
    await until(async () => "connected" in (await sw.evaluate(() => chrome.storage.local.get("connected"))), 30_000);
    await sw.evaluate(() => {
      globalThis.__sent = [];
      const pol = { ok: true, catch: { enabled: true, mode: "all", exts: ["bin"], min_kb: 1, skip: [], force: "ctrl", bypass: "alt", video: false } };
      chrome.runtime.sendNativeMessage = (_h, m) => {
        globalThis.__sent.push(m);
        return Promise.resolve(m.t === "hello" ? pol : { ok: true, id: "j1", started: true });
      };
      lastHello = 0; // eslint-disable-line no-undef -- the worker's own let
    });
  };
  const caught = async (part) => (await sw.evaluate(() => globalThis.__sent)).filter((m) => m.t === "handoff" && m.url.includes(part));
  const openPrivate = () => sw.evaluate((url) => chrome.windows.create({ incognito: true, url }).then((w) => !!w, (e) => String(e)), base + "/private");
  await stub();
  check((await sw.evaluate(() => chrome.extension.isAllowedIncognitoAccess())) === false, "off in private windows until the user allows it");

  // the user's own switch on the extension's page of the browser
  const page = await ctx.newPage();
  await page.goto(`chrome://extensions/?id=${id}`);
  await page.evaluate((extensionId) => chrome.developerPrivate.updateExtensionConfiguration({ extensionId, incognitoAccess: true }), id);
  await sleep(1000);
  await ctx.close(); // the switch is kept in the profile; a new start gives the test the extension's worker again
  [ctx, sw] = await launch();
  await stub();
  check(await sw.evaluate(() => chrome.extension.isAllowedIncognitoAccess()), "allowed by the user");

  const usual = await ctx.newPage();
  await usual.goto(base + "/usual");
  check(await until(async () => (await caught("usual")).length > 0), "a usual window's download is caught");
  check((await caught("usual"))[0]?.cookie === "sid=usual", "with its cookie");
  check((await openPrivate()) === true, "a private window opens");
  check(await until(async () => (await caught("private")).length > 0), "a private window's download is caught");
  const c = (await caught("private"))[0]?.cookie;
  check(c === "sid=private", `with that window's own cookie (${c}); the browser's request had ${JSON.stringify(files.find(([p]) => p.includes("private")))}`);
} finally {
  await ctx.close();
  srv.close();
  for (const d of [ext, prof]) fs.rmSync(d, { recursive: true, force: true, maxRetries: 5 });
}
console.log(fails ? `${fails} FAILED` : "ALL PASS");
process.exit(fails ? 1 : 0);
