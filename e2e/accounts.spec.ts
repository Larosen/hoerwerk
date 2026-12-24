import { createHmac } from "node:crypto";
import { expect, test, type Browser, type Page } from "@playwright/test";

// Sign-in and account: the second factor, uploads that are refused, the settings import and the log page.

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };

/** The six digits of an authenticator app. */
function code(secret: string): string {
  const bits = [...secret].map((c) => "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c).toString(2).padStart(5, "0")).join("");
  const key = Buffer.from(bits.match(/.{8}/g)!.map((b) => parseInt(b, 2)));
  const step = Buffer.alloc(8);
  step.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30_000)));
  const d = createHmac("sha1", key).update(step).digest();
  return String((d.readUInt32BE(d[19] & 15) & 0x7fffffff) % 1_000_000).padStart(6, "0");
}

function watch(page: Page): string[] {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  return errors;
}

async function signIn(page: Page, who = ADMIN): Promise<void> {
  const res = await page.request.post("/api/auth/login", { headers: OWN, data: { ...who, remember: false } });
  expect(res.status()).toBe(200);
}

/** A family account of its own for a test (made through the admin's session), signed in on a page of its own. */
async function account(browser: Browser, name: string, size = { width: 1280, height: 900 }): Promise<Page> {
  const ctx = await browser.newContext({ baseURL: test.info().project.use.baseURL, viewport: size });
  const page = await ctx.newPage();
  const who = { name, password: "Rote-Tasse-4711" };
  await signIn(page);
  await page.request.post("/api/users", { headers: OWN, data: who });          // exists already: refused, fine
  await page.context().clearCookies();
  await signIn(page, who);
  return page;
}

test("Zweitfaktor ausschalten: leere Felder werden am Feld gemeldet, nichts wird gesendet", async ({ browser }) => {
  const page = await account(browser, "Lotte Konto", { width: 390, height: 844 });
  const errors = watch(page);
  const secret = ((await (await page.request.post("/api/auth/totp/setup", { headers: OWN })).json()) as { secret: string }).secret;
  expect((await page.request.post("/api/auth/totp/confirm", { headers: OWN, data: { code: code(secret) } })).status()).toBe(200);
  const sent: string[] = [];
  await page.route("**/api/auth/totp/*", (r) => { sent.push(r.request().url()); return r.continue(); });
  await page.goto("/account");
  const box = page.locator("#totpBox");
  const password = box.locator("input[type=password]"), digits = box.locator("input.code");
  for (const button of ["Ausschalten", "Neuen Schlüssel einrichten"]) {
    await box.getByRole("button", { name: button }).click();
    await expect(password).toHaveAttribute("aria-invalid", "true");
    await password.fill("Rote-Tasse-4711");
    await box.getByRole("button", { name: button }).click();
    await expect(digits).toHaveAttribute("aria-invalid", "true");
    await expect(box.locator(".field-err")).toHaveText("Bitte den Code aus der App eingeben");
    await password.fill("");
  }
  expect(sent).toEqual([]);
  expect(errors).toEqual([]);
  await page.context().close();
});

test("Import: was dieser Server nicht übernehmen kann, bleibt auf dem Schirm, bis es gelesen ist", async ({ page }) => {
  const errors = watch(page);
  await signIn(page);
  await page.goto("/settings/general");
  const file = { hoerwerk_export: 1, settings: { admin_totp_required: true, show_help: true } };
  await page.locator("#importFile").setInputFiles({ name: "umzug.json", mimeType: "application/json", buffer: Buffer.from(JSON.stringify(file)) });
  const dialog = page.locator("#confirmDialog[open]");
  await dialog.locator("button[value=ok]").click();                              // "Importieren"
  await expect(dialog.locator("#confirmText")).toContainText("Übernommen – Einstellungen: 1, Indexer: 0. Nicht übernommen: Zuerst für das eigene Konto");
  const reloaded = page.waitForEvent("load");
  await dialog.locator("button[value=ok]").click();
  await reloaded;
  expect(((await (await page.request.get("/api/settings")).json()) as { admin_totp_required: boolean }).admin_totp_required).toBe(false);
  expect(errors).toEqual([]);
});

test("Upload: eine abgelehnte Datei sagt warum, auch wenn sie groß ist", async ({ page }) => {
  await signIn(page);
  await page.goto("/books");
  await page.locator("#uploadBtn").click();
  await page.locator("#uploadFiles").setInputFiles({ name: "01.mp3", mimeType: "audio/mpeg",
    buffer: Buffer.concat([Buffer.from("MZ\x90\x00"), Buffer.alloc(30 << 20)]) });
  await page.locator("#uploadName").fill("Wer war das ???");
  await page.locator("#uploadGo").click();
  await expect(page.locator("#uploadNote")).toContainText("ist ein Windows-Programm");
  await expect(page.locator("#uploadNote")).not.toContainText("Verbindung");
});

test("Upload: Satzzeichen im Namen werden ersetzt", async ({ page }) => {
  const errors = watch(page);
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page);
  await page.goto("/books");
  await page.locator("#uploadBtn").click();
  await page.locator("#uploadFiles").setInputFiles({ name: "01.mp3", mimeType: "audio/mpeg",
    buffer: Buffer.concat([Buffer.from("ID3\x04"), Buffer.alloc(2000)]) });
  await page.locator("#uploadName").fill("Wer war das ???");
  const done = page.waitForResponse((r) => r.url().endsWith("/finish"));
  await page.locator("#uploadGo").click();
  expect(await (await done).json()).toEqual({ ok: true, names: ["Wer war das"] });
  await expect(page.locator("#uploadDialog")).not.toHaveAttribute("open", "");
  expect(errors).toEqual([]);
});

test("Protokoll: mit Debug-Protokoll steht jede Zeile einmal da", async ({ page }) => {
  const errors = watch(page);
  await signIn(page);
  await page.request.put("/api/settings", { headers: OWN, data: { log_debug: true } });
  const now = Date.now() / 1000;
  const lines = [{ id: 1, time: now, level: "info", source: "Start", text: "Erste Zeile" }, { id: 2, time: now, level: "info", source: "Start", text: "Zweite Zeile" }];
  const asked: string[] = [];
  await page.route("**/api/logs?*", async (r) => {
    const q = new URL(r.request().url()).searchParams;
    asked.push(q.get("level")!);
    await new Promise((done) => setTimeout(done, 500));             // both first requests are under way at once
    await r.fulfill({ json: { entries: lines.filter((e) => e.id > Number(q.get("after"))), last: 2 } });
  });
  await page.goto("/settings/logs");
  await expect.poll(() => asked.length).toBeGreaterThan(2);         // the page follows: both first answers are in
  expect(asked.slice(0, 2)).toEqual(["info", "debug"]);
  await expect(page.locator("#logView .log-line")).toHaveCount(2);
  await page.request.put("/api/settings", { headers: OWN, data: { log_debug: false } });
  expect(errors).toEqual([]);
});

test("Zweitfaktor eines Kontos ohne eigenes Passwort (über einen Anbieter angelegt): nur der Code wird gefragt", async ({ browser }) => {
  const page = await account(browser, "Piet Konto", { width: 390, height: 844 });
  const errors = watch(page);
  // the account as the server describes one made by single sign-on (the flow itself: contract/test_accounts.py)
  await page.route("**/api/auth/me", async (r) => {
    const res = await r.fetch();
    await r.fulfill({ response: res, json: { ...(await res.json()), totp: true, own_password: false } });
  });
  let body = "";
  await page.route("**/api/auth/totp/disable", (r) => { body = r.request().postData() || ""; return r.fulfill({ json: { ok: true } }); });
  await page.goto("/account");
  const box = page.locator("#totpBox");
  await expect(box).toContainText("geht nur mit dem aktuellen Code");
  await expect(box.locator("input[type=password]")).toHaveCount(0);
  await expect(page.locator("#pwOld")).toBeHidden();          // there is no password to change either
  await box.getByRole("button", { name: "Ausschalten" }).click();
  await expect(box.locator("input.code")).toHaveAttribute("aria-invalid", "true");
  await box.locator("input.code").fill("123456");
  await box.getByRole("button", { name: "Ausschalten" }).click();
  await expect.poll(() => body).toBe('{"code":"123456"}');
  expect(errors).toEqual([]);
  await page.context().close();
});
