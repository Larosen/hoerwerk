//! OpenID Connect – sign in with Authelia, Authentik, Keycloak, Pocket ID, Zitadel, Kanidm & co.
//!
//! Only what the current guidance allows (OAuth 2.0 Security BCP, RFC 9700; OpenID Connect Core 1.0):
//! * the authorization code flow with PKCE (S256) – no implicit or hybrid flow, no tokens in the address bar;
//! * `state` bound to the browser by a cookie, `nonce` bound to the ID token, both single-use;
//! * the issuer of the response checked (RFC 9207) when the provider sends it – required when it says it does;
//! * the ID token's signature checked against the provider's keys (JWKS) – asymmetric algorithms only, never
//!   `none` or a shared secret; then issuer, audience, authorized party, expiry, issue time and nonce;
//! * the discovery document must name exactly the issuer it was fetched for (mix-up attacks), all endpoints https.
//!
//! The protocol pieces here are pure (no network, no database) – web/sso.rs does the calls and the accounts.

use aws_lc_rs::signature::{self, RsaPublicKeyComponents, UnparsedPublicKey};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

/// Signature algorithms an ID token may use (JWA names). Symmetric ones (HS*) and `none` are refused.
pub const ALGORITHMS: &[&str] = &[
    "RS256", "RS384", "RS512", "PS256", "PS384", "PS512", "ES256", "ES384", "EdDSA",
];
/// Clock difference tolerated between Hörwerk and the provider.
const LEEWAY: f64 = 120.0;
/// An ID token is a few kilobytes; anything far larger is not one.
const MAX_TOKEN: usize = 32 * 1024;
/// The scopes Hörwerk asks for – those of them the provider offers, when its document says which.
const SCOPES: [&str; 4] = ["openid", "profile", "email", "groups"];

/// What Hörwerk needs of a provider's discovery document (`/.well-known/openid-configuration`).
#[derive(Clone, Debug, PartialEq)]
pub struct Provider {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub userinfo_endpoint: String,
    pub jwks_uri: String,
    /// RFC 9207: the provider puts `iss` into every authorization response – then it must be there
    pub iss_parameter: bool,
    /// how the client secret goes to the token endpoint: "client_secret_basic" or "client_secret_post"
    pub auth_method: String,
    /// the scopes asked for: `openid profile email groups`, without those the document says the provider lacks
    /// (Keycloak, Google and Entra refuse a scope they do not know – Authentik sends the groups with `profile`)
    pub scope: String,
}

/// An address the provider may send the browser or Hörwerk to: https – or http on this very machine (a test setup).
pub fn secure_url(url: &str) -> bool {
    if !crate::http::valid_url(url) || url.contains('#') {
        return false;
    }
    if url.starts_with("https://") {
        return true;
    }
    let host = crate::http::origin(url);
    url.starts_with("http://")
        && (host.starts_with("http://127.0.0.1:")
            || host.starts_with("http://localhost:")
            || host.starts_with("http://[::1]:"))
}

/// The issuer as an admin pastes it, ready to fetch the document for: `https://` added when the scheme is missing,
/// a pasted `/.well-known/openid-configuration` taken off (the trailing slash Authentik uses stays).
pub fn normalize_issuer(entered: &str) -> String {
    let mut s = entered.trim().to_string();
    if !s.is_empty() && !s.contains("://") {
        s = format!("https://{s}");
    }
    if let Some(base) = s
        .trim_end_matches('/')
        .strip_suffix("/.well-known/openid-configuration")
    {
        s = base.to_string();
    }
    s
}

/// Which product a provider is, read from the paths of its endpoints – only to suggest the name on the button.
pub fn product(p: &Provider) -> &'static str {
    let (auth, token) = (p.authorization_endpoint.as_str(), p.token_endpoint.as_str());
    if auth.contains("/application/o/") {
        "Authentik"
    } else if auth.contains("/protocol/openid-connect/") {
        "Keycloak"
    } else if auth.ends_with("/api/oidc/authorization") {
        "Authelia"
    } else if token.ends_with("/api/oidc/token") {
        "Pocket ID"
    } else if auth.contains("/oauth/v2/authorize") {
        "Zitadel"
    } else if auth.trim_end_matches('/').ends_with("/ui/oauth2") {
        "Kanidm"
    } else {
        ""
    }
}

/// Kanidm names the client in its issuer (`…/oauth2/openid/<client>`): the client ID to suggest.
pub fn client_id_hint(p: &Provider) -> String {
    if product(p) != "Kanidm" {
        return String::new();
    }
    p.issuer
        .split_once("/oauth2/openid/")
        .map(|(_, rest)| rest.trim_end_matches('/'))
        .filter(|id| !id.is_empty() && !id.contains('/'))
        .unwrap_or("")
        .to_string()
}

/// Where the discovery document of an issuer lives (OpenID Connect Discovery 1.0, section 4).
pub fn discovery_url(issuer: &str) -> String {
    format!("{}/.well-known/openid-configuration", issuer.trim_end_matches('/'))
}

/// The issuer as it is entered (with or without the trailing slash Authentik uses) and as the document names it
/// must be the same – the document's spelling is the one every ID token has to carry.
pub fn parse_discovery(entered: &str, doc: &Value) -> Result<Provider, String> {
    let s = |k: &str| doc.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let issuer = s("issuer");
    if issuer.is_empty() || issuer.trim_end_matches('/') != entered.trim().trim_end_matches('/') {
        return Err(format!("the document names the issuer {issuer:?}, not {entered:?}"));
    }
    if !secure_url(&issuer) || issuer.contains('?') {
        return Err("the issuer must be an https address without query".into());
    }
    let mut p = Provider {
        issuer,
        authorization_endpoint: s("authorization_endpoint"),
        token_endpoint: s("token_endpoint"),
        userinfo_endpoint: s("userinfo_endpoint"),
        jwks_uri: s("jwks_uri"),
        iss_parameter: doc
            .get("authorization_response_iss_parameter_supported")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        auth_method: String::new(),
        scope: String::new(),
    };
    for (name, url) in [
        ("authorization_endpoint", &p.authorization_endpoint),
        ("token_endpoint", &p.token_endpoint),
        ("jwks_uri", &p.jwks_uri),
    ] {
        if !secure_url(url) {
            return Err(format!("{name} is missing or not https"));
        }
    }
    if !p.userinfo_endpoint.is_empty() && !secure_url(&p.userinfo_endpoint) {
        return Err("userinfo_endpoint is not https".into());
    }
    let list = |k: &str| -> Vec<String> {
        doc.get(k)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
            .unwrap_or_default()
    };
    let offered = list("scopes_supported");
    p.scope = SCOPES
        .iter()
        .filter(|s| **s == "openid" || offered.is_empty() || offered.iter().any(|o| o == *s))
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    let types = list("response_types_supported");
    if !types.is_empty() && !types.iter().any(|t| t == "code") {
        return Err("the provider does not offer the authorization code flow".into());
    }
    let pkce = list("code_challenge_methods_supported");
    if !pkce.is_empty() && !pkce.iter().any(|m| m == "S256") {
        return Err("the provider does not offer PKCE with S256".into());
    }
    // the default when the document says nothing is client_secret_basic (RFC 8414, section 2)
    let methods = list("token_endpoint_auth_methods_supported");
    p.auth_method = if methods.is_empty() || methods.iter().any(|m| m == "client_secret_basic") {
        "client_secret_basic".into()
    } else if methods.iter().any(|m| m == "client_secret_post") {
        "client_secret_post".into()
    } else {
        return Err("the provider offers neither client_secret_basic nor client_secret_post".into());
    };
    Ok(p)
}

/// 32 random bytes, base64url – for state, nonce, the PKCE verifier and the flow cookie.
pub fn random_token() -> String {
    use rand::Rng;
    let mut b = [0u8; 32];
    rand::rng().fill_bytes(&mut b);
    URL_SAFE_NO_PAD.encode(b)
}

/// The PKCE challenge of a verifier (RFC 7636, S256).
pub fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Everything but the unreserved characters of RFC 3986 is percent-encoded.
const QUERY: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

fn enc(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, QUERY).to_string()
}

/// Where the browser goes to sign in.
pub fn authorization_url(
    p: &Provider,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    nonce: &str,
    verifier: &str,
) -> String {
    let sep = if p.authorization_endpoint.contains('?') {
        '&'
    } else {
        '?'
    };
    format!(
        "{}{sep}response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&nonce={}&code_challenge={}&code_challenge_method=S256",
        p.authorization_endpoint,
        enc(client_id),
        enc(redirect_uri),
        enc(&p.scope),
        enc(state),
        enc(nonce),
        enc(&challenge(verifier)),
    )
}

/// The form for the token endpoint and the headers that go with it (client authentication, RFC 6749 2.3.1).
pub fn token_request(
    p: &Provider,
    client_id: &str,
    secret: &str,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
) -> (String, Vec<(String, String)>) {
    let mut form = format!(
        "grant_type=authorization_code&code={}&redirect_uri={}&code_verifier={}",
        enc(code),
        enc(redirect_uri),
        enc(verifier)
    );
    let mut headers = vec![("Accept".to_string(), "application/json".to_string())];
    if secret.is_empty() {
        form.push_str(&format!("&client_id={}", enc(client_id))); // a public client
    } else if p.auth_method == "client_secret_post" {
        form.push_str(&format!("&client_id={}&client_secret={}", enc(client_id), enc(secret)));
    } else {
        // both parts form-encoded before base64 – a secret with ":" or "%" in it otherwise fails at some providers
        let pair = format!(
            "{}:{}",
            enc(client_id).replace("%20", "+"),
            enc(secret).replace("%20", "+")
        );
        headers.push(("Authorization".into(), format!("Basic {}", STANDARD.encode(pair))));
    }
    (form, headers)
}

/// Why an ID token was not accepted. `UnknownKey`: the provider may have rotated its keys – fetch them once more.
#[derive(Debug, PartialEq)]
pub enum TokenError {
    UnknownKey,
    Invalid(String),
}

fn invalid<T>(why: impl Into<String>) -> Result<T, TokenError> {
    Err(TokenError::Invalid(why.into()))
}

fn b64url(part: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(part.trim_end_matches('=')).ok()
}

/// What the ID token must match besides its signature.
pub struct Expect<'a> {
    pub issuer: &'a str,
    pub client_id: &'a str,
    pub nonce: &'a str,
    pub now: f64,
}

/// Check an ID token completely and hand back its claims (OpenID Connect Core 1.0, 3.1.3.7).
pub fn verify_id_token(token: &str, jwks: &Value, want: &Expect) -> Result<Map<String, Value>, TokenError> {
    if token.len() > MAX_TOKEN {
        return invalid("too large");
    }
    let parts: Vec<&str> = token.split('.').collect();
    let [head, body, sig] = parts[..] else {
        return invalid("not a signed JWT (encrypted ID tokens are not supported)");
    };
    let header: Value = b64url(head)
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| TokenError::Invalid("unreadable header".into()))?;
    let alg = header.get("alg").and_then(Value::as_str).unwrap_or("");
    if !ALGORITHMS.contains(&alg) {
        return invalid(format!("algorithm {alg:?} is not allowed"));
    }
    if header.get("crit").is_some() {
        return invalid("critical header extensions are not supported");
    }
    let signature = b64url(sig).ok_or_else(|| TokenError::Invalid("unreadable signature".into()))?;
    let kid = header.get("kid").and_then(Value::as_str);
    let keys: Vec<&Value> = jwks
        .get("keys")
        .and_then(Value::as_array)
        .map(|k| k.iter().filter(|k| key_fits(k, alg, kid)).collect())
        .unwrap_or_default();
    if keys.is_empty() {
        return Err(TokenError::UnknownKey);
    }
    let message = format!("{head}.{body}");
    if !keys
        .iter()
        .any(|k| verify_signature(alg, k, message.as_bytes(), &signature))
    {
        return invalid("signature does not match");
    }
    let claims: Map<String, Value> = b64url(body)
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| TokenError::Invalid("unreadable claims".into()))?;
    check_claims(&claims, want)?;
    Ok(claims)
}

fn check_claims(c: &Map<String, Value>, want: &Expect) -> Result<(), TokenError> {
    let s = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("");
    let n = |k: &str| c.get(k).and_then(Value::as_f64);
    if s("iss") != want.issuer {
        return invalid(format!("issuer {:?} instead of {:?}", s("iss"), want.issuer));
    }
    let audiences: Vec<&str> = match c.get("aud") {
        Some(Value::String(a)) => vec![a.as_str()],
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    };
    if !audiences.contains(&want.client_id) {
        return invalid("issued for another client (aud)");
    }
    let azp = s("azp");
    if (audiences.len() > 1 || !azp.is_empty()) && azp != want.client_id {
        return invalid("issued for another client (azp)");
    }
    match n("exp") {
        Some(exp) if exp + LEEWAY > want.now => {}
        Some(_) => return invalid("expired"),
        None => return invalid("no expiry"),
    }
    match n("iat") {
        Some(iat) if iat <= want.now + LEEWAY => {}
        Some(_) => return invalid("issued in the future"),
        None => return invalid("no issue time"),
    }
    if n("nbf").is_some_and(|nbf| nbf > want.now + LEEWAY) {
        return invalid("not valid yet");
    }
    if !same(s("nonce"), want.nonce) || want.nonce.is_empty() {
        return invalid("nonce does not match");
    }
    let sub = s("sub");
    if sub.is_empty() || sub.len() > 255 {
        return invalid("no subject");
    }
    Ok(())
}

/// Compare two secrets in constant time.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A key of the set that may have made this signature: same id (if the token names one), a signing key, its type and
/// curve matching the algorithm, and – if the key names an algorithm – that very one.
fn key_fits(k: &Value, alg: &str, kid: Option<&str>) -> bool {
    let s = |name: &str| k.get(name).and_then(Value::as_str);
    if kid.is_some() && s("kid") != kid {
        return false;
    }
    if s("use").is_some_and(|u| u != "sig") || s("alg").is_some_and(|a| a != alg) {
        return false;
    }
    match (alg, s("kty"), s("crv")) {
        (a, Some("RSA"), _) if a.starts_with("RS") || a.starts_with("PS") => true,
        ("ES256", Some("EC"), Some("P-256")) | ("ES384", Some("EC"), Some("P-384")) => true,
        ("EdDSA", Some("OKP"), Some("Ed25519")) => true,
        _ => false,
    }
}

fn verify_signature(alg: &str, k: &Value, message: &[u8], sig: &[u8]) -> bool {
    let part = |name: &str| k.get(name).and_then(Value::as_str).and_then(b64url);
    match alg {
        "RS256" | "RS384" | "RS512" | "PS256" | "PS384" | "PS512" => {
            let (Some(n), Some(e)) = (part("n"), part("e")) else {
                return false;
            };
            let params: &signature::RsaParameters = match alg {
                "RS256" => &signature::RSA_PKCS1_2048_8192_SHA256,
                "RS384" => &signature::RSA_PKCS1_2048_8192_SHA384,
                "RS512" => &signature::RSA_PKCS1_2048_8192_SHA512,
                "PS256" => &signature::RSA_PSS_2048_8192_SHA256,
                "PS384" => &signature::RSA_PSS_2048_8192_SHA384,
                _ => &signature::RSA_PSS_2048_8192_SHA512,
            };
            RsaPublicKeyComponents { n: &n, e: &e }
                .verify(params, message, sig)
                .is_ok()
        }
        "ES256" | "ES384" => {
            let (Some(x), Some(y)) = (part("x"), part("y")) else {
                return false;
            };
            let (size, params) = if alg == "ES256" {
                (32, &signature::ECDSA_P256_SHA256_FIXED)
            } else {
                (48, &signature::ECDSA_P384_SHA384_FIXED)
            };
            if x.len() != size || y.len() != size {
                return false;
            }
            let point = [&[4u8][..], &x, &y].concat(); // uncompressed point
            UnparsedPublicKey::new(params, point).verify(message, sig).is_ok()
        }
        "EdDSA" => part("x").is_some_and(|x| {
            UnparsedPublicKey::new(&signature::ED25519, x)
                .verify(message, sig)
                .is_ok()
        }),
        _ => false,
    }
}

/// The provider says the person proved more than a password (RFC 8176 `amr`): a second factor or a passkey.
pub fn strong_auth(claims: &Map<String, Value>) -> bool {
    const STRONG: &[&str] = &[
        "mfa", "otp", "hwk", "swk", "sc", "fpt", "face", "iris", "retina", "vbm", "pop",
    ];
    claims
        .get("amr")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().filter_map(Value::as_str).any(|m| STRONG.contains(&m)))
}

/// The groups the provider names – `groups` as Authelia, Authentik, Pocket ID and Kanidm send it (Keycloak with
/// the usual group mapper); a single string counts as one group.
pub fn groups(claims: &Map<String, Value>) -> Vec<String> {
    match claims.get("groups") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .map(|g| g.trim_start_matches('/').to_string())
            .collect(),
        Some(Value::String(g)) => vec![g.trim_start_matches('/').to_string()],
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::rand::SystemRandom;
    use aws_lc_rs::signature::{EcdsaKeyPair, Ed25519KeyPair, KeyPair, RsaKeyPair};
    use serde_json::json;

    // a 2048-bit RSA key made for these tests only (openssl genpkey -algorithm RSA -outform DER: PKCS#1)
    const RSA_DER: &str = include_str!("../tests/oidc_test_rsa.b64");

    fn b64(v: &[u8]) -> String {
        URL_SAFE_NO_PAD.encode(v)
    }

    fn claims(nonce: &str) -> Value {
        json!({"iss": "https://auth.example.org", "aud": "hoerwerk", "sub": "u-1", "exp": 2000.0, "iat": 1000.0,
               "nonce": nonce, "preferred_username": "anna", "groups": ["/family", "hoerwerk-admins"], "amr": ["pwd", "otp"]})
    }

    fn want(nonce: &str) -> Expect<'_> {
        Expect {
            issuer: "https://auth.example.org",
            client_id: "hoerwerk",
            nonce,
            now: 1500.0,
        }
    }

    fn sign_with(alg: &str, kid: &str, body: &Value, sign: impl Fn(&[u8]) -> Vec<u8>) -> String {
        let head = b64(json!({"alg": alg, "kid": kid, "typ": "JWT"}).to_string().as_bytes());
        let body = b64(body.to_string().as_bytes());
        let msg = format!("{head}.{body}");
        format!("{msg}.{}", b64(&sign(msg.as_bytes())))
    }

    fn rsa() -> (RsaKeyPair, Value) {
        let der = STANDARD.decode(RSA_DER.trim()).unwrap();
        let key = RsaKeyPair::from_der(&der).unwrap();
        let p = RsaPublicKeyComponents::<Vec<u8>>::from(key.public_key());
        let jwk = json!({"kty": "RSA", "kid": "r1", "use": "sig", "n": b64(&p.n), "e": b64(&p.e)});
        (key, jwk)
    }

    fn rs256(key: &RsaKeyPair, body: &Value) -> String {
        sign_with("RS256", "r1", body, |m| {
            let mut sig = vec![0; key.public_modulus_len()];
            key.sign(&signature::RSA_PKCS1_SHA256, &SystemRandom::new(), m, &mut sig)
                .unwrap();
            sig
        })
    }

    #[test]
    fn rs256_ps256_es256_and_eddsa_tokens_are_accepted() {
        let (key, jwk) = rsa();
        let jwks = json!({"keys": [jwk]});
        let got = verify_id_token(&rs256(&key, &claims("n1")), &jwks, &want("n1")).unwrap();
        assert_eq!(got["preferred_username"], "anna");
        let ps = sign_with("PS256", "r1", &claims("n1"), |m| {
            let mut sig = vec![0; key.public_modulus_len()];
            key.sign(&signature::RSA_PSS_SHA256, &SystemRandom::new(), m, &mut sig)
                .unwrap();
            sig
        });
        assert!(verify_id_token(&ps, &jwks, &want("n1")).is_ok());

        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let ec = EcdsaKeyPair::from_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref()).unwrap();
        let point = ec.public_key().as_ref();
        let ec_jwk = json!({"kty": "EC", "crv": "P-256", "kid": "e1", "x": b64(&point[1..33]), "y": b64(&point[33..])});
        let es = sign_with("ES256", "e1", &claims("n2"), |m| {
            ec.sign(&rng, m).unwrap().as_ref().to_vec()
        });
        assert!(verify_id_token(&es, &json!({"keys": [ec_jwk]}), &want("n2")).is_ok());

        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let ed = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let ed_jwk = json!({"kty": "OKP", "crv": "Ed25519", "kid": "d1", "x": b64(ed.public_key().as_ref())});
        let eddsa = sign_with("EdDSA", "d1", &claims("n3"), |m| ed.sign(m).as_ref().to_vec());
        assert!(verify_id_token(&eddsa, &json!({"keys": [ed_jwk]}), &want("n3")).is_ok());
    }

    #[test]
    fn forged_or_wrong_tokens_are_refused() {
        let (key, jwk) = rsa();
        let jwks = json!({"keys": [jwk]});
        let bad = |body: Value, w: Expect| verify_id_token(&rs256(&key, &body), &jwks, &w);
        let mut c = claims("n1");
        c["iss"] = json!("https://evil.example.org");
        assert!(bad(c, want("n1")).is_err(), "other issuer");
        let mut c = claims("n1");
        c["aud"] = json!("other-app");
        assert!(bad(c, want("n1")).is_err(), "other audience");
        let mut c = claims("n1");
        c["aud"] = json!(["hoerwerk", "other-app"]);
        assert!(bad(c, want("n1")).is_err(), "several audiences without azp");
        let mut c = claims("n1");
        c["aud"] = json!(["hoerwerk", "other-app"]);
        c["azp"] = json!("hoerwerk");
        assert!(bad(c, want("n1")).is_ok(), "several audiences, azp is us");
        let mut c = claims("n1");
        c["exp"] = json!(1000.0);
        assert!(bad(c, want("n1")).is_err(), "expired");
        let mut c = claims("n1");
        c["iat"] = json!(9000.0);
        assert!(bad(c, want("n1")).is_err(), "from the future");
        assert!(bad(claims("n1"), want("n2")).is_err(), "other nonce (replayed token)");
        assert!(bad(claims(""), want("")).is_err(), "no nonce at all");
        let mut c = claims("n1");
        c.as_object_mut().unwrap().remove("sub");
        assert!(bad(c, want("n1")).is_err(), "no subject");

        // the signature must cover exactly these claims: another body under the same signature fails
        let token = rs256(&key, &claims("n1"));
        let mut parts: Vec<String> = token.split('.').map(String::from).collect();
        let mut c = claims("n1");
        c["sub"] = json!("admin");
        parts[1] = b64(c.to_string().as_bytes());
        assert_eq!(
            verify_id_token(&parts.join("."), &jwks, &want("n1")),
            Err(TokenError::Invalid("signature does not match".into()))
        );
        // "none" and a shared secret (HS256 with the public key as secret – the classic confusion) are refused
        let none = format!(
            "{}.{}.",
            b64(br#"{"alg":"none"}"#),
            b64(claims("n1").to_string().as_bytes())
        );
        assert!(matches!(
            verify_id_token(&none, &jwks, &want("n1")),
            Err(TokenError::Invalid(_))
        ));
        let hs = sign_with("HS256", "r1", &claims("n1"), |_| vec![1, 2, 3]);
        assert!(matches!(
            verify_id_token(&hs, &jwks, &want("n1")),
            Err(TokenError::Invalid(_))
        ));
        // an unknown key id: the keys may have been rotated – the caller fetches them once more
        let other = json!({"keys": [{"kty": "RSA", "kid": "r2", "n": "AQAB", "e": "AQAB"}]});
        assert_eq!(
            verify_id_token(&token, &other, &want("n1")),
            Err(TokenError::UnknownKey)
        );
        // a key meant for encryption or for another algorithm does not count
        let mut enc_key = jwks["keys"][0].clone();
        enc_key["use"] = json!("enc");
        assert_eq!(
            verify_id_token(&token, &json!({"keys": [enc_key]}), &want("n1")),
            Err(TokenError::UnknownKey)
        );
        // five parts: an encrypted token
        assert!(verify_id_token("a.b.c.d.e", &jwks, &want("n1")).is_err());
    }

    #[test]
    fn discovery_must_name_the_entered_issuer_and_use_https() {
        let doc = json!({"issuer": "https://auth.example.org/application/o/hoerwerk/",
            "authorization_endpoint": "https://auth.example.org/application/o/authorize/",
            "token_endpoint": "https://auth.example.org/application/o/token/",
            "userinfo_endpoint": "https://auth.example.org/application/o/userinfo/",
            "jwks_uri": "https://auth.example.org/application/o/hoerwerk/jwks/",
            "response_types_supported": ["code", "id_token"], "code_challenge_methods_supported": ["plain", "S256"],
            "token_endpoint_auth_methods_supported": ["client_secret_post", "client_secret_basic"],
            "authorization_response_iss_parameter_supported": true});
        // entered without the trailing slash Authentik uses: the document's spelling is kept for the checks
        let p = parse_discovery("https://auth.example.org/application/o/hoerwerk", &doc).unwrap();
        assert_eq!(p.issuer, "https://auth.example.org/application/o/hoerwerk/");
        assert_eq!(p.auth_method, "client_secret_basic");
        assert!(p.iss_parameter);
        // a document that names another issuer (mix-up) or plain http is refused
        assert!(parse_discovery("https://auth.example.org/application/o/other", &doc).is_err());
        let mut http = doc.clone();
        http["token_endpoint"] = json!("http://auth.example.org/token");
        assert!(parse_discovery("https://auth.example.org/application/o/hoerwerk/", &http).is_err());
        let mut no_pkce = doc.clone();
        no_pkce["code_challenge_methods_supported"] = json!(["plain"]);
        assert!(parse_discovery("https://auth.example.org/application/o/hoerwerk/", &no_pkce).is_err());
        // a test provider on this machine may use http
        assert!(secure_url("http://127.0.0.1:9091/authorize"));
        assert!(!secure_url("http://192.168.1.5:9091/authorize"));
        assert!(!secure_url("https://user:pw@auth.example.org/"));
    }

    #[test]
    fn only_the_scopes_the_provider_offers_are_asked_for() {
        let doc = json!({"issuer": "https://kc.example/realms/home",
            "authorization_endpoint": "https://kc.example/realms/home/protocol/openid-connect/auth",
            "token_endpoint": "https://kc.example/realms/home/protocol/openid-connect/token",
            "jwks_uri": "https://kc.example/realms/home/protocol/openid-connect/certs"});
        // the document says nothing: all four, as always
        assert_eq!(
            parse_discovery("https://kc.example/realms/home", &doc).unwrap().scope,
            "openid profile email groups"
        );
        // Keycloak without a client scope "groups" refuses the request with it – it is left out
        let mut kc = doc.clone();
        kc["scopes_supported"] = json!(["openid", "profile", "email", "roles", "web-origins"]);
        let p = parse_discovery("https://kc.example/realms/home", &kc).unwrap();
        assert_eq!(p.scope, "openid profile email");
        assert!(
            authorization_url(&p, "hw", "https://h.example/cb", "S", "N", "V")
                .contains("&scope=openid%20profile%20email&")
        );
        // openid is asked for even when a document forgets to list it
        kc["scopes_supported"] = json!(["email", "groups"]);
        assert_eq!(
            parse_discovery("https://kc.example/realms/home", &kc).unwrap().scope,
            "openid email groups"
        );
    }

    #[test]
    fn a_pasted_issuer_is_tidied_and_the_product_recognised() {
        assert_eq!(normalize_issuer(" auth.example.de "), "https://auth.example.de");
        assert_eq!(
            normalize_issuer("https://auth.example.de/.well-known/openid-configuration/"),
            "https://auth.example.de"
        );
        assert_eq!(
            normalize_issuer("https://ak.example/application/o/hw/.well-known/openid-configuration"),
            "https://ak.example/application/o/hw"
        );
        assert_eq!(
            normalize_issuer("https://ak.example/application/o/hw/"),
            "https://ak.example/application/o/hw/"
        );
        assert_eq!(normalize_issuer("http://127.0.0.1:9091"), "http://127.0.0.1:9091");
        assert_eq!(normalize_issuer("  "), "");
        let at = |issuer: &str, auth: &str, token: &str| Provider {
            issuer: issuer.into(),
            authorization_endpoint: auth.into(),
            token_endpoint: token.into(),
            userinfo_endpoint: String::new(),
            jwks_uri: String::new(),
            iss_parameter: false,
            auth_method: String::new(),
            scope: String::new(),
        };
        for (p, name) in [
            (
                at(
                    "https://ak.example/application/o/hw/",
                    "https://ak.example/application/o/authorize/",
                    "https://ak.example/application/o/token/",
                ),
                "Authentik",
            ),
            (
                at(
                    "https://kc.example/realms/home",
                    "https://kc.example/realms/home/protocol/openid-connect/auth",
                    "https://kc.example/realms/home/protocol/openid-connect/token",
                ),
                "Keycloak",
            ),
            (
                at(
                    "https://auth.example",
                    "https://auth.example/api/oidc/authorization",
                    "https://auth.example/api/oidc/token",
                ),
                "Authelia",
            ),
            (
                at(
                    "https://id.example",
                    "https://id.example/authorize",
                    "https://id.example/api/oidc/token",
                ),
                "Pocket ID",
            ),
            (
                at(
                    "https://z.example",
                    "https://z.example/oauth/v2/authorize",
                    "https://z.example/oauth/v2/token",
                ),
                "Zitadel",
            ),
            (
                at(
                    "https://idm.example/oauth2/openid/hoerwerk",
                    "https://idm.example/ui/oauth2",
                    "https://idm.example/oauth2/token",
                ),
                "Kanidm",
            ),
            (
                at(
                    "https://accounts.example",
                    "https://accounts.example/o/oauth2/v2/auth",
                    "https://oauth2.example/token",
                ),
                "",
            ),
        ] {
            assert_eq!(product(&p), name, "{}", p.authorization_endpoint);
            assert_eq!(client_id_hint(&p), if name == "Kanidm" { "hoerwerk" } else { "" });
        }
    }

    #[test]
    fn the_request_carries_pkce_state_and_nonce_and_the_secret_goes_basic() {
        let p = Provider {
            issuer: "https://a.example".into(),
            authorization_endpoint: "https://a.example/authorize".into(),
            token_endpoint: "https://a.example/token".into(),
            userinfo_endpoint: String::new(),
            jwks_uri: "https://a.example/jwks".into(),
            iss_parameter: false,
            auth_method: "client_secret_basic".into(),
            scope: SCOPES.join(" "),
        };
        let url = authorization_url(
            &p,
            "hoerwerk",
            "https://h.example/api/auth/sso/callback",
            "S",
            "N",
            "verifier",
        );
        assert!(url.starts_with("https://a.example/authorize?response_type=code&client_id=hoerwerk&"));
        assert!(url.contains("&state=S&nonce=N&code_challenge=") && url.ends_with("&code_challenge_method=S256"));
        assert!(url.contains(&format!("code_challenge={}", challenge("verifier"))));
        assert!(url.contains("redirect_uri=https%3A%2F%2Fh.example%2Fapi%2Fauth%2Fsso%2Fcallback"));
        // RFC 7636 appendix B
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let (form, headers) = token_request(&p, "hoerwerk", "s3cr:t%", "CODE", "https://h.example/cb", "V");
        assert!(form.contains("code=CODE") && form.contains("code_verifier=V") && !form.contains("s3cr"));
        let auth = &headers.iter().find(|h| h.0 == "Authorization").unwrap().1;
        assert_eq!(
            STANDARD.decode(auth.strip_prefix("Basic ").unwrap()).unwrap(),
            b"hoerwerk:s3cr%3At%25"
        );
    }

    #[test]
    fn second_factor_and_groups_are_read_from_the_claims() {
        let c = claims("n").as_object().unwrap().clone();
        assert!(strong_auth(&c));
        assert_eq!(groups(&c), vec!["family", "hoerwerk-admins"]);
        let mut weak = c.clone();
        weak.insert("amr".into(), json!(["pwd"]));
        assert!(!strong_auth(&weak));
        weak.remove("amr");
        assert!(!strong_auth(&weak));
    }
}
