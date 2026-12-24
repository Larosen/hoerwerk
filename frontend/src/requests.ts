"use strict";
// ------------------------------------------------------------------------- //
// Requests: ask for a book, follow it until it is in the library.
// Admins approve or decline; with the right, the interactive release search per request.
// ------------------------------------------------------------------------- //
type RequestStatus = "pending" | "searching" | "downloading" | "processing" | "available" | "declined" | "failed";
interface BookRequest {
  id: number; book: Book; status: RequestStatus; created: number; updated: number; user?: string; mine: boolean;
  reason?: string; release?: string; error?: string | null; last_search?: number | null; found?: number; done?: number | null; seen?: number;
  history?: { time: number; text: string }[]; blocked?: string[]; attempts?: number; group?: RequestGroup | null;
  live?: RequestLive | null; resting?: string[] | null;
  /** a better release for a book that is there: which one and how it sounds now */
  upgrade?: { path?: string; have?: { format?: string; kbps?: number } | null } | null;
}
/** What a running request is doing right now: SABnzbd's download, then the conversion to M4B. */
interface RequestLive {
  kind: "download" | "import"; state: string; progress: number; done?: boolean; paused?: boolean;
  mb?: number | null; mbleft?: number | null; left?: string | null; speed?: number | null;
  /** admins: the job in the pipeline behind an import */
  job?: string | null;
}
/** The volumes of a series asked for at once share a group (one request against the quota, decided together). */
interface RequestGroup { id: string; title: string; asin?: string | null; count: number }
interface SeriesAnswer { series: { asin: string; title: string; region: string }; books: (Book & { requested?: string | null })[] }
/** `warning`: SABnzbd could not be told to stop the download. */
interface Deleted { warning?: string | null }
interface Quota { limit: number | null; used: number; left: number | null }
interface RequestList { items: BookRequest[]; quota: Quota; sees_all: boolean; may_search: boolean; pending: number | null; interval: number;
  downloads?: boolean }
/** `doubt`: it fits, but a person has to look before it is loaded (and why) */
interface Verdict { ok: boolean; score: number; reason: string | null; notes: string[]; kbps: number | null; doubt?: string | null }
interface JudgedRelease extends Release { verdict: Verdict }

const REQ_STATUS: Record<RequestStatus, () => string> = {
  pending: () => t("Wartet auf Freigabe"),
  // without downloads a request is a wish: it is fulfilled when the book reaches the inbox
  searching: () => requests.data?.downloads === false ? t("Gewünscht") : t("Wird gesucht"),
  downloading: () => t("Lädt"),
  processing: () => t("Wird verarbeitet"),
  available: () => t("Verfügbar"),
  declined: () => t("Abgelehnt"),
  failed: () => t("Fehlgeschlagen"),
};
/** SABnzbd's states (queue and post-processing) in plain words. */
const SAB_STATE: Record<string, () => string> = {
  Queued: () => t("Wartet in SABnzbd"),
  Paused: () => t("Pausiert"),
  Downloading: () => t("Lädt"),
  Grabbing: () => t("Holt die NZB"),
  Fetching: () => t("Holt fehlende Teile"),
  Propagating: () => t("Wartet, bis alles beim Anbieter ist"),
  QuickCheck: () => t("Prüft"),
  Verifying: () => t("Prüft"),
  Checking: () => t("Prüft"),
  Repairing: () => t("Repariert"),
  Extracting: () => t("Entpackt"),
  Moving: () => t("Verschiebt in den Eingang"),
  Running: () => t("Nachbearbeitung"),
  Completed: () => t("Fertig – geht in den Eingang"),
  Failed: () => t("Fehlgeschlagen"),
};
const IMPORT_STATE: Record<string, () => string> = {
  inbox: () => t("Download fertig – wartet auf den Eingang"),
  review: () => IS_ADMIN ? t("Wartet auf deine Prüfung") : t("Wartet auf Prüfung durch einen Admin"),
  queued: () => t("Wartet auf die Umwandlung"),
  matching: () => t("Erkennt das Hörbuch"),
  converting: () => t("Wandelt in M4B um"),
  tagging: () => t("Schreibt Tags und Kapitel"),
};

/** The download is in and waits for a person's check: nothing else can happen to this request until then. */
function inReview(r: BookRequest): boolean {
  return r.status === "processing" && r.live?.kind === "import" && r.live.state === "review";
}

/** … and, for an admin, the job to check. */
function reviewJob(r: BookRequest): string | null {
  return IS_ADMIN && inReview(r) ? r.live?.job || null : null;
}

/** To the check of a request's download, under "Zu prüfen". */
function openReview(job: string): void {
  showJob(job);
  setView("books");
}

/** "M4B · 64 kbit/s" of the book that is there. */
function haveLabel(have?: { format?: string; kbps?: number } | null): string {
  if (!have) return "?";
  return [(have.format || "").toUpperCase(), have.kbps ? `${have.kbps} kbit/s` : ""].filter(Boolean).join(" · ") || "?";
}

/** SABnzbd's "1:02:03" in words: "1 Std. 2 Min.". */
function fmtLeft(s: string): string {
  const parts = s.split(":").map(Number);
  if (!parts.length || parts.some((n) => !Number.isFinite(n))) return s;
  const secs = parts.reduce((a, n) => a * 60 + n, 0);
  if (secs < 60) return t("unter 1 Min.");
  const h = Math.floor(secs / 3600), m = Math.round((secs % 3600) / 60);
  return h ? t("{h} Std. {m} Min.", { h, m }) : t("{m} Min.", { m });
}

function fmtMB(mb: number): string {
  const num = (n: number): string => n.toLocaleString(LOCALE, { maximumFractionDigits: 1 });
  return mb >= 1024 * 1024 ? `${num(mb / 1024 / 1024)} TB` : mb >= 1024 ? `${num(mb / 1024)} GB` : `${Math.round(mb)} MB`;
}

/** A failed action on a request: say why and look at the list again – the card may be gone or changed by now. */
function requestFailed(e: unknown): void {
  toast(e instanceof ApiError && e.status === 404 ? t("Die Anfrage gibt es nicht mehr – die Liste ist neu geladen") : errMsg(e), true);
  loadRequests();
}

/** Delete a request – a running download is stopped, a running import cancelled; a book that is there can go too. */
async function deleteRequest(r: BookRequest): Promise<void> {
  const title = r.book.title;
  const q = r.status === "downloading" ? t("„{title}“: Download abbrechen und Anfrage löschen?", { title })
    : r.status === "processing" ? t("„{title}“: Import abbrechen, Download löschen und Anfrage löschen?", { title })
      : r.status === "available" ? t("Anfrage „{title}“ aus der Liste löschen? Das Hörbuch bleibt in der Bibliothek – danach kannst du es zusätzlich löschen.", { title })
        : t("Anfrage „{title}“ löschen?", { title });
  if (!(await confirmBox(q, t("Löschen")))) return;
  let files = false;
  if (r.status === "available") {
    files = await confirmBox(t("Auch das Hörbuch „{title}“ aus der Bibliothek löschen?", { title }), t("Aus der Bibliothek löschen"));
  }
  try {
    const res = await api<Deleted>("DELETE", `/api/requests/${r.id}${files ? "?files=1" : ""}`);
    toast(res.warning || (files ? t("Anfrage und Hörbuch gelöscht") : t("Anfrage gelöscht")), !!res.warning);
    loadRequests();
  } catch (e) { requestFailed(e); }
}

/** Progress, size, time left and speed while it loads; the step while it becomes an M4B. */
function liveInfo(r: BookRequest, prefix = ""): HTMLElement | null {
  const l = r.live;
  if (!l || !["downloading", "processing"].includes(r.status)) return null;
  const pct = Math.round(Math.min(1, Math.max(0, l.progress || 0)) * 100);
  const parts: string[] = prefix ? [prefix] : [];
  let bar = false;
  if (l.kind === "download") {
    parts.push(l.paused && !l.done ? t("SABnzbd ist pausiert") : SAB_STATE[l.state]?.() || l.state);
    if (!l.done) {
      const started = pct > 0 || l.state === "Downloading";
      bar = started;
      if (started) parts.push(`${pct} %`);
      if (l.mb && started) parts.push(t("{done} von {total}", { done: fmtMB(Math.max(0, l.mb - (l.mbleft ?? 0))), total: fmtMB(l.mb) }));
      else if (l.mb) parts.push(fmtMB(l.mb));
      if (l.left && !l.paused) parts.push(t("Noch {time}", { time: fmtLeft(l.left) }));
      if (l.speed && !l.paused) parts.push(`${(l.speed / 1024).toLocaleString(LOCALE, { maximumFractionDigits: 1 })} MB/s`);
    }
  } else {
    parts.push(IMPORT_STATE[l.state]?.() || l.state);
    if (l.state === "converting") { bar = true; parts.push(`${pct} %`); }
  }
  return el("span", { class: "req-live" },
    el("span", { class: "small" }, parts.join(" · ")),
    bar ? el("span", { class: "bar", role: "progressbar", "aria-valuenow": String(pct), "aria-valuemin": "0", "aria-valuemax": "100" },
      el("i", { style: `width:${pct}%` })) : null);
}

const REQ_FILTERS: Record<string, [() => string, RequestStatus[]]> = {
  open: [() => t("Offen"), ["pending", "searching", "downloading", "processing"]],
  available: [() => t("Verfügbar"), ["available"]],
  problems: [() => t("Probleme"), ["declined", "failed"]],       // declined or failed – short enough for the phone
  all: [() => t("Alle"), []],
};

const requests = {
  filter: "open",
  data: null as RequestList | null,
  keys: {} as Record<string, string>,
  gone: new Set<string>(),                  // books whose request was deleted: what a list said before no longer holds
  current: null as BookRequest | null,
  releases: [] as JudgedRelease[],          // the open release window's list (re-sorted without searching again)
  releasesAsked: "",                        // … and what was asked for it (terms, errors, resting indexers)
  timer: undefined as number | undefined,
  openGroups: new Set<string>(),            // series cards whose volume list is unfolded (survives the refresh)
  person: store.get<string>("requestPerson", ""), // only this person's requests ("" = everyone)
  seenBefore: store.get<number>("requestsSeen", 0), // last visit: what arrived after it is "Neu"
  marked: false,
  focus: 0,                                 // a request to show (picked on the Werkbank): scrolled to once it is drawn
  lit: "", litUntil: 0,                     // the request a link led to, highlighted for a moment
  linked: false,                             // … asked for in the address (a push message)
};

/** Same key as the server (bookrequests.book_key): ASIN, else title words + author surname. */
function requestKey(b: Book): string {
  if (b.asin) return "asin:" + b.asin.toUpperCase();
  const plain = (s: string): string[] => s.toLowerCase().replace(/ß/g, "ss").replace(/([aou])e/g, "$1")
    .normalize("NFKD").replace(/[̀-ͯ]/g, "").match(/[a-z0-9]+/g) || [];
  const author = plain((b.authors || [""])[0]);
  return "book:" + plain(b.title).join(" ") + "|" + (author[author.length - 1] || "");
}

async function loadRequestKeys(): Promise<void> {
  try {
    const keys = (await api<{ keys: Record<string, string> }>("GET", "/api/requests/keys")).keys;
    for (const k of Object.keys(requests.keys)) if (!(k in keys)) requests.gone.add(k);
    for (const k of Object.keys(keys)) requests.gone.delete(k);
    requests.keys = keys;
    refreshRequestMarks();
  } catch { /* marks only */ }
}

/** The state of a request for this book that is still under way. A failed, declined or fulfilled one does not stand in
 *  the way of asking again (what is in the library says so by itself). */
function requestState(b: Book & { requested?: string | null }): RequestStatus | undefined {
  const key = requestKey(b);
  const state = (requests.keys[key] || (requests.gone.has(key) ? undefined : b.requested)) as RequestStatus | undefined;
  return state && OPEN_REQUEST.includes(state) ? state : undefined;
}
const OPEN_REQUEST: RequestStatus[] = ["pending", "searching", "downloading", "processing"];

/** The book behind every "Anfragen" button or tag on the page, to draw it again when its request changes. */
const markedBooks = new WeakMap<Element, Book & { requested?: string | null }>();
function refreshRequestMarks(): void {
  for (const mark of document.querySelectorAll("[data-reqkey]")) {
    const b = markedBooks.get(mark);
    if (b) mark.replaceWith(requestButton(b));
  }
}

/** "Anfragen" on a book card / in the search – or the state of the request under way. */
function requestButton(b: Book & { requested?: string | null }): HTMLElement {
  if (b.owned) return el("span", { class: "rtag ok" }, icon("check"), t("In der Bibliothek"));
  const state = requestState(b);
  let mark: HTMLElement;
  if (state) {
    mark = el("span", { class: `rtag req-${state}`, title: t("Schon angefragt"), "data-reqkey": requestKey(b) }, REQ_STATUS[state]());
  } else {
    const btn = el("button", { type: "button", class: "btn small primary", "data-reqkey": requestKey(b) }, t("Anfragen|Verb"));
    btn.addEventListener("click", async () => {
      btn.disabled = true;
      try {
        const r = await api<BookRequest>("POST", "/api/requests", { book: b });
        requests.keys[requestKey(b)] = r.status;
        requests.gone.delete(requestKey(b));
        // the same book may offer the button in more places (list card and detail column): all show the state now
        refreshRequestMarks();
        toast(r.status === "pending" ? t("Angefragt – wartet auf Freigabe") : t("Angefragt – Hörwerk sucht es jetzt"));
        loadRequests();
      } catch (e) { toast(errMsg(e), true); btn.disabled = false; }
    });
    mark = btn;
  }
  markedBooks.set(mark, b);
  return mark;
}

// -- whole series ---------------------------------------------------------------
/** "de"/"en" of a book (for the series search: the volumes in the same language). */
function bookLangCode(b: Book): string {
  const lang = (b.language || "").toLowerCase();
  return lang === "english" ? "en" : lang === "german" || lang === "deutsch" ? "de" : "";
}

/** "Ganze Reihe" next to a book that belongs to a series. */
function seriesButton(b: Book): HTMLButtonElement | null {
  if (!b.series_asin) return null;
  return el("button", { type: "button", class: "btn small series-btn", title: t("Alle Bände der Reihe „{series}“ ansehen und anfragen", { series: b.series || "" }),
    onclick: (e: Event) => { e.stopPropagation(); openSeries(b); } }, icon("books"), t("Ganze Reihe"));
}

function volumeLabel(b: Book): string {
  return b.series_position ? t("Band {n}", { n: b.series_position }) : "";
}

/** The series asked for last: the answer for one opened before must not fill the window when it arrives later. */
let seriesRun = 0;

/** The volumes of a series to tick: what is in the library or asked for already can't be ticked. */
async function openSeries(b: Book): Promise<void> {
  const d = $<HTMLDialogElement>("#seriesDialog");
  const ok = $<HTMLButtonElement>("#seriesOk");
  $("#seriesTitle").replaceChildren(el("span", {}, t("Reihe „{series}“", { series: b.series || b.title })), " ", langTag(b) || "");
  $("#seriesInfo").textContent = t("Lade die Bände …");
  $("#seriesVolumes").replaceChildren();
  ok.disabled = true;
  ok.textContent = t("Anfragen|Verb");
  d.returnValue = "";
  if (!d.open) d.showModal();
  const mine = ++seriesRun;
  let res: SeriesAnswer;
  try {
    res = await api<SeriesAnswer>("POST", "/api/search/series", { asin: b.series_asin, region: b.region || "", language: bookLangCode(b) });
  } catch (e) { if (mine === seriesRun) $("#seriesInfo").textContent = errMsg(e); return; }
  if (mine !== seriesRun) return;
  $("#seriesTitle").replaceChildren(el("span", {}, t("Reihe „{series}“", { series: res.series.title || b.series || "" })), " ", langTag(b) || "");
  const rows = res.books.map((v) => {
    const state = requestState(v);
    const taken = v.owned ? t("In der Bibliothek") : state ? REQ_STATUS[state]() : "";
    const cb = el("input", { type: "checkbox", checked: !taken, disabled: !!taken });
    const row = el("label", { class: "check series-vol" + (taken ? " is-taken" : "") }, cb,
      coverFor(v.cover_url, v.title, (v.authors || [])[0]),
      el("span", { class: "series-vol-text" },
        el("b", {}, [volumeLabel(v), v.title].filter(Boolean).join(" · ")),
        el("span", { class: "muted small" }, [v.runtime_min ? fmtDuration(v.runtime_min * 60) : "", v.format_type === "abridged" ? t("Gekürzt") : "",
          v.release_date ? v.release_date.slice(0, 4) : ""].filter(Boolean).join(" · ")),
        taken ? el("span", { class: v.owned ? "rtag ok" : `rtag req-${state}` }, taken) : editionNote(v)));
    return { v, cb, taken, row };
  });
  const free = rows.filter((r) => !r.taken).length;
  $("#seriesVolumes").replaceChildren(...rows.map((r) => r.row));
  $("#seriesInfo").textContent = !rows.length ? t("Bei Audible sind zu dieser Reihe keine einzelnen Bände zu finden.")
    : (plural(rows.length, t("1 Band bei Audible."), t("{n} Bände bei Audible.", { n: rows.length })) + " " +
      (free ? t("Alles Angehakte zählt zusammen als eine Anfrage. Hörwerk lädt die Bände nacheinander.")
        : t("Alle Bände sind schon da oder angefragt.")));
  const count = (): void => {
    const n = rows.filter((r) => r.cb.checked).length;
    ok.disabled = !n;
    ok.textContent = plural(n, t("1 Band anfragen"), t("{n} Bände anfragen", { n }));
  };
  rows.forEach((r) => r.cb.addEventListener("change", count));
  $("#seriesMissing").onclick = () => { rows.forEach((r) => { if (!r.taken) r.cb.checked = true; }); count(); };
  $("#seriesNone").onclick = () => { rows.forEach((r) => { r.cb.checked = false; }); count(); };
  count();
  // asking happens while the window is open: when the server refuses (limit used up, …) the ticks stay and the reason shows here
  const note = $("#seriesError");
  note.hidden = true;
  $<HTMLFormElement>("#seriesDialog form").onsubmit = async (e) => {
    if ((e.submitter as HTMLButtonElement | null)?.value !== "ok") return;     // "Abbrechen" closes as usual
    e.preventDefault();
    const books = rows.filter((r) => r.cb.checked).map((r) => r.v);
    note.hidden = true;
    ok.disabled = true;
    try {
      const out = await api<{ status: RequestStatus; items: BookRequest[]; skipped: string[] }>("POST", "/api/requests/series",
        { series: res.series, books });
      for (const r of out.items) requests.keys[requestKey(r.book)] = r.status;
      const n = out.items.length;
      d.close("done");
      toast((out.status === "pending" ? plural(n, t("Reihe angefragt (1 Band) – wartet auf Freigabe"), t("Reihe angefragt ({n} Bände) – wartet auf Freigabe", { n }))
        : plural(n, t("Reihe angefragt (1 Band) – Hörwerk sucht jetzt"), t("Reihe angefragt ({n} Bände) – Hörwerk sucht jetzt", { n }))) +
        (out.skipped.length ? " · " + t("übersprungen: {list}", { list: out.skipped.join(", ") }) : ""));
      loadRequests();
    } catch (err) {
      note.textContent = errMsg(err);
      note.hidden = false;
      count();
    }
  };
}

/** Arrived after the last visit. */
function isNew(r: BookRequest): boolean {
  const done = doneTime(r);
  return !!done && !!requests.seenBefore && done > requests.seenBefore;
}

/** A finished request: one short row – cover, title, who and when, delete. */
function compactCard(r: BookRequest): HTMLLIElement {
  const b = r.book;
  const author = (b.authors || [])[0] || "";
  return el("li", { class: "request req-compact req-available", "data-req": r.id },
    coverFor(b.cover_url, b.title, author, "cover"),
    el("div", { class: "s-body" },
      el("b", { class: "s-title", title: b.title }, isNew(r) ? el("span", { class: "rtag req-new" }, t("Neu")) : null, b.title),
      el("span", { class: "s-author" }, ...personLinks(b.authors, "author", b)),
      el("span", { class: "muted small" }, foundText(r)),
      el("span", { class: "muted small" }, requestedText(r))),
    r.mine || IS_ADMIN ? el("button", { type: "button", class: "icon-btn", title: t("Nur die Anfrage löschen – das Hörbuch bleibt"),
      "aria-label": t("Anfrage löschen"), onclick: () => deleteRequest(r) }, icon("x")) : null);
}

/** The last search found releases, but none that is loaded without a person's look at it. */
function toChoose(r: BookRequest): boolean {
  return r.status === "searching" && !!r.last_search && !!r.found;
}

function requestCard(r: BookRequest): HTMLLIElement {
  if (r.status === "available" && !r.upgrade) return compactCard(r);
  const b = r.book;
  const author = (b.authors || [])[0] || "";
  const history = r.history || [];
  // the first entry only says who asked – the line above already does
  const last = history.length === 1 && /^Angefragt von [^(]*$/.test(history[0].text) ? undefined : history[history.length - 1];
  const actions: (HTMLElement | null)[] = [];
  if (IS_ADMIN && r.status === "pending") {
    actions.push(el("button", { type: "button", class: "btn small primary", onclick: () => decide(r, "approve") }, icon("check"), t("Freigeben")));
    actions.push(el("button", { type: "button", class: "btn small", onclick: () => decide(r, "decline") }, t("Ablehnen")));
  }
  const downloads = requests.data?.downloads !== false;
  const check = reviewJob(r);
  if (check) {
    actions.push(el("button", { type: "button", class: "btn small primary", onclick: () => openReview(check) }, icon("check"), t("Jetzt prüfen")));
  }
  // while a download waits for its check no release can be loaded: the window would be a dead end
  if (downloads && requests.data?.may_search && ["searching", "failed", "downloading", "processing"].includes(r.status) && !inReview(r)) {
    actions.push(el("button", { type: "button", class: "btn small" + (toChoose(r) ? " primary" : ""), onclick: () => openReleases(r) },
      icon("search"), toChoose(r) ? t("Release wählen") : t("Releases")));
  }
  if (downloads && IS_ADMIN && ["failed", "searching"].includes(r.status)) {
    actions.push(el("button", { type: "button", class: "btn small ghost", onclick: () => decide(r, "retry") }, icon("refresh"), t("Jetzt suchen")));
  }
  if (r.mine || IS_ADMIN) {
    actions.push(el("button", { type: "button", class: "icon-btn", title: ["downloading", "processing"].includes(r.status)
      ? t("Abbrechen und löschen") : r.status === "available" ? t("Nur die Anfrage löschen – das Hörbuch bleibt") : t("Anfrage löschen"), onclick: () => deleteRequest(r) }, icon("x")));
  }
  const detail = r.status === "declined" && r.reason ? t("Grund: {reason}", { reason: r.reason })
    : downloads && toChoose(r) && last ? recorded(last.text)
    : downloads && r.status === "searching" && r.last_search ? t("Zuletzt gesucht {when} – nichts Passendes ({checked})", { when: fmtAgo(r.last_search),
      checked: plural(r.seen || 0, t("1 Release geprüft"), t("{n} Releases geprüft", { n: r.seen || 0 })) }) + (r.resting?.length ? " · " + restingText(r.resting) : "")
      : r.status === "downloading" && r.release ? r.release
        // the line above says already that it waits for a check
        : recorded(r.error || (last && !inReview(r) ? last.text : ""));
  return el("li", { class: `request req-${r.status}`, "data-req": r.id },
    coverFor(b.cover_url, b.title, author, "cover"),
    el("div", { class: "s-body" },
      el("b", { class: "s-title", title: b.title }, b.title),
      el("span", { class: "s-author" }, ...personLinks(b.authors, "author", b)),
      el("span", { class: "tag-row" }, r.upgrade ? el("span", { class: "series-tag", title: r.upgrade.path || "" }, icon("refresh"), t("Ersatz")) : null,
        langTag(b), genreTag(b)),
      r.upgrade ? el("span", { class: "muted small" }, t("Vorhanden: {have} – automatisch nur ein klar besseres Release, im Releases-Fenster zählt deine Wahl",
        { have: haveLabel(r.upgrade.have) })) : null,
      el("span", { class: "req-line" }, el("span", { class: `rtag req-${r.status}` }, REQ_STATUS[r.status]()),
        el("span", { class: "muted small" }, requestedText(r))),
      foundText(r) ? el("span", { class: "muted small" }, foundText(r)) : null,
      liveInfo(r),
      detail ? el("span", { class: "muted small req-detail", title: detail }, detail) : null),
    actions.length ? el("div", { class: "s-actions" }, ...actions) : null);
}

/** "Angefragt am … von …": who asked (visible to those who see everyone's requests) and when. */
function requestedText(r: BookRequest): string {
  const when = fmtAgo(r.created);
  if (!r.user) return t("Angefragt {when}", { when });
  return t("Angefragt {when} von {name}", { when, name: r.mine ? t("dir") : r.user });
}

/** When an available request's book arrived – older requests without the field: the last history entry. */
function doneTime(r: BookRequest): number | null {
  if (r.status !== "available") return null;
  if (r.done) return r.done;
  const h = r.history || [];
  return h.length ? h[h.length - 1].time : r.updated;
}

/** A span of time, short: "12 min", "5 h", "3 Tage". */
function fmtSpan(s: number): string {
  if (s < 3600) return t("{n} min", { n: Math.max(1, Math.round(s / 60)) });
  if (s < 2 * 86400) return t("{n} h", { n: Math.round(s / 3600) });
  return t("{n} Tage", { n: Math.round(s / 86400) });
}

function foundText(r: BookRequest): string {
  const done = doneTime(r);
  if (!done) return "";
  return t("Gefunden {when} (nach {span})", { when: fmtAgo(done), span: fmtSpan(Math.max(0, done - r.created)) });
}

/** A series: when its last volume arrived, once all are there. */
function groupFoundText(members: BookRequest[]): string {
  if (!members.every((m) => m.status === "available")) return "";
  const last = members.reduce((a, m) => (doneTime(m) || 0) > (doneTime(a) || 0) ? m : a);
  return foundText(last);
}

async function decide(r: BookRequest, what: "approve" | "decline" | "retry"): Promise<void> {
  let body: Record<string, string> | undefined;
  if (what === "decline") {
    const reason = prompt(t("Grund für die Ablehnung (optional, sieht der Anfragende):")) ;
    if (reason === null) return;
    body = { reason };
  }
  try { await api("POST", `/api/requests/${r.id}/${what}`, body); loadRequests(); } catch (e) { requestFailed(e); }
}

/** A series asked for at once: one card with the state of all volumes, the volumes unfold below. */
function groupCard(members: BookRequest[]): HTMLLIElement {
  const first = members[0];
  const g = first.group!;
  const b = first.book;
  const author = (b.authors || [])[0] || "";
  const counts = new Map<RequestStatus, number>();
  for (const m of members) counts.set(m.status, (counts.get(m.status) || 0) + 1);
  const order: RequestStatus[] = ["pending", "searching", "downloading", "processing", "available", "failed", "declined"];
  const pending = members.find((m) => m.status === "pending");
  const actions: (HTMLElement | null)[] = [];
  const check = members.map(reviewJob).find((job) => job);
  if (check) {
    actions.push(el("button", { type: "button", class: "btn small primary", onclick: () => openReview(check) }, icon("check"), t("Jetzt prüfen")));
  }
  if (IS_ADMIN && pending) {
    actions.push(el("button", { type: "button", class: "btn small primary", onclick: () => decide(pending, "approve") }, icon("check"), t("Reihe freigeben")));
    actions.push(el("button", { type: "button", class: "btn small", onclick: () => decide(pending, "decline") }, t("Ablehnen")));
  }
  const removable = IS_ADMIN || members.some((m) => m.mine);
  if (removable) {
    actions.push(el("button", { type: "button", class: "btn small ghost", title: t("Reihen-Anfrage zurückziehen / löschen"), onclick: async () => {
      const q = t("Reihe „{title}“ löschen – alle {n} Bände? Laufende Downloads werden abgebrochen, fertige Hörbücher bleiben in der Bibliothek.",
        { title: g.title, n: members.length });
      if (!(await confirmBox(q, t("Löschen")))) return;
      try {
        const res = await api<Deleted>("DELETE", `/api/requests/${first.id}?group=1`);
        if (res.warning) toast(res.warning, true);
        loadRequests();
      } catch (e) { requestFailed(e); }
    } }, icon("x"), t("Reihe löschen")));
  }
  const vols = el("details", { class: "group-vols" },
    el("summary", {}, plural(members.length, t("1 Band anzeigen"), t("{n} Bände anzeigen", { n: members.length }))),
    el("ul", {}, ...members.map(volumeRow)));
  vols.open = requests.openGroups.has(g.id);
  vols.addEventListener("toggle", () => { if (vols.open) requests.openGroups.add(g.id); else requests.openGroups.delete(g.id); });
  return el("li", { class: `request request-group req-${pending ? "pending" : first.status}` },
    coverFor(b.cover_url, g.title, author, "cover"),
    el("div", { class: "s-body" },
      el("b", { class: "s-title", title: g.title }, g.title),
      el("span", { class: "s-author" }, (b.authors || []).join(", ")),
      el("span", { class: "tag-row" }, el("span", { class: "series-tag" }, icon("books"), t("Reihe")), langTag(b), genreTag(b)),
      el("span", { class: "req-line" }, ...order.filter((s) => counts.get(s)).map((s) =>
        el("span", { class: `rtag req-${s}` }, `${REQ_STATUS[s]()}: ${counts.get(s)}`)),
        el("span", { class: "muted small" }, requestedText(first))),
      groupFoundText(members) ? el("span", { class: "muted small" }, groupFoundText(members)) : null,
      ...members.filter((m) => m.live).slice(0, 3).map((m) => liveInfo(m, volumeLabel(m.book) || m.book.title))),
    vols,
    actions.length ? el("div", { class: "s-actions" }, ...actions) : null);
}

/** One volume inside a series card: number, title, state – and what can be done with it alone. */
function volumeRow(r: BookRequest): HTMLLIElement {
  const b = r.book;
  const last = (r.history || [])[(r.history || []).length - 1];
  const check = reviewJob(r);
  const detail = r.status === "declined" && r.reason ? r.reason : r.status === "downloading" && r.release ? r.release
    : recorded(r.error) || (r.status === "searching" && r.resting?.length ? restingText(r.resting)
      : !r.live && ["processing", "searching"].includes(r.status) && last ? recorded(last.text) : "");
  return el("li", { class: "group-vol", "data-req": r.id },
    el("span", { class: "group-vol-text" },
      el("span", { title: b.title }, [volumeLabel(b), b.title].filter(Boolean).join(" · ")),
      detail ? el("span", { class: "muted small", title: detail }, detail) : null,
      liveInfo(r)),
    el("span", { class: `rtag req-${r.status}` }, REQ_STATUS[r.status]()),
    check ? el("button", { type: "button", class: "btn small primary", onclick: () => openReview(check) }, t("Jetzt prüfen")) : null,
    requests.data?.downloads !== false && requests.data?.may_search && ["searching", "failed", "downloading", "processing"].includes(r.status) && !inReview(r)
      ? el("button", { type: "button", class: "icon-btn", title: t("Releases"), onclick: () => openReleases(r) }, icon("search")) : null,
    requests.data?.downloads !== false && IS_ADMIN && ["failed", "searching"].includes(r.status)
      ? el("button", { type: "button", class: "icon-btn", title: t("Jetzt suchen"), onclick: () => decide(r, "retry") }, icon("refresh")) : null,
    r.mine || IS_ADMIN
      ? el("button", { type: "button", class: "icon-btn", title: t("Diesen Band löschen"), onclick: () => deleteRequest(r) }, icon("x")) : null);
}

function renderRequests(): void {
  const d = requests.data;
  if (!d) return;
  const badge = $("#requestBadge");
  badge.hidden = !d.pending;
  badge.textContent = String(d.pending || "");
  if (!requests.marked) { requests.marked = true; store.set("requestsSeen", Math.floor(Date.now() / 1000)); }
  const people = d.sees_all ? [...new Set(d.items.map((r) => r.user).filter((u): u is string => !!u))].sort() : [];
  if (requests.person && !people.includes(requests.person)) requests.person = "";
  const wanted = requests.focus ? d.items.find((r) => r.id === requests.focus) : undefined;
  if (wanted) {
    // the picked request must be on the list: other person or filter → everyone, the filter that holds it; its series unfolds
    if (requests.person && wanted.user !== requests.person) requests.person = "";
    const states = REQ_FILTERS[requests.filter]?.[1] || [];
    if (states.length && !states.includes(wanted.status)) requests.filter = REQ_FILTERS.open[1].includes(wanted.status) ? "open" : "all";
    if (wanted.group?.id) requests.openGroups.add(wanted.group.id);
  }
  const all = requests.person ? d.items.filter((r) => r.user === requests.person) : d.items;
  const chips = $("#requestFilter");
  chips.replaceChildren(...Object.entries(REQ_FILTERS).map(([key, [label, states]]) => {
    const n = states.length ? all.filter((r) => states.includes(r.status)).length : all.length;
    return el("button", { type: "button", class: "chip" + (requests.filter === key ? " on" : ""), "aria-pressed": String(requests.filter === key), onclick: () => {
      requests.filter = key; store.set("requestFilter", key); renderRequests();
    } }, label(), " ", el("span", { class: "n" }, String(n)));
  }));
  const q = d.quota;
  const waits = all.map((r) => (doneTime(r) || 0) - r.created).filter((s) => s > 0).sort((a, b) => a - b);
  $("#requestQuota").textContent = [q.limit === null ? t("Du kannst unbegrenzt anfragen.")
    : t("Diesen Monat noch {left} von {limit} Anfragen frei.", { left: q.left ?? 0, limit: q.limit }),
  waits.length ? t("Meist gefunden nach {span}", { span: fmtSpan(waits[Math.floor(waits.length / 2)]) }) : ""].filter(Boolean).join(" · ");
  const states = REQ_FILTERS[requests.filter]?.[1] || [];
  renderRequestTools(people, all);
  // a series is one card – shown when one of its volumes fits the filter
  const groups = new Map<string, BookRequest[]>();
  for (const r of all) if (r.group?.id) groups.set(r.group.id, [...(groups.get(r.group.id) || []), r]);
  const seen = new Set<string>();
  const cards: HTMLLIElement[] = [], arrived: HTMLLIElement[] = [];
  // finished ones: the latest arrival first
  const list = requests.filter === "available" ? [...all].sort((a, b) => (doneTime(b) || 0) - (doneTime(a) || 0)) : all;
  for (const r of list) {
    const gid = r.group?.id;
    if (gid && seen.has(gid)) continue;
    const members = gid ? groups.get(gid)! : [r];
    if (states.length && !members.some((m) => states.includes(m.status))) continue;
    if (gid) seen.add(gid);
    const card = gid ? groupCard([...members].sort((a, b) => parseFloat(a.book.series_position || "0") - parseFloat(b.book.series_position || "0"))) : requestCard(r);
    // what has arrived steps back: under the ones still running and waiting, as a quiet list
    (members.every((m) => m.status === "available" && !m.upgrade) ? arrived : cards).push(card);
  }
  const head = (text: string, n: number): HTMLLIElement => el("li", { class: "req-group" },
    el("h3", {}, text, el("span", { class: "n" }, String(n))));
  const items = cards.length && arrived.length
    ? [head(t("Läuft und wartet"), cards.length), ...cards, head(t("Angekommen"), arrived.length), ...arrived]
    : [...cards, ...arrived];
  $("#requestList").replaceChildren(...(items.length ? items
    : [el("li", { class: "empty" }, d.items.length ? t("Nichts in dieser Ansicht.")
      : t("Noch keine Anfragen. Such ein Hörbuch unter „Suchen“ oder stöbere in „Entdecken“."))]));
  if ($("#viewRequests").hidden) return;             // shown once the page is there
  if (requests.focus && !wanted && requests.linked) toast(t("Diese Anfrage gibt es nicht mehr."), "info");
  requests.focus = 0;
  requests.linked = false;
  keepLit(requests, wanted?.id, (id) => $("#requestList").querySelector(`[data-req="${id}"]`));
}

/** Open "Anfragen" at one request (from the Werkbank) – a series card unfolds to that volume. */
function showRequest(id: number): void {
  requests.focus = id;
  // already on the page: draw it again once the page change (which scrolls to the top) is through
  if (!$("#viewRequests").hidden && requests.data) setTimeout(renderRequests, 0);
}

/** Person filter (for those who see everyone) and "clear the finished ones". */
function renderRequestTools(people: string[], all: BookRequest[]): void {
  const tools: HTMLElement[] = [];
  if (people.length > 1) {
    const sel = el("select", { "aria-label": t("Person"), onchange: () => {
      requests.person = sel.value; store.set("requestPerson", sel.value); renderRequests();
    } }, el("option", { value: "" }, t("Alle Personen")), ...people.map((p) => el("option", { value: p }, p))) as HTMLSelectElement;
    sel.value = requests.person;
    tools.push(el("label", { class: "filter-select" }, sel));
  }
  const done = all.filter((r) => r.status === "available" && (r.mine || IS_ADMIN));
  if (requests.filter === "available" && done.length > 1) {
    tools.push(el("button", { type: "button", class: "btn small ghost", onclick: () => clearAvailable(done) }, icon("x"), t("Liste leeren")));
  }
  $("#requestTools").replaceChildren(...tools);
}

/** Remove finished requests from the list – the audiobooks stay. A series goes at once when all its volumes are there. */
async function clearAvailable(done: BookRequest[]): Promise<void> {
  const question = plural(done.length, t("1 fertige Anfrage aus der Liste löschen? Das Hörbuch bleibt."),
    t("{n} fertige Anfragen aus der Liste löschen? Die Hörbücher bleiben.", { n: done.length }));
  if (!(await confirmBox(question, t("Löschen")))) return;
  const all = requests.data?.items || [];
  const calls: string[] = [];
  const groups = new Set<string>();
  for (const r of done) {
    const gid = r.group?.id;
    if (!gid) { calls.push(`/api/requests/${r.id}`); continue; }
    if (groups.has(gid) || !all.filter((m) => m.group?.id === gid).every((m) => m.status === "available")) continue;
    groups.add(gid);
    calls.push(`/api/requests/${r.id}?group=1`);
  }
  let failed = 0;
  for (let i = 0; i < calls.length; i += 4) {               // a few at a time: fast, without flooding the server
    const res = await Promise.allSettled(calls.slice(i, i + 4).map((u) => api("DELETE", u)));
    failed += res.filter((x) => x.status === "rejected").length;
  }
  toast(failed ? plural(failed, t("1 Anfrage nicht gelöscht"), t("{n} Anfragen nicht gelöscht", { n: failed })) : t("Liste geleert"), !!failed);
  loadRequests();
}

async function loadRequests(): Promise<void> {
  clearTimeout(requests.timer);
  await loadList($("#requestList"), async () => {
    // only the newest answer counts: one asked before a change (approve, delete) would show the old state again
    const before = requests.data?.items || [];
    requests.data = await api<RequestList>("GET", "/api/requests", undefined, { key: "requests" });
    const ids = new Set(requests.data.items.map((r) => r.id));
    for (const r of requests.data.items) requests.keys[requestKey(r.book)] = r.status;
    // deleted (here or elsewhere): ask which books still have a request, and offer "Anfragen" again for the others
    if (before.some((r) => !ids.has(r.id))) void loadRequestKeys();
    renderRequests();
  }, { count: 4, quiet: true });                    // polled: a failed round keeps the last state
  const busy = requests.data?.items.some((r) => ["searching", "downloading", "processing"].includes(r.status));
  const live = requests.data?.items.some((r) => r.live);
  clearTimeout(requests.timer);                     // overlapping loads must not start a second round of polling
  if (!$("#viewRequests").hidden) requests.timer = setTimeout(loadRequests, live ? 5000 : busy ? 8000 : 30000);
}

// -- interactive search -------------------------------------------------------
async function openReleases(r: BookRequest, query = ""): Promise<void> {
  const other = requests.current?.id !== r.id;
  requests.current = r;
  $("#releasesTitle").textContent = r.book.title;
  const d = $<HTMLDialogElement>("#releasesDialog");
  if (!d.open) d.showModal();
  const rows = $("#releasesRows");
  // nothing of the search before stays: neither its releases (they would be loaded for this book) nor its notes
  requests.releases = [];
  $("#releasesNote").textContent = "";
  if (other) {
    $<HTMLInputElement>("#releasesQuery").value = "";
    renderEditions(r, []);
  }
  rows.replaceChildren(el("tr", {}, el("td", { colspan: "6", class: "empty-row" }, t("Suche …"))));
  try {
    // round by round at every indexer: that may take a while
    const res = await api<{ query: string; queries: string[]; errors: string[]; resting?: string[]; results: JudgedRelease[]; editions?: Edition[] }>(
      "POST", `/api/requests/${r.id}/releases`, { query }, { key: "releases", timeout: 180_000 });
    renderEditions(r, res.editions || []);
    $<HTMLInputElement>("#releasesQuery").value = res.query;
    requests.releases = res.results;
    requests.releasesAsked = (res.queries.length > 1 ? " · " + t("gesucht als: {queries}", { queries: res.queries.map((x) => t("„{title}“", { title: x })).join(", ") }) : "") +
      (res.errors.length ? " · " + t("Fehler: {errors}", { errors: res.errors.join("; ") }) : "") +
      (res.resting?.length ? " · " + restingText(res.resting) : "");
    renderReleases();
  } catch (e) {
    if (isSuperseded(e)) return;                     // another book's window, or a newer search in this one
    rows.replaceChildren(el("tr", {}, el("td", { colspan: "6", class: "empty-row" }, errMsg(e))));
  }
}

interface Edition { asin?: string; title: string; narrators?: string[]; year?: number | null; runtime_min?: number | null; format_type?: string | null; source?: string }

/** The recordings of this title: the one asked for and the others – who reads, which year, how long. Whoever knows
 *  them sees at a glance which release is another recording. */
function renderEditions(r: BookRequest, others: Edition[]): void {
  const box = $("#releasesEditions");
  box.hidden = !others.length;
  if (!others.length) return;
  const b = r.book;
  const line = (e: Edition, wanted: boolean): HTMLElement => el("li", { class: wanted ? "wanted" : "" },
    el("b", {}, (e.narrators || []).slice(0, 3).join(", ") || t("Sprecher unbekannt")),
    el("span", { class: "muted" }, [e.year ? String(e.year) : "", e.runtime_min ? fmtDuration(e.runtime_min * 60) : "",
      e.format_type === "abridged" ? t("gekürzt") : "", e.source && e.source !== "audible" ? (SOURCE_NAMES[e.source] || e.source) : ""].filter(Boolean).join(" · ")),
    wanted ? el("span", { class: "tag ok" }, t("gesucht")) : null);
  // many recordings of a classic would push the releases off a phone's screen: folded, one tap away
  const list = el("details", {},
    el("summary", { class: "small" }, t("Von „{title}“ gibt es {n} Fassungen – Releases mit dem Sprecher oder Jahr einer anderen werden nicht geladen:", { title: b.title, n: others.length + 1 })),
    el("ul", { class: "editions" }, line({ title: b.title, narrators: b.narrators || [], year: Number((b.release_date || "").slice(0, 4)) || null,
      runtime_min: b.runtime_min, format_type: b.format_type }, true), ...others.map((e) => line(e, false))));
  list.open = others.length < 3;
  box.replaceChildren(list);
}

function renderReleases(): void {
  const r = requests.current;
  if (!r) return;
  const list = sortReleases(requests.releases);
  const ok = list.filter((x) => x.verdict.ok).length;
  $("#releasesNote").textContent = plural(list.length, t("1 Release, davon {ok} passend", { ok }), t("{n} Releases, davon {ok} passend", { n: list.length, ok })) + requests.releasesAsked;
  $("#releasesRows").replaceChildren(...(list.length ? list.map((x) => releaseRow(r, x))
    : [el("tr", {}, el("td", { colspan: "6", class: "empty-row" }, t("Keine Releases – anderen Suchbegriff versuchen (z. B. nur Titel).")))]));
}

function releaseRow(r: BookRequest, x: JudgedRelease): HTMLTableRowElement {
  const v = x.verdict;
  const grab = el("button", { type: "button", class: "btn small" + (v.ok ? " primary" : "") }, t("Laden"));
  grab.title = v.ok ? t("Dieses Release herunterladen") : t("Trotz Bedenken herunterladen");
  // one download per request: the server would refuse it, so the button says so before it is pressed
  if (["downloading", "processing"].includes(r.status)) { grab.disabled = true; grab.title = t("Für diese Anfrage läuft schon ein Download"); }
  grab.addEventListener("click", async () => {
    grab.disabled = true;
    try {
      await api("POST", `/api/requests/${r.id}/grab`, { release_id: x.id, title: x.title });
      toast(t("An SABnzbd geschickt"));
      $<HTMLDialogElement>("#releasesDialog").close();
      loadRequests();
    } catch (e) { toast(errMsg(e), true); grab.disabled = false; }
  });
  const block = el("button", { type: "button", class: "icon-btn", title: t("Release sperren (wird nie automatisch geladen)") }, icon("x"));
  block.addEventListener("click", async () => {
    try {
      await api("POST", `/api/requests/${r.id}/block`, { title: x.title });
      // the list stays: asking the indexers again would only cost a search
      for (const y of requests.releases) {
        if (y.title === x.title) y.verdict = { ...y.verdict, ok: false, score: 0, reason: t("gesperrt"), notes: [], doubt: null };
      }
      if (requests.current?.id === r.id) renderReleases();
    } catch (e) { toast(errMsg(e), true); }
  });
  return el("tr", { class: v.ok ? "" : "rejected" },
    el("td", { class: "c-title" }, el("span", { title: x.title }, x.title),
      el("span", { class: "muted small" }, [[x.indexer, ...(x.also || [])].join(", "), x.format, releaseLanguage(x.language)].filter(Boolean).join(" · "))),
    el("td", { class: "c-num" }, fmtSize(x.size)),
    el("td", { class: "c-num", "data-label": t("Alter"), title: x.published ? new Date(x.published * 1000).toLocaleString(LOCALE) : "" }, fmtAge(x.published)),
    el("td", { class: "c-num", "data-label": "kbit/s" }, v.kbps === null ? "–" : String(v.kbps)),
    el("td", { class: "c-verdict" }, v.ok ? el("span", { class: "verdict " + (v.doubt ? "maybe" : "ok") }, icon(v.doubt ? "alert" : "check"),
      v.notes.join(" · ") || v.doubt || t("Passt"))
      : el("span", { class: "verdict no" }, v.reason || "")),
    el("td", { class: "c-act" }, grab, block));
}

function initRequests(): void {
  requests.filter = store.get("requestFilter", "open");
  if (!(requests.filter in REQ_FILTERS)) requests.filter = "open";
  requests.focus = Number(askedFor("requests", "id")) || 0;            // "/requests?id=…": the link of a push message
  requests.linked = requests.focus > 0;
  initReleaseSort($("#releasesSort"), renderReleases);
  // an NZB found by hand (e.g. in the phone's downloads): to SABnzbd, the request follows the download
  const nzb = $<HTMLInputElement>("#releasesNzb");
  nzb.addEventListener("change", async () => {
    const file = nzb.files?.[0];
    const r = requests.current;
    nzb.value = "";
    if (!file || !r) return;
    // no file filter on the input (iOS does not know .nzb and greys such files out) – so it is checked here
    if (!/\.nzb$/i.test(file.name)) { toast(t("Bitte eine .nzb-Datei wählen"), true); return; }
    if (file.size > 3.5 * 1024 * 1024) { toast(t("Die NZB-Datei ist zu groß (höchstens 3,5 MB)"), true); return; }
    const label = nzb.closest("label");
    label?.classList.add("busy");
    try {
      await api("POST", `/api/requests/${r.id}/nzb`, { name: file.name, nzb: await file.text() });
      toast(t("NZB an SABnzbd geschickt – „{title}“ wird geladen", { title: r.book.title }));
      $<HTMLDialogElement>("#releasesDialog").close();
      loadRequests();
    } catch (e) { toast(errMsg(e), true); } finally { label?.classList.remove("busy"); }
  });
  $("#releasesGo").addEventListener("click", () => { if (requests.current) openReleases(requests.current, $<HTMLInputElement>("#releasesQuery").value); });
  // Enter in the search field searches again – it must not submit (and so close) the window
  $("#releasesQuery").addEventListener("keydown", (e) => {
    if (e.key !== "Enter") return;
    e.preventDefault();
    $("#releasesGo").click();
  });
  document.addEventListener("viewchange", (e) => {
    if ((e as CustomEvent<string>).detail === "requests") loadRequests(); else clearTimeout(requests.timer);
  });
  loadRequestKeys();
  // the badge with pending approvals, on every view (this page itself loads its list when it is shown)
  if (parseRoute(location.pathname).view !== "requests") loadRequests();
}

initRequests();
