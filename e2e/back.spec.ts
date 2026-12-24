import { expect, test, type Page } from "@playwright/test";

// The browser's "back" (the phone's back gesture) closes what lies on top of the page – the book sheet, a dialog,
// a question above the sheet – and stays on the page. Closing by button leaves no dead step behind.
// Answers are simulated in the browser (page.route).

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };
declare const live: { ok: boolean };

const idle = { running: false, done: 0, total: 0, changed: 0, failed: 0 };
const mk = (n: number) => ({ path: `Nela Brink/Band ${n}`, title: `Uferlicht ${n}`, authors: ["Nela Brink"], series: null, series_position: null,
  asin: null, format: "m4b", files: 1, mtime: 1, cover: false, findings: [] });

async function open(page: Page, width = 390): Promise<void> {
  await page.setViewportSize({ width, height: 800 });
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
  await page.route(/\/api\/library\/books\?/, (r) => r.fulfill({ json: { total: 40, offset: 0, books: Array.from({ length: 40 }, (_, i) => mk(i + 1)) } }));
  await page.route("**/api/library/check", (r) => r.fulfill({ json: { running: false, done: 40, total: 40, checked: 40, books: 40, tiles: [],
    autofix: { running: false, done: 0, total: 0, settled: 0 }, chapters: idle, enrich: idle } }));
  await page.goto("/discover");
  await expect.poll(() => page.evaluate(() => live.ok), { message: "Live-Verbindung" }).toBe(true);
  await page.locator("nav.tabs, .topbar").first().waitFor();
  await page.evaluate(() => (window as unknown as { navigate(p: string): void }).navigate("/books"));
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await expect(page.locator("#libRows .lib-open").first()).toBeVisible();
}

const sheet = (page: Page) => page.locator("#bookDetail");
const openBook = (page: Page, n = 1) => page.locator("#libRows .lib-open", { hasText: new RegExp(`^Uferlicht ${n}$`) }).click();
const path = (page: Page) => new URL(page.url()).pathname;
/** Nothing is left above the page. */
const onPage = async (page: Page, where: string) => {
  await expect.poll(() => path(page)).toBe(where);
  await expect(sheet(page)).toBeHidden();
  await expect(page.locator("dialog[open]")).toHaveCount(0);
  await expect.poll(() => page.evaluate(() => (history.state as { layer?: number } | null)?.layer ?? 0)).toBe(0);
};

for (const width of [390, 900]) {
  test(`Zurück schließt das Buchblatt und bleibt auf der Seite (${width} px)`, async ({ page }) => {
    await open(page, width);
    await openBook(page, 9);
    await expect(sheet(page)).toBeVisible();
    await page.goBack();
    await onPage(page, "/books");
    await page.goBack();                                  // the next step is the page before
    await onPage(page, "/discover");
  });
}

test("Am Knopf und mit Escape geschlossen: danach führt Zurück direkt zur vorigen Seite", async ({ page }) => {
  await open(page);
  for (const close of ["button", "escape", "button"]) {
    await openBook(page);
    await expect(sheet(page)).toBeVisible();
    if (close === "button") await sheet(page).getByRole("button", { name: "Schließen" }).click();
    else await page.keyboard.press("Escape");
    await onPage(page, "/books");
  }
  await page.goBack();
  await onPage(page, "/discover");
});

test("Die Liste bleibt, wo sie war: Blatt öffnen und mit Zurück oder am Knopf schließen", async ({ page }) => {
  await open(page);
  await page.locator("#libRows .lib-open").nth(30).scrollIntoViewIfNeeded();
  const y = await page.evaluate(() => window.scrollY);
  expect(y).toBeGreaterThan(300);
  for (const close of ["back", "button"]) {
    await page.locator("#libRows .lib-open").nth(30).click();
    await expect(sheet(page)).toBeVisible();
    if (close === "back") await page.goBack(); else await sheet(page).getByRole("button", { name: "Schließen" }).click();
    await onPage(page, "/books");
    await expect.poll(() => page.evaluate(() => window.scrollY)).toBe(y);
  }
});

test("Rückfrage über dem Blatt: Zurück schließt erst sie (als Nein), dann das Blatt", async ({ page }) => {
  await open(page);
  let deleted = 0;
  await page.route("**/api/library/book?*", (r) => { deleted++; return r.fulfill({ json: {} }); });
  await page.route("**/api/book/detail?*", (r) => r.fulfill({ status: 404, json: { error: "x" } }));
  await openBook(page);
  await page.evaluate(() => { void (window as unknown as { confirmBox(t: string): Promise<boolean> }).confirmBox("Wirklich?").then((ok) => { document.body.dataset.answer = String(ok); }); });
  await expect(page.locator("#confirmDialog")).toBeVisible();
  await page.goBack();
  await expect(page.locator("#confirmDialog")).toBeHidden();
  await expect(sheet(page)).toBeVisible();
  await expect(page.locator("body")).toHaveAttribute("data-answer", "false");
  await page.goBack();
  await onPage(page, "/books");
  await page.goBack();
  await onPage(page, "/discover");
  expect(deleted).toBe(0);
});

test("Ein Dialog (auch an breiten Bildschirmen): Zurück schließt ihn, danach ist kein Schritt übrig", async ({ page }) => {
  await open(page, 1280);
  await page.locator("#uploadBtn").evaluate((b) => (b as HTMLButtonElement).click());
  await expect(page.locator("#uploadDialog")).toBeVisible();
  await page.goBack();
  await onPage(page, "/books");
  await page.goBack();
  await onPage(page, "/discover");
});

test("Neu geladen mit offenem Blatt: die Seite kommt, Zurück führt sofort zur vorigen", async ({ page }) => {
  await open(page);
  await openBook(page);
  await expect(sheet(page)).toBeVisible();
  await page.reload();
  await onPage(page, "/books");
  await page.goBack();
  await onPage(page, "/discover");
});

test("Aus dem Blatt auf eine andere Seite: Zurück führt zur Seite davor, ohne leeren Schritt", async ({ page }) => {
  await open(page);
  await openBook(page);
  await page.evaluate(() => (window as unknown as { navigate(p: string): void }).navigate("/requests"));
  await expect.poll(() => path(page)).toBe("/requests");
  await page.goBack();
  await onPage(page, "/books");
  await page.goBack();
  await onPage(page, "/discover");
});

test("Ungespeicherte Einstellungen: Zurück fragt, noch einmal Zurück heißt nein, Verwerfen führt zurück", async ({ page }) => {
  await open(page);
  await page.evaluate(() => (window as unknown as { navigate(p: string): void }).navigate("/settings/general"));
  const field = page.locator("#settingsForm [name=public_url]");
  await expect(field).toBeEditable();
  await field.fill("https://hoeren.example.org");
  await page.goBack();
  await expect(page.locator("#confirmDialog")).toBeVisible();
  await page.goBack();                                    // back on the question: no
  await expect(page.locator("#confirmDialog")).toBeHidden();
  await expect.poll(() => path(page)).toBe("/settings/general");
  await expect(field).toHaveValue("https://hoeren.example.org");
  await page.goBack();
  await page.locator("#confirmDialog").getByRole("button", { name: "Verwerfen" }).click();
  await onPage(page, "/books");
  await page.goBack();
  await onPage(page, "/discover");
});

test("Meldet der Browser den Schritt zurück nicht, geht es trotzdem weiter", async ({ page }) => {
  await open(page);
  await openBook(page);
  await expect(sheet(page)).toBeVisible();
  await page.evaluate(() => { history.go = () => { /* no such step: no word */ }; });
  await sheet(page).getByRole("button", { name: "Schließen" }).click();
  await expect(sheet(page)).toBeHidden();
  await page.evaluate(() => (window as unknown as { navigate(p: string): void }).navigate("/requests"));
  await expect.poll(() => path(page), { timeout: 5000 }).toBe("/requests");
});
