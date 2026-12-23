import { expect, test, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, renameSync } from "node:fs";
import { join } from "node:path";

const ROOT = process.env.E2E_ROOT || "e2e/.run";   // prepared by e2e/setup.mjs
const OWN = { "X-Requested-With": "Hoerwerk" };
const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const TEXTS = {
  de: { correct: "Korrigieren", back: "Zurück in die Bibliothek", gone: /Aus Eingang löschen|Ignorieren|Aus Liste entfernen|Abbrechen/, done: /Zurück in der Bibliothek/ },
  en: { correct: "Correct", back: "Back into the library", gone: /Delete from inbox|Ignore|Remove from list|Cancel/, done: /Back in the library/ },
};

/** A finished download, moved into the inbox in one step. */
function deliver(name: string, album: string): void {
  const tmp = join(ROOT, "incoming", name);
  mkdirSync(tmp, { recursive: true });
  execFileSync("ffmpeg", ["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=1.5", "-metadata", `album=${album}`,
    "-metadata", "artist=Nora Autorin", join(tmp, "01.mp3")]);
  chmodSync(tmp, 0o777);
  renameSync(tmp, join(ROOT, "inbox", name));
}

async function signIn(page: Page): Promise<void> {
  const res = await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } });
  expect(res.status()).toBe(200);
}

for (const [language, width] of [["de", 1280], ["en", 390]] as const) {
  test(`a book taken back offers only the way back, and says when that fails (${language}, ${width} px)`, async ({ page }) => {
    const t = TEXTS[language];
    const album = `Rueckweg ${language}`;
    await page.setViewportSize({ width, height: 900 });
    await signIn(page);
    expect((await page.request.put("/api/settings", { headers: OWN, data: { language } })).status()).toBe(200);
    try {
      deliver(`Nora Autorin - ${album}`, album);
      await page.request.post("/api/audiobooks/scan", { headers: OWN, data: {} });
      await page.goto("/books");
      const card = page.locator("#bookList > li", { hasText: album });
      const file = join(ROOT, "library", "Nora Autorin", album, `${album}.m4b`);
      await expect.poll(() => existsSync(file), { timeout: 40_000 }).toBe(true);
      await card.getByRole("button", { name: t.correct, exact: true }).click();
      await page.getByRole("dialog").getByRole("button", { name: t.correct, exact: true }).click();
      await expect.poll(() => existsSync(file)).toBe(false);
      const back = card.getByRole("button", { name: t.back });
      await expect(back).toBeVisible();
      await expect(card.getByRole("button", { name: t.gone })).toHaveCount(0);
      await page.screenshot({ path: `test-results/taken-${language}.png`, fullPage: true });
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);

      await page.route("**/api/audiobooks/*/cancel", (r) => r.fulfill({ status: 500, json: { error: "kaputt-42" } }));
      await back.click();
      await expect(page.locator("body")).toContainText("kaputt-42");
      expect(existsSync(file)).toBe(false);
      await expect(back).toBeVisible();
      await page.unroute("**/api/audiobooks/*/cancel");

      await back.click();
      await expect.poll(() => existsSync(file)).toBe(true);
      await page.locator("#bookFilter").getByRole("button", { name: /Aufträge|Jobs/ }).click();
      await expect(card).toContainText(t.done);
    } finally {
      await page.request.put("/api/settings", { headers: OWN, data: { language: "de" } });
    }
  });
}
