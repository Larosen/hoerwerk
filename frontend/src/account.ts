"use strict";
// ------------------------------------------------------------------------- //
// Own account (/account: password, devices, sign out) and – for admins – the user list (/settings/users)
// and sign-in & security (/settings/security: second factor rule, blocked addresses, the OpenID Connect provider)
// ------------------------------------------------------------------------- //
interface SessionInfo { id: string; created: number; last_seen: number; ip: string; agent: string }
interface UserInfo {
  id: number; name: string; role: "admin" | "user"; perms: Record<string, boolean>; quota: number | null;
  disabled: boolean; last_login: number | null; last_seen?: number | null; origin?: string; sso?: boolean; sso_made?: boolean;
}
interface SsoConfig {
  issuer: string; client_id: string; secret_set: boolean; name: string; create: boolean; admin_group: string;
  allowed_group: string; match_name: boolean; only: boolean; configured: boolean; off: boolean; redirect_uri: string; linked: number;
}
const PERM_KEYS = ["see_all_requests", "auto_approve", "interactive_search"];

function deviceName(agent: string): string {
  const os = /iPhone|iPad/.test(agent) ? "iOS" : /Android/.test(agent) ? "Android" : /Mac OS/.test(agent) ? "macOS"
    : /Windows/.test(agent) ? "Windows" : /Linux/.test(agent) ? "Linux" : "";
  const browser = /Firefox\//.test(agent) ? "Firefox" : /Edg\//.test(agent) ? "Edge" : /Chrome\//.test(agent) ? "Chrome"
    : /Safari\//.test(agent) ? "Safari" : "";
  return [browser, os].filter(Boolean).join(" · ") || t("Unbekanntes Gerät");
}

const THEME_CARDS: { mode: ThemeMode; name: () => string; hint: () => string }[] = [
  { mode: "auto", name: () => t("Automatisch"), hint: () => t("Folgt dem Gerät") },
  { mode: "auto-oled", name: () => t("Automatisch · OLED"), hint: () => t("Tagsüber hell, abends echtes Schwarz") },
  { mode: "light", name: () => t("Hell"), hint: () => t("Papier") },
  { mode: "dark", name: () => t("Dunkel"), hint: () => t("Abend") },
  { mode: "oled", name: () => t("OLED"), hint: () => t("Nacht – echtes Schwarz") },
];

const PAPER_CARDS: { paper: PaperTone; name: () => string; hint: () => string }[] = [
  { paper: "warm", name: () => t("Warmes Papier"), hint: () => t("Leicht vergilbt, wie bisher") },
  { paper: "linen", name: () => t("Leinen"), hint: () => t("Heller und weniger gelb") },
];

/** Colour world: cards with a preview, the paper of the light colours, and whether the choice counts for the account
 *  or only for this device. */
function renderDisplay(): void {
  const mode = hwTheme.mode(), paper = hwTheme.paper(), scope = hwTheme.scope();
  const save = async (change: () => Promise<void>): Promise<void> => {
    try { await change(); renderDisplay(); } catch (e) { toast(errMsg(e), true); }
  };
  const card = (on: boolean, pv: string, name: string, hint: string, pick: () => Promise<void>): HTMLElement => el("button", {
    type: "button", class: "themecard", "aria-pressed": String(on), onclick: () => { void save(pick); },
  }, el("span", { class: "pv " + pv }, el("i"), el("i"), el("i")), el("span", {}, el("b", {}, name), el("small", {}, hint)));
  const cards = $("#themeCards");
  cards.classList.toggle("linen", paper === "linen");          // the light previews on the paper in use
  cards.replaceChildren(...THEME_CARDS.map((c) =>
    card(c.mode === mode, "pv-" + c.mode, c.name(), c.hint(), () => hwTheme.set(c.mode, scope))));
  $("#paperCards").replaceChildren(...PAPER_CARDS.map((c) =>
    card(c.paper === paper, "pv-paper pv-" + c.paper, c.name(), c.hint(), () => hwTheme.setPaper(c.paper, scope))));
  const radio = (where: "device" | "account", title: string, hint: string): HTMLElement => el("button", {
    type: "button", class: "radio" + (scope === where ? " on" : ""), role: "radio", "aria-checked": String(scope === where),
    onclick: () => { void save(() => hwTheme.set(mode, where)); },
  }, el("span", { class: "dot" }), el("span", {}, el("b", {}, title), el("span", { class: "d" }, hint)));
  $("#themeScope").replaceChildren(
    radio("account", t("Alle meine Geräte"), t("iPhone, iPad und Mac zeigen dieselbe Farbwelt – sie wird in deinem Konto gespeichert.")),
    radio("device", t("Nur dieses Gerät"), t("Zum Beispiel OLED auf dem iPhone und Hell am Mac.")));
}

/** How to put Hörwerk on the iPhone home screen – the steps only where they help (iPhone/iPad, not yet installed). */
function renderInstall(): void {
  const box = $("#installBox");
  const standalone = window.matchMedia("(display-mode: standalone)").matches || (navigator as { standalone?: boolean }).standalone === true;
  const ios = /iPhone|iPad|iPod/.test(navigator.userAgent) || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
  if (standalone) { box.replaceChildren(el("p", { class: "install-done" }, icon("check"), t("Hörwerk läuft gerade als App."))); return; }
  if (!ios) {
    box.replaceChildren(el("p", { class: "muted small" }, t("Hörwerk lässt sich als App auf den Home-Bildschirm legen: auf dem iPhone und iPad in Safari über Teilen → Zum Home-Bildschirm, in Chrome über das Menü → App installieren.")));
    return;
  }
  // **bold** marks the words to look for on screen – one sentence per step, so it translates as a whole
  const rich = (text: string): (string | HTMLElement)[] => text.split("**").map((part, i) => (i % 2 ? el("b", {}, part) : part));
  box.replaceChildren(
    el("p", { class: "muted small" }, t("So liegt Hörwerk auf dem Home-Bildschirm – ohne Adressleiste, wie eine App:")),
    el("ol", { class: "install-steps" },
      el("li", {}, ...rich(t("Hörwerk in **Safari** öffnen (nicht in einer anderen App)."))),
      el("li", {}, ...rich(t("Unten auf **Teilen** tippen – das Quadrat mit dem Pfeil nach oben."))),
      el("li", {}, ...rich(t("Nach unten wischen und **Zum Home-Bildschirm** wählen."))),
      el("li", {}, ...rich(t("Oben rechts auf **Hinzufügen** tippen.")))),
    el("p", { class: "muted small" }, t("Danach startet Hörwerk mit eigenem Symbol im Vollbild.")));
}

/** The own ntfy topic and the own Telegram chat: the fields are locked until the stored values are known – saving a field
 *  that never loaded would wipe it. When loading fails, a retry is offered. Only the ways the admin has set up are
 *  shown; without any there is nothing to save. */
async function loadPrefs(): Promise<void> {
  const topic = $<HTMLInputElement>("#myTopic"), chat = $<HTMLInputElement>("#myChat");
  const save = $<HTMLButtonElement>("#myTopicSave"), test = $<HTMLButtonElement>("#myTopicTest");
  const failed = $("#myTopicLoadErr");
  failed.hidden = true;
  topic.disabled = chat.disabled = save.disabled = test.disabled = true;
  try {
    const p = await api<{ ntfy_topic: string; ntfy_server: boolean; telegram_chat?: string; telegram?: boolean }>("GET", "/api/auth/prefs");
    topic.value = p.ntfy_topic;
    chat.value = p.telegram_chat || "";
    $("#myTopicField").hidden = !p.ntfy_server && !!p.telegram;
    $("#myChatField").hidden = !p.telegram;
    topic.disabled = !p.ntfy_server;
    chat.disabled = !p.telegram;
    save.disabled = test.disabled = !p.ntfy_server && !p.telegram;
    topic.title = save.title = test.title = save.disabled ? t("Der Admin hat noch keine Benachrichtigungen eingerichtet") : "";
  } catch (e) {
    $("#myTopicLoadMsg").textContent = t("Das eigene Thema konnte nicht geladen werden: {error}", { error: errMsg(e) });
    failed.hidden = false;
  }
}

/** What is typed in for the own notifications – only the ways that are set up. */
function myNotify(): Record<string, string> {
  const topic = $<HTMLInputElement>("#myTopic"), chat = $<HTMLInputElement>("#myChat");
  return { ...(topic.disabled ? {} : { ntfy_topic: topic.value }), ...(chat.disabled ? {} : { telegram_chat: chat.value }) };
}

async function openAccount(): Promise<void> {
  renderDisplay();
  renderInstall();
  try {
    const me = await api<{ name: string; role: string; sessions: SessionInfo[]; session: string;
      connection?: { ip: string; peer: string; proxied: boolean; trusted: boolean; https: boolean } }>("GET", "/api/auth/me");
    const c = me.connection;
    if (c) {
      const fact = (k: string, v: string, bad = false): HTMLElement[] => [el("dt", {}, k), el("dd", { class: bad ? "bad" : "" }, v)];
      $("#whoami").replaceChildren(
        ...fact(t("Deine Adresse"), c.ip),
        ...fact(t("Verbindung"), c.proxied ? (c.trusted ? t("über Reverse-Proxy {peer} (vertrauenswürdig)", { peer: c.peer })
          : t("über {peer} – nicht in TRUSTED_PROXIES, die echte Adresse fehlt", { peer: c.peer })) : t("Direkt"), c.proxied && !c.trusted),
        ...fact("HTTPS", c.https ? t("Ja") : t("Nein")));
    }
    $("#accountTitle").textContent = `${me.name} · ${me.role === "admin" ? t("Admin") : t("Nutzer")}`;
    ownPassword = (me as { own_password?: boolean }).own_password !== false;
    $("#pwFieldset").hidden = !ownPassword;
    renderTotp(!!(me as { totp?: boolean }).totp);
    renderSsoAccount((me as { sso?: { name: string; linked: boolean; made: boolean } }).sso);
    void loadPrefs();
    $("#sessionList").replaceChildren(...me.sessions.map((s) => el("li", {},
      el("span", {}, el("b", {}, deviceName(s.agent)), " ", el("span", { class: "muted small" }, `${s.ip} · ${fmtAgo(s.last_seen)}`)),
      s.id === me.session ? el("span", { class: "pill" }, t("Dieses Gerät"))
        : el("button", { type: "button", class: "btn small ghost", onclick: async () => {
          try { await api("POST", "/api/auth/sessions/end", { id: s.id }); } catch (e) { toast(errMsg(e), true); return; }
          openAccount();
        } }, t("Abmelden")))));
  } catch (e) { toast(errMsg(e), true); }
}

// -- sign-in through a provider (OpenID Connect) ---------------------------------
/** "Konto": link the own account to the provider once – afterwards the button on the login page is enough. */
function renderSsoAccount(sso?: { name: string; linked: boolean; made: boolean }): void {
  $("#ssoAccount").hidden = !sso;
  if (!sso) return;
  const box = $("#ssoAccountBox");
  const params = new URLSearchParams(location.search);
  if (params.get("sso") === "linked") toast(t("Mit {name} verbunden", { name: sso.name }));
  if (params.get("sso_error")) toast(params.get("sso_error") === "taken"
    ? t("Dieses Konto beim Anbieter ist schon mit einem anderen Hörwerk-Konto verbunden.")
    : t("Das Verbinden hat nicht geklappt – die Einzelheiten stehen im Protokoll."), true);
  if (params.has("sso") || params.has("sso_error")) history.replaceState(null, "", location.pathname);
  if (sso.linked) {
    box.replaceChildren(el("p", { class: "ok-text" }, icon("check"), t("Verbunden – du kannst dich mit {name} anmelden.", { name: sso.name })),
      sso.made ? el("p", { class: "muted small" }, t("Dieses Konto wurde bei der ersten Anmeldung über {name} angelegt.", { name: sso.name }))
        : el("button", { type: "button", class: "btn small", onclick: async () => {
          if (!(await confirmBox(t("Verbindung mit {name} lösen? Danach meldest du dich wieder mit deinem Passwort an.", { name: sso.name }), t("Lösen")))) return;
          try { await api("DELETE", "/api/auth/sso/link"); toast(t("Verbindung gelöst")); openAccount(); } catch (e) { toast(errMsg(e), true); }
        } }, t("Verbindung lösen")));
    return;
  }
  box.replaceChildren(el("p", { class: "muted small" }, t("Einmal verbinden, danach reicht auf der Anmeldeseite der Knopf „Anmelden mit {name}“.", { name: sso.name })),
    el("button", { type: "button", class: "btn small", onclick: async () => {
      try { location.href = (await api<{ url: string }>("POST", "/api/auth/sso/link")).url; } catch (e) { toast(errMsg(e), true); }
    } }, t("Mit {name} verbinden", { name: sso.name })));
}

/** Einstellungen → Anmeldung & Sicherheit: the provider. The issuer is looked up as soon as it is entered (and what
 *  can be read from the provider filled in); saved is it only when the discovery document and the keys can be read.
 *  A failed save leaves everything as typed and marks the field it is about. Switching off keeps the details. */
const SSO_FIELDS: Record<string, string> = { issuer: "#ssoIssuer", client_id: "#ssoClientId" };
let ssoLookedUp = "";        // the issuer last looked up – leaving the field again does not ask twice

function ssoField(id: string): HTMLInputElement {
  return $<HTMLInputElement>(id);
}

/** While the stored provider settings are not read, the form is locked (saving empty fields would overwrite them). */
function lockSso(locked: boolean): void {
  for (const c of $("#ssoAdmin").querySelectorAll<HTMLInputElement | HTMLButtonElement>("input, button:not(.sso-retry)")) c.disabled = locked;
}

async function loadSsoAdmin(): Promise<void> {
  try {
    fillSsoAdmin(await api<SsoConfig>("GET", "/api/sso"));
    lockSso(false);
  } catch (e) {
    lockSso(true);
    const state = $("#ssoState");
    state.classList.remove("on");
    state.replaceChildren(t("Laden fehlgeschlagen: {error}", { error: errMsg(e) }), " ",
      el("button", { type: "button", class: "btn small sso-retry", onclick: () => { void loadSsoAdmin(); } }, icon("refresh"), t("Erneut versuchen")));
  }
}

/** What the provider fields showed when they were filled. */
let ssoStored: SsoConfig | null = null;
let ssoBaseline = "";

function readSsoForm(): string {
  return JSON.stringify([...$("#ssoAdmin").querySelectorAll<HTMLInputElement>("input")]
    .map((i) => (i.type === "checkbox" ? i.checked : i.value)));
}

function ssoChanged(): boolean {
  return !!ssoStored && readSsoForm() !== ssoBaseline;
}

function resetSso(): void {
  if (ssoStored) fillSsoAdmin(ssoStored);
}

function fillSsoAdmin(c: SsoConfig): void {
  for (const input of $("#ssoAdmin").querySelectorAll<HTMLInputElement>("input")) clearFieldProblem(input);
  const val = (id: string, v: string): void => { ssoField(id).value = v; };
  const box = (id: string, v: boolean): void => { ssoField(id).checked = v; };
  val("#ssoName", c.name); val("#ssoIssuer", c.issuer); val("#ssoClientId", c.client_id); val("#ssoSecret", "");
  val("#ssoAllowed", c.allowed_group); val("#ssoAdminGroup", c.admin_group);
  box("#ssoCreate", c.create); box("#ssoMatchName", c.match_name); box("#ssoOnly", c.only);
  ssoField("#ssoSecret").placeholder = c.secret_set ? t("gespeichert") : "";
  ssoStored = c;
  ssoBaseline = readSsoForm();
  ssoLookedUp = c.issuer;
  $("#ssoCheck").hidden = true;
  $("#ssoRedirect").textContent = c.redirect_uri;
  $("#ssoOff").hidden = !c.configured;
  $("#ssoForget").hidden = !(c.off && c.issuer);
  const state = $("#ssoState");
  state.classList.toggle("on", c.configured);
  state.textContent = c.configured
    ? plural(c.linked, t("Eingerichtet · 1 Konto verbunden"), t("Eingerichtet · {n} Konten verbunden", { n: c.linked }))
    : c.off && c.issuer ? t("Abgeschaltet – die Angaben bleiben gespeichert. „Speichern & prüfen“ schaltet die Anmeldung wieder ein.")
      : t("Nicht eingerichtet");
}

/** Looks the issuer up at the provider: its spelling there replaces what was typed, and the name on the button (and,
 *  at Kanidm, the client ID) are filled in where still empty. No answer there: the field is marked. */
async function checkSsoIssuer(button: HTMLElement | false = false): Promise<void> {
  const input = ssoField("#ssoIssuer");
  const issuer = input.value.trim();
  if (!issuer || (!button && issuer === ssoLookedUp)) return;
  ssoLookedUp = issuer;
  clearFieldProblem(input);
  // nothing moves while the answer is awaited – the page stays where the next click is aimed
  const line = $("#ssoCheck");
  line.hidden = true;
  line.classList.remove("ok");
  try {
    const r = await api<{ issuer: string; product: string; client_id: string }>("POST", "/api/sso/check", { issuer },
      { key: "sso-check", button, busy: t("Prüfe …") });
    if (input.value.trim() !== issuer) return;                         // typed on meanwhile
    input.value = ssoLookedUp = r.issuer;
    const fill = (field: HTMLInputElement, value: string): void => {
      if (field.value.trim() || !value) return;
      field.value = value;
      clearFieldProblem(field);
    };
    fill(ssoField("#ssoName"), r.product);
    fill(ssoField("#ssoClientId"), r.client_id);
    line.hidden = false;
    line.classList.add("ok");
    line.replaceChildren(icon("check"), r.product
      ? t("{product} antwortet – Anmeldeseite und Schlüssel sind erreichbar.", { product: r.product })
      : t("Der Anbieter antwortet – Anmeldeseite und Schlüssel sind erreichbar."));
  } catch (e) {
    if (!isSuperseded(e) && input.value.trim() === issuer) fieldProblem(input, errMsg(e), !!button);
  }
}

async function saveSsoAdmin(): Promise<void> {
  const v = (id: string): string => ssoField(id).value.trim();
  const c = (id: string): boolean => ssoField(id).checked;
  for (const input of $("#ssoAdmin").querySelectorAll<HTMLInputElement>("input")) clearFieldProblem(input);
  // the two things without which nothing works – said at the field, before anything is sent
  if (!v("#ssoIssuer")) { fieldProblem(ssoField("#ssoIssuer"), t("Bitte den Aussteller angeben – die Adresse des Anbieters, z. B. https://auth.example.de")); return; }
  if (!v("#ssoClientId")) { fieldProblem(ssoField("#ssoClientId"), t("Bitte die Client-ID angeben")); return; }
  const body = {
    name: v("#ssoName"), issuer: v("#ssoIssuer"), client_id: v("#ssoClientId"), client_secret: v("#ssoSecret"),
    allowed_group: v("#ssoAllowed"), admin_group: v("#ssoAdminGroup"),
    create: c("#ssoCreate"), match_name: c("#ssoMatchName"), only: c("#ssoOnly"),
  };
  try {
    // another provider must not get the saved client secret: it is deleted then, asked first
    if (ssoStored?.secret_set && body.issuer !== ssoStored.issuer
      && !(await mayDropKeys((await api<{ dropped: string[] }>("PUT", "/api/sso", { ...body, preview: true })).dropped))) return;
    const saved = await api<SsoConfig>("PUT", "/api/sso", body);
    fillSsoAdmin(saved);
    toast(t("Gespeichert – die Anmeldung über {name} ist eingerichtet", { name: saved.name || "SSO" }));
  } catch (e) {
    // the fields stay as typed: only the one the answer is about is marked
    const id = e instanceof ApiError ? SSO_FIELDS[e.field] : undefined;
    if (id) fieldProblem(ssoField(id), errMsg(e)); else toast(errMsg(e), true);
  }
}

async function switchSsoOff(): Promise<void> {
  if (!(await confirmBox(t("Anmeldung über den Anbieter abschalten? Verbundene Konten melden sich dann wieder mit Passwort an. Die Angaben bleiben gespeichert."), t("Abschalten")))) return;
  try {
    fillSsoAdmin(await api<SsoConfig>("PUT", "/api/sso", { off: true }));
    toast(t("Anmeldung über den Anbieter abgeschaltet"));
  } catch (e) { toast(errMsg(e), true); }
}

async function forgetSso(): Promise<void> {
  if (!(await confirmBox(t("Die gespeicherten Angaben des Anbieters löschen, auch das Client-Secret? Verbindungen von Konten bleiben und gelten wieder, sobald derselbe Anbieter eingerichtet ist."), t("Löschen")))) return;
  try {
    fillSsoAdmin(await api<SsoConfig>("PUT", "/api/sso", { off: true, forget: true }));
    toast(t("Angaben des Anbieters gelöscht"));
  } catch (e) { toast(errMsg(e), true); }
}

/** Copy to the clipboard – over plain http (LAN) browsers refuse that, then the text is selected for copying by hand. */
async function copyText(node: HTMLElement, done: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(node.textContent || "");
    toast(done);
  } catch {
    const range = document.createRange();
    range.selectNodeContents(node);
    getSelection()?.removeAllRanges();
    getSelection()?.addRange(range);
    toast(t("Markiert – jetzt kopieren"));
  }
}

/** Einstellungen → Anmeldung & Sicherheit: what the page shows. */
function loadSecurity(): void {
  void loadBlocked();
  void loadSsoAdmin();
  api<Settings>("GET", "/api/settings")
    .then((s) => { $<HTMLInputElement>("#adminTotpRequired").checked = !!s.admin_totp_required; })
    .catch(() => { /* stays as it is */ });
}

async function changePassword(): Promise<void> {
  const old = $<HTMLInputElement>("#pwOld"), pw = $<HTMLInputElement>("#pwNew"), pw2 = $<HTMLInputElement>("#pwNew2");
  // nothing is sent for an empty field (the server would count it as a wrong password)
  for (const input of [old, pw, pw2]) clearFieldProblem(input);
  const empty = [old, pw, pw2].find((input) => !input.value);
  if (empty) { fieldProblem(empty, t("Bitte ausfüllen")); return; }
  if (pw.value !== pw2.value) { fieldProblem(pw2, t("Die Passwörter stimmen nicht überein")); return; }
  try {
    await api("POST", "/api/auth/password", { old: old.value, new: pw.value });
    old.value = pw.value = pw2.value = "";
    toast(t("Passwort geändert – andere Geräte sind abgemeldet"));
    openAccount();
  } catch (e) { toast(errMsg(e), true); }
}

async function logout(): Promise<void> {
  // only when the server confirmed: otherwise the login page would send the still valid session straight back
  try { await api("POST", "/api/auth/logout"); } catch (e) {
    toast(t("Abmelden hat nicht geklappt – du bist noch angemeldet: {error}", { error: errMsg(e) }), true);
    return;
  }
  location.replace("/login");
}

// -- second factor ------------------------------------------------------------
/** The key for the authenticator app and the confirmation. `proof` (password and a current code) when a second factor
 *  exists already and is replaced. */
async function beginTotpSetup(box: HTMLElement, proof?: { password?: string; code: string }): Promise<void> {
  try {
    const s = await api<{ secret: string; uri: string }>("POST", "/api/auth/totp/setup", proof);
    const code = el("input", { inputmode: "numeric", placeholder: t("6 Ziffern"), "aria-label": t("Code aus der App"), maxlength: "7",
      autocomplete: "one-time-code", class: "code" });
    box.replaceChildren(
      el("p", { class: "small" }, t("In der Authenticator-App ein Konto hinzufügen – auf dem Handy über den Link, sonst den Schlüssel abtippen:")),
      el("p", {}, el("a", { href: s.uri }, t("In der App öffnen")), " · ", el("code", { class: "secret" }, s.secret.replace(/(.{4})/g, "$1 ").trim())),
      ...(proof ? [el("p", { class: "muted small" }, t("Ersetzt den bisherigen Schlüssel; andere Geräte müssen sich danach neu anmelden. Der Code muss vom neuen Schlüssel stammen."))] : []),
      el("div", { class: "row gap" }, code, el("button", { type: "button", class: "btn small primary", onclick: async () => {
        if (!code.value.trim()) { fieldProblem(code, t("Bitte den Code aus der App eingeben")); return; }
        try { await api("POST", "/api/auth/totp/confirm", { code: code.value.replace(/\s/g, "") }); toast(t("Zweitfaktor aktiv")); renderTotp(true); }
        catch (e) { toast(errMsg(e), true); }
      } }, t("Bestätigen"))));
    code.focus();
  } catch (e) { toast(errMsg(e), true); }
}

/** Whether this account has a password of its own (one made by single sign-on has none: only the code is asked). */
let ownPassword = true;

/** Password and code for changing the second factor; nothing is sent (and counted as a wrong try) while one is empty. */
function factorProof(pw: HTMLInputElement, code: HTMLInputElement): { password?: string; code: string } | null {
  for (const input of [pw, code]) clearFieldProblem(input);
  if (ownPassword && !pw.value) { fieldProblem(pw, t("Bitte ausfüllen")); return null; }
  const digits = code.value.replace(/\s/g, "");
  if (!digits) { fieldProblem(code, t("Bitte den Code aus der App eingeben")); return null; }
  return { ...(ownPassword ? { password: pw.value } : {}), code: digits };
}

function renderTotp(active: boolean): void {
  const box = $("#totpBox");
  if (active) {
    const pw = el("input", { type: "password", placeholder: t("Passwort"), autocomplete: "current-password", maxlength: "256" });
    const code = el("input", { inputmode: "numeric", placeholder: t("Code"), maxlength: "7", autocomplete: "one-time-code", class: "code" });
    box.replaceChildren(el("p", { class: "ok-text" }, icon("check"), t("Aktiv – beim Anmelden fragt Hörwerk nach dem Code aus der App.")),
      el("p", { class: "muted small" }, ownPassword ? t("Ausschalten oder einen neuen Schlüssel einrichten geht nur mit Passwort und aktuellem Code.")
        : t("Ausschalten oder einen neuen Schlüssel einrichten geht nur mit dem aktuellen Code.")),
      el("div", { class: "row gap wrap" }, ownPassword ? pw : null, code,
        el("button", { type: "button", class: "btn small", onclick: async () => {
          const proof = factorProof(pw, code);
          if (!proof) return;
          try { await api("POST", "/api/auth/totp/disable", proof); toast(t("Zweitfaktor ausgeschaltet")); renderTotp(false); }
          catch (e) { toast(errMsg(e), true); }
        } }, t("Ausschalten")),
        el("button", { type: "button", class: "btn small", onclick: () => {
          const proof = factorProof(pw, code);
          if (proof) beginTotpSetup(box, proof);
        } }, t("Neuen Schlüssel einrichten"))));
    return;
  }
  box.replaceChildren(el("p", { class: "muted small" }, t("Beim Anmelden zusätzlich ein Code aus einer Authenticator-App (z. B. Aegis, 2FAS oder Google Authenticator).")),
    el("button", { type: "button", class: "btn small", onclick: () => beginTotpSetup(box) }, t("Einrichten")));
}

/** What the admin log says for an action: the internal name or the API call ("POST /api/users") in words. */
const AUDIT_ACTIONS: Record<string, () => string> = {
  invite_accepted: () => t("Einladung angenommen"),
  upload: () => t("Hochgeladen"),
  librivox_download: () => t("LibriVox-Hörbuch geladen"),
  rematch: () => t("Neu zugeordnet"),
  wrong_edition: () => t("Falsche Ausgabe gemeldet"),
  wrong_release: () => t("Falsche Veröffentlichung gemeldet"),
  inbox_deleted: () => t("Aus dem Eingang gelöscht"),
  inbox_ignored: () => t("Im Eingang ignoriert"),
  bin_emptied: () => t("Papierkorb geleert"),
  downloads_cleared: () => t("Downloads aufgeräumt"),
  kept_other: () => t("Andere Ausgabe behalten"),
  library_chapters: () => t("Kapitel geändert"),
  library_correct: () => t("Bibliothek korrigiert"),
  library_cover: () => t("Cover geändert"),
  library_deleted: () => t("Aus der Bibliothek gelöscht"),
  library_enrich: () => t("Angaben ergänzt"),
  library_moved: () => t("Ordner verschoben"),
  library_relinked: () => t("Neu verknüpft"),
  library_trickle: () => t("Nachträglich bearbeitet"),
  listening_link: () => t("Hörkonto verknüpft"),
  listening_linked: () => t("Hörkonto verknüpft"),
  listening_merge: () => t("Hörkonten zusammengelegt"),
  listening_split: () => t("Hörkonten getrennt"),
  prowlarr_import: () => t("Quellen aus Prowlarr übernommen"),
  request_approved: () => t("Anfrage freigegeben"),
  request_declined: () => t("Anfrage abgelehnt"),
  request_deleted: () => t("Anfrage gelöscht"),
  request_grab: () => t("Veröffentlichung für Anfrage geholt"),
  request_nzb: () => t("NZB für Anfrage hochgeladen"),
  settings_export: () => t("Einstellungen exportiert"),
  settings_import: () => t("Einstellungen importiert"),
  user_purged: () => t("Anfragen eines Kontos gelöscht"),
  error: () => t("Fehler"),
};
const AUDIT_CALLS: [RegExp, () => string][] = [
  [/^POST \/api\/users$/, () => t("Konto angelegt")],
  [/^PUT \/api\/users\/\d+$/, () => t("Konto geändert")],
  [/^DELETE \/api\/users\/\d+$/, () => t("Konto gelöscht")],
  [/^DELETE \/api\/users\/\d+\/sso$/, () => t("Verbindung eines Kontos mit dem Anbieter gelöst")],
  [/^POST \/api\/invites$/, () => t("Einladung erstellt")],
  [/^POST \/api\/invites\/\d+\/revoke$/, () => t("Einladung widerrufen")],
  [/^DELETE \/api\/invites\/\d+$/, () => t("Einladung entfernt")],
  [/^(PUT|POST) \/api\/sso/, () => t("Anmeldung über einen Anbieter geändert")],
  [/^DELETE \/api\/security\/blocked$/, () => t("Gesperrte Adresse freigegeben")],
  [/^PUT \/api\/settings$/, () => t("Einstellungen geändert")],
  [/^POST \/api\/settings\/import$/, () => t("Einstellungen importiert")],
  [/^POST \/api\/notify\/telegram\/chats$/, () => t("Nach Telegram-Chats gesucht")],
  [/^(PUT|POST) \/api\/(sources|notify)/, () => t("Quellen oder Benachrichtigungen geändert")],
  [/^\w+ \/api\/requests\//, () => t("Anfrage bearbeitet")],
  [/^\w+ \/api\/(audiobooks|inbox|upload|bin|downloads)/, () => t("Auftrag oder Eingang bearbeitet")],
  [/^\w+ \/api\/(library|abs)/, () => t("Bibliothek bearbeitet")],
  [/^\w+ \/api\/listening/, () => t("Hörkonten bearbeitet")],
];
function auditWords(action: string): string {
  const known = AUDIT_ACTIONS[action];
  if (known) return known();
  const call = AUDIT_CALLS.find(([re]) => re.test(action));
  return call ? call[1]() : /^[A-Z]+ \//.test(action) ? t("Änderung durchgeführt") : action;
}

async function loadAudit(): Promise<void> {
  await loadList($("#auditList"), async () => {
    const res = await api<{ entries: { time: number; user: string; ip: string; action: string; detail: string }[] }>("GET", "/api/audit");
    $("#auditList").replaceChildren(...(res.entries.length ? res.entries.map((e) => el("li", {},
      el("span", { class: "muted small" }, new Date(e.time * 1000).toLocaleString(LANG, { dateStyle: "short", timeStyle: "short" })),
      el("b", {}, e.user), el("span", { title: e.action }, auditWords(e.action)), e.detail ? el("span", { class: "muted small" }, e.detail) : null,
      el("span", { class: "muted small" }, e.ip))) : [el("li", { class: "muted" }, t("Noch nichts."))]));
  }, { count: 3, kind: "line" });
}

// -- users (admin) ------------------------------------------------------------
function randomPassword(): string {
  const chars = "abcdefghjkmnpqrstuvwxyzABCDEFGHJKMNPQRSTUVWXYZ23456789";
  for (;;) {                                  // until it meets every rule (nearly always the first one)
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    const pw = Array.from(bytes, (b) => chars[b % chars.length]).join("").replace(/(.{4})(?=.)/g, "$1-");
    if (passwordRules(pw).every((r) => r.ok)) return pw;
  }
}

async function saveUser(id: number, changes: Record<string, unknown>): Promise<void> {
  try { await api("PUT", `/api/users/${id}`, changes); toast(t("Gespeichert")); }
  catch (e) { toast(errMsg(e), true); }
  loadUsers();
}

function userRow(u: UserInfo): HTMLTableRowElement {
  const role = el("select", { "aria-label": t("Rolle") }, el("option", { value: "user" }, t("Nutzer")), el("option", { value: "admin" }, t("Admin")));
  role.value = u.role;
  role.addEventListener("change", () => saveUser(u.id, { role: role.value }));
  // data-label: what a cell is called where each account is a card and the column heads are gone
  const perm = (key: string): HTMLTableCellElement => {
    const names: Record<string, string> = { see_all_requests: t("Alle Anfragen sehen"), auto_approve: t("Ohne Freigabe"),
      interactive_search: t("Interaktive Suche") };
    const box = el("input", { type: "checkbox", "aria-label": names[key] || key });
    box.checked = !!u.perms[key] || u.role === "admin";
    box.disabled = u.role === "admin";
    box.addEventListener("change", () => saveUser(u.id, { perms: { [key]: box.checked } }));
    return el("td", { class: "c-check", "data-label": names[key] || key }, box);
  };
  const quotaKind = el("select", { class: "quota-kind", "aria-label": t("Monatslimit") });
  const quota = el("input", { type: "number", min: "0", max: "1000", class: "quota", id: `quota-${u.id}`, hidden: true });
  setupQuota(quotaKind, quota, u.role === "admin" ? UNLIMITED : u.quota, () => {
    if (!quotaProblem(quotaKind, quota)) void saveUser(u.id, { quota: quotaValue(quotaKind, quota) });
  });
  quotaKind.disabled = u.role === "admin";       // admins have no limit
  const off = el("input", { type: "checkbox", "aria-label": t("Gesperrt") });
  off.checked = u.disabled;
  off.addEventListener("change", () => saveUser(u.id, { disabled: off.checked }));
  const isMe = typeof ME !== "undefined" && ME?.id === u.id;
  const twoFa = (u as UserInfo & { totp?: boolean }).totp
    ? el("button", { type: "button", class: "btn small ghost", title: t("Zweitfaktor zurücksetzen (z. B. Handy verloren)"), onclick: async () => {
      if (!(await confirmBox(t("Zweitfaktor von {name} ausschalten? Alle Geräte von {name} werden abgemeldet.", { name: u.name }), t("Ausschalten")))) return;
      saveUser(u.id, { totp: false });
    } }, icon("check"))
    : el("span", { class: "muted small" }, "–");
  return el("tr", {},
    el("td", { class: "c-name" }, el("b", {}, u.name), isMe ? el("span", { class: "muted small" }, " · " + t("Du")) : null,
      u.sso ? el("span", { class: "pill", title: t("Mit dem Anmeldedienst verbunden") }, "SSO") : null,
      u.origin ? el("div", { class: "muted small" }, u.sso_made ? u.origin : t("Über Einladung „{note}“", { note: u.origin })) : null),
    el("td", { class: "c-field", "data-label": t("Rolle") }, role),
    ...PERM_KEYS.map(perm),
    el("td", { class: "c-field", "data-label": t("Monatslimit") }, el("div", { class: "quota-pick" }, quotaKind, quota)),
    el("td", { class: "c-check", "data-label": t("Gesperrt") }, off),
    el("td", { class: "c-check", "data-label": "2FA" }, twoFa),
    el("td", { class: "c-field muted small", "data-label": t("Zuletzt da") }, (u.last_seen ?? u.last_login) ? fmtAgo(u.last_seen ?? u.last_login) : t("Noch nie")),
    el("td", { class: "c-act" },
      el("button", { type: "button", class: "btn small ghost", title: t("Neues Passwort setzen"), onclick: async () => {
        const pw = randomPassword();
        if (!(await confirmBox(t("Neues Passwort für {name}: {pw} – bitte weitergeben. Alle Geräte von {name} werden abgemeldet.", { name: u.name, pw }), t("Setzen")))) return;
        saveUser(u.id, { password: pw });
      } }, t("Passwort")),
      u.sso && !u.sso_made ? el("button", { type: "button", class: "btn small ghost", title: t("Verbindung mit dem Anmeldedienst lösen"), onclick: async () => {
        if (!(await confirmBox(t("Verbindung von {name} mit dem Anmeldedienst lösen?", { name: u.name }), t("Lösen")))) return;
        try { await api("DELETE", `/api/users/${u.id}/sso`); toast(t("Verbindung gelöst")); } catch (e) { toast(errMsg(e), true); }
        loadUsers();
      } }, "SSO ×") : null,
      isMe ? null : el("button", { type: "button", class: "icon-btn", title: t("Konto löschen"), onclick: () => { void deleteUser(u); } },
        icon("x"))));
}

interface PurgePlan { requests: number; open: number; books: number; shared: number; titles: string[] }

/** Delete an account – and if wanted its requests (all, or those of the last days: a sudden flood of rubbish) with
 *  the audiobooks downloaded for them. Before anything goes, it says how many requests and books that are. */
function deleteUser(u: UserInfo): Promise<void> {
  return new Promise((resolve) => {
    const choice = (value: string, checked = false): HTMLInputElement =>
      el("input", { type: "radio", name: "purgeScope", value, checked });
    const keep = choice("keep", true), all = choice("all"), recent = choice("recent");
    const days = el("input", { type: "number", min: "1", max: "3650", step: "1", value: "7", class: "quota",
      "aria-label": t("Tage") });
    const files = el("input", { type: "checkbox" });
    const filesRow = el("label", { class: "check wrap" }, files,
      el("span", {}, t("Dafür heruntergeladene Hörbücher aus der Bibliothek löschen (auch aus Audiobookshelf)")));
    const summary = el("p", { class: "muted small", "aria-live": "polite" });
    const ok = el("button", { type: "button", class: "btn primary danger" }, t("Löschen"));
    const cancel = el("button", { type: "button", class: "btn ghost" }, t("Abbrechen"));
    const scope = (): string => (recent.checked ? "recent" : all.checked ? "all" : "keep");
    const query = (): URLSearchParams => {
      const q = new URLSearchParams({ requests: scope() });
      if (scope() === "recent") q.set("days", days.value);
      return q;
    };
    let asked = 0;
    const update = async (): Promise<void> => {
      const s = scope();
      files.disabled = s === "keep";
      filesRow.classList.toggle("muted", s === "keep");
      days.disabled = s !== "recent";
      if (s === "keep") {
        summary.textContent = t("Die Anfragen bleiben ohne Namen erhalten, die Hörbücher in der Bibliothek.");
        return;
      }
      const mine = ++asked;
      summary.textContent = t("Zählt …");
      try {
        const p = await api<PurgePlan>("GET", `/api/users/${u.id}/purge?${query()}`);
        if (mine !== asked) return;                 // an older answer after a newer question
        const parts = [plural(p.requests, t("1 Anfrage"), t("{n} Anfragen", { n: p.requests }))];
        if (p.open) parts.push(t("davon {n} noch offen oder im Download", { n: p.open }));
        let text = parts.join(", ") + ".";
        if (p.books) text += " " + plural(p.books, t("1 Hörbuch kam dafür in die Bibliothek."), t("{n} Hörbücher kamen dafür in die Bibliothek.", { n: p.books }));
        if (p.shared) text += " " + plural(p.shared, t("1 Hörbuch hat auch jemand anderes angefragt – es bleibt."), t("{n} Hörbücher hat auch jemand anderes angefragt – sie bleiben.", { n: p.shared }));
        if (p.titles.length) text += " " + t("Zuletzt: {titles}", { titles: p.titles.join(" · ") });
        summary.textContent = text;
      } catch (e) { if (mine === asked) summary.textContent = errMsg(e); }
    };
    const d = el("dialog", {}, el("div", { class: "dialog-body" },
      el("h2", {}, t("Konto „{name}“ löschen", { name: u.name })),
      el("p", {}, t("Was soll mit den Anfragen von {name} passieren?", { name: u.name })),
      el("label", { class: "check" }, keep, el("span", {}, t("Behalten"))),
      el("label", { class: "check" }, all, el("span", {}, t("Alle löschen"))),
      el("label", { class: "check" }, recent, el("span", {}, t("Nur die der letzten")), days, el("span", {}, t("Tage löschen"))),
      filesRow,
      summary,
      el("div", { class: "dialog-actions" }, cancel, ok)));
    let settled = false;
    const done = (): void => {
      if (settled) return;
      settled = true;
      if (d.open) d.close();
      d.remove();
      resolve();
    };
    for (const r of [keep, all, recent]) r.addEventListener("change", () => { void update(); });
    days.addEventListener("input", () => { if (!recent.checked) recent.checked = true; void update(); });
    cancel.addEventListener("click", done);
    d.addEventListener("close", done);
    ok.addEventListener("click", async () => {
      const q = query();
      if (files.checked && !files.disabled) q.set("files", "1");
      ok.disabled = true;
      try {
        const res = await api<{ requests: number; books: number }>("DELETE", `/api/users/${u.id}?${q}`);
        toast(res.requests || res.books
          ? t("Konto {name} gelöscht – Anfragen: {requests}, Hörbücher: {books}", { name: u.name, requests: res.requests, books: res.books })
          : t("Konto {name} gelöscht", { name: u.name }));
        done();
        loadUsers();
      } catch (e) { ok.disabled = false; toast(errMsg(e), true); }
    });
    document.body.append(d);
    d.showModal();
    void update();
  });
}

// -- invitations by link (Einstellungen → Konten) ------------------------------------
interface Invite {
  id: number; token: string; note: string; created: number; created_by: string; expires: number | null;
  max_uses: number; uses: number; quota: number | null; used_by: { name: string; time: number }[];
  perms: Record<string, boolean>;
  status: "open" | "used" | "expired" | "revoked";
}
const INVITE_STATUS: Record<Invite["status"], () => string> = {
  open: () => t("Offen"), used: () => t("Benutzt"), expired: () => t("Abgelaufen"), revoked: () => t("Widerrufen"),
};
interface InviteWithLink extends Invite { link: string }

function inviteLink(inv: Invite): string {
  return (inv as InviteWithLink).link;
}

/** Copy to the clipboard – over plain http (LAN) browsers refuse that, then the link is selected for copying by hand. */
async function copyInvite(inv: Invite, input: HTMLInputElement): Promise<void> {
  try {
    await navigator.clipboard.writeText(inviteLink(inv));
    toast(t("Link kopiert – jetzt z. B. in WhatsApp einfügen"));
  } catch {
    input.focus();
    input.select();
    toast(t("Link markiert – jetzt kopieren"));
  }
}

function inviteRow(inv: Invite): HTMLLIElement {
  const active = inv.status === "open";
  const date = (ts: number): string => new Date(ts * 1000).toLocaleDateString(LOCALE, { dateStyle: "medium" });
  const input = el("input", { type: "text", readonly: true, value: inviteLink(inv), "aria-label": t("Einladungslink"),
    onclick: (e: MouseEvent) => (e.target as HTMLInputElement).select() });
  const share = typeof navigator.share === "function" ? el("button", { type: "button", class: "btn small", onclick: () => {
    navigator.share({ title: "Hörwerk", text: t("Deine Einladung zu Hörwerk – Hörbücher entdecken und wünschen:"), url: inviteLink(inv) })
      .catch(() => { /* closed */ });
  } }, t("Teilen")) : null;
  return el("li", { class: active ? "" : "inactive" },
    el("div", { class: "invite-head" },
      el("b", {}, inv.note || t("Einladung")),
      el("span", { class: `rtag ${active ? "ok" : ""}` }, INVITE_STATUS[inv.status]()),
      el("span", { class: "muted small" }, [
        inv.expires ? t("Gültig bis {date}", { date: date(inv.expires) }) : t("Ohne Ablauf"),
        inv.max_uses === 0 ? t("Für beliebig viele Personen") : plural(inv.max_uses, t("Für 1 Person"), t("Für {n} Personen", { n: inv.max_uses })),
        inv.uses === 0 ? t("Noch niemand angemeldet") : inv.used_by.length ? "" : plural(inv.uses, t("1 angemeldet"), t("{n} angemeldet", { n: inv.uses })),
        inv.used_by.length ? t("angemeldet: {names}", { names: inv.used_by.map((u) => u.name).join(", ") }) : "",
      ].filter(Boolean).join(" · "))),
    el("span", { class: "muted small" }, [t("Startrechte: {rights}", { rights: inviteRights(inv) }),
      t("Monatslimit: {limit}", { limit: quotaName(inv.quota) })].join(" · ")),
    active ? el("div", { class: "invite-link" }, input,
      el("button", { type: "button", class: "btn small primary", onclick: () => copyInvite(inv, input) }, t("Kopieren")), share) : null,
    el("div", { class: "row gap" },
      active ? el("button", { type: "button", class: "btn small ghost", onclick: async () => {
        if (!(await confirmBox(t("Einladung widerrufen? Der Link funktioniert dann nicht mehr."), t("Widerrufen")))) return;
        try { await api("POST", `/api/invites/${inv.id}/revoke`); } catch (e) { toast(errMsg(e), true); }
        loadInvites();
      } }, t("Widerrufen")) : el("button", { type: "button", class: "btn small ghost", onclick: async () => {
        try { await api("DELETE", `/api/invites/${inv.id}`); } catch (e) { toast(errMsg(e), true); }
        loadInvites();
      } }, t("Aus der Liste entfernen"))));
}

const PERM_NAMES: Record<string, () => string> = {
  auto_approve: () => t("ohne Freigabe"), see_all_requests: () => t("alle Anfragen sehen"),
  interactive_search: () => t("interaktive Suche"),
};

function inviteRights(inv: Invite): string {
  const on = Object.keys(PERM_NAMES).filter((p) => inv.perms?.[p]).map((p) => PERM_NAMES[p]());
  return on.length ? on.join(", ") : t("nur anfragen, mit Freigabe");
}

async function loadInvites(): Promise<void> {
  await loadList($("#inviteList"), async () => {
    const res = await api<{ invites: Invite[]; public_url: string; default_quota: number }>("GET", "/api/invites");
    setDefaultQuota(res.default_quota);
    // links always point to the address from the internet – without it there are no links
    $("#invitePublic").hidden = !!res.public_url;
    $<HTMLButtonElement>("#inviteCreate").disabled = !res.public_url;
    $("#inviteList").replaceChildren(...res.invites.map(inviteRow));
  }, { count: 2, kind: "line" });
}

// -- monthly limit: the default (named with its number), none, or a number of one's own ---------
const UNLIMITED = -1;
let defaultQuota: number | null = null;          // from the settings, known once a list has loaded

function quotaName(quota: number | null): string {
  if (quota === UNLIMITED) return t("Unbegrenzt");
  if (quota !== null) return String(quota);
  return defaultQuota === null ? t("Standard") : t("Standard ({n})", { n: defaultQuota });
}

/** Fills the choice and shows the number only for a limit of one's own; ``changed`` runs once there is something to save. */
function setupQuota(kind: HTMLSelectElement, input: HTMLInputElement, quota: number | null, changed?: () => void): void {
  kind.replaceChildren(el("option", { value: "default" }, quotaName(null)), el("option", { value: "none" }, quotaName(UNLIMITED)),
    el("option", { value: "own" }, t("Eigenes Limit")));
  kind.value = quota === null ? "default" : quota === UNLIMITED ? "none" : "own";
  input.value = kind.value === "own" ? String(quota) : "";
  input.hidden = kind.value !== "own";
  input.setAttribute("aria-label", t("Anfragen pro Monat"));
  kind.addEventListener("change", () => {
    clearFieldProblem(input);
    input.hidden = kind.value !== "own";
    if (input.hidden) changed?.(); else input.focus();
  });
  if (changed) input.addEventListener("change", changed);
}

function setDefaultQuota(n: number): void {
  defaultQuota = n;
  for (const id of ["#inviteQuotaKind", "#newUserQuotaKind"]) $(`${id} option[value=default]`).textContent = quotaName(null);
}

function quotaValue(kind: HTMLSelectElement, input: HTMLInputElement): number | null {
  return kind.value === "default" ? null : kind.value === "none" ? UNLIMITED : Number(input.value);
}

/** A limit of one's own must be a whole number from 0 to 1000; says so at the field. */
function quotaProblem(kind: HTMLSelectElement, input: HTMLInputElement): boolean {
  clearFieldProblem(input);
  const v = input.value.trim();
  if (kind.value !== "own" || (/^\d+$/.test(v) && Number(v) <= 1000)) return false;
  fieldProblem(input, t("Monatslimit: bitte eine ganze Zahl von 0 bis 1000 angeben"));
  return true;
}

async function createInvite(): Promise<void> {
  const kind = $<HTMLSelectElement>("#inviteQuotaKind"), own = $<HTMLInputElement>("#inviteQuota");
  if (quotaProblem(kind, own)) return;
  try {
    const inv = await api<Invite>("POST", "/api/invites", {
      note: $<HTMLInputElement>("#inviteNote").value, days: Number($<HTMLSelectElement>("#inviteDays").value),
      uses: Number($<HTMLSelectElement>("#inviteUses").value), quota: quotaValue(kind, own),
      perms: Object.fromEntries([...document.querySelectorAll<HTMLInputElement>("#invitePerms input[data-perm]")]
        .map((box) => [box.dataset.perm || "", box.checked])),
    });
    $<HTMLInputElement>("#inviteNote").value = "";
    await loadInvites();
    const input = document.querySelector<HTMLInputElement>("#inviteList li:first-child input");
    if (input) copyInvite(inv, input);
  } catch (e) { toast(errMsg(e), true); }
}

/** Addresses Hörwerk blocked after failed logins – visible and liftable here, no terminal needed. */
async function loadBlocked(): Promise<void> {
  const list = $("#blockedList");
  let res: { blocked: { address: string; fails: number; until: number }[] };
  try { res = await api("GET", "/api/security/blocked"); } catch (e) { list.replaceChildren(el("li", { class: "err small" }, errMsg(e))); return; }
  if (!res.blocked.length) { list.replaceChildren(el("li", { class: "muted small" }, t("Gerade ist keine Adresse gesperrt."))); return; }
  list.replaceChildren(...res.blocked.map((b) => {
    const lift = el("button", { type: "button", class: "btn small" }, t("Freigeben"));
    lift.addEventListener("click", async () => {
      try { await api("DELETE", "/api/security/blocked", { address: b.address }); toast(t("{address} ist wieder frei", { address: b.address })); loadBlocked(); }
      catch (e) { toast(errMsg(e), true); }
    });
    const until = new Date(b.until * 1000).toLocaleTimeString(LOCALE, { hour: "2-digit", minute: "2-digit" });
    return el("li", {}, el("code", {}, b.address),
      el("span", { class: "muted small" }, t("{n} Fehlversuche · frei ab {time}", { n: b.fails, time: until })), lift);
  }));
}

async function loadUsers(): Promise<void> {
  void loadInvites();
  await loadList($("#userRows"), async () => {
    const res = await api<{ users: UserInfo[]; default_quota: number }>("GET", "/api/users");
    setDefaultQuota(res.default_quota);
    $("#userRows").replaceChildren(...res.users.map(userRow));
  }, { count: 3, kind: "line" });
}

async function createUser(): Promise<void> {
  const name = $<HTMLInputElement>("#newUserName"), pw = $<HTMLInputElement>("#newUserPw");
  const kind = $<HTMLSelectElement>("#newUserQuotaKind"), own = $<HTMLInputElement>("#newUserQuota");
  if (quotaProblem(kind, own)) return;
  try {
    await api("POST", "/api/users", { name: name.value, password: pw.value, role: $<HTMLSelectElement>("#newUserRole").value,
      quota: quotaValue(kind, own) });
    toast(t("Konto „{name}“ angelegt", { name: name.value }));
    name.value = pw.value = "";
    loadUsers();
  } catch (e) { toast(errMsg(e), true); }
}

/** "Protokoll" in the phone menu shows how many errors the last 24 hours had. */
async function refreshMoreBadge(): Promise<void> {
  if (!IS_ADMIN) return;
  const badge = $("#moreLogBadge");
  try {
    const res = await api<{ entries: { time: number }[] }>("GET", "/api/logs?after=0&level=error");
    const since = Date.now() / 1000 - 86400;
    const n = res.entries.filter((e) => e.time >= since).length;
    badge.hidden = n === 0;
    badge.textContent = plural(n, t("1 Fehler"), t("{n} Fehler", { n }));
  } catch { badge.hidden = true; }
}

function initAccount(): void {
  if (typeof ME === "undefined" || !ME) return;
  $("#accountName").textContent = ME.name;
  // phone menu "Mehr": who is signed in, sign out, and a red note when something failed lately
  $("#moreAccount").replaceChildren(ME.name, el("small", {}, `${t("Konto")} · ${IS_ADMIN ? t("Admin") : t("Nutzer")}`));
  $("#moreLogout").addEventListener("click", logout);
  document.addEventListener("viewchange", (e) => { if ((e as CustomEvent<string>).detail === "more") void refreshMoreBadge(); });
  $("#pwSave").addEventListener("click", changePassword);
  attachPasswordRules($<HTMLInputElement>("#pwNew"), () => ME?.name || "");
  $("#endOthers").addEventListener("click", async () => {
    try { const r = await api<{ ended: number }>("POST", "/api/auth/sessions/end", {}); toast(plural(r.ended, t("1 Gerät abgemeldet"), t("{n} Geräte abgemeldet", { n: r.ended }))); openAccount(); }
    catch (e) { toast(errMsg(e), true); }
  });
  $("#logoutBtn").addEventListener("click", logout);
  $("#myTopicTest").addEventListener("click", async () => {
    try {
      const r = await api<{ ok: boolean; message: string }>("POST", "/api/auth/prefs/test", myNotify());
      toast((r.ok ? "✓ " : "✗ ") + r.message, !r.ok);
    } catch (e) { toast(errMsg(e), true); }
  });
  $("#myTopicRetry").addEventListener("click", () => { void loadPrefs(); });
  $("#myTopicSave").addEventListener("click", async () => {
    try { await api("PUT", "/api/auth/prefs", myNotify()); toast(t("Gespeichert")); }
    catch (e) { toast(errMsg(e), true); }
  });
  document.addEventListener("viewchange", (e) => { if ((e as CustomEvent<string>).detail === "account") openAccount(); });
  // admins that still need a second factor (setting): straight to the account page
  if (IS_ADMIN && ME && !(ME as Me & { totp?: boolean }).totp) {
    api("GET", "/api/sources").catch((e) => { if (/Zweitfaktor|second factor/i.test(errMsg(e))) navigate("/account"); });
  }
  if (!IS_ADMIN) return;
  $(".audit-box").addEventListener("toggle", (e) => { if ((e.target as HTMLDetailsElement).open) loadAudit(); });
  $("#newUserPwGen").addEventListener("click", () => { $<HTMLInputElement>("#newUserPw").value = randomPassword(); });
  $("#newUserSave").addEventListener("click", createUser);
  $("#inviteCreate").addEventListener("click", createInvite);
  setupQuota($<HTMLSelectElement>("#inviteQuotaKind"), $<HTMLInputElement>("#inviteQuota"), null);
  setupQuota($<HTMLSelectElement>("#newUserQuotaKind"), $<HTMLInputElement>("#newUserQuota"), null);
  // how many people may sign up through one link: 1 … 20, 30, or as many as like
  $("#inviteUses").replaceChildren(
    ...[...Array.from({ length: 20 }, (_, i) => i + 1), 30].map((n) =>
      el("option", { value: String(n) }, n === 1 ? t("1 Person") : t("{n} Personen", { n }))),
    el("option", { value: "0" }, t("Unbegrenzt")));
  // security: admins without a second factor only reach their own account (saved at once)
  const totpRequired = $<HTMLInputElement>("#adminTotpRequired");
  totpRequired.addEventListener("change", async () => {
    try {
      await api("PUT", "/api/settings", { admin_totp_required: totpRequired.checked });
      toast(totpRequired.checked ? t("Admins brauchen jetzt einen Zweitfaktor") : t("Zweitfaktor für Admins ist wieder freiwillig"));
    } catch (e) { totpRequired.checked = !totpRequired.checked; toast(errMsg(e), true); }
  });
  attachPasswordRules($<HTMLInputElement>("#newUserPw"), () => $<HTMLInputElement>("#newUserName").value);
  $("#ssoSave").addEventListener("click", () => { void saveSsoAdmin(); });
  $("#ssoOff").addEventListener("click", () => { void switchSsoOff(); });
  $("#ssoForget").addEventListener("click", () => { void forgetSso(); });
  // leaving the issuer looks it up – unless the way out is a button that checks it anyway
  $("#ssoIssuer").addEventListener("blur", (e) => {
    const to = (e as FocusEvent).relatedTarget;
    if (!(to instanceof HTMLElement && (to.id === "ssoSave" || to.id === "ssoCheckBtn"))) void checkSsoIssuer();
  });
  $("#ssoCheckBtn").addEventListener("click", (e) => { void checkSsoIssuer(e.currentTarget as HTMLElement); });
  $("#ssoCopy").addEventListener("click", () => { void copyText($("#ssoRedirect"), t("Redirect-URI kopiert")); });
}

initAccount();
