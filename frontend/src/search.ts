"use strict";

// ------------------------------------------------------------------------- //
// Indexer search -> SABnzbd, downloads land in the inbox
// ------------------------------------------------------------------------- //
const search = {
  sources: null as Sources | null,
  results: [] as Release[],
  book: null as Book | null,
};

function fmtSize(bytes: number): string {
  if (!bytes) return "–";
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  let n = bytes;
  while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
  return `${fmtNum(n, n < 10 && i > 1 ? 1 : 0)} ${u[i]}`;
}

function fmtAge(ts: number | null): string {
  if (!ts) return "–";
  const d = (Date.now() / 1000 - ts) / 86400;
  if (d < 1) return `${Math.max(1, Math.round(d * 24))} h`;
  if (d < 60) return t("{n} T", { n: Math.round(d) });
  if (d < 730) return t("{n} M", { n: Math.round(d / 30) });
  return t("{n} J", { n: Math.round(d / 365) });
}

/** false = the sources could not be read (the caller must not fill a form with defaults and let it be saved). */
/** Einstellungen → Downloads shows what SABnzbd loads – while downloads are switched off, the page stays out of the way. */
function showDownloadsPage(on: boolean): void {
  for (const a of document.querySelectorAll<HTMLElement>("#settingsNav a[data-section=transfers], #settingsHub a[data-section=transfers]")) a.hidden = !on;
}

async function loadSources(): Promise<boolean> {
  let s: Sources;
  try { s = search.sources = await api<Sources>("GET", "/api/sources"); } catch (e) { toast(errMsg(e), true); return false; }
  showDownloadsPage(s.on !== false);
  // the connections themselves live under Einstellungen; here only a note when something is missing for the search
  // (nothing at all while downloads are switched off – the search for books works without them)
  const missing: string[] = [];
  if (s.on === false) { $("#sourcesInfo").hidden = true; return true; }
  if (!s.indexers.some((i) => i.enabled && i.apikey_set)) missing.push(t("ein Indexer"));
  if (!s.configured.sab) missing.push("SABnzbd");
  const box = $("#sourcesInfo");
  box.hidden = !missing.length;
  box.replaceChildren(...(missing.length ? [
    t("Für die Release-Suche fehlt noch: {what}.", { what: missing.length > 1 ? t("ein Indexer und SABnzbd") : missing[0] }), " ",
    el("a", { href: "/settings/downloads" }, t("Einrichten")),
  ] : []));
  return true;
}

function indexerRow(i: Indexer = {}): HTMLDivElement {
  const row = el("div", { class: "indexer-row" },
    el("input", { name: "name", type: "text", placeholder: t("Name"), value: i.name || "" }),
    el("input", { name: "url", type: "text", placeholder: "https://indexer.example/api", value: i.url || "", spellcheck: "false" }),
    // the narrow column has room for one word; the rest of it on hover
    secretInput({ name: "apikey", placeholder: i.apikey_set ? t("Gespeichert") : "API-Key", title: i.apikey_set && t("Gespeichert – leer lassen") }),
    el("input", { name: "categories", type: "text", value: i.categories || "3030", title: t("Newznab-Kategorien, kommagetrennt"), class: "cat" }),
    el("div", { class: "row-tools" },
    el("label", { class: "check", title: t("Aktiv") }, el("input", { name: "enabled", type: "checkbox", checked: i.enabled !== false }), " ", t("Aktiv")),
    el("label", { class: "check first", title: t("Diesen Indexer zuerst fragen – die anderen nur, wenn er nichts Passendes hat") },
      el("input", { name: "preferred", type: "checkbox", checked: !!i.preferred, onchange: (e: Event) => {
        // only one can be first
        if (!(e.target as HTMLInputElement).checked) return;
        for (const other of document.querySelectorAll<HTMLInputElement>("#indexerRows [name=preferred]")) {
          if (other !== e.target) other.checked = false;
        }
      } }), " ", t("Zuerst")),
    el("label", { class: "check", title: t("Für Indexer mit Tageslimit: Hörwerk liest einmal täglich die neuesten Einträge und sucht die Anfragen darin, statt jede Anfrage einzeln beim Indexer zu suchen") },
      el("input", { name: "feed", type: "checkbox", checked: !!i.feed }), " ", t("Sammelabruf")),
    el("button", { type: "button", class: "icon-btn", title: t("Weiter nach oben – wird früher gefragt"), onclick: () => row.previousElementSibling?.before(row) }, "↑"),
    el("button", { type: "button", class: "icon-btn", title: t("Entfernen"), onclick: () => row.remove() }, icon("x"))));
  row.dataset.id = i.id || "";
  // a long name or address is cut off in the field: the full text shows when hovering, the categories get their width
  for (const input of row.querySelectorAll<HTMLInputElement>("input[name=name], input[name=url]")) {
    const tip = (): void => { input.title = input.value; };
    tip();
    input.addEventListener("input", tip);
  }
  return row;
}

/** Fill the form on /settings/downloads and /settings/services with the saved sources. */
/** The ID of a library (a UUID, a number) says little: its name stands under the field. */
function showChosenName(input: HTMLInputElement, name?: string): void {
  input.parentElement?.querySelector(".chosen-name")?.remove();
  if (name && input.value) input.insertAdjacentElement("afterend", el("small", { class: "muted chosen-name" }, `${t("Gewählt")}: ${name}`));
}

/** What the sources form showed when it was filled: the fields and one entry per indexer row. */
let sourcesBaseline: { fields: Record<string, string>; rows: string[] } | null = null;
const SOURCE_FIELDS = ["downloads_on", "sab_url", "sab_apikey", "sab_category", "abs_url", "abs_token", "abs_library",
  "plex_url", "plex_token", "plex_section", "plex_empty_trash"];

function sourceValue(input: HTMLInputElement): string {
  return input.type === "checkbox" ? String(input.checked) : input.value;
}

function readSourceFields(): Record<string, string> {
  const f = $<HTMLFormElement>("#sourcesForm");
  return Object.fromEntries(SOURCE_FIELDS.map((n) => [n, sourceValue(field(f, n))]));
}

/** An indexer row as text; "" for a new one with nothing in it – nothing to lose there. */
function readIndexerRow(row: HTMLElement): string {
  const inputs = [...row.querySelectorAll<HTMLInputElement>("input")];
  const empty = !row.dataset.id && inputs.every((i) => !["name", "url", "apikey"].includes(i.name) || !i.value);
  return empty ? "" : JSON.stringify([row.dataset.id, ...inputs.map(sourceValue)]);
}

function readIndexerRows(): string[] {
  return [...document.querySelectorAll<HTMLElement>("#indexerRows .indexer-row")].map(readIndexerRow).filter(Boolean);
}

function sourcesChanged(): boolean {
  if (!sourcesBaseline) return false;
  return JSON.stringify([readSourceFields(), readIndexerRows()]) !== JSON.stringify([sourcesBaseline.fields, sourcesBaseline.rows]);
}

function resetSources(): void {
  if (sourcesBaseline) fillSources();
}

/** Indexers that are saved but not in the list on the page yet are added to it; the rows there (typed, unsaved) stay. */
function addIndexerRows(list: Indexer[]): void {
  const rows = document.querySelector("#indexerRows");
  if (!rows) return;
  const shown = new Set([...rows.querySelectorAll<HTMLElement>(".indexer-row")].map((r) => r.dataset.id).filter(Boolean));
  const fresh = list.filter((i) => !shown.has(i.id || ""));
  if (!fresh.length) return;
  // the empty row of a new form makes room
  for (const r of rows.querySelectorAll<HTMLElement>(".indexer-row")) {
    const empty = !r.dataset.id && ["name", "url", "apikey"].every((n) => !(r.querySelector<HTMLInputElement>(`[name=${n}]`)?.value));
    if (empty) r.remove();
  }
  const added = fresh.map((i) => indexerRow(i));
  rows.append(...added);
  sourcesBaseline?.rows.push(...added.map(readIndexerRow));      // they are stored already
}

function fillSources(): void {
  const s: Sources = search.sources || { on: false, indexers: [], sab: {}, configured: { indexers: 0, sab: false } };
  const on = field($<HTMLFormElement>("#sourcesForm"), "downloads_on");
  on.checked = !!s.on;
  $("#sourcesForm").classList.toggle("dl-on", on.checked);
  $("#indexerRows").replaceChildren(...(s.indexers.length ? s.indexers : [{}]).map((i) => indexerRow(i)));
  const f = $<HTMLFormElement>("#sourcesForm");
  field(f, "sab_url").value = s.sab.url || "";
  field(f, "sab_category").value = s.sab.category || "";
  const sabKey = field(f, "sab_apikey");
  sabKey.value = "";
  sabKey.placeholder = s.sab.apikey_set ? t("Gespeichert – leer lassen") : t("API-Key (SABnzbd → Config → General)");
  const abs = s.abs;
  field(f, "abs_url").value = abs?.url || "";
  field(f, "abs_library").value = abs?.library || "";
  showChosenName(field(f, "abs_library"), abs?.library_name);
  const token = field(f, "abs_token");
  token.value = "";
  token.placeholder = abs?.token_set ? t("Gespeichert – leer lassen") : "API-Token";
  const plex = s.plex;
  field(f, "plex_url").value = plex?.url || "";
  field(f, "plex_section").value = plex?.section || "";
  showChosenName(field(f, "plex_section"), plex?.section_name);
  field(f, "plex_empty_trash").checked = !!plex?.empty_trash;
  const plexToken = field(f, "plex_token");
  plexToken.value = "";
  plexToken.placeholder = plex?.token_set ? t("Gespeichert – leer lassen") : "X-Plex-Token";
  sourcesBaseline = { fields: readSourceFields(), rows: readIndexerRows() };
}

/** The library / section the connection test picked (or Audiobookshelf's and Plex's names for them): in the form at once. */
function showPickedServices(s: Sources): void {
  const f = $<HTMLFormElement>("#sourcesForm");
  const pick = (name: string, value: string | undefined, label: string | undefined): void => {
    const input = field(f, name);
    if (!input.value && value) {                          // what is typed stays; an empty field shows the pick
      input.value = value;
      if (sourcesBaseline) sourcesBaseline.fields[name] = value;
    }
    if (input.value === (value || "")) showChosenName(input, label);
  };
  pick("abs_library", s.abs?.library, s.abs?.library_name);
  pick("plex_section", s.plex?.section, s.plex?.section_name);
}

/** What a changed address took with it: a saved key or token never follows an address to another server. */
function droppedKeys(before: Sources | null, saved: Sources, typed: { sab: boolean; abs: boolean; plex: boolean; indexers: Set<string> }): string[] {
  if (!before) return [];
  const out: string[] = [];
  if (before.sab.apikey_set && !saved.sab.apikey_set && saved.sab.url && !typed.sab) out.push("SABnzbd");
  if (before.abs?.token_set && !saved.abs?.token_set && saved.abs?.url && !typed.abs) out.push("Audiobookshelf");
  if (before.plex?.token_set && !saved.plex?.token_set && saved.plex?.url && !typed.plex) out.push("Plex");
  for (const i of before.indexers) {
    const now = saved.indexers.find((x) => x.id === i.id);
    if (i.apikey_set && now && !now.apikey_set && !typed.indexers.has(i.id || "")) out.push(i.name || now.name || "Indexer");
  }
  return out;
}

/** The field of the sources form an error is about: a control name, or "indexers.<row>.url" for a row of the list. */
function problemInSources(e: unknown): void {
  if (!(e instanceof ApiError) || !e.field) return;
  const row = /^indexers\.(\d+)\.(\w+)$/.exec(e.field);
  const input = row
    ? document.querySelectorAll<HTMLElement>("#indexerRows .indexer-row")[Number(row[1])]?.querySelector<HTMLInputElement>(`[name=${row[2]}]`)
    : $<HTMLFormElement>("#sourcesForm").elements.namedItem(e.field);
  if (input instanceof HTMLInputElement || input instanceof HTMLSelectElement || input instanceof HTMLTextAreaElement) markField(input, errMsg(e));
}

async function saveSources(): Promise<void> {
  const f = $<HTMLFormElement>("#sourcesForm");
  const value = (row: Element, name: string): HTMLInputElement => {
    const input = row.querySelector<HTMLInputElement>(`[name=${name}]`);
    if (!input) throw new Error(`Feld fehlt: ${name}`);
    return input;
  };
  const indexers = [...document.querySelectorAll<HTMLElement>("#indexerRows .indexer-row")].map((r) => ({
    id: r.dataset.id || undefined,
    name: value(r, "name").value,
    url: value(r, "url").value,
    apikey: value(r, "apikey").value,
    categories: value(r, "categories").value,
    enabled: value(r, "enabled").checked,
    preferred: value(r, "preferred").checked,
    feed: value(r, "feed").checked,
  }));
  const sab = { url: field(f, "sab_url").value, apikey: field(f, "sab_apikey").value, category: field(f, "sab_category").value };
  const abs = { url: field(f, "abs_url").value, token: field(f, "abs_token").value, library: field(f, "abs_library").value };
  const plex = { url: field(f, "plex_url").value, token: field(f, "plex_token").value, section: field(f, "plex_section").value,
    empty_trash: field(f, "plex_empty_trash").checked };
  const before = search.sources;
  const body = { on: field(f, "downloads_on").checked, indexers, sab, abs, plex };
  // only a new address can take a saved key along: then the server says whose, before anything is written
  const moved = !!before && (sab.url !== (before.sab.url || "") || abs.url !== (before.abs?.url || "") || plex.url !== (before.plex?.url || "")
    || indexers.some((i) => i.id && i.url !== before.indexers.find((x) => x.id === i.id)?.url));
  let saved: Sources;
  try {
    if (moved && !(await mayDropKeys((await api<{ dropped: string[] }>("PUT", "/api/sources", { ...body, preview: true })).dropped))) return;
    saved = search.sources = await api<Sources>("PUT", "/api/sources", body);
  } catch (e) { toast(errMsg(e), true); problemInSources(e); return; }
  fillSources();                         // what the server stored (it cleans addresses), not what was typed
  const dropped = droppedKeys(before, saved, { sab: !!sab.apikey, abs: !!abs.token, plex: !!plex.token,
    indexers: new Set(indexers.filter((i) => i.apikey).map((i) => i.id || "")) });
  if (dropped.length) {
    toast(plural(dropped.length,
      t("{names}: Die Adresse hat sich geändert, deshalb wurde der gespeicherte Schlüssel aus Sicherheitsgründen gelöscht – bitte neu eintragen.", { names: dropped.join(", ") }),
      t("{names}: Die Adressen haben sich geändert, deshalb wurden die gespeicherten Schlüssel aus Sicherheitsgründen gelöscht – bitte neu eintragen.", { names: dropped.join(", ") })), "warning");
  }
  await loadSources();
  // test everything that is set up, report in one toast (every answer says who it is about)
  type TestResult = { ok: boolean; message: string };
  const line = (r: TestResult): string => (r.ok ? "✓ " : "✗ ") + r.message;
  const tests: Promise<string>[] = saved.indexers.filter((i) => i.enabled && i.apikey_set)
    .map((i) => api<TestResult>("POST", "/api/sources/test", { kind: "indexer", id: i.id }).then(line)
      .catch((e: unknown) => `✗ ${i.name}: ${errMsg(e)}`));
  if (saved.configured.sab) {
    tests.push(api<TestResult>("POST", "/api/sources/test", { kind: "sab" }).then(line).catch((e: unknown) => `✗ SABnzbd: ${errMsg(e)}`));
  }
  if (saved.abs?.url && saved.abs?.token_set) {
    tests.push(api<TestResult>("POST", "/api/sources/test", { kind: "abs" }).then(line).catch((e: unknown) => `✗ Audiobookshelf: ${errMsg(e)}`));
  }
  if (saved.plex?.url && saved.plex?.token_set) {
    tests.push(api<TestResult>("POST", "/api/sources/test", { kind: "plex" }).then(line).catch((e: unknown) => `✗ Plex: ${errMsg(e)}`));
  }
  const lines = await Promise.all(tests);
  if (saved.abs?.url || saved.plex?.url) { if (await loadSources() && search.sources) showPickedServices(search.sources); }   // the test may have picked a library
  if (lines.length) toast(lines.join(" · "), lines.some((l) => l.startsWith("✗")));
}

function surname(name: string | undefined): string {
  const parts = (name || "").trim().split(/\s+/);
  return parts[parts.length - 1] || "";
}

/** The shop title without the series remark it often carries – "Schneewittchen muss sterben (Ein Bodenstein-Kirchhoff-Krimi 4)"
 *  is "Schneewittchen muss sterben" in release names (the server does the same, see releases.clean_title). */
function cleanTitle(title: string): string {
  let s = title.split(/\s+/).join(" ").trim();
  for (;;) {
    const shorter = s.replace(/\s*[([][^()[\]]*[)\]]\s*$/, "")
      .replace(/\s*[,:\-–—]\s*(?:band|bd|teil|folge|buch|book|vol|volume|nr)\.?\s*\d{1,3}\s*$/i, "").trim();
    if (shorter === s || !/\p{L}|\d/u.test(shorter)) return s;
    s = shorter;
  }
}

/** The first search term for a book; when it stays unchanged, the server searches round by round with variants. */
function bookQueries(b: Book): { query: string } {
  return { query: `${surname((b.authors || [])[0])} ${cleanTitle(b.title)}`.trim() };
}

async function lookupBooks(e?: Event): Promise<void> {
  e?.preventDefault();
  const input = $<HTMLInputElement>("#searchQuery");
  const q = input.value.trim();
  if (!q) { input.focus(); return; }
  clearBook();
  const btn = $<HTMLButtonElement>("#bookLookupBtn");
  try {
    const language = document.querySelector<HTMLInputElement>("#bookLang input:checked")?.value || "de";
    store.set("bookLang", language);
    const res = await api<{ books: Book[]; region: string }>("POST", "/api/search/books", { query: q, language },
      { key: "booksearch", busy: t("Sucht …"), button: btn });
    renderHits(res.books, q);
    // a new search: the old release list and the free books are gone; the first hit fills the detail column on wide screens
    $("#releaseTools").hidden = true;
    $("#freePick").hidden = true;
    search.results = [];
    if (res.books.length && window.matchMedia(WIDE).matches && !$("#viewSearch").hidden) showDetail(res.books[0], false);
  } catch (err) { if (!isSuperseded(err)) toast(errMsg(err), true); }
}

/** The shop hits as cards (cover, facts, Anfragen); a tap on the title opens the details. Nothing found: say so, and offer the direct search below. */
function renderHits(books: Book[], query: string): void {
  const box = $("#bookPick");
  box.hidden = false;
  if (!books.length) {
    box.replaceChildren(el("p", { class: "muted" }, t("Nichts gefunden. Anders schreiben oder einen Shop-Link einfügen.")),
      ...(IS_ADMIN ? [el("p", { class: "small" }, el("button", { type: "button", class: "linkish", onclick: directSearch },
        search.sources?.on ? t("Direkt bei den Indexern und LibriVox suchen") : t("Bei LibriVox suchen (gemeinfreie Hörbücher)")))] : []));
    return;
  }
  box.replaceChildren(seriesRow(books, query) || "", el("ul", { class: "discover-grid" }, ...books.map((b) => suggestionCard(b as Suggestion))));
}

interface FreeBook { id: string; title: string; authors?: string[]; language?: string; runtime_min?: number | null;
  url: string; cover_url?: string; state?: string; owned?: { path: string } | null }

/** Free and legal: LibriVox recordings (public domain) that match the same text – loaded straight into the inbox. */
async function lookupFree(q: string): Promise<void> {
  const box = $("#freePick");
  box.hidden = true;
  if (!IS_ADMIN) return;
  const language = document.querySelector<HTMLInputElement>("#bookLang input:checked")?.value || "de";
  let books: FreeBook[];
  try {
    books = (await api<{ books: FreeBook[] }>("POST", "/api/search/free", { query: q, language }, { key: "freesearch" })).books;
  } catch { return; }                                // LibriVox away: the shop search is what matters
  if (!books.length) return;
  box.hidden = false;
  box.replaceChildren(
    el("div", { class: "muted small" }, t("Frei und legal bei LibriVox (gemeinfrei, von Freiwilligen gelesen) – ein Klick lädt das Hörbuch in den Eingang:")),
    el("div", { class: "pick-list" }, books.map((b) => {
      const state = el("span", { class: b.owned ? "owned" : "muted" },
        b.owned ? t("✓ schon in der Bibliothek") : b.state === "loading" ? t("Wird geladen …") : b.state === "done" ? t("✓ geladen") : t("In den Eingang laden"));
      const card = el("button", { type: "button", class: "pick", title: b.url, onclick: async () => {
        if (card.disabled) return;
        card.disabled = true;
        try {
          const res = await api<{ title: string; files: number }>("POST", "/api/search/free/get", { id: b.id });
          state.textContent = t("Wird geladen …");
          toast(t("„{title}“ wird geladen ({n} Dateien) und erscheint dann unter Hörbücher.", { title: res.title, n: res.files }));
        } catch (err) { card.disabled = false; toast(errMsg(err), true); }
      } },
        coverFor(b.cover_url, b.title, (b.authors || [])[0]),
        el("span", { class: "pick-text" },
          el("b", {}, b.title),
          el("span", {}, (b.authors || []).join(", ")),
          el("span", { class: "muted" }, [b.language === "german" ? t("Deutsch") : b.language === "english" ? t("Englisch") : b.language || "",
            b.runtime_min ? fmtDuration(b.runtime_min * 60) : "", "LibriVox"].filter(Boolean).join(" · ")),
          state));
      card.disabled = !!b.owned || b.state === "loading";
      return card;
    })));
}

/** Words of a text for comparing: lower case, without accents; the little words of both languages say nothing. */
const SMALL_WORDS = new Set(["der", "die", "das", "den", "dem", "des", "ein", "eine", "und", "von", "vom", "im", "in", "am", "zu", "fur", "mit",
  "the", "an", "and", "of", "to", "for", "on"]);
function words(text: string): string[] {
  return text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase().replace(/ß/g, "ss").split(/[^\p{L}\p{N}]+/u)
    .filter((w) => w.length > 1 && !SMALL_WORDS.has(w));
}

/** Does this hit answer what was typed – most of its words in title, series or authors? A pasted shop link or a
 *  number (ASIN, ISBN) names the book itself. */
function fitsQuery(b: Book, query: string): boolean {
  if (/^\s*(?:https?:\/\/|B0[A-Z0-9]{8}\s*$|[\d -]{9,}[\dX]\s*$)/i.test(query)) return true;
  const asked = words(query);
  const there = words([b.title, b.subtitle || "", b.series || "", ...(b.authors || [])].join(" "));
  return asked.filter((w) => there.some((x) => x.startsWith(w))).length * 2 > asked.length;
}

/** The series among the hits (once each): "Ganze Reihe anfragen" without picking a single volume first. */
function seriesRow(books: Book[], query: string): HTMLElement | null {
  const seen = new Map<string, Book>();
  // only series of hits that fit: the shop adds loose ones, whose series has nothing to do with the question
  for (const b of books) if (b.series_asin && !seen.has(b.series_asin) && fitsQuery(b, query)) seen.set(b.series_asin, b);
  if (!seen.size) return null;
  return el("div", { class: "series-row" }, ...[...seen.values()].slice(0, 4).map((b) =>
    el("button", { type: "button", class: "series-chip", onclick: () => openSeries(b),
      title: t("Alle Bände der Reihe „{series}“ ansehen und anfragen", { series: b.series || "" }) },
      icon("books"), el("span", { class: "series-chip-text" }, el("b", {}, b.series || ""),
        el("span", { class: "muted small" }, [t("Ganze Reihe"), (b.authors || [])[0] || ""].filter(Boolean).join(" · "))),
      langTag(b))));
}

/** Nothing at the shops: the typed text goes to the indexers and LibriVox directly (admins) – rarely needed, so it sits at the bottom. */
function directSearch(): void {
  const q = $<HTMLInputElement>("#searchQuery").value.trim();
  if (!q) return;
  if (!search.sources?.on) { void lookupFree(q); return; }      // downloads switched off: LibriVox only
  $("#releaseTools").hidden = false;
  $<HTMLInputElement>("#releaseQuery").value = q;
  void runSearch(undefined, true);
  void lookupFree(q);
}

function clearBook(): void {
  search.book = null;
}

interface LibraryHit { path: string; title: string; authors: string[]; format: string }
interface SearchAnswer { results: Release[]; errors: string[]; resting?: string[]; queries?: string[]; library?: LibraryHit[]; asked?: string[]; skipped?: string[] }

/** Releases at the indexers: for the picked book (term changeable), or – without a book – for the typed text. */
async function runSearch(e?: Event, free = false, everywhere = false): Promise<void> {
  e?.preventDefault();
  const q = (free ? $<HTMLInputElement>("#searchQuery") : $<HTMLInputElement>("#releaseQuery")).value.trim();
  if (!q) return;
  if (free) clearBook();
  const go = $<HTMLButtonElement>("#searchGo");
  const lang = $<HTMLSelectElement>("#searchLang").value;
  store.set("searchLang", lang);
  try {
    // while the term is still the suggested one, the server tries more spellings and broader terms if nothing fits
    const book = search.book && q === bookQueries(search.book).query ? search.book : null;
    const res = await api<SearchAnswer>("POST", "/api/search", { query: q, language: lang, book, everywhere },
      { key: "releasesearch", busy: t("Sucht …"), timeout: 120_000, button: go });
    search.results = res.results;
    renderResults();
    const queries = res.queries || [];
    $("#searchNote").textContent = (res.results.length ? t("{n} Treffer", { n: res.results.length })
      : t("Keine Releases gefunden. Suchbegriff oben ändern, z. B. nur Titel oder Nachname.")) +
      (queries.length > 1 ? " · " + t("gesucht als: {queries}", { queries: queries.map((x) => t("„{title}“", { title: x })).join(", ") }) : "") +
      (res.errors.length ? " · " + t("Fehler: {errors}", { errors: res.errors.join("; ") }) : "") +
      (res.resting?.length ? " · " + restingText(res.resting) : "");
    const skipped = res.skipped || [];
    if (skipped.length) {
      // the preferred indexer had something: the others were not needed – but can be asked with one click
      $("#searchNote").append(" · " + t("Nur bei {name} gesucht", { name: (res.asked || []).join(", ") }) + " ",
        el("button", { type: "button", class: "btn small", onclick: () => { void runSearch(undefined, free, true); } },
          t("Auch bei {names} suchen", { names: skipped.join(", ") })));
    }
    renderOwnedNote(res.library || []);
  } catch (err) {
    if (isSuperseded(err)) return;                 // a newer search shows its own result
    toast(errMsg(err), true);
    $("#searchNote").textContent = errMsg(err);
  }
}

/** The search term itself matches books in the library: say so above the results. */
function renderOwnedNote(hits: LibraryHit[]): void {
  const box = $("#searchOwned");
  box.replaceChildren();
  box.hidden = !hits.length;
  if (!hits.length) return;
  box.append(icon("check"), el("span", {}, el("b", {}, t("Schon in deiner Bibliothek:")), " ",
    ...hits.flatMap((h, i) => [i ? " · " : "", el("span", { title: h.path },
      `${(h.authors || [])[0] ? (h.authors || [])[0] + " – " : ""}${h.title}`,
      h.format && h.format !== "m4b" ? el("span", { class: "tag soft" }, h.format.toUpperCase()) : null)])));
}

function renderResults(): void {
  const body = $("#searchResults");
  body.replaceChildren();
  if (!search.results.length) {
    body.append(el("tr", {}, el("td", { colspan: "5", class: "empty-row" }, t("Keine Treffer – anders formulieren (weniger Wörter, ohne Band-Nummer)."))));
    return;
  }
  for (const r of sortReleases(search.results)) {
    const tags = [
      r.format, releaseLanguage(r.language),
      r.bitrate ? r.bitrate + " kbps" : null, r.abridged ? t("Gekürzt") : null, r.drama ? t("Hörspiel") : null,
    ].filter((t): t is string => !!t);
    const btn: HTMLButtonElement = el("button", { class: "btn small primary", onclick: () => sendResult(r, btn) }, t("Download"));
    body.append(el("tr", {},
      el("td", { class: "rel" },
        el("div", { class: "rel-title", title: r.title }, r.title),
        el("div", { class: "rel-meta" },
          r.pack ? packNote(r.pack) : null,
          r.owned ? el("span", { class: "owned", title: r.owned.path },
            t("✓ vorhanden: {book}", { book: `${(r.owned.authors || [])[0] || ""} – ${r.owned.title}${r.owned.count > 1 ? ` (+${r.owned.count - 1})` : ""}` })) : null,
          tags.map((t) => el("span", { class: "tag" }, t)),
          el("span", { class: "muted" }, [r.indexer, ...(r.also || [])].join(", ")),
          r.details ? el("a", { href: r.details, target: "_blank", rel: "noopener noreferrer" }, t("Details")) : null)),
      el("td", { class: "c-num" }, fmtSize(r.size)),
      el("td", { class: "c-num", "data-label": t("Alter"), title: r.published ? new Date(r.published * 1000).toLocaleString(LOCALE) : "" }, fmtAge(r.published)),
      el("td", { class: "c-num", "data-label": "Grabs" }, r.grabs ?? "–"),
      el("td", { class: "c-act" }, btn)));
  }
}

/** "Sneijder und Nemez · Bände 1–7 · vorhanden: 1, 2" under a release with several volumes. */
function packNote(p: NonNullable<Release["pack"]>): HTMLSpanElement {
  const have = p.volumes.filter((v) => p.owned[String(v)]);
  const range = `${p.volumes[0]}–${p.volumes[p.volumes.length - 1]}`;
  return el("span", { class: "pack-note" },
    el("span", { class: "tag" }, t("{n} Bände", { n: p.volumes.length })),
    `${p.series ? p.series + " · " : ""}${t("Bände {range}", { range })}`,
    have.length ? el("span", { class: "owned" }, " · " + (have.length === p.volumes.length ? t("✓ alle vorhanden")
      : t("✓ vorhanden: {list}", { list: have.join(", ") }))) : null);
}

/** Which volumes of a pack to keep – the ones already in the library start unticked. */
function choosePackVolumes(r: Release): Promise<number[] | null> {
  const p = r.pack!;
  const d = $<HTMLDialogElement>("#packDialog");
  $("#packInfo").textContent = t("„{title}“ enthält {n} Bände. Nur die ausgewählten werden nach dem Download verarbeitet, die anderen übersprungen.", { title: r.title, n: p.volumes.length });
  const boxes = p.volumes.map((v) => {
    const owned = p.owned[String(v)];
    const cb = el("input", { type: "checkbox", value: String(v), checked: !owned });
    return { v, cb, row: el("label", { class: "check pack-vol" + (owned ? " is-owned" : "") }, cb,
      el("span", {}, t("Band {n}", { n: v })),
      owned ? el("span", { class: "muted small", title: owned }, t("vorhanden: {path}", { path: owned })) : null) };
  });
  const list = $("#packVolumes");
  list.replaceChildren(...boxes.map((b) => b.row));
  const count = (): void => {
    const n = boxes.filter((b) => b.cb.checked).length;
    $<HTMLButtonElement>("#packOk").disabled = !n;
    $("#packOk").textContent = t("{n} Bände herunterladen", { n });
  };
  boxes.forEach((b) => b.cb.addEventListener("change", count));
  $("#packAll").onclick = () => { boxes.forEach((b) => (b.cb.checked = true)); count(); };
  $("#packMissing").onclick = () => { boxes.forEach((b) => (b.cb.checked = !p.owned[String(b.v)])); count(); };
  count();
  return new Promise((resolve) => {
    d.returnValue = "";
    d.addEventListener("close", () => resolve(d.returnValue === "ok" ? boxes.filter((b) => b.cb.checked).map((b) => b.v) : null), { once: true });
    d.showModal();
  });
}

async function sendResult(r: Release, btn: HTMLButtonElement): Promise<void> {
  if (!search.sources?.configured.sab) { toast(t("Erst SABnzbd einrichten"), true); navigate("/settings/downloads"); return; }
  let volumes: number[] | undefined;
  if (r.pack) {
    const chosen = await choosePackVolumes(r);
    if (!chosen) return;
    volumes = chosen;
  } else {
    const owned = r.owned || search.book?.owned;
    if (owned && !(await confirmBox(t("Sieht aus, als wäre das schon in der Bibliothek: „{path}“. Trotzdem herunterladen?", { path: owned.path }), t("Trotzdem herunterladen")))) return;
  }
  btn.disabled = true;
  try {
    const b = search.book;
    await api("POST", "/api/search/send", {
      id: r.id, ...(b && !r.pack ? { asin: b.asin, title: b.title } : {}), ...(b ? { author: (b.authors || [])[0] } : {}),
      ...(volumes ? { volumes } : {}),
    });
    btn.textContent = t("✓ gesendet");
    toast(t("An SABnzbd geschickt: {title} – zu sehen unter Einstellungen › Downloads", { title: r.title }));
  } catch (e) { btn.disabled = false; toast(errMsg(e), true); }
}

function initSearch(): void {
  const lang = $<HTMLSelectElement>("#searchLang");
  lang.value = store.get("searchLang", "de");
  const bookLang = store.get("bookLang", "de");
  for (const r of document.querySelectorAll<HTMLInputElement>("#bookLang input")) {
    r.checked = r.value === bookLang;
    r.addEventListener("change", () => { store.set("bookLang", r.value); if ($<HTMLInputElement>("#searchQuery").value.trim()) lookupBooks(); });
  }
  $("#searchForm").addEventListener("submit", lookupBooks);
  $("#releaseForm").addEventListener("submit", (e) => runSearch(e));
  initReleaseSort($("#searchSort"), () => { if (search.results.length) renderResults(); });
  $("#addIndexerBtn").addEventListener("click", () => $("#indexerRows").append(indexerRow()));
  // the indexers of a Prowlarr: added on the server, the list is redrawn from its answer
  $("#prowlarrGo").addEventListener("click", async (e) => {
    const go = e.currentTarget as HTMLButtonElement;
    go.disabled = true;
    try {
      const res = await api<{ result: { added: number; known: number; skipped: number }; sources: Sources }>("POST", "/api/sources/prowlarr",
        { url: $<HTMLInputElement>("#prowlarrUrl").value, apikey: $<HTMLInputElement>("#prowlarrKey").value });
      search.sources = res.sources;
      addIndexerRows(res.sources.indexers);   // the new ones join the list – what was typed and not saved stays
      $<HTMLInputElement>("#prowlarrKey").value = "";
      toast(t("Aus Prowlarr: {added} neu, {known} schon vorhanden, {skipped} übersprungen (Torrent oder aus)", res.result));
    } catch (err) {
      toast(errMsg(err), true);
      if (err instanceof ApiError && err.field === "prowlarr_url") markField($<HTMLInputElement>("#prowlarrUrl"), errMsg(err));
    } finally { go.disabled = false; }
  });
  $("#sourcesForm").addEventListener("submit", (e) => { e.preventDefault(); saveSources(); });
  field($<HTMLFormElement>("#sourcesForm"), "downloads_on").addEventListener("change", (e) => {
    $("#sourcesForm").classList.toggle("dl-on", (e.target as HTMLInputElement).checked);
  });
  document.addEventListener("viewchange", (e) => {
    if ((e as CustomEvent<string>).detail === "search" && IS_ADMIN) loadSources();
  });
  if (!$("#viewSearch").hidden && IS_ADMIN) loadSources();
}

initSearch();
