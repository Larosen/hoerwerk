import { expect, test, type Page } from "@playwright/test";

// The settings pages: what a refused save shows at the field, what a save sends, what it shows afterwards, and the
// answers of the connection tests. Services and slow or failing answers are simulated in the browser (page.route).

declare const live: { ok: boolean };
declare const router: { asking: boolean };

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };
const FORM = "#settingsForm";
const SOURCES = "#sourcesForm";

async function open(page: Page, path: string): Promise<string[]> {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error" && !/status of (400|500)|net::ERR_FAILED|Failed to load resource/.test(m.text())) errors.push(m.text());
  });
  const res = await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } });
  expect(res.status()).toBe(200);
  await page.goto(path);
  await expect.poll(() => page.evaluate(() => live.ok), { message: "Live-Verbindung" }).toBe(true);
  await expect(page.locator(`${FORM}, ${SOURCES}`).first()).not.toHaveAttribute("aria-busy", "true");
  return errors;
}

const settings = async (page: Page): Promise<Record<string, unknown>> => (await page.request.get("/api/settings")).json();
const toasts = (page: Page) => page.locator("#toast .toast-item .toast-text");
const put = (page: Page, data: unknown) => page.request.put("/api/settings", { headers: OWN, data });
const save = (page: Page, form = FORM) => page.locator(`${form} button[type=submit]`).click();

test.describe.configure({ mode: "serial" });

test("Zahlen: ein unsinniger Wert wird am Feld gemeldet – mit dem Namen aus dem Formular, nicht dem Schlüssel", async ({ page }) => {
  const errors = await open(page, "/settings/library");
  const input = page.locator(`${FORM} [name=ab_threshold]`);
  await input.fill("80");
  await save(page);
  await expect(input).toHaveAttribute("aria-invalid", "true");
  await expect(input).toBeFocused();
  await expect(page.locator(`${FORM} .field-err`).first()).toHaveText("Mindest-Trefferquote: bitte einen Wert von 0,5 bis 1 angeben");
  await expect(toasts(page).first()).not.toContainText("ab_threshold");
  expect((await settings(page)).ab_threshold).toBe(0.8);
  await input.fill("0.9");                                         // typing takes the mark away; a good value saves
  await expect(input).not.toHaveAttribute("aria-invalid", "true");
  await save(page);
  await expect(toasts(page).last()).toHaveText("Einstellungen gespeichert");
  expect((await settings(page)).ab_threshold).toBe(0.9);
  await put(page, { ab_threshold: 0.8 });
  expect(errors).toEqual([]);
});

test("Eine leere Zahl wird am Feld gemeldet, und das ntfy-Thema ebenfalls – auch von einer anderen Seite aus", async ({ page }) => {
  const errors = await open(page, "/settings/notify");
  await page.locator(`${FORM} [name=ntfy_url]`).fill("http://127.0.0.1:9");
  await page.locator(`${FORM} [name=ntfy_topic]`).fill("mein topic!");
  await save(page);
  await expect(page.locator(`${FORM} [name=ntfy_topic]`)).toHaveAttribute("aria-invalid", "true");
  await expect(page.locator(`${FORM} [name=ntfy_topic]`)).toBeFocused();
  // the part is refused as a whole: nothing of it is stored
  expect((await (await page.request.get("/api/notify")).json()).topic).toBe("");
  await page.locator(`${FORM} [name=ntfy_topic]`).fill("");
  await page.locator(`#settingsNav a[data-section=library]`).click();
  await page.locator("#confirmDialog[open] button[value=ok]").click();    // the address was not saved: thrown away
  // one request carries both parts – put a change into the notification fields behind the page on show
  await page.locator(`${FORM} [name=ntfy_url]`).evaluate((i: HTMLInputElement) => { i.value = "http://127.0.0.1:9"; });
  await page.locator(`${FORM} [name=ab_settle]`).fill("");
  await save(page);
  await expect(page.locator(`${FORM} [name=ab_settle]`)).toHaveAttribute("aria-invalid", "true");
  expect((await (await page.request.get("/api/notify")).json()).url).toBe("");   // the ntfy part was not stored either
  expect(errors).toEqual([]);
});

test("Zwei Tabs: gespeichert wird nur, was geändert wurde", async ({ page, context }) => {
  const errors = await open(page, "/settings/general");
  const b = await context.newPage();
  await b.goto("/settings/convert");
  await expect(b.locator(FORM)).not.toHaveAttribute("aria-busy", "true");
  await page.locator(`${FORM} [name=public_url]`).fill("https://tab-a.example.de");
  await save(page);
  await expect(toasts(page).last()).toHaveText("Einstellungen gespeichert");
  const bodies: string[] = [];
  b.on("request", (r) => { if (r.method() === "PUT" && r.url().endsWith("/api/settings")) bodies.push(r.postData() || ""); });
  await b.locator(`${FORM} [name=bitrate]`).selectOption("96k");
  await save(b);
  await expect(toasts(b).last()).toHaveText("Einstellungen gespeichert");
  expect(JSON.parse(bodies[0])).toEqual({ bitrate: "96k" });
  const s = await settings(page);
  expect([s.public_url, s.bitrate]).toEqual(["https://tab-a.example.de", "96k"]);
  await put(page, { public_url: "", bitrate: "auto" });
  expect(errors).toEqual([]);
});

test("Benachrichtigungen: geändert wird nur, was getippt wurde; ein leeres Geheimnis bleibt erhalten", async ({ page }) => {
  const errors = await open(page, "/settings/notify");
  await page.route("**/api/settings", (r) => r.request().method() === "PUT" ? (bodies.push(r.request().postData() || ""), r.continue()) : r.continue());
  const bodies: string[] = [];
  await page.locator(`${FORM} [name=ntfy_url]`).fill("http://127.0.0.1:9");
  await page.locator(`${FORM} [name=ntfy_topic]`).fill("e2e-diff");
  await page.locator(`${FORM} [name=ntfy_token]`).fill("geheim-token");
  await save(page);
  await expect(toasts(page).last()).toHaveText("Einstellungen gespeichert");
  expect(JSON.parse(bodies[0])).toEqual({ ntfy: { url: "http://127.0.0.1:9", topic: "e2e-diff", token: "geheim-token" } });
  await expect(page.locator(`${FORM} [name=ntfy_token]`)).toHaveAttribute("placeholder", "Gespeichert – leer lassen");
  await page.locator(`${FORM} [name=ntfy_user]`).fill("anna");               // token stays empty: kept
  await save(page);
  await expect(toasts(page).last()).toHaveText("Einstellungen gespeichert");
  expect(JSON.parse(bodies[1])).toEqual({ ntfy: { user: "anna" } });
  const n = await (await page.request.get("/api/notify")).json();
  expect([n.topic, n.user, n.token_set]).toEqual(["e2e-diff", "anna", true]);
  await page.request.put("/api/notify", { headers: OWN, data: { url: "", topic: "", user: "", token: "", events: {} } });
  expect(errors).toEqual([]);
});

test("Benachrichtigungen: sind die gespeicherten Werte nicht geladen, bleibt das Formular gesperrt (Erneut laden)", async ({ page }) => {
  let fail = true;
  await page.route("**/api/notify", (r) => r.request().method() === "GET" && fail
    ? r.fulfill({ status: 500, json: { error: "Testfehler" } }) : r.continue());
  await open(page, "/settings/notify");
  await expect(page.locator(`${FORM} .load-failed`)).toBeVisible();
  await expect(page.locator(`${FORM} [name=ntfy_topic]`)).toBeDisabled();
  await expect(page.locator(`${FORM} button[type=submit]`)).toBeDisabled();
  fail = false;
  await page.locator(`${FORM} .load-failed button`).click();
  await expect(page.locator(`${FORM} [name=ntfy_topic]`)).toBeEnabled();
  await expect(page.locator(`${FORM} .load-failed`)).toHaveCount(0);
});

test("Telegram: der Chat wird gesucht statt abgetippt, und ohne Chat-ID ist es wieder aus", async ({ page }) => {
  const errors = await open(page, "/settings/notify");
  const token = page.locator(`${FORM} [name=telegram_token]`), chat = page.locator(`${FORM} [name=telegram_chat]`);
  const find = page.locator("#telegramFindBtn"), hits = page.locator("#telegramChats"), stateText = page.locator("#telegramState");
  const SECRET = "123456:nur-ein-token-fuer-den-test";
  await expect(stateText).toHaveText("Nicht eingerichtet");
  await find.click();                                                // the server's own answers: no token, not a token
  await expect(token).toHaveAttribute("aria-invalid", "true");
  await expect(page.locator(`${FORM} .field-err`).first()).toHaveText("Bitte zuerst den Bot-Token von @BotFather eintragen");
  await token.fill("kein token");
  await find.click();
  await expect(page.locator(`${FORM} .field-err`).first()).toHaveText("Telegram: Der Bot-Token stimmt nicht");
  await expect(token).toHaveValue("kein token");
  let chats: unknown[] = [];
  const asked: unknown[] = [];
  await page.route("**/api/notify/telegram/chats", (r) => { asked.push(r.request().postDataJSON()); return r.fulfill({ json: { bot: "hoerwerk_test_bot", chats } }); });
  await token.fill(SECRET);
  await find.click();
  await expect(hits).toContainText("Noch hat niemand geschrieben");
  await expect(hits.locator("a")).toHaveAttribute("href", "https://t.me/hoerwerk_test_bot");
  expect(asked).toEqual([{ telegram_token: SECRET }]);
  chats = [{ id: "4711", name: "Anna Muster", group: false }, { id: "-100200", name: "<b>Familie</b>", group: true }];
  await find.click();
  await expect(hits.locator("button")).toHaveText(["Anna Muster (Privat) 4711", "<b>Familie</b> (Gruppe) -100200"]);
  await hits.locator("button").last().click();
  await expect(chat).toHaveValue("-100200");
  await expect(hits).toBeHidden();
  const bodies: unknown[] = [];
  await page.route("**/api/settings", (r) => { if (r.request().method() === "PUT") bodies.push(r.request().postDataJSON()); return r.continue(); });
  await save(page);
  await expect(toasts(page).last()).toHaveText("Einstellungen gespeichert");
  expect(bodies).toEqual([{ ntfy: { telegram_token: SECRET, telegram_chat: "-100200" } }]);
  await expect(stateText).toHaveText("Eingerichtet");
  await expect(token).toHaveValue("");
  await expect(token).toHaveAttribute("placeholder", "Gespeichert – leer lassen");
  await chat.fill("Anna");                                           // refused at the field, nothing lost
  await save(page);
  await expect(chat).toHaveAttribute("aria-invalid", "true");
  await expect(chat).toHaveValue("Anna");
  await chat.fill("");
  await save(page);
  await expect(stateText).toHaveText("Nicht eingerichtet");
  await expect(token).toHaveAttribute("placeholder", "");
  expect(errors).toEqual([]);
});

test("Testnachricht: jeder Weg hat seine eigene, ein Doppelklick schickt eine, und ein Fehler steht da", async ({ page }) => {
  const errors = await open(page, "/settings/notify");
  const sent: unknown[] = [];
  let answer = { ok: true, message: "Testnachricht gesendet" };
  await page.route("**/api/notify/test", async (r) => {
    sent.push(r.request().postDataJSON());
    await new Promise((done) => setTimeout(done, 300));
    return r.fulfill({ json: answer });
  });
  await page.locator("#telegramTestBtn").dblclick();
  await expect(toasts(page).last()).toHaveText("✓ Testnachricht gesendet");
  await expect(page.locator("#telegramTestBtn")).toBeEnabled();
  answer = { ok: false, message: "ntfy: Zugang abgelehnt – Token oder Passwort prüfen" };
  await page.locator("#notifyTestBtn").click();
  await expect(toasts(page).last()).toHaveText("✗ ntfy: Zugang abgelehnt – Token oder Passwort prüfen");
  expect(sent).toEqual([{ channel: "telegram" }, { channel: "ntfy" }]);
  await page.route("**/api/notify/telegram/chats", (r) => r.fulfill({ status: 500, json: { error: "Testfehler" } }));
  await page.locator("#telegramFindBtn").click();
  await expect(toasts(page).last()).toHaveText("Testfehler");
  await expect(page.locator("#telegramFindBtn")).toBeEnabled();
  expect(errors).toEqual([]);
});

test("Eine späte Antwort einer früheren Seite überschreibt nichts, was inzwischen gewählt wurde", async ({ page }) => {
  await open(page, "/settings/convert");
  let n = 0;
  await page.route("**/api/settings", async (r) => {
    if (r.request().method() !== "GET") return r.continue();
    n += 1;
    const mine = n;
    const resp = await r.fetch();
    await new Promise((done) => setTimeout(done, mine === 1 ? 1500 : 300));
    await r.fulfill({ response: resp }).catch(() => undefined);
  });
  await page.goto("/settings/convert");
  await page.locator("a[href='/discover']:visible").first().click();
  await page.locator("#settingsBtn").click();
  await page.locator("a[data-section=convert]:visible").first().click();
  const sel = page.locator(`${FORM} [name=bitrate]`);
  await expect(sel).toBeEnabled();
  await expect(page.locator(FORM)).not.toHaveAttribute("aria-busy", "true");
  await sel.selectOption("192k");
  await page.waitForTimeout(2000);
  await expect(sel).toHaveValue("192k");
});

test("Nach dem Speichern zeigt das Formular, was der Server gespeichert hat", async ({ page }) => {
  const errors = await open(page, "/settings/general");
  await page.locator(`${FORM} [name=public_url]`).fill("Hoerwerk.Example.DE:8443/");
  await save(page);
  await expect(toasts(page).last()).toHaveText("Einstellungen gespeichert");
  await expect(page.locator(`${FORM} [name=public_url]`)).toHaveValue("https://hoerwerk.example.de:8443");
  await put(page, { public_url: "" });
  expect(errors).toEqual([]);
});

test("Aufräumen von desc.txt und reader.txt: das Formular zeigt, dass beides ausgeschaltet ist", async ({ page }) => {
  const errors = await open(page, "/settings/library");
  await put(page, { write_desc: true });
  await page.reload();
  await expect(page.locator(`${FORM} [name=write_desc]`)).toBeChecked();
  await page.route("**/api/library/cleanup", async (r) => {
    if (r.request().method() === "GET") return r.fulfill({ json: { count: 1, folders: 1, examples: ["a/desc.txt"] } });
    await put(page, { write_desc: false, write_reader: false });
    await r.fulfill({ json: { removed: 1, errors: [] } });
  });
  await page.locator("#libraryCleanBtn").click();
  await expect(page.locator("#confirmText")).toHaveText("1 überflüssige Datei (desc.txt, reader.txt) in 1 Buchordner löschen? Hörbücher und Cover bleiben.");
  await page.locator("#confirmDialog button.primary").click();
  await expect(page.locator(`${FORM} [name=write_desc]`)).not.toBeChecked();
  expect(errors).toEqual([]);
});

test("Mehrzahl: der Papierkorb und das Aufräumen sagen bei einem Eintrag Einzahl, bei mehreren Mehrzahl", async ({ page }) => {
  let items = 1;
  await page.route("**/api/bin", (r) => r.request().method() === "GET"
    ? r.fulfill({ json: { items, bytes: 20000, size: "20 kB", days: 30, nas: [] } }) : r.continue());
  await page.route("**/api/library/cleanup", (r) => r.fulfill({ json: { count: items, folders: items, examples: [] } }));
  await open(page, "/settings/library");
  await expect(page.locator("#binInfo")).toHaveText("Im Papierkorb: 20 kB in 1 Eintrag");
  items = 3;
  await page.reload();
  await expect(page.locator("#binInfo")).toHaveText("Im Papierkorb: 20 kB in 3 Einträgen");
  await page.locator("#libraryCleanBtn").click();
  await expect(page.locator("#confirmText")).toHaveText("3 überflüssige Dateien (desc.txt, reader.txt) in 3 Buchordnern löschen? Hörbücher und Cover bleiben.");
});

test("Pfad-Vorschau: ein leeres Muster zeigt, was das Speichern tut (die Vorgabe)", async ({ page }) => {
  await open(page, "/settings/library");
  await put(page, { ab_folder_template: "{author} - {title}" });
  await page.reload();
  const preview = page.locator("#pathPreview code").first();
  await expect(preview).toContainText(" - ");
  await page.locator(`${FORM} [name=ab_folder_template]`).fill("");
  await expect(preview).not.toContainText("Arthur Conan Doyle - ");
  await expect(preview).toContainText("Arthur Conan Doyle/Sherlock Holmes/");
  await put(page, { ab_folder_template: "{author}/[{series}/][{series_position:2} - ]{title}" });
});

test("Indexer ohne Adresse: die Zeile wird gemeldet, nichts verschwindet leise", async ({ page }) => {
  const errors = await open(page, "/settings/downloads");
  await page.locator("#downloadsOn").check();
  const row = page.locator("#indexerRows .indexer-row").first();
  await row.locator("[name=name]").fill("Mein Indexer");
  await row.locator("[name=apikey]").fill("geheim-123");
  await save(page, SOURCES);
  await expect(row.locator("[name=url]")).toHaveAttribute("aria-invalid", "true");
  await expect(row.locator("[name=url]")).toBeFocused();
  await expect(toasts(page).first()).toContainText("Mein Indexer");
  await expect(row.locator("[name=name]")).toHaveValue("Mein Indexer");
  expect((await (await page.request.get("/api/sources")).json()).indexers).toEqual([]);
  expect(errors).toEqual([]);
});

test("Prowlarr übernehmen: getippte, noch nicht gespeicherte Zeilen und Felder bleiben", async ({ page }) => {
  const errors = await open(page, "/settings/downloads");
  await page.route("**/api/sources/prowlarr", (r) => r.fulfill({ json: {
    result: { added: 1, known: 0, skipped: 0 },
    sources: { on: true, indexers: [{ id: "p1", name: "Prowlarr: NZBgeek", url: "http://p/1", categories: "3030", enabled: true, apikey_set: true }],
      sab: {}, configured: { indexers: 1, sab: false } } } }));
  await page.locator("#downloadsOn").check();
  const row = page.locator("#indexerRows .indexer-row").first();
  await row.locator("[name=name]").fill("Mein Indexer");
  await row.locator("[name=url]").fill("http://127.0.0.1:18339/api");
  await page.locator(`${SOURCES} [name=sab_category]`).fill("audiobooks");
  await page.locator(".prowlarr-box summary").click();
  await page.locator("#prowlarrUrl").fill("http://127.0.0.1:18332");
  await page.locator("#prowlarrKey").fill("pk");
  await page.locator("#prowlarrGo").click();
  await expect(page.locator("#indexerRows .indexer-row [name=name]")).toHaveCount(2);
  await expect(page.locator("#indexerRows .indexer-row [name=name]").first()).toHaveValue("Mein Indexer");
  await expect(page.locator("#indexerRows .indexer-row [name=name]").nth(1)).toHaveValue("Prowlarr: NZBgeek");
  await expect(page.locator(`${SOURCES} [name=sab_category]`)).toHaveValue("audiobooks");
  await expect(page.locator("#downloadsOn")).toBeChecked();
  expect(errors).toEqual([]);
});

/** Services answer as the test says: PUT /api/sources stores what is sent (simulated), the tests answer from `answers`. */
async function fakeSources(page: Page, state: { sources: Record<string, unknown>; tests: Record<string, { ok: boolean; message: string }>; after?: () => void; afterTest?: () => void }): Promise<void> {
  await page.route("**/api/sources", async (r) => {
    if (r.request().method() === "PUT") { state.after?.(); return r.fulfill({ json: state.sources }); }
    return r.fulfill({ json: state.sources });
  });
  await page.route("**/api/sources/test", (r) => { state.afterTest?.(); return r.fulfill({ json: state.tests[r.request().postDataJSON().kind] }); });
}
const base = (over: Record<string, unknown>): Record<string, unknown> => ({
  on: false, indexers: [], sab: {}, configured: { indexers: 0, sab: false }, ...over });

test("Verbindungstest: die gewählte Bibliothek steht sofort im Formular", async ({ page }) => {
  const state = {
    sources: base({ abs: { url: "http://x:1", library: "", library_name: "", token_set: true, configured: false } }),
    tests: { abs: { ok: true, message: "Audiobookshelf: verbunden, Bibliothek „Hörbücher“ gewählt" } } as Record<string, { ok: boolean; message: string }>,
  };
  await open(page, "/settings/services");
  await fakeSources(page, state);
  await page.locator(`${SOURCES} [name=abs_url]`).fill("http://x:1");
  await page.locator(`${SOURCES} [name=abs_token]`).fill("t");
  const after = page.waitForResponse((r) => r.url().endsWith("/api/sources/test"));
  state.afterTest = () => { state.sources = base({ abs: { url: "http://x:1", library: "lib_abc", library_name: "Hörbücher", token_set: true, configured: true } }); };
  await save(page, SOURCES);
  await after;
  await expect(page.locator(`${SOURCES} [name=abs_library]`)).toHaveValue("lib_abc");
  await expect(page.locator(`${SOURCES} .chosen-name`)).toHaveText("Gewählt: Hörbücher");
});

test("Verbindungstest: Ergebnisse ohne doppeltes Präfix und ohne rohe Codes", async ({ page }) => {
  const state = {
    sources: base({ on: true, configured: { indexers: 0, sab: true }, sab: { url: "http://s:1", apikey_set: true },
      abs: { url: "http://x:1", token_set: true }, plex: { url: "http://y:1", token_set: true } }),
    tests: {
      sab: { ok: false, message: "SABnzbd: Zugangsdaten falsch" }, abs: { ok: false, message: "Audiobookshelf: Serverfehler (500)" },
      plex: { ok: true, message: "Plex: verbunden, Mediathek „Hörbücher“" },
    } as Record<string, { ok: boolean; message: string }>,
  };
  await open(page, "/settings/services");
  await fakeSources(page, state);
  await save(page, SOURCES);
  await expect(toasts(page).last()).toHaveText("✗ SABnzbd: Zugangsdaten falsch · ✗ Audiobookshelf: Serverfehler (500) · ✓ Plex: verbunden, Mediathek „Hörbücher“");
});

test("Geänderte Adresse: der gelöschte Schlüssel wird gesagt, das Feld sagt nicht mehr „Gespeichert“", async ({ page }) => {
  const state = {
    sources: base({ abs: { url: "http://x:1", library: "", token_set: true } }), tests: {} as Record<string, { ok: boolean; message: string }>,
  };
  await open(page, "/settings/services");
  await fakeSources(page, state);
  await page.reload();
  await expect(page.locator(`${SOURCES} [name=abs_token]`)).toHaveAttribute("placeholder", "Gespeichert – leer lassen");
  await page.locator(`${SOURCES} [name=abs_url]`).fill("http://other:2");
  state.after = () => { state.sources = base({ abs: { url: "http://other:2", library: "", token_set: false } }); };
  await save(page, SOURCES);
  await expect(toasts(page).first()).toContainText("Audiobookshelf: Die Adresse hat sich geändert");
  await expect(page.locator(`${SOURCES} [name=abs_token]`)).toHaveAttribute("placeholder", "API-Token");
});

test("Downloads: die Zustände von SABnzbd stehen auf Deutsch, mit Prozent", async ({ page }) => {
  const item = (id: string, status: string) => ({ id, name: "Buch " + status, status, progress: 0.42, done: false, size: "1 MB", left: "0:05:00" });
  await page.route("**/api/downloads?*", (r) => r.fulfill({ json: { configured: true, speed: "1 M", paused: false,
    items: ["Downloading", "Queued", "Paused", "Grabbing", "Fetching", "Verifying", "Repairing", "Extracting", "Unbekannt"].map((s) => item(s, s)) } }));
  await open(page, "/settings/transfers");
  await expect(page.locator("#dlList .badge")).toHaveText(["Lädt 42%", "Wartet 42%", "Pausiert 42%", "Holt die NZB-Datei 42%",
    "Holt Dateien nach 42%", "Prüft Dateien 42%", "Repariert 42%", "Entpackt 42%", "Unbekannt 42%"]);
});

test("Anmeldung & Sicherheit: lässt sich der Anbieter nicht laden, steht der Fehler da, mit Erneut versuchen, und Speichern ist gesperrt", async ({ page }) => {
  let fail = true;
  await page.route("**/api/sso", (r) => r.request().method() === "GET" && fail ? r.fulfill({ status: 500, json: { error: "Testfehler" } }) : r.continue());
  await open(page, "/settings/security");
  await expect(page.locator("#ssoState")).toContainText("Testfehler");
  await expect(page.locator("#ssoSave")).toBeDisabled();
  fail = false;
  await page.locator("#ssoState .sso-retry").click();
  await expect(page.locator("#ssoSave")).toBeEnabled();
  await expect(page.locator("#ssoState")).toHaveText("Nicht eingerichtet");
});

test("Systemprüfung direkt geöffnet: die Live-Verbindung wird erst beurteilt, wenn sie sich entschieden hat", async ({ page }) => {
  await open(page, "/settings/general");
  // a connection that takes a moment (slow line, far away): the check must not call it broken meanwhile
  await page.route("**/api/events?*", async (r) => {
    await new Promise((done) => setTimeout(done, 1500));
    await r.continue().catch(() => { /* the page was left */ });
  });
  await page.goto("/settings/health");
  await expect(page.locator("#healthList")).toContainText("Live-Aktualisierung funktioniert");
  await expect(page.locator("#healthList")).not.toContainText("Live-Aktualisierung funktioniert nicht");
});

test("Englisch: Gründe, die der Server früher notiert hat, stehen auch auf Englisch da", async ({ page }) => {
  await open(page, "/settings/general");
  await put(page, { language: "en" });
  try {
    await page.reload();
    const words = await page.evaluate(() => (window as unknown as { recorded: (s: string) => string }).recorded(
      "Schon in der Bibliothek: Funke/Tintenherz (2003) (gleicher Autor und Titel) – bitte entscheiden"));
    expect(words).toBe("Already in the library: Funke/Tintenherz (2003) (same author and title) – please decide");
    await page.route("**/api/follows", (r) => r.fulfill({ json: { follows: [{ id: 1, kind: "author", name: "Ida", language: "de", auto: false,
      since: 1, checked: 1, added: 0, recent: [], fresh: [], note: "Audible nicht erreichbar: timeout" }] } }));
    await page.evaluate(() => localStorage.setItem("br:discoverSection", JSON.stringify("follows")));
    await page.goto("/discover");
    await expect(page.locator(".follow-card .err")).toHaveText("Audible unreachable: timeout");
  } finally {
    await put(page, { language: "de" });
    await page.evaluate(() => localStorage.removeItem("br:discoverSection"));
  }
});

test("Englisch, Handy: die Prüfkarte nennt ihre Gründe auf Englisch, ihre langen Knöpfe bleiben in der Karte", async ({ page }) => {
  await open(page, "/settings/general");
  await put(page, { language: "en" });
  try {
    await page.setViewportSize({ width: 390, height: 844 });
    const job = (id: string, extra: object) => ({ id, source: `/inbox/${id}`, rel: id, name: id, origin: "inbox", status: "review", stage: "finish",
      message: "", progress: 0, file_count: 1, candidate_count: 0, candidates: [], duration: 3600, hints: {}, match: null, region: "de", dest: null,
      error: null, converted_info: {}, duplicate: null, ...extra });
    await page.route(/\/api\/audiobooks(\?.*)?$/, (r) => r.fulfill({ json: { enabled: true, inbox: "/inbox", library: "/library", inbox_ok: true,
      library_ok: true, last_scan: 1, scan_note: "", waiting: [], review: 3, done: 0, jobs: [
        job("double", { duplicate: { path: "Funke/Tintenherz", title: "Tintenherz", authors: ["Cornelia Funke"], asin: null, format: "m4b", why: "title",
          other_work: "der Ordnername nennt „nochmal“, das vorhandene heißt nur „Tintenherz“", own_title: "Tintenherz – Tintenherz nochmal ganz anders" } }),
        job("conflict", { hints: { request_id: 1, request_conflict: "Laufzeit 60 statt 500 min" } }),
        job("alert", { alert: "Laufzeit 60 statt 500 min" })] } }));
    await page.route("**/api/events*", (r) => r.abort());
    await page.goto("/books");
    await page.locator("#bookFilter").getByRole("button", { name: /To review/ }).click();
    const card = (id: string) => page.locator(`#bookList [data-job="${id}"]`);
    await expect(card("double").locator(".dup-other")).toContainText("the folder name says “nochmal”, the existing one is only called “Tintenherz”");
    for (const id of ["conflict", "alert"]) await expect(card(id).locator(".conflict-box").first()).toContainText("runtime 60 instead of 500 min");
    const over = await card("double").evaluate((c) => [...c.querySelectorAll("button")].filter((b) =>
      b.getBoundingClientRect().right > c.getBoundingClientRect().right || b.scrollWidth > b.clientWidth + 1).map((b) => b.textContent));
    expect(over).toEqual([]);
  } finally {
    await put(page, { language: "de" });
  }
});

// -- unsaved changes ----------------------------------------------------------
const question = (page: Page) => page.locator("#confirmDialog[open]");
const answer = async (page: Page, value: "ok" | "cancel"): Promise<void> => {
  await page.locator(`#confirmDialog[open] button[value=${value}]`).click();
  await expect.poll(() => page.evaluate(() => router.asking)).toBe(false);   // the answer is taken (the dialog's close event)
};
/** Would the browser ask before the tab is closed or reloaded? */
const holdsTab = (page: Page) => page.evaluate(() => {
  const e = new Event("beforeunload", { cancelable: true });
  window.dispatchEvent(e);
  return e.defaultPrevented;
});
const section = (page: Page, name: string) => page.locator(`#settingsNav a[data-section=${name}]`).click();

test("Ungespeichert: vor dem Seitenwechsel, dem Verlassen und dem Schließen des Tabs wird gefragt", async ({ page }) => {
  const errors = await open(page, "/settings/general");
  const url = page.locator(`${FORM} [name=public_url]`);
  expect(await holdsTab(page)).toBe(false);
  await url.fill("https://ungespeichert.example.de");
  expect(await holdsTab(page)).toBe(true);
  // another settings page: staying keeps what was typed
  await section(page, "convert");
  await expect(question(page)).toContainText("nicht gespeichert");
  await answer(page, "cancel");
  await expect(page).toHaveURL(/\/settings\/general$/);
  await expect(url).toHaveValue("https://ungespeichert.example.de");
  // out of the settings: the same question, and staying stays
  await page.locator("nav.tabs a[href='/discover']").click();
  await answer(page, "cancel");
  await expect(page).toHaveURL(/\/settings\/general$/);
  // discarding leaves – and nothing of it is left over, neither in the form nor on the server
  await section(page, "convert");
  await answer(page, "ok");
  await expect(page).toHaveURL(/\/settings\/convert$/);
  expect(await holdsTab(page)).toBe(false);
  await section(page, "general");
  await expect(question(page)).toHaveCount(0);
  await expect(url).toHaveValue("");
  expect((await settings(page)).public_url).toBe("");
  expect(errors).toEqual([]);
});

test("Ungespeichert: auch die Zurück-Taste fragt – bleiben hält Adresse und Eingabe, verwerfen geht zurück", async ({ page }) => {
  const errors = await open(page, "/settings/general");
  await section(page, "convert");
  await page.locator(`${FORM} [name=force_mono]`).check();
  await page.goBack();
  await answer(page, "cancel");
  await expect(page).toHaveURL(/\/settings\/convert$/);
  await expect(page.locator(`${FORM} [name=force_mono]`)).toBeChecked();
  await page.goBack();
  await answer(page, "ok");
  await expect(page).toHaveURL(/\/settings\/general$/);
  await expect(page.locator("#settingsTitle")).toHaveText("Allgemein");
  await page.goForward();                                  // the history is as before
  await expect(page).toHaveURL(/\/settings\/convert$/);
  await expect(question(page)).toHaveCount(0);
  await expect(page.locator(`${FORM} [name=force_mono]`)).not.toBeChecked();
  expect(errors).toEqual([]);
});

test("Ungespeichert: ohne Änderung, nach dem Speichern und bei sofort gespeicherten Schaltern keine Frage", async ({ page }) => {
  const errors = await open(page, "/settings/convert");
  const mono = page.locator(`${FORM} [name=force_mono]`);
  await section(page, "general");                          // nothing changed
  await section(page, "convert");
  await expect(question(page)).toHaveCount(0);
  await mono.check();
  await mono.uncheck();                                    // changed back
  expect(await holdsTab(page)).toBe(false);
  await mono.check();
  await save(page);
  await expect(toasts(page).last()).toHaveText("Einstellungen gespeichert");
  expect(await holdsTab(page)).toBe(false);
  await section(page, "logs");
  await expect(page).toHaveURL(/\/settings\/logs$/);
  await page.locator("#logDebug").check();                 // saved at once
  await section(page, "security");
  await expect(page).toHaveURL(/\/settings\/security$/);
  await expect(question(page)).toHaveCount(0);
  expect(await holdsTab(page)).toBe(false);
  await put(page, { force_mono: false, log_debug: false });
  expect(errors).toEqual([]);
});

test("Ungespeichert: Quellen und Anmeldedienst zählen mit – eine leere neue Zeile und Gespeichertes nicht", async ({ page }) => {
  const errors = await open(page, "/settings/downloads");
  const on = page.locator("#downloadsOn");
  await on.check();
  expect(await holdsTab(page)).toBe(true);
  await on.uncheck();
  expect(await holdsTab(page)).toBe(false);
  await on.check();
  const before = await page.locator("#indexerRows .indexer-row").count();
  await page.locator("#addIndexerBtn").click();
  await on.uncheck();
  expect(await holdsTab(page), "an empty row loses nothing").toBe(false);
  await on.check();                                        // the rows show only while downloads are on
  await page.locator("#indexerRows .indexer-row").nth(before).locator("[name=name]").fill("Noch nicht gespeichert");
  expect(await holdsTab(page)).toBe(true);
  await section(page, "convert");
  await answer(page, "ok");
  await section(page, "downloads");
  await expect(page.locator("#indexerRows .indexer-row")).toHaveCount(before);
  await section(page, "security");
  await expect(page.locator("#ssoIssuer")).toBeEnabled();
  await page.locator("#ssoName").fill("Authelia");
  await section(page, "general");
  await answer(page, "cancel");
  await expect(page.locator("#ssoName")).toHaveValue("Authelia");
  await section(page, "general");
  await answer(page, "ok");
  await expect(page).toHaveURL(/\/settings\/general$/);
  expect(await holdsTab(page)).toBe(false);
  expect(errors).toEqual([]);
});

test("Indexer: Name, Adresse und Schlüssel bleiben in jeder Fensterbreite lesbar", async ({ page }) => {
  await open(page, "/settings/downloads");
  await page.locator("#downloadsOn").check();             // the rows show only while downloads are on (not saved)
  for (const width of [390, 780, 1024, 1220, 1440, 1920]) {
    await page.setViewportSize({ width, height: 776 });
    const row = page.locator("#indexerRows .indexer-row").first();
    for (const name of ["name", "url", "apikey"]) {
      const box = await row.locator(`[name=${name}]`).boundingBox();
      expect(box!.width, `${name} at ${width} px`).toBeGreaterThanOrEqual(130);
    }
    const over = await row.evaluate((r) => r.scrollWidth - r.clientWidth);
    expect(over, `row wider than its place at ${width} px`).toBeLessThanOrEqual(0);
  }
});
