import { expect, test, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

// Renaming chapters for real (nothing simulated): what was renamed leaves the "Chapters" task and stays away.

const ROOT = process.env.E2E_ROOT || "e2e/.run";   // prepared by e2e/setup.mjs
const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };
const AUTHOR = join(ROOT, "library", "Kim Kapitel");
declare const live: { ok: boolean };

/** An M4B with these chapters, one second each. */
function m4b(path: string, title: string, chapters: string[]): void {
  mkdirSync(dirname(path), { recursive: true });
  const meta = join(ROOT, "incoming", "chapters.txt");
  writeFileSync(meta, [";FFMETADATA1", `title=${title}`, `album=${title}`, "artist=Kim Kapitel", "date=2020",
    ...chapters.flatMap((c, i) => ["[CHAPTER]", "TIMEBASE=1/1000", `START=${i * 1000}`, `END=${(i + 1) * 1000}`, `title=${c}`])].join("\n") + "\n");
  execFileSync("ffmpeg", ["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", `sine=f=440:d=${chapters.length}`, "-i", meta,
    "-map", "0:a", "-map_metadata", "1", "-map_chapters", "1", "-c:a", "aac", "-f", "mp4", path]);
  chmodSync(path, 0o666);
  chmodSync(dirname(path), 0o777);
}

const titles = (path: string): string[] => (JSON.parse(execFileSync("ffprobe", ["-v", "error", "-print_format", "json", "-show_chapters", path])
  .toString()) as { chapters: { tags: { title: string } }[] }).chapters.map((c) => c.tags.title);

async function rescan(page: Page, books: number): Promise<void> {
  const post = (url: string, data: object) => page.request.post(url, { headers: OWN, data });
  await expect.poll(async () => {
    await post("/api/library/scan", {});
    return (await (await page.request.get("/api/library/books?q=Kim%20Kapitel&limit=50")).json()).total;
  }).toBe(books);
  await post("/api/library/check", { on: true });
  await expect.poll(async () => (await (await page.request.get("/api/library/check")).json()).running).toBe(false);
}

test("Kapitel neu benennen: lange gleiche Namen und ein Buch im Ordner eines anderen verlassen die Aufgabe", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  const base = "Woche 4 Raus aus dem Angstkreislauf mit den Gedanken spielen, die Nerven";
  const long = join(AUTHOR, "Lange Namen", "Lange Namen.m4b");
  const outer = join(AUTHOR, "Band Eins", "Band Eins.m4b");
  const inner = join(AUTHOR, "Band Eins", "5 - Band Fuenf", "Band Fuenf.m4b");
  // as the back and forth of earlier versions left it
  m4b(long, "Lange Namen", ["Alpha", "Beta", "Gamma", "Delta", ...[1, 2, 3].map((k) => `${base}……… (Teil ${k})`)]);
  m4b(outer, "Band Eins", ["Band Eins - 01", "Band Eins - 02", "Band Eins - 03"]);
  m4b(inner, "Band Fuenf", ["Ankunft", "Abschied", "Heimweg"]);
  chmodSync(AUTHOR, 0o777);
  try {
    expect((await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } })).status()).toBe(200);
    await rescan(page, 3);
    await page.goto("/books");
    await expect.poll(() => page.evaluate(() => live.ok), { message: "Live-Verbindung" }).toBe(true);
    await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
    await page.locator("#libTiles").getByRole("button", { name: /Kapitel/ }).click();
    // the task lists what is wrong (the title repeated), not a name that would only be written differently
    await expect(page.locator(".lib-row")).toHaveCount(1);
    await expect(page.locator(".lib-row")).toContainText("Band Eins");
    // out of the task any book can be picked: the preview offers the tidier form for the long names as well
    await page.goto("/books");
    await page.locator("#bookFilter").getByRole("button", { name: /Bibliothek/ }).click();
    for (const name of ["Lange Namen", "Band Eins"]) await page.getByRole("checkbox", { name: `Auswählen: ${name}`, exact: true }).check();
    await page.locator("#libBar").getByRole("button", { name: "Kapitel", exact: true }).click();
    const dialog = page.locator("#chaptersDialog");
    await expect(dialog).toContainText("2 Hörbücher geprüft.");
    await expect(dialog).not.toContainText("nur bei einer einzelnen M4B");
    await expect(dialog.locator(".chap-pick")).toHaveCount(2);
    await dialog.getByRole("button", { name: "Umbenennung anwenden" }).click();
    // both leave the task, and nothing is left to rename
    await expect.poll(async () => (await (await page.request.get("/api/library/books?issue=chapters&limit=50")).json()).total).toBe(0);
    for (const path of ["Kim Kapitel/Lange Namen", "Kim Kapitel/Band Eins"]) {
      const plan = await page.request.post("/api/library/chapters", { headers: OWN, data: { path, apply: false } });
      expect((await plan.json()).changed).toBe(0);
    }
    const out = titles(long);
    expect(out.slice(4)).toEqual([1, 2, 3].map((k) => expect.stringMatching(new RegExp(`^Woche 4 [^…]+… \\(Teil ${k}\\)$`))));
    expect(titles(outer)).toEqual(["Kapitel 1", "Kapitel 2", "Kapitel 3"]);
    expect(titles(inner)).toEqual(["Ankunft", "Abschied", "Heimweg"]);      // the other book is left alone
    expect(errors).toEqual([]);
  } finally {
    rmSync(AUTHOR, { recursive: true, force: true });
    await rescan(page, 0);
  }
});
