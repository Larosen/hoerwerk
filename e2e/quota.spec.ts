import { expect, test, type Page } from "@playwright/test";

// The monthly limit of an account: the default is named with its number (an empty field looked like "no limit"),
// a person can be without a limit, and what could not be saved goes back to what is stored.

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const NORA = { name: "Nora Limit", password: "Rote-Tasse-4711" };
const DUNJA = { name: "Dunja Limit", password: "Rote-Tasse-4711" };   // "Du" also stands in names
const OWN = { "X-Requested-With": "Hoerwerk" };

async function signIn(page: Page, who = ADMIN): Promise<void> {
  expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...who, remember: false } })).status()).toBe(200);
}

type User = { id: number; name: string; quota: number | null };
async function nora(page: Page, name = NORA.name): Promise<User | undefined> {
  return ((await (await page.request.get("/api/users")).json()) as { users: User[] }).users.find((u) => u.name === name);
}

test.beforeEach(async ({ page }) => {
  await signIn(page);
  for (const data of [NORA, DUNJA]) await page.request.post("/api/users", { headers: OWN, data });
});
test.afterEach(async ({ page }) => {
  await signIn(page);
  for (const { name } of [NORA, DUNJA]) {
    const u = await nora(page, name);
    if (u) await page.request.delete(`/api/users/${u.id}`, { headers: OWN });
  }
});

for (const width of [1280, 390]) {
  test(`Monatslimit: Standard mit Zahl, unbegrenzt und eigenes Limit (${width} px)`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    await page.goto("/settings/users");
    const row = page.locator("#userRows tr").filter({ hasText: NORA.name });
    const kind = row.locator("select.quota-kind"), own = row.locator("input.quota");
    await expect(kind.locator("option:checked")).toHaveText("Standard (5)");
    await expect(own).toBeHidden();
    for (const id of ["#inviteQuotaKind", "#newUserQuotaKind"])
      await expect(page.locator(`${id} option:checked`)).toHaveText("Standard (5)");
    // the admin has no limit, and none can be set
    const admin = page.locator("#userRows tr").filter({ hasText: "· Du" }).locator("select.quota-kind");
    await expect(admin).toBeDisabled();
    await expect(admin.locator("option:checked")).toHaveText("Unbegrenzt");

    await kind.selectOption("none");
    await expect.poll(async () => (await nora(page))?.quota).toBe(-1);
    await expect(kind).toHaveValue("none");

    // an own limit is asked for first and saved with its number
    await kind.selectOption("own");
    await expect(own).toBeFocused();
    expect((await nora(page))?.quota).toBe(-1);
    await own.fill("2000");
    await own.press("Tab");
    await expect(row.locator(".field-err")).toContainText("0 bis 1000");
    expect((await nora(page))?.quota).toBe(-1);
    await own.fill("12");
    await own.press("Tab");
    await expect.poll(async () => (await nora(page))?.quota).toBe(12);
    await expect(own).toHaveValue("12");
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);

    await kind.selectOption("default");
    await expect.poll(async () => (await nora(page))?.quota).toBe(null);
  });
}

test("Monatslimit: lehnt der Server ab, steht wieder das Gespeicherte da", async ({ page }) => {
  await page.route("**/api/users/*", (r) => r.request().method() === "PUT"
    ? r.fulfill({ status: 500, json: { error: "Kaputt" } }) : r.continue());
  await page.goto("/settings/users");
  const kind = page.locator("#userRows tr").filter({ hasText: NORA.name }).locator("select.quota-kind");
  await kind.selectOption("none");
  await expect(page.locator("#toast")).toContainText("Kaputt");
  await expect(kind).toHaveValue("default");
});

test("Unbegrenzt eingeladen: das Limit steht an der Einladung und beim Konto unter Anfragen", async ({ page, browser }) => {
  const u = await nora(page);
  await page.request.put(`/api/users/${u?.id}`, { headers: OWN, data: { quota: -1 } });
  const sent: unknown[] = [];
  const invite = (id: number, quota: number | null) => ({ id, token: "x", link: "https://h.example.de/invite/x", note: `Nr ${id}`, created: 1,
    created_by: "admin", expires: null, max_uses: 1, uses: 0, quota, used_by: [], perms: {}, status: "open" });
  await page.route("**/api/invites", (r) => {
    if (r.request().method() === "POST") { sent.push((r.request().postDataJSON() as { quota: unknown }).quota); return r.fulfill({ json: invite(4, -1) }); }
    return r.fulfill({ json: { invites: [invite(3, -1), invite(2, 12), invite(1, null)], public_url: "https://h.example.de", default_quota: 5 } });
  });
  await page.goto("/settings/users");
  const list = page.locator("#inviteList > li");
  await expect(list.nth(0)).toContainText("Monatslimit: Unbegrenzt");
  await expect(list.nth(1)).toContainText("Monatslimit: 12");
  await expect(list.nth(2)).toContainText("Monatslimit: Standard (5)");
  await page.locator("#inviteQuotaKind").selectOption("none");
  await page.locator("#inviteCreate").click();
  await expect.poll(() => sent).toEqual([-1]);

  const ctx = await browser.newContext({ baseURL: test.info().project.use.baseURL });
  const mine = await ctx.newPage();
  await signIn(mine, NORA);
  await mine.goto("/requests");
  await expect(mine.locator("#requestQuota")).toContainText("Du kannst unbegrenzt anfragen.");
  await ctx.close();
});
