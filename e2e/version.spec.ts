import { expect, test, type Page } from "@playwright/test";

// An open page notices that the server became a newer one – by version, and by commit: an image built from the main
// branch keeps the version number of the last release.

declare let versionChecked: number;

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };

/** The start page, loaded from a server of this commit. */
async function open(page: Page, commit: string | null): Promise<void> {
  const res = await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } });
  expect(res.status()).toBe(200);
  await page.route("**/me.js*", async (r) => {
    const was = await r.fetch();
    await r.fulfill({ response: was, body: (await was.text()).replace(/"commit":(null|"\w+")/, `"commit":${JSON.stringify(commit)}`) });
  });
  await page.goto("/");
  await expect(page.locator("nav.tabs")).toBeVisible();
}

/** What the server says now – and the page looks. */
async function look(page: Page, commit: string | null): Promise<void> {
  const version = await page.evaluate(() => ME!.version);
  await page.route("**/api/health", (r) => r.fulfill({ json: { ok: true, version, commit } }));
  const asked = page.waitForResponse("**/api/health");
  await page.evaluate(() => { versionChecked = 0; document.dispatchEvent(new CustomEvent("livechange", { detail: true })); });
  await asked;
}

declare const ME: { version: string } | null;

test("Gleiche Version, neuer Stand: der offene Tab bietet das Neuladen an", async ({ page }) => {
  await open(page, "abc1234");
  await look(page, "def5678");
  await expect(page.locator("#updateBar")).toContainText("· def5678");
  await expect(page.locator("#updateBar").getByRole("button", { name: "Neu laden" })).toBeVisible();
});

for (const [name, mine, theirs] of [["gleicher Stand", "abc1234", "abc1234"], ["Server ohne Stand", "abc1234", null],
  ["Seite ohne Stand", null, "abc1234"]] as const) {
  test(`Kein Hinweis: ${name}`, async ({ page }) => {
    await open(page, mine);
    await look(page, theirs);
    await page.waitForTimeout(300);
    await expect(page.locator("#updateBar")).toHaveCount(0);
  });
}
