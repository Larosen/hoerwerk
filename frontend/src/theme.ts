"use strict";
// Colour scheme: "auto" follows the device (Papier/Abend), "auto-oled" too but with true black when dark;
// "light" (Papier), "dark" (Abend) and "oled" (Nacht, true black) are fixed.
// Paper: the light colours on warm, yellowed paper ("warm") or on whiter linen ("linen").
// Where the choice is kept: in the account (works on every device) or – if the user wants – only on this device.
// Loaded in <head> so the page never flashes in the wrong colours.
type ThemeMode = "auto" | "auto-oled" | "light" | "dark" | "oled";
type PaperTone = "warm" | "linen";
const THEME_MODES: ThemeMode[] = ["auto", "auto-oled", "light", "dark", "oled"];
const PAPER_TONES: PaperTone[] = ["warm", "linen"];

const hwTheme = (() => {
  const KEY = "br:theme", PAPER_KEY = "br:paper";              // a choice made for this device only
  const isMode = (v: unknown): v is ThemeMode => typeof v === "string" && (THEME_MODES as string[]).includes(v);
  const isPaper = (v: unknown): v is PaperTone => typeof v === "string" && (PAPER_TONES as string[]).includes(v);
  const read = <T,>(key: string, ok: (v: unknown) => v is T): T | null => {
    try {
      const v: unknown = JSON.parse(localStorage.getItem(key) ?? "null");
      return ok(v) ? v : null;
    } catch { return null; }
  };
  const account = (): { theme?: unknown; paper?: unknown } =>
    (typeof ME !== "undefined" && ME ? ME as { theme?: unknown; paper?: unknown } : {});
  const readAccount = (): ThemeMode => { const v = account().theme; return isMode(v) ? v : "auto"; };
  const readAccountPaper = (): PaperTone => { const v = account().paper; return isPaper(v) ? v : "warm"; };
  const dark = window.matchMedia?.("(prefers-color-scheme: dark)");
  const apply = (mode: ThemeMode, paper: PaperTone): void => {
    const root = document.documentElement;
    if (mode === "auto") root.removeAttribute("data-theme");
    else root.dataset.theme = mode;
    // linen only changes the light colours: set while the page is light, so the dark schemes stay as they are
    const light = mode === "light" || ((mode === "auto" || mode === "auto-oled") && !dark?.matches);
    if (paper === "linen" && light) root.dataset.paper = "linen";
    else root.removeAttribute("data-paper");
    // the colour of the browser bar (Safari, installed app) follows the page background
    let meta = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]:not([media])');
    if (!meta) {
      meta = document.createElement("meta");
      meta.name = "theme-color";
      document.head.append(meta);
    }
    const bg = getComputedStyle(root).getPropertyValue("--bg").trim();
    if (bg) meta.content = bg;
  };
  const current = (): ThemeMode => read(KEY, isMode) ?? readAccount();
  const currentPaper = (): PaperTone => (read(KEY, isMode) ? read(PAPER_KEY, isPaper) ?? readAccountPaper() : readAccountPaper());
  const refresh = (): void => apply(current(), currentPaper());
  refresh();
  document.addEventListener("DOMContentLoaded", refresh);
  dark?.addEventListener("change", refresh);
  const keep = (key: string, value: string | null): void => {
    try {
      if (value === null) localStorage.removeItem(key);
      else localStorage.setItem(key, JSON.stringify(value));
    } catch { /* private mode: only this page view */ }
  };
  /** saves scheme and paper together where the user wants them: on this device, or in the account */
  async function save(mode: ThemeMode, paper: PaperTone, scope: "device" | "account"): Promise<void> {
    if (scope === "device") {
      keep(KEY, mode);
      keep(PAPER_KEY, paper);
      apply(mode, paper);
      return;
    }
    await api("PUT", "/api/auth/prefs", { theme: mode, paper });
    if (typeof ME !== "undefined" && ME) Object.assign(ME as object, { theme: mode, paper });
    keep(KEY, null);
    keep(PAPER_KEY, null);
    apply(mode, paper);
  }
  return {
    /** the scheme in use right now */
    mode: current,
    /** the paper of the light colours in use right now */
    paper: currentPaper,
    /** where the choice is kept */
    scope: (): "device" | "account" => (read(KEY, isMode) ? "device" : "account"),
    /** account = on every device (saved on the server), device = only here */
    set: (mode: ThemeMode, scope: "device" | "account"): Promise<void> => save(mode, currentPaper(), scope),
    setPaper: (paper: PaperTone, scope: "device" | "account"): Promise<void> => save(current(), paper, scope),
    /** a device-only choice is dropped; the account's scheme applies again */
    forgetDevice(): void {
      keep(KEY, null);
      keep(PAPER_KEY, null);
      apply(readAccount(), readAccountPaper());
    },
  };
})();
