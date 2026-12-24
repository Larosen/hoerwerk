import { expect, test, type Page } from "@playwright/test";

// The form "Selbst eintragen": what it sends about a series that it filled in by itself. Answers are simulated.

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };
declare function manualBook(j: object): void;

async function sent(page: Page, seriesBefore: object | null, change: (page: Page) => Promise<void>): Promise<Record<string, unknown>> {
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
  let body: Record<string, unknown> = {};
  await page.route("**/api/audiobooks/own1/manual", (r) => { body = r.request().postDataJSON() as Record<string, unknown>; return r.fulfill({ json: {} }); });
  await page.goto("/books");
  await page.waitForLoadState("load");
  await page.evaluate((before) => { manualBook({ id: "own1", rel: "A/Buch", name: "Buch", status: "review", origin: "library", hints: { title: "Buch", author: "A" }, series_before: before }); }, seriesBefore);
  await expect(page.locator("#manualDialog")).toBeVisible();
  await change(page);
  await page.locator("#manualForm button[value=save]").click();
  await expect(page.locator("#manualDialog")).toBeHidden();
  return body;
}

test("Selbst eintragen: eine vorausgefüllte Serie, die man löscht, bleibt weg", async ({ page }) => {
  const body = await sent(page, { series: "Die Reihe", series_position: "2" }, async (p) => {
    await expect(p.locator("#manualForm input[name=series]")).toHaveValue("Die Reihe");
    await p.locator("#manualForm input[name=series]").fill("");
  });
  expect(body.series).toBeNull();
});

test("Selbst eintragen: ein Serienfeld, das leer war, sagt nichts", async ({ page }) => {
  expect((await sent(page, null, async () => { /* nothing typed */ })).series).toBe("");
});
