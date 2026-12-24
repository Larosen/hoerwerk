import { expect, test, type Page } from "@playwright/test";

// What a tester tripped over: unclear words, a squeezed error box, cut texts, wrong plurals, needless questions.
// Answers are simulated in the browser (page.route).

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };
declare const live: { ok: boolean };
declare const books: { libPicked: Set<string> };

const idle = { running: false, done: 0, total: 0, changed: 0, failed: 0 };
const mk = (n: number, more: object = {}) => ({ path: `Nela Brink/Band ${n}`, title: `Uferlicht ${n}`, authors: ["Nela Brink"], series: null,
  series_position: null, asin: null, format: "m4b", files: 1, mtime: 1, cover: false, findings: ["no_asin"], ...more });
const job = (more: object) => ({ id: "j1", source: "/library/Mira Solvang/Gezeiten/3 - Die Kartografin", rel: "Mira Solvang/Gezeiten/3 - Die Kartografin",
  name: "3 - Die Kartografin", origin: "library", status: "cancelled", stage: "match", message: "Abgebrochen", progress: 0, files: ["a.m4b"],
  duration: 3600, hints: { title: "Die Kartografin" }, candidates: [], match: null, region: "de", dest: null, error: null, converted_info: {},
  duplicate: null, ...more });

async function signIn(page: Page): Promise<string[]> {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
  return errors;
}

async function library(page: Page, list: object[], total = list.length): Promise<void> {
  await page.route(/\/api\/library\/books\?/, (r) => {
    const ids = new URL(r.request().url()).searchParams.get("ids") === "1";
    return r.fulfill({ json: ids ? { total, paths: list.map((b) => (b as { path: string }).path) } : { total, offset: 0, books: list } });
  });
  await page.route("**/api/library/check", (r) => r.fulfill({ json: { running: false, done: total, total, checked: total, books: total,
    tiles: [{ key: "match", count: total }], autofix: { running: false, done: 0, total: 0, settled: 0 }, chapters: idle, enrich: idle } }));
}

async function openLibrary(page: Page): Promise<void> {
  await page.goto("/books");
  await expect.poll(() => page.evaluate(() => live.ok), { message: "Live-Verbindung" }).toBe(true);
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
}

async function jobs(page: Page, list: object[]): Promise<void> {
  await page.route(/\/api\/audiobooks(\?.*)?$/, (r) => r.fulfill({ json: { enabled: true, inbox: "/inbox", library: "/library", inbox_ok: true,
    library_ok: true, last_scan: 1, scan_note: "", waiting: [], jobs: list, review: 0 } }));
  await page.route("**/api/events*", (r) => r.abort());
  await page.goto("/books");
}

test("Daten ergänzen: Titel statt Ordnername, und die Knöpfe heißen wie im Menü", async ({ page }) => {
  await signIn(page);
  await library(page, [mk(1, { path: "Nela Brink/Die Kartografin (2)", title: "Die Kartografin" }), mk(2, { path: "Nela Brink/Mira Solvang" })]);
  await page.route("**/api/library/enrich", (r) => r.fulfill({ json: { status: "unsure", changes: [], proposal: null,
    title: (r.request().postDataJSON() as { path: string }).path.endsWith("(2)") ? "Die Kartografin" : "Das Salzhaus", findings: [] } }));
  await openLibrary(page);
  await page.locator("#libTiles .tile", { hasText: "Zuordnung" }).click();
  await page.getByRole("button", { name: /^Alle 2 zuordnen/ }).click();
  const d = page.locator("#enrichDialog");
  await expect(d.locator("h3").first()).toContainText("Die Kartografin");
  await expect(d.locator("h3").nth(1)).toContainText("Das Salzhaus");
  await expect(d.locator("h3").first()).not.toContainText("(2)");
  await expect(d).toContainText("Über „Besser suchen“ oder „Neu zuordnen“ prüfen");
  await expect(d).not.toContainText("„Korrigieren“");
});

test("Alle auswählen hakt gleich an – ohne Rückfrage", async ({ page }) => {
  await signIn(page);
  await library(page, [mk(1), mk(2), mk(3)]);
  await openLibrary(page);
  await page.locator("#libTiles .tile", { hasText: "Zuordnung" }).click();
  await page.locator("#libBar").getByRole("button", { name: /Alle 3 auswählen/ }).click();
  await expect.poll(() => page.evaluate(() => books.libPicked.size)).toBe(3);
  await expect(page.locator("#confirmDialog")).toBeHidden();
});

test("Abgebrochen ist kein Fehler: nicht gezählt, einmal gesagt, der Titel statt des Pfads", async ({ page }) => {
  await signIn(page);
  await jobs(page, [job({})]);
  await page.locator("#bookFilter").getByRole("button", { name: /Aufträge/ }).click();
  const card = page.locator("#bookList .book");
  await expect(card.locator(".name")).toHaveText("Die Kartografin");
  await expect(card.locator(".book-dest code")).toHaveText("Mira Solvang/Gezeiten/3 - Die Kartografin");
  await expect(card.locator(".badge")).toHaveText("Abgebrochen");
  await expect(card.locator(".book-msg")).toHaveText("Das Buch liegt unverändert in der Bibliothek.");
  await expect(card.getByRole("button", { name: "Erneut versuchen" })).toBeVisible();
  await expect(page.locator("#bookFilter")).not.toContainText("Fehler");
  await expect(page.locator("#workbench")).not.toContainText("1 Fehler");
});

test("Zurück in die Bibliothek sagt, dass das Buch zurückkommt", async ({ page }) => {
  await signIn(page);
  await page.route("**/api/audiobooks/j1/cancel", (r) => r.fulfill({ json: {} }));
  await jobs(page, [job({ status: "review", message: "Bitte Treffer auswählen", taken: true })]);
  await page.locator("#bookFilter").getByRole("button", { name: /Zu prüfen/ }).click();
  await page.locator("#bookList .book").getByRole("button", { name: "Zurück in die Bibliothek" }).click();
  await expect(page.locator("#toast")).toContainText("„Die Kartografin“ kommt zurück in die Bibliothek");
});

const files = (...list: [string, number][]) => list.map(([name, size]) => ({ name, mimeType: "audio/mpeg", buffer: Buffer.alloc(size, 1) }));

async function uploadPage(page: Page): Promise<string[]> {
  const sent: string[] = [];
  await page.route("**/api/upload", (r) => { sent.push("POST"); return r.fulfill({ json: { id: "0123456789abcdef" } }); });
  await page.route("**/api/upload/0123456789abcdef**", (r) => {
    const req = r.request();
    if (req.method() === "PUT") sent.push(new URL(req.url()).searchParams.get("path") || "");
    return r.fulfill({ json: { names: ["Probe"] } });
  });
  await page.goto("/books");
  await page.locator("#uploadBtn").click();
  return sent;
}

test("Hochladen mit leerer Datei: sie wird vorher genannt, nichts geht ungefragt los", async ({ page }) => {
  await signIn(page);
  const sent = await uploadPage(page);
  await page.locator("#uploadFiles").setInputFiles(files(["01.mp3", 10], ["leer.mp3", 0]));
  await page.locator("#uploadName").fill("Probe");
  await page.locator("#uploadGo").click();
  const ask = page.locator("#confirmDialog");
  await expect(ask).toContainText("leer.mp3 ist leer");
  await ask.getByRole("button", { name: "Abbrechen" }).click();
  await expect(page.locator("#uploadNote")).toContainText("Nichts wurde hochgeladen");
  expect(sent).toEqual([]);
  await page.locator("#uploadGo").click();
  await ask.getByRole("button", { name: "Ohne sie hochladen" }).click();
  await expect(page.locator("#uploadDialog")).toBeHidden();
  expect(sent).toEqual(["POST", "Probe/01.mp3"]);
});

test("Hochladen nur leerer Dateien und ein Fehler vom Server: beides sagt, dass nichts ankam", async ({ page }) => {
  await signIn(page);
  const sent = await uploadPage(page);
  await page.locator("#uploadFiles").setInputFiles(files(["leer.mp3", 0]));
  await page.locator("#uploadName").fill("Probe");
  await page.locator("#uploadGo").click();
  await expect(page.locator("#uploadNote")).toContainText("leer.mp3 ist leer. Nichts wurde hochgeladen");
  expect(sent).toEqual([]);
  await page.unroute("**/api/upload/0123456789abcdef**");
  await page.route("**/api/upload/0123456789abcdef**", (r) => r.request().method() === "PUT"
    ? r.fulfill({ status: 400, json: { error: "Zu wenig Platz im Eingang" } }) : r.fulfill({ json: {} }));
  await page.locator("#uploadFiles").setInputFiles(files(["01.mp3", 10]));
  await page.locator("#uploadGo").click();
  await expect(page.locator("#uploadNote")).toContainText("Zu wenig Platz im Eingang");
  await expect(page.locator("#uploadNote")).toContainText("Nichts wurde hochgeladen");
});

test("Ladefehler in einer Aufräum-Aufgabe: über die ganze Breite, nicht in einer Cover-Spalte", async ({ page }) => {
  await signIn(page);
  await library(page, [mk(1)]);
  await page.route(/\/api\/library\/books\?/, (r) => r.fulfill({ status: 500, json: { error: "Festplatte voll" } }));
  await openLibrary(page);
  const box = page.locator("#libRows .load-error");
  await expect(box).toBeVisible();
  const [b, rows] = await Promise.all([box.boundingBox(), page.locator("#libRows").boundingBox()]);
  expect(b!.width).toBeGreaterThan(rows!.width - 40);
});

test("Liste: ein langer Titel endet mit Auslassungspunkten", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 800 });
  await signIn(page);
  await library(page, [mk(1, { title: "Die unglaublich lange Geschichte der Kartografin vom Salzhaus am Ende aller Gezeiten" })]);
  await openLibrary(page);
  await page.locator(".view-toggle").getByRole("button", { name: "Liste" }).click();
  const title = page.locator("#libRows .lib-open");
  expect(await title.evaluate((e) => ({ clipped: e.scrollWidth > e.clientWidth, dots: getComputedStyle(e).textOverflow,
    fits: e.getBoundingClientRect().right <= e.parentElement!.getBoundingClientRect().right + 1 })))
    .toEqual({ clipped: true, dots: "ellipsis", fits: true });
});

for (const width of [390, 900]) {
  test(`Zweitfaktor: der Hinweis im Code-Feld passt auch mit breiter Schrift (${width} px)`, async ({ page }) => {
    await page.setViewportSize({ width, height: 800 });
    await signIn(page);
    await page.route("**/api/auth/totp/setup", (r) => r.fulfill({ json: { secret: "ABCDEFGH", uri: "otpauth://totp/x" } }));
    await page.goto("/account");
    await page.locator("#totpBox").getByRole("button", { name: "Einrichten" }).click();
    const field = page.locator("#totpBox input.code");
    await expect(field).toBeVisible();
    await page.addStyleTag({ content: "* { font-family: 'DejaVu Sans' !important; }" });
    const room = await field.evaluate((e: HTMLInputElement) => {
      const s = getComputedStyle(e), c = document.createElement("canvas").getContext("2d")!;
      c.font = `${s.fontSize} 'DejaVu Sans'`;
      const text = c.measureText(e.placeholder).width + e.placeholder.length * (parseFloat(s.letterSpacing) || 0);
      return e.clientWidth - parseFloat(s.paddingLeft) - parseFloat(s.paddingRight) - text;
    });
    expect(room).toBeGreaterThanOrEqual(0);
  });
}

test("Englisch: eine Eins steht in der Einzahl", async ({ page }) => {
  await signIn(page);
  const language = (l: string) => page.request.put("/api/settings", { headers: OWN, data: { language: l } });
  await language("en");
  try {
    const check = (name: string, status: string) => ({ id: name, group: "storage", title: name, status });
    await page.route("**/api/diagnostics", (r) => r.fulfill({ json: { checks: [check("A", "error"), check("B", "warn"), check("C", "warn")],
      server_time: Date.now() / 1000, app_url: "", version: "1" } }));
    await jobs(page, [job({ status: "done", origin: "inbox", message: "", converted_info: { bitrate: "64k", chapters: 1 },
      match: { title: "Die Kartografin", authors: ["Mira Solvang"] } })]);
    await page.locator("#bookFilter").getByRole("button", { name: /Jobs|Done/ }).first().click();
    await page.locator("#bookList").getByRole("button", { name: "Details" }).click();
    await expect(page.locator("#bookList")).toContainText("64k, 1 chapter");
    await expect(page.locator("#bookList")).not.toContainText("1 chapters");
    await page.unroute("**/api/events*");
    await page.goto("/settings/health");
    await expect(page.locator("#healthSummary")).toHaveText("1 error, 2 notes");
  } finally { await language("de"); }
});

test("Abgebrochene Aufträge: unter „Aufträge“ alle auf einmal aus der Liste, keiner zählt als Fehler", async ({ page }) => {
  await signIn(page);
  const removed: string[] = [];
  await page.route("**/api/audiobooks/*", (r) => {
    if (r.request().method() !== "DELETE") return r.fallback();
    removed.push(new URL(r.request().url()).pathname.split("/").pop() || "");
    return r.fulfill({ json: { ok: true } });
  });
  await jobs(page, [job({ id: "eins" }), job({ id: "zwei" }), job({ id: "eingang", origin: "inbox" }),
    job({ id: "kaputt", status: "failed", error: "Kaputt" })]);
  const filter = page.locator("#bookFilter");
  await filter.getByRole("button", { name: /Aufträge/ }).click();
  await expect(filter.getByRole("button", { name: /Fehler/ })).toHaveText(/Fehler\s*1/);
  await expect(page.getByText("2 abgebrochene Aufträge")).toBeVisible();          // the one in the inbox is not among them
  await page.getByRole("button", { name: "Aus der Liste nehmen" }).click();
  await page.locator("#confirmOk").click();
  await expect(page.getByText("2 Einträge abgehakt")).toBeVisible();
  expect(removed.sort()).toEqual(["eins", "zwei"]);
});
