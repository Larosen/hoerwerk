"use strict";

// ------------------------------------------------------------------------- //
// Audiobook pipeline view (Eingang -> M4B -> Audible -> Bibliothek)
// ------------------------------------------------------------------------- //
const BOOK_STATUS: Record<BookStatus, string> = {
  queued: t("Wartet"), matching: t("Sucht"), converting: t("Konvertiert"), review: t("Zu prüfen"),
  tagging: t("Schreibt Tags"), done: t("Fertig"), failed: t("Fehler"), cancelled: t("Abgebrochen"),
};
type BookFilter = "library" | "all" | "review" | "active" | "done" | "failed" | "unconverted";
const BOOK_FILTERS: [BookFilter, string][] = [["library", t("Bibliothek")], ["all", t("Aufträge")], ["review", t("Zu prüfen")], ["active", t("Laufend")],
  ["done", t("Fertig")], ["failed", t("Fehler")], ["unconverted", t("Nicht als M4B")]];
/** Why another folder counts as the same book (tidy-up "Doppelt"). */
const COPY_WHY: Record<"asin" | "title" | "series", () => string> = {
  asin: () => t("gleiche ASIN"), title: () => t("gleicher Autor und Titel"), series: () => t("gleiche Serie und Folge"),
};
/** The findings of each tidy-up tile, and how each is said to a person. */
const TILE_FINDINGS: Record<string, string[]> = {
  chapters: ["chapters", "chapters_part"], details: ["no_cover", "no_year", "no_narrator"], match: ["no_asin", "runtime_off", "asin_shared"],
  folders: ["folder_translator", "folder_separator", "folder_shortname", "folder_catchall", "folder_flat"],
};
function findingText(code: string, runtime?: { file: number; audible: number } | null, clash?: { title: string }[] | null): string {
  switch (code) {
    case "runtime_off": return runtime?.audible
      ? t("Laufzeit {file}, bei Audible {audible} – vermutlich eine andere Fassung", { file: fmtDuration(runtime.file * 60), audible: fmtDuration(runtime.audible * 60) })
      : t("Laufzeit passt nicht zu Audible – vermutlich eine andere Fassung");
    case "no_asin": return t("Keine Audible-Verknüpfung");
    case "chapters": return t("Kapitelnamen wiederholen den Titel oder sagen nichts");
    case "chapters_part": return t("Einige Kapitelnamen wiederholen den Titel oder sagen nichts");
    case "no_chapters": return t("Keine Kapitel");
    case "no_cover": return t("Kein Cover");
    case "no_year": return t("Kein Jahr");
    case "no_narrator": return t("Kein Sprecher");
    case "folder_translator": return t("Im Ordnernamen steht ein Übersetzer");
    case "folder_separator": return t("Im Ordnernamen steht ein Trennzeichen aus den Tags (\\)");
    case "folder_shortname": return t("Der Ordner trägt einen Windows-Kurznamen");
    case "folder_catchall": return t("Sammelordner statt Autor");
    case "folder_flat": return t("Autor und Titel in einem Ordner");
    case "asin_shared": return clash?.length
      ? t("Dieselbe ASIN wie „{title}“ – eine Zuordnung ist vermutlich falsch", { title: clash.map((o) => o.title).join(", ") })
      : t("Dieselbe ASIN wie ein Buch mit anderem Titel – eine Zuordnung ist vermutlich falsch");
    default: return "";
  }
}
/** Why a book is in the tidy-up tile that is open (only that tile's findings), in words. */
function whyInTile(findings: string[] | undefined, runtime?: { file: number; audible: number } | null, clash?: { title: string }[] | null, tile = books.libIssue): string {
  const mine = TILE_FINDINGS[tile];
  return (findings || []).filter((f) => !mine || mine.includes(f)).map((f) => findingText(f, runtime, clash)).filter(Boolean).join(" · ");
}
/** Filters shown only while at least one book is in them. */
const HIDE_WHEN_EMPTY: BookFilter[] = ["all", "review", "active", "done", "failed", "unconverted"];
const ACTIVE_STATES: BookStatus[] = ["queued", "matching", "converting", "tagging"];
const REGIONS = ["de", "us", "uk", "fr", "it", "es", "ca", "au", "in", "jp"];

const books = {
  data: null as AudiobooksStatus | null,
  filter: store.get<BookFilter>("bookFilter", "all"),
  open: new Set<string>(),                   // expanded cards
  keepCover: new Map<string, boolean>(),      // "Eigenes Cover behalten" as ticked per job (unticked: the match's cover)
  keepSeries: new Map<string, boolean>(),     // "Reihe behalten" as ticked per job and hit
  focus: "",                                 // a job to show (picked on the Werkbank): scrolled to once it is drawn
  queries: {} as Record<string, string>,     // search box contents per job (survive re-renders)
  timer: undefined as number | undefined,
  linked: "",                                // … asked for in the address (a push message)
  lastJson: "",
  held: false,                               // a redraw waits for an open card menu to close
  older: [] as AudiobookJob[],                // finished jobs beyond those the list brings along (loaded on demand)
  olderMark: "",                              // … and what they were loaded for: changed = load them again
  lit: "", litUntil: 0,                       // the job a link led to, highlighted for a moment
  sought: "",                                 // the job of "focus" that is being looked for beyond the list
  hits: new Map<string, Book[]>(),            // hits of opened jobs that are not waiting for a decision
  unconverted: null as UnconvertedBook[] | null,   // library books that are not one M4B yet
  unconvertedError: "",                             // why that list could not be loaded (shown in its place)
  picked: new Set<string>(),                  // selected paths in that list
  ucShown: 200,                               // cards shown in that list (thousands would make the page sluggish)
  tracks: null as Track[] | null,             // tracks of the book in the "Kapitel & Namen" dialog
  libQuery: "",                               // search in the library view
  trickle: null as Trickle | null,            // the gentle conversion of the whole library
  libSort: store.get("librarySort", "author"),  // order of the library view
  libView: store.get("libraryView", "regal"),   // "regal" (covers on shelves) or "list"
  libShown: 100,                              // rows loaded so far
  libTotal: null as number | null,            // books in the library (for the filter chip)
  libTimer: undefined as number | undefined,
  libIssue: "",                              // library filter: only books with this finding
  drawSort: null as (() => void) | null,     // redraws the sort keys of the library
  check: null as LibraryCheck | null,
  ratings: null as LibraryRatings | null,    // fetching Audible's ratings of the library        // the library check (progress and findings)
  checkTimer: undefined as number | undefined,
  libRefresh: undefined as number | undefined,
  libStale: false,                            // the library changed while it was not on screen
  libMisses: 0,                               // rounds in a row in which the list or the numbers could not be loaded
  libRetry: undefined as number | undefined,  // the timer of the next round
  libSpares: [] as string[],                  // "Doppelt": the copies Hörwerk suggests deleting (the better one stays)
  libCleanup: [] as string[],                 // "Doppelt": second files and leftovers inside books' folders
  libMatch: 0,                                // how many books match the search and the filter
  libPicked: new Set<string>(),               // library books ticked for "Kapitel neu benennen"
  hideDone: store.get("booksHideDone", false),   // "Aufträge" without the finished ones (only hidden, never deleted)
};

function isActive(status: BookStatus): boolean {
  return ACTIVE_STATES.includes(status);
}

// Jobs started from this page: a click only means "accepted" – when the work itself ends (filed, needs a
// decision, failed), a message says so, also when the list is not on screen.
const followed = new Map<string, { name: string; ran: boolean }>();      // job id -> name, seen running

function follow(id: string | undefined, name: string): void {
  if (id) followed.set(id, { name, ran: false });
}

function reportFollowed(data: AudiobooksStatus): void {
  for (const j of data.jobs) {
    const f = followed.get(j.id);
    if (!f) continue;
    if (isActive(j.status)) { f.ran = true; continue; }
    // "review"/"failed" right after the click is still the old state – only what comes after running counts
    if (!f.ran && j.status !== "done") continue;
    const name = f.name;
    if (j.status === "done") toast(t("Fertig abgelegt: {name}", { name }));
    else if (j.status === "failed") toast(t("Fehlgeschlagen: {name} – {error}", { name, error: recorded(j.error || j.message) }), "error");
    else if (j.status === "review") toast(t("Braucht deine Entscheidung: {name}", { name }), "warning");
    else if (j.status === "cancelled") toast(t("Abgebrochen: {name}", { name }), "info");
    followed.delete(j.id);
  }
}

function applyBooks(data: AudiobooksStatus, force = false): void {
  reportFollowed(data);
  const json = JSON.stringify(data);
  if (force || json !== books.lastJson) {
    books.lastJson = json;
    books.data = data;
    if (books.older.length && books.olderMark !== olderMark(data)) loadOlder(books.older.length).catch(() => { /* the next update tries again */ });
    renderBooks();
  }
}

/** Finished jobs in all – also those the list leaves out. */
function doneCount(d: AudiobooksStatus): number {
  return Math.max(d.done || 0, d.jobs.filter((j) => j.status === "done").length);
}

/** The jobs of the list and the older finished ones loaded so far. */
function knownJobs(d: AudiobooksStatus): AudiobookJob[] {
  const listed = new Set(d.jobs.map((j) => j.id));
  return [...d.jobs, ...books.older.filter((j) => !listed.has(j.id))];
}

function lastDone(d: AudiobooksStatus): string { return d.jobs.filter((j) => j.status === "done").pop()?.id || ""; }
function olderMark(d: AudiobooksStatus): string { return `${lastDone(d)} ${doneCount(d)}`; }

/** So many finished jobs after those of the list. One more finished or one deleted moves them all: loaded again. */
async function loadOlder(count: number): Promise<void> {
  const d = books.data;
  if (!d) return;
  const mark = olderMark(d);
  books.olderMark = mark;
  try {
    const r = await api<{ jobs: AudiobookJob[] }>("GET",
      "/api/audiobooks/finished?" + new URLSearchParams({ after: lastDone(d), limit: String(count) }), undefined, { key: "older-jobs" });
    books.older = r.jobs;
    renderBooks();
  } catch (e) {
    if (e instanceof SupersededError) return;
    if (books.olderMark === mark) books.olderMark = "";     // the next update tries again
    throw e;
  }
}

/** A job that is not on the list: among the older finished ones – or gone (an old push message). */
async function seekJob(id: string): Promise<void> {
  books.sought = id;
  const linked = books.linked === id;
  books.linked = "";
  try {
    const j = await api<AudiobookJob>("GET", `/api/audiobooks/${encodeURIComponent(id)}`);
    if (j.status === "done") await loadOlder(200); else await pollBooks(true);
  } catch (e) {
    if (books.focus === id) books.focus = "";
    if (!linked) return;
    if (e instanceof ApiError && e.status === 404) {
      books.filter = "all";
      toast(t("Dieses Hörbuch steht nicht mehr bei den Aufträgen – die Bibliothek zeigt alle fertigen."), "info");
      renderBooks();
    } else toast(errMsg(e), "error");
  }
}

/** How far the running conversions are: moved in place, the list is not drawn again. */
function showProgress(p: JobProgress): void {
  for (const n of p.jobs) {
    const j = books.data?.jobs.find((x) => x.id === n.id);
    if (j?.status !== "converting") continue;
    j.progress = n.progress;
    j.message = n.message;
    const card = document.querySelector<HTMLElement>(`#bookList [data-job="${CSS.escape(j.id)}"]`);
    if (!card) continue;
    const put = (what: string, text: string): void => { const node = card.querySelector(what); if (node) node.textContent = text; };
    put(".badge", statusText(j));
    put(".book-msg", recorded(j.message));
    card.querySelector<HTMLElement>(".bar i")?.style.setProperty("width", `${percent(j)}%`);
  }
}

function percent(j: AudiobookJob): number { return Math.round((j.progress || 0) * 100); }
function statusText(j: AudiobookJob): string { return BOOK_STATUS[j.status] + (j.status === "converting" ? ` ${percent(j)}%` : ""); }

async function pollBooks(force = false): Promise<void> {
  clearTimeout(books.timer);
  if (!books.data) {                         // the first load: placeholders, and "Erneut versuchen" if it fails
    await loadList($("#bookList"), async () => applyBooks(await api<AudiobooksStatus>("GET", "/api/audiobooks"), force), { count: 5 });
  } else {
    try { applyBooks(await api<AudiobooksStatus>("GET", "/api/audiobooks"), force); } catch { /* keep the last state, try again */ }
  }
  if (live.ok) return;                       // live updates bring every change
  const busy = books.data?.jobs.some((j) => isActive(j.status)) || !!books.data?.waiting.length;
  const visible = !$("#viewBooks").hidden;
  books.timer = setTimeout(pollBooks, busy && visible ? 1500 : visible ? 5000 : 15000);
}
onLive("audiobooks", (data) => applyBooks(data));
onLive("progress", showProgress);
/** The library changed: the list and the tidy-up numbers follow together (a corrected book replaces the old one
 *  without changing the count – the tiles used to keep the old number); a burst of changes is loaded once. */
function refreshLibrary(st: LibraryStats): void {
  if (!libraryShown()) { books.libStale = true; return; }          // loaded when it is looked at again
  if (st.scanning) return;                                          // the end of the scan says it again
  clearTimeout(books.libRefresh);
  books.libRefresh = setTimeout(() => {
    if (!libraryShown()) { books.libStale = true; return; }          // left meanwhile
    loadLibraryBooks();
    if (IS_ADMIN) loadCheck();
  }, 2000);                           // while the background round works through books, its own polling shows them
}

function libraryShown(): boolean {
  return books.filter === "library" && !$("#viewBooks").hidden;
}

// The list and the tidy-up numbers that could not be loaded (a proxy that answers for the server while it is away) are
// loaded again by themselves: after 3, 6, 12 … 60 s, one timer for both, and said only after the third miss in a row.
const libraryFailed = new Set<"list" | "check">();

function libraryLoaded(part: "list" | "check"): void {
  libraryFailed.delete(part);
  if (libraryFailed.size) return;
  clearTimeout(books.libRetry);
  books.libRetry = undefined;
  books.libMisses = 0;
}

function libraryMissed(part: "list" | "check", e: unknown): void {
  if (isSuperseded(e)) return;                      // a newer request is on its way: no miss
  libraryFailed.add(part);
  if (books.libRetry !== undefined) return;         // a round is waiting already
  books.libMisses += 1;
  if (books.libMisses === 3) toast(errMsg(e), true);
  books.libRetry = setTimeout(reloadLibrary, Math.min(60_000, 1500 * 2 ** books.libMisses));
}

/** List and numbers again, now – or, while another page is on screen, when the library is looked at next. */
function reloadLibrary(): void {
  clearTimeout(books.libRetry);
  books.libRetry = undefined;
  if (!libraryShown()) { books.libStale = true; return; }
  books.libStale = false;
  void loadLibraryBooks();
  if (IS_ADMIN) void loadCheck();
}

/** The connection or the tab is back: what waits for its next try, or changed meanwhile, is not kept waiting. */
function catchUpLibrary(): void {
  if (libraryShown() && (books.libStale || books.libRetry !== undefined)) reloadLibrary();
}
document.addEventListener("visibilitychange", () => { if (document.visibilityState === "visible") catchUpLibrary(); });

onLive("library", (st) => {
  renderLibraryStats(st);
  refreshLibrary(st);                 // a live update comes only when something in the library changed
  if (books.filter === "unconverted" && !st.scanning) loadUnconverted();
});
document.addEventListener("livechange", (e) => {
  if ((e as CustomEvent<boolean>).detail) { clearTimeout(books.timer); catchUpLibrary(); } else { pollBooks(); loadLibraryStats(); }
});

function renderBooks(): void {
  const d = books.data;
  if (!d) return;
  const badge = $("#reviewBadge");
  badge.hidden = !d.review;
  badge.textContent = String(d.review);
  if ($("#viewBooks").hidden) return;
  // Don't rebuild while the user is typing in a search box
  const active = document.activeElement;
  if (active && active.closest("#bookList") && /^(INPUT|SELECT)$/.test(active.tagName)
    && !(active instanceof HTMLInputElement && ["checkbox", "radio", "button"].includes(active.type))) {
    books.lastJson = "";   // render on the next update instead
    return;
  }
  // nor while a card's menu is open: it would vanish under the pointer
  if (document.querySelector("#bookList .book .row-menu:not([hidden])")) {
    books.lastJson = "";
    books.held = true;     // drawn when the menu closes
    return;
  }
  books.held = false;
  const known = knownJobs(d);
  const wanted = books.focus ? known.find((j) => j.id === books.focus) : undefined;
  if (wanted) books.focus = books.linked = "";
  else if (books.focus && books.sought !== books.focus) void seekJob(books.focus);
  if (wanted?.status === "review") books.filter = "review";         // a check belongs to "Zu prüfen", not among 200 finished
  else if (wanted && !(books.filter === "all" && !(books.hideDone && wanted.status === "done"))
    && !(books.filter === "active" && isActive(wanted.status)) && books.filter !== wanted.status) {
    books.filter = isActive(wanted.status) ? "active" : "all";      // the picked job must be on the list
  }
  renderInbox(d);
  if (!live.ok) loadLibraryStats();   // otherwise the live updates bring it
  renderFilter(d);
  const list = $("#bookList");
  // the library does not depend on the jobs: a live update (a conversion's progress, every few seconds) must not
  // rebuild and reload it – that threw a reader scrolling through it back to the top
  // "Fertige ausblenden" belongs to the list of jobs (and only while some are done)
  const clear = $("#clearBooksBtn");
  clear.hidden = books.filter !== "all" || !d.jobs.some((j) => j.status === "done");
  clear.textContent = books.hideDone ? t("Fertige einblenden") : t("Fertige ausblenden");
  if (books.filter === "library" && list.dataset.view === "library") {
    if (books.libStale) reloadLibrary();           // what changed while another page was on screen
    return;
  }
  books.libStale = false;                          // a list built anew is loaded anew
  const y = window.scrollY;                          // a rebuild (live update) keeps the place on the page
  queueMicrotask(() => { if (window.scrollY !== y) window.scrollTo(0, y); });
  list.replaceChildren();
  list.dataset.view = books.filter;
  if (books.filter === "unconverted") { renderUnconverted(list); return; }
  if (books.filter === "library") { renderLibrary(list); return; }
  const jobs = known.filter((j) => books.filter === "all" ? !(books.hideDone && j.status === "done")
    : (books.filter === "active" ? isActive(j.status)
      : books.filter === "failed" ? isTrouble(j) : j.status === books.filter));
  // new in the inbox, not started yet: visible right away, so nobody wonders whether the download arrived
  if (["all", "active"].includes(books.filter)) {
    for (const w of d.waiting) {
      list.append(el("li", { class: "book waiting-card" },
        el("div", { class: "thumb none" }, icon("refresh")),
        el("div", { class: "book-main" },
          el("b", {}, w.name),
          el("span", { class: "muted small" }, w.ready_in > 0
            ? t("Im Eingang – startet in ca. {n} s, sobald der Download fertig kopiert ist", { n: w.ready_in })
            : t("Im Eingang – startet gleich")))));
    }
  }
  if (!jobs.length && !(d.waiting.length && ["all", "active"].includes(books.filter))) {
    const hidden = books.filter === "all" && books.hideDone && d.jobs.some((j) => j.status === "done");
    list.append(el("li", { class: "empty" }, hidden ? t("Die fertigen Aufträge sind ausgeblendet – unter „Fertig“ stehen sie alle.")
      : d.jobs.length ? t("Nichts in dieser Ansicht.")
      : d.inbox_ok ? t("Keine Aufträge. Lege einen Ordner in den Eingang, dann erscheint er hier.")
        : t("Der Eingangsordner ist nicht eingebunden. In Docker/Unraid einen Pfad auf /inbox mappen.")));
  }
  // errors that are dealt with: all of them off the list at once (the books and files stay as they are)
  if (books.filter === "failed" && jobs.length > 1) {
    list.append(el("li", { class: "uc-bar" },
      el("span", { class: "muted small" }, plural(jobs.length, t("1 Eintrag"), t("{n} Einträge", { n: jobs.length }))),
      el("button", { type: "button", class: "btn small ghost", title: t("Nimmt alle Einträge aus der Liste – Dateien und Bibliothek bleiben unberührt"),
        onclick: () => { void clearTrouble(jobs); } }, icon("check"), t("Alle als erledigt abhaken"))));
  }
  // stopped by hand and nothing left to do (a download still lies in the inbox: it is deleted or ignored there)
  const stopped = books.filter === "all" ? jobs.filter((j) => j.status === "cancelled" && !j.taken && (j.origin !== "inbox" || !!j.duplicate)) : [];
  if (stopped.length > 1) {
    list.append(el("li", { class: "uc-bar" },
      el("span", { class: "muted small" }, t("{n} abgebrochene Aufträge", { n: stopped.length })),
      el("button", { type: "button", class: "btn small ghost", title: t("Nimmt alle Einträge aus der Liste – Dateien und Bibliothek bleiben unberührt"),
        onclick: () => { void clearTrouble(stopped); } }, icon("check"), t("Aus der Liste nehmen"))));
  }
  // waiting for a match: all of them searched again at once with the current rules (what is sure now goes on by itself)
  const unmatched = books.filter === "review" ? jobs.filter((j) => !j.match && !j.duplicate && !j.hints?.request_conflict) : [];
  if (unmatched.length > 1) {
    list.append(el("li", { class: "uc-bar" },
      el("span", { class: "muted small" }, plural(unmatched.length, t("1 Buch ohne Zuordnung"), t("{n} Bücher ohne Zuordnung", { n: unmatched.length }))),
      el("button", { type: "button", class: "btn small ghost", title: t("Sucht für alle Bücher ohne Zuordnung neu – was jetzt sicher erkannt wird, läuft von selbst weiter"),
        onclick: (e: Event) => { void rematchAll(e.currentTarget as HTMLButtonElement); } }, icon("refresh"), t("Alle neu erkennen"))));
  }
  for (const j of jobs) list.append(bookCard(j));
  // the finished ones beyond the list
  const missing = doneCount(d) - known.filter((j) => j.status === "done").length;
  if (missing > 0 && (books.filter === "done" || (books.filter === "all" && !books.hideDone))) {
    list.append(el("li", { class: "lib-more" },
      el("span", { class: "muted small" }, t("{shown} von {total}", { shown: jobs.length, total: jobs.length + missing })),
      el("button", { type: "button", class: "btn small", onclick: (e: Event) => {
        const btn = e.currentTarget as HTMLButtonElement;
        btn.disabled = true;
        loadOlder(books.older.length + 50).catch((err) => { toast(errMsg(err), "error"); btn.disabled = false; });
      } }, t("Mehr anzeigen"))));
  }
  keepLit(books, wanted?.id, (id) => list.querySelector(`[data-job="${id}"]`));
}

/** Open "Hörbücher" at one job (from the Werkbank). */
function showJob(id: string): void {
  books.focus = id;                          // the page change loads the list afresh and draws it with this job in view
  books.sought = "";
}

/** Every book under "Zu prüfen" without a match: recognised again in the background, one after another. */
async function rematchAll(btn: HTMLButtonElement): Promise<void> {
  btn.disabled = true;
  try {
    const r = await api<{ count: number }>("POST", "/api/audiobooks/rematch");
    toast(plural(r.count, t("1 Buch wird neu erkannt"), t("{n} Bücher werden neu erkannt", { n: r.count })));
    pollBooks(true);
  } catch (e) {
    toast(errMsg(e), "error");
    btn.disabled = false;
  }
}

/** All shown errors off the list (the jobs only: files in the inbox and books in the library stay). */
async function clearTrouble(jobs: AudiobookJob[]): Promise<void> {
  if (!(await confirmBox(plural(jobs.length, t("1 Eintrag aus der Liste nehmen? Dateien und Bibliothek bleiben unberührt."),
    t("{n} Einträge aus der Liste nehmen? Dateien und Bibliothek bleiben unberührt.", { n: jobs.length })), t("Abhaken")))) return;
  let done = 0;
  for (const j of jobs) {
    try { await api("DELETE", `/api/audiobooks/${j.id}`); books.open.delete(j.id); done++; } catch { /* a running job cannot be removed: it stays */ }
  }
  toast(plural(done, t("1 Eintrag abgehakt"), t("{n} Einträge abgehakt", { n: done })));
  pollBooks(true);
}

// ------------------------------------------------------------------------- //
// The whole library: browse and search (shows how every book was read)
// ------------------------------------------------------------------------- //
interface Trickle { on: boolean; left: number }
interface LibraryBook {
  path: string; title: string; authors: string[]; narrators?: string[]; names?: string[]; series: string | null;
  series_position: string | null; asin: string | null; format: string; files: number; mtime?: number; cover?: boolean; cover_v?: number;
  rating?: number; ratings?: number;
  unabridged?: boolean;               // "(Ungekürzt)" stood behind the title
  settled?: boolean | "chapters" | "folders";   // an admin said "fine as it is" (or gave it an own cover): Hörwerk leaves it alone – "chapters": only their names, "folders": only its place
  copies?: { path: string; why: "asin" | "title" | "series" }[];
  findings?: string[];                                    // in a tidy-up list: why the book is on it
  runtime?: { file: number; audible: number } | null;     // … and both lengths (minutes) when the length is the reason
  clash?: LibraryBook[] | null;                           // … and the other books under the same ASIN
  spare?: boolean;                                        // "Doppelt": another copy of it is better – this one can go
  file_copies?: [string, string][];                       // "Doppelt": [copy, original] inside its own folder
  leftovers?: string[];                                   // "Doppelt": what tools left in its folder (.tmp, accessTest, empty files)
}
interface LibraryRatings { running: boolean; done: number; total: number; with_asin: number; rated: number }
interface BatchStatus { running: boolean; done: number; total: number; changed: number; failed: number }

interface LibraryCheck {
  running: boolean; done: number; total: number; checked: number; books: number;
  tiles: { key: string; count: number }[];
  autofix: { running: boolean; done: number; total: number; settled: number };
  /** chapter names of many books renamed on the server, one after the other */
  chapters?: BatchStatus;
  /** missing details of many books added on the server, one after the other */
  enrich?: BatchStatus;
  folders?: FolderRun;
}

/** The sort keys of the library, short, each with the sort word for ascending / descending (a "-" in front reverses).
 *  Ascending is the arrow up: A→Z, oldest first, lowest condition or rating first (what needs cleaning up). */
const LIBRARY_SORTS: { key: string; label: () => string; name?: () => string; admin?: boolean; asc: string; desc: string; first: "asc" | "desc" }[] = [
  { key: "author", label: () => t("Autor"), asc: "author", desc: "-author", first: "asc" },
  { key: "title", label: () => t("Titel"), asc: "title", desc: "-title", first: "asc" },
  { key: "date", label: () => t("Datum"), asc: "old", desc: "new", first: "desc" },
  { key: "health", label: () => t("Zustand"), asc: "health", desc: "-health", first: "asc", admin: true },
  { key: "rating", label: () => "★", name: () => t("Audible-Bewertung"), asc: "rating", desc: "-rating", first: "asc" },
];

/** Which key and direction a stored sort word means. */
function sortState(word: string): { key: string; dir: "asc" | "desc" } {
  const w = word === "rating_best" ? "-rating" : word;
  for (const s of LIBRARY_SORTS) {
    if (w === s.asc) return { key: s.key, dir: "asc" };
    if (w === s.desc) return { key: s.key, dir: "desc" };
  }
  return { key: "author", dir: "asc" };
}

function renderLibrary(list: HTMLElement): void {
  const q = el("input", { type: "search", value: books.libQuery, placeholder: t("Titel, Autor, Serie oder Ordner"),
    "aria-label": t("Bibliothek durchsuchen") });
  const rows = el("ul", { class: "lib-rows" + (books.libView === "regal" ? " regal" : ""), id: "libRows" });
  q.addEventListener("input", () => {
    books.libQuery = q.value;
    books.libShown = 100;
    books.libPicked.clear();          // a selection belongs to what was shown: another search starts empty
    updateLibBar();
    clearTimeout(books.libTimer);
    books.libTimer = setTimeout(loadLibraryBooks, 250);
  });
  const sort = el("div", { class: "sort-bar", role: "group", "aria-label": t("Bibliothek sortieren") });
  const drawSort = (): void => {
    const cur = sortState(books.libSort);
    sort.replaceChildren(...LIBRARY_SORTS.filter((s) => !s.admin || IS_ADMIN).map((s) => {
      const on = cur.key === s.key;
      return el("button", { type: "button", class: "chip" + (on ? " on" : ""), "aria-pressed": String(on),
        "aria-label": (s.name || s.label)(),
        title: on ? (cur.dir === "asc" ? t("Aufsteigend – antippen für absteigend") : t("Absteigend – antippen für aufsteigend")) : (s.name || s.label)(),
        onclick: () => {
          const dir = on ? (cur.dir === "asc" ? "desc" : "asc") : s.first;
          books.libSort = dir === "asc" ? s.asc : s.desc;
          store.set("librarySort", books.libSort); books.libShown = 100; drawSort(); loadLibraryBooks();
        } }, s.label(), on ? icon(cur.dir === "asc" ? "arrow-up" : "arrow-down") : null);
    }));
  };
  drawSort();
  books.drawSort = drawSort;
  const view = el("div", { class: "seg seg-buttons view-toggle", role: "group", "aria-label": t("Ansicht") });
  for (const [key, label, ico] of [["regal", t("Regal"), "grid"], ["list", t("Liste"), "list"]]) {
    view.append(el("button", { type: "button", title: label, "aria-label": label, "aria-pressed": String(books.libView === key), onclick: () => {
      books.libView = key; store.set("libraryView", key);
      rows.classList.toggle("regal", key === "regal");
      for (const b of view.querySelectorAll("button")) b.setAttribute("aria-pressed", String(b === view.children[key === "regal" ? 0 : 1]));
    } }, icon(ico)));
  }
  list.append(el("li", { class: "lib-search" }, icon("search"), q, view, sort),
    ...(IS_ADMIN ? [el("li", { class: "lib-tiles", id: "libTiles" }), el("li", { class: "lib-bar", id: "libBar", hidden: true })] : []), el("li", { class: "lib-wrap" }, rows));
  updateLibBar();
  if (IS_ADMIN) loadCheck();
  loadLibraryBooks(rows);              // not on the page yet: handed over, so a failure shows up in it
}

async function loadLibraryBooks(target = document.getElementById("libRows")): Promise<void> {
  const load = async (): Promise<void> => {
    try { await fetchLibraryBooks(); libraryLoaded("list"); } catch (e) { libraryMissed("list", e); throw e; }
  };
  if (!target) { await load().catch(() => { /* counted, tried again */ }); return; }
  // Another task or search: what belongs to the one before goes at once – nothing of it may be ticked or counted
  // under the new heading. The same list again keeps its rows while it loads.
  const what = `${books.libIssue}\n${books.libQuery}`;
  const fresh = target.dataset.shows !== undefined && target.dataset.shows !== what;
  target.dataset.shows = what;
  if (fresh) {
    books.libMatch = 0;
    books.libSpares = [];
    books.libCleanup = [];
    updateLibBar();
    renderTiles();
  }
  // tried again by itself: the message stays in place until the books are there, no flicker of placeholders
  if (!fresh && target.dataset.state === "error") {
    await load().then(() => { target.dataset.state = "ok"; }, () => { /* counted, tried again */ });
    return;
  }
  // quiet: a failure with books on screen is tried again, and only said when it lasts
  await loadList(target, load, { count: 6, fresh, quiet: true });
}

/** Ticked books that left the list (filed elsewhere, settled, deleted) are no longer ticked: an action must not hit a
 *  book that is not there to be seen. A tick beyond the rows loaded so far is checked against all matches. */
async function dropGonePicks(res: { total: number; books: LibraryBook[] }): Promise<void> {
  const picked = [...books.libPicked];
  if (!picked.length) return;
  let there = new Set(res.books.map((b) => b.path));
  if (res.total > res.books.length && picked.some((p) => !there.has(p))) {
    try { there = new Set((await api<{ paths: string[] }>("GET", libraryUrl({ ids: true }), undefined, { key: "library-picked" })).paths); } catch { return; }
  }
  for (const p of picked) if (!there.has(p)) books.libPicked.delete(p);
  updateLibBar();
}

async function fetchLibraryBooks(): Promise<void> {
  const issue = books.libIssue, query = books.libQuery;
  const res = await api<{ total: number; books: LibraryBook[]; spares?: string[]; cleanup?: string[] }>("GET",
    libraryUrl(), undefined, { key: "library" });
  // the whole library only: a search or an open task ("Kapitel 338") is not the number on the tab
  if (!query && !issue) setLibTotal(res.total);
  books.libMatch = res.total;
  // the list is newer than the number on its tile: both say the same
  const tile = !query && books.check?.tiles.find((x) => x.key === issue);
  if (tile && tile.count !== res.total) { tile.count = res.total; renderTiles(); }
  void dropGonePicks(res);
  const had = books.libSpares.length + books.libCleanup.length;
  books.libSpares = res.spares || [];
  books.libCleanup = res.cleanup || [];
  if (had !== books.libSpares.length + books.libCleanup.length) renderTiles();
  updateLibBar();
  const rows = document.getElementById("libRows");
  if (!rows) return;
  const y = window.scrollY;                       // a reload (new books filed) keeps the place in the list
  rows.replaceChildren(...res.books.map(libraryRow));
  if (!res.books.length) {
    // a tidy-up task with nothing left (e.g. all chapters renamed): say so, and lead back to all books
    rows.append(books.libQuery ? el("li", { class: "empty" }, t("Nichts gefunden."))
      : books.libIssue ? el("li", { class: "empty" }, t("Hier gibt es nichts mehr aufzuräumen."), " ",
        el("button", { type: "button", class: "linkish", onclick: () => {
          books.libIssue = "";
          books.libPicked.clear();
          updateLibBar();
          renderTiles();
          loadLibraryBooks();
        } }, t("Alle Bücher zeigen")))
      : el("li", { class: "empty" }, t("Die Bibliothek ist leer.")));
  }
  if (res.total > res.books.length) {
    rows.append(el("li", { class: "lib-more" },
      el("span", { class: "muted small" }, t("{shown} von {total}", { shown: res.books.length, total: res.total })),
      el("button", { class: "btn small", onclick: () => { books.libShown += 200; loadLibraryBooks(); } }, t("Mehr anzeigen"))));
  }
  if (window.scrollY !== y) window.scrollTo(0, y);
}

/** The one "⋯" of a book: everything that can be done with it, in words (instead of four small icons). */
function rowMenu(b: LibraryBook): HTMLElement {
  const m4b = b.format === "m4b";
  const one = [{ path: b.path, title: b.title || b.path }];
  const items: [string, string, () => void][] = [
    [t("Details"), "info", () => showDetail(libraryAsBook(b))],
    ...(m4b ? [
      [t("Kapitel neu benennen …"), "chapters", () => { void previewChapters(one); }] as [string, string, () => void],
      [t("Daten ergänzen …"), "check", () => { void previewEnrich(one); }] as [string, string, () => void],
      [t("Eigenes Cover …"), "image", () => pickCover(b)] as [string, string, () => void],
    ] : []),
    [t("Besser suchen"), "refresh", () => { void upgradeLibraryBook(b); }],
    [t("Neu zuordnen"), "pencil", () => { void correctLibraryBook(b); }],
    ...(b.settled ? [[t("Wieder prüfen lassen"), "refresh", () => { void settleBooks([b.path], true); }] as [string, string, () => void]] : []),
    ...(b.settled !== true ? [[t("Passt so – nichts vorschlagen"), "check", () => { void settleBooks([b.path], false); }] as [string, string, () => void]] : []),
  ];
  return actionMenu(items);
}

/** A "⋯" button with a menu of actions in words. */
function actionMenu(items: [string, string, () => void][]): HTMLElement {
  const menu = el("div", { class: "row-menu", role: "menu", hidden: true }, items.map(([label, ico, run]) =>
    el("button", { type: "button", role: "menuitem", class: "row-menu-item", onclick: () => { closeRowMenus(); run(); } }, icon(ico), label)));
  const btn = el("button", { type: "button", class: "btn small ghost more", "aria-haspopup": "menu", "aria-expanded": "false",
    "aria-label": t("Weitere Aktionen"), title: t("Weitere Aktionen"), onclick: (e: Event) => {
      e.stopPropagation();
      const open = menu.hidden;
      closeRowMenus();
      menu.hidden = !open;
      btn.setAttribute("aria-expanded", String(open));
      menu.classList.remove("flip", "unflip", "up");
      if (open) placeMenu(menu, btn);
    } }, icon("more"));
  return el("div", { class: "row-menu-wrap" }, btn, menu);
}

/** Opens a row's menu where it can be seen whole: towards the side with room inside the panel (the sidebar covers what
 *  sticks out to the left), upwards only where it fits above, otherwise the page moves it out from behind the tab bar. */
function placeMenu(menu: HTMLElement, btn: HTMLElement): void {
  const panel = (menu.closest(".panel") ?? document.body).getBoundingClientRect();
  const left = Math.max(8, panel.left), right = Math.min(window.innerWidth - 8, panel.right);
  if (menu.getBoundingClientRect().right > right) menu.classList.add("flip");
  if (menu.getBoundingClientRect().left < left) { menu.classList.remove("flip"); menu.classList.add("unflip"); }
  // what is fixed at the bottom on a phone: the tab bar and the work bar above it
  const bars = [...document.querySelectorAll<HTMLElement>("nav.tabs, #workbench")]
    .filter((e) => getComputedStyle(e).position === "fixed").map((e) => e.getBoundingClientRect())
    .filter((e) => e.height > 0 && e.top < window.innerHeight).map((e) => e.top);
  const bottom = Math.min(window.innerHeight, ...bars) - 8;
  const r = menu.getBoundingClientRect();
  if (r.bottom <= bottom) return;
  const top = Math.max(8, panel.top), b = btn.getBoundingClientRect();
  if (b.top - r.height >= top) menu.classList.add("up");
  else window.scrollBy({ top: r.bottom - bottom });
}

function closeRowMenus(): void {
  for (const m of document.querySelectorAll<HTMLElement>(".row-menu")) m.hidden = true;
  for (const b of document.querySelectorAll<HTMLElement>(".row-menu-wrap .more")) b.setAttribute("aria-expanded", "false");
}

function libraryRow(b: LibraryBook): HTMLLIElement {
  const author = (b.authors || [])[0] || "";
  // further names, without the pieces of longer ones ("Kleist" of "Kleist, Heinrich von")
  const all = [...(b.authors || []), ...(b.names || [])];
  const other = (b.names || []).filter((n, i, arr) => arr.indexOf(n) === i && !(b.authors || []).includes(n)
    && !all.some((m) => m !== n && m.includes(n)));
  // in "Doppelt" every copy can be ticked (to delete the one that is too much, M4B or not)
  const tick = IS_ADMIN && (b.format === "m4b" || books.libIssue === "duplicates") ? el("input", { type: "checkbox", checked: books.libPicked.has(b.path),
    "aria-label": t("Auswählen: {title}", { title: b.title || b.path }) }) : null;
  tick?.addEventListener("change", () => { if (tick.checked) books.libPicked.add(b.path); else books.libPicked.delete(b.path); updateLibBar(); });
  const row = el("li", { class: "lib-row", "data-asin": b.asin || "" },
    tick ? el("label", { class: "lib-check" }, tick) : null,
    libraryCover(b.path, b.title || b.path, author, b.format !== "m4b" ? (b.format || "").toUpperCase() : "", coverVersion(b), !!b.cover),
    el("div", { class: "lib-main" },
      el("div", { class: "lib-title" }, el("button", { type: "button", class: "lib-open", title: t("Details"), onclick: () => showDetail(libraryAsBook(b)) }, b.title || b.path),
        b.series ? el("span", { class: "muted" }, ` · ${b.series}${b.series_position ? " " + b.series_position : ""}`) : null),
      el("div", { class: "book-sub" }, author || t("Autor unbekannt"),
 b.rating ? el("span", { class: "rating", title: plural(b.ratings || 0, t("Bewertung bei Audible: 1 Stimme"), t("Bewertung bei Audible: {n} Stimmen", { n: b.ratings || 0 })) },
          `★ ${fmtNum(b.rating, 1)} (${fmtCount(b.ratings || 0)})`) : null,
        other.length ? el("span", { class: "faint", title: t("Weitere Namen aus Tags und Ordnern – zählen beim Abgleich mit") },
          " · " + other.slice(0, 4).join(" / ")) : null),
      el("code", { class: "lib-path" }, b.path),
      whyInTile(b.findings, b.runtime, b.clash) ? el("div", { class: "muted small lib-why" }, whyInTile(b.findings, b.runtime, b.clash),
        // the other book under the same ASIN: one click to look at it
        ...(b.findings?.includes("asin_shared") ? b.clash || [] : []).map((o) => el("button", {
          type: "button", class: "btn small ghost lib-clash", title: o.path, onclick: () => showDetail(libraryAsBook(o)),
        }, t("„{title}“ ansehen", { title: o.title })))) : null,
      ...(b.copies || []).map((c) => el("div", { class: "muted small" },
        t("Auch hier ({why}): {path}", { why: COPY_WHY[c.why](), path: c.path }))),
      b.spare ? el("div", { class: "small spare-hint" }, t("Vorschlag: diese Kopie löschen – die andere ist vollständiger")) : null,
      ...(b.file_copies || []).map(([copy, orig]) => el("div", { class: "muted small" },
        t("Gleiche Datei doppelt: {copy} (bleibt: {orig})", { copy, orig }))),
      (b.leftovers || []).length ? el("div", { class: "muted small" },
        t("Reste im Ordner: {files}", { files: (b.leftovers || []).join(", ") })) : null,
      IS_ADMIN && ((b.file_copies || []).length || (b.leftovers || []).length) ? (() => {
        const files = [...(b.file_copies || []).map(([c]) => c), ...(b.leftovers || [])];
        return el("button", { type: "button", class: "btn small ghost lib-tidy", title: files.join("\n"),
          onclick: () => { void tidyFolders(files.map((f) => `${b.path}/${f}`), b.title || b.path); } },
        icon("x"), plural(files.length, t("1 Datei entfernen"), t("{n} Dateien entfernen", { n: files.length })));
      })() : null),
    el("div", { class: "lib-side" },
      b.format === "m4b" ? el("span", { class: "tag" }, "M4B") : el("span", { class: "tag soft" }, plural(b.files, t("1 Datei"), t("{n} Dateien", { n: b.files }))),
      b.asin ? el("span", { class: "muted small" }, b.asin) : null),
    IS_ADMIN ? el("div", { class: "lib-actions" }, rowMenu(b)) : null);
  // the whole row opens the details (the buttons keep their own job)
  row.addEventListener("click", (e) => { if (!(e.target as Element).closest("button, a, label, input")) showDetail(libraryAsBook(b)); });
  return row;
}

/** What a book's cover address changes with: the audio file (an embedded picture) and the picture file – the audio
 *  file gets its old date back after a new cover, so its date alone would keep the browser's copy of the old one. */
function coverVersion(b: LibraryBook): string {
  return `${b.mtime || 0}-${b.cover_v || 0}`;
}

/** A library book as the detail column knows books: title, author, series, the cover from its folder – and, with an ASIN, the shop's details. */
function libraryAsBook(b: LibraryBook): Book {
  return {
    asin: b.asin, title: b.title || b.path, authors: b.authors || [], narrators: b.narrators || [], series: b.series, series_position: b.series_position,
    cover_url: b.cover ? `/api/library/cover?w=600&path=${encodeURIComponent(b.path)}&v=${encodeURIComponent(coverVersion(b))}` : null,
    format_type: b.unabridged ? "unabridged" : undefined,
    source: b.asin ? "audible" : "library", owned: { path: b.path, title: b.title, authors: b.authors || [], why: "", count: 1 },
  };
}

// ------------------------------------------------------------------------- //
// Library books that are not one M4B yet
// ------------------------------------------------------------------------- //
async function loadUnconverted(): Promise<void> {
  try {
    const res = await api<{ books: UnconvertedBook[] }>("GET", "/api/library/unconverted");
    books.unconverted = res.books;
    books.unconvertedError = "";
    const paths = new Set(res.books.map((b) => b.path));
    for (const p of [...books.picked]) if (!paths.has(p)) books.picked.delete(p);
  } catch (e) {
    if (books.unconverted) { toast(t("Aktualisieren fehlgeschlagen: {error}", { error: errMsg(e) }), "warning"); return; }
    books.unconvertedError = errMsg(e);         // nothing to show yet: the list says it, with a way to try again
  }
  books.lastJson = "";
  renderBooks();
}

function pick(path: string, on: boolean): void {
  if (on) books.picked.add(path); else books.picked.delete(path);
}

function renderUnconverted(list: HTMLElement): void {
  const items = books.unconverted;
  if (!items && books.unconvertedError) {
    const retry = el("button", { type: "button", class: "btn small" }, icon("refresh"), t("Erneut versuchen"));
    retry.addEventListener("click", () => { books.unconvertedError = ""; books.lastJson = ""; renderBooks(); void loadUnconverted(); });
    list.append(el("li", { class: "load-error", role: "alert" },
      el("span", {}, t("Laden fehlgeschlagen: {error}", { error: books.unconvertedError })), retry));
    return;
  }
  if (!items) { list.append(el("li", { class: "empty" }, t("Lade …"))); return; }
  const free = items.filter((b) => !b.job);
  const all = el("input", { type: "checkbox", checked: free.length > 0 && free.every((b) => books.picked.has(b.path)) });
  all.addEventListener("change", () => { for (const b of free) pick(b.path, all.checked); renderBooks(); });
  const bar = el("li", { class: "uc-bar" },
    el("label", { class: "check" }, all, t("Alle ({n})", { n: free.length })),
    el("span", { class: "muted small" }, items.length
      ? t("Die Auswahl wird zu M4B mit Kapiteln. Alte Dateien werden erst entfernt, wenn die neue M4B in der Bibliothek liegt.")
      : t("Alle Hörbücher der Bibliothek liegen schon als M4B vor.")),
    settingSelect("ab_library_originals", t("Alte Dateien danach:"), [
      ["archive", t("Nach _ersetzt im Eingang verschieben")], ["delete", t("Löschen")]]),
    el("button", {
      class: "btn small primary", disabled: !books.picked.size,
      onclick: () => convertLibrary([...books.picked].map((path) => ({ path }))),
    }, books.picked.size ? t("{n} zu M4B", { n: books.picked.size }) : t("Zu M4B")));
  list.append(bar);
  // the whole library in the background: one book after the other, one core, lowest priority
  const tr = books.trickle;
  const toggle = el("button", { type: "button", class: "btn small" + (tr?.on ? "" : " primary"), disabled: !tr?.on && tr?.left === 0,
    onclick: async () => {
      try {
        books.trickle = await api<Trickle>("POST", "/api/library/trickle", { on: !tr?.on });
        toast(books.trickle.on ? t("Schonende Umwandlung läuft – ein Hörbuch nach dem anderen") : t("Schonende Umwandlung angehalten"));
        renderBooks();
      } catch (e) { toast(errMsg(e), true); }
    } }, tr?.on ? t("Anhalten") : t("Alle nach und nach umwandeln"));
  list.append(el("li", { class: "uc-bar trickle" },
    el("span", { class: "muted small" }, tr?.on
      ? plural(tr.left, t("Schonende Umwandlung läuft: noch 1 Hörbuch."), t("Schonende Umwandlung läuft: noch {n} Hörbücher.", { n: tr.left }))
        + " " + t("Ein Hörbuch nach dem anderen, mit einem CPU-Kern und niedrigster Priorität; neue Hörbücher und Downloads gehen vor.")
      : t("Schonend im Hintergrund: ein Hörbuch nach dem anderen, mit einem CPU-Kern und niedrigster Priorität – der Server bleibt nutzbar, auch wenn es Tage dauert. Was unklar ist, bleibt unter „Zu prüfen“ liegen.")),
    toggle));
  for (const b of items.slice(0, books.ucShown)) {
    const cb = el("input", { type: "checkbox", checked: books.picked.has(b.path), disabled: !!b.job });
    cb.addEventListener("change", () => { pick(b.path, cb.checked); renderBooks(); });
    list.append(el("li", { class: "book uc" },
      el("div", { class: "book-head" },
        el("label", { class: "uc-check" }, cb),
        libraryCover(b.path, b.title || b.path, (b.authors || [])[0], (b.format || "").toUpperCase(), "", !!b.cover),
        el("div", { class: "book-main" },
          el("div", { class: "book-title" }, el("span", { class: "name" }, b.title || b.path),
            b.job ? el("span", { class: "badge " + b.job.status }, BOOK_STATUS[b.job.status] || b.job.status) : null),
          el("div", { class: "book-sub" }, [(b.authors || []).join(", "),
            b.series ? `${b.series}${b.series_position ? " " + b.series_position : ""}` : "",
            plural(b.files, t("1 Datei"), t("{n} Dateien", { n: b.files }))].filter(Boolean).join(" · ")),
          el("div", { class: "book-dest" }, el("code", {}, b.path)))),
      b.job ? null : el("div", { class: "book-tools" },
        el("button", { class: "btn small", onclick: () => openTracks(b) }, t("Kapitel & Namen …")),
        el("button", { class: "btn small ghost", onclick: () => convertLibrary([{ path: b.path }]) }, t("Direkt zu M4B")))));
  }
  if (items.length > books.ucShown) {
    list.append(el("li", { class: "lib-more" },
      el("span", { class: "muted small" }, t("{shown} von {total}", { shown: books.ucShown, total: items.length })),
      el("button", { class: "btn small", onclick: () => { books.ucShown += 200; books.lastJson = ""; renderBooks(); } }, t("Mehr anzeigen"))));
  }
}

interface ConvertItem { path: string; chapter_names?: string[]; rename_files?: boolean }

async function convertLibrary(items: ConvertItem[]): Promise<void> {
  try {
    const res = await api<{ jobs: AudiobookJob[] }>("POST", "/api/library/convert", { items });
    for (const job of res.jobs) follow(job.id, job.name);
    toast(plural(res.jobs.length, t("1 Hörbuch in Arbeit – Fortschritt unter „Laufend“"),
      t("{n} Hörbücher in Arbeit – Fortschritt unter „Laufend“", { n: res.jobs.length })), "info");
    for (const it of items) books.picked.delete(it.path);
    await loadUnconverted();
    pollBooks(true);
  } catch (e) { toast(errMsg(e), true); }
}

const TRACK_PRESETS: Record<string, (t: Track, i: number) => string> = {
  auto: (t) => t.auto,
  filename: (t) => t.filename,
  tag: (t) => t.tag || t.auto,
  numbered: (_t, i) => t("Kapitel {n}", { n: i + 1 }),
  strip: (t) => t.auto.replace(/^(?:cd|disc|teil|part)?\s*\d+\s*[-_.)]?\s*/i, "") || t.auto,
};

async function openTracks(b: UnconvertedBook): Promise<void> {
  const d = $<HTMLDialogElement>("#tracksDialog");
  d.dataset.path = b.path;
  books.tracks = null;          // never show the tracks of the previously opened book
  $("#tracksTitle").textContent = b.title || b.path;
  $("#tracksPath").textContent = b.path;
  const body = $("#tracksBody");
  body.replaceChildren(el("tr", {}, el("td", { colspan: "4", class: "empty-row" }, t("Lade Tracks …"))));
  $<HTMLInputElement>("#tracksRename").checked = false;
  d.showModal();
  try {
    const res = await api<{ tracks: Track[] }>("GET", "/api/library/tracks?" + new URLSearchParams({ path: b.path }));
    books.tracks = res.tracks;
    fillTracks("auto");
  } catch (e) { body.replaceChildren(el("tr", {}, el("td", { colspan: "4", class: "err" }, errMsg(e)))); }
}

function fillTracks(preset: string): void {
  const tracks = books.tracks;
  const fn = TRACK_PRESETS[preset];
  if (!tracks || !fn) return;       // still loading
  $("#tracksBody").replaceChildren(...tracks.map((tr, i) => el("tr", {},
    el("td", { class: "c-num" }, String(i + 1)),
    el("td", { class: "trk-file", title: tr.file }, tr.file),
    el("td", { class: "c-num" }, fmtDuration(tr.duration)),
    el("td", {}, el("input", { type: "text", value: fn(tr, i), "aria-label": t("Kapitel {n}", { n: i + 1 }) })))));
}

async function convertTracks(): Promise<void> {
  const d = $<HTMLDialogElement>("#tracksDialog");
  if (!books.tracks) return;
  const names = [...document.querySelectorAll<HTMLInputElement>("#tracksBody input")].map((i) => i.value);
  if (names.some((n) => !n.trim())) { toast(t("Jedes Kapitel braucht einen Namen"), true); return; }
  d.close();
  await convertLibrary([{ path: d.dataset.path || "", chapter_names: names, rename_files: $<HTMLInputElement>("#tracksRename").checked }]);
}

async function loadLibraryStats(): Promise<void> {
  try { renderLibraryStats(await api<LibraryStats>("GET", "/api/library")); } catch { /* ignore */ }
}

function renderLibraryStats(st: LibraryStats): void {
  const before = JSON.stringify(books.trickle);
  books.trickle = st.trickle || null;
  if (books.filter === "unconverted" && before !== JSON.stringify(books.trickle)) { books.lastJson = ""; renderBooks(); }
  // books converted or added: the number on "Nicht als M4B" follows (the chip shows only while it is not 0)
  if (!st.scanning && books.unconverted && books.unconverted.length !== st.other) loadUnconverted();
  // without live updates (polled): the number of books is the sign that something changed
  if (books.libTotal !== st.books) {
    setLibTotal(st.books);
    refreshLibrary(st);
  }
  $("#libraryInfo").replaceChildren(
    el("div", { class: "kv" }, el("span", {}, t("Hörbücher")),
      el("span", {}, st.scanning ? t("Wird eingelesen …") : `${st.books}` + (st.other ? " " + t("(davon {n} als MP3 & Co.)", { n: st.other }) : "")), el("span", {})),
    el("div", { class: "kv" }, el("span", {}, t("Eingelesen")), el("span", {}, fmtAgo(st.last_scan)), el("span", {})),
    // the last scan changed nothing, or could not read everything: say so where the scan is started
    st.error ? el("div", { class: "load-error", role: "alert" }, st.error) : "",
    !st.error && st.unreadable ? el("div", { class: "load-error", role: "status" }, plural(st.unreadable,
      t("1 Ordner war nicht lesbar – seine Hörbücher bleiben, wie sie waren."),
      t("{n} Ordner waren nicht lesbar – die Hörbücher dort bleiben, wie sie waren.", { n: st.unreadable }))) : "",
    el("div", { class: "muted small" }, t("Neue Funde werden mit der Bibliothek abgeglichen – in der Suche und vor dem Ablegen.")));
}

/** The number on the tab "Bibliothek" – also while another tab is open. */
function setLibTotal(n: number): void {
  if (books.libTotal === n) return;
  books.libTotal = n;
  if (books.data) renderFilter(books.data);
}

/** Delete desc.txt/reader.txt where metadata.json has everything (after a preview). */
async function cleanLibrary(): Promise<void> {
  try {
    const pre = await api<{ count: number; folders: number; examples: string[] }>("GET", "/api/library/cleanup");
    if (!pre.count) { toast(t("Nichts aufzuräumen.")); return; }
    const files = plural(pre.count, t("1 überflüssige Datei (desc.txt, reader.txt)"),
      t("{n} überflüssige Dateien (desc.txt, reader.txt)", { n: pre.count }));
    const folders = plural(pre.folders, t("1 Buchordner"), t("{n} Buchordnern", { n: pre.folders }));
    const ok = await confirmBox(t("{files} in {folders} löschen? Hörbücher und Cover bleiben.", { files, folders }), t("Löschen"));
    if (!ok) return;
    const res = await api<{ removed: number; errors: string[] }>("POST", "/api/library/cleanup");
    await refreshSettingFields(["write_desc", "write_reader"]).catch(() => { /* the form shows the old values until the next load */ });   // the clean-up switched both off
    toast(plural(res.removed, t("1 Datei gelöscht"), t("{n} Dateien gelöscht", { n: res.removed })) + (res.errors.length ? " · " + t("Fehler: {errors}", { errors: res.errors.length }) : ""), res.errors.length > 0);
  } catch (e) { toast(errMsg(e), true); }
}

/** The inbox in one line under the heading; paths, queues and problems only when they matter. */
function renderInbox(d: AudiobooksStatus): void {
  const box = $("#inboxInfo");
  const parts: (HTMLElement | string)[] = [];
  const bad = (what: string, path: string): HTMLElement =>
    el("span", { class: "err", title: path }, icon("alert"), " ", t("{what} nicht erreichbar: {path}", { what, path: path || "–" }));
  if (!d.inbox_ok) parts.push(bad(t("Eingang"), d.inbox));
  if (!d.library_ok) parts.push(bad(t("Bibliothek"), d.library));
  parts.push(el("span", {}, d.enabled
    ? t("Eingang wird überwacht · zuletzt geprüft {when}", { when: fmtAgo(d.last_scan) })
    : t("Eingang wird nicht überwacht (Einstellungen)")));
  if (d.queues) {
    const waiting = (n: number): string => plural(n, t("1 wartet"), t("{n} warten", { n }));
    const q = (x: QueueStat): string => (x.running ? plural(x.running, t("1 läuft"), t("{n} laufen", { n: x.running })) : "")
      + (x.running && x.waiting ? ", " : "") + (x.waiting ? waiting(x.waiting) : "");
    if (d.queues.encode.running || d.queues.encode.waiting) parts.push(el("span", {}, t("Kodieren: {state}", { state: q(d.queues.encode) })));
    if (d.queues.io.running || d.queues.io.waiting) parts.push(el("span", {}, t("Ablegen: {state}", { state: q(d.queues.io) })));
  }
  if (d.waiting.length) {
    parts.push(el("span", { title: d.waiting.map((w) => w.name).join("\n") },
      t("Wird noch kopiert: {names}", { names: d.waiting.map((w) => w.name).join(", ") })));
  }
  if (d.scan_note) parts.push(el("span", {}, d.scan_note));
  if (d.ignored?.length) {
    const back = el("button", { type: "button", class: "linkish" }, t("Wieder aufnehmen"));
    back.addEventListener("click", async () => {
      try { await api("POST", "/api/inbox/unignore", {}); toast(t("Wird beim nächsten Prüfen wieder aufgenommen")); pollBooks(true); }
      catch (e) { toast(errMsg(e), true); }
    });
    parts.push(el("span", { title: d.ignored.join("\n") },
      plural(d.ignored.length, t("1 Ordner ignoriert"), t("{n} Ordner ignoriert", { n: d.ignored.length })), " · ", back));
  }
  box.replaceChildren(...parts);
}

/** An error to look at. One stopped by hand is none. */
function isTrouble(j: AudiobookJob): boolean {
  return j.status === "failed";
}

function renderFilter(d: AudiobooksStatus): void {
  const jobs = d.jobs.filter((j) => j.status !== "done"), done = doneCount(d);
  // null = not loaded yet: no number (a "0" would claim an empty library)
  const counts: Record<BookFilter, number | null> = {
    // what is still open: finished and discarded ones are on the list, but they are nothing to count
    all: jobs.filter((j) => isActive(j.status) || j.status === "review" || j.status === "failed").length,
    review: jobs.filter((j) => j.status === "review").length,
    active: jobs.filter((j) => isActive(j.status)).length,
    done,
    failed: jobs.filter(isTrouble).length,
    unconverted: books.unconverted ? books.unconverted.length : null,
    library: books.libTotal ?? null,
  };
  // these only show while there is something in them (the one that is open stays, so the view keeps its chip)
  // "Fertig" says nothing new while every job is done – then "Aufträge" shows the same list
  const listed = jobs.length + (books.hideDone ? 0 : done);     // on "Aufträge"
  const shown = BOOK_FILTERS.filter(([k]) => books.filter === k
    || (!HIDE_WHEN_EMPTY.includes(k) || !!(k === "all" ? listed : counts[k])) && !(k === "done" && !books.hideDone && counts.done === listed));
  // what waits for a decision stands first – on the phone it would be cut off at the edge
  if (counts.review) shown.sort(([a], [b]) => Number(b === "review") - Number(a === "review"));
  $("#bookFilter").replaceChildren(...shown.map(([k, label]) => el("button", {
    type: "button", class: "chip" + (books.filter === k ? " on" : "") + (k === "review" && counts.review ? " attention" : ""),
    "aria-pressed": String(books.filter === k),
    onclick: () => { books.focus = ""; books.filter = k; store.set("bookFilter", k); if (k === "unconverted") loadUnconverted(); renderBooks(); },
  }, label, ...(counts[k] === null ? [] : [" ", el("span", { class: "n" }, String(counts[k]))]))));
}

/** Title and author for the stand-in cover: the match, else "Author - Title" from the folder name. */
function jobCoverText(j: AudiobookJob): [string, string] {
  if (j.match?.title) return [j.match.title, (j.match.authors || [])[0] || ""];
  const [first, ...rest] = (j.name || j.rel).split(" - ");
  return rest.length ? [rest.join(" - "), first] : [first, ""];
}

/** The cover the job's files came with (their folder or embedded) – shown while it waits, kept when wanted. */
function ownCoverUrl(j: AudiobookJob): string | null {
  return j.cover ? `/api/audiobooks/${encodeURIComponent(j.id)}/cover` : null;
}

/** Ticked "Eigenes Cover behalten"? As chosen for this job – else a book of the library keeps its cover. */
function keepsCover(j: AudiobookJob): boolean {
  const chosen = books.keepCover.get(j.id) ?? j.hints?.keep_cover;
  return typeof chosen === "boolean" ? chosen : j.origin === "library";
}

/** Two titles without a word in common: another book (its old cover would show the wrong one). */
function otherTitle(a: string, b: string): boolean {
  const words = (x: string): string[] => x.toLowerCase().split(/[^\p{L}\p{N}]+/u).filter((w) => w.length > 2);
  const [wa, wb] = [words(a), words(b)];
  return wa.length > 0 && wb.length > 0 && !wa.some((w) => wb.includes(w));
}

/** A match that fits on paper but not quite: the reason stands on the card, nothing is suggested. */
function inDoubt(j: AudiobookJob): boolean { return j.status === "review" && !!j.hints?.doubt; }

/** The runtime of a hit is off by more than this share of its own: not the one to suggest (releases.rs RUNTIME_DOUBT). */
const RUNTIME_DOUBT = 0.08;

/** The line under the title. A cancelled job says so on its badge already: here, what became of the book. */
function jobMessage(j: AudiobookJob): string {
  const text = recorded(j.status === "failed" ? j.error || j.message : j.message);
  if (j.status !== "cancelled" || text !== statusText(j)) return text;
  return j.origin === "library" && !j.taken ? t("Das Buch liegt unverändert in der Bibliothek.") : "";
}

function bookCard(j: AudiobookJob): HTMLLIElement {
  const isOpen = books.open.has(j.id) || j.status === "review";
  const li = el("li", { class: "book " + j.status, "data-job": j.id });
  const m = j.match;
  const own = j.status === "review" || !m?.cover_url ? ownCoverUrl(j) : null;
  // corrected in bulk and right already: nothing was filed and no match kept – title and cover are the book's own
  const kept = !m && j.status === "done" && j.origin === "library" && !j.dest;
  // a book of the library is called by its title or folder – "Author/Series/3 - Title" stands below
  const ofLibrary = j.origin === "library";
  const title = m?.title || (ofLibrary && (j.hints?.title || j.rel.split("/").pop())) || j.rel;
  const cover = (): [string, string] => ofLibrary && !m?.title ? [title, j.hints?.author || ""] : jobCoverText(j);
  const head = el("div", { class: "book-head" },
    kept ? libraryCover(j.rel, title, j.hints?.author || "")
      : own ? coverFor(own, ...cover()) : m?.cover_url ? coverFor(m.cover_url, ...cover()) : coverArt(...cover()),
    el("div", { class: "book-main" },
      el("div", { class: "book-title" },
        el("span", { class: "name", title: j.source }, title),
        el("span", { class: "badge " + j.status }, statusText(j))),
      m?.title ? el("div", { class: "book-sub" }, [
        (m.authors || []).join(", "),
        m.series ? `${m.series}${m.series_position ? " " + m.series_position : ""}` : "",
        m.narrators?.length ? t("gelesen von {names}", { names: m.narrators.join(", ") }) : "",
      ].filter(Boolean).join(" · ")) : null,
      el("div", { class: "book-msg" + (inDoubt(j) ? " doubt" : "") }, inDoubt(j) ? icon("alert") : null,
        jobMessage(j)),
      isActive(j.status) ? el("div", { class: "bar" }, el("i", { style: `width:${percent(j)}%` })) : null,
      // where it went – unless the message says so already ("Abgelegt: Autor/Titel/Titel.m4b")
      j.status === "done" && j.dest && !(j.message || "").includes(j.dest.split("/").pop() || j.dest)
        ? el("div", { class: "book-dest" }, "→ ", el("code", {}, j.dest)) : null,
      j.status === "failed" && j.dest ? el("div", { class: "book-dest" }, t("Originale:"), " ", el("code", {}, j.dest)) : null,
      kept || (ofLibrary && j.status !== "done" && title !== j.rel) ? el("div", { class: "book-dest" }, el("code", {}, j.rel)) : null,
    ),
  );
  li.append(head);

  const tools = el("div", { class: "book-tools" });
  // a download for a request: cancelling it would block the release and search on without saying so –
  // "Falsches Release" says it, and it is the only thing offered up front
  const forRequest = !!j.hints?.request_id && j.origin === "inbox" && j.status !== "done";
  // taken back from the library: the job holds the only copy, so whatever stops it puts the book back
  if (j.taken && !isActive(j.status)) {
    tools.append(el("button", { class: "btn small ghost", onclick: () => bookAction(j, "cancel") }, t("Zurück in die Bibliothek")));
  } else if ((isActive(j.status) || j.status === "review") && !forRequest) {
    tools.append(el("button", { class: "btn small ghost", onclick: () => bookAction(j, "cancel") }, t("Abbrechen")));
  }
  // stopped by hand can be started again (not a double that was dropped on purpose)
  if (isTrouble(j) || (j.status === "cancelled" && !j.duplicate)) {
    tools.append(el("button", { class: "btn small", onclick: () => bookAction(j, "retry") }, t("Erneut versuchen")));
  }
  if (j.alert && j.status === "review") {
    // the folder is off, not the match: twice as long, a broken file, files missing – look before choosing
    li.append(el("div", { class: "conflict-box alert-box" },
      el("p", {}, icon("alert"), " ", recorded(j.alert)),
      el("p", { class: "muted small" }, t("Bitte den Ordner prüfen: doppelte oder kaputte Dateien entfernen und neu einlesen – oder trotzdem einen Treffer wählen.")),
      el("div", { class: "row gap wrap" },
        el("button", { class: "btn small", onclick: () => bookAction(j, "retry") }, icon("refresh"), t("Dateien neu einlesen")))));
  }
  if (j.hints?.request_conflict && j.status === "review") {
    // downloaded for a request, but it does not fit: throw it away (deleted, blocked for this book) or keep it
    li.append(el("div", { class: "conflict-box" },
      el("p", {}, icon("alert"), " ", t("Passt nicht zur Anfrage: {why}", { why: recorded(j.hints.request_conflict) })),
      el("div", { class: "row gap wrap" },
        el("button", { class: "btn small primary", onclick: () => decideConflict(j, "wrong-release") }, t("Verwerfen – löschen und sperren")),
        el("button", { class: "btn small", onclick: () => decideConflict(j, "keep") }, t("Behalten – als das Hörbuch einordnen, das es ist")))));
  } else if (j.hints?.request_id && j.taken && !isActive(j.status)) {
    // filed for a request, taken back and found to be the wrong recording: the book stays here, the request looks further
    tools.append(wrongEditionButton(j));
  } else if (j.hints?.request_id && !j.taken && j.status !== "done" && j.origin === "inbox") {
    // downloaded for a request, but not the book that was asked for: away with it, the request looks further
    tools.append(el("button", {
      class: "btn small ghost danger", title: t("Nicht das angefragte Hörbuch: Import stoppen, Download löschen, die Anfrage sucht weiter"),
      onclick: async () => {
        if (!(await confirmBox(t("„{name}“ ist das falsche Release? Der Import stoppt, der Download wird gelöscht und die Anfrage sucht weiter.", { name: j.name }), t("Falsches Release")))) return;
        try { await api("POST", `/api/audiobooks/${encodeURIComponent(j.id)}/wrong-release`); toast(t("Gelöscht – die Anfrage sucht weiter")); pollBooks(true); }
        catch (e) { toast(errMsg(e), true); }
      },
    }, t("Falsches Release")));
  }
  if (j.status === "done" && j.dest) {
    tools.append(el("button", {
      class: "btn small", title: t("Falsch erkannt? Hörbuch aus der Bibliothek zurückholen und neu zuordnen"),
      onclick: () => reopenBook(j),
    }, t("Korrigieren")), wrongEditionButton(j));
  }
  if (!isActive(j.status) && !j.taken) {
    if (forRequest && j.status === "review") {
      tools.append(actionMenu([[t("Aus Eingang löschen"), "x", () => { void deleteFromInbox(j); }],
        [t("Ignorieren"), "inbox", () => { void ignoreInInbox(j); }]]));
    } else if (j.origin === "inbox" && j.status !== "done") {
      // still in the inbox: really delete it – or leave it there and never pick it up again
      tools.append(el("button", { class: "btn small ghost danger", onclick: () => deleteFromInbox(j) }, t("Aus Eingang löschen")),
        el("button", { class: "btn small ghost", onclick: () => ignoreInInbox(j) }, t("Ignorieren")));
    } else {
      tools.append(el("button", { class: "btn small ghost", onclick: () => removeBook(j) }, t("Aus Liste entfernen")));
    }
  }
  if (j.status !== "review") {
    tools.append(el("button", {
      class: "btn small ghost",
      onclick: () => { if (books.open.has(j.id)) books.open.delete(j.id); else books.open.add(j.id); renderBooks(); },
    }, isOpen ? t("Weniger") : t("Details")));
  }
  li.append(tools);
  if (isOpen) li.append(bookDetails(j));
  return li;
}

function bookDetails(j: AudiobookJob): HTMLDivElement {
  const box = el("div", { class: "book-details" });
  const facts: [string, string][] = [
    [t("Quelle"), j.source], [t("Dateien"), String(j.file_count ?? j.files?.length ?? 0)], [t("Laufzeit"), fmtDuration(j.duration)],
    [t("Suchbegriff"), j.hints?.query || "–"],
  ];
  if (j.converted_info?.bitrate) {
    const { bitrate, chapters: n = 0 } = j.converted_info;
    facts.push([t("Konvertierung"), plural(n, t("{bitrate}, 1 Kapitel", { bitrate }), t("{bitrate}, {n} Kapitel", { bitrate, n }))]);
  }
  box.append(el("dl", { class: "facts" }, facts.flatMap(([k, v]) => [el("dt", {}, k), el("dd", {}, v)])));
  if (j.status === "review" && j.duplicate) box.append(duplicateBox(j, j.duplicate));

  const count = j.candidate_count ?? j.candidates?.length ?? 0;
  if (j.status === "review" || (count && j.status !== "done")) {
    box.append(searchForm(j));
    const own = ownCoverUrl(j);
    if (own) {
      const box2 = el("input", { type: "checkbox" }) as HTMLInputElement;
      box2.checked = keepsCover(j);
      box2.addEventListener("change", () => books.keepCover.set(j.id, box2.checked));
      box.append(el("label", { class: "check keep-cover", title: t("Gilt für „Übernehmen“ und „Selbst eintragen“ – ohne Haken kommt das Cover vom Treffer") },
        box2, coverFor(own, ...jobCoverText(j), "thumb mini"), el("span", {}, t("Eigenes Cover behalten"))));
    }
    const hits = j.candidates || books.hits.get(hitsKey(j));
    if (!hits && count) box.append(laterHits(j));
    else if (hits?.length) {
      box.append(el("ul", { class: "cands" }, hits.map((c, i) => candidate(j, c, i === 0 && !j.alert))));
    } else {
      box.append(el("p", { class: "muted" }, t("Keine Treffer. Anders suchen, einen Link einfügen oder selbst eintragen.")));
    }
    box.append(el("div", { class: "row gap wrap" },
      el("button", { class: "btn small", onclick: () => manualBook(j) }, t("Selbst eintragen …"))));
  }
  if (j.status !== "review") {
    const pre = el("pre", { "data-log": j.id }, "…");
    const log = el("details", { class: "log" }, el("summary", {}, t("Protokoll")), pre);
    log.addEventListener("toggle", async () => {
      if (!log.open) return;
      try {
        const full = await api<AudiobookJob>("GET", `/api/audiobooks/${j.id}`);
        pre.textContent = (full.log || []).join("\n") || "–";
      } catch (e) { pre.textContent = errMsg(e); }
    });
    box.append(log);
  }
  return box;
}

/** A new search brings other hits: they are kept for this one only. */
function hitsKey(j: AudiobookJob): string { return `${j.id} ${j.candidate_count} ${j.hints?.query || ""}`; }

/** The hits of a job nobody has to decide about are not part of the list: fetched when its card is opened. */
function laterHits(j: AudiobookJob): HTMLElement {
  const note = el("p", { class: "muted" }, t("Lade …"));
  const load = async (): Promise<void> => {
    try {
      const full = await api<AudiobookJob>("GET", `/api/audiobooks/${encodeURIComponent(j.id)}`, undefined, { key: `hits-${j.id}` });
      books.hits.set(hitsKey(j), full.candidates || []);
      renderBooks();
    } catch (e) {
      if (e instanceof SupersededError) return;
      note.replaceChildren(t("Laden fehlgeschlagen: {error}", { error: errMsg(e) }), " ",
        el("button", { type: "button", class: "btn small", onclick: () => { void load(); } }, t("Erneut versuchen")));
    }
  };
  void load();
  return note;
}

const DUP_WHY: Record<string, string> = { asin: t("gleiche ASIN"), title: t("gleicher Autor und Titel"), series: t("gleiche Serie und Folge") };

/** Which version sounds better? Clearly more kbit/s (by a quarter or more) – otherwise they count as equal. */
function betterVersion(q: Duplicate["quality"]): "old" | "new" | null {
  if (!q?.old || !q?.new) return null;
  if (q.new.kbps >= q.old.kbps * 1.25) return "new";
  if (q.old.kbps >= q.new.kbps * 1.25) return "old";
  return null;
}

function qualityCard(label: string, q: Quality | null, best: boolean): HTMLElement {
  return el("div", { class: "dup-version" + (best ? " best" : "") },
    el("span", { class: "dup-label" }, label, best ? el("span", { class: "rtag ok" }, icon("check"), t("Besser")) : null),
    q ? el("b", {}, `${q.kbps} kbit/s`) : el("b", { class: "muted" }, "–"),
    q ? el("span", { class: "muted small" }, [fmtDuration(q.duration), fmtSize(q.size),
      plural(q.files, t("1 Datei"), t("{n} Dateien", { n: q.files }))].join(" · ")) : null);
}

function duplicateBox(j: AudiobookJob, d: Duplicate): HTMLDivElement {
  const better = betterVersion(d.quality);
  const fromLibrary = j.origin === "library";     // the gentle conversion of a book that is in the library twice
  const act = async (action: string, label: string): Promise<void> => {
    if (action === "discard" && fromLibrary
      && !(await confirmBox(t("„{path}“ bleibt. Das Doppel „{old}“ wird entfernt – wie unter „Alte Dateien danach“ eingestellt nach _ersetzt verschoben oder gelöscht.", { old: j.rel, path: d.path }),
        t("Doppel entfernen")))) return;
    if (action === "replace") {
      const worse = better === "old" ? " " + t("Achtung: Die neue Fassung klingt deutlich schlechter ({new} statt {old} kbit/s).",
        { new: d.quality?.new?.kbps ?? "?", old: d.quality?.old?.kbps ?? "?" }) : "";
      if (!(await confirmBox(t("Vorhandene Fassung „{path}“ durch die neue ersetzen? Sie wird nach _ersetzt im Eingang verschoben.", { path: d.path }) + worse,
        t("Ersetzen")))) return;
    }
    try { await api("POST", `/api/audiobooks/${j.id}/duplicate`, { action }); toast(label); pollBooks(true); }
    catch (e) { toast(errMsg(e), true); }
  };
  // the better version is the suggestion: keep the old one (discard the new) – or replace it
  const discard = el("button", { class: "btn small" + (better !== "new" ? " primary" : ""), onclick: () => act("discard", t("Verworfen")) },
    fromLibrary ? t("Neues nicht übernehmen") : better === "old" ? t("Vorhandene behalten") : t("Verwerfen"));
  const replace = el("button", { class: "btn small" + (better === "new" ? " primary" : ""), onclick: () => act("replace", t("Wird ersetzt")) },
    better === "new" ? t("Durch die bessere ersetzen") : t("Vorhandenes ersetzen"));
  const keep = el("button", { class: "btn small ghost", onclick: () => act("keep", t("Wird zusätzlich abgelegt")) }, t("Trotzdem zusätzlich ablegen"));
  // probably another work under the same short title: filing it as a book of its own is the suggestion
  const own = d.own_title ? el("button", { class: "btn small primary", onclick: () => act("keep_named", t("Wird als eigenes Hörbuch abgelegt")) },
    t("Als „{title}“ ablegen", { title: d.own_title })) : null;
  if (d.other_work) { discard.classList.remove("primary"); replace.classList.remove("primary"); if (!own) keep.classList.replace("ghost", "primary"); }
  // what exactly is in the library – so nobody replaces a book without knowing which one it is
  const existing: LibraryBook = { path: d.path, title: d.title, authors: d.authors || [], series: d.series ?? null,
    series_position: d.series_position ?? null, asin: d.asin, format: d.format, files: d.quality?.old?.files || 0, cover: !!d.cover };
  const narrators = d.narrators || [];
  const buttons = d.other_work ? [own || keep, discard, replace, own ? keep : null] : [...(better === "new" ? [replace, discard] : [discard, replace]), keep];
  return el("div", { class: "dup-box" },
    el("div", {}, el("b", {}, t("Schon in der Bibliothek:"), " "),
      el("span", { class: "muted" }, `${DUP_WHY[d.why] || t("ähnlich")}${d.format && d.format !== "m4b" ? ", " + t("dort als {format}", { format: d.format.toUpperCase() }) : ""}`)),
    el("div", { class: "dup-existing" },
      libraryCover(d.path, d.title || d.path, (d.authors || [])[0], (d.format || "").toUpperCase(), "", !!d.cover),
      el("div", { class: "dup-existing-main" },
        el("b", {}, d.title || d.path),
        el("span", { class: "muted small" }, [(d.authors || []).join(", "),
          narrators.length ? t("gelesen von {names}", { names: narrators.slice(0, 3).join(", ") }) : "",
          d.series ? `${d.series}${d.series_position ? " " + d.series_position : ""}` : ""].filter(Boolean).join(" · ")),
        el("code", {}, d.path),
        d.origin ? el("span", { class: "muted small" }, t("Abgelegt aus: {name}", { name: d.origin })) : null,
        el("button", { type: "button", class: "btn small ghost", onclick: () => showDetail(libraryAsBook(existing)) }, t("Ansehen")))),
    // the book came from the library itself: the second copy there is where the new M4B was made from
    fromLibrary ? el("div", { class: "muted small" }, t("Doppel in der Bibliothek:"), " ", el("code", {}, j.rel),
      " – " + t("daraus wurde die neue M4B umgewandelt")) : null,
    d.other_work ? el("div", { class: "dup-other" }, icon("alert"), t("Wahrscheinlich ein anderes Werk: {why}", { why: recorded(d.other_work) })) : null,
    d.quality ? el("div", { class: "dup-compare" },
      qualityCard(fromLibrary ? t("Vorhanden") : t("In der Bibliothek"), d.quality.old, better === "old"),
      qualityCard(fromLibrary ? t("Neu aus dem Doppel") : t("Neu"), d.quality.new, better === "new")) : null,
    el("div", { class: "row gap wrap" }, ...buttons),
    el("div", { class: "muted small" }, t("Falscher Treffer? Unten einen anderen wählen – dann wird erneut geprüft.")));
}

function searchForm(j: AudiobookJob): HTMLFormElement {
  const q = el("input", {
    type: "search", value: books.queries[j.id] ?? j.hints?.query ?? "", placeholder: t("Titel Autor, ASIN – oder Link (Audible, BookBeat, Thalia, Verlag)"),
    "aria-label": t("Bei Audible suchen oder Link einfügen"),
  });
  q.addEventListener("input", () => { books.queries[j.id] = q.value; });
  const region = el("select", { "aria-label": t("Audible-Shop") }, REGIONS.map((r) => el("option", { value: r }, r)));
  region.value = j.region || String(state.settings.ab_region || "de");
  const go = el("button", { class: "btn small", type: "submit" }, t("Suchen"));
  const form = el("form", { class: "search-row" }, q, region, go);
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    go.disabled = true;
    go.textContent = /^\s*(https?:\/\/|www\.)/i.test(q.value) ? t("Lade …") : t("Suche …");
    try {
      await api("POST", `/api/audiobooks/${j.id}/search`, { query: q.value, region: region.value });
      (document.activeElement as HTMLElement | null)?.blur();
      await pollBooks(true);
    } catch (err) { toast(errMsg(err), true); } finally { go.disabled = false; go.textContent = t("Suchen"); }
  });
  return form;
}

/** "Reihe behalten: X, Folge n" – for a book matched anew that was part of a series the hit does not name the same way. */
function seriesText(before: NonNullable<AudiobookJob["series_before"]>): string {
  return before.series_position
    ? t("Reihe behalten: {series}, Folge {n}", { series: before.series, n: before.series_position })
    : t("Reihe behalten: {series}", { series: before.series });
}
const seriesKey = (j: AudiobookJob, c: Book): string => `${j.id}:${c.id || c.asin}`;
function offersSeries(j: AudiobookJob, c: Book): boolean {
  const b = j.series_before;
  return !!b && (c.series !== b.series || String(c.series_position ?? "") !== String(b.series_position ?? ""));
}
/** Ticked unless the person chose otherwise, or the hit names a series of its own. */
function keepsSeries(j: AudiobookJob, c: Book): boolean { return books.keepSeries.get(seriesKey(j, c)) ?? !c.series; }

function seriesTick(j: AudiobookJob, c: Book): HTMLElement | null {
  if (!offersSeries(j, c)) return null;
  const tick = el("input", { type: "checkbox" }) as HTMLInputElement;
  tick.checked = keepsSeries(j, c);
  tick.addEventListener("change", () => books.keepSeries.set(seriesKey(j, c), tick.checked));
  return el("label", { class: "check keep-series" }, tick, el("span", {}, seriesText(j.series_before!)));
}

function candidate(j: AudiobookJob, c: Book, best = false): HTMLLIElement {
  const runtime = c.runtime_min ? c.runtime_min * 60 : 0;
  const diff = runtime && j.duration ? Math.abs(j.duration - runtime) / runtime : null;
  const score = Math.round((c.match?.score || 0) * 100);
  const narrators = c.narrators || [];
  // the main button only where nothing speaks against this hit
  const suggested = best && !c.mismatch && !inDoubt(j) && !j.hints?.request_conflict && (diff === null || diff <= RUNTIME_DOUBT);
  return el("li", { class: "cand" },
    coverFor(c.cover_url, c.title, (c.authors || [])[0]),
    el("div", { class: "cand-main" },
      el("div", { class: "cand-title" }, c.title, c.subtitle ? el("span", { class: "muted" }, " – " + c.subtitle) : null),
      el("div", { class: "cand-sub" }, [
        (c.authors || []).join(", "),
        narrators.length ? t("Sprecher: {names}", { names: narrators.slice(0, 3).join(", ") + (narrators.length > 3 ? " …" : "") }) : "",
      ].filter(Boolean).join(" · ")),
      c.mismatch ? el("div", { class: "cand-warn" }, icon("alert"), t("Passt vermutlich nicht: {why}", { why: c.mismatch })) : null,
      el("div", { class: "cand-meta" },
        langTag(c),
        c.request_id ? el("span", { class: "rtag req-pending", title: t("Dieses Hörbuch wurde angefragt – Übernehmen erfüllt die Anfrage") }, t("Anfrage von {name}", { name: c.request_user || "–" })) : null,
        c.series ? el("span", { class: "tag" }, `${c.series}${c.series_position ? " #" + c.series_position : ""}`) : null,
        c.format_type && c.format_type !== "unabridged" ? el("span", { class: "tag soft" }, c.format_type === "abridged" ? t("Gekürzt") : c.format_type) : null,
        runtime ? el("span", { class: diff === null ? "" : diff <= 0.03 ? "ok" : diff > 0.15 ? "err" : "" },
          `${fmtDuration(runtime)}${diff === null ? "" : diff <= 0.03 ? " ✓" : " " + t("(Dateien: {duration})", { duration: fmtDuration(j.duration) })}`) : null,
        c.release_date ? el("span", {}, c.release_date.slice(0, 4)) : null,
        c.publisher && c.publisher !== SOURCE_NAMES[c.source || "audible"] ? el("span", { class: "muted" }, c.publisher) : null,
        el("span", { class: "tag soft" }, SOURCE_NAMES[c.source || "audible"] || "Audible"),
        c.url ? el("a", { href: c.url, target: "_blank", rel: "noopener" }, c.asin || t("Seite")) : null,
      ),
      seriesTick(j, c),
    ),
    el("div", { class: "cand-side" },
      el("span", { class: "score " + (score >= 80 ? "hi" : score >= 60 ? "mid" : "lo"), style: `--p:${score}%`, title: t("Übereinstimmung mit den Dateien") }, score + " %"),
      el("div", { class: "row gap" },
        el("button", { class: "btn small ghost", title: t("Angaben vor dem Übernehmen ändern"), onclick: () => manualBook(j, c) }, t("Bearbeiten …")),
        el("button", { class: suggested ? "btn small primary" : "btn small accent", onclick: () => chooseBook(j, c) }, t("Übernehmen")))));
}

async function decideConflict(j: AudiobookJob, what: "wrong-release" | "keep"): Promise<void> {
  try {
    await api("POST", `/api/audiobooks/${encodeURIComponent(j.id)}/${what}`);
    toast(what === "keep" ? t("Behalten – die Anfrage sucht weiter") : t("Gelöscht – die Anfrage sucht weiter"));
    pollBooks(true);
  } catch (e) { toast(errMsg(e), true); }
}

async function chooseBook(j: AudiobookJob, c: Book, keep = false): Promise<void> {
  try {
    const cover = books.keepCover.has(j.id) ? { keep_cover: books.keepCover.get(j.id) } : {};
    const series = offersSeries(j, c) ? { keep_series: keepsSeries(j, c) } : {};
    await api("POST", `/api/audiobooks/${j.id}/choose`, { id: c.id || c.asin, asin: c.asin, region: c.region, keep, ...cover, ...series });
    follow(j.id, c.title);
    toast(t("„{title}“ wird abgelegt", { title: c.title }), "info");
    pollBooks(true);
  } catch (e) {
    if (!(e instanceof ApiError && e.status === 409)) { toast(errMsg(e), true); return; }
    // downloaded for a request, but it is another book: normally it goes and the request looks further
    if (await confirmBox(`${errMsg(e)} ${t("Download löschen und die Anfrage weitersuchen lassen?")}`, t("Löschen und weitersuchen"))) {
      try { await api("POST", `/api/audiobooks/${encodeURIComponent(j.id)}/wrong-release`); toast(t("Gelöscht – die Anfrage sucht weiter")); pollBooks(true); }
      catch (e2) { toast(errMsg(e2), true); }
    } else if (await confirmBox(t("Trotzdem als „{title}“ in die Bibliothek legen?", { title: c.title }), t("Trotzdem ablegen"))) {
      await chooseBook(j, c, true);
    }
  }
}

const MANUAL_FIELDS = ["title", "subtitle", "authors", "narrators", "series", "series_position", "release_date", "publisher", "genres", "description"] as const;

function fillManual(c: Book): void {
  const f = $<HTMLFormElement>("#manualForm");
  for (const k of MANUAL_FIELDS) {
    const v = c[k];
    field<HTMLInputElement | HTMLTextAreaElement>(f, k).value = Array.isArray(v) ? v.join(", ") : String(v ?? "");
  }
  $("#manualDialog").dataset.baseId = c.id || c.asin || "";
  const source = $("#manualSource");
  source.replaceChildren(
    ...(c.cover_url ? [coverFor(c.cover_url, c.title, (c.authors || [])[0])] : []),
    el("span", {}, t("Vorlage: {source}", { source: SOURCE_NAMES[c.source || "audible"] || "Audible" })
      + (c.runtime_min ? " · " + fmtDuration(c.runtime_min * 60) : "") + " – "
      + (c.asin ? t("ASIN und Kapitel kommen von dort, das Cover auch, wenn du das eigene nicht behältst. Alles hier Eingetragene gilt.")
        : t("Das Cover kommt von dort, wenn du das eigene nicht behältst. Alles hier Eingetragene gilt."))));
  source.hidden = false;
}

/** A book matched anew keeps its series in the form, unless the data there names one: the person sees it and may empty it. */
function prefillSeries(j: AudiobookJob): void {
  const f = $<HTMLFormElement>("#manualForm");
  const before = j.series_before;
  $("#manualDialog").dataset.series = before || field(f, "series").value ? "1" : "";
  if (!before || field(f, "series").value) return;
  field(f, "series").value = before.series;
  field(f, "series_position").value = before.series_position || "";
}

function manualBook(j: AudiobookJob, c: Book | null = null): void {
  const d = $<HTMLDialogElement>("#manualDialog");
  const f = $<HTMLFormElement>("#manualForm");
  f.reset();
  d.dataset.jobId = j.id;
  d.dataset.baseId = "";
  $("#manualSource").hidden = true;
  $("#manualError").hidden = true;
  $("#manualTitle").textContent = c ? t("Angaben bearbeiten") : t("Selbst eintragen");
  if (c) fillManual(c);
  else {
    field(f, "title").value = j.hints?.title || j.hints?.folder || j.name || "";
    field(f, "authors").value = j.hints?.author || "";
    field(f, "narrators").value = j.hints?.narrator || "";
  }
  prefillSeries(j);
  // the cover the files came with: kept (ticked) unless the title becomes another one altogether
  const own = ownCoverUrl(j);
  const keep = $<HTMLInputElement>("#manualKeepCover");
  $("#manualKeepRow").hidden = !own;
  $("#manualKeepThumb").replaceChildren(...(own ? [coverFor(own, ...jobCoverText(j), "thumb mini")] : []));
  const before = j.hints?.title || jobCoverText(j)[0];
  const title = field<HTMLInputElement>(f, "title");
  let touched = books.keepCover.has(j.id);
  const follow = (): void => { if (!touched) keep.checked = keepsCover(j) && !otherTitle(before, title.value); };
  follow();
  keep.onchange = () => { touched = true; };
  title.oninput = follow;
  d.dataset.keepShown = own ? "1" : "";
  d.showModal();
}

async function fetchLinkIntoManual(): Promise<void> {
  const d = $("#manualDialog");
  const input = $<HTMLInputElement>("#manualLink");
  const btn = $<HTMLButtonElement>("#manualLinkBtn");
  if (!input.value.trim()) { input.focus(); return; }
  btn.disabled = true;
  btn.textContent = t("Lade …");
  try {
    const res = await api<{ job: AudiobookJob; candidate: Book }>("POST", `/api/audiobooks/${d.dataset.jobId}/link`, { url: input.value });
    fillManual(res.candidate);
    prefillSeries(res.job);
    toast(t("Daten von {source} übernommen – bitte prüfen", { source: SOURCE_NAMES[res.candidate.source || "audible"] || "Audible" }));
    pollBooks(true);
  } catch (e) { toast(errMsg(e), true); } finally { btn.disabled = false; btn.textContent = t("Daten holen"); }
}

/** Save the own data. The dialog stays open with everything typed when the server refuses; its error is shown in it. */
async function saveManual(): Promise<void> {
  const d = $<HTMLDialogElement>("#manualDialog");
  const note = $("#manualError");
  const btn = $<HTMLButtonElement>("#manualForm button[value=save]");
  const data: Record<string, FormDataEntryValue> = Object.fromEntries(new FormData($<HTMLFormElement>("#manualForm")).entries());
  delete data.link;
  data.base_id = d.dataset.baseId || "";
  const body: Record<string, unknown> = { ...data };
  if (d.dataset.series && !String(data.series || "").trim()) body.series = null;   // shown and emptied: it belongs to none
  if (d.dataset.keepShown) body.keep_cover = $<HTMLInputElement>("#manualKeepCover").checked;
  note.hidden = true;
  btn.disabled = true;
  try {
    await api("POST", `/api/audiobooks/${d.dataset.jobId}/manual`, body);
    d.close();
    follow(d.dataset.jobId, String(data.title || ""));
    toast(t("Wird mit deinen Angaben abgelegt"), "info");
    pollBooks(true);
  } catch (e) {
    note.textContent = errMsg(e);
    note.hidden = false;
    toast(errMsg(e), true);
  } finally { btn.disabled = false; }
}

async function reopenBook(j: AudiobookJob): Promise<void> {
  if (!(await confirmBox(t("Hörbuch aus der Bibliothek zurückholen und neu zuordnen? Es wartet dann unter „Zu prüfen“. Brichst du ab, liegt es wieder an seinem Platz."), t("Korrigieren")))) return;
  try {
    await api("POST", `/api/audiobooks/${j.id}/reopen`);
    books.filter = "review"; store.set("bookFilter", "review");
    pollBooks(true);
  } catch (e) { toast(errMsg(e), true); }
}

function wrongEditionButton(j: AudiobookJob): HTMLElement {
  return el("button", {
    class: "btn small ghost", title: t("Eine andere Aufnahme als gewünscht (anderer Sprecher, Lesung statt Hörspiel …): neu zuordnen, die Anfrage sucht weiter"),
    onclick: () => wrongEdition(j),
  }, t("Falsche Fassung"));
}

async function wrongEdition(j: AudiobookJob): Promise<void> {
  if (!(await confirmBox(t("„{name}“ ist eine andere Fassung als gewünscht? Das Hörbuch kommt zurück unter „Zu prüfen“ und wird dort richtig zugeordnet. Gehört es zu einer Anfrage, wird dieses Release gesperrt und die Anfrage sucht weiter.", { name: j.match?.title || j.name }), t("Falsche Fassung")))) return;
  try {
    await api("POST", `/api/audiobooks/${j.id}/wrong-edition`);
    books.filter = "review"; store.set("bookFilter", "review");
    pollBooks(true);
  } catch (e) { toast(errMsg(e), true); }
}

/** Look again for releases of a book that is there: a better one (or the one picked by hand) replaces it. */
async function upgradeLibraryBook(b: LibraryBook): Promise<void> {
  if (!(await confirmBox(t("Für „{title}“ erneut nach Releases suchen? Automatisch wird nur ein klar besseres Release geladen (besseres Format oder deutlich mehr Bitrate); unter „Anfragen“ kannst du auch selbst eins wählen. Das neue ersetzt dann dieses Hörbuch, die alte Datei wird archiviert.", { title: b.title || b.path }), t("Suchen")))) return;
  try {
    await api("POST", "/api/library/upgrade", { path: b.path });
    toast(t("Sucht nach einem besseren Release – zu sehen unter „Anfragen“"));
    loadRequests();
  } catch (e) { toast(errMsg(e), true); }
}

/** The tidy-up tasks as tiles: a number and a word each; a tap shows only those books (a second tap: all again). */
const TILES: { key: string; label: () => string; hint: () => string }[] = [
  { key: "chapters", label: () => t("Kapitel"), hint: () => t("Kapitelnamen wiederholen den Titel, sagen nichts oder fehlen") },
  { key: "details", label: () => t("Angaben"), hint: () => t("Was Hörwerk nicht selbst ergänzen konnte: Cover, Jahr oder Sprecher fehlen") },
  { key: "match", label: () => t("Zuordnung"), hint: () => t("Was Hörwerk nicht sicher zuordnen konnte (keine Audible-Verknüpfung) oder eine andere Fassung (Laufzeit weicht ab)") },
  { key: "lowrated", label: () => t("Schlecht bewertet"), hint: () => t("Audible-Bewertung unter 3,4 bei mindestens 20 Stimmen") },
  { key: "duplicates", label: () => t("Doppelt"), hint: () => t("Bücher, die mehrfach in der Bibliothek liegen: gleiche ASIN, gleicher Autor und Titel oder gleiche Serie und Folge (eine andere Lesung zählt nicht)") },
  { key: "folders", label: () => t("Ordner"), hint: () => t("Bücher, deren Ordner falsch heißt oder am falschen Platz liegt – erst eine Vorschau, verschoben wird nur, was du bestätigst") },
];

/** The check and Audible's data run by themselves in the background; this only shows how far they are. */
async function loadCheck(): Promise<void> {
  try {
    const renaming = !!books.check?.chapters?.running;
    const enriching = !!books.check?.enrich?.running;
    const moving = !!books.check?.folders?.running;
    books.check = await api<LibraryCheck>("GET", "/api/library/check", undefined, { key: "libcheck" });
    const ch = books.check.chapters;
    if (renaming && ch && !ch.running) {
      toast(plural(ch.changed, t("1 Kapitelname umbenannt"), t("{n} Kapitelnamen umbenannt", { n: ch.changed })));
      if (ch.failed) toast(plural(ch.failed, t("1 Hörbuch ließ sich nicht umbenennen – Details im Protokoll"), t("{n} Hörbücher ließen sich nicht umbenennen – Details im Protokoll", { n: ch.failed })), true);
    }
    const en = books.check.enrich;
    if (enriching && en && !en.running) {
      toast(plural(en.changed, t("1 Angabe ergänzt"), t("{n} Angaben ergänzt", { n: en.changed })));
      if (en.failed) toast(plural(en.failed, t("1 Hörbuch ließ sich nicht ergänzen – Details im Protokoll"), t("{n} Hörbücher ließen sich nicht ergänzen – Details im Protokoll", { n: en.failed })), true);
    }
    const run = books.check.folders;
    if (run?.running && $<HTMLDialogElement>("#foldersDialog").dataset.run) showFolderRun(run);
    if (moving && run && !run.running) folderRunEnded(run);
    books.ratings = await api<LibraryRatings>("GET", "/api/library/ratings", undefined, { key: "libratings" });
    renderTiles();
    clearTimeout(books.checkTimer);
    const going = (): boolean => !!books.check?.running || !!books.ratings?.running || !!books.check?.autofix.running
      || !!books.check?.chapters?.running || !!books.check?.enrich?.running || !!books.check?.folders?.running;
    if (going()) {
      const movingNow = !!books.check?.folders?.running;
      books.checkTimer = setTimeout(async () => {
        await loadCheck();
        // the numbers (and the books) change as it goes – but moving reloads the list once, at its end
        if (!movingNow) loadLibraryBooks();
      }, movingNow ? 1500 : books.check?.autofix.running ? 8000 : 4000);
    }
    libraryLoaded("check");
  } catch (e) { libraryMissed("check", e); }       // tried again by itself – a run of moves is followed to its end that way, too
}

function renderTiles(): void {
  const box = document.getElementById("libTiles");
  const c = books.check;
  if (!box || !c) return;
  const busy = c.running || !!books.ratings?.running || c.autofix.running || !!c.chapters?.running || !!c.enrich?.running
    || !!c.folders?.running;
  const status = c.folders?.running ? t("Verschiebt Ordner {done}/{total}", { done: c.folders.done, total: c.folders.total })
    : c.chapters?.running ? t("Benennt Kapitel um {done}/{total}", { done: c.chapters.done, total: c.chapters.total })
    : c.enrich?.running ? t("Ergänzt {done}/{total}", { done: c.enrich.done, total: c.enrich.total })
    : c.running ? t("Prüft {done}/{total}", { done: c.done, total: c.total })
    : c.autofix.running ? t("Ordnet zu {done}/{total}", { done: c.autofix.done, total: c.autofix.total })
    : books.ratings?.running ? t("Audible {done}/{total}", { done: books.ratings.done, total: books.ratings.total }) : "";
  // one button: look at everything again (check and Audible's data); while it runs it stops
  const again = el("button", { type: "button", class: "icon-btn", "aria-label": busy ? t("Anhalten") : t("Neu prüfen"),
    title: busy ? t("Anhalten") : t("Alles neu prüfen und Audible-Daten aktualisieren"), onclick: async () => {
    try {
      const on = !busy;
      books.check = await api<LibraryCheck>("POST", "/api/library/check", { on });
      books.ratings = await api<LibraryRatings>("POST", "/api/library/ratings", { on });
      if (on) toast(t("Läuft im Hintergrund – ein Buch nach dem anderen"), "info");
      loadCheck();
    } catch (e) { toast(errMsg(e), true); }
  } }, icon(busy ? "x" : "refresh"));
  const tiles = TILES.map((tile) => {
    const n = c.tiles.find((x) => x.key === tile.key)?.count ?? 0;
    const on = books.libIssue === tile.key;
    // a task shows only while it has books (or while it is the open filter): a tidy library shows none
    if (!n && !on) return null;
    return el("button", { type: "button", class: "tile" + (on ? " on" : "") + (n ? "" : " none"), "aria-pressed": String(on), title: tile.hint(),
      onclick: () => {
        books.libIssue = on ? "" : tile.key;
        // a selection belongs to the list it was made in: another tile starts empty (no 119 out of 111)
        books.libPicked.clear();
        updateLibBar();
        // badly rated: the worst first
        if (!on && tile.key === "lowrated") { books.libSort = "rating"; store.set("librarySort", books.libSort); books.drawSort?.(); }
        books.libShown = 100;
        renderTiles();
        loadLibraryBooks();
      } }, el("b", { class: "n" }, String(n)), el("span", { class: "l" }, tile.label()));
  });
  // "Zuordnung" / "Angaben" open: all of them in one guided round. What is sure the background round has written
  // already (without asking), so what is left here wants a decision: take the proposal, match by hand or leave it.
  const openTile = c.tiles.find((x) => x.key === books.libIssue);
  const isMatch = books.libIssue === "match";
  const guided = (isMatch || books.libIssue === "details") && openTile && openTile.count > 0
    ? el("div", { class: "tiles-guided" },
      el("button", { type: "button", class: "btn small primary", onclick: () => { void enrichAllShown(); } }, icon("check"),
        isMatch
          ? plural(openTile.count, t("Das Buch zuordnen …"), t("Alle {n} zuordnen …", { n: openTile.count }))
          : plural(openTile.count, t("Das Buch ergänzen …"), t("Alle {n} ergänzen …", { n: openTile.count }))),
      el("span", { class: "muted small" }, t("Was sicher ist, trägt Hörwerk von selbst ein. Hier bleibt, wo es unsicher ist: Vorschlag übernehmen, selbst zuordnen oder so belassen.")))
    : null;
  // "Doppelt" open: Hörwerk's suggestion in one go – tick the weaker copies (deleting stays a click of its own)
  // and clear the second files and leftovers out of the folders
  const dupGuide = books.libIssue === "duplicates" && (books.libSpares.length || books.libCleanup.length)
    ? el("div", { class: "tiles-guided" },
      books.libSpares.length ? el("button", { type: "button", class: "btn small primary", onclick: () => {
        books.libPicked = new Set(books.libSpares);
        for (const cb of document.querySelectorAll<HTMLInputElement>("#libRows .lib-check input")) {
          const row = cb.closest(".lib-row");
          const path = row?.querySelector(".lib-path")?.textContent || "";
          cb.checked = books.libPicked.has(path);
        }
        updateLibBar();
      } }, icon("check"), plural(books.libSpares.length, t("Vorschlag auswählen (1 Kopie)"), t("Vorschlag auswählen ({n} Kopien)", { n: books.libSpares.length }))) : null,
      books.libCleanup.length ? el("button", { type: "button", class: "btn small", onclick: () => { void tidyFolders(books.libCleanup); } }, icon("x"),
        plural(books.libCleanup.length, t("Doppelte Dateien & Reste entfernen (1)"), t("Doppelte Dateien & Reste entfernen ({n})", { n: books.libCleanup.length }))) : null,
      el("span", { class: "muted small" }, t("Von zwei Fassungen bleibt die vollständigere: M4B, mit Audible-Verknüpfung, mit Cover, in besserem Zustand, die neuere. Doppelte Dateien und Reste von Programmen (.tmp, .part, accessTest) können aus dem Ordner – das Hörbuch bleibt.")))
    : null;
  const folderGuide = books.libIssue === "folders" && (c.folders?.running || (openTile && openTile.count > 0))
    ? el("div", { class: "tiles-guided" },
      el("button", { type: "button", class: "btn small primary", onclick: () => { void previewFolders(); } }, icon("check"),
        c.folders?.running ? t("Fortschritt ansehen …") : t("Vorschau ansehen …")),
      el("span", { class: "muted small" }, t("Nichts wird von selbst verschoben: Erst siehst du, wo jedes Buch liegt und wohin es käme.")))
    : null;
  // nothing to tidy up and nothing running: no box at all
  const shown = tiles.filter((x) => x !== null);
  box.hidden = !shown.length && !busy;
  box.replaceChildren(
    el("div", { class: "tiles-head" }, el("span", { class: "tiles-title" }, t("Zum Aufräumen")),
      el("span", { class: "muted small" }, status), again),
    shown.length ? el("div", { class: "tiles" }, shown) : "", guided || dupGuide || folderGuide || "");
}

/** The bar over the library: how many books are ticked, and the way to the chapter preview. */
function updateLibBar(): void {
  const bar = document.getElementById("libBar");
  if (!bar) return;
  const n = books.libPicked.size;
  const items = (): { path: string; title: string }[] => [...books.libPicked].map((path) => ({ path, title: path.split("/").pop() || path }));
  const tick = (on: boolean): void => {
    for (const cb of document.querySelectorAll<HTMLInputElement>("#libRows .lib-check input")) cb.checked = on;
  };
  // everything that matches the search and the filter – not only the books loaded so far
  const all = el("button", { type: "button", class: "btn small ghost", onclick: async () => {
    try {
      const res = await api<{ paths: string[] }>("GET", libraryUrl({ ids: true }));
      for (const p of res.paths) books.libPicked.add(p);
      tick(true);
      updateLibBar();
    } catch (e) { toast(errMsg(e), true); }
  } }, icon("check"), plural(books.libMatch, t("Das Buch auswählen"), t("Alle {n} auswählen", { n: books.libMatch })));
  // nothing ticked: the bar (with "Alle") only while a task is open – a tidy library shows no bar
  bar.hidden = !n && (!books.libMatch || !books.libIssue);
  if (!n) { bar.replaceChildren(all); return; }
  // the open task decides which actions make sense – and the one it is about comes first, as the primary button
  // (chapters: only chapters; details: only completing; match: only matching; duplicates: only deleting)
  const k = books.libIssue;
  const has = (...tasks: string[]): boolean => !k || tasks.includes(k);
  const kapitel = has("chapters") ? el("button", { type: "button", class: "btn small" + (k ? " primary" : ""), title: t("Kapitelnamen neu benennen – erst eine Vorschau"), onclick: () => previewChapters(items()) },
    icon("chapters"), t("Kapitel")) : null;
  const ergaenzen = has("details") ? el("button", { type: "button", class: "btn small" + (k ? " primary" : ""), title: t("Fehlendes (Jahr, Sprecher, Cover …) ergänzen, wo die Fassung sicher ist"),
    onclick: () => previewEnrich(items()) }, icon("check"), t("Ergänzen")) : null;
  const zuordnen = has("match", "lowrated") ? el("button", { type: "button", class: "btn small" + (k ? " primary" : ""), title: t("Die ausgewählten Hörbücher neu erkennen lassen – sie warten danach unter „Zu prüfen“ nacheinander auf deine Wahl"),
    onclick: () => { void correctSelected(); } }, icon("pencil"), t("Neu zuordnen")) : null;
  const passt = has("chapters", "details", "match", "lowrated", "folders") ? el("button", { type: "button", class: "btn small", title: t("Die Bücher sind so richtig (eigene Aufnahmen, Mitschnitte, Bücher ohne Hörbuch im Handel): Hörwerk schlägt dafür nichts mehr vor und lässt sie in Ruhe"),
    onclick: () => { void settleBooks([...books.libPicked], false, k); } }, icon("check"), t("Passt so")) : null;
  const ordner = k === "folders" ? el("button", { type: "button", class: "btn small primary", title: t("Alten und neuen Ort ansehen und dann verschieben"),
    onclick: () => { void previewFolders([...books.libPicked]); } }, icon("check"), t("Vorschau")) : null;
  // (nearly) the whole library ticked: no delete button – that is a click nobody means
  const loeschen = !has("duplicates", "lowrated") ? null
    : nearlyAll(n) ? el("span", { class: "muted small", title: t("Mehr als 80 % der Bibliothek ausgewählt – Löschen geht nur für kleinere Auswahlen") }, t("Löschen gesperrt"))
      : el("button", { type: "button", class: "btn small danger" + (k === "duplicates" ? " primary" : " ghost"), title: t("Ausgewählte Hörbücher löschen"), onclick: () => deleteSelected() },
        icon("x"), t("Löschen"));
  bar.replaceChildren(
    el("span", { class: "sel-n" }, String(n)),
    ...(k === "duplicates" ? [loeschen] : [ordner, kapitel, ergaenzen, zuordnen, passt, loeschen]).filter((x): x is HTMLElement => !!x),
    ...(n < books.libMatch ? [all] : []),
    el("button", { type: "button", class: "btn small ghost", title: t("Auswahl aufheben"), "aria-label": t("Auswahl aufheben"),
      onclick: () => { books.libPicked.clear(); tick(false); updateLibBar(); } }, icon("x")));
}

/** The books of the library as the list asks for them (search, filter, order) – `ids` only the paths of all of them. */
function libraryUrl(o: { ids?: boolean } = {}): string {
  const q = `q=${encodeURIComponent(books.libQuery)}&sort=${books.libSort}&issue=${encodeURIComponent(books.libIssue)}`;
  return o.ids ? `/api/library/books?${q}&ids=1` : `/api/library/books?${q}&limit=${books.libShown}`;
}

/** More than 20 books and more than 80 % of the library: too close to "everything" to offer deleting (a small
 *  library can still be emptied on purpose). */
function nearlyAll(n: number): boolean {
  return n > 20 && books.libTotal !== null && n >= books.libTotal * 0.8;
}

/** "Passt so": these books are right as they are – no match, no missing details are suggested any more, and the
 *  automatic matching leaves them alone (also when their files change). Said under a task it is about that task only
 *  ("chapters": the names of the chapters, "folders": where the folder is). `undo` takes the decision back. */
async function settleBooks(paths: string[], undo: boolean, task = ""): Promise<void> {
  if (!paths.length) return;
  const question = task === "chapters"
    ? t("Die Kapitelnamen von {n} Hörbüchern so lassen? Sie stehen dann nicht mehr unter „Kapitel“, auch nach einem Update.", { n: paths.length })
    : task === "folders" ? t("Die Ordner von {n} Hörbüchern so lassen? Sie stehen dann nicht mehr unter „Ordner“.", { n: paths.length })
    : t("{n} Hörbücher so belassen? Hörwerk schlägt dafür keine Zuordnung und keine Ergänzung mehr vor und ändert sie nicht von selbst.", { n: paths.length });
  if (!undo && paths.length > 1 && !(await confirmBox(question, t("Passt so")))) return;
  try {
    const res = await api<{ changed: number }>("POST", "/api/library/settle", { paths, undo, ...(task ? { task } : {}) });
    toast(undo ? t("Wird wieder geprüft") : plural(res.changed, t("1 Hörbuch bleibt, wie es ist"), t("{n} Hörbücher bleiben, wie sie sind", { n: res.changed })));
    books.libPicked.clear();
    updateLibBar();
    loadLibraryBooks();
    loadCheck();
  } catch (e) { toast(errMsg(e), true); }
}

/** Several books back for a correction in one go: each is recognised again and waits under "Zu prüfen". */
interface BatchFail { path: string; error: string }

/** Name the books a batch could not take (gone from the disk, no single book): they stay ticked. Returns their paths. */
function reportBatchFailed(failed: BatchFail[] | undefined): Set<string> {
  const list = failed ?? [];
  if (list.length) {
    const named = list.slice(0, 3).map((f) => `${f.path.split("/").pop() || f.path}: ${f.error}`).join(" · ");
    toast(named + (list.length > 3 ? " …" : ""), true);
  }
  return new Set(list.map((f) => f.path));
}

async function correctSelected(): Promise<void> {
  const paths = [...books.libPicked];
  if (!paths.length) return;
  const question = plural(paths.length,
    t("1 Hörbuch neu zuordnen? Es wird neu erkannt und wartet unter „Zu prüfen“ auf deine Wahl. Die alte Ablage bleibt, bis das korrigierte Hörbuch abgelegt ist."),
    t("{n} Hörbücher neu zuordnen? Was sicher erkannt wird, wird gleich übernommen (ist es schon richtig, bleibt alles, wie es ist), der Rest wartet unter „Zu prüfen“ auf deine Wahl. Eigene Cover bleiben.", { n: paths.length }));
  if (!(await confirmBox(question, t("Korrigieren")))) return;
  // one call: the server queues them all, the page may close right after
  let done = 0;
  let bad = new Set<string>();
  try {
    if (paths.length === 1) {
      await api("POST", "/api/library/correct", { path: paths[0] });
      done = 1;
    } else {
      const res = await api<{ count: number; failed: BatchFail[] }>("POST", "/api/library/correct", { paths });
      done = res.count;
      bad = reportBatchFailed(res.failed);
    }
    // what could not be queued stays ticked
    for (const p of paths) if (!bad.has(p)) books.libPicked.delete(p);
  } catch (e) { toast(errMsg(e), true); }
  if (done) toast(plural(done, t("1 Hörbuch wird neu erkannt"), t("{n} Hörbücher werden neu erkannt", { n: done })), bad.size ? true : "info");
  updateLibBar();
  if (done) {
    books.filter = "review"; store.set("bookFilter", "review");
    pollBooks(true);
  }
}

/** Delete the ticked books (moved to `_ersetzt` or deleted, as set for replaced originals) – after asking once. */
async function deleteSelected(): Promise<void> {
  const paths = [...books.libPicked];
  if (!paths.length || nearlyAll(paths.length)) return;
  const question = plural(paths.length,
    t("1 Hörbuch aus der Bibliothek löschen? Je nach Einstellung landet es unter _ersetzt im Eingang oder wird gelöscht."),
    t("{n} Hörbücher aus der Bibliothek löschen? Je nach Einstellung landen sie unter _ersetzt im Eingang oder werden gelöscht.", { n: paths.length }));
  // more than ten: a word has to be typed – one click must never empty a shelf
  const sure = paths.length > 10 ? await confirmTyped(question, t("Löschen")) : await confirmBox(question, t("Löschen"));
  if (!sure) return;
  try {
    const res = await api<{ deleted: number; gone?: number; failed: { path: string; error: string }[] }>("POST", "/api/library/delete", { paths });
    toast(res.deleted || !res.gone ? plural(res.deleted, t("1 Hörbuch gelöscht"), t("{n} Hörbücher gelöscht", { n: res.deleted })) : t("Schon nicht mehr da – die Liste ist aktualisiert"), res.failed.length ? true : undefined);
    if (res.failed.length) toast(`${res.failed[0].path}: ${res.failed[0].error}`, true);
    books.libPicked.clear();
    updateLibBar();
    loadLibraryBooks();
    loadCheck();
  } catch (e) { toast(errMsg(e), true); }
}

interface FolderMove { path: string; target: string; title: string; reasons: string[]; conflict: { code: string; other: string } | null }

/** Books moving (or the last run of it): the server moves them one after the other, also with the page closed. */
interface FolderRun { running: boolean; done: number; total: number; moved: number; failed: number; errors: { path: string; error: string }[] }

/** How a run of moves is shown: in the open dialog while it goes, the result when it ends. */
function showFolderRun(run: FolderRun): void {
  const d = $<HTMLDialogElement>("#foldersDialog");
  d.dataset.run = "1";
  $("#foldersProblems").replaceChildren();
  $<HTMLButtonElement>("#foldersApply").hidden = true;
  $("#foldersCancel").textContent = t("Schließen");
  const bar = el("progress", { max: run.total, value: run.done, "aria-label": t("Verschieben") });
  $("#foldersBody").replaceChildren(el("li", { class: "folder-run", role: "status" },
    el("b", {}, t("{done} von {total} verschoben", { done: run.done, total: run.total })), bar,
    el("p", { class: "muted small" }, t("Du kannst das Fenster schließen: Es geht im Hintergrund weiter."))));
}

/** A run of moves ended: say what came of it, once, and load list and tiles again. */
function folderRunEnded(run: FolderRun): void {
  const d = $<HTMLDialogElement>("#foldersDialog");
  if (run.moved) toast(plural(run.moved, t("1 Buch verschoben"), t("{n} Bücher verschoben", { n: run.moved })));
  const problems = run.errors.map((f) => `${f.path}: ${f.error}`);
  if (d.open && d.dataset.run) {
    if (problems.length) void previewFolders([], problems);
    else d.close();
  } else if (run.failed) {
    toast(plural(run.failed, t("1 Buch ließ sich nicht verschieben – Details im Protokoll"), t("{n} Bücher ließen sich nicht verschieben – Details im Protokoll", { n: run.failed })), true);
  }
  loadLibraryBooks();
}

/** A sentence that names a folder: the folder stands as its own element (it is what somebody called it, not text of the app). */
function withPath(text: string, path: string): (string | Node)[] {
  const at = path ? text.indexOf(path) : -1;
  return at < 0 ? [text] : [text.slice(0, at), el("span", { class: "user-text" }, path), text.slice(at + path.length)];
}

function folderConflict(c: { code: string; other: string }): string {
  if (c.code === "exists") return t("Am Ziel liegt schon etwas: {path}", { path: c.other });
  if (c.code === "same") return t("Ein anderes Buch soll an dieselbe Stelle: {path}", { path: c.other });
  if (c.code === "nested") return t("Im Ordner liegt noch ein anderes Buch: {path}", { path: c.other });
  if (c.code === "inside") return t("Das Ziel liegt im Ordner selbst");
  if (c.code === "swapped") return t("In den Angaben sind Autor und Titel vertauscht – erst neu zuordnen");
  return t("Der Ordner ist eine Verknüpfung");
}

/** The preview of the task "Ordner": old and new place of every book (or of the chosen ones), what cannot move first;
 *  what is ticked moves when the button is pressed, and only there. While books move, how far that is instead. */
async function previewFolders(only: string[] = [], problems: string[] = []): Promise<void> {
  const d = $<HTMLDialogElement>("#foldersDialog");
  const list = $("#foldersBody");
  const go = $<HTMLButtonElement>("#foldersApply");
  let shown: FolderMove[] = [];
  const boxes = (): HTMLInputElement[] => [...list.querySelectorAll<HTMLInputElement>(".folder-move input:not(:disabled)")];
  const picked = (): FolderMove[] => shown.filter((m) => boxes().some((b) => b.checked && b.value === m.path));
  const count = (): void => {
    const n = picked().length;
    go.disabled = !n;
    go.textContent = n ? plural(n, t("1 Buch verschieben"), t("{n} Bücher verschieben", { n })) : t("Verschieben");
    const all = list.querySelector<HTMLInputElement>(".folder-all input");
    if (all) { all.checked = n === boxes().length; all.indeterminate = n > 0 && n < boxes().length; }
  };
  delete d.dataset.run;
  go.hidden = false;
  go.disabled = true;
  go.textContent = t("Verschieben");
  $("#foldersCancel").textContent = t("Abbrechen");
  $("#foldersProblems").replaceChildren(...problems.map((p) => el("p", { class: "err" }, p)));
  list.replaceChildren();
  if (!d.open) d.showModal();
  go.onclick = async () => {
    const moves = picked().map((m) => ({ path: m.path, target: m.target }));
    if (!moves.length) return;
    go.disabled = true;                              // a second click moves nothing twice
    try {
      const res = await api<{ moved: { path: string }[]; failed: { path: string; error: string }[]; running: boolean; done: number; total: number }>("POST", "/api/library/folders", { moves });
      books.libPicked.clear();
      updateLibBar();
      if (res.running) {
        // it takes longer: the tiles and this window show how far it is, one reload at the end (see loadCheck)
        const run: FolderRun = { running: true, done: res.done, total: res.total, moved: res.moved.length, failed: res.failed.length, errors: res.failed };
        if (books.check) books.check.folders = run;
        showFolderRun(run);
        renderTiles();
        loadCheck();
        return;
      }
      if (res.moved.length) toast(plural(res.moved.length, t("1 Buch verschoben"), t("{n} Bücher verschoben", { n: res.moved.length })));
      loadLibraryBooks();
      loadCheck();
      if (res.failed.length) await previewFolders(only, res.failed.map((f) => `${f.path}: ${f.error}`));
      else d.close();
    } catch (e) { toast(errMsg(e), true); count(); }
  };
  const row = (m: FolderMove): HTMLLIElement => {
    const box = el("input", { type: "checkbox", value: m.path });
    box.checked = !m.conflict;
    box.disabled = !!m.conflict;
    box.addEventListener("change", count);
    const why = m.reasons.map((r) => findingText("folder_" + r)).filter(Boolean).join(" · ");
    return el("li", { class: "folder-move" + (m.conflict ? " blocked" : "") },
      el("label", { class: "check" }, box, el("b", {}, m.title || m.path)),
      el("dl", {}, el("dt", {}, t("Jetzt")), el("dd", { class: "user-text" }, m.path),
        m.target ? [el("dt", {}, t("Neu")), el("dd", { class: "user-text" }, m.target)] : null),
      el("p", { class: "muted small" }, why),
      m.conflict ? el("p", { class: "err small" }, ...withPath(folderConflict(m.conflict), m.conflict.other)) : null,
      m.conflict?.code === "swapped" ? el("button", { type: "button", class: "btn small", onclick: () => {
        d.close();
        void correctLibraryBook({ path: m.path, title: m.title } as LibraryBook);
      } }, icon("pencil"), t("Neu zuordnen")) : null);
  };
  await loadList(list, async () => {
    const res = await api<{ items: FolderMove[]; run?: FolderRun }>("GET", "/api/library/folders", undefined, { key: "folders" });
    if (res.run) {
      showFolderRun(res.run);
      if (books.check) books.check.folders = res.run;
      loadCheck();
      return;
    }
    shown = only.length ? res.items.filter((m) => only.includes(m.path)) : res.items;
    const blocked = shown.filter((m) => m.conflict);
    const free = shown.filter((m) => !m.conflict);
    const all = el("input", { type: "checkbox" });
    all.addEventListener("change", () => { for (const b of boxes()) b.checked = all.checked; count(); });
    list.replaceChildren(...[
      blocked.length ? el("li", { class: "folder-note muted small" }, t("Diese Bücher bleiben vorerst, wo sie sind – bei jedem steht, warum. Ist das behoben, lassen sie sich verschieben. Mit „Passt so“ in der Liste bleiben sie für immer, wo sie sind.")) : null,
      ...blocked.map(row),
      free.length > 1 ? el("li", { class: "folder-all" }, el("label", { class: "check" }, all, el("span", {}, t("Alle {n} auswählen", { n: free.length })))) : null,
      ...free.map(row),
    ].filter((x): x is HTMLLIElement => !!x));
    if (!shown.length) list.replaceChildren(el("li", { class: "empty" }, t("Hier gibt es nichts mehr aufzuräumen.")));
    count();
  }, { count: 3 });
}

/** Out of books' folders: second copies of a file and what tools left behind (to _ersetzt or the trash, as set). */
async function tidyFolders(paths: string[], title = ""): Promise<void> {
  if (!paths.length) return;
  // the files by name: it must be plain that only these go, never the audiobook
  const names = paths.map((p) => title ? p.split("/").pop() || p : p);
  const shown = names.slice(0, 8).map((n) => `• ${n}`).join("\n") + (names.length > 8 ? "\n" + t("… und {n} weitere", { n: names.length - 8 }) : "");
  const head = title
    ? plural(paths.length, t("Nur diese Datei aus „{title}“ entfernen:", { title }), t("Nur diese {n} Dateien aus „{title}“ entfernen:", { n: paths.length, title }))
    : plural(paths.length, t("Nur diese Datei entfernen:"), t("Nur diese {n} Dateien entfernen:", { n: paths.length }));
  const question = `${head}\n${shown}\n\n${t("Das Hörbuch selbst bleibt, wie es ist – es sind nur doppelte Dateien und Reste von Programmen. Je nach Einstellung kommen sie nach _ersetzt im Eingang oder in den Papierkorb.")}`;
  if (!(await confirmBox(question, plural(paths.length, t("1 Datei entfernen"), t("{n} Dateien entfernen", { n: paths.length }))))) return;
  try {
    const res = await api<{ deleted: number; gone?: number; failed: { path: string; error: string }[] }>("POST", "/api/library/delete", { paths });
    toast(res.deleted || !res.gone ? plural(res.deleted, t("1 Datei entfernt"), t("{n} Dateien entfernt", { n: res.deleted })) : t("Schon nicht mehr da – die Liste ist aktualisiert"), res.failed.length ? true : undefined);
    if (res.failed.length) toast(`${res.failed[0].path}: ${res.failed[0].error}`, true);
    loadLibraryBooks();
    loadCheck();
  } catch (e) { toast(errMsg(e), true); }
}

/** Choose a picture for a book that has none (or a wrong one): it becomes the cover in its folder and inside the M4B. */
function pickCover(b: LibraryBook): void {
  const input = el("input", { type: "file", accept: "image/jpeg,image/png", hidden: "" });
  // kept in the page while the picker is open: a detached input can lose its "change" (iOS, the album picker)
  document.body.append(input);
  const detach = () => input.remove();
  input.addEventListener("cancel", detach);
  input.addEventListener("change", async () => {
    detach();
    const file = input.files?.[0];
    if (!file) return;
    if (!/^image\/(jpeg|png)$/.test(file.type)) { toast(t("Das ist kein JPEG- oder PNG-Bild"), true); return; }
    try {
      const res = await fetch(`/api/library/cover?path=${encodeURIComponent(b.path)}`, {
        method: "PUT", headers: { "X-Requested-With": "Hoerwerk", "Content-Type": "application/octet-stream" }, body: file });
      if (!res.ok) throw new Error((await res.json().catch(() => ({}))).error || `HTTP ${res.status}`);
      toast(t("Cover gespeichert: {title}", { title: b.title || b.path }));
      loadLibraryBooks();
    } catch (e) { toast(errMsg(e), true); }
  });
  input.click();
}

interface EnrichChange { field: string; label: string; to: string; image?: boolean }
interface EnrichProposal { id: string; title: string; authors?: string[]; narrators?: string[]; source: string; score: number;
  runtime_min?: number; release_date?: string | null; cover_url?: string | null; duration_fit?: number | null }
interface EnrichCurrent { authors?: string[]; narrators?: string[]; year?: string; runtime_min?: number }
interface EnrichPlan { status: string; match?: { title: string; source: string }; changes: EnrichChange[]; proposal?: EnrichProposal | null;
  current?: EnrichCurrent; findings?: string[]; runtime?: { file: number; audible: number } | null; clash?: LibraryBook[] | null; title?: string }

const SOURCE_LABEL: Record<string, string> = { audible: "Audible", audnexus: "Audnexus", apple: "Apple Books", applemusic: "Apple Music",
  dnb: "Deutsche Nationalbibliothek", openlibrary: "Open Library", musicbrainz: "MusicBrainz", bookbeat: "BookBeat", thalia: "Thalia", penguin: "Penguin",
  argon: "Argon", dav: "Der Audio Verlag", hoerbuchhamburg: "Hörbuch Hamburg",
  prh: "Penguin Random House", penguinuk: "Penguin UK" };

/** Every book of the tidy-up tile that is open (all that match, not only the ones loaded): one guided round. */
async function enrichAllShown(): Promise<void> {
  try {
    const res = await api<{ paths: string[] }>("GET", libraryUrl({ ids: true }));
    if (!res.paths.length) return;
    await previewEnrich(res.paths.map((path) => ({ path, title: path.split("/").pop() || path })), books.libIssue === "match");
  } catch (e) { toast(errMsg(e), true); }
}

/** What Hörwerk can add to the chosen books where it is sure about the edition – one click adds it to all. Where it is
 *  not sure, its best candidate is shown and can be taken over book by book; the rest can be left as it is. */
async function previewEnrich(items: { path: string; title: string }[], matching = false): Promise<void> {
  const d = $<HTMLDialogElement>("#enrichDialog");
  const body = $("#enrichBody");
  const apply = $<HTMLButtonElement>("#enrichApply");
  const settle = $<HTMLButtonElement>("#enrichSettle");
  // named like the button that opened it ("Alle 3 zuordnen …" under "Zuordnung")
  $("#enrichDialog h2").textContent = matching
    ? plural(items.length, t("Das Buch zuordnen"), t("Alle {n} zuordnen", { n: items.length })) : t("Daten ergänzen");
  apply.textContent = matching ? t("Zuordnen|Buch") : t("Ergänzen");
  apply.disabled = true;
  settle.hidden = true;
  const progress = el("p", { class: "muted" }, t("Suche die richtige Fassung …"));
  const list = el("div", {});
  body.replaceChildren(progress, list);
  if (!d.open) d.showModal();
  let cancelled = false;
  d.addEventListener("close", () => { cancelled = true; }, { once: true });
  const todo: string[] = [];                                   // sure: added in one go
  const picks = new Map<string, { id: string; box: HTMLInputElement }>();   // not sure: taken over when ticked
  const left: string[] = [];                                   // nothing to add (or nothing sure): can be left as they are
  const refresh = (): void => {
    const chosen = [...picks.values()].filter((p) => p.box.checked).length;
    apply.disabled = !todo.length && !chosen;
    const rest = left.filter((p) => !picks.get(p)?.box.checked);
    settle.hidden = !rest.length;
    settle.textContent = t("So belassen ({n})", { n: rest.length });
    hint.hidden = !rest.length;
  };
  // the way out for what Hörwerk cannot settle by itself – said once, under the list
  const hint = el("p", { class: "muted small", hidden: true },
    t("Was hier nichts zu ergänzen hat, bleibt in der Liste, bis du es „So belassen“ nimmst (Hörwerk schlägt dafür nichts mehr vor) oder über „⋯ → Neu zuordnen“ die richtige Fassung wählst."));
  body.append(hint);
  const note: Record<string, string> = {
    complete: t("Nichts zu ergänzen"), unsure: t("Nicht sicher genug – Hörwerk ändert nichts. Über „Besser suchen“ oder „Neu zuordnen“ prüfen oder so belassen"),
    no_m4b: t("Noch keine M4B") };
  for (const [i, it] of items.entries()) {
    if (cancelled) return;
    if (items.length > 1) progress.textContent = t("Prüfe {n} von {total} …", { n: i + 1, total: items.length });
    const head = el("h3", {}, it.title);
    let detail: HTMLElement | null = null;
    let reason: HTMLElement | null = null;
    try {
      const plan = await api<EnrichPlan>("POST", "/api/library/enrich", { path: it.path, apply: false });
      if (cancelled) return;
      if (plan.title) head.textContent = plan.title;
      if (plan.changes.length) {
        head.append(" ", el("span", { class: "muted small" }, t("Fassung: {title}", { title: plan.match?.title || "" })));
        detail = el("ul", { class: "enrich-list" }, plan.changes.map((c) => el("li", {},
          c.image ? el("img", { class: "enrich-cover", alt: "", src: `/api/cover?u=${encodeURIComponent(c.to)}&w=300` }) : null,
          el("span", { class: "enrich-label" }, c.label),
          c.image ? el("span", { class: "plus" }, t("Cover aus dem Shop")) : el("span", { class: "plus" }, c.to))));
        todo.push(it.path);
      } else if (plan.proposal) {
        // not sure: the best candidate, to take over or not
        const p = plan.proposal;
        const cur = plan.current || {};
        // practically certain (the score the background would take over from, else 95 %, and the length fits): ticked already
        const min = Number(state.settings.library_autofix_min) || 95;
        const box = el("input", { type: "checkbox", onchange: refresh, checked: p.score >= min && (p.duration_fit ?? 0) >= 0.9 });
        picks.set(it.path, { id: p.id, box });
        left.push(it.path);
        head.append(" ", el("span", { class: "muted small" }, t("Nicht sicher – Vorschlag:")));
        detail = el("label", { class: "check enrich-proposal" }, box,
          p.cover_url ? el("img", { class: "enrich-cover", alt: "", src: `/api/cover?u=${encodeURIComponent(p.cover_url)}&w=300` }) : null,
          el("span", {}, el("b", {}, p.title), " ",
            el("span", { class: "muted small" }, [(p.authors || []).slice(0, 2).join(", "), SOURCE_LABEL[p.source] || p.source,
              p.runtime_min ? fmtDuration(p.runtime_min * 60) : "", (p.release_date || "").slice(0, 4),
              t("Treffer {n} %", { n: p.score })].filter(Boolean).join(" · ")),
            el("span", { class: "muted small enrich-current" }, t("Dieses Buch:"), " ",
              [(cur.authors || []).slice(0, 2).join(", "), (cur.narrators || []).slice(0, 1).join(", "), cur.year || "",
                cur.runtime_min ? fmtDuration(cur.runtime_min * 60) : ""].filter(Boolean).join(" · ") || "–")));
      } else {
        head.append(" ", el("span", { class: "muted small" }, note[plan.status] || ""));
        left.push(it.path);
      }
      // nothing to add, but still on the list: say why (e.g. the length does not fit the linked edition)
      const why = plan.changes.length ? "" : whyInTile(plan.findings, plan.runtime, plan.clash);
      if (why) reason = el("p", { class: "muted small enrich-why" }, t("In der Liste, weil: {why}", { why }));
    } catch (e) { head.append(" ", el("span", { class: "muted small" }, errMsg(e))); }
    // which of them it is, where several may carry the same title
    const where = items.length > 1 ? el("p", { class: "muted small user-text chap-path" }, it.path) : null;
    list.append(el("section", { class: "chap-book" }, head, where, reason, detail));
    refresh();
  }
  progress.textContent = items.length > 1 ? plural(items.length, t("1 Hörbuch geprüft."), t("{n} Hörbücher geprüft.", { n: items.length })) : "";
  refresh();
  settle.onclick = () => { d.close(); void settleBooks(left.filter((p) => !picks.get(p)?.box.checked), false, "details"); };
  apply.onclick = async () => {
    // the server adds them one after the other – the window may close, and so may the page
    apply.disabled = true;
    const chosen = [...picks.entries()].filter(([, p]) => p.box.checked);
    const items = [...todo.map((path) => ({ path })), ...chosen.map(([path, p]) => ({ path, pick: p.id }))];
    try {
      const res = await api<{ added: number; failed: BatchFail[]; enrich: BatchStatus }>("POST", "/api/library/enrich/batch", { items });
      const bad = reportBatchFailed(res.failed);
      const taken = items.length - bad.size;
      if (taken) toast(plural(taken, t("1 Hörbuch wird im Hintergrund ergänzt"), t("{n} Hörbücher werden im Hintergrund ergänzt", { n: taken })), "info");
      for (const it of items) if (!bad.has(it.path)) books.libPicked.delete(it.path);
      if (books.check) books.check.enrich = res.enrich;
      if (bad.size) apply.disabled = false;       // the dialog stays: the ones not taken are named, nothing is lost
      else d.close();
      updateLibBar();
      renderTiles();
      loadCheck();                      // the tile counts follow, book by book
    } catch (e) { apply.disabled = false; toast(errMsg(e), true); }
  };
}

interface ChapterRow { from: string; to: string; why: string }
interface ChapterPlan { changed: number; total: number; rows: ChapterRow[]; title?: string }

/** Chapter names of the chosen M4B books by the rules for new books: first "now → new" with the reason, then the
 *  user decides – nothing is written before "Umbenennung anwenden". */
async function previewChapters(items: { path: string; title: string }[]): Promise<void> {
  const d = $<HTMLDialogElement>("#chaptersDialog");
  const body = $("#chaptersBody");
  const apply = $<HTMLButtonElement>("#chaptersApply");
  apply.disabled = true;
  const progress = el("p", { class: "muted" }, t("Lade Vorschau …"));
  const slow = el("p", { class: "muted small", role: "status", hidden: true }, t("Die Dateien werden gelesen – das kann eine Weile dauern."));
  const list = el("div", {});
  body.replaceChildren(progress, slow, list);
  if (!d.open) d.showModal();
  let stop = false;
  d.addEventListener("close", () => { stop = true; }, { once: true });
  // books the preview found clean (or could not read) are left out, and so are the ones ticked off; the ones not
  // previewed yet go along
  const skip = new Set<string>();
  const off = new Set<string>();
  let some = false;
  const SHOWN = 4;          // a few "now → new" per book are enough for a first look; the rest on request
  const refresh = (): void => { apply.disabled = !items.some((x) => !skip.has(x.path) && !off.has(x.path)) || !some; };
  apply.onclick = () => {
    // the server renames them one after the other – the window may close, and so may the page
    stop = true;
    d.close();
    void renameChapters(items.map((x) => x.path).filter((p) => !skip.has(p) && !off.has(p)));
  };
  for (const [i, it] of items.entries()) {
    if (stop) return;
    if (items.length > 1) progress.textContent = t("Vorschau {n} von {total} … – anwenden geht schon, für alle gewählten", { n: i + 1, total: items.length });
    const head = el("h3", {}, it.title);
    let rows: HTMLElement | null = null;
    let tools: HTMLElement | null = null;
    const wait = setTimeout(() => { slow.hidden = false; }, 4000);      // a share can take a minute per book
    try {
      const plan = await api<ChapterPlan>("POST", "/api/library/chapters", { path: it.path, apply: false });
      if (stop) return;
      const title = plan.title || it.title;
      head.textContent = title;
      const changedRows = plan.rows.filter((r) => r.from !== r.to);
      if (changedRows.length) {
        // a book can be ticked off when its new names do not fit
        const box = el("input", { type: "checkbox", class: "chap-pick", title: t("Dieses Buch umbenennen"),
          "aria-label": t("„{title}“ umbenennen", { title }) }) as HTMLInputElement;
        box.checked = true;
        box.onchange = () => { if (box.checked) off.delete(it.path); else off.add(it.path); refresh(); };
        head.prepend(box, " ");
      }
      head.append(" ", el("span", { class: "muted small" }, plan.changed
        ? t("{changed} von {total} Kapiteln werden geändert", { changed: plan.changed, total: plan.total })
        : t("schon sauber")));
      if (changedRows.length) {
        const changeRow = (r: { from: string; to: string }): HTMLElement => el("li", { class: "chap-change" },
          el("div", { class: "was" }, r.from), el("div", { class: "will" }, r.to));
        const keptRow = (r: { from: string }): HTMLElement => el("li", { class: "chap-kept" }, r.from);
        let all = false;            // every chapter, the unchanged ones as they are
        let allChanged = false;     // every change
        const ul = el("ul", { class: "chap-rows" });
        const toggle = el("button", { type: "button", class: "linkish small chap-all" }) as HTMLButtonElement;
        const render = (): void => {
          const shown = all ? plan.rows : (allChanged ? changedRows : changedRows.slice(0, SHOWN));
          const more = !all && !allChanged && changedRows.length > SHOWN
            ? el("li", {}, el("button", { type: "button", class: "linkish small chap-more",
              onclick: () => { allChanged = true; render(); } }, t("… und {n} weitere", { n: changedRows.length - SHOWN })))
            : null;
          ul.replaceChildren(...shown.map((r) => (r.from !== r.to ? changeRow(r) : keptRow(r))), ...(more ? [more] : []));
          toggle.textContent = all ? t("Nur Änderungen zeigen") : t("Alle {n} Kapitel zeigen", { n: plan.total });
        };
        toggle.onclick = () => { all = !all; render(); };
        render();
        rows = ul;
        tools = el("p", { class: "chap-tools" }, toggle);
        some = true;
      } else skip.add(it.path);
    } catch (e) { skip.add(it.path); head.append(" ", el("span", { class: "muted small" }, errMsg(e))); }
    finally { clearTimeout(wait); slow.hidden = true; }
    list.append(el("section", { class: "chap-book" }, head, rows, tools));
    refresh();
  }
  progress.textContent = items.length > 1 ? plural(items.length, t("1 Hörbuch geprüft."), t("{n} Hörbücher geprüft.", { n: items.length })) : "";
}

/** The server renames the chapters of the books in the background, one after the other: it goes on when the page
 *  is closed or the phone locked. The tidy-up tiles show how far it is; a toast at the end (see loadCheck). */
async function renameChapters(paths: string[]): Promise<void> {
  if (!paths.length) return;
  try {
    const res = await api<{ added: number; failed: BatchFail[]; chapters: NonNullable<LibraryCheck["chapters"]> }>("POST", "/api/library/chapters/batch", { paths });
    const bad = reportBatchFailed(res.failed);
    const taken = paths.length - bad.size;
    if (taken) toast(plural(taken, t("Kapitel von 1 Hörbuch werden im Hintergrund umbenannt"), t("Kapitel von {n} Hörbüchern werden im Hintergrund umbenannt", { n: taken })), "info");
    for (const p of paths) if (!bad.has(p)) books.libPicked.delete(p);
    if (books.check) books.check.chapters = res.chapters;
    updateLibBar();
    renderTiles();
    loadCheck();
  } catch (e) { toast(errMsg(e), true); }
}

/** Any book of the library back for a correction – also when its import is long gone from the list. */
async function correctLibraryBook(b: LibraryBook): Promise<void> {
  if (!(await confirmBox(t("„{title}“ neu zuordnen? Das Hörbuch wird neu erkannt und wartet unter „Zu prüfen“ auf deine Wahl. Die alte Ablage bleibt, bis das korrigierte Hörbuch abgelegt ist.", { title: b.title || b.path }), t("Korrigieren")))) return;
  try {
    await api("POST", "/api/library/correct", { path: b.path });
    books.filter = "review"; store.set("bookFilter", "review");
    pollBooks(true);
  } catch (e) { toast(errMsg(e), true); }
}

async function bookAction(j: AudiobookJob, action: "cancel" | "retry"): Promise<void> {
  try {
    await api("POST", `/api/audiobooks/${j.id}/${action}`);
    if (action === "retry") {
      follow(j.id, j.name);
      toast(t("Wieder eingereiht: {name} – startet, sobald ein Platz frei ist", { name: j.name }), "info");
    } else if (j.taken) {
      // the book was taken out of the library for this: it goes back
      toast(t("„{title}“ kommt zurück in die Bibliothek", { title: j.match?.title || j.hints?.title || j.name }), "info");
    } else toast(t("Wird abgebrochen: {name}", { name: j.name }), "info");
    pollBooks(true);
  } catch (e) { toast(errMsg(e), true); }
}

async function removeBook(j: AudiobookJob): Promise<void> {
  try {
    await api("DELETE", `/api/audiobooks/${j.id}`);
    books.open.delete(j.id);
    books.older = books.older.filter((x) => x.id !== j.id);
    toast(t("Aus der Liste entfernt: {name}", { name: j.name }));
    pollBooks(true);
  } catch (e) { toast(errMsg(e), true); }
}

/** Delete the download itself (folder and files) from the inbox – it can't come back. */
async function deleteFromInbox(j: AudiobookJob): Promise<void> {
  if (!(await confirmBox(t("„{name}“ endgültig aus dem Eingang löschen? Die Dateien sind danach weg.", { name: j.name }) + requestFollows(j), t("Löschen")))) return;
  try {
    await api("POST", `/api/audiobooks/${j.id}/delete-source`);
    books.open.delete(j.id);
    toast(t("Gelöscht: {name}", { name: j.name }));
    pollBooks(true);
  } catch (e) { toast(errMsg(e), true); }
}

/** What throwing a download for a request out of the inbox does beyond the inbox. */
function requestFollows(j: AudiobookJob): string {
  return j.status === "review" && j.hints?.request_id ? " " + t("Die Anfrage dazu sperrt dieses Release und sucht weiter.") : "";
}

/** Leave the download in the inbox, but Hörwerk won't pick it up again. */
async function ignoreInInbox(j: AudiobookJob): Promise<void> {
  if (requestFollows(j) && !(await confirmBox(t("„{name}“ im Eingang liegen lassen und nicht mehr beachten?", { name: j.name }) + requestFollows(j), t("Ignorieren")))) return;
  try {
    await api("POST", `/api/audiobooks/${j.id}/ignore`);
    books.open.delete(j.id);
    toast(t("Wird ab jetzt ignoriert: {name}", { name: j.name }));
    pollBooks(true);
  } catch (e) { toast(errMsg(e), true); }
}

let pathTimer: number | undefined;
/** Settings page "Eingang & Bibliothek": the docker paths and a preview of the folder template. */
interface BinState { items: number; bytes: number; size: string; days: number; nas: string[] }

/** The bin (_fertig, _ersetzt): how much lies there, and a way to empty it now. */
async function loadBin(): Promise<void> {
  try {
    const b = await api<BinState>("GET", "/api/bin");
    $("#binInfo").textContent = b.items
      ? plural(b.items, t("Im Papierkorb: {size} in 1 Eintrag", { size: b.size }), t("Im Papierkorb: {size} in {n} Einträgen", { size: b.size, n: b.items }))
      : t("Der Papierkorb ist leer.");
    $("#binEmptyBtn").hidden = !b.items;
    const nas = $("#binNas");
    nas.hidden = !b.nas.length;
    nas.textContent = b.nas.length ? t("Gefunden: {path} – alte Dateien kommen dorthin, das NAS leert ihn nach seinen eigenen Regeln.", { path: b.nas.join(", ") }) : "";
  } catch { $("#binInfo").textContent = ""; }
}

async function emptyBin(): Promise<void> {
  if (!await confirmBox(t("Alles in _fertig und _ersetzt endgültig löschen? Das lässt sich nicht rückgängig machen."), t("Endgültig löschen"))) return;
  try {
    const r = await api<{ removed: number; size: string }>("POST", "/api/bin/empty");
    toast(t("Papierkorb geleert – {size} frei", { size: r.size }));
  } catch (e) { toast(errMsg(e), true); }
  void loadBin();
}

function showLibrarySettings(): void {
  updatePathPreview();
  loadLibraryStats();
  void loadBin();
  const d = books.data;
  $("#abPaths").textContent = d ? t("Eingang: {inbox} · Bibliothek: {library} (über Docker-Pfade einstellen)", { inbox: d.inbox || "–", library: d.library || "–" }) : "";
}

function updatePathPreview(): void {
  clearTimeout(pathTimer);
  pathTimer = setTimeout(async () => {
    const f = $<HTMLFormElement>("#settingsForm");
    try {
      const res = await api<{ examples: string[] }>("GET", "/api/audiobooks/paths?" + new URLSearchParams({
        folder: field(f, "ab_folder_template").value, file: field(f, "ab_file_template").value,
      }));
      $("#pathPreview").replaceChildren(...res.examples.map((p) => el("code", {}, p)));
    } catch { /* ignore */ }
  }, 200);
}

function initBooks(): void {
  $("#chaptersCancel").addEventListener("click", () => $<HTMLDialogElement>("#chaptersDialog").close());
  $("#enrichCancel").addEventListener("click", () => $<HTMLDialogElement>("#enrichDialog").close());
  $("#foldersCancel").addEventListener("click", () => $<HTMLDialogElement>("#foldersDialog").close());
  if (!IS_ADMIN) return;   // family accounts: search, discover, requests
  // a tidy-up list asked for in the address (a tapped ntfy message: "/books?issue=duplicates") opens right away
  const issue = askedFor("books", "issue");
  if (TILES.some((x) => x.key === issue)) {
    books.filter = "library";
    books.libIssue = issue;
  }
  // … and so does one job ("/books?job=…")
  books.focus = books.linked = askedFor("books", "job");
  document.addEventListener("click", () => { closeRowMenus(); if (books.held) renderBooks(); });
  document.addEventListener("keydown", (e) => { if (e.key === "Escape") { closeRowMenus(); if (books.held) renderBooks(); } });
  $("#scanBtn").addEventListener("click", async () => {
    try { await api("POST", "/api/audiobooks/scan"); toast(t("Eingang wird geprüft")); setTimeout(() => pollBooks(true), 800); }
    catch (e) { toast(errMsg(e), true); }
  });
  for (const btn of document.querySelectorAll<HTMLElement>("[data-preset]")) btn.addEventListener("click", () => fillTracks(btn.dataset.preset || ""));
  $("#tracksGo").addEventListener("click", convertTracks);
  $("#libraryScanBtn").addEventListener("click", async () => {
    try {
      await api("POST", "/api/library/scan"); toast(t("Bibliothek wird eingelesen"));
      setTimeout(loadLibraryStats, 600);
      if (!live.ok) setTimeout(() => { loadLibraryStats(); loadUnconverted(); }, 2500);
    }
    catch (e) { toast(errMsg(e), true); }
  });
  $("#libraryCleanBtn").addEventListener("click", cleanLibrary);
  $("#binEmptyBtn").addEventListener("click", () => { void emptyBin(); });
  $("#clearBooksBtn").addEventListener("click", () => {
    books.hideDone = !books.hideDone;                 // only a view: "Fertig" still lists them, a second click brings them back
    store.set("booksHideDone", books.hideDone);
    books.lastJson = "";
    renderBooks();
  });
  $("#manualLinkBtn").addEventListener("click", fetchLinkIntoManual);
  $("#manualLink").addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); fetchLinkIntoManual(); } });
  const manualForm = $<HTMLFormElement>("#manualForm");
  manualForm.addEventListener("submit", (e) => {
    if ((e.submitter as HTMLButtonElement | null)?.value !== "save") return;     // "Abbrechen" closes as usual
    e.preventDefault();
    void saveManual();
  });
  // Enter in a field must not close the dialog (the first button is "Abbrechen") and throw the input away
  manualForm.addEventListener("keydown", (e) => { if (e.key === "Enter" && (e.target as HTMLElement).tagName === "INPUT") e.preventDefault(); });
  const f = $<HTMLFormElement>("#settingsForm");
  field(f, "ab_folder_template").addEventListener("input", updatePathPreview);
  field(f, "ab_file_template").addEventListener("input", updatePathPreview);
  loadUnconverted();
}

initBooks();
