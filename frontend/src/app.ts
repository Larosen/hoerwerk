"use strict";
// ------------------------------------------------------------------------- //
// The settings form (pages under /settings: settings.ts shows one part at a time; all parts are saved together)
// ------------------------------------------------------------------------- //
const state = {
  settings: {} as Settings,
};

async function loadSettings(): Promise<void> {
  state.settings = await api<Settings>("GET", "/api/settings");
}

type SettingsInput = HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement;
function settingsInputs(): [string, SettingsInput][] {
  const form = $<HTMLFormElement>("#settingsForm");
  return Object.keys(state.settings).flatMap((k) => {
    const input = form.elements.namedItem(k);
    return input instanceof HTMLInputElement || input instanceof HTMLSelectElement || input instanceof HTMLTextAreaElement
      ? [[k, input] as [string, SettingsInput]] : [];
  });
}

/** What the form showed when it was filled (or last saved): a save sends only what differs from it – so a second
 *  browser tab that saved something else in between is not silently undone by this one. */
let settingsBaseline: Record<string, string | boolean> = {};

function readSettingsForm(): Record<string, string | boolean> {
  const now: Record<string, string | boolean> = {};
  for (const [k, input] of settingsInputs()) {
    now[k] = input instanceof HTMLInputElement && input.type === "checkbox" ? input.checked : input.value;
  }
  return now;
}

/** Show these values in the form (and take them as what the form started from). */
function showSettings(values: Settings, only?: string[]): void {
  for (const [k, input] of settingsInputs()) {
    if (only && !only.includes(k)) continue;
    const v = values[k];
    if (input instanceof HTMLInputElement && input.type === "checkbox") input.checked = !!v; else input.value = String(v);
  }
  const now = readSettingsForm();
  settingsBaseline = only ? { ...settingsBaseline, ...Object.fromEntries(only.filter((k) => k in now).map((k) => [k, now[k]])) } : now;
  // empty means the public address from "Allgemein": it shows where it would be used
  const appUrl = $<HTMLFormElement>("#settingsForm").elements.namedItem("ntfy_app_url");
  if (appUrl instanceof HTMLInputElement) appUrl.placeholder = String(values.public_url || "") || "https://hoerwerk.example.de";
  syncDependentSettings();
  updatePathPreview();                      // the folder template now shows what is stored
}

/** Only the newest request fills the form: an older answer that comes in late (slow network, a second visit) must not
 *  overwrite what was chosen since – the older call waits for the newest one, so the form unlocks with it. */
let fillRun = 0;
let fillLatest: Promise<boolean> = Promise.resolve(true);

/** Put the saved values into the form (when the settings pages are opened – not between two parts, so edits stay). */
function fillSettings(): Promise<boolean> {
  const mine = ++fillRun;
  fillLatest = (async () => {
    let values: Settings;
    try { values = await api<Settings>("GET", "/api/settings"); } catch (e) { if (mine === fillRun) toast(errMsg(e), true); return mine === fillRun ? false : fillLatest; }
    if (mine !== fillRun) return fillLatest;
    state.settings = values;
    showSettings(values);
    return true;
  })();
  return fillLatest;
}

/** Take just these settings from the server (something else changed them: the clean-up of desc.txt switches two off). */
async function refreshSettingFields(keys: string[]): Promise<void> {
  await loadSettings();
  showSettings(state.settings, keys);
}

/** A field a save was refused for: marked with the reason beside it and the cursor in it – on the page it is on. */
function markField(input: FormField, message: string): void {
  const hidden = input.closest<HTMLElement>("fieldset[data-section]");
  if (hidden?.hidden && hidden.dataset.section) navigate("/settings/" + hidden.dataset.section);
  fieldProblem(input, message);
}

/** The field of the settings form an error is about (`field` of the answer = the name of the control). */
function problemInSettings(e: unknown): void {
  if (!(e instanceof ApiError) || !e.field) return;
  const input = $<HTMLFormElement>("#settingsForm").elements.namedItem(e.field);
  if (input instanceof HTMLInputElement || input instanceof HTMLSelectElement || input instanceof HTMLTextAreaElement) markField(input, errMsg(e));
}

/** A setting that only counts while another one is off (data-unless="<its name>") rests while that one is on. */
function syncDependentSettings(): void {
  const form = $<HTMLFormElement>("#settingsForm");
  for (const dep of form.querySelectorAll<HTMLElement>("[data-unless]")) {
    const switch_ = form.elements.namedItem(dep.dataset.unless || "");
    const resting = switch_ instanceof HTMLInputElement && switch_.checked;
    dep.classList.toggle("resting", resting);
    for (const f of dep.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("input, textarea")) f.readOnly = resting;
  }
}

async function saveSettings(): Promise<void> {
  const now = readSettingsForm();
  const data: Settings = {};
  for (const [k, v] of Object.entries(now)) if (v !== settingsBaseline[k]) data[k] = v;
  const ntfy = notifyChanges();             // the notifications of this form go with it: one save, all or nothing
  try {
    const saved = await api<Settings>("PUT", "/api/settings", ntfy ? { ...data, ntfy } : data);
    state.settings = saved;
    if ("language" in data) { location.reload(); return; }   // all texts come from /i18n.js
    document.documentElement.classList.toggle("no-help", state.settings.show_help === false);
    showSettings(saved);                    // what the server stored (it may have cleaned the input), not what was typed
    await loadNotify();
    toast(t("Einstellungen gespeichert"));
  } catch (e) { toast(errMsg(e), true); problemInSettings(e); }
}

function init(): void {
  $("#settingsForm").addEventListener("submit", (e) => { e.preventDefault(); saveSettings(); });
  $("#settingsForm").addEventListener("change", syncDependentSettings);
  if (IS_ADMIN) loadSettings().catch((e) => toast(errMsg(e), true));
}

init();
