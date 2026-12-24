import { expect, test, type Page } from "@playwright/test";

// A short outage or a slow answer must not leave covers, numbers and lists wrong until the page is loaded again, and
// one list must never stand under the heading of another.
// Answers are simulated in the browser (page.route) – the server stays untouched.

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };
declare const live: { ok: boolean; handlers: Record<string, ((data: unknown) => void)[]> };

const idle = { running: false, done: 0, total: 0, changed: 0, failed: 0 };
const mk = (n: number, more: object = {}) => ({ path: `A/Buch ${n}`, title: `Buch ${n}`, authors: ["A"], series: null, series_position: null,
  asin: null, format: "m4b", files: 1, mtime: 1, cover: true, cover_v: 1, findings: ["no_asin"], ...more });
/** What a proxy answers while its health check calls the service down: no JSON, no word of Hörwerk. */
const DOWN = { status: 503, contentType: "text/plain", body: "no available server\n" };
const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "base64");
const picture = { status: 200, contentType: "image/png", body: PNG, headers: { "Cache-Control": "no-store" } };

const server = { match: 3, folders: 74, down: false };

async function signIn(page: Page): Promise<void> {
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
}

/** The library of the simulated server: two tidy-up tasks, the books of the one asked for. */
async function simulate(page: Page): Promise<void> {
  Object.assign(server, { match: 3, folders: 74, down: false });
  await signIn(page);
  await page.route("**/api/library/check", (r) => server.down ? r.fulfill(DOWN) : r.fulfill({ json: { running: false, done: 0, total: 0, checked: 1131, books: 1131,
    tiles: [{ key: "match", count: server.match }, { key: "folders", count: server.folders }],
    autofix: { running: false, done: 0, total: 0, settled: 0 }, chapters: idle, enrich: idle } }));
  await page.route("**/api/library/ratings", (r) => r.fulfill({ json: { running: false, done: 0, total: 0, with_asin: 0, rated: 0 } }));
  await page.route("**/api/library/cover?*", (r) => r.fulfill(picture));
  await page.route(/\/api\/library\/books\?/, async (r) => {
    if (server.down) return r.fulfill(DOWN);
    const query = new URL(r.request().url()).searchParams;
    const issue = query.get("issue");
    const n = issue === "match" ? server.match : 3;
    if (issue === "folders") await new Promise((done) => setTimeout(done, 2500));        // it took 2 to 27 s
    const list = issue === "folders" ? [mk(8, { findings: ["folder_translator"] }), mk(9, { findings: ["folder_translator"] })] : Array.from({ length: n }, (_, i) => mk(i + 1));
    const total = issue === "folders" ? server.folders : n;
    return r.fulfill({ json: query.get("ids") === "1" ? { total, paths: list.map((b) => b.path) } : { total, offset: 0, books: list } })
      .catch(() => { /* replaced by a newer one */ });
  });
}

async function open(page: Page): Promise<void> {
  await simulate(page);
  await page.goto("/books");
  await expect.poll(() => page.evaluate(() => live.ok), { message: "Live-Verbindung" }).toBe(true);
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await expect(tile(page, "Zuordnung")).toHaveText(/^3/);
}

const tile = (page: Page, name: string) => page.locator("#libTiles .tile", { hasText: name });
/** The server says that something in the library changed. */
const libraryChanged = (page: Page, scanning = false) => page.evaluate((s) => { for (const f of live.handlers.library) f({ books: 1131, scanning: s }); }, scanning);
const loaded = (page: Page, selector: string) => page.locator(selector).evaluateAll((l) => l.filter((i) => (i as HTMLImageElement).naturalWidth > 0).length);

test("Aufgabe öffnen: Kachel, Knopf und Liste nennen dieselbe Zahl", async ({ page }) => {
  await open(page);
  server.match = 2;                                    // one book was settled meanwhile
  await tile(page, "Zuordnung").click();
  await expect(page.locator("#libBar")).toContainText("Alle 2 auswählen");
  await expect(tile(page, "Zuordnung").locator(".n")).toHaveText("2");
  await expect(page.locator(".tiles-guided").getByRole("button", { name: "Alle 2 zuordnen …" })).toBeVisible();
});

test("Aufgabe wechseln: die Bücher der vorigen Aufgabe stehen nicht unter der neuen und lassen sich nicht anhaken", async ({ page }) => {
  await open(page);
  await tile(page, "Zuordnung").click();
  await expect(page.locator("#libBar")).toContainText("Alle 3 auswählen");
  await tile(page, "Ordner").click();
  await expect(page.locator("#libRows .lib-row", { hasText: "Buch 1" })).toHaveCount(0, { timeout: 1000 });
  await expect(page.locator("#libRows .skeleton").first()).toBeVisible({ timeout: 1000 });
  await expect(page.locator("#libBar")).not.toContainText("Alle 3", { timeout: 1000 });
  await expect(page.locator("#libRows .lib-row")).toHaveCount(2, { timeout: 10_000 });
});

test("Nachladen derselben Liste: ein angehaktes Buch, das verschwunden ist, bleibt nicht ausgewählt", async ({ page }) => {
  await open(page);
  await tile(page, "Zuordnung").click();
  await expect(page.locator("#libRows .lib-row")).toHaveCount(3);
  await page.locator("#libRows .lib-check input").nth(0).check();
  await page.locator("#libRows .lib-check input").nth(2).check();
  await expect(page.locator("#libBar .sel-n")).toHaveText("2");
  server.match = 2;                                    // "Buch 3" is settled by the background round
  await libraryChanged(page);
  await expect(page.locator("#libRows .lib-row")).toHaveCount(2);
  await expect(page.locator("#libBar .sel-n")).toHaveText("1");
});

test("Cover: nach einem kurzen Ausfall kommen die Bilder von selbst, der Ersatz bleibt nicht stehen", async ({ page }) => {
  await open(page);
  let until = 0;
  await page.unroute("**/api/library/cover?*");
  await page.route("**/api/library/cover?*", (r) => Date.now() < until ? r.fulfill(DOWN) : r.fulfill(picture));
  until = Date.now() + 5000;
  await page.reload();
  await expect(page.locator("#libRows .lib-row")).toHaveCount(3);
  await expect.poll(() => loaded(page, "#libRows img.thumb"), { timeout: 20_000 }).toBe(3);
});

test("Cover: viele fehlende Bilder werden nur wenige gleichzeitig neu versucht, nach der Verbindung sofort", async ({ page }) => {
  await simulate(page);
  let down = true, first = 0, running = 0, most = 0, again = 0;
  const books = Array.from({ length: 30 }, (_, i) => mk(i + 1));
  await page.unroute(/\/api\/library\/books\?/);
  await page.route(/\/api\/library\/books\?/, (r) => r.fulfill({ json: { total: 30, offset: 0, books } }));
  await page.unroute("**/api/library/cover?*");
  const seen = new Set<string>();
  await page.route("**/api/library/cover?*", async (r) => {
    const url = r.request().url();
    if (!seen.has(url)) { seen.add(url); first++; return r.fulfill(DOWN); }
    again++;
    most = Math.max(most, ++running);
    await new Promise((done) => setTimeout(done, 300));
    running--;
    return r.fulfill(down ? DOWN : picture);
  });
  await page.setViewportSize({ width: 1280, height: 2400 });      // all thirty on screen: no lazy loading left out
  await page.goto("/books");
  await expect.poll(() => page.evaluate(() => live.ok)).toBe(true);
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await expect(page.locator("#libRows .lib-row")).toHaveCount(30);
  await expect.poll(() => first).toBe(30);
  await expect.poll(() => again, { timeout: 15_000 }).toBeGreaterThanOrEqual(30);
  expect(most).toBeGreaterThan(0);
  expect(most).toBeLessThanOrEqual(4);
  // the next round would be far off; the connection that comes back brings it now
  await page.waitForTimeout(5000);
  down = false;
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("livechange", { detail: true })));
  await expect.poll(() => loaded(page, "#libRows img.thumb"), { timeout: 6000 }).toBe(30);
});

test("Zahlen: fällt das Nachladen nach einer Änderung aus, holt die Seite es nach – still beim ersten Mal", async ({ page }) => {
  await open(page);
  server.match = 2;
  server.down = true;
  await libraryChanged(page);
  await page.waitForTimeout(3500);                     // the page tried and failed
  await expect(page.locator(".toast-item.error, .toast-item.warning")).toHaveCount(0);
  server.down = false;                                 // the service is back, nobody clicks anything
  await expect(tile(page, "Zuordnung").locator(".n")).toHaveText("2", { timeout: 20_000 });
});

test("Zahlen: bleibt der Server weg, sagt die Seite es einmal und macht weiter", async ({ page }) => {
  await open(page);
  server.match = 2;
  server.down = true;
  await libraryChanged(page);
  await expect(page.locator(".toast-item.error")).toHaveCount(1, { timeout: 25_000 });
  server.down = false;
  await expect(tile(page, "Zuordnung").locator(".n")).toHaveText("2", { timeout: 30_000 });
});

test("Zurück zu Hörbücher: was sich inzwischen geändert hat, steht da", async ({ page }) => {
  await open(page);
  await page.getByRole("link", { name: "Statistik" }).first().click();
  await expect(page).toHaveURL(/\/stats$/);
  server.match = 2;
  await libraryChanged(page);                          // told while another page is on screen
  await page.waitForTimeout(2500);
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await expect(tile(page, "Zuordnung").locator(".n")).toHaveText("2", { timeout: 8000 });
});

test("Zurück zu Aufträge: die Bibliothek wird nicht hinter dem Rücken geladen", async ({ page }) => {
  await open(page);
  let asked = 0;
  await page.route(/\/api\/library\/(books|check)/, (r) => { asked++; return r.fallback(); });
  await libraryChanged(page);                          // loaded a moment later …
  await page.getByRole("link", { name: "Statistik" }).first().click();
  await page.waitForTimeout(2500);                     // … by when another page is on screen
  expect(asked).toBe(0);
});

test("Ordner-Vorschau am Handy: ein langer Titel bricht um, statt aus dem Fenster zu laufen", async ({ page }) => {
  await open(page);
  await page.setViewportSize({ width: 390, height: 780 });
  await page.route("**/api/library/folders", (r) => r.fulfill({ json: { items: [{ path: "Anna Autorin - Ein Buch", target: "Anna Autorin/Ein Buch",
    title: "Ein erfundener Titel, der so lang ist: Vom stillen Leben der Leuchtturmwärterinnen", reasons: ["flat"], conflict: null }] } }));
  await tile(page, "Ordner").click();
  await page.getByRole("button", { name: "Vorschau ansehen …" }).click();
  await expect(page.locator("#foldersBody .folder-move")).toHaveCount(1);
  expect(await page.locator("#foldersBody").evaluate((e) => e.scrollWidth - e.clientWidth)).toBeLessThanOrEqual(0);
});

test("Vorschlag beim Zuordnen: Dialog heißt wie der Knopf, die Trefferquote ist auch am Handy zu lesen", async ({ page }) => {
  await open(page);
  await page.setViewportSize({ width: 390, height: 780 });
  await page.route("**/api/library/enrich", (r) => r.fulfill({ json: { status: "unsure", changes: [], findings: ["runtime_off"], runtime: { file: 258, audible: 313 },
    current: { authors: ["Anna Autorin"], narrators: ["Nina Leserin"], year: "2008", runtime_min: 258 },
    proposal: { id: "dnb:1", title: "Nina Leserin liest Das lange Buch vom ruhigen Leben eines Buchhalters", authors: ["Anna Autorin"], source: "dnb",
      score: 58, runtime_min: 0, release_date: "2020", cover_url: null, duration_fit: null } } }));
  await tile(page, "Zuordnung").click();
  await page.locator(".tiles-guided").getByRole("button", { name: "Alle 3 zuordnen …" }).click();
  await expect(page.locator("#enrichDialog h2")).toHaveText("Alle 3 zuordnen");
  await expect(page.locator("#enrichApply")).toHaveText("Zuordnen");
  const line = page.locator("#enrichBody .enrich-proposal").first();
  await expect(line).toContainText("Treffer 58 %");
  const cut = await line.evaluate((label) => {
    const range = document.createRange();
    const small = label.querySelector(".muted")!;
    range.selectNodeContents(small);
    return Math.max(...[...range.getClientRects()].map((r) => r.right)) - label.closest("dialog")!.getBoundingClientRect().right;
  });
  expect(cut).toBeLessThanOrEqual(0);
});

test("Details: kennt der Shop das Buch nicht mehr, steht da, was die Bibliothek weiß", async ({ page }) => {
  await open(page);
  await page.unroute(/\/api\/library\/books\?/);
  await page.route(/\/api\/library\/books\?/, (r) => r.fulfill({ json: { total: 2, offset: 0, books: [
    mk(1, { asin: "B0TEST0001", narrators: ["Nina Leserin"] }), mk(2, { asin: "B0TEST0002", narrators: ["Nina Leserin"] })] } }));
  await page.route("**/api/book/detail?*", (r) => r.request().url().includes("B0TEST0001")
    ? r.fulfill({ status: 404, json: { gone: true, error: "Audible führt dieses Buch nicht mehr" } })
    : r.fulfill({ status: 502, json: { error: "Audible antwortet nicht" } }));
  await libraryChanged(page);
  await expect(page.locator("#libRows .lib-row")).toHaveCount(2);
  await page.locator("#libRows .lib-open").first().click();
  const detail = page.locator("#bookDetail");
  await expect(detail).toContainText("Audible führt dieses Buch nicht mehr.");
  await expect(detail).toContainText("Nina Leserin");
  await expect(detail).not.toContainText("gerade nicht geladen");
  await detail.getByRole("button", { name: "Schließen" }).click();
  await page.locator("#libRows .lib-open").nth(1).click();
  await expect(detail).toContainText("gerade nicht geladen");
});

test("Unverändert zugeordnet: die Karte zeigt Titel und Cover des Buchs statt des Pfads", async ({ page }) => {
  await signIn(page);
  await page.route("**/api/library/cover?*", (r) => r.fulfill(picture));
  await page.route("**/api/events?*", (r) => r.abort());
  const job = { id: "u1", source: "/library/Anna Autorin/Das Buch", rel: "Anna Autorin/Das Buch", name: "Das Buch", origin: "library", status: "done", stage: "finish",
    message: "Unverändert: „Das stille Buch“ ist schon richtig zugeordnet", progress: 1, duration: 60, hints: { title: "Das stille Buch" }, match: null,
    cover: null, dest: null, error: null, created: 1, updated: 1, file_count: 1, candidate_count: 0 };
  await page.route("**/api/audiobooks", (r) => r.fulfill({ json: { jobs: [job], waiting: [], review: 0, done: 1, inbox_ok: true, library_ok: true, enabled: true,
    last_scan: 1, inbox: "/inbox", library: "/library" } }));
  await page.goto("/books");
  await page.locator("#bookFilter").getByRole("button", { name: /Aufträge|Fertig/ }).first().click();
  const card = page.locator('#bookList [data-job="u1"]');
  await expect(card.locator(".book-title .name")).toHaveText("Das stille Buch");
  await expect(card.locator("img.thumb")).toHaveAttribute("src", /\/api\/library\/cover\?w=300&path=Anna%20Autorin%2FDas%20Buch/);
});

test("Reiter „Bibliothek“: die Zahl steht auch da, während „Aufträge“ offen ist", async ({ page }) => {
  await signIn(page);
  await page.addInitScript(() => localStorage.setItem("br:bookFilter", JSON.stringify("all")));
  await page.route("**/api/events?*", (r) => r.abort());
  await page.route("**/api/audiobooks", (r) => r.fulfill({ json: { jobs: [], waiting: [], review: 0, done: 0, inbox_ok: true, library_ok: true, enabled: true,
    last_scan: 1, inbox: "/inbox", library: "/library" } }));
  await page.route(/\/api\/library$/, async (r) => {                       // comes after the jobs
    await new Promise((done) => setTimeout(done, 5000));
    await r.fulfill({ json: { books: 7, m4b: 7, other: 1, last_scan: 1, scanning: false } });
  });
  await page.route("**/api/library/unconverted", (r) => r.fulfill({ json: { books: [{ path: "A/Alt", title: "Alt", authors: ["A"], files: 2, format: "mp3" }] } }));
  await page.goto("/books");
  await expect(page.locator("#bookFilter").getByRole("button", { name: /Aufträge/ })).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).locator(".n")).toHaveText("7", { timeout: 9000 });
});

test("Schmale Fenster: Sortierleiste ganz zu sehen, Kopfzeile nicht dreizeilig", async ({ page }) => {
  await open(page);
  await page.setViewportSize({ width: 385, height: 800 });
  expect(await page.locator(".lib-search .sort-bar").evaluate((e) => e.scrollWidth - e.clientWidth)).toBeLessThanOrEqual(0);
  // beside the side bar, and on a wide screen with the detail column open
  for (const [width, detail] of [[820, false], [900, false], [1000, false], [1280, true]] as const) {
    await page.setViewportSize({ width, height: 800 });
    if (detail) await page.locator("#libRows .lib-open").first().click();
    const lines = await page.locator("#viewBooks .panel-head").first().evaluate((head) => {
      const tops = [...head.querySelectorAll("h2, button")].map((e) => Math.round((e.getBoundingClientRect().top + e.getBoundingClientRect().bottom) / 2));
      return Math.max(...tops) - Math.min(...tops);
    });
    expect(lines, `buttons beside the heading at ${width} px`).toBeLessThan(16);
    const apart = await page.locator(".lib-search").evaluate((e) =>
      Math.abs(e.querySelector("input")!.getBoundingClientRect().bottom - e.querySelector(".view-toggle")!.getBoundingClientRect().bottom));
    expect(apart, `the view switch beside the search field at ${width} px`).toBeLessThan(16);
  }
});

test("Regal: das Häkchen ist klein in der Ecke, ein Klick aufs Cover öffnet die Details", async ({ page }) => {
  await open(page);
  await page.setViewportSize({ width: 390, height: 780 });
  const box = page.locator("#libRows .lib-check").first();
  const size = await box.evaluate((e) => e.getBoundingClientRect());
  expect(size.width).toBeGreaterThanOrEqual(24);
  expect(size.width).toBeLessThanOrEqual(28);
  const cover = (await page.locator("#libRows .lib-row > .thumb").first().boundingBox())!;
  await page.mouse.click(cover.x + 40, cover.y + 40);
  await expect(page.locator("#bookDetail")).toContainText("Buch 1");
  await page.keyboard.press("Escape");
  await box.locator("input").focus();
  await page.keyboard.press("Space");
  await expect(page.locator("#libBar .sel-n")).toHaveText("1");
});

test("Entdecken: die Zeile mit den Sternen beginnt bündig", async ({ page }) => {
  await signIn(page);
  await page.route(/\/api\/discover\?/, (r) => r.fulfill({ json: { items: [{ asin: "B0TEST0003", title: "Ein Vorschlag", authors: ["Anna Autorin"], narrators: ["Nina Leserin"],
    rating: 4.5, ratings: 1234, source: "audible" }], updated: 1, error: null, running: false, personal: false, linked: true } }));
  await page.goto("/discover");
  const card = page.locator("#discoverList .suggestion").first();
  const left = async (selector: string) => (await card.locator(selector).first().boundingBox())!.x;
  await expect(card.locator(".rating")).toBeVisible();
  expect(Math.abs(await left(".rating") - await left(".s-author"))).toBeLessThan(1);
});

test("Entdecken: ein Filter während des Ladens holt nicht die Karten des vorigen Genres zurück", async ({ page }) => {
  await signIn(page);
  await page.route("**/api/discover/genres", (r) => r.fulfill({ json: { genres: [
    { id: "1", name: "Krimi", nonfiction: false, children: [] }, { id: "2", name: "Roman", nonfiction: false, children: [] }] } }));
  await page.route(/\/api\/discover\?/, async (r) => {
    const genre = new URL(r.request().url()).searchParams.get("genre");
    if (genre === "2") await new Promise((done) => setTimeout(done, 4000));
    return r.fulfill({ json: { items: [{ asin: `B0GENRE000${genre || "0"}`, title: `Buch aus ${genre || "allem"}`, authors: ["A"], release_date: "2026-01-01", source: "audible" }],
      updated: 1, error: null, running: false } }).catch(() => { /* replaced */ });
  });
  await page.addInitScript(() => { localStorage.setItem("br:discoverSection", JSON.stringify("genre")); localStorage.setItem("br:discoverGenre", JSON.stringify("1")); });
  await page.goto("/discover");
  await expect(page.locator("#discoverList")).toContainText("Buch aus 1");
  await page.locator("#genreToggle").click();
  await page.locator("#discoverGenres").getByRole("button", { name: "Roman" }).click();
  await page.locator("#yearFilter").selectOption("2");
  await page.waitForTimeout(500);
  await expect(page.locator("#discoverList")).not.toContainText("Buch aus 1", { timeout: 500 });
  await expect(page.locator("#discoverList")).toContainText("Buch aus 2");
});

test("Protokoll: die Zeilen des vorigen Filters stehen nicht unter dem neuen", async ({ page }) => {
  await signIn(page);
  await page.route("**/api/logs?*", async (r) => {
    const level = new URL(r.request().url()).searchParams.get("level");
    if (level === "error") await new Promise((done) => setTimeout(done, 3000));
    const now = Math.floor(Date.now() / 1000);
    return r.fulfill({ json: { last: 1, entries: [{ id: 1, time: now, level: level === "error" ? "error" : "info", source: "Start",
      text: level === "error" ? "Ein Fehler" : "Nur eine Meldung" }] } }).catch(() => { /* replaced */ });
  });
  await page.goto("/settings/logs");
  await expect(page.locator("#logView")).toContainText("Nur eine Meldung");
  await page.locator("#logLevel").selectOption("error");
  await expect(page.locator("#logView")).not.toContainText("Nur eine Meldung", { timeout: 1000 });
  await expect(page.locator("#logView")).toContainText("Ein Fehler");
});

test("Kapitel-Vorschau: dauert das Lesen, sagt die Seite es", async ({ page }) => {
  await open(page);
  await page.route("**/api/library/chapters", async (r) => {
    await new Promise((done) => setTimeout(done, 8000));
    return r.fulfill({ json: { changed: 0, total: 3, rows: [] } });
  });
  await page.locator("#libRows .lib-check input").first().check();
  await page.locator("#libBar").getByRole("button", { name: "Kapitel", exact: true }).click();
  const hint = page.locator("#chaptersBody").getByText("kann eine Weile dauern");
  await page.waitForTimeout(1000);
  await expect(hint).toBeHidden();
  await expect(hint).toBeVisible({ timeout: 6000 });
  await expect(hint).toBeHidden({ timeout: 15_000 });
});

test("Seite verlassen, während ihre Skripte noch laden: kein Fehler", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await signIn(page);
  await page.route("**/static/account.js", () => { /* still on its way */ });
  await page.goto("/books", { waitUntil: "commit" });
  await page.waitForFunction(() => "openListening" in window);          // the script before it has run
  await page.goto("/login?x=1", { waitUntil: "commit" });
  expect(errors).toEqual([]);
});
