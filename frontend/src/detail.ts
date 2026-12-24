"use strict";
// ------------------------------------------------------------------------- //
// Details of one audiobook: a column on the right on wide screens (Mac, iPad landscape), a sheet from below on
// narrower ones. Cover, description, facts, what to do (request, search) and where to go on: more by the author or
// narrator, the series, and what listeners of this book also listened to – a tap on one of those opens it in the
// same place, so there is always a next one to look at.
// ------------------------------------------------------------------------- //
type DetailBook = Book & { requested?: string | null; rating?: number; ratings?: number; description?: string; publisher?: string | null };
/** `missed`: the shop had no answer – `book` is then only what the files know ("gone": it no longer has the book). */
interface DetailAnswer { book: DetailBook; similar: DetailBook[]; region: string; missed?: "gone" | "away" }

const detail = {
  current: null as DetailBook | null,
  stack: [] as DetailBook[],                     // where "Zurück" leads
  cache: new Map<string, { at: number; res: DetailAnswer }>(),
  token: 0,
};

const WIDE = "(min-width: 1240px)";
/** How long an answer is used again: what the book is (owned, requested) changes while the tab stays open. */
const DETAIL_FRESH = 5 * 60_000;

/** Audible knows the book by its ASIN – only then there is a description and "similar" to ask for. */
function knownAtAudible(b: Book): boolean {
  return !!b.asin && b.source !== "librivox" && b.source !== "library";
}

function detailChip(label: string, run: () => void): HTMLButtonElement {
  return el("button", { type: "button", class: "chip pill", onclick: run }, label);
}

function detailFacts(b: DetailBook, file?: OwnedFile & { path?: string }): HTMLElement {
  const rows: [string, string][] = [];
  if (b.runtime_min) rows.push([t("Laufzeit"), fmtDuration(b.runtime_min * 60)]);
  if (b.release_date) rows.push([t("Erschienen"), b.release_date.slice(0, 4)]);
  if (b.rating) rows.push([t("Bewertung"), `★ ${fmtNum(b.rating, 1)} (${fmtCount(b.ratings || 0)})`]);
  if (b.series) rows.push([t("Reihe"), `${b.series} ${b.series_position || ""}`.trim()]);
  if (b.publisher) rows.push([t("Verlag"), b.publisher]);
  if (b.format_type) rows.push([t("Fassung"), b.format_type === "abridged" ? t("Gekürzt") : t("Ungekürzt")]);
  if (IS_ADMIN && b.owned?.path) {
    // what the book is on disk (admins only): where, how big, how it sounds
    rows.push([t("Ordner"), b.owned.path]);
    if (file) {
      rows.push([t("Datei"), [file.format ? file.format.toUpperCase() : "", `${file.kbps} kbit/s`, fmtSize(file.size),
        plural(file.files, t("1 Datei"), t("{n} Dateien", { n: file.files }))].filter(Boolean).join(" · ")]);
    }
  }
  return el("dl", { class: "leaders" }, ...rows.map(([k, v]) => el("div", {}, el("dt", {}, k), el("dd", {}, v))));
}

/** What the list knew, completed by what the shop says (a library book knows little: title, author, maybe the ASIN). */
function completed(b: DetailBook, shop: DetailBook | undefined): DetailBook {
  if (!shop) return b;
  return { ...b, narrators: b.narrators?.length ? b.narrators : shop.narrators, runtime_min: b.runtime_min || shop.runtime_min,
    release_date: b.release_date || shop.release_date, genres: b.genres?.length ? b.genres : shop.genres, rating: b.rating ?? shop.rating,
    ratings: b.ratings ?? shop.ratings, format_type: b.format_type || shop.format_type, language: b.language || shop.language,
    url: b.url || shop.url, series_asin: b.series_asin || shop.series_asin, publisher: b.publisher || shop.publisher };
}

function renderDetail(book: DetailBook, extra: DetailAnswer | null | "loading"): void {
  const loaded = extra && typeof extra === "object" ? extra : null;
  const b = completed(book, loaded?.book);
  const author = (b.authors || [])[0] || "";
  const narrator = (b.narrators || [])[0] || "";
  const lang = bookLangCode(b);
  const description = (loaded?.book.description || b.description || "").trim();
  const missed = extra === null ? "away" : loaded?.missed;
  const shelf = loaded && loaded.similar.length ? el("div", { class: "detail-similar" },
    el("h3", {}, t("Ähnlich wie „{title}“", { title: b.title })),
    el("div", { class: "sim-row" }, ...loaded.similar.map((s) => el("button", { type: "button", class: "sim", title: s.title, onclick: () => showDetail(s) },
      coverFor(s.cover_url, s.title, (s.authors || [])[0], "thumb"),
      el("span", { class: "sim-t" }, s.title),
      el("span", { class: "sim-a" }, (s.authors || [])[0] || "")))))
    : extra === "loading" && knownAtAudible(b) ? el("p", { class: "muted small" }, t("Lade …")) : null;
  const inner = el("div", { class: "detail-inner tint-card" },
    el("div", { class: "detail-bar" },
      detail.stack.length ? el("button", { type: "button", class: "linkish", onclick: backDetail }, "‹ ", t("Zurück")) : el("span"),
      el("button", { type: "button", class: "icon-btn", "aria-label": t("Schließen"), title: t("Schließen"), onclick: closeDetail }, icon("x"))),
    coverFor(b.cover_url, b.title, author, "cover big"),
    el("h2", { class: "detail-title" }, b.title),
    el("p", { class: "detail-by" }, ...personLinks(b.authors, "author", b, 4)),
    narrator ? el("p", { class: "muted small" }, t("gelesen von"), " ", ...personLinks(b.narrators, "narrator", b, 3)) : null,
    el("div", { class: "tag-row" }, genreTag(b), langTag(b)),
    missed === "gone" ? el("p", { class: "muted small" }, t("Audible führt dieses Buch nicht mehr.")) : null,
    description ? el("p", { class: "detail-blurb" }, description)
      : missed === "away" && knownAtAudible(b) ? el("p", { class: "muted small" }, t("Die Beschreibung konnte gerade nicht geladen werden.")) : null,
    detailFacts(b, loaded?.book.owned?.file),
    el("div", { class: "detail-acts" }, requestButton(b),
      b.url ? el("a", { class: "btn small ghost", href: b.url, target: "_blank", rel: "noopener noreferrer" }, "Audible") : null,
    ),
    IS_ADMIN && b.owned?.path ? el("div", { class: "detail-danger" }, el("button", { type: "button", class: "btn small ghost danger", onclick: () => deleteFromLibrary(b) },
      t("Aus der Bibliothek löschen"))) : null,
    el("div", { class: "detail-more" },
      el("h3", {}, t("Weiterstöbern")),
      el("div", { class: "chips" },
        author ? detailChip(t("Mehr von {name}", { name: author }), () => { void openPerson("author", author, lang); }) : null,
        narrator ? detailChip(t("Gelesen von {name}", { name: narrator }), () => { void openPerson("narrator", narrator, lang); }) : null,
        b.series_asin ? detailChip(t("Ganze Reihe „{series}“", { series: b.series || "" }), () => { void openSeries(b); }) : null),
      shelf));
  $("#bookDetail").replaceChildren(inner);
  $("#bookDetail").scrollTop = 0;
  for (const card of document.querySelectorAll<HTMLElement>("[data-asin]")) card.classList.toggle("selected", !!b.asin && card.dataset.asin === b.asin);
}

/** Admins: a wrong or finished book goes – moved to `_ersetzt` or deleted, as set for replaced originals. */
async function deleteFromLibrary(b: DetailBook): Promise<void> {
  const path = b.owned?.path;
  if (!path) return;
  if (!(await confirmBox(t("„{title}“ aus der Bibliothek löschen? Je nach Einstellung landet es unter _ersetzt im Eingang oder wird gelöscht.", { title: b.title }),
    t("Löschen")))) return;
  try {
    await api("DELETE", `/api/library/book?path=${encodeURIComponent(path)}`);
    toast(t("Aus der Bibliothek gelöscht"));
    closeDetail();
    if (books.filter === "library") void loadLibraryBooks();
  } catch (e) { toast(errMsg(e), true); }
}

async function loadDetail(b: DetailBook): Promise<void> {
  const key = `${b.asin}|${b.region || ""}`;
  const token = ++detail.token;
  const kept = detail.cache.get(key);
  let res = kept && Date.now() - kept.at < DETAIL_FRESH ? kept.res : undefined;
  if (!res) {
    // the path of a library book: what its files know comes along when the shop has no answer
    const path = b.owned?.path ? `&path=${encodeURIComponent(b.owned.path)}` : "";
    try {
      res = await api<DetailAnswer>("GET", `/api/book/detail?asin=${encodeURIComponent(b.asin || "")}&region=${encodeURIComponent(b.region || "")}${path}`,
        undefined, { key: "bookdetail" });
    } catch (e) {                                 // the book is shown with what the list and its files know
      const answer = e instanceof ApiError ? e.data : {};
      res = { book: (answer.book || {}) as DetailBook, similar: [], region: "", missed: answer.gone === true ? "gone" : "away" };
    }
    if (res.missed !== "away") detail.cache.set(key, { at: Date.now(), res });      // an unreachable shop is asked again next time
  }
  if (token !== detail.token || detail.current !== b) return;
  renderDetail(b, res);
}

/** Show a book in the column (wide) or the sheet (narrow). */
function showDetail(b: DetailBook, push = true): void {
  if (push && detail.current && detail.current !== b) detail.stack.push(detail.current);
  detail.current = b;
  $("#bookDetail").classList.add("open");
  $("#detailScrim").hidden = false;
  renderDetail(b, knownAtAudible(b) ? "loading" : null);
  if (knownAtAudible(b)) void loadDetail(b);
}

function backDetail(): void {
  const previous = detail.stack.pop();
  if (previous) showDetail(previous, false);
}

function closeDetail(): void {
  detail.current = null;
  detail.stack = [];
  detail.token++;
  $("#bookDetail").classList.remove("open");
  $("#bookDetail").replaceChildren();
  $("#detailScrim").hidden = true;
  for (const card of document.querySelectorAll<HTMLElement>("[data-asin].selected")) card.classList.remove("selected");
}

function initDetail(): void {
  onLive("library", () => detail.cache.clear());       // a book came or went: ask again
  $("#detailScrim").addEventListener("click", closeDetail);
  document.addEventListener("keydown", (e) => {
    // (Escape on a window above the sheet closes that window only)
    if (e.key === "Escape" && detail.current && !window.matchMedia(WIDE).matches && !document.querySelector("dialog[open]")) closeDetail();
  });
  // the book belongs to the page it was opened on: another page (or the same page opened anew) closes it
  let shownOn = "";
  document.addEventListener("viewchange", (e) => {
    const view = (e as CustomEvent<string>).detail;
    if (view !== shownOn) closeDetail();
    shownOn = view;
  });
}

initDetail();
