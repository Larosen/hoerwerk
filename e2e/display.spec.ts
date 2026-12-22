import { expect, test, type Page } from "@playwright/test";

// Small things on screen: numbers in the page's language, counts that count what waits, tabs and menu entries that
// are in view, names and series that fit. Answers of the server are simulated (page.route) where data is needed.

declare function fmtSize(bytes: number): string;

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };

async function open(page: Page, path: string): Promise<void> {
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
  await page.goto(path);
}

const language = (page: Page, lang: string) => page.request.put("/api/settings", { headers: OWN, data: { language: lang } });


const job = (id: string, status: string, extra: object = {}) => ({ id, source: "inbox", rel: `Ordner ${id}`, name: `Ordner ${id}`,
  origin: "inbox", status, stage: "", message: "", progress: 0, files: ["a.mp3"], duration: 3600, hints: {}, candidates: [],
  match: null, region: null, dest: null, error: null, converted_info: {}, duplicate: null, ...extra });
const books = (jobs: object[]) => ({ enabled: true, inbox: "/inbox", library: "/library", inbox_ok: true, library_ok: true,
  last_scan: 1, scan_note: "", waiting: [], jobs, review: 0 });

async function withBooks(page: Page, jobs: object[]): Promise<void> {
  await page.route("**/api/events*", (r) => r.abort());      // the live stream would bring the real list
  await page.route(/\/api\/audiobooks(\?.*)?$/, (r) => r.fulfill({ json: books(jobs) }));
}

test("Zahlen folgen der Sprache: Bewertung und Größe mit Komma auf Deutsch, mit Punkt auf Englisch; kein „0B/s“", async ({ page }) => {
  let speed = "0 ";
  await page.route("**/api/discover?*", (r) => r.fulfill({ json: { updated: 1, error: null, running: false,
    items: [{ asin: "B000000001", title: "Bewertet", authors: ["A"], rating: 4.6, ratings: 2601, source: "audible" }] } }));
  await page.route("**/api/downloads?*", (r) => r.fulfill({ json: { configured: true, speed, items: [
    { id: "x", name: "Fertiges", status: "Completed", progress: 1, done: true, size: "369.7 MB", left: "", finished: null, error: null }] } }));
  try {
    for (const [lang, rating, size, rate, big] of [["de", "★ 4,6 (2.601)", "369,7 MB", "1,3 MB/s", "1,5 GB"],
      ["en", "★ 4.6 (2,601)", "369.7 MB", "1.3 MB/s", "1.5 GB"]]) {
      await language(page, lang);
      speed = "0 ";
      await open(page, "/discover");
      await expect(page.locator("#discoverList .rating").first()).toHaveText(rating);
      expect(await page.evaluate(() => fmtSize(1.5 * 1024 ** 3))).toBe(big);
      await page.goto("/settings/transfers");
      await expect(page.locator("#dlList .job-msg")).toHaveText(size);
      await expect(page.locator("#dlSpeed")).toHaveText("");          // nothing is loading
      speed = "1.3 M";
      await page.reload();
      await expect(page.locator("#dlSpeed")).toHaveText(rate);
    }
  } finally { await language(page, "de"); }
});

test("„Aufträge“ zählt nur offene; „Zu prüfen“ steht vorn, sobald etwas wartet – am Handy ganz zu sehen", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await withBooks(page, [job("a1", "done"), job("a2", "done"), job("a3", "review"), job("a4", "failed"), job("a5", "cancelled", { duplicate: { path: "x" } })]);
  await open(page, "/books");
  const tabs = page.locator("#bookFilter .chip");
  await expect(tabs.first()).toContainText("Zu prüfen");
  await expect(tabs.filter({ hasText: "Aufträge" }).locator(".n")).toHaveText("2");
  const box = (await tabs.first().boundingBox())!;
  expect(box.x).toBeGreaterThanOrEqual(0);
  expect(box.x + box.width).toBeLessThanOrEqual(390);
});

test("„Aufträge“ bleibt erreichbar, auch wenn alles fertig ist", async ({ page }) => {
  await withBooks(page, [job("a1", "done")]);
  await open(page, "/books");
  await expect(page.locator("#bookFilter").getByRole("button", { name: /Aufträge/ })).toBeVisible();
  await expect(page.locator("#bookFilter").getByRole("button", { name: /Aufträge/ }).locator(".n")).toHaveText("0");
});

test("Anfragen am Handy: kein Reiter ist am Rand abgeschnitten", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.route("**/api/requests", (r) => r.fulfill({ json: { may_search: true, pending: 0, sees_all: false, quota: { limit: null },
    items: [1, 2].map((id) => ({ id, book: { asin: null, title: `Wunsch ${id}`, authors: ["A"] }, status: "failed", created: 1, updated: 1, mine: true })) } }));
  for (const lang of ["de", "en"]) {
    await language(page, lang);
    try {
      await open(page, "/requests");
      const tabs = page.locator("#requestFilter .chip");
      await expect(tabs).toHaveCount(4);
      // every phone brings its own font: also with a wide one, and on a narrow phone
      for (const width of [390, 360]) for (const font of ["", "DejaVu Sans"]) {
        await page.setViewportSize({ width, height: 844 });
        const over = await page.locator("#requestFilter").evaluate((bar, f) => {
          if (f) document.documentElement.style.setProperty("--sans", `"${f}", sans-serif`); else document.documentElement.style.removeProperty("--sans");
          return bar.scrollWidth - bar.clientWidth;
        }, font);
        expect.soft(over, `${lang}, ${width} px, ${font || "own font"}: tabs cut off at the edge`).toBeLessThanOrEqual(0);
      }
    } finally { await language(page, "de"); }
  }
});

test("Einstellungen: der gewählte Menüpunkt ist zu sehen, auch bei 776 px Höhe", async ({ page }) => {
  await page.setViewportSize({ width: 1220, height: 776 });
  await open(page, "/settings/logs");
  await expect(page.locator("#settingsNav a[data-section=logs]")).toBeInViewport({ ratio: 1 });
  await page.locator("#settingsNav a[data-section=health]").click();
  await expect(page.locator("#settingsNav a[data-section=health]")).toBeInViewport({ ratio: 1 });
});

test("Indexer & SABnzbd: der Untertitel behauptet nicht, es sei aus", async ({ page }) => {
  await open(page, "/settings");
  await expect(page.locator('#settingsHub .hub-tile[data-section="downloads"]')).not.toContainText("standardmäßig aus");
});

test("Regal: die Bewertung steht ganz da, in eigener Zeile", async ({ page }) => {
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 1, offset: 0, books: [{ path: "A/B", title: "Ein Buch",
    authors: ["Christiane Schünemann-Lindgren"], series: null, series_position: null, asin: "B1", format: "m4b", files: 1, findings: [],
    rating: 4.6, ratings: 12345 }] } }));
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, "/books");
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  const rating = page.locator(".lib-rows.regal .rating");
  await expect(rating).toContainText("4,6");
  const cut = await rating.evaluate((r) => {
    const box = r.getBoundingClientRect(), sub = r.closest<HTMLElement>(".book-sub")!.getBoundingClientRect();
    return box.right > sub.right + 1 || r.scrollWidth > r.clientWidth + 1 || box.top < sub.top + 5;   // cut off, or not below the name
  });
  expect(cut).toBe(false);
});

test("Suche: eine Reihe steht nur oben, wenn Titel oder Autor zur Anfrage passen", async ({ page }) => {
  const hits = [
    { asin: "B1", title: "Das Buch der Unruhe", authors: ["Fernando Pessoa"] },
    { asin: "B2", title: "Hinter den drei Kiefern", authors: ["Louise Penny"], series: "Ein Fall für Gamache", series_asin: "S1", series_position: "13" },
  ];
  await page.route("**/api/search/books", (r) => r.fulfill({ json: { books: hits, region: "de" } }));
  await open(page, "/search");
  const search = async (q: string) => {
    await page.locator("#searchQuery").fill(q);
    await page.locator("#bookLookupBtn").click();
    await expect(page.locator("#bookPick")).toContainText("Hinter den drei Kiefern");
  };
  await search("Pessoa Buch der Unruhe");
  await expect(page.locator(".series-chip")).toHaveCount(0);
  for (const q of ["Gamache", "louise penny", "Ein Fall fur Gamache", "drei Kiefern Penny"]) {
    await search(q);
    await expect(page.locator(".series-chip"), q).toHaveCount(1);
  }
});

test("Gefolgt: der Name steht in der Schreibweise des Shops", async ({ page }) => {
  let followed = "";
  await page.route("**/api/follows/works", (r) => r.fulfill({ json: { kind: "author", name: "Andreas Gruber", language: "de", follow: null, books: [] } }));
  await page.route(/\/api\/follows$/, (r) => {
    if (r.request().method() !== "POST") return r.fulfill({ json: { follows: [] } });
    followed = (r.request().postDataJSON() as { name: string }).name;
    return r.fulfill({ json: { id: 1, kind: "author", name: followed, language: "de", auto: true, since: 1, checked: null, added: 0, recent: [], fresh: [], note: "" } });
  });
  await open(page, "/discover");
  await page.locator('#discoverSections [data-section="follows"]').click();
  await page.locator(".follow-add input[type=search]").fill("Andreas gruber");
  await page.locator(".follow-add button[type=submit]").click();
  const d = page.locator("#personDialog");
  await expect(d).toContainText("Hörbücher von Andreas Gruber");
  await d.locator("#personFollow").click();
  await expect.poll(() => followed).toBe("Andreas Gruber");
});

test("Prüfkarte: ohne Laufzeit kein „–“, die Quelle steht nur einmal", async ({ page }) => {
  await withBooks(page, [job("r1", "review", { candidates: [{ asin: null, title: "Das Buch der Unruhe", authors: ["Fernando Pessoa"],
    runtime_min: 0, publisher: "Deutsche Nationalbibliothek", source: "dnb", match: { score: 0.5 } }] })]);
  await open(page, "/books");
  const meta = page.locator(".cand .cand-meta");
  await expect(meta).toBeVisible();
  await expect(meta).not.toContainText("–");
  expect((await meta.innerText()).split("Deutsche Nationalbibliothek").length - 1).toBe(1);
});
