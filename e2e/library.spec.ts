import { expect, test, type Page } from "@playwright/test";

// Fixes of the inbox and library pages: the own-data dialog keeps what was typed, a batch names the books it could not
// take. Answers are simulated in the browser (page.route) – the server stays untouched.

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };
declare const live: { ok: boolean };
declare const books: { libPicked: Set<string> };

async function open(page: Page): Promise<string[]> {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error" && !/status of (400|404|500)|ERR_FAILED/.test(m.text())) errors.push(m.text()); });
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
  await page.goto("/");
  await expect.poll(() => page.evaluate(() => live.ok), { message: "Live-Verbindung" }).toBe(true);
  return errors;
}

test.describe.configure({ mode: "serial" });

const reviewJob = { id: "job9", source: "/inbox/Klara Klang - Eingabe", rel: "Klara Klang - Eingabe", name: "Klara Klang - Eingabe", origin: "inbox",
  status: "review", stage: "convert", message: "Bitte Treffer auswählen", progress: 0, files: ["a.m4b"], duration: 3600, hints: { title: "Eingabe" },
  candidates: [], match: null, region: "de", dest: null, error: null, converted_info: {}, duplicate: null };

async function reviewPage(page: Page): Promise<void> {
  await page.route(/\/api\/audiobooks(\?.*)?$/, (r) => r.fulfill({ json: { enabled: true, inbox: "/inbox", library: "/library", inbox_ok: true, library_ok: true,
    last_scan: 1, scan_note: "", waiting: [], jobs: [reviewJob], review: 1 } }));
  await page.route("**/api/events*", (r) => r.abort());
  await page.goto("/books");
  await page.locator("#bookFilter").getByRole("button", { name: /Zu prüfen/ }).click();
}

test("Selbst eintragen: nach einem Fehler bleibt der Dialog mit allem Getippten offen und nennt den Fehler", async ({ page }) => {
  const errors = await open(page);
  let calls = 0;
  await page.route("**/api/audiobooks/job9/manual", (r) => {
    calls += 1;
    return calls === 1
      ? r.fulfill({ status: 500, json: { error: "Tags konnten nicht geschrieben werden" } })
      : r.fulfill({ json: reviewJob });
  });
  await reviewPage(page);
  await page.locator("#bookList .book.review").getByRole("button", { name: "Selbst eintragen …" }).click();
  const d = page.locator("#manualDialog");
  await d.locator("[name=title]").fill("Mein eigener Titel");
  await d.locator("[name=description]").fill("Mühsam abgetippt");
  await d.locator("[name=title]").press("Enter");                         // Enter in a field does not close it either
  await expect(d).toBeVisible();
  await d.getByRole("button", { name: /Tags schreiben/ }).click();
  await expect(d.locator("#manualError")).toHaveText("Tags konnten nicht geschrieben werden");
  await expect(d).toBeVisible();
  await expect(d.locator("[name=title]")).toHaveValue("Mein eigener Titel");
  await expect(d.locator("[name=description]")).toHaveValue("Mühsam abgetippt");
  await d.getByRole("button", { name: /Tags schreiben/ }).click();        // the second try goes through and closes it
  await expect(d).not.toBeVisible();
  expect(calls).toBe(2);
  expect(errors).toEqual([]);
});

const mk = (n: number) => ({ path: `A/Buch ${n}`, title: `Buch ${n}`, authors: ["A"], series: null, series_position: null, asin: null, format: "m4b", files: 1, findings: ["no_asin"] });
const idle = { running: false, done: 0, total: 0, changed: 0, failed: 0 };

async function libraryPage(page: Page): Promise<void> {
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 2, offset: 0, books: [mk(1), mk(2)] } }));
  await page.route("**/api/library/check", (r) => r.fulfill({ json: { running: false, done: 2, total: 2, checked: 2, books: 2, tiles: [{ key: "chapters", count: 2 }],
    autofix: { running: false, done: 0, total: 0, settled: 0 }, chapters: idle, enrich: idle } }));
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
}

test("Kapitel-Stapel: ein verschwundenes Buch wird beim Namen genannt und bleibt angehakt, die anderen laufen", async ({ page }) => {
  const errors = await open(page);
  await page.route("**/api/library/chapters", (r) => r.fulfill({ json: { changed: 1, total: 1, rows: [{ from: "Buch001", to: "Kapitel 1", why: "" }] } }));
  await page.route("**/api/library/chapters/batch", (r) => r.fulfill({ json: { added: 1, chapters: { ...idle, running: true, total: 1 },
    failed: [{ path: "A/Buch 2", error: "Ordner nicht in der Bibliothek gefunden" }] } }));
  await libraryPage(page);
  const boxes = page.locator(".lib-row .lib-check input");
  await boxes.nth(0).check();
  await boxes.nth(1).check();
  await page.locator("#libBar").getByRole("button", { name: "Kapitel", exact: true }).click();
  await page.locator("#chaptersDialog").getByRole("button", { name: "Umbenennung anwenden" }).click();
  await expect(page.locator("#toast")).toContainText("Buch 2: Ordner nicht in der Bibliothek gefunden");
  await expect(page.locator("#toast")).toContainText("Kapitel von 1 Hörbuch werden im Hintergrund umbenannt");
  await expect.poll(() => page.evaluate(() => [...books.libPicked])).toEqual(["A/Buch 2"]);
  expect(errors).toEqual([]);
});

test("Ergänzen-Stapel: ein verschwundenes Buch wird beim Namen genannt, bleibt angehakt, der Dialog bleibt offen", async ({ page }) => {
  const errors = await open(page);
  await page.route("**/api/library/enrich", (r) => r.fulfill({ json: { status: "ready", match: { title: "Buch", source: "audible" },
    changes: [{ field: "release_date", label: "Jahr", to: "2016" }] } }));
  await page.route("**/api/library/enrich/batch", (r) => r.fulfill({ json: { added: 1, enrich: { ...idle, running: true, total: 1 },
    failed: [{ path: "A/Buch 2", error: "Ordner nicht in der Bibliothek gefunden" }] } }));
  await libraryPage(page);
  const boxes = page.locator(".lib-row .lib-check input");
  await boxes.nth(0).check();
  await boxes.nth(1).check();
  await page.locator("#libBar").getByRole("button", { name: "Ergänzen", exact: true }).click();
  const dialog = page.locator("#enrichDialog");
  await expect(dialog.locator(".enrich-list .plus").first()).toHaveText("2016");
  await dialog.getByRole("button", { name: "Ergänzen", exact: true }).click();
  await expect(page.locator("#toast")).toContainText("Buch 2: Ordner nicht in der Bibliothek gefunden");
  await expect(dialog).toBeVisible();
  await expect.poll(() => page.evaluate(() => [...books.libPicked])).toEqual(["A/Buch 2"]);
  expect(errors).toEqual([]);
});

test("Eigenes Cover: nach dem Hochladen zeigt die Bibliothek das neue Bild, nicht das alte aus dem Browser-Cache", async ({ page }) => {
  // a real book on the real server: an M4B with a picture in its folder, read in with old dates
  const { execFileSync } = await import("node:child_process");
  const { mkdirSync, utimesSync, writeFileSync } = await import("node:fs");
  const { join } = await import("node:path");
  const folder = join(process.env.E2E_ROOT || "e2e/.run", "library", "Cora Cover", "Neues Bild");
  mkdirSync(folder, { recursive: true });
  const picture = (color: string, size: number) => execFileSync("ffmpeg", ["-nostdin", "-v", "error", "-f", "lavfi",
    "-i", `color=c=${color}:s=${size}x${size}`, "-frames:v", "1", "-f", "image2", "-c:v", "png", "-"]);
  execFileSync("ffmpeg", ["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=1", "-c:a", "aac",
    "-metadata", "album=Neues Bild", "-metadata", "artist=Cora Cover", "-f", "mp4", join(folder, "Neues Bild.m4b")]);
  writeFileSync(join(folder, "cover.png"), picture("red", 8));
  for (const f of ["Neues Bild.m4b", "cover.png"]) utimesSync(join(folder, f), 1_600_000_000, 1_600_000_000);
  const errors = await open(page);
  await page.request.post("/api/library/scan", { headers: OWN });
  await expect.poll(async () => (await (await page.request.get("/api/library/books?q=Neues%20Bild")).json()).total, { timeout: 30_000 }).toBe(1);

  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  const row = page.locator(".lib-row", { hasText: "Neues Bild" });
  const shown = () => row.locator("img.thumb").evaluate((i: HTMLImageElement) => i.complete ? i.naturalWidth : 0);
  await expect.poll(shown).toBe(8);                                           // the old picture, now in the browser's cache

  await row.locator(".lib-actions").getByRole("button", { name: "Weitere Aktionen" }).click();
  const [chooser] = await Promise.all([page.waitForEvent("filechooser"), page.getByRole("menuitem", { name: "Eigenes Cover …" }).click()]);
  await chooser.setFiles({ name: "neu.png", mimeType: "image/png", buffer: picture("blue", 16) });
  await expect(page.locator("#toast")).toContainText("Cover gespeichert");
  await expect.poll(shown).toBe(16);                                          // the new one, not the cached old one
  // the details show it too
  await row.locator(".lib-open").click();
  await expect.poll(() => page.locator("#bookDetail img").first().evaluate((i: HTMLImageElement) => i.complete ? i.naturalWidth : 0)).toBe(16);
  // once more on a phone, on the shelf: the next picture replaces this one as well
  await page.evaluate(() => localStorage.setItem("br:libraryView", JSON.stringify("regal")));
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/books");
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await expect.poll(shown).toBe(16);
  await row.getByRole("button", { name: "Weitere Aktionen" }).click();
  const [again] = await Promise.all([page.waitForEvent("filechooser"), page.getByRole("menuitem", { name: "Eigenes Cover …" }).click()]);
  await again.setFiles({ name: "neuer.png", mimeType: "image/png", buffer: picture("green", 24) });
  await expect.poll(shown).toBe(24);
  expect(errors).toEqual([]);
});

test("„Alle auswählen“ verspricht Löschen nur, wo es danach auch angeboten wird", async ({ page }) => {
  await open(page);
  const list = Array.from({ length: 30 }, (_, i) => ({ path: `A/Buch ${i}`, title: `Buch ${i}`, authors: ["A"], series: null, series_position: null,
    asin: null, format: "m4b", files: 1 }));
  let total = 30;
  await page.route(/\/api\/library\/books\?/, (r) => r.fulfill({ json: { total, books: list.slice(0, 2) } }));
  await page.route("**/api/events*", (r) => r.abort());
  await page.goto("/books");
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await page.locator("#libRows .lib-check input").first().check();
  // all 30 of 30: "Löschen" is locked for that – the question must not offer it
  await page.locator("#libBar").getByRole("button", { name: "Alle (30)" }).click();
  await expect(page.locator("#confirmText")).toHaveText("Alle 30 Treffer auswählen?");
  await page.locator("#confirmDialog").getByRole("button", { name: "Abbrechen" }).click();
  // a part of a larger library (a search): deleting them all at once is possible, and it says so
  total = 3;
  await page.getByRole("searchbox", { name: "Bibliothek durchsuchen" }).fill("Buch");
  await expect(page.locator("#libRows .lib-check input").first()).not.toBeChecked();
  await page.locator("#libRows .lib-check input").first().check();
  await page.locator("#libBar").getByRole("button", { name: "Alle (3)" }).click();
  await expect(page.locator("#confirmText")).toHaveText("Alle 3 Treffer auswählen? Damit lassen sich danach alle auf einmal löschen.");
});
