// Live updates from the server (Server-Sent Events). Every topic pushes its full state when something changes
// (how far a conversion is has a topic of its own: a few numbers instead of the whole list with every percent);
// the old polling loops only run while this connection is down.
interface JobProgress { jobs: { id: string; progress: number; message: string }[] }
interface LiveTopics { audiobooks: AudiobooksStatus; library: LibraryStats; progress: JobProgress }
type LiveHandler = (data: never) => void;

const live: { ok: boolean; handlers: Record<string, LiveHandler[]>; source: EventSource | null } = {
  ok: false, handlers: {}, source: null,
};

function onLive<K extends keyof LiveTopics>(topic: K, fn: (data: LiveTopics[K]) => void): void {
  (live.handlers[topic] ||= []).push(fn as LiveHandler);
}

let liveRetry = 0;
let liveLostTimer: number | undefined;
let liveWarned = false;

function startLive(): void {
  const topics = Object.keys(live.handlers);
  if (!window.EventSource || !topics.length) return;
  const es = new EventSource("/api/events?topics=" + topics.join(","));
  live.source = es;
  for (const topic of topics) {
    es.addEventListener(topic, (e) => {
      let data: never;
      try { data = JSON.parse((e as MessageEvent<string>).data) as never; } catch { return; }
      for (const fn of live.handlers[topic]) fn(data);
    });
  }
  const changed = (ok: boolean): void => {
    if (live.ok === ok) return;
    live.ok = ok;
    document.dispatchEvent(new CustomEvent<boolean>("livechange", { detail: ok }));
  };
  es.addEventListener("open", () => {
    liveRetry = 0;
    clearTimeout(liveLostTimer);
    liveLostTimer = undefined;
    if (liveWarned) toast(t("Live-Verbindung wieder da"), "info");
    liveWarned = false;
    changed(true);
  });
  es.addEventListener("error", () => {
    changed(false);                       // until it is back the pages poll
    // only a longer gap is worth a word (a restart of Hörwerk takes a few seconds). The timer starts with the first
    // error and is not restarted by the retries – the browser retries every few seconds, a restarted timer never ran out
    if (liveLostTimer === undefined) liveLostTimer = setTimeout(() => {
      liveLostTimer = undefined;
      if (!live.ok && !liveWarned) {
        liveWarned = true;
        toast(t("Live-Verbindung unterbrochen – die Seite aktualisiert sich langsamer, Hörwerk verbindet sich neu"), "warning");
      }
    }, 10_000);
    // the browser retries by itself – except after an error answer (e.g. 503 when busy): then we do, slower each time
    if (es.readyState === EventSource.CLOSED) {
      es.close();
      liveRetry = Math.min(liveRetry + 1, 6);
      setTimeout(startLive, Math.min(30_000, 1000 * 2 ** liveRetry));
    }
  });
}

/** Resolves once the connection has made up its mind – open, or failed – and at the latest after `ms`: right after
 *  the page has loaded it is still on its way, which says nothing about whether it works. */
function liveSettled(ms = 5000): Promise<void> {
  const es = live.source;
  if (!es || live.ok || es.readyState !== EventSource.CONNECTING) return Promise.resolve();
  return new Promise((resolve) => {
    const done = (): void => { clearTimeout(timer); resolve(); };
    const timer = setTimeout(done, ms);
    es.addEventListener("open", done, { once: true });
    es.addEventListener("error", done, { once: true });
  });
}

// after all scripts registered their topics (a timer could fire between two scripts)
document.addEventListener("DOMContentLoaded", () => { if (IS_ADMIN) startLive(); });

// ------------------------------------------------------------------------- //
// A tab that stays open keeps running the code it was loaded with. After an update of the server it says so
// once and offers to load the new version – checked when the live connection comes back (a restart), when the
// tab is looked at again, and every half hour. The commit counts too: an image built from the main branch keeps the
// version number of the last release.
// ------------------------------------------------------------------------- //
let versionChecked = 0;

async function checkVersion(): Promise<void> {
  const mine = typeof ME !== "undefined" && ME ? ME.version : undefined;
  if (!mine || document.getElementById("updateBar") || Date.now() - versionChecked < 60_000) return;
  versionChecked = Date.now();
  let server: { version?: string; commit?: string | null };
  try {
    const res = await fetch("/api/health", { cache: "no-store", credentials: "same-origin" });
    server = await res.json() as typeof server;
  } catch { return; }                                  // away for a moment: next time
  if (!server.version) return;
  const sameCode = !server.commit || !ME!.commit || server.commit === ME!.commit;
  if (server.version === mine && sameCode) return;
  const name = server.version === mine ? `${server.version} · ${server.commit}` : server.version;
  const bar = el("div", { id: "updateBar", class: "update-bar", role: "status" },
    el("span", {}, t("Hörwerk wurde aktualisiert ({version}).", { version: name })),
    el("button", { type: "button", class: "btn small primary", onclick: () => location.reload() }, t("Neu laden")),
    el("button", { type: "button", class: "icon-btn", "aria-label": t("Schließen"), title: t("Schließen"),
      onclick: () => bar.remove() }, icon("x")));
  document.body.append(bar);
}

document.addEventListener("livechange", (e) => { if ((e as CustomEvent<boolean>).detail) void checkVersion(); });
document.addEventListener("visibilitychange", () => { if (document.visibilityState === "visible") void checkVersion(); });
setInterval(() => { void checkVersion(); }, 30 * 60_000);
