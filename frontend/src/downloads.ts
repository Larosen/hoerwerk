"use strict";
// ------------------------------------------------------------------------- //
// Einstellungen → Downloads (/settings/transfers): what SABnzbd loads in the audiobook category, and its
// history – longer than the old panel in the search, with tidying up (only for admins, like the whole page).
// ------------------------------------------------------------------------- //
const downloads = { timer: undefined as number | undefined, data: null as Downloads | null, failed: "" };
const DOWNLOAD_HISTORY = 100;

function downloadsVisible(): boolean {
  return router.current?.view === "settings" && router.current.section === "transfers";
}

async function clearDownloads(ids: string[] = []): Promise<void> {
  if (!ids.length && !(await confirmBox(t("Alle fertigen und fehlgeschlagenen Downloads aus dem SABnzbd-Verlauf entfernen? Die Dateien bleiben."), t("Aufräumen")))) return;
  try {
    const out = await api<{ removed: number; kept: number }>("POST", "/api/downloads/clear", { ids });
    toast(plural(out.removed, t("1 Eintrag aufgeräumt"), t("{n} Einträge aufgeräumt", { n: out.removed })) +
      (out.kept ? " · " + t("{n} bleiben, bis Hörwerk sie übernommen hat", { n: out.kept }) : ""));
  } catch (e) { toast(errMsg(e), true); }
  pollDownloads(true);
}

/** SABnzbd's own statuses are English words: the ones it is known to send, in the language of the page. */
function sabStatus(status: string): string {
  switch (status) {
    case "Downloading": return t("Lädt");
    case "Queued": return t("Wartet");
    case "Paused": return t("Pausiert");
    case "Grabbing": return t("Holt die NZB-Datei");
    case "Fetching": return t("Holt Dateien nach");
    case "Propagating": return t("Wartet auf den Server");
    case "Checking": return t("Prüft");
    case "Quick Check": case "QuickCheck": return t("Schnellprüfung");
    case "Verifying": return t("Prüft Dateien");
    case "Repairing": return t("Repariert");
    case "Extracting": return t("Entpackt");
    case "Moving": return t("Verschiebt");
    case "Running": return t("Führt Skript aus");
    case "Completed": return t("Fertig");
    case "Failed": return t("Fehlgeschlagen");
    default: return status;
  }
}

function renderDownloads(): void {
  const data = downloads.data;
  if (!data) return;
  const hide = $<HTMLInputElement>("#dlHideDone").checked;
  const list = $("#dlList");
  list.replaceChildren();
  // SABnzbd says "0 " (or "0.0 K") while nothing loads – no speed to show then
  $("#dlSpeed").textContent = [parseFloat(data.speed || "") > 0 ? `${localNum(data.speed!.trim())}${/[KMGT]$/.test(data.speed!.trim()) ? "" : " "}B/s` : "",
    data.paused ? t("Pausiert") : ""].filter(Boolean).join(" · ");
  const items = (data.items || []).filter((d) => !(hide && d.done));
  const finished = (data.items || []).filter((d) => d.done).length;
  $<HTMLButtonElement>("#dlClear").disabled = !data.configured || !finished;
  // without SABnzbd there is nothing to hide or tidy up: only the way to set it up
  $("#dlTools").hidden = $("#dlNote").hidden = data.configured === false;
  if (downloads.failed) {
    // the list could not be asked for – that says nothing about SABnzbd: what is known stays, with a way to try again
    const retry = el("button", { type: "button", class: "btn small" }, icon("refresh"), t("Erneut versuchen"));
    retry.addEventListener("click", () => { void pollDownloads(true); });
    list.append(el("li", { class: "load-error", role: "alert" },
      el("span", {}, t("Laden fehlgeschlagen: {error}", { error: downloads.failed })), retry));
  } else if (!data.configured) list.append(el("li", { class: "empty" }, t("SABnzbd ist nicht eingerichtet."), " ", el("a", { href: "/settings/downloads" }, t("Einrichten"))));
  else if (data.error) list.append(el("li", { class: "empty err" }, data.error));
  else if (!items.length) list.append(el("li", { class: "empty" }, data.items.length ? t("Nichts läuft gerade.") : t("Keine Downloads in dieser Kategorie.")));
  for (const d of items) {
    const pct = Math.round((d.progress || 0) * 100);
    const failed = d.status === "Failed";
    const remove = d.done && d.id ? el("button", { type: "button", class: "icon-btn", title: t("Aus dem SABnzbd-Verlauf nehmen (Dateien bleiben)") }, icon("x")) : null;
    remove?.addEventListener("click", () => clearDownloads([d.id || ""]));
    list.append(el("li", { class: "job " + (failed ? "error" : d.done ? "done" : "running") },
      el("div", { class: "job-top" },
        el("span", { class: "job-name", title: d.name }, d.name),
        el("span", { class: "row gap" },
          el("span", { class: "badge " + (failed ? "error" : d.done ? "done" : "running") },
            d.done ? (failed ? t("Fehlgeschlagen") : t("Fertig → Eingang")) : `${sabStatus(d.status)} ${pct}%`),
          remove)),
      d.error ? el("div", { class: "job-msg" }, d.error)
        : el("div", { class: "job-msg" }, [localNum(d.size || ""), d.left && !d.done && !/^[0:\s]*$/.test(d.left) ? t("Noch {time}", { time: fmtLeft(d.left) }) : "", d.finished ? fmtAgo(d.finished) : ""].filter(Boolean).join(" · ")),
      !d.done ? el("div", { class: "bar" }, el("i", { style: `width:${pct}%` })) : null));
  }
}

async function pollDownloads(force = false): Promise<void> {
  clearTimeout(downloads.timer);
  if (!downloadsVisible() && !force) return;
  try {
    downloads.data = await api<Downloads>("GET", `/api/downloads?limit=${DOWNLOAD_HISTORY}`);
    downloads.failed = "";
  } catch (e) {
    downloads.failed = errMsg(e);
    downloads.data ??= { configured: true, items: [] };
  }
  renderDownloads();
  const busy = (downloads.data.items || []).some((d) => !d.done);
  if (downloadsVisible()) downloads.timer = setTimeout(pollDownloads, busy ? 3000 : 15000);
}

function initDownloads(): void {
  if (!IS_ADMIN) return;
  const hide = $<HTMLInputElement>("#dlHideDone");
  hide.checked = store.get("dlHideDone", false);
  hide.addEventListener("change", () => { store.set("dlHideDone", hide.checked); renderDownloads(); });
  $("#dlClear").addEventListener("click", () => clearDownloads());
}

initDownloads();
