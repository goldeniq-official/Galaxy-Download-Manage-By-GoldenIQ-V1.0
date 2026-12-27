// SPDX-License-Identifier: RPL-1.5
import { expect, test, type Locator, type Page } from "@playwright/test";

async function open(page: Page, query: string, width = 1100, height = 700) {
  await page.setViewportSize({ width, height });
  await page.goto("/?" + query);
  await page.locator("#shell, .ppad").waitFor();
  await page.evaluate(() => document.fonts.ready);
}

const count = (page: Page, command: string) => page.evaluate((name) =>
  (window as unknown as { __calls: [string][] }).__calls.filter(([cmd]) => cmd === name).length, command);

// A control can be "visible" to Playwright while covered by the title bar or
// outside a scroller. Check its actual click target before any auto-scrolling.
async function reachable(controls: Locator) {
  await expect.poll(() => controls.evaluateAll((buttons) => buttons.filter((el) => {
    const r = el.getBoundingClientRect();
    return r.left < 0 || r.top < 44 || r.right > innerWidth || r.bottom > innerHeight ||
      !el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
  }).map((el) => [el.className, el.textContent?.slice(0, 80)]))).toEqual([]);
}

async function fits(areas: Locator) {
  await expect.poll(() => areas.evaluateAll((els) => els
    .filter((el) => el.scrollWidth > el.clientWidth + 1)
    .map((el) => [el.className, el.scrollWidth - el.clientWidth]))).toEqual([]);
}

for (const lang of ["km", "en"]) {
  test(`toolbar, table and settings reflow across the desktop breakpoints (${lang})`, async ({ page }) => {
    await open(page, `scene=states&update=ready&lang=${lang}`);
    await expect(page.locator(".row").first()).toBeVisible();
    for (const width of [1100, 840, 760, 759, 580, 480, 479, 360]) {
      await page.setViewportSize({ width, height: 460 });
      await reachable(page.locator(".col > .top button, .search:visible, .foot button:visible"));
      await fits(page.locator(".col, .list, .foot, .foot .sp"));
    }
    await page.locator(".top [aria-haspopup]").click();
    await page.locator(".menu .mi").first().click();
    await expect(page.locator(".modal")).toBeVisible();
    await page.keyboard.press("Escape");
    await page.setViewportSize({ width: 960, height: 600 });
    await page.locator(".rail .nav").last().click();
    for (const width of [760, 610, 480, 360]) {
      await page.setViewportSize({ width, height: 430 });
      for (const nav of await page.locator(".setnav button").all()) {
        await nav.click();
        await expect(page.locator(".sbody")).toHaveJSProperty("scrollTop", 0);
        await reachable(page.locator(".sethead button, .setnav button"));
        const advanced = page.locator(".sbody button[aria-expanded]").last();
        if (await advanced.count()) await advanced.click();
        await fits(page.locator(".setdlg, .sbody, .opt, .tabs, .hl-add"));
        await page.locator(".sbody").evaluate((el) => { el.scrollTop = el.scrollHeight; });
      }
    }
    await page.locator(".setnav .nav").nth(1).click();
    await page.locator("#set-downloads .opt").last().locator("button").click();
    await expect(page.locator(".qpick")).toBeVisible();
    await fits(page.locator(".sbody, .opt, .tabs"));
    await page.keyboard.press("Escape");
    await expect(page.locator(".modal")).toHaveCount(0);
  });

  test(`first run keeps all six browser rows and navigation usable in a short window (${lang})`, async ({ page }) => {
    await open(page, `scene=empty&onboarded=0&browsers=all&lang=${lang}`, 360, 260);
    for (let step = 1; step <= 3; step++) {
      await fits(page.locator(".ob, .ob .card, .tabs, .ob .mfoot"));
      if (step === 2) {
        const browsers = page.locator(".ob .list-card .opt");
        await expect(browsers.nth(5)).toBeVisible();
        await browsers.nth(5).scrollIntoViewIfNeeded();
        await expect(browsers.nth(5)).toBeInViewport();
      }
      await page.locator(".ob .btn-p").click();
    }
    await expect(page.locator(".list")).toBeVisible();
  });

  test(`menus move inside the resized window and Escape leaves the capture intact (${lang})`, async ({ page }) => {
    await open(page, `w=dl&mockState=a&lang=${lang}`, 520, 388);
    const trigger = page.locator(".pfield [aria-haspopup]");
    await trigger.click();
    await page.keyboard.press("Escape");
    await expect(trigger).toBeFocused();
    expect(await count(page, "info_cancel")).toBe(0);
    expect(await count(page, "popup_close")).toBe(0);
    await open(page, `scene=states&lang=${lang}`);
    await page.locator(".top [aria-haspopup]").click();
    await page.setViewportSize({ width: 360, height: 140 });
    const menu = page.locator(".menu");
    await reachable(menu);
    await page.keyboard.press("End");
    await reachable(menu.locator(".mi").last());
    await page.keyboard.press("Home");
    await reachable(menu.locator(".mi").first());
    await page.keyboard.press("Enter");
    await expect(page.locator(".modal")).toBeVisible();
    await reachable(page.locator(".modal"));
  });

  test(`download windows keep all actions accessible on short screens (${lang})`, async ({ page }) => {
    for (const state of ["a", "b", "c"]) {
      await open(page, `w=dl&mockState=${state}&lang=${lang}`, 360, 320);
      if (state !== "c") await page.locator(".pmore").click();
      await fits(page.locator(".ppad, .pacts, .pmore-body, .pfield"));
      await page.locator(".pacts").scrollIntoViewIfNeeded();
      await reachable(page.locator(".pacts button"));
    }
  });

  test(`the minimum window shows Add link and search feedback without scrolling (${lang})`, async ({ page }) => {
    await open(page, `scene=empty&lang=${lang}`, 360, 140);
    const list = page.locator(".list");
    for (const width of [360, 520]) {
      await page.setViewportSize({ width, height: 140 });
      await expect(list.locator(".empty .btn")).toBeInViewport({ ratio: 1 });
      await page.keyboard.press("Control+f");
      const search = page.locator(".search input");
      await search.fill("no-results");
      await expect(list.locator(".empty p")).toBeInViewport({ ratio: 1 });
      await expect.poll(() => list.evaluate((e) => e.scrollHeight - e.clientHeight)).toBe(0);
      await search.press("Escape");
      await search.press("Escape");
    }
  });
}

test("mini mode uses the whole row and the current filter stays editable", async ({ page }) => {
  await open(page, "scene=states&lang=km");
  const search = page.locator(".search input");
  await search.fill("ubuntu");
  await page.setViewportSize({ width: 360, height: 200 });
  await expect.poll(() => page.locator(".list").evaluate((e) => e.getBoundingClientRect().width)).toBe(360);
  await expect(search).toBeInViewport();
  await search.press("Escape");
  await expect(search).toHaveValue("");
  await search.press("Escape");
  await expect(search).toBeHidden();
  await page.keyboard.press("Control+f");
  await expect(search).toBeFocused();
  await search.fill("zip");
  await page.setViewportSize({ width: 360, height: 420 });
  await reachable(page.locator(".top button:visible, .search"));
});

test("a late page cannot evict the current rows after a fast scroll, and a failed page is retried", async ({ page }) => {
  await open(page, "scene=huge&n=10000&lang=en");
  await expect(page.locator("#row-h0")).toBeVisible();
  await page.evaluate(() => {
    const mock = (window as unknown as { __mock: { beforePage: (offset: number) => Promise<void> } }).__mock;
    let fail = true;
    mock.beforePage = async (offset) => {
      if (offset === 2000) await new Promise<void>((resolve) => {
        document.addEventListener("release-page", () => resolve(), { once: true });
        document.body.dataset.waiting = "yes";
      });
      if (offset === 8000 && fail) {
        fail = false;
        throw new Error("temporary IPC failure");
      }
    };
  });
  const jump = (index: number) => page.locator(".list").evaluate((list, i) => { list.scrollTop = i * 34; }, index);
  await jump(2050);
  await expect(page.locator("body")).toHaveAttribute("data-waiting", "yes");
  await jump(8050);
  await expect(page.locator("#row-h8050")).toBeInViewport();
  await page.evaluate(() => document.dispatchEvent(new Event("release-page")));
  await page.evaluate(() => new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  await expect(page.locator("#row-h8050")).toBeInViewport();
  await page.locator(".search input").fill("file-0000001");
  await expect(page.locator("#row-h1")).toBeInViewport();
});

test("a countdown stays actionable above a dialog and Escape cancels only the countdown", async ({ page }) => {
  await open(page, "scene=states&lang=km&countdown=job", 480, 300);
  await page.keyboard.press("Control+n");
  await expect(page.locator(".modal input")).toBeFocused();
  await reachable(page.locator(".cd .tact"));
  await page.keyboard.press("Escape");
  await expect(page.locator(".cd")).toHaveCount(0);
  await expect(page.locator(".modal input")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.locator(".modal")).toHaveCount(0);
});

test("a repeated press submits one link, one capture decision and one import", async ({ page }) => {
  await open(page, "scene=empty&lang=en");
  await page.keyboard.press("Control+n");
  await page.locator(".modal input").fill("https://example.org/a.zip");
  const twice = (target: Locator) => target.evaluate((button: HTMLButtonElement) => { button.click(); button.click(); });
  await twice(page.locator(".modal .btn-p"));
  await expect.poll(() => count(page, "add_url")).toBe(1);
  await open(page, "w=dl&mockState=a&lang=en", 520, 388);
  const download = page.locator(".pacts .btn-p");
  await expect(download).toHaveAttribute("aria-disabled", "false");
  await download.evaluate((button: HTMLButtonElement) => {
    button.click();
    button.click();
    document.querySelector<HTMLButtonElement>(".hdr .close")!.click();
  });
  await page.keyboard.press("Escape");
  await expect(page.locator(".pbar")).toBeVisible();
  expect(await count(page, "info_confirm")).toBe(1);
  expect(await count(page, "info_cancel")).toBe(0);
  await open(page, "scene=states&lang=en");
  await page.locator(".top [aria-haspopup]").click();
  await page.locator(".menu .mi").nth(2).click();
  await twice(page.locator(".modal .btn-p"));
  await expect.poll(() => count(page, "import_commit")).toBe(1);
});

test("editing a video URL invalidates both a pending reply and displayed qualities", async ({ page }) => {
  await open(page, "scene=states&lang=en");
  await page.locator(".top [aria-haspopup]").click();
  await page.locator(".menu .mi").nth(1).click();
  const url = page.locator(".modal input");
  const start = page.locator(".modal .btn-p");
  await url.fill("https://video.example.org/one");
  await url.press("Enter");
  await expect(page.locator(".modal .spin")).toBeVisible();
  await url.fill("https://video.example.org/two");
  await page.waitForTimeout(450); // mock probe resolves after 325 ms
  await expect(page.locator(".modal [role=radio]")).toHaveCount(0);
  await url.press("Enter");
  await expect(start).toHaveAttribute("aria-disabled", "false");
  await url.fill("https://video.example.org/three");
  await expect(start).toHaveAttribute("aria-disabled", "true");
  await start.evaluate((button: HTMLButtonElement) => button.click());
  expect(await count(page, "media_start")).toBe(0);
});

test("animation follows system preferences and the capsule realigns after resizing", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await open(page, "scene=states&lang=km");
  await page.locator(".rail .nav").last().click();
  const section = page.locator(".sbody");
  await expect(section).toHaveCSS("animation-name", "gdm-fade-in");
  await page.setViewportSize({ width: 480, height: 580 });
  await expect.poll(() => section.locator(".tabs").evaluateAll((groups) => groups.every((g) => {
    const cap = g.querySelector(".tabs-cap")!.getBoundingClientRect();
    const tab = g.querySelector("[aria-checked=true]")!.getBoundingClientRect();
    return Math.abs(cap.left - tab.left) < 1 && Math.abs(cap.width - tab.width) < 1;
  }))).toBe(true);
  await page.emulateMedia({ reducedMotion: "reduce" });
  await expect(section).toHaveCSS("animation-name", "none");
  expect(await section.locator(".toggle").first().evaluate((el) => getComputedStyle(el, "::after").transitionDuration)).toBe("0s");
});
