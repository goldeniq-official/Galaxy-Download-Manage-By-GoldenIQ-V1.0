// SPDX-License-Identifier: RPL-1.5
// docs/v2/scale.md: a list of 1,000,000 downloads (mock ?scene=huge, rows made up by index). The window holds a
// few pages around the view, never the list; Ctrl+A is a query, never a million ids.
import { test, expect, type Page } from "@playwright/test";

const calls = (p: Page, cmd: string) =>
  p.evaluate((c) => ((window as unknown as { __calls?: [string, Record<string, unknown>][] }).__calls ?? []).filter((x) => x[0] === c).map((x) => x[1]), cmd);

async function open(page: Page) {
  await page.setViewportSize({ width: 1120, height: 700 });
  await page.goto("/?scene=huge&lang=en");
  await page.waitForSelector("#shell");
  await expect(page.locator(".row", { hasText: "file-0000000.mp4" })).toBeVisible();
}

test("1M rows: the list opens, scrolls anywhere and the window holds only pages near the view", async ({ page }) => {
  await open(page);
  await expect(page.locator(".list")).toHaveAttribute("aria-rowcount", "1000001");
  await expect(page.locator(".foot .cnt")).toContainText("1000000 items");
  // the window's first frames are painted: the browser starting up (up to 1.8 s here, with no script running) was
  // counted as the first scroll
  await page.evaluate(() => new Promise<void>((done) => requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(() => done())))));
  // a million rows are taller than Chromium lets an element be: the scroll bar is scaled, any spot is reachable
  for (const f of [0.5, 1, 0.123]) {
    const want = Math.min(999_999, Math.round(f * 999_985));
    // measured in the page: scroll, then frames until a row of that part of the list is drawn (mock IPC: 25 ms)
    const ms = await page.locator(".list").evaluate(
      (el, [f, want]) =>
        new Promise<number>((done) => {
          const t0 = performance.now();
          el.scrollTop = (el.scrollHeight - el.clientHeight) * f;
          const look = () =>
            [...el.querySelectorAll(".row b")].some((b) => Math.abs(Number(/file-(\d{7})/.exec(b.textContent ?? "")?.[1] ?? -1e9) - want) < 40)
              ? done(performance.now() - t0)
              : requestAnimationFrame(look);
          look();
        }),
      [f, want],
    );
    console.log(`scroll to ${f * 100}%: rows of that part drawn after ${ms.toFixed(0)} ms`);
    expect(ms).toBeLessThan(1000);
  }
  await expect(page.locator(".row", { hasText: "file-0999999" })).toHaveCount(0);
  await page.locator(".list").evaluate((el) => (el.scrollTop = el.scrollHeight));
  await expect(page.locator(".row", { hasText: "file-0999999" })).toBeVisible();
  expect(await page.locator(".row").count()).toBeLessThan(80);
  // every list_page asked for one page, never the list
  const pages = await calls(page, "list_page");
  expect(pages.every((c) => Number(c.limit) <= 200)).toBe(true);
  const mem = await page.evaluate(() => (performance as unknown as { memory?: { usedJSHeapSize: number } }).memory?.usedJSHeapSize ?? 0);
  console.log(`JS heap after scrolling 1M rows: ${(mem / 1e6).toFixed(1)} MB`);
  expect(mem).toBeLessThan(80e6);
});

test("1M rows: Ctrl+A then Delete is one query selection, Ctrl+click takes a row off it", async ({ page }) => {
  await open(page);
  await page.locator(".row").first().click();
  await page.keyboard.press("Control+a");
  const shown = await page.locator(".row").count();
  await expect(page.locator(".row.is-selected")).toHaveCount(shown);
  await page.locator(".row").nth(1).click({ modifiers: ["Control"] });
  await expect(page.locator(".row.is-selected")).toHaveCount(shown - 1);
  await page.keyboard.press("Delete");
  await expect.poll(async () => (await calls(page, "bulk")).length).toBe(1);
  const [b] = await calls(page, "bulk");
  expect(b).toMatchObject({ action: "remove", sel: { k: "all", lq: { view: "all", q: null }, except: ["h1"] } });
  expect(await calls(page, "list_ids")).toHaveLength(0);
  // End goes to the last row of the million, its page is fetched for it
  await page.locator(".row").first().click();
  await page.keyboard.press("End");
  await expect(page.locator(".row.is-selected")).toContainText("file-0999999");
});

test("1M rows: Latin and Khmer search answer from the backend, Shift+click over unloaded rows asks for ids", async ({ page }) => {
  await open(page);
  await page.locator(".search input").fill("file-0999999");
  await expect(page.locator(".row")).toHaveCount(1);
  await expect(page.locator(".foot .cnt")).toContainText("1 items");
  await page.locator(".search input").fill("ឯកសារមេរៀន-99990");
  await expect(page.locator(".row")).toHaveCount(1);
  await expect(page.locator(".row")).toContainText("ឯកសារមេរៀន-999903");
  await page.locator(".search input").fill("");
  await expect(page.locator(".row", { hasText: "file-0000000.mp4" })).toBeVisible();
  await page.locator(".row").first().click();
  await page.locator(".list").evaluate((el) => (el.scrollTop = (el.scrollHeight - el.clientHeight) * 0.3));
  const far = page.locator(".row").nth(10);
  // the page for the new scroll position arrives asynchronously: read the row only once it shows that page
  const num = async () => Number(/file-(\d{7})/.exec((await far.locator("b").textContent()) ?? "")?.[1] ?? -1);
  await expect.poll(num).toBeGreaterThan(1000);
  const n = await num();
  await far.click({ modifiers: ["Shift"] });
  await expect.poll(async () => (await calls(page, "list_ids")).length).toBe(1);
  expect((await calls(page, "list_ids"))[0]).toMatchObject({ offset: 0, limit: n + 1 });
});
