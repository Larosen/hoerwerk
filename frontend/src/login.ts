"use strict";
// ------------------------------------------------------------------------- //
// Login page: sign in, or create the first admin account
// ------------------------------------------------------------------------- //
interface AuthStatus { setup: boolean; setup_code: boolean; user: { name: string } | null; sso?: { name: string; only: boolean } | null }

/** Why a sign-in through the provider did not work – the server sends only a short code, never text from outside. */
const SSO_ERRORS: Record<string, () => string> = {
  expired: () => t("Die Anmeldung hat zu lange gedauert oder wurde in einem anderen Fenster begonnen – bitte noch einmal."),
  denied: () => t("Die Anmeldung wurde beim Anbieter abgebrochen."),
  nouser: () => t("Zu diesem Konto beim Anbieter gibt es hier noch kein Hörwerk-Konto. Melde dich einmal mit Passwort an und verbinde es unter „Konto“ – oder frag den Admin."),
  group: () => t("Dein Konto beim Anbieter ist für Hörwerk nicht freigegeben."),
  disabled: () => t("Dieses Konto ist gesperrt."),
  taken: () => t("Dieses Konto beim Anbieter ist schon mit einem anderen Hörwerk-Konto verbunden."),
  unreachable: () => t("Der Anmeldedienst ist gerade nicht erreichbar – bitte später noch einmal."),
};

function ssoError(code: string): string {
  return SSO_ERRORS[code]?.() || t("Die Anmeldung über den Anbieter hat nicht geklappt – die Einzelheiten stehen im Protokoll.");
}

function showError(text: string): void {
  const box = $("#loginError");
  box.textContent = text;
  box.hidden = !text;
}

let ticket = "";

/** Where to go after signing in: the page that was asked for – only own pages, never another site. */
function nextPage(): string {
  const next = new URLSearchParams(location.search).get("next") || ssoNext || "";
  // a page of this app (the server sent the bookmark here and checks it again): never another site, never the API
  // (with the one detail a link may ask for: "/books?job=…" of a push message; anything else is left out)
  const m = /^(\/(?!api\/)[a-z]+(?:\/[a-z0-9]{1,20})?)(\?(?:job|id|issue)=[A-Za-z0-9_-]{1,40})?(?:[?&].*)?$/.exec(next);
  return m ? m[1] + (m[2] || "") : "/";
}

let ssoNext = "";

async function submitForm(form: HTMLFormElement, url: string, body: Record<string, unknown>): Promise<void> {
  const btn = form.querySelector<HTMLButtonElement>("button[type=submit]");
  if (btn) btn.disabled = true;
  showError("");
  try {
    const res = await api<{ ok: boolean; totp?: boolean; ticket?: string }>("POST", url, body);
    if (res.totp && res.ticket) {
      // password right – now the code from the authenticator app
      ticket = res.ticket;
      form.hidden = true;
      const totp = $<HTMLFormElement>("#totpForm");
      totp.hidden = false;
      field(totp, "code").focus();
      return;
    }
    location.replace(nextPage());
  } catch (e) {
    showError(errMsg(e));
    // a wrong sign-in password is cleared; on the invitation and setup forms what was typed stays (twice, as typed)
    const pw = form.querySelector<HTMLInputElement>("input[type=password]");
    if (pw && form.id === "loginForm") { pw.value = ""; pw.focus(); }
  } finally { if (btn) btn.disabled = false; }
}

/** /invite/<token>: the invited person picks name and password and is signed in right away. */
async function initInvite(token: string): Promise<void> {
  const form = $<HTMLFormElement>("#inviteForm");
  const url = `/api/invite/${encodeURIComponent(token)}`;
  try {
    const inv = await api<{ ok: boolean; note: string; expires: number | null }>("GET", url);
    $("#inviteNote").textContent = inv.expires
      ? t("Der Link gilt bis {date}.", { date: new Date(inv.expires * 1000).toLocaleDateString(LOCALE, { dateStyle: "long" }) }) : "";
  } catch (e) { showError(errMsg(e)); $("#inviteGoneHint").hidden = false; return; }
  form.hidden = false;
  attachPasswordRules(field(form, "password"), () => field(form, "name").value);
  field(form, "name").focus();
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    if (field(form, "password").value !== field(form, "password2").value) { showError(t("Die Passwörter stimmen nicht überein")); return; }
    submitForm(form, url, { name: field(form, "name").value, password: field(form, "password").value });
  });
}

async function initLogin(): Promise<void> {
  const invite = location.pathname.match(/^\/invite\/([A-Za-z0-9_-]{20,64})$/);
  if (invite) { initInvite(invite[1]); return; }
  if (location.pathname.startsWith("/invite/")) {         // a broken or shortened link
    showError(t("Diese Einladung gilt nicht (mehr). Bitte frag nach einem neuen Link."));
    $("#inviteGoneHint").hidden = false;
    return;
  }
  let st: AuthStatus;
  try { st = await api<AuthStatus>("GET", "/api/auth/status"); } catch (e) { showError(errMsg(e)); return; }
  if (st.user) { location.replace(nextPage()); return; }
  const login = $<HTMLFormElement>("#loginForm");
  const setup = $<HTMLFormElement>("#setupForm");
  const totp = $<HTMLFormElement>("#totpForm");
  login.hidden = st.setup;
  setup.hidden = !st.setup;
  $("#setupCodeRow").hidden = !st.setup_code;
  if (st.setup) attachPasswordRules(field(setup, "password"), () => field(setup, "name").value);
  if (st.setup) field(setup, "name").focus(); else field(login, "name").focus();
  const sso = st.sso;
  if (sso && !st.setup) {
    // the provider's button first; "only via the provider": the password form waits behind a link (for admins)
    $("#ssoBox").hidden = false;
    $("#ssoName").textContent = sso.name;
    const next = new URLSearchParams(location.search).get("next");
    if (next) $<HTMLAnchorElement>("#ssoBtn").href = "/api/auth/sso/start?next=" + encodeURIComponent(next);
    if (sso.only) {
      login.hidden = true;
      $("#ssoOr").hidden = true;
      const more = $("#ssoPassword");
      more.hidden = false;
      more.addEventListener("click", () => { login.hidden = false; more.hidden = true; field(login, "name").focus(); });
    }
    $("#ssoBtn").focus();
  }
  const error = new URLSearchParams(location.search).get("sso_error");
  if (error) showError(ssoError(error));
  else if (new URLSearchParams(location.search).get("expired")) {
    showError(t("Deine Anmeldung ist abgelaufen oder wurde beendet – bitte neu anmelden. Nicht gespeicherte Eingaben sind verloren."));
  }
  // back from the provider, the account has its own second factor and the provider saw only a password
  const hash = new URLSearchParams(location.hash.slice(1));
  if (hash.get("sso_totp")) {
    ticket = hash.get("sso_totp") || "";
    ssoNext = hash.get("next") || "";
    history.replaceState(null, "", location.pathname);
    login.hidden = true;
    $("#ssoBox").hidden = true;
    totp.hidden = false;
    field(totp, "code").focus();
  }

  login.addEventListener("submit", (e) => {
    e.preventDefault();
    submitForm(login, "/api/auth/login", {
      name: field(login, "name").value, password: field(login, "password").value, remember: field(login, "remember").checked,
    });
  });
  totp.addEventListener("submit", (e) => {
    e.preventDefault();
    submitForm(totp, "/api/auth/login/totp", { ticket, code: field(totp, "code").value.replace(/\s/g, "") });
  });
  setup.addEventListener("submit", (e) => {
    e.preventDefault();
    if (field(setup, "password").value !== field(setup, "password2").value) { showError(t("Die Passwörter stimmen nicht überein")); return; }
    submitForm(setup, "/api/auth/setup", {
      name: field(setup, "name").value, password: field(setup, "password").value, code: field(setup, "code").value,
    });
  });
}

initLogin();
