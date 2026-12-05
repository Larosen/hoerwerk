// "Erste Schritte": the admin's checklist on the start page – what is set up, what is still open, one tap to the
// page that does it. It goes by itself once the required steps are done, and can be folded away (per account).

interface SetupStep { id: string; done: boolean; optional: boolean }
interface SetupAnswer { steps: SetupStep[]; open: number; books: number; hidden: boolean }

/** Title, why it matters, where it is done. */
function setupText(id: string): { title: string; why: string; href: string; action: string } {
  switch (id) {
    case "folders": return { title: t("Ordner für Eingang und Bibliothek"), href: "/settings/health", action: t("Prüfen"),
      why: t("Hörwerk braucht beide Ordner mit Schreibrechten – sonst bleibt alles liegen.") };
    case "media": return { title: t("Audiobookshelf oder Plex verbinden"), href: "/settings/services", action: t("Verbinden"),
      why: t("Neue Hörbücher erscheinen dann sofort dort, und die Vorschläge lernen aus dem, was gehört wird.") };
    case "first_book": return { title: t("Das erste Hörbuch ablegen"), href: "/books", action: t("Zu den Hörbüchern"),
      why: t("Einen Ordner mit MP3s oder einem CD-Rip in den Eingang legen oder hochladen – Hörwerk macht daraus eine M4B mit Kapiteln, Cover und Angaben.") };
    case "totp": return { title: t("Zweitfaktor für dein Konto"), href: "/account", action: t("Einrichten"),
      why: t("Schützt das Admin-Konto, auch wenn jemand dein Passwort kennt.") };
    case "downloads": return { title: t("Indexer und SABnzbd eintragen"), href: "/settings/downloads", action: t("Eintragen"),
      why: t("Nur nötig, wenn Hörwerk Anfragen selbst besorgen soll.") };
    case "family": return { title: t("Familie einladen"), href: "/settings/users", action: t("Einladen"),
      why: t("Jeder bekommt ein eigenes Konto zum Stöbern und Anfragen.") };
    default: return { title: id, why: "", href: "/settings", action: t("Öffnen") };
  }
}

function renderSetup(res: SetupAnswer): void {
  const card = $("#setupCard");
  card.hidden = res.hidden || res.open === 0;
  if (card.hidden) return;
  const required = res.steps.filter((s) => !s.optional);
  const done = required.filter((s) => s.done).length;
  const fill = el("span");
  fill.style.width = `${Math.round((done / Math.max(1, required.length)) * 100)}%`;   // CSSOM: allowed by the CSP
  const hide = el("button", { type: "button", class: "btn small ghost", onclick: () => { void setSetupHidden(true); } }, t("Ausblenden"));
  const rows = res.steps.map((s) => {
    const x = setupText(s.id);
    return el("li", { class: "setup-step" + (s.done ? " done" : "") },
      el("span", { class: "setup-mark", "aria-hidden": "true" }, s.done ? icon("check") : ""),
      el("span", { class: "setup-text" },
        el("b", {}, x.title, s.optional ? el("span", { class: "muted small" }, " · ", t("optional")) : null),
        s.done ? null : el("span", { class: "muted small" }, x.why)),
      s.done ? el("span", { class: "sr-only" }, t("erledigt")) : el("a", { class: "btn small", href: x.href }, x.action));
  });
  card.replaceChildren(
    el("div", { class: "setup-head" },
      el("div", {}, el("h2", {}, t("Erste Schritte")),
        el("span", { class: "muted small" }, t("{done} von {total} erledigt", { done, total: required.length }))),
      hide),
    el("div", { class: "setup-bar", role: "progressbar", "aria-label": t("Erste Schritte"), "aria-valuemin": "0",
      "aria-valuemax": String(required.length), "aria-valuenow": String(done) }, fill),
    el("ol", { class: "setup-steps" }, rows));
}

async function loadSetup(): Promise<void> {
  if (!IS_ADMIN) return;
  try { renderSetup(await api<SetupAnswer>("GET", "/api/setup")); } catch { /* the card stays as it was */ }
}

async function setSetupHidden(hidden: boolean): Promise<void> {
  try {
    await api("PUT", "/api/auth/prefs", { setup_hidden: hidden });
    if (hidden) toast(t("Ausgeblendet – unter Einstellungen → Systemprüfung wieder einblenden"));
    await loadSetup();
    void refreshSetupLink();
  } catch (e) { toast(errMsg(e), true); }
}

/** In the health check: a way back to the card once it was folded away while steps are still open. */
async function refreshSetupLink(): Promise<void> {
  const link = document.getElementById("setupShow");
  if (!link) return;
  try {
    const res = await api<SetupAnswer>("GET", "/api/setup");
    link.hidden = !(res.hidden && res.open > 0);
  } catch { link.hidden = true; }
}

function initSetup(): void {
  if (!IS_ADMIN) return;
  document.getElementById("setupShow")?.addEventListener("click", () => { void setSetupHidden(false); });
  document.addEventListener("routechange", (e) => {
    const { route } = (e as CustomEvent<{ route: Route }>).detail;
    if (route.view === "discover") void loadSetup();
    if (route.view === "settings" && route.section === "health") void refreshSetupLink();
  });
}

initSetup();
