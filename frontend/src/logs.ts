"use strict";
// Protokoll (/settings/logs): the app log, live while the page is open.

interface LogEntry { id: number; time: number; level: "debug" | "info" | "warn" | "error"; source: string; text: string }

const logs = {
  entries: [] as LogEntry[],
  last: 0,
  asked: 0,                                      // counts the fresh starts: answers from before one are dropped
  level: "info",
  window: 60,                                    // minutes shown (0 = everything the server still has)
  timer: undefined as number | undefined,
};

/** The parts of Hörwerk that write to the log – the server names them in German, the page in its own language. */
const LOG_SOURCES: Record<string, () => string> = {
  Absturz: () => t("Absturz"), Anfragen: () => t("Anfragen"), Anmeldung: () => t("Anmeldung"),
  Benachrichtigungen: () => t("Benachrichtigungen"), Bibliothek: () => t("Bibliothek"), Datenbank: () => t("Datenbank"),
  Details: () => t("Details"), Eingang: () => t("Eingang"), Entdecken: () => t("Entdecken"), Folgen: () => t("Gefolgt"),
  "Hörbücher": () => t("Hörbücher"), "Hörverlauf": () => t("Hörverlauf"), Kapitel: () => t("Kapitel"), Netz: () => t("Netz"),
  Papierkorb: () => t("Papierkorb"), Protokoll: () => t("Protokoll"), Start: () => t("Start"),
  Warteschlange: () => t("Warteschlange"), "Wächter": () => t("Wächter"),
};
const logSource = (source: string): string => LOG_SOURCES[source]?.() ?? source;

/** The level in front of every line, as log files write it. */
const LOG_LEVEL_NAMES: Record<string, string> = { debug: "DEBUG", info: "INFO", warn: "WARN", error: "ERROR" };

function fmtLogTime(ts: number): string {
  const d = new Date(ts * 1000);
  const today = new Date().toDateString() === d.toDateString();
  return d.toLocaleString(LOCALE, today ? { timeStyle: "medium" } : { dateStyle: "short", timeStyle: "medium" });
}

async function loadLogs(reset = false): Promise<void> {
  if (reset) {
    logs.entries = []; logs.last = 0; logs.asked++;
    // another level: the lines of the one before must not stand under it while the new ones are on their way
    $("#logView").replaceChildren(el("div", { class: "muted log-empty" }, t("Lade …")));
  }
  const asked = logs.asked;
  try {
    const res = await api<{ entries: LogEntry[]; last: number }>("GET",
      `/api/logs?after=${logs.last}&level=${encodeURIComponent(logs.level)}`);
    if (asked !== logs.asked) return;            // the page started over meanwhile (another level)
    const fresh = res.entries.filter((e) => e.id > logs.last);   // two requests may have asked for the same
    logs.entries = logs.entries.concat(fresh).slice(-3000);
    logs.last = res.last;
    if (reset || fresh.length) renderLogs();
  } catch (e) { if (asked === logs.asked) $("#logView").textContent = errMsg(e); }
}

function renderLogs(): void {
  const view = $("#logView");
  const atBottom = view.scrollHeight - view.scrollTop - view.clientHeight < 40;
  const words = $<HTMLInputElement>("#logFilter").value.toLowerCase().split(/\s+/).filter(Boolean);
  const cutoff = logs.window ? Date.now() / 1000 - logs.window * 60 : 0;
  const inWindow = logs.entries.filter((e) => e.time >= cutoff);
  const older = logs.entries.length - inWindow.length;
  const shown = inWindow.filter((e) => {
    const text = `${e.source} ${logSource(e.source)} ${e.text} ${recorded(e.text)}`.toLowerCase();
    return words.every((w) => text.includes(w));
  });
  view.replaceChildren(...shown.map((e) => el("div", { class: "log-line " + e.level },
    el("span", { class: "log-time" }, fmtLogTime(e.time)),
    el("span", { class: "log-level" }, LOG_LEVEL_NAMES[e.level] || e.level.toUpperCase()),
    e.source ? el("span", { class: "log-source" }, logSource(e.source)) : null,
    el("span", { class: "log-text" }, recorded(e.text)))));
  if (!shown.length) view.append(el("div", { class: "muted log-empty" }, words.length ? t("Nichts gefunden.") : older ? t("Nichts in diesem Zeitraum.") : t("Noch keine Einträge.")));
  if (older) {
    view.append(el("div", { class: "muted log-empty log-older" }, plural(older, t("1 älterer Eintrag ausgeblendet"), t("{n} ältere Einträge ausgeblendet", { n: older })), " ",
      el("button", { type: "button", class: "linkish", onclick: () => setLogWindow(logs.window === 15 ? 60 : logs.window === 60 ? 1440 : 0) }, t("Zeitraum erweitern"))));
  }
  if (atBottom || !view.dataset.seen) { view.scrollTop = view.scrollHeight; view.dataset.seen = "1"; }
}

function setLogWindow(minutes: number): void {
  logs.window = minutes;
  store.set("logWindow", minutes);
  for (const b of document.querySelectorAll<HTMLElement>("#logWindow button")) b.setAttribute("aria-pressed", String(Number(b.dataset.min) === minutes));
  renderLogs();
}

function followLogs(): void {
  clearTimeout(logs.timer);
  if (!logsVisible() || !$<HTMLInputElement>("#logFollow").checked) return;
  logs.timer = setTimeout(async () => { await loadLogs(); if (logs.window) renderLogs(); followLogs(); }, 2000);
}

function downloadLogs(): void {
  const text = logs.entries.map((e) => `${new Date(e.time * 1000).toISOString()} ${e.level.toUpperCase().padEnd(5)}`
    + `${e.source ? ` [${e.source}]` : ""} ${e.text}`).join("\n") + "\n";
  const a = el("a", { href: URL.createObjectURL(new Blob([text], { type: "text/plain" })),
    download: `hoerwerk-${new Date().toISOString().slice(0, 19).replace(/[:T]/g, "-")}.log` });
  document.body.append(a);
  a.click();
  setTimeout(() => { URL.revokeObjectURL(a.href); a.remove(); }, 1000);
}

function logsVisible(): boolean {
  return router.current?.view === "settings" && router.current.section === "logs";
}

/** The log page was opened: newest entries, then follow live. */
async function showLogs(): Promise<void> {
  delete $("#logView").dataset.seen;
  const debug = $<HTMLInputElement>("#logDebug");
  debug.checked = !!state.settings?.log_debug;
  api<Settings>("GET", "/api/settings").then((s) => {
    debug.checked = !!s.log_debug;
    if (debug.checked && logs.level === "info") {          // recording debug lines: show them too
      logs.level = "debug";
      $<HTMLSelectElement>("#logLevel").value = "debug";
      loadLogs(true);
    }
  }).catch(() => { /* keeps the last state */ });
  await loadLogs(true);
  followLogs();
}

function initLogs(): void {
  const saved = store.get("logWindow", 60);
  logs.window = [15, 60, 1440, 0].includes(saved) ? saved : 60;       // the last hour: what just happened
  for (const b of document.querySelectorAll<HTMLElement>("#logWindow button")) {
    b.setAttribute("aria-pressed", String(Number(b.dataset.min) === logs.window));
    b.addEventListener("click", () => setLogWindow(Number(b.dataset.min)));
  }
  $<HTMLSelectElement>("#logLevel").addEventListener("change", (e) => {
    logs.level = (e.target as HTMLSelectElement).value;
    loadLogs(true);
  });
  // debug lines are only recorded while this is on (a setting: it stays on across restarts until switched off)
  const debug = $<HTMLInputElement>("#logDebug");
  debug.addEventListener("change", async () => {
    try {
      await api("PUT", "/api/settings", { log_debug: debug.checked });
      state.settings.log_debug = debug.checked;
      if (debug.checked && logs.level !== "debug") {
        logs.level = "debug";
        $<HTMLSelectElement>("#logLevel").value = "debug";
      }
      toast(debug.checked ? t("Debug-Protokoll eingeschaltet – danach wieder ausschalten") : t("Debug-Protokoll ausgeschaltet"), "info");
      loadLogs(true);
    } catch (e) { debug.checked = !debug.checked; toast(errMsg(e), true); }
  });
  $("#logFilter").addEventListener("input", renderLogs);
  $("#logFollow").addEventListener("change", followLogs);
  $("#logDownload").addEventListener("click", downloadLogs);
}

initLogs();
