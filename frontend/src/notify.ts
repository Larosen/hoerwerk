"use strict";

// ------------------------------------------------------------------------- //
// Notifications over ntfy and Telegram (part of the settings dialog)
// ------------------------------------------------------------------------- //
interface NotifyConfig {
  url: string; topic: string; user: string; priority: number; app_url: string;
  token_set: boolean; password_set: boolean; events: Record<string, boolean>;
  configured: boolean; last_error: string | null; available: string[];
  telegram_chat: string; telegram_token_set: boolean; telegram_configured: boolean; telegram_error: string | null;
}
interface TelegramChats { bot: string; chats: { id: string; name: string; group: boolean }[] }

const NOTIFY_EVENTS: Record<string, string> = {
  filed: t("Hörbuch abgelegt"),
  review: t("Hörbuch braucht Prüfung"),
  duplicate: t("Schon in der Bibliothek"),
  failed: t("Fehler bei einem Hörbuch"),
  request_new: t("Neue Buchanfrage"),
  request_failed: t("Buchanfrage fehlgeschlagen"),
  download_sent: t("Download an SABnzbd geschickt"),
  download_done: t("Download in SABnzbd fertig"),
  download_failed: t("Download in SABnzbd fehlgeschlagen"),
  abs_error: t("Audiobookshelf: Einlesen fehlgeschlagen"),
  plex_error: t("Plex: Einlesen fehlgeschlagen"),
  library_duplicates: t("Doppelte Hörbücher in der Bibliothek"),
};

let notifyStored: NotifyConfig | null = null;
let notifyLoaded = false;       // saved only after the form showed the stored values (else empty fields would overwrite them)

/** The form's own control names of the notifications, and what the server calls them. */
const NOTIFY_FIELDS: [string, string][] = [["ntfy_url", "url"], ["ntfy_topic", "topic"], ["ntfy_user", "user"],
  ["ntfy_token", "token"], ["ntfy_password", "password"], ["ntfy_priority", "priority"], ["ntfy_app_url", "app_url"],
  ["telegram_token", "telegram_token"], ["telegram_chat", "telegram_chat"]];
/** What the notification part showed when it was filled: only the differences are sent (and secrets only when typed). */
let notifyBaseline: Record<string, string | boolean> = {};

function readNotifyForm(): Record<string, string | boolean> {
  const f = $<HTMLFormElement>("#settingsForm");
  const now: Record<string, string | boolean> = {};
  for (const [name] of NOTIFY_FIELDS) now[name] = field(f, name).value;
  for (const box of document.querySelectorAll<HTMLInputElement>("#notifyEvents input[data-event]")) now["event:" + box.dataset.event] = box.checked;
  return now;
}

/** What changed in the notifications since they were shown – null when nothing did. */
function notifyChanges(): Record<string, unknown> | null {
  if (!notifyLoaded) return null;
  const now = readNotifyForm();
  const out: Record<string, unknown> = {};
  const events: Record<string, boolean> = {};
  for (const [name, v] of Object.entries(now)) {
    if (v === notifyBaseline[name]) continue;
    if (name.startsWith("event:")) events[name.slice(6)] = v as boolean;
    else out[NOTIFY_FIELDS.find(([n]) => n === name)?.[1] || name] = name === "ntfy_priority" ? Number(v) : v;
  }
  if (Object.keys(events).length) out.events = events;
  return Object.keys(out).length ? out : null;
}

/** Saved with the settings form: what it shows now is what is stored. */
function notifySaved(): void {
  if (notifyLoaded) notifyBaseline = readNotifyForm();
}

/** Back to what is stored (unsaved changes thrown away). */
function resetNotify(): void {
  if (notifyStored) renderNotify(notifyStored);
}

function renderNotify(c: NotifyConfig): void {
  notifyStored = c;
  notifyLoaded = true;
  const f = $<HTMLFormElement>("#settingsForm");
  field(f, "ntfy_url").value = c.url;
  field(f, "ntfy_topic").value = c.topic;
  field(f, "ntfy_user").value = c.user;
  field<HTMLSelectElement>(f, "ntfy_priority").value = String(c.priority || 3);
  field(f, "ntfy_app_url").value = c.app_url;
  field(f, "telegram_chat").value = c.telegram_chat;
  $("#telegramChats").hidden = true;
  for (const [name, isSet] of [["ntfy_token", c.token_set], ["ntfy_password", c.password_set], ["telegram_token", c.telegram_token_set]] as const) {
    const input = field(f, name);
    input.value = "";
    input.placeholder = isSet ? t("Gespeichert – leer lassen") : "";
  }
  $("#notifyEvents").replaceChildren(...c.available.map((name) => el("label", { class: "check" },
    el("input", { type: "checkbox", "data-event": name, checked: !!c.events[name] }),
    NOTIFY_EVENTS[name] || name)));
  $("#notifyState").textContent = c.last_error ? "✗ " + recorded(c.last_error)
    : c.configured ? t("Eingerichtet") : t("Nicht eingerichtet");
  $("#telegramState").textContent = c.telegram_error ? "✗ " + recorded(c.telegram_error)
    : c.telegram_configured ? t("Eingerichtet") : c.telegram_token_set ? t("Chat-ID fehlt noch") : t("Nicht eingerichtet");
  notifyBaseline = readNotifyForm();
}

let notifyRun = 0;
let notifyLatest: Promise<boolean> = Promise.resolve(true);

/** false = the stored settings could not be read: the form stays locked (typed fields would not be sent, empty ones overwrite).
 *  Only the newest answer is shown – a late older one must not overwrite what was typed since. */
function loadNotify(): Promise<boolean> {
  const mine = ++notifyRun;
  notifyLatest = (async () => {
    let cfg: NotifyConfig;
    try { cfg = await api<NotifyConfig>("GET", "/api/notify"); } catch (e) {
      if (mine !== notifyRun) return notifyLatest;
      $("#notifyState").textContent = $("#telegramState").textContent = errMsg(e);
      return false;
    }
    if (mine !== notifyRun) return notifyLatest;
    renderNotify(cfg);
    return true;
  })();
  return notifyLatest;
}

/** A new ntfy address deletes the saved token or password: asked first. False: do not save. */
async function notifyKeepsKeys(changes: Record<string, unknown> | null): Promise<boolean> {
  if (!changes || !("url" in changes)) return true;
  return mayDropKeys((await api<{ dropped: string[] }>("PUT", "/api/notify", { ...changes, preview: true })).dropped);
}

async function saveNotify(): Promise<boolean> {
  const changes = notifyChanges();
  if (!(await notifyKeepsKeys(changes))) return false;
  if (changes) await api<NotifyConfig>("PUT", "/api/notify", changes);
  return true;
}

async function testNotify(channel: "ntfy" | "telegram"): Promise<void> {
  try {
    if (!(await saveNotify())) return;    // test what is in the form right now
    const r = await api<{ ok: boolean; message: string }>("POST", "/api/notify/test", { channel });
    toast((r.ok ? "✓ " : "✗ ") + r.message, !r.ok);
    await loadNotify();
  } catch (e) { toast(errMsg(e), true); problemInSettings(e); }
}

/** Who wrote to the bot lately, to pick from – nobody has to look up the number of a chat. */
async function findTelegramChats(): Promise<void> {
  const f = $<HTMLFormElement>("#settingsForm");
  const box = $("#telegramChats");
  const token = field(f, "telegram_token");
  box.hidden = true;
  clearFieldProblem(token);
  let found: TelegramChats;
  try { found = await api<TelegramChats>("POST", "/api/notify/telegram/chats", { telegram_token: token.value }); }
  catch (e) { toast(errMsg(e), true); problemInSettings(e); return; }
  const bot = el("a", { href: `https://t.me/${found.bot}`, target: "_blank", rel: "noopener" }, "@" + found.bot);
  const pick = (chat: TelegramChats["chats"][number]): void => {
    const input = field(f, "telegram_chat");
    input.value = chat.id;
    clearFieldProblem(input);
    box.hidden = true;
    input.focus();
    toast(t("Chat-ID eingetragen – jetzt noch speichern"));
  };
  box.replaceChildren(...(found.chats.length
    ? [el("div", { class: "small" }, t("Wer dem Bot zuletzt geschrieben hat – antippen übernimmt die Chat-ID:")),
      el("div", { class: "row gap" }, ...found.chats.map((c) => el("button", { type: "button", class: "btn small", onclick: () => pick(c) },
        `${c.name || c.id} (${c.group ? t("Gruppe") : t("Privat")})`, " ", el("span", { class: "muted" }, c.id))))]
    : [el("div", { class: "small" }, t("Noch hat niemand geschrieben. Öffne den Bot, tippe auf „Start“ und suche dann noch einmal:"), " ", bot)]));
  box.hidden = false;
}

/** One click, one question: the button rests until the answer is there. */
function whileBusy(id: string, work: () => Promise<void>): void {
  const button = $<HTMLButtonElement>(id);
  button.addEventListener("click", async () => {
    button.disabled = true;
    try { await work(); } finally { button.disabled = false; }
  });
}

function initNotify(): void {
  whileBusy("#notifyTestBtn", () => testNotify("ntfy"));
  whileBusy("#telegramTestBtn", () => testNotify("telegram"));
  whileBusy("#telegramFindBtn", findTelegramChats);
}

initNotify();
