//! The API: the route table comes from contract/routes.json (method, path, who may call it). Every route exists
//! with its access rule from the start; those not built in Rust yet answer 501 – after the same checks.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::http::{Method, StatusCode};
use serde_json::{Map, Value, json};

use super::{Reply, Req, error, field_error, json_reply};
use crate::accounts::{SESSION_LONG, me};
use crate::app::App;
use crate::authlog;
use crate::settings::Refused;
use crate::text::{self, t};

type Handler = fn(Arc<App>, Req, HashMap<String, String>) -> Pin<Box<dyn Future<Output = Reply> + Send>>;

pub struct Route {
    pub method: Method,
    pub parts: Vec<String>,
    pub access: String,
    pub raw_body: bool,
    pub handler: Handler,
}

macro_rules! h {
    ($f:path) => {
        |app, req, params| Box::pin($f(app, req, params))
    };
}

fn handler_for(method: &str, path: &str) -> Handler {
    match (method, path) {
        ("GET", "/api/health") => h!(super::system::health),
        ("GET", "/api/metrics") => h!(super::metrics::metrics),
        ("GET", "/api/auth/status") => h!(auth_status),
        ("POST", "/api/auth/setup") => h!(setup),
        ("POST", "/api/auth/login") => h!(login),
        ("POST", "/api/auth/logout") => h!(logout),
        ("GET", "/api/auth/me") => h!(auth_me),
        ("POST", "/api/auth/password") => h!(password),
        ("POST", "/api/auth/sessions/end") => h!(sessions_end),
        ("GET", "/api/auth/prefs") => h!(prefs_get),
        ("PUT", "/api/auth/prefs") => h!(prefs_put),
        ("POST", "/api/auth/prefs/hidden") => h!(prefs_hidden),
        ("GET", "/api/users") => h!(users_list),
        ("POST", "/api/users") => h!(users_create),
        ("PUT", "/api/users/{uid}") => h!(users_update),
        ("DELETE", "/api/users/{uid}") => h!(users_delete),
        ("GET", "/api/users/{uid}/purge") => h!(users_purge_plan),
        ("GET", "/api/abs/orphans") => h!(super::library::abs_orphans),
        ("POST", "/api/abs/orphans") => h!(super::library::abs_orphans_remove),
        ("POST", "/api/abs/scan") => h!(super::library::abs_scan),
        ("GET", "/api/audit") => h!(audit),
        ("GET", "/api/security/blocked") => h!(blocked_list),
        ("DELETE", "/api/security/blocked") => h!(blocked_lift),
        ("GET", "/api/settings") => h!(settings_get),
        ("GET", "/api/settings/export") => h!(super::transfer::export),
        ("POST", "/api/settings/import") => h!(super::transfer::import),
        ("PUT", "/api/settings") => h!(settings_put),
        ("GET", "/api/logs") => h!(logs),
        ("GET", "/api/events") => h!(events),
        ("GET", "/api/system") => h!(super::system::system),
        ("GET", "/api/invites") => h!(invites_list),
        ("POST", "/api/invites") => h!(invites_create),
        ("POST", "/api/invites/{iid}/revoke") => h!(invites_revoke),
        ("DELETE", "/api/invites/{iid}") => h!(invites_delete),
        ("GET", "/api/invite/{token}") => h!(invite_check),
        ("POST", "/api/invite/{token}") => h!(invite_accept),
        ("GET", "/api/sources") => h!(super::requests::sources_get),
        ("POST", "/api/sources/prowlarr") => h!(super::requests::sources_prowlarr),
        ("PUT", "/api/sources") => h!(super::requests::sources_put),
        ("POST", "/api/sources/test") => h!(super::requests::sources_test),
        ("GET", "/api/downloads") => h!(super::requests::downloads),
        ("POST", "/api/downloads/clear") => h!(super::requests::downloads_clear),
        ("GET", "/api/follows") => h!(super::follows::list),
        ("POST", "/api/follows") => h!(super::follows::add),
        ("POST", "/api/follows/works") => h!(super::follows::works),
        ("PUT", "/api/follows/{fid}") => h!(super::follows::update),
        ("DELETE", "/api/follows/{fid}") => h!(super::follows::remove),
        ("GET", "/api/requests") => h!(super::requests::list),
        ("POST", "/api/requests") => h!(super::requests::create),
        ("GET", "/api/requests/keys") => h!(super::requests::keys),
        ("POST", "/api/requests/series") => h!(super::requests::create_series),
        ("GET", "/api/requests/{rid}") => h!(super::requests::one),
        ("DELETE", "/api/requests/{rid}") => h!(super::requests::withdraw),
        ("POST", "/api/requests/{rid}/approve") => h!(super::requests::approve),
        ("POST", "/api/requests/{rid}/decline") => h!(super::requests::decline),
        ("POST", "/api/requests/{rid}/retry") => h!(super::requests::retry),
        ("POST", "/api/requests/{rid}/releases") => h!(super::requests::releases),
        ("POST", "/api/requests/{rid}/grab") => h!(super::requests::grab),
        ("POST", "/api/requests/{rid}/nzb") => h!(super::requests::nzb),
        ("POST", "/api/requests/{rid}/block") => h!(super::requests::block),
        ("GET", "/api/stats") => h!(super::requests::stats),
        ("GET", "/api/stats/accounts/{uid}") => h!(super::requests::stats_account),
        ("GET", "/api/notify") => h!(super::requests::notify_get),
        ("PUT", "/api/notify") => h!(super::requests::notify_put),
        ("POST", "/api/notify/test") => h!(super::requests::notify_test),
        ("POST", "/api/notify/telegram/chats") => h!(super::requests::telegram_chats),
        ("POST", "/api/auth/prefs/test") => h!(super::requests::prefs_test),
        ("GET", "/api/library") => h!(super::library::stats),
        ("GET", "/api/library/books") => h!(super::library::books),
        ("GET", "/api/library/folders") => h!(super::library::folders),
        ("POST", "/api/library/folders") => h!(super::library::folders_move),
        ("DELETE", "/api/library/book") => h!(super::library::delete_book),
        ("POST", "/api/library/delete") => h!(super::library::delete_books),
        ("GET", "/api/library/cover") => h!(super::library::cover),
        ("PUT", "/api/library/cover") => h!(super::library::put_cover),
        ("GET", "/api/cover") => h!(super::covers::proxy),
        ("GET", "/api/book/detail") => h!(super::search::detail),
        ("POST", "/api/library/scan") => h!(super::library::scan),
        ("GET", "/api/library/unconverted") => h!(super::library::unconverted),
        ("GET", "/api/library/tracks") => h!(super::library::tracks),
        ("GET", "/api/library/cleanup") => h!(super::library::cleanup_preview),
        ("POST", "/api/library/cleanup") => h!(super::library::cleanup_run),
        ("GET", "/api/audiobooks") => h!(super::audiobooks::status),
        ("DELETE", "/api/audiobooks") => h!(super::audiobooks::clear),
        ("GET", "/api/audiobooks/paths") => h!(super::audiobooks::paths),
        ("GET", "/api/audiobooks/finished") => h!(super::audiobooks::finished),
        ("POST", "/api/audiobooks/scan") => h!(super::audiobooks::scan),
        ("POST", "/api/audiobooks/rematch") => h!(super::audiobooks::rematch),
        ("GET", "/api/audiobooks/{job_id}") => h!(super::audiobooks::detail),
        ("GET", "/api/audiobooks/{job_id}/cover") => h!(super::audiobooks::own_cover),
        ("DELETE", "/api/audiobooks/{job_id}") => h!(super::audiobooks::remove),
        ("POST", "/api/audiobooks/{job_id}/search") => h!(super::audiobooks::search),
        ("POST", "/api/audiobooks/{job_id}/link") => h!(super::audiobooks::link),
        ("POST", "/api/audiobooks/{job_id}/duplicate") => h!(super::audiobooks::duplicate),
        ("POST", "/api/audiobooks/{job_id}/reopen") => h!(super::audiobooks::reopen),
        ("POST", "/api/audiobooks/{job_id}/wrong-edition") => h!(super::audiobooks::wrong_edition),
        ("POST", "/api/audiobooks/{job_id}/choose") => h!(super::audiobooks::choose),
        ("POST", "/api/audiobooks/{job_id}/manual") => h!(super::audiobooks::manual),
        ("POST", "/api/audiobooks/{job_id}/retry") => h!(super::audiobooks::retry),
        ("POST", "/api/audiobooks/{job_id}/cancel") => h!(super::audiobooks::cancel),
        ("POST", "/api/audiobooks/{job_id}/delete-source") => h!(super::audiobooks::delete_source),
        ("POST", "/api/audiobooks/{job_id}/ignore") => h!(super::audiobooks::ignore),
        ("POST", "/api/audiobooks/{job_id}/wrong-release") => h!(super::audiobooks::wrong_release),
        ("POST", "/api/audiobooks/{job_id}/keep") => h!(super::audiobooks::keep_other),
        ("POST", "/api/inbox/unignore") => h!(super::audiobooks::unignore),
        ("POST", "/api/library/convert") => h!(super::audiobooks::convert),
        ("POST", "/api/library/correct") => h!(super::audiobooks::correct),
        ("POST", "/api/library/upgrade") => h!(super::requests::upgrade),
        ("POST", "/api/library/trickle") => h!(super::library::trickle),
        ("POST", "/api/library/chapters") => h!(super::audiobooks::tidy_chapters),
        ("POST", "/api/library/chapters/batch") => h!(super::audiobooks::tidy_chapters_batch),
        ("GET", "/api/library/check") => h!(super::library::check_status),
        ("POST", "/api/library/check") => h!(super::library::check_run),
        ("POST", "/api/library/enrich") => h!(super::library::enrich),
        ("POST", "/api/library/enrich/batch") => h!(super::library::enrich_batch),
        ("POST", "/api/library/settle") => h!(super::library::settle),
        ("GET", "/api/library/ratings") => h!(super::library::ratings_status),
        ("POST", "/api/library/ratings") => h!(super::library::ratings_run),
        ("POST", "/api/upload") => h!(super::upload::start),
        ("PUT", "/api/upload/{uid}") => h!(super::upload::put_file),
        ("POST", "/api/upload/{uid}/finish") => h!(super::upload::finish),
        ("DELETE", "/api/upload/{uid}") => h!(super::upload::cancel),
        ("POST", "/api/auth/login/totp") => h!(login_totp),
        ("GET", "/api/auth/sso/start") => h!(super::sso::start),
        ("GET", "/api/auth/sso/callback") => h!(super::sso::callback),
        ("POST", "/api/auth/sso/link") => h!(super::sso::link_start),
        ("DELETE", "/api/auth/sso/link") => h!(super::sso::unlink),
        ("DELETE", "/api/users/{uid}/sso") => h!(super::sso::user_unlink),
        ("GET", "/api/sso") => h!(super::sso::settings_get),
        ("PUT", "/api/sso") => h!(super::sso::settings_put),
        ("POST", "/api/sso/check") => h!(super::sso::check),
        ("POST", "/api/auth/totp/setup") => h!(totp_setup),
        ("POST", "/api/auth/totp/confirm") => h!(totp_confirm),
        ("POST", "/api/auth/totp/disable") => h!(totp_disable),
        ("POST", "/api/search") => h!(super::search::indexers),
        ("POST", "/api/search/books") => h!(super::search::books),
        ("POST", "/api/search/series") => h!(super::search::series),
        ("POST", "/api/search/send") => h!(super::search::send),
        ("POST", "/api/search/free") => h!(super::search::free),
        ("POST", "/api/search/free/get") => h!(super::search::free_get),
        ("GET", "/api/me/listening") => h!(super::listening::mine),
        ("POST", "/api/me/listening/abs") => h!(super::listening::link_abs),
        ("DELETE", "/api/me/listening/{kind}") => h!(super::listening::unlink),
        ("GET", "/api/listening/accounts") => h!(super::listening::accounts),
        ("PUT", "/api/listening/link") => h!(super::listening::set_link),
        ("PUT", "/api/listening/people") => h!(super::listening::merge),
        ("DELETE", "/api/listening/people/{id}") => h!(super::listening::split),
        ("GET", "/api/diagnostics") => h!(super::system::diagnostics),
        ("GET", "/api/setup") => h!(super::system::setup_steps),
        ("GET", "/api/bin") => h!(super::system::bins),
        ("POST", "/api/bin/empty") => h!(super::system::empty_bins),
        ("GET", "/api/discover") => h!(super::discover::suggestions),
        ("GET", "/api/discover/genres") => h!(super::discover::genres),
        ("POST", "/api/discover/refresh") => h!(super::discover::refresh),
        _ => h!(not_yet),
    }
}

fn routes() -> &'static Vec<Route> {
    static ROUTES: OnceLock<Vec<Route>> = OnceLock::new();
    ROUTES.get_or_init(|| {
        let spec: Value = serde_json::from_str(include_str!("../../../../contract/routes.json")).expect("routes.json");
        spec["routes"]
            .as_array()
            .expect("routes")
            .iter()
            .map(|r| {
                let (m, p) = (r["method"].as_str().unwrap_or("GET"), r["path"].as_str().unwrap_or("/"));
                Route {
                    method: Method::from_bytes(m.as_bytes()).expect("method"),
                    parts: p.split('/').filter(|x| !x.is_empty()).map(String::from).collect(),
                    access: r["access"].as_str().unwrap_or("admin").to_string(),
                    raw_body: r["raw_body"].as_bool().unwrap_or(false),
                    handler: handler_for(m, p),
                }
            })
            .collect()
    })
}

/// The route and its path parameters (``{uid}`` → value).
pub fn find(method: &Method, path: &str) -> Option<(&'static Route, HashMap<String, String>)> {
    let parts: Vec<&str> = path.split('/').filter(|x| !x.is_empty()).collect();
    'routes: for r in routes() {
        if r.method != method || r.parts.len() != parts.len() {
            continue;
        }
        let mut params = HashMap::new();
        for (want, got) in r.parts.iter().zip(&parts) {
            if let Some(name) = want.strip_prefix('{').and_then(|w| w.strip_suffix('}')) {
                params.insert(name.to_string(), (*got).to_string());
            } else if want != got {
                continue 'routes;
            }
        }
        return Some((r, params));
    }
    None
}

async fn not_yet(_: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    error(
        501,
        format!("{} {} – im Rust-Backend noch nicht umgesetzt", req.method, req.path),
    )
}

pub(super) fn cookie(https: bool, token: &str, persistent: bool) -> String {
    let mut parts = vec![
        format!("{}={token}", super::COOKIE),
        "Path=/".into(),
        "HttpOnly".into(),
        "SameSite=Lax".into(),
    ];
    if https {
        parts.push("Secure".into());
    }
    if persistent {
        parts.push(format!("Max-Age={}", SESSION_LONG as i64));
    }
    parts.join("; ")
}

fn with_cookie(v: Value, cookie: String) -> Reply {
    Reply::Json(StatusCode::OK, v, vec![("set-cookie".into(), cookie)])
}

fn id_param(params: &HashMap<String, String>, key: &str) -> Option<i64> {
    params.get(key).and_then(|v| v.parse().ok())
}

/// The session could not be stored: no cookie, so nobody is told "signed in" and then thrown out on the next click.
fn session_failed() -> Reply {
    text::error(
        "Anmeldung",
        &t("Die Sitzung konnte nicht gespeichert werden (Datenbank)", &[]),
    );
    error(
        500,
        t(
            "Anmeldung nicht möglich: die Sitzung konnte nicht gespeichert werden. Einzelheiten stehen im Protokoll.",
            &[],
        ),
    )
}

// -- system ---------------------------------------------------------------------------

async fn logs(_: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let after = req.query.get("after").and_then(|v| v.parse().ok()).unwrap_or(0);
    let level = req.query.get("level").map(String::as_str).unwrap_or("info");
    let (entries, last) = text::since(after, level, 3000); // as many as the log page says and keeps
    json_reply(json!({"entries": entries, "last": last}))
}

async fn settings_get(app: Arc<App>, _: Req, _: HashMap<String, String>) -> Reply {
    json_reply(Value::Object(app.settings()))
}

/// Everything is checked first, then written: a save that is refused stores nothing – not the ntfy part
/// (`"ntfy": {…}` in the body, the notifications of the same form) and not the settings before the faulty one.
async fn settings_put(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let mut data = req.body.as_object().cloned().unwrap_or_default();
    let ntfy = data.remove("ntfy").filter(Value::is_object);
    let mut clean = match app.settings.clean(&data) {
        Ok(c) => c,
        Err(r) => return field_error(&r.field, r.message),
    };
    if let Some(r) = check_settings(&req, &mut clean).into_iter().next() {
        return field_error(&r.field, r.message);
    }
    let ntfy = match ntfy.map(|n| app.notifier.prepare(&n)).transpose() {
        Ok(n) => n,
        Err(r) => return field_error(&r.field, r.message),
    };
    // checked: from here on it is written
    if let Some(n) = ntfy
        && let Err(e) = app.notifier.commit(&n)
    {
        return error(500, e);
    }
    match store_settings(&app, clean) {
        Ok(s) => json_reply(Value::Object(s)),
        Err(e) => error(500, e.to_string()),
    }
}

/// What saving and importing settings check beyond [`crate::settings::Settings::clean`]. What is refused is taken
/// out of `clean` and returned, field by field.
pub(super) fn check_settings(req: &Req, clean: &mut Map<String, Value>) -> Vec<Refused> {
    let mut refused = vec![];
    let mut refuse = |clean: &mut Map<String, Value>, field: &str, message: String| {
        clean.remove(field);
        refused.push(Refused {
            field: field.to_string(),
            message,
        });
    };
    // the rule would lock out the admin who sets it, as long as this account has no second factor of its own
    if clean.get("admin_totp_required") == Some(&json!(true)) && req.user.as_ref().is_none_or(|u| u["totp"] != true) {
        refuse(
            clean,
            "admin_totp_required",
            t(
                "Zuerst für das eigene Konto einen Zweitfaktor einrichten (Konto → Zweitfaktor) – sonst sperrt sich der Admin selbst aus",
                &[],
            ),
        );
    }
    if let Some(Value::String(raw)) = clean.get("public_url").cloned() {
        let url = crate::settings::public_url(&raw);
        if !raw.trim().is_empty() && url.is_empty() {
            refuse(
                clean,
                "public_url",
                t(
                    "Öffentliche Adresse: bitte so angeben: https://hoerwerk.example.de",
                    &[],
                ),
            );
        } else {
            clean.insert("public_url".into(), json!(url));
        }
    }
    refused
}

/// Write checked settings and let them take effect – the one way for saving and importing.
pub(super) fn store_settings(app: &App, clean: Map<String, Value>) -> rusqlite::Result<Map<String, Value>> {
    let debug = clean.get("log_debug").and_then(Value::as_bool);
    if let Some(on) = debug {
        let changed = app.settings().get("log_debug").and_then(Value::as_bool) != Some(on);
        text::set_debug(on);
        if changed {
            let msg = if on {
                t("Debug-Protokoll eingeschaltet", &[])
            } else {
                t("Debug-Protokoll ausgeschaltet", &[])
            };
            text::info("Protokoll", &msg);
        }
    }
    let stored = app.settings.update(&app.db, clean)?;
    if let Some(lang) = stored.get("language").and_then(Value::as_str) {
        text::set_language(lang);
    }
    app.apply_settings();
    Ok(stored)
}

async fn events(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let wanted = req
        .query
        .get("topics")
        .cloned()
        .unwrap_or_else(|| app.topics().join(","));
    let topics: Vec<String> = wanted
        .split(',')
        .filter(|x| app.topics().contains(x))
        .map(String::from)
        .collect();
    if topics.is_empty() {
        return error(400, t("Unbekanntes Thema", &[]));
    }
    if !app.sse_open() {
        return error(503, t("Zu viele offene Verbindungen", &[]));
    }
    let watch = Watch {
        role: req
            .user
            .as_ref()
            .map_or_else(String::new, |u| u["role"].as_str().unwrap_or("").to_string()),
        token: req.token.clone(),
        checked: Instant::now(),
    };
    Reply::Stream(Box::new(Box::pin(live_stream(app, topics, watch))))
}

struct SseGuard(Arc<App>);

impl Drop for SseGuard {
    fn drop(&mut self) {
        let left = self.0.sse_clients.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) - 1;
        text::debug("web", &format!("Live-Verbindung beendet ({left} offen)"));
    }
}

/// The session an open stream was asked with: the stream ends with it, and when the account's role changes.
struct Watch {
    token: String,
    role: String,
    checked: Instant,
}

/// The database is asked at most this often, however many events come.
const LOOK_AGAIN: Duration = Duration::from_secs(3);

impl Watch {
    async fn holds(&mut self, app: &Arc<App>) -> bool {
        if self.checked.elapsed() < LOOK_AGAIN {
            return true;
        }
        self.checked = Instant::now();
        let (a, token) = (app.clone(), self.token.clone());
        super::blocking(move || a.accounts.session_role(&a.db, &token))
            .await
            .as_ref()
            == Some(&self.role)
    }
}

/// First the full state of each topic, then every change (at most every 0.5 s), a heartbeat every 15 s;
/// ends when Hörwerk shuts down, or when the session ends (looked up again before anything more is sent).
fn live_stream(
    app: Arc<App>,
    topics: Vec<String>,
    watch: Watch,
) -> impl futures_util::Stream<Item = Result<Bytes, std::convert::Infallible>> {
    let guard = SseGuard(app.clone());
    let shutdown = app.shutdown.subscribe();
    let mut stop = app.shutdown.subscribe();
    futures_util::stream::unfold(
        (app, topics, HashMap::<String, u64>::new(), true, watch, guard),
        move |(app, topics, mut seen, first, mut watch, guard)| {
            let mut shutdown = shutdown.clone();
            async move {
                if *shutdown.borrow() {
                    return None;
                }
                if first {
                    let mut out = String::from("retry: 3000\n\n");
                    for topic in &topics {
                        seen.insert(topic.clone(), app.version(topic));
                        match app.snapshot_off(topic, Duration::from_secs(20)).await {
                            Some(v) => out.push_str(&format!("event: {topic}\ndata: {v}\n\n")),
                            None => {
                                seen.remove(topic); // not ready: sent with the next round
                            }
                        }
                    }
                    return Some((Ok(Bytes::from(out)), (app, topics, seen, false, watch, guard)));
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
                let changed: Vec<String> = topics
                    .iter()
                    .filter(|x| seen.get(*x) != Some(&app.version(x)))
                    .cloned()
                    .collect();
                if changed.is_empty() {
                    tokio::select! {
                        _ = app.changed.notified() => {}
                        _ = tokio::time::sleep(Duration::from_secs(15)) => {
                            if !watch.holds(&app).await {
                                return None;
                            }
                            return Some((Ok(Bytes::from_static(b": ping\n\n")), (app, topics, seen, false, watch, guard)));
                        }
                        _ = shutdown.changed() => return None,
                    }
                }
                let mut out = String::new();
                for topic in &topics {
                    let v = app.version(topic);
                    if seen.get(topic) != Some(&v) {
                        seen.insert(topic.clone(), v);
                        match app.snapshot_off(topic, Duration::from_secs(20)).await {
                            Some(v) => out.push_str(&format!("event: {topic}\ndata: {v}\n\n")),
                            None => {
                                seen.remove(topic); // not ready: sent with the next round
                            }
                        }
                    }
                }
                if !watch.holds(&app).await {
                    return None;
                }
                Some((
                    Ok(Bytes::from(if out.is_empty() { ": ping\n\n".to_string() } else { out })),
                    (app, topics, seen, false, watch, guard),
                ))
            }
        },
    )
    .take_while(move |_| {
        let stopped = *stop.borrow_and_update();
        std::future::ready(!stopped)
    })
}

use futures_util::StreamExt;

// -- accounts -------------------------------------------------------------------------
async fn auth_status(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let setup = app.accounts.count(&app.db) == 0;
    let sso = super::sso::offered(&app).map(|(name, only)| json!({"name": name, "only": only}));
    json_reply(json!({"setup": setup, "setup_code": setup, "user": req.user.as_ref().map(me), "sso": sso}))
}

/// The setup code as typed (spaces around it, any case) against the one in the log – in constant time, and never
/// when there is none (an account came from AUTH_USER/AUTH_PASS at the start: nothing to set up here).
fn setup_code_ok(typed: &str, code: &str) -> bool {
    !code.is_empty() && crate::oidc::same(&typed.trim().to_uppercase(), code)
}

async fn setup(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    if app.accounts.count(&app.db) > 0 {
        return error(409, t("Es gibt schon ein Konto – bitte anmelden", &[]));
    }
    if !setup_code_ok(&req.str("code"), &app.setup_code) {
        authlog::event(
            "login_failed",
            &[
                ("user", &req.str("name")),
                ("ip", &req.ip),
                ("reason", "bad_setup_code"),
            ],
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
        return error(403, t("Einrichtungs-Code falsch (steht im Container-Protokoll)", &[]));
    }
    let created = {
        let (a, name, password) = (app.clone(), req.str("name"), req.str("password"));
        tokio::task::spawn_blocking(move || {
            a.accounts
                .create(&a.db, &name, &password, "admin", &json!({}), &Value::Null)
        })
        .await
        .unwrap_or_else(|_| Err("intern".to_string()))
    };
    match created {
        Ok(user) => {
            authlog::event(
                "setup",
                &[("user", user["name"].as_str().unwrap_or("")), ("ip", &req.ip)],
            );
            let Some(token) =
                app.accounts
                    .start_session(&app.db, user["id"].as_i64().unwrap_or(0), true, &req.ip, &req.agent)
            else {
                return session_failed();
            };
            with_cookie(json!({"ok": true, "user": me(&user)}), cookie(req.https, &token, true))
        }
        Err(e) => error(400, e),
    }
}

async fn login(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let name = req.str("name");
    let password = req.str("password");
    // an empty field is no failed sign-in
    let empty = [("name", name.trim()), ("password", password.as_str())];
    if let Some((field, _)) = empty.into_iter().find(|(_, v)| v.is_empty()) {
        return field_error(field, t("Bitte ausfüllen", &[]));
    }
    let (app2, ip, who) = (app.clone(), req.ip.clone(), name.clone());
    // the attempt is reserved first, then paused for (a blocked address is turned away at once), then checked
    let result = match super::blocking(move || app2.accounts.attempt(&ip, &who)).await {
        Ok(attempt) => {
            tokio::time::sleep(Duration::from_secs_f64(attempt.delay)).await;
            let app2 = app.clone();
            // scrypt takes a moment of CPU: not on the async threads
            super::blocking(move || app2.accounts.check(&app2.db, attempt, &name, &password)).await
        }
        Err(e) => Err(e),
    };
    match result {
        Ok(user) => {
            // "only via the provider": a password still works for admins – the way in when the provider is down
            if let Some((name, true)) = super::sso::offered(&app)
                && user["role"] != "admin"
            {
                authlog::event(
                    "login_failed",
                    &[
                        ("user", user["name"].as_str().unwrap_or("")),
                        ("ip", &req.ip),
                        ("reason", "sso_only"),
                    ],
                );
                return error(403, t("Bitte über {name} anmelden", &[("name", &name)]));
            }
            let persistent = req.get("remember").as_bool().unwrap_or(false);
            if user["totp"] == true {
                let ticket = new_ticket(&app, user["id"].as_i64().unwrap_or(0), persistent);
                return json_reply(json!({"ok": false, "totp": true, "ticket": ticket}));
            }
            let Some(token) = app.accounts.start_session(
                &app.db,
                user["id"].as_i64().unwrap_or(0),
                persistent,
                &req.ip,
                &req.agent,
            ) else {
                return session_failed();
            };
            authlog::event(
                "login_ok",
                &[("user", user["name"].as_str().unwrap_or("")), ("ip", &req.ip)],
            );
            with_cookie(
                json!({"ok": true, "user": me(&user)}),
                cookie(req.https, &token, persistent),
            )
        }
        Err(e) => {
            let ev = if e.status == 429 {
                "login_blocked"
            } else {
                "login_failed"
            };
            let short: String = req.str("name").chars().take(40).collect();
            authlog::event(ev, &[("user", &short), ("ip", &req.ip), ("reason", e.reason)]);
            error(e.status, e.message)
        }
    }
}

pub(super) fn new_ticket(app: &App, uid: i64, persistent: bool) -> String {
    use base64::Engine;
    use rand::Rng;
    let mut b = [0u8; 24];
    rand::rng().fill_bytes(&mut b);
    let ticket = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b);
    let mut totp = app.totp.lock().unwrap_or_else(|p| p.into_inner());
    let now = text::now();
    totp.tickets.retain(|_, v| v.2 >= now);
    totp.tickets.insert(ticket.clone(), (uid, persistent, now + 300.0, 0));
    ticket
}

/// Second step of a login: the code for the ticket from step one (5 tries, 5 minutes).
async fn login_totp(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    if req.str("code").trim().is_empty() {
        return error(400, t("Bitte den Code aus der App eingeben", &[]));
    }
    if app.accounts.blocked(&req.ip) {
        authlog::event("login_blocked", &[("ip", &req.ip), ("reason", "ip_blocked")]);
        return too_many();
    }
    let tid = req.str("ticket");
    let ticket = {
        let mut st = app.totp.lock().unwrap_or_else(|p| p.into_inner());
        let valid = st.tickets.get(&tid).is_some_and(|x| x.2 >= text::now() && x.3 < 5);
        if !valid {
            st.tickets.remove(&tid);
            None
        } else {
            let x = st.tickets.get_mut(&tid).expect("checked");
            x.3 += 1;
            Some((x.0, x.1))
        }
    };
    let Some((uid, persistent)) = ticket else {
        authlog::event("login_failed", &[("ip", &req.ip), ("reason", "ticket_expired")]);
        return error(401, t("Anmeldung abgelaufen – bitte neu anmelden", &[]));
    };
    let user = app.accounts.get(&app.db, uid);
    let name = user.as_ref().and_then(|u| u["name"].as_str()).unwrap_or("");
    let Ok(attempt) = app.accounts.attempt(&req.ip, name) else {
        return too_many();
    };
    let good = user.as_ref().is_some_and(|u| u["disabled"] != true) && crate::totp::check(&app, uid, &req.str("code"));
    if !good {
        attempt.failed();
        authlog::event("login_failed", &[("ip", &req.ip), ("reason", "bad_totp")]);
        return error(401, t("Code falsch", &[]));
    }
    drop(attempt);
    app.totp.lock().unwrap_or_else(|p| p.into_inner()).tickets.remove(&tid);
    let user = user.unwrap_or(Value::Null);
    let Some(token) = app
        .accounts
        .start_session(&app.db, uid, persistent, &req.ip, &req.agent)
    else {
        return session_failed();
    };
    authlog::event(
        "login_ok",
        &[("user", user["name"].as_str().unwrap_or("")), ("ip", &req.ip)],
    );
    with_cookie(
        json!({"ok": true, "user": me(&user)}),
        cookie(req.https, &token, persistent),
    )
}

/// Password (if the account has one) and a current code of the existing second factor: what changing or switching it off needs, so a stolen
/// session alone cannot do it.
async fn prove_factor(
    app: &Arc<App>,
    uid: i64,
    name: String,
    ip: String,
    password: String,
    code: String,
) -> Result<(), Reply> {
    // An account the provider made has no password to ask for: the code alone proves the second factor, which a
    // stolen session does not have. (The provider is where such an account is kept safe.)
    let ask_password = app.accounts.has_password(&app.db, uid);
    // an empty field is no attempt: nothing is checked, nothing counted
    if ask_password && password.is_empty() {
        return Err(field_error("password", t("Bitte ausfüllen", &[])));
    }
    if code.trim().is_empty() {
        return Err(field_error("code", t("Bitte den Code aus der App eingeben", &[])));
    }
    // one attempt for both: a wrong code is a guess like a wrong password
    let (a, n, i) = (app.clone(), name.clone(), ip.clone());
    let checked = super::blocking(move || {
        let attempt = a.accounts.attempt(&i, &n)?;
        if !ask_password {
            return Ok(attempt);
        }
        match a.accounts.verify(&a.db, &n, &password) {
            Ok(_) => Ok(attempt),
            Err(e) => {
                attempt.failed();
                Err(e)
            }
        }
    })
    .await;
    let attempt = match checked {
        Ok(attempt) => attempt,
        Err(e) => {
            authlog::event(
                "login_failed",
                &[("user", &name), ("ip", &ip), ("reason", "bad_old_password")],
            );
            return Err(error(
                if e.status == 429 { 429 } else { 403 },
                t("Das bisherige Passwort stimmt nicht", &[]),
            ));
        }
    };
    if !crate::totp::check(app, uid, &code) {
        attempt.failed();
        authlog::event("login_failed", &[("user", &name), ("ip", &ip), ("reason", "bad_totp")]);
        return Err(error(403, t("Code falsch", &[])));
    }
    Ok(())
}

/// The answer to an address that is blocked.
fn too_many() -> Reply {
    error(
        429,
        t("Zu viele Fehlversuche – bitte in 15 Minuten erneut versuchen", &[]),
    )
}

/// A new secret for the authenticator app – active only after a correct code (confirm).
async fn totp_setup(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let uid = req.user_id();
    // a second factor exists: a new one only after password and a current code of the old one
    let replacing = crate::totp::stored_secret(&app, uid).is_some();
    if replacing
        && let Err(r) = prove_factor(
            &app,
            uid,
            req.user_name(),
            req.ip.clone(),
            req.str("password"),
            req.str("code"),
        )
        .await
    {
        return r;
    }
    let secret = crate::totp::secret();
    {
        let mut st = app.totp.lock().unwrap_or_else(|p| p.into_inner());
        st.pending.insert(uid, secret.clone());
        if replacing {
            st.replace_ok.insert(uid);
        } else {
            st.replace_ok.remove(&uid);
        }
    }
    json_reply(json!({"secret": secret, "uri": crate::totp::uri(&secret, &req.user_name())}))
}

async fn totp_confirm(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    if req.str("code").trim().is_empty() {
        return error(400, t("Bitte den Code aus der App eingeben", &[]));
    }
    let uid = req.user_id();
    let (pending, proven) = {
        let st = app.totp.lock().unwrap_or_else(|p| p.into_inner());
        (st.pending.get(&uid).cloned(), st.replace_ok.contains(&uid))
    };
    // checked again here: an existing factor is only replaced when the proof came with the setup
    let replacing = crate::totp::stored_secret(&app, uid).is_some();
    if replacing && !proven {
        return error(
            403,
            t(
                "Zum Ersetzen des Zweitfaktors zuerst Passwort und aktuellen Code eingeben",
                &[],
            ),
        );
    }
    let matched = pending
        .as_ref()
        .and_then(|secret| crate::totp::accept(&app, -uid, secret, &req.str("code")));
    match pending {
        Some(secret) if matched.is_some() => {
            if let Some(step) = matched {
                crate::totp::mark_used(&app, uid, step);
            }
            // only an unchanged situation may be overwritten: no factor yet, or the one that was proven
            let done = app
                .db
                .lock()
                .execute("UPDATE users SET totp=? WHERE id=?", rusqlite::params![secret, uid]);
            if !matches!(done, Ok(1)) {
                text::error(
                    "Anmeldung",
                    &t("Der Zweitfaktor konnte nicht gespeichert werden (Datenbank)", &[]),
                );
                return error(
                    500,
                    t(
                        "Der Zweitfaktor konnte nicht gespeichert werden. Einzelheiten stehen im Protokoll.",
                        &[],
                    ),
                );
            }
            {
                let mut st = app.totp.lock().unwrap_or_else(|p| p.into_inner());
                st.pending.remove(&uid);
                st.replace_ok.remove(&uid);
            }
            if replacing {
                // a new factor: other devices must sign in again
                let keep = req
                    .user
                    .as_ref()
                    .and_then(|u| u["session"].as_str())
                    .unwrap_or("")
                    .to_string();
                app.accounts.end_sessions(&app.db, uid, &keep);
            }
            authlog::event(
                if replacing { "totp_replaced" } else { "totp_on" },
                &[("user", &req.user_name()), ("ip", &req.ip)],
            );
            json_reply(json!({"ok": true}))
        }
        _ => error(
            400,
            t(
                "Code falsch – Uhrzeit des Handys prüfen und den aktuellen Code eingeben",
                &[],
            ),
        ),
    }
}

async fn totp_disable(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    if let Err(r) = prove_factor(
        &app,
        req.user_id(),
        req.user_name(),
        req.ip.clone(),
        req.str("password"),
        req.str("code"),
    )
    .await
    {
        return r;
    }
    let done = app
        .db
        .lock()
        .execute("UPDATE users SET totp=NULL WHERE id=?", [req.user_id()]);
    if done.is_err() {
        return error(500, t("Der Zweitfaktor konnte nicht ausgeschaltet werden", &[]));
    }
    authlog::event("totp_off", &[("user", &req.user_name()), ("ip", &req.ip)]);
    json_reply(json!({"ok": true}))
}

async fn logout(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    authlog::event("logout", &[("user", &req.user_name()), ("ip", &req.ip)]);
    app.accounts.end_session(&app.db, &req.token);
    let gone = format!(
        "{}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{}",
        super::COOKIE,
        if req.https { "; Secure" } else { "" }
    );
    with_cookie(json!({"ok": true}), gone)
}

async fn auth_me(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let user = req.user.clone().unwrap_or(Value::Null);
    let mut out = me(&user);
    out["sessions"] = json!(app.accounts.sessions(&app.db, req.user_id()));
    out["session"] = user["session"].clone();
    out["own_password"] = json!(app.accounts.has_password(&app.db, req.user_id()));
    out["connection"] = json!({"ip": req.ip, "peer": req.conn["peer"], "proxied": req.conn["proxied"],
                               "trusted": req.conn["trusted"], "https": req.https});
    if let Some((name, _)) = super::sso::offered(&app) {
        let link = super::sso::link_of(&app, req.user_id());
        out["sso"] = json!({"name": name, "linked": link.is_some(), "made": link.is_some_and(|l| l.1)});
    }
    json_reply(out)
}

async fn password(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    // an empty field is no attempt: it neither checks the old password nor counts as a failed sign-in
    if req.str("old").is_empty() || req.str("new").is_empty() {
        return error(400, t("Bitte das bisherige und das neue Passwort eintragen", &[]));
    }
    // the new session keeps the length of the one in use (12 hours, or 30 days with "Angemeldet bleiben")
    let persistent = {
        let sid = req
            .user
            .as_ref()
            .and_then(|u| u["session"].as_str())
            .unwrap_or("")
            .to_string();
        app.accounts.session_persistent(&app.db, req.user_id(), &sid)
    };
    let proof = {
        let (a, name, old, ip) = (app.clone(), req.user_name(), req.str("old"), req.ip.clone());
        tokio::task::spawn_blocking(move || a.accounts.authenticate(&a.db, &name, &old, &ip))
            .await
            .unwrap_or_else(|_| {
                Err(crate::accounts::AuthError {
                    message: "intern".into(),
                    status: 500,
                    reason: "internal",
                })
            })
    };
    if let Err(e) = proof {
        authlog::event(
            "login_failed",
            &[
                ("user", &req.user_name()),
                ("ip", &req.ip),
                ("reason", "bad_old_password"),
            ],
        );
        return error(
            if e.status == 429 { 429 } else { 403 },
            t("Das bisherige Passwort stimmt nicht", &[]),
        );
    }
    let set = {
        let (a, uid, new) = (app.clone(), req.user_id(), req.str("new"));
        tokio::task::spawn_blocking(move || a.accounts.set_password(&a.db, uid, &new))
            .await
            .unwrap_or_else(|_| Err("intern".to_string()))
    };
    if let Err(e) = set {
        return error(400, e);
    }
    authlog::event("password_changed", &[("user", &req.user_name()), ("ip", &req.ip)]);
    let Some(token) = app
        .accounts
        .start_session(&app.db, req.user_id(), persistent, &req.ip, &req.agent)
    else {
        return session_failed();
    };
    with_cookie(json!({"ok": true}), cookie(req.https, &token, persistent))
}

async fn sessions_end(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let sid = req.str("id");
    let n = if sid.is_empty() {
        let keep = req
            .user
            .as_ref()
            .and_then(|u| u["session"].as_str())
            .unwrap_or("")
            .to_string();
        app.accounts.end_sessions(&app.db, req.user_id(), &keep)
    } else {
        usize::from(app.accounts.end_session_id(&app.db, req.user_id(), &sid))
    };
    authlog::event(
        "sessions_revoked",
        &[("user", &req.user_name()), ("ip", &req.ip), ("count", &n.to_string())],
    );
    json_reply(json!({"ok": true, "ended": n}))
}

pub fn prefs(app: &App, uid: i64) -> Map<String, Value> {
    app.db
        .lock()
        .query_row("SELECT prefs FROM users WHERE id=?", [uid], |r| r.get::<_, String>(0))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

const THEMES: [&str; 5] = ["auto", "auto-oled", "light", "dark", "oled"];
/// The paper of the light colours: warm (yellowed, the default) or linen (whiter).
const PAPERS: [&str; 2] = ["warm", "linen"];

/// Read, change and write an account's prefs under one lock: handlers run side by side, and a change must not undo
/// another one made meanwhile.
pub fn update_prefs(app: &App, uid: i64, change: impl FnOnce(&mut Map<String, Value>)) -> Map<String, Value> {
    let db = app.db.lock();
    let stored: Option<String> = db
        .query_row("SELECT prefs FROM users WHERE id=?", [uid], |r| r.get(0))
        .ok();
    let mut p = stored
        .and_then(|p| serde_json::from_str::<Value>(&p).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    change(&mut p);
    let _ = db.execute(
        "UPDATE users SET prefs=? WHERE id=?",
        rusqlite::params![crate::db::compact(&Value::Object(p.clone())), uid],
    );
    p
}

async fn prefs_get(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let p = prefs(&app, req.user_id());
    json_reply(json!({
        "ntfy_topic": p.get("ntfy_topic").cloned().unwrap_or(json!("")),
        "ntfy_server": app.notifier.configured(),
        "telegram_chat": p.get("telegram_chat").cloned().unwrap_or(json!("")),
        "telegram": app.notifier.telegram_configured(),
        "theme": theme_of(&p),
        "paper": paper_of(&p),
        "hidden": hidden_of(&p),
    }))
}

/// Books the account does not want to see again under Entdecken (ASINs, newest last).
pub fn hidden_of(p: &Map<String, Value>) -> Vec<String> {
    p.get("hidden")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

const HIDDEN_MAX: usize = 500;

/// The colour scheme saved for the account ("auto" until the user picks one).
pub fn theme_of(p: &Map<String, Value>) -> &'static str {
    let t = p.get("theme").and_then(Value::as_str).unwrap_or("auto");
    THEMES.iter().copied().find(|x| *x == t).unwrap_or("auto")
}

/// The paper of the light colours saved for the account ("warm" until the user picks one).
pub fn paper_of(p: &Map<String, Value>) -> &'static str {
    let t = p.get("paper").and_then(Value::as_str).unwrap_or("warm");
    PAPERS.iter().copied().find(|x| *x == t).unwrap_or("warm")
}

/// Saves what was sent: the ntfy topic, the Telegram chat, the colour scheme and paper, hidden suggestions, the "Erste Schritte" card folded away
/// – a key that is missing stays as it is.
async fn prefs_put(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    // only what was sent: written on top of what is stored at that moment
    let mut set = Map::new();
    if !req.get("ntfy_topic").is_null() {
        let topic = req.str("ntfy_topic").trim().to_string();
        if !topic.is_empty()
            && (topic.len() > 64 || !topic.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        {
            return error(400, t("Topic: nur Buchstaben, Ziffern, - und _ (max. 64 Zeichen)", &[]));
        }
        set.insert("ntfy_topic".into(), json!(topic));
    }
    if !req.get("telegram_chat").is_null() {
        let chat = req.str("telegram_chat").trim().to_string();
        if !chat.is_empty() && !crate::telegram::valid_chat(&chat) {
            return error(400, crate::notify::bad_chat());
        }
        set.insert("telegram_chat".into(), json!(chat));
    }
    if let Some(list) = req.get("hidden").as_array() {
        let mut keep: Vec<String> = Vec::new();
        for asin in list.iter().filter_map(hidden_asin) {
            if !keep.contains(&asin) {
                keep.push(asin);
            }
        }
        let skip = keep.len().saturating_sub(HIDDEN_MAX);
        set.insert("hidden".into(), json!(keep.split_off(skip)));
    }
    if let Some(hide) = req.get("setup_hidden").as_bool() {
        set.insert("setup_hidden".into(), json!(hide));
    }
    if !req.get("theme").is_null() {
        let theme = req.str("theme");
        if !THEMES.contains(&theme.as_str()) {
            return error(400, t("Unbekannte Farbwelt", &[]));
        }
        set.insert("theme".into(), json!(theme));
    }
    if !req.get("paper").is_null() {
        let paper = req.str("paper");
        if !PAPERS.contains(&paper.as_str()) {
            return error(400, t("Unbekannter Papierton", &[]));
        }
        set.insert("paper".into(), json!(paper));
    }
    let p = update_prefs(&app, req.user_id(), |p| p.extend(set));
    json_reply(
        json!({"ok": true, "ntfy_topic": p.get("ntfy_topic").cloned().unwrap_or(json!("")),
               "telegram_chat": p.get("telegram_chat").cloned().unwrap_or(json!("")), "theme": theme_of(&p),
               "paper": paper_of(&p), "hidden": hidden_of(&p)}),
    )
}

/// A suggestion's ASIN as it is stored, None for anything else.
fn hidden_asin(v: &Value) -> Option<String> {
    let asin = v.as_str()?.trim().to_uppercase();
    ((8..=12).contains(&asin.len()) && asin.chars().all(|c| c.is_ascii_alphanumeric())).then_some(asin)
}

/// One suggestion hidden ("Nicht interessiert") or shown again: the server changes its list, so two clicks in a row
/// both count.
async fn prefs_hidden(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let (Some(asin), Some(hide)) = (hidden_asin(req.get("asin")), req.get("hidden").as_bool()) else {
        return error(400, t("Ungültige Daten", &[]));
    };
    let p = update_prefs(&app, req.user_id(), |p| {
        let mut list = hidden_of(p);
        list.retain(|a| *a != asin);
        if hide {
            list.push(asin);
        }
        let skip = list.len().saturating_sub(HIDDEN_MAX);
        p.insert("hidden".into(), json!(list.split_off(skip)));
    });
    json_reply(json!({"hidden": hidden_of(&p)}))
}

/// The monthly limit of everyone without one of their own.
fn default_quota(app: &App) -> Value {
    app.settings().get("request_quota").cloned().unwrap_or(json!(5))
}

async fn users_list(app: Arc<App>, _: Req, _: HashMap<String, String>) -> Reply {
    let linked = super::sso::linked_ids(&app);
    let mut users = app.accounts.list(&app.db);
    for u in &mut users {
        let link = linked.get(&u["id"].as_i64().unwrap_or(0));
        u["sso"] = json!(link.is_some());
        u["sso_made"] = json!(link == Some(&true));
    }
    json_reply(json!({"users": users, "default_quota": default_quota(&app)}))
}

async fn users_create(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let role = {
        let r = req.str("role");
        if r.is_empty() { "user".to_string() } else { r }
    };
    let created = {
        let (a, name, password) = (app.clone(), req.str("name"), req.str("password"));
        let (perms, quota) = (req.get("perms").clone(), req.get("quota").clone());
        tokio::task::spawn_blocking(move || a.accounts.create(&a.db, &name, &password, &role, &perms, &quota))
            .await
            .unwrap_or_else(|_| Err("intern".to_string()))
    };
    match created {
        Ok(user) => {
            authlog::event(
                "user_created",
                &[
                    ("user", user["name"].as_str().unwrap_or("")),
                    ("by", &req.user_name()),
                    ("ip", &req.ip),
                    ("role", user["role"].as_str().unwrap_or("")),
                ],
            );
            json_reply(user)
        }
        Err(e) => error(400, e),
    }
}

async fn users_update(app: Arc<App>, req: Req, params: HashMap<String, String>) -> Reply {
    let Some(uid) = id_param(&params, "uid") else {
        return error(404, t("Nicht gefunden", &[]));
    };
    let mut changes = Map::new();
    for k in ["name", "role", "perms", "quota", "disabled"] {
        if let Some(v) = req.body.get(k) {
            changes.insert(k.into(), v.clone());
        }
    }
    let user = match app.accounts.update(&app.db, uid, &changes) {
        Ok(Some(u)) => u,
        Ok(None) => return error(404, t("Nicht gefunden", &[])),
        Err(e) => return error(400, e),
    };
    if req.get("totp") == &Value::Bool(false) {
        // lost phone: the admin switches the factor off (and every session of the account ends)
        let _ = app.db.lock().execute("UPDATE users SET totp=NULL WHERE id=?", [uid]);
        app.accounts.end_sessions(&app.db, uid, "");
    }
    let password = req.str("password");
    if !password.is_empty() && req.get("password") != &Value::Bool(false) {
        let a = app.clone();
        let set = tokio::task::spawn_blocking(move || a.accounts.set_password(&a.db, uid, &password)).await;
        match set {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return error(400, e),
            Err(_) => return error(500, "intern".to_string()),
        }
    }
    let mut fields: Vec<&str> = changes.keys().map(String::as_str).collect();
    if req.get("totp") == &Value::Bool(false) {
        fields.push("totp");
    }
    fields.sort();
    if !req.str("password").is_empty() {
        fields.push("password");
    }
    authlog::event(
        "user_changed",
        &[
            ("user", user["name"].as_str().unwrap_or("")),
            ("by", &req.user_name()),
            ("ip", &req.ip),
            ("fields", &fields.join(",")),
        ],
    );
    json_reply(user)
}

/// Which of an account's requests go with it: `requests=all`, `requests=recent&days=N` (created in the last N
/// days) or none (they stay, without a name, as before). Ok(None): none.
fn purge_since(req: &Req) -> Result<Option<f64>, Reply> {
    match req.query.get("requests").map(String::as_str) {
        None | Some("" | "keep") => Ok(None),
        Some("all") => Ok(Some(0.0)),
        Some("recent") => match req.query.get("days").and_then(|d| d.trim().parse::<u32>().ok()) {
            Some(days) if (1..=3650).contains(&days) => Ok(Some(crate::text::now() - f64::from(days) * 86400.0)),
            _ => Err(error(400, t("Bitte eine Anzahl Tage zwischen 1 und 3650 angeben", &[]))),
        },
        Some(_) => Err(error(400, t("Ungültige Daten", &[]))),
    }
}

/// What deleting an account would take along: how many requests (and which), and how many books would leave the
/// library – for the confirmation before anything is deleted.
async fn users_purge_plan(app: Arc<App>, req: Req, params: HashMap<String, String>) -> Reply {
    let Some(uid) = id_param(&params, "uid") else {
        return error(404, t("Nicht gefunden", &[]));
    };
    if app.accounts.get(&app.db, uid).is_none() {
        return error(404, t("Nicht gefunden", &[]));
    }
    let since = match purge_since(&req) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let Some(since) = since else {
        return json_reply(json!({"requests": 0, "open": 0, "books": 0, "shared": 0, "titles": []}));
    };
    let a = app.clone();
    let plan = tokio::task::spawn_blocking(move || a.requests.purge_plan(&a, uid, since))
        .await
        .expect("worker thread");
    let open = plan
        .requests
        .iter()
        .filter(|r| {
            matches!(
                r["status"].as_str(),
                Some("pending" | "searching" | "downloading" | "processing")
            )
        })
        .count();
    let titles: Vec<Value> = plan
        .requests
        .iter()
        .rev()
        .take(8)
        .map(|r| r["book"]["title"].clone())
        .collect();
    json_reply(
        json!({"requests": plan.requests.len(), "open": open, "books": plan.files.len(),
                      "shared": plan.shared, "titles": titles}),
    )
}

async fn users_delete(app: Arc<App>, req: Req, params: HashMap<String, String>) -> Reply {
    let Some(uid) = id_param(&params, "uid") else {
        return error(404, t("Nicht gefunden", &[]));
    };
    let Some(user) = app.accounts.get(&app.db, uid) else {
        return error(404, t("Nicht gefunden", &[]));
    };
    if uid == req.user_id() {
        return error(400, t("Das eigene Konto kann nicht gelöscht werden", &[]));
    }
    let since = match purge_since(&req) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let files = req.query.get("files").map(String::as_str) == Some("1");
    // what goes along is settled before the account goes (its requests lose their owner with it)
    let plan = match since {
        Some(since) => {
            let a = app.clone();
            Some(
                tokio::task::spawn_blocking(move || a.requests.purge_plan(&a, uid, since))
                    .await
                    .expect("worker thread"),
            )
        }
        None => None,
    };
    let name = user["name"].as_str().unwrap_or("").to_string();
    match app.accounts.delete(&app.db, uid) {
        Ok(true) => {}
        Ok(false) => return error(404, t("Nicht gefunden", &[])),
        Err(e) => return error(400, e),
    }
    let (mut requests, mut books) = (0, 0);
    if let Some(plan) = plan {
        let a = app.clone();
        (requests, books) = tokio::task::spawn_blocking(move || a.requests.purge(&a, &plan, files))
            .await
            .expect("worker thread");
        if books > 0 {
            let a = app.clone();
            tokio::task::spawn_blocking(move || {
                let _ = a.library.scan();
            });
        }
        app.publish("requests");
    }
    authlog::event(
        "user_deleted",
        &[
            ("user", &name),
            ("by", &req.user_name()),
            ("ip", &req.ip),
            ("requests", &requests.to_string()),
            ("books", &books.to_string()),
        ],
    );
    if requests > 0 || books > 0 {
        app.audit(
            &req.user_name(),
            &req.ip,
            "user_purged",
            &t(
                "Konto {name} gelöscht – Anfragen: {requests}, Hörbücher: {books}",
                &[
                    ("name", &name),
                    ("requests", &requests.to_string()),
                    ("books", &books.to_string()),
                ],
            ),
        );
    }
    json_reply(json!({"ok": true, "requests": requests, "books": books}))
}

/// Addresses blocked after too many failed logins – they are free again by themselves after 15 minutes.
async fn blocked_list(app: Arc<App>, _: Req, _: HashMap<String, String>) -> Reply {
    let list: Vec<Value> = app
        .accounts
        .blocked_list()
        .into_iter()
        .map(|(address, fails, until)| json!({"address": address, "fails": fails, "until": until}))
        .collect();
    json_reply(json!({"blocked": list}))
}

async fn blocked_lift(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let address = req.str("address");
    if !app.accounts.unblock(&address) {
        return error(404, t("Nicht gefunden", &[]));
    }
    authlog::event(
        "ip_unblocked",
        &[("address", &address), ("by", &req.user_name()), ("ip", &req.ip)],
    );
    json_reply(json!({"ok": true}))
}

async fn audit(app: Arc<App>, _: Req, _: HashMap<String, String>) -> Reply {
    let c = app.db.lock();
    let mut st = c
        .prepare("SELECT time, user, ip, action, detail FROM audit ORDER BY id DESC LIMIT 300")
        .expect("valid SQL");
    let entries: Vec<Value> = st
        .query_map([], |r| {
            Ok(
                json!({"time": r.get::<_, f64>(0)?, "user": r.get::<_, String>(1)?, "ip": r.get::<_, String>(2)?,
                      "action": r.get::<_, String>(3)?, "detail": r.get::<_, String>(4)?}),
            )
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default();
    json_reply(json!({"entries": entries}))
}

// -- invitations ------------------------------------------------------------------------
fn invite_base(app: &App, req: &Req) -> String {
    let url = app
        .settings()
        .get("public_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if url.is_empty() && req.https && req.conn["trusted"] == true {
        let taken = crate::settings::public_url(&format!("https://{}", req.conn["host"].as_str().unwrap_or("")));
        if !taken.is_empty() {
            let mut change = Map::new();
            change.insert("public_url".into(), json!(taken));
            let _ = app.settings.update(&app.db, change);
            return taken;
        }
    }
    url
}

fn with_link(mut invite: Value, base: &str) -> Value {
    invite["link"] = json!(if base.is_empty() {
        String::new()
    } else {
        format!("{base}/invite/{}", invite["token"].as_str().unwrap_or(""))
    });
    invite
}

async fn invites_list(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let base = invite_base(&app, &req);
    let list: Vec<Value> = crate::invites::list(&app.db)
        .into_iter()
        .map(|i| with_link(i, &base))
        .collect();
    json_reply(json!({"invites": list, "public_url": base, "default_quota": default_quota(&app)}))
}

async fn invites_create(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let base = invite_base(&app, &req);
    if base.is_empty() {
        return error(
            400,
            t(
                "Zuerst die öffentliche Adresse eintragen (Einstellungen → Allgemein), z. B. https://hoerwerk.example.de",
                &[],
            ),
        );
    }
    match crate::invites::create(&app.db, &req.user_name(), &req.body) {
        Ok(i) => {
            authlog::event(
                "invite_created",
                &[
                    ("by", &req.user_name()),
                    ("ip", &req.ip),
                    ("invite", &i["id"].to_string()),
                ],
            );
            json_reply(with_link(i, &base))
        }
        Err(e) => error(400, e),
    }
}

async fn invites_revoke(app: Arc<App>, _: Req, params: HashMap<String, String>) -> Reply {
    match id_param(&params, "iid").and_then(|id| crate::invites::revoke(&app.db, id)) {
        Some(i) => json_reply(i),
        None => error(404, t("Nicht gefunden", &[])),
    }
}

async fn invites_delete(app: Arc<App>, _: Req, params: HashMap<String, String>) -> Reply {
    if id_param(&params, "iid").is_some_and(|id| crate::invites::delete(&app.db, id)) {
        json_reply(json!({"ok": true}))
    } else {
        error(404, t("Nicht gefunden", &[]))
    }
}

fn invite_blocked(ip: &str) -> Reply {
    authlog::event("login_blocked", &[("ip", ip), ("reason", "ip_blocked")]);
    too_many()
}

/// A wrong link counts on its own brake (so links can't be guessed) and in auth.log – not as a failed sign-in:
/// a dead link in an old message must not lock the whole household out.
async fn refuse_invite(attempt: crate::accounts::Attempt, ip: &str, message: String, name: &str) -> Reply {
    attempt.failed();
    let short: String = name.chars().take(40).collect();
    authlog::event(
        "login_failed",
        &[("user", &short), ("ip", ip), ("reason", "bad_invite")],
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    error(404, message)
}

async fn invite_check(app: Arc<App>, req: Req, params: HashMap<String, String>) -> Reply {
    let Some(attempt) = app.accounts.invite_attempt(&req.ip) else {
        return invite_blocked(&req.ip);
    };
    match crate::invites::check(&app.db, params.get("token").map(String::as_str).unwrap_or("")) {
        Ok(i) => json_reply(json!({"ok": true, "note": i["note"], "expires": i["expires"]})),
        Err(e) => refuse_invite(attempt, &req.ip, e, "").await,
    }
}

async fn invite_accept(app: Arc<App>, req: Req, params: HashMap<String, String>) -> Reply {
    let Some(attempt) = app.accounts.invite_attempt(&req.ip) else {
        return invite_blocked(&req.ip);
    };
    let name = req.str("name");
    let token = params.get("token").cloned().unwrap_or_default();
    match crate::invites::accept(&app.db, &app.accounts, &token, &name, &req.str("password")) {
        Ok(user) => {
            authlog::event(
                "invite_accepted",
                &[("user", user["name"].as_str().unwrap_or("")), ("ip", &req.ip)],
            );
            authlog::event(
                "login_ok",
                &[("user", user["name"].as_str().unwrap_or("")), ("ip", &req.ip)],
            );
            app.audit(
                user["name"].as_str().unwrap_or(""),
                &req.ip,
                "invite_accepted",
                user["name"].as_str().unwrap_or(""),
            );
            let Some(session) =
                app.accounts
                    .start_session(&app.db, user["id"].as_i64().unwrap_or(0), true, &req.ip, &req.agent)
            else {
                return session_failed();
            };
            with_cookie(
                json!({"ok": true, "user": me(&user)}),
                cookie(req.https, &session, true),
            )
        }
        Err((true, e)) => refuse_invite(attempt, &req.ip, e, &name).await,
        Err((false, e)) => error(400, e),
    }
}

#[cfg(test)]
mod setup_code_tests {
    use super::setup_code_ok;

    #[test]
    fn the_setup_code_needs_to_exist_and_match() {
        assert!(setup_code_ok(" ec5e-482b-5f88 ", "EC5E-482B-5F88"));
        assert!(!setup_code_ok("EC5E-482B-5F89", "EC5E-482B-5F88"));
        assert!(!setup_code_ok("EC5E-482B", "EC5E-482B-5F88"));
        assert!(!setup_code_ok("", ""));
        assert!(!setup_code_ok("   ", ""));
    }
}
