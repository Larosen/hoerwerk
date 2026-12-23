import { expect, test, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { createHmac } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, readdirSync, renameSync } from "node:fs";
import { dirname, join } from "node:path";
const ROOT = process.env.E2E_ROOT || "e2e/.run";   // prepared by e2e/setup.mjs

declare const live: { ok: boolean };   // global of the page (frontend/src/live.ts)
declare let versionChecked: number;
declare function pollBench(): Promise<void>;
declare const books: { data: unknown };
declare function renderBooks(): void;
declare function renderRequests(): void;
declare function applyBooks(d: unknown): void;   // global of the page (frontend/src/live.ts)

function tone(path: string, seconds: number, tags: Record<string, string> = {}): void {
  mkdirSync(dirname(path), { recursive: true });
  const meta = Object.entries(tags).flatMap(([k, v]) => ["-metadata", `${k}=${v}`]);
  execFileSync("ffmpeg", ["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", `sine=f=440:d=${seconds}`,
    "-ar", "44100", "-ac", "2", ...meta, path]);
}

/** A finished download: built elsewhere, then moved into the inbox in one step (like SABnzbd does). */
function deliver(name: string, files: [string, Record<string, string>][]): void {
  const tmp = join(ROOT, "incoming", name);
  for (const [file, tags] of files) {
    tone(join(tmp, file), 1.5, tags);
    chmodSync(join(tmp, file), 0o666);
  }
  chmodSync(tmp, 0o777);              // like a share with UMASK 000: the app may move it, whoever wrote it
  renameSync(tmp, join(ROOT, "inbox", name));
}

/** Console errors and uncaught exceptions fail every test. */
function watchErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  return errors;
}

/** The detail column asks for the book's details; offline there is no shop – answer with the book itself. */
async function mockAnyDetail(page: Page): Promise<void> {
  await page.route("**/api/book/detail?*", (r) => r.fulfill({ json: { book: { asin: new URL(r.request().url()).searchParams.get("asin"), title: "Details", authors: [], description: "" }, similar: [], region: "de" } }));
}

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };

/** Sign in through the API (cookie lands in the page's context), then open the app. */
async function open(page: Page, who: { name: string; password: string } = ADMIN): Promise<string[]> {
  const errors = watchErrors(page);
  const res = await page.request.post("/api/auth/login", { headers: OWN, data: { ...who, remember: false } });
  expect(res.status()).toBe(200);
  await page.goto("/");
  if (who !== ADMIN) return errors;          // family accounts have no live connection
  await expect.poll(() => page.evaluate(() => live.ok), { message: "Live-Verbindung" }).toBe(true);
  return errors;
}

test.describe.configure({ mode: "serial" });

test("Bibliothek: alle Bücher, mit Suche", async ({ page }) => {
  const errors = await open(page);
  await expect(page).toHaveURL(/\/books$/);                                           // admins start with their audiobooks
  await expect(page.locator("#welcome")).toBeHidden();                                 // the guide is for family accounts
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await expect(page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ })).toHaveAttribute("aria-current", "page");
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await expect(page.locator(".lib-row")).toHaveCount(1);
  await expect(page.locator(".lib-row")).toContainText("Altes Buch");
  await page.locator(".lib-search input").fill("gibtsnicht");
  await expect(page.locator(".lib-row")).toHaveCount(0);
  await page.locator(".lib-search input").fill("muster");
  await expect(page.locator(".lib-row")).toHaveCount(1);
  expect(errors).toEqual([]);
});

test("Regal: Titel und Autor stehen lesbar unter dem Cover, das Menü liegt auf dem Cover und bleibt im Fenster", async ({ page }) => {
  const errors = await open(page);
  const book = (i: number) => ({ path: `Autor ${i}/Buch ${i}`, title: `Ein ziemlich langer Buchtitel ${i}`, authors: [`Autor ${i}`], series: null,
    series_position: null, asin: null, format: "m4b", files: 1 });
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 9, books: [1, 2, 3, 4, 5, 6, 7, 8, 9].map(book) } }));
  await page.evaluate(() => localStorage.setItem("br:libraryView", JSON.stringify("regal")));
  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: 720 });
    await page.goto("/books");
    await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
    const first = page.locator(".lib-rows.regal > li.lib-row").first();
    await expect(first).toContainText("Ein ziemlich langer Buchtitel 1");
    const box = await first.evaluate((li) => {
      const r = (s: string) => li.querySelector(s)!.getBoundingClientRect();
      const cover = li.querySelector(".thumb-wrap") ? r(".thumb-wrap") : r(".thumb");
      return { cover, main: r(".lib-main"), title: r(".lib-title"), more: r(".lib-actions .btn.more") };
    });
    expect(box.cover.width, `${width}: the cover fills the place on the shelf`).toBeGreaterThan(100);
    expect(Math.abs(box.main.width - box.cover.width), `${width}: title as wide as the cover`).toBeLessThan(2);
    expect(box.title.height, `${width}: the title can be read`).toBeGreaterThan(10);
    expect(box.main.top, `${width}: the title under the cover`).toBeGreaterThanOrEqual(box.cover.bottom);
    expect(box.more.top, `${width}: the menu on the cover`).toBeGreaterThanOrEqual(box.cover.top);
    expect(box.more.right).toBeLessThanOrEqual(box.cover.right + 1);
    expect(box.more.bottom).toBeLessThanOrEqual(box.cover.bottom);
    // the head: search, order and view fit into the panel – nothing cut off at the edge
    const head = await page.locator(".lib-search").evaluate((li) => {
      const r = (s: string) => li.querySelector(s)!.getBoundingClientRect();
      return { row: li.getBoundingClientRect(), input: r("input"), sort: r(".sort-bar"), view: r(".view-toggle") };
    });
    expect(head.input.width, `${width}: room to type`).toBeGreaterThan(200);
    expect(head.sort.width, `${width}: the order can be seen`).toBeGreaterThan(150);
    for (const part of [head.input, head.sort, head.view]) expect(part.right, `${width}: inside the panel`).toBeLessThanOrEqual(head.row.right + 1);
    // the last cover in a row near the right edge and the first at the left: the menu opens inside the window
    for (const li of [first, page.locator(".lib-rows.regal > li.lib-row").nth(width > 600 ? 5 : 1)]) {
      await li.hover();
      await li.getByRole("button", { name: "Weitere Aktionen" }).click();
      const menu = await page.locator(".row-menu:not([hidden])").boundingBox();
      expect(menu, `${width}: menu open`).not.toBeNull();
      expect(menu!.x).toBeGreaterThanOrEqual(0);
      expect(menu!.x + menu!.width).toBeLessThanOrEqual(width);
      // every entry can be reached: nothing lies over it (the sidebar, the selection bar, the tab bar)
      const hidden = await page.locator(".row-menu:not([hidden]) .row-menu-item").evaluateAll((items) => items.filter((i) => {
        const r = i.getBoundingClientRect();
        return document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2)?.closest(".row-menu-item") !== i;
      }).map((i) => i.textContent));
      expect(hidden, `${width}: covered menu entries`).toEqual([]);
      await page.keyboard.press("Escape");
      await expect(page.locator(".row-menu:not([hidden])")).toHaveCount(0);
    }
  }
  expect(errors).toEqual([]);
});

test("Bibliothek: Kapitel neu benennen – Vorschau mit Grund, Abbrechen schreibt nichts, Anwenden schon", async ({ page }) => {
  const errors = await open(page);
  const book = { path: "Fitzek/Der Federmann", title: "Der Federmann", authors: ["Sebastian Fitzek"], series: null, series_position: null, asin: null, format: "m4b", files: 1 };
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 1, books: [book] } }));
  const plan = { changed: 2, total: 3, rows: [
    { from: "Der Federmann001", to: "Kapitel 1", why: "Zähler entfernt; Buchtitel/Autor entfernt; nichts Aussagekräftiges – nummeriert" },
    { from: "Der Federmann002", to: "Kapitel 2", why: "Zähler entfernt" },
    { from: "Epilog", to: "Epilog", why: "" }] };
  const sent: unknown[] = [];
  await page.route("**/api/library/chapters", async (r) => {
    const body = r.request().postDataJSON();
    sent.push(body);
    await r.fulfill({ json: body.apply === false ? plan : { changed: 2, first: "Kapitel 1", last: "Kapitel 2" } });
  });
  // applying hands the books to the server, which renames them on its own: the tile shows how far it is
  const idle = { running: false, done: 0, total: 0, changed: 0, failed: 0 };
  let check = { running: false, done: 1, total: 1, checked: 1, books: 1, tiles: [{ key: "chapters", count: 1 }],
    autofix: { running: false, done: 0, total: 0, settled: 0 }, chapters: idle };
  await page.route("**/api/library/check", (r) => r.fulfill({ json: check }));
  await page.route("**/api/library/chapters/batch", async (r) => {
    sent.push(r.request().postDataJSON());
    check = { ...check, chapters: { ...idle, running: true, total: 1 } };
    await r.fulfill({ json: { added: 1, chapters: check.chapters } });
  });
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await page.locator(".lib-row .lib-actions").getByRole("button", { name: "Weitere Aktionen" }).click();
  await page.getByRole("menuitem", { name: "Kapitel neu benennen …" }).click();
  const dialog = page.locator("#chaptersDialog");
  await expect(dialog.locator(".chap-change .was").first()).toHaveText("Der Federmann001");   // what it was …
  await expect(dialog.locator(".chap-change .will").first()).toHaveText("Kapitel 1");          // … and what it will be
  await expect(dialog.locator(".chap-change .why")).toHaveCount(0);                            // no explanations
  await expect(dialog).toContainText("2 von 3 Kapiteln werden geändert");
  await dialog.getByRole("button", { name: "Abbrechen" }).click();
  await expect(dialog).not.toBeVisible();
  expect(sent).toEqual([{ path: book.path, apply: false }]);                      // cancelled: only the preview was asked for
  // several books: tick one, the bar offers the same dialog
  await page.locator(".lib-row .lib-check input").check();
  await expect(page.locator("#libBar .sel-n")).toHaveText("1");
  await page.locator("#libBar").getByRole("button", { name: "Kapitel", exact: true }).click();
  await dialog.getByRole("button", { name: "Umbenennung anwenden" }).click();
  await expect(dialog).not.toBeVisible();
  await expect.poll(() => sent.at(-1)).toEqual({ paths: [book.path] });            // applied: one call, the server does the rest
  await expect(page.locator("#libTiles")).toContainText("Benennt Kapitel um 0/1");
  // done: the tile is gone, a toast says how many names changed
  check = { ...check, tiles: [{ key: "chapters", count: 0 }], chapters: { ...idle, done: 1, total: 1, changed: 2 } };
  await expect(page.locator("#toast")).toContainText("2 Kapitelnamen umbenannt");
  await expect(page.locator("#libTiles")).toBeHidden();
  expect(errors).toEqual([]);
});

test("Kapitel neu benennen: ein Buch abwählen und alle Kapitel ansehen", async ({ page }) => {
  const errors = await open(page);
  const mk = (n: string) => ({ path: `A/${n}`, title: n, authors: ["A"], series: null, series_position: null, asin: null, format: "m4b", files: 1 });
  const list = [mk("Eins"), mk("Zwei")];
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 2, books: list } }));
  const rows = [1, 2, 3, 4, 5].map((n) => ({ from: `Eins 00${n}`, to: `Kapitel ${n}`, why: "" }))
    .concat([{ from: "Epilog", to: "Epilog", why: "" }]);
  await page.route("**/api/library/chapters", (r) => r.fulfill({ json: { changed: 5, total: 6, rows } }));
  const idle = { running: false, done: 0, total: 0, changed: 0, failed: 0 };
  const check = { running: false, done: 1, total: 2, checked: 2, books: 2, tiles: [{ key: "chapters", count: 2 }],
    autofix: { running: false, done: 0, total: 0, settled: 0 }, chapters: idle };
  await page.route("**/api/library/check", (r) => r.fulfill({ json: check }));
  const sent: unknown[] = [];
  await page.route("**/api/library/chapters/batch", async (r) => {
    sent.push(r.request().postDataJSON());
    await r.fulfill({ json: { added: 1, failed: [], chapters: idle } });
  });
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await page.locator(".lib-row .lib-check input").first().check();
  await page.locator(".lib-row .lib-check input").nth(1).check();
  await page.locator("#libBar").getByRole("button", { name: "Kapitel", exact: true }).click();
  const dialog = page.locator("#chaptersDialog");
  await expect(dialog.locator(".chap-book")).toHaveCount(2);
  await expect(dialog.locator(".chap-change")).toHaveCount(8);                      // four of five per book
  // all chapters of the first book, the unchanged one as it is
  await dialog.locator(".chap-all").first().click();
  await expect(dialog.locator(".chap-book").first().locator("li")).toHaveCount(6);
  await expect(dialog.locator(".chap-book").first().locator(".chap-kept")).toHaveText("Epilog");
  // the second book is ticked off: only the first goes along
  await dialog.getByRole("checkbox", { name: "„Zwei“ umbenennen" }).uncheck();
  await dialog.getByRole("button", { name: "Umbenennung anwenden" }).click();
  await expect.poll(() => sent.at(-1)).toEqual({ paths: ["A/Eins"] });
  expect(errors).toEqual([]);
});

test("Kapitel für viele Bücher: anwenden während der Vorschau nimmt auch die noch nicht gezeigten, nicht die sauberen", async ({ page }) => {
  const errors = await open(page);
  const mk = (n: string) => ({ path: `A/${n}`, title: n, authors: ["A"], series: null, series_position: null, asin: null, format: "m4b", files: 1 });
  const list = [mk("Eins"), mk("Zwei"), mk("Drei")];
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 3, books: list } }));
  await page.route("**/api/library/chapters", async (r) => {
    const path = r.request().postDataJSON().path;
    if (path === "A/Drei") return;                                                 // the third preview takes long
    await r.fulfill({ json: path === "A/Eins"
      ? { changed: 1, total: 2, rows: [{ from: "Eins001", to: "Kapitel 1", why: "" }, { from: "Ende", to: "Ende", why: "" }] }
      : { changed: 0, total: 2, rows: [] } });
  });
  const batch: unknown[] = [];
  await page.route("**/api/library/chapters/batch", async (r) => {
    batch.push(r.request().postDataJSON());
    await r.fulfill({ json: { added: 2, chapters: { running: true, done: 0, total: 2, changed: 0, failed: 0 } } });
  });
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  const checks = page.locator(".lib-row .lib-check input");
  await expect(checks).toHaveCount(3);
  for (const cb of await checks.all()) await cb.check();
  await expect(page.locator("#libBar .sel-n")).toHaveText("3");
  await page.locator("#libBar").getByRole("button", { name: "Kapitel", exact: true }).click();
  const dialog = page.locator("#chaptersDialog");
  await expect(dialog).toContainText("schon sauber");
  await dialog.getByRole("button", { name: "Umbenennung anwenden" }).click();
  await expect.poll(() => batch).toEqual([{ paths: ["A/Eins", "A/Drei"] }]);
  await expect(page.locator("#toast")).toContainText("Kapitel von 2 Hörbüchern werden im Hintergrund umbenannt");
  expect(errors).toEqual([]);
});

test("Aufräumen: eine erledigte Aufgabe sagt es und führt zurück zu allen Büchern, statt „Bibliothek leer“", async ({ page }) => {
  const errors = await open(page);
  const book = { path: "A/Buch", title: "Buch", authors: ["A"], series: null, series_position: null, asin: null, format: "m4b", files: 1 };
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: r.request().url().includes("issue=chapters")
    ? { total: 0, books: [] } : { total: 1, books: [book] } }));
  await page.route("**/api/library/check", (r) => r.fulfill({ json: { running: false, done: 1, total: 1, checked: 1, books: 1,
    tiles: [{ key: "chapters", count: 1 }], autofix: { running: false, done: 0, total: 0, settled: 0 } } }));
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await page.locator("#libTiles .tile").click();
  const empty = page.locator("#libRows .empty");
  await expect(empty).toContainText("Hier gibt es nichts mehr aufzuräumen.");
  await expect(empty).not.toContainText("leer");
  await empty.getByRole("button", { name: "Alle Bücher zeigen" }).click();
  await expect(page.locator("#libTiles .tile.on")).toHaveCount(0);
  await expect(page.locator(".lib-row")).toHaveCount(1);
  expect(errors).toEqual([]);
});

test("Kapitel-Vorschau: „… und 5 weitere“ zeigt auf Klick den Rest", async ({ page }) => {
  const errors = await open(page);
  const book = { path: "Aichner/Yoko", title: "Yoko", authors: ["Bernhard Aichner"], series: null, series_position: null, asin: null, format: "m4b", files: 1 };
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 1, books: [book] } }));
  const rows = Array.from({ length: 9 }, (_, i) => ({ from: `Yoko - 0${i + 1} - Kapitel ${i + 1}`, to: `0${i + 1} - Kapitel ${i + 1}`, why: "" }));
  await page.route("**/api/library/chapters", (r) => r.fulfill({ json: { changed: 9, total: 9, rows } }));
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await page.locator(".lib-row .lib-actions").getByRole("button", { name: "Weitere Aktionen" }).click();
  await page.getByRole("menuitem", { name: "Kapitel neu benennen …" }).click();
  const dialog = page.locator("#chaptersDialog");
  await expect(dialog.locator(".chap-change")).toHaveCount(4);
  await dialog.getByRole("button", { name: "… und 5 weitere" }).click();
  await expect(dialog.locator(".chap-change")).toHaveCount(9);
  await expect(dialog.locator(".chap-change .will").last()).toHaveText("09 - Kapitel 9");
  await expect(dialog.getByRole("button", { name: /weitere/ })).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("Bibliothek: eigenes Cover hochladen, Daten für die Auswahl ergänzen", async ({ page }) => {
  const errors = await open(page);
  const book = { path: "Fitzek/Der Federmann", title: "Der Federmann", authors: ["Sebastian Fitzek"], series: null, series_position: null, asin: "B01", format: "m4b", files: 1, cover: false };
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 1, books: [book] } }));
  const sent: { url: string; type: string; size: number }[] = [];
  await page.route("**/api/library/cover?*", async (r) => {
    if (r.request().method() !== "PUT") return r.continue();
    sent.push({ url: r.request().url(), type: r.request().headers()["content-type"], size: (r.request().postDataBuffer() || Buffer.alloc(0)).length });
    await r.fulfill({ json: { ok: true } });
  });
  const posts: unknown[] = [];
  await page.route("**/api/library/enrich", async (r) => {
    const body = r.request().postDataJSON();
    posts.push(body);
    await r.fulfill({ json: body.apply === false
      ? { status: "ready", match: { title: "Der Federmann", source: "audible" }, changes: [{ field: "release_date", label: "Jahr", to: "2016" }, { field: "narrators", label: "Sprecher", to: "Simon Jäger" }] }
      : { added: 2 } });
  });
  // applying hands the books to the server, which adds the details on its own: the tile shows how far it is
  const idle = { running: false, done: 0, total: 0, changed: 0, failed: 0 };
  let check = { running: false, done: 1, total: 1, checked: 1, books: 1, tiles: [{ key: "details", count: 1 }],
    autofix: { running: false, done: 0, total: 0, settled: 0 }, chapters: idle, enrich: idle };
  await page.route("**/api/library/check", (r) => r.fulfill({ json: check }));
  await page.route("**/api/library/enrich/batch", async (r) => {
    posts.push(r.request().postDataJSON());
    check = { ...check, enrich: { ...idle, running: true, total: 1 } };
    await r.fulfill({ json: { added: 1, enrich: check.enrich } });
  });
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  // own cover: the picture goes to the server as it is
  const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/q842iQAAAABJRU5ErkJggg==", "base64");
  await page.locator(".lib-row .lib-actions").getByRole("button", { name: "Weitere Aktionen" }).click();
  const [chooser] = await Promise.all([page.waitForEvent("filechooser"), page.getByRole("menuitem", { name: "Eigenes Cover …" }).click()]);
  // the file input stays in the page while the picker is open (a detached one can lose its choice on iOS)
  const picker = page.locator('input[type=file][accept="image/jpeg,image/png"]');
  await expect(picker).toHaveCount(1);
  await chooser.setFiles({ name: "cover.png", mimeType: "image/png", buffer: png });
  await expect.poll(() => sent.length).toBe(1);
  await expect(picker).toHaveCount(0);
  expect(sent[0].url).toContain("path=Fitzek%2FDer%20Federmann");
  expect(sent[0].size).toBe(png.length);
  // details for the ticked books: the list first, then one click for all
  await page.locator(".lib-row .lib-check input").check();
  await page.locator("#libBar").getByRole("button", { name: "Ergänzen", exact: true }).click();
  const dialog = page.locator("#enrichDialog");
  await expect(dialog.locator(".enrich-list .plus").first()).toHaveText("2016");
  await expect(dialog).toContainText("Simon Jäger");
  await dialog.getByRole("button", { name: "Abbrechen" }).click();
  expect(posts).toEqual([{ path: book.path, apply: false }]);                      // cancelled: nothing was written
  await page.locator("#libBar").getByRole("button", { name: "Ergänzen", exact: true }).click();
  await dialog.getByRole("button", { name: "Ergänzen", exact: true }).click();
  await expect(dialog).not.toBeVisible();
  await expect.poll(() => posts.at(-1)).toEqual({ items: [{ path: book.path }] });   // one call, the server does the rest
  await expect(page.locator("#libTiles")).toContainText("Ergänzt 0/1");
  check = { ...check, tiles: [{ key: "details", count: 0 }], enrich: { ...idle, done: 1, total: 1, changed: 2 } };
  await expect(page.locator("#toast")).toContainText("2 Angaben ergänzt");
  await expect(page.locator("#libTiles")).toBeHidden();
  expect(errors).toEqual([]);
});

test("Zuordnung: die Liste sagt, warum ein Buch drinsteht, und „So belassen“ nimmt es heraus", async ({ page }) => {
  const errors = await open(page);
  const book = { path: "Orwell/1984", title: "1984", authors: ["George Orwell"], series: null, series_position: null, asin: "B0ORWELL01",
    format: "m4b", files: 1, findings: ["runtime_off"], runtime: { file: 312, audible: 700 } };
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 1, offset: 0, books: [book] } }));
  await page.route("**/api/library/enrich", (r) => r.fulfill({ json: { status: "complete", match: { title: "1984", source: "audible" }, changes: [],
    findings: ["runtime_off"], runtime: { file: 312, audible: 700 } } }));
  const settled: unknown[] = [];
  await page.route("**/api/library/settle", async (r) => { settled.push(r.request().postDataJSON()); await r.fulfill({ json: { changed: 1 } }); });
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  const row = page.locator(".lib-row", { hasText: "1984" });
  await expect(row.locator(".lib-why")).toContainText("bei Audible");                    // the reason, with both lengths
  await row.locator(".lib-check input").check();
  await page.locator("#libBar").getByRole("button", { name: "Ergänzen", exact: true }).click();
  const dialog = page.locator("#enrichDialog");
  await expect(dialog.locator(".enrich-why")).toContainText("In der Liste, weil:");
  await dialog.getByRole("button", { name: "So belassen (1)" }).click();
  await expect.poll(() => settled.length).toBe(1);
  expect(settled[0]).toEqual({ paths: ["Orwell/1984"], undo: false, task: "details" });
  expect(errors).toEqual([]);
});

test("Bibliothek: mehrere ausgewählte Bücher auf einmal neu zuordnen", async ({ page }) => {
  const errors = await open(page);
  const mk = (n: number) => ({ path: `A/Buch ${n}`, title: `Buch ${n}`, authors: ["A"], series: null, series_position: null, asin: null,
    format: "m4b", files: 1, findings: ["no_asin"] });
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 3, offset: 0, books: [mk(1), mk(2), mk(3)] } }));
  const sent: unknown[] = [];
  await page.route("**/api/library/correct", async (r) => {
    sent.push(r.request().postDataJSON());
    await r.fulfill({ json: { count: 1, failed: [{ path: "A/Buch 3", error: "In diesem Ordner liegt kein Hörbuch mehr" }] } });
  });
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  const rows = page.locator(".lib-row .lib-check input");
  await rows.nth(0).check();
  await rows.nth(2).check();
  await page.locator("#libBar").getByRole("button", { name: "Neu zuordnen" }).click();
  await expect(page.locator("#confirmText")).toContainText("2 Hörbücher neu zuordnen?");
  await expect(page.locator("#confirmText")).toContainText("Was sicher erkannt wird, wird gleich übernommen");
  await page.locator("#confirmOk").click();
  await expect.poll(() => sent).toEqual([{ paths: ["A/Buch 1", "A/Buch 3"] }]);      // one call with only the ticked ones
  await expect(page.locator("#toast")).toContainText("Buch 3: In diesem Ordner liegt kein Hörbuch mehr");
  await expect.poll(() => page.evaluate(() => [...books.libPicked])).toEqual(["A/Buch 3"]);   // what could not be queued stays ticked
  await expect(page.locator("#bookFilter").getByRole("button", { name: /Zu prüfen/ })).toHaveClass(/\bon\b/);
  expect(errors).toEqual([]);
});

test("Bibliothek: alle auswählen (auch die noch nicht geladenen) – dann ist Löschen gesperrt; viele löschen nur mit einem Wort", async ({ page }) => {
  const errors = await open(page);
  const mk = (n: number) => ({ path: `A/Buch ${n}`, title: `Buch ${n}`, authors: ["A"], series: null, series_position: null, asin: null, format: "m4b", files: 1 });
  await page.route("**/api/library/books?*", (r) => {
    const url = new URL(r.request().url());
    if (url.searchParams.get("ids") === "1") return r.fulfill({ json: { total: 250, paths: Array.from({ length: 250 }, (_, i) => `A/Buch ${i + 1}`) } });
    return r.fulfill({ json: { total: 250, books: Array.from({ length: 12 }, (_, i) => mk(i + 1)) } });
  });
  let deleted: string[] = [];
  await page.route("**/api/library/delete", async (r) => {
    deleted = r.request().postDataJSON().paths;
    await r.fulfill({ json: { deleted: deleted.length, failed: [] } });
  });
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await page.locator(".lib-row .lib-check input").first().check();                  // the bar comes with the first tick
  await page.locator("#libBar").getByRole("button", { name: "Alle 250 auswählen" }).click();      // all matches, not just the ones shown
  await expect(page.locator("#confirmText")).toContainText("Alle 250 Treffer auswählen?");  // asked once before
  await page.locator("#confirmOk").click();
  await expect(page.locator("#libBar .sel-n")).toHaveText("250");
  // the whole library: no delete button at all
  await expect(page.locator("#libBar").getByRole("button", { name: "Löschen" })).toHaveCount(0);
  await expect(page.locator("#libBar")).toContainText("Löschen gesperrt");
  await page.locator("#libBar").getByRole("button", { name: "Auswahl aufheben" }).click();
  // twelve books: deleting needs the word that is asked for
  for (const cb of await page.locator(".lib-row .lib-check input").all()) await cb.check();
  await expect(page.locator("#libBar .sel-n")).toHaveText("12");
  await page.locator("#libBar").getByRole("button", { name: "Löschen" }).click();
  const dialog = page.locator("dialog.typed-confirm");
  await expect(dialog).toBeVisible();
  const ok = dialog.getByRole("button", { name: "Löschen" });
  await expect(ok).toBeDisabled();
  await dialog.locator("input").fill("falsch");
  await expect(ok).toBeDisabled();
  const word = (await dialog.locator(".confirm-word").textContent()) || "";
  await dialog.locator("input").fill(word.toLowerCase());                                   // upper or lower case: the same word
  await ok.click();
  await expect.poll(() => deleted.length).toBe(12);
  await expect(page.locator("#libBar .sel-n")).toHaveCount(0);                              // selection cleared
  expect(errors).toEqual([]);
});

test("Bibliothek: „Passt so“ merkt sich die Entscheidung des Admins, Zurücknehmen geht", async ({ page }) => {
  const errors = await open(page);
  const mk = (n: number, settled: boolean) => ({ path: `A/Buch ${n}`, title: `Buch ${n}`, authors: ["A"], series: null, series_position: null, asin: null, format: "m4b", files: 1, settled });
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 2, books: [mk(1, false), mk(2, true)] } }));
  const posted: unknown[] = [];
  await page.route("**/api/library/settle", async (r) => { posted.push(r.request().postDataJSON()); await r.fulfill({ json: { ok: true, changed: 1 } }); });
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  // a book that is not settled: the menu offers "fine as it is"
  const first = page.locator(".lib-row", { hasText: "Buch 1" });
  await first.locator(".more").click();
  await expect(first.getByRole("menuitem", { name: "Wieder prüfen lassen" })).toHaveCount(0);
  await first.getByRole("menuitem", { name: /Passt so/ }).click();
  await expect.poll(() => posted.length).toBe(1);
  expect(posted[0]).toEqual({ paths: ["A/Buch 1"], undo: false });
  // a settled book: the decision can be taken back
  const second = page.locator(".lib-row", { hasText: "Buch 2" });
  await second.locator(".more").click();
  await expect(second.getByRole("menuitem", { name: /Passt so/ })).toHaveCount(0);
  await second.getByRole("menuitem", { name: "Wieder prüfen lassen" }).click();
  await expect.poll(() => posted.length).toBe(2);
  expect(posted[1]).toEqual({ paths: ["A/Buch 2"], undo: true });
  expect(errors).toEqual([]);
});

test("Bibliothek: „Passt so“ unter „Kapitel“ gilt nur für die Kapitel, der Rest lässt sich weiter entscheiden", async ({ page }) => {
  const errors = await open(page);
  const book = { path: "A/Klasse", title: "Klasse", authors: ["A"], series: null, series_position: null, asin: null, format: "m4b", files: 1, findings: ["chapters"], settled: "chapters" };
  await page.route("**/api/library/check", (r) => r.fulfill({ json: { running: false, done: 1, total: 1, checked: 1, books: 1,
    tiles: [{ key: "chapters", count: 1 }, { key: "details", count: 0 }, { key: "match", count: 0 }, { key: "lowrated", count: 0 }], autofix: { running: false, done: 0, total: 0, settled: 0 } } }));
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 1, books: [book] } }));
  const posted: unknown[] = [];
  await page.route("**/api/library/settle", async (r) => { posted.push(r.request().postDataJSON()); await r.fulfill({ json: { ok: true, changed: 1 } }); });
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await page.locator("#libTiles").getByRole("button", { name: /Kapitel/ }).first().click();
  const row = page.locator(".lib-row", { hasText: "Klasse" });
  await row.locator(".lib-check input").check();
  await page.locator("#libBar").getByRole("button", { name: "Passt so" }).click();
  await expect.poll(() => posted.length).toBe(1);
  expect(posted[0]).toEqual({ paths: ["A/Klasse"], undo: false, task: "chapters" });
  // only the chapters are settled: the menu offers both, taking it back and settling the rest
  await row.locator(".more").click();
  await expect(row.getByRole("menuitem", { name: "Wieder prüfen lassen" })).toHaveCount(1);
  await expect(row.getByRole("menuitem", { name: /Passt so/ })).toHaveCount(1);
  expect(errors).toEqual([]);
});

test("Aufgeräumte Bibliothek: keine leeren Kacheln, keine Leisten, kein doppelter Reiter", async ({ page }) => {
  const errors = await open(page);
  const book = { path: "A/Gut", title: "Gutes Buch", authors: ["A"], series: null, series_position: null, asin: "B0X", format: "m4b", files: 1 };
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 1, books: [book] } }));
  await page.route("**/api/library/ratings", (r) => r.fulfill({ json: { running: false, done: 0, total: 0, with_asin: 1, rated: 1 } }));
  let tiles = [{ key: "chapters", count: 0 }, { key: "details", count: 0 }, { key: "match", count: 0 }, { key: "lowrated", count: 0 }];
  await page.route("**/api/library/check", (r) => r.fulfill({ json: { running: false, done: 1, total: 1, checked: 1, books: 1, tiles,
    autofix: { running: false, done: 0, total: 0, settled: 0 } } }));
  // every job done: "Fertig" would only repeat "Aufträge"
  await page.route("**/api/audiobooks", async (r) => {
    const real = await (await r.fetch()).json();
    real.jobs = [1, 2].map((n) => ({ id: `fertig-${n}`, source: `/inbox/A - Buch ${n}`, rel: `A - Buch ${n}`, name: `A - Buch ${n}`, origin: "inbox",
      status: "done", stage: "", message: "", progress: 1, files: [], duration: 3600, hints: {}, candidates: [],
      match: { title: `Buch ${n}`, authors: ["A"] }, region: null, dest: `/library/A/Buch ${n}/Buch ${n}.m4b`, error: null,
      converted_info: {}, duplicate: null, log: [] }));
    await r.fulfill({ json: real });
  });
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await expect(page.locator(".lib-row")).toHaveCount(1);
  await expect(page.locator("#libTiles")).toBeHidden();                         // nothing to tidy up: no box
  await expect(page.locator("#libBar")).toBeHidden();                           // nothing ticked: no bar
  await expect(page.locator("#clearBooksBtn")).toBeHidden();                    // belongs to the list of jobs
  await expect(page.locator("#bookFilter").getByRole("button", { name: /Fertig/ })).toHaveCount(0);
  await expect(page.locator("#bookFilter").getByRole("button", { name: /Aufträge/ })).toBeVisible();
  // one task with books: only that tile; ticking a book brings the bar
  tiles = [{ key: "chapters", count: 3 }, { key: "details", count: 0 }, { key: "match", count: 0 }, { key: "lowrated", count: 0 }];
  await page.evaluate(() => loadCheck());
  await expect(page.locator("#libTiles .tile")).toHaveCount(1);
  await expect(page.locator("#libTiles .tile")).toContainText("Kapitel");
  await page.locator(".lib-row .lib-check input").check();
  await expect(page.locator("#libBar .sel-n")).toHaveText("1");
  await page.locator("#bookFilter").getByRole("button", { name: /Aufträge/ }).click();
  await expect(page.locator("#clearBooksBtn")).toBeVisible();
  expect(errors).toEqual([]);
});

test("Aufträge: ausgeblendete Fertige sagen es, die Bibliothek zählt alle Bücher, der Ablageort steht einmal da", async ({ page }) => {
  await page.route("**/api/events*", (r) => r.abort());                              // no live updates over the mocked list
  await page.route("**/api/audiobooks", async (r) => {
    const real = await (await r.fetch()).json();
    real.jobs = [1, 2].map((n) => ({ id: `fertig-${n}`, source: `/inbox/A - Buch ${n}`, rel: `A - Buch ${n}`, name: `A - Buch ${n}`, origin: "inbox",
      status: "done", stage: "", message: `Abgelegt: A/Buch ${n}/Buch ${n}.m4b`, progress: 1, files: [], duration: 3600, hints: {}, candidates: [],
      match: { title: `Buch ${n}`, authors: ["A"] }, region: null, dest: `/audiobooks/A/Buch ${n}/Buch ${n}.m4b`, error: null,
      converted_info: {}, duplicate: null, log: [] }));
    await r.fulfill({ json: real });
  });
  // 1131 books, 338 of them with chapters to tidy: the tab counts the library, not the open task
  await page.route("**/api/library", async (r) => r.fulfill({ json: { ...(await (await r.fetch()).json()), books: 1131 } }));
  const book = { path: "A/Buch", title: "Buch", authors: ["A"], series: null, series_position: null, asin: "B0X", format: "m4b", files: 1 };
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: {
    total: new URL(r.request().url()).searchParams.get("issue") ? 338 : 1131, books: [book] } }));
  await page.route("**/api/library/ratings", (r) => r.fulfill({ json: { running: false, done: 0, total: 0, with_asin: 1, rated: 1 } }));
  await page.route("**/api/library/check", (r) => r.fulfill({ json: { running: false, done: 1, total: 1, checked: 1, books: 1,
    tiles: [{ key: "chapters", count: 338 }], autofix: { running: false, done: 0, total: 0, settled: 0 } } }));
  const errors = watchErrors(page);
  await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } });
  await page.goto("/");
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  const tabs = page.locator("#bookFilter");
  await tabs.getByRole("button", { name: /Bibliothek/ }).click();
  await expect(tabs.getByRole("button", { name: /Bibliothek/ })).toContainText("1131");
  await page.locator("#libTiles .tile").first().click();
  await expect(page.locator("#libTiles .tile.on")).toContainText("338");
  await expect.poll(() => page.evaluate(() => books.libMatch)).toBe(338);       // the list of the task has loaded
  expect(await page.evaluate(() => books.libTotal)).toBe(1131);
  await expect(tabs.getByRole("button", { name: /Bibliothek/ })).toContainText("1131");
  // the filed place once: "Abgelegt: A/Buch 1/…" already says where it went
  await tabs.getByRole("button", { name: /Aufträge/ }).click();
  await expect(page.locator("#bookList .book.done")).toHaveCount(2);
  await expect(page.locator("#bookList .book-dest")).toHaveCount(0);
  // finished ones hidden: the tab counts what it shows, the list says why it is empty, "Fertig" holds them
  await page.locator("#clearBooksBtn").click();
  await expect(tabs.getByRole("button", { name: /Aufträge/ })).toContainText("0");
  await expect(page.locator("#bookList .empty")).toContainText("ausgeblendet");
  await expect(tabs.getByRole("button", { name: /Fertig/ })).toContainText("2");
  await page.locator("#clearBooksBtn").click();                                 // shown again for the next tests
  await expect(page.locator("#bookList .book.done")).toHaveCount(2);
  expect(errors.filter((e) => !e.includes("ERR_FAILED"))).toEqual([]);          // the live updates turned off above
});

test("Bibliothek aufräumen: vier Kacheln mit Zahlen als Filter, Sortierung mit Richtung, Bewertung in der Zeile", async ({ page }) => {
  const errors = await open(page);
  const urls: string[] = [];
  const bad = { path: "A/Schlecht", title: "Schlechtes Buch", authors: ["A"], series: null, series_position: null, asin: "B0S", format: "m4b", files: 1, rating: 2.9, ratings: 120 };
  const good = { path: "A/Gut", title: "Gutes Buch", authors: ["A"], series: null, series_position: null, asin: "B0X", format: "m4b", files: 1, rating: 4.6, ratings: 1234 };
  await page.route("**/api/library/books?*", (r) => { urls.push(r.request().url()); return r.fulfill({ json: { total: 2, books: [bad, good] } }); });
  const posts: string[] = [];
  await page.route("**/api/library/ratings", async (r) => {
    if (r.request().method() === "POST") posts.push("ratings");
    await r.fulfill({ json: { running: false, done: 0, total: 0, with_asin: 2, rated: 2 } });
  });
  await page.route("**/api/library/check", async (r) => {
    if (r.request().method() === "POST") posts.push("check");
    await r.fulfill({ json: { running: false, done: 2, total: 2, checked: 2, books: 2,
      tiles: [{ key: "chapters", count: 388 }, { key: "details", count: 120 }, { key: "match", count: 258 }, { key: "lowrated", count: 14 }],
      autofix: { running: false, done: 0, total: 0, settled: 0 } } });
  });
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  const tiles = page.locator("#libTiles .tile");
  await expect(tiles).toHaveCount(4);
  await expect(tiles.nth(0)).toContainText("388");
  await expect(tiles.nth(3)).toContainText("14");
  await expect(page.locator(".lib-row .score")).toHaveCount(0);                              // no condition numbers any more
  await expect(page.locator(".lib-row .rating").first()).toHaveText("★ 2,9 (120)");
  // a task as a filter; a second tap shows everything again
  await tiles.nth(0).click();
  await expect.poll(() => urls.at(-1) || "").toContain("issue=chapters");
  await tiles.nth(0).click();
  await expect.poll(() => urls.at(-1) || "").toContain("issue=&limit");
  // "badly rated" also puts the worst first
  await tiles.nth(3).click();
  await expect.poll(() => urls.at(-1) || "").toContain("issue=lowrated");
  expect(urls.at(-1)).toContain("sort=rating&");
  // the sort keys: the key first, the same key again turns it around
  const sort = page.locator(".sort-bar");
  await sort.getByRole("button", { name: "Zustand" }).click();
  await expect.poll(() => urls.at(-1) || "").toContain("sort=health&");
  await sort.getByRole("button", { name: "Zustand" }).click();
  await expect.poll(() => urls.at(-1) || "").toContain("sort=-health");
  // one button looks at everything again
  await page.locator("#libTiles").getByRole("button", { name: "Neu prüfen" }).click();
  await expect.poll(() => posts.sort().join()).toBe("check,ratings");
  expect(errors).toEqual([]);
});

test("Bibliothek: die Leiste zeigt nur, was zur offenen Aufgabe gehört – Kapitel nur Kapitel, Angaben nur Ergänzen", async ({ page }) => {
  const errors = await open(page);
  const book = { path: "A/Buch", title: "Buch", authors: ["A"], series: null, series_position: null, asin: null, format: "m4b", files: 1 };
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 1, books: [book] } }));
  await page.route("**/api/library/check", (r) => r.fulfill({ json: { running: false, done: 1, total: 1, checked: 1, books: 1,
    tiles: [{ key: "chapters", count: 1 }, { key: "details", count: 1 }, { key: "match", count: 1 }, { key: "lowrated", count: 0 }, { key: "duplicates", count: 0 }],
    autofix: { running: false, done: 0, total: 0, settled: 0 } } }));
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  const bar = page.locator("#libBar");
  const names = () => bar.getByRole("button").evaluateAll((els) => els.map((e) => (e.textContent || "").trim()).filter(Boolean));
  for (const [tile, primary, shown] of [
    ["Kapitel", "Kapitel", ["Kapitel", "Passt so"]],
    ["Angaben", "Ergänzen", ["Ergänzen", "Passt so"]],
    ["Zuordnung", "Neu zuordnen", ["Neu zuordnen", "Passt so"]],
  ] as const) {
    await page.locator("#libTiles .tile", { hasText: tile }).first().click();
    await page.locator(".lib-row .lib-check input").first().check();
    expect(await names()).toEqual([...shown]);                                           // nothing else, no delete
    await expect(bar.getByRole("button", { name: primary, exact: true })).toHaveClass(/primary/);
    await page.locator("#libTiles .tile", { hasText: tile }).first().click();            // close the task again
  }
  expect(errors).toEqual([]);
});

test("Bibliothek „Doppelt“: Vorschlag wählt die schwächere Kopie, Aufräumen nimmt doppelte Dateien und Reste aus dem Ordner", async ({ page }) => {
  const errors = await open(page);
  const m4b = { path: "A/Buch", title: "Buch", authors: ["A"], series: null, series_position: null, asin: "B0X", format: "m4b", files: 1,
    copies: [{ path: "Alt/A - Buch", why: "title" }] };
  const mp3 = { path: "Alt/A - Buch", title: "Buch", authors: ["A"], series: null, series_position: null, asin: null, format: "mp3", files: 3, spare: true,
    copies: [{ path: "A/Buch", why: "title" }], file_copies: [["Buch (1).mp3", "Buch.mp3"]], leftovers: ["accessTest"] };
  const urls: string[] = [];
  await page.route("**/api/library/books?*", (r) => {
    urls.push(r.request().url());
    return r.fulfill({ json: { total: 2, books: [m4b, mp3], spares: ["Alt/A - Buch"], cleanup: ["Alt/A - Buch/Buch (1).mp3", "Alt/A - Buch/accessTest"] } });
  });
  await page.route("**/api/library/ratings", (r) => r.fulfill({ json: { running: false, done: 0, total: 0, with_asin: 1, rated: 0 } }));
  await page.route("**/api/library/check", (r) => r.fulfill({ json: { running: false, done: 2, total: 2, checked: 2, books: 2,
    tiles: [{ key: "chapters", count: 0 }, { key: "details", count: 0 }, { key: "match", count: 1 }, { key: "lowrated", count: 0 }, { key: "duplicates", count: 2 }],
    autofix: { running: false, done: 0, total: 0, settled: 0 } } }));
  const deleted: unknown[] = [];
  await page.route("**/api/library/delete", async (r) => { deleted.push(r.request().postDataJSON()); await r.fulfill({ json: { deleted: 2, failed: [] } }); });
  await page.goto("/books?issue=duplicates");                 // the page a tapped ntfy message opens
  // the address opened the tidy-up list right away (and is clean again)
  await expect.poll(() => urls.at(-1) || "").toContain("issue=duplicates");
  await expect(page).toHaveURL(/\/books$/);
  await expect(page.locator("#libTiles .tile.on")).toContainText("Doppelt");
  const weak = page.locator(".lib-row", { hasText: "Alt/A - Buch" }).filter({ has: page.locator(".lib-path", { hasText: /^Alt\/A - Buch$/ }) });
  await expect(weak).toContainText("Vorschlag: diese Kopie löschen");
  await expect(weak).toContainText("Gleiche Datei doppelt: Buch (1).mp3 (bleibt: Buch.mp3)");
  await expect(weak).toContainText("Reste im Ordner: accessTest");
  await expect(page.locator(".lib-row", { has: page.locator(".lib-path", { hasText: /^A\/Buch$/ }) })).not.toContainText("Vorschlag");
  // the suggestion ticks only the weaker copy – deleting stays a click of its own
  await page.locator("#libTiles").getByRole("button", { name: "Vorschlag auswählen (1 Kopie)" }).click();
  await expect(page.locator("#libBar .sel-n")).toHaveText("1");
  await expect(weak.locator(".lib-check input")).toBeChecked();
  expect(deleted).toEqual([]);
  // the bar of the open task offers only what belongs to it: deleting, nothing about chapters or details
  const bar = page.locator("#libBar");
  await expect(bar.getByRole("button", { name: "Löschen" })).toHaveClass(/primary/);
  for (const other of ["Kapitel", "Ergänzen", "Neu zuordnen", "Passt so"]) await expect(bar.getByRole("button", { name: other, exact: true })).toHaveCount(0);
  // tidying up: the second file and the leftovers, after asking
  await page.locator("#libTiles").getByRole("button", { name: "Doppelte Dateien & Reste entfernen (2)" }).click();
  await expect(page.locator("#confirmText")).toContainText("Nur diese 2 Dateien entfernen:");
  await expect(page.locator("#confirmText")).toContainText("• Alt/A - Buch/accessTest");
  await expect(page.locator("#confirmText")).toContainText("Das Hörbuch selbst bleibt");
  await page.locator("#confirmOk").click();
  await expect.poll(() => deleted.length).toBe(1);
  expect(deleted[0]).toEqual({ paths: ["Alt/A - Buch/Buch (1).mp3", "Alt/A - Buch/accessTest"] });
  // … or one folder at a time
  await weak.getByRole("button", { name: "2 Dateien entfernen" }).click();
  await expect(page.locator("#confirmText")).toContainText("Nur diese 2 Dateien aus „Buch“ entfernen:");
  await expect(page.locator("#confirmText")).toContainText("• Buch (1).mp3");
  await expect(page.locator("#confirmOk")).toHaveText("2 Dateien entfernen");
  await page.locator("#confirmOk").click();
  await expect.poll(() => deleted.length).toBe(2);
  expect(deleted[1]).toEqual({ paths: ["Alt/A - Buch/Buch (1).mp3", "Alt/A - Buch/accessTest"] });
  expect(errors).toEqual([]);
});

test("Bibliothek: was Hörwerk selbst zuordnet, steht als Fortschritt neben den Kacheln", async ({ page }) => {
  const errors = await open(page);
  const book = { path: "A/Buch", title: "Buch", authors: ["A"], series: null, series_position: null, asin: null, format: "m4b", files: 1 };
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: 1, books: [book] } }));
  await page.route("**/api/library/ratings", (r) => r.fulfill({ json: { running: false, done: 0, total: 0, with_asin: 0, rated: 0 } }));
  await page.route("**/api/library/check", (r) => r.fulfill({ json: { running: false, done: 0, total: 0, checked: 1, books: 1,
    tiles: [{ key: "chapters", count: 0 }, { key: "details", count: 0 }, { key: "match", count: 200 }, { key: "lowrated", count: 0 }],
    autofix: { running: true, done: 3, total: 10, settled: 2 } } }));
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await expect(page.locator("#libTiles")).toContainText("Ordnet zu 3/10");
  await expect(page.locator("#libTiles").getByRole("button", { name: "Anhalten" })).toBeVisible();   // the ↻ stops it while it runs
  expect(errors).toEqual([]);
});

test("Bibliothek: ein Familienkonto hat die Seite Hörbücher mit Zustand, Aufräumen, Auswahl und Löschen gar nicht", async ({ page, browser, baseURL }) => {
  await open(page);                                                                          // the admin makes the account
  const family = { name: "Fanny Familie", password: "Rote-Tasse-4711" };
  expect((await page.request.post("/api/users", { headers: OWN, data: family })).status()).toBe(200);
  const other = await browser.newPage({ baseURL });
  const errors = await open(other, family);
  await expect(other.locator("nav.tabs").getByRole("link", { name: /Suchen/ })).toBeVisible();
  await expect(other.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ })).toHaveCount(0);
  await expect(other.locator("#libTiles, #libBar, .lib-check, .lib-actions")).toHaveCount(0);
  expect(errors).toEqual([]);
  await other.close();
});

test("Eingang → M4B → Bibliothek, Doppeltes wird erkannt", async ({ page }) => {
  const errors = await open(page);
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  const tags = { album: "Neues Buch", artist: "Erika Muster" };
  deliver("Erika Muster - Neues Buch", [["01.mp3", tags], ["02.mp3", tags]]);
  await page.locator("#scanBtn").click();
  const card = page.locator("#bookList .book", { hasText: "Neues Buch" });
  await expect(card).toHaveClass(/done/);
  // where it was filed stands once: in the message, not a second time below it
  await expect(card).toContainText("Abgelegt: Erika Muster/Neues Buch/Neues Buch.m4b");
  await expect(card.locator(".book-dest")).toHaveCount(0);
  expect(existsSync(join(ROOT, "library", "Erika Muster", "Neues Buch", "metadata.json"))).toBe(true);

  // the same book again: not filed a second time, a person decides
  deliver("Neues Buch nochmal", [["01.mp3", tags]]);
  await page.locator("#scanBtn").click();
  await expect(page.locator("#reviewBadge")).toHaveText("1");
  const dup = page.locator("#bookList .book.review");
  await expect(dup.locator(".dup-box")).toContainText("Erika Muster/Neues Buch");
  await dup.getByRole("button", { name: "Verwerfen" }).click();
  await expect(page.locator("#bookList .book", { hasText: "Neues Buch nochmal" })).toHaveClass(/cancelled/);
  expect(errors).toEqual([]);
});

test("Nicht als M4B: „Alle“ wählt aus und wieder ab", async ({ page }) => {
  const errors = await open(page);
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Nicht als M4B/ }).click();
  const all = page.locator(".uc-bar input[type=checkbox]").first();
  const rows = page.locator("#bookList .book.uc input[type=checkbox]");
  await all.check();
  await expect(rows.first()).toBeChecked();
  await page.locator(".uc-bar input[type=checkbox]").first().uncheck();      // focus stays on the box: the list must still rebuild
  await expect(rows.first()).not.toBeChecked();
  expect(errors).toEqual([]);
});

test("Altes MP3-Buch mit eigenen Kapitelnamen zu M4B", async ({ page }) => {
  const errors = await open(page);
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#bookFilter").getByRole("button", { name: /Nicht als M4B/ }).click();
  const book = page.locator("#bookList .book.uc", { hasText: "Altes Buch" });
  await book.getByRole("button", { name: "Kapitel & Namen …" }).click();
  await expect(page.locator("#tracksBody input")).toHaveCount(2);
  await page.locator("[data-preset=numbered]").click();
  await expect(page.locator("#tracksBody input").first()).toHaveValue("Kapitel 1");
  await page.locator("#tracksBody input").nth(1).fill("Das Ende");
  await page.locator("#tracksRename").check();
  await page.locator("#tracksGo").click();
  await page.locator("#bookFilter").getByRole("button", { name: /Fertig/ }).click();
  await expect(page.locator("#bookList .book.done", { hasText: "Altes Buch" })).toBeVisible();
  expect(existsSync(join(ROOT, "library", "Max Muster", "Altes Buch", "Altes Buch.m4b"))).toBe(true);
  // the old files went to _ersetzt, renamed as chosen
  expect(readdirSync(join(ROOT, "inbox", "_ersetzt", "Max Muster", "Altes Buch", "CD2"))).toEqual(["02 - Das Ende.mp3"]);
  expect(errors).toEqual([]);
});

test("Einstellungen: Übersicht, Systemprüfung mit ffmpeg und Proxy, Design bleibt nach Neuladen", async ({ page }) => {
  const errors = await open(page);
  await page.locator("#settingsBtn").click();
  await expect(page).toHaveURL(/\/settings$/);
  await expect(page.locator("#settingsHub .hub-tile")).toHaveCount(13);
  await expect(page.locator("#settingsHub").getByRole("link", { name: /Anmeldung & Sicherheit/ })).toHaveAttribute("href", "/settings/security");
  await page.locator("#settingsHub").getByRole("link", { name: /Systemprüfung/ }).click();
  await expect(page).toHaveURL(/\/settings\/health$/);
  await expect(page.locator("#healthList")).toContainText("ffmpeg");
  await expect(page.locator("#healthList")).toContainText("Hörwerk sieht dich als 127.0.0.1");
  await expect(page.locator("#healthList")).toContainText("Live-Aktualisierung funktioniert");
  await page.locator("#settingsNav").getByRole("link", { name: /M4B-Konvertierung/ }).click();
  await expect(page.locator("#settingsForm fieldset:not([hidden]) legend")).toHaveText(["M4B-Konvertierung"]);
  await page.goBack();
  await expect(page).toHaveURL(/\/settings\/health$/);
  await expect(page.locator("#healthList")).toBeVisible();
  await page.goBack();
  await expect(page.locator("#settingsHub")).toBeVisible();
  // colour scheme: chosen under Konto → Anzeige, saved in the account – it stays after a reload
  await page.locator("#accountBtn").click();
  await expect(page).toHaveURL(/\/account$/);
  await page.locator("#themeCards").getByRole("button", { name: /Dunkel/ }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  const bg = await page.evaluate(() => getComputedStyle(document.body).backgroundColor);
  expect(bg).toBe("rgb(29, 25, 22)");
  // OLED: true black, and only on this device when asked for
  await page.locator("#themeScope").getByRole("radio", { name: /Nur dieses Gerät/ }).click();
  await page.locator("#themeCards").getByRole("button", { name: /^OLED/ }).click();
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "oled");
  expect(await page.evaluate(() => getComputedStyle(document.body).backgroundColor)).toBe("rgb(0, 0, 0)");
  // automatic with OLED: paper by day, true black once the device is dark
  await page.locator("#themeCards").getByRole("button", { name: /Automatisch · OLED/ }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "auto-oled");
  await page.emulateMedia({ colorScheme: "light" });
  expect(await page.evaluate(() => getComputedStyle(document.body).backgroundColor)).not.toBe("rgb(0, 0, 0)");
  await page.emulateMedia({ colorScheme: "dark" });
  expect(await page.evaluate(() => getComputedStyle(document.body).backgroundColor)).toBe("rgb(0, 0, 0)");
  await page.emulateMedia({ colorScheme: null });
  expect(errors).toEqual([]);
});

test("Papier: warm oder Leinen wählt jede Person selbst, es bleibt im Konto und gilt nur für die helle Farbwelt", async ({ page }) => {
  const errors = await open(page);
  await page.goto("/account");
  await page.locator("#themeCards").getByRole("button", { name: /^Hell/ }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  const paper = page.locator("#paperCards");
  await expect(paper.getByRole("button", { name: /Warmes Papier/ })).toHaveAttribute("aria-pressed", "true");   // as before
  await expect(page.locator("html")).not.toHaveAttribute("data-paper", /./);
  const bg = () => page.evaluate(() => getComputedStyle(document.body).backgroundColor);
  expect(await bg()).toBe("rgb(243, 237, 224)");
  await paper.getByRole("button", { name: /Leinen/ }).click();
  await expect(page.locator("html")).toHaveAttribute("data-paper", "linen");
  expect(await bg()).toBe("rgb(236, 235, 230)");
  await expect(paper.getByRole("button", { name: /Leinen/ })).toHaveAttribute("aria-pressed", "true");
  await page.reload();                                                                 // kept in the account
  await expect(page.locator("html")).toHaveAttribute("data-paper", "linen");
  expect((await (await page.request.get("/api/auth/prefs")).json()).paper).toBe("linen");
  // the dark schemes stay as they are – and light comes back on linen
  await page.locator("#themeCards").getByRole("button", { name: /^Dunkel/ }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await expect(page.locator("html")).not.toHaveAttribute("data-paper", /./);
  expect(await bg()).toBe("rgb(29, 25, 22)");
  await page.locator("#themeCards").getByRole("button", { name: /^Hell/ }).click();
  await expect(page.locator("html")).toHaveAttribute("data-paper", "linen");
  await paper.getByRole("button", { name: /Warmes Papier/ }).click();
  await expect(page.locator("html")).not.toHaveAttribute("data-paper", /./);
  expect(errors).toEqual([]);
});

test("Erste Schritte: der Admin sieht, was noch fehlt, ein Tipp führt hin, ausblenden und wieder einblenden", async ({ page }) => {
  const errors = await open(page);
  await page.goto("/discover");
  const card = page.locator("#setupCard");
  await expect(card).toBeVisible();
  await expect(card.locator("h2")).toHaveText("Erste Schritte");
  await expect(card.locator(".setup-step.done", { hasText: "Ordner für Eingang und Bibliothek" })).toBeVisible();
  await expect(card.locator(".setup-step.done", { hasText: "Das erste Hörbuch ablegen" })).toBeVisible();   // "Altes Buch" is there
  const media = card.locator(".setup-step", { hasText: "Audiobookshelf oder Plex verbinden" });
  await expect(media).not.toHaveClass(/done/);
  await expect(card.locator(".setup-step", { hasText: "Familie einladen" })).toContainText("optional");
  await media.getByRole("link", { name: "Verbinden" }).click();
  await expect(page).toHaveURL(/\/settings\/services$/);
  await page.goto("/discover");
  await card.getByRole("button", { name: "Ausblenden" }).click();
  await expect(card).toBeHidden();
  await page.reload();
  await expect(page.locator("#discoverSections")).toBeVisible();
  await expect(card).toBeHidden();                                                          // kept per account
  await page.goto("/settings/health");
  await page.locator("#setupShow").click();
  await expect(page.locator("#setupShow")).toBeHidden();
  await page.goto("/discover");
  await expect(card).toBeVisible();
  expect(errors).toEqual([]);
});

test("Papierkorb: Größe und Frist unter Eingang & Bibliothek, leeren nach Rückfrage", async ({ page }) => {
  const errors = await open(page);
  await page.goto("/settings/library");
  const box = page.locator("#binBox");
  await expect(box.locator("input[name=bin_days]")).toHaveValue("30");                     // a new install: 30 days
  await expect(page.locator("#binInfo")).toContainText("Im Papierkorb:");                // the old CD folder in _ersetzt
  await page.locator("#binEmptyBtn").click();
  await page.locator("#confirmDialog").getByRole("button", { name: "Abbrechen" }).click();
  expect(existsSync(join(ROOT, "inbox", "_ersetzt", "Max Muster"))).toBe(true);          // nothing happens without a yes
  await page.locator("#binEmptyBtn").click();
  await page.locator("#confirmOk").click();
  await expect(page.locator("#binInfo")).toHaveText("Der Papierkorb ist leer.");
  await expect(page.locator("#binEmptyBtn")).toBeHidden();
  expect(existsSync(join(ROOT, "inbox", "_ersetzt", "Max Muster"))).toBe(false);
  await page.goto("/settings/health");
  await expect(page.locator(".health-row", { hasText: "Papierkorb (_fertig, _ersetzt) ist leer" })).toContainText("nach 30 Tagen");
  expect(errors).toEqual([]);
});

test("Oberfläche auf Englisch und zurück", async ({ page }) => {
  const errors = await open(page);
  const ntfy = { url: "https://ntfy.example", topic: "hoerwerk-e2e", events: {} };
  expect((await page.request.put("/api/notify", { headers: OWN, data: ntfy })).status()).toBe(200);
  // a slow server: the saved values arrive after the page is shown – they must not overwrite a choice
  await page.route("**/api/settings", async (r) => {
    if (r.request().method() === "GET") await new Promise((done) => setTimeout(done, 800));
    await r.continue();
  });
  await page.goto("/settings/general");
  await page.locator("#settingsForm select[name=language]").selectOption("en");
  await page.locator("#settingsForm button[type=submit]").click();
  await expect(page.locator("nav.tabs").getByRole("link", { name: /Audiobooks/ })).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await expect(page.locator("#settingsBtn")).toContainText("Settings");
  // nothing German left in the visible chrome of the page
  const text = await page.locator("header.topbar").innerText();
  expect(text).not.toMatch(/Einstellungen|Hörbücher|Suchen|Protokoll/);
  await page.locator("#settingsBtn").click();
  await page.locator("#settingsHub").getByRole("link", { name: /M4B conversion/ }).click();
  await expect(page.locator("#settingsForm fieldset:not([hidden]) legend")).toHaveText(["M4B conversion"]);
  await expect(page).toHaveTitle("M4B conversion · Hörwerk");
  await page.locator("#settingsNav").getByRole("link", { name: /General/ }).click();
  await page.locator("#settingsForm select[name=language]").selectOption("de");
  await page.locator("#settingsForm button[type=submit]").click();
  await expect(page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ })).toBeVisible();
  // saving on another page left ntfy as it was
  const saved = await (await page.request.get("/api/notify")).json();
  expect([saved.url, saved.topic]).toEqual([ntfy.url, ntfy.topic]);
  expect((await page.request.put("/api/notify", { headers: OWN, data: { url: "", topic: "", events: {} } })).status()).toBe(200);
  expect(errors).toEqual([]);
});

test("Seiten mit eigener Adresse: vor, zurück, Lesezeichen", async ({ page, browser }) => {
  const errors = await open(page);
  await expect(page).toHaveURL(/\/books$/);
  await page.locator("nav.tabs").getByRole("link", { name: "Suchen" }).click();
  await expect(page).toHaveURL(/\/search$/);
  await page.locator("nav.tabs").getByRole("link", { name: "Anfragen" }).click();
  await page.locator("nav.tabs").getByRole("link", { name: "Entdecken" }).click();
  await expect(page).toHaveURL(/\/discover$/);
  await expect(page).toHaveTitle("Entdecken · Hörwerk");
  await page.goBack();
  await expect(page).toHaveURL(/\/requests$/);
  await page.goBack();
  await expect(page).toHaveURL(/\/search$/);
  await expect(page.locator("#viewSearch")).toBeVisible();
  await expect(page.locator("#viewDiscover")).toBeHidden();
  await page.goForward();
  await page.goForward();
  await expect(page.locator("#viewDiscover")).toBeVisible();
  // a bookmark without being signed in: first the login, then exactly that page
  const ctx = await browser.newContext();
  const other = await ctx.newPage();
  await other.goto("/settings/logs");
  await expect(other).toHaveURL(/\/login\?next=\/settings\/logs$/);
  const form = other.locator("#loginForm");
  await form.getByLabel("Name").fill(ADMIN.name);
  await form.getByLabel("Passwort").fill(ADMIN.password);
  await form.getByRole("button", { name: "Anmelden" }).click();
  await expect(other).toHaveURL(/\/settings\/logs$/);
  await expect(other.locator("#logView")).toBeVisible();
  // a foreign "next" is ignored
  await other.goto("/login?next=https://evil.example/");
  await expect(other).toHaveURL(/\/books$/);
  await ctx.close();
  expect(errors).toEqual([]);
});

test("Fremde Seiten dürfen nichts ändern (CSRF)", async ({ page, request }) => {
  await open(page);
  const res = await request.put("/api/settings", {
    data: { language: "en" },
    headers: { Origin: "http://evil.example" },
  });
  expect(res.status()).toBe(403);
  await expect(page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ })).toBeVisible();   // still German
});

test("Entdecken: Vorschläge ansehen, Details öffnen, nichts wird von selbst gesucht", async ({ page }) => {
  const suggestion = {
    asin: "B0TEST0001", title: "Das stille Haus", authors: ["Anna Autorin"], narrators: ["Sam Sprecher"],
    rating: 4.7, ratings: 1234, runtime_min: 600, release_date: "2026-03-01", cover_url: null,
    url: "https://www.audible.de/pd/B0TEST0001", because: ["Altes Buch"], source: "review",       // tips from critics carry an ASIN too: the details load for them
    genres: ["Krimis & Thriller", "Literatur & Belletristik"],
  };
  await page.route("**/api/discover?*", (r) => r.fulfill({ json: { items: [suggestion], updated: 1_700_000_000, error: null, running: false } }));
  await page.route("**/api/book/detail?*", (r) => r.fulfill({ json: { book: { ...suggestion, description: "Ein Haus, das schweigt." }, similar: [], region: "de" } }));
  let indexerSearches = 0;
  await page.route("**/api/search", (r) => { indexerSearches++; return r.fulfill({ json: { results: [], errors: [], queries: [] } }); });
  const errors = await open(page);
  await page.locator("nav.tabs").getByRole("link", { name: "Entdecken" }).click();
  const card = page.locator(".suggestion");
  await expect(card).toHaveCount(1);
  await expect(card).toContainText("Das stille Haus");
  await expect(card).toContainText("★ 4,7");
  await expect(card.locator(".genre-tag")).toHaveText("Krimis & Thriller");          // the main category
  await expect(card).toContainText("Altes Buch");
  await expect(card.getByRole("button", { name: "Anfragen" })).toBeVisible();
  await expect(card.getByRole("button", { name: "Suchen" })).toHaveCount(0);          // the request does the searching
  await card.locator(".s-title").click();
  await expect(page.locator("#bookDetail .detail-blurb")).toHaveText("Ein Haus, das schweigt.");
  expect(indexerSearches).toBe(0);
  expect(errors).toEqual([]);
});

test("Entdecken: Genres eingeklappt, Haupt- und Unterkategorie wählen und wieder abwählen, Länge und Jahr filtern", async ({ page }) => {
  const genres = [
    { id: "1", name: "Geschichte", nonfiction: true, children: [{ id: "11", name: "Antike" }] },
    { id: "2", name: "Literatur & Belletristik", nonfiction: false, children: [{ id: "21", name: "Klassiker" }] },
  ];
  const asked: string[] = [];
  await mockAnyDetail(page);        // the first card opens in the detail column on a wide screen
  await page.route("**/api/discover/genres", (r) => r.fulfill({ json: { genres } }));
  const year = new Date().getFullYear();
  const mine = [
    { asin: "B0FORYOU01", title: "Kurzer Klassiker", authors: ["A"], genres: ["Literatur & Belletristik", "Klassiker"], runtime_min: 200, release_date: `${year}-01-01`, source: "audible" },
    { asin: "B0FORYOU02", title: "Langes Geschichtsbuch", authors: ["B"], genres: ["Geschichte", "Antike"], runtime_min: 900, release_date: "2001-01-01", source: "audible" },
  ];
  await page.route("**/api/discover?*", (r) => {
    const q = new URL(r.request().url()).searchParams;
    const genre = q.get("genre") || "";
    if (q.get("section") === "genre") asked.push(genre);
    const item = { asin: `B0GENRE00${genre}`, title: `Buch aus ${genre}`, authors: ["Anna Autorin"], rating: 4.5, ratings: 80, source: "audible" };
    r.fulfill({ json: { items: q.get("section") === "genre" ? [item] : mine, updated: 1_700_000_000, error: null, running: false } });
  });
  const errors = await open(page);
  await page.locator("nav.tabs").getByRole("link", { name: "Entdecken" }).click();
  const cards = page.locator(".suggestion");
  await expect(cards).toHaveCount(2);
  const panel = page.locator("#genrePanel");
  await expect(panel).toBeHidden();                                                     // folded away: no wall of chips
  await expect(page.locator("#genreLabel")).toHaveText("Alle");
  // Für dich: the genre is a filter on the list
  await page.locator("#genreToggle").click();
  await panel.getByRole("button", { name: /^Geschichte/ }).click();
  await expect(panel.locator("#discoverSubGenres button")).toHaveText(["Alle in Geschichte", "Antike"]);
  await expect(cards).toHaveCount(1);
  await expect(cards).toContainText("Langes Geschichtsbuch");
  await panel.getByRole("button", { name: /^Geschichte/ }).click();                     // again: taken back
  await expect(cards).toHaveCount(2);
  await panel.getByRole("button", { name: /^Literatur/ }).click();
  await panel.getByRole("button", { name: "Klassiker" }).click();                       // a subcategory closes the panel
  await expect(panel).toBeHidden();
  await expect(page.locator("#genreLabel")).toHaveText("Literatur & Belletristik › Klassiker");
  await expect(cards).toHaveCount(1);
  await page.locator("#genreClear").click();
  await expect(page.locator("#genreLabel")).toHaveText("Alle");
  await expect(cards).toHaveCount(2);
  // length and year
  await page.locator("#lengthFilter").selectOption("long");
  await expect(cards).toHaveCount(1);
  await expect(cards).toContainText("Langes Geschichtsbuch");
  await page.locator("#yearFilter").selectOption("2");
  await expect(page.locator("#discoverList")).toContainText("Nichts passt zu den Filtern.");
  await page.getByRole("button", { name: "Filter zurücksetzen" }).click();
  await expect(cards).toHaveCount(2);
  // Nach Genre without a genre: the list across all genres (never an empty page); a genre picks its own list
  await page.locator("#discoverSections button[data-section=genre]").click();
  await expect(cards.locator(".s-title")).toHaveText([/^Buch aus\s*$/]);
  await expect(page.locator("#discoverList")).not.toContainText("Genre wählen");
  await page.locator("#genreToggle").click();
  await expect(panel).toBeVisible();
  await panel.getByRole("button", { name: /^Geschichte/ }).click();
  await expect(cards).toContainText("Buch aus 1");
  await expect(page.locator("#discoverNote")).toBeVisible();                             // non-fiction: stars are no fact check
  await panel.getByRole("button", { name: "Antike" }).click();
  await expect(cards).toContainText("Buch aus 11");
  await page.locator("#genreToggle").click();
  await panel.getByRole("button", { name: "Alle Genres" }).click();                   // back to all genres
  await expect(panel).toBeHidden();
  await expect(page.locator("#genreLabel")).toHaveText("Alle");
  await expect(cards.locator(".s-title")).toHaveText([/^Buch aus\s*$/]);
  expect(asked[0]).toBe("");                                                            // asked for all genres first
  expect(errors).toEqual([]);
});

test("Suchen: Deutsch oder Englisch – die Wahl geht mit, jede Kachel zeigt die Sprache, die Indexer bleiben in Ruhe", async ({ page }) => {
  const asked: { query: string; language: string }[] = [];
  await page.route("**/api/search/books", async (r) => {
    const body = r.request().postDataJSON();
    asked.push(body);
    const english = body.language === "en";
    await r.fulfill({ json: { region: "de", books: [{
      asin: english ? "B004V0T0VK" : "B00TEST001", title: english ? "Twilight" : "Bis(s) zum Morgengrauen",
      authors: ["Stephenie Meyer"], language: english ? "English" : "German", genres: ["Jugendliche & Heranwachsende"],
      series: "Twilight", series_position: "1", runtime_min: 700, source: "audible" }] } });
  });
  await mockAnyDetail(page);
  const indexerSearch: unknown[] = [];
  await page.route("**/api/search", (r) => { indexerSearch.push(r.request().postDataJSON()); return r.fulfill({ json: { results: [], errors: [], queries: [] } }); });
  const errors = await open(page);
  await page.locator("nav.tabs").getByRole("link", { name: "Suchen" }).click();
  await page.locator("#searchQuery").fill("Twilight");
  await page.locator("#bookLookupBtn").click();
  await expect(page.locator("#bookPick .suggestion")).toContainText("Bis(s) zum Morgengrauen");
  await expect(page.locator("#bookPick .lang-tag")).toHaveCount(0);                   // German is the normal case: no mark
  await page.locator("#bookLang").getByText("Englisch").click();                       // searches again at once
  await expect(page.locator("#bookPick .suggestion")).toContainText("Twilight");
  await expect(page.locator("#bookPick .lang-tag")).toHaveText("Englisch");
  expect(asked.map((a) => a.language)).toEqual(["de", "en"]);
  await expect(page.locator("#releaseTools")).toBeHidden();                            // looking at hits never starts a release search
  expect(indexerSearch).toEqual([]);
  await page.locator("#bookLang").getByText("Deutsch").click();                         // back for the next tests
  expect(errors).toEqual([]);
});

test("Suchen: eine lange Trefferliste liegt ganz im Rahmen, die Seitenleiste bleibt beim Scrollen stehen", async ({ page }) => {
  const books = Array.from({ length: 24 }, (_, i) => ({ asin: `B00LONG${String(i).padStart(3, "0")}`, title: `Der Schimmelreiter ${i}`,
    authors: ["Theodor Storm"], language: "German", genres: ["Klassiker"], runtime_min: 60 + i, source: "audible" }));
  await page.route("**/api/search/books", (r) => r.fulfill({ json: { region: "de", books } }));
  await mockAnyDetail(page);
  const errors = await open(page);
  await page.setViewportSize({ width: 1400, height: 800 });
  await page.locator("nav.tabs").getByRole("link", { name: "Suchen" }).click();
  await page.locator("#searchQuery").fill("Schimmelreiter");
  await page.locator("#bookLookupBtn").click();
  await expect(page.locator("#bookPick .suggestion")).toHaveCount(24);
  await page.mouse.wheel(0, 5000);
  const m = await page.evaluate(() => {
    const bottom = (e: Element | null): number => (e ? e.getBoundingClientRect().bottom + scrollY : 0);
    const cards = document.querySelectorAll("#bookPick .suggestion");
    return { panel: bottom(document.querySelector("#viewSearch .search-panel")), last: bottom(cards[cards.length - 1]),
      bar: document.querySelector(".topbar")!.getBoundingClientRect().top };
  });
  expect(m.panel).toBeGreaterThanOrEqual(m.last);       // the frame does not end above the last card
  expect(Math.abs(m.bar)).toBeLessThan(2);                // the menu on the left did not scroll away (sub-pixel rounding allowed)
  expect(errors).toEqual([]);
});

test("Suchen: ohne eingeschaltete Downloads bietet „nichts gefunden“ nur LibriVox an, ohne Hinweis auf Indexer", async ({ page }) => {
  await page.route("**/api/search/books", (r) => r.fulfill({ json: { region: "de", books: [] } }));
  let free = 0;
  await page.route("**/api/search/free", (r) => { free++; return r.fulfill({ json: { books: [] } }); });
  const asked: unknown[] = [];
  await page.route("**/api/search", (r) => { asked.push(r.request().postDataJSON()); return r.fulfill({ json: { results: [], errors: [], queries: [] } }); });
  const errors = await open(page);
  await page.locator("nav.tabs").getByRole("link", { name: "Suchen" }).click();
  await expect(page.locator("#sourcesInfo")).toBeHidden();                              // a new installation: downloads are off
  await page.locator("#searchQuery").fill("Gibt es nicht");
  await page.locator("#bookLookupBtn").click();
  await page.locator("#bookPick").getByRole("button", { name: /Bei LibriVox suchen/ }).click();
  await expect.poll(() => free).toBe(1);
  expect(asked).toEqual([]);
  await expect(page.locator("#releaseTools")).toBeHidden();
  expect(errors).toEqual([]);
});

test("Suchen: nichts gefunden – erst dann die Suche bei den Indexern, ohne Hinweise vorher", async ({ page }) => {
  await page.route("**/api/sources", (r) => r.request().method() === "GET"
    ? r.fulfill({ json: { on: true, indexers: [], sab: {}, configured: { indexers: 0, sab: false } } }) : r.continue());
  await page.route("**/api/search/books", (r) => r.fulfill({ json: { region: "de", books: [] } }));
  await page.route("**/api/search/free", (r) => r.fulfill({ json: { books: [] } }));
  const asked: { query: string }[] = [];
  await page.route("**/api/search", (r) => { asked.push(r.request().postDataJSON()); return r.fulfill({ json: { results: [], errors: [], queries: [] } }); });
  const errors = await open(page);
  await page.locator("nav.tabs").getByRole("link", { name: "Suchen" }).click();
  await expect(page.locator("#freePick")).toBeHidden();
  await page.locator("#searchQuery").fill("Gibt es nicht");
  await page.locator("#bookLookupBtn").click();
  await expect(page.locator("#bookPick")).toContainText("Nichts gefunden");
  expect(asked).toEqual([]);                                                           // nothing at the indexers by itself
  await page.locator("#bookPick").getByRole("button", { name: /Direkt bei den Indexern/ }).click();
  await expect.poll(() => asked.map((a) => a.query)).toEqual(["Gibt es nicht"]);
  await expect(page.locator("#releaseTools")).toBeVisible();
  expect(errors).toEqual([]);
});

test("Suchen: ganze Reihe anfragen – Bände wählen, eine Karte unter Anfragen", async ({ page }) => {
  const vol = (n: number) => ({ asin: `B0E2ESER0${n}`, title: `Glaswald ${n}`, authors: ["Mira Testfeld"], language: "English",
    series: "Glaswald-Chroniken", series_asin: "B0E2ESERIE", series_position: String(n), runtime_min: 500, source: "audible", region: "us" });
  await page.route("**/api/search/books", (r) => r.fulfill({ json: { region: "de", books: [vol(1)] } }));
  await mockAnyDetail(page);
  const asked: { asin: string; region: string; language: string }[] = [];
  await page.route("**/api/search/series", (r) => {
    asked.push(r.request().postDataJSON());
    return r.fulfill({ json: { series: { asin: "B0E2ESERIE", title: "Glaswald-Chroniken", region: "us" },
      books: [vol(1), vol(2), { ...vol(3), owned: { title: "Glaswald 3" } }] } });
  });
  const errors = await open(page);
  await page.locator("nav.tabs").getByRole("link", { name: "Suchen" }).click();
  await page.locator("#searchQuery").fill("Glaswald");
  await page.locator("#bookLookupBtn").click();
  const chip = page.locator("#bookPick .series-chip");
  await expect(chip).toContainText("Glaswald-Chroniken");
  await expect(chip.locator(".lang-tag")).toHaveText("Englisch");                     // an English series is marked
  await chip.click();
  const d = page.locator("#seriesDialog");
  await expect(d.locator(".series-vol")).toHaveCount(3);
  expect(asked[0]).toMatchObject({ asin: "B0E2ESERIE", region: "us", language: "en" });
  await expect(d.locator(".series-vol").nth(2).locator("input")).toBeDisabled();     // already in the library
  await expect(page.locator("#seriesOk")).toHaveText("2 Bände anfragen");
  await page.locator("#seriesOk").click();
  await expect(page.locator("#toast")).toContainText("Reihe angefragt (2 Bände)");
  await page.locator("nav.tabs").getByRole("link", { name: "Anfragen" }).click();
  const card = page.locator("li.request-group", { hasText: "Glaswald-Chroniken" });
  await expect(card).toHaveCount(1);                                                  // one card, not two
  await card.locator("summary").click();
  await expect(card.locator(".group-vol")).toHaveText([/Band 1 · Glaswald 1/, /Band 2 · Glaswald 2/]);
  await card.locator(".s-actions").getByRole("button", { name: "Reihe löschen" }).click();
  await page.locator("#confirmDialog button[value=ok]").click();
  await expect(card).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("Downloads: eigene Seite in den Einstellungen, Fertige ausblenden und aufräumen", async ({ page }) => {
  const errors = await open(page);
  let items = [
    { id: "a", name: "Buch A", status: "Downloading", progress: 0.42, done: false, size: "400 MB", left: "0:01:10", finished: null, error: null },
    { id: "c", name: "Buch C", status: "Completed", progress: 1, done: true, size: "300 MB", left: "", finished: 1761000000, error: null },
    { id: "d", name: "Buch D", status: "Failed", progress: 0, done: true, size: "1 GB", left: "", finished: null, error: "Out of retention" },
  ];
  const cleared: string[][] = [];
  await page.route("**/api/downloads?*", (r) => r.fulfill({ json: { configured: true, speed: "12.3 M", paused: false, items } }));
  await page.route("**/api/downloads/clear", async (r) => {
    const ids: string[] = r.request().postDataJSON().ids;
    cleared.push(ids);
    const gone = ids.length ? ids : items.filter((i) => i.done).map((i) => i.id);
    items = items.filter((i) => !gone.includes(i.id));
    await r.fulfill({ json: { removed: gone.length, kept: 0 } });
  });
  await page.goto("/search");
  await expect(page.locator("#dlList")).toBeHidden();                              // no longer part of the search
  await page.goto("/settings/transfers");
  await expect(page.locator("#settingsTitle")).toHaveText("Downloads");
  await expect(page.locator("#dlList .job")).toHaveCount(3);
  await page.locator("#dlHideDone").check();
  await expect(page.locator("#dlList .job")).toHaveCount(1);
  await page.locator("#dlHideDone").uncheck();
  await page.locator("#dlList .job", { hasText: "Buch D" }).locator(".icon-btn").click();   // one entry
  await expect(page.locator("#dlList .job")).toHaveCount(2);
  await page.locator("#dlClear").click();                                          // all finished – after asking
  await page.locator("#confirmDialog button[value=ok]").click();
  await expect(page.locator("#dlList .job")).toHaveCount(1);
  expect(cleared).toEqual([["d"], []]);
  await expect(page.locator("#dlClear")).toBeDisabled();
  expect(errors).toEqual([]);
});

test("Statistik: je Konto, ein Konto im Detail, Zeitraum wählbar, Monate als Balken und als Tabelle", async ({ page }) => {
  const errors = await open(page);
  await page.goto("/settings/stats");                                               // the old address still leads there
  await expect(page).toHaveURL(/\/stats$/);
  await expect(page.locator("#statsTitle")).toHaveText("Statistik");
  await expect(page.locator("#statsTiles .stat-tile")).toHaveCount(4);
  await expect(page.locator("#statsPeople")).toContainText("niemand etwas angefragt oder gehört");   // nothing asked or heard yet: no cards
  await expect(page.locator("#statsChart .col")).toHaveCount(12);
  const asked: string[] = [];
  page.on("request", (r) => { if (r.url().includes("/api/stats")) asked.push(new URL(r.url()).searchParams.get("period") || ""); });
  await page.locator("#statsPeriod").getByText("Gesamt").click();
  await expect.poll(() => asked).toContain("all");
  await page.locator(".stats-months summary").click();
  await expect(page.locator("#statsMonthRows tr")).toHaveCount(12);
  // an account's own page: its requests and what it heard (from a card, here directly)
  await page.goto("/stats/1");
  await expect(page.locator("#statsTitle")).toHaveText(/Statistik: admin/);
  await expect(page.locator("#statsAccounts")).toBeHidden();
  await expect(page.locator("#statsDetail")).toBeVisible();
  await page.locator("#statsBack").click();
  await expect(page.locator("#statsAccounts")).toBeVisible();
  await page.locator("#statsPeriod").getByText("12 Monate").click();               // back for the next tests
  expect(errors).toEqual([]);
});

test("Hörverlauf: Audiobookshelf im Konto verbinden, Für dich sagt, wie es persönlich wird", async ({ page }) => {
  let linked = false;
  const sent: { username: string; password: string }[] = [];
  await page.route("**/api/me/listening", (r) => r.fulfill({ json: {
    available: { abs: true, plex: true },
    links: { abs: linked ? { id: "u-1", name: "admin-abs" } : null, plex: null },
    recent: linked ? { linked: ["abs"], seconds: 5 * 3600, books: 2, finished: 1, last: null, errors: [] } : null } }));
  await page.route("**/api/me/listening/abs", (r) => {
    const body = r.request().postDataJSON();
    sent.push(body);
    if (body.password !== "richtig") return r.fulfill({ status: 400, json: { error: "Audiobookshelf: Benutzername oder Passwort falsch" } });
    linked = true;
    return r.fulfill({ json: { links: { abs: { id: "u-1", name: "admin-abs" }, plex: null } } });
  });
  const errors = await open(page);
  await page.locator("nav.tabs").getByRole("link", { name: "Entdecken" }).click();
  await expect(page.locator("#discoverPersonal")).toContainText("Persönlich werden sie");
  await page.goto("/account");
  const box = page.locator("#listenBox");
  await expect(page.locator("#listenFieldset")).toBeVisible();
  await expect(box).toContainText("Plex-Profil ordnet ein Admin");
  await box.getByLabel("Benutzername in Audiobookshelf").fill("admin-abs");
  await box.getByLabel("Passwort in Audiobookshelf").fill("falsch");
  await box.getByRole("button", { name: "Verbinden" }).click();
  await expect(page.locator("#toast")).toContainText("Passwort falsch");
  await box.getByLabel("Passwort in Audiobookshelf").fill("richtig");
  await box.getByLabel("Passwort in Audiobookshelf").press("Enter");
  await expect(box).toContainText("Verbunden mit dem Audiobookshelf-Konto „admin-abs“");
  await expect(box).toContainText("5 h gehört, 2 Hörbücher");
  expect(sent.map((x) => x.password)).toEqual(["falsch", "richtig"]);
  expect(errors.filter((e) => !e.includes("status of 400"))).toEqual([]);   // the wrong password on purpose
});

test("Anmeldung: falsches Passwort, dann richtig; ohne Anmeldung keine Daten", async ({ page, request }) => {
  const errors = watchErrors(page);
  expect((await request.get("/api/settings")).status()).toBe(401);
  await page.goto("/");
  await expect(page).toHaveURL(/\/login$/);
  const form = page.locator("#loginForm");
  await form.getByLabel("Name").fill("admin");
  await form.getByLabel("Passwort").fill("falsch-falsch-falsch");
  await form.getByRole("button", { name: "Anmelden" }).click();
  await expect(page.locator("#loginError")).toHaveText("Name oder Passwort falsch");
  await form.getByLabel("Passwort").fill(ADMIN.password);
  await form.getByRole("button", { name: "Anmelden" }).click();
  await expect(page).toHaveURL(/\/books$/);
  await expect(page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ })).toBeVisible();
  await page.locator("#accountBtn").click();
  await expect(page).toHaveURL(/\/account$/);
  await expect(page.locator("#whoami")).toContainText("127.0.0.1");
  await expect(page.locator("#sessionList")).toContainText("Dieses Gerät");
  await page.locator("#logoutBtn").click();
  await expect(page).toHaveURL(/\/login$/);
  expect(errors.filter((e) => !e.includes("401"))).toEqual([]);      // the failed login itself answers 401
});

test("Konten: Admin legt Familienkonto an, das sieht nur Entdecken", async ({ page, browser }) => {
  const errors = await open(page);
  await page.goto("/settings/users");
  await page.locator("#newUserName").fill("Eva");
  await page.locator("#newUserPw").fill("Gruene-Tasse-72");
  await page.locator("#newUserSave").click();
  await expect(page.locator("#userRows")).toContainText("Eva");
  expect(errors).toEqual([]);

  const eva = await browser.newPage();
  const evaErrors = await open(eva, { name: "eva", password: "Gruene-Tasse-72" });
  await expect(eva.locator("nav.tabs").getByRole("link", { name: "Entdecken" })).toHaveAttribute("aria-current", "page");
  // a short guide for family accounts, once – and none of the admin boxes
  await expect(eva.locator("#welcome")).toBeVisible();
  await expect(eva.locator("#welcome")).toContainText("Wünschen");
  await expect(eva.locator("#scanBtn")).toBeHidden();
  await expect(eva.locator("#discoverRefresh")).toBeHidden();
  await eva.locator("#welcomeOk").click();
  await eva.reload();
  await expect(eva.locator("#welcome")).toBeHidden();
  await expect(eva.locator("#settingsBtn")).toBeHidden();
  await eva.goto("/settings/users");                       // no settings for family accounts: back to the start
  await expect(eva).toHaveURL(/\/discover$/);
  await expect(eva.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ })).toBeHidden();
  await expect(eva.locator("#accountName")).toHaveText("Eva");
  // the server refuses admin functions, whatever the page shows
  expect((await eva.request.get("/api/sources")).status()).toBe(403);
  expect((await eva.request.put("/api/settings", { headers: OWN, data: { language: "en" } })).status()).toBe(403);
  expect(evaErrors.filter((e) => !e.includes("403"))).toEqual([]);
  await eva.close();
});

/** RFC 6238 code for a base32 secret (what an authenticator app shows). */
function totp(secret: string, offset = 0): string {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  let bits = "";
  for (const c of secret.replace(/=+$/, "")) bits += alphabet.indexOf(c.toUpperCase()).toString(2).padStart(5, "0");
  const key = Buffer.from(bits.match(/.{8}/g)!.map((b) => parseInt(b, 2)));
  const step = Buffer.alloc(8);
  step.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30000) + offset));
  const h = createHmac("sha1", key).update(step).digest();
  const o = h[h.length - 1] & 15;
  return String((h.readUInt32BE(o) & 0x7fffffff) % 1_000_000).padStart(6, "0");
}

test("Anfragen: Familienkonto fragt an, Admin gibt frei, Releases mit Urteil", async ({ page, browser }) => {
  const admin = await open(page);
  // downloads switched on (no indexer yet): the request searches, and the admin may look at releases
  expect((await page.request.put("/api/sources", { headers: OWN, data: { on: true, indexers: [], sab: {} } })).status()).toBe(200);
  // a family account (created through the API of the admin session)
  expect((await page.request.post("/api/users", { headers: OWN, data: { name: "Mia", password: "Gelbe-Tasse-123" } })).status()).toBe(200);
  const mia = await browser.newPage();
  const suggestion = { asin: "B0TEST0002", title: "Die leise Stadt", authors: ["Bea Beispiel"], narrators: [], rating: 4.6,
    ratings: 500, runtime_min: 480, cover_url: null, url: null, because: [], source: "audible", requested: null };
  await mia.route("**/api/discover?*", (r) => r.fulfill({ json: { items: [suggestion], updated: 1_700_000_000, error: null, running: false } }));
  await mockAnyDetail(mia);
  const miaErrors = await open(mia, { name: "mia", password: "Gelbe-Tasse-123" });
  await mia.locator("nav.tabs").getByRole("link", { name: "Entdecken" }).click();
  await mia.locator(".suggestion").getByRole("button", { name: "Anfragen" }).click();
  await expect(mia.locator(".suggestion")).toContainText("Wartet auf Freigabe");
  await mia.locator("nav.tabs").getByRole("link", { name: /Anfragen/ }).click();
  await expect(mia.locator(".request")).toContainText("Die leise Stadt");
  await expect(mia.locator("#requestQuota")).toContainText("noch 4 von 5");
  await expect(mia.locator(".request").getByRole("button", { name: "Releases" })).toHaveCount(0);   // no right for that

  // the admin sees the badge, approves; without an indexer the request then waits in "searching"
  await page.reload();
  await expect(page.locator("#requestBadge")).toHaveText("1");
  await page.locator("nav.tabs").getByRole("link", { name: /Anfragen/ }).click();
  // admins always see everyone's requests – there is no switch that could hide a waiting approval
  await expect(page.locator("#requestScope")).toHaveCount(0);
  const req = page.locator(".request", { hasText: "Die leise Stadt" });
  await expect(req).toContainText("von Mia");
  await req.getByRole("button", { name: "Freigeben" }).click();
  await expect(req).toContainText("Wird gesucht");

  // interactive search: every release with its verdict (indexer answer simulated)
  await page.route("**/api/requests/*/releases", (r) => r.fulfill({ json: { query: "Beispiel Die leise Stadt", queries: [], errors: [], results: [
    { id: "a", title: "Bea.Beispiel-Die.leise.Stadt.German.M4B", size: 300 << 20, indexer: "X", format: "M4B", language: "de",
      verdict: { ok: true, score: 40, reason: null, notes: ["M4B", "Sprache passt"], kbps: 87 } },
    { id: "b", title: "Bea.Beispiel-Die.leise.Stadt.GEKUERZT", size: 90 << 20, indexer: "Y",
      verdict: { ok: false, score: 0, reason: "gekürzte Fassung", notes: [], kbps: 26 } }] } }));
  await req.getByRole("button", { name: "Releases" }).click();
  const rows = page.locator("#releasesRows tr");
  await expect(rows).toHaveCount(2);
  await expect(rows.first()).toContainText("Sprache passt");
  await expect(rows.nth(1)).toContainText("gekürzte Fassung");
  await expect(page.locator("#releasesNote")).toContainText("2 Releases, davon 1 passend");
  // sorted by size: the small one first, then back to "best first"
  await page.locator("#releasesSort").getByRole("button", { name: "Kleinste" }).click();
  await expect(rows.first()).toContainText("GEKUERZT");
  await page.locator("#releasesSort").getByRole("button", { name: "Beste" }).click();
  await expect(rows.first()).toContainText("Sprache passt");
  // the whole release name is readable (wrapped, not cut off)
  const name = rows.first().locator(".c-title span").first();
  expect(await name.evaluate((n) => n.scrollWidth <= n.clientWidth + 1)).toBe(true);
  // Enter in the search field searches again – the window stays open
  let searches = 0;
  page.on("request", (q) => { if (q.url().endsWith("/releases")) searches++; });
  await page.locator("#releasesQuery").fill("Beispiel Stadt");
  await page.locator("#releasesQuery").press("Enter");
  await expect.poll(() => searches).toBe(1);
  await expect(page.locator("#releasesDialog")).toBeVisible();
  await page.locator("#releasesDialog button[value=cancel]").click();

  // Mia sees the new state – and can't see other people's requests
  await mia.reload();
  await expect(mia.locator(".request")).toContainText("Wird gesucht");
  // her statistics: herself, everyone together without names, her own requests – not the admin's page of accounts
  await mia.locator("#statsBtn").click();
  await expect(mia.locator("#statsTilesHead")).toHaveText("Du");
  await expect(mia.locator("#statsTotalBox")).toBeVisible();
  await expect(mia.locator("#statsAccounts")).toBeHidden();
  await expect(mia.locator("#statsRequests")).toContainText("Die leise Stadt");
  expect((await mia.request.get("/api/stats")).ok()).toBe(true);
  expect(JSON.stringify(await (await mia.request.get("/api/stats")).json())).not.toContain("admin");
  expect((await mia.request.get("/api/requests?scope=all")).status()).toBe(200);
  // a 502 is the cover cache failing to reach the made-up cover address of this offline test – the card falls back to a stand-in tile
  // downloads switched off again: the request is a wish – no release search for it
  expect((await page.request.put("/api/sources", { headers: OWN, data: { on: false, indexers: [], sab: {} } })).status()).toBe(200);
  await mia.reload();
  await expect(mia.locator(".request")).toContainText("Gewünscht");
  await page.reload();
  await expect(req).toContainText("Gewünscht");
  await expect(req.getByRole("button", { name: "Releases" })).toHaveCount(0);
  expect(admin.concat(miaErrors).filter((e) => !/40[34]|status of 502/.test(e))).toEqual([]);
  await mia.close();
});

test("Einladung per Link: Admin erstellt, Eingeladene wählt Name und Passwort", async ({ page, browser }) => {
  const errors = await open(page);
  // without a public address there are no links – here the test server is that address
  await page.goto("/settings/users");
  await expect(page.locator("#invitePublic")).toBeVisible();
  await expect(page.locator("#inviteCreate")).toBeDisabled();
  await page.goto("/settings/general");
  await page.locator("#settingsForm input[name=public_url]").fill(new URL(page.url()).origin);
  await page.locator("#settingsForm button[type=submit]").click();
  await expect(page.locator("#toast")).toContainText("gespeichert");
  await page.goto("/settings/users");
  await expect(page.locator("#invitePublic")).toBeHidden();
  await page.locator("#inviteNote").fill("Oma");
  await page.locator("#invitePerms input[data-perm=auto_approve]").check();       // Oma's wishes go straight off
  await page.locator("#inviteCreate").click();
  const row = page.locator("#inviteList li", { hasText: "Oma" });
  await expect(row).toContainText("Offen");
  await expect(row).toContainText("Startrechte: ohne Freigabe");
  const link = await row.locator("input").inputValue();
  expect(link).toMatch(/\/invite\/[A-Za-z0-9_-]{30,}$/);
  expect(errors).toEqual([]);

  const ctx = await browser.newContext();
  const oma = await ctx.newPage();
  const omaErrors = watchErrors(oma);
  await oma.goto(link);
  const form = oma.locator("#inviteForm");
  await expect(form).toBeVisible();
  await expect(oma.locator("#loginForm")).toBeHidden();
  await form.getByLabel("Dein Name").fill("Oma");
  // too weak: the checklist says what is missing, the server refuses it as well
  await form.getByLabel("Passwort", { exact: false }).first().fill("Pudding2024!");
  await expect(form.locator(".pw-rules")).toContainText("nicht nur ein Wort");
  await form.getByLabel("Passwort wiederholen").fill("Pudding2024!");
  await form.getByRole("button", { name: "Konto anlegen" }).click();
  await expect(oma.locator("#loginError")).toContainText("Passwort zu schwach");
  await form.getByLabel("Passwort", { exact: false }).first().fill("Rote-Tasse-74!");
  await form.getByLabel("Passwort wiederholen").fill("Rote-Tasse-74!");
  await form.getByRole("button", { name: "Konto anlegen" }).click();
  await expect(oma).toHaveURL(/\/discover$/);                       // signed in, straight to Entdecken
  await expect(oma.locator("#accountName")).toHaveText("Oma");
  await expect(oma.locator("#welcome")).toBeVisible();
  expect(omaErrors.filter((e) => !e.includes("400"))).toEqual([]);   // the refused weak password answers 400
  // the link is used up now
  const again = await ctx.newPage();
  await again.context().clearCookies();
  await again.goto(link);
  await expect(again.locator("#loginError")).toContainText("gilt nicht");
  await expect(again.locator("#inviteForm")).toBeHidden();
  await ctx.close();
  await page.reload();
  await expect(row).toContainText("Benutzt");
  await expect(row).toContainText("angemeldet: Oma");
  // the members list says where Oma came from, and that she was here just now – not "never"
  const member = page.locator("#userRows tr", { hasText: "Oma" });
  await expect(member).toContainText("Über Einladung „Oma“");
  await expect(member).not.toContainText("Noch nie");
  await expect(page.locator("#inviteUses option")).toHaveCount(22);                   // 1 … 20, 30, unbegrenzt
  // the second-factor rule has its page with the other sign-in settings – not a field of the settings form
  await page.goto("/settings/security");
  await expect(page.locator("#adminTotpRequired")).toBeVisible();
  await expect(page.locator("#settingsForm [name=admin_totp_required]")).toHaveCount(0);
  await expect(page.locator("#blockedList")).toContainText("Gerade ist keine Adresse gesperrt.");
});

test("Anmeldung über einen Anbieter: Knopf, Fehler, nur über den Anbieter, eigener Zweitfaktor danach", async ({ page }) => {
  const errors = watchErrors(page);
  let only = false;
  await page.route("**/api/auth/status", (r) => r.fulfill({ json: { setup: false, setup_code: false, user: null, sso: { name: "Authelia", only } } }));
  await page.goto("/login?next=/requests");
  await expect(page.locator("#ssoBtn")).toHaveText("Anmelden mit Authelia");
  await expect(page.locator("#ssoBtn")).toHaveAttribute("href", "/api/auth/sso/start?next=%2Frequests");
  await expect(page.locator("#loginForm")).toBeVisible();                             // the password still works
  // back from the provider with a reason: a sentence of our own, never text from the address
  await page.goto("/login?sso_error=nouser");
  await expect(page.locator("#loginError")).toContainText("noch kein Hörwerk-Konto");
  await page.goto("/login?sso_error=<b>evil</b>");
  await expect(page.locator("#loginError")).toContainText("hat nicht geklappt");
  await expect(page.locator("#loginError b")).toHaveCount(0);
  // only through the provider: the password form waits behind a link (the admins' way in)
  only = true;
  await page.goto("/login");
  await expect(page.locator("#loginForm")).toBeHidden();
  await page.locator("#ssoPassword").click();
  await expect(page.locator("#loginForm")).toBeVisible();
  // the provider saw only a password, the account has its own second factor: the code is asked here
  let sent: unknown = null;
  await page.route("**/api/auth/login/totp", (r) => { sent = r.request().postDataJSON(); return r.fulfill({ status: 401, json: { error: "Code falsch" } }); });
  await page.goto("about:blank");                                                      // a fresh page, as after the redirect
  await page.goto("/login#sso_totp=TICKET123&next=%2Frequests");
  await expect(page.locator("#totpForm")).toBeVisible();
  await expect(page.locator("#ssoBox")).toBeHidden();
  expect(new URL(page.url()).hash).toBe("");                                          // the ticket leaves the address bar
  await page.locator("#totpForm input[name=code]").fill("123456");
  await page.locator("#totpForm button[type=submit]").click();
  await expect.poll(() => sent).toEqual({ ticket: "TICKET123", code: "123456" });
  expect(errors.filter((e) => !e.includes("401"))).toEqual([]);
});

test("Anmeldung über einen Anbieter: einrichten unter Anmeldung & Sicherheit, verbinden unter Konto", async ({ page }) => {
  const errors = await open(page);
  let saved: Record<string, unknown> = {};
  let refuse = true;
  const config = { issuer: "", client_id: "", secret_set: false, name: "", create: false, admin_group: "", allowed_group: "",
    match_name: false, only: false, off: false, configured: false, redirect_uri: "https://hoerwerk.example.de/api/auth/sso/callback", linked: 0 };
  await page.route("**/api/sso", (r) => {
    if (r.request().method() === "PUT") {
      if (refuse) { refuse = false; return r.fulfill({ status: 400, json: { error: "Anbieter nicht nutzbar: Zeitüberschreitung", field: "issuer" } }); }
      saved = r.request().postDataJSON();
      Object.assign(config, saved, { configured: true, secret_set: true, linked: 1 });
    }
    return r.fulfill({ json: config });
  });
  const looked: string[] = [];
  await page.route("**/api/sso/check", (r) => {
    looked.push(r.request().postDataJSON().issuer);
    return r.fulfill({ json: { issuer: "https://auth.example.de", product: "Authelia", client_id: "" } });
  });
  await page.goto("/settings/security");
  await expect(page.locator("#ssoRedirect")).toHaveText("https://hoerwerk.example.de/api/auth/sso/callback");
  await expect(page.locator("#ssoState")).toHaveText("Nicht eingerichtet");
  await expect(page.locator("#ssoOff")).toBeHidden();
  // nothing entered: the issuer is asked for at its field – nothing is sent, nothing called "saved"
  await page.locator("#ssoSave").click();
  await expect(page.locator("#ssoIssuer")).toHaveAttribute("aria-invalid", "true");
  await expect(page.locator("#ssoIssuer-problem")).toContainText("Bitte den Aussteller angeben");
  await expect(page.locator("#ssoIssuer")).toBeFocused();
  // the issuer is looked up once it is left: the pasted address tidied, the button named after the product
  await page.locator("#ssoIssuer").fill("auth.example.de/.well-known/openid-configuration");
  await expect(page.locator("#ssoIssuer-problem")).toHaveCount(0);                   // typing clears the mark
  await page.locator("#ssoSecret").focus();
  await expect(page.locator("#ssoCheck")).toHaveText("Authelia antwortet – Anmeldeseite und Schlüssel sind erreichbar.");
  await expect(page.locator("#ssoIssuer")).toHaveValue("https://auth.example.de");
  await expect(page.locator("#ssoName")).toHaveValue("Authelia");
  expect(looked).toEqual(["auth.example.de/.well-known/openid-configuration"]);
  // the client ID missing: said at that field, everything typed so far stays
  await page.locator("#ssoSecret").fill("geheim");
  await page.locator("#ssoSave").click();
  await expect(page.locator("#ssoClientId-problem")).toHaveText("Bitte die Client-ID angeben");
  await expect(page.locator("#ssoIssuer")).toHaveValue("https://auth.example.de");
  await expect(page.locator("#ssoSecret")).toHaveValue("geheim");
  await page.locator("#ssoClientId").fill("hoerwerk");
  await page.locator("#ssoAdminGroup").fill("admins");
  await page.locator("#ssoCreate").check();
  // the provider not answering when saving: the answer at the issuer, the fields as they were
  await page.locator("#ssoSave").click();
  await expect(page.locator("#ssoIssuer-problem")).toHaveText("Anbieter nicht nutzbar: Zeitüberschreitung");
  await expect(page.locator("#ssoClientId")).toHaveValue("hoerwerk");
  await expect(page.locator("#ssoSecret")).toHaveValue("geheim");
  await expect(page.locator("#ssoState")).toHaveText("Nicht eingerichtet");
  await page.locator("#ssoSave").click();
  await expect.poll(() => saved).toMatchObject({ name: "Authelia", issuer: "https://auth.example.de", client_id: "hoerwerk",
    client_secret: "geheim", admin_group: "admins", create: true, match_name: false, only: false });
  await expect(page.locator("#toast")).toContainText("Gespeichert – die Anmeldung über Authelia ist eingerichtet");
  await expect(page.locator("#ssoState")).toHaveText("Eingerichtet · 1 Konto verbunden");
  await expect(page.locator("#ssoIssuer-problem")).toHaveCount(0);
  await expect(page.locator("#ssoSecret")).toHaveValue("");                           // the secret is not shown again
  await expect(page.locator("#ssoOff")).toBeVisible();
  await expect(page.locator("#ssoForget")).toBeHidden();                              // deleting is for after switching off
  // Konto: link once, then the button on the login page is enough
  let linked = false;
  await page.route("**/api/auth/me", async (r) => {
    const json = await (await r.fetch()).json();
    return r.fulfill({ json: { ...json, sso: { name: "Authelia", linked, made: false } } });
  });
  await page.route("**/api/auth/sso/link", (r) => { linked = true; return r.fulfill({ json: { url: "/account?sso=linked" } }); });
  await page.goto("/account");
  await page.getByRole("button", { name: "Mit Authelia verbinden" }).click();
  await expect(page.locator("#toast")).toContainText("Mit Authelia verbunden");
  await expect(page.locator("#ssoAccountBox")).toContainText("Verbunden – du kannst dich mit Authelia anmelden.");
  await expect(page).toHaveURL(/\/account$/);                                        // the note leaves the address bar
  expect(errors.filter((e) => !e.includes("400"))).toEqual([]);                      // the refused save answers 400
});

test("Zweitfaktor: einrichten, dann Anmeldung nur mit Code", async ({ page, browser }) => {
  const errors = await open(page);
  expect((await page.request.post("/api/users", { headers: OWN, data: { name: "Ole", password: "Blaue-Tasse-73" } })).status()).toBe(200);
  const ole = await browser.newPage();
  await open(ole, { name: "ole", password: "Blaue-Tasse-73" });
  await ole.locator("#accountBtn").click();
  await ole.locator("#totpBox").getByRole("button", { name: "Einrichten" }).click();
  const secret = (await ole.locator("code.secret").innerText()).replace(/\s/g, "");
  // the link opens the authenticator app (otpauth://), with the same secret
  await expect(ole.locator("#totpBox a", { hasText: "In der App öffnen" })).toHaveAttribute("href", new RegExp(`^otpauth://totp/.*secret=${secret}`));
  await ole.locator("#totpBox input.code").fill(totp(secret));
  await ole.locator("#totpBox").getByRole("button", { name: "Bestätigen" }).click();
  await expect(ole.locator("#totpBox")).toContainText("Aktiv");
  await ole.locator("#logoutBtn").click();
  await expect(ole).toHaveURL(/\/login$/);
  const form = ole.locator("#loginForm");
  await form.getByLabel("Name").fill("ole");
  await form.getByLabel("Passwort").fill("Blaue-Tasse-73");
  await form.getByRole("button", { name: "Anmelden" }).click();
  const code = ole.locator("#totpForm");
  await expect(code).toBeVisible();
  await code.getByLabel("Code").fill("000000");
  await code.getByRole("button", { name: "Bestätigen" }).click();
  await expect(ole.locator("#loginError")).toHaveText("Code falsch");
  await code.getByLabel("Code").fill(totp(secret, 1));          // the next code (the current one was used)
  await code.getByRole("button", { name: "Bestätigen" }).click();
  await expect(ole).toHaveURL(/\/discover$/);                   // signed in: the start page ("/" leads there)
  await expect(ole.locator("#accountName")).toHaveText("Ole");
  expect(errors).toEqual([]);
  await ole.close();
});

test("Hochladen: CD-Hörbuch als Ordner hochladen, landet als M4B in der Bibliothek", async ({ page }) => {
  const errors = await open(page);
  const dir = join(ROOT, "upload-src", "Clara Clever - Die Funkenstadt");
  const tags = { album: "Die Funkenstadt", artist: "Clara Clever" };
  tone(join(dir, "CD1", "01 Anfang.mp3"), 1.0, tags);
  tone(join(dir, "CD2", "01 Ende.mp3"), 1.0, tags);
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#uploadBtn").click();
  await page.locator("#uploadFolder").setInputFiles(dir);
  await expect(page.locator("#uploadList")).toContainText("Clara Clever - Die Funkenstadt");
  await expect(page.locator("#uploadList")).toContainText("2 Dateien");
  await page.locator("#uploadGo").click();
  await expect(page.locator("#uploadDialog")).not.toBeVisible();
  // no waiting for "settled" files: the inbox takes the upload at once and files it
  await expect.poll(() => existsSync(join(ROOT, "library", "Clara Clever", "Die Funkenstadt", "Die Funkenstadt.m4b")),
    { timeout: 45_000, message: "M4B in der Bibliothek" }).toBe(true);
  expect(errors).toEqual([]);
});

test("Quellen nicht ladbar: Formular bleibt gesperrt, bis „Erneut laden“ klappt", async ({ page }) => {
  const errors = await open(page);
  let fail = true;
  await page.route("**/api/sources", async (r) => {
    if (fail && r.request().method() === "GET") await r.fulfill({ status: 500, json: { error: "kaputt" } });
    else await r.continue();
  });
  await page.goto("/settings/downloads");
  const form = page.locator("#sourcesForm");
  await expect(form.locator(".load-failed")).toBeVisible();
  await expect(form.locator("button[type=submit]")).toBeDisabled();       // empty defaults cannot be saved over the real values
  fail = false;
  await form.getByRole("button", { name: "Erneut laden" }).click();
  await expect(form.locator(".load-failed")).toHaveCount(0);
  await expect(form.locator("button[type=submit]")).toBeEnabled();
  expect(errors.filter((e) => !/500|kaputt/.test(e))).toEqual([]);
});

test("Hochladen: Abbrechen wirkt auch, solange die Sitzung erst angelegt wird (und per Escape)", async ({ page }) => {
  const errors = await open(page);
  const dir = join(ROOT, "upload-src", "Abbruch Test");
  tone(join(dir, "01 Anfang.mp3"), 1.0, { album: "Abbruch Test", artist: "Nobody" });
  let sent = 0;
  await page.route("**/api/upload/*", (r) => { if (r.request().method() === "PUT") sent++; return r.continue(); });
  await page.route("**/api/upload", async (r) => {                       // the session is created slowly
    if (r.request().method() !== "POST") return r.continue();
    await new Promise((res) => setTimeout(res, 1500));
    return r.continue();
  });
  await page.locator("nav.tabs").getByRole("link", { name: /Hörbücher/ }).click();
  await page.locator("#uploadBtn").click();
  await page.locator("#uploadFolder").setInputFiles(dir);
  await page.locator("#uploadGo").click();
  await page.keyboard.press("Escape");                                    // cancel, not just close
  await expect(page.locator("#uploadDialog")).toBeVisible();
  await expect(page.locator("#uploadNote")).toContainText(/abgebrochen/i, { timeout: 8000 });
  expect(sent).toBe(0);                                                   // nothing was sent after the cancel
  await expect(page.locator("#uploadGo")).toBeEnabled();
  expect(errors.filter((e) => !/abgebrochen|500/i.test(e))).toEqual([]);
});

test("App auf dem Home-Bildschirm: Manifest und Symbole ohne Anmeldung, sonst nichts", async ({ request }) => {
  const manifest = await request.get("/manifest.webmanifest");
  expect(manifest.status()).toBe(200);
  expect(manifest.headers()["content-type"]).toContain("manifest+json");
  const m = await manifest.json();
  expect(m.name).toBe("Hörwerk");
  expect(m.display).toBe("standalone");
  for (const icon of [...m.icons.map((i: { src: string }) => i.src), "/apple-touch-icon.png"]) {
    const r = await request.get(icon);
    expect(r.status(), icon).toBe(200);
    expect(r.headers()["content-type"]).toBe("image/png");
  }
  expect((await request.get("/api/settings")).status()).toBe(401);                 // the data stays behind the sign-in
  expect((await request.get("/books", { maxRedirects: 0 })).status()).toBe(303);   // so does every page
});

test("Handy: Tab-Leiste unten, Mehr führt zu Statistik, Konto und Abmelden", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const errors = await open(page);
  const tabs = page.locator("nav.tabs");
  expect(await tabs.evaluate((e) => getComputedStyle(e).position)).toBe("fixed");
  expect((await tabs.boundingBox())!.y).toBeGreaterThan(700);                       // at the bottom, where the thumb is
  await tabs.getByRole("link", { name: "Mehr" }).click();
  await expect(page).toHaveURL(/\/more$/);
  const menu = page.locator("#viewMore");
  await expect(menu.getByRole("link", { name: /Protokoll/ })).toBeVisible();
  await expect(menu.getByRole("link", { name: /Einstellungen/ })).toBeVisible();
  await expect(menu.getByRole("button", { name: "Abmelden" })).toBeVisible();
  await menu.getByRole("link", { name: /Statistik/ }).click();
  await expect(page).toHaveURL(/\/stats$/);
  await expect(tabs.getByRole("link", { name: "Mehr" })).toHaveAttribute("aria-current", "page");   // still "behind Mehr"
  expect(errors).toEqual([]);
});

test("Protokoll: Zeitraum wählbar, die letzte Stunde ist voreingestellt", async ({ page }) => {
  const errors = await open(page);
  await page.goto("/settings/logs");
  const win = page.locator("#logWindow");
  await expect(win.getByRole("button", { name: "60 Min." })).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator("#logView .log-line").first()).toBeVisible();           // what happened in the last hour
  await win.getByRole("button", { name: "15 Min." }).click();
  await expect(win.getByRole("button", { name: "15 Min." })).toHaveAttribute("aria-pressed", "true");
  await win.getByRole("button", { name: "Alles" }).click();
  await expect(win.getByRole("button", { name: "Alles" })).toHaveAttribute("aria-pressed", "true");
  await page.reload();
  await expect(win.getByRole("button", { name: "Alles" })).toHaveAttribute("aria-pressed", "true");   // remembered
  expect(errors).toEqual([]);
});

const detailBook = (asin: string, title: string) => ({ asin, title, authors: ["Anna Autorin"], narrators: ["Sven Sprecher"], rating: 4.5, ratings: 80,
  source: "audible", runtime_min: 300, release_date: "2020-01-01", language: "german", genres: ["Krimi"], cover_url: null });

async function mockDetail(page: Page): Promise<void> {
  const items = [detailBook("B0DETAIL01", "Das erste Hörbuch"), detailBook("B0DETAIL02", "Das zweite Hörbuch")];
  await page.route("**/api/discover?*", (r) => r.fulfill({ json: { items, updated: 1_700_000_000, error: null, running: false, personal: true, linked: true } }));
  await page.route("**/api/book/detail?*", (r) => {
    const asin = new URL(r.request().url()).searchParams.get("asin");
    const b = items.find((x) => x.asin === asin)!;
    r.fulfill({ json: { book: { ...b, description: `Beschreibung von ${b.title}` }, similar: items.filter((x) => x.asin !== asin), region: "de" } });
  });
}

test("Entdecken am Mac: Detailspalte mit Beschreibung und „Ähnlich wie“ – ein ähnliches Hörbuch öffnet sich dort", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await mockDetail(page);
  const errors = await open(page);
  await page.locator("nav.tabs").getByRole("link", { name: "Entdecken" }).click();
  const col = page.locator("#bookDetail");
  await expect(col.locator(".detail-title")).toHaveText("Das erste Hörbuch");                  // wide: the first one is shown at once
  await expect(col.locator(".detail-blurb")).toHaveText("Beschreibung von Das erste Hörbuch");
  await expect(col.locator(".detail-similar")).toContainText("Ähnlich wie „Das erste Hörbuch“");
  await col.locator(".sim", { hasText: "Das zweite Hörbuch" }).click();
  await expect(col.locator(".detail-title")).toHaveText("Das zweite Hörbuch");
  await col.getByRole("button", { name: /Zurück/ }).click();
  await expect(col.locator(".detail-title")).toHaveText("Das erste Hörbuch");
  await page.locator("nav.tabs").getByRole("link", { name: "Suchen" }).click();                   // the book belongs to the page it was opened on
  await expect(col).toBeHidden();
  expect(errors).toEqual([]);
});

test("Entdecken am Mac: ein anderer Reiter lässt das Buch des vorigen Reiters nicht in der Spalte stehen", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const foryou = [detailBook("B0FORYOU01", "Für dich Eins"), detailBook("B0FORYOU02", "Für dich Zwei")];
  const critics = [detailBook("B0CRIT0001", "Kritik Eins")];
  await page.route("**/api/discover?*", (r) => {
    const section = new URL(r.request().url()).searchParams.get("section");
    return r.fulfill({ json: { items: section === "critics" ? critics : foryou, updated: 1_700_000_000, error: null, running: false, personal: true, linked: true } });
  });
  await page.route("**/api/book/detail?*", (r) => {
    const asin = new URL(r.request().url()).searchParams.get("asin");
    const b = [...foryou, ...critics].find((x) => x.asin === asin)!;
    r.fulfill({ json: { book: { ...b, description: `Beschreibung von ${b.title}` }, similar: [], region: "de" } });
  });
  const errors = await open(page);
  await page.locator("nav.tabs").getByRole("link", { name: "Entdecken" }).click();
  const col = page.locator("#bookDetail");
  await expect(col.locator(".detail-title")).toHaveText("Für dich Eins");                      // wide: the first of "Für dich"
  await page.locator("#discoverSections").getByRole("tab", { name: "Aus der Kritik" }).click();
  await expect(col.locator(".detail-title")).toHaveText("Kritik Eins");                        // not the book of the other list
  await expect(page.locator("#discoverList .selected")).toContainText("Kritik Eins");
  await page.locator("#discoverSections").getByRole("tab", { name: "Für dich" }).click();
  await expect(col.locator(".detail-title")).toHaveText("Für dich Eins");
  expect(errors).toEqual([]);
});

test("Entdecken auf dem Handy: Details als Blatt von unten, Escape schließt es", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await mockDetail(page);
  const errors = await open(page);
  await page.locator("nav.tabs").getByRole("link", { name: "Entdecken" }).click();
  const sheet = page.locator("#bookDetail");
  await expect(page.locator(".suggestion")).toHaveCount(2);
  await expect(sheet).toBeHidden();                                                                // narrow: nothing opens by itself
  await page.locator(".suggestion .s-title", { hasText: "Das zweite Hörbuch" }).click();
  await expect(sheet.locator(".detail-title")).toHaveText("Das zweite Hörbuch");
  expect(await sheet.evaluate((e) => getComputedStyle(e).position)).toBe("fixed");
  await expect(sheet.locator(".detail-blurb")).toHaveText("Beschreibung von Das zweite Hörbuch");
  await page.keyboard.press("Escape");
  await expect(sheet).toBeHidden();
  expect(errors).toEqual([]);
});

test("Handy: das Detail-Blatt ist bis unten in der Farbe des Hörbuchs, auch beim Scrollen", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const item = { asin: "B0TEST0001", title: "Hier geht's lang!", authors: ["Elke Heidenreich"], narrators: ["Elke Heidenreich"], rating: 4.9, ratings: 266,
    runtime_min: 198, release_date: "2021-01-01", cover_url: null, source: "audible", genres: ["Biografien & Erinnerungen"] };
  await page.route("**/api/discover/genres", (r) => r.fulfill({ json: { genres: [] } }));     // no chip rows pushing the card under the tab bar
  await page.route("**/api/discover?*", (r) => r.fulfill({ json: { items: [item], updated: 1, error: null, running: false } }));
  await page.route("**/api/book/detail?*", (r) => r.fulfill({ json: { book: { ...item, description: "Eine lebenslange Liebesgeschichte. ".repeat(8) },
    similar: [1, 2, 3, 4].map((n) => ({ ...item, asin: `B0SIM0000${n}`, title: `Ähnlich ${n}` })), region: "de" } }));
  const errors = await open(page);
  await page.locator("nav.tabs").getByRole("link", { name: "Entdecken" }).click();
  await expect(page.locator(".suggestion")).toHaveCount(1);
  await page.locator(".suggestion .s-title").click();
  const sheet = page.locator("#bookDetail");
  await expect(sheet.locator(".detail-similar")).toBeVisible();
  const [scroll, inner] = await sheet.evaluate((s) => [s.scrollHeight, s.querySelector(".detail-inner")!.getBoundingClientRect().height]);
  expect(inner).toBeGreaterThanOrEqual(scroll - 1);                        // the tinted box is not cut off at the sheet's height
  expect(errors).toEqual([]);
});

test("Detailspalte: ein Wechsel auf eine andere Seite schließt sie, am Mac bleiben Menü und Spalte beim Scrollen stehen", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 700 });
  const items = Array.from({ length: 12 }, (_, i) => ({ asin: `B0TEST00${String(i).padStart(2, "0")}`, title: `Hörbuch ${i}`, authors: ["Anna Autorin"],
    rating: 4, ratings: 10, runtime_min: 100, cover_url: null, source: "review", review: { source: "Perlentaucher", link: "https://example.org", date: "" } }));
  await page.route("**/api/discover/genres", (r) => r.fulfill({ json: { genres: [] } }));
  await page.route("**/api/discover?*", (r) => r.fulfill({ json: { items, updated: 1, error: null, running: false } }));
  await mockAnyDetail(page);
  const errors = await open(page);
  await page.locator("nav.tabs").getByRole("link", { name: "Entdecken" }).click();
  const col = page.locator("#bookDetail");
  await expect(col).toBeVisible();                                                   // wide: the first one opens by itself
  await expect(page.locator(".suggestion").first()).not.toContainText("via review");
  await page.mouse.wheel(0, 2000);
  await expect.poll(() => page.evaluate(() => window.scrollY)).toBeGreaterThan(300);
  for (const sel of ["#bookDetail", ".topbar"]) {
    // still at the top of the window (less than a pixel off: the page height need not be a whole number of pixels)
    expect(Math.abs(await page.locator(sel).evaluate((e) => e.getBoundingClientRect().top)), sel).toBeLessThan(1);
  }
  await page.locator("nav.tabs").getByRole("link", { name: "Suchen" }).click();
  await expect(col).toBeHidden();
  expect(errors).toEqual([]);
});

test("Neue Version auf dem Server: ein offener Tab bietet einmal das Neuladen an", async ({ page }) => {
  const errors = await open(page);
  await expect(page.locator("#updateBar")).toHaveCount(0);                          // same version: nothing
  await page.route("**/api/health", (r) => r.fulfill({ json: { ok: true, version: "99.0.0" } }));
  await page.evaluate(() => { versionChecked = 0; document.dispatchEvent(new CustomEvent("livechange", { detail: true })); });
  const bar = page.locator("#updateBar");
  await expect(bar).toContainText("Hörwerk wurde aktualisiert (99.0.0).");
  await bar.getByRole("button", { name: "Schließen" }).click();
  await expect(bar).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("Statistik: Hörer ohne Hörwerk-Konto zählen mit, Audiobookshelf und Plex lassen sich zusammenführen", async ({ page }) => {
  const months = Array.from({ length: 12 }, (_, i) => `2026-${String(i + 1).padStart(2, "0")}`);
  const blank = { requests: 0, books: 0, available: 0, open: 0, declined: 0, failed: 0, series: 0, minutes: 0, minutes_available: 0, bytes: 0,
    english: 0, wait_median: null, last: null, top_genres: [], genres: [] };
  const listen = (sec: number) => ({ seconds: sec, books: 2, finished: 1, last: 1_700_000_000, linked: [], errors: [], genres: [{ name: "Krimis & Thriller", books: 2 }] });
  await page.route(/\/api\/stats(\?|$)/, (r) => r.fulfill({ json: { scope: "all", period: "365", since: null,
    users: [{ ...blank, id: 1, name: "admin", role: "admin", listen: null }, { ...blank, id: 2, name: "Bob", role: "user", books: 1, minutes: 60, listen: null },
      { ...blank, id: null, name: "Oma", role: "listener", listen: listen(36000), listener: { key: "abs:o", person: null, abs: true, plex: false } }],
    total: { ...blank, id: null, name: "", role: "user" }, months: months.map((m) => ({ month: m, books: 0, minutes: 0 })), library_books: 3,
    listen: { seconds: 36000, books: 2, finished: 1, linked: 0, listeners: 1 }, listen_months: months.map((m) => ({ month: m, seconds: 3600 })),
    listen_genres: [{ name: "Krimis & Thriller", books: 2 }] } }));
  let merged: unknown = null;
  await page.route("**/api/listening/accounts", (r) => r.fulfill({ json: { available: { abs: true, plex: true }, errors: [],
    abs: [{ id: "o", name: "oma" }], plex: [{ id: "9", name: "Oma Plex" }], users: [{ id: 1, name: "admin", links: { abs: null, plex: null } }], people: [] } }));
  await page.route("**/api/listening/people", (r) => { merged = r.request().postDataJSON(); return r.fulfill({ json: { people: [] } }); });
  const errors = await open(page);
  await page.goto("/stats");
  const oma = page.locator(".person", { hasText: "Oma" });
  await expect(oma).toContainText("Audiobookshelf");
  await expect(oma).toContainText("10 h");
  await expect(oma.locator('a[href^="/stats/"]')).toHaveCount(0);                    // no account page for a listener
  await expect(oma.getByRole("link", { name: "Zuordnen" })).toHaveAttribute("href", "/settings/users");   // but a way to assign them
  await expect(page.locator(".person", { hasText: "admin" })).toHaveCount(0);       // nothing asked, nothing heard: no card
  await expect(page.locator(".person", { hasText: "Bob" })).toHaveCount(1);
  await expect(page.locator("#statsGenresNote")).toHaveText("der gehörten Hörbücher");
  await page.locator("#statsMerge summary").click();
  await page.locator("#mergeAbs").selectOption("o");
  await page.locator("#mergePlex").selectOption("9");
  await page.locator("#mergeName").fill("Oma");
  await page.locator("#mergeGo").click();
  await expect.poll(() => merged).toEqual({ abs: "o", plex: "9", name: "Oma" });
  expect(errors).toEqual([]);
});

test("Werkbank: links was gerade läuft, auf dem Handy eine Leiste über den Tabs", async ({ page }) => {
  const req = (id: number, title: string, status: string, live: object) => ({ id, book: { title, authors: ["A"] }, status, created: 1, updated: 1, mine: true, live });
  let items = [req(1, "Afrika", "downloading", { kind: "download", state: "Downloading", progress: 0.42, mb: 1000, mbleft: 580 }),
    req(2, "Krabat", "processing", { kind: "import", state: "converting", progress: 0.71 })];
  await page.route("**/api/requests", (r) => r.fulfill({ json: { items, may_search: true } }));
  await page.setViewportSize({ width: 1440, height: 900 });
  const errors = await open(page);
  const bench = page.locator("#workbench");
  await expect(bench.locator(".wb-item")).toHaveCount(2);
  await expect(bench.locator(".wb-item").first()).toContainText("Afrika");
  await expect(bench.locator(".wb-item").first()).toContainText("Lädt · 42 %");
  await expect(bench.locator(".wb-item").nth(1)).toContainText("Wandelt in M4B um · 71 %");
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(bench).toBeVisible();
  await expect(bench.locator(".wb-plus")).toHaveText(" · +1");
  items = [];
  await page.evaluate(() => pollBench());
  await expect(bench).toBeHidden();                                                  // phone: nothing on the bench, no bar
  await page.setViewportSize({ width: 1440, height: 900 });
  await expect(bench).toContainText("Gerade nichts in Arbeit");
  expect(errors).toEqual([]);
});

test("Werkbank: ein Tipp auf den Eintrag springt zur Anfrage – auch zum Band in einer zugeklappten Reihe", async ({ page }) => {
  const group = { id: "g1", title: "Glaswald-Chroniken" };
  const req = (id: number, title: string, status: string, extra: object = {}) =>
    ({ id, book: { title, authors: ["A"], series_position: String(id) }, status, created: 1, updated: 1, mine: true, ...extra });
  const items = [
    ...Array.from({ length: 8 }, (_, i) => req(10 + i, `Gesucht ${i}`, "searching")),
    req(1, "Glaswald 1", "available", { group }), req(2, "Glaswald 2", "available", { group }),
    req(3, "Sonnenuntergang", "processing", { group, live: { kind: "import", state: "converting", progress: 0.3 } })];
  await page.route("**/api/requests", (r) => r.fulfill({ json: { items, may_search: true, pending: 0,
    quota: { limit: null, used: 0, left: null, period: "month" } } }));
  await page.setViewportSize({ width: 390, height: 844 });
  const errors = await open(page);
  await page.goto("/requests");
  await page.getByRole("button", { name: /^Verfügbar/ }).click();                    // a view the running volume is not in
  await page.locator("nav.tabs").getByRole("link", { name: "Entdecken" }).click();
  await page.locator("#workbench .wb-item", { hasText: "Sonnenuntergang" }).click();
  await expect(page).toHaveURL(/\/requests$/);
  await expect(page.locator("#requestFilter .chip.on")).toContainText("Offen");
  const card = page.locator("li.request-group", { hasText: "Glaswald-Chroniken" });
  await expect(card.locator("details.group-vols")).toHaveAttribute("open", "");       // the series unfolded …
  const vol = card.locator('.group-vol[data-req="3"]');
  await expect(vol).toHaveClass(/spotlight/);                                         // … at that volume, lit up
  await expect(vol).toBeInViewport();
  await page.evaluate(() => window.scrollTo(0, 0));                                    // already on the page: still goes there
  await expect(vol).not.toBeInViewport();
  await page.locator("#workbench .wb-item", { hasText: "Sonnenuntergang" }).click();
  await expect(vol).toBeInViewport();
  expect(errors).toEqual([]);
});

for (const [label, size] of [["Desktop", { width: 1440, height: 900 }], ["Handy", { width: 390, height: 844 }]] as const) {
  test(`Werkbank und Anfrage führen zur offenen Prüfung – ${label}`, async ({ page }) => {
    const req = { id: 7, book: { title: "Das Buch der Unruhe", authors: ["Fernando Pessoa"] }, status: "processing", created: 1, updated: 1, mine: true,
      history: [{ time: 1, text: "Wartet auf Prüfung durch einen Admin" }], live: { kind: "import", state: "review", progress: 0, job: "job7" } };
    const job = (id: string, name: string, extra: object = {}) => ({ id, source: `/inbox/${name}`, rel: name, name, origin: "inbox", status: "review",
      stage: "convert", message: "Kein sicherer Treffer", progress: 0, files: ["01.mp3"], duration: 3600, hints: {}, candidates: [], match: null,
      region: "de", dest: null, error: null, converted_info: {}, duplicate: null, ...extra });
    const jobs = [job("job7", "Das Buch der Unruhe 1", { hints: { request_id: 7, title: "Das Buch der Unruhe" } }),
      job("job8", "Selbst abgelegt"),
      ...Array.from({ length: 12 }, (_, i) => job(`d${i}`, `Fertiges ${i}`, { status: "done", message: "Abgelegt" }))];
    await page.route("**/api/requests", (r) => r.fulfill({ json: { items: [req], may_search: true, pending: 0,
      quota: { limit: null, used: 0, left: null, period: "month" } } }));
    await page.route(/\/api\/audiobooks(\?.*)?$/, (r) => r.fulfill({ json: { enabled: true, inbox: "/inbox", library: "/library", inbox_ok: true,
      library_ok: true, last_scan: 1, scan_note: "", waiting: [], jobs, review: 2 } }));
    await page.route("**/api/events*", (r) => r.abort());                            // no live updates over the mocked list
    await page.setViewportSize(size);
    const errors = watchErrors(page);
    expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
    const bench = page.locator("#workbench");
    const reviewCard = page.locator('#bookList .book[data-job="job7"]');
    const shownInReview = async (): Promise<void> => {
      await expect(page).toHaveURL(/\/books$/);
      await expect(page.locator("#bookFilter .chip.on")).toContainText("Zu prüfen");
      await expect(reviewCard).toBeInViewport();
      await expect(reviewCard).toHaveClass(/spotlight/);
    };
    // the entry on the bench: from each of these pages straight to the check of this book
    for (const path of ["/requests", "/discover", "/books"]) {
      await page.goto(path);
      const entry = bench.locator(".wb-item", { hasText: "Das Buch der Unruhe" });
      await expect(entry).toContainText("Wartet auf dich");
      await expect(entry).toHaveClass(/waiting/);
      await expect(entry.locator(".wb-bar")).toHaveCount(0);                          // nothing is running: no moving bar
      await entry.click();
      await shownInReview();
    }
    // a book put into the inbox by hand waits on the bench too
    await expect(bench.locator(".wb-item", { hasText: "Selbst abgelegt" })).toHaveCount(1);
    // the heading of the bench does what the first entry does (desktop – the phone's bar has no heading)
    if (size.width >= 780) {
      await page.goto("/requests");
      await bench.locator("#workbenchHead").click();
      await shownInReview();
    }
    // the request's card: "Jetzt prüfen" instead of a release search that cannot load anything now
    await page.goto("/requests");
    const card = page.locator('li.request[data-req="7"]');
    await expect(card.getByRole("button", { name: "Releases" })).toHaveCount(0);
    await expect(card).not.toContainText("Wartet auf Prüfung durch einen Admin");     // said once, and not to the admin about the admin
    await card.getByRole("button", { name: "Jetzt prüfen" }).click();
    await shownInReview();
    expect(errors.filter((e) => !e.includes("ERR_FAILED"))).toEqual([]);
  });
}

test("Prüfkarte: was an einem Treffer nicht passt, steht oben – und „Übernehmen“ ist dann nicht hervorgehoben", async ({ page }) => {
  const cand = (title: string, runtime_min: number) => ({ id: "c1", asin: "B0UNRUHE01", title, authors: ["Fernando Pessoa"], region: "de",
    source: "audible", runtime_min, match: { score: 0.83 } });
  const job = (id: string, name: string, extra: object) => ({ id, source: `/inbox/${name}`, rel: name, name, origin: "inbox", status: "review",
    stage: "convert", progress: 0, files: ["01.mp3"], duration: 258 * 60, hints: {}, match: null, region: "de", dest: null, error: null,
    converted_info: {}, duplicate: null, ...extra });
  const jobs = [
    job("jobA", "Abweichend", { message: "Bitte prüfen: Laufzeit weicht 18 % ab (258 statt 313 min)",
      hints: { doubt: "Laufzeit weicht 18 % ab (258 statt 313 min)" }, candidates: [cand("Das Buch der Unruhe", 313)] }),
    job("jobB", "Kürzer als der Treffer", { message: "2 mögliche Treffer, keiner eindeutig", candidates: [cand("Lang", 313)] }),
    job("jobC", "Passt", { message: "2 mögliche Treffer, keiner eindeutig", candidates: [cand("Passend", 260)] }),
  ];
  await page.route(/\/api\/audiobooks(\?.*)?$/, (r) => r.fulfill({ json: { enabled: true, inbox: "/inbox", library: "/library", inbox_ok: true,
    library_ok: true, last_scan: 1, scan_note: "", waiting: [], jobs, review: 3 } }));
  await page.route("**/api/events*", (r) => r.abort());                            // no live updates over the mocked list
  const errors = watchErrors(page);
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
  await page.goto("/books");
  const card = (id: string) => page.locator(`#bookList .book[data-job="${id}"]`);
  const take = (id: string) => card(id).getByRole("button", { name: "Übernehmen" });
  await expect(card("jobA").locator(".book-msg")).toHaveText("Bitte prüfen: Laufzeit weicht 18 % ab (258 statt 313 min)");
  await expect(card("jobA").locator(".book-msg")).toHaveClass(/doubt/);
  await expect(take("jobA")).not.toHaveClass(/primary/);
  await expect(take("jobB")).not.toHaveClass(/primary/);                              // 18 % shorter, whatever the message says
  await expect(take("jobC")).toHaveClass(/primary/);
  await expect(card("jobC").locator(".book-msg")).not.toHaveClass(/doubt/);
  // the match rate: a bar with its number, on one line – on a phone too
  for (const size of [{ width: 1280, height: 800 }, { width: 390, height: 844 }]) {
    await page.setViewportSize(size);
    const gauge = card("jobA").locator(".cand .score").first();
    await expect.poll(() => gauge.evaluate((e) => getComputedStyle(e, "::before").width)).toBe("44px");
    expect((await gauge.boundingBox())!.height).toBeLessThan(24);
  }
  expect(errors.filter((e) => !e.includes("ERR_FAILED"))).toEqual([]);
});

test("Push-Nachricht antippen: genau dieses Buch, genau diese Anfrage – auch wenn erst die Anmeldung kommt", async ({ browser }) => {
  const ctx = await browser.newContext();
  const page = await ctx.newPage();
  const job = (id: string, name: string, status: string) => ({ id, source: `/inbox/${name}`, rel: name, name, origin: "inbox", status,
    stage: "convert", message: "", progress: 0, files: ["01.mp3"], duration: 3600, hints: {}, candidates: [], match: null, region: "de",
    dest: null, error: null, converted_info: {}, duplicate: null });
  const jobs = [job("aaaaaaaaaa", "Ein anderes", "review"), job("ab12cd34ef", "Das gemeinte", "review"), job("cccccccccc", "Kaputt", "failed")];
  const req = (id: number, status: string) => ({ id, book: { title: `Anfrage ${id}`, authors: ["A"] }, status, created: 1, updated: 1, mine: true, history: [] });
  await page.route(/\/api\/audiobooks(\?.*)?$/, (r) => r.fulfill({ json: { enabled: true, inbox: "/inbox", library: "/library", inbox_ok: true,
    library_ok: true, last_scan: 1, scan_note: "", waiting: [], jobs, review: 2 } }));
  await page.route("**/api/requests", (r) => r.fulfill({ json: { items: [req(6, "searching"), req(7, "available")], may_search: true, pending: 0,
    quota: { limit: null, used: 0, left: null, period: "month" } } }));
  await page.route("**/api/events*", (r) => r.abort());                            // no live updates over the mocked lists
  const errors = watchErrors(page);
  const card = (id: string) => page.locator(`#bookList .book[data-job="${id}"]`);
  // the phone is not signed in any more: the sign-in keeps what the message pointed at
  await page.goto("/books?job=ab12cd34ef");
  await expect(page).toHaveURL(/\/login\?next=/);
  await page.locator("#loginForm").getByLabel("Name").fill(ADMIN.name);
  await page.locator("#loginForm").getByLabel("Passwort").fill(ADMIN.password);
  await page.locator("#loginForm").getByRole("button", { name: "Anmelden" }).click();
  await expect(page).toHaveURL(/\/books$/);
  await expect(page.locator("#bookFilter .chip.on")).toContainText("Zu prüfen");
  await expect(card("ab12cd34ef")).toHaveClass(/spotlight/);
  await expect(card("aaaaaaaaaa")).not.toHaveClass(/spotlight/);
  // a live update right after it draws the list again: the book stays in the light
  await page.evaluate(() => renderBooks());
  await expect(card("ab12cd34ef")).toHaveClass(/spotlight/);
  // the tab used last does not matter
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  await page.goto("/books?job=cccccccccc");
  await expect(card("cccccccccc")).toHaveClass(/spotlight/);
  await page.goto("/requests?id=7");
  await expect(page).toHaveURL(/\/requests$/);
  await expect(page.locator('#requestList [data-req="7"]')).toHaveClass(/spotlight/);
  await page.evaluate(() => renderRequests());
  await expect(page.locator('#requestList [data-req="7"]')).toHaveClass(/spotlight/);
  // an old message: the page says that the book or the request is gone, instead of showing just anything
  await page.goto("/books?job=0123456789");
  await expect(page.locator(".toast-item")).toContainText("nicht mehr bei den Aufträgen");
  await page.goto("/requests?id=99");
  await expect(page.locator(".toast-item")).toContainText("Diese Anfrage gibt es nicht mehr");
  // nothing but the known details passes the sign-in
  await ctx.clearCookies();
  await page.goto("/login?next=" + encodeURIComponent("/books?job=<b>x</b>"));
  await page.locator("#loginForm").getByLabel("Name").fill(ADMIN.name);
  await page.locator("#loginForm").getByLabel("Passwort").fill(ADMIN.password);
  await page.locator("#loginForm").getByRole("button", { name: "Anmelden" }).click();
  await expect(page).toHaveURL(/\/books$/);
  // the browser notes the refused live connection – and, once, the answer that the old job is gone
  expect(errors.filter((e) => !e.includes("ERR_FAILED"))).toEqual([expect.stringContaining("404")]);
  await ctx.close();
});

test("Viele fertige Aufträge: seitenweise, „Fertig“ zählt alle, Treffer eines Fehlers erst beim Öffnen, Fortschritt ohne neue Liste", async ({ page }) => {
  const errors = await open(page);
  const id = (n: number) => String(n).padStart(10, "0");
  const job = (n: number, status: string, extra = {}) => ({ id: id(n), source: `/inbox/Buch ${n}`, rel: `Buch ${n}`, name: `Buch ${n}`, origin: "inbox",
    status, stage: "convert", message: "", progress: 0, file_count: 12, candidate_count: 1, duration: 3600, hints: {}, match: null, region: "de",
    dest: status === "done" ? `/library/A/Buch ${n}` : null, error: status === "failed" ? "Kaputt" : null, converted_info: {}, duplicate: null, updated: n, ...extra });
  let done = Array.from({ length: 80 }, (_, i) => job(80 - i, "done"));                        // Buch 80 was finished last
  const busy = [job(900, "converting", { message: "Konvertiere 12 Dateien …", progress: 0.1 }), job(901, "failed")];
  const asked: string[] = [];
  await page.route(/\/api\/audiobooks(\?.*)?$/, (r) => { asked.push("list"); return r.fulfill({ json: { enabled: true, inbox: "/inbox", library: "/library",
    inbox_ok: true, library_ok: true, last_scan: 1, scan_note: "", waiting: [], jobs: [...busy, ...done.slice(0, 25)], review: 0, done: done.length } }); });
  await page.route("**/api/audiobooks/finished?*", (r) => {
    const q = new URL(r.request().url()).searchParams;
    const from = done.findIndex((j) => j.id === q.get("after")) + 1;
    asked.push(`${q.get("after")}+${q.get("limit")}`);
    return r.fulfill({ json: { jobs: done.slice(from, from + Number(q.get("limit"))), done: done.length } });
  });
  await page.route(`**/api/audiobooks/${id(901)}`, (r) => { asked.push("901"); return r.fulfill({ json: { ...job(901, "failed"), log: ["10:00:00 Kaputt"], files: [],
    candidates: [{ id: "c1", asin: "B1", title: "Ein Treffer", authors: ["A"], narrators: [], match: { score: 0.5 }, runtime_min: 60, region: "de" }] } }); });
  await page.route(`**/api/audiobooks/${id(2)}`, (r) => r.fulfill({ json: { ...job(2, "done"), log: [], files: [], candidates: [] } }));
  await page.route(`**/api/audiobooks/${id(3)}`, (r) => r.request().method() === "DELETE"
    ? (done = done.filter((j) => j.id !== id(3)), r.fulfill({ json: { ok: true } })) : r.fulfill({ json: { ...job(3, "done"), log: [], files: [], candidates: [] } }));
  await page.route("**/api/events*", (r) => r.abort());                            // no live updates over the mocked lists
  const filter = (name: RegExp) => page.locator("#bookFilter").getByRole("button", { name });
  const cards = page.locator("#bookList .book");
  await page.goto("/books");
  await filter(/Aufträge/).click();
  await expect(filter(/Aufträge/)).toHaveText("Aufträge 2");                       // only what is open
  await expect(filter(/^Fertig/)).toContainText("80");
  await expect(cards).toHaveCount(27);
  await expect(page.locator("#bookList .lib-more")).toContainText("27 von 82");
  await page.locator("#bookList .lib-more button").click();
  await expect(cards).toHaveCount(77);
  await page.locator("#bookList .lib-more button").click();
  await expect(cards).toHaveCount(82);
  await expect(page.locator("#bookList .lib-more")).toHaveCount(0);
  await expect(cards.last()).toContainText("Buch 1");
  // one of the older ones goes: the number and the list follow
  await page.locator(`[data-job="${id(3)}"]`).getByRole("button", { name: "Aus Liste entfernen" }).click();
  await expect(cards).toHaveCount(81);
  await expect(filter(/^Fertig/)).toContainText("79");
  await expect(page.locator(`[data-job="${id(2)}"]`)).toHaveCount(1);
  // the hits of a failed job are fetched when it is opened, once
  await page.locator(`[data-job="${id(901)}"]`).getByRole("button", { name: "Details" }).click();
  await expect(page.locator(`[data-job="${id(901)}"] .cands li`)).toHaveCount(1);
  await expect(page.locator(`[data-job="${id(901)}"] .facts`)).toContainText("12");
  expect(asked.filter((x) => x === "901")).toHaveLength(1);
  // a link to a finished job far down the list finds it
  await page.goto(`/books?job=${id(2)}`);
  await expect(page.locator(`[data-job="${id(2)}"]`)).toHaveClass(/spotlight/);
  // progress moves the bar in place
  const running = page.locator(`[data-job="${id(900)}"]`);
  await page.evaluate(([job]) => { document.querySelector(`[data-job="${job}"]`)!.setAttribute("data-same", "1");
    (window as unknown as { showProgress: (p: unknown) => void }).showProgress({ jobs: [{ id: job, progress: 0.57, message: "Gleich fertig" }] }); }, [id(900)]);
  await expect(running.locator(".badge")).toHaveText("Konvertiert 57%");
  await expect(running.locator(".book-msg")).toHaveText("Gleich fertig");
  await expect(running.locator(".bar i")).toHaveAttribute("style", /57%/);
  await expect(running).toHaveAttribute("data-same", "1");
  expect(errors.filter((e) => !e.includes("ERR_FAILED"))).toEqual([]);
});

for (const [label, size] of [["Desktop", { width: 1440, height: 900 }], ["Handy", { width: 390, height: 844 }]] as const) {
  test(`Prüfkarte eines Downloads für eine Anfrage: nur „Falsches Release“ liegt offen, der Rest sagt seine Folge – ${label}`, async ({ page }) => {
    const job = (id: string, name: string, hints: object) => ({ id, source: `/inbox/${name}`, rel: name, name, origin: "inbox", status: "review",
      stage: "convert", message: "Kein sicherer Treffer", progress: 0, files: ["01.mp3"], duration: 3600, hints, candidates: [], match: null,
      region: "de", dest: null, error: null, converted_info: {}, duplicate: null });
    const jobs = [job("req", "Angefragt", { request_id: 7 }), job("own", "Selbst abgelegt", {})];
    const sent: string[] = [];
    await page.route(/\/api\/audiobooks(\?.*)?$/, (r) => r.fulfill({ json: { enabled: true, inbox: "/inbox", library: "/library", inbox_ok: true,
      library_ok: true, last_scan: 1, scan_note: "", waiting: [], jobs, review: 2 } }));
    await page.route(/\/api\/audiobooks\/\w+\/[a-z-]+$/, (r) => { sent.push(new URL(r.request().url()).pathname); return r.fulfill({ json: { ok: true } }); });
    await page.route("**/api/events*", (r) => r.abort());                            // no live updates over the mocked list
    await page.setViewportSize(size);
    const errors = watchErrors(page);
    expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
    await page.goto("/books");
    const card = (id: string) => page.locator(`#bookList .book[data-job="${id}"]`);
    const button = (id: string, name: string) => card(id).locator(".book-tools").getByRole("button", { name, exact: true });
    // a book put there by hand: as before
    for (const name of ["Abbrechen", "Aus Eingang löschen", "Ignorieren"]) await expect(button("own", name)).toBeVisible();
    // a download for a request: cancelling would block the release without saying so – there is no such button
    await expect(button("req", "Falsches Release")).toBeVisible();
    for (const name of ["Abbrechen", "Aus Eingang löschen", "Ignorieren"]) await expect(button("req", name)).toHaveCount(0);
    const more = card("req").getByRole("button", { name: "Weitere Aktionen" });
    await more.click();
    await card("req").getByRole("menuitem", { name: "Aus Eingang löschen" }).click();
    await expect(page.locator("#confirmText")).toContainText("sperrt dieses Release und sucht weiter");
    await page.locator("#confirmDialog").getByRole("button", { name: "Abbrechen" }).click();
    expect(sent).toEqual([]);
    await more.click();
    await card("req").getByRole("menuitem", { name: "Ignorieren" }).click();
    await expect(page.locator("#confirmText")).toContainText("sperrt dieses Release und sucht weiter");
    await page.locator("#confirmOk").click();
    await expect.poll(() => sent).toEqual(["/api/audiobooks/req/ignore"]);
    // the menu stays inside the window
    await more.click();
    const box = (await card("req").locator(".row-menu").boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(size.width);
    expect(errors.filter((e) => !e.includes("ERR_FAILED"))).toEqual([]);
  });
}

test("Löschen: Anfrage mit laufendem Download abbrechen, fertiges Hörbuch auch aus der Bibliothek, Fertige nur ausblenden", async ({ page }) => {
  const req = (id: number, title: string, status: string, live: object | null) => ({ id, book: { title, authors: ["A"] }, status, created: 1, updated: 1, mine: true, live });
  const deleted: string[] = [];
  await page.route("**/api/requests", (r) => r.fulfill({ json: { items: [
    req(1, "Afrika", "downloading", { kind: "download", state: "Downloading", progress: 0.4 }),
    req(2, "Krabat", "available", null)], may_search: true, sees_all: true, pending: 0, interval: 6,
    quota: { limit: null, used: 0, left: null, period: "month" } } }));
  await page.route(/\/api\/requests\/\d+/, (r) => { deleted.push(new URL(r.request().url()).pathname + new URL(r.request().url()).search); return r.fulfill({ json: { ok: true, deleted: 1 } }); });
  const errors = await open(page);
  await page.goto("/requests");
  const afrika = page.locator("li.request", { hasText: "Afrika" });
  await afrika.getByTitle("Abbrechen und löschen").click();
  await expect(page.locator("#confirmText")).toContainText("Download abbrechen und Anfrage löschen?");
  await page.locator("#confirmOk").click();
  await expect.poll(() => deleted).toContain("/api/requests/1");
  await page.getByRole("button", { name: /^Verfügbar/ }).click();                    // a book that arrived
  const krabat = page.locator("li.request", { hasText: "Krabat" });
  await krabat.getByTitle("Anfrage löschen").click();
  await page.locator("#confirmOk").click();                                           // delete the request …
  await expect(page.locator("#confirmText")).toContainText("Auch das Hörbuch „Krabat“ aus der Bibliothek löschen?");
  await page.locator("#confirmOk").click();                                           // … and the book
  await expect.poll(() => deleted).toContain("/api/requests/2?files=1");
  // "Fertige ausblenden" only hides: a second click shows them again
  await page.unroute("**/api/requests");
  await page.goto("/books");
  await page.locator("#bookFilter").getByRole("button", { name: /Aufträge/ }).click();
  const done = page.locator("#bookList .book.done");
  const before = await done.count();
  if (before) {
    await page.locator("#clearBooksBtn").click();
    await expect(done).toHaveCount(0);
    await expect(page.locator("#clearBooksBtn")).toHaveText("Fertige einblenden");
    await page.locator("#clearBooksBtn").click();
    await expect(done).toHaveCount(before);
  }
  expect(errors).toEqual([]);
});

test("Prüfen: ein anderes Buch als angefragt wird nicht einfach abgelegt – löschen und weitersuchen", async ({ page }) => {
  const job = { id: "job1", source: "/inbox/x", rel: "x", name: "Homer-De Odyssee op Koelsch-BEISPIEL", origin: "inbox", status: "review", stage: "convert",
    message: "1 mögliche Treffer, keiner eindeutig", progress: 0, files: ["01.mp3"], duration: 3600, hints: { request_id: 7 },
    candidates: [{ id: "c1", asin: "B0KOELSCH1", title: "De Odyssee op Kölsch", authors: ["Homer"], region: "de", source: "audible", match: { score: 0.9 } }],
    match: null, region: "de", dest: null, error: null, converted_info: {}, duplicate: null };
  await page.route(/\/api\/audiobooks(\?.*)?$/, (r) => r.fulfill({ json: { enabled: true, inbox: "/inbox", library: "/library", inbox_ok: true, library_ok: true,
    last_scan: 1, scan_note: "", waiting: [], jobs: [job], review: 1 } }));
  await page.route("**/api/events*", (r) => r.abort());                              // no live updates over the mocked list
  let chosen = 0, wrong = 0;
  await page.route("**/api/audiobooks/job1/choose", (r) => { chosen++; return r.fulfill({ status: 409, json: { error: "„De Odyssee op Kölsch“ ist nicht das angefragte Hörbuch „Odyssee“." } }); });
  await page.route("**/api/audiobooks/job1/wrong-release", (r) => { wrong++; return r.fulfill({ json: { ok: true } }); });
  const errors = watchErrors(page);
  const res = await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } });
  expect(res.status()).toBe(200);
  await page.goto("/books");
  await page.locator("#bookFilter").getByRole("button", { name: /Zu prüfen/ }).click();
  await page.locator("#bookList .book.review").getByRole("button", { name: "Übernehmen" }).click();
  await expect(page.locator("#confirmText")).toContainText("ist nicht das angefragte Hörbuch „Odyssee“");
  await page.locator("#confirmOk").click();
  await expect.poll(() => wrong).toBe(1);
  expect(chosen).toBe(1);
  expect(errors.filter((e) => !e.includes("409") && !e.includes("ERR_FAILED"))).toEqual([]);
});

test("Prüfen: das eigene Cover bleibt – abwählbar, und beim Eintragen eines ganz anderen Titels nicht mehr angehakt", async ({ page }) => {
  const job = { id: "job7", source: "/audiobooks/Klara Klang/Erste Fassung", rel: "Klara Klang/Erste Fassung", name: "Erste Fassung", origin: "library",
    status: "review", stage: "convert", message: "Zur Korrektur", progress: 0, files: ["a.m4b"], duration: 3600, hints: { title: "Erste Fassung" },
    candidates: [{ id: "c1", asin: null, title: "Erste Fassung", authors: ["Klara Klang"], region: "de", source: "dnb", match: { score: 0.7 } }],
    match: null, region: "de", dest: null, error: null, converted_info: {}, duplicate: null, cover: "/data/work/job7/local-cover.png" };
  await page.route(/\/api\/audiobooks(\?.*)?$/, (r) => r.fulfill({ json: { enabled: true, inbox: "/inbox", library: "/audiobooks", inbox_ok: true, library_ok: true,
    last_scan: 1, scan_note: "", waiting: [], jobs: [job], review: 1 } }));
  await page.route("**/api/events*", (r) => r.abort());
  const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==", "base64");
  let coverAsked = 0;
  await page.route("**/api/audiobooks/job7/cover", (r) => { coverAsked++; return r.fulfill({ body: png, contentType: "image/png" }); });
  const chosen: Record<string, unknown>[] = [];
  const manual: Record<string, unknown>[] = [];
  await page.route("**/api/audiobooks/job7/choose", (r) => { chosen.push(r.request().postDataJSON()); return r.fulfill({ json: job }); });
  await page.route("**/api/audiobooks/job7/manual", (r) => { manual.push(r.request().postDataJSON()); return r.fulfill({ json: job }); });
  const errors = watchErrors(page);
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
  await page.goto("/books");
  await page.locator("#bookFilter").getByRole("button", { name: /Zu prüfen/ }).click();
  const card = page.locator("#bookList .book.review");
  await expect(card.locator(".book-head img.thumb")).toHaveAttribute("src", "/api/audiobooks/job7/cover");   // the cover it came with
  const keep = card.locator("label.keep-cover input");
  await expect(keep).toBeChecked();                                                  // a book of the library keeps its cover
  // "Selbst eintragen": ticked – until the title becomes another book altogether
  await card.getByRole("button", { name: "Selbst eintragen …" }).click();
  await expect(page.locator("#manualKeepRow")).toBeVisible();
  await expect(page.locator("#manualKeepCover")).toBeChecked();
  await page.locator("#manualForm input[name=title]").fill("Zweite Fassung");
  await expect(page.locator("#manualKeepCover")).toBeChecked();
  await page.locator("#manualForm input[name=title]").fill("Ein ganz neues Buch");
  await expect(page.locator("#manualKeepCover")).not.toBeChecked();
  await page.locator("#manualForm input[name=title]").fill("Erste Fassung, neu");
  await page.locator("#manualForm button[value=save]").click();
  await expect.poll(() => manual.length).toBe(1);
  expect(manual[0].keep_cover).toBe(true);
  // unticked beside the choices: the pick brings its own cover
  await keep.uncheck();
  await card.getByRole("button", { name: "Übernehmen" }).click();
  await expect.poll(() => chosen.length).toBe(1);
  expect(chosen[0].keep_cover).toBe(false);
  expect(coverAsked).toBeGreaterThan(0);
  expect(errors.filter((e) => !e.includes("ERR_FAILED"))).toEqual([]);
});

test("Prüfen: alle Bücher ohne Zuordnung auf einmal neu erkennen – Duplikate und unpassende Anfragen zählen nicht mit", async ({ page }) => {
  const base = { source: "/inbox/x", rel: "x", origin: "inbox", status: "review", stage: "convert", message: "Bitte Treffer auswählen", progress: 0,
    files: ["01.mp3"], duration: 3600, hints: {}, candidates: [], match: null, region: "de", dest: null, error: null, converted_info: {}, duplicate: null };
  const jobs = [
    { ...base, id: "a", name: "Stenkelfeld 1" },
    { ...base, id: "b", name: "Stenkelfeld 2" },
    { ...base, id: "c", name: "Wahre Verbrechen 3" },
    { ...base, id: "d", name: "Doppelt", duplicate: { path: "X/Doppelt", why: "title", quality: {} } },
    { ...base, id: "e", name: "Andere Fassung", hints: { request_id: 1, request_conflict: "Die Länge passt nicht" } },
  ];
  await page.route(/\/api\/audiobooks(\?.*)?$/, (r) => r.fulfill({ json: { enabled: true, inbox: "/inbox", library: "/library", inbox_ok: true, library_ok: true,
    last_scan: 1, scan_note: "", waiting: [], jobs, review: jobs.length } }));
  await page.route("**/api/events*", (r) => r.abort());
  let calls = 0;
  await page.route("**/api/audiobooks/rematch", (r) => { calls++; return calls === 1 ? r.fulfill({ json: { count: 3 } })
    : r.fulfill({ status: 409, json: { error: "Die Neuerkennung läuft schon" } }); });
  const errors = watchErrors(page);
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
  await page.goto("/books");
  await page.locator("#bookFilter").getByRole("button", { name: /Zu prüfen/ }).click();
  const bar = page.locator("#bookList .uc-bar");
  await expect(bar).toContainText("3 Bücher ohne Zuordnung");
  await bar.getByRole("button", { name: "Alle neu erkennen" }).click();
  await expect(page.locator("#toast")).toContainText("3 Bücher werden neu erkannt");
  expect(calls).toBe(1);
  await page.locator("#bookList .uc-bar").getByRole("button", { name: "Alle neu erkennen" }).click();   // drawn afresh: usable again
  await expect(page.locator("#toast")).toContainText("Die Neuerkennung läuft schon");
  expect(errors.filter((e) => !e.includes("409") && !e.includes("ERR_FAILED"))).toEqual([]);
});

test("Fassungen: das Releases-Fenster zeigt die anderen Aufnahmen, ein unpassender Download fragt – verwerfen oder behalten", async ({ page }) => {
  await page.route("**/api/events*", (r) => r.abort());
  const request = { id: 9, book: { title: "Odyssee", authors: ["Homer"], narrators: ["Manfred Schradi"], release_date: "2013-05-01", runtime_min: 735 },
    status: "searching", created: 1, updated: 1, mine: true, live: null };
  await page.route("**/api/requests", (r) => r.fulfill({ json: { items: [request], may_search: true, sees_all: true, pending: 0, interval: 6,
    quota: { limit: null, used: 0, left: null } } }));
  await page.route("**/api/requests/9/releases", (r) => r.fulfill({ json: { query: "Homer Odyssee", queries: ["Homer Odyssee"], errors: [],
    editions: [{ title: "Odyssee", narrators: ["Christian Brückner"], year: 2009, runtime_min: 1014 }],
    results: [{ id: "r1", title: "Homer.-.Odyssee.DE.2009.ABook.MP3-Bsp", size: 1, indexer: "x",
      verdict: { ok: false, score: 0, reason: "Andere Fassung: 2009 erschien die von Christian Brückner (2009)", notes: [], kbps: null } }] } }));
  const job = { id: "job2", source: "/inbox/y", rel: "y", name: "Homer.-.Odyssee.DE.2009", origin: "inbox", status: "review", stage: "convert",
    message: "", progress: 0, files: ["01.mp3"], duration: 60840, hints: { request_id: 9, request_conflict: "Die Länge passt zur Fassung von Christian Brückner (2009), nicht zur angefragten" },
    candidates: [], match: null, region: "de", dest: null, error: null, converted_info: {}, duplicate: null };
  await page.route(/\/api\/audiobooks(\?.*)?$/, (r) => r.fulfill({ json: { enabled: true, inbox: "/inbox", library: "/library", inbox_ok: true, library_ok: true,
    last_scan: 1, scan_note: "", waiting: [], jobs: [job], review: 1 } }));
  let kept = 0;
  await page.route("**/api/audiobooks/job2/keep", (r) => { kept++; return r.fulfill({ json: job }); });
  const errors = watchErrors(page);
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
  await page.goto("/requests");
  await page.locator("li.request", { hasText: "Odyssee" }).getByRole("button", { name: "Releases" }).click();
  const box = page.locator("#releasesEditions");
  await expect(box).toContainText("2 Fassungen");
  await expect(box.locator("li.wanted")).toContainText("Manfred Schradi");
  await expect(box).toContainText("Christian Brückner");
  await expect(page.locator("#releasesRows")).toContainText("Andere Fassung");
  await page.keyboard.press("Escape");
  await page.goto("/books");
  await page.locator("#bookFilter").getByRole("button", { name: /Zu prüfen/ }).click();
  const conflict = page.locator("#bookList .conflict-box");
  await expect(conflict).toContainText("Passt nicht zur Anfrage: Die Länge passt zur Fassung von Christian Brückner");
  await conflict.getByRole("button", { name: /Behalten/ }).click();
  await expect.poll(() => kept).toBe(1);
  expect(errors.filter((e) => !e.includes("ERR_FAILED"))).toEqual([]);
});

test("Bibliothek: Live-Updates der Aufträge bauen die Liste nicht neu (kein Sprung nach oben beim Scrollen)", async ({ page }) => {
  const errors = await open(page);
  await page.goto("/books");
  await page.locator("#bookFilter .chip").first().click();                                  // Bibliothek
  await expect(page.locator(".lib-row").first()).toBeVisible();
  await page.evaluate(() => { document.querySelector(".lib-row")!.setAttribute("data-mark", "1"); });
  // a conversion's progress arrives: the jobs change, the library stays as it is
  await page.evaluate(() => { const d = JSON.parse(JSON.stringify(books.data)); d.scan_note = String(Math.random()); applyBooks(d); });
  await expect(page.locator(".lib-row[data-mark='1']")).toHaveCount(1);
  expect(errors).toEqual([]);
});

test("Robust: kaputter Einladungslink und unbekannte Adressen zeigen Seiten statt JSON, lange Suchbegriffe bringen den Server nicht zum Absturz", async ({ page, request }) => {
  await page.goto("/invite/abc");
  await expect(page.locator("body")).toContainText("Diese Einladung gilt nicht (mehr)");
  await page.goto("/gibt-es-nicht");
  await expect(page).toHaveURL(/\/login$/);                                         // the start (not signed in: the sign-in)
  const errors = await open(page);
  const res = await page.request.post("/api/search/books", { headers: OWN, data: { query: "a".repeat(5000) } });
  // results – or, as the tests run without internet, the catalog that cannot be reached, said in words
  expect([200, 502], await res.text()).toContain(res.status());
  if (res.status() === 502) expect((await res.json()).error).toMatch(/Verbindung abgelehnt|nicht erreichbar/);
  expect((await request.get("/api/health")).status()).toBe(200);                    // still there
  expect(errors).toEqual([]);
});

test("Hörbücher: Details aus der Bibliothek öffnen", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await mockAnyDetail(page);
  const errors = await open(page);
  await page.goto("/books");
  await page.locator("#bookFilter .chip").first().click();                                  // Bibliothek
  const row = page.locator(".lib-row", { hasText: "Altes Buch" });
  await expect(row).toBeVisible();
  await row.locator(".lib-open").click();
  const col = page.locator("#bookDetail");
  await expect(col.locator(".detail-title")).toHaveText("Altes Buch");
  await expect(col).toContainText("Max Muster");
  await expect(col).toContainText("In der Bibliothek");                                       // owned: no request button
  await expect(col.getByRole("button", { name: "Anfragen" })).toHaveCount(0);
  await page.locator("nav.tabs").getByRole("link", { name: "Anfragen" }).click();
  await expect(col).toBeHidden();
  expect(errors).toEqual([]);
});

test("Statistik: Genres als Band und gehörte Stunden je Monat", async ({ page }) => {
  const months = ["2026-01", "2026-02", "2026-03", "2026-04", "2026-05", "2026-06", "2026-07", "2026-08", "2026-09", "2026-10", "2026-11", "2026-12"];
  const user = { id: null, name: "", role: "user", requests: 3, books: 3, available: 2, open: 1, declined: 0, failed: 0, series: 0, minutes: 600,
    minutes_available: 400, bytes: 1e9, english: 0, wait_median: 3600, last: 1_700_000_000, top_genres: ["Krimi"], listen: null,
    genres: [{ name: "Krimi", books: 6 }, { name: "Klassiker", books: 3 }, { name: "Märchen", books: 1 }] };
  await page.route(/\/api\/stats(\?|$)/, (r) => r.fulfill({ json: { scope: "all", period: "365", since: null, users: [], total: user,
    months: months.map((m) => ({ month: m, books: 1, minutes: 60 })), library_books: 3, listen: { seconds: 36000, books: 4, finished: 2, linked: 1 },
    listen_months: months.map((m, i) => ({ month: m, seconds: i === 10 ? 25 * 3600 : 3600 })) } }));
  const errors = await open(page);
  await page.goto("/stats");
  await expect(page.locator("#statsGenres .genre-ribbon b")).toHaveCount(3);
  await expect(page.locator("#statsGenres .genre-legend")).toContainText("Krimi 60 %");
  await expect(page.locator("#statsListenChart .col")).toHaveCount(12);
  await expect(page.locator("#statsListenChart .peak")).toHaveText("25");                    // the month with most hours
  expect(errors).toEqual([]);
});
