//! Outgoing HTTP (ntfy, Telegram, Audible, indexers, SABnzbd, Audiobookshelf, Plex): blocking – call it off the async threads.
//! System certificates like Python's urllib; credentials never follow a redirect (`follow` = false).

use std::time::Duration;

use serde_json::Value;

use crate::text::t;

pub const USER_AGENT: &str = "Hoerwerk/7";

/// TLS for every outgoing connection: rustls on aws-lc-rs, which offers the hybrid post-quantum key exchange
/// X25519MLKEM768 first (and still speaks X25519 with servers that do not know it yet). One provider for the
/// whole process, built once.
pub fn tls_provider() -> std::sync::Arc<rustls::crypto::CryptoProvider> {
    static PROVIDER: std::sync::LazyLock<std::sync::Arc<rustls::crypto::CryptoProvider>> =
        std::sync::LazyLock::new(|| std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider()));
    PROVIDER.clone()
}

pub struct Resp {
    pub status: u16,
    pub body: Vec<u8>,
    pub retry_after: Option<String>,
    pub location: Option<String>,
}

impl Resp {
    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }

    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

pub struct Call<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: Vec<(String, String)>,
    pub body: Option<(String, Vec<u8>)>,
    pub timeout: Duration,
    pub follow: bool,
    pub limit: u64,
    /// Connect only to public addresses, decided on the very addresses that are then used (no re-resolving).
    pub public_only: bool,
    /// A proxy other than the one of the environment (`HTTPS_PROXY` …) – for the tests.
    #[cfg(test)]
    pub proxy: Option<ureq::Proxy>,
}

impl<'a> Call<'a> {
    pub fn new(method: &'a str, url: &'a str) -> Self {
        Call {
            method,
            url,
            headers: Vec::new(),
            body: None,
            timeout: Duration::from_secs(20),
            follow: true,
            limit: 8 << 20,
            public_only: false,
            #[cfg(test)]
            proxy: None,
        }
    }

    pub fn header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.to_string(), v.to_string()));
        self
    }

    pub fn json(mut self, v: &Value) -> Self {
        self.body = Some(("application/json".into(), serde_json::to_vec(v).unwrap_or_default()));
        self
    }

    pub fn body(mut self, ctype: &str, data: Vec<u8>) -> Self {
        self.body = Some((ctype.to_string(), data));
        self
    }

    pub fn timeout(mut self, secs: u64) -> Self {
        self.timeout = Duration::from_secs(secs);
        self
    }

    pub fn no_redirect(mut self) -> Self {
        self.follow = false;
        self
    }

    pub fn public_only(mut self) -> Self {
        self.public_only = true;
        self
    }

    pub fn limit(mut self, bytes: u64) -> Self {
        self.limit = bytes;
        self
    }

    /// Err = no answer at all (name, connection, TLS, timeout); every HTTP status is an Ok answer.
    pub fn send(self) -> Result<Resp, String> {
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(tls_provider())
            .build();
        let builder = ureq::Agent::config_builder()
            .timeout_global(Some(self.timeout))
            .max_redirects(if self.follow { 5 } else { 0 })
            .http_status_as_error(false)
            .user_agent(USER_AGENT)
            .tls_config(tls);
        #[cfg(test)]
        let builder = match &self.proxy {
            Some(p) => builder.proxy(Some(p.clone())),
            None => builder,
        };
        let config = builder.build();
        let agent = if self.public_only {
            ureq::Agent::with_parts(
                config,
                ureq::unversioned::transport::DefaultConnector::default(),
                PublicResolver,
            )
        } else {
            ureq::Agent::from(config)
        };
        let mut builder = ureq::http::Request::builder().method(self.method).uri(self.url);
        for (k, v) in &self.headers {
            builder = builder.header(k, v);
        }
        let (ctype, data) = self.body.unwrap_or_default();
        if !ctype.is_empty() {
            builder = builder.header("Content-Type", ctype);
        }

        let started = std::time::Instant::now();
        let target = if crate::text::debug_on() {
            without_keys(self.url)
        } else {
            String::new()
        };
        let method = self.method;
        // a GET has no body and must not announce an empty one ("Content-Length: 0"): CloudFront refuses that
        let sent = if data.is_empty() && matches!(method, "GET" | "HEAD") {
            agent.run(builder.body(()).map_err(|e| e.to_string())?)
        } else {
            agent.run(builder.body(data).map_err(|e| e.to_string())?)
        };
        let mut resp = match sent {
            Ok(r) => r,
            Err(e) => {
                crate::text::debug(
                    "http",
                    &format!(
                        "{method} {target} – keine Antwort nach {} ms: {}",
                        started.elapsed().as_millis(),
                        reason(&e)
                    ),
                );
                return Err(reason(&e));
            }
        };
        let status = resp.status().as_u16();
        crate::text::debug(
            "http",
            &format!("{method} {target} → {status} in {} ms", started.elapsed().as_millis()),
        );
        let header = |k: &str| resp.headers().get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
        let retry_after = header("retry-after");
        let location = header("location");
        let body = resp
            .body_mut()
            .with_config()
            .limit(self.limit)
            .read_to_vec()
            .map_err(|e| reason(&e))?;
        Ok(Resp {
            status,
            body,
            retry_after,
            location,
        })
    }
}

/// An address for the log: no query string, no user info and no Telegram bot token ("/bot<token>/…") – all may hold keys.
fn without_keys(url: &str) -> String {
    let u = url.split(['?', '#']).next().unwrap_or("");
    let u = match u.split_once("://") {
        Some((scheme, rest)) => format!("{scheme}://{}", rest.rsplit_once('@').map_or(rest, |x| x.1)),
        None => u.to_string(),
    };
    u.split('/')
        .map(|part| {
            let token = part.strip_prefix("bot").and_then(|x| x.split_once(':'));
            if token.is_some_and(|(id, _)| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit())) {
                "bot…"
            } else {
                part
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Why a request got no answer, in words for people – it ends up in messages and in the log.
fn reason(e: &ureq::Error) -> String {
    use std::io::ErrorKind as K;
    match e {
        ureq::Error::Timeout(_) => timeout_text(),
        ureq::Error::HostNotFound => t("Adresse nicht gefunden (DNS)", &[]),
        ureq::Error::Io(io) => match io.kind() {
            K::ConnectionRefused => t("Verbindung abgelehnt", &[]),
            K::ConnectionReset | K::ConnectionAborted | K::BrokenPipe | K::UnexpectedEof => {
                t("Verbindung abgebrochen", &[])
            }
            K::TimedOut => timeout_text(),
            K::HostUnreachable | K::NetworkUnreachable => t("Netz oder Rechner nicht erreichbar", &[]),
            _ => io.to_string(),
        },
        other => other.to_string(),
    }
}

/// What `send` answers when the other side took too long.
pub fn timeout_text() -> String {
    t("keine Antwort (Zeitüberschreitung)", &[])
}

pub fn get(url: &str) -> Call<'_> {
    Call::new("GET", url)
}

pub fn post(url: &str) -> Call<'_> {
    Call::new("POST", url)
}

/// scheme://host:port of an address – credentials only stay with the same server.
pub fn origin(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", ""));
    let hostport = rest.split(['/', '?', '#']).next().unwrap_or("");
    let hostport = hostport.rsplit_once('@').map_or(hostport, |x| x.1);
    let (host, port) = match hostport.strip_prefix('[') {
        Some(v6) => {
            let (h, p) = v6.split_once(']').unwrap_or((v6, ""));
            (h.to_string(), p.trim_start_matches(':').to_string())
        }
        None => match hostport.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), p.to_string()),
            None => (hostport.to_string(), String::new()),
        },
    };
    let scheme = scheme.to_lowercase();
    // ":443" spelled out is the same server as without it
    let port = match (scheme.as_str(), port.as_str()) {
        ("http", "80") | ("https", "443") => String::new(),
        _ => port,
    };
    format!("{scheme}://{}:{port}", host.to_lowercase())
}

/// Can what was typed as the address of a service be one? Empty is (the service is taken out). Without "http://" it
/// needs a dot or a port: a bare word is a name a password manager put into the wrong field. `Err` says it in words,
/// with `example` showing what belongs there.
pub fn check_address(typed: &str, example: &str) -> Result<(), String> {
    let typed = typed.trim();
    let whole = typed.contains("://");
    let url = if whole {
        typed.to_string()
    } else {
        format!("http://{typed}")
    };
    let server = typed.split(['/', '?', '#']).next().unwrap_or("");
    if typed.is_empty() || (valid_url(&url) && (whole || server.contains(['.', ':']))) {
        return Ok(());
    }
    Err(crate::text::t(
        "Bitte die ganze Adresse angeben, zum Beispiel {example}",
        &[("example", example)],
    ))
}

/// What an unexpected HTTP status means, in words – for messages a person reads (connection tests, errors of
/// a service): no bare "HTTP 500".
pub fn status_text(status: u16) -> String {
    match status {
        401 | 403 => crate::text::t("Zugangsdaten falsch", &[]),
        404 => crate::text::t("Adresse nicht gefunden (404)", &[]),
        500..=599 => crate::text::t("Serverfehler ({status})", &[("status", &status.to_string())]),
        _ => crate::text::t(
            "Unerwartete Antwort (HTTP {status})",
            &[("status", &status.to_string())],
        ),
    }
}

/// "Https://host" (a phone keyboard capitalises the first letter) -> "https://host": the scheme is lower case,
/// the rest stays as typed.
pub fn lower_scheme(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) if matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") => {
            format!("{}://{rest}", scheme.to_ascii_lowercase())
        }
        _ => url.to_string(),
    }
}

/// http(s) with a host name and – if given – a numeric port; no user:password@, no whitespace (notify._valid_url).
pub fn valid_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") || url.chars().any(char::is_whitespace) {
        return false;
    }
    let netloc = rest.split(['/', '?', '#']).next().unwrap_or("");
    if netloc.contains('@') {
        return false;
    }
    let (host, port) = match netloc.strip_prefix('[') {
        Some(v6) => match v6.split_once(']') {
            Some((h, p)) => (h, p.strip_prefix(':')),
            None => return false,
        },
        None => match netloc.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (netloc, None),
        },
    };
    !host.is_empty()
        && port.is_none_or(|p| {
            p.is_empty()
                || (p.len() <= 5 && p.chars().all(|c| c.is_ascii_digit()) && p.parse::<u32>().is_ok_and(|n| n <= 65535))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_gets_no_keys() {
        for (url, shown) in [
            (
                "https://api.telegram.org/bot123456:AAE-geheim/sendMessage",
                "https://api.telegram.org/bot…/sendMessage",
            ),
            ("https://u:p@x.example/api?apikey=geheim#a", "https://x.example/api"),
            ("https://bot.example:8443/bottle/1", "https://bot.example:8443/bottle/1"),
        ] {
            assert_eq!(without_keys(url), shown);
        }
    }

    #[test]
    fn outgoing_tls_offers_the_post_quantum_key_exchange_first() {
        let p = tls_provider();
        let names: Vec<String> = p.kx_groups.iter().map(|g| format!("{:?}", g.name())).collect();
        assert_eq!(names.first().map(String::as_str), Some("X25519MLKEM768"), "{names:?}");
        assert!(
            names.iter().any(|n| n == "X25519"),
            "classic fallback for older servers: {names:?}"
        );
        assert!(
            std::sync::Arc::ptr_eq(&p, &tls_provider()),
            "one provider for the whole process"
        );
    }

    /// Amazon hands its pictures out through three networks in turn, and one of them (CloudFront) answers a GET that
    /// announces a body of 0 bytes with "400 Bad Request": covers were missing at random.
    #[test]
    fn a_request_without_a_body_does_not_announce_one() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/x", l.local_addr().unwrap().port());
        let heads = std::thread::spawn(move || {
            (0..3)
                .map(|_| {
                    let (mut c, _) = l.accept().unwrap();
                    let mut buf = [0u8; 4096];
                    let n = c.read(&mut buf).unwrap();
                    c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .unwrap();
                    String::from_utf8_lossy(&buf[..n]).to_lowercase()
                })
                .collect::<Vec<_>>()
        });
        assert!(get(&url).send().unwrap().ok());
        assert!(post(&url).body("text/plain", b"abc".to_vec()).send().unwrap().ok());
        assert!(post(&url).send().unwrap().ok());
        let heads = heads.join().unwrap();
        assert!(
            !heads[0].contains("content-length") && !heads[0].contains("transfer-encoding"),
            "{}",
            heads[0]
        );
        assert!(heads[1].contains("content-length: 3"), "{}", heads[1]);
        assert!(heads[2].contains("content-length: 0"), "{}", heads[2]); // a POST says that it is empty
    }

    #[test]
    fn public_only_never_connects_to_loopback() {
        // a listener that must not be reached, even though the URL points straight at it
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let url = format!("http://127.0.0.1:{}/", l.local_addr().unwrap().port());
        assert!(Call::new("GET", &url).timeout(3).public_only().send().is_err());
        assert!(l.accept().is_err(), "a connection was made");
        let url = format!("http://localhost:{}/", l.local_addr().unwrap().port());
        assert!(Call::new("GET", &url).timeout(3).public_only().send().is_err());
        assert!(l.accept().is_err(), "a connection was made");
    }

    #[test]
    fn public_only_goes_out_through_the_proxy() {
        // HTTPS_PROXY on this machine (a VPN container, a company proxy): the proxy's own address is local, the
        // target is looked up by the proxy – asking the catalogs must work through it
        use std::io::{BufRead, BufReader, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let seen = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut first = String::new();
            r.read_line(&mut first).unwrap();
            let mut line = String::new();
            while r.read_line(&mut line).is_ok_and(|n| n > 2) {
                line.clear();
            }
            (&s).write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").unwrap();
            while r.read_line(&mut line).is_ok_and(|n| n > 2) {
                line.clear();
            }
            (&s).write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .unwrap();
            first
        });
        let mut call = Call::new("GET", "http://services.dnb.example/sru")
            .timeout(5)
            .public_only();
        call.proxy = Some(ureq::Proxy::new(&proxy).unwrap());
        let resp = call.send().expect("through the proxy");
        assert_eq!((resp.status, resp.body.as_slice()), (200, b"ok".as_slice()));
        assert!(seen.join().unwrap().starts_with("CONNECT services.dnb.example:80 "));
    }

    #[test]
    fn failures_read_as_words_not_os_codes() {
        use std::io::{Error, ErrorKind as K};
        let io = |k: K| reason(&ureq::Error::Io(Error::from(k)));
        assert_eq!(io(K::ConnectionRefused), "Verbindung abgelehnt");
        assert_eq!(io(K::ConnectionReset), "Verbindung abgebrochen");
        assert_eq!(io(K::TimedOut), timeout_text());
        assert_eq!(reason(&ureq::Error::HostNotFound), "Adresse nicht gefunden (DNS)");
        // a real refused connection, as the user would meet it
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let Err(e) = Call::new("GET", &format!("http://127.0.0.1:{port}/")).timeout(3).send() else {
            panic!("nothing listens there")
        };
        assert!(!e.contains("os error"), "{e}");
    }

    #[test]
    fn addresses() {
        assert_eq!(origin("https://NTFY.example:8443/x"), "https://ntfy.example:8443");
        assert_eq!(origin("https://ntfy.sh"), "https://ntfy.sh:");
        assert_eq!(origin("HTTPS://ntfy.sh:443/x"), origin("https://ntfy.sh"));
        assert_ne!(origin("http://ntfy.sh:443"), origin("http://ntfy.sh"));
        for good in [
            "",
            "http://tower",
            "tower:13378",
            "10.0.0.2",
            "[::1]:80",
            "ntfy.sh/topic",
        ] {
            assert!(check_address(good, "").is_ok(), "{good}");
        }
        for bad in [
            "name",
            "name/a.b",
            "me@tower.lan",
            "two words.example",
            "ftp://tower.lan",
            "http://",
        ] {
            assert!(check_address(bad, "").is_err(), "{bad}");
        }
        assert!(valid_url("https://ntfy.sh") && valid_url("http://10.0.0.2:8080/x"));
        for bad in [
            "ftp://x",
            "https://u:p@x",
            "https://x:alert(1)",
            "https://",
            "https://a b",
            "x",
        ] {
            assert!(!valid_url(bad), "{bad}");
        }
    }
}

/// Resolves like the system does, then drops every non-public address. The connection (and with it the TLS name
/// check) uses exactly what this returns, so a second lookup cannot swap in an internal address afterwards.
#[derive(Debug)]
struct PublicResolver;

impl ureq::unversioned::resolver::Resolver for PublicResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        use ureq::unversioned::resolver::DefaultResolver;
        // the way out through a proxy (HTTPS_PROXY): the proxy sits on this machine or in the LAN by nature, and it
        // looks up the target itself – this resolver never sees the target then, the caller checks it by its name
        let port = |u: &ureq::http::Uri| {
            u.port_u16()
                .or(u.scheme_str().map(|s| if s == "https" { 443 } else { 80 }))
        };
        if config
            .proxy()
            .is_some_and(|p| uri.host() == Some(p.host()) && port(uri) == Some(p.port()))
        {
            return DefaultResolver::default().resolve(uri, config, timeout);
        }
        let all = DefaultResolver::default().resolve(uri, config, timeout)?;
        let mut out = self.empty();
        for a in all.iter().filter(|a| crate::audible::global(a.ip())) {
            out.push(*a);
        }
        if out.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(out)
    }
}
