import { expect, test, type Page } from "@playwright/test";

// The detail column of a library book when the shop can't help: gone for good is not "just now", and what the
// book's own files know is shown instead.

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };
const book = { path: "Vera Vorlage/Die Insel", title: "Die Insel", authors: ["Vera Vorlage"], series: null, series_position: null,
  asin: "B0EXAMPLE1", files: 1, format: "m4b", cover: false, unabridged: false, mtime: 1 };
const known = { description: "Eine Insel taucht im Nebel auf.", narrators: ["Uwe Umsetzer"], publisher: "Nebelhorn",
  release_date: "2019", runtime_min: 312 };

async function openBook(page: Page, status: number, body: Record<string, unknown>): Promise<string[]> {
  const asked: string[] = [];
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 1, books: [book] } }));
  await page.route("**/api/book/detail?*", (r) => { asked.push(r.request().url()); return r.fulfill({ status, json: body }); });
  await page.goto("/");
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await page.locator(".lib-row .lib-title, .lib-row").first().click();
  return asked;
}

const facts = (page: Page) => page.locator("#bookDetail dl.leaders");

test("Details: der Shop führt das Buch nicht mehr – gesagt, und die Angaben der Datei stehen da", async ({ page }) => {
  const asked = await openBook(page, 404, { gone: true, error: "Audible führt dieses Buch nicht mehr", book: known });
  const column = page.locator("#bookDetail");
  await expect(column).toContainText("Audible führt dieses Buch nicht mehr");
  await expect(column).not.toContainText("gerade nicht geladen");
  await expect(column.locator(".detail-blurb")).toHaveText(known.description);
  await expect(column).toContainText("Uwe Umsetzer");
  await expect(facts(page)).toContainText("Nebelhorn");
  await expect(facts(page)).toContainText("2019");
  await expect(facts(page)).toContainText("5 h 12 min");
  expect(asked[0]).toContain("path=Vera%20Vorlage%2FDie%20Insel");
});

test("Details: Shop nicht erreichbar – Angaben der Datei, ohne „führt nicht mehr“", async ({ page }) => {
  await openBook(page, 502, { error: "api.audible.de: HTTP Error 503", book: known });
  const column = page.locator("#bookDetail");
  await expect(column.locator(".detail-blurb")).toHaveText(known.description);
  await expect(facts(page)).toContainText("Nebelhorn");
  await expect(column).not.toContainText("nicht mehr");
});

test("Details: nicht erreichbar und nichts in der Datei – „gerade nicht geladen“", async ({ page }) => {
  await openBook(page, 502, { error: "api.audible.de: HTTP Error 503" });
  await expect(page.locator("#bookDetail")).toContainText("Die Beschreibung konnte gerade nicht geladen werden.");
});
