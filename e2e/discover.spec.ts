import { expect, test, type Page, type Route } from "@playwright/test";

// Entdecken and the detail column: answers that come late, fail or are old. Shop, media servers
// and slow answers are simulated in the browser (page.route) – the server stays untouched.

declare const live: { ok: boolean; handlers: Record<string, ((data: unknown) => void)[]> };
declare function navigate(path: string): void;

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };

async function open(page: Page, path: string): Promise<string[]> {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  const res = await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } });
  expect(res.status()).toBe(200);
  await page.goto(path);
  await expect.poll(() => page.evaluate(() => live.ok), { message: "Live-Verbindung" }).toBe(true);
  return errors;
}

const book = (n: number) => ({ asin: `B0TEST000${n}`, title: `Testbuch ${n}`, authors: ["Erika Erfunden"], narrators: [], source: "audible", language: "german" });
const answer = (items: unknown[], more = {}) => ({ json: { items, updated: 1_700_000_000, error: null, running: false, personal: false, linked: false, ...more } });
const isList = (url: URL) => url.pathname === "/api/discover";

test("Für dich: a failed list is not called one without suggestions", async ({ page }) => {
  await page.route(isList, (r) => r.fulfill(answer([], { error: "api.audible.de: HTTP Error 503" })));
  const errors = await open(page, "/discover");
  await expect(page.locator("#discoverList .empty")).toContainText("konnten gerade nicht geladen werden");
  expect(errors).toEqual([]);
});

test("Entdecken keeps asking after a failed poll, less often each time", async ({ page }) => {
  let calls = 0;
  await page.route(isList, (r) => {
    calls += 1;
    if (calls === 1) return r.fulfill(answer([], { running: true }));
    if (calls < 4) return r.fulfill({ status: 500, json: { error: "Testfehler" } });
    return r.fulfill(answer([book(1)]));
  });
  await page.clock.install();
  await open(page, "/discover");
  await expect.poll(() => calls).toBe(1);
  await page.clock.runFor(3_500);
  await expect.poll(() => calls).toBe(2);
  await page.clock.runFor(6_500);
  await expect.poll(() => calls).toBe(3);
  await page.clock.runFor(13_000);
  await expect(page.locator("#discoverList .s-title")).toHaveText(["Testbuch 1"]);
});

test("Nicht interessiert twice in a row keeps both; a refusal brings the book back", async ({ page }) => {
  await page.route(isList, (r) => r.fulfill(answer([book(1), book(2), book(3)])));
  await page.route("**/api/book/detail?*", (r) => r.fulfill({ status: 500, json: { error: "Testfehler" } }));
  const errors = await open(page, "/discover");
  await page.request.put("/api/auth/prefs", { headers: OWN, data: { hidden: [] } });
  await page.reload();
  const held: Route[] = [];
  const writes = (url: URL) => url.pathname.startsWith("/api/auth/prefs");
  await page.route(writes, (r) => { if (r.request().method() === "GET") return r.continue(); held.push(r); });
  const titles = page.locator("#discoverList .s-title");
  await expect(titles).toHaveCount(3);
  for (const n of [1, 2]) await page.locator(`#discoverList li[data-asin="B0TEST000${n}"]`).getByRole("button", { name: "Nicht interessiert" }).click();
  await expect.poll(() => held.length).toBe(2);
  for (const r of held.splice(0)) await r.continue();
  await expect.poll(async () => (await (await page.request.get("/api/auth/prefs")).json()).hidden.sort()).toEqual(["B0TEST0001", "B0TEST0002"]);
  await expect(titles).toHaveText(["Testbuch 3"]);
  await page.unroute(writes);
  await page.route(writes, (r) => r.request().method() === "GET" ? r.continue() : r.fulfill({ status: 500, json: { error: "Testfehler" } }));
  await page.locator(`#discoverList li[data-asin="B0TEST0003"]`).getByRole("button", { name: "Nicht interessiert" }).click();
  await expect(page.locator("#toast .toast-item.error")).toContainText("Testfehler");
  await expect(titles).toHaveText(["Testbuch 3"]);
  await page.request.put("/api/auth/prefs", { headers: OWN, data: { hidden: [] } });
  expect(errors).toEqual([]);
});

test("The detail column asks again after a few minutes and after the library changed", async ({ page }) => {
  let calls = 0;
  await page.route(isList, (r) => r.fulfill(answer([book(1)])));
  await page.route("**/api/book/detail?*", (r) => {
    calls += 1;
    return r.fulfill({ json: { book: { ...book(1), description: `Stand ${calls}` }, similar: [], region: "de" } });
  });
  await page.setViewportSize({ width: 390, height: 800 });
  await page.clock.install();
  const errors = await open(page, "/discover");
  const blurb = page.locator("#bookDetail .detail-blurb");
  const look = async (text: string) => {
    await page.locator("#discoverList .s-title").click();
    await expect(blurb).toHaveText(text);
    await page.locator("#bookDetail").getByRole("button", { name: "Schließen" }).click();
  };
  await look("Stand 1");
  await look("Stand 1");                        // just asked: from memory
  await page.clock.fastForward("06:00");
  await look("Stand 2");
  const stats = await (await page.request.get("/api/library/stats")).json();
  await page.evaluate((st) => live.handlers.library.forEach((fn) => fn(st)), stats);
  await look("Stand 3");
  expect(errors).toEqual([]);
});
