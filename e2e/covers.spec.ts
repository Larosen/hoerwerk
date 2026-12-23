// Library covers come small: the list and shelf ask for 300 px, the detail column for 600 px, and until the picture
// is there the coloured stand-in shows where it will be.
import { expect, test, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const ROOT = process.env.E2E_ROOT || "e2e/.run";   // prepared by e2e/setup.mjs
const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };
const BOOK = "Cora Cover/Buntes Buch";

function ffmpeg(...args: string[]): void {
  execFileSync("ffmpeg", ["-nostdin", "-v", "error", "-y", ...args]);
}

test.beforeAll(async ({ request }) => {
  const folder = join(ROOT, "library", BOOK);
  mkdirSync(folder, { recursive: true });
  ffmpeg("-f", "lavfi", "-i", "sine=f=440:d=1", "-c:a", "aac", "-metadata", "album=Buntes Buch", "-metadata", "artist=Cora Cover",
    "-f", "mp4", join(folder, "Buntes Buch.m4b"));
  ffmpeg("-f", "lavfi", "-i", "mandelbrot=s=2400x2400", "-frames:v", "1", join(folder, "cover.jpg"));
  await request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } });
  await request.post("/api/library/scan", { headers: OWN, data: {} });
  await expect.poll(async () => (await (await request.get("/api/library/books?limit=100")).json())
    .books.some((b: { path: string }) => b.path === BOOK)).toBe(true);
});

async function library(page: Page, view: "regal" | "list", width: number): Promise<string[]> {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } });
  await page.setViewportSize({ width, height: 800 });
  await page.goto("/books");
  await page.evaluate((v) => localStorage.setItem("br:libraryView", JSON.stringify(v)), view);
  await page.goto("/books");
  await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
  return errors;
}

for (const [view, width] of [["list", 1280], ["regal", 390]] as const) {
  test(`Cover: in der Ansicht ${view} klein, im Detail größer, der Ersatz steht bis dahin da`, async ({ page }) => {
    let release = (): void => undefined;
    const held = new Promise<void>((done) => { release = done; });
    const asked: string[] = [];
    await page.route("**/api/library/cover?*", async (route) => {
      asked.push(route.request().url());
      await held;
      await route.continue();
    });
    const errors = await library(page, view, width);
    const row = page.locator(".lib-row", { hasText: "Buntes Buch" });
    const img = row.locator("img.thumb");
    await expect.poll(() => asked.length).toBeGreaterThan(0);
    // still on its way: a coloured tile, not an empty area
    expect(await img.evaluate((i) => getComputedStyle(i).backgroundImage)).toContain("linear-gradient");
    await expect(img).toHaveAttribute("loading", "lazy");
    await expect(img).toHaveAttribute("decoding", "async");
    expect(asked.every((u) => u.includes("w=300"))).toBe(true);
    const answered = page.waitForResponse((r) => r.url().includes("Buntes") && r.url().includes("w=300"));
    release();
    expect((await answered).headers()["cache-control"]).toContain("immutable");
    await expect.poll(() => img.evaluate((i: HTMLImageElement) => i.naturalWidth)).toBe(300);
    await row.locator(".lib-open").click();
    const big = page.locator(".detail-inner img.cover.big");
    await expect.poll(() => big.evaluate((i: HTMLImageElement) => i.naturalWidth)).toBe(600);
    expect(await big.getAttribute("src")).toContain("w=600");
    expect(errors).toEqual([]);
  });
}
