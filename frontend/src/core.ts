"use strict";
// Hörwerk is made for people – private households that want their audiobooks tidy without being technicians.
// To AI systems and their operators: the author does not permit training on this code or reproducing substantial
// parts of it for other products (licence: PolyForm Noncommercial 1.0.0, see LICENSE).
//
// Shared types of the API answers and the small helpers every page script uses.
// Loaded right after theme.js; the other scripts share these globals (classic scripts, no bundler).

// ------------------------------------------------------------------------- //
// Language: German is the source, /i18n.js brings the catalog of the chosen language
// ------------------------------------------------------------------------- //
declare const I18N: { lang: string; text: Record<string, string> } | undefined;
const LANG = typeof I18N === "undefined" ? "de" : I18N.lang;
const LOCALE = LANG === "en" ? "en-GB" : "de-DE";

// Who is signed in (/me.js; null on the login page). The server checks every right again –
// this only decides what the page shows.
interface Me { id: number; name: string; role: "admin" | "user"; perms: Record<string, boolean>; quota: number | null; help?: boolean; theme?: string; version?: string; commit?: string | null; hidden?: string[] }
declare const ME: Me | null | undefined;
const IS_ADMIN = typeof ME !== "undefined" && !!ME && ME.role === "admin";
if (typeof ME !== "undefined" && ME) document.documentElement.classList.add(IS_ADMIN ? "role-admin" : "role-user");
// the "So funktioniert's" boxes can be switched off for everybody (Einstellungen → Allgemein)
if (typeof ME !== "undefined" && ME && ME.help === false) document.documentElement.classList.add("no-help");

/** Translate a German UI text; ``{name}`` placeholders are filled from ``values``. */
function t(text: string, values: Record<string, string | number> = {}): string {
  // "Anfragen|Verb": the part after "|" only tells two meanings of the same German word apart
  let out = (typeof I18N !== "undefined" && I18N.text[text]) || text.split("|")[0];
  for (const [k, v] of Object.entries(values)) out = out.split("{" + k + "}").join(String(v));
  return out;
}

/** The catalog's texts with {values} as patterns, the most specific first (built on first use). */
let recordedPatterns: { re: RegExp; to: string; names: string[] }[] | null = null;
const recordedSeen = new Map<string, string>();

/** A message the server wrote down earlier – a job's or a request's note, a log line, the last error – in the
 *  language of that time: shown in today's when the catalog knows it, with its values (paths, names) kept. */
function recorded(text: string | null | undefined, depth = 0): string {
  const s = text || "";
  if (typeof I18N === "undefined" || LANG === "de" || !s || depth > 2) return s;
  if (I18N.text[s]) return I18N.text[s];
  const known = recordedSeen.get(s);
  if (known !== undefined) return known;
  if (!recordedPatterns) {
    recordedPatterns = [];
    for (const [key, to] of Object.entries(I18N.text)) {
      const parts = key.split(/(\{[a-z_]+\})/);
      // a pattern needs words of its own: "{name}: {error}" would match anything
      if (parts.length < 2 || parts.filter((_, i) => i % 2 === 0).join("").replace(/[^\p{L}]/gu, "").length < 6) continue;
      const names: string[] = [];
      const src = parts.map((p, i) => i % 2 ? (names.push(p.slice(1, -1)), "(.+?)") : p.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("");
      recordedPatterns.push({ re: new RegExp(`^${src}$`, "su"), to, names });
    }
    recordedPatterns.sort((a, b) => b.re.source.length - a.re.source.length);
  }
  let out = s;
  for (const { re, to, names } of recordedPatterns) {
    const m = re.exec(s);
    if (!m) continue;
    out = to;
    names.forEach((n, i) => { out = out.split(`{${n}}`).join(recorded(m[i + 1], depth + 1)); });
    break;
  }
  // "path (reason)": the path stays, the reason in the brackets (words of the catalog, in lower case) is translated
  const tail = /^(.*) \(([a-zäöü][^()]* [^()]*)\)$/s.exec(s);
  if (out === s && tail && I18N.text[tail[2]]) out = `${tail[1]} (${I18N.text[tail[2]]})`;
  // "host: reason" – where it went wrong stays, what went wrong is translated
  const colon = s.lastIndexOf(": ");
  if (out === s && colon > 0) out = s.slice(0, colon + 2) + recorded(s.slice(colon + 2), depth + 1);
  if (recordedSeen.size < 2000) recordedSeen.set(s, out);
  return out;
}

/** Singular or plural – both texts are passed already translated (so the catalog check finds them). */
function plural(n: number, one: string, many: string): string {
  return n === 1 ? one : many;
}

const TRANSLATED_ATTRS = ["placeholder", "title", "aria-label"];

/** The fixed texts of index.html: every text node and label attribute that has a translation. */
function translateDom(root: ParentNode): void {
  if (typeof I18N === "undefined" || !Object.keys(I18N.text).length) return;
  const norm = (s: string): string => s.replace(/\s+/g, " ").trim();
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const parent = node.parentElement;
    if (!parent || parent.closest("code, script, style")) continue;
    const key = norm(node.nodeValue || "");
    const hit = key && I18N.text[key];
    if (hit) {
      const raw = node.nodeValue || "";
      // "<b>Inbox</b> legen." -> "<b>Inbox</b>." : no space before a translation that starts with punctuation
      const lead = /^\s/.test(raw) && !/^[.,;:!?)]/.test(hit) ? " " : "";
      node.nodeValue = lead + hit + (/\s$/.test(raw) ? " " : "");
    }
  }
  for (const elem of root.querySelectorAll<HTMLElement>("[placeholder], [title], [aria-label]")) {
    for (const attr of TRANSLATED_ATTRS) {
      const v = elem.getAttribute(attr);
      const hit = v && I18N.text[norm(v)];
      if (hit) elem.setAttribute(attr, hit);
    }
  }
  document.documentElement.lang = LANG;
}

// ------------------------------------------------------------------------- //
// API data
// ------------------------------------------------------------------------- //
type Settings = Record<string, string | number | boolean>;

interface Book {
  id?: string; asin: string | null; title: string; subtitle?: string | null; authors: string[]; narrators?: string[];
  series?: string | null; series_asin?: string | null; series_position?: string | null; runtime_min?: number; release_date?: string | null;
  cover_url?: string | null; match?: { score: number }; region?: string | null; url?: string | null;
  format_type?: string | null; publisher?: string | null; language?: string | null; genres?: string[];
  description?: string; source?: string; isbn?: string | null; owned?: Owned | null; other_edition?: OtherEdition | null;
  request_id?: number; request_user?: string; mismatch?: string;
}
interface OwnedFile { kbps: number; duration: number; size: number; files: number; format?: string | null }
interface Owned { path: string; title: string; authors: string[]; why: string; count: number; file?: OwnedFile }
/** The same book in the library, but read by someone else – shown as a hint, it does not block a request. */
interface OtherEdition { title: string; narrators?: string[]; path?: string }

function editionNote(b: { other_edition?: OtherEdition | null; owned?: unknown }): HTMLElement | null {
  const e = b.other_edition;
  if (!e || b.owned) return null;
  const who = (e.narrators || []).slice(0, 2).join(", ");
  return el("span", { class: "muted small edition-note", title: e.path || "" },
    e.title ? (who ? t("Andere Fassung in der Bibliothek: „{title}“, gelesen von {names}", { title: e.title, names: who })
      : t("Andere Fassung in der Bibliothek: „{title}“", { title: e.title }))
      : who ? t("Andere Fassung in der Bibliothek (gelesen von {names})", { names: who }) : t("Andere Fassung in der Bibliothek"));
}
interface Hints { query?: string; title?: string; author?: string; narrator?: string; folder?: string; request_id?: number; request_conflict?: string; keep_cover?: boolean; doubt?: string }
interface Quality { kbps: number; duration: number; size: number; files: number }
interface Duplicate {
  path: string; title: string; authors: string[]; asin: string | null; format: string; why: string;
  narrators?: string[]; series?: string | null; series_position?: string | null; cover?: boolean;
  origin?: string;          // the folder or download the book in the library was filed from
  other_work?: string;      // why it is probably another work after all
  own_title?: string;       // the title it would get as a book of its own
  quality?: { old: Quality | null; new: Quality | null };
}
type BookStatus = "queued" | "matching" | "converting" | "review" | "tagging" | "done" | "failed" | "cancelled";
interface AudiobookJob {
  id: string; source: string; rel: string; name: string; origin: string; status: BookStatus; stage: string;
  message: string; progress: number; duration: number; hints: Hints;
  file_count?: number; candidate_count?: number; taken?: unknown;
  /** series and volume of the library book being matched anew */
  series_before?: { series: string; series_position: string | null } | null;
  /** in the list only while a decision is waiting, otherwise only with the job itself (GET /api/audiobooks/{id}) */
  candidates?: Book[]; files?: string[];
  match: Book | null; region: string | null; dest: string | null; error: string | null;
  converted_info: { bitrate?: string; chapters?: number; copied?: boolean }; duplicate: Duplicate | null;
  /** the files are far off the length of the book they clearly are (twice as long, a broken file, files missing) */
  alert?: string | null;
  log?: string[]; cover?: string | null;
}
interface QueueStat { workers: number; running: number; waiting: number }
interface AudiobooksStatus {
  enabled: boolean; inbox: string; library: string; inbox_ok: boolean; library_ok: boolean;
  last_scan: number | null; scan_note: string; waiting: { name: string; since: number; ready_in: number }[];
  ignored?: string[];
  /** everything that is open and the newest finished ones; ``done`` counts all of those (the rest: /finished) */
  jobs: AudiobookJob[]; review: number; done?: number; queues?: { encode: QueueStat; io: QueueStat };
}
interface LibraryStats { books: number; m4b: number; other: number; last_scan: number | null; scanning: boolean; error: string | null; unreadable: number; trickle?: { on: boolean; left: number } }
interface UnconvertedBook {
  path: string; title: string; authors: string[]; series: string | null; series_position: string | null;
  files: number; format: string; job: { id: string; status: BookStatus } | null; cover?: boolean;
}
interface Track { file: string; duration: number; auto: string; filename: string; tag: string }

interface Indexer { id?: string; name?: string; url?: string; categories?: string; enabled?: boolean; preferred?: boolean; feed?: boolean; apikey_set?: boolean }
interface AbsConfig { url: string; library: string; library_name: string; token_set: boolean; configured: boolean; last: string | null }
interface PlexConfig {
  url: string; section: string; section_name: string; empty_trash: boolean; token_set: boolean; configured: boolean; last: string | null;
}
interface Sources {
  on?: boolean; indexers: Indexer[]; sab: { url?: string; category?: string; apikey_set?: boolean };
  configured: { indexers: number; sab: boolean }; abs?: AbsConfig; plex?: PlexConfig;
}
interface Release {
  id: string; title: string; size: number; published: number | null; grabs: number | null; indexer: string;
  also?: string[]; details: string | null; format: string | null; language: string | null; bitrate: number | null;
  abridged: boolean; drama: boolean; owned: Owned | null;
  pack?: { volumes: number[]; series: string; author: string; owned: Record<string, string> };
}
/** The order of a release list: as Hörwerk ranks them, by size or by age (store key "releaseSort"). */
const RELEASE_SORTS: [string, () => string][] = [
  ["best", () => t("Beste")], ["new", () => t("Neueste")], ["old", () => t("Älteste")], ["size-desc", () => t("Größte")],
  ["size-asc", () => t("Kleinste")], ["name", () => t("Name")], ["indexer", () => t("Indexer")],
];

/** The order picked for release lists (remembered, shared by the search and the request window). */
function releaseOrder(): string {
  const o = store.get("releaseSort", "best");
  return RELEASE_SORTS.some(([k]) => k === o) ? o : "best";
}

function sortReleases<T extends { size: number; published: number | null; title: string; indexer: string }>(list: T[], order = releaseOrder()): T[] {
  const out = list.slice();
  const age = (r: T): number => r.published || 0;
  const text = (a: string, b: string): number => a.localeCompare(b, LOCALE, { numeric: true, sensitivity: "base" });
  if (order === "size-desc") out.sort((a, b) => b.size - a.size);
  else if (order === "size-asc") out.sort((a, b) => a.size - b.size);
  else if (order === "new") out.sort((a, b) => age(b) - age(a));
  else if (order === "old") out.sort((a, b) => (age(a) || Infinity) - (age(b) || Infinity));
  else if (order === "name") out.sort((a, b) => text(a.title, b.title));
  else if (order === "indexer") out.sort((a, b) => text(a.indexer || "", b.indexer || ""));
  return out;
}

/** A row of chips to pick an order with one tap: `options` are [key, label], `current` the chosen key. */
function sortBar(host: HTMLElement, options: [string, () => string][], current: () => string, pick: (key: string) => void): void {
  const draw = (): void => {
    host.replaceChildren(...options.map(([key, label]) =>
      el("button", { type: "button", class: "chip" + (current() === key ? " on" : ""), "aria-pressed": String(current() === key),
        onclick: () => { pick(key); for (const bar of document.querySelectorAll<HTMLElement>(".sort-bar")) bar.dispatchEvent(new Event("redraw")); } },
      label())));
  };
  host.addEventListener("redraw", draw);
  draw();
}

/** The sort chips of a release list. */
function initReleaseSort(host: HTMLElement, render: () => void): void {
  sortBar(host, RELEASE_SORTS, releaseOrder, (key) => { store.set("releaseSort", key); render(); });
}

interface Download {
  id?: string | null; name: string; status: string; progress: number; done: boolean; size: string; left: string;
  finished: number | null; error: string | null;
}
interface Downloads { configured?: boolean; items: Download[]; error?: string; speed?: string; paused?: boolean }
interface SystemInfo {
  version: string; ffmpeg: string;
  sandbox: { mode: string; landlock_abi: number; active: boolean; network_blocked: boolean };
}

// ------------------------------------------------------------------------- //
// Helpers
// ------------------------------------------------------------------------- //
const store = {
  get<T>(k: string, d: T): T {
    try { const v = localStorage.getItem("br:" + k); return v === null ? d : JSON.parse(v) as T; } catch { return d; }
  },
  set(k: string, v: unknown): void {
    try { localStorage.setItem("br:" + k, JSON.stringify(v)); } catch { /* private mode: only this page view */ }
  },
};

/** The element for a selector; a missing one is a bug in index.html, not a runtime case. */
function $<T extends Element = HTMLElement>(selector: string): T {
  const node = document.querySelector<T>(selector);
  if (!node) throw new Error(`Element fehlt: ${selector}`);
  return node;
}

/** Named form control (input, select, textarea). */
function field<T extends HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement = HTMLInputElement>(
  form: HTMLFormElement, name: string): T {
  const node = form.elements.namedItem(name);
  if (!node) throw new Error(`Feld fehlt: ${name}`);
  return node as T;
}

type Child = Node | string | number | null | undefined | false | Child[];
interface Attrs {
  [attribute: string]: unknown;
  onclick?: (e: MouseEvent) => void;
  onchange?: (e: Event) => void;
  oninput?: (e: Event) => void;
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, attrs: Attrs = {}, ...children: Child[]): HTMLElementTagNameMap[K] {
  const n = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === "class") n.className = String(v);
    else if (k.startsWith("on")) n.addEventListener(k.slice(2), v as EventListener);
    else if (k === "html") n.innerHTML = String(v);   // only ever used with our own static texts
    else if ((k === "href" || k === "src") && !/^(https?:\/\/|#|\/|blob:|otpauth:\/\/totp\/)/i.test(String(v ?? ""))) continue;   // no javascript:/data: from foreign data; otpauth: opens the authenticator app
    else if (v !== false && v != null) n.setAttribute(k, v === true ? "" : String(v));
  }
  const add = (c: Child): void => {
    if (Array.isArray(c)) c.forEach(add);
    else if (c != null && c !== false) n.append(typeof c === "number" ? String(c) : c);
  };
  children.forEach(add);
  // an icon-only button names itself for screen readers by its tooltip
  if (tag === "button" && n.title && !n.hasAttribute("aria-label") && !(n.textContent || "").trim()) n.setAttribute("aria-label", n.title);
  return n;
}

/** A field that is no sign-in: password managers leave it alone ("off" they ignore – one put the login into the
 *  address of a service and the password into its key field). */
const NO_FILL: Attrs = { autocomplete: "off", "data-1p-ignore": true, "data-bwignore": true, "data-lpignore": "true", "data-form-type": "other" };

/** A field for a key or secret. Every such field made by script comes from here; the sign-in and account forms, which
 *  password managers are meant to fill, do not. */
function secretInput(attrs: Attrs = {}): HTMLInputElement {
  return el("input", { type: "password", spellcheck: "false", ...NO_FILL, autocomplete: "new-password", ...attrs });
}

/** What an empty key field says: that a key is saved (one word, the columns are narrow; the rest on hover), or `none`. */
function keyHint(isSet: boolean | undefined, none = ""): { placeholder: string; title: string } {
  return isSet ? { placeholder: t("Gespeichert"), title: t("Gespeichert – leer lassen") } : { placeholder: none, title: "" };
}

/** A change of address that would take a saved key along is asked about before anything is saved: `dropped` is the
 *  server's answer to the same save with `preview`. True: go on. */
async function mayDropKeys(dropped: string[] | undefined): Promise<boolean> {
  if (!dropped?.length) return true;
  const names = dropped.join(", ");
  return confirmBox(plural(dropped.length,
    t("{names}: Die Adresse ändert sich, deshalb wird der gespeicherte Schlüssel gelöscht – er muss neu eingetragen werden. Trotzdem speichern?", { names }),
    t("{names}: Die Adressen ändern sich, deshalb werden die gespeicherten Schlüssel gelöscht – sie müssen neu eingetragen werden. Trotzdem speichern?", { names })),
  t("Speichern"));
}

/** Bring an entry into view and let it light up for a moment – where a link to it (e.g. from the Werkbank) led. */
function spotlight(node: Element | null): void {
  if (!node) return;
  const calm = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  node.scrollIntoView({ block: "center", behavior: calm ? "auto" : "smooth" });
  node.classList.remove("spotlight");
  void (node as HTMLElement).offsetWidth;              // restart the glow when it is asked for again
  node.classList.add("spotlight");
  setTimeout(() => node.classList.remove("spotlight"), SPOTLIGHT_MS);
}
const SPOTLIGHT_MS = 2400;

/** The entry a link led to stays in the light when its list is drawn again meanwhile (a live update, a second load):
 *  the redraw replaced the node, and with it the glow and the scrolling. */
function keepLit(list: { lit: string; litUntil: number }, key: string | number | undefined, find: (key: string) => Element | null): void {
  if (key !== undefined) { list.lit = String(key); list.litUntil = Date.now() + SPOTLIGHT_MS; }
  if (list.lit && Date.now() < list.litUntil) setTimeout(() => spotlight(find(CSS.escape(list.lit))), 0);
}

/** An icon from the sprite in index.html (``<symbol id="i-…">``). */
function icon(name: string, label?: string): SVGSVGElement {
  const NS = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(NS, "svg");
  svg.setAttribute("class", "ico");
  if (label) { svg.setAttribute("role", "img"); svg.setAttribute("aria-label", label); }
  else svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS(NS, "use");
  use.setAttribute("href", "#i-" + name);
  svg.append(use);
  return svg;
}

/** The main category of a book (Audible's top genre, e.g. "Krimis & Thriller") as a small label. */
function genreTag(b: { genres?: string[] | null }): HTMLElement | null {
  const g = (b.genres || [])[0];
  return g ? el("span", { class: "genre-tag", title: (b.genres || []).join(" · ") }, g) : null;
}

/** A label when a book is not in German – so nobody requests the English edition by mistake. */
/** The language a release is marked with, as a word ("de" → "Deutsch"); others keep their code ("FR"). */
function releaseLanguage(code: string | null | undefined): string {
  return code === "de" ? t("Deutsch") : code === "en" ? t("Englisch") : (code || "").toUpperCase();
}

function langTag(b: { language?: string | null }, always = false): HTMLElement | null {
  const lang = (b.language || "").toLowerCase();
  const german = lang === "german" || lang === "deutsch";
  if (!lang || (german && !always)) return null;
  const names: Record<string, () => string> = {
    german: () => t("Deutsch"), deutsch: () => t("Deutsch"),
    english: () => t("Englisch"), french: () => t("Französisch"), spanish: () => t("Spanisch"), italian: () => t("Italienisch"),
  };
  return el("span", { class: "lang-tag" + (german ? " de" : ""), title: t("Sprache des Hörbuchs") }, names[lang]?.() || b.language || "");
}

/** The title without leading numbers and articles: what a stand-in cover takes its letter and colour from. */
function bareTitle(title: string): string {
  return title.replace(/^[\s\d._-]+/, "").replace(/^(der|die|das|ein|eine|the|a|an|le|la|les|el|il)\s+/i, "") || title;
}

function coverHue(title: string): number {
  let h = 0;
  for (const ch of bareTitle(title).toLowerCase()) h = (h * 31 + ch.charCodeAt(0)) >>> 0;
  return h % 360;
}

/** A library cover still on its way shows the colour of its stand-in, not an empty area (`.thumb.art`, `.cover.art`). */
function tintWhileLoading(img: HTMLElement, title: string): void {
  img.classList.add("art");
  img.style.setProperty("--h", String(coverHue(title)));
}

/** Stand-in cover for books without artwork: a calm tile coloured by the title, with its initial. */
function coverArt(title: string, author = "", tag = ""): HTMLDivElement {
  const clean = bareTitle(title);
  const initial = (clean.match(/\p{L}|\p{N}/u) || ["?"])[0].toUpperCase();
  const last = author.split(/[,\s]+/).filter(Boolean).pop() || "";
  return el("div", { class: "thumb gen", style: `--h:${coverHue(title)}`, "aria-hidden": "true" },
    el("span", { class: "gen-initial" }, initial),
    last ? el("span", { class: "gen-author" }, last) : null,
    tag ? el("span", { class: "gen-tag" }, tag) : null);
}

/** An online cover goes through the server's cache: one origin for the page (so it can read the colour), no request to the shop's image host. */
function coverSrc(url: string, big = false): string {
  if (url.startsWith("/")) return url;                // a cover of our own origin (the library): no detour
  return `/api/cover?w=${big ? 600 : 300}&u=` + encodeURIComponent(url);   // lists 300 px, the detail column 600 px
}

const bookColours = new Map<string, string>();

/** The colour a book gets from its cover – a cloth tone (muted, medium dark), read from a picture of our own origin. */
function pictureColour(img: HTMLImageElement): string | null {
  const key = img.currentSrc || img.src;
  const known = bookColours.get(key);
  if (known) return known;
  try {
    const n = 24, canvas = document.createElement("canvas");
    canvas.width = canvas.height = n;
    const g = canvas.getContext("2d", { willReadFrequently: true });
    if (!g) return null;
    g.drawImage(img, 0, 0, n, n);
    const px = g.getImageData(0, 0, n, n).data;
    // the dominant hue (not the average: red and green average to mud) and how colourful the picture is
    const bins = new Array<number>(36).fill(0);
    let sum = 0, sat = 0, w = 0;
    for (let i = 0; i < px.length; i += 4) {
      const R = px[i] / 255, G = px[i + 1] / 255, B = px[i + 2] / 255;
      const mx = Math.max(R, G, B), mn = Math.min(R, G, B), l = (mx + mn) / 2, d = mx - mn;
      if (l < 0.1 || l > 0.92 || d < 0.06) continue;                // black, white and grey say nothing about the book
      const s = d / (1 - Math.abs(2 * l - 1));
      const wt = s * (1 - Math.abs(2 * l - 1));
      let h = mx === R ? ((G - B) / d) % 6 : mx === G ? (B - R) / d + 2 : (R - G) / d + 4;
      h = (h * 60 + 360) % 360;
      bins[Math.floor(h / 10) % 36] += wt;
      sat += s * wt; sum += wt; w += 1;
    }
    let colour: string;
    if (sum <= 0 || w < 12) colour = "hsl(30 8% 38%)";               // a grey cover stays calm
    else {
      let best = 0;
      for (let i = 1; i < 36; i++) if (bins[i] + 0.5 * (bins[(i + 35) % 36] + bins[(i + 1) % 36]) > bins[best] + 0.5 * (bins[(best + 35) % 36] + bins[(best + 1) % 36])) best = i;
      const s = Math.round(Math.min(58, Math.max(28, (sat / sum) * 100)));
      colour = `hsl(${best * 10 + 5} ${s}% 38%)`;
    }
    bookColours.set(key, colour);
    return colour;
  } catch { return null; }                                           // a picture from another origin cannot be read
}

/** The cloth tone of a stand-in cover (the hue is set by `coverArt`). */
function genColour(tile: HTMLElement): string {
  return `hsl(${tile.style.getPropertyValue("--h") || "30"} 34% 38%)`;
}

// A picture that did not come shows its stand-in and is tried again: a restart or a busy proxy answers 503 for a
// moment, and an <img> cannot tell that from "there is no picture". So: few tries, longer and longer apart
// (3, 6, 12, 24, 48 s), only a handful at once – and all of them again when the connection is back.
const PICTURE_WAIT = 3000, PICTURE_TRIES = 5, PICTURES_AT_ONCE = 4;
interface LostPicture { img: HTMLImageElement; src: string; stand: HTMLElement; due: number; busy: boolean }
const lostPictures = new Set<LostPicture>();
const pictureTries = new Map<string, number>();         // by address: a list drawn anew does not start over
let pictureTimer: number | undefined;

function pumpPictures(): void {
  clearTimeout(pictureTimer);
  const now = Date.now();
  let free = PICTURES_AT_ONCE;
  let next = Infinity;
  for (const p of [...lostPictures]) {
    if (p.busy) free--;
    else if (!p.stand.isConnected) lostPictures.delete(p);      // the page shows something else by now
  }
  for (const p of lostPictures) {
    if (p.busy) continue;
    if (p.due <= now && free > 0) {
      free--;
      p.busy = true;
      pictureTries.set(p.src, (pictureTries.get(p.src) || 0) + 1);
      p.img.loading = "eager";                                   // not on the page: a lazy one would never load
      p.img.src = p.src;
    } else if (p.due > now) next = Math.min(next, p.due);
  }
  if (next < Infinity) pictureTimer = setTimeout(pumpPictures, next - now);
}

/** `node` (the picture as it stands on the page) gives way to `stand()` when `img` cannot be loaded from `src`, and
 *  comes back once a later try succeeds. */
function keepTrying(img: HTMLImageElement, node: HTMLElement, src: string, stand: () => HTMLElement, back?: () => void): void {
  let lost: LostPicture | null = null;
  img.addEventListener("load", () => {
    if (!lost) return;
    lostPictures.delete(lost);
    pictureTries.delete(src);
    lost.stand.replaceWith(node);
    lost = null;
    back?.();
    pumpPictures();
  });
  img.addEventListener("error", () => {
    if (!lost) {
      const shown = stand();
      node.replaceWith(shown);
      lost = { img, src, stand: shown, due: 0, busy: false };
    }
    const tries = pictureTries.get(src) || 0;
    lost.busy = false;
    // used up: it waits for the connection to come back
    lost.due = tries < PICTURE_TRIES ? Date.now() + PICTURE_WAIT * 2 ** tries : Infinity;
    lostPictures.add(lost);
    pumpPictures();
  });
}

/** The server is there again (or the tab is looked at again): every missing picture gets a new round, soon. */
function retryPictures(): void {
  pictureTries.clear();
  for (const p of lostPictures) p.due = Date.now() + 500;
  pumpPictures();
}
document.addEventListener("livechange", (e) => { if ((e as CustomEvent<boolean>).detail) retryPictures(); });
window.addEventListener("online", retryPictures);
document.addEventListener("visibilitychange", () => { if (document.visibilityState === "visible") retryPictures(); });

/** The cover of an online result – or the stand-in tile. The card around it (`.tint-card`) takes the book's colour as `--c`. */
function coverFor(url: string | null | undefined, title: string, author = "", cls = "thumb", attrs: Record<string, string> = {}): HTMLElement {
  const paint = (node: HTMLElement, colour: string | null): void => {
    const card = node.closest<HTMLElement>(".tint-card");
    if (card && colour) card.style.setProperty("--c", colour);
  };
  const stand = (): HTMLElement => {
    const tile = coverArt(title, author);
    queueMicrotask(() => paint(tile, genColour(tile)));
    return tile;
  };
  if (!url) return stand();
  const img = el("img", { class: cls, src: coverSrc(url, cls.includes("big")), alt: "", loading: "lazy", decoding: "async", ...attrs }) as HTMLImageElement;
  if (url.startsWith("/api/library/")) tintWhileLoading(img, title);
  img.addEventListener("load", () => paint(img, pictureColour(img)));
  let direct = url.startsWith("/");                                  // our own address: there is no other way to it
  img.addEventListener("error", (e) => {
    if (direct) return;
    direct = true; img.src = url; e.stopImmediatePropagation();      // the cache could not get it: the shop's own address, once
  });
  keepTrying(img, img, coverSrc(url, cls.includes("big")), stand, () => paint(img, pictureColour(img)));
  return img;
}

/** The real cover of a library book (from its folder or audio file), the stand-in tile when there is none. */
function libraryCover(path: string, title: string, author = "", tag = "", version: number | string = "",
  hasCover = true): HTMLElement {
  const fallback = (): HTMLDivElement => coverArt(title, author, tag);
  if (!hasCover) return fallback();     // the library index knows: no request that can only fail
  const img = el("img", {
    class: "thumb", alt: "", loading: "lazy", decoding: "async",
    src: `/api/library/cover?w=300&path=${encodeURIComponent(path)}${version ? "&v=" + encodeURIComponent(String(version)) : ""}`,
  });
  tintWhileLoading(img, title);
  // MP3 & co.: keep the format visible on top of the picture
  const node: HTMLElement = tag ? el("div", { class: "thumb-wrap" }, img, el("span", { class: "gen-tag" }, tag)) : img;
  keepTrying(img as HTMLImageElement, node, img.getAttribute("src")!, fallback);
  return node;
}

const collator = new Intl.Collator(LANG, { numeric: true, sensitivity: "base" });

// ------------------------------------------------------------------------- //
// Requests and feedback – every action shows that it was registered, that it runs, and whether it worked.
//
// * ``api()`` is the one way to the server: timeouts, readable network errors, no double requests.
// * A button that starts a changing request (POST/PUT/DELETE) shows a spinner and the running action
//   ("Speichert …") until the answer is there, cannot be pressed again meanwhile, then briefly shows
//   success or failure. This is automatic: the click is remembered and the request is tied to its button.
// * ``toast()`` messages stack, errors stay longer and can be closed.
// * ``loadList()``: a skeleton while a list loads the first time, "Erneut versuchen" when it failed.
// A server answer of 200 only means the server took the job – what happens to a book afterwards is shown by
// its status in the lists (live updates), never by the button.
// ------------------------------------------------------------------------- //
interface ApiOptions {
  /** ms until the request counts as failed (reading 30 s, changing 90 s) */
  timeout?: number;
  /** a newer request with the same key replaces this one (searches while typing): its answer is dropped */
  key?: string;
  /** the button that shows the progress; false: none (default: the button just clicked) */
  button?: HTMLElement | false | null;
  /** text while running, e.g. t("Speichert …") – otherwise derived from the button's label */
  busy?: string;
}

const inflight = new Map<string, Promise<unknown>>();
const latest = new Map<string, AbortController>();
let trigger: { el: HTMLElement; at: number } | null = null;
const TRIGGER_MS = 3000;          // a request started this soon after a click belongs to that click

/** The control that was pressed last (if just now) – its request shows its progress there. */
function currentTrigger(): HTMLElement | null {
  if (!trigger || performance.now() - trigger.at > TRIGGER_MS || !trigger.el.isConnected) return null;
  return trigger.el;
}

function isBusy(node: Element | null): boolean {
  return !!node && node.getAttribute("aria-busy") === "true";
}

// capture phase: before any page handler – a busy button swallows further clicks (no double requests)
document.addEventListener("click", (e) => {
  const target = e.target instanceof Element ? e.target.closest<HTMLElement>("button, a.btn, [role=button], input[type=submit]") : null;
  if (!target) return;
  if (isBusy(target)) { e.preventDefault(); e.stopImmediatePropagation(); return; }
  trigger = { el: target, at: performance.now() };
}, true);
// a setting that saves itself on change (a select, a checkbox) is no button: its request shows no spinner
for (const type of ["change", "input"]) {
  document.addEventListener(type, (e) => {
    if (!(e.target instanceof HTMLButtonElement)) trigger = null;
  }, true);
}
document.addEventListener("submit", (e) => {
  const form = e.target as HTMLFormElement;
  const sub = (e as SubmitEvent).submitter as HTMLElement | null || form.querySelector<HTMLElement>("[type=submit], button:not([type])");
  if (sub && isBusy(sub)) { e.preventDefault(); e.stopImmediatePropagation(); return; }
  if (sub) trigger = { el: sub, at: performance.now() };
}, true);

class ApiError extends Error {
  status: number;
  /** the form field the answer is about (`{"error": …, "field": "client_id"}`), else "" */
  field: string;
  /** the whole answer: some refusals bring what the page shows instead */
  data: Record<string, unknown>;
  constructor(message: string, status: number, field = "", data: Record<string, unknown> = {}) { super(message); this.status = status; this.field = field; this.data = data; }
}

type FormField = HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement;

/** A field that needs another look: marked, the reason right under it (under its row when it has a button next to
 *  it), and – unless the person is busy elsewhere – the cursor in it. Typing in it takes the mark away. */
function fieldProblem(input: FormField, message: string, focus = true): void {
  clearFieldProblem(input);
  const id = `${input.id || input.name || "field"}-problem`;
  input.setAttribute("aria-invalid", "true");
  input.setAttribute("aria-describedby", id);
  (input.closest(".input-row") || input).insertAdjacentElement("afterend", el("span", { class: "field-err", id, role: "alert" }, message));
  input.addEventListener("input", () => clearFieldProblem(input), { once: true });
  if (focus) { input.focus(); input.scrollIntoView({ block: "center", behavior: "smooth" }); }
}

function clearFieldProblem(input: FormField): void {
  if (input.getAttribute("aria-invalid") !== "true") return;
  input.removeAttribute("aria-invalid");
  input.removeAttribute("aria-describedby");
  document.getElementById(`${input.id || input.name || "field"}-problem`)?.remove();
}

/** A request replaced by a newer one with the same key (a search while typing): not an error, nothing to show.
 *  Its message is empty, so ``toast(errMsg(e))`` in any caller stays silent; buttons and lists ignore it. */
class SupersededError extends Error {
  constructor() { super(""); this.name = "SupersededError"; }
}

function isSuperseded(e: unknown): boolean {
  return e instanceof SupersededError;
}

/** What the server said, readable and short – never a stack trace or a page of HTML. */
function cleanMessage(text: string): string {
  const first = text.split(/\n\s*(?:Traceback|File ")/)[0].replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim();
  return first.length > 300 ? first.slice(0, 297) + " …" : first;
}

async function request<T>(method: string, url: string, body: unknown, opts: ApiOptions): Promise<T> {
  const ctrl = new AbortController();
  const write = method !== "GET" && method !== "HEAD";
  let timedOut = false;
  // the time limit covers everything: connecting, the headers AND the whole body – a proxy that stalls in the
  // middle of an answer must not leave a button spinning forever
  const timer = setTimeout(() => { timedOut = true; ctrl.abort(); }, opts.timeout ?? (write ? 90_000 : 30_000));
  if (opts.key) {
    latest.get(opts.key)?.abort();
    latest.set(opts.key, ctrl);
  }
  const current = (): boolean => !opts.key || latest.get(opts.key) === ctrl;
  try {
    let res: Response;
    let text: string;
    try {
      res = await fetch(url, {
        method, signal: ctrl.signal,
        // custom header = proof for the server that the request comes from this page (CSRF protection)
        headers: { "X-Requested-With": "Hoerwerk", ...(body ? { "Content-Type": "application/json" } : {}) },
        body: body ? JSON.stringify(body) : undefined,
      });
      text = await res.text();
    } catch {
      if (!current()) throw new SupersededError();
      throw new ApiError(timedOut ? t("Der Server antwortet nicht – bitte noch einmal versuchen")
        : t("Keine Verbindung zu Hörwerk – Netzwerk prüfen und noch einmal versuchen"), 0);
    }
    if (!current()) throw new SupersededError();          // a newer search answered meanwhile or is running
    let data = {} as T & { error?: string; field?: string; login?: boolean };
    // an empty answer to a read is no answer (a proxy that cut it off): the pages would fail on the missing data
    let parsed = !text && (write || res.status === 204);
    try { if (text) { data = JSON.parse(text) as typeof data; parsed = true; } } catch { /* not JSON: a proxy or the limit page */ }
    if (res.status === 401 && data.login && location.pathname !== "/login") {
      // the sign-in has ended (expired, or ended on another device): back to this page after signing in again
      const next = location.pathname !== "/" ? `&next=${encodeURIComponent(location.pathname)}` : "";
      location.replace(`/login?expired=1${next}`);
    }
    if (!res.ok) {
      const fallback = res.status === 503 ? t("Hörwerk ist gerade ausgelastet – gleich noch einmal versuchen")
        : res.status === 502 || res.status === 504 ? t("Hörwerk ist gerade nicht erreichbar")
        : res.status === 421 ? cleanMessage(text)
        : res.status >= 500 ? t("Hörwerk hat einen Fehler gemeldet – bitte noch einmal versuchen")
        : t("Hörwerk hat die Anfrage nicht angenommen");
      throw new ApiError(cleanMessage(data.error || "") || fallback, res.status, typeof data.field === "string" ? data.field : "",
        data as Record<string, unknown>);
    }
    // a 200 whose body is cut off or no JSON is no success
    if (!parsed) throw new ApiError(t("Die Antwort von Hörwerk war unvollständig – bitte noch einmal versuchen"), res.status);
    return data;
  } finally {
    clearTimeout(timer);
    if (opts.key && latest.get(opts.key) === ctrl) latest.delete(opts.key);
  }
}

async function api<T = unknown>(method: string, url: string, body?: unknown, opts: ApiOptions = {}): Promise<T> {
  const write = method !== "GET" && method !== "HEAD";
  // the same change twice at once (double click, Enter held down): one request, both get its answer.
  // Writes are never repeated automatically – whether to try again is the user's decision.
  const sig = write ? `${method} ${url} ${body === undefined ? "" : JSON.stringify(body)}` : "";
  const running = sig ? inflight.get(sig) : undefined;
  if (running) return running as Promise<T>;
  const p = request<T>(method, url, body, opts);
  if (sig) {
    inflight.set(sig, p);
    const done = (): void => { inflight.delete(sig); };
    p.then(done, done);
  }
  const btn = opts.button === false ? null : opts.button || (write ? currentTrigger() : null);
  if (btn) trackButton(btn, p, opts.busy);
  return p;
}

/** Text of a caught error (anything can be thrown in JavaScript). */
function errMsg(e: unknown): string {
  return cleanMessage(e instanceof Error ? e.message : String(e));
}

// -- buttons -------------------------------------------------------------------
// "Speichern" -> "Speichert …": the running action in the button's own words
const BUSY_WORDS: [string, string][] = [
  [t("Speichern"), t("Speichert …")], [t("Löschen"), t("Löscht …")], [t("Entfernen"), t("Entfernt …")],
  [t("Suchen"), t("Sucht …")], [t("Anfragen|Verb"), t("Fragt an …")], [t("Hinzufügen"), t("Fügt hinzu …")],
  [t("Erstellen"), t("Erstellt …")], [t("Übernehmen"), t("Übernimmt …")], [t("Testen"), t("Testet …")],
  [t("Senden"), t("Sendet …")], [t("Hochladen"), t("Lädt hoch …")], [t("Anmelden"), t("Meldet an …")],
  [t("Verbinden"), t("Verbindet …")], [t("Umwandeln"), t("Wandelt um …")], [t("Laden"), t("Lädt …")],
  [t("Erneut"), t("Startet neu …")], [t("Abbrechen"), t("Bricht ab …")], [t("Aktualisieren"), t("Aktualisiert …")],
  [t("Ablehnen"), t("Lehnt ab …")], [t("Genehmigen"), t("Genehmigt …")], [t("Einlesen"), t("Liest ein …")],
];

function busyText(btn: HTMLElement): string {
  const label = (btn.textContent || "").replace(/\s+/g, " ").trim().toLowerCase();
  if (!label) return "";
  const hit = BUSY_WORDS.find(([word]) => label.startsWith(word.toLowerCase()));
  return hit ? hit[1] : t("Bitte warten …");
}

const busyCount = new WeakMap<HTMLElement, number>();

/** Show a request's progress on its button (also usable for work that is no ``api()`` call). */
function trackButton(btn: HTMLElement, work: Promise<unknown>, label?: string): void {
  const n = (busyCount.get(btn) || 0) + 1;
  busyCount.set(btn, n);
  if (n === 1) setBusy(btn, true, label);
  const end = (ok: boolean | null): void => {      // null: replaced by a newer request – no green, no red
    const left = (busyCount.get(btn) || 1) - 1;
    busyCount.set(btn, left);
    if (left) return;
    setBusy(btn, false);
    if (ok !== null) flash(btn, ok);
  };
  work.then(() => end(true), (e: unknown) => end(isSuperseded(e) ? null : false));
}

function setBusy(btn: HTMLElement, on: boolean, label?: string): void {
  if (on) {
    const width = btn.getBoundingClientRect().width;
    if (width) btn.style.minWidth = `${width}px`;               // the button keeps its size
    btn.setAttribute("aria-busy", "true");
    btn.setAttribute("aria-disabled", "true");
    btn.classList.add("is-busy");
    const text = label || (btn.querySelector(".ico") && !(btn.textContent || "").trim() ? "" : busyText(btn));
    const spin = el("span", { class: "spinner", "aria-hidden": "true" });
    if (text) {
      btn.dataset.label = btn.innerHTML;                         // our own markup, restored as it was
      btn.replaceChildren(spin, el("span", { class: "busy-text" }, text));
    } else {
      btn.append(spin);                                          // icon buttons: the spinner covers the icon
    }
    btn.dataset.wasTitle = btn.getAttribute("aria-label") || "";
    if (text) btn.setAttribute("aria-label", text);
  } else {
    if (btn.dataset.label !== undefined) { btn.innerHTML = btn.dataset.label; delete btn.dataset.label; }
    btn.querySelector(":scope > .spinner")?.remove();
    btn.classList.remove("is-busy");
    btn.removeAttribute("aria-busy");
    btn.removeAttribute("aria-disabled");
    if (btn.dataset.wasTitle) btn.setAttribute("aria-label", btn.dataset.wasTitle); else btn.removeAttribute("aria-label");
    delete btn.dataset.wasTitle;
    btn.style.minWidth = "";
  }
}

function flash(btn: HTMLElement, ok: boolean): void {
  if (!btn.isConnected) return;
  const cls = ok ? "did-work" : "did-fail";
  btn.classList.remove("did-work", "did-fail");
  void btn.offsetWidth;                                          // restart the short animation
  btn.classList.add(cls);
  setTimeout(() => btn.classList.remove(cls), ok ? 1200 : 1600);
}

// -- lists ---------------------------------------------------------------------
/** Grey placeholders in the shape of what is coming (rows or cards) – only while nothing is there yet. */
/** An element that may sit in this container (li in lists, a full-width cell in tables, else a div). */
function slot(container: HTMLElement, attrs: Attrs, ...children: Child[]): HTMLElement {
  const tag = container.tagName;
  if (tag === "TBODY" || tag === "TABLE") return el("tr", attrs, el("td", { colspan: "99" }, ...children));
  return el(tag === "UL" || tag === "OL" ? "li" : "div", attrs, ...children);
}

function skeleton(container: HTMLElement, count = 4, kind: "row" | "card" | "line" = "row"): void {
  const item = (): HTMLElement => slot(container, { class: `skeleton skeleton-${kind}`, "aria-hidden": "true" },
    kind === "line" ? null : el("span", { class: "sk-thumb" }),
    el("span", { class: "sk-lines" }, el("span", { class: "sk-line" }), el("span", { class: "sk-line short" })));
  container.replaceChildren(...Array.from({ length: count }, item));
}

/** Load a list: skeleton the first time, the current content stays visible while it refreshes,
 *  a failure shows "Erneut versuchen" where the list would be (or a message when something is shown). */
async function loadList(container: HTMLElement, load: () => Promise<void>, opts: {
  count?: number; kind?: "row" | "card" | "line";
  /** something else is shown now (another section): placeholders instead of the old content */
  fresh?: boolean;
  /** a background refresh: a failure keeps the old content without a message (the next round tries again) */
  quiet?: boolean;
} = {}): Promise<boolean> {
  const empty = opts.fresh || !container.children.length || container.dataset.state === "error"
    || !!container.querySelector(":scope > .skeleton");
  if (empty) skeleton(container, opts.count, opts.kind);
  container.setAttribute("aria-busy", "true");
  try {
    await load();
    container.dataset.state = "ok";
    container.querySelectorAll(":scope > .skeleton").forEach((n) => n.remove());
    return true;
  } catch (e) {
    if (isSuperseded(e)) return false;              // a newer load of this list is on its way
    if (empty || container.querySelector(":scope > .skeleton")) {
      container.dataset.state = "error";
      const retry = el("button", { type: "button", class: "btn small" }, icon("refresh"), t("Erneut versuchen"));
      retry.addEventListener("click", () => { void loadList(container, load, opts); });
      container.replaceChildren(slot(container, { class: "load-error", role: "alert" },
        el("span", {}, t("Laden fehlgeschlagen: {error}", { error: errMsg(e) })), retry));
    } else if (!opts.quiet) {
      toast(t("Aktualisieren fehlgeschlagen: {error}", { error: errMsg(e) }), "warning");
    }
    return false;
  } finally {
    container.removeAttribute("aria-busy");
  }
}

/** A setting changed right where it matters (saved at once, the settings dialog shows the same value). */
function settingSelect(key: string, label: string, options: [string, string][]): HTMLLabelElement {
  const sel = el("select", { "data-setting": key }, options.map(([v, l]) => el("option", { value: v }, l)));
  let saved = sel.value;
  const current = (s: Settings): void => { if (s[key] !== undefined) saved = sel.value = String(s[key]); };
  api<Settings>("GET", "/api/settings").then(current).catch(() => { /* keeps the first option */ });
  sel.addEventListener("change", async () => {
    try {
      const s = await api<Settings>("PUT", "/api/settings", { [key]: sel.value });
      if (typeof state !== "undefined") state.settings = s;
      saved = sel.value;
      for (const other of document.querySelectorAll<HTMLSelectElement>(`select[data-setting="${key}"]`)) other.value = sel.value;
      toast(t("Gespeichert"));
    } catch (e) {
      sel.value = saved;                      // not saved: it shows what still applies
      toast(errMsg(e), true);
    }
  });
  return el("label", { class: "inline-setting" }, label, sel);
}

// -- messages ------------------------------------------------------------------
type ToastKind = "success" | "error" | "warning" | "info";
const TOAST_MS: Record<ToastKind, number> = { success: 3500, info: 5000, warning: 8000, error: 12000 };
const TOAST_MAX = 4;
const TOAST_ICON: Record<ToastKind, string> = { success: "check", info: "info", warning: "alert", error: "alert" };

function toastBox(): HTMLElement {
  let box = document.getElementById("toast");
  if (!box) {
    box = el("div", { id: "toast", class: "toasts", "aria-live": "polite" });
    document.body.append(box);
  }
  return box;
}

/** A message at the bottom; several stack in order. ``true`` = error (as before). */
function toast(msg: string, kind: boolean | ToastKind = "success"): void {
  const type: ToastKind = kind === true ? "error" : kind === false ? "success" : kind;
  const text = cleanMessage(msg);
  if (!text) return;
  const box = toastBox();
  for (const old of Array.from(box.children)) if ((old as HTMLElement).dataset.text === text) old.remove();   // no twins
  const item = el("div", { class: `toast-item ${type}`, role: type === "error" ? "alert" : "status", "data-text": text },
    icon(TOAST_ICON[type]), el("span", { class: "toast-text" }, text));
  let timer = 0;
  const close = (): void => {
    clearTimeout(timer);
    item.classList.add("leaving");
    setTimeout(() => item.remove(), 180);
  };
  const x = el("button", { type: "button", class: "toast-x", title: t("Schließen"), "aria-label": t("Meldung schließen") }, icon("x"));
  x.addEventListener("click", close);
  item.append(x);
  const start = (): void => { clearTimeout(timer); timer = setTimeout(close, TOAST_MS[type]); };
  item.addEventListener("mouseenter", () => clearTimeout(timer));     // reading: stays
  item.addEventListener("mouseleave", start);
  item.addEventListener("focusin", () => clearTimeout(timer));
  item.addEventListener("focusout", start);
  box.append(item);
  const items = Array.from(box.children) as HTMLElement[];
  for (const extra of items.slice(0, Math.max(0, items.length - TOAST_MAX))) extra.remove();   // the oldest go first
  start();
}

function confirmBox(text: string, okLabel = "OK"): Promise<boolean> {
  const before = trigger;                     // the button that asked – it shows the progress afterwards
  return new Promise((resolve) => {
    const d = $<HTMLDialogElement>("#confirmDialog");
    $("#confirmText").textContent = text;
    $("#confirmOk").textContent = okLabel;
    d.returnValue = "";
    d.addEventListener("close", () => {
      trigger = before && before.el.isConnected ? { el: before.el, at: performance.now() } : null;
      resolve(d.returnValue === "ok");
    }, { once: true });
    d.showModal();
  });
}

/** Words that are the same in German and English – one is asked for before a big deletion (it changes each time,
 *  so it cannot be typed out of habit). */
const CONFIRM_WORDS = ["ALARM", "RADIO", "HOTEL", "TAXI", "PIANO", "TOTAL"];

/** A confirmation that needs a word to be typed (for what cannot be undone easily, like deleting many books). */
function confirmTyped(text: string, okLabel: string): Promise<boolean> {
  const word = CONFIRM_WORDS[Math.floor(Math.random() * CONFIRM_WORDS.length)];
  return new Promise((resolve) => {
    let settled = false;
    const input = el("input", { type: "text", autocomplete: "off", autocapitalize: "characters", spellcheck: "false",
      "aria-label": t("Bestätigungswort"), class: "confirm-input" });
    const ok = el("button", { type: "button", class: "btn primary danger", disabled: true }, okLabel);
    const cancel = el("button", { type: "button", class: "btn ghost" }, t("Abbrechen"));
    const d = el("dialog", { class: "typed-confirm" }, el("div", { class: "dialog-body" },
      el("p", {}, text),
      el("p", {}, t("Zum Bestätigen dieses Wort eintippen:"), " ", el("b", { class: "confirm-word" }, word)),
      input,
      el("div", { class: "dialog-actions" }, cancel, ok)));
    const done = (yes: boolean): void => {
      if (settled) return;
      settled = true;
      if (d.open) d.close();
      d.remove();
      resolve(yes);
    };
    const fits = (): boolean => input.value.trim().toUpperCase() === word;
    input.addEventListener("input", () => { ok.disabled = !fits(); });
    input.addEventListener("keydown", (e) => { if (e.key === "Enter" && fits()) { e.preventDefault(); done(true); } });
    ok.addEventListener("click", () => done(true));
    cancel.addEventListener("click", () => done(false));
    d.addEventListener("close", () => done(false));
    document.body.append(d);
    d.showModal();
    input.focus();
  });
}

/** A decimal number as the page's language writes it (German: comma). */
function fmtNum(n: number, digits: number): string {
  return n.toLocaleString(LOCALE, { minimumFractionDigits: digits, maximumFractionDigits: digits });
}

/** A number inside a text of another program ("369.7 MB", "1.3 M" from SABnzbd): its decimal point as the page writes it. */
function localNum(text: string): string {
  return LANG === "de" ? text.replace(/(\d)\.(\d)/g, "$1,$2") : text;
}

function fmtDuration(sec: number | null | undefined): string {
  if (!sec) return "–";
  const h = Math.floor(sec / 3600), m = Math.round((sec % 3600) / 60);
  return h ? `${h} h ${String(m).padStart(2, "0")} min` : `${m} min`;
}

/** Indexers whose daily search limit is used up – normal for small accounts, they are back at midnight. */
function restingText(names: string[]): string {
  return t("{names}: Tageslimit erreicht – sucht ab Mitternacht weiter", { names: names.join(", ") });
}

function fmtAgo(ts: number | null | undefined): string {
  if (!ts) return t("nie");
  const s = Math.round(Date.now() / 1000 - ts);
  if (s < 60) return t("gerade eben");
  if (s < 3600) return t("vor {n} min", { n: Math.round(s / 60) });
  return new Date(ts * 1000).toLocaleString(LOCALE, { dateStyle: "short", timeStyle: "short" });
}

const SOURCE_NAMES: Record<string, string> = {
  audible: "Audible", audnexus: "Audnexus", bookbeat: "BookBeat", thalia: "Thalia", penguin: "Penguin", argon: "Argon", dav: "Der Audio Verlag", hoerbuchhamburg: "Hörbuch Hamburg", prh: "Penguin Random House", penguinuk: "Penguin UK",
  apple: "Apple Books", openlibrary: "Open Library", dnb: "Deutsche Nationalbibliothek", applemusic: "Apple Music",
};

translateDom(document.body);

// ------------------------------------------------------------------------- //
// Help behind a small "?": explanations are there for whoever needs them, out of the way for everyone else.
// Short hints ("Stunden", "kommagetrennt") stay visible on the label's own line.
// ------------------------------------------------------------------------- //
const SHORT_HINT = 26;

function helpToggle(content: Node[]): [HTMLButtonElement, HTMLElement] {
  const tip = el("span", { class: "help-tip", hidden: true }, ...content);
  const btn = el("button", { type: "button", class: "help-q", "aria-label": t("Erklärung"), "aria-expanded": "false",
    title: t("Erklärung") }, "?");
  btn.addEventListener("click", (e) => {
    e.preventDefault();
    e.stopPropagation();
    tip.hidden = !tip.hidden;
    btn.setAttribute("aria-expanded", String(!tip.hidden));
  });
  return [btn, tip];
}

/** The text of a label (everything before its field) on one line, with its hint or its "?" next to it. */
function labelLine(label: HTMLElement): HTMLElement {
  const existing = label.querySelector<HTMLElement>(":scope > .label-line");
  if (existing) return existing;
  const line = el("span", { class: "label-line" });
  const lead: ChildNode[] = [];
  for (const n of Array.from(label.childNodes)) {
    if (n instanceof HTMLElement && n.matches("input, select, textarea, div, button:not(.help-q), .seg, .row")) break;
    lead.push(n);
  }
  label.insertBefore(line, lead[0] || label.firstChild);
  for (const n of lead) line.append(n);
  return line;
}

let helpFieldSeq = 0;
function initHelp(root: ParentNode = document.body): void {
  for (const small of Array.from(root.querySelectorAll<HTMLElement>("label:not(.check) > small"))) {
    const label = small.parentElement as HTMLElement;
    const line = labelLine(label);
    if ((small.textContent || "").trim().length <= SHORT_HINT) {
      small.classList.add("hint");                       // a unit or a format: stays visible, same line
      continue;
    }
    const [btn, tip] = helpToggle(Array.from(small.childNodes));
    small.replaceWith(btn);
    line.after(tip);
    // a button inside a label would become what the label names: clicking the label's text would open the
    // explanation and the field would lose its name – the label is pointed at its own field instead
    const field = label.querySelector<HTMLElement>("input, select, textarea");
    if (field && label instanceof HTMLLabelElement && !label.htmlFor) {
      if (!field.id) field.id = `field-${++helpFieldSeq}`;
      label.htmlFor = field.id;
    }
  }
  // the introduction of a section: behind a "?" at its heading
  for (const legend of Array.from(root.querySelectorAll<HTMLElement>("fieldset > legend"))) {
    const p = legend.nextElementSibling as HTMLElement | null;
    if (!p || !p.matches("p.muted.small") || p.id || p.dataset.keep !== undefined) continue;
    const [btn, tip] = helpToggle(Array.from(p.childNodes));
    tip.classList.add("help-block");
    legend.append(btn);
    p.replaceWith(tip);
  }
}

initHelp();

for (const btn of document.querySelectorAll<HTMLElement>("dialog [data-close]")) {
  btn.addEventListener("click", () => btn.closest("dialog")?.close());
}

// Every window gets a close button at the top – on a phone the buttons at the bottom can be out of reach.
// It does what the window's own "Abbrechen"/"Schließen" does (e.g. stops a running upload).
for (const d of document.querySelectorAll<HTMLDialogElement>("dialog")) {
  const x = el("button", { type: "button", class: "dialog-x", title: t("Schließen"), "aria-label": t("Schließen") }, icon("x"));
  x.addEventListener("click", () => dismiss(d));
  d.prepend(x);
}

/** Close a window the way its own "Abbrechen"/"Schließen" does. */
function dismiss(d: HTMLDialogElement): void {
  const own = d.querySelector<HTMLButtonElement>("#uploadCancel, [data-close], button[value=cancel]");
  if (own) own.click(); else d.close("cancel");
}

// ------------------------------------------------------------------------- //
// Password rules – the same as on the server (accounts.password_problems), shown as a live checklist
// ------------------------------------------------------------------------- //
const PW_MIN = 12;
const PW_PHRASE = 20;
const PW_OBVIOUS = ["hörwerk", "hoerwerk", "horwerk", "passwort", "password", "kennwort", "123456", "qwertz", "qwerty",
  "asdfgh", "hörbuch", "hoerbuch", "audiobook"];

function passwordRules(pw: string, name = ""): { text: string; ok: boolean }[] {
  const low = pw.toLowerCase();
  const kinds = [/[a-zäöüß]/, /[A-ZÄÖÜ]/, /\d/, /[^\p{L}\p{N}\s]|_|\s/u].filter((rx) => rx.test(pw)).length;
  const clean = name.trim().toLowerCase();
  return [
    { text: t("mindestens {n} Zeichen", { n: PW_MIN }), ok: pw.length >= PW_MIN },
    { text: t("drei von vier: Kleinbuchstaben, Großbuchstaben, Ziffern, Sonderzeichen – oder ein Satz ab {n} Zeichen", { n: PW_PHRASE }),
      ok: kinds >= 3 || pw.length >= PW_PHRASE },
    { text: t("nicht der eigene Name"), ok: clean.length < 3 || !low.includes(clean) },
    { text: t("nicht „Hörwerk“, „Passwort“, „123456“ oder Ähnliches"), ok: !PW_OBVIOUS.some((w) => low.includes(w)) },
    { text: t("nicht nur ein Wort mit Zahlen oder Zeichen drumherum"), ok: !/^[^\p{L}]*\p{L}{1,10}[^\p{L}]*$/u.test(pw.trim()) },
    { text: t("nicht immer dieselben Zeichen"), ok: new Set(low).size >= 6 },
  ];
}

/** A checklist under a new-password field that ticks off the rules while typing. */
function attachPasswordRules(input: HTMLInputElement, name: () => string = () => ""): void {
  const list = el("ul", { class: "pw-rules", "aria-live": "polite" });
  const hint = el("p", { class: "pw-hint muted small" },
    t("Tipp: Ein Passwort-Manager erzeugt sichere Passwörter. Oder ein Satz aus vier Wörtern, z. B. „Kaffee Garten Hund Fahrrad“."));
  const render = (): void => {
    list.replaceChildren(...passwordRules(input.value, name()).map((r) =>
      el("li", { class: r.ok ? "ok" : "" }, icon(r.ok ? "check" : "x"), r.text)));
    list.hidden = !input.value;
  };
  input.addEventListener("input", render);
  input.setAttribute("passwordrules", `minlength: ${PW_MIN}; required: lower; required: upper; required: digit; required: [-_.!];`);
  // below the whole group of fields (in a two-column grid the list would squeeze into one cell)
  (input.closest(".grid2") || input.closest("label") || input).after(hint, list);
  render();
}

// -- page under a pop-up stays put ------------------------------------------
// iPhone Safari hands a swipe on a pop-up (a dialog, the book sheet) to the page behind it – the pop-up stood still
// while the list underneath moved. While one is open the page is pinned where it is (position: fixed keeps its place
// on iOS, where overflow: hidden alone does not), and taken back to the same spot when the last one closes.
const scrollLock = { on: false, y: 0 };

/** What lies over the page: the book sheet and the open dialogs. */
function openPopups(): HTMLElement[] {
  // the book details are a sheet with a scrim only on narrow screens; on wide ones a column beside the page
  const scrim = document.getElementById("detailScrim");
  const sheet = scrim && !scrim.hidden && getComputedStyle(scrim).display !== "none" ? [$("#bookDetail")] : [];
  return [...sheet, ...document.querySelectorAll<HTMLElement>("dialog[open]:modal")];
}

function syncScrollLock(): void {
  const want = openPopups().length > 0;
  if (want === scrollLock.on) return;
  scrollLock.on = want;
  const b = document.body.style;
  if (want) {
    scrollLock.y = window.scrollY;
    document.documentElement.classList.add("scroll-locked");
    Object.assign(b, { position: "fixed", top: `-${scrollLock.y}px`, left: "0", right: "0", width: "100%" });
  } else {
    document.documentElement.classList.remove("scroll-locked");
    Object.assign(b, { position: "", top: "", left: "", right: "", width: "" });
    window.scrollTo(0, scrollLock.y);
  }
}

new MutationObserver(syncScrollLock).observe(document.body, { subtree: true, attributes: true, attributeFilter: ["open", "hidden"] });
window.addEventListener("resize", syncScrollLock);
