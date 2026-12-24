import { expect, test, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, rmSync } from "node:fs";
import { join } from "node:path";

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

test("„Alle auswählen“: nach (fast) der ganzen Bibliothek gibt es kein Löschen, nach einem Teil davon schon", async ({ page }) => {
  await open(page);
  const list = Array.from({ length: 30 }, (_, i) => ({ path: `A/Buch ${i}`, title: `Buch ${i}`, authors: ["A"], series: null, series_position: null,
    asin: null, format: "m4b", files: 1 }));
  let total = 30;
  await page.route(/\/api\/library\/books\?/, (r) => r.fulfill({ json: new URL(r.request().url()).searchParams.get("ids") === "1"
    ? { total, paths: list.slice(0, total).map((b) => b.path) } : { total, books: list.slice(0, 2) } }));
  await page.route("**/api/events*", (r) => r.abort());
  await page.goto("/books");
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await page.locator("#libRows .lib-check input").first().check();
  // all 30 of 30: "Löschen" is locked for that
  await page.locator("#libBar").getByRole("button", { name: "Alle 30 auswählen" }).click();
  await expect(page.locator("#libBar .sel-n")).toHaveText("30");
  await expect(page.locator("#libBar").getByRole("button", { name: "Löschen" })).toHaveCount(0);
  // a part of a larger library (a search): deleting them all at once is possible
  total = 3;
  await page.getByRole("searchbox", { name: "Bibliothek durchsuchen" }).fill("Buch");
  await expect(page.locator("#libRows .lib-check input").first()).not.toBeChecked();
  await page.locator("#libRows .lib-check input").first().check();
  await page.locator("#libBar").getByRole("button", { name: "Alle 3 auswählen" }).click();
  await expect(page.locator("#libBar .sel-n")).toHaveText("3");
  await expect(page.locator("#libBar").getByRole("button", { name: "Löschen" })).toBeVisible();
});

test("Für dich: die Liste nennt ihr Datum – und sagt während des Neuzusammenstellens, dass noch die alte dasteht", async ({ page }) => {
  const errors = await open(page);
  const answer = { items: [{ asin: "B0OLD", title: "Alter Vorschlag", authors: ["Anna Autorin"] }], updated: Date.UTC(2026, 11, 6, 12) / 1000, error: null, running: false, personal: true };
  await page.route("**/api/discover?*", (r) => r.fulfill({ json: answer }));
  await page.goto("/discover");
  await expect(page.locator("#discoverState")).toHaveText("Stand: 06.12.2026");
  answer.running = true;
  await page.reload();
  await expect(page.locator("#discoverState")).toHaveText("Wird neu zusammengestellt … Bis dahin siehst du noch die Vorschläge vom 06.12.2026.");
  await expect(page.locator("#discoverList")).toContainText("Alter Vorschlag");
  expect(errors).toEqual([]);
});

test("Ordner aufräumen: Vorschau mit altem und neuem Ort, verschoben wird nur das Bestätigte – auch am Handy, ohne Erfolgsmeldung bei Serverfehler", async ({ page }) => {
  const library = join(process.env.E2E_ROOT || "e2e/.run", "library");
  const wrong = "Tom Autor, Uwe Ton - Übersetzer";
  const put = (folder: string, album: string, artist: string): void => {
    mkdirSync(join(library, folder), { recursive: true });
    execFileSync("ffmpeg", ["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=1",
      "-metadata", `album=${album}`, "-metadata", `album_artist=${artist}`, join(library, folder, `${album}.m4b`)]);
  };
  put(`${wrong}/Erstes`, "Erstes", wrong);
  put(`${wrong}/Zweites`, "Zweites", wrong);
  put("Tom Autor/Zweites", "Zweites", "Tom Autor");          // already there: a conflict
  try {
    const errors = await open(page);
    expect((await page.request.post("/api/library/scan", { headers: OWN, data: {} })).ok()).toBeTruthy();
    await expect.poll(async () => ((await (await page.request.get("/api/library/folders")).json()) as { items: unknown[] }).items.length).toBe(2);
    await page.setViewportSize({ width: 390, height: 780 });
    await page.goto("/books?issue=folders");
    await page.getByRole("button", { name: "Vorschau ansehen …" }).click();
    const d = page.locator("#foldersDialog");
    await expect(d.locator(".folder-move")).toHaveCount(2);
    // what cannot move comes first
    await expect(d.locator(".folder-move").first()).toContainText("Am Ziel liegt schon etwas: Tom Autor/Zweites");
    await expect(d.locator(".folder-move").first().locator("input")).toBeDisabled();
    await expect(d.locator(".folder-move").nth(1)).toContainText("Tom Autor/Erstes");
    expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);
    // the server refuses: said, no success, the dialog stays and nothing has moved
    await page.route("**/api/library/folders", (r) => r.request().method() === "POST" ? r.fulfill({ status: 500, json: { error: "Platte voll" } }) : r.continue());
    await d.getByRole("button", { name: "1 Buch verschieben" }).click();
    await expect(page.locator(".toast-item").filter({ hasText: "Platte voll" })).toBeVisible();
    await expect(page.locator(".toast-item").filter({ hasText: "verschoben" })).toHaveCount(0);
    await expect(d).toBeVisible();
    expect(existsSync(join(library, wrong, "Erstes", "Erstes.m4b"))).toBeTruthy();
    await page.unroute("**/api/library/folders");
    await d.getByRole("button", { name: "1 Buch verschieben" }).click();
    await expect(page.locator(".toast-item").filter({ hasText: "1 Buch verschoben" })).toBeVisible();
    await expect(d).not.toBeVisible();
    expect(existsSync(join(library, "Tom Autor", "Erstes", "Erstes.m4b"))).toBeTruthy();
    expect(existsSync(join(library, wrong, "Zweites", "Zweites.m4b"))).toBeTruthy();
    // the one that cannot move is fine as it is: off the list, and the tile with it
    const settled = page.waitForRequest((r) => r.url().endsWith("/api/library/settle"));
    await page.locator("#libRows .lib-check input").first().check();
    await page.locator("#libBar").getByRole("button", { name: "Passt so" }).click();
    expect((await settled).postDataJSON()).toEqual({ paths: [`${wrong}/Zweites`], undo: false, task: "folders" });
    await expect(page.locator(".toast-item").filter({ hasText: "1 Hörbuch bleibt, wie es ist" })).toBeVisible();
    await expect.poll(async () => ((await (await page.request.get("/api/library/folders")).json()) as { items: unknown[] }).items.length).toBe(0);
    expect(errors).toEqual([]);
  } finally {
    await page.request.post("/api/library/settle", { headers: OWN, data: { paths: [`${wrong}/Zweites`], undo: true } });
    rmSync(join(library, wrong), { recursive: true, force: true });
    rmSync(join(library, "Tom Autor"), { recursive: true, force: true });
    await page.request.post("/api/library/scan", { headers: OWN, data: {} });
  }
});
