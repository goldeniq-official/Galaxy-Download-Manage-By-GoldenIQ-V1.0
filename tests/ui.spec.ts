// SPDX-License-Identifier: RPL-1.5
// G6 UI checks on the real React UI (mock backend): every screen x km/en x dark/light.
//  - owner rule 8: no border/outline/ring/glow (design/check.cjs probes, shared with the P0 mockup check)
//  - X-03: Khmer ink never clipped (pixel probe), no horizontal clipping without a tooltip, nothing offscreen
//  - X-05: axe-core 0 serious/critical; keyboard focus visible by fill (D6)
//  - X-01: 30 XSS file names never execute; C-03: Enter within 400 ms never confirms Download Info
import { test, expect, type Page } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";
import { createRequire } from "node:module";
import fs from "node:fs";
import path from "node:path";

const require = createRequire(import.meta.url);
const P = require("../design/check.cjs");
const SHOTS = path.join("docs", "evidence", "g6-shots");
fs.mkdirSync(SHOTS, { recursive: true });

const SCREENS: Record<string, { q: string; w: number; h: number; then?: (p: Page) => Promise<void> }> = {
  list: { q: "scene=states", w: 1100, h: 700 },
  v2: { q: "scene=v2", w: 1120, h: 640, then: async (p) => p.locator(".row").first().click() },
  "pop-a": { q: "w=dl&mockState=a", w: 520, h: 388 },
  "pop-b": { q: "w=dl&mockState=b", w: 520, h: 388 },
  "pop-c": { q: "w=dl&mockState=c", w: 520, h: 388 },
  info: { q: "scene=info", w: 1100, h: 700 },
  batch: { q: "scene=batch", w: 1100, h: 700 },
  settings: { q: "scene=states", w: 1100, h: 700, then: async (p) => p.locator(".rail .nav").last().click() },
  "smart-folders": { q: "scene=sf", w: 1120, h: 700, then: async (p) => p.locator(".rail .nav").nth(3).click() },
  "smart-new": { q: "scene=sf", w: 1120, h: 700, then: async (p) => p.locator(".sfgrp button").nth(1).click() },
  onboarding1: { q: "scene=empty&onboarded=0", w: 1100, h: 700 },
  onboarding3: { q: "scene=empty&onboarded=0", w: 1100, h: 700, then: async (p) => { await p.locator(".btn-p").click(); await p.locator(".btn-p").click(); } },
  empty: { q: "scene=empty", w: 1100, h: 700 },
  update: { q: "scene=states&update=ready", w: 1100, h: 700 },
  compact: { q: "scene=states", w: 600, h: 600 },
  mini: { q: "scene=states", w: 380, h: 200 },
};

async function open(page: Page, q: string, w: number, h: number) {
  await page.setViewportSize({ width: w, height: h });
  await page.goto(`/?${q}`);
  await page.waitForSelector("#shell, #pop .ppad");
  await page.evaluate(() => document.fonts.ready);
  await page.waitForTimeout(700); // first tick + 400 ms Info arming
}

for (const [name, s] of Object.entries(SCREENS))
  for (const lang of ["km", "en"])
    for (const theme of ["dark", "light"])
      test(`${name} ${lang} ${theme}`, async ({ page, context }) => {
        test.slow(theme === "dark" || name.startsWith("set") || name.startsWith("smart")); // focus probe: two screenshots per Tab stop; settings and smart folders have many
        if (name === "smart-folders") test.setTimeout(15 * 60_000); // every type chip has its own remove button: dozens of Tab stops
        await open(page, `${s.q}&lang=${lang}&theme=${theme}`, s.w, s.h);
        if (s.then) {
          await s.then(page);
          await page.waitForTimeout(400);
        }
        await page.mouse.move(2, 2);
        await page.screenshot({ path: path.join(SHOTS, `${name}-${lang}-${theme}.png`) });
        const rules: string[] = await page.evaluate(P.rulesProbe);
        expect(rules, "rule 8: no border/outline/ring/glow").toEqual([]);
        const lay = await page.evaluate(P.layoutProbe);
        expect(lay.hClip, "horizontal clipping without a tooltip").toEqual([]);
        expect(lay.offscreen, "text offscreen").toEqual([]);
        const diff = await context.newPage();
        const v = await P.clipRun(page, diff);
        expect(v, "Khmer/Latin ink clipped").toEqual([]);
        if (lang === "km") {
          const f = await P.fontRun(page);
          expect(f.fonts, "bundled Khmer font in use").toContain("Kantumruy Pro");
        }
        const axe = await new AxeBuilder({ page }).analyze();
        const serious = axe.violations.filter((x) => x.impact === "serious" || x.impact === "critical");
        expect(serious.map((x) => `${x.id}: ${x.nodes.map((n) => n.target.join(" ")).slice(0, 3).join(" | ")}`), "axe serious/critical").toEqual([]);
        if (theme === "dark" && s.w >= 1100) {
          const focus = await P.focusRun(page, diff);
          const bad = focus.filter((f: { ok: string }) => f.ok.startsWith("FAIL"));
          expect(bad.map((f: { label: string; px3: number; need: number; ok: string }) => `${f.label} ${f.px3}/${f.need} ${f.ok}`), "keyboard focus visible by fill (D6)").toEqual([]);
        }
      });

test("X-01: 30 XSS file names render as text and never run", async ({ page }) => {
  await open(page, "scene=xss", 1280, 760);
  for (const r of await page.locator(".row").all()) await r.click();
  await page.locator(".row").first().click();
  await page.waitForTimeout(300);
  expect(await page.evaluate(() => (window as unknown as { __xss?: number }).__xss)).toBeUndefined();
  expect(await page.locator("#root img[src='x'], #root iframe, #root svg[onload], #root script").count()).toBe(0);
  await expect(page.locator(".row").first()).toContainText("<img src=x onerror=");
});

test("C-03: Enter right after Download Info opens never confirms; Start works after 400 ms", async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 700 });
  await page.goto("/?scene=info");
  await page.waitForSelector(".modal");
  await page.locator(".modal .btn-p").focus();
  await page.keyboard.press("Enter");
  const early = await page.evaluate(() => (window as unknown as { __calls: [string][] }).__calls.filter((c) => c[0] === "info_confirm").length);
  expect(early).toBe(0);
  await page.waitForTimeout(500);
  await page.locator(".modal .btn-p").click();
  const later = await page.evaluate(() => (window as unknown as { __calls: [string][] }).__calls.filter((c) => c[0] === "info_confirm").length);
  expect(later).toBe(1);
  await expect(page.locator(".modal")).toHaveCount(0);
  await expect(page.locator(".list")).toBeVisible();
});

test("C-03: five downloads at once = one dialog with five rows", async ({ page }) => {
  await open(page, "scene=batch", 1100, 700);
  await expect(page.locator(".modal")).toHaveCount(1);
  await expect(page.locator(".modal .batch .check")).toHaveCount(5);
});

// owner 2026-11-13: nothing may push the layout. Notices go to the fixed footer, dialogs hang from a fixed top,
// a dialog error has a reserved line; the list and the dialog title must not move.
test("a download can be removed from its right-click menu, and all completed ones at once (IDM Delete / Delete completed)", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  const done = await page.evaluate(() => document.querySelectorAll(".row .st.done").length);
  await page.locator(".row").nth(3).click({ button: "right" });
  await page.locator(".menu .mi", { hasText: /^Delete$/ }).click();
  await expect.poll(async () => (await calls(page, "job_remove")).length).toBe(1);
  await tasks(page, 5);
  // Delete completed: one query selection of the Finished view, batched in SQL (docs/v2/scale.md)
  await expect.poll(async () => (await calls(page, "bulk")).length).toBe(1);
  expect((await calls(page, "bulk"))[0]).toMatchObject({ action: "remove", sel: { k: "all", lq: { view: "done", q: null }, except: [] } });
  expect(done).toBeGreaterThan(0);
});

test("no layout shift: a dialog error and an update notice move nothing", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await page.locator(".top .btn-p").click();
  const title = page.locator(".modal h2");
  const btn = page.locator(".modal .btn-p");
  const before = [await title.boundingBox(), await btn.boundingBox()];
  await page.locator(".modal input").fill("gopher://x");
  await page.keyboard.press("Enter");
  await expect(page.locator(".modal .err-line")).toContainText("valid link");
  expect([await title.boundingBox(), await btn.boundingBox()]).toEqual(before);
  await open(page, "scene=states&lang=en&update=ready", 1100, 700);
  const list = await page.locator(".list").boundingBox();
  await open(page, "scene=states&lang=en", 1100, 700);
  expect(await page.locator(".list").boundingBox()).toEqual(list);
});

test("a YouTube page link added by hand opens the quality list instead of downloading the HTML page", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await page.locator(".top .btn-p").click();
  await page.locator(".modal input").fill("https://www.youtube.com/watch?v=abc");
  await page.keyboard.press("Enter");
  await expect(page.locator(".modal h2")).toHaveText("Add video");
  await expect.poll(async () => (await calls(page, "media_probe")).length).toBe(1);
  expect(await calls(page, "add_url")).toHaveLength(0);
});

test("settings is one dialog: Esc closes it, the section rows switch inside a fixed box", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await mainNav(page).last().click();
  const box = await page.locator(".setdlg").boundingBox();
  await page.locator(".setnav .nav").nth(1).click();
  await expect(page.locator(".sethead h2")).toHaveText("Downloads");
  expect(await page.locator(".setdlg").boundingBox()).toEqual(box);
  await page.keyboard.press("Escape");
  await expect(page.locator(".setdlg")).toHaveCount(0);
  await expect(page.locator("#shell")).not.toHaveAttribute("inert", "");
});

test("Install extension without a store item: the row names the page to paste and the steps", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await mainNav(page).last().click();
  await page.locator(".setnav .nav", { hasText: "Browsers" }).click();
  const edge = page.locator(".opt", { hasText: "Edge" });
  await edge.getByRole("button", { name: "Install extension" }).click();
  await expect(edge.locator("small")).toContainText("edge://extensions");
  await expect(edge.locator("small")).toContainText("Developer mode");
  await expect(page.locator(".opt", { hasText: "Firefox" }).locator("small")).toHaveCount(0);
});

test("X-05: keyboard list: arrows select, Delete removes, Ctrl+N opens Add", async ({ page }) => {
  await open(page, "scene=states", 1100, 700);
  await page.locator(".row").first().focus();
  await page.keyboard.press("ArrowDown");
  await expect(page.locator(".row.is-selected")).toHaveCount(1);
  await expect(page.locator(".row").nth(1)).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Delete");
  const del = await page.evaluate(() => (window as unknown as { __calls: [string][] }).__calls.filter((c) => c[0] === "job_remove").length);
  expect(del).toBe(1);
  await page.keyboard.press("Control+n");
  await expect(page.locator(".modal")).toHaveCount(1);
});

test("D-03 / P1 #20: 10 000 rows stay virtual and search answers fast", async ({ page }) => {
  await open(page, "scene=big", 1100, 700);
  expect(await page.locator(".row").count()).toBeLessThan(60);
  const t0 = Date.now();
  await page.locator(".search input").fill("គណិតវិទ្យា");
  await expect(page.locator(".foot")).toContainText("104");
  expect(Date.now() - t0).toBeLessThan(1000);
});

// X-03/X-04 + exit.md R4/R5: Windows scaling 125/150 % (deviceScaleFactor) and high contrast (forced-colors)
for (const name of ["list", "info", "settings", "onboarding1"])
  for (const dpr of [1.25, 1.5, 2])
    for (const lang of ["km", "en"])
      test(`dpi ${dpr * 100}% ${name} ${lang}`, async ({ browser }) => {
        const s = SCREENS[name];
        const ctx = await browser.newContext({ viewport: { width: s.w, height: s.h }, deviceScaleFactor: dpr, reducedMotion: "reduce", baseURL: test.info().project.use.baseURL });
        const page = await ctx.newPage();
        await open(page, `${s.q}&lang=${lang}&theme=dark`, s.w, s.h);
        if (s.then) {
          await s.then(page);
          await page.waitForTimeout(400);
        }
        await page.mouse.move(2, 2);
        if (lang === "km") await page.screenshot({ path: path.join(SHOTS, `dpi${dpr * 100}-${name}-${lang}.png`) });
        expect(await page.evaluate(P.rulesProbe), "rule 8").toEqual([]);
        const lay = await page.evaluate(P.layoutProbe);
        expect([...lay.hClip, ...lay.offscreen], "layout at this scale").toEqual([]);
        expect(await P.clipRun(page, await ctx.newPage()), "Khmer/Latin ink clipped at this scale").toEqual([]);
        await ctx.close();
      });

for (const name of ["list", "info", "settings"])
  for (const lang of ["km", "en"])
    test(`high contrast ${name} ${lang}`, async ({ page, context }) => {
      const s = SCREENS[name];
      await page.emulateMedia({ forcedColors: "active" });
      await open(page, `${s.q}&lang=${lang}&theme=dark`, s.w, s.h);
      if (s.then) {
        await s.then(page);
        await page.waitForTimeout(400);
      }
      await page.mouse.move(2, 2);
      if (lang === "en") await page.screenshot({ path: path.join(SHOTS, `hc-${name}-${lang}.png`) });
      expect(await page.evaluate(P.rulesProbe, true), "rule 8 (system borders allowed in HC only, owner Q1)").toEqual([]);
      const focus = await P.focusRun(page, await context.newPage());
      const bad = focus.filter((f: { ok: string }) => f.ok.startsWith("FAIL"));
      expect(bad.map((f: { label: string; ok: string }) => `${f.label} ${f.ok}`), "focus visible in high contrast").toEqual([]);
    });

// ---------- G7: queues + scheduler, Tasks (batch, import, export, video, drop target), refresh address, settings ----------
// Same probes as above on every new screen (km/en x dark/light); Khmer screenshots go to docs/evidence/g7-shots.
const G7SHOTS = path.join("docs", "evidence", "g7-shots");
fs.mkdirSync(G7SHOTS, { recursive: true });
const mainNav = (p: Page) => p.locator(".body > nav.rail > .nav");
const queueNav = (p: Page) => p.locator(".rail .qnav .nav").first();
/** right-click a row and choose an item from its More submenu */
const moreItem = async (p: Page, row: number, item: RegExp | string) => {
  await p.locator(".row").nth(row).click({ button: "right" });
  await p.locator(".menu .mi[aria-haspopup]").click();
  await p.locator(".menu .mi", { hasText: item }).click();
};
const tasks = async (p: Page, i: number) => {
  await p.locator(".top .tb[aria-haspopup]").last().click();
  await p.locator(".menu .mi").nth(i).click();
};
const setSec = (i: number, more?: (p: Page) => Promise<void>) => async (p: Page) => {
  await mainNav(p).last().click();
  await p.locator(".setnav .nav").nth(i).click();
  if (more) await more(p);
};
// Settings pages: 0 General, 1 Downloads, 2 Browsers, 3 Network, 4 About; Queues opens from Downloads
const adv = async (p: Page) => p.locator(".sbody button[aria-expanded]", { hasText: /Advanced|កម្រិតខ្ពស់/ }).last().click();
const setQueues = (more?: (p: Page) => Promise<void>) => setSec(1, async (p) => {
  await p.locator("#set-downloads .opt").last().locator("button").click();
  if (more) await more(p);
});
const calls = (p: Page, cmd: string) =>
  p.evaluate((c) => ((window as unknown as { __calls?: [string, Record<string, unknown>][] }).__calls ?? []).filter((x) => x[0] === c).map((x) => x[1]), cmd);

const G7: Record<string, { q: string; w: number; h: number; then?: (p: Page) => Promise<void> }> = {
  queues: { q: "scene=states", w: 1280, h: 760, then: async (p) => queueNav(p).click() },
  rowmenu: { q: "scene=states", w: 1100, h: 700, then: async (p) => p.locator(".row").nth(6).click({ button: "right" }) },
  tasks: { q: "scene=states", w: 1100, h: 700, then: async (p) => p.locator(".top .tb[aria-haspopup]").last().click() },
  rowmore: { q: "scene=states", w: 1100, h: 700, then: async (p) => { await p.locator(".row").nth(10).click({ button: "right" }); await p.locator(".menu .mi[aria-haspopup]").click(); } },
  batch: {
    q: "scene=states", w: 1100, h: 700,
    then: async (p) => {
      await tasks(p, 0);
      await p.locator(".modal input").nth(0).fill("https://cdn.example.org/photos/img-*.jpg");
      await p.locator(".modal input").nth(2).fill("20000");
      await p.locator(".modal input").nth(3).fill("5");
      await p.waitForSelector(".modal .check");
    },
  },
  import: { q: "scene=states", w: 1100, h: 700, then: async (p) => tasks(p, 2) },
  refresh: {
    q: "scene=states", w: 1100, h: 700,
    then: async (p) => {
      await moreItem(p, 10, /Refresh download address|យកអាសយដ្ឋានទាញយកថ្មី/);
      await p.waitForSelector(".modal .btn-p", { timeout: 5000 });
    },
  },
  video: {
    q: "scene=states", w: 1100, h: 700,
    then: async (p) => {
      await tasks(p, 1);
      await p.locator(".modal input").fill("https://video.example.org/watch?v=abc");
      await p.locator(".modal .fld-row .btn").click();
      await p.waitForSelector(".modal [role=radio]");
    },
  },
  countdown: { q: "scene=states&countdown=1", w: 1100, h: 700, then: async (p) => void (await p.waitForSelector(".cd")) },
  "set-network-adv": { q: "scene=states", w: 1100, h: 700, then: setSec(3, adv) },
  "set-downloads-adv": { q: "scene=states", w: 1100, h: 700, then: setSec(1, adv) },
  "set-browsers-adv": { q: "scene=states", w: 1100, h: 700, then: setSec(2, adv) },
  "set-downloads": { q: "scene=states", w: 1100, h: 700, then: setSec(1) },
  "set-queues": { q: "scene=states", w: 1100, h: 700, then: setQueues() },
  "set-queues-adv": { q: "scene=states", w: 1100, h: 700, then: setQueues(adv) },
  "set-queue-files": { q: "scene=states", w: 1100, h: 700, then: setQueues(async (p) => p.locator(".sbody .tabs .tab").nth(1).click()) },
  "set-proxy": {
    q: "scene=states", w: 1100, h: 700,
    then: setSec(3, async (p) => {
      await p.locator(".sbody .tabs").first().locator(".tab").nth(2).click();
      await p.locator(".sbody .tabs").nth(1).locator(".tab").nth(1).click();
    }),
  },
  "set-sounds": { q: "scene=states", w: 1100, h: 700, then: setSec(0) },
  "set-video": { q: "scene=states&comp=0", w: 1100, h: 700, then: setSec(2) },
  "set-about": { q: "scene=states", w: 1100, h: 700, then: async (p) => { await mainNav(p).last().click(); await p.locator(".setnav .nav").last().click(); } },
};

test("G8 §21 M1: About shows the voluntary support block and loads nothing from the network", async ({ page }) => {
  const outside: string[] = [];
  const origin = test.info().project.use.baseURL + "/";
  page.on("request", (r) => { if (!r.url().startsWith(origin) && !r.url().startsWith("data:")) outside.push(r.url()); });
  await open(page, "scene=states&lang=en&theme=dark", 1100, 700);
  await mainNav(page).last().click();
  await page.locator(".setnav .nav").last().click();
  await expect(page.getByText("Support GDM")).toBeVisible();
  await expect(page.getByText(/unlocks no feature/)).toBeVisible();
  await expect(page.locator("img[alt=KHQR]")).toBeVisible();
  expect(outside).toEqual([]);
});

for (const [name, s] of Object.entries(G7))
  for (const lang of ["km", "en"])
    for (const theme of ["dark", "light"])
      test(`g7 ${name} ${lang} ${theme}`, async ({ page, context }) => {
        test.slow(theme === "dark" || name.startsWith("set") || name.startsWith("smart")); // focus probe: two screenshots per Tab stop; settings and smart folders have many
        if (name === "smart-folders") test.setTimeout(15 * 60_000); // every type chip has its own remove button: dozens of Tab stops
        await open(page, `${s.q}&lang=${lang}&theme=${theme}`, s.w, s.h);
        if (s.then) await s.then(page);
        await page.waitForTimeout(400);
        await page.mouse.move(2, 2);
        if (lang === "km") await page.screenshot({ path: path.join(G7SHOTS, `${name}-km-${theme}.png`) });
        expect(await page.evaluate(P.rulesProbe), "rule 8: no border/outline/ring/glow").toEqual([]);
        const lay = await page.evaluate(P.layoutProbe);
        expect(lay.hClip, "horizontal clipping without a tooltip").toEqual([]);
        expect(lay.offscreen, "text offscreen").toEqual([]);
        const diff = await context.newPage();
        expect(await P.clipRun(page, diff), "Khmer/Latin ink clipped").toEqual([]);
        if (lang === "km") expect((await P.fontRun(page)).fonts, "bundled Khmer font in use").toContain("Kantumruy Pro");
        const axe = await new AxeBuilder({ page }).analyze();
        const serious = axe.violations.filter((x) => x.impact === "serious" || x.impact === "critical");
        expect(serious.map((x) => `${x.id}: ${x.nodes.map((n) => n.target.join(" ")).slice(0, 3).join(" | ")}`), "axe serious/critical").toEqual([]);
        if (theme === "dark") {
          const focus = await P.focusRun(page, diff);
          const bad = focus.filter((f: { ok: string }) => f.ok.startsWith("FAIL"));
          expect(bad.map((f: { label: string; px3: number; need: number; ok: string }) => `${f.label} ${f.px3}/${f.need} ${f.ok}`), "keyboard focus visible by fill (D6)").toEqual([]);
        }
      });

test("G7 batch: more than 10 000 needs the confirmation (I-04)", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await tasks(page, 0);
  await page.locator(".modal input").nth(0).fill("https://cdn.example.org/img-*.jpg");
  await page.locator(".modal input").nth(2).fill("20000");
  await expect(page.locator(".modal .lab")).toContainText("20,000");
  const add = page.locator(".modal .btn-p");
  await expect(add).toHaveAttribute("aria-disabled", "true");
  await add.click({ force: true });
  expect(await calls(page, "batch_add")).toHaveLength(0);
  await page.locator(".modal .check").click();
  await expect(add).toHaveAttribute("aria-disabled", "false");
  await add.click();
  await expect(page.locator(".modal")).toHaveCount(0);
  const c = await calls(page, "batch_add");
  expect(c).toHaveLength(1);
  expect(c[0]).toMatchObject({ confirmed: true, queue: "main", b: { pattern: "https://cdn.example.org/img-*.jpg", from: "1", to: "20000" } });
});

test("G7 batch: a pattern without * is refused with a message", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await tasks(page, 0);
  await page.locator(".modal input").nth(0).fill("https://cdn.example.org/img.jpg");
  await expect(page.locator(".modal .err-line")).toContainText("exactly one *");
});

test("G7 refresh address: Start over is the default button, Resume disabled when not strong", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await moreItem(page, 10, "Refresh download address");
  expect(await calls(page, "refresh_start")).not.toHaveLength(0);
  await expect(page.locator(".modal .btn-p")).toHaveText("Start over", { timeout: 5000 });
  await expect(page.locator(".modal .btn-p")).toBeFocused();
  await expect(page.locator(".modal button", { hasText: /^Resume$/ })).toBeDisabled();
  await expect(page.locator(".modal button", { hasText: "Continue (risk)" })).toBeVisible();
  await expect(page.locator(".modal")).toContainText("not verified");
  await page.keyboard.press("Enter");
  await expect(page.locator(".modal")).toHaveCount(0);
  expect(await calls(page, "refresh_decide")).toEqual([{ id: expect.any(String), choice: "restart" }]);
});

test("G7 refresh address: a web page instead of the file says login needed", async ({ page }) => {
  await open(page, "scene=states&lang=en&refresh=html", 1100, 700);
  await moreItem(page, 10, "Refresh download address");
  await expect(page.locator(".modal .err-t")).toContainText("login needed", { timeout: 5000 });
  await expect(page.locator(".modal button", { hasText: "Start over" })).toHaveCount(0);
});

test("G7 countdown banner: Cancel calls queue_cancel_action", async ({ page }) => {
  await open(page, "scene=states&lang=en&countdown=1", 1100, 700);
  await expect(page.locator(".cd")).toContainText(/Shutting down in \d+ s/);
  await page.waitForTimeout(2500);
  await expect(page.locator(".cd")).toBeVisible(); // it stays for as long as the backend counts
  await page.locator(".cd button").click();
  await expect(page.locator(".cd")).toHaveCount(0);
  expect(await calls(page, "queue_cancel_action")).toEqual([{ id: "main" }]);
});

test("countdown: the first-run steps show it too, with a Cancel that can be pressed", async ({ page }) => {
  await open(page, "scene=empty&onboarded=0&lang=en&countdown=job", 1100, 700);
  await expect(page.locator(".ob .card").first()).toBeVisible();
  await page.locator(".cd button").click();
  await expect(page.locator(".cd")).toHaveCount(0);
  expect(await calls(page, "queue_cancel_action")).toEqual([{ id: "job" }]);
});

test("countdown: it takes no focus, and Esc cancels it", async ({ page }) => {
  await open(page, "scene=states&lang=en&countdown=1", 1100, 700);
  await expect(page.locator(".cd")).toBeVisible();
  expect(await page.evaluate(() => !!document.activeElement?.closest(".cd"))).toBe(false);
  await page.keyboard.press("Escape");
  await expect(page.locator(".cd")).toHaveCount(0);
  expect(await calls(page, "queue_cancel_action")).toEqual([{ id: "main" }]);
});

test("G7 video: DRM is refused with a clear message; a page with formats lists the qualities", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await tasks(page, 1);
  await page.locator(".modal input").fill("https://video.example.org/drm/movie");
  await page.keyboard.press("Enter");
  await expect(page.locator(".modal .err-line")).toContainText("protected (DRM)");
  await page.locator(".modal input").fill("https://video.example.org/watch?v=abc");
  await page.keyboard.press("Enter");
  await expect(page.locator(".modal [role=radio]")).toHaveCount(4);
  await page.locator(".modal [role=radio]").nth(1).click();
  await page.locator(".modal .btn-p").click();
  expect(await calls(page, "media_start")).toEqual([{ token: "t-1", choice: 1 }]);
});

test("video subtitles (IDM parity): none by default, the app's language first, one goes into a video file, never an audio one", async ({ page }) => {
  await open(page, "scene=states&lang=km", 1100, 700);
  await tasks(page, 1);
  await page.locator(".modal input").fill("https://video.example.org/watch?v=abc");
  await page.keyboard.press("Enter");
  await expect(page.locator(".modal [role=radio]")).toHaveCount(4);
  // the quality says its container once, and an audio-only choice in the UI's own language (the engine sends
  // "audio", never English text)
  await expect(page.locator(".modal [role=radio] .clip1")).toHaveText(["1080p · mp4", "720p · mp4", "480p · webm", "សំឡេងតែប៉ុណ្ណោះ · m4a"]);
  const sel = page.locator(".modal select");
  await expect(sel).toHaveValue("-1");
  // Khmer UI: the Khmer track is listed first, machine captions are marked
  await expect(sel.locator("option")).toHaveText(["គ្មានអក្សររត់", "ខ្មែរ", "English", "Japanese (Original) (ស្វ័យប្រវត្តិ)"]);
  await sel.selectOption({ label: "ខ្មែរ" });
  await page.locator(".modal .btn-p").click();
  expect(await calls(page, "media_start")).toEqual([{ token: "t-1", choice: 0, sub: 1 }]);
});

test("video subtitles: an audio-only choice turns the list off and sends none; a page without subtitles shows no list", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await tasks(page, 1);
  await page.locator(".modal input").fill("https://video.example.org/watch?v=abc");
  await page.keyboard.press("Enter");
  const sel = page.locator(".modal select");
  await sel.selectOption({ label: "English" });
  await page.locator(".modal [role=radio]").nth(3).click(); // Audio · m4a
  await expect(sel).toBeDisabled();
  await expect(sel).toHaveValue("-1");
  await page.locator(".modal .btn-p").click();
  expect(await calls(page, "media_start")).toEqual([{ token: "t-1", choice: 3 }]);
  await open(page, "scene=states&lang=en&nosubs=1", 1100, 700);
  await tasks(page, 1);
  await page.locator(".modal input").fill("https://video.example.org/watch?v=abc");
  await page.keyboard.press("Enter");
  await expect(page.locator(".modal [role=radio]")).toHaveCount(4);
  await expect(page.locator(".modal select")).toHaveCount(0);
});

test("G7 video: components missing => D10 notice, install, then probe again", async ({ page }) => {
  await open(page, "scene=states&lang=en&comp=0", 1100, 700);
  await tasks(page, 1);
  await page.locator(".modal input").fill("https://video.example.org/watch?v=abc");
  await page.keyboard.press("Enter");
  // the helpers set themselves up (no click); the D10 notice is checked on Settings > Video (g7 set-video)
  await expect(page.locator(".modal [role=radio]")).toHaveCount(4, { timeout: 5000 });
  expect(await calls(page, "components_install")).toHaveLength(1);
});

test("G7 import: a preview comes first, nothing is added before Add (I-03)", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await tasks(page, 2);
  await expect(page.locator(".modal")).toContainText("3 downloads found");
  await expect(page.locator(".modal .imp-row")).toHaveCount(3);
  expect(await calls(page, "import_commit")).toHaveLength(0);
  await page.locator(".modal .btn-p").click();
  await expect(page.locator(".modal")).toHaveCount(0);
  expect(await calls(page, "import_commit")).toEqual([{ queue: null, restoreSettings: false }]);
});

test("G7 export: the saved file name is shown", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await tasks(page, 3);
  await expect(page.locator(".toast")).toContainText("gdm-export.json");
});

test("G7 Download later puts the file in the chosen queue", async ({ page }) => {
  await open(page, "scene=info&lang=en", 1100, 700);
  await page.locator(".modal select").nth(1).selectOption("q-1");
  await page.locator(".modal .btn-s", { hasText: "Download later" }).click();
  await expect(page.locator(".modal")).toHaveCount(0);
  await expect.poll(async () => (await calls(page, "queue_put")).length).toBe(1);
  const c = await calls(page, "info_confirm");
  expect(c[0]).toMatchObject({ later: true });
  expect(await calls(page, "queue_put")).toEqual([{ ids: [c[0].id], queue: "q-1" }]);
});

test("G7 queue: the queue node lists files in order, the context menu removes, reorder re-puts", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1280, 760);
  await queueNav(page).click();
  await expect(page.locator(".row")).toHaveCount(3);
  await expect(page.locator(".row").first()).toContainText("dataset-2026-q3.zip");
  await moreItem(page, 0, "Remove from queue");
  await expect(page.locator(".row")).toHaveCount(2);
  await setQueues(async (p) => p.locator(".sbody .tabs .tab").nth(1).click())(page);
  await expect(page.locator(".sbody .hl-row")).toHaveCount(2);
  await page.locator(".sbody .hl-row").first().locator("button").nth(1).click();
  await expect(page.locator(".sbody .hl-row").first()).toContainText("report-q3.pdf");
  const put = await calls(page, "queue_put");
  expect(put.slice(-2).map((x) => x.queue)).toEqual([null, "main"]);
});

test("G7 scheduler: Tasks > Scheduler opens queue settings; new queue; program only via the native picker", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await tasks(page, 4);
  await expect(page.locator(".sethead h2")).toHaveText("Queues and scheduler");
  await adv(page);
  await page.locator(".sbody button", { hasText: "Choose program" }).click();
  await expect.poll(async () => (await calls(page, "hook_set")).length).toBe(1);
  expect((await calls(page, "hook_set"))[0]).toMatchObject({ queue: "main", pick: true, clear: false });
  await page.locator(".sbody button", { hasText: "New queue" }).click();
  await page.locator(".sbody .col-opt input").first().fill("Night");
  await page.locator(".sbody button", { hasText: "Create" }).click();
  await expect(page.locator(".sbody select").first()).toHaveValue("q-2");
  const set = await calls(page, "settings_set");
  const qs = (set[set.length - 1].patch as { queues: { id: string; name: string }[] }).queues;
  expect(qs.map((q) => q.id)).toEqual(["main", "sync", "q-1", "q-2"]);
  expect(qs[3].name).toBe("Night");
});

test("virus scanner parameters (IDM Command line parameters): set after choosing the program, one per line", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await setSec(1, adv)(page);
  const row = page.locator(".opt", { hasText: "Scan each finished file" });
  await expect(page.locator(".sbody textarea")).toHaveCount(0);
  await row.locator("button", { hasText: "Choose program" }).click();
  const box = page.locator(".sbody textarea");
  await expect(box).toHaveValue("{file}");
  await box.fill("-Scan\n-ScanType\n3\n-File\n{file}");
  await box.blur();
  await expect.poll(async () => (await calls(page, "hook_set")).at(-1)).toMatchObject({ queue: "scan", pick: false, args: ["-Scan", "-ScanType", "3", "-File", "{file}"] });
});

test("queue right-click (IDM queue menu): Edit queue opens Settings > Queues on that queue", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await page.locator(".rail button", { hasText: "មេរៀនយប់" }).click({ button: "right" });
  await page.locator(".menu .mi", { hasText: "Edit queue…" }).click();
  await expect(page.locator(".sethead h2")).toHaveText("Queues and scheduler");
  await expect(page.locator(".sbody select").first()).toHaveValue("q-1");
});

test("G7 site login: the password is sent once and never kept in the form", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await setSec(3)(page);
  await page.locator(".sbody input").nth(0).fill("https://dl.example.com/members/");
  await page.locator(".sbody input").nth(1).fill("me");
  await page.locator(".sbody input[type=password]").fill("s3cret");
  await page.locator(".sbody button", { hasText: "Save login" }).click();
  await expect(page.locator(".sbody .hl-row")).toHaveCount(2);
  await expect(page.locator(".sbody input[type=password]")).toHaveValue("");
  expect(await calls(page, "login_set")).toEqual([{ prefix: "https://dl.example.com/members/", user: "me", password: "s3cret" }]);
});

test("site login: Edit fills the address and user; saving the same address replaces the login (IDM Edit)", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await setSec(3)(page);
  const row = page.locator(".sbody .hl-row").first();
  const prefix = (await row.locator(".mono").innerText()).trim();
  await row.locator("button", { hasText: "Edit" }).click();
  await expect(page.locator(".sbody input").nth(0)).toHaveValue(prefix);
  await expect(page.locator("#lg-pass")).toBeFocused();
  await expect(page.locator(".sbody .t b", { hasText: "Change login" })).toHaveCount(1);
  await page.locator("#lg-pass").fill("n3w");
  await page.locator(".sbody button", { hasText: "Save login" }).click();
  await expect.poll(async () => (await calls(page, "login_set")).length).toBe(1);
  expect((await calls(page, "login_set"))[0]).toMatchObject({ prefix, password: "n3w" });
  await expect(page.locator(".sbody .hl-row")).toHaveCount(1);
});

test("Windows login (IDM parity, NTLM / Negotiate): given per server only by the row's button, and taken back in Settings", async ({ page }) => {
  await open(page, "scene=ftp&lang=en", 1100, 700);
  const row = page.locator(".row", { hasText: "quarterly-figures.xlsx" });
  await expect(row).toContainText("This server asks for your Windows login");
  await row.getByRole("button", { name: "Use my Windows login" }).click();
  expect(await calls(page, "windows_login_allow")).toEqual([{ id: expect.any(String) }]);
  await expect(row).not.toContainText("asks for your Windows login");
  await setSec(3)(page);
  const host = page.locator(".sbody .hl-row", { hasText: "http://share.corp.example" });
  await expect(page.locator(".sbody .t b", { hasText: "Servers that get your Windows login" })).toBeVisible();
  await host.getByRole("button", { name: "Stop giving http://share.corp.example your Windows login" }).click();
  await expect(host).toHaveCount(0);
  expect(await calls(page, "windows_login_forget")).toEqual([{ host: "http://share.corp.example" }]);
});

test("G7 P1 #21: several links dropped on the main window each go to add_url", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await page.evaluate(() => {
    const dt = new DataTransfer();
    dt.setData("text/uri-list", "# comment\r\nhttps://a.example.org/1.zip\r\nhttps://a.example.org/2.zip\r\njavascript:alert(1)");
    document.querySelector(".main")!.dispatchEvent(new DragEvent("drop", { dataTransfer: dt, bubbles: true, cancelable: true }));
  });
  await expect.poll(async () => (await calls(page, "add_url")).map((c) => c.url)).toEqual(["https://a.example.org/1.zip", "https://a.example.org/2.zip"]);
});

test("G7 P1 #27: a column header sorts, and the sort is saved in settings.columns (v2: the six columns are always shown)", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await expect(page.locator(".cols .colh")).toHaveText(["Name", "Size", "Progress", "Speed", "Time left", "Added"]);
  await page.locator(".cols .colh", { hasText: "Size" }).click();
  await expect(page.locator(".cols [aria-sort=ascending]")).toHaveCount(1);
  const set = await calls(page, "settings_set");
  expect((set[set.length - 1].patch as { columns: string[] }).columns).toEqual(["sort:size:asc"]);
  await expect(page.locator(".row").first()).toContainText("backup-nas.7z"); // unknown size first
});

test("G7 P1 #19/#26: remember a folder for the category; change the address of a stopped download", async ({ page }) => {
  await open(page, "scene=info&lang=en", 1100, 700);
  await page.locator(".modal button", { hasText: "Remember a folder for" }).click();
  await expect(page.locator(".modal .url").first()).toHaveText("D:\\Lectures");
  expect(await calls(page, "category_pick_dir")).toEqual([{ id: expect.any(String), clear: false }]);
  await page.locator(".modal .btn-g", { hasText: "Cancel" }).click();
  await moreItem(page, 10, "Change address");
  // the menu item's "…" (a dialog follows) is not part of the dialog's own title
  await expect(page.locator(".modal h2")).toHaveText("Change address");
  await page.locator(".modal input").fill("https://dl.example.org/new/report-q3.pdf");
  await page.locator(".modal .btn-p").click();
  await expect(page.locator(".modal")).toHaveCount(0);
  expect(await calls(page, "job_set_url")).toEqual([{ id: expect.any(String), url: "https://dl.example.org/new/report-q3.pdf" }]);
});

test("G7 copied video link: a toast asks first, Choose quality opens the quality list, nothing starts by itself", async ({ page }) => {
  await open(page, "scene=states&lang=en&videolink=1", 1100, 700);
  await expect(page.locator(".toast")).toContainText("Download this video?");
  expect(await calls(page, "media_probe")).toHaveLength(0);
  await page.locator(".toast button", { hasText: "Choose quality" }).click();
  await expect(page.locator(".modal [role=radio]")).toHaveCount(4);
  expect(await calls(page, "media_probe")).toEqual([{ url: "https://video.example.org/watch?v=abc" }]);
  expect(await calls(page, "media_start")).toHaveLength(0);
});

test("Download video pressed in the browser: the quality list opens at once and looks it up, nothing starts by itself", async ({ page }) => {
  await open(page, "scene=states&lang=en&videoask=2", 1100, 700);
  await expect(page.locator(".modal [role=radio]")).toHaveCount(4);
  // W-02: the look-up that ran by itself is marked auto (no private-network exemption); the user's own Find is not
  expect(await calls(page, "media_probe")).toEqual([{ url: "https://video.example.org/watch?v=abc", auto: true }]);
  expect(await calls(page, "media_start")).toHaveLength(0);
  await expect(page.locator(".toast")).toHaveCount(0);
  await page.locator(".modal input").press("Enter");
  await expect.poll(() => calls(page, "media_probe")).toHaveLength(2);
  expect((await calls(page, "media_probe"))[1]).toEqual({ url: "https://video.example.org/watch?v=abc" });
});

test("Download video pressed while a dialog is open: that dialog stays, the ask waits in a toast", async ({ page }) => {
  await open(page, "scene=info&lang=en&videoask=4", 1100, 700);
  await expect(page.locator(".toast")).toContainText("Download this video?");
  expect(await calls(page, "media_probe")).toHaveLength(0);
  await expect(page.locator(".modal")).toHaveCount(1); // Download Info, not covered
  // W-02: the page still came from the browser: its look-up from this toast stays auto (no private exemption)
  await page.keyboard.press("Escape");
  await expect(page.locator(".modal")).toHaveCount(0);
  await page.locator(".toast button", { hasText: "Choose quality" }).click();
  await expect(page.locator(".modal [role=radio]")).toHaveCount(4);
  expect(await calls(page, "media_probe")).toEqual([{ url: "https://video.example.org/watch?v=abc", auto: true }]);
});

test("Download video pressed in a private window: its look-up says so, at once and from the toast", async ({ page }) => {
  const want = [{ url: "https://video.example.org/watch?v=abc", auto: true, private: true }];
  await open(page, "scene=states&lang=en&videoask=2&priv=1", 1100, 700);
  await expect(page.locator(".modal [role=radio]")).toHaveCount(4);
  expect(await calls(page, "media_probe")).toEqual(want);
  await open(page, "scene=info&lang=en&videoask=4&priv=1", 1100, 700);
  await expect(page.locator(".toast")).toContainText("https://video.example.org/watch?v=abc");
  await expect(page.locator(".toast")).not.toContainText("private:");
  await page.keyboard.press("Escape");
  await page.locator(".toast button", { hasText: "Choose quality" }).click();
  await expect.poll(() => calls(page, "media_probe")).toEqual(want);
});

test("main title bar shows the version like About (owner 2026-12-23)", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  const v = JSON.parse(fs.readFileSync("package.json", "utf8")).version;
  await expect(page.locator(".hdr b")).toHaveText(`Galaxy Download Manager ${v}`);
});

// ---------- v2: the download window (?w=dl, Popup.tsx) and the dense main list ----------
test("v2 window A: Change picks a folder for this job, Download confirms with it and the window becomes B", async ({ page }) => {
  await open(page, "w=dl&mockState=a&lang=en", 520, 388);
  await expect(page.locator(".hdr b")).toHaveText("Download file");
  // asks first (2e40323): nothing downloads while the window asks; the link and the note fill the window (IDM's
  // Download File Info), and the content fits 520x388 with the buttons on the bottom edge
  await expect(page.locator(".plive")).toHaveCount(0);
  await expect(page.locator(".fld.pinl")).toHaveCount(2);
  expect(await page.evaluate(() => document.querySelector(".ppad")!.scrollHeight <= document.querySelector(".ppad")!.clientHeight)).toBe(true);
  await page.getByRole("radio", { name: "Choose folder" }).click();
  await expect(page.locator(".pfield .grow .mono")).toHaveText("D:\\Setup");
  await page.locator(".pacts .btn-p").click();
  await expect.poll(async () => calls(page, "info_confirm")).toEqual([{ id: expect.any(String), name: "vscode-setup-x64-1.96.2.exe", category: "programs", later: false, dir: "D:\\Setup", remember: false }]);
  await expect(page.locator(".pbig")).toBeVisible();
  expect(await calls(page, "popup_close")).toHaveLength(0);
});

for (const lang of ["en", "km"])
  test(`v2 window A (${lang}): IDM "Remember last save path": the chosen folder can become the smart folder's own`, async ({ page }) => {
    await open(page, `w=dl&mockState=a&lang=${lang}`, 520, 388);
    const keep = page.locator(".pfield .check");
    await page.getByRole("radio", { name: lang === "en" ? "Choose folder" : "ជ្រើសថតខ្លួនឯង" }).click();
    await expect(page.locator(".pfield .grow .mono")).toHaveText("D:\\Setup");
    await expect(keep).toHaveCount(1);
    await keep.click();
    // like the smart folder's explanation (U11), the user's own choice may make the window taller: never wider, at most 40 px
    const [w, h] = (await page.evaluate(() => document.documentElement.dataset.fit!)).split("x").map(Number);
    expect(w).toBe(520);
    expect(h).toBeLessThanOrEqual(388 + 40);
    await page.setViewportSize({ width: w, height: h });
    const lay = await page.evaluate(P.layoutProbe);
    expect(lay.hClip).toEqual([]);
    expect(lay.offscreen).toEqual([]);
    expect(await page.evaluate(P.rulesProbe)).toEqual([]);
    await page.locator(".pacts .btn-p").click();
    await expect.poll(async () => calls(page, "info_confirm")).toEqual([expect.objectContaining({ dir: "D:\\Setup", remember: true, category: lang === "en" ? "programs" : "documents" })]);
  });

for (const lang of ["en", "km"])
  test(`v2 window A (${lang}): IDM "Preview" of a zip lists its files on request; nothing is asked before the press`, async ({ page }) => {
    await open(page, `w=dl&mockState=az&lang=${lang}`, 520, 388);
    await page.locator(".pmore").click();
    expect(await calls(page, "zip_list")).toEqual([]);
    await page.locator(".btn-s").filter({ hasText: lang === "en" ? "Preview contents" : "មើលឯកសារក្នុង zip" }).click();
    await expect(page.locator(".zipl li")).toHaveCount(4);
    await expect(page.locator(".zipl li").first()).toContainText("KantumruyPro-Regular.ttf");
    const [w, h] = (await page.evaluate(() => document.documentElement.dataset.fit!)).split("x").map(Number);
    expect(w).toBe(520);
    await page.setViewportSize({ width: w, height: h });
    const lay = await page.evaluate(P.layoutProbe);
    expect(lay.hClip).toEqual([]);
    expect(lay.offscreen).toEqual([]);
    expect(await page.evaluate(P.rulesProbe)).toEqual([]);
  });

test("v2 window A: a server that cannot send part of a file says so in the preview's own line", async ({ page }) => {
  await open(page, "w=dl&mockState=az&lang=en&zipErr=1", 520, 388);
  await page.locator(".pmore").click();
  await page.locator(".btn-s", { hasText: "Preview contents" }).click();
  await expect(page.locator("[role=alert]", { hasText: "whole file" })).toBeVisible();
  await expect(page.locator(".zipl")).toHaveCount(0);
});

test("v2 window A: no Preview for a file that is not a zip", async ({ page }) => {
  await open(page, "w=dl&mockState=a&lang=en", 520, 388);
  await page.locator(".pmore").click();
  await expect(page.locator(".btn-s", { hasText: "Preview contents" })).toHaveCount(0);
});

test("Settings: the progress window shows, waits minimized or does not show (IDM's three choices)", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await setSec(1)(page);
  await page.getByRole("radio", { name: "Minimized" }).click();
  await expect.poll(async () => JSON.stringify((await calls(page, "settings_set")).at(-1))).toContain('"progress_min":true');
  expect(JSON.stringify((await calls(page, "settings_set")).at(-1))).toContain('"show_progress":true');
  await page.getByRole("radio", { name: "Don't show" }).click();
  await expect.poll(async () => JSON.stringify((await calls(page, "settings_set")).at(-1))).toContain('"show_progress":false');
});

test("v2 window A: Esc cancels the capture and closes; Later queues it", async ({ page }) => {
  await open(page, "w=dl&mockState=a&lang=en", 520, 388);
  await page.keyboard.press("Escape");
  await expect.poll(async () => (await calls(page, "popup_close")).length).toBe(1);
  expect(await calls(page, "info_cancel")).toHaveLength(1);
  await open(page, "w=dl&mockState=a&lang=en", 520, 388);
  await page.locator(".pacts button", { hasText: "Later" }).click();
  await expect.poll(async () => (await calls(page, "popup_close")).length).toBe(1);
  expect((await calls(page, "info_confirm"))[0]).toMatchObject({ later: true });
  expect(await calls(page, "queue_put")).toEqual([{ ids: [expect.any(String)], queue: "main" }]);
});

test("v2 window B: connection bars, Show when done is a setting, Cancel asks first, Hide only closes", async ({ page }) => {
  await open(page, "w=dl&mockState=b&lang=en", 520, 388);
  await expect(page.locator(".pbig")).toHaveText("47%");
  await expect(page.locator(".psegs > i")).toHaveCount(8);
  await page.locator(".pchk").click();
  await expect.poll(async () => (await calls(page, "settings_set")).map((c) => c.patch)).toEqual([{ show_done: false }]);
  await page.locator(".pacts .btn-g", { hasText: "Cancel" }).click();
  expect(await calls(page, "job_remove")).toHaveLength(0);
  await page.locator(".pacts .btn-p", { hasText: "Cancel download" }).click();
  await expect.poll(async () => (await calls(page, "job_remove")).length).toBe(1);
  await open(page, "w=dl&mockState=b&lang=en", 520, 388);
  await page.locator(".pacts button", { hasText: "Hide" }).click();
  await expect.poll(async () => (await calls(page, "popup_close")).length).toBe(1);
  expect(await calls(page, "job_remove")).toHaveLength(0);
});

test("v2 a reused download window follows its second job to the end, and a failed refresh is tried again", async ({ page }) => {
  type Hook = { __mock: { jobs: { id: string; state: string; name: string; done: number }[]; bump: () => void; fail: number } };
  await open(page, "w=dl&mockState=c&lang=en", 520, 388);
  await expect(page.locator(".pbar.done")).toBeVisible();
  // the same window (dl-0) now shows another job, like the next click in the browser
  await page.evaluate(() => {
    const m = (window as unknown as Hook).__mock;
    m.jobs.unshift({ ...m.jobs[0], id: "second", name: "second.zip", state: "downloading", done: 0 });
    m.bump();
  });
  await expect(page.locator(".pname")).toHaveText("second.zip");
  await expect(page.locator(".pbar.done")).toHaveCount(0);
  await page.evaluate(() => {
    const m = (window as unknown as Hook).__mock;
    m.jobs[0].state = "complete";
    m.fail = 1;
    m.bump();
  });
  await expect(page.locator(".pbar.done")).toBeVisible({ timeout: 5000 });
  await expect(page.locator(".pbig")).toHaveText("100%");
});

test("a stopped row's reason keeps room beside its button: it takes the empty time-left cell", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  const w = await page.locator(".row .st", { has: page.locator(".act", { hasText: "Open in browser" }) }).first().locator(".tx").evaluate((e) => e.clientWidth);
  expect(w).toBeGreaterThan(80); // 15 px before: one letter
  // the columns after it stay under their headers
  const x = await page.evaluate(() => [...document.querySelectorAll(".row")].slice(0, 12).map((r) => Math.round(r.lastElementChild!.getBoundingClientRect().left)));
  expect(new Set(x).size).toBe(1);
});

test("v2 window C: a program opens its folder on Enter; Open asks before running it", async ({ page }) => {
  await open(page, "w=dl&mockState=c&lang=en", 520, 388);
  await expect(page.locator(".psafe")).toContainText("SHA-256 a3f1…9c02");
  await page.keyboard.press("Enter");
  await expect.poll(async () => (await calls(page, "job_folder")).length).toBe(1);
  await open(page, "w=dl&mockState=c&lang=en", 520, 388);
  await page.locator(".pacts button", { hasText: /^Open$/ }).click();
  await expect(page.locator(".pacts[role=alert]")).toContainText(".exe");
  expect(await calls(page, "job_open")).toHaveLength(0);
  await page.locator(".pacts button", { hasText: "Open anyway" }).click();
  await expect.poll(async () => (await calls(page, "job_open")).length).toBe(1);
});

test.describe("Windows", () => {
  test.use({ userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36" });
  test("v2 window C: the address it came from is listed and Open with… asks Windows' own chooser (IDM's complete dialog)", async ({ page }) => {
    await open(page, "w=dl&mockState=c2&lang=en", 520, 388);
    await expect(page.locator(".psafe")).toContainText("moeys.gov.kh/files/");
    await page.locator(".pacts button", { hasText: "Open with…" }).click();
    await expect.poll(async () => (await calls(page, "job_open")).map((c) => (c as { with?: boolean }).with)).toEqual([true]);
    expect(await page.evaluate(() => document.querySelector(".ppad")!.scrollHeight - document.querySelector(".ppad")!.clientHeight)).toBe(0);
    await open(page, "w=dl&mockState=c&lang=en", 520, 388);
    await expect(page.locator(".pacts button", { hasText: "Open with…" })).toHaveCount(0); // a program: never
  });
});

test("v2 window C: the file is dragged out by its header after 4 px (IDM's complete dialog); a click is not a drag; A and B have no drag", async ({ page }) => {
  await open(page, "w=dl&mockState=c&lang=en", 520, 388);
  const head = page.locator(".prow.pdrag");
  await expect(head).toHaveCount(1);
  await expect(head).toHaveAttribute("data-tip", "Drag the file to a folder, the desktop or an app");
  const b = (await head.boundingBox())!;
  await page.mouse.move(b.x + 20, b.y + b.height / 2);
  await page.mouse.down();
  await page.mouse.move(b.x + 22, b.y + b.height / 2); // 2 px: still a click
  await page.mouse.up();
  expect(await calls(page, "job_drag")).toHaveLength(0);
  await page.mouse.move(b.x + 20, b.y + b.height / 2);
  await page.mouse.down();
  await page.mouse.move(b.x + 40, b.y + b.height / 2, { steps: 4 });
  await expect.poll(async () => (await calls(page, "job_drag")).length).toBe(1);
  await page.mouse.move(b.x + 80, b.y + b.height / 2, { steps: 4 }); // one drag per press
  await page.mouse.up();
  expect(await calls(page, "job_drag")).toHaveLength(1);
  for (const v of ["a", "b"]) {
    await open(page, `w=dl&mockState=${v}&lang=en`, 520, 388);
    await expect(page.locator(".pdrag")).toHaveCount(0);
  }
});

test("v2 list: Ctrl+click, Shift+click and Ctrl+A select; Delete and the toolbar act on every selected row", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  const rows = page.locator(".row");
  await rows.nth(0).click();
  await rows.nth(2).click({ modifiers: ["Control"] });
  await expect(page.locator(".row.is-selected")).toHaveCount(2);
  await rows.nth(5).click({ modifiers: ["Shift"] });
  await expect(page.locator(".row.is-selected")).toHaveCount(4);
  await page.locator(".top .tb", { hasText: "Delete" }).click();
  // several rows: one bulk call (it asks once before throwing away downloaded parts)
  await expect.poll(async () => (await calls(page, "bulk")).length).toBe(1);
  expect((await calls(page, "bulk"))[0]).toMatchObject({ action: "remove", sel: { k: "ids" } });
  expect(((await calls(page, "bulk"))[0].sel as { ids: string[] }).ids).toHaveLength(4);
  await rows.nth(0).click();
  await page.keyboard.press("Control+a");
  const n = await rows.count();
  await expect(page.locator(".row.is-selected")).toHaveCount(n);
  await page.keyboard.press("Delete");
  await expect.poll(async () => (await calls(page, "bulk")).length).toBe(2);
  expect((await calls(page, "bulk"))[1]).toMatchObject({ action: "remove", sel: { k: "all", except: [] } });
});

test("v2 list: double-click opens a finished file, any other download opens its window", async ({ page }) => {
  await open(page, "scene=v2&lang=en", 1120, 640);
  await page.locator(".row").nth(0).dblclick();
  await expect.poll(async () => (await calls(page, "popup_open")).length).toBe(1);
  await page.locator(".row", { hasText: "podcast-episode-112.mp3" }).dblclick();
  await expect.poll(async () => (await calls(page, "job_open")).length).toBe(1);
  await expect(page.locator(".rail .nav", { hasText: "Downloading" })).toHaveCount(0);
  await expect(page.locator(".rail .nav", { hasText: /^Other/ })).toHaveCount(0); // a smart folder with no downloads is hidden
});

// ---------- v2 follow-ups (audit defects) ----------
test("v2 catch banner: no browser connected shows it, its button opens Settings Browsers, Firefox is coming soon", async ({ page }) => {
  await open(page, "scene=v2&lang=en&browsers=0", 1120, 640);
  const banner = page.locator(".foot .banner", { hasText: "not being caught" });
  await expect(banner).toBeVisible();
  await banner.locator("button").click();
  await expect(page.locator(".sethead h2")).toHaveText("Browsers");
  const ff = page.locator(".opt", { hasText: "Firefox" });
  await expect(ff).toContainText("Coming soon");
  await expect(ff.locator("button")).toHaveCount(0);
  await open(page, "scene=v2&lang=en", 1120, 640);
  await expect(page.locator(".foot .banner", { hasText: "not being caught" })).toHaveCount(0);
});

test("a browser added by hand: shown in the list, taken off again; a program that is no browser says so", async ({ page }) => {
  for (const lang of ["en", "km"] as const) {
    await open(page, `scene=states&lang=${lang}`, 1100, 700);
    await setSec(2)(page);
    const row = page.locator(".opt", { hasText: ".exe" });
    await row.locator("button").click();
    const mine = page.locator(".opt", { hasText: "Cốc Cốc" });
    await expect(mine).toBeVisible();
    await mine.locator("button.btn-s").click();
    await expect(mine).toContainText("chrome://extensions");
    await mine.locator("button.chip").click();
    await expect(mine).toHaveCount(0);
    await open(page, `scene=states&badexe=1&lang=${lang}`, 1100, 700);
    await setSec(2)(page);
    await page.locator(".opt", { hasText: ".exe" }).locator("button").click();
    const err = page.locator(".opt [role=alert]");
    await expect(err).toContainText("Chromium");
    expect(await err.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
  }
});

test("a live stream: the dialog says it records from now, the window shows no percent and stops and saves", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await tasks(page, 1);
  await page.locator(".modal input").fill("https://video.example.org/live");
  await page.keyboard.press("Enter");
  await expect(page.locator(".modal")).toContainText("records it from now");
  await expect(page.locator(".modal button.btn-p")).toHaveText("Record");
  for (const [lang, stop] of [["en", "Stop and save"], ["km", "ឈប់ ហើយរក្សាទុក"]]) {
    await open(page, `w=dl&mockState=b&rec=1&lang=${lang}`, 520, 388);
    await expect(page.locator(".pfig")).not.toContainText("%");
    const b = page.locator("button", { hasText: stop });
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth && document.documentElement.scrollHeight <= innerHeight)).toBe(true);
    await b.click();
    await expect.poll(async () => (await calls(page, "job_pause")).length).toBe(1);
  }
});

test("v2 open a moved file: the list says so and offers Remove; the download window asks on its own line", async ({ page }) => {
  await open(page, "scene=v2&lang=en&missing=1", 1120, 640);
  await page.locator(".row", { hasText: "podcast-episode-112.mp3" }).dblclick();
  const toast = page.locator(".toast", { hasText: "moved or deleted" });
  await expect(toast).toContainText("podcast-episode-112.mp3");
  await toast.locator("button", { hasText: "Remove from list" }).click();
  await expect.poll(async () => calls(page, "job_remove")).toEqual([{ id: expect.any(String), deleteFile: false }]);
  await open(page, "w=dl&mockState=c&lang=en&missing=1", 520, 388);
  await page.keyboard.press("Enter");
  await expect(page.locator(".pacts[role=alert]")).toContainText("moved or deleted");
  expect(await calls(page, "popup_close")).toHaveLength(0);
});

test("v2 video helper: an outdated helper says so and updates; up to date is said too", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await tasks(page, 1);
  await page.locator(".modal input").fill("https://video.example.org/outdated");
  await page.keyboard.press("Enter");
  await expect(page.locator(".modal .err-line")).toHaveText("This site changed; update the video helper");
  await page.locator(".modal button", { hasText: "Update video helper" }).click();
  await expect(page.locator(".toast")).toContainText("Video helper is up to date");
});

test("video: a page the helper cannot read says in plain words what is wrong and what to do, never cut off", async ({ page }) => {
  const todo = { en: ["Sign in in your browser", "press the GDM button", "internet connection"], km: ["សូម login ក្នុង browser", "រួចចុចប៊ូតុង GDM", "អ៊ីនធឺណិត"] };
  for (const lang of ["en", "km"] as const) {
    await open(page, `scene=states&lang=${lang}`, 1100, 700);
    await tasks(page, 1);
    const err = page.locator(".modal .err-line");
    for (const why of ["login", "site-refused", "offline", "geo", "gone", "drm", "live-other", "none", "outdated"]) {
      await page.locator(".modal input").fill("https://video.example.org/" + why);
      await expect(err).toBeEmpty();
      await page.keyboard.press("Enter");
      await expect(err).not.toBeEmpty();
      expect(await err.textContent()).not.toMatch(/vid\.|:/); // words of the app, not a code or yt-dlp's text
      expect(await err.evaluate((e) => e.scrollWidth <= e.clientWidth), `${lang} ${why} is cut off`).toBe(true);
      const at = ["login", "site-refused", "offline"].indexOf(why);
      if (at >= 0) await expect(page.locator(".modal .url .meta")).toContainText(todo[lang][at]);
    }
  }
});

test("v2 import: skipped lines are counted in the preview", async ({ page }) => {
  await open(page, "scene=states&lang=en&skipped=4", 1100, 700);
  await tasks(page, 2);
  await expect(page.locator(".modal")).toContainText("4 lines skipped");
});

for (const lang of ["en", "km"])
  // owner 2026-12-14: capture, progress and complete are ONE window size, and its buttons never move
  test(`v2 download window: one size for every view, buttons at the same place, no scrolling (${lang})`, async ({ page }) => {
    const footers = new Set<string>();
    for (const st of ["a", "b", "c"] as const) {
      // a tall first viewport: headless Chrome's screen is the viewport, and the fit is capped at screen.availHeight
      await open(page, `w=dl&mockState=${st}&lang=${lang}`, 520, 700);
      const fit = await page.evaluate(() => document.documentElement.dataset.fit ?? "");
      const [fw, fh] = fit.split("x").map(Number);
      expect(fit, `${st} size`).toBe("520x388");
      await page.setViewportSize({ width: fw, height: fh });
      await page.waitForTimeout(150);
      const r = await page.locator(".ppad > .pacts").boundingBox();
      footers.add(`${r!.y}+${r!.height}`);
      const head = await page.locator(".ppad > .prow").first().boundingBox();
      expect(head!.y, `${st} header`).toBeLessThan(70);
      await page.waitForTimeout(150);
      expect(await page.evaluate(() => document.documentElement.dataset.fit)).toBe(fit);
      const pad = await page.evaluate(() => {
        const p = document.querySelector<HTMLElement>(".ppad")!;
        return p.scrollHeight - p.clientHeight;
      });
      expect(pad, `${st} scrolls`).toBeLessThanOrEqual(0);
    }
    expect([...footers], "the buttons sit at the same place in A, B and C").toHaveLength(1);
  });

test("the Added column in Khmer names the month in Khmer (WebView2's ICU has no km-KH data)", async ({ page }) => {
  await open(page, "scene=states&lang=km", 1100, 700);
  const cells = await page.locator("[role=row]").allInnerTexts();
  expect(cells.join("\n")).not.toMatch(/\b(Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\b/);
  expect(cells.join("\n")).toMatch(/\d{1,2} (មករា|កុម្ភៈ|មីនា|មេសា|ឧសភា|មិថុនា|កក្កដា|សីហា|កញ្ញា|តុលា|វិច្ឆិកា|ធ្នូ)/);
});

test("a focused file row in the many-file dialog is a blue wash like a list row, never a white slab (owner 2026-11-13)", async ({ page }) => {
  await open(page, "scene=batch&lang=km&theme=dark", 1100, 700);
  const row = page.locator(".batch .check").first();
  await row.focus();
  await page.keyboard.press("Shift"); // a keyboard event: :focus-visible applies
  const bg = await row.evaluate((e) => getComputedStyle(e).backgroundColor);
  const [r, g, b] = bg.match(/[\d.]+/g)!.map(Number);
  expect(await row.evaluate((e) => e.matches(":focus-visible"))).toBe(true);
  expect(Math.min(r, g, b), `background ${bg}`).toBeLessThan(150);
});

test("many files (IDM's download-all-links list): Select none leaves none, Select all takes every file", async ({ page }) => {
  await open(page, "scene=batch&lang=en", 1100, 700);
  await page.locator(".btools button", { hasText: "Select none" }).click();
  await expect(page.locator('.batch .check[aria-checked="true"]')).toHaveCount(0);
  await page.locator(".btools button", { hasText: "Select all" }).click();
  await expect(page.locator('.batch .check[aria-checked="true"]')).toHaveCount(5);
  await page.locator(".btools .check", { hasText: "Hide web pages" }).click();
  await expect(page.locator(".batch .check")).toHaveCount(5); // none of these is a page
  await page.locator(".mfoot .btn-p").click();
  await expect.poll(async () => (await calls(page, "info_confirm")).length).toBe(5);
});

test("Add URL with a login (IDM's Use authorization): the login is saved for that address, then the link is added", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await page.locator(".top .btn-p").click();
  await page.locator(".modal input.mono").fill("https://files.example.com/private/report.pdf");
  await page.locator(".modal .check", { hasText: "Use a login" }).click();
  await page.locator(".modal .two input").first().fill("ana");
  await page.locator(".modal input[type=password]").fill("s3cret");
  await page.locator(".modal .btn-p").click();
  await expect.poll(async () => (await calls(page, "add_url")).length).toBe(1);
  expect(await calls(page, "login_set")).toEqual([{ prefix: "https://files.example.com/private/report.pdf", user: "ana", password: "s3cret" }]);
});

test("toolbar buttons (IDM's Customize toolbar): right-click the toolbar to add Add video or hide Grabber; Default buttons puts them back", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1300, 700);
  const btns = () => page.locator(".top > button").allInnerTexts();
  expect(await btns()).toEqual(["Add link", "Resume", "Pause", "Delete", "Start queue", "Grabber", ""]);
  await page.locator(".top").click({ button: "right", position: { x: 700, y: 10 } });
  await expect(page.locator(".menu .mi", { hasText: "Grabber" })).toHaveAttribute("aria-checked", "true");
  await page.locator(".menu .mi", { hasText: "Add video" }).click();
  await expect.poll(btns).toEqual(["Add link", "Resume", "Pause", "Delete", "Start queue", "Grabber", "Add video", ""]);
  await page.locator(".top").click({ button: "right", position: { x: 700, y: 10 } });
  await page.locator(".menu .mi", { hasText: "Grabber" }).click();
  await expect.poll(btns).toEqual(["Add link", "Resume", "Pause", "Delete", "Start queue", "Add video", ""]);
  expect(JSON.stringify((await calls(page, "settings_set")).at(-1))).toContain("tb:resume,pause,delete,queue,video");
  await page.locator(".top button", { hasText: "Add video" }).click();
  await expect(page.locator(".modal h2")).toHaveText("Add video");
  await page.keyboard.press("Escape");
  // also from the Tasks menu; Default buttons drops the choice
  await page.locator(".top button[aria-haspopup=menu]").click();
  await page.locator(".menu .mi", { hasText: "Toolbar buttons…" }).click();
  await page.locator(".menu .mi", { hasText: "Default buttons" }).click();
  await expect.poll(btns).toEqual(["Add link", "Resume", "Pause", "Delete", "Start queue", "Grabber", ""]);
});

test("toolbar order (IDM's Customize toolbar): a button dragged onto another takes its place; its right-click menu moves it too", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1300, 700);
  const btns = () => page.locator(".top > button").allInnerTexts();
  const b = (name: string) => page.locator(".top button[data-tb]", { hasText: name });
  await b("Grabber").dragTo(b("Resume"));
  await expect.poll(btns).toEqual(["Add link", "Grabber", "Resume", "Pause", "Delete", "Start queue", ""]);
  await b("Grabber").dragTo(b("Pause"));
  await expect.poll(btns).toEqual(["Add link", "Resume", "Pause", "Grabber", "Delete", "Start queue", ""]);
  // by the menu, the one that cannot be pressed now (nothing selected) too
  await b("Delete").click({ button: "right", force: true });
  await page.locator(".menu .mi", { hasText: "Move left" }).click();
  await expect.poll(btns).toEqual(["Add link", "Resume", "Pause", "Delete", "Grabber", "Start queue", ""]);
  expect(JSON.stringify((await calls(page, "settings_set")).at(-1))).toContain("tb:resume,pause,delete,grab,queue");
  // the first button has nothing to its left; a hidden button comes back at the end
  await b("Resume").click({ button: "right" });
  await expect(page.locator(".menu .mi", { hasText: "Move right" })).toBeVisible();
  await expect(page.locator(".menu .mi", { hasText: "Move left" })).toHaveCount(0);
  await page.locator(".menu .mi[aria-checked]", { hasText: "Pause" }).click();
  await expect.poll(btns).toEqual(["Add link", "Resume", "Delete", "Grabber", "Start queue", ""]);
  await b("Resume").click({ button: "right" });
  await page.locator(".menu .mi[aria-checked]", { hasText: "Pause" }).click();
  await expect.poll(btns).toEqual(["Add link", "Resume", "Delete", "Grabber", "Start queue", "Pause", ""]);
});

test("columns (IDM's Customize columns): right-click the header to show Description or hide Time left; the sort is kept", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  const heads = () => page.locator(".cols [role=columnheader]").allInnerTexts();
  expect(await heads()).toEqual(["Name", "Size", "Progress", "Speed", "Time left", "Added"]);
  await page.locator(".cols").click({ button: "right" });
  await page.locator(".menu .mi", { hasText: "Description" }).click();
  await expect.poll(heads).toEqual(["Name", "Size", "Progress", "Speed", "Time left", "Added", "Description"]);
  await page.locator(".cols").click({ button: "right" });
  await page.locator(".menu .mi", { hasText: "Time left" }).click();
  await expect.poll(heads).toEqual(["Name", "Size", "Progress", "Speed", "Added", "Description"]);
  // IDM "Last try date": when it last began to download, a dot when it never did
  await page.locator(".cols").click({ button: "right" });
  await page.locator(".menu .mi", { hasText: "Last try" }).click();
  await expect.poll(heads).toEqual(["Name", "Size", "Progress", "Speed", "Added", "Last try", "Description"]);
  await expect(page.locator(".row").first().locator("[role=gridcell]").nth(5)).toHaveText("·");
  await page.locator(".cols").click({ button: "right" });
  await page.locator(".menu .mi", { hasText: "Last try" }).click();
  await page.locator(".cols button", { hasText: "Size" }).click();
  const last = (await calls(page, "settings_set")).at(-1) as { patch?: { columns?: string[] }; p?: { columns?: string[] } };
  expect(JSON.stringify(last)).toContain("cols:size,added,desc");
  expect(JSON.stringify(last)).toContain("sort:size:asc");
  const row = page.locator(".row").first();
  expect(await row.evaluate((e) => getComputedStyle(e).gridTemplateColumns.split(" ").length)).toBe(6);
});

test("Q column and drag to a queue (IDM): the queue column names a file's queue; a row dropped on a queue joins it", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1280, 760);
  await page.locator(".cols").click({ button: "right" });
  await page.locator(".menu .mi", { hasText: "Queue" }).click();
  await expect.poll(() => page.locator(".cols [role=columnheader]").allInnerTexts()).toContain("Queue");
  const qLabel = (await queueNav(page).getAttribute("data-tip"))!;
  const queued = page.locator(".row", { hasText: "dataset-2026-q3.zip" });
  await expect(queued.locator(".dsc").first()).toHaveText(qLabel);
  const target = page.locator(".rail .qnav .nav").nth(1);
  const row = page.locator(".row").first();
  const id = (await row.getAttribute("id"))!.slice(4);
  await row.dragTo(target);
  await expect.poll(async () => (await calls(page, "queue_put")).length).toBe(1);
  const put = (await calls(page, "queue_put"))[0] as { ids: string[]; queue: string };
  expect(put.ids).toEqual([id]);
  expect(put.queue).toBeTruthy();
  // a row drag is not a link drop
  expect(await calls(page, "add_url")).toEqual([]);
  await expect(target).not.toHaveClass(/is-drop/);
});

// ---- IDM's list: what a finished file offers, more links at once, the user's column order (parity audit 2026-12-25) ----
const finished = (page: Page) => page.locator(".row", { has: page.locator(".pct.done") }).filter({ hasNot: page.locator(".ext") }).first();
const menuItem = (page: Page, name: string) => page.locator(".menu .mi", { hasText: name }).last();

test("a finished file (IDM): Details, Move or rename, Download again; one not finished has no rename", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1280, 760);
  const row = finished(page);
  const id = (await row.getAttribute("id"))!.slice(4);
  const pick = async (name: string) => {
    await page.locator("#row-" + id).click({ button: "right" });
    await menuItem(page, "More").click();
    await menuItem(page, name).click();
  };
  await pick("Details");
  expect(await calls(page, "popup_open")).toEqual([{ id }]);
  await pick("Move or rename…");
  await expect(page.locator("#row-" + id)).toContainText("renamed.zip");
  await expect(page.locator(".toast", { hasText: "File moved" })).toBeVisible();
  await pick("Download again");
  expect(await calls(page, "job_again")).toEqual([{ id }]);
  await page.locator(".row", { hasNot: page.locator(".pct.done") }).first().click({ button: "right" });
  await menuItem(page, "More").click();
  await expect(menuItem(page, "Details")).toBeVisible();
  await expect(page.locator(".menu .mi", { hasText: "Move or rename…" })).toHaveCount(0);
});

test("Download again: a video opens its quality list; a form's file says why it cannot", async ({ page }) => {
  for (const [q, look] of [["video", ".modal input"], ["form", ".toast"]] as const) {
    await open(page, `scene=states&lang=en&again=${q}`, 1280, 760);
    await finished(page).click({ button: "right" });
    await menuItem(page, "More").click();
    await menuItem(page, "Download again").click();
    if (q === "video") {
      await expect(page.locator(look).first()).toHaveValue("https://video.test/watch?v=1");
      // W-02: its look-up reaches no private address until Find is pressed
      expect(await calls(page, "media_probe")).toEqual([{ url: "https://video.test/watch?v=1", auto: true }]);
    } else await expect(page.locator(look)).toContainText("which GDM sends only once");
  }
});

test("a finished file that is gone: Move or rename says so and offers Remove from list", async ({ page }) => {
  await open(page, "scene=states&lang=en&missing=1", 1280, 760);
  await finished(page).click({ button: "right" });
  await menuItem(page, "More").click();
  await menuItem(page, "Move or rename…").click();
  await expect(page.locator(".toast", { hasText: "This file was moved or deleted" })).toBeVisible();
});

test.describe("on Windows", () => {
  test.use({ userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)" });
  test("the list (IDM): Open with…, and one finished file is dragged out as a file; a row not finished is not", async ({ page }) => {
    await open(page, "scene=states&lang=en", 1280, 760);
    const row = finished(page);
    const id = (await row.getAttribute("id"))!.slice(4);
    await row.click({ button: "right" });
    await menuItem(page, "Open with…").click();
    expect(await calls(page, "job_open")).toEqual([{ id, with: true }]);
    const drag = async (r: ReturnType<Page["locator"]>) => {
      const b = (await r.boundingBox())!;
      await page.mouse.move(b.x + 60, b.y + b.height / 2);
      await page.mouse.down();
      await page.mouse.move(b.x + 90, b.y + b.height / 2 + 3, { steps: 6 });
      await page.mouse.up();
    };
    await drag(page.locator("#row-" + id));
    await expect.poll(() => calls(page, "job_drag")).toEqual([{ id }]);
    await drag(page.locator(".row", { hasNot: page.locator(".pct.done") }).first());
    expect(await calls(page, "job_drag")).toHaveLength(1);
  });
});

test("paste (IDM batch from clipboard): every link of a pasted list is added, other lines are not", async ({ page }) => {
  await open(page, "scene=empty&lang=en", 1280, 760);
  await page.evaluate(() => {
    const d = new DataTransfer();
    d.setData("text/plain", "https://a.test/1.zip\r\nnot a link\r\n  https://a.test/2.zip\nftp://a.test/3.zip\nhttps://a.test/1.zip");
    window.dispatchEvent(new ClipboardEvent("paste", { clipboardData: d }));
  });
  await expect.poll(async () => (await calls(page, "add_url")).map((c) => (c as { url: string }).url)).toEqual(["https://a.test/1.zip", "https://a.test/2.zip", "ftp://a.test/3.zip"]);
  // the same link on two lines is one link
  await page.evaluate(() => {
    const d = new DataTransfer();
    d.setData("text/plain", "https://a.test/4.zip\r\nhttps://a.test/4.zip\r\n");
    window.dispatchEvent(new ClipboardEvent("paste", { clipboardData: d }));
  });
  await expect.poll(async () => (await calls(page, "add_url")).length).toBe(4);
});

test("columns (IDM): a header dragged to another place stays there, and the usual order comes back from the menu", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1280, 760);
  const heads = () => page.locator(".cols [role=columnheader]").allInnerTexts();
  const head = (n: string) => page.locator(".cols [role=columnheader]", { hasText: n });
  const usual = await heads();
  await head("Added").dragTo(head("Size"));
  await expect.poll(heads).toEqual(["Name", "Added", "Size", "Progress", "Speed", "Time left"]);
  await head("Name").dragTo(head("Size"));
  await expect.poll(heads).toEqual(["Added", "Size", "Name", "Progress", "Speed", "Time left"]);
  // every row follows its header, and nothing runs past the list when it is narrow
  for (const w of [1280, 900, 780]) {
    await page.setViewportSize({ width: w, height: 760 });
    await page.waitForTimeout(150);
    const m = await page.evaluate(() => {
      const hs = [...document.querySelectorAll(".cols [role=columnheader]")].map((e) => e.getBoundingClientRect());
      const nm = document.querySelector(".row .nm")!.getBoundingClientRect();
      const i = [...document.querySelectorAll(".cols [role=columnheader]")].findIndex((e) => e.textContent === "Name");
      return { off: Math.abs(hs[i].left - nm.left), right: Math.max(...hs.map((r) => r.right)), edge: document.querySelector(".cols")!.getBoundingClientRect().right };
    });
    expect(m.off, `name under its header at ${w}px`).toBeLessThan(2);
    expect(m.right, `inside the list at ${w}px`).toBeLessThanOrEqual(m.edge + 0.5);
  }
  await page.setViewportSize({ width: 1280, height: 760 });
  await page.locator(".cols").click({ button: "right" });
  await menuItem(page, "Usual order").click();
  await expect.poll(heads).toEqual(usual);
});

test("window B (IDM Options on completion): what the PC does after this download is chosen there, and the main window counts down with Cancel", async ({ page }) => {
  await open(page, "w=dl&mockState=b&lang=en", 520, 388);
  await page.locator("button", { hasText: "More" }).first().click();
  // − n + on one line (they were stacked)
  expect(await page.locator(".step > *").evaluateAll((e) => new Set(e.map((x) => Math.round(x.getBoundingClientRect().top + x.getBoundingClientRect().height / 2))).size)).toBe(1);
  // IDM "Show details": every part with what it has brought
  await expect(page.getByRole("table", { name: "Parts of the file" }).getByRole("row")).toHaveCount(8);
  await expect(page.locator(".pconn tr").first()).toContainText(/ of .*Done/);
  await expect(page.locator(".pconn tr").last()).toContainText(/ of .*\d%/);
  const sel = page.getByLabel("When this download is done");
  await expect(sel).toHaveValue("none");
  await sel.selectOption("shutdown");
  expect((await calls(page, "job_after")).map((c) => (c as { what: string }).what)).toEqual(["shutdown"]);
  await open(page, "scene=states&lang=en&countdown=job", 1100, 700);
  await expect(page.locator(".cd")).toContainText(/Shutting down in \d+ s/);
  await expect(page.locator(".cd")).toContainText("The download you chose this for is done");
  await page.waitForTimeout(1500);
  await expect(page.locator(".cd")).toBeVisible(); // it does not go away by itself
  await page.locator(".cd button").click();
  await expect(page.locator(".cd")).toHaveCount(0);
  expect(await calls(page, "queue_cancel_action")).toEqual([{ id: "job" }]);
});

test("columns: the name never collapses and nothing runs past the list, whichever columns are on and however narrow", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1280, 760);
  for (const name of ["Queue", "Description"]) {
    await page.locator(".cols").click({ button: "right" });
    await page.locator(".menu .mi", { hasText: name }).click();
  }
  await expect.poll(() => page.locator(".cols [role=columnheader]").allInnerTexts()).toContain("Description");
  for (const w of [1280, 1100, 900, 780]) {
    await page.setViewportSize({ width: w, height: 760 });
    await page.waitForTimeout(150);
    const m = await page.evaluate(() => {
      const hs = [...document.querySelectorAll(".cols [role=columnheader]")].map((e) => e.getBoundingClientRect());
      const list = document.querySelector(".cols")!.getBoundingClientRect();
      return { name: hs[0].width, right: Math.max(...hs.map((r) => r.right)), edge: list.right, n: hs.length };
    });
    expect(m.name, `name column at ${w}px`).toBeGreaterThanOrEqual(140);
    expect(m.right, `columns end inside the list at ${w}px`).toBeLessThanOrEqual(m.edge + 0.5);
    expect(m.n, `the fixed columns stay at ${w}px`).toBeGreaterThanOrEqual(3);
  }
});

test("drop target (IDM): links dropped on the tile go to drop_links; a drag over it fills it, nothing drawn round it", async ({ page }) => {
  await page.setViewportSize({ width: 56, height: 56 });
  await page.goto("/?w=drop&lang=km&theme=dark");
  const tile = page.locator(".droptile");
  await expect(tile).toBeVisible();
  const look = () => tile.evaluate((e) => { const s = getComputedStyle(e); return { bg: s.backgroundColor, ring: s.outlineStyle + s.boxShadow + s.borderStyle, page: getComputedStyle(document.body).backgroundColor }; });
  const rest = await look();
  expect(rest.ring).toBe("nonenonenone");
  expect(rest.page).toBe("rgba(0, 0, 0, 0)"); // the window is transparent round the tile's corners
  await page.evaluate(() => {
    const dt = new DataTransfer();
    dt.setData("text/uri-list", "https://a.example.org/1.zip\r\njavascript:alert(1)\r\nhttps://a.example.org/2.zip");
    const t = document.querySelector(".droptile")!;
    t.dispatchEvent(new DragEvent("dragover", { dataTransfer: dt, bubbles: true, cancelable: true }));
  });
  const over = await look();
  expect(over.bg).not.toBe(rest.bg);
  expect(over.ring).toBe("nonenonenone");
  await page.evaluate(() => {
    const dt = new DataTransfer();
    dt.setData("text/uri-list", "https://a.example.org/1.zip\r\njavascript:alert(1)\r\nhttps://a.example.org/2.zip");
    document.querySelector(".droptile")!.dispatchEvent(new DragEvent("drop", { dataTransfer: dt, bubbles: true, cancelable: true }));
  });
  await expect.poll(async () => (await calls(page, "drop_links")).map((c) => c.urls)).toEqual([["https://a.example.org/1.zip", "https://a.example.org/2.zip"]]);
  await tile.dblclick();
  await expect.poll(async () => (await calls(page, "drop_links")).length).toBe(2);
  expect(await calls(page, "tick")).toHaveLength(0); // the tile runs no tick loop
});

test("drop target (IDM): the main window adds a link the tile handed over, like a drop on itself", async ({ page }) => {
  await open(page, "scene=states&lang=en&dropped=https://b.example.org/tool.zip", 1100, 700);
  await expect.poll(async () => (await calls(page, "add_url")).map((c) => c.url)).toEqual(["https://b.example.org/tool.zip"]);
});

test("one shape for buttons (contract §3): every painted button from 30 px up is 12 px round, icon-only ones too", async ({ page }) => {
  const odd: string[] = [];
  for (const [q, then] of [["scene=states&lang=km", null], ["scene=states&lang=km", "settings"], ["scene=info&lang=km", null], ["w=dl&mockState=c&lang=km", null]] as const) {
    await open(page, q, q.startsWith("w=dl") ? 520 : 1100, q.startsWith("w=dl") ? 388 : 700);
    if (then) await page.locator(".rail .nav").last().click();
    await page.waitForTimeout(300);
    odd.push(
      ...(await page.evaluate(() =>
        [...document.querySelectorAll("button")]
          .filter((b) => {
            const s = getComputedStyle(b), r = b.getBoundingClientRect();
            const painted = s.backgroundColor !== "rgba(0, 0, 0, 0)" || s.backgroundImage !== "none";
            return painted && r.height >= 30 && !b.matches("[role=tab], [role=switch], .pill, .toggle") && s.borderTopLeftRadius !== "12px";
          })
          .map((b) => `${b.className} [${(b.getAttribute("aria-label") || b.textContent || "").trim().slice(0, 20)}] ${getComputedStyle(b).borderTopLeftRadius}`),
      )),
    );
  }
  expect(odd).toEqual([]);
});

test("onboarding: each step hangs from the same top, as tall as its content; six browsers stay inside the card", async ({ page }) => {
  for (const lang of ["km", "en"]) {
    await open(page, `scene=empty&onboarded=0&browsers=all&lang=${lang}`, 1100, 700);
    const tops: number[] = [];
    for (let step = 1; step <= 3; step++) {
      const m = await page.evaluate(() => {
        const c = document.querySelector(".ob > .card")!.getBoundingClientRect();
        const foot = document.querySelector(".ob > .card > .mfoot")!.getBoundingClientRect();
        const prev = document.querySelector(".ob > .card > .mfoot")!.previousElementSibling!.getBoundingClientRect();
        return { top: c.top, inside: foot.bottom <= c.bottom + 0.5, empty: foot.top - prev.bottom };
      });
      tops.push(Math.round(m.top));
      expect(m.inside, `${lang} step ${step}: buttons inside the card`).toBe(true);
      expect(m.empty, `${lang} step ${step}: no empty band above the buttons`).toBeLessThanOrEqual(32);
      if (step < 3) await page.locator(".ob .btn-p").click();
    }
    expect(new Set(tops).size, `${lang}: the card top does not move`).toBe(1);
  }
});

test("tabs: the capsule follows its button when the labels change width (language switch in onboarding)", async ({ page }) => {
  await open(page, "scene=empty&onboarded=0&lang=km", 1100, 700);
  const fit = () =>
    page.evaluate(() =>
      [...document.querySelectorAll(".tabs")].map((t) => {
        const c = t.querySelector(".tabs-cap")!.getBoundingClientRect();
        const b = t.querySelector("[aria-checked=true]")!.getBoundingClientRect();
        return Math.abs(c.left - b.left) + Math.abs(c.right - b.right) <= 1.5; // offsetLeft rounds to whole px
      }),
    );
  await expect.poll(fit).toEqual([true, true]);
  await page.locator(".tabs .tab", { hasText: "English" }).click();
  await expect.poll(fit).toEqual([true, true]);
});

test("Check now answers when there is no newer version (it went blank on the installed build)", async ({ page }) => {
  await open(page, "scene=states&update=latest&lang=en", 1100, 700);
  await setSec(4)(page);
  await expect(page.locator(".opt", { hasText: "Check now" }).first()).toContainText("You have the latest version");
  await expect(page.locator(".banner")).toHaveCount(0);
});

test("a selection belongs to its view: another view or a deleted row turns Delete off, and Resume resumes all", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  const del = page.locator(".top .tb", { hasText: "Delete" });
  await page.locator(".row").nth(0).click();
  await expect(del).toBeEnabled();
  await page.getByRole("button", { name: "Finished", exact: true }).click();
  await expect(del).toBeDisabled();
  await page.locator(".top .tb", { hasText: "Resume" }).click();
  await expect.poll(async () => (await calls(page, "resume_all")).length).toBe(1);
  expect(await calls(page, "bulk")).toHaveLength(0);
  // a removed row leaves the selection
  await page.locator(".row").nth(0).click();
  await page.keyboard.press("Delete");
  await expect.poll(async () => (await calls(page, "job_remove")).length).toBe(1);
  await expect(del).toBeDisabled();
});

test("batch Add clicked twice while the first add runs adds the files once", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await tasks(page, 0);
  await page.locator(".modal input").nth(0).fill("https://cdn.example.org/img-*.jpg");
  await expect(page.locator(".modal .btn-p")).toHaveAttribute("aria-disabled", "false");
  await page.locator(".modal .btn-p").dblclick();
  await expect(page.locator(".modal")).toHaveCount(0);
  expect(await calls(page, "batch_add")).toHaveLength(1);
});

test("deleting the queue on screen shows the main queue, not an empty view of a gone queue", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await page.locator(".rail button", { hasText: "មេរៀនយប់" }).click();
  await page.locator(".rail button", { hasText: "មេរៀនយប់" }).click({ button: "right" });
  await page.locator(".menu .mi", { hasText: "Edit queue…" }).click();
  await page.locator(".sbody button.danger").click();
  await page.keyboard.press("Escape");
  await expect(page.locator(".rail button[aria-current=page]")).toContainText("Main");
});

test("window C: a file Windows could not mark (FAT, network) offers only Open folder, as the list does", async ({ page }) => {
  await open(page, "w=dl&mockState=c2&unprot=1&lang=en", 520, 388);
  await expect(page.locator(".psafe")).toContainText("unprotected folder");
  await expect(page.locator(".pacts button", { hasText: /^Open(Enter)?$/ })).toHaveCount(0);
  await page.keyboard.press("Enter");
  await expect.poll(async () => (await calls(page, "job_folder")).length).toBe(1);
  expect(await calls(page, "job_open")).toHaveLength(0);
});

test("window C: a refused open says why in words, not the app's code", async ({ page }) => {
  await open(page, "w=dl&mockState=c&lang=en", 520, 388);
  await page.locator(".pacts button", { hasText: /^Open$/ }).click();
  await page.locator(".pacts button", { hasText: "Open anyway" }).click();
  await expect(page.locator(".pacts[role=alert]")).toContainText("GDM does not open programs");
});

test("grabber Add clicked twice while the first add runs adds the files once", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await page.locator(".top .tb", { hasText: /Grab/i }).click();
  await page.locator(".modal input").first().fill("https://photos.example.org/");
  for (let i = 0; i < 4; i++) await page.locator(".modal .mfoot .btn-p").click();
  const add = page.locator(".modal .mfoot .btn-p", { hasText: /Add|Download/ });
  await expect(add).toBeVisible();
  await add.dblclick();
  await expect(page.locator(".modal")).toHaveCount(0);
  expect(await calls(page, "grab_add")).toHaveLength(1);
});

test("browser's proxy (IDM's get from browser): the toast shows it, nothing changes until Use it, then GDM's proxy is that one", async ({ page }) => {
  await open(page, "scene=states&lang=en&bproxy=1", 1100, 700);
  const toast = page.locator(".toast.browser-proxy");
  await expect(toast).toContainText("Use your browser's proxy in GDM?");
  await expect(toast).toContainText("HTTP 127.0.0.1:8080");
  expect(await calls(page, "browser_proxy_use")).toHaveLength(0);
  await toast.locator("button", { hasText: "Use it" }).click();
  expect(await calls(page, "browser_proxy_use")).toEqual([{ id: "bp1" }]);
  await expect(page.locator(".toast")).toContainText("GDM now downloads through this proxy");
  await expect(page.locator(".toast.browser-proxy")).toHaveCount(0);
});

test("FTP (IDM parity): an ftp:// link is accepted, and an FTP row says what went wrong in words", async ({ page }) => {
  await open(page, "scene=ftp&lang=en", 1100, 700);
  await expect(page.locator(".row", { hasText: "debian-13.iso" })).toContainText("no encryption, so your password is not sent");
  await expect(page.locator(".row", { hasText: "course-pack.zip" })).toContainText("The FTP server refused the login");
  await expect(page.locator(".row", { hasText: "old-driver.exe" })).toContainText("no longer on the server");
  // a form's download (POST) is never sent twice by GDM: the row sends the user to the page
  await expect(page.locator(".row", { hasText: "sales-export.csv" })).toContainText("came from a form");
  await expect(page.locator(".row", { hasText: "statement-2026.pdf" })).toContainText("broke off");
  await expect(page.locator(".row", { hasText: "sales-export.csv" }).getByRole("button", { name: "Open in browser" })).toBeVisible();
  await page.keyboard.press("Control+n");
  const dlg = page.getByRole("dialog");
  await expect(dlg).toContainText("Link (http, https or ftp)");
  await dlg.locator("input.mono").fill("ftp://ftp.example.org/pub/tools.zip");
  await dlg.locator("input.mono").press("Enter");
  await expect(page.locator(".row", { hasText: "tools.zip" })).toBeVisible();
  await expect(page.getByText("Not a valid link")).toHaveCount(0);
});
