// SPDX-License-Identifier: RPL-1.5
import { expect, test } from "@playwright/test";
import { fileURLToPath } from "node:url";

const file = (path: string) => fileURLToPath(new URL("../" + path, import.meta.url));

for (const lang of ["km", "en"]) {
  test(`Setup keeps Retry and Open accessible with long instructions (${lang})`, async ({ page }) => {
    await page.setViewportSize({ width: 760, height: 480 });
    await page.route("http://setup.test/**", (route) => {
      const name = new URL(route.request().url()).pathname.slice(1);
      const path = name === "tokens.css" ? "src/styles/tokens.css"
        : name === "logo.png" ? "public/gdm-icon-256.png"
        : name.startsWith("fonts/") ? "public/" + name : "crates/gdm-setup/ui/" + name;
      return route.fulfill({ path: file(path) });
    });
    await page.addInitScript(() => { Object.assign(window, { ipc: { postMessage() {} } }); });
    await page.goto("http://setup.test/index.html");
    const send = (event: Record<string, unknown>) => page.evaluate((e) => {
      (window as unknown as { gdm: (event: unknown) => void }).gdm(e);
    }, event);
    const browsers = ["Chrome", "Edge", "Firefox", "Brave", "Vivaldi", "Opera"].map((name) => ({ name, key: name.toLowerCase(), soon: name === "Firefox" }));
    await send({ t: "hello", lang, version: "1.0.0", dir: "C:/Users/" + "a".repeat(65), installed: false, browsers, payload: true });
    await page.evaluate(() => document.fonts.ready);
    await expect(page.locator("#go")).toBeInViewport({ ratio: 1 });
    await page.locator("#go").click();
    await send({ t: "failed", error: "path/".repeat(240) });
    await expect(page.locator("#retry")).toBeInViewport({ ratio: 1 });
    await page.locator("#retry").click();
    await send({ t: "done" });
    const last = page.locator("[data-browser=opera]");
    await last.focus();
    await last.press("Enter");
    await expect(last).toBeFocused();
    await expect(page.locator("[data-browser=firefox]")).toBeDisabled(); // not on AMO yet: no dead store page
    await send({ t: "guide", b: "chrome", page: "" });
    await expect(page.locator(".how li")).toHaveCount(2);
    await send({ t: "guide", b: "opera", page: "opera://extensions" });
    await expect(page.locator(".how li")).toHaveCount(4);
    await expect(page.locator(".how code")).toHaveText("opera://extensions");
    await expect(page.locator(".how li").first()).toContainText("Opera");
    await expect(page.locator(".brow.now")).toContainText("Opera");
    expect(await page.locator(".brow b").evaluateAll((l) => l.filter((e) => e.scrollWidth > e.clientWidth).map((e) => e.textContent))).toEqual([]);
    await expect(page.locator(".how")).toBeInViewport({ ratio: 1 });
    await expect(page.locator("#open")).toBeInViewport({ ratio: 1 });
    expect(await page.locator("main").evaluate((e) => [e.scrollWidth - e.clientWidth, e.scrollHeight - e.clientHeight])).toEqual([0, 0]);
    await page.locator("#open").click();
  });
}

test("the extension popup wraps a long host and respects hidden controls", async ({ page }) => {
  await page.setViewportSize({ width: 340, height: 500 });
  await page.route("http://extension.test/**", (route) => {
    const name = new URL(route.request().url()).pathname.slice(1);
    if (name !== "popup.html" && name !== "popup.css") return route.fulfill({ status: 204 });
    return route.fulfill({ path: file("extension/static/" + name) });
  });
  await page.goto("http://extension.test/popup.html");
  await page.locator("#site").evaluate((e) => { e.textContent = "Pause on " + "x".repeat(61) + ".example.org"; });
  await expect(page.locator("#vrow")).toBeHidden();
  expect(await page.locator("html").evaluate((e) => e.scrollWidth)).toBe(340);
  await page.keyboard.press("Tab");
  await expect(page.locator("#catch")).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(page.locator("#site")).toBeFocused();
});
