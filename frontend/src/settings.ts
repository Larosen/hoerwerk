"use strict";
// ------------------------------------------------------------------------- //
// Einstellungen (/settings): an overview of all areas, one area per page (/settings/<area>),
// and the system check (/settings/health) that shows whether everything is set up right.
// ------------------------------------------------------------------------- //
interface HealthCheck {
  id: string; group: string; status: "ok" | "warn" | "error" | "info"; title: string; detail?: string; hint?: string;
  help?: { cause: string; steps: string[]; why: string }; link?: string; link_text?: string;
}

/** Text with `code` in backticks → text and <code> elements. */
function withCode(text: string): (string | HTMLElement)[] {
  return text.split("`").map((part, i) => (i % 2 ? el("code", {}, part) : part));
}
interface HealthAnswer {
  checks: HealthCheck[]; server_time: number; app_url: string; version: string;
  services: { indexers: { id: string; name: string }[]; sab: boolean; abs: boolean; plex: boolean };
}

const HEALTH_GROUPS: [string, string][] = [
  ["connection", t("Verbindung & Proxy")], ["security", t("Sicherheit")], ["storage", t("Speicher")],
  ["services", t("Dienste")], ["system", t("System")],
];
const HEALTH_ICON: Record<HealthCheck["status"], string> = { ok: "check", warn: "alert", error: "x", info: "chevron" };

function sectionLinks(): HTMLAnchorElement[] {
  return [...document.querySelectorAll<HTMLAnchorElement>("#settingsNav a[data-section]")];
}

/** The overview: one tile per area (made from the side navigation, so both always match). */
function renderSettingsHub(): void {
  // every link of the navigation – also those leading out of the settings (Statistik is its own page)
  const links = [...document.querySelectorAll<HTMLAnchorElement>("#settingsNav a[href]")];
  $("#settingsHub").replaceChildren(...links.map((a) => {
    const small = a.querySelector("small")?.textContent || "";
    const name = (a.firstChild?.textContent || "").trim();
    return el("a", { class: "hub-tile", href: a.getAttribute("href") || "", "data-section": a.dataset.section || "", hidden: a.hidden },
      el("b", {}, name), el("span", { class: a.dataset.section === "health" ? "muted small hub-status" : "muted small" }, small));
  }));
}

/** Controls stay locked until the saved values are in – otherwise a late answer would overwrite what was just typed. */
const lockedControls = new WeakMap<HTMLFormElement, HTMLInputElement[]>();

async function whileLoading(form: HTMLFormElement, load: () => Promise<unknown>): Promise<void> {
  form.querySelector(".load-failed")?.remove();
  // after a failed load the controls are still locked from the first round: remember which ones we locked
  const controls = lockedControls.get(form) ||
    [...form.elements].filter((c): c is HTMLInputElement => "disabled" in c && !(c as HTMLInputElement).disabled);
  lockedControls.set(form, controls);
  form.setAttribute("aria-busy", "true");
  for (const c of controls) c.disabled = true;
  let ok = false;
  try {
    const r = await load();
    ok = !(r === false || (Array.isArray(r) && r.includes(false)));
  } catch { /* shown as a message below */ }
  form.removeAttribute("aria-busy");
  if (ok) { for (const c of controls) c.disabled = false; lockedControls.delete(form); return; }
  // Not read: the form stays locked, so empty defaults cannot be saved over the real values.
  form.prepend(el("p", { class: "load-failed small" }, t("Die gespeicherten Werte konnten nicht geladen werden."), " ",
    el("button", { type: "button", class: "btn small", onclick: () => whileLoading(form, load) }, t("Erneut laden"))));
}

function showSettingsPage(section: string, entering: boolean): void {
  const view = $("#viewSettings");
  view.classList.toggle("hub", !section);
  $("#settingsHub").hidden = !!section;
  const link = sectionLinks().find((a) => a.dataset.section === section);
  $("#settingsTitle").textContent = link ? (link.firstChild?.textContent || "").trim() : t("Einstellungen");
  for (const a of sectionLinks()) {
    if (a.dataset.section === section) a.setAttribute("aria-current", "true"); else a.removeAttribute("aria-current");
  }
  // the menu scrolls by itself on a low window: the area on show must be in sight
  link?.scrollIntoView({ block: "nearest" });
  // the two forms: show only the fieldsets of this area
  for (const form of [$<HTMLFormElement>("#settingsForm"), $<HTMLFormElement>("#sourcesForm")]) {
    form.dataset.section = section;
    let any = false;
    for (const fs of form.querySelectorAll<HTMLElement>("fieldset[data-section]")) {
      fs.hidden = fs.dataset.section !== section;
      any ||= !fs.hidden;
    }
    form.hidden = !any;
  }
  for (const page of view.querySelectorAll<HTMLElement>("[data-page]")) page.hidden = page.dataset.page !== section;
  document.title = section && link ? `${$("#settingsTitle").textContent} · Hörwerk` : `${t("Einstellungen")} · Hörwerk`;

  if (entering) {                          // fresh values when coming from another page – not between two areas
    whileLoading($<HTMLFormElement>("#settingsForm"), () => Promise.all([fillSettings(), loadNotify()]));
    whileLoading($<HTMLFormElement>("#sourcesForm"), () => loadSources().then((ok) => { if (ok) fillSources(); return ok; }));
  }
  if (section === "library") showLibrarySettings();
  if (section === "users") { loadUsers(); loadListenMap(); }
  if (section === "security") loadSecurity();
  if (section === "logs") showLogs();
  if (section === "transfers") pollDownloads(true);
  if (section === "health") runHealth();
  if (!section) refreshHealthTile();
}

// -- health check ------------------------------------------------------------
function healthRow(c: HealthCheck): HTMLElement {
  return el("div", { class: `health-row ${c.status}` },
    el("span", { class: "health-icon" }, icon(HEALTH_ICON[c.status])),
    el("div", { class: "health-text" },
      el("b", {}, c.title),
      c.detail ? el("span", { class: "muted small" }, c.detail) : null,
      c.hint ? el("code", { class: "health-hint" }, c.hint) : null,
      c.help ? el("details", { class: "health-help" },
        el("summary", {}, t("? Warum – und wie einschalten")),
        el("p", {}, c.help.cause),
        el("ol", {}, c.help.steps.map((step) => el("li", {}, ...withCode(step)))),
        el("p", { class: "muted small" }, c.help.why)) : null,
      c.link ? el("div", { class: "health-action" }, healthLink(c.link, c.link_text || c.link)) : null));
}

/** A link from a hint to the page that fixes it – also to a box further down that page. */
function healthLink(href: string, label: string): HTMLAnchorElement {
  const a = el("a", { href }, label);
  const target = href.split("#")[1];
  if (target) a.addEventListener("click", () => setTimeout(() => document.getElementById(target)?.scrollIntoView({ block: "center" }), 300));
  return a;
}

/** Checks only the browser can do: clock, live updates through the proxy, the address in notifications. */
function browserChecks(res: HealthAnswer): HealthCheck[] {
  const out: HealthCheck[] = [];
  const drift = Math.round(Date.now() / 1000 - res.server_time);
  out.push(Math.abs(drift) > 30
    ? { id: "clock", group: "system", status: "warn", title: t("Uhrzeit weicht {n} s vom Browser ab", { n: drift }),
      detail: t("Codes der Authenticator-App brauchen die richtige Uhrzeit. NTP prüfen.") }
    : { id: "clock", group: "system", status: "ok", title: t("Uhrzeit stimmt (Abweichung {n} s)", { n: drift }) });
  out.push(live.ok
    ? { id: "live", group: "connection", status: "ok", title: t("Live-Aktualisierung funktioniert") }
    : { id: "live", group: "connection", status: "warn", title: t("Live-Aktualisierung funktioniert nicht"),
      detail: t("Der Proxy puffert vermutlich /api/events. Die Seiten aktualisieren sich dadurch langsamer.") });
  if (res.app_url) {
    let same = false;
    try { same = new URL(res.app_url).origin === location.origin; } catch { /* invalid address */ }
    out.push(same
      ? { id: "app_url", group: "connection", status: "ok", title: t("Adresse in Benachrichtigungen passt: {url}", { url: res.app_url }) }
      : { id: "app_url", group: "connection", status: "info", title: t("Benachrichtigungen verlinken auf {url}", { url: res.app_url }),
        detail: t("Aufgerufen über {here}. Passt das nicht, unter Benachrichtigungen ändern.", { here: location.origin }) });
  }
  return out;
}

function renderHealth(checks: HealthCheck[]): void {
  const order = { error: 0, warn: 1, info: 2, ok: 3 };
  const list = $("#healthList");
  list.replaceChildren(...HEALTH_GROUPS.flatMap(([g, name]) => {
    const rows = checks.filter((c) => c.group === g).sort((a, b) => order[a.status] - order[b.status]);
    return rows.length ? [el("section", { class: "health-group" }, el("h3", {}, name), ...rows.map(healthRow))] : [];
  }));
  $("#healthSummary").textContent = healthSummary(checks).text;
}

/** One line for the result: used on the check page and on its tile in the overview. */
function healthSummary(checks: HealthCheck[]): { text: string; level: "ok" | "warn" | "error" } {
  const bad = checks.filter((c) => c.status === "error").length, warn = checks.filter((c) => c.status === "warn").length;
  const notes = warn === 1 ? t("1 Hinweis") : t("{w} Hinweise", { w: warn });
  if (bad) return { text: `${plural(bad, t("1 Fehler"), t("{n} Fehler", { n: bad }))}, ${notes}`, level: "error" };
  return warn ? { text: t("Alles läuft – {notes}", { notes }), level: "warn" } : { text: t("Alles in Ordnung"), level: "ok" };
}

/** The tile of the health check shows the result of the quick checks (not the connection tests to the services). */
async function refreshHealthTile(): Promise<void> {
  const tile = document.querySelector<HTMLElement>('#settingsHub .hub-tile[data-section="health"]');
  const line = tile?.querySelector<HTMLElement>(".hub-status");
  if (!tile || !line) return;
  try {
    const res = await api<HealthAnswer>("GET", "/api/diagnostics");
    await liveSettled();
    const { text, level } = healthSummary([...res.checks, ...browserChecks(res)]);
    line.textContent = text;
    tile.dataset.level = level;
  } catch { /* the tile keeps its question */ }
}

type TestResult = { ok: boolean; message: string };

async function runHealth(): Promise<void> {
  $("#healthSummary").textContent = t("Prüfe …");
  let res: HealthAnswer;
  try { res = await api<HealthAnswer>("GET", "/api/diagnostics"); } catch (e) { $("#healthSummary").textContent = errMsg(e); return; }
  await liveSettled();
  const checks = [...res.checks, ...browserChecks(res)];
  renderHealth(checks);
  // the connected services answer one after the other – each result is added as it comes
  const svc = res.services;
  const tests: [string, Promise<TestResult>][] = [
    ...svc.indexers.map((i): [string, Promise<TestResult>] => [i.name, api<TestResult>("POST", "/api/sources/test", { kind: "indexer", id: i.id })]),
    ...(svc.sab ? [["SABnzbd", api<TestResult>("POST", "/api/sources/test", { kind: "sab" })] as [string, Promise<TestResult>]] : []),
    ...(svc.abs ? [["Audiobookshelf", api<TestResult>("POST", "/api/sources/test", { kind: "abs" })] as [string, Promise<TestResult>]] : []),
    ...(svc.plex ? [["Plex", api<TestResult>("POST", "/api/sources/test", { kind: "plex" })] as [string, Promise<TestResult>]] : []),
  ];
  for (const [name, p] of tests) {
    p.then((r) => ({ id: "svc-" + name, group: "services", status: r.ok ? "ok" : "error", title: r.message }) as HealthCheck)   // the answer says who it is about
      .catch((e) => ({ id: "svc-" + name, group: "services", status: "error", title: `${name}: ${errMsg(e)}` }) as HealthCheck)
      .then((c) => { checks.push(c); renderHealth(checks); });
  }
}

interface AbsOrphan {
  id: string; path: string; title: string; author: string; asin: string | null;
  replaced_by: string | null; replaced_in: "abs" | "library" | null;
}
interface AbsUnseen { path: string; title: string; author: string }
interface AbsReconcile { orphans: AbsOrphan[]; unseen: AbsUnseen[]; items: number; books: number; note: string | null }

/** The reconciliation with Audiobookshelf, both ways. Entries whose folder is gone: the replaced ones ticked (the
 *  book is there under another folder), the rest to tick by hand – only the entries go, Audiobookshelf deletes no
 *  file for it. And the books of the library Audiobookshelf does not show at all, with a button that has it read
 *  the library in again. */
async function checkAbsOrphans(): Promise<void> {
  let res: AbsReconcile;
  try { res = await api<AbsReconcile>("GET", "/api/abs/orphans"); }
  catch (e) { toast(errMsg(e), true); return; }
  const { orphans: list, unseen } = res;
  if (!list.length && !unseen.length && !res.note) {
    toast(plural(res.books, t("Audiobookshelf und Bibliothek stimmen überein (1 Buch)"), t("Audiobookshelf und Bibliothek stimmen überein ({n} Bücher)", { n: res.books })));
    return;
  }
  const boxes = new Map<string, HTMLInputElement>();
  const ok = el("button", { type: "button", class: "btn primary danger" });
  const cancel = el("button", { type: "button", class: "btn ghost" }, t("Schließen"));
  const count = (): void => {
    const n = [...boxes.values()].filter((b) => b.checked).length;
    ok.textContent = t("Entfernen ({n})", { n });
    ok.disabled = !n;
    ok.hidden = !list.length;
  };
  const rows = list.map((o) => {
    const box = el("input", { type: "checkbox", checked: !!o.replaced_by, onchange: count });
    boxes.set(o.id, box);
    return el("label", { class: "check abs-orphan" }, box, el("span", {},
      el("b", {}, o.title || o.path), " ", el("span", { class: "muted small" }, o.author),
      el("span", { class: "muted small sub" }, o.replaced_by
        ? (o.replaced_in === "abs"
          ? t("Liegt fehlerfrei in Audiobookshelf: {path}", { path: o.replaced_by })
          : t("Ersetzt durch: {path}", { path: o.replaced_by }))
        : t("Ordner fehlt, kein Ersatz in der Bibliothek: {path}", { path: o.path }))));
  });
  const replaced = list.filter((o) => o.replaced_by).length;
  const scan = el("button", { type: "button", class: "btn small" }, t("Audiobookshelf jetzt einlesen lassen"));
  scan.addEventListener("click", async () => {
    scan.disabled = true;
    try {
      await api("POST", "/api/abs/scan", {});
      toast(t("Audiobookshelf liest die Bibliothek ein – danach noch einmal abgleichen"));
    } catch (e) { scan.disabled = false; toast(errMsg(e), true); }
  });
  const d = el("dialog", { class: "wide" }, el("div", { class: "dialog-body" },
    el("h2", {}, t("Abgleich mit Audiobookshelf")),
    res.note ? el("p", { class: "abs-note" }, res.note) : "",
    list.length ? [
      el("h3", {}, t("Verwaiste Einträge")),
      el("p", { class: "muted small" }, plural(list.length, t("1 Eintrag, dessen Ordner es nicht mehr gibt. Entfernt wird nur der Eintrag in Audiobookshelf."),
        t("{n} Einträge, deren Ordner es nicht mehr gibt – {r} davon liegen fehlerfrei in einem anderen Ordner (in Audiobookshelf oder in der Bibliothek). Entfernt wird nur der Eintrag in Audiobookshelf.", { n: list.length, r: replaced }))),
      el("div", { class: "chap-preview" }, rows),
    ] : "",
    unseen.length ? [
      el("h3", {}, t("In Audiobookshelf nicht zu sehen")),
      el("p", { class: "muted small" }, plural(unseen.length, t("1 Buch liegt in der Bibliothek, aber Audiobookshelf zeigt es nicht. Meist ist es noch nicht eingelesen; sonst fehlen Leserechte auf den Ordner, oder Audiobookshelf ignoriert ihn (z. B. eine .ignore-Datei)."),
        t("{n} Bücher liegen in der Bibliothek, aber Audiobookshelf zeigt sie nicht. Meist ist es noch nicht eingelesen; sonst fehlen Leserechte auf den Ordner, oder Audiobookshelf ignoriert ihn (z. B. eine .ignore-Datei).", { n: unseen.length }))),
      el("div", { class: "chap-preview" }, unseen.map((u) => el("div", { class: "abs-orphan" },
        el("b", {}, u.title || u.path), " ", el("span", { class: "muted small" }, u.author),
        el("span", { class: "muted small sub" }, u.path)))),
    ] : "",
    unseen.length || res.note ? el("div", { class: "row gap wrap" }, scan) : "",
    el("div", { class: "dialog-actions" }, cancel, ok)));
  const close = (): void => { if (d.open) d.close(); d.remove(); };
  cancel.addEventListener("click", close);
  d.addEventListener("close", () => d.remove());
  ok.addEventListener("click", async () => {
    const ids = [...boxes.entries()].filter(([, b]) => b.checked).map(([id]) => id);
    ok.disabled = true;
    try {
      const r = await api<{ removed: number }>("POST", "/api/abs/orphans", { ids });
      toast(plural(r.removed, t("1 Eintrag aus Audiobookshelf entfernt"), t("{n} Einträge aus Audiobookshelf entfernt", { n: r.removed })));
      close();
    } catch (e) { ok.disabled = false; toast(errMsg(e), true); }
  });
  count();
  document.body.append(d);
  d.showModal();
}

function initSettings(): void {
  if (!IS_ADMIN) return;
  renderSettingsHub();
  $("#healthRun").addEventListener("click", runHealth);
  $("#absOrphansBtn").addEventListener("click", () => { void checkAbsOrphans(); });
  document.addEventListener("routechange", (e) => {
    const { route, previous } = (e as CustomEvent<{ route: Route; previous: Route | null }>).detail;
    if (route.view !== "settings") {
      if (previous?.view === "settings") clearTimeout(logs.timer);
      return;
    }
    showSettingsPage(route.section, previous?.view !== "settings");
  });
}

initSettings();
