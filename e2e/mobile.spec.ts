import { devices, expect, test } from "@playwright/test";

// The phone flows that broke on iOS before. In the default (Chromium) run this is an emulation of the phone;
// the "webkit-iphone" project (PW_WEBKIT=1, run in CI) runs the same file in real WebKit, the engine of Safari.
const { defaultBrowserType: _browser, ...phone } = devices["iPhone 13"];
test.use(phone);

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };

declare function openReleases(r: unknown): Promise<void>;
declare const requests: { data: { items: unknown[] } };
declare function showDetail(b: unknown): void;

test("iPhone: anmelden und mit der unteren Leiste zwischen den Seiten wechseln", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto("/login");
  const form = page.locator("#loginForm");
  await form.locator("input[name=name]").fill(ADMIN.name);
  await form.locator("input[name=password]").fill(ADMIN.password);
  await form.locator("button[type=submit]").click();
  await expect(page).not.toHaveURL(/\/login/);
  const tabs = page.locator("nav.tabs");
  await expect(tabs).toBeVisible();
  await page.goto("/books");
  await expect(page.locator("#viewBooks")).toBeVisible();
  await page.goto("/requests");
  await expect(page.locator("#viewRequests")).toBeVisible();
  // WebKit reports a request that the page change cancelled ("… due to access control checks") – the fetch of a
  // page and the live stream alike – no app error
  expect(errors.filter((e) => !/^(Fetch API|EventSource) cannot load .* due to access control checks\.?$/.test(e))).toEqual([]);
});

test("iPhone: das Ende einer langen Liste liegt über der Werkbank-Leiste und der Tab-Leiste", async ({ page }) => {
  const req = (id: number, title: string, status: string, live: object | null) => ({ id, book: { title, authors: ["A"] }, status, created: 1, updated: 1, mine: true, live });
  const items = [req(1, "Afrika", "downloading", { kind: "download", state: "Downloading", progress: 0.42, mb: 1000, mbleft: 580 })];
  for (let i = 2; i < 40; i++) items.push(req(i, `Buch ${i}`, "searching", null));
  items.push(req(99, "Fiasko", "searching", null));
  await page.route("**/api/requests", (r) => r.fulfill({ json: { items, may_search: true, quota: { limit: null } } }));
  await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } });
  await page.goto("/requests");
  const last = page.locator("#requestList > li", { hasText: "Fiasko" });
  await expect(last).toHaveCount(1);
  await expect(page.locator("#workbench")).toBeVisible();
  await page.evaluate(() => window.scrollTo(0, document.documentElement.scrollHeight));
  await page.waitForTimeout(500);
  const edge = await page.evaluate(() => {
    const top = (s: string) => document.querySelector(s)!.getBoundingClientRect().top;
    const l = [...document.querySelectorAll("#requestList > li")].pop()!.getBoundingClientRect();
    return { bottom: l.bottom, bench: top("#workbench"), tabs: top("nav.tabs") };
  });
  expect(edge.bottom, "last entry above the work bar").toBeLessThanOrEqual(edge.bench);
  expect(edge.bottom).toBeLessThanOrEqual(edge.tabs);
});

test("iPhone: unter einem Pop-up bleibt die Seite stehen und ist danach wieder an derselben Stelle", async ({ page }) => {
  const items = [];
  for (let i = 1; i < 40; i++) items.push({ id: i, book: { title: `Buch ${i}`, authors: ["A"] }, status: "searching", created: 1, updated: 1, mine: true, live: null });
  await page.route("**/api/requests", (r) => r.fulfill({ json: { items, may_search: true, quota: { limit: null } } }));
  await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } });
  await page.goto("/requests");
  await expect(page.locator("#requestList > li")).toHaveCount(39);
  await page.evaluate(() => window.scrollTo(0, 600));
  const where = () => page.evaluate(() => document.querySelector("#requestList > li")!.getBoundingClientRect().top);
  const before = await where();
  // the book sheet: the page under it is pinned (iOS hands a swipe on the sheet to the page otherwise)
  await page.evaluate(() => showDetail({ title: "Ein Buch", authors: ["A"], asin: null, source: "library" }));
  await expect(page.locator("html")).toHaveClass(/scroll-locked/);
  expect(await where()).toBe(before);                                    // pinned where it was, no jump
  await page.evaluate(() => window.scrollBy(0, 400));
  expect(await where()).toBe(before);                                    // and it does not move
  await page.locator("#detailScrim").click({ position: { x: 10, y: 10 } });
  await expect(page.locator("html")).not.toHaveClass(/scroll-locked/);
  expect(await page.evaluate(() => window.scrollY)).toBe(600);           // back at the same place
  // a dialog does the same
  await page.evaluate(() => (document.getElementById("confirmDialog") as HTMLDialogElement).showModal());
  await expect(page.locator("html")).toHaveClass(/scroll-locked/);
  await page.evaluate(() => (document.getElementById("confirmDialog") as HTMLDialogElement).close());
  await expect(page.locator("html")).not.toHaveClass(/scroll-locked/);
  expect(await page.evaluate(() => window.scrollY)).toBe(600);
});

test("iPhone: die NZB-Auswahl lässt jede Datei zu (iOS kennt .nzb nicht und graut sie sonst aus)", async ({ page }) => {
  await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } });
  const made = await page.request.post("/api/requests", {
    headers: OWN, data: { book: { asin: "B0MOBILE01", title: "Mobiltest", authors: ["Anna Autorin"], language: "german" } } });
  expect([200, 201, 409]).toContain(made.status());
  await page.goto("/requests");
  await expect.poll(() => page.evaluate(() => requests.data?.items.length ?? 0)).toBeGreaterThan(0);
  await page.evaluate(() => openReleases(requests.data.items[0]));
  const pick = page.locator("#releasesNzb");
  await expect(pick).toHaveCount(1);
  expect(await pick.getAttribute("accept")).toBeNull();           // no type filter: that is what greyed files out
  // a file of another kind is refused with a hint, nothing is sent
  const sent: string[] = [];
  page.on("request", (r) => { if (r.url().includes("/nzb")) sent.push(r.url()); });
  await pick.setInputFiles({ name: "notiz.txt", mimeType: "text/plain", buffer: Buffer.from("kein nzb") });
  await expect(page.locator("#toast .toast-item.error")).toContainText(".nzb");
  expect(sent).toEqual([]);
});
