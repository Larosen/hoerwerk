import { expect, test, type Browser, type Page } from "@playwright/test";

// Account, sign-in and resilience: what an empty or invalid input says before anything is sent, what a failing server
// shows, and that nothing is silent. Failures are simulated in the browser (page.route); the server stays untouched.

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const MIA = { name: "Mia Konto", password: "Rote-Tasse-4711" };
const OWN = { "X-Requested-With": "Hoerwerk" };

function watch(page: Page): string[] {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  return errors;
}

async function signIn(page: Page, who = ADMIN): Promise<void> {
  const res = await page.request.post("/api/auth/login", { headers: OWN, data: { ...who, remember: false } });
  expect(res.status()).toBe(200);
}

/** The family account (made once through the admin's session) in a page of its own. */
async function family(browser: Browser, size = { width: 1280, height: 900 }): Promise<Page> {
  const ctx = await browser.newContext({ baseURL: test.info().project.use.baseURL, viewport: size });
  const page = await ctx.newPage();
  await signIn(page);
  await page.request.post("/api/users", { headers: OWN, data: MIA });          // exists already: refused, fine
  await page.context().clearCookies();
  await signIn(page, MIA);
  return page;
}

const toasts = (page: Page) => page.locator("#toast .toast-item .toast-text");

test.describe.configure({ mode: "serial" });

test("Passwort ändern: leere Felder werden am Feld gemeldet, nichts wird gesendet", async ({ page }) => {
  const errors = watch(page);
  await signIn(page);
  const sent: string[] = [];
  await page.route("**/api/auth/password", (r) => { sent.push(r.request().url()); return r.continue(); });
  await page.goto("/account");
  await page.locator("#pwSave").click();
  await expect(page.locator("#pwOld")).toHaveAttribute("aria-invalid", "true");
  await expect(page.locator(".field-err").first()).toHaveText("Bitte ausfüllen");
  await page.locator("#pwOld").fill("irgendwas");
  await page.locator("#pwNew").fill("Anderes-Passwort-1234");
  await page.locator("#pwNew2").fill("Anderes-Passwort-12345");
  await page.locator("#pwSave").click();
  await expect(page.locator("#pwNew2")).toHaveAttribute("aria-invalid", "true");
  expect(sent).toEqual([]);
  expect(errors).toEqual([]);
});

test("Einladung: nach einem Fehler bleiben beide Passwortfelder gefüllt", async ({ page }) => {
  const token = "A".repeat(32);
  await page.route(`**/api/invite/${token}`, (r) => r.request().method() === "GET"
    ? r.fulfill({ json: { ok: true, note: "", expires: null } })
    : r.fulfill({ status: 400, json: { error: "Den Namen gibt es schon" } }));
  await page.goto(`/invite/${token}`);
  const form = page.locator("#inviteForm");
  await form.locator("input[name=name]").fill("Mia");
  await form.locator("input[name=password]").fill("Gruene Wiese hinter dem Haus 9");
  await form.locator("input[name=password2]").fill("Gruene Wiese hinter dem Haus 9");
  await form.locator("button[type=submit]").click();
  await expect(page.locator("#loginError")).toHaveText("Den Namen gibt es schon");
  await expect(form.locator("input[name=password]")).toHaveValue("Gruene Wiese hinter dem Haus 9");
  await expect(form.locator("input[name=password2]")).toHaveValue("Gruene Wiese hinter dem Haus 9");
});

test("Monatslimit: eine Kommazahl oder ein unsinniger Wert wird am Feld gemeldet, nichts wird gesendet", async ({ page }) => {
  await signIn(page);
  const sent: string[] = [];
  await page.route(/\/api\/(users|invites)$/, (r) => { if (r.request().method() === "POST") sent.push(r.request().url()); return r.continue(); });
  await page.goto("/settings/users");
  await page.locator("#userRows tr").first().waitFor();
  await page.locator("#newUserName").fill("Kommazahl");
  await page.locator("#newUserPw").fill("Gruene Wiese hinter dem Haus 9");
  await page.locator("#newUserQuotaKind").selectOption("own");
  await page.locator("#newUserSave").click();                                  // an own limit without a number
  await expect(page.locator("#newUserQuota")).toHaveAttribute("aria-invalid", "true");
  await page.locator("#newUserQuota").fill("1.7");
  await page.locator("#newUserSave").click();
  await expect(page.locator("#newUserQuota")).toHaveAttribute("aria-invalid", "true");
  await expect(page.locator("#newUserQuota-problem")).toHaveText("Monatslimit: bitte eine ganze Zahl von 0 bis 1000 angeben");
  await page.locator("#inviteQuotaKind").selectOption("own");
  await page.locator("#inviteQuota").fill("-5");
  await page.locator("#inviteCreate").evaluate((b: HTMLButtonElement) => { b.disabled = false; });
  await page.locator("#inviteCreate").click();
  await expect(page.locator("#inviteQuota")).toHaveAttribute("aria-invalid", "true");
  await page.locator("#inviteQuota").fill("99999");
  await page.locator("#inviteCreate").click();
  await expect(page.locator("#inviteQuota-problem")).toContainText("0 bis 1000");
  expect(sent).toEqual([]);
});

test("Konto löschen: der Text bleibt im Dialog, der Knopf ist lesbar – auch am Handy", async ({ page }) => {
  await signIn(page);
  await page.request.post("/api/users", { headers: OWN, data: MIA });
  await page.setViewportSize({ width: 390, height: 800 });
  await page.goto("/settings/users");
  await page.locator("#userRows tr", { hasText: "Mia Konto" }).locator("button[title='Konto löschen']").click();
  const dialog = page.locator("dialog[open]").last();
  await expect(dialog).toBeVisible();
  const m = await dialog.evaluate((dlg) => {
    const box = dlg.getBoundingClientRect();
    const span = [...dlg.querySelectorAll("label.check span")].find((s) => /heruntergeladene/.test(s.textContent || "")) as HTMLElement;
    const btn = [...dlg.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Löschen") as HTMLElement;
    const style = getComputedStyle(btn);
    return { over: span.getBoundingClientRect().right - box.right, color: style.color, bg: style.backgroundColor };
  });
  expect(m.over).toBeLessThanOrEqual(0);
  expect(m.color).not.toBe(m.bg);
  const lum = (c: string): number => {
    const [r, g, b] = (c.match(/\d+/g) || []).slice(0, 3).map((x) => { const v = Number(x) / 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; });
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const [a, b] = [lum(m.color), lum(m.bg)].sort((x, y) => y - x);
  expect((a + 0.05) / (b + 0.05)).toBeGreaterThan(4.5);
});

test("Gerät abmelden: ein Serverfehler wird gemeldet, keine unbehandelte Ausnahme", async ({ page, browser }) => {
  const errors = watch(page);
  await signIn(page);
  const other = await browser.newContext({ baseURL: test.info().project.use.baseURL });
  await signIn(await other.newPage());
  await page.route("**/api/auth/sessions/end", (r) => r.fulfill({ status: 500, json: { error: "Interner Fehler (Nr. 1234abcd)" } }));
  await page.goto("/account");
  await page.locator("#sessionList li button", { hasText: "Abmelden" }).first().click();
  await expect(toasts(page).last()).toContainText("Interner Fehler");
  expect(errors).toEqual([]);
  await other.close();
});

test("Admin-Protokoll: Wörter statt API-Aufrufen und interner Namen", async ({ page }) => {
  await signIn(page);
  await page.route("**/api/audit", (r) => r.fulfill({ json: { entries: [
    { time: 1, user: "admin", ip: "1.2.3.4", action: "invite_accepted", detail: "Eva" },
    { time: 2, user: "admin", ip: "1.2.3.4", action: "PUT /api/settings", detail: "" },
    { time: 3, user: "admin", ip: "1.2.3.4", action: "POST /api/users", detail: "" },
    { time: 4, user: "admin", ip: "1.2.3.4", action: "POST /api/zukunft", detail: "" },
  ] } }));
  await page.goto("/settings/users");
  await page.locator(".audit-box summary").click();
  const list = page.locator("#auditList");
  await expect(list).toContainText("Einladung angenommen");
  await expect(list).toContainText("Einstellungen geändert");
  await expect(list).toContainText("Konto angelegt");
  await expect(list).toContainText("Änderung durchgeführt");
  await expect(list).not.toContainText("/api/");
  await expect(list).not.toContainText("invite_accepted");
});

test("Zweitfaktor für Admins: ohne eigenen Zweitfaktor abgelehnt, mit Hinweis, der Haken geht zurück", async ({ page }) => {
  await signIn(page);
  await page.goto("/settings/security");
  const box = page.locator("#adminTotpRequired");
  await expect(box).not.toBeChecked();
  await box.click();                         // not check(): the refusal unticks it at once, which check() would take for a failed click
  await expect(toasts(page).last()).toContainText("Zuerst für das eigene Konto einen Zweitfaktor einrichten");
  await expect(box).not.toBeChecked();
  expect((await (await page.request.get("/api/settings")).json()).admin_totp_required).toBeFalsy();
});

test("Zweitfaktor bestätigen: ein leeres Feld sagt „Code eingeben“ und sendet nichts", async ({ page }) => {
  await signIn(page);
  const sent: string[] = [];
  await page.route("**/api/auth/totp/confirm", (r) => { sent.push("x"); return r.continue(); });
  await page.goto("/account");
  await page.locator("#totpBox button").first().click();
  await page.locator("#totpBox button", { hasText: "Bestätigen" }).click();
  await expect(page.locator("#totpBox .field-err")).toHaveText("Bitte den Code aus der App eingeben");
  expect(sent).toEqual([]);
  expect((await page.request.post("/api/auth/totp/confirm", { headers: OWN, data: { code: "" } })).status()).toBe(400);
});

test("Konto: „So sieht dich Hörwerk“ sehen alle", async ({ browser }) => {
  const mia = await family(browser);
  await mia.goto("/account");
  await expect(mia.getByText("So sieht dich Hörwerk")).toBeVisible();
  await expect(mia.locator("#whoami")).toContainText("Deine Adresse");
  await mia.context().close();
});

test("Eigenes ntfy-Thema: nicht geladen = gesperrt mit „Erneut versuchen“; ohne Server nichts zu speichern", async ({ page }) => {
  await signIn(page);
  let mode: "fail" | "noserver" | "ok" = "fail";
  const puts: unknown[] = [];
  await page.route("**/api/auth/prefs", (r) => {
    const req = r.request();
    if (req.method() === "PUT") { puts.push(req.postDataJSON()); return r.fulfill({ json: { ok: true } }); }
    if (mode === "fail") return r.fulfill({ status: 500, json: { error: "Testfehler" } });
    return r.fulfill({ json: { ntfy_topic: "mein-thema", ntfy_server: mode === "ok", theme: "auto", paper: "warm", hidden: [] } });
  });
  await page.goto("/account");
  await expect(page.locator("#myTopicLoadErr")).toBeVisible();
  await expect(page.locator("#myTopicLoadErr")).toContainText("Testfehler");
  await expect(page.locator("#myTopic")).toBeDisabled();
  await expect(page.locator("#myTopicSave")).toBeDisabled();
  mode = "noserver";
  await page.locator("#myTopicRetry").click();
  await expect(page.locator("#myTopicLoadErr")).toBeHidden();
  await expect(page.locator("#myTopic")).toHaveValue("mein-thema");
  await expect(page.locator("#myTopicSave")).toBeDisabled();
  mode = "ok";
  await page.reload();
  await expect(page.locator("#myTopic")).toBeEnabled();
  await expect(page.locator("#myTopicSave")).toBeEnabled();
  await page.locator("#myTopicSave").click();
  await expect(toasts(page).last()).toHaveText("Gespeichert");
  expect(puts).toEqual([{ ntfy_topic: "mein-thema" }]);
});

test("Eigene Benachrichtigungen: gezeigt und gespeichert wird nur, was der Admin eingerichtet hat", async ({ page }) => {
  await signIn(page);
  const ways = { ntfy_server: false, telegram: true };
  const sent: unknown[] = [];
  await page.route("**/api/auth/prefs", (r) => {
    if (r.request().method() === "PUT") { sent.push(r.request().postDataJSON()); return r.fulfill({ json: { ok: true } }); }
    return r.fulfill({ json: { ntfy_topic: "mein-thema", telegram_chat: "815", ...ways, theme: "auto", paper: "warm", hidden: [] } });
  });
  await page.route("**/api/auth/prefs/test", (r) => { sent.push(r.request().postDataJSON()); return r.fulfill({ json: { ok: true, message: "Testnachricht über Telegram gesendet" } }); });
  await page.goto("/account");
  await expect(page.locator("#myChat")).toHaveValue("815");
  await expect(page.locator("#myTopic")).toBeHidden();
  await page.locator("#myChat").fill("816");
  await page.locator("#myTopicTest").click();
  await expect(toasts(page).last()).toHaveText("✓ Testnachricht über Telegram gesendet");
  await page.locator("#myTopicSave").click();
  await expect(toasts(page).last()).toHaveText("Gespeichert");
  expect(sent).toEqual([{ telegram_chat: "816" }, { telegram_chat: "816" }]);
  ways.ntfy_server = true;
  await page.reload();
  await expect(page.locator("#myTopic")).toHaveValue("mein-thema");
  await expect(page.locator("#myTopicSave")).toBeEnabled();
  await page.locator("#myTopicSave").click();
  await expect.poll(() => sent.length).toBe(3);
  expect(sent[2]).toEqual({ ntfy_topic: "mein-thema", telegram_chat: "815" });
  ways.telegram = false;
  await page.reload();
  await expect(page.locator("#myTopic")).toBeEnabled();
  await expect(page.locator("#myChat")).toBeHidden();
});

test("Abmelden: schlägt es fehl, bleibt die Seite stehen und sagt es", async ({ page }) => {
  await signIn(page);
  await page.route("**/api/auth/logout", (r) => r.fulfill({ status: 500, json: { error: "Testfehler" } }));
  await page.goto("/account");
  await page.locator("#logoutBtn").click();
  await expect(toasts(page).last()).toContainText("Abmelden hat nicht geklappt");
  await expect(page).toHaveURL(/\/account$/);
  expect((await page.request.get("/api/auth/me")).status()).toBe(200);
});

test("Abgelaufene Anmeldung: zurück zur Anmeldung mit ?next= und einem Hinweis, danach wieder auf der Seite", async ({ page }) => {
  await signIn(page);
  await page.goto("/settings/general");
  await expect(page.locator("#settingsForm button[type=submit]")).toBeEnabled();
  await page.context().clearCookies();
  await page.locator("#settingsForm button[type=submit]").click({ noWaitAfter: true });
  await expect(page).toHaveURL(/\/login\?expired=1&next=%2Fsettings%2Fgeneral$/);
  await expect(page.locator("#loginError")).toContainText("abgelaufen");
  await page.locator("#loginForm [name=name]").fill(ADMIN.name);
  await page.locator("#loginForm [name=password]").fill(ADMIN.password);
  await page.locator("#loginForm button[type=submit]").click();
  await expect(page).toHaveURL(/\/settings\/general$/);
});

test("Live-Verbindung weg: nach 10 s kommt der Hinweis, auch wenn der Browser ständig neu versucht", async ({ page }) => {
  test.setTimeout(60_000);
  await signIn(page);
  await page.route("**/api/events*", (r) => r.abort("failed"));
  await page.goto("/books");
  await expect(toasts(page).filter({ hasText: "Live-Verbindung unterbrochen" })).toHaveCount(1, { timeout: 25_000 });
});

test("Technische Fehlertexte: 500 ohne JSON und eine leere 200-Antwort stehen in Worten da", async ({ page }) => {
  await signIn(page);
  await page.addInitScript(() => localStorage.setItem("br:bookFilter", '"library"'));
  const answer = { current: { status: 500, contentType: "text/plain", body: "Internal Server Error" } };
  await page.route(/\/api\/library\/books\?/, (r) => r.fulfill(answer.current));
  await page.goto("/books");
  await expect(page.locator("body")).toContainText("Hörwerk hat einen Fehler gemeldet – bitte noch einmal versuchen");
  await expect(page.locator("body")).not.toContainText(/HTTP 500/);
  answer.current = { status: 200, contentType: "application/json", body: "" };
  await page.reload();
  await expect(page.locator("body")).toContainText("Die Antwort von Hörwerk war unvollständig");
  await expect(page.locator("body")).not.toContainText(/Cannot read|undefined|is not iterable/);
});

test("Willkommen: der Hinweis zur Suche passt zum Layout (unten am Handy, oben links am Computer)", async ({ browser }) => {
  for (const [size, expected] of [[{ width: 390, height: 800 }, "Unten auf Suchen tippen."], [{ width: 1280, height: 900 }, "Oben links auf Suchen tippen."]] as const) {
    const mia = await family(browser, size);
    await mia.goto("/discover");
    await expect(mia.locator("#welcomeSearch")).toHaveText(`Ein bestimmtes Hörbuch? ${expected}`);
    await mia.context().close();
  }
});

test("Hörbücher: die leere Aufträge-Liste behauptet nicht, es gäbe keine Hörbücher", async ({ page }) => {
  await signIn(page);
  await page.route(/\/api\/audiobooks(\?.*)?$/, (r) => r.fulfill({ json: { enabled: true, inbox: "/inbox", library: "/audiobooks",
    inbox_ok: true, library_ok: true, last_scan: 1, scan_note: "", waiting: [], jobs: [], review: 0 } }));
  await page.goto("/books");
  await expect(page.locator("#bookList .empty")).toHaveText("Keine Aufträge. Lege einen Ordner in den Eingang, dann erscheint er hier.");
});

test("Englisch: „an audiobook“", async ({ page }) => {
  const catalog = await (await page.request.get("/i18n/en.json")).json() as Record<string, string>;
  expect(Object.values(catalog).filter((v) => /\ba audiobook/i.test(v))).toEqual([]);
});

test("Konten: jede Aktion ist ohne seitliches Scrollen erreichbar – Karten, wo es eng ist, sonst die Tabelle", async ({ page }) => {
  await signIn(page);
  await page.request.post("/api/users", { headers: OWN, data: { name: "Großmutter Annemarie", password: MIA.password, quota: 1000 } });   // the widest: a limit of its own
  try {
    for (const language of ["de", "en"]) {
      await page.request.put("/api/settings", { headers: OWN, data: { language } });
      for (const width of [390, 780, 1024, 1220, 1280, 1920]) {
        await page.setViewportSize({ width, height: 776 });
        await page.goto("/settings/users");
        await page.locator("#userRows tr td").first().waitFor();
        const out = await page.locator("#userRows").evaluate((body) => {
          const wrap = body.closest<HTMLElement>(".table-wrap")!;
          const box = wrap.getBoundingClientRect();
          return {
            scrolls: wrap.scrollWidth - wrap.clientWidth,
            cut: [...body.querySelectorAll<HTMLElement>("button, input:not([hidden]), select")].filter((c) => {
              const r = c.getBoundingClientRect();
              return !r.width || r.left < box.left - 1 || r.right > Math.min(box.right, window.innerWidth) + 1;
            }).map((c) => c.title || c.textContent || c.getAttribute("aria-label")),
            table: getComputedStyle(body.closest("table")!).display === "table",
          };
        });
        expect([out.scrolls, out.cut], `${language} ${width} px`).toEqual([0, []]);
        expect(out.table, `${language}: table at ${width} px`).toBe(width >= 1920);
      }
    }
  } finally {
    await page.request.put("/api/settings", { headers: OWN, data: { language: "de" } });
  }
});
