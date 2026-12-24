//! HTTP: every request goes through ``dispatch``, always with the same checks in the same order:
//! host name, pages and static files, CSRF, route, login, rights, body size.

pub mod api;
pub mod audiobooks;
pub mod covers;
pub mod discover;
pub mod follows;
pub mod hosts;
pub mod library;
pub mod listening;
pub mod metrics;
pub mod requests;
pub mod search;
pub mod sso;
pub mod system;
pub mod thumbs;
pub mod transfer;
pub mod upload;

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, Response, StatusCode, header};
use futures_util::{FutureExt, Stream};
use http_body_util::{BodyExt, Limited};
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::app::App;
use crate::text::t;

pub const MAX_BODY: usize = 4 * 1024 * 1024;
/// … and from somebody who is not signed in: a name and a password, no more.
const MAX_BODY_STRANGER: usize = 64 * 1024;
/// Absolute time a JSON request body may take to arrive.
pub const BODY_READ_TIMEOUT: Duration = Duration::from_secs(20);
pub const MAX_UPLOAD: usize = 4 << 30;
pub const COOKIE: &str = "hw_session";
const CSRF_HEADER: &str = "x-requested-with";
const CSRF_VALUE: &str = "Hoerwerk";
const SECURITY_HEADERS: [(&str, &str); 6] = [
    ("x-content-type-options", "nosniff"),
    ("x-frame-options", "DENY"),
    ("referrer-policy", "no-referrer"),
    ("cross-origin-opener-policy", "same-origin"),
    ("cross-origin-resource-policy", "same-origin"),
    (
        "content-security-policy",
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: https:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
    ),
];
const PUBLIC_STATIC: [&str; 10] = [
    "style.css",
    "icon.svg",
    "icon.png",
    "theme.js",
    "core.js",
    "login.js",
    "manifest.webmanifest",
    "apple-touch-icon.png",
    "icon-192.png",
    "icon-512.png",
];
const APP_PAGES: [(&str, &str); 8] = [
    ("books", "admin"),
    ("search", "user"),
    ("discover", "user"),
    ("requests", "user"),
    ("account", "user"),
    ("settings", "admin"),
    ("stats", "user"),
    ("more", "user"),
];
const SETTINGS_SECTIONS: [&str; 13] = [
    "health",
    "general",
    "library",
    "convert",
    "downloads",
    "services",
    "discover",
    "notify",
    "users",
    "security",
    "stats",
    "logs",
    "transfers",
];

/// A finished answer of a handler.
pub enum Reply {
    Json(StatusCode, Value, Vec<(String, String)>),
    Raw(StatusCode, &'static str, Bytes, Vec<(String, String)>),
    Stream(Box<dyn Stream<Item = Result<Bytes, Infallible>> + Send + Unpin>),
}

pub fn json_reply(v: Value) -> Reply {
    Reply::Json(StatusCode::OK, v, vec![])
}

pub fn error(status: u16, message: impl Into<String>) -> Reply {
    Reply::Json(
        StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
        json!({"error": message.into()}),
        vec![],
    )
}

/// 400 for one field of a form: the page marks that field and puts the message under it.
pub fn field_error(field: &str, message: impl Into<String>) -> Reply {
    Reply::Json(
        StatusCode::BAD_REQUEST,
        json!({"error": message.into(), "field": field}),
        vec![],
    )
}

/// What a handler sees of a request.
pub struct Req {
    pub method: Method,
    pub path: String,
    pub query: HashMap<String, String>,
    pub body: Value,
    pub raw: Option<Body>,
    pub length: usize,
    pub user: Option<Value>,
    pub ip: String,
    pub https: bool,
    pub token: String,
    pub agent: String,
    /// the token of an `Authorization: Bearer …` header (for the metrics page)
    pub bearer: String,
    pub conn: Value,
    /// the Cookie header as sent (the sign-in at a provider keeps its own short-lived cookie)
    pub cookies: String,
    /// the ETags the browser already holds (`If-None-Match`)
    pub if_none_match: String,
}

impl Req {
    pub fn get(&self, key: &str) -> &Value {
        self.body.get(key).unwrap_or(&Value::Null)
    }

    pub fn str(&self, key: &str) -> String {
        match self.get(key) {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        }
    }

    pub fn is_admin(&self) -> bool {
        self.user.as_ref().is_some_and(|u| u["role"] == "admin")
    }

    pub fn user_id(&self) -> i64 {
        self.user.as_ref().and_then(|u| u["id"].as_i64()).unwrap_or(0)
    }

    pub fn user_name(&self) -> String {
        self.user
            .as_ref()
            .and_then(|u| u["name"].as_str())
            .unwrap_or("")
            .to_string()
    }
}

fn header_str<'a>(h: &'a HeaderMap, name: &str) -> &'a str {
    h.get(name).and_then(|v| v.to_str().ok()).unwrap_or("")
}

fn parse_ip(text: &str) -> Option<IpAddr> {
    let ip: IpAddr = text.trim().trim_matches(['[', ']']).split('%').next()?.parse().ok()?;
    Some(match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    })
}

pub struct Conn {
    pub peer: IpAddr,
    pub trusted: bool,
    pub forwarded: bool,
    pub ip: String,
}

/// The real client: behind a trusted proxy the right-most X-Forwarded-For entry it did not add itself.
fn client(app: &App, peer: SocketAddr, h: &HeaderMap) -> Conn {
    let peer_ip = parse_ip(&peer.ip().to_string()).unwrap_or(peer.ip());
    let trusted_net = |ip: &IpAddr| app.cfg.trusted_proxies.iter().any(|n| n.contains(ip));
    let trusted = trusted_net(&peer_ip);
    let forwarded = ["x-forwarded-for", "forwarded", "x-real-ip"]
        .iter()
        .any(|k| !header_str(h, k).is_empty());
    if !trusted {
        // a proxy in the own network that is not trusted: the visitors' real addresses get lost – say so
        let private = match peer_ip {
            IpAddr::V4(v4) => {
                v4.is_private() || v4.is_link_local() || (v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1]))
            }
            IpAddr::V6(v6) => (v6.segments()[0] & 0xfe00) == 0xfc00 || (v6.segments()[0] & 0xffc0) == 0xfe80,
        };
        if forwarded && private && !peer_ip.is_loopback() {
            app.note_untrusted(&peer_ip.to_string());
        }
        return Conn {
            peer: peer_ip,
            trusted,
            forwarded,
            ip: peer_ip.to_string(),
        };
    }
    let chain: Vec<Option<IpAddr>> = header_str(h, "x-forwarded-for")
        .split(',')
        .filter(|p| !p.trim().is_empty())
        .map(parse_ip)
        .collect();
    for ip in chain.iter().rev() {
        match ip {
            None => break,
            Some(ip) if !trusted_net(ip) => {
                return Conn {
                    peer: peer_ip,
                    trusted,
                    forwarded,
                    ip: ip.to_string(),
                };
            }
            _ => {}
        }
    }
    let real = parse_ip(header_str(h, "x-real-ip"));
    let ip = real.or(chain.first().copied().flatten()).unwrap_or(peer_ip);
    Conn {
        peer: peer_ip,
        trusted,
        forwarded,
        ip: ip.to_string(),
    }
}

fn is_https(app: &App, conn: &Conn, h: &HeaderMap) -> bool {
    match app.cfg.cookie_secure.as_str() {
        "true" => true,
        "false" => false,
        _ => {
            conn.trusted
                && header_str(h, "x-forwarded-proto")
                    .split(',')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("https")
        }
    }
}

fn cookie_token(h: &HeaderMap) -> String {
    for part in header_str(h, "cookie").split(';') {
        if let Some((k, v)) = part.trim().split_once('=')
            && k == COOKIE
        {
            return v.trim().to_string();
        }
    }
    String::new()
}

/// Changing requests must come from our own page: custom header (needs a CORS preflight a foreign page can't
/// get), Sec-Fetch-Site and Origin where the browser sends them.
fn same_origin(h: &HeaderMap) -> bool {
    if header_str(h, CSRF_HEADER) != CSRF_VALUE {
        return false;
    }
    let site = header_str(h, "sec-fetch-site");
    if !site.is_empty() && site != "same-origin" && site != "none" {
        return false;
    }
    let origin = header_str(h, "origin");
    if !origin.is_empty() && origin != "null" {
        let netloc = origin
            .split_once("://")
            .map(|x| x.1)
            .unwrap_or("")
            .split('/')
            .next()
            .unwrap_or("");
        return netloc.eq_ignore_ascii_case(header_str(h, "host"));
    }
    true
}

pub fn page_access(path: &str) -> Option<&'static str> {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let (_, access) = APP_PAGES.iter().find(|(name, _)| parts.first() == Some(name))?;
    match (parts[0], parts.len()) {
        ("settings", 2) if !SETTINGS_SECTIONS.contains(&parts[1]) => None,
        ("settings", n) if n > 2 => None,
        ("settings", _) => Some(access),
        ("stats", 2) => (parts[1].len() < 10 && parts[1].chars().all(|c| c.is_ascii_digit())).then_some("user"),
        (_, n) if n > 1 => None,
        _ => Some(access),
    }
}

fn respond(status: StatusCode, ctype: &str, body: Bytes, extra: &[(String, String)], close: bool) -> Response<Body> {
    let mut r = Response::builder().status(status);
    let h = r.headers_mut().expect("fresh builder");
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(ctype).unwrap_or(HeaderValue::from_static("text/plain")),
    );
    if !extra.iter().any(|(k, _)| k.eq_ignore_ascii_case("cache-control")) {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    for (k, v) in SECURITY_HEADERS {
        h.insert(k, HeaderValue::from_static(v));
    }
    for (k, v) in extra {
        if let (Ok(name), Ok(value)) = (
            axum::http::HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            h.append(name, value);
        }
    }
    if close {
        h.insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    r.body(Body::from(body)).expect("valid response")
}

fn json_response(status: StatusCode, v: &Value, extra: &[(String, String)], close: bool) -> Response<Body> {
    respond(
        status,
        "application/json; charset=utf-8",
        Bytes::from(v.to_string()),
        extra,
        close,
    )
}

/// Answers from this size on are sent compressed; a few bytes are not worth it.
const PACK_FROM: usize = 1024;

/// A JSON answer, gzip-compressed when it is long enough and the browser takes it (lists of books shrink to a tenth).
fn packed_json(
    h: &HeaderMap,
    status: StatusCode,
    v: &Value,
    mut extra: Vec<(String, String)>,
    close: bool,
) -> Response<Body> {
    let text = v.to_string();
    let mut body = Bytes::from(text);
    if body.len() >= PACK_FROM {
        extra.push(("Vary".into(), "Accept-Encoding".into()));
        if takes_gzip(h)
            && let Some(z) = gzip(&body, flate2::Compression::fast())
        {
            extra.push(("Content-Encoding".into(), "gzip".into()));
            body = z;
        }
    }
    respond(status, "application/json; charset=utf-8", body, &extra, close)
}

fn simple(status: u16, message: &str) -> Response<Body> {
    json_response(
        StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
        &json!({"error": message}),
        &[],
        false,
    )
}

/// A file of the UI, kept in memory with its gzip form (the files only change with a new image).
struct StaticEntry {
    stamp: (std::time::SystemTime, u64),
    etag: String,
    ctype: String,
    raw: Bytes,
    gz: Option<Bytes>,
}

static STATIC_CACHE: std::sync::LazyLock<std::sync::Mutex<HashMap<std::path::PathBuf, Arc<StaticEntry>>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

/// Text worth compressing: HTML, CSS, scripts, JSON, SVG.
fn compressible(ctype: &str) -> bool {
    ctype.starts_with("text/") || ctype.contains("javascript") || ctype.contains("json") || ctype.contains("svg")
}

/// Does the browser take gzip? ("gzip;q=0" says no.)
fn takes_gzip(h: &HeaderMap) -> bool {
    header_str(h, "accept-encoding").split(',').any(|e| {
        let mut parts = e.split(';').map(str::trim);
        parts.next() == Some("gzip")
            && !parts.any(|p| {
                p.strip_prefix("q=")
                    .is_some_and(|q| q.parse::<f64>().is_ok_and(|q| q <= 0.0))
            })
    })
}

fn gzip(data: &[u8], level: flate2::Compression) -> Option<Bytes> {
    use std::io::Write;
    let mut enc = flate2::write::GzEncoder::new(Vec::with_capacity(data.len() / 3), level);
    enc.write_all(data).ok()?;
    let out = enc.finish().ok()?;
    (out.len() < data.len()).then(|| Bytes::from(out))
}

/// Static content for the browser: revalidated on each load (`no-cache` + ETag, so a new version shows at once),
/// answered with 304 when unchanged, and sent gzip-compressed when the browser takes it.
/// Pages (HTML) stay `no-store`: after signing out, Back shows no page from the cache.
fn cacheable(h: &HeaderMap, ctype: &str, etag: &str, raw: &Bytes, gz: Option<&Bytes>) -> Response<Body> {
    let page = ctype.starts_with("text/html");
    let mut extra = vec![("Vary".to_string(), "Accept-Encoding".to_string())];
    if page {
        extra.push(("Cache-Control".into(), "no-store".into()));
    } else {
        extra.push(("Cache-Control".into(), "private, no-cache".into()));
        extra.push(("ETag".into(), etag.to_string()));
    }
    let unchanged = !page
        && header_str(h, "if-none-match")
            .split(',')
            .any(|t| t.trim().trim_start_matches("W/") == etag);
    if unchanged {
        return respond(StatusCode::NOT_MODIFIED, ctype, Bytes::new(), &extra, false);
    }
    match gz {
        Some(z) if takes_gzip(h) => {
            extra.push(("Content-Encoding".into(), "gzip".into()));
            respond(StatusCode::OK, ctype, z.clone(), &extra, false)
        }
        _ => respond(StatusCode::OK, ctype, raw.clone(), &extra, false),
    }
}

/// Generated script (i18n.js): same caching as a file, the ETag from its content.
fn cacheable_text(h: &HeaderMap, ctype: &str, text: String) -> Response<Body> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    let etag = format!("\"g{:x}\"", hasher.finish());
    let raw = Bytes::from(text);
    let gz = if header_str(h, "if-none-match").contains(&etag) {
        None
    } else {
        gzip(&raw, flate2::Compression::best())
    };
    cacheable(h, ctype, &etag, &raw, gz.as_ref())
}

fn static_file(app: &App, rel: &str, h: &HeaderMap) -> Response<Body> {
    let decoded = percent_encoding::percent_decode_str(rel)
        .decode_utf8_lossy()
        .into_owned();
    let root = app
        .cfg
        .static_dir
        .canonicalize()
        .unwrap_or_else(|_| app.cfg.static_dir.clone());
    let full = match root.join(&decoded).canonicalize() {
        Ok(p) if p.starts_with(&root) && p.is_file() => p,
        _ => return simple(404, &t("Nicht gefunden", &[])),
    };
    let Ok(meta) = std::fs::metadata(&full) else {
        return simple(404, &t("Nicht gefunden", &[]));
    };
    let stamp = (meta.modified().unwrap_or(std::time::UNIX_EPOCH), meta.len());
    let cached = STATIC_CACHE
        .lock()
        .ok()
        .and_then(|c| c.get(&full).filter(|e| e.stamp == stamp).cloned());
    let entry = match cached {
        Some(e) => e,
        None => {
            let Ok(data) = std::fs::read(&full) else {
                return simple(404, &t("Nicht gefunden", &[]));
            };
            let mut ctype = mime_guess::from_path(&full)
                .first_or_octet_stream()
                .essence_str()
                .to_string();
            if ctype.starts_with("text/") || ctype.ends_with("javascript") {
                ctype.push_str("; charset=utf-8");
            }
            let nanos = stamp
                .0
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let gz = if compressible(&ctype) && data.len() > 1024 {
                gzip(&data, flate2::Compression::best())
            } else {
                None
            };
            let e = Arc::new(StaticEntry {
                stamp,
                etag: format!("\"{:x}-{:x}\"", stamp.1, nanos),
                ctype,
                raw: Bytes::from(data),
                gz,
            });
            if let Ok(mut c) = STATIC_CACHE.lock() {
                c.insert(full, e.clone());
            }
            e
        }
    };
    cacheable(h, &entry.ctype, &entry.etag, &entry.raw, entry.gz.as_ref())
}

fn redirect(to: &str) -> Response<Body> {
    respond(
        StatusCode::SEE_OTHER,
        "text/plain",
        Bytes::new(),
        &[("location".into(), to.into())],
        false,
    )
}

/// Requests worked on at the same time. What finds no place waits a little and only then gets a short 503.
const WORK: usize = 96;
/// Covers of the library read at the same time: a page asks for a hundred at once, and on a busy share they would take
/// every place – the rest of the page would wait for pictures.
const COVERS: usize = 8;
/// Requests whose body is still on its way hold no place for work.
const BODIES: usize = 96;
/// Whoever is not signed in – the login, an invitation – has places of their own, and one address only some of them:
/// neither who is signed in nor anybody else at the door waits for somebody who dawdles there.
const DOOR: usize = 64;
const DOOR_ADDRESS: usize = 6;
/// Requests in the house at all, waiting or not.
const MAX_IN_FLIGHT: usize = 1024;
const WAIT: Duration = Duration::from_secs(10);
/// A cover may wait longer: the page shows its stand-in meanwhile, and a browser that has left takes it back itself.
const WAIT_COVER: Duration = Duration::from_secs(60);

pub struct Slots {
    in_flight: AtomicUsize,
    work: Arc<Semaphore>,
    covers: Arc<Semaphore>,
    bodies: Arc<Semaphore>,
    door: Arc<Semaphore>,
    door_by_address: std::sync::Mutex<HashMap<String, Arc<Semaphore>>>,
    /// refused since the last line in the log, and when that was
    refused: std::sync::Mutex<(usize, Option<Instant>)>,
}

impl Slots {
    pub fn new() -> Self {
        let places = |n| Arc::new(Semaphore::new(n));
        Slots {
            in_flight: AtomicUsize::new(0),
            work: places(WORK),
            covers: places(COVERS),
            bodies: places(BODIES),
            door: places(DOOR),
            door_by_address: std::sync::Mutex::new(HashMap::new()),
            refused: std::sync::Mutex::new((0, None)),
        }
    }

    /// A place for somebody who is not signed in: one of their address, then one of the door.
    async fn at_the_door(&self, ip: &str) -> Option<[OwnedSemaphorePermit; 2]> {
        let own = {
            let mut known = self.door_by_address.lock().unwrap_or_else(|p| p.into_inner());
            known.retain(|_, places| Arc::strong_count(places) > 1); // nobody of that address is here any more
            known
                .entry(crate::accounts::ip_bucket(ip))
                .or_insert_with(|| Arc::new(Semaphore::new(DOOR_ADDRESS)))
                .clone()
        };
        Some([place(&own, WAIT).await?, place(&self.door, WAIT).await?])
    }

    /// No place for this one: said in the log at most once a minute, with how many it were.
    fn refuse(&self, path: &str) -> Response<Body> {
        let line = {
            let mut r = self.refused.lock().unwrap_or_else(|p| p.into_inner());
            r.0 += 1;
            let due = r.1.is_none_or(|at| at.elapsed() >= Duration::from_secs(60));
            due.then(|| {
                r.1 = Some(Instant::now());
                std::mem::take(&mut r.0)
            })
        };
        if let Some(n) = line {
            crate::text::warn(
                "web",
                &t(
                    "Zu viele Anfragen auf einmal: {n} abgewiesen, zuletzt {path}",
                    &[("n", &n.to_string()), ("path", path)],
                ),
            );
        }
        let mut r = respond(
            StatusCode::SERVICE_UNAVAILABLE,
            "text/plain; charset=utf-8",
            Bytes::from("Zu viele Verbindungen – gleich nochmal"),
            &[("retry-after".into(), "2".into())],
            true,
        );
        r.headers_mut().remove(header::CACHE_CONTROL);
        r
    }
}

impl Default for Slots {
    fn default() -> Self {
        Self::new()
    }
}

struct SlotGuard<'a>(&'a AtomicUsize);

impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn place(of: &Arc<Semaphore>, wait: Duration) -> Option<OwnedSemaphorePermit> {
    tokio::time::timeout(wait, of.clone().acquire_owned())
        .await
        .ok()
        .and_then(Result::ok)
}

/// Whatever may wait – for a disk, a lock, another server – runs here and never on the threads that answer the
/// requests: one of them held up by a sleeping disk stops the whole server. A panic goes on in the caller.
pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(f).await {
        Ok(v) => v,
        Err(e) => match e.try_into_panic() {
            Ok(p) => std::panic::resume_unwind(p),
            Err(_) => panic!("shutting down"),
        },
    }
}

/// `/api/health` – for Docker and the proxy in front: a refusal or a late answer takes the whole service off the net. So
/// it takes no place and waits for nothing; only who is signed in is looked up (they learn the version), and not for long.
async fn health(app: &Arc<App>, peer: SocketAddr, h: &HeaderMap) -> Response<Body> {
    let token = cookie_token(h);
    let mut signed_in = false;
    if !token.is_empty()
        && let Ok(place) = app.slots.work.clone().try_acquire_owned()
    {
        let (a, h) = (app.clone(), h.clone());
        let known = tokio::task::spawn_blocking(move || {
            let _place = place;
            let conn = client(&a, peer, &h);
            a.accounts.session_user(&a.db, &token, &conn.ip).is_some()
        });
        signed_in = matches!(tokio::time::timeout(Duration::from_secs(1), known).await, Ok(Ok(true)));
    }
    json_response(StatusCode::OK, &system::alive(signed_in), &[], false)
}

pub async fn dispatch(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
) -> Response<Body> {
    let (method, path) = (req.method().clone(), req.uri().path().to_string());
    if path == "/api/health" && (method == Method::GET || method == Method::HEAD) {
        return health(&app, peer, req.headers()).await;
    }
    let before = app.slots.in_flight.fetch_add(1, Ordering::SeqCst);
    let _here = SlotGuard(&app.slots.in_flight);
    if before >= MAX_IN_FLIGHT {
        return app.slots.refuse(&path);
    }
    let started = Instant::now();
    let r = match std::panic::AssertUnwindSafe(handle(app.clone(), peer, req))
        .catch_unwind()
        .await
    {
        Ok(r) => r,
        Err(p) => internal_error(&method, &path, p.as_ref()),
    };
    if path.starts_with("/api/") && !matches!(path.as_str(), "/api/events" | "/api/logs") {
        // the path only: no query string (it may hold a key), no body
        let ms = started.elapsed().as_millis();
        let line = format!("{method} {path} → {} in {ms} ms", r.status().as_u16());
        if ms >= 3000 && !path.starts_with("/api/upload") && !path.contains("/search") {
            crate::text::warn("web", &t("Langsame Antwort: {line}", &[("line", &line)]));
        } else {
            crate::text::debug("web", &line);
        }
    }
    r
}

/// Unexpected errors: everything into the log, only a number to the browser – no error text, paths, SQL or keys
/// leave the server. The number finds the entry in the log.
fn internal_error(method: &Method, path: &str, panic: &(dyn std::any::Any + Send)) -> Response<Body> {
    let rid = hex::encode(rand::random::<[u8; 4]>());
    let why = panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".into());
    crate::text::error("web", &format!("Fehler {rid} in {method} {path}: {why}"));
    let body = json!({"error": t("Interner Fehler (Nr. {id}) – Einzelheiten stehen im Protokoll", &[("id", &rid)]),
                      "request_id": rid});
    respond(
        StatusCode::INTERNAL_SERVER_ERROR,
        "application/json",
        Bytes::from(body.to_string()),
        &[],
        true,
    )
}

/// What the checks found: the answer already, or the route that makes it.
enum Checked {
    Answer(Response<Body>),
    Go(Going),
}

struct Going {
    route: &'static api::Route,
    params: HashMap<String, String>,
    user: Option<Value>,
    conn: Conn,
    length: usize,
}

impl From<Response<Body>> for Checked {
    fn from(r: Response<Body>) -> Self {
        Checked::Answer(r)
    }
}

/// The pages and files themselves: they need no route.
fn page(app: &App, parts: &Parts, conn: &Conn, session: &dyn Fn(&App) -> Option<Value>) -> Option<Response<Body>> {
    let h = &parts.headers;
    let path = parts.uri.path().to_string();
    match path.as_str() {
        "/favicon.ico" => return Some(static_file(app, "icon.png", h)),
        // the installed app (iPhone home screen): the browser asks for these before anyone is signed in
        "/manifest.webmanifest" => return Some(static_file(app, "manifest.webmanifest", h)),
        "/apple-touch-icon.png" => return Some(static_file(app, "apple-touch-icon.png", h)),
        "/i18n.js" => {
            let data = json!({"lang": crate::text::language(), "text": crate::text::catalog_json()});
            return Some(cacheable_text(
                h,
                "text/javascript; charset=utf-8",
                format!("const I18N = {data};\n"),
            ));
        }
        "/me.js" => {
            // "help": whether the "So funktioniert's" boxes are shown (Einstellungen → Allgemein)
            let help = app.settings().get("show_help").and_then(Value::as_bool).unwrap_or(true);
            // "Stay signed in": the server extends the session while it is used, so every page load sends the cookie
            // again – otherwise the browser drops it 30 days after the sign-in
            let mut renewed = vec![];
            let me = session(app)
                .map(|u| {
                    if u["persistent"] == true {
                        let token = cookie_token(h);
                        let cookie = api::cookie(is_https(app, conn, h), &token, true);
                        renewed.push(("set-cookie".to_string(), cookie));
                    }
                    let mut me = crate::accounts::me(&u);
                    me["help"] = json!(help);
                    // the colour scheme of the account – known before the page is painted
                    let uid = u.get("id").and_then(Value::as_i64).unwrap_or(0);
                    let prefs = api::prefs(app, uid);
                    me["theme"] = json!(api::theme_of(&prefs));
                    me["paper"] = json!(api::paper_of(&prefs));
                    me["hidden"] = json!(api::hidden_of(&prefs));
                    // the version this page was loaded with – an open tab notices when the server is newer
                    me["version"] = json!(crate::settings::version());
                    me["commit"] = json!(crate::settings::commit());
                    me
                })
                .unwrap_or(Value::Null);
            return Some(respond(
                StatusCode::OK,
                "text/javascript; charset=utf-8",
                Bytes::from(format!("const ME = {me};\n")),
                &renewed,
                false,
            ));
        }
        _ => {}
    }
    if let Some(rel) = path.strip_prefix("/static/") {
        if !PUBLIC_STATIC.contains(&rel) && session(app).is_none() {
            return Some(json_response(
                StatusCode::UNAUTHORIZED,
                &json!({"error": t("Bitte anmelden", &[]), "login": true}),
                &[],
                false,
            ));
        }
        return Some(static_file(app, rel, h));
    }
    if path.starts_with("/invite/") {
        // a broken or shortened link opens the page too – it says the invitation does not hold, not raw JSON
        return Some(static_file(app, "login.html", h));
    }
    if path == "/" || path == "/login" {
        let signed_in = session(app).is_some();
        if path == "/" && !signed_in {
            return Some(redirect("/login"));
        }
        if path == "/login" && signed_in {
            return Some(redirect("/"));
        }
        return Some(static_file(
            app,
            if path == "/" { "index.html" } else { "login.html" },
            h,
        ));
    }
    if let Some(access) = page_access(&path) {
        let Some(user) = session(app) else {
            // with what the link asks for ("/books?job=…" of a push message)
            let page = match parts.uri.query() {
                Some(q) if q.len() <= 200 => format!("{path}?{q}"),
                _ => path.clone(),
            };
            let next: String = percent_encoding::utf8_percent_encode(&page, percent_encoding::NON_ALPHANUMERIC)
                .to_string()
                .replace("%2F", "/");
            return Some(redirect(&format!("/login?next={next}")));
        };
        if access == "admin" && user["role"] != "admin" {
            return Some(redirect("/"));
        }
        return Some(static_file(app, "index.html", h));
    }
    None
}

/// Everything that is decided before a byte of the body is read, always in the same order. Asks the database and the
/// disk: not on the threads that answer the requests.
fn check(app: &App, peer: SocketAddr, parts: &Parts) -> Checked {
    let h = &parts.headers;
    let method = parts.method.clone();
    let path = parts.uri.path().to_string();
    let reading = method == Method::GET || method == Method::HEAD;
    let conn = client(app, peer, h);
    let host = header_str(h, "host").to_string();
    if !hosts::allowed(app, &host, conn.trusted) {
        let name: String = hosts::host_name(&host).chars().take(100).collect();
        app.note_refused_host(&name);
        let text = t(
            "Kein Zugriff unter „{host}“ (DNS-Rebinding-Schutz). Adresse unter Einstellungen → Allgemein eintragen (Hörwerk dafür einmal per IP öffnen) oder ALLOWED_HOSTS={host} setzen.",
            &[("host", &name)],
        );
        return respond(
            StatusCode::MISDIRECTED_REQUEST,
            "text/plain; charset=utf-8",
            Bytes::from(text),
            &[],
            true,
        )
        .into();
    }
    let token = cookie_token(h);
    let session = |app: &App| app.accounts.session_user(&app.db, &token, &conn.ip);
    if reading && let Some(answer) = page(app, parts, &conn, &session) {
        return answer.into();
    }
    if !reading && !same_origin(h) {
        return simple(403, &t("Anfrage von fremder Seite abgelehnt", &[])).into();
    }
    let length: usize = match header_str(h, "content-length").trim() {
        "" => 0,
        v => match v.parse() {
            Ok(n) => n,
            Err(_) => return simple(400, &t("Ungültige Länge", &[])).into(),
        },
    };
    let Some((route, params)) = api::find(&method, &path) else {
        // a browser opening an address that does not exist (an old bookmark, a typo) lands on the start page
        if reading && !path.starts_with("/api/") && header_str(h, "accept").contains("text/html") {
            return redirect("/").into();
        }
        return simple(404, &t("Nicht gefunden", &[])).into();
    };
    // who is asking is checked before a single byte of the body is read (uploads can be large)
    let user = if route.access != "public" || !token.is_empty() {
        session(app)
    } else {
        None
    };
    if route.access != "public" && user.is_none() {
        return json_response(
            StatusCode::UNAUTHORIZED,
            &json!({"error": t("Bitte anmelden", &[]), "login": true}),
            &[],
            false,
        )
        .into();
    }
    if route.access == "admin" {
        let u = user.as_ref().expect("checked above");
        if u["role"] != "admin" {
            crate::authlog::event(
                "forbidden",
                &[
                    ("user", u["name"].as_str().unwrap_or("")),
                    ("ip", &conn.ip),
                    ("path", &path),
                ],
            );
            return simple(403, &t("Dafür fehlen die Rechte", &[])).into();
        }
        if u["totp"] != true && app.setting_bool("admin_totp_required") {
            return json_response(
                StatusCode::FORBIDDEN,
                &json!({"error": t("Admins brauchen einen Zweitfaktor – bitte unter Konto einrichten", &[]), "totp_setup": true}),
                &[],
                false,
            ).into();
        }
    }
    let limit = match () {
        _ if route.raw_body => MAX_UPLOAD,
        _ if user.is_none() => MAX_BODY_STRANGER,
        _ => MAX_BODY,
    };
    if length > limit {
        // (a file of an upload is the one big body there is: the page puts its name in front)
        let why = if route.raw_body {
            t("Datei ist zu groß (höchstens 4 GB)", &[])
        } else {
            t("Anfrage zu groß", &[])
        };
        return json_response(StatusCode::PAYLOAD_TOO_LARGE, &json!({"error": why}), &[], true).into();
    }
    if route.raw_body && header_str(h, "content-length").is_empty() {
        return simple(411, &t("Ungültige Länge", &[])).into();
    }
    Checked::Go(Going {
        route,
        params,
        user,
        conn,
        length,
    })
}

/// The JSON a request brings along. A small body has no reason to trickle in: an absolute limit keeps slow senders
/// from holding their place.
async fn json_body(body: Body) -> Result<Value, Box<Response<Body>>> {
    let not_json = || Box::new(simple(400, &t("Ungültiges JSON", &[])));
    match tokio::time::timeout(BODY_READ_TIMEOUT, Limited::new(body, MAX_BODY).collect()).await {
        Ok(Ok(c)) => serde_json::from_slice(&c.to_bytes()).map_err(|_| not_json()),
        Ok(Err(_)) => Err(not_json()),
        Err(_) => Err(Box::new(simple(408, &t("Anfrage zu langsam", &[])))),
    }
}

async fn handle(app: Arc<App>, peer: SocketAddr, req: Request) -> Response<Body> {
    let (parts, body) = req.into_parts();
    let (method, path) = (parts.method.clone(), parts.uri.path().to_string());
    let Some(at_work) = place(&app.slots.work, WAIT).await else {
        return app.slots.refuse(&path);
    };
    let a = app.clone();
    let (parts, going, at_work) = blocking(move || {
        let checked = check(&a, peer, &parts);
        (parts, checked, at_work)
    })
    .await;
    let going = match going {
        Checked::Answer(r) => return r,
        Checked::Go(g) => g,
    };
    let (mut raw, mut json, mut at_work, mut at_door) = (None, Value::Null, Some(at_work), None);
    if going.user.is_none() {
        drop(at_work.take());
        at_door = app.slots.at_the_door(&going.conn.ip).await;
        if at_door.is_none() {
            return app.slots.refuse(&path);
        }
    }
    if going.route.raw_body {
        raw = Some(body);
    } else if going.length > 0 {
        let sending = match at_work.take() {
            Some(_) => place(&app.slots.bodies, WAIT).await,
            None => None,
        };
        if sending.is_none() && at_door.is_none() {
            return app.slots.refuse(&path);
        }
        json = match json_body(body).await {
            Ok(v) => v,
            Err(r) => return *r,
        };
    }
    if path == "/api/library/cover" {
        drop(at_work.take());
        at_work = place(&app.slots.covers, WAIT_COVER).await;
    } else if at_work.is_none() && at_door.is_none() {
        at_work = place(&app.slots.work, WAIT).await;
    }
    if at_work.is_none() && at_door.is_none() {
        return app.slots.refuse(&path);
    }
    // every handler runs on the blocking pool: whatever it reads from the disks, it never holds up the others
    let rt = tokio::runtime::Handle::current();
    blocking(move || {
        let _places = (at_work, at_door);
        rt.block_on(answer(app, method, path, &parts, going, raw, json))
    })
    .await
}

/// The handler of the route, and its answer as HTTP.
async fn answer(
    app: Arc<App>,
    method: Method,
    path: String,
    parts: &Parts,
    going: Going,
    raw: Option<Body>,
    body: Value,
) -> Response<Body> {
    let h = &parts.headers;
    let Going {
        route,
        params,
        user,
        conn,
        length,
    } = going;
    let query = parts
        .uri
        .query()
        .map(|q| {
            q.split('&')
                .map(|kv| {
                    let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
                    let dec = |s: &str| {
                        percent_encoding::percent_decode_str(&s.replace('+', " "))
                            .decode_utf8_lossy()
                            .into_owned()
                    };
                    (dec(k), dec(v))
                })
                .collect()
        })
        .unwrap_or_default();
    let https = is_https(&app, &conn, h);
    let conn_info = json!({"peer": conn.peer.to_string(), "trusted": conn.trusted, "proxied": conn.forwarded,
                           "host": header_str(h, "host").chars().take(200).collect::<String>(),
                           "forwarded_for": header_str(h, "x-forwarded-for").chars().take(300).collect::<String>(),
                           "forwarded_proto": header_str(h, "x-forwarded-proto").chars().take(20).collect::<String>()});
    let request = Req {
        method: method.clone(),
        path: path.clone(),
        query,
        body,
        raw,
        length,
        user,
        ip: conn.ip.clone(),
        https,
        token: cookie_token(h),
        agent: header_str(h, "user-agent").to_string(),
        bearer: header_str(h, "authorization")
            .strip_prefix("Bearer ")
            .unwrap_or("")
            .trim()
            .to_string(),
        conn: conn_info,
        cookies: header_str(h, "cookie").chars().take(8192).collect(),
        if_none_match: header_str(h, "if-none-match").chars().take(1024).collect(),
    };
    let audit = route.access == "admin" && method != Method::GET && method != Method::HEAD;
    let user_name = request.user_name();
    let ip = request.ip.clone();
    let reply = (route.handler)(app.clone(), request, params).await;
    if audit {
        app.audit(&user_name, &ip, &format!("{method} {path}"), "");
    }
    match reply {
        Reply::Json(status, v, extra) => packed_json(h, status, &v, extra, route.raw_body),
        Reply::Raw(status, ctype, body, extra) => respond(status, ctype, body, &extra, false),
        Reply::Stream(stream) => {
            let mut r = Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
                .header(header::CACHE_CONTROL, "no-store")
                .header("x-accel-buffering", "no");
            for (k, v) in SECURITY_HEADERS {
                r = r.header(k, v);
            }
            r.body(Body::from_stream(stream)).expect("valid response")
        }
    }
}

#[cfg(test)]
mod internal_error_tests {
    use super::*;

    #[test]
    fn only_a_number_leaves_the_server() {
        crate::text::set_language("de");
        let secret: Box<dyn std::any::Any + Send> = Box::new(String::from("SELECT pw FROM users /config/x"));
        let r = internal_error(&Method::GET, "/api/x", secret.as_ref());
        assert_eq!(r.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = futures_util::FutureExt::now_or_never(r.into_body().collect())
            .unwrap()
            .unwrap()
            .to_bytes();
        let v: Value = serde_json::from_slice(&body).unwrap();
        let rid = v["request_id"].as_str().unwrap();
        assert_eq!(rid.len(), 8);
        assert_eq!(
            v["error"],
            json!(format!(
                "Interner Fehler (Nr. {rid}) – Einzelheiten stehen im Protokoll"
            ))
        );
        assert!(!String::from_utf8_lossy(&body).contains("SELECT"));
    }
}
