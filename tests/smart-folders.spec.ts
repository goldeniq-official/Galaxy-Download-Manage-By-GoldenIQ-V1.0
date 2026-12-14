// SPDX-License-Identifier: RPL-1.5
// Smart Folders (docs/v2/contract.md §5) on the real React UI with the mock backend: the manager view, Settings'
// link to it, and the capture window's "Smart folder | Choose folder" choice. Plus the owner's one-centre-line rule.
import { test, expect, type Page } from "@playwright/test";
import { createRequire } from "node:module";
import type { Category } from "../src/api";

const P = createRequire(import.meta.url)("../design/check.cjs");

async function open(page: Page, q: string, w: number, h: number) {
  await page.setViewportSize({ width: w, height: h });
  await page.goto(`/?${q}`);
  await page.waitForSelector("#shell, #pop .ppad");
  await page.evaluate(() => document.fonts.ready);
  await page.waitForTimeout(700);
}
const calls = (p: Page, cmd: string) =>
  p.evaluate((c) => ((window as unknown as { __calls?: [string, Record<string, unknown>][] }).__calls ?? []).filter((x) => x[0] === c).map((x) => x[1]), cmd);
const lastCats = async (p: Page) => {
  const s = await calls(p, "settings_set");
  return (s[s.length - 1].patch as { categories: Category[] }).categories;
};
const exts = (cats: Category[], id: string) => cats.find((c) => c.id === id)!.exts;
const manager = async (p: Page) => {
  await open(p, "scene=sf&lang=en", 1120, 720);
  await p.locator(".rail .nav", { hasText: "Manage smart folders" }).click();
  await expect(p.locator(".sfm h1")).toHaveText("Smart folders");
};
const card = (p: Page, name: string) => p.locator(".sfcard", { has: p.locator(".sfname", { hasText: new RegExp(`^${name}$`) }) });

test("manager: add a type (.MKV, comma and space), remove one, move one with Undo", async ({ page }) => {
  await manager(page);
  const music = card(page, "Music");
  await music.locator(".sfadd").click();
  await music.locator(".sfaddin input").pressSequentially(".FLAC, opus ");
  await expect.poll(async () => exts(await lastCats(page), "music")).toEqual(expect.arrayContaining(["flac", "opus"]));
  // a type in another folder moves, and says so with Undo
  await music.locator(".sfaddin input").fill("mkv");
  await music.locator(".sfaddin input").press("Enter");
  await expect(music.locator(".sfnote")).toContainText('.mkv moved here from "Video".');
  let cats = await lastCats(page);
  expect(exts(cats, "music")).toContain("mkv");
  expect(exts(cats, "video")).not.toContain("mkv");
  await music.locator(".sfnote button", { hasText: "Undo" }).click();
  await expect(music.locator(".sfnote")).toHaveCount(0);
  cats = await lastCats(page);
  expect(exts(cats, "video")).toContain("mkv");
  expect(exts(cats, "music")).not.toContain("mkv");
  // × takes a type out of the folder: it now goes to Other
  await card(page, "Programs").getByRole("button", { name: "Remove .iso" }).click();
  await expect.poll(async () => exts(await lastCats(page), "programs")).toEqual(["exe", "msi"]);
  // junk is refused with a message, nothing saved
  const n = (await calls(page, "settings_set")).length;
  await music.locator(".sfadd").click();
  await music.locator(".sfaddin input").fill("a/b");
  await music.locator(".sfaddin input").press("Enter");
  await expect(music.locator(".sfbad")).toHaveText('"a/b" is not a file type or a website.');
  expect(await calls(page, "settings_set")).toHaveLength(n);
  // Other takes no types; its folder can still move
  const other = card(page, "Other");
  await expect(other.locator(".sfadd")).toHaveCount(0);
  await other.locator("button", { hasText: "Change folder" }).click();
  await expect.poll(async () => calls(page, "category_pick_dir")).toEqual([{ id: "general", clear: false }]);
});

test("manager: a new smart folder with its types and a site; rename; delete a custom one with Undo", async ({ page }) => {
  await manager(page);
  await page.locator(".sfhead .btn-p", { hasText: "New smart folder" }).click();
  const form = page.locator(".sfnew");
  await form.locator(".sfform input").first().fill("Subtitles");
  await expect(form).toContainText("C:\\Users\\user\\Downloads\\Subtitles");
  await form.getByRole("radio", { name: "hash" }).click();
  await form.locator(".sfform input.mono").fill(".srt, ass vimeo.com");
  await form.getByRole("radio", { name: "Choose folder" }).click();
  await form.locator(".btn-p", { hasText: "Create" }).click();
  await expect(form).toHaveCount(0);
  const cats = await lastCats(page);
  const made = cats[cats.length - 1];
  // the scene's YouTube lessons folder had .srt: it moved to the new folder
  expect(made).toMatchObject({ name_en: "Subtitles", name_km: "Subtitles", icon: "hash", exts: ["srt", "ass"], sites: ["vimeo.com"] });
  expect(exts(cats, "f-1")).toEqual([]);
  await expect(card(page, "Subtitles").locator(".sfnote")).toContainText('.srt moved here from "YouTube lessons".');
  expect(await calls(page, "category_pick_dir")).toEqual([{ id: made.id, clear: false }]);
  // the sidebar + opens the same form
  await page.locator(".sfgrp button").nth(1).click();
  await expect(page.locator(".sfnew")).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(page.locator(".sfnew")).toHaveCount(0);
  // rename from the ⋯ menu (Enter saves)
  const yt = card(page, "YouTube lessons");
  await yt.locator(".sfdots").click();
  await page.locator(".menu .mi", { hasText: "Rename" }).click();
  await page.locator(".sfrename input").fill("Lessons"); // the card's name is now this field
  await page.locator(".sfrename input").press("Enter");
  await expect(card(page, "Lessons")).toHaveCount(1);
  expect((await lastCats(page)).find((c) => c.id === "f-1")).toMatchObject({ name_en: "Lessons", name_km: "Lessons" });
  // a built-in folder can be renamed, never deleted
  await card(page, "Video").locator(".sfdots").click();
  await expect(page.locator(".menu .mi")).toHaveText(["Rename"]);
  await page.keyboard.press("Escape");
  // delete a custom folder: its types go to Other; Undo brings it back
  await card(page, "Lessons").locator(".sfdots").click();
  await page.locator(".menu .mi", { hasText: "Delete" }).click();
  await expect(card(page, "Lessons")).toHaveCount(0);
  expect((await lastCats(page)).some((c) => c.id === "f-1")).toBe(false);
  await page.locator(".sfnote button", { hasText: "Undo" }).click();
  await expect(card(page, "Lessons")).toHaveCount(1);
});

test("Settings › Downloads has one row that opens the manager", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await page.locator(".rail .nav").last().click();
  await page.locator(".setnav .nav", { hasText: "Downloads" }).click();
  await expect(page.locator(".cat-grid")).toHaveCount(0);
  await page.locator(".opt", { hasText: "Smart folders" }).locator("button").click();
  await expect(page.locator(".setdlg")).toHaveCount(0);
  await expect(page.locator(".sfm h1")).toHaveText("Smart folders");
});

test("manager: a folder says how many more types it knows; the list is read-only and searchable", async ({ page }) => {
  await manager(page);
  const img = card(page, "Images");
  await expect(img.locator(".sfknown")).toContainText("+ 15 more types known");
  // the table's .srt is in the user's own YouTube lessons folder: not counted
  await expect(card(page, "Documents").locator(".sfknown")).toContainText("+ 9 more types known");
  await expect(card(page, "Music").locator(".sfknown")).toHaveCount(0);
  await expect(img.locator(".sfchip")).toHaveCount(6);
  await img.locator(".sfknown button", { hasText: "View" }).click();
  const dlg = page.getByRole("dialog", { name: "Types known for Images" });
  await expect(dlg.locator(".sfchip")).toHaveCount(15);
  await expect(dlg.locator(".sfchip button")).toHaveCount(0);
  await dlg.locator("input").fill(".jp");
  await expect(dlg.locator(".sfchip")).toHaveText(["jp2"]);
  await dlg.locator("input").fill("zzz");
  await expect(dlg).toContainText("No type matches.");
  await dlg.locator("button", { hasText: "Close" }).click();
  await expect(dlg).toHaveCount(0);
  // adding a known type to a folder takes it out of the count
  await img.locator(".sfadd").click();
  await img.locator(".sfaddin input").fill("jp2");
  await img.locator(".sfaddin input").press("Enter");
  await expect(img.locator(".sfknown")).toContainText("+ 14 more types known");
  await page.screenshot({ path: "test-results/sf-known.png" });
});

test("Settings › Browsers: catch every file or only these types; the list is editable only in the second", async ({ page }) => {
  await open(page, "scene=states&lang=en", 1100, 700);
  await page.locator(".rail .nav").last().click();
  await page.locator(".setnav .nav", { hasText: "Browsers" }).click();
  const every = page.getByRole("radio", { name: "Every file" });
  const list = page.getByRole("radio", { name: "Only these types" });
  const types = page.locator(".fld", { hasText: "File types to catch" }).locator("input");
  await expect(every).toHaveAttribute("aria-checked", "true");
  await expect(page.locator(".opt", { hasText: "Every download that is a file goes to GDM." })).toHaveCount(1);
  await expect(types).toBeDisabled();
  await list.click();
  await expect.poll(async () => (await calls(page, "settings_set")).map((x) => (x.patch as { catch_mode?: string }).catch_mode)).toContain("list");
  await expect(list).toHaveAttribute("aria-checked", "true");
  await expect(types).toBeEnabled();
  await expect(types).toHaveValue("zip exe iso mp4");
  // IDM's "Default": GDM's own list comes back from the backend, nothing is kept in the page
  await page.locator(".btn", { hasText: "Default list" }).click();
  await expect(types).toHaveValue("zip rar 7z exe msi iso mp4 mkv mp3 pdf");
  await page.locator(".setdlg").screenshot({ path: "test-results/set-catch.png" });
  await every.click();
  await expect(types).toBeDisabled();
});

test("capture A: the smart folder is picked by itself; another one explains why and can learn the type", async ({ page }) => {
  await open(page, "w=dl&mockState=a&lang=en", 520, 700);
  await expect(page.getByRole("radio", { name: "Smart folder" })).toHaveAttribute("aria-checked", "true");
  await expect(page.locator(".pfpath")).toContainText("Programs");
  await expect(page.locator(".pfpath .mono")).toHaveText("C:\\Users\\user\\Downloads\\Programs");
  await expect(page.locator(".pwhy")).toHaveCount(0);
  await page.locator(".pfield .btn", { hasText: "Change" }).click();
  await page.locator(".menu .mi", { hasText: "Video" }).click();
  await expect(page.locator(".pwhy")).toHaveText('GDM picked "Programs" by itself because .exe files go there. You changed it to "Video".');
  const learn = page.getByRole("checkbox", { name: 'Always put .exe files in "Video"' });
  await expect(learn).toHaveAttribute("aria-checked", "false");
  await learn.click();
  await page.locator(".pacts .btn-p").click();
  await expect.poll(async () => calls(page, "info_confirm")).toEqual([{ id: expect.any(String), name: "vscode-setup-x64-1.96.2.exe", category: "video", later: false, dir: null, remember: false }]);
  const cats = await lastCats(page);
  expect(exts(cats, "video")).toContain("exe");
  expect(exts(cats, "programs")).not.toContain("exe");
  // the type moved before the download was confirmed
  const order = await page.evaluate(() => (window as unknown as { __calls: [string][] }).__calls.map((c) => c[0]).filter((c) => c === "settings_set" || c === "info_confirm"));
  expect(order).toEqual(["settings_set", "info_confirm"]);
});

test("capture A: another folder without learning leaves the rules alone; Later keeps the choice", async ({ page }) => {
  await open(page, "w=dl&mockState=a&lang=en", 520, 700);
  await page.locator(".pfield .btn", { hasText: "Change" }).click();
  await page.locator(".menu .mi", { hasText: "Other" }).click();
  await expect(page.locator(".pwhy")).toContainText('You changed it to "Other"');
  await page.locator(".pacts button", { hasText: "Later" }).click();
  await expect.poll(async () => (await calls(page, "info_confirm"))[0]).toMatchObject({ category: "general", later: true, dir: null });
  expect(await calls(page, "settings_set")).toHaveLength(0);
});

test("capture A: Choose folder opens the picker for this job only", async ({ page }) => {
  await open(page, "w=dl&mockState=a&lang=en", 520, 700);
  await page.getByRole("radio", { name: "Choose folder" }).click();
  await expect(page.locator(".pfpath .mono")).toHaveText("D:\\Setup");
  expect(await calls(page, "pick_job_dir")).toHaveLength(1);
  await page.locator(".pacts .btn-p").click();
  await expect.poll(async () => calls(page, "info_confirm")).toEqual([{ id: expect.any(String), name: "vscode-setup-x64-1.96.2.exe", category: "programs", later: false, dir: "D:\\Setup", remember: false }]);
  expect(await calls(page, "settings_set")).toHaveLength(0);
});

// owner 2026-12-11: icons, Khmer, Latin and mono text in one row share one centre line (design/check.cjs alignProbe)
const ALIGN: [string, string, number, number, ((p: Page) => Promise<void>)?][] = [
  ["manager", "scene=sf", 1120, 900, async (p) => p.locator(".rail .nav").nth(3).click()],
  ["new folder", "scene=sf", 1120, 900, async (p) => p.locator(".sfgrp button").nth(1).click()],
  ["list", "scene=v2", 1120, 640],
  ["capture A", "w=dl&mockState=a", 520, 700, async (p) => { await p.locator(".pfield .btn").first().click(); await p.locator(".menu .mi").nth(3).click(); }],
  ["progress B", "w=dl&mockState=b", 460, 700],
  ["complete C", "w=dl&mockState=c", 460, 700],
];
for (const lang of ["en", "km"])
  test(`one centre line per row (${lang})`, async ({ page }) => {
    for (const [name, q, w, h, then] of ALIGN) {
      await open(page, `${q}&lang=${lang}&theme=dark`, w, h);
      if (then) {
        await then(page);
        await page.waitForTimeout(300);
      }
      expect(await page.evaluate(P.alignProbe), name).toEqual([]);
    }
  });

test("the probe catches a planted fault", async ({ page }) => {
  await open(page, "scene=sf&lang=km", 1120, 700);
  await page.evaluate(() => {
    const row = document.createElement("div");
    row.style.cssText = "display:flex;align-items:center;height:40px";
    const a = document.createElement("span"), b = document.createElement("span");
    a.style.cssText = "position:relative;top:4px";
    a.textContent = b.textContent = "ក";
    row.append(a, b);
    document.body.append(row);
  });
  const hits: string[] = await page.evaluate(P.alignProbe);
  expect(hits).toHaveLength(1);
  expect(hits[0]).toMatch(/^div > span \+[34]\.\dpx$/);
});
