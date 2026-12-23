import { expect, test, type Page, type Route } from "@playwright/test";

// Fixes of Search, Discover and Requests. Answers are simulated in the browser (page.route) – the server stays untouched.

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };
declare const live: { ok: boolean };

async function open(page: Page, path = "/"): Promise<string[]> {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error" && !/status of (400|404|409|429|500)|ERR_FAILED/.test(m.text())) errors.push(m.text()); });
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
  await page.goto(path);
  await expect.poll(() => page.evaluate(() => live.ok), { message: "Live-Verbindung" }).toBe(true);
  return errors;
}

test.describe.configure({ mode: "serial" });

const book = (n: number) => ({ asin: `B0REQFIX0${n}`, title: `Fixbuch ${n}`, authors: ["Fia Fix"], language: "german", runtime_min: 300, source: "audible", region: "de",
  series: "Fixreihe", series_asin: "B0FIXSERIE", series_position: String(n) });
const EMPTY_LIST = { items: [], may_search: true, sees_all: true, pending: 0, interval: 6, quota: { limit: null, used: 0, left: null } };

async function discoverMocks(page: Page, items = [book(1), book(2)]): Promise<void> {
  await page.route("**/api/discover/genres", (r) => r.fulfill({ json: { genres: [] } }));
  await page.route("**/api/discover?*", (r) => r.fulfill({ json: { items, updated: 1_700_000_000, error: null, running: false } }));
  await page.route("**/api/book/detail?*", (r) => r.fulfill({ json: { book: { ...book(1), description: "" }, similar: [], region: "de" } }));
  await page.route("**/api/requests/keys", (r) => r.fulfill({ json: { keys: {} } }));
  await page.route(/\/api\/requests(\?.*)?$/, (r) => r.request().method() === "POST"
    ? r.fulfill({ json: { id: 5, book: book(1), status: "pending", created: 1, updated: 1, mine: true } })
    : r.fulfill({ json: EMPTY_LIST }));
}

test("Detailspalte: nach „Anfragen“ zeigt sie den Stand statt eines zweiten Knopfes; „Nicht interessiert“ schließt das Buch dort", async ({ page }) => {
  await page.setViewportSize({ width: 1400, height: 900 });
  await discoverMocks(page);
  // (nothing is stored on the server: the next test wants to see both books)
  await page.route("**/api/auth/prefs/hidden", (r) => r.fulfill({ json: { hidden: ["B0REQFIX01"] } }));
  const errors = await open(page, "/discover");
  const card = page.locator("#discoverList .suggestion").first();
  await expect(page.locator("#bookDetail .detail-title")).toHaveText("Fixbuch 1");
  await expect(page.locator("#bookDetail").getByRole("button", { name: "Anfragen" })).toBeVisible();
  await card.getByRole("button", { name: "Anfragen" }).click();
  await expect(card.locator(".rtag")).toHaveText("Wartet auf Freigabe");
  await expect(page.locator("#bookDetail").getByRole("button", { name: "Anfragen" })).toHaveCount(0);
  await expect(page.locator("#bookDetail .rtag")).toHaveText("Wartet auf Freigabe");
  // hiding the book shown there: the column goes on with the next one
  await card.getByRole("button", { name: "Nicht interessiert" }).click();
  await expect(page.locator("#discoverList .suggestion")).toHaveCount(1);
  await expect(page.locator("#bookDetail .detail-title")).toHaveText("Fixbuch 2");
  expect(errors).toEqual([]);
});

test("Entdecken: eine langsame Genre-Liste hält die Bücher nicht auf", async ({ page }) => {
  await discoverMocks(page);
  let release: () => void = () => undefined;
  const gate = new Promise<void>((r) => { release = r; });
  await page.route("**/api/discover/genres", async (r: Route) => { await gate; await r.fulfill({ json: { genres: [] } }); });
  const errors = await open(page, "/discover");
  await expect(page.locator("#discoverList .suggestion")).toHaveCount(2);          // the books do not wait for the genres
  release();
  await expect(page.locator("#genreToggle")).toBeHidden();                         // (no genres in this mock)
  expect(errors).toEqual([]);
});

test("Gefolgt: ein leerer oder zu kurzer Name sagt, was fehlt", async ({ page }) => {
  await discoverMocks(page);
  await page.route("**/api/follows", (r) => r.fulfill({ json: { follows: [] } }));
  const errors = await open(page, "/discover");
  await page.getByRole("tab", { name: "Gefolgt" }).click();
  const input = page.locator(".follow-add input");
  for (const v of ["", "A"]) {
    await input.fill(v);
    await page.locator(".follow-add button[type=submit]").click();
    await expect(page.locator(".follow-add .err")).toContainText("Bitte den Namen eintragen");
    await expect(input).toHaveAttribute("aria-invalid", "true");
    await expect(page.locator("#personDialog")).not.toBeVisible();
  }
  await input.fill("Ab");
  await expect(page.locator(".follow-add .err")).toBeHidden();
  expect(errors).toEqual([]);
});

test("Reihe und Person: wird die Anfrage abgelehnt, bleibt das Fenster mit den Häkchen offen und nennt den Grund", async ({ page }) => {
  await page.setViewportSize({ width: 1400, height: 900 });
  await discoverMocks(page);
  await page.route("**/api/search/series", (r) => r.fulfill({ json: { series: { asin: "B0FIXSERIE", title: "Fixreihe", region: "de" }, books: [book(1), book(2)] } }));
  await page.route("**/api/follows/works", (r) => r.fulfill({ json: { books: [book(1), book(2)], follow: null, language: "de" } }));
  const sent: unknown[] = [];
  await page.route("**/api/requests/series", (r) => {
    sent.push(r.request().postDataJSON());
    return sent.length < 3 ? r.fulfill({ status: 429, json: { error: "Monatslimit erreicht (0 Anfragen)" } })
      : r.fulfill({ json: { status: "pending", items: [{ book: book(1), status: "pending" }, { book: book(2), status: "pending" }], skipped: [] } });
  });
  const errors = await open(page, "/discover");
  await page.locator("#bookDetail").getByRole("button", { name: /Ganze Reihe/ }).click();
  const series = page.locator("#seriesDialog");
  await expect(series.locator(".series-vol")).toHaveCount(2);
  await page.locator("#seriesOk").click();
  await expect(page.locator("#seriesError")).toHaveText("Monatslimit erreicht (0 Anfragen)");
  await expect(series).toBeVisible();
  await expect(series.locator(".series-vol input:checked")).toHaveCount(2);        // the ticks are still there
  await series.getByRole("button", { name: "Abbrechen" }).click();
  // the person window works the same way
  await page.locator("#bookDetail").getByRole("button", { name: "Fia Fix" }).first().click();
  const person = page.locator("#personDialog");
  await person.locator("#personAll").click();
  await page.locator("#personOk").click();
  await expect(page.locator("#personError")).toHaveText("Monatslimit erreicht (0 Anfragen)");
  await expect(person).toBeVisible();
  await expect(person.locator(".series-vol input:checked")).toHaveCount(2);
  await page.locator("#personOk").click();                                            // limit raised: the second try goes through
  await expect(person).not.toBeVisible();
  await expect(page.locator("#toast")).toContainText("2 Hörbücher angefragt");
  expect(errors).toEqual([]);
});

test("Downloads: Zeiten in Worten, nichts für „0:00:00“", async ({ page }) => {
  const items = [
    { id: "q1", name: "Queued", status: "Queued", progress: 0, done: false, size: "100 MB", left: "0:00:00", finished: null, error: null },
    { id: "q3", name: "Running", status: "Downloading", progress: 0.5, done: false, size: "2.5 GB", left: "1:02:03", finished: null, error: null }];
  await page.route("**/api/downloads?*", (r) => r.fulfill({ json: { configured: true, speed: "1 M", paused: false, items } }));
  const errors = await open(page, "/settings/transfers");
  const list = page.locator("#dlList");
  await expect(list.locator(".job")).toHaveCount(2);
  await expect(list).toContainText("Noch 1 Std. 2 Min.");
  await expect(list).not.toContainText("0:00:00");
  await expect(list.locator(".job").first()).not.toContainText("Noch");
  expect(errors).toEqual([]);
});

test("Anfragen: nach einer fehlgeschlagenen Aktion lädt die Liste neu; Handy: der Grund steht ganz da; „angefragt von“ nur einmal", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const req = { id: 7, book: { title: "Flüchtig", authors: ["Nina Nirgends"] }, status: "pending", created: 1_700_000_000, updated: 1_700_000_000, mine: false, user: "Eva",
    history: [{ time: 1_700_000_000, text: "Angefragt von Eva" }] };
  const searching = { id: 8, book: { title: "Unauffindbar", authors: ["Nina Nirgends"] }, status: "searching", created: 1_700_000_000, updated: 1_700_000_000, mine: false, user: "Eva",
    last_search: 1_700_000_000, seen: 12, history: [{ time: 1_700_000_000, text: "Angefragt von Eva" }] };
  let lists = 0, items = [req, searching];
  await page.route(/\/api\/requests(\?.*)?$/, (r) => { lists += 1; return r.fulfill({ json: { ...EMPTY_LIST, items, pending: 1 } }); });
  await page.route("**/api/requests/7/approve", (r) => { items = [searching]; return r.fulfill({ status: 404, json: { error: "Nicht gefunden" } }); });
  const errors = await open(page, "/requests");
  const card = page.locator("li.request", { hasText: "Flüchtig" });
  await expect(card.getByText(/^Angefragt/)).toHaveCount(1);                           // not twice
  const detail = page.locator("li.request", { hasText: "Unauffindbar" }).locator(".req-detail");
  await expect(detail).toContainText("Zuletzt gesucht");
  expect(await detail.evaluate((e) => e.scrollWidth <= e.clientWidth + 1)).toBe(true);   // wrapped, not cut off
  const before = lists;
  await card.getByRole("button", { name: "Freigeben" }).click();
  await expect(page.locator("#toast")).toContainText("Die Anfrage gibt es nicht mehr");
  await expect(card).toHaveCount(0);                                                   // the dead card is gone at once
  expect(lists).toBeGreaterThan(before);
  expect(errors).toEqual([]);
});

// -- the release window ----------------------------------------------------------------------------------------------
const release = (id: string, title: string, verdict: Record<string, unknown>) => ({ id, title, size: 300 << 20, published: null, indexer: "X", format: null, language: null,
  verdict: { ok: true, score: 1, reason: null, notes: [], kbps: 96, ...verdict } });
const wish = (id: number, title: string, more: Record<string, unknown> = {}) => ({ id, book: { title, authors: ["Fia Fix"], language: "german" }, status: "searching",
  created: 1, updated: 1, mine: true, live: null, history: [], ...more });

async function wishes(page: Page, items: unknown[]): Promise<void> {
  await page.route("**/api/requests/keys", (r) => r.fulfill({ json: { keys: {} } }));
  await page.route(/\/api\/requests(\?.*)?$/, (r) => r.fulfill({ json: { ...EMPTY_LIST, downloads: true, items } }));
}

test("Releases-Fenster: eine späte Antwort für ein anderes Buch ändert nichts, und nichts bleibt vom vorigen stehen", async ({ page }) => {
  await wishes(page, [wish(1, "Langsames Buch"), wish(2, "Schnelles Buch"), wish(3, "Kaputtes Buch")]);
  let slow: () => void = () => undefined;
  const gate = new Promise<void>((r) => { slow = r; });
  await page.route("**/api/requests/1/releases", async (r) => { await gate; await r.fulfill({ json: { query: "Fix Langsames", queries: ["Fix Langsames"], errors: [], editions: [],
    results: [release("a", "Fia Fix - Langsames Buch", {})] } }).catch(() => undefined); });
  await page.route("**/api/requests/2/releases", (r) => r.fulfill({ json: { query: "Fix Schnelles", queries: ["Fix Schnelles"], errors: [],
    editions: [{ title: "Schnelles Buch", narrators: ["Nina Neben"], year: 2009 }], results: [release("b", "Fia Fix - Schnelles Buch", {})] } }));
  await page.route("**/api/requests/3/releases", (r) => r.fulfill({ status: 502, json: { error: "Indexer X: nicht erreichbar" } }));
  const errors = await open(page, "/requests");
  const card = (t: string) => page.locator("li.request", { hasText: t }).getByRole("button", { name: "Releases" });
  const rows = page.locator("#releasesRows");
  await card("Langsames Buch").click();
  await expect(rows).toContainText("Suche …");
  await page.keyboard.press("Escape");
  await card("Schnelles Buch").click();
  await expect(rows).toContainText("Fia Fix - Schnelles Buch");
  slow();                                                                              // now the first answer arrives
  await page.waitForTimeout(300);
  await expect(rows).toContainText("Fia Fix - Schnelles Buch");
  await expect(rows).not.toContainText("Langsames");
  await expect(page.locator("#releasesEditions")).toContainText("Nina Neben");
  await page.keyboard.press("Escape");
  // the next book fails: the error, and nothing of the book before
  await card("Kaputtes Buch").click();
  await expect(rows).toContainText("Indexer X: nicht erreichbar");
  await expect(page.locator("#releasesEditions")).toBeHidden();
  await expect(page.locator("#releasesNote")).toHaveText("");
  await expect(page.locator("#releasesQuery")).not.toHaveValue(/Schnelles/);
  expect(errors.filter((e) => !/502/.test(e))).toEqual([]);
});

test("Releases-Fenster: Sperren kostet keine neue Suche, ein unsicheres Release sagt warum", async ({ page }) => {
  await wishes(page, [wish(1, "Nachtzug", { found: 1, seen: 3, last_search: 1_700_000_000, history: [{ time: 1, text: "Angefragt" },
    { time: 2, text: "1 mögliches Release, aber nicht eindeutig („Weihnachtsfolge“ im Namen) – bitte unter „Releases“ wählen" }] })]);
  let searches = 0, blocks = 0;
  await page.route("**/api/requests/1/releases", (r) => { searches++; return r.fulfill({ json: { query: "Fix Nachtzug", queries: ["Fix Nachtzug", "Nachtzug"], errors: [], editions: [],
    results: [release("a", "Fia Fix - Nachtzug - Weihnachtsfolge", { doubt: "„Weihnachtsfolge“ im Namen", notes: ["nicht automatisch: „Weihnachtsfolge“ im Namen", "MP3"] }),
      release("b", "Fia Fix - Nachtzug (gekürzt)", { ok: false, reason: "gekürzte Fassung" })] } }); });
  await page.route("**/api/requests/1/block", (r) => { blocks++; return r.fulfill({ json: {} }); });
  const errors = await open(page, "/requests");
  const card = page.locator("li.request", { hasText: "Nachtzug" });
  // the card says that there is something to choose – not "nothing suitable"
  await expect(card).toContainText("1 mögliches Release, aber nicht eindeutig");
  await expect(card).not.toContainText("nichts Passendes");
  const said = card.locator(".req-detail");                                             // the whole sentence, not its first half
  expect(await said.evaluate((e) => e.scrollWidth <= e.clientWidth + 1 && e.scrollHeight <= e.clientHeight + 1)).toBe(true);
  await card.getByRole("button", { name: "Release wählen" }).click();
  const rows = page.locator("#releasesRows tr");
  await expect(rows).toHaveCount(2);
  await expect(rows.first().locator(".verdict")).toHaveClass(/maybe/);
  await expect(rows.first()).toContainText("nicht automatisch: „Weihnachtsfolge“ im Namen");
  await expect(page.locator("#releasesNote")).toContainText("2 Releases, davon 1 passend");
  await rows.first().getByRole("button", { name: /Release sperren/ }).click();
  await expect(rows.first()).toContainText("gesperrt");
  await expect(rows).toHaveCount(2);
  await expect(page.locator("#releasesNote")).toContainText("2 Releases, davon 0 passend");
  expect([searches, blocks]).toEqual([1, 1]);
  expect(errors).toEqual([]);
});

test("Releases-Fenster: Sprache in Worten, alle Indexer; läuft schon ein Download, lädt der Knopf nicht noch einen", async ({ page }) => {
  await wishes(page, [wish(1, "Lädt schon", { status: "downloading", release: "Fia Fix - Lädt schon" })]);
  await page.route("**/api/requests/1/releases", (r) => r.fulfill({ json: { query: "Fix", queries: ["Fix"], errors: [], editions: [],
    results: [{ ...release("a", "Fia Fix - Lädt schon", {}), language: "de", also: ["Y"] }, { ...release("b", "Fia Fix - Deja charge", { ok: false, reason: "andere Sprache (fr)" }), language: "fr" }] } }));
  const errors = await open(page, "/requests");
  await page.locator("li.request").getByRole("button", { name: "Releases" }).click();
  const rows = page.locator("#releasesRows tr");
  await expect(rows.first()).toContainText("X, Y · Deutsch");
  await expect(rows.nth(1)).toContainText("FR");
  await expect(rows.first().getByRole("button", { name: "Laden", exact: true })).toBeDisabled();
  await expect(rows.first().getByRole("button", { name: "Laden", exact: true })).toHaveAttribute("title", "Für diese Anfrage läuft schon ein Download");
  expect(errors).toEqual([]);
});

test("Releases-Fenster am Telefon: viele Fassungen stehen eingeklappt, die Releases bleiben im Bild", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await wishes(page, [wish(1, "Odyssee")]);
  const others = Array.from({ length: 8 }, (_, i) => ({ title: "Odyssee", narrators: [`Sprecher ${i}`], year: 2010 + i, runtime_min: 300 }));
  await page.route("**/api/requests/1/releases", (r) => r.fulfill({ json: { query: "Homer Odyssee", queries: ["Homer Odyssee"], errors: [], editions: others,
    results: [release("a", "Homer - Odyssee", {})] } }));
  const errors = await open(page, "/requests");
  await page.locator("li.request").getByRole("button", { name: "Releases" }).click();
  await expect(page.locator("#releasesRows tr").first()).toContainText("Homer - Odyssee");
  const box = page.locator("#releasesEditions");
  await expect(box.locator("summary")).toContainText("9 Fassungen");
  await expect(box.getByText("Sprecher 3")).toBeHidden();
  await expect(page.locator("#releasesRows tr").first().getByRole("button", { name: "Laden", exact: true })).toBeInViewport();
  await box.locator("summary").click();
  await expect(box.getByText("Sprecher 3")).toBeVisible();
  expect(errors).toEqual([]);
});

test("Handy: ein langer Autorenname bricht linksbündig um, nicht mittig", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 780 });
  const author = "Jürgen Überlängstnachname-Schöllhammer-Weißenböck";
  await page.route(/\/api\/requests(\?.*)?$/, (r) => r.fulfill({ json: { ...EMPTY_LIST,
    items: [{ id: 1, book: { ...book(1), authors: [author] }, status: "pending", created: 1, updated: 1, mine: true }] } }));
  await open(page, "/requests");
  const starts = await page.locator("#requestList .person-link").evaluate((e) => {
    const range = document.createRange();
    range.selectNodeContents(e);
    return [...range.getClientRects()].map((r) => Math.round(r.left));
  });
  expect(starts.length).toBeGreaterThan(1);                        // the name does wrap here
  expect(new Set(starts).size).toBe(1);
});

test("Entdecken → Gefolgt: keine Vorschläge der vorigen Liste, auch nicht bei gewähltem Genre", async ({ page }) => {
  await page.setViewportSize({ width: 1400, height: 900 });
  await discoverMocks(page);
  await page.route("**/api/discover/genres", (r) => r.fulfill({ json: { genres: [{ id: "g1", name: "Krimi", nonfiction: false, children: [] }] } }));
  await page.route("**/api/discover?*", (r) => r.fulfill({ json: { items: [{ ...book(1), genres: ["Krimi"] }], updated: 1, error: null, running: false } }));
  let release: () => void = () => undefined;
  const gate = new Promise<void>((r) => { release = r; });
  await page.route("**/api/follows", async (r) => { await gate; await r.fulfill({ json: { follows: [] } }); });
  await page.addInitScript(() => localStorage.setItem("br:discoverGenre", JSON.stringify("g1")));
  const errors = await open(page, "/discover");
  await expect(page.locator("#discoverList .suggestion")).toHaveCount(1);
  await expect(page.locator("#bookDetail .detail-title")).toHaveText("Fixbuch 1");
  await page.getByRole("tab", { name: "Gefolgt" }).click();
  await page.waitForTimeout(300);                                  // the follows are still on their way
  await expect(page.locator("#discoverList .suggestion")).toHaveCount(0);
  await expect(page.locator("#bookDetail .detail-title")).toHaveCount(0);
  release();
  await expect(page.locator(".follow-add")).toBeVisible();
  await expect(page.locator("#bookDetail .detail-title")).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("Entdecken: eine späte Antwort ersetzt nicht die Liste eines anderen Reiters", async ({ page }) => {
  await discoverMocks(page);
  const gate = (): { wait: Promise<void>; open: () => void } => {
    let open: () => void = () => undefined;
    const wait = new Promise<void>((r) => { open = r; });
    return { wait, open };
  };
  const suggestions = gate(), follows = gate();
  await page.route("**/api/discover?*", async (r) => { await suggestions.wait; await r.fulfill({ json: { items: [book(1)], updated: 1, error: null, running: false } }); });
  await page.route("**/api/follows", async (r) => { await follows.wait; await r.fulfill({ json: { follows: [] } }); });
  const errors = await open(page, "/discover");
  // suggestions still on their way, "Gefolgt" is opened – and they arrive afterwards
  await page.getByRole("tab", { name: "Gefolgt" }).click();
  follows.open();
  await expect(page.locator(".follow-add")).toBeVisible();
  const late = page.waitForResponse((r) => r.url().includes("/api/discover?"));
  suggestions.open();
  await late;
  await page.waitForTimeout(300);
  await expect(page.locator(".follow-add")).toBeVisible();
  await expect(page.locator("#discoverList .suggestion")).toHaveCount(0);
  // and the other way round: the follows arrive late, the suggestions stay
  const slow = gate();
  await page.route("**/api/follows", async (r) => { await slow.wait; await r.fulfill({ json: { follows: [] } }); });
  await page.getByRole("tab", { name: "Für dich" }).click();
  await expect(page.locator("#discoverList .suggestion")).toHaveCount(1);
  await page.getByRole("tab", { name: "Gefolgt" }).click();
  await page.getByRole("tab", { name: "Für dich" }).click();
  await expect(page.locator("#discoverList .suggestion")).toHaveCount(1);
  const lateFollows = page.waitForResponse((r) => r.url().endsWith("/api/follows"));
  slow.open();
  await lateFollows;
  await page.waitForTimeout(300);
  await expect(page.locator("#discoverList .suggestion")).toHaveCount(1);
  await expect(page.locator(".follow-add")).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("Reihe und Person: eine späte Antwort ersetzt nicht das, was inzwischen geöffnet wurde", async ({ page }) => {
  await discoverMocks(page);
  let release: () => void = () => undefined;
  const gate = new Promise<void>((r) => { release = r; });
  await page.route("**/api/follows/works", async (r) => {
    const language = (r.request().postDataJSON() as { language: string }).language;
    if (language === "de") await gate;                               // the German list takes long
    await r.fulfill({ json: { books: [{ ...book(1), title: language === "de" ? "Deutsches Buch" : "English Book" }], follow: null, language } });
  });
  await page.route("**/api/search/series", async (r) => {
    const asin = (r.request().postDataJSON() as { asin: string }).asin;
    if (asin === "SLOW") await gate;
    await r.fulfill({ json: { series: { asin, title: `Reihe ${asin}`, region: "de" }, books: [{ ...book(1), title: `Band aus ${asin}` }] } });
  });
  const errors = await open(page, "/discover");
  await page.locator("#discoverList .suggestion").first().getByRole("button", { name: "Fia Fix" }).click();
  await page.locator("#personDialog").getByText("Englisch").click();
  await expect(page.locator("#personBooks b")).toHaveText("English Book");
  const late = page.waitForResponse((r) => r.url().includes("/api/follows/works"));
  release();
  await late;
  await page.waitForTimeout(300);
  await expect(page.locator("#personBooks b")).toHaveText("English Book");

  // a series: opened, closed again, another one opened – the first answers only now
  await page.locator("#personDialog").getByRole("button", { name: "Schließen" }).first().click();
  let releaseSeries: () => void = () => undefined;
  const slow = new Promise<void>((r) => { releaseSeries = r; });
  await page.route("**/api/search/series", async (r) => {
    const asin = (r.request().postDataJSON() as { asin: string }).asin;
    if (asin === "SLOW") await slow;
    await r.fulfill({ json: { series: { asin, title: `Reihe ${asin}`, region: "de" }, books: [{ ...book(1), title: `Band aus ${asin}` }] } });
  });
  const openOne = (asin: string) => page.evaluate((a) => { void (window as unknown as { openSeries: (b: unknown) => Promise<void> })
    .openSeries({ series_asin: a, series: a, title: a, authors: [] }); }, asin);
  await openOne("SLOW");
  await page.locator("#seriesDialog").getByRole("button", { name: "Abbrechen" }).click();
  await openOne("FAST");
  await expect(page.locator("#seriesVolumes b")).toContainText("Band aus FAST");
  const lateSeries = page.waitForResponse((r) => r.url().includes("/api/search/series"));
  releaseSeries();
  await lateSeries;
  await page.waitForTimeout(300);
  await expect(page.locator("#seriesVolumes b")).toContainText("Band aus FAST");
  await expect(page.locator("#seriesTitle")).toContainText("Reihe FAST");
  expect(errors).toEqual([]);
});

test("Personen-Fenster: „automatisch anfragen“ und der Folgen-Stand bleiben nicht von der vorigen Person", async ({ page }) => {
  await discoverMocks(page, [book(1), { ...book(2), authors: ["Otto Anders"] }]);
  let release: () => void = () => undefined;
  const gate = new Promise<void>((r) => { release = r; });
  await page.route("**/api/follows/works", async (r) => {
    const { name } = r.request().postDataJSON() as { name: string };
    const followed = name === "Fia Fix";
    if (!followed) await gate;
    await r.fulfill({ json: { books: [], language: "de",
      follow: followed ? { id: 1, kind: "author", name, language: "de", auto: true, since: 1, checked: 1, added: 0, recent: [], fresh: [], note: "" } : null } });
  });
  const errors = await open(page, "/discover");
  await page.getByRole("button", { name: "Fia Fix" }).first().click();
  await expect(page.locator("#personAuto")).toBeChecked();
  await page.locator("#personDialog").getByRole("button", { name: "Schließen" }).first().click();
  await page.getByRole("button", { name: "Otto Anders" }).first().click();
  await expect(page.locator("#personFollowState")).toHaveText("");           // still loading: nothing of Fia Fix
  await expect(page.locator("#personFollow")).toHaveText("Folgen");
  await expect(page.locator("#personAuto")).not.toBeChecked();
  release();
  await expect(page.locator("#personFollowState")).toHaveText("Nicht gefolgt.");
  await expect(page.locator("#personAuto")).not.toBeChecked();
  expect(errors).toEqual([]);
});

test("Anfragen: eine späte Antwort bringt eine gelöschte Anfrage nicht zurück", async ({ page }) => {
  const item = { id: 1, book: book(1), status: "pending", created: 1, updated: 1, mine: true };
  let items = [item], hold = false;
  let release: () => void = () => undefined;
  const gate = new Promise<void>((r) => { release = r; });
  await page.route(/\/api\/requests(\?.*)?$/, async (r) => {
    const answer = { ...EMPTY_LIST, items };
    if (hold) { hold = false; await gate; }
    await r.fulfill({ json: answer });
  });
  await page.route("**/api/requests/1", (r) => { items = []; return r.fulfill({ json: { ok: true } }); });
  const errors = await open(page, "/requests");
  await expect(page.locator("#requestList .request")).toHaveCount(1);
  hold = true;
  const asked = page.waitForRequest(/\/api\/requests$/);
  await page.evaluate(() => { void (window as unknown as { loadRequests: () => Promise<void> }).loadRequests(); });   // a poll on its way
  await asked;
  await page.locator("#requestList .request").getByRole("button", { name: "Anfrage löschen" }).click();
  await page.locator("#confirmOk").click();
  await expect(page.locator("#requestList .request")).toHaveCount(0);
  release();
  await page.waitForTimeout(500);
  await expect(page.locator("#requestList .request")).toHaveCount(0);
  expect(errors).toEqual([]);
});
