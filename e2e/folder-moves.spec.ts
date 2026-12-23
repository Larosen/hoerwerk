import { expect, test, type Page } from "@playwright/test";

// The preview of the task "Ordner" and the moving in the background. Answers are simulated in the browser
// (page.route) – nothing moves on the server.

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };

const move = (path: string, conflict: { code: string; other: string } | null = null, target = `Neu/${path}`): object =>
  ({ path, target, title: path.split("/").pop(), reasons: ["translator"], conflict });
const ITEMS = [
  move("Alt/Eins"),
  move("Alt/Zwei", { code: "exists", other: "Neu/Alt/Zwei" }),
  move("Alt/Drei"),
  move("Alt/Vier - Buch", { code: "swapped", other: "" }, ""),
];

interface Run { running: boolean; done: number; total: number; moved: number; failed: number; errors: { path: string; error: string }[] }
const run = (o: Partial<Run>): Run => ({ running: true, done: 0, total: 2, moved: 0, failed: 0, errors: [], ...o });

/** The server as the page sees it: `state.run` null until books move; counts what the page asks for. */
async function fake(page: Page, state: { run: Run | null; lists: number; posted: unknown[] }): Promise<void> {
  await page.route("**/api/events*", (r) => r.abort());
  await page.route("**/api/library/books?*", async (r) => { state.lists += 1; await r.fulfill({ json: { total: 4, books: [] } }); });
  await page.route("**/api/library/check", async (r) => {
    const real = await (await r.fetch()).json();
    const tiles = [{ key: "folders", count: 4 }];
    await r.fulfill({ json: { ...real, tiles, ...(state.run ? { folders: state.run } : {}) } });
  });
  await page.route("**/api/library/folders", async (r) => {
    if (r.request().method() === "POST") {
      state.posted.push(r.request().postDataJSON());
      state.run = run({});
      await r.fulfill({ json: { moved: [], failed: [], running: true, done: 0, total: 2 } });
    } else {
      await r.fulfill({ json: state.run?.running ? { items: [], run: state.run } : { items: ITEMS } });
    }
  });
}

async function open(page: Page): Promise<string[]> {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
  await page.goto("/books?issue=folders");
  return errors;
}

test("Ordner-Vorschau: Blockierte zuerst, ein Schalter für alle anderen, vertauschte Angaben neu zuordnen", async ({ page }) => {
  const state = { run: null, lists: 0, posted: [] as unknown[] };
  await fake(page, state);
  await page.setViewportSize({ width: 390, height: 780 });
  const errors = await open(page);
  await page.getByRole("button", { name: "Vorschau ansehen …" }).click();
  const d = page.locator("#foldersDialog");
  await expect(d.locator(".folder-move")).toHaveCount(4);
  await expect(d.locator(".folder-note")).toContainText("bleiben vorerst, wo sie sind");
  const order = await d.locator(".folder-move dd:first-of-type").allInnerTexts();
  expect(order).toEqual(["Alt/Zwei", "Alt/Vier - Buch", "Alt/Eins", "Alt/Drei"]);
  await expect(d.locator(".folder-move").nth(1).locator("dt")).toHaveText(["Jetzt"]);      // no place is guessed
  const all = d.getByRole("checkbox", { name: "Alle 2 auswählen" });
  await expect(all).toBeChecked();
  await all.uncheck();
  await expect(d.locator("#foldersApply")).toBeDisabled();
  await all.check();
  await expect(d.locator("#foldersApply")).toHaveText("2 Bücher verschieben");
  await d.locator(".folder-move").nth(3).locator("input").uncheck();
  expect(await all.evaluate((b: HTMLInputElement) => b.indeterminate)).toBeTruthy();
  await expect(d.locator("#foldersApply")).toHaveText("1 Buch verschieben");
  expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);
  // "match again" starts the correction of that book
  const corrected = page.waitForRequest((r) => r.url().endsWith("/api/library/correct"));
  await page.route("**/api/library/correct", (r) => r.fulfill({ json: {} }));
  await d.getByRole("button", { name: "Neu zuordnen" }).click();
  await page.locator("#confirmDialog").getByRole("button", { name: "Korrigieren" }).click();
  expect((await corrected).postDataJSON()).toEqual({ path: "Alt/Vier - Buch" });
  expect(errors).toEqual([]);
});

test("Verschieben im Hintergrund: Fortschritt im Fenster und in der Kachel, auch nach Neuladen, am Ende einmal neu laden", async ({ page }) => {
  const state = { run: null as Run | null, lists: 0, posted: [] as unknown[] };
  await fake(page, state);
  const errors = await open(page);
  await page.getByRole("button", { name: "Vorschau ansehen …" }).click();
  const d = page.locator("#foldersDialog");
  await d.getByRole("button", { name: "2 Bücher verschieben" }).click();
  await expect(d.locator(".folder-run")).toContainText("0 von 2 verschoben");
  state.run = run({ done: 1, moved: 1 });
  await expect(d.locator(".folder-run")).toContainText("1 von 2 verschoben");
  await d.locator("#foldersCancel").click();
  await expect(page.locator(".tiles-head")).toContainText("Verschiebt Ordner 1/2");
  await page.waitForTimeout(2500);                                   // what the page had set out to load before
  const lists = state.lists;
  await page.waitForTimeout(3500);                                   // two looks at the progress
  expect(state.lists).toBe(lists);                                   // the list is not loaded again for every book
  await page.goto("/books?issue=folders");                            // as after a reload
  await expect(page.locator(".tiles-head")).toContainText("Verschiebt Ordner 1/2");
  await page.getByRole("button", { name: "Fortschritt ansehen …" }).click();
  await expect(d.locator(".folder-run")).toContainText("1 von 2 verschoben");
  state.run = run({ running: false, done: 2, moved: 1, failed: 1, errors: [{ path: "Alt/Drei", error: "Nicht mehr da oder schon verschoben" }] });
  await expect(d.locator("#foldersProblems")).toContainText("Alt/Drei: Nicht mehr da oder schon verschoben");
  await expect(page.locator(".toast-item").filter({ hasText: "1 Buch verschoben" })).toBeVisible();
  await expect(d.locator(".folder-move")).toHaveCount(4);
  await expect(page.locator(".tiles-head")).not.toContainText("Verschiebt");
  expect(errors).toEqual([]);
});

test("Verschieben: läuft schon eines, wird das gesagt und nichts doppelt gestartet", async ({ page }) => {
  const state = { run: null as Run | null, lists: 0, posted: [] as unknown[] };
  await fake(page, state);
  const errors = await open(page);
  await page.getByRole("button", { name: "Vorschau ansehen …" }).click();
  const d = page.locator("#foldersDialog");
  await page.route("**/api/library/folders", (r) => r.request().method() === "POST"
    ? r.fulfill({ status: 409, json: { error: "Gerade werden Ordner verschoben – bitte danach noch einmal" } }) : r.fallback());
  await d.getByRole("button", { name: "2 Bücher verschieben" }).click();
  await expect(page.locator(".toast-item").filter({ hasText: "Gerade werden Ordner verschoben" })).toBeVisible();
  await expect(d.getByRole("button", { name: "2 Bücher verschieben" })).toBeEnabled();
  expect(errors).toEqual([]);
});
