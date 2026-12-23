import { expect, test, type Page } from "@playwright/test";
import { readFileSync, readdirSync } from "node:fs";

// Found in production: a password manager filled the login into the key fields of the settings and the text fields
// before them – saved, the address of Audiobookshelf was a login name and its token gone. So no key field invites it,
// what is no address is refused at its field, and before a changed address takes a key along the page asks.

declare const live: { ok: boolean };
declare const router: { asking: boolean };

const ADMIN = { name: "admin", password: "E2E-Admin-Kaffee-1" };
const OWN = { "X-Requested-With": "Hoerwerk" };
const SOURCES = "#sourcesForm";
const FORM = "#settingsForm";

async function open(page: Page, path: string): Promise<string[]> {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error" && !/status of (400|500)|net::ERR_FAILED|Failed to load resource/.test(m.text())) errors.push(m.text());
  });
  const res = await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } });
  expect(res.status()).toBe(200);
  await page.goto(path);
  await expect.poll(() => page.evaluate(() => live.ok), { message: "Live-Verbindung" }).toBe(true);
  return errors;
}

async function loaded(page: Page): Promise<void> {
  await expect(page.locator(`${SOURCES}[aria-busy=true], ${FORM}[aria-busy=true]`)).toHaveCount(0);
}

const put = async (page: Page, path: string, data: unknown): Promise<void> => {
  expect((await page.request.put(path, { headers: OWN, data })).status()).toBe(200);
};
const get = async (page: Page, path: string) => (await page.request.get(path)).json();
const empty = { on: false, indexers: [], sab: { url: "", apikey: "", category: "" }, abs: { url: "", token: "", library: "" },
  plex: { url: "", token: "", section: "", empty_trash: false } };
const NO_NTFY = { url: "", topic: "", user: "", token: "", password: "" };
// services that are not there: the connection test after a save fails at once
const ABS = "http://127.0.0.1:18341", NTFY = "http://127.0.0.1:18342";
const save = (page: Page, form = SOURCES) => page.locator(`${form} button[type=submit]`).click();
const confirm = (page: Page) => page.locator("#confirmDialog");

test.describe.configure({ mode: "serial" });
test.afterEach(async ({ page }) => {
  await page.request.post("/api/auth/login", { headers: OWN, data: { ...ADMIN, remember: false } });
  await put(page, "/api/sources", empty);
  await put(page, "/api/notify", NO_NTFY);
});

/** Password fields of a sign-in or account form keep what password managers need. */
const ACCOUNT_FIELDS: Record<string, string> = { pwOld: "current-password", pwNew: "new-password", pwNew2: "new-password" };

/** Every password field on the page that is no account form and still invites a password manager. */
const inviting = (page: Page) => page.locator("input[type=password]").evaluateAll((all, account: Record<string, string>) =>
  (all as HTMLInputElement[]).filter((i) => {
    if (i.id in account) return i.autocomplete !== account[i.id];
    // the password typed to confirm a change of the own account
    if (i.closest("#viewAccount") && i.autocomplete === "current-password") return false;
    return i.autocomplete !== "new-password" || !i.hasAttribute("data-1p-ignore") || !i.hasAttribute("data-bwignore")
      || i.dataset.lpignore !== "true" || i.dataset.formType !== "other";
  }).map((i) => i.name || i.id || i.closest("label")?.textContent?.trim() || i.outerHTML), ACCOUNT_FIELDS);

test("Einstellungen: Schlüsselfelder laden Passwortmanager nicht zum Ausfüllen ein", async ({ page }) => {
  await open(page, "/settings/downloads");
  await put(page, "/api/sources", empty);
  await put(page, "/api/sources", { ...empty, abs: { url: ABS, token: "t", library: "l" } });
  for (const section of ["health", "general", "library", "convert", "downloads", "transfers", "services", "discover", "notify",
    "users", "security", "logs"]) {
    await page.goto(`/settings/${section}`);
    await loaded(page);
    if (section === "downloads") await expect(page.locator("#indexerRows .indexer-row").first()).toBeAttached();
    expect(await inviting(page), section).toEqual([]);
  }
  // the own account: linking the Audiobookshelf account takes the password of another service
  await page.goto("/account");
  await expect(page.locator("#listenBox input[type=password]")).toBeAttached();
  expect(await inviting(page), "account").toEqual([]);
});

test("Jedes Passwortfeld aus dem Skript kommt aus secretInput oder gehört zu Anmeldung und Konto", async () => {
  // a field made by hand would forget the attributes above; the sign-in page and the own account keep theirs
  const own = readdirSync("frontend/src").filter((f) => f.endsWith(".ts")).flatMap((f) =>
    readFileSync(`frontend/src/${f}`, "utf8").split("\n").filter((l) => /type: "password"|\.type = "password"/.test(l))
      .filter((l) => !/current-password|\.\.\.NO_FILL/.test(l)).map((l) => `${f}: ${l.trim()}`));
  expect(own).toEqual([]);
});

test("Eine Adresse, die keine ist, wird am Feld gemeldet – und nichts gespeichert", async ({ page }) => {
  const errors = await open(page, "/settings/services");
  await loaded(page);
  for (const [name, port] of [["abs_url", "13378"], ["plex_url", "32400"]]) {
    const input = page.locator(`${SOURCES} [name=${name}]`);
    await input.fill("Anmeldename");
    await save(page);
    await expect(input).toHaveAttribute("aria-invalid", "true");
    await expect(input).toBeFocused();
    await expect(page.locator(`${SOURCES} .field-err`)).toHaveText(`Bitte die ganze Adresse angeben, zum Beispiel http://tower:${port}`);
    expect((await get(page, "/api/sources")).abs.url).toBe("");
    await input.fill("");
  }
  await page.goto("/settings/downloads");
  await loaded(page);
  await page.locator("#downloadsOn").check();
  const sab = page.locator(`${SOURCES} [name=sab_url]`);
  await sab.fill("tower");
  await save(page);
  await expect(sab).toHaveAttribute("aria-invalid", "true");
  await sab.fill("");
  const row = page.locator("#indexerRows .indexer-row").first();
  await row.locator("[name=url]").fill("indexer");
  await save(page);
  await expect(row.locator("[name=url]")).toHaveAttribute("aria-invalid", "true");
  await expect(page.locator(`${SOURCES} .field-err`)).toContainText("https://indexer.example/api");
  await row.locator("[name=url]").fill("");
  await page.locator(".prowlarr-box summary").click();
  await page.locator("#prowlarrUrl").fill("prowlarr");
  await page.locator("#prowlarrKey").fill("x");
  await page.locator("#prowlarrGo").click();
  await expect(page.locator("#prowlarrUrl")).toHaveAttribute("aria-invalid", "true");
  await expect(page.locator(".prowlarr-box .field-err")).toContainText("http://tower:9696");
  expect((await get(page, "/api/sources")).indexers).toEqual([]);
  // the wrong text in the address of Prowlarr does not hold up saving the rest
  await save(page);
  await expect.poll(async () => (await get(page, "/api/sources")).on).toBe(true);
  await page.goto("/settings/notify");
  await loaded(page);
  const ntfy = page.locator(`${FORM} [name=ntfy_url]`);
  await ntfy.fill("Anmeldename");
  await save(page, FORM);
  await expect(ntfy).toHaveAttribute("aria-invalid", "true");
  await expect(page.locator(`${FORM} .field-err`)).toContainText("https://ntfy.sh");
  expect((await get(page, "/api/notify")).url).toBe("");
  expect(errors).toEqual([]);
});

test("Geht durch eine neue Adresse ein Schlüssel verloren, wird vorher gefragt", async ({ page }) => {
  const errors = await open(page, "/settings/services");
  await put(page, "/api/sources", { ...empty, abs: { url: ABS, token: "geheim", library: "lib1" } });
  await page.reload();
  await loaded(page);
  const url = page.locator(`${SOURCES} [name=abs_url]`);
  const abs = async () => (await get(page, "/api/sources")).abs;
  await url.fill("http://127.0.0.1:18343");
  await save(page);
  await expect(confirm(page)).toContainText("Audiobookshelf: Die Adresse ändert sich");
  await confirm(page).locator("button[value=cancel]").click();
  expect((await abs()).url).toBe(ABS);
  expect((await abs()).token_set).toBe(true);
  await expect(url).toHaveValue("http://127.0.0.1:18343");                 // what was typed stays
  await save(page);
  await confirm(page).locator("button[value=ok]").click();
  await expect.poll(async () => (await abs()).url).toBe("http://127.0.0.1:18343");
  expect((await abs()).token_set).toBe(false);
  await loaded(page);
  // the same server written differently, and a new key typed with a new address: no question
  await put(page, "/api/sources", { ...empty, abs: { url: ABS, token: "geheim", library: "lib1" } });
  await page.reload();
  await loaded(page);
  await url.fill("127.0.0.1:18341/");
  await save(page);
  await expect.poll(async () => (await abs()).url).toBe("127.0.0.1:18341/");
  expect((await abs()).token_set).toBe(true);
  await expect(confirm(page)).toBeHidden();
  await url.fill("http://127.0.0.1:18343");
  await page.locator(`${SOURCES} [name=abs_token]`).fill("neu");
  await save(page);
  await expect.poll(async () => (await abs()).url).toBe("http://127.0.0.1:18343");
  await expect(confirm(page)).toBeHidden();
  expect(errors).toEqual([]);
});

test("ntfy: auch der Testknopf fragt, bevor eine neue Adresse das Token löscht", async ({ page }) => {
  const errors = await open(page, "/settings/notify");
  await put(page, "/api/notify", { url: NTFY, topic: "familie", token: "geheim" });
  await page.reload();
  await loaded(page);
  const ntfy = async () => get(page, "/api/notify");
  const url = page.locator(`${FORM} [name=ntfy_url]`);
  await url.fill("http://127.0.0.1:18344");
  for (const button of [page.locator("#notifyTestBtn"), page.locator(`${FORM} button[type=submit]`)]) {
    await button.click();
    await expect(confirm(page)).toContainText("ntfy: Die Adresse ändert sich");
    await confirm(page).locator("button[value=cancel]").click();
    expect(await ntfy()).toMatchObject({ url: NTFY, token_set: true });
  }
  await save(page, FORM);
  await confirm(page).locator("button[value=ok]").click();
  await expect.poll(async () => (await ntfy()).url).toBe("http://127.0.0.1:18344");
  expect((await ntfy()).token_set).toBe(false);
  expect(errors).toEqual([]);
});

test("Anmeldung über einen Anbieter: eine andere Adresse ohne neues Secret wird erst nachgefragt", async ({ page }) => {
  const errors = await open(page, "/settings/security");
  const sent: Record<string, unknown>[] = [];
  const stored = { name: "", issuer: "https://auth.invalid", client_id: "a", secret_set: true, allowed_group: "", admin_group: "",
    create: false, match_name: false, only: false, configured: true, off: false, linked: 0, redirect_uri: "x" };
  await page.route("**/api/sso", (r) => {
    if (r.request().method() === "GET") return r.fulfill({ json: stored });
    const body = r.request().postDataJSON();
    sent.push(body);
    return r.fulfill({ json: body.preview ? { dropped: ["SSO"] } : stored });
  });
  await page.route("**/api/sso/check", (r) => r.fulfill({ status: 400, json: { error: "nicht erreichbar", field: "issuer" } }));
  await page.reload();
  await expect(page.locator("#ssoIssuer")).toHaveValue("https://auth.invalid");
  await page.locator("#ssoIssuer").fill("https://other.invalid");
  await page.locator("#ssoSave").click();
  await expect(confirm(page)).toContainText("SSO: Die Adresse ändert sich");
  await confirm(page).locator("button[value=cancel]").click();
  expect(sent.map((b) => !!b.preview)).toEqual([true]);
  await page.locator("#ssoSave").click();
  await confirm(page).locator("button[value=ok]").click();
  await expect.poll(() => sent.map((b) => !!b.preview)).toEqual([true, true, false]);
  expect(errors).toEqual([]);
});

test("Der Platzhalter im Schlüsselfeld ist in jeder Breite ganz zu lesen", async ({ page }) => {
  await open(page, "/settings/downloads");
  const saved = { ...empty, on: true, indexers: [{ name: "Erfunden", url: "https://indexer.example/api", apikey: "k" }],
    sab: { url: "http://127.0.0.1:18345", apikey: "k" }, abs: { url: "http://127.0.0.1:18346", token: "k" }, plex: { url: "http://127.0.0.1:18347", token: "k" } };
  for (const [state, sources] of [["leer", { ...empty, on: true }], ["gespeichert", saved]] as const) {
    await put(page, "/api/sources", sources);
    for (const language of ["de", "en"]) {
      await put(page, "/api/settings", { language });
      for (const [at, fields] of [["/settings/downloads", 2], ["/settings/services", 2]] as const) {
        await page.goto(at);
        await loaded(page);
        // the widest of the usual system fonts: which one a computer has is not up to us
        await page.addStyleTag({ content: ':root { --sans: "DejaVu Sans", Verdana, sans-serif !important; }' });
        for (const width of [390, 780, 1024, 1220, 1280, 1440]) {
          await page.setViewportSize({ width, height: 776 });
          const seen = await page.locator("#sourcesForm input[type=password]:not(#prowlarrKey):visible").evaluateAll((all) =>
            (all as HTMLInputElement[]).map((i) => {
              const style = getComputedStyle(i);
              const pen = document.createElement("canvas").getContext("2d")!;
              pen.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
              const room = i.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
              return { field: i.name, text: i.placeholder, over: Math.ceil(pen.measureText(i.placeholder).width - room) };
            }));
          expect(seen.filter((f) => f.over > 0 || !f.text), `${at}, ${state}, ${language} at ${width} px`).toEqual([]);
          expect(seen.length, `${at}, ${state}`).toBeGreaterThanOrEqual(state === "leer" && at.endsWith("downloads") ? 1 : fields);
        }
      }
    }
  }
  await put(page, "/api/settings", { language: "de" });
});
