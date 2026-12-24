import { expect, test, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { mkdirSync, renameSync } from "node:fs";
import { join } from "node:path";

// What a person decided holds: a book matched anew does not lose its series unseen (the form shows it, each hit offers
// to keep it), and a finding about a shared ASIN names the other book and opens it.

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };
const ROOT = process.env.E2E_ROOT || "e2e/.run";
declare const live: { ok: boolean };

async function open(page: Page): Promise<string[]> {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error" && !/status of (400|404|500)|ERR_FAILED/.test(m.text())) errors.push(m.text()); });
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
  await page.goto("/");
  await expect.poll(() => page.evaluate(() => live.ok), { message: "Live-Verbindung" }).toBe(true);
  return errors;
}

async function api(page: Page, method: "get" | "post", path: string, data?: unknown): Promise<any> {
  const res = await page.request[method](path, { headers: OWN, data });
  expect(res.status(), path).toBe(200);
  return res.json();
}

/** A filed book that is volume 3 of a series, taken up for a correction: the id of its job, waiting for a choice. */
async function correction(page: Page, title: string): Promise<string> {
  const dir = join(ROOT, "incoming", `Rita Reihe - ${title}`);
  mkdirSync(dir, { recursive: true });
  execFileSync("ffmpeg", ["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=1",
    "-metadata", "artist=Rita Reihe", "-metadata", `album=${title}`, join(dir, "01.mp3")]);
  renameSync(dir, join(ROOT, "inbox", `Rita Reihe - ${title}`));
  await api(page, "post", "/api/audiobooks/scan", {});
  const path = async (): Promise<string | undefined> =>
    (await api(page, "get", "/api/library/books?limit=500")).books.find((b: any) => b.title === title)?.path;
  const job = (id: string): Promise<any> => api(page, "get", `/api/audiobooks/${id}`);
  const takeUp = async (): Promise<string> => {
    const id = (await api(page, "post", "/api/library/correct", { path: await path() })).id;
    await expect.poll(async () => (await job(id)).status, { timeout: 40_000 }).toBe("review");
    return id;
  };
  await expect.poll(path, { timeout: 40_000 }).toBeTruthy();
  const first = await takeUp();
  await api(page, "post", `/api/audiobooks/${first}/manual`,
    { title, authors: ["Rita Reihe"], series: `Die ${title}-Reihe`, series_position: "3" });
  await expect.poll(async () => (await job(first)).status, { timeout: 40_000 }).toBe("done");
  return takeUp();
}

test("Neu zuordnen: die Reihe steht im Formular und lässt sich beim Treffer behalten", async ({ page }) => {
  const errors = await open(page);
  const id = await correction(page, "Nordlicht");
  // the shops are not reachable here: two hits are put to the waiting job, one with a series of its own
  const hit = (n: number, series: string | null) => ({ id: `hit-${n}`, asin: null, source: "dnb", title: `Treffer ${n}`,
    authors: ["Rita Reihe"], series, series_position: series ? "1" : null });
  await page.route(/\/api\/audiobooks(\?.*)?$/, async (r) => {
    const json = await (await r.fetch()).json();
    for (const j of json.jobs) if (j.id === id) { j.candidates = [hit(1, null), hit(2, "Andere Reihe")]; j.candidate_count = 2; }
    await r.fulfill({ json });
  });
  await page.route("**/api/events*", (r) => r.abort());
  const sent: any[] = [];
  await page.route(`**/api/audiobooks/${id}/choose`, (r) => { sent.push(r.request().postDataJSON()); return r.fulfill({ json: {} }); });
  await page.goto("/books");
  await page.locator("#bookFilter").getByRole("button", { name: /Zu prüfen/ }).click();
  const card = page.locator(`#bookList .book[data-job="${id}"]`);
  const hits = card.locator(".cands .cand");
  const tick = (n: number) => hits.nth(n).getByRole("checkbox", { name: "Reihe behalten: Die Nordlicht-Reihe, Folge 3" });
  await expect(tick(0)).toBeChecked();                     // the hit names no series: kept unless unticked
  await expect(tick(1)).not.toBeChecked();                 // the hit has its own: that one unless ticked
  await tick(1).check();
  await hits.nth(1).getByRole("button", { name: "Übernehmen" }).click();
  await expect.poll(() => sent.length).toBe(1);
  expect(sent[0].keep_series).toBe(true);
  await tick(0).uncheck();
  await hits.nth(0).getByRole("button", { name: "Übernehmen" }).click();
  await expect.poll(() => sent.length).toBe(2);
  expect(sent[1].keep_series).toBe(false);

  await card.getByRole("button", { name: "Selbst eintragen …" }).click();
  const d = page.locator("#manualDialog");
  await expect(d.locator("[name=series]")).toHaveValue("Die Nordlicht-Reihe");
  await expect(d.locator("[name=series_position]")).toHaveValue("3");
  await d.getByRole("button", { name: "Abbrechen" }).click();
  await hits.nth(0).getByRole("button", { name: "Bearbeiten …" }).click();   // a hit without a series: the old one, too
  await expect(d.locator("[name=series]")).toHaveValue("Die Nordlicht-Reihe");
  await d.getByRole("button", { name: "Abbrechen" }).click();
  await hits.nth(1).getByRole("button", { name: "Bearbeiten …" }).click();
  await expect(d.locator("[name=series]")).toHaveValue("Andere Reihe");
  await d.getByRole("button", { name: "Abbrechen" }).click();

  await page.setViewportSize({ width: 390, height: 800 });
  await expect(tick(0)).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);
  await page.screenshot({ path: join(ROOT, "series-phone.png"), fullPage: true });
  await api(page, "post", `/api/audiobooks/${id}/cancel`, {});
  expect(errors).toEqual([]);
});

test("Dieselbe ASIN: der Hinweis nennt das andere Buch und öffnet es", async ({ page }) => {
  const errors = await open(page);
  const book = (title: string) => ({ path: `Vera Vorlage/${title}`, title, authors: ["Vera Vorlage"], series: null,
    series_position: null, asin: null, format: "m4b", files: 1 });
  const idle = { running: false, done: 0, total: 0, changed: 0, failed: 0 };
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 1, offset: 0, books: [
    { ...book("Wanderjahre"), findings: ["asin_shared"], clash: [book("Wanderjahre zweiter Teil")] }] } }));
  await page.route("**/api/library/check", (r) => r.fulfill({ json: { running: false, done: 2, total: 2, checked: 2, books: 2,
    tiles: [{ key: "match", count: 1 }], autofix: { running: false, done: 0, total: 0, settled: 0 }, chapters: idle, enrich: idle } }));
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  const row = page.locator(".lib-why").first();
  await expect(row).toContainText("Dieselbe ASIN wie „Wanderjahre zweiter Teil“");
  await row.getByRole("button", { name: "„Wanderjahre zweiter Teil“ ansehen" }).click();
  await expect(page.getByRole("heading", { name: "Wanderjahre zweiter Teil" })).toBeVisible();
  await page.setViewportSize({ width: 390, height: 800 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);
  await page.screenshot({ path: join(ROOT, "clash-phone.png") });
  expect(errors).toEqual([]);
});
