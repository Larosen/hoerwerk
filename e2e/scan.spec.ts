import { expect, test, type Page, type Route } from "@playwright/test";

// The statistics page while sizes are still counted and media servers fail, and the library scan's warnings.
// Answers are changed in the browser (page.route) – the server stays untouched.

declare function navigate(path: string): void;

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };

async function open(page: Page, path: string): Promise<string[]> {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
  await page.goto(path);
  return errors;
}

const isStats = (url: URL) => url.pathname === "/api/stats";
/** The server's own answer with some things replaced. */
async function changed(route: Route, change: (json: any) => void): Promise<void> {
  const response = await route.fetch();
  const json = await response.json();
  change(json);
  await route.fulfill({ response, json });
}
const size = (page: Page) => page.locator("#statsFacts dt:text-is('Speicher der angefragten Hörbücher') + dd");

test("Statistics: a size still being counted says so and arrives without the page jumping", async ({ page }) => {
  let calls = 0;
  await page.route(isStats, (r) => changed(r, (d) => {
    calls += 1;
    d.total.bytes = calls < 3 ? 0 : 5 * 1024 * 1024;
    d.total.bytes_pending = calls < 3;
  }));
  const errors = await open(page, "/stats");
  await expect(size(page)).toHaveText("wird noch gezählt");
  // later rounds replace numbers only: never placeholders again
  await page.evaluate(() => {
    const w = window as unknown as { flickered: boolean };
    w.flickered = false;
    new MutationObserver(() => { if (document.querySelector("#statsTiles .skeleton")) w.flickered = true; })
      .observe(document.querySelector("#statsTiles")!, { childList: true });
  });
  await expect(size(page)).toHaveText(/5(,0)? MB/);
  expect(await page.evaluate(() => (window as unknown as { flickered: boolean }).flickered)).toBe(false);
  expect(errors).toEqual([]);
});

test("Statistics: another period does not show the old numbers, and its late failure is not the next one's", async ({ page }) => {
  const held: Route[] = [];
  await page.route(isStats, (r) => {
    const period = new URL(r.request().url()).searchParams.get("period");
    if (period === "365") return r.fallback();
    held.push(r);
  });
  const errors = await open(page, "/stats");
  await expect(page.locator("#statsTiles .stat-tile")).toHaveCount(4);
  await page.locator("#statsPeriod").getByText("30 Tage").click();
  await expect(page.locator("#statsTiles .skeleton")).toHaveCount(4);
  await expect(page.locator("#statsTiles .stat-tile")).toHaveCount(0);
  await expect(page.locator("#statsAccounts")).toBeHidden();
  // back to twelve months; then the 30 days fail
  await page.locator("#statsPeriod").getByText("12 Monate").click();
  await expect(page.locator("#statsTiles .stat-tile")).toHaveCount(4);
  await page.locator("#statsPeriod").getByText("90 Tage").click();       // placeholders are up, nothing answers yet
  await page.locator("#statsPeriod").getByText("12 Monate").click();
  await expect(page.locator("#statsTiles .stat-tile")).toHaveCount(4);
  await expect.poll(() => held.length).toBe(2);
  for (const r of held) await r.fulfill({ status: 500, json: { error: "Testfehler" } });
  await page.waitForTimeout(500);
  await expect(page.locator("#statsTiles .stat-tile")).toHaveCount(4);
  await expect(page.locator("#viewStats .load-error")).toHaveCount(0);
  await expect(page.locator(".toast-item")).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("Statistics: a media server that failed is named, also on a phone", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.route(isStats, (r) => changed(r, (d) => {
    d.listen_errors = ["Audiobookshelf antwortet nicht rechtzeitig – gezeigt wird der Stand vom 23.12.2026, 14:05"];
  }));
  const errors = await open(page, "/stats");
  await expect(page.locator("#statsListenErrors")).toContainText("Stand vom 23.12.2026");
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  expect(errors).toEqual([]);
});

test("Settings: a scan that changed nothing says why, one that could not read everything says how much", async ({ page }) => {
  let state: Record<string, unknown> = { error: "Die Bibliothek ist plötzlich leer (vorher 12 Hörbücher) – ist der Speicher eingebunden?", unreadable: 0 };
  await page.route((url) => url.pathname === "/api/library", (r) => changed(r, (d) => Object.assign(d, state)));
  await page.route("**/api/events*", (r) => r.abort());
  const errors = await open(page, "/settings/library");
  await expect(page.locator("#libraryInfo [role=alert]")).toContainText("plötzlich leer");
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  state = { error: null, unreadable: 2 };
  await page.reload();
  await expect(page.locator("#libraryInfo [role=status]")).toHaveText(/^2 Ordner waren nicht lesbar/);
  expect(errors).toEqual([]);
});

test("Statistics: a family member is told about their own media server, too", async ({ page, browser }) => {
  await open(page, "/");
  const family = { name: "statistik-gast", password: "Familie-Tisch-Kaffee-3" };
  await page.request.post("/api/users", { headers: OWN, data: { ...family, role: "user" } });
  const own = await browser.newPage({ viewport: { width: 390, height: 844 } });
  const errors: string[] = [];
  own.on("pageerror", (e) => errors.push(String(e)));
  expect((await own.request.post("/api/auth/login", { headers: OWN, data: { ...family, remember: false } })).status()).toBe(200);
  await own.route(isStats, (r) => changed(r, (d) => {
    d.me.listen = { seconds: 0, books: 0, finished: 0, last: null, linked: ["abs"], genres: [], errors: ["Audiobookshelf antwortet nicht rechtzeitig"] };
  }));
  await own.goto("/stats");
  await expect(own.locator("#statsListenErrors")).toHaveText("Audiobookshelf antwortet nicht rechtzeitig");
  await own.close();
});
