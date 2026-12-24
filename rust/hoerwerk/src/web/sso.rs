//! Sign in with an OpenID Connect provider – Authelia, Authentik, Keycloak, Pocket ID, Zitadel, Kanidm & co.
//! (the protocol checks are in oidc.rs). Which Hörwerk account a sign-in belongs to is decided here:
//! * an identity (issuer + subject) is linked to one account – by the person themselves under "Konto" (signed in
//!   with their password), by the first sign-in when "Konten anlegen" is on, or – only if the admin turns it on – by
//!   the user name the provider sends;
//! * an e-mail address never links anything: at many providers people set it themselves.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::http::StatusCode;
use rusqlite::{OptionalExtension, params};
use serde_json::{Map, Value, json};

use super::{Reply, Req, error, field_error, json_reply};
use crate::accounts::token_hash;
use crate::app::App;
use crate::authlog;
use crate::http;
use crate::oidc::{self, Provider, TokenError};
use crate::text::{self, now, t};

const FLOW_COOKIE: &str = "hw_sso";
const FLOW_PATH: &str = "/api/auth/sso";
/// A sign-in at the provider has 10 minutes – then the browser starts again.
const FLOW_LIFE: f64 = 600.0;
/// Unfinished sign-ins kept at most (each is a few hundred bytes; a flood only pushes out the oldest).
const MAX_FLOWS: usize = 500;
/// Discovery document and keys are fetched again after an hour – and the keys at once for an unknown key id.
const CACHE_LIFE: f64 = 3600.0;
const KEYS_RETRY: f64 = 30.0;
const KEY: &str = "sso";

struct Flow {
    state: String,
    nonce: String,
    verifier: String,
    redirect_uri: String,
    next: String,
    /// linking: the account that asked (signed in), else a sign-in
    link: Option<i64>,
    issuer: String,
    created: f64,
}

#[derive(Default)]
struct Cache {
    provider: Option<(String, Provider, f64)>,
    keys: Option<(String, Value, f64)>,
    keys_fetched: f64,
}

static FLOWS: Mutex<Option<HashMap<String, Flow>>> = Mutex::new(None);
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// What the admin set under Einstellungen → Anmeldung.
#[derive(Clone, Default)]
pub struct Config {
    pub issuer: String,
    pub client_id: String,
    secret: String,
    pub name: String,
    pub create: bool,
    pub admin_group: String,
    pub allowed_group: String,
    pub match_name: bool,
    pub only: bool,
    /// switched off under Einstellungen: the details stay, so "Speichern & prüfen" switches it on again
    pub off: bool,
}

impl Config {
    pub fn load(app: &App) -> Config {
        let c = app.db.get(KEY).and_then(|v| v.as_object().cloned()).unwrap_or_default();
        let s = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
        let b = |k: &str| c.get(k).and_then(Value::as_bool).unwrap_or(false);
        Config {
            issuer: s("issuer"),
            client_id: s("client_id"),
            secret: s("client_secret"),
            name: s("name"),
            create: b("create"),
            admin_group: s("admin_group"),
            allowed_group: s("allowed_group"),
            match_name: b("match_name"),
            only: b("only"),
            off: b("off"),
        }
    }

    pub fn on(&self) -> bool {
        !self.off && !self.issuer.is_empty() && !self.client_id.is_empty()
    }

    fn save(&self, app: &App) -> bool {
        let saved = app.db.put(
            KEY,
            &json!({"issuer": self.issuer, "client_id": self.client_id, "client_secret": self.secret, "name": self.name,
                    "create": self.create, "admin_group": self.admin_group, "allowed_group": self.allowed_group,
                    "match_name": self.match_name, "only": self.only, "off": self.off}),
        );
        forget_cache();
        saved.is_ok()
    }

    /// The name on the button: what the admin wrote, else "SSO".
    pub fn label(&self) -> String {
        if self.name.is_empty() {
            "SSO".into()
        } else {
            self.name.clone()
        }
    }
}

/// For the login page and the password login: the button's name and whether only admins may still use a password.
pub fn offered(app: &App) -> Option<(String, bool)> {
    let c = Config::load(app);
    c.on().then(|| (c.label(), c.only))
}

fn lock_flows() -> std::sync::MutexGuard<'static, Option<HashMap<String, Flow>>> {
    FLOWS.lock().unwrap_or_else(|p| p.into_inner())
}

fn lock_cache() -> std::sync::MutexGuard<'static, Option<Cache>> {
    CACHE.lock().unwrap_or_else(|p| p.into_inner())
}

fn fetch_json(call: http::Call) -> Result<Value, String> {
    let r = call.timeout(10).no_redirect().limit(1 << 20).send()?;
    if !r.ok() {
        return Err(format!("HTTP {}", r.status));
    }
    r.json().ok_or_else(|| "no JSON".to_string())
}

/// The provider's discovery document (cached for an hour).
fn provider(cfg: &Config) -> Result<Provider, String> {
    if let Some((issuer, p, at)) = lock_cache().get_or_insert_default().provider.as_ref()
        && *issuer == cfg.issuer
        && now() - at < CACHE_LIFE
    {
        return Ok(p.clone());
    }
    let url = oidc::discovery_url(&cfg.issuer);
    let doc = fetch_json(http::get(&url).header("Accept", "application/json"))?;
    let p = oidc::parse_discovery(&cfg.issuer, &doc)?;
    lock_cache().get_or_insert_default().provider = Some((cfg.issuer.clone(), p.clone(), now()));
    Ok(p)
}

/// The provider's signing keys (cached for an hour; `fresh` fetches them again – at most every 30 seconds).
fn keys(p: &Provider, fresh: bool) -> Result<Value, String> {
    {
        let mut guard = lock_cache();
        let c = guard.get_or_insert_default();
        if let Some((uri, keys, at)) = c.keys.as_ref()
            && *uri == p.jwks_uri
            && now() - at < CACHE_LIFE
            && (!fresh || now() - c.keys_fetched < KEYS_RETRY)
        {
            return Ok(keys.clone());
        }
        c.keys_fetched = now();
    }
    let keys = fetch_json(http::get(&p.jwks_uri).header("Accept", "application/json"))?;
    if !keys.get("keys").is_some_and(Value::is_array) {
        return Err("the key set has no keys".into());
    }
    lock_cache().get_or_insert_default().keys = Some((p.jwks_uri.clone(), keys.clone(), now()));
    Ok(keys)
}

fn forget_cache() {
    *lock_cache() = None;
}

/// The document and the keys of an issuer, fetched afresh – to check it before it is taken.
async fn discover(issuer: String) -> Result<Provider, String> {
    tokio::task::spawn_blocking(move || {
        forget_cache();
        let p = provider(&Config {
            issuer,
            ..Config::default()
        })?;
        keys(&p, true)?;
        Ok(p)
    })
    .await
    .unwrap_or_else(|_| Err("intern".into()))
}

/// Why a provider cannot be used – for the usual slip (the address of the provider instead of the issuer) with
/// where the issuer lies at the common products.
fn unusable(reason: &str) -> String {
    if reason == "HTTP 404" || reason == "no JSON" || reason.starts_with("HTTP 30") {
        t(
            "Unter dieser Adresse antwortet kein OpenID-Connect-Anbieter ({reason}). Bei Authentik endet der Aussteller auf /application/o/…/, bei Keycloak auf /realms/…, bei Kanidm auf /oauth2/openid/…",
            &[("reason", reason)],
        )
    } else {
        t("Anbieter nicht nutzbar: {reason}", &[("reason", reason)])
    }
}

/// The issuer from a request, tidied – or why it is not one.
fn entered_issuer(req: &Req) -> Result<String, Reply> {
    let issuer = oidc::normalize_issuer(&req.str("issuer"));
    if issuer.is_empty() {
        return Err(field_error(
            "issuer",
            t(
                "Bitte den Aussteller angeben – die Adresse des Anbieters, z. B. https://auth.example.de",
                &[],
            ),
        ));
    }
    if !oidc::secure_url(&issuer) || issuer.contains('?') {
        return Err(field_error(
            "issuer",
            t(
                "Aussteller: bitte die https-Adresse des Anbieters angeben, z. B. https://auth.example.de",
                &[],
            ),
        ));
    }
    Ok(issuer)
}

/// Where the provider sends the browser back to – it must be registered there exactly like this.
pub fn redirect_uri(app: &App, req: &Req) -> String {
    let base = app
        .settings()
        .get("public_url")
        .and_then(Value::as_str)
        .map(crate::settings::public_url)
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| {
            let scheme = if req.https { "https" } else { "http" };
            format!("{scheme}://{}", req.conn["host"].as_str().unwrap_or("localhost"))
        });
    format!("{}{FLOW_PATH}/callback", base.trim_end_matches('/'))
}

/// Only a path of this site, never another address ("//evil", "/\evil", "https://…").
fn safe_next(next: &str) -> String {
    let ok = next.starts_with('/')
        && !next.starts_with("//")
        && !next.starts_with("/api/")
        && next.len() < 500
        && !next.chars().any(|c| c == '\\' || c.is_control());
    if ok { next.to_string() } else { "/".into() }
}

fn flow_cookie(https: bool, value: &str, life: f64) -> String {
    let mut c = format!(
        "{FLOW_COOKIE}={value}; Path={FLOW_PATH}; HttpOnly; SameSite=Lax; Max-Age={}",
        life as i64
    );
    if https {
        c.push_str("; Secure");
    }
    c
}

fn cookie_value(req: &Req, name: &str) -> String {
    req.cookies
        .split(';')
        .filter_map(|p| p.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_default()
}

fn see_other(location: &str, cookies: Vec<String>) -> Reply {
    let mut headers = vec![("location".to_string(), location.to_string())];
    headers.extend(cookies.into_iter().map(|c| ("set-cookie".to_string(), c)));
    Reply::Raw(
        StatusCode::SEE_OTHER,
        "text/plain; charset=utf-8",
        Bytes::new(),
        headers,
    )
}

/// A new sign-in: the flow kept here (by the hash of its cookie), the address of the provider's sign-in page.
// nothing of the request is held across the wait (its body is not shareable between threads)
async fn begin(
    app: &Arc<App>,
    redirect_uri: String,
    https: bool,
    next: String,
    link: Option<i64>,
) -> Result<(String, String), String> {
    let cfg = Config::load(app);
    if !cfg.on() {
        return Err(t("Die Anmeldung über einen Anbieter ist nicht eingerichtet", &[]));
    }
    let c2 = cfg.clone();
    let p = tokio::task::spawn_blocking(move || provider(&c2))
        .await
        .unwrap_or_else(|_| Err("intern".into()))
        .map_err(|e| {
            text::warn(
                "Anmeldung",
                &t(
                    "{name} nicht erreichbar: {reason}",
                    &[("name", &cfg.label()), ("reason", &e)],
                ),
            );
            t("{name} ist gerade nicht erreichbar", &[("name", &cfg.label())])
        })?;
    let id = oidc::random_token();
    let flow = Flow {
        state: oidc::random_token(),
        nonce: oidc::random_token(),
        verifier: oidc::random_token(),
        redirect_uri,
        next,
        link,
        issuer: cfg.issuer.clone(),
        created: now(),
    };
    let url = oidc::authorization_url(
        &p,
        &cfg.client_id,
        &flow.redirect_uri,
        &flow.state,
        &flow.nonce,
        &flow.verifier,
    );
    let mut guard = lock_flows();
    let flows = guard.get_or_insert_default();
    let ts = now();
    flows.retain(|_, f| ts - f.created < FLOW_LIFE);
    if flows.len() >= MAX_FLOWS
        && let Some(oldest) = flows
            .iter()
            .min_by(|a, b| a.1.created.total_cmp(&b.1.created))
            .map(|(k, _)| k.clone())
    {
        flows.remove(&oldest);
    }
    flows.insert(token_hash(&id), flow);
    Ok((url, flow_cookie(https, &id, FLOW_LIFE)))
}

/// GET /api/auth/sso/start – the button on the login page: on to the provider.
pub async fn start(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let next = safe_next(req.query.get("next").map_or("/", String::as_str));
    match begin(&app, redirect_uri(&app, &req), req.https, next, None).await {
        Ok((url, cookie)) => see_other(&url, vec![cookie]),
        Err(_) => see_other("/login?sso_error=unreachable", vec![]),
    }
}

/// POST /api/auth/sso/link – "Mit … verbinden" under Konto: the same sign-in, it links instead of signing in.
pub async fn link_start(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    match begin(
        &app,
        redirect_uri(&app, &req),
        req.https,
        "/account".into(),
        Some(req.user_id()),
    )
    .await
    {
        Ok((url, cookie)) => Reply::Json(StatusCode::OK, json!({"url": url}), vec![("set-cookie".into(), cookie)]),
        Err(e) => error(400, e),
    }
}

/// DELETE /api/auth/sso/link – unlink the own account (not one the provider made: it has no password to sign in).
pub async fn unlink(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let uid = req.user_id();
    if link_of(&app, uid).is_some_and(|l| l.1) {
        return error(
            400,
            t(
                "Dieses Konto wurde bei der ersten Anmeldung angelegt und hat kein eigenes Passwort – ein Admin kann eines setzen",
                &[],
            ),
        );
    }
    let gone = app
        .db
        .lock()
        .execute("DELETE FROM sso_links WHERE user_id=?", [uid])
        .unwrap_or(0);
    authlog::event("sso_unlinked", &[("user", &req.user_name()), ("ip", &req.ip)]);
    json_reply(json!({"ok": true, "removed": gone}))
}

/// DELETE /api/users/{uid}/sso – an admin takes the link away (a wrong link, a person who left).
pub async fn user_unlink(app: Arc<App>, req: Req, params: HashMap<String, String>) -> Reply {
    let Some(uid) = params.get("uid").and_then(|v| v.parse::<i64>().ok()) else {
        return error(404, t("Nicht gefunden", &[]));
    };
    let gone = app
        .db
        .lock()
        .execute("DELETE FROM sso_links WHERE user_id=?", [uid])
        .unwrap_or(0);
    authlog::event(
        "sso_unlinked",
        &[("user", &uid.to_string()), ("by", &req.user_name()), ("ip", &req.ip)],
    );
    json_reply(json!({"ok": true, "removed": gone}))
}

/// Whether an account is linked, and whether the provider made it.
pub fn link_of(app: &App, uid: i64) -> Option<(String, bool)> {
    app.db
        .lock()
        .query_row(
            "SELECT issuer, made FROM sso_links WHERE user_id=? LIMIT 1",
            [uid],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0)),
        )
        .optional()
        .ok()
        .flatten()
}

/// The accounts that are linked, and whether the provider made them (for the account list).
pub fn linked_ids(app: &App) -> HashMap<i64, bool> {
    let c = app.db.lock();
    let Ok(mut st) = c.prepare("SELECT user_id, MAX(made) FROM sso_links GROUP BY user_id") else {
        return HashMap::new();
    };
    st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? != 0)))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

enum Outcome {
    SignIn {
        uid: i64,
        name: String,
        second_factor: bool,
    },
    Linked,
}

/// A sign-in that did not work: the reason in the log, a short code for the login page (no text from outside on it).
fn failed(req: &Req, code: &str, why: &str) -> Reply {
    failed_to(req, "/login", code, why)
}

/// The same, back to the page the sign-in began on (linking: "Konto" – the login page would just pass on).
fn failed_to(req: &Req, page: &str, code: &str, why: &str) -> Reply {
    let why: String = why.chars().filter(|c| !c.is_control()).take(300).collect();
    authlog::event(
        "login_failed",
        &[("ip", &req.ip), ("reason", &format!("sso_{code}")), ("detail", &why)],
    );
    text::warn(
        "Anmeldung",
        &t(
            "Anmeldung über den Anbieter abgelehnt ({code}): {reason}",
            &[("code", code), ("reason", &why)],
        ),
    );
    see_other(
        &format!("{page}?sso_error={code}"),
        vec![flow_cookie(req.https, "", 0.0)],
    )
}

/// GET /api/auth/sso/callback – the provider sends the browser back with a code.
pub async fn callback(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let q = |k: &str| req.query.get(k).cloned().unwrap_or_default();
    let id = cookie_value(&req, FLOW_COOKIE);
    let flow = if id.is_empty() {
        None
    } else {
        lock_flows().get_or_insert_default().remove(&token_hash(&id))
    };
    let Some(flow) = flow.filter(|f| now() - f.created < FLOW_LIFE) else {
        return failed(&req, "expired", "no or expired sign-in for this browser");
    };
    let page = if flow.link.is_some() { "/account" } else { "/login" };
    // the answer must belong to the sign-in this browser started (login CSRF, injected codes)
    if !oidc::same(&q("state"), &flow.state) {
        return failed_to(&req, page, "state", "state does not match");
    }
    if !q("error").is_empty() {
        let code = if q("error") == "access_denied" {
            "denied"
        } else {
            "provider"
        };
        return failed_to(&req, page, code, &format!("{}: {}", q("error"), q("error_description")));
    }
    let cfg = Config::load(&app);
    if !cfg.on() || cfg.issuer != flow.issuer {
        return failed_to(&req, page, "config", "the provider was changed during the sign-in");
    }
    let (app2, iss, code) = (app.clone(), q("iss"), q("code"));
    let (link, next) = (flow.link, flow.next.clone());
    let result = tokio::task::spawn_blocking(move || finish(&app2, &cfg, &flow, &iss, &code))
        .await
        .unwrap_or_else(|_| Err(("failed".into(), "intern".into())));
    let outcome = match result {
        Ok(o) => o,
        Err((code, why)) => return failed_to(&req, page, &code, &why),
    };
    let clear = flow_cookie(req.https, "", 0.0);
    match outcome {
        Outcome::Linked => {
            authlog::event(
                "sso_linked",
                &[("user", &link.unwrap_or(0).to_string()), ("ip", &req.ip)],
            );
            see_other("/account?sso=linked", vec![clear])
        }
        Outcome::SignIn {
            uid,
            second_factor: true,
            ..
        } => {
            // the provider saw only a password, the account has its own second factor: it is asked as well
            let ticket = super::api::new_ticket(&app, uid, true);
            let next = percent_encoding::utf8_percent_encode(&next, percent_encoding::NON_ALPHANUMERIC).to_string();
            see_other(&format!("/login#sso_totp={ticket}&next={next}"), vec![clear])
        }
        Outcome::SignIn { uid, name, .. } => {
            let Some(token) = app.accounts.start_session(&app.db, uid, true, &req.ip, &req.agent) else {
                return failed(&req, "failed", "session could not be stored");
            };
            authlog::event("login_ok", &[("user", &name), ("ip", &req.ip), ("via", "sso")]);
            see_other(&next, vec![clear, super::api::cookie(req.https, &token, true)])
        }
    }
}

type Fail = (String, String);

fn fail<T>(code: &str, why: impl Into<String>) -> Result<T, Fail> {
    Err((code.to_string(), why.into()))
}

/// Code → tokens → checked claims → account (runs off the async threads: network and scrypt).
fn finish(app: &App, cfg: &Config, flow: &Flow, iss: &str, code: &str) -> Result<Outcome, Fail> {
    let p = provider(cfg).or_else(|e| fail("unreachable", e))?;
    // RFC 9207: an answer from another provider (mix-up) is refused
    if (!iss.is_empty() && iss != p.issuer) || (iss.is_empty() && p.iss_parameter) {
        return fail("issuer", format!("answer names the issuer {iss:?}"));
    }
    if code.is_empty() || code.len() > 4096 {
        return fail("provider", "no code");
    }
    let (form, headers) = oidc::token_request(
        &p,
        &cfg.client_id,
        &cfg.secret,
        code,
        &flow.redirect_uri,
        &flow.verifier,
    );
    let mut call = http::post(&p.token_endpoint).body("application/x-www-form-urlencoded", form.into_bytes());
    for (k, v) in &headers {
        call = call.header(k, v);
    }
    let r = call
        .timeout(15)
        .no_redirect()
        .limit(1 << 20)
        .send()
        .or_else(|e| fail("unreachable", e))?;
    let tokens = r.json().unwrap_or(Value::Null);
    if !r.ok() {
        let why = tokens.get("error").and_then(Value::as_str).unwrap_or("");
        return fail("token", format!("token endpoint: HTTP {} {why}", r.status));
    }
    let id_token = tokens.get("id_token").and_then(Value::as_str).unwrap_or("");
    if id_token.is_empty() {
        return fail("token", "no ID token (is the scope openid allowed for this client?)");
    }
    let want = oidc::Expect {
        issuer: &p.issuer,
        client_id: &cfg.client_id,
        nonce: &flow.nonce,
        now: now(),
    };
    let mut claims =
        match oidc::verify_id_token(id_token, &keys(&p, false).or_else(|e| fail("unreachable", e))?, &want) {
            Err(TokenError::UnknownKey) => {
                oidc::verify_id_token(id_token, &keys(&p, true).or_else(|e| fail("unreachable", e))?, &want)
            }
            other => other,
        }
        .map_err(|e| ("token".to_string(), format!("ID token: {e:?}")))?;
    // Authelia (and others) put name, e-mail and groups only into the userinfo answer. A request that fails is no
    // answer without them: going on would take the admin rights away or make an account under a stand-in name.
    let access = tokens.get("access_token").and_then(Value::as_str).unwrap_or("");
    if !p.userinfo_endpoint.is_empty() {
        match userinfo(&p, access) {
            Ok(info) => {
                // the same person, or nothing of it (OpenID Connect Core 5.3.2)
                if info.get("sub") != claims.get("sub") {
                    return fail("token", "userinfo is about another subject");
                }
                for (k, v) in info {
                    claims.entry(k).or_insert(v);
                }
            }
            Err(e) => {
                let sub = claims.get("sub").and_then(Value::as_str).unwrap_or("").trim();
                let known = flow.link.is_some() || linked_user(app, &p.issuer, sub).is_some();
                if !id_token_suffices(cfg, &claims, known) {
                    return fail("unreachable", format!("userinfo: {e}"));
                }
            }
        }
    }
    let uid = account_for(app, cfg, &p.issuer, &claims, flow.link)?;
    let Some(uid) = uid else { return Ok(Outcome::Linked) };
    let user = app
        .accounts
        .get(&app.db, uid)
        .ok_or_else(|| ("nouser".to_string(), "account vanished".to_string()))?;
    if user["disabled"] == true {
        return fail("disabled", "account is locked");
    }
    let _ = app
        .db
        .lock()
        .execute("UPDATE users SET last_login=? WHERE id=?", params![now(), uid]);
    Ok(Outcome::SignIn {
        uid,
        name: user["name"].as_str().unwrap_or("").to_string(),
        second_factor: user["totp"] == true && !oidc::strong_auth(&claims),
    })
}

fn userinfo(p: &Provider, access: &str) -> Result<Map<String, Value>, String> {
    if access.is_empty() {
        return Err("no access token".into());
    }
    let call = http::get(&p.userinfo_endpoint)
        .header("Authorization", &format!("Bearer {access}"))
        .header("Accept", "application/json");
    match fetch_json(call)? {
        Value::Object(info) => Ok(info),
        _ => Err("not an object".into()),
    }
}

/// The names the provider may give the person, the first one counts.
fn wanted_name(claims: &Map<String, Value>) -> String {
    ["preferred_username", "nickname", "name"]
        .iter()
        .filter_map(|k| claims.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .find(|n| !n.is_empty())
        .unwrap_or("")
        .to_string()
}

/// Whether the ID token alone carries all the settings ask about: the groups when a group is named, and a name
/// unless the account is known already.
fn id_token_suffices(cfg: &Config, claims: &Map<String, Value>, known: bool) -> bool {
    let groups_needed = !cfg.admin_group.is_empty() || !cfg.allowed_group.is_empty();
    (known || !wanted_name(claims).is_empty()) && (!groups_needed || claims.contains_key("groups"))
}

/// The account this identity is linked to.
fn linked_user(app: &App, issuer: &str, sub: &str) -> Option<i64> {
    app.db
        .lock()
        .query_row(
            "SELECT user_id FROM sso_links WHERE issuer=? AND subject=?",
            params![issuer, sub],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
}

/// The account of these claims (None: linked to the account that asked). Creates one if that is switched on.
fn account_for(
    app: &App,
    cfg: &Config,
    issuer: &str,
    claims: &Map<String, Value>,
    link: Option<i64>,
) -> Result<Option<i64>, Fail> {
    let s = |k: &str| claims.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let sub = s("sub");
    let groups = oidc::groups(claims);
    if !cfg.allowed_group.is_empty() && !groups.contains(&cfg.allowed_group) {
        return fail("group", format!("not in the group {:?}", cfg.allowed_group));
    }
    let linked = linked_user(app, issuer, &sub);
    let add_link = |uid: i64, made: bool| -> Result<(), Fail> {
        app.db
            .lock()
            .execute(
                "INSERT INTO sso_links(issuer, subject, user_id, created, made) VALUES(?,?,?,?,?)",
                params![issuer, sub, uid, now(), i64::from(made)],
            )
            .map(|_| ())
            .map_err(|e| ("failed".to_string(), e.to_string()))
    };
    if let Some(me) = link {
        return match linked {
            Some(other) if other != me => fail("taken", "this identity belongs to another account"),
            Some(_) => Ok(None),
            None => add_link(me, false).map(|_| None),
        };
    }
    let wanted_name = wanted_name(claims);
    let uid = match linked {
        Some(uid) => uid,
        None => {
            let by_name = if cfg.match_name && !wanted_name.is_empty() {
                app.accounts.by_name(&app.db, &wanted_name)
            } else {
                None
            };
            match by_name {
                // an account that is linked to another identity already is never taken over by the name alone
                Some(u) if link_of(app, u["id"].as_i64().unwrap_or(0)).is_none() => {
                    let uid = u["id"].as_i64().unwrap_or(0);
                    add_link(uid, false)?;
                    uid
                }
                _ if cfg.create => {
                    let uid = create_account(app, cfg, &wanted_name, &s("email"), &groups)?;
                    add_link(uid, true)?;
                    uid
                }
                _ => {
                    return fail(
                        "nouser",
                        format!("no account for {wanted_name:?} – link it under Konto first"),
                    );
                }
            }
        }
    };
    // the provider's group decides who is an admin – if one is named (the last admin always stays)
    if !cfg.admin_group.is_empty() {
        let role = if groups.contains(&cfg.admin_group) {
            "admin"
        } else {
            "user"
        };
        let mut change = Map::new();
        change.insert("role".into(), json!(role));
        if let Err(e) = app.accounts.update(&app.db, uid, &change) {
            text::warn("Anmeldung", &e);
        }
    }
    Ok(Some(uid))
}

/// A random password the rules accept for this name: drawn again while it holds the name (a short name such as
/// "max" is in a few of every thousand) or anything else the rules refuse.
fn usable_password(name: &str, mut draw: impl FnMut() -> String) -> String {
    let mut pw = draw();
    for _ in 0..100 {
        if crate::accounts::password_problems(&pw, name).is_empty() {
            break;
        }
        pw = draw();
    }
    pw
}

/// A new account for someone the provider knows: a free name, a random password nobody knows, family rights.
fn create_account(app: &App, cfg: &Config, wanted: &str, email: &str, groups: &[String]) -> Result<i64, Fail> {
    let base: String = {
        let raw = if wanted.is_empty() {
            email.split('@').next().unwrap_or("")
        } else {
            wanted
        };
        raw.chars()
            .filter(|c| !c.is_control())
            .take(30)
            .collect::<String>()
            .trim()
            .to_string()
    };
    let base = if base.is_empty() { "user".to_string() } else { base };
    let name = (1..100)
        .map(|n| if n == 1 { base.clone() } else { format!("{base}{n}") })
        .find(|n| app.accounts.by_name(&app.db, n).is_none())
        .ok_or_else(|| ("failed".to_string(), "no free name".to_string()))?;
    let role = if !cfg.admin_group.is_empty() && groups.contains(&cfg.admin_group) {
        "admin"
    } else {
        "user"
    };
    let password = usable_password(&name, || format!("{}{}", oidc::random_token(), oidc::random_token()));
    let user = app
        .accounts
        .create(&app.db, &name, &password, role, &json!({}), &Value::Null)
        .map_err(|e| ("failed".to_string(), e))?;
    let uid = user["id"].as_i64().unwrap_or(0);
    let origin: String = t("Anmeldung über {name}", &[("name", &cfg.label())])
        .chars()
        .take(80)
        .collect();
    let _ = app
        .db
        .lock()
        .execute("UPDATE users SET origin=? WHERE id=?", params![origin, uid]);
    authlog::event("sso_account_created", &[("user", &name)]);
    Ok(uid)
}

/// GET /api/sso – the settings (the client secret only as "set").
pub async fn settings_get(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    json_reply(public_config(&app, &redirect_uri(&app, &req)))
}

fn public_config(app: &App, redirect: &str) -> Value {
    let c = Config::load(app);
    json!({"issuer": c.issuer, "client_id": c.client_id, "secret_set": !c.secret.is_empty(), "name": c.name,
           "create": c.create, "admin_group": c.admin_group, "allowed_group": c.allowed_group,
           "match_name": c.match_name, "only": c.only, "configured": c.on(), "off": c.off,
           "redirect_uri": redirect, "linked": linked_ids(app).len()})
}

/// PUT /api/sso – save and switch on; a provider is only taken when its discovery document and keys can be read
/// and are sound. `{"off": true}` switches off and keeps the details, `{"off": true, "forget": true}` drops them.
/// (Links of accounts to the provider stay either way – they count again once the same provider is set up.)
pub async fn settings_put(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let old = Config::load(&app);
    let redirect = redirect_uri(&app, &req);
    if req.get("off").as_bool() == Some(true) {
        let cfg = if req.get("forget").as_bool() == Some(true) {
            Config::default()
        } else {
            Config { off: true, ..old }
        };
        if !cfg.save(&app) {
            return error(500, t("Konnte nicht gespeichert werden", &[]));
        }
        return json_reply(public_config(&app, &redirect));
    }
    let issuer = match entered_issuer(&req) {
        Ok(i) => i,
        Err(reply) => return reply,
    };
    // the page asks this before it saves: would the other provider's address delete the saved secret?
    if req.get("preview").as_bool() == Some(true) {
        let lost = !old.secret.is_empty()
            && req.str("client_secret").trim().is_empty()
            && http::origin(&issuer) != http::origin(&old.issuer);
        let dropped: &[&str] = if lost { &["SSO"] } else { &[] };
        return json_reply(json!({"dropped": dropped}));
    }
    // everything read from the request before the provider is asked (the request does not cross the await)
    let mut cfg = {
        let s = |k: &str| req.str(k).trim().to_string();
        let b = |k: &str| req.get(k).as_bool().unwrap_or(false);
        Config {
            issuer: issuer.clone(),
            client_id: s("client_id"),
            secret: s("client_secret"),
            name: s("name").chars().take(40).collect(),
            create: b("create"),
            admin_group: s("admin_group").chars().take(200).collect(),
            allowed_group: s("allowed_group").chars().take(200).collect(),
            match_name: b("match_name"),
            only: b("only"),
            off: false,
        }
    };
    if cfg.client_id.is_empty() || cfg.client_id.len() > 255 {
        return field_error("client_id", t("Bitte die Client-ID angeben", &[]));
    }
    let p = match discover(issuer).await {
        Ok(p) => p,
        Err(e) => return field_error("issuer", unusable(&e)),
    };
    // the document's spelling (with or without the slash at the end) – what every ID token carries
    cfg.issuer = p.issuer;
    // the secret stays when it is not entered again – but never goes to another server
    if cfg.secret.is_empty() && http::origin(&cfg.issuer) == http::origin(&old.issuer) {
        cfg.secret = old.secret.clone();
    }
    if !cfg.save(&app) {
        return error(500, t("Konnte nicht gespeichert werden", &[]));
    }
    json_reply(public_config(&app, &redirect))
}

/// POST /api/sso/check – looks the issuer up while it is being entered: its spelling in the document, which
/// product it is (for the name on the button) and, at Kanidm, the client ID. Nothing is saved.
pub async fn check(_app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let issuer = match entered_issuer(&req) {
        Ok(i) => i,
        Err(reply) => return reply,
    };
    match discover(issuer).await {
        Ok(p) => {
            json_reply(json!({"issuer": p.issuer, "product": oidc::product(&p), "client_id": oidc::client_id_hint(&p)}))
        }
        Err(e) => field_error("issuer", unusable(&e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_own_paths_are_followed_after_the_sign_in() {
        assert_eq!(safe_next("/requests"), "/requests");
        assert_eq!(safe_next("/settings/users"), "/settings/users");
        for bad in [
            "//evil.example",
            "/\\evil.example",
            "https://evil.example",
            "",
            "/api/auth/logout",
            "/x\ny",
        ] {
            assert_eq!(safe_next(bad), "/", "{bad:?}");
        }
    }
    #[test]
    fn the_random_password_of_a_new_account_passes_the_rules_for_its_name() {
        // a random password that holds the name ("…xMaX…" for "max") is refused by the rules – the sign-in failed
        let mut drawn = vec!["Ab1-xMaXq7Zk0pLw9sTn".to_string(), "Ab1-q7Zk0pLw9sTnVr8y".to_string()].into_iter();
        let pw = usable_password("max", || drawn.next().unwrap_or_default());
        assert_eq!(pw, "Ab1-q7Zk0pLw9sTnVr8y");
        assert!(crate::accounts::password_problems(&pw, "max").is_empty());
        for name in ["max", "Eva", "ann", "x"] {
            let pw = usable_password(name, || format!("{}{}", oidc::random_token(), oidc::random_token()));
            assert!(crate::accounts::password_problems(&pw, name).is_empty(), "{name}: {pw}");
        }
    }

    #[test]
    fn going_on_without_userinfo_only_when_the_id_token_says_it_all() {
        let claims = |v: Value| v.as_object().cloned().unwrap();
        let plain = Config::default();
        let groups = Config {
            admin_group: "chefs".into(),
            ..Config::default()
        };
        let bare = claims(json!({"sub": "x"}));
        let named = claims(json!({"sub": "x", "preferred_username": "Lotte"}));
        let full = claims(json!({"sub": "x", "name": "Lotte", "groups": []}));
        assert!(!id_token_suffices(&plain, &bare, false));
        assert!(id_token_suffices(&plain, &bare, true));
        assert!(id_token_suffices(&plain, &named, false));
        assert!(!id_token_suffices(&groups, &named, true));
        assert!(id_token_suffices(&groups, &full, false));
    }
}
