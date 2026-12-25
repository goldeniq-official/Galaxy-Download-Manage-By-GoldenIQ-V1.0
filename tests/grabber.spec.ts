// SPDX-License-Identifier: RPL-1.5
// G9 site grabber wizard (F09) on the real React UI (mock backend): the 4 steps and the results list, km/en x
// dark/light, with the same probes as G6/G7 (owner rule 8 no border/outline/glow, X-03 Khmer ink, X-05 axe +
// visible focus). Behaviour: the folder never comes from the WebView (X-01), duplicates hidden by default,
// unticked files are not added.
import { test, expect, type Page } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";
import { createRequire } from "node:module";
import fs from "node:fs";
import path from "node:path";

const require = createRequire(import.meta.url);
const P = require("../design/check.cjs");
const SHOTS = path.join("docs", "evidence", "g9-shots");
fs.mkdirSync(SHOTS, { recursive: true });

async function open(page: Page, q: string) {
  await page.setViewportSize({ width: 1100, height: 700 });
  await page.goto(`/?${q}`);
  await page.waitForSelector("#shell");
  await page.evaluate(() => document.fonts.ready);
  await page.waitForTimeout(700);
}
/** v2: the Grabber has its own toolbar button (Tasks keeps batch, video, import, export, scheduler) */
const grabBtn = (p: Page) => p.locator(".top").getByRole("button", { name: /^(Grabber|ចាប់ពីគេហទំព័រ)/ }).first();
const calls = (p: Page, cmd: string) =>
  p.evaluate((c) => ((window as unknown as { __calls?: [string, Record<string, unknown>][] }).__calls ?? []).filter((x) => x[0] === c).map((x) => x[1]), cmd);

async function wizard(p: Page) {
  await grabBtn(p).click();
  await p.locator(".modal input").first().fill("https://example.com/gallery/");
}
const next = (p: Page) => p.locator(".modal .mfoot .btn-p").click();

const STEPS: Record<string, (p: Page) => Promise<void>> = {
  "step1": async (p) => wizard(p),
  "step2": async (p) => (await wizard(p), await next(p)),
  "step3": async (p) => (await wizard(p), await next(p), await next(p)),
  "step4": async (p) => (await wizard(p), await next(p), await next(p), await next(p)),
  // IDM "Enter login and password manually": the wait while the user logs in, in GDM's own window
  "login": async (p) => {
    await wizard(p);
    await p.getByRole("checkbox", { name: /Log in on the site|Login នៅលើទំព័រ/ }).click();
    for (let i = 0; i < 4; i++) await next(p);
    await p.waitForSelector(".modal .mfoot .btn-p", { timeout: 5000 });
  },
  "results": async (p) => {
    await wizard(p);
    for (let i = 0; i < 4; i++) await next(p);
    await p.waitForSelector(".modal .grab-list .check", { timeout: 5000 });
  },
};

for (const [name, go] of Object.entries(STEPS))
  for (const lang of ["km", "en"])
    for (const theme of ["dark", "light"])
      test(`g9 grabber ${name} ${lang} ${theme}`, async ({ page, context }) => {
        await open(page, `scene=states&lang=${lang}&theme=${theme}`);
        await go(page);
        await page.waitForTimeout(400);
        await page.mouse.move(2, 2);
        if (lang === "km") await page.screenshot({ path: path.join(SHOTS, `${name}-km-${theme}.png`) });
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

test("g9 grabber: ticked files only, duplicates hidden, no path from the WebView, login stays a plain value", async ({ page }) => {
  await open(page, "scene=states&lang=en&theme=dark");
  await wizard(page);
  await page.getByLabel("Login name").fill("alice");
  await page.locator(".modal input[type=password]").fill("s3cret");
  for (let i = 0; i < 4; i++) await next(page);
  await page.waitForSelector(".modal .grab-list .check");
  const run = await calls(page, "grab_run");
  expect(run).toHaveLength(1);
  expect(run[0].user).toBe("alice");
  expect((run[0].cfg as Record<string, unknown>).creds, "no headers from the WebView").toBeUndefined();
  // 4 found, 1 duplicate hidden => 3 shown; untick one => 2 added
  await expect(page.locator(".modal .grab-list .check")).toHaveCount(3);
  await page.locator(".modal .grab-list .check").nth(1).click();
  await page.locator(".modal .mfoot .btn-p").click();
  const add = await calls(page, "grab_add");
  expect(add).toHaveLength(1);
  const files = add[0].files as { name: string }[];
  expect(files.map((f) => f.name)).toEqual(["photo-1.jpg", "album.zip"]);
  expect(Object.keys(add[0]).sort()).toEqual(["files", "keep", "place", "project", "replace", "start", "startUrl"]);
  expect(add[0].project, "an unnamed grabber is no project").toBeNull();
  expect(add[0].start, "added paused unless 'start right away' is ticked").toBe(false);
});

test("g9 grabber (IDM parity): save by Smart Folder, replace, page limit, file paths of their own; the settings are kept as a template", async ({ page }) => {
  await open(page, "scene=states&lang=en&theme=dark");
  await wizard(page);
  await next(page);
  // by Smart Folder there is no one folder, no site folders and no offline copy
  await page.getByRole("checkbox", { name: /Keep the site's folder structure/ }).click();
  await page.getByLabel("Save files").selectOption("auto");
  await expect(page.getByRole("checkbox", { name: /Keep the site's folder structure/ })).toHaveCount(0);
  await page.getByRole("checkbox", { name: /Replace files that are already there/ }).click();
  await page.screenshot({ path: "test-results/grab-step2.png" });
  await next(page);
  await page.getByLabel("Most pages to explore").fill("3000");
  await page.screenshot({ path: "test-results/grab-step3.png" });
  await next(page);
  await page.getByLabel("Never files at these paths").fill("*/thumbs/*");
  await expect(page.locator(".modal")).toContainText("at most 3000 pages");
  await page.getByLabel("Save these settings as a template").fill("No thumbs");
  await page.getByRole("button", { name: "Save template" }).click();
  await page.screenshot({ path: "test-results/grab-step4.png" });
  const saved = (await calls(page, "settings_set")).at(-1) as { patch: { grab_templates: { name: string; cfg: Record<string, unknown> }[] } };
  expect(saved.patch.grab_templates).toHaveLength(1);
  expect(saved.patch.grab_templates[0]).toMatchObject({ name: "No thumbs", keep: false, cfg: { start: "", replace: false, place: "auto", file_exclude: "*/thumbs/*" } });
  await next(page);
  await page.waitForSelector(".modal .grab-list .check");
  const cfg = (await calls(page, "grab_run"))[0].cfg as { limits: { pages: number; requests: number; secs: number } };
  expect(cfg).toMatchObject({ file_exclude: "*/thumbs/*", limits: { pages: 3000, requests: 12000, secs: 4500 } });
  await page.locator(".modal .mfoot .btn-p").click();
  await expect.poll(async () => (await calls(page, "grab_add")).length).toBe(1);
  expect((await calls(page, "grab_add"))[0]).toMatchObject({ keep: false, place: "auto", replace: true });
  // the template brings all of it back for another site, but not "replace"; then it is deleted
  await wizard(page);
  await page.getByLabel("Template").selectOption({ label: "No thumbs" });
  await next(page);
  await expect(page.getByLabel("Save files")).toHaveValue("auto");
  await expect(page.getByRole("checkbox", { name: /Replace files/ })).toHaveAttribute("aria-checked", "false");
  await next(page);
  await expect(page.getByLabel("Most pages to explore")).toHaveValue("3000");
  await page.getByRole("button", { name: "Back" }).click();
  await page.getByRole("button", { name: "Back" }).click();
  await page.getByRole("button", { name: "Delete this template" }).click();
  await expect(page.getByLabel("Template").locator("option", { hasText: "No thumbs" })).toHaveCount(0);
});

test("g9 grabber: a non-http start address cannot go on", async ({ page }) => {
  await open(page, "scene=states&lang=km&theme=dark");
  await grabBtn(page).click();
  // Khmer digits in the step line, like the first-run steps ("ជំហាន ១ នៃ ៣"), never "1 នៃ 4"
  await expect(page.locator(".modal .lab").first()).toContainText("ជំហាន ១ នៃ ៤");
  await page.locator(".modal input").first().fill("file:///C:/Windows/");
  await expect(page.locator(".modal .mfoot .btn-p")).toHaveAttribute("aria-disabled", "true");
  await expect(page.locator(".modal .err-line")).not.toBeEmpty();
});

test("g9 grabber: size limits (IDM step 4 Advanced) go to the crawl in bytes; a minimum above the maximum cannot run", async ({ page }) => {
  await open(page, "scene=states&lang=en&theme=dark");
  await wizard(page);
  for (let i = 0; i < 3; i++) await next(page);
  const min = page.getByLabel("Minimum file size (KB, 0 = none)");
  const max = page.getByLabel("Maximum file size (MB, 0 = none)");
  await min.fill("2048");
  await max.fill("1");
  await expect(page.locator(".modal .mfoot .btn-p")).toHaveAttribute("aria-disabled", "true");
  await expect(page.locator(".modal .err-line")).toContainText("larger than the maximum");
  await max.fill("50");
  await page.getByRole("checkbox", { name: /Search files on this site only/ }).click();
  await next(page);
  await page.waitForSelector(".modal .grab-list .check");
  const cfg = (await calls(page, "grab_run"))[0].cfg as Record<string, unknown>;
  expect([cfg.min_size, cfg.max_size, cfg.files_site_only]).toEqual([2048 * 1024, 50 * 1048576, true]);
  await expect(page.locator(".modal .grab-list")).toContainText("50 MB · https://example.com/gallery/album.zip");
});

test("g9 grabber projects (IDM parity): a named grabber is saved with its ticks and downloads, opens again from the rail without a request, and can be deleted", async ({ page }) => {
  await open(page, "scene=states&lang=en&theme=dark");
  await wizard(page);
  await page.getByLabel("Project name").fill("Holiday photos");
  for (let i = 0; i < 4; i++) await next(page);
  await page.waitForSelector(".modal .grab-list .check");
  let saves = await calls(page, "grab_project_save");
  expect(saves).toHaveLength(1);
  expect(saves[0].name).toBe("Holiday photos");
  expect((saves[0].cfg as Record<string, unknown>).creds).toBeUndefined();
  // untick photo-2, add: saved again (with the untick) before the add, and the add names the project
  await page.locator(".modal .grab-list .check").nth(1).click();
  await page.locator(".modal .mfoot .btn-p").click();
  await expect.poll(async () => (await calls(page, "grab_add")).length).toBe(1);
  saves = await calls(page, "grab_project_save");
  expect(saves).toHaveLength(2);
  expect((saves[1].files as { name: string; on: boolean }[]).filter((f) => !f.on).map((f) => f.name)).toEqual(["photo-2.jpg"]);
  expect((await calls(page, "grab_add"))[0].project).toBe("g-1");
  // the rail lists it; opening it shows what it found, with the untick, and runs nothing
  const nav = page.locator("nav.rail").getByRole("button", { name: /Holiday photos/ });
  await expect(page.locator("nav.rail")).toContainText("Grabber projects");
  await nav.click();
  await expect(page.locator(".modal")).toContainText("Holiday photos");
  await expect(page.locator(".modal .grab-list .check")).toHaveCount(3);
  await expect(page.locator(".modal .grab-list .check").nth(1)).toHaveAttribute("aria-checked", "false");
  expect(await calls(page, "grab_run")).toHaveLength(1);
  // explore again: the untick stays
  await page.getByRole("button", { name: "Explore again" }).click();
  await expect(page.locator(".modal .mfoot .btn-p"), "the exploration ended").toContainText("Add");
  await expect(page.getByRole("button", { name: "Explore again" }), "a fresh result, no longer the saved one").toHaveCount(0);
  await expect(page.locator(".modal .grab-list .check").nth(1)).toHaveAttribute("aria-checked", "false");
  expect(await calls(page, "grab_run")).toHaveLength(2);
  await expect(page.locator(".modal .mfoot .btn-p"), "focus is back in the dialog after exploring").toBeFocused();
  await page.keyboard.press("Escape");
  // delete from its menu: the rail group goes
  await nav.click({ button: "right" });
  await page.getByRole("menuitem", { name: /Delete project/ }).click();
  await expect(page.locator("nav.rail")).not.toContainText("Grabber projects");
});

test("g9 grabber project schedule (IDM parity): its own queue, two tries per file, and what each start does first", async ({ page }) => {
  await open(page, "scene=states&lang=en&theme=dark");
  await wizard(page);
  await page.getByLabel("Project name").fill("Manuals");
  for (let i = 0; i < 4; i++) await next(page);
  await expect(page.locator(".modal .mfoot .btn-p")).toContainText("Add");
  await page.keyboard.press("Escape");
  await page.locator("nav.rail").getByRole("button", { name: /Manuals/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Schedule…" }).click();
  const sets = await calls(page, "settings_set");
  const q = (sets.at(-1)!.patch as { queues: { id: string; name: string; retries: number; sync: boolean }[] }).queues.at(-1)!;
  expect([q.name, q.retries, q.sync]).toEqual(["Manuals", 1, false]);
  await expect.poll(async () => (await calls(page, "grab_project_set"))[0]).toEqual({ id: "g-1", queue: q.id, round: null });
  const round = page.getByLabel("Grabber project “Manuals”");
  await expect(round).toHaveValue("explore-add");
  await round.selectOption("checked");
  await expect.poll(async () => (await calls(page, "grab_project_set")).at(-1)).toEqual({ id: "g-1", queue: null, round: "checked" });
  await expect(page.getByLabel("Grabber project “Manuals”")).toHaveValue("checked");
  await page.screenshot({ path: path.join(SHOTS, "project-queue-en-dark.png") });
  await page.keyboard.press("Escape");
  await expect(page.locator("nav.rail")).toContainText("Grabber projects");
  await page.screenshot({ path: path.join(SHOTS, "project-rail-en-dark.png") });
});

test("g9 grabber offline copy (IDM parity): saving the pages needs the site's folders, and goes to the crawl", async ({ page }) => {
  await open(page, "scene=states&lang=en&theme=dark");
  await wizard(page);
  await next(page);
  const keep = page.getByRole("checkbox", { name: /Keep the site's folder structure/ });
  const off = page.getByRole("checkbox", { name: /Save the pages too/ });
  await expect(keep).toHaveAttribute("aria-checked", "false");
  await off.click();
  await expect(keep).toHaveAttribute("aria-checked", "true");
  await keep.click();
  await expect(off).toHaveAttribute("aria-checked", "false");
  await off.click();
  await page.screenshot({ path: path.join(SHOTS, "offline-step2-en-dark.png") });
  for (let i = 0; i < 3; i++) await next(page);
  await expect.poll(async () => ((await calls(page, "grab_run")).at(-1)?.cfg as { offline?: boolean } | undefined)?.offline).toBe(true);
  await expect(page.locator(".modal .mfoot .btn-p")).toContainText("Add");
  await page.locator(".modal .mfoot .btn-p").click();
  await expect.poll(async () => (await calls(page, "grab_add")).at(-1)?.keep).toBe(true);
});

test("g9 grabber browser login (IDM parity): its window opens after step 4, Continue takes the login and explores; no login yet or a closed window explores nothing", async ({ page }) => {
  await open(page, "scene=states&lang=en&theme=dark");
  await wizard(page);
  const login = page.getByRole("checkbox", { name: /Log in on the site/ });
  await login.click();
  const field = page.getByLabel(/Login page/);
  // another site cannot be the login page
  await field.fill("https://other.example.net/login");
  for (let i = 0; i < 4; i++) await next(page);
  await expect(page.locator(".modal .err-line")).toContainText("start page’s own site");
  expect(await calls(page, "grab_run")).toHaveLength(0);
  // the site set no login yet: the window stays, nothing is explored; Cancel closes it
  for (let i = 0; i < 3; i++) await page.locator(".modal .mfoot .btn-g").click();
  await page.getByLabel(/Login page/).fill("https://example.com/nologin");
  for (let i = 0; i < 4; i++) await next(page);
  await expect(page.locator(".modal .lab")).toContainText("Log in to example.com");
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.locator(".modal .err-line")).toContainText("No login was found");
  expect(await calls(page, "grab_run")).toHaveLength(0);
  const closes = (await calls(page, "grab_browser_close")).length;
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect.poll(async () => (await calls(page, "grab_browser_close")).length).toBe(closes + 1);
  await expect(page.locator(".modal .mfoot .btn-p")).toContainText("Start"); // back on step 4, as it was
  // the user closes the window: back to the wizard, nothing explored
  for (let i = 0; i < 3; i++) await page.locator(".modal .mfoot .btn-g").click();
  await page.getByLabel(/Login page/).fill("https://example.com/closes");
  for (let i = 0; i < 4; i++) await next(page);
  await expect(page.locator(".modal .err-line")).toContainText("login window was closed", { timeout: 5000 });
  expect(await calls(page, "grab_run")).toHaveLength(0);
  // logged in: Continue explores, and exploring again needs no new login
  for (let i = 0; i < 3; i++) await page.locator(".modal .mfoot .btn-g").click();
  await page.getByLabel(/Login page/).fill("");
  for (let i = 0; i < 4; i++) await next(page);
  await page.getByRole("button", { name: "Continue" }).click();
  await page.waitForSelector(".modal .grab-list .check", { timeout: 5000 });
  const opens = await calls(page, "grab_browser_open");
  expect(opens.at(-1)).toEqual({ start: "https://example.com/gallery/", page: "" });
  const token = (await calls(page, "grab_run")).at(-1)?.login;
  expect(typeof token).toBe("number"); // the login goes to the crawl by the token Continue gave, never by the address
  expect(await calls(page, "grab_run")).toHaveLength(1);
  await page.getByRole("button", { name: "Back" }).click();
  await next(page);
  await page.waitForSelector(".modal .grab-list .check", { timeout: 5000 });
  expect(await calls(page, "grab_browser_open")).toHaveLength(opens.length);
  expect(await calls(page, "grab_run")).toHaveLength(2);
  expect((await calls(page, "grab_run")).at(-1)?.login).toBe(token);
  // unticked: the login is let go, and the next exploration has none
  await page.getByRole("button", { name: "Back" }).click();
  for (let i = 0; i < 3; i++) await page.locator(".modal .mfoot .btn-g").click();
  await page.getByRole("checkbox", { name: /Log in on the site/ }).click();
  const before = (await calls(page, "grab_browser_close")).length;
  for (let i = 0; i < 4; i++) await next(page);
  await page.waitForSelector(".modal .grab-list .check", { timeout: 5000 });
  expect((await calls(page, "grab_run")).at(-1)?.login).toBeNull();
  expect((await calls(page, "grab_browser_close")).length).toBe(before + 1);
});

test("g9 grabber Process JavaScript (IDM parity): off by default, apart from reading scripts, and goes to the crawl", async ({ page }) => {
  await open(page, "scene=states&lang=en&theme=dark");
  await wizard(page);
  await next(page);
  await next(page);
  const run = page.getByRole("checkbox", { name: /Run JavaScript on each page/ });
  const read = page.getByRole("checkbox", { name: /Look for links in JavaScript/ });
  await expect(run).toHaveAttribute("aria-checked", "false");
  await run.click();
  await expect(read).toHaveAttribute("aria-checked", "false");
  await page.screenshot({ path: path.join(SHOTS, "run-js-step3-en-dark.png") });
  await next(page);
  await next(page);
  await expect.poll(async () => ((await calls(page, "grab_run")).at(-1)?.cfg as { run_js?: boolean; js?: boolean } | undefined)).toMatchObject({ run_js: true, js: false });
});
