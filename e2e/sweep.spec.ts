import { devices, expect, test, type Browser, type Page } from "@playwright/test";

// The whole app, page by page: as admin and as a family account, on a wide screen and on a phone, in German and in
// English. Every page has to come up without an error in the console, without a failed request, without anything
// wider than the screen, without "undefined", "NaN" or an unfilled {placeholder}, without a duplicate id, with every
// visible field and button named and every picture loaded – and every settings form has to keep what was typed, say
// what went wrong and claim nothing when an action of the settings fails. It runs on whatever the other files left behind (a library,
// accounts, requests), so it asserts nothing about the data itself.
//
// CI runs the click-through tests in three parts at the same time (.github/workflows/docker.yml): @pages after the files
// that leave a library behind, @refusals alone, and everything else.

declare function recorded(text: string): string;    // core.ts, in the page

const OWN = { "X-Requested-With": "Hoerwerk" };
const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const FAMILY = { name: "Rundgang", password: "Gelbe-Kanne-58!" };
const PHONE = { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, userAgent: devices["iPhone 13"].userAgent };
const WIDE = { viewport: { width: 1280, height: 900 } };
const SMALL_DESKTOP = { viewport: { width: 1024, height: 768 } };

const SETTINGS = ["health", "general", "library", "convert", "downloads", "transfers", "services", "discover", "notify",
  "users", "security", "logs"];
const ADMIN_PAGES = ["/books", "/search", "/discover", "/requests", "/account", "/stats", "/settings",
  ...SETTINGS.map((s) => `/settings/${s}`)];
const FAMILY_PAGES = ["/discover", "/search", "/requests", "/account", "/stats"];

/** What a page shows that it should not – collected while it is open. */
function watch(page: Page): { problems: string[]; quiet: () => Promise<void> } {
  const problems: string[] = [];
  let busy = 0;
  let last = Date.now();
  const own = (url: string): boolean => url.startsWith(new URL(page.url() || "http://x").origin) && !url.includes("/api/events");
  page.on("request", (r) => { if (own(r.url())) { busy++; last = Date.now(); } });
  page.on("requestfinished", (r) => { if (own(r.url())) { busy--; last = Date.now(); } });
  page.on("requestfailed", (r) => {
    if (!own(r.url())) return;
    busy--;
    last = Date.now();
    if (r.failure()?.errorText !== "net::ERR_ABORTED") problems.push(`request failed: ${r.method()} ${new URL(r.url()).pathname} (${r.failure()?.errorText})`);
  });
  page.on("response", (r) => {
    if (r.status() >= 400 && own(r.url())) problems.push(`HTTP ${r.status()}: ${r.request().method()} ${new URL(r.url()).pathname}`);
  });
  page.on("pageerror", (e) => problems.push(`exception: ${e.message}`));
  page.on("console", (m) => { if (m.type() === "error" && !m.text().startsWith("Failed to load resource")) problems.push(`console: ${m.text()}`); });
  // no request of the page's own in flight for half a second (the live connection stays open on purpose)
  const quiet = async (): Promise<void> => {
    await expect.poll(() => busy <= 0 && Date.now() - last > 500, { timeout: 20_000, message: "the page keeps loading" }).toBe(true);
  };
  return { problems, quiet };
}

async function signIn(browser: Browser, who: { name: string; password: string }, options: object) {
  const ctx = await browser.newContext(options);
  const page = await ctx.newPage();
  const seen = watch(page);
  const res = await page.request.post("/api/auth/login", { headers: OWN, data: { ...who, remember: false } });
  expect(res.status(), `sign in as ${who.name}`).toBe(200);
  return { ctx, page, ...seen };
}

/** Everything wrong with the page as it is shown now (runs in the page). */
function inspect(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const out: string[] = [];
    const shown = (el: Element): boolean => {
      if (!(el instanceof HTMLElement || el instanceof SVGElement) || el.closest("[hidden], template, dialog:not([open])")) return false;
      const r = el.getBoundingClientRect();
      const s = getComputedStyle(el);
      return r.width > 0 && r.height > 0 && s.visibility !== "hidden" && s.display !== "none" && Number(s.opacity) > 0;
    };
    const name = (el: Element): string => {
      const id = el.id ? `#${el.id}` : "";
      const cls = typeof el.className === "string" && el.className ? `.${el.className.trim().split(/\s+/).join(".")}` : "";
      return `${el.tagName.toLowerCase()}${id}${cls}`.slice(0, 80);
    };
    // wider than the screen: the page scrolls sideways
    const width = window.innerWidth;
    if (document.documentElement.scrollWidth > width + 1) {
      const wide = [...document.querySelectorAll("body *")]
        .filter((el) => shown(el) && el.getBoundingClientRect().right > width + 1)
        .filter((el) => !el.parentElement || el.parentElement.getBoundingClientRect().right <= width + 1)
        .slice(0, 4).map(name);
      out.push(`wider than the screen (${document.documentElement.scrollWidth} px > ${width} px): ${wide.join(", ")}`);
    }
    // text that must never be shown: a value that went missing, a placeholder nobody filled in
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    const english = document.documentElement.lang === "en";
    const german = /\b(Einstellungen|Speichern|Abbrechen|Bitte|gespeichert|Hörbücher|Anfragen|Entdecken|Suchen|Protokoll|Bibliothek|Eingang|nicht|keine|Keine|noch|wird|werden|für|über|Für|Über)\b/;
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const text = (node.textContent || "").trim();
      const parent = node.parentElement;
      if (!text || !parent || parent.closest("code, pre, kbd, script, style, textarea, .user-text") || !shown(parent)) continue;
      if (/\bundefined\b|\bNaN\b|\[object \w+\]|^null$|\{[a-z_]+(:\d+)?\}/.test(text)) out.push(`shows "${text.slice(0, 80)}" (${name(parent)})`);
      // a log line stays in the language it was written in
      if (english && german.test(text) && !parent.closest(".log-text")) out.push(`German in the English page: "${text.slice(0, 80)}" (${name(parent)})`);
    }
    // ids are unique – labels, aria references and the scripts rely on it
    const ids = new Map<string, number>();
    for (const el of document.querySelectorAll("[id]")) ids.set(el.id, (ids.get(el.id) || 0) + 1);
    for (const [id, n] of ids) if (n > 1) out.push(`id "${id}" ${n} times`);
    // every field and every button says what it is
    for (const el of document.querySelectorAll("input:not([type=hidden]), select, textarea")) {
      if (!shown(el)) continue;
      const f = el as HTMLInputElement;
      const named = (f.labels && f.labels.length > 0) || f.getAttribute("aria-label") || f.getAttribute("aria-labelledby") || f.title || f.placeholder;
      if (!named) out.push(`field without a name: ${name(el)}${f.name ? `[name=${f.name}]` : ""}`);
    }
    for (const el of document.querySelectorAll("button, a[href], [role=button], [role=tab]")) {
      if (!shown(el)) continue;
      const named = (el.textContent || "").trim() || el.getAttribute("aria-label") || el.getAttribute("aria-labelledby") || el.getAttribute("title") || el.querySelector("img[alt]:not([alt=''])");
      if (!named) out.push(`button or link without a name: ${name(el)}`);
    }
    // pictures that did not load
    for (const img of document.querySelectorAll("img")) {
      if (shown(img) && img.complete && img.naturalWidth === 0 && img.getAttribute("src")) out.push(`picture not loaded: ${img.getAttribute("src")?.slice(0, 80)}`);
    }
    return out;
  });
}

/** The views inside a page (status filters): each shows other parts, so each is looked at too. */
const VIEWS: Record<string, string> = { "/books": "#bookFilter .chip", "/requests": "#requestFilter .chip" };

/** The views on show, by name ("Bibliothek 2" → "Bibliothek") – not by position: an empty one goes as soon as another
 *  is open, and the ones after it move up. */
async function viewsOf(page: Page, path: string): Promise<string[]> {
  if (!VIEWS[path]) return [];
  return (await page.locator(`${VIEWS[path]}:visible`).allTextContents()).map((s) => s.replace(/[\s\d.,]+$/, "").trim());
}

/** Opens a view; false when it is empty and no longer on show. */
async function openView(page: Page, path: string, view: string): Promise<boolean> {
  const at = (await viewsOf(page, path)).indexOf(view);
  if (at < 0) return false;
  await page.locator(`${VIEWS[path]}:visible`).nth(at).click();
  return true;
}

async function sweep(page: Page, pages: string[], seen: { problems: string[]; quiet: () => Promise<void> }, label: string): Promise<string[]> {
  const found: string[] = [];
  const look = async (where: string): Promise<void> => {
    await seen.quiet();
    await page.waitForTimeout(150);            // a frame for what the answers render
    const issues = [...seen.problems, ...(await inspect(page))];
    found.push(...issues.map((i) => `${label} ${where}: ${i}`));
    seen.problems.length = 0;
  };
  for (const path of pages) {
    seen.problems.length = 0;
    await page.goto(path);
    await look(path);
    for (const view of await viewsOf(page, path)) {
      if (await openView(page, path, view)) await look(`${path} [${view}]`);
    }
  }
  return found;
}


let familyMade = false;
async function ensureFamily(page: Page): Promise<void> {
  if (familyMade) return;
  const res = await page.request.post("/api/users", { headers: OWN, data: { ...FAMILY, role: "user" } });
  expect([200, 400, 409], await res.text()).toContain(res.status());     // 400/409: there from an earlier run
  familyMade = true;
}

test("Rundgang: jede Seite als Admin – breit, schmal und am Handy – ohne Fehler, Überbreite oder Lücken", { tag: "@pages" }, async ({ browser }) => {
  test.setTimeout(300_000);
  const found: string[] = [];
  for (const [label, options] of [["wide", WIDE], ["1024", SMALL_DESKTOP], ["phone", PHONE]] as const) {
    const { ctx, page, problems, quiet } = await signIn(browser, ADMIN, options);
    await ensureFamily(page);
    const users = await (await page.request.get("/api/users")).json() as { users: { id: number }[] };
    const extra = [`/stats/${users.users[0].id}`, ...(label === "phone" ? ["/more"] : [])];
    found.push(...await sweep(page, [...ADMIN_PAGES, ...extra], { problems, quiet }, `admin ${label}`));
    await ctx.close();
  }
  expect(found).toEqual([]);
});

test("Rundgang: jede Seite als Familienkonto, breit und am Handy", { tag: "@pages" }, async ({ browser }) => {
  test.setTimeout(180_000);
  const found: string[] = [];
  const admin = await signIn(browser, ADMIN, WIDE);
  await ensureFamily(admin.page);
  await admin.ctx.close();
  for (const [label, options] of [["wide", WIDE], ["phone", PHONE]] as const) {
    const { ctx, page, problems, quiet } = await signIn(browser, FAMILY, options);
    found.push(...await sweep(page, [...FAMILY_PAGES, ...(label === "phone" ? ["/more"] : [])], { problems, quiet }, `family ${label}`));
    // the admin's pages lead back to the start, without an error on the way
    for (const path of ["/books", "/settings/general", "/settings/users"]) {
      problems.length = 0;
      await page.goto(path);
      await quiet();
      expect(page.url(), `${path} as a family account`).toMatch(/\/discover$/);
      found.push(...problems.map((p) => `family ${label} ${path}: ${p}`));
    }
    await ctx.close();
  }
  expect(found).toEqual([]);
});

test("Rundgang auf Englisch: kein deutscher Rest, keine Lücken", { tag: "@pages" }, async ({ browser }) => {
  test.setTimeout(300_000);
  const found: string[] = [];
  const admin = await signIn(browser, ADMIN, WIDE);
  expect((await admin.page.request.put("/api/settings", { headers: OWN, data: { language: "en" } })).status()).toBe(200);
  try {
    // notes the server wrote down while German was set are shown in English, their values kept
    await admin.page.goto("/books");
    expect(await admin.page.evaluate(() => [
      "Verworfen – schon in der Bibliothek: Erika Muster/Neues Buch",
      "Entdecken: Deutschlandfunk Kultur nicht erreichbar: dlf.example: Verbindung abgelehnt",
      "Wartet auf das Hörbuch – sobald es im Eingang liegt, wird es zugeordnet",
      "Something the catalog does not know",
    ].map((text) => recorded(text)))).toEqual([
      "Discarded – already in the library: Erika Muster/Neues Buch",
      "Discover: Deutschlandfunk Kultur not reachable: dlf.example: Connection refused",
      "Waiting for the audiobook – as soon as it is in the inbox, it is matched",
      "Something the catalog does not know",
    ]);
    found.push(...await sweep(admin.page, ADMIN_PAGES, admin, "admin en"));
    await ensureFamily(admin.page);
    const family = await signIn(browser, FAMILY, PHONE);
    found.push(...await sweep(family.page, [...FAMILY_PAGES, "/more"], family, "family en phone"));
    await family.ctx.close();
  } finally {
    expect((await admin.page.request.put("/api/settings", { headers: OWN, data: { language: "de" } })).status()).toBe(200);
    await admin.ctx.close();
  }
  expect(found).toEqual([]);
});

test("Menü an den Umbruchstellen: alle Punkte untereinander, linksbündig und 40 px hoch", { tag: "@pages" }, async ({ browser }) => {
  // a smaller window, a split screen, a tablet held upright: the sidebar starts at 780 px
  for (const width of [780, 834, 900]) {
    for (const who of [ADMIN, FAMILY]) {
      if (who === FAMILY) { const admin = await signIn(browser, ADMIN, WIDE); await ensureFamily(admin.page); await admin.ctx.close(); }
      const { ctx, page } = await signIn(browser, who, { viewport: { width, height: 700 } });
      await page.goto("/discover");
      const rows = await page.locator("nav.tabs > a:visible").evaluateAll((links) => links.map((a) => {
        const box = a.getBoundingClientRect(), icon = a.querySelector("svg")!.getBoundingClientRect();
        return { name: a.textContent!.trim(), left: Math.round(box.left), icon: Math.round(icon.left), height: Math.round(box.height) };
      }));
      expect(rows.length, `menu at ${width} px`).toBeGreaterThan(2);
      for (const row of rows) {
        expect(row.height, `${row.name} at ${width} px`).toBe(40);
        expect([row.left, row.icon], `${row.name} at ${width} px`).toEqual([rows[0].left, rows[0].icon]);
      }
      await ctx.close();
    }
  }
});

test("Rundgang im Dunkeln: jede Seite ohne Fehler", { tag: "@pages" }, async ({ browser }) => {
  test.setTimeout(180_000);
  const { ctx, page, problems, quiet } = await signIn(browser, ADMIN, { ...WIDE, colorScheme: "dark" });
  const found = await sweep(page, ADMIN_PAGES, { problems, quiet }, "admin dark");
  await ctx.close();
  expect(found).toEqual([]);
});

/** A value the field accepts that differs from what it holds now. */
function another(type: string, value: string): string {
  if (type === "number") return String((Number(value) || 0) + 1);
  if (type === "url") return "https://pruefung.example";
  if (type === "email") return "pruefung@example.org";
  return `${value}x`.slice(0, 60);
}

test("Speichern schlägt fehl: jede Aktion der Einstellungen behält die Eingabe, sagt es und meldet keinen Erfolg", { tag: "@refusals" }, async ({ browser }) => {
  test.setTimeout(600_000);
  const { ctx, page, problems, quiet } = await signIn(browser, ADMIN, WIDE);
  const MESSAGE = "Prüffehler: der Server hat nicht gespeichert";
  let sent = 0;
  await page.route("**/api/**", (r) => {
    if (r.request().method() === "GET" || r.request().url().includes("/api/events")) { reads++; return r.continue(); }
    sent++;
    return r.fulfill({ status: 500, json: { error: MESSAGE } });
  });
  let reads = 0;
  // what saves, creates, changes or tries something – not what only opens, copies, filters or signs out
  const ACTION = /speichern|anlegen|erstellen|ändern|übernehmen|hinzufügen|testen|prüfen|senden|anwenden|zusammenführen|leeren|abschalten/i;
  const SUCCESS = /gespeichert|saved|erledigt|übernommen|angelegt|erstellt|erfolgreich|funktioniert|gesendet|geändert|hinzugefügt/i;
  const found: string[] = [];
  let actions = 0;
  for (const path of ADMIN_PAGES) {
    await page.goto(path);
    await quiet();
    const count = await page.locator("button:visible").filter({ hasText: ACTION }).count();
    for (let i = 0; i < count; i++) {
      if (i > 0) { await page.goto(path); await quiet(); }      // each action on a fresh page
      const button = page.locator("button:visible").filter({ hasText: ACTION }).nth(i);
      if (!(await button.count()) || !(await button.isEnabled())) continue;
      const label = ((await button.textContent()) || "").trim();
      actions++;
      // the first field next to it gets a new value: it has to survive the failure
      const hasField = await button.evaluate((b) => {
        const box = b.closest("fieldset, form, dialog, .card, section") || document.body;
        const field = [...box.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("input, textarea")].find((f) =>
          f.getClientRects().length > 0 && !f.disabled && !f.readOnly && !["checkbox", "radio", "file", "hidden", "range", "color"].includes(f.type));
        field?.setAttribute("data-sweep", "1");
        return !!field;
      });
      const field = page.locator("[data-sweep]");
      let typed = "";
      if (hasField) {
        typed = another((await field.getAttribute("type")) || "text", await field.inputValue());
        await field.fill(typed);
      }
      const before = sent;
      const readBefore = reads;
      await button.click();
      const ok = page.locator("dialog[open] button[value=ok]");
      if (await ok.isVisible().catch(() => false)) await ok.click();     // "really?" – yes
      await page.waitForTimeout(600);
      await quiet();
      const where = `${path} "${label}"`;
      if (hasField) {
        if (!(await field.count())) found.push(`${where}: the field that was typed into is gone`);
        else if ((await field.inputValue()) !== typed) found.push(`${where}: what was typed is gone ("${typed}" → "${await field.inputValue()}")`);
      }
      const toasts = (await page.locator(".toast-item").allTextContents()).join(" | ");
      if (SUCCESS.test(toasts) && !toasts.includes(MESSAGE)) found.push(`${where}: claims success although it failed: "${toasts}"`);
      if (sent > before) {
        if (!(await page.getByText(MESSAGE).first().isVisible().catch(() => false))) found.push(`${where}: the error of the server is not shown`);
      } else if (reads > readBefore && !hasField) {
        // only looked something up again (a check, a reload): it shows the answer, there is nothing to keep
      } else {
        // nothing sent: a field error, a message or the browser's own check has to say why
        const said = toasts.length > 0 || await page.locator(".field-err:visible, [aria-invalid=true]:visible").count() > 0
          || await page.evaluate(() => [...document.querySelectorAll(":invalid")].some((el) => !(el instanceof HTMLFormElement || el instanceof HTMLFieldSetElement) && el.getClientRects().length > 0));
        if (!said) found.push(`${where}: nothing was sent and nothing says why`);
      }
      await page.locator(".toast-item").evaluateAll((els) => els.forEach((e) => e.remove()));
      await page.keyboard.press("Escape");
    }
  }
  await ctx.close();
  // a floor, so the sweep cannot quietly stop finding the actions (the own ntfy topic's two buttons are locked
  // without an ntfy server, as in these tests)
  expect(actions, "actions in the settings").toBeGreaterThan(13);
  expect(found).toEqual([]);
  expect(problems.filter((p) => !p.includes("500") && !p.includes(MESSAGE))).toEqual([]);
});

test("Sofort gespeicherte Schalter: schlägt das Speichern fehl, zeigen sie wieder den alten Stand und sagen es", { tag: "@refusals" }, async ({ browser }) => {
  test.setTimeout(600_000);
  const { ctx, page, problems, quiet } = await signIn(browser, ADMIN, WIDE);
  const MESSAGE = "Prüffehler: der Server hat nicht gespeichert";
  let sent = 0;
  await page.route("**/api/**", (r) => {
    if (r.request().method() === "GET" || r.request().url().includes("/api/events")) return r.continue();
    sent++;
    return r.fulfill({ status: 500, json: { error: MESSAGE } });
  });
  const found: string[] = [];
  let instant = 0;
  // a page, or one of its views (a status filter); false when that view is empty by now
  const open = async (path: string, view: string): Promise<boolean> => {
    await page.goto(path);
    await quiet();
    if (view && !(await openView(page, path, view))) return false;
    await quiet();
    return true;
  };
  const places: [string, string][] = [];
  for (const path of ADMIN_PAGES) {
    places.push([path, ""]);
    if (!VIEWS[path]) continue;
    await open(path, "");
    for (const view of await viewsOf(page, path)) places.push([path, view]);
  }
  for (const [path, view] of places) {
    if (!(await open(path, view))) continue;
    // where each switch and choice sits, so it is found again after the page drew itself anew
    const spots = await page.evaluate(() => {
      const spot = (el: Element): string => {
        const parts: string[] = [];
        for (let e: Element | null = el; e && e !== document.body; e = e.parentElement) {
          if (e.id) { parts.unshift(`#${CSS.escape(e.id)}`); break; }
          const same = [...(e.parentElement?.children || [])].filter((c) => c.tagName === e!.tagName);
          parts.unshift(`${e.tagName.toLowerCase()}:nth-of-type(${same.indexOf(e) + 1})`);
        }
        return parts.join(" > ");
      };
      return [...document.querySelectorAll<HTMLInputElement | HTMLSelectElement>("input[type=checkbox], select")]
        .filter((f) => f.getClientRects().length > 0 && !f.disabled && (f instanceof HTMLInputElement || f.options.length > 1))
        .slice(0, 40).map(spot);
    });
    for (const spot of spots) {
      if (!(await open(path, view))) break;
      const ctl = page.locator(spot).first();
      if (!(await ctl.isVisible().catch(() => false)) || !(await ctl.isEnabled())) continue;
      const isBox = (await ctl.getAttribute("type")) === "checkbox";
      const was = isBox ? String(await ctl.isChecked()) : await ctl.inputValue();
      const before = sent;
      if (isBox) await ctl.click();
      else {
        const other = await ctl.evaluate((s: HTMLSelectElement) => [...s.options].find((o) => !o.disabled && o.value !== s.value)?.value ?? null);
        if (other === null) continue;
        await ctl.selectOption(other);
      }
      const ok = page.locator("dialog[open] button[value=ok]");
      if (await ok.isVisible().catch(() => false)) await ok.click();
      await page.waitForTimeout(600);
      await quiet();
      if (sent === before) continue;            // a part of a form, a filter, a view: saved later or not at all
      instant++;
      const where = `${path}${view ? ` [${view}]` : ""} ${spot}`;
      const now = page.locator(spot).first();
      const shows = !(await now.count()) ? "(gone)" : isBox ? String(await now.isChecked()) : await now.inputValue();
      if (shows !== was) found.push(`${where}: shows "${shows}" although saving failed (stored: "${was}")`);
      if (!(await page.getByText(MESSAGE).first().isVisible().catch(() => false))) found.push(`${where}: the error of the server is not shown`);
      const toasts = (await page.locator(".toast-item").allTextContents()).join(" | ");
      if (/gespeichert|saved|eingeschaltet|ausgeschaltet|jetzt/i.test(toasts.replace(MESSAGE, ""))) found.push(`${where}: claims success: "${toasts}"`);
      await page.keyboard.press("Escape");
    }
  }
  await ctx.close();
  expect(instant, "switches that save at once").toBeGreaterThan(4);
  expect(found).toEqual([]);
  expect(problems.filter((p) => !p.includes("500") && !p.includes(MESSAGE))).toEqual([]);
});

test("Lesezeichen: jede Seite führt über die Anmeldung genau dorthin zurück", { tag: "@pages" }, async ({ browser }) => {
  test.setTimeout(300_000);
  const admin = await signIn(browser, ADMIN, WIDE);
  const users = await (await admin.page.request.get("/api/users")).json() as { users: { id: number }[] };
  await admin.ctx.close();
  const found: string[] = [];
  for (const path of [...ADMIN_PAGES, `/stats/${users.users[0].id}`, "/more"]) {
    const ctx = await browser.newContext(PHONE);
    const page = await ctx.newPage();
    await page.goto(path);
    await expect(page, path).toHaveURL(/\/login\?next=/);
    const form = page.locator("#loginForm");
    await form.locator("input[name=name]").fill(ADMIN.name);
    await form.locator("input[name=password]").fill(ADMIN.password);
    await form.locator("button[type=submit]").click();
    await page.waitForURL((u) => !u.pathname.startsWith("/login"));
    const landed = new URL(page.url()).pathname;
    if (landed !== path) found.push(`${path}: landed on ${landed}`);
    await ctx.close();
  }
  expect(found).toEqual([]);
});

test("Server scheitert beim Laden: keine Seite lädt ewig, behauptet Falsches oder schweigt", { tag: "@refusals" }, async ({ browser }) => {
  test.setTimeout(300_000);
  const { ctx, page, problems, quiet } = await signIn(browser, ADMIN, WIDE);
  const MESSAGE = "Prüffehler: der Server konnte nicht liefern";
  // what the page asks once it is open fails – the page itself, the account and the texts still come
  let failing = false;
  let failed = 0;
  await page.route("**/api/**", (r) => {
    if (!failing || r.request().url().includes("/api/events")) return r.continue();
    failed++;
    return r.fulfill({ status: 500, json: { error: MESSAGE } });
  });
  const found: string[] = [];
  // each page as it opens, and each of its views as it is switched to
  const places: [string, string][] = [];
  for (const path of ADMIN_PAGES) {
    places.push([path, ""]);
    if (!VIEWS[path]) continue;
    await page.goto(path);
    await quiet();
    for (const view of await viewsOf(page, path)) places.push([path, view]);
  }
  for (const [path, view] of places) {
    failing = false;
    await page.goto(view ? path : "/discover");
    await quiet();
    failing = true;
    const before = failed;
    if (!view) await page.goto(path);
    else if (!(await openView(page, path, view))) continue;
    await quiet();
    await page.waitForTimeout(1500);               // what shows "loading" has had its chance to end
    const where = view ? `${path} [${view}]` : path;
    const shown = await page.evaluate(() => {
      const visible = (el: Element): boolean => el.getClientRects().length > 0 && !el.closest("[hidden], dialog:not([open])");
      return {
        loading: [...document.querySelectorAll(".skeleton, [aria-busy=true]")].filter(visible).length,
        text: document.body.innerText,
      };
    });
    if (shown.loading) found.push(`${where}: still loading (${shown.loading} placeholders)`);
    if (/Lade …|Lädt …/.test(shown.text)) found.push(`${where}: says "Lade …" although nothing comes`);
    if (/nicht eingerichtet|ist leer|Noch nichts|Keine Einträge/.test(shown.text)) {
      found.push(`${where}: claims something it cannot know: "${shown.text.match(/[^\n]*(nicht eingerichtet|ist leer|Noch nichts|Keine Einträge)[^\n]*/)?.[0]}"`);
    }
    if (failed > before && !shown.text.includes(MESSAGE)) found.push(`${where}: the failure is not mentioned`);
    await page.locator(".toast-item").evaluateAll((els) => els.forEach((e) => e.remove()));
  }
  failing = false;
  await ctx.close();
  expect(found).toEqual([]);
  expect(problems.filter((p) => !p.includes("500") && !p.includes(MESSAGE))).toEqual([]);
});

test("Rundgang durch die Vorschau „Ordner verschieben“: breit und am Handy, deutsch und englisch", { tag: "@pages" }, async ({ browser }) => {
  const long = "Ein sehr langer Autorenname, Und Noch Ein Name - Übersetzer/Eine lange Reihe mit vielen Wörtern/01 - Ein Titel, der nicht enden will";
  const items = [
    { path: long, target: "Ein sehr langer Autorenname/Ein Titel", title: "Ein Titel", reasons: ["translator"], conflict: null },
    { path: "A/B", target: "C/D", title: "B", reasons: ["translator"], conflict: { code: "exists", other: long } },
    { path: "E/F", target: "", title: "F", reasons: ["flat"], conflict: { code: "swapped", other: "" } },
  ];
  const found: string[] = [];
  const admin = await signIn(browser, ADMIN, WIDE);
  try {
    for (const language of ["de", "en"]) {
      expect((await admin.page.request.put("/api/settings", { headers: OWN, data: { language } })).status()).toBe(200);
      for (const [label, options] of [["wide", WIDE], ["phone", PHONE]] as const) {
        const { ctx, page, problems, quiet } = await signIn(browser, ADMIN, options);
        await page.route("**/api/library/folders", (r) => r.fulfill({ json: { items } }));
        await page.goto("/books");
        await page.evaluate(() => (window as unknown as { previewFolders: () => Promise<void> }).previewFolders());
        await expect(page.locator("#foldersDialog .folder-move")).toHaveCount(3);
        await quiet();
        found.push(...[...problems, ...(await inspect(page))].map((i) => `${language} ${label}: ${i}`));
        await ctx.close();
      }
    }
  } finally {
    expect((await admin.page.request.put("/api/settings", { headers: OWN, data: { language: "de" } })).status()).toBe(200);
    await admin.ctx.close();
  }
  expect(found).toEqual([]);
});
