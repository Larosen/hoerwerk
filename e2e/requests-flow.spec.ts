import { expect, test, type Page } from "@playwright/test";

// The "Anfragen" button and what deleting a request leaves behind. Answers are simulated in the browser.

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };
declare const live: { ok: boolean };

async function open(page: Page, path: string): Promise<string[]> {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error" && !/status of (400|404|409|429|500)|ERR_FAILED/.test(m.text())) errors.push(m.text()); });
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
  await page.goto(path);
  await expect.poll(() => page.evaluate(() => live.ok), { message: "Live-Verbindung" }).toBe(true);
  return errors;
}

const book = (n: number, requested: string | null) => ({ asin: `B0FLOW000${n}`, title: `Flussbuch ${n}`, authors: ["Fia Fluss"], language: "german",
  source: "audible", region: "de", series: "Flussreihe", series_asin: "B0FLUSSREI", series_position: String(n), requested });
const LIST = { items: [], may_search: true, sees_all: true, pending: 0, interval: 6, quota: { limit: null, used: 0, left: null } };

async function mocks(page: Page, items: unknown[], keys: () => Record<string, string>): Promise<void> {
  await page.route("**/api/discover/genres", (r) => r.fulfill({ json: { genres: [] } }));
  await page.route("**/api/discover?*", (r) => r.fulfill({ json: { items, updated: 1_700_000_000, error: null, running: false } }));
  await page.route("**/api/book/detail?*", (r) => r.fulfill({ json: { book: { ...book(1, null), description: "" }, similar: [], region: "de" } }));
  await page.route("**/api/requests/keys", (r) => r.fulfill({ json: { keys: keys() } }));
}

test("„Anfragen“ gibt es wieder, wenn eine Anfrage fehlschlug oder das Buch nicht mehr da ist", async ({ page }) => {
  await page.setViewportSize({ width: 1400, height: 900 });
  const items = [book(1, "failed"), book(2, "available"), book(3, "searching")];
  await mocks(page, items, () => ({ "asin:B0FLOW0001": "failed", "asin:B0FLOW0002": "available", "asin:B0FLOW0003": "searching" }));
  await page.route(/\/api\/requests(\?.*)?$/, (r) => r.fulfill({ json: LIST }));
  await page.route("**/api/search/series", (r) => r.fulfill({ json: { series: { asin: "B0FLUSSREI", title: "Flussreihe", region: "de" }, books: items } }));
  const errors = await open(page, "/discover");
  const cards = page.locator("#discoverList .suggestion");
  await expect(cards).toHaveCount(3);
  await expect(cards.nth(0).getByRole("button", { name: "Anfragen" })).toBeVisible();
  await expect(cards.nth(1).getByRole("button", { name: "Anfragen" })).toBeVisible();
  await expect(cards.nth(2).locator(".rtag")).toHaveText("Wird gesucht");
  await page.locator("#bookDetail").getByRole("button", { name: /Ganze Reihe/ }).click();
  const rows = page.locator("#seriesDialog .series-vol");
  await expect(rows).toHaveCount(3);
  await expect(rows.locator("input:disabled")).toHaveCount(1);                       // only the one under way
  expect(errors).toEqual([]);
});

test("Nach dem Löschen ist „Anfragen“ sofort wieder da; bleibt der Download, sagt es die Meldung", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  let deleted = false;
  const req = { id: 3, book: book(1, null), status: "downloading", created: 1, updated: 1, mine: true, history: [] };
  await mocks(page, [book(1, "downloading")], (): Record<string, string> => (deleted ? {} : { "asin:B0FLOW0001": "downloading" }));
  await page.route(/\/api\/requests(\?.*)?$/, (r) => r.fulfill({ json: { ...LIST, items: deleted ? [] : [req] } }));
  await page.route("**/api/requests/3", (r) => {
    deleted = true;
    return r.fulfill({ json: { ok: true, deleted: 1, warning: "SABnzbd antwortet nicht – später" } });
  });
  const errors = await open(page, "/discover");
  const card = page.locator("#discoverList .suggestion").first();
  await expect(card.locator(".rtag")).toHaveText("Lädt");
  await page.evaluate(() => (window as unknown as { setView: (v: string) => void }).setView("requests"));
  await page.locator("li.request").getByRole("button", { name: "Abbrechen und löschen" }).click();
  await page.locator("#confirmOk").click();
  await expect(page.locator("#toast")).toContainText("SABnzbd antwortet nicht");
  await page.evaluate(() => (window as unknown as { setView: (v: string) => void }).setView("discover"));
  await expect(card.getByRole("button", { name: "Anfragen" })).toBeVisible();
  expect(errors).toEqual([]);
});
