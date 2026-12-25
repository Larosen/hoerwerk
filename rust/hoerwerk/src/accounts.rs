//! Accounts, passwords, login sessions and the brake against password guessing – compatible with the Python
//! version's database: passwords ``scrypt$N$r$p$salt$hash`` (base64), sessions as SHA-256 of a random token.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use rand::Rng;
use rusqlite::{OptionalExtension, Row, params};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::db::Db;
use crate::text::{now, t};

pub const ROLES: [&str; 2] = ["admin", "user"];
pub const PERMS: [&str; 3] = ["see_all_requests", "auto_approve", "interactive_search"];
const MIN_PASSWORD: usize = 12;
const PASSPHRASE: usize = 20;
const MAX_PASSWORD: usize = 256;
pub const NAME_MAX: usize = 40;
pub const SESSION_SHORT: f64 = 12.0 * 3600.0;
pub const SESSION_LONG: f64 = 30.0 * 24.0 * 3600.0;
const TOUCH_EVERY: f64 = 300.0;
const IP_FAILS: usize = 5;
const WINDOW: f64 = 15.0 * 60.0;
const MAX_TRACKED: usize = 10_000;
/// Dead invitation links per address and window before invitation links answer 429 (sign-in is not affected).
const INVITE_FAILS: usize = 10;
const OBVIOUS: [&str; 13] = [
    "hörwerk",
    "hoerwerk",
    "horwerk",
    "passwort",
    "password",
    "kennwort",
    "123456",
    "qwertz",
    "qwerty",
    "asdfgh",
    "hörbuch",
    "hoerbuch",
    "audiobook",
];

#[derive(Debug)]
pub struct AuthError {
    pub message: String,
    pub status: u16,
    pub reason: &'static str,
}

fn b64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

fn random(n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    rand::rng().fill_bytes(&mut v);
    v
}

/// scrypt takes 32 MiB and noticeable CPU per run: at most this many run at once, the rest wait their turn.
const MAX_HASHING: usize = 4;
static HASHING: (Mutex<usize>, std::sync::Condvar) = (Mutex::new(0), std::sync::Condvar::new());

struct HashSlot;

impl HashSlot {
    fn take() -> Self {
        let mut n = HASHING.0.lock().unwrap_or_else(|p| p.into_inner());
        while *n >= MAX_HASHING {
            n = HASHING.1.wait(n).unwrap_or_else(|p| p.into_inner());
        }
        *n += 1;
        HashSlot
    }
}

impl Drop for HashSlot {
    fn drop(&mut self) {
        *HASHING.0.lock().unwrap_or_else(|p| p.into_inner()) -= 1;
        HASHING.1.notify_one();
    }
}

pub fn hash_password(password: &str) -> String {
    let _slot = HashSlot::take();
    let salt = random(16);
    let params = scrypt::Params::new(15, 8, 1).expect("valid scrypt parameters");
    let mut out = [0u8; 32];
    scrypt::scrypt(password.as_bytes(), &salt, &params, &mut out).expect("scrypt output length");
    format!("scrypt${}${}${}${}${}", 1 << 15, 8, 1, b64(&salt), b64(&out))
}

pub fn verify_password(password: &str, stored: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    let [kind, n, r, p, salt, digest] = parts[..] else {
        return false;
    };
    if kind != "scrypt" {
        return false;
    }
    let (Ok(n), Ok(r), Ok(p)) = (n.parse::<u64>(), r.parse::<u32>(), p.parse::<u32>()) else {
        return false;
    };
    let (Ok(salt), Ok(want)) = (STANDARD.decode(salt), STANDARD.decode(digest)) else {
        return false;
    };
    if !n.is_power_of_two() || want.is_empty() || want.len() > 64 {
        return false;
    }
    let Ok(params) = scrypt::Params::new(n.trailing_zeros() as u8, r, p) else {
        return false;
    };
    let _slot = HashSlot::take();
    let mut got = vec![0u8; want.len()];
    if scrypt::scrypt(password.as_bytes(), &salt, &params, &mut got).is_err() {
        return false;
    }
    got.iter().zip(&want).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0 // constant time
}

pub fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// What is wrong with a new password (empty = fine) – the same rules as the browser checklist.
pub fn password_problems(password: &str, name: &str) -> Vec<String> {
    if password.chars().count() > MAX_PASSWORD {
        return vec![t("Das Passwort ist zu lang", &[])];
    }
    let mut out = vec![];
    let low = password.to_lowercase();
    let len = password.chars().count();
    if len < MIN_PASSWORD {
        out.push(t("mindestens {n} Zeichen", &[("n", &MIN_PASSWORD.to_string())]));
    }
    let kinds = [
        password.chars().any(|c| c.is_ascii_lowercase() || "äöüß".contains(c)),
        password.chars().any(|c| c.is_ascii_uppercase() || "ÄÖÜ".contains(c)),
        password.chars().any(|c| c.is_ascii_digit()),
        password
            .chars()
            .any(|c| !(c.is_alphanumeric()) || c == '_' || c.is_whitespace()),
    ]
    .iter()
    .filter(|x| **x)
    .count();
    if kinds < 3 && len < PASSPHRASE {
        out.push(t(
            "drei von vier: Kleinbuchstaben, Großbuchstaben, Ziffern, Sonderzeichen – oder ein Satz ab {n} Zeichen",
            &[("n", &PASSPHRASE.to_string())],
        ));
    }
    let clean = name.trim().to_lowercase();
    if clean.chars().count() >= 3 && low.contains(&clean) {
        out.push(t("nicht der eigene Name", &[]));
    }
    if OBVIOUS.iter().any(|w| low.contains(w)) {
        out.push(t("nicht „Hörwerk“, „Passwort“, „123456“ oder Ähnliches", &[]));
    }
    // one word with numbers/signs around it ("Pudding2024!")
    let trimmed = password.trim();
    let letters: Vec<(usize, char)> = trimmed.char_indices().filter(|(_, c)| c.is_alphabetic()).collect();
    if let (Some(first), Some(last)) = (letters.first(), letters.last()) {
        let word = &trimmed[first.0..last.0 + last.1.len_utf8()];
        if word.chars().all(char::is_alphabetic) && word.chars().count() <= 10 {
            out.push(t("nicht nur ein Wort mit Zahlen oder Zeichen drumherum", &[]));
        }
    }
    if low.chars().collect::<std::collections::HashSet<_>>().len() < 6 {
        out.push(t("nicht immer dieselben Zeichen", &[]));
    }
    out
}

pub fn check_password(password: &str, name: &str) -> Result<(), String> {
    let problems = password_problems(password, name);
    if problems.is_empty() {
        Ok(())
    } else {
        Err(t(
            "Passwort zu schwach – es braucht: {rules}",
            &[("rules", &problems.join("; "))],
        ))
    }
}

pub fn check_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > NAME_MAX || name.chars().any(|c| (c as u32) < 32) {
        return Err(t("Ungültiger Name", &[]));
    }
    Ok(name.to_string())
}

/// What the login brake counts: an IPv4 address, or the /64 network of an IPv6 address.
pub fn ip_bucket(ip: &str) -> String {
    match ip.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => v4.to_string(),
        Ok(IpAddr::V6(v6)) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
        },
        Err(_) => ip.to_string(),
    }
}

/// The monthly limit of an account or invitation that has none (NULL is the default of the settings, 0 no request at all).
pub const UNLIMITED: i64 = -1;

fn quota(value: &Value) -> Result<Option<i64>, String> {
    match value {
        Value::Null => Ok(None),
        Value::String(s) if s.is_empty() => Ok(None),
        other => {
            let n = match other {
                Value::Number(n) => n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64),
                Value::String(s) => s.trim().parse().ok(),
                _ => None,
            }
            .ok_or_else(|| t("Ungültiges Monatslimit", &[]))?;
            if n == UNLIMITED || (0..=1000).contains(&n) {
                Ok(Some(n))
            } else {
                Err(t("Ungültiges Monatslimit", &[]))
            }
        }
    }
}

pub fn public(row: &Row) -> rusqlite::Result<Value> {
    let perms: Value = serde_json::from_str(&row.get::<_, String>("perms")?).unwrap_or(json!({}));
    let mut p = Map::new();
    for k in PERMS {
        p.insert(k.into(), json!(perms.get(k).and_then(Value::as_bool).unwrap_or(false)));
    }
    Ok(json!({
        "id": row.get::<_, i64>("id")?, "name": row.get::<_, String>("name")?, "role": row.get::<_, String>("role")?,
        "perms": p, "quota": row.get::<_, Option<i64>>("quota")?, "disabled": row.get::<_, i64>("disabled")? != 0,
        "created": row.get::<_, f64>("created")?, "last_login": row.get::<_, Option<f64>>("last_login")?,
        "totp": row.get::<_, Option<String>>("totp")?.is_some_and(|s| !s.is_empty()),
        "origin": row.get::<_, String>("origin")?,
    }))
}

pub fn me(user: &Value) -> Value {
    let mut out = Map::new();
    for k in ["id", "name", "role", "perms", "quota", "totp"] {
        out.insert(k.into(), user.get(k).cloned().unwrap_or(Value::Null));
    }
    Value::Object(out)
}

#[derive(Default)]
struct Brake {
    ip_fails: HashMap<String, VecDeque<f64>>,
    /// Lookups of dead invitation links, apart from failed sign-ins: a mistyped link must not lock the household out.
    invite_fails: HashMap<String, VecDeque<f64>>,
    user_fails: HashMap<String, u32>,
    /// Attempts being checked right now, per address and per name. They count like failures until their result is
    /// known, so that many sent at once are not all "the first one".
    ip_open: HashMap<String, usize>,
    invite_open: HashMap<String, usize>,
    user_open: HashMap<String, u32>,
}

/// The failures of an address within the window.
fn recent(fails: &mut HashMap<String, VecDeque<f64>>, ip: &str, ts: f64) -> usize {
    fails.get_mut(ip).map_or(0, |q| {
        while q.front().is_some_and(|x| *x < ts - WINDOW) {
            q.pop_front();
        }
        q.len()
    })
}

fn record(fails: &mut HashMap<String, VecDeque<f64>>, ip: &str, ts: f64) {
    fails.entry(ip.to_string()).or_default().push_back(ts);
    if fails.len() > MAX_TRACKED {
        fails.retain(|_, q| q.back().is_some_and(|x| *x >= ts - WINDOW));
    }
}

/// The name as it is looked up: without spaces around it, never longer than a name can be.
fn entered(name: &str) -> String {
    name.trim().chars().take(NAME_MAX).collect()
}

/// The name as failures are counted: every spelling the database finds the same account for.
fn counted(name: &str) -> String {
    entered(name).to_lowercase()
}

#[derive(Default)]
struct Guard {
    brake: Mutex<Brake>,
    /// a result is known: who waits for a free attempt looks again
    done: Condvar,
}

impl Guard {
    fn lock(&self) -> MutexGuard<'_, Brake> {
        self.brake.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// One guess that is being checked, reserved before the check. [`Attempt::failed`] counts it; dropped without that,
/// it counts for nothing.
pub struct Attempt {
    guard: Arc<Guard>,
    address: String,
    /// of a sign-in; None: an invitation link
    name: Option<String>,
    /// seconds to wait before checking: grows with the failures of this name (0, 0, 0, 1, 2, 4 … max 8)
    pub delay: f64,
}

impl Attempt {
    pub fn failed(self) {
        let ts = now();
        let mut b = self.guard.lock();
        match &self.name {
            Some(name) => {
                record(&mut b.ip_fails, &self.address, ts);
                *b.user_fails.entry(name.clone()).or_default() += 1;
                if b.user_fails.len() > MAX_TRACKED {
                    b.user_fails.clear();
                }
            }
            None => record(&mut b.invite_fails, &self.address, ts),
        }
        drop(b); // released by drop, which locks again
    }

    /// The right password: the pause of this name starts over.
    fn succeeded(self) {
        if let Some(name) = &self.name {
            self.guard.lock().user_fails.remove(name);
        }
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        fn less<N: Default + PartialEq + std::ops::SubAssign + From<u8> + Copy>(
            open: &mut HashMap<String, N>,
            key: &str,
        ) {
            if let Some(n) = open.get_mut(key) {
                *n -= N::from(1);
                if *n == N::default() {
                    open.remove(key);
                }
            }
        }
        let mut b = self.guard.lock();
        match &self.name {
            Some(name) => {
                less(&mut b.ip_open, &self.address);
                less(&mut b.user_open, name);
            }
            None => less(&mut b.invite_open, &self.address),
        }
        drop(b);
        self.guard.done.notify_all();
    }
}

pub struct Accounts {
    brake: Arc<Guard>,
    dummy: String,
}

impl Default for Accounts {
    fn default() -> Self {
        Self::new()
    }
}

impl Accounts {
    pub fn new() -> Self {
        Accounts {
            brake: Arc::default(),
            dummy: hash_password(&URL_SAFE_NO_PAD.encode(random(16))),
        }
    }

    pub fn count(&self, db: &Db) -> i64 {
        db.lock()
            .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
            .unwrap_or(0)
    }

    pub fn get(&self, db: &Db, uid: i64) -> Option<Value> {
        db.lock()
            .query_row("SELECT * FROM users WHERE id=?", [uid], public)
            .optional()
            .ok()
            .flatten()
    }

    pub fn by_name(&self, db: &Db, name: &str) -> Option<Value> {
        db.lock()
            .query_row("SELECT * FROM users WHERE name=?", [name.trim()], public)
            .optional()
            .ok()
            .flatten()
    }

    pub fn list(&self, db: &Db) -> Vec<Value> {
        let c = db.lock();
        let mut st = c
            .prepare("SELECT * FROM users ORDER BY name COLLATE NOCASE")
            .expect("valid SQL");
        st.query_map([], |r| {
            let mut u = public(r)?;
            let seen = [u["last_login"].as_f64(), r.get::<_, Option<f64>>("last_seen")?]
                .into_iter()
                .flatten()
                .reduce(f64::max);
            u["last_seen"] = json!(seen);
            Ok(u)
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn create(
        &self,
        db: &Db,
        name: &str,
        password: &str,
        role: &str,
        perms: &Value,
        quota_v: &Value,
    ) -> Result<Value, String> {
        let name = check_name(name)?;
        check_password(password, &name)?;
        if !ROLES.contains(&role) {
            return Err(t("Unbekannte Rolle", &[]));
        }
        if self.by_name(db, &name).is_some() {
            return Err(t("Den Namen gibt es schon", &[]));
        }
        let q = quota(quota_v)?;
        let mut clean = Map::new();
        for k in PERMS {
            clean.insert(k.into(), json!(perms.get(k).and_then(Value::as_bool).unwrap_or(false)));
        }
        let ts = now();
        let hashed = hash_password(password); // slow: never while the database is locked
        let id = {
            let c = db.lock();
            c.execute(
                "INSERT INTO users(name, pw, role, perms, quota, created, pw_changed) VALUES(?,?,?,?,?,?,?)",
                params![name, hashed, role, Value::Object(clean).to_string(), q, ts, ts],
            )
            .map_err(|e| e.to_string())?;
            c.last_insert_rowid()
        };
        self.get(db, id).ok_or_else(|| "user vanished".into())
    }

    /// Active admins other than `exclude`, counted on the connection that is about to change the account.
    fn other_admins(c: &rusqlite::Connection, exclude: i64) -> Result<i64, String> {
        c.query_row(
            "SELECT COUNT(*) FROM users WHERE role='admin' AND disabled=0 AND id<>?",
            [exclude],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())
    }

    /// The account is an active admin right now (read under the same lock as the change that follows).
    fn is_active_admin(c: &rusqlite::Connection, uid: i64) -> Result<bool, String> {
        c.query_row(
            "SELECT COUNT(*) FROM users WHERE id=? AND role='admin' AND disabled=0",
            [uid],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n > 0)
        .map_err(|e| e.to_string())
    }

    /// Ok(None) = no such account.
    pub fn update(&self, db: &Db, uid: i64, changes: &Map<String, Value>) -> Result<Option<Value>, String> {
        let Some(user) = self.get(db, uid) else { return Ok(None) };
        let mut sets: Vec<(&str, rusqlite::types::Value)> = vec![];
        let mut leaves_admin = false;
        if let Some(v) = changes.get("name") {
            let name = check_name(v.as_str().unwrap_or(""))?;
            if self.by_name(db, &name).is_some_and(|o| o["id"] != uid) {
                return Err(t("Den Namen gibt es schon", &[]));
            }
            sets.push(("name", name.into()));
        }
        if let Some(v) = changes.get("role") {
            let role = v.as_str().unwrap_or("");
            if !ROLES.contains(&role) {
                return Err(t("Unbekannte Rolle", &[]));
            }
            leaves_admin = role != "admin";
            sets.push(("role", role.to_string().into()));
        }
        if let Some(Value::Object(p)) = changes.get("perms") {
            let mut merged = user["perms"].as_object().cloned().unwrap_or_default();
            for (k, v) in p {
                if PERMS.contains(&k.as_str()) {
                    merged.insert(k.clone(), json!(v.as_bool().unwrap_or(false)));
                }
            }
            sets.push(("perms", Value::Object(merged).to_string().into()));
        }
        if let Some(v) = changes.get("quota") {
            sets.push(("quota", quota(v)?.map_or(rusqlite::types::Value::Null, Into::into)));
        }
        let mut disable = false;
        if let Some(v) = changes.get("disabled") {
            let off = v.as_bool().unwrap_or(false);
            disable = off;
            sets.push(("disabled", i64::from(off).into()));
        }
        if !sets.is_empty() {
            let mut c = db.lock();
            let tx = c.transaction().map_err(|e| e.to_string())?;
            // The last active admin must stay: checked here, under the lock and in the transaction that changes it.
            if (leaves_admin || disable) && Self::is_active_admin(&tx, uid)? && Self::other_admins(&tx, uid)? == 0 {
                return Err(if disable {
                    t("Der letzte Admin kann nicht gesperrt werden", &[])
                } else {
                    t("Der letzte Admin kann nicht herabgestuft werden", &[])
                });
            }
            for (col, val) in sets {
                // fixed column names, values bound
                tx.execute(&format!("UPDATE users SET {col}=? WHERE id=?"), params![val, uid])
                    .map_err(|e| e.to_string())?;
            }
            if disable {
                tx.execute("DELETE FROM sessions WHERE user_id=?", [uid])
                    .map_err(|e| e.to_string())?;
            }
            tx.commit().map_err(|e| e.to_string())?;
        }
        Ok(self.get(db, uid))
    }

    /// Whether the account has a password somebody knows. One made by single sign-on got a random one; only a
    /// password set later (by an admin) counts.
    pub fn has_password(&self, db: &Db, uid: i64) -> bool {
        db.lock()
            .query_row(
                "SELECT COUNT(*) FROM users u JOIN sso_links l ON l.user_id = u.id WHERE u.id=? AND l.made=1 AND u.pw_changed<=u.created",
                [uid],
                |r| r.get::<_, i64>(0),
            )
            .is_ok_and(|n| n == 0)
    }

    pub fn set_password(&self, db: &Db, uid: i64, password: &str) -> Result<(), String> {
        let user = self.get(db, uid).ok_or_else(|| t("Nicht gefunden", &[]))?;
        check_password(password, user["name"].as_str().unwrap_or(""))?;
        let hashed = hash_password(password); // slow: never while the database is locked
        let mut c = db.lock();
        let tx = c.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "UPDATE users SET pw=?, pw_changed=? WHERE id=?",
            params![hashed, now(), uid],
        )
        .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM sessions WHERE user_id=?", [uid])
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    /// Ok(false) = no such account.
    pub fn delete(&self, db: &Db, uid: i64) -> Result<bool, String> {
        let c = db.lock();
        let exists: i64 = c
            .query_row("SELECT COUNT(*) FROM users WHERE id=?", [uid], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if exists == 0 {
            return Ok(false);
        }
        if Self::is_active_admin(&c, uid)? && Self::other_admins(&c, uid)? == 0 {
            return Err(t("Der letzte Admin kann nicht gelöscht werden", &[]));
        }
        c.execute("DELETE FROM users WHERE id=?", [uid])
            .map_err(|e| e.to_string())?;
        Ok(true)
    }

    // -- login ---------------------------------------------------------------------
    pub fn blocked(&self, ip: &str) -> bool {
        recent(&mut self.brake.lock().ip_fails, &ip_bucket(ip), now()) >= IP_FAILS
    }

    /// Reserve one of the attempts of this address. Err: it is blocked. While those left are all being checked, this
    /// waits for one of them – so a family signing in at the same moment is never turned away. Blocking.
    pub fn attempt(&self, ip: &str, name: &str) -> Result<Attempt, AuthError> {
        let (address, name) = (ip_bucket(ip), counted(name));
        let mut b = self.brake.lock();
        loop {
            let fails = recent(&mut b.ip_fails, &address, now());
            if fails >= IP_FAILS {
                return Err(AuthError {
                    message: t("Zu viele Fehlversuche – bitte in 15 Minuten erneut versuchen", &[]),
                    status: 429,
                    reason: "ip_blocked",
                });
            }
            if fails + b.ip_open.get(&address).copied().unwrap_or(0) < IP_FAILS {
                break;
            }
            b = self.brake.done.wait(b).unwrap_or_else(|p| p.into_inner());
        }
        let guesses = b.user_fails.get(&name).copied().unwrap_or(0) + b.user_open.get(&name).copied().unwrap_or(0);
        *b.ip_open.entry(address.clone()).or_default() += 1;
        *b.user_open.entry(name.clone()).or_default() += 1;
        drop(b);
        Ok(Attempt {
            guard: self.brake.clone(),
            address,
            name: Some(name),
            delay: if guesses < 3 {
                0.0
            } else {
                f64::from(8u32.min(1 << (guesses - 3).min(4)))
            },
        })
    }

    /// The same for invitation links, counted apart. None: too many links that do not exist (guessing) – blocks
    /// invitation links only. Blocking.
    pub fn invite_attempt(&self, ip: &str) -> Option<Attempt> {
        let address = ip_bucket(ip);
        let mut b = self.brake.lock();
        loop {
            let fails = recent(&mut b.invite_fails, &address, now());
            if fails >= INVITE_FAILS {
                return None;
            }
            if fails + b.invite_open.get(&address).copied().unwrap_or(0) < INVITE_FAILS {
                break;
            }
            b = self.brake.done.wait(b).unwrap_or_else(|p| p.into_inner());
        }
        *b.invite_open.entry(address.clone()).or_default() += 1;
        drop(b);
        Some(Attempt {
            guard: self.brake.clone(),
            address,
            name: None,
            delay: 0.0,
        })
    }

    /// Addresses (IPv6: /64 networks) blocked right now – for the health check.
    pub fn blocked_count(&self) -> usize {
        let ts = now();
        let b = self.brake.lock();
        b.ip_fails
            .values()
            .filter(|q| q.iter().filter(|x| **x >= ts - WINDOW).count() >= IP_FAILS)
            .count()
    }

    /// Addresses blocked right now: (address or /64 network, failed logins in the window, blocked until).
    pub fn blocked_list(&self) -> Vec<(String, usize, f64)> {
        let ts = now();
        let b = self.brake.lock();
        let mut out: Vec<(String, usize, f64)> = b
            .ip_fails
            .iter()
            .filter_map(|(ip, q)| {
                let recent: Vec<f64> = q.iter().copied().filter(|x| *x >= ts - WINDOW).collect();
                // free again once so many attempts have left the window that fewer than IP_FAILS remain
                (recent.len() >= IP_FAILS).then(|| (ip.clone(), recent.len(), recent[recent.len() - IP_FAILS] + WINDOW))
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Lift the block of one address (as listed by blocked_list) at once.
    pub fn unblock(&self, address: &str) -> bool {
        let freed = self.brake.lock().ip_fails.remove(address).is_some();
        self.brake.done.notify_all();
        freed
    }

    /// Check a name and password, counted against the brake (without its pause, see [`Attempt::delay`]).
    pub fn authenticate(&self, db: &Db, name: &str, password: &str, ip: &str) -> Result<Value, AuthError> {
        let attempt = self.attempt(ip, name)?;
        self.check(db, attempt, name, password)
    }

    /// The check of a reserved attempt.
    pub fn check(&self, db: &Db, attempt: Attempt, name: &str, password: &str) -> Result<Value, AuthError> {
        match self.verify(db, name, password) {
            Ok(user) => {
                attempt.succeeded();
                let _ = db.lock().execute(
                    "UPDATE users SET last_login=? WHERE id=?",
                    params![now(), user["id"].as_i64()],
                );
                Ok(user)
            }
            Err(e) => {
                attempt.failed();
                Err(e)
            }
        }
    }

    /// The account of this name and password. Counts nothing: the caller holds an [`Attempt`].
    pub fn verify(&self, db: &Db, name: &str, password: &str) -> Result<Value, AuthError> {
        let name = entered(name);
        let row: Option<(String, Value)> = if name.is_empty() {
            None
        } else {
            db.lock()
                .query_row("SELECT * FROM users WHERE name=?", [&name], |r| {
                    Ok((r.get::<_, String>("pw")?, public(r)?))
                })
                .optional()
                .ok()
                .flatten()
        };
        let ok = verify_password(password, row.as_ref().map_or(&self.dummy, |r| &r.0));
        let wrong = |reason| {
            Err(AuthError {
                message: t("Name oder Passwort falsch", &[]),
                status: 401,
                reason,
            })
        };
        let unknown = row.is_none();
        match row.filter(|_| ok) {
            None => wrong(if unknown { "unknown_user" } else { "bad_password" }),
            Some((_, user)) if user["disabled"] == true => wrong("disabled"),
            Some((_, user)) => Ok(user),
        }
    }

    /// A new session; None when it could not be stored (then no cookie must be handed out – the next request
    /// would find no session).
    pub fn start_session(&self, db: &Db, uid: i64, persistent: bool, ip: &str, agent: &str) -> Option<String> {
        let token = URL_SAFE_NO_PAD.encode(random(32));
        let ts = now();
        let life = if persistent { SESSION_LONG } else { SESSION_SHORT };
        let mut c = db.lock();
        let tx = c.transaction().ok()?;
        tx.execute("DELETE FROM sessions WHERE expires < ?", [ts]).ok()?;
        tx.execute(
            "INSERT INTO sessions(token_hash, user_id, created, last_seen, expires, persistent, ip, agent) VALUES(?,?,?,?,?,?,?,?)",
            params![
                token_hash(&token),
                uid,
                ts,
                ts,
                ts + life,
                i64::from(persistent),
                ip.chars().take(64).collect::<String>(),
                agent.chars().take(200).collect::<String>()
            ],
        )
        .ok()?;
        tx.execute("UPDATE users SET last_seen=? WHERE id=?", params![ts, uid])
            .ok()?;
        tx.commit().ok()?;
        Some(token)
    }

    /// The signed-in user for a cookie token (None if unknown, expired or locked); with ``session`` = id prefix.
    pub fn session_user(&self, db: &Db, token: &str, ip: &str) -> Option<Value> {
        if token.is_empty() || token.len() > 100 {
            return None;
        }
        let th = token_hash(token);
        let row = db
            .lock()
            .query_row(
                "SELECT s.user_id, s.expires, s.last_seen, s.persistent, s.ip, u.disabled FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token_hash=?",
                [&th],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, f64>(1)?,
                        r.get::<_, f64>(2)?,
                        r.get::<_, i64>(3)? != 0,
                        r.get::<_, String>(4)?,
                        r.get::<_, i64>(5)? != 0,
                    ))
                },
            )
            .optional()
            .ok()
            .flatten()?;
        let (uid, expires, last_seen, persistent, old_ip, disabled) = row;
        let ts = now();
        if expires < ts || disabled {
            return None;
        }
        if ts - last_seen > TOUCH_EVERY {
            let new_expires = if persistent {
                expires.max(ts + SESSION_LONG)
            } else {
                expires
            };
            let ip = if ip.is_empty() {
                old_ip
            } else {
                ip.chars().take(64).collect()
            };
            let c = db.lock();
            let _ = c.execute(
                "UPDATE sessions SET last_seen=?, expires=?, ip=? WHERE token_hash=?",
                params![ts, new_expires, ip, th],
            );
            let _ = c.execute("UPDATE users SET last_seen=? WHERE id=?", params![ts, uid]);
        }
        let mut user = self.get(db, uid)?;
        user["session"] = json!(th[..16]);
        user["persistent"] = json!(persistent);
        Some(user)
    }

    /// The role of the session's account while it still holds (None: ended, expired or locked). Unlike
    /// [`Accounts::session_user`] it does not count as use.
    pub fn session_role(&self, db: &Db, token: &str) -> Option<String> {
        db.lock()
            .query_row(
                "SELECT u.role FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token_hash=? AND s.expires>=? AND u.disabled=0",
                params![token_hash(token), now()],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn end_session(&self, db: &Db, token: &str) {
        let _ = db
            .lock()
            .execute("DELETE FROM sessions WHERE token_hash=?", [token_hash(token)]);
    }

    pub fn sessions(&self, db: &Db, uid: i64) -> Vec<Value> {
        let c = db.lock();
        let mut st = c
            .prepare("SELECT token_hash, created, last_seen, expires, ip, agent FROM sessions WHERE user_id=? AND expires>=? ORDER BY last_seen DESC")
            .expect("valid SQL");
        st.query_map(params![uid, now()], |r| {
            Ok(
                json!({"id": r.get::<_, String>(0)?[..16].to_string(), "created": r.get::<_, f64>(1)?,
                      "last_seen": r.get::<_, f64>(2)?, "expires": r.get::<_, f64>(3)?, "ip": r.get::<_, String>(4)?,
                      "agent": r.get::<_, String>(5)?}),
            )
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn end_sessions(&self, db: &Db, uid: i64, keep: &str) -> usize {
        db.lock()
            .execute(
                "DELETE FROM sessions WHERE user_id=? AND substr(token_hash, 1, 16)<>?",
                params![uid, keep],
            )
            .unwrap_or(0)
    }

    /// Whether the session with this id (first 16 characters of its hash) is a "stay signed in" one.
    pub fn session_persistent(&self, db: &Db, uid: i64, sid: &str) -> bool {
        db.lock()
            .query_row(
                "SELECT persistent FROM sessions WHERE user_id=? AND substr(token_hash, 1, 16)=?",
                params![uid, sid],
                |r| r.get::<_, i64>(0),
            )
            .is_ok_and(|p| p != 0)
    }

    pub fn end_session_id(&self, db: &Db, uid: i64, sid: &str) -> bool {
        db.lock()
            .execute(
                "DELETE FROM sessions WHERE user_id=? AND substr(token_hash, 1, 16)=?",
                params![uid, sid],
            )
            .unwrap_or(0)
            > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_hashes_verify() {
        // made by app/accounts.py hash_password("Schimmelreiter-Kaffee-713") (scrypt n=2^15 r=8 p=1)
        let from_python = "scrypt$32768$8$1$Qm4lF74Elu/HCcpfTHTW2A==$jCpk8rhdtAw24Kv2W7G4qfCooQxVIl+H+2VaGkWO1x4=";
        assert!(verify_password("Schimmelreiter-Kaffee-713", from_python));
        assert!(!verify_password("Schimmelreiter-Kaffee-714", from_python));
        let h = hash_password("Schimmelreiter-Kaffee-713");
        assert!(verify_password("Schimmelreiter-Kaffee-713", &h));
        assert!(!verify_password("falsch", &h));
        assert!(!verify_password("x", "bcrypt$1$2$3$4$5"));
    }

    #[test]
    fn password_rules_like_python() {
        assert!(password_problems("Kaffee Garten Hund Fahrrad", "Eva").is_empty());
        assert!(password_problems("Schimmelreiter-Kaffee-713", "Alt-Admin").is_empty());
        assert!(!password_problems("Pudding2024!", "").is_empty()); // one word with signs around it
        assert!(!password_problems("kurz", "").is_empty());
        assert!(!password_problems("Kaffee Garten Hund Mama", "Mama").is_empty()); // contains the name
        assert!(!password_problems("Passwort-Garten-17", "").is_empty());
    }

    #[test]
    fn sessions_and_brake() {
        let db = Db::memory();
        let a = Accounts::new();
        let u = a
            .create(
                &db,
                "Eva",
                "Kaffee Garten Hund Fahrrad",
                "user",
                &json!({}),
                &Value::Null,
            )
            .unwrap();
        let uid = u["id"].as_i64().unwrap();
        let tok = a
            .start_session(&db, uid, false, "1.2.3.4", "test")
            .expect("session stored");
        assert_eq!(a.session_user(&db, &tok, "").unwrap()["name"], "Eva");
        a.end_session(&db, &tok);
        assert!(a.session_user(&db, &tok, "").is_none());
        // a session that cannot be stored gives no token (no cookie for a login that would not hold)
        db.lock().execute("DROP TABLE sessions", []).unwrap();
        assert!(a.start_session(&db, uid, false, "1.2.3.4", "test").is_none());
        db.lock().execute_batch("CREATE TABLE sessions (token_hash TEXT PRIMARY KEY, user_id INTEGER, created REAL, last_seen REAL, expires REAL, persistent INTEGER, ip TEXT, agent TEXT)").unwrap();
        for _ in 0..5 {
            assert!(a.authenticate(&db, "Eva", "falsch", "9.9.9.9").is_err());
        }
        assert_eq!(
            a.authenticate(&db, "Eva", "Kaffee Garten Hund Fahrrad", "9.9.9.9")
                .unwrap_err()
                .status,
            429
        );
        assert!(
            a.authenticate(&db, "Eva", "Kaffee Garten Hund Fahrrad", "8.8.8.8")
                .is_ok()
        );
        assert_eq!(ip_bucket("2001:db8:1:2:3:4:5:6"), "2001:db8:1:2::/64");
    }

    #[test]
    fn attempts_are_counted_before_their_result() {
        let a = Accounts::new();
        // open attempts make the next one wait longer, and every spelling of a name is the same name
        let open: Vec<Attempt> = [" Eva", "eva ", "EVA"]
            .iter()
            .map(|n| a.attempt("1.1.1.1", n).unwrap())
            .collect();
        assert_eq!(a.attempt("2.2.2.2", "Eva").unwrap().delay, 1.0);
        drop(open);
        assert_eq!(
            a.attempt("2.2.2.2", "Eva").unwrap().delay,
            0.0,
            "given back without a failure"
        );
        for _ in 0..4 {
            a.attempt("3.3.3.3", &format!("{}x", " ".repeat(NAME_MAX)))
                .unwrap()
                .failed();
        }
        assert_eq!(a.attempt("2.2.2.2", "X").unwrap().delay, 2.0);
        // the fifth attempt is being checked: a sixth waits for it instead of being turned away
        let fifth = a.attempt("3.3.3.3", "Eva").unwrap();
        std::thread::scope(|s| {
            let sixth = s.spawn(|| a.attempt("3.3.3.3", "Eva").is_ok());
            std::thread::sleep(std::time::Duration::from_millis(50));
            assert!(!sixth.is_finished());
            drop(fifth);
            assert!(sixth.join().unwrap());
        });
        a.attempt("3.3.3.3", "Eva").unwrap().failed();
        assert_eq!(a.attempt("3.3.3.3", "Eva").err().map(|e| e.status), Some(429));
    }
}
