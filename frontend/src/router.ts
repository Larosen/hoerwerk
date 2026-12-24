"use strict";
// ------------------------------------------------------------------------- //
// Pages with their own address (/search, /settings/health …): the browser's back and
// forward buttons work, every page can be bookmarked or opened in a new tab.
// The server only hands out the page shell to signed-in users (and /settings only to admins);
// every piece of data is checked again by the API.
// ------------------------------------------------------------------------- //
interface Route { view: string; section: string }

const VIEWS = ["books", "search", "discover", "requests", "settings", "account", "stats", "more"];
const VIEW_ELEMENTS: Record<string, string> = {
  books: "#viewBooks", search: "#viewSearch", discover: "#viewDiscover", requests: "#viewRequests",
  settings: "#viewSettings", account: "#viewAccount", stats: "#viewStats", more: "#viewMore",
};
/** The main tabs – the last one used is where "/" leads. */
const MAIN_VIEWS = ["books", "search", "discover", "requests"];
const VIEW_TITLES: Record<string, () => string> = {
  books: () => t("Hörbücher"), search: () => t("Suchen"), discover: () => t("Entdecken"), requests: () => t("Anfragen"),
  settings: () => t("Einstellungen"), account: () => t("Konto"), stats: () => t("Statistik"), more: () => t("Mehr"),
};

/** What the router notes on a history entry: `at` counts the pages, `layer` the pop-ups open over this one. */
interface HistoryState { at?: number; layer?: number }

/** `at` counts the history entries (to step back to the page on show); `guard` answers for a page with unsaved
 *  input with the question to ask before it is left (null: nothing to lose). */
const router = {
  current: null as Route | null, ready: false, at: (history.state as HistoryState | null)?.at ?? 0,
  guard: (_next: Route): (() => Promise<boolean>) | null => null,
  asking: false,                        // the question is open: nothing else moves meanwhile
  undone: null as (() => void) | null,  // to do once the address is back at the page on show
};

// -- what lies over the page -------------------------------------------------
// The book sheet and every dialog get a history step of their own (same address): "back" (the phone's back gesture)
// closes the top one and stays on the page, and closing by button or Escape takes that step out again.
const layers = {
  open: [] as HTMLElement[],                                     // bottom to top
  depth: (history.state as HistoryState | null)?.layer ?? 0,     // the steps of this kind behind the current entry
  moving: 0,                                                     // a step back of our own is under way (its timer)
  waiting: [] as (() => void)[],
};

function syncLayers(): void {
  const now = openPopups();
  layers.open = [...layers.open.filter((x) => now.includes(x)), ...now.filter((x) => !layers.open.includes(x))];
  if (!router.ready || layers.moving) return;
  const want = layers.open.length;
  if (want > layers.depth) {
    // the list behind stays where it is (the scroll lock keeps it): the browser must not restore an older position
    history.scrollRestoration = "manual";
    while (layers.depth < want) history.pushState({ at: router.at, layer: ++layers.depth }, "", location.href);
  } else if (want < layers.depth) {
    stepBack(layers.depth - want);
  }
}

function stepBack(steps: number): void {
  // (a browser that has no such step left says nothing at all: then on without it, the page must not wait for ever)
  layers.moving = window.setTimeout(steppedBack, 1500);
  layers.depth -= steps;
  history.go(-steps);
}

function steppedBack(): void {
  clearTimeout(layers.moving);
  layers.moving = 0;
  if (!layers.depth) history.scrollRestoration = "auto";
  for (const then of layers.waiting.splice(0)) then();
  syncLayers();
}

/** Run once the history matches what is on screen: a step back takes a moment, and what is pushed before would be lost. */
function whenStill(then: () => void): void {
  syncLayers();
  if (layers.moving) layers.waiting.push(then); else then();
}

/** "back" or "forward" among the steps of the page on show. */
function layerMoved(layer: number): void {
  layers.depth = layer;
  if (!layer) history.scrollRestoration = "auto";
  for (const top of layers.open.slice(layer).reverse()) {
    if (top instanceof HTMLDialogElement) dismiss(top); else closeDetail();
  }
  // a step with nothing to show (forward, a reload) is left again; a window that stayed open gets its step back
  syncLayers();
}

new MutationObserver(syncLayers).observe(document.body, { subtree: true, attributes: true, attributeFilter: ["open", "hidden"] });
window.addEventListener("resize", syncLayers);

function settingsSections(): string[] {
  return [...document.querySelectorAll<HTMLElement>("#settingsNav [data-section]")].map((a) => a.dataset.section || "");
}

/** Admins start with their audiobooks (inbox and library), family accounts with what is good to hear. */
function defaultView(): string {
  return IS_ADMIN ? "books" : "discover";
}

/** Which page an address means – anything unknown or not allowed leads to the start page. */
function parseRoute(path: string): Route {
  const [view = "", section = ""] = path.split("/").filter(Boolean);
  if (!VIEWS.includes(view)) return { view: defaultView(), section: "" };
  if (!IS_ADMIN && (view === "books" || view === "settings")) return { view: defaultView(), section: "" };
  // "Mehr" is the phone's menu for what does not fit into the tab bar – the sidebar of wide screens shows all of it
  if (view === "more" && window.matchMedia("(min-width: 780px)").matches) return { view: defaultView(), section: "" };
  if (view === "settings" && section === "stats") return { view: "stats", section: "" };    // where it used to be
  if (view === "settings") return { view, section: settingsSections().includes(section) ? section : "" };
  // /stats/7: one account in detail – admins only (everyone else has their own on /stats)
  if (view === "stats") return { view, section: IS_ADMIN && /^\d{1,9}$/.test(section) ? section : "" };
  return { view, section: "" };
}

function routePath(r: Route): string {
  return "/" + r.view + (r.section ? "/" + r.section : "");
}

function showRoute(r: Route, push: boolean): void {
  const path = routePath(r);
  if (location.pathname !== path) {
    // left from a pop-up: the new page takes the place of its step
    if (push && !layers.depth) history.pushState({ at: ++router.at }, "", path);
    else history.replaceState({ at: push ? ++router.at : router.at }, "", path);
    layers.depth = 0;
    history.scrollRestoration = "auto";
  } else if ((history.state as HistoryState | null)?.at === undefined) {
    history.replaceState({ at: router.at }, "");
  }
  const previous = router.current;
  router.current = r;
  for (const [view, sel] of Object.entries(VIEW_ELEMENTS)) $(sel).hidden = view !== r.view;
  for (const a of document.querySelectorAll<HTMLElement>(".topbar [data-view]")) {
    // Protokoll lives inside the settings but has its own entry; "Mehr" stands for everything behind it on the phone
    const here = a.dataset.view === r.view && (!a.dataset.section || a.dataset.section === r.section)
      && (!a.dataset.notSection || a.dataset.notSection !== r.section);
    const behindMore = a.classList.contains("more-tab") && ["more", "stats", "settings", "account"].includes(r.view);
    if (here || behindMore) a.setAttribute("aria-current", "page"); else a.removeAttribute("aria-current");
  }
  if (MAIN_VIEWS.includes(r.view)) store.set("view", r.view);
  document.title = `${VIEW_TITLES[r.view]()} · Hörwerk`;          // settings.ts names the area on top
  if (r.view === "books") pollBooks(true);
  if (!previous || previous.view !== r.view) {
    document.dispatchEvent(new CustomEvent<string>("viewchange", { detail: r.view }));
  }
  document.dispatchEvent(new CustomEvent<{ route: Route; previous: Route | null }>("routechange", { detail: { route: r, previous } }));
  if (push) window.scrollTo(0, 0);
}

function navigate(path: string, push = true): void {
  if (router.asking) return;
  whenStill(() => {
    const next = parseRoute(path);
    const ask = router.guard(next);
    if (!ask) { showRoute(next, push); return; }
    void asked(ask).then((ok) => { if (ok) whenStill(() => showRoute(next, push)); });
  });
}

async function asked(ask: () => Promise<boolean>): Promise<boolean> {
  router.asking = true;
  try { return await ask(); } finally { router.asking = false; }
}

/** Back and forward: the address has changed already. With something to lose, step back to the page on show first,
 *  ask there, and only then go where the browser wanted to. */
function historyMoved(): void {
  if (!router.ready) return;
  const state = history.state as HistoryState | null;
  if (layers.moving) { steppedBack(); return; }    // our own step back arrived
  const then = router.undone;
  if (then) { router.undone = null; then(); return; }
  syncLayers();
  if (state?.at === router.at && router.current && location.pathname === routePath(router.current)) {
    layerMoved(state.layer ?? 0);
    return;
  }
  // another page: nothing stays open over it
  layers.depth = state?.layer ?? 0;
  for (const top of [...layers.open].reverse()) {
    if (top instanceof HTMLDialogElement) dismiss(top); else closeDetail();
  }
  const at = state?.at ?? router.at - 1;
  const next = parseRoute(location.pathname);
  const ask = router.asking ? null : router.guard(next);
  if (!ask && !router.asking) { router.at = at; showRoute(next, false); return; }
  const delta = at - router.at || -1;
  router.undone = () => {
    if (!ask) return;
    // (the question's own step ends the way forward, so "forward" is opened anew)
    void asked(ask).then((ok) => { if (ok) whenStill(() => { if (delta < 0) history.go(delta); else showRoute(next, true); }); });
  };
  history.go(-delta);
}

/** Switch the main tab (kept for the scripts that jump between pages, e.g. "Suchen" on a suggestion). */
function setView(view: string): void {
  navigate("/" + view);
}

/** A detail the address asks for ("/books?job=…", the link of a push message) – read once, then gone from the address:
 *  going back or reloading later must not jump to it again. */
function askedFor(view: string, key: string): string {
  const url = new URL(location.href);
  const value = url.searchParams.get(key) || "";
  if (!value || parseRoute(url.pathname).view !== view) return "";
  history.replaceState(history.state, "", url.pathname + url.hash);
  return value;
}

function isAppPath(path: string): boolean {
  return path === "/" || VIEWS.includes(path.split("/").filter(Boolean)[0] || "");
}

function initRouter(): void {
  // own links open as a page change; new tab, middle click & co. stay with the browser
  document.addEventListener("click", (e) => {
    // until every script has registered its listeners, a click is a normal page load – otherwise the page
    // would change before e.g. the settings listen, and their form would stay empty
    if (!router.ready) return;
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    const a = (e.target as Element | null)?.closest?.("a[href]") as HTMLAnchorElement | null;
    if (!a || a.target || a.hasAttribute("download")) return;
    const url = new URL(a.href, location.href);
    if (url.origin !== location.origin || !isAppPath(url.pathname)) return;
    e.preventDefault();
    navigate(url.pathname);
  });
  window.addEventListener("popstate", historyMoved);
  // after every script registered its listeners
  document.addEventListener("DOMContentLoaded", () => {
    router.ready = true;
    if (layers.depth) stepBack(layers.depth);       // reloaded with a pop-up open: its step goes
    navigate(location.pathname === "/" ? "/" + defaultView() : location.pathname, false);
  });
}

initRouter();
