//! Push notifications via ntfy and a Telegram bot – one of them or both: each event on or off on its own, sent in the
//! background; tokens and passwords stay on the server, never follow a changed address and never follow a redirect.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use base64::Engine;
use serde_json::{Map, Value, json};

use crate::db::Db;
use crate::http;
use crate::settings::Refused;
use crate::telegram;
use crate::text::{self, t};

/// event -> (switched on by default, ntfy tags shown as emoji)
pub const EVENTS: [(&str, bool, &str); 12] = [
    ("filed", true, "books"),
    ("review", true, "mag"),
    ("duplicate", true, "twisted_rightwards_arrows"),
    ("failed", true, "warning"),
    ("request_new", true, "raising_hand"),
    ("request_failed", true, "x"),
    ("download_sent", false, "inbox_tray"),
    ("download_done", false, "white_check_mark"),
    ("download_failed", true, "x"),
    ("abs_error", true, "warning"),
    ("plex_error", true, "warning"),
    ("library_duplicates", true, "busts_in_silhouette"),
];
const SECRETS: [&str; 2] = ["token", "password"];

/// The same emoji for Telegram, which knows no tags
fn icon(event: &str) -> &'static str {
    match EVENTS.iter().find(|e| e.0 == event).map_or("", |e| e.2) {
        "books" => "📚",
        "mag" => "🔍",
        "twisted_rightwards_arrows" => "🔀",
        "warning" => "⚠️",
        "raising_hand" => "🙋",
        "x" => "❌",
        "inbox_tray" => "📥",
        "white_check_mark" => "✅",
        "busts_in_silhouette" => "👥",
        _ => "",
    }
}

/// What a message is about: tapping it (or its link) opens exactly that.
#[derive(Clone, Copy)]
pub enum About<'a> {
    /// nothing in particular: the page of the event
    Event,
    /// a book on its way into the library
    Job(&'a str),
    Request(i64),
    Page(&'static str),
}

impl About<'_> {
    /// The request a download was sent for – or no one's.
    pub fn request(id: Option<i64>) -> Self {
        id.filter(|r| *r > 0).map_or(About::Event, About::Request)
    }

    fn page(self, event: &str) -> String {
        match self {
            About::Job(id) => format!("/books?job={id}"),
            About::Request(id) => format!("/requests?id={id}"),
            About::Page(page) => page.into(),
            About::Event => event_page(event).into(),
        }
    }
}

/// The page of an event that names no book of its own
fn event_page(event: &str) -> &'static str {
    match event {
        "request_new" | "request_failed" => "/requests",
        "filed" | "review" | "duplicate" | "failed" => "/books",
        "library_duplicates" => "/books?issue=duplicates",
        "download_sent" | "download_done" | "download_failed" => "/settings/transfers",
        "abs_error" | "plex_error" => "/settings/health",
        _ => "",
    }
}

fn valid_topic(topic: &str) -> bool {
    (1..=64).contains(&topic.len()) && topic.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn base(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    if !url.is_empty() && !url.to_lowercase().starts_with("http://") && !url.to_lowercase().starts_with("https://") {
        format!("https://{url}")
    } else {
        http::lower_scheme(url)
    }
}

pub type Poster = dyn Fn(&str, &Value, &[(String, String)]) -> Result<(), String> + Send + Sync;

fn post(url: &str, body: &Value, headers: &[(String, String)]) -> Result<(), String> {
    let mut call = http::post(url).json(body).timeout(10).no_redirect().limit(64 * 1024);
    for (k, v) in headers {
        call = call.header(k, v);
    }
    match call.send() {
        Ok(r) if r.ok() => Ok(()),
        Ok(r) if r.status == 401 || r.status == 403 => {
            Err(t("ntfy: Zugang abgelehnt – Token oder Passwort prüfen", &[]))
        }
        Ok(r) if r.status == 429 => Err(t("ntfy: zu viele Nachrichten (Limit des Servers)", &[])),
        Ok(r) => Err(t("ntfy: {error}", &[("error", &http::status_text(r.status))])),
        Err(e) => Err(t("ntfy nicht erreichbar: {reason}", &[("reason", &e)])),
    }
}

/// A message on its way to Telegram
struct Outgoing {
    token: String,
    body: Value,
    /// to the chat of the settings (its errors show there), not to somebody's own
    main: bool,
}

/// Telegram takes about one message a second per chat and then asks for a pause: one after the other, in their order.
fn telegram_queue(api: String, error: Arc<Mutex<Option<String>>>, sent: Arc<AtomicUsize>) -> mpsc::Sender<Outgoing> {
    let (tx, rx) = mpsc::channel::<Outgoing>();
    std::thread::spawn(move || {
        for m in rx {
            let mut pauses = 0;
            let result = loop {
                match telegram::send(&api, &m.token, &m.body) {
                    Err(telegram::Fault { wait: Some(secs), .. }) if pauses < 5 => {
                        pauses += 1;
                        std::thread::sleep(Duration::from_secs(secs.clamp(1, 60)));
                    }
                    other => break other,
                }
            };
            match result {
                Ok(()) if m.main => {
                    sent.fetch_add(1, Ordering::SeqCst);
                    *error.lock().unwrap_or_else(|p| p.into_inner()) = None;
                }
                Ok(()) => {}
                Err(e) => {
                    text::warn("Benachrichtigungen", &e.message);
                    if m.main {
                        *error.lock().unwrap_or_else(|p| p.into_inner()) = Some(e.message);
                    }
                }
            }
        }
    });
    tx
}

pub struct Notifier {
    db: Db,
    poster: Arc<Poster>,
    pub last_error: Arc<Mutex<Option<String>>>,
    pub sent: Arc<AtomicUsize>,
    telegram_api: String,
    telegram_error: Arc<Mutex<Option<String>>>,
    telegram_queue: mpsc::Sender<Outgoing>,
    public_url: Box<dyn Fn() -> String + Send + Sync>,
}

impl Notifier {
    /// `telegram_api`: an own Bot API server (TELEGRAM_API) – empty: Telegram's.
    pub fn new(db: Db, telegram_api: &str, public_url: Box<dyn Fn() -> String + Send + Sync>) -> Self {
        let api = if telegram_api.trim().is_empty() {
            telegram::API
        } else {
            telegram_api.trim()
        };
        let (sent, telegram_error) = (Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(None)));
        Notifier {
            db,
            poster: Arc::new(post),
            last_error: Arc::new(Mutex::new(None)),
            telegram_api: api.to_string(),
            telegram_queue: telegram_queue(api.to_string(), telegram_error.clone(), sent.clone()),
            telegram_error,
            sent,
            public_url,
        }
    }

    #[cfg(test)]
    pub fn with_poster(db: Db, poster: Arc<Poster>) -> Self {
        Notifier {
            poster,
            ..Notifier::new(db, "", Box::new(String::new))
        }
    }

    fn load(&self) -> Map<String, Value> {
        self.db
            .get("ntfy")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    }

    pub fn events(&self) -> Map<String, Value> {
        let c = self.load();
        let chosen = c.get("events").and_then(Value::as_object).cloned().unwrap_or_default();
        EVENTS
            .iter()
            .map(|(k, d, _)| (k.to_string(), json!(chosen.get(*k).map_or(*d, truthy))))
            .collect()
    }

    /// ntfy is set up
    pub fn configured(&self) -> bool {
        let c = self.load();
        !str_of(&c, "url").is_empty() && !str_of(&c, "topic").is_empty()
    }

    /// Telegram is set up
    pub fn telegram_configured(&self) -> bool {
        let c = self.load();
        !str_of(&c, "telegram_token").is_empty() && !str_of(&c, "telegram_chat").is_empty()
    }

    pub fn wants(&self, event: &str) -> bool {
        (self.configured() || self.telegram_configured())
            && self.events().get(event).and_then(Value::as_bool).unwrap_or(false)
    }

    pub fn public_config(&self) -> Value {
        let c = self.load();
        json!({"url": str_of(&c, "url"), "topic": str_of(&c, "topic"), "user": str_of(&c, "user"),
               "priority": priority(c.get("priority")), "app_url": str_of(&c, "app_url"),
               "token_set": !str_of(&c, "token").is_empty(), "password_set": !str_of(&c, "password").is_empty(),
               "events": self.events(), "configured": self.configured(),
               "last_error": *self.last_error.lock().unwrap_or_else(|p| p.into_inner()),
               "telegram_chat": str_of(&c, "telegram_chat"), "telegram_token_set": !str_of(&c, "telegram_token").is_empty(),
               "telegram_configured": self.telegram_configured(),
               "telegram_error": *self.telegram_error.lock().unwrap_or_else(|p| p.into_inner()),
               "available": EVENTS.iter().map(|e| e.0).collect::<Vec<_>>()})
    }

    /// Check a change and work out what would be stored, without storing anything. Only the fields that are
    /// sent change (what is missing stays as it is, so a second tab cannot undo what the first saved).
    pub fn prepare(&self, new: &Value) -> Result<Value, Refused> {
        let old = self.load();
        let sent = |k: &str| new.get(k).is_some();
        let s = |k: &str| match &new[k] {
            Value::Null => String::new(),
            Value::String(x) => x.clone(),
            other => other.to_string(),
        };
        let refuse = |field: &str, message: String| Refused {
            field: field.to_string(),
            message,
        };
        if sent("url") {
            http::check_address(&s("url"), "https://ntfy.sh").map_err(|m| refuse("ntfy_url", m))?;
        }
        let mut url = if sent("url") {
            base(&s("url"))
        } else {
            str_of(&old, "url")
        };
        let mut topic = if sent("topic") {
            s("topic").trim().to_string()
        } else {
            str_of(&old, "topic")
        };
        let (scheme_host, path) = split_path(&url);
        let trimmed = path.trim_matches('/');
        if !url.is_empty() && !trimmed.is_empty() && topic.is_empty() {
            // "https://ntfy.sh/mytopic" pasted as a whole: split into server and topic
            topic = trimmed.rsplit('/').next().unwrap_or("").to_string();
            let prefix = if trimmed.contains('/') {
                path.rsplit_once('/').map_or("", |x| x.0)
            } else {
                ""
            };
            url = base(&format!("{scheme_host}{prefix}"));
        }
        if !topic.is_empty() && !valid_topic(&topic) {
            return Err(refuse(
                "ntfy_topic",
                t("Topic: nur Buchstaben, Ziffern, - und _ (max. 64 Zeichen)", &[]),
            ));
        }
        let app_url = if sent("app_url") {
            s("app_url").trim().to_string()
        } else {
            str_of(&old, "app_url")
        };
        if !app_url.is_empty() && !http::valid_url(&http::lower_scheme(&app_url)) {
            return Err(refuse(
                "ntfy_app_url",
                t("Adresse der Oberfläche muss mit http:// oder https:// beginnen", &[]),
            ));
        }
        let app_url = http::lower_scheme(&app_url);
        let bad_priority = || refuse("ntfy_priority", t("Ungültige Daten", &[]));
        let prio = match &new["priority"] {
            Value::Null if sent("priority") => 3,
            Value::Null => priority(old.get("priority")),
            Value::Number(n) => n.as_f64().map(|f| f as i64).unwrap_or(3),
            Value::String(x) if x.trim().is_empty() => 3,
            Value::String(x) => x.trim().parse::<i64>().map_err(|_| bad_priority())?,
            Value::Bool(b) => i64::from(*b),
            _ => return Err(bad_priority()),
        };
        let prio = if prio == 0 { 3 } else { prio };
        let same_server = http::origin(&str_of(&old, "url")) == http::origin(&url);
        let events: Map<String, Value> = self
            .events()
            .into_iter()
            .map(|(k, v)| {
                let chosen = new["events"].get(&k).map_or(v.as_bool().unwrap_or(false), truthy);
                (k, json!(chosen))
            })
            .collect();
        let user = if sent("user") {
            s("user").trim().to_string()
        } else {
            str_of(&old, "user")
        };
        let given_token = s("telegram_token").trim().to_string();
        if !given_token.is_empty() && !telegram::valid_token(&given_token) {
            return Err(refuse(
                "telegram_token",
                t(
                    "Bot-Token: bitte genau so, wie @BotFather ihn geschickt hat (Zahl, Doppelpunkt, lange Zeichenfolge)",
                    &[],
                ),
            ));
        }
        let old_chat = str_of(&old, "telegram_chat");
        let telegram_chat = if sent("telegram_chat") {
            s("telegram_chat").trim().to_string()
        } else {
            old_chat.clone()
        };
        if !telegram_chat.is_empty() && !telegram::valid_chat(&telegram_chat) {
            return Err(refuse("telegram_chat", bad_chat()));
        }
        // empty field = keep the stored one – but taking the chat away switches Telegram off, and its token goes too
        let telegram_token = if !given_token.is_empty() {
            given_token
        } else if telegram_chat.is_empty() && !old_chat.is_empty() {
            String::new()
        } else {
            str_of(&old, "telegram_token")
        };
        if !telegram_chat.is_empty() && telegram_token.is_empty() {
            return Err(refuse(
                "telegram_token",
                t("Zur Chat-ID fehlt noch der Bot-Token von @BotFather", &[]),
            ));
        }
        let mut data = json!({"url": url, "topic": topic, "user": user, "app_url": app_url,
                              "telegram_token": telegram_token, "telegram_chat": telegram_chat,
                              "priority": if (1..=5).contains(&prio) { prio } else { 3 }, "events": events});
        for key in SECRETS {
            // empty field = keep the stored one, but never for another server
            let given = s(key).trim().to_string();
            data[key] = json!(if !given.is_empty() {
                given
            } else if same_server {
                str_of(&old, key)
            } else {
                String::new()
            });
        }
        Ok(data)
    }

    /// Would storing `data` (from `prepare(new)`) delete a saved token or password without a new one typed in?
    pub fn drops_secret(&self, new: &Value, data: &Value) -> bool {
        let old = self.load();
        let typed = |k: &str| new[k].as_str().is_some_and(|v| !v.trim().is_empty());
        !SECRETS.iter().any(|k| typed(k))
            && SECRETS
                .iter()
                .any(|k| !str_of(&old, k).is_empty() && data[*k].as_str().unwrap_or("").is_empty())
    }

    /// Store what `prepare` worked out. An error of another bot or chat says nothing about the new one.
    pub fn commit(&self, data: &Value) -> Result<Value, String> {
        let old = self.load();
        self.db.put("ntfy", data).map_err(|e| e.to_string())?;
        if ["telegram_token", "telegram_chat"]
            .iter()
            .any(|k| data[*k].as_str().unwrap_or("") != str_of(&old, k))
        {
            *self.telegram_error.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
        Ok(self.public_config())
    }

    #[cfg(test)]
    pub fn update_config(&self, new: &Value) -> Result<Value, String> {
        let data = self.prepare(new).map_err(|r| r.message)?;
        self.commit(&data)
    }

    fn headers(c: &Map<String, Value>) -> Vec<(String, String)> {
        if !str_of(c, "token").is_empty() {
            return vec![("Authorization".into(), format!("Bearer {}", str_of(c, "token")))];
        }
        if !str_of(c, "user").is_empty() && !str_of(c, "password").is_empty() {
            let raw = format!("{}:{}", str_of(c, "user"), str_of(c, "password"));
            return vec![(
                "Authorization".into(),
                format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(raw)),
            )];
        }
        Vec::new()
    }

    /// Where links in messages point: the own address field, else the public address (Allgemein).
    pub fn link_base(&self, c: &Map<String, Value>) -> String {
        let own = str_of(c, "app_url");
        let url = if own.is_empty() { (self.public_url)() } else { own };
        url.trim_end_matches('/').to_string()
    }

    fn message(
        &self,
        event: &str,
        title: &str,
        message: &str,
        prio: Option<i64>,
        about: About,
    ) -> (String, Value, Vec<(String, String)>) {
        let c = self.load();
        let tags: Vec<&str> = EVENTS.iter().filter(|e| e.0 == event).map(|e| e.2).collect();
        let mut body = json!({"topic": str_of(&c, "topic"), "title": cut(title, 250), "message": cut(message, 3500),
                              "priority": prio.unwrap_or_else(|| priority(c.get("priority"))), "tags": tags});
        let link = self.link_base(&c);
        if !link.is_empty() {
            body["click"] = json!(format!("{link}{}", about.page(event)));
        }
        (str_of(&c, "url"), body, Self::headers(&c))
    }

    /// The bot's token and the message to the chat of the settings
    fn telegram_message(
        &self,
        event: &str,
        title: &str,
        message: &str,
        prio: Option<i64>,
        about: About,
    ) -> (String, Value) {
        let c = self.load();
        let link = match self.link_base(&c) {
            base if base.is_empty() => String::new(),
            base => format!("{base}{}", about.page(event)),
        };
        let quiet = prio.unwrap_or_else(|| priority(c.get("priority"))) <= 2;
        let body = telegram::body(&str_of(&c, "telegram_chat"), icon(event), title, message, &link, quiet);
        (str_of(&c, "telegram_token"), body)
    }

    /// Send in the background if this event is switched on.
    pub fn send(&self, event: &str, title: &str, message: &str, prio: Option<i64>) {
        self.send_about(event, title, message, prio, About::Event);
    }

    /// The same, about one book or one request: the message opens that one.
    pub fn send_about(&self, event: &str, title: &str, message: &str, prio: Option<i64>, about: About) {
        if !self.wants(event) {
            return;
        }
        if self.telegram_configured() {
            let (token, body) = self.telegram_message(event, title, message, prio, about);
            let _ = self.telegram_queue.send(Outgoing {
                token,
                body,
                main: true,
            });
        }
        if !self.configured() {
            return;
        }
        let (url, body, headers) = self.message(event, title, message, prio, about);
        let (poster, last, sent) = (self.poster.clone(), self.last_error.clone(), self.sent.clone());
        std::thread::spawn(move || match poster(&url, &body, &headers) {
            Ok(()) => {
                sent.fetch_add(1, Ordering::SeqCst);
                *last.lock().unwrap_or_else(|p| p.into_inner()) = None;
            }
            Err(e) => {
                text::warn("ntfy", &e);
                *last.lock().unwrap_or_else(|p| p.into_inner()) = Some(e);
            }
        });
    }

    /// A message to somebody of the family: their own topic on the same ntfy server, their own chat with the same bot.
    pub fn send_to(&self, topic: &str, chat: &str, title: &str, message: &str, about: About) {
        if self.telegram_configured() && telegram::valid_chat(chat) {
            let (token, mut body) = self.telegram_message("filed", title, message, Some(3), about);
            body["chat_id"] = telegram::chat_id(chat);
            let _ = self.telegram_queue.send(Outgoing {
                token,
                body,
                main: false,
            });
        }
        if !self.configured() || !valid_topic(topic) {
            return;
        }
        let c = self.load();
        let mut body =
            json!({"topic": topic, "title": cut(title, 250), "message": cut(message, 3500), "tags": ["books"]});
        let link = self.link_base(&c);
        if !link.is_empty() {
            body["click"] = json!(format!("{link}{}", about.page("request_new")));
        }
        let (url, headers, poster, topic) = (
            str_of(&c, "url"),
            Self::headers(&c),
            self.poster.clone(),
            topic.to_string(),
        );
        std::thread::spawn(move || {
            if let Err(e) = poster(&url, &body, &headers) {
                text::warn("Benachrichtigungen", &format!("{topic}: {e}"));
            }
        });
    }

    /// Blocking: a test message right away, so errors can be shown.
    pub fn test(&self) -> Result<String, String> {
        if !self.configured() {
            return Err(t("ntfy ist noch nicht eingerichtet (Adresse und Topic)", &[]));
        }
        let (url, body, headers) = self.message(
            "filed",
            &t("Hörwerk: Test", &[]),
            &t("Benachrichtigungen funktionieren.", &[]),
            Some(3),
            About::Event,
        );
        (self.poster)(&url, &body, &headers)?;
        self.sent.fetch_add(1, Ordering::SeqCst);
        *self.last_error.lock().unwrap_or_else(|p| p.into_inner()) = None;
        Ok(t("Testnachricht gesendet", &[]))
    }

    /// Blocking: the same over Telegram.
    pub fn test_telegram(&self) -> Result<String, String> {
        if !self.telegram_configured() {
            return Err(t("Telegram ist noch nicht eingerichtet (Bot-Token und Chat-ID)", &[]));
        }
        let (token, body) = self.telegram_message(
            "filed",
            &t("Hörwerk: Test", &[]),
            &t("Benachrichtigungen funktionieren.", &[]),
            Some(3),
            About::Event,
        );
        let result = telegram::send(&self.telegram_api, &token, &body).map_err(|e| e.message);
        *self.telegram_error.lock().unwrap_or_else(|p| p.into_inner()) = result.clone().err();
        result?;
        self.sent.fetch_add(1, Ordering::SeqCst);
        Ok(t("Testnachricht gesendet", &[]))
    }

    /// Blocking: the bot of this token (none given: the stored one) and who wrote to it lately.
    pub fn telegram_chats(&self, token: &str) -> Result<Value, Refused> {
        let typed = token.trim();
        let token = if typed.is_empty() {
            str_of(&self.load(), "telegram_token")
        } else {
            typed.to_string()
        };
        let refuse = |field: &str, message: String| Refused {
            field: field.to_string(),
            message,
        };
        if token.is_empty() {
            return Err(refuse(
                "telegram_token",
                t("Bitte zuerst den Bot-Token von @BotFather eintragen", &[]),
            ));
        }
        telegram::chats(&self.telegram_api, &token)
            .map_err(|e| refuse(if e.bad_token { "telegram_token" } else { "" }, e.message))
    }

    /// Test message to somebody's own topic and own chat – to those that are given and set up here.
    pub fn test_to(&self, topic: &str, chat: &str) -> Result<String, String> {
        let (ntfy, telegram) = (self.configured(), self.telegram_configured());
        if !ntfy && !telegram {
            return Err(t("Der Admin hat noch keine Benachrichtigungen eingerichtet", &[]));
        }
        let mut results = Vec::new();
        if telegram && !chat.is_empty() {
            results.push(self.test_to_chat(chat));
        }
        if ntfy && (!topic.is_empty() || !telegram) {
            results.push(self.test_to_topic(topic));
        }
        if results.is_empty() {
            return Err(bad_chat());
        }
        let failed = results.iter().any(Result::is_err);
        let said: Vec<String> = results.into_iter().map(|r| r.unwrap_or_else(|e| e)).collect();
        if failed {
            Err(said.join(" · "))
        } else {
            Ok(said.join(" · "))
        }
    }

    fn test_to_chat(&self, chat: &str) -> Result<String, String> {
        if !telegram::valid_chat(chat) {
            return Err(bad_chat());
        }
        let (token, mut body) = self.telegram_message(
            "filed",
            &t("Hörwerk: Test", &[]),
            &t("Benachrichtigungen funktionieren.", &[]),
            Some(3),
            About::Event,
        );
        body["chat_id"] = telegram::chat_id(chat);
        telegram::send(&self.telegram_api, &token, &body).map_err(|e| e.message)?;
        Ok(t("Testnachricht über Telegram gesendet", &[]))
    }

    fn test_to_topic(&self, topic: &str) -> Result<String, String> {
        if !valid_topic(topic) {
            return Err(t("Topic: nur Buchstaben, Ziffern, - und _ (max. 64 Zeichen)", &[]));
        }
        let c = self.load();
        let body = json!({"topic": topic, "title": t("Hörwerk: Test", &[]),
                          "message": t("Benachrichtigungen funktionieren.", &[]), "tags": ["books"]});
        (self.poster)(&str_of(&c, "url"), &body, &Self::headers(&c))?;
        Ok(t("Testnachricht an „{topic}“ gesendet", &[("topic", topic)]))
    }
}

/// What a chat ID has to look like
pub fn bad_chat() -> String {
    t(
        "Chat-ID: eine Zahl (bei Gruppen mit Minus davor) oder der @Name eines öffentlichen Kanals",
        &[],
    )
}

fn split_path(url: &str) -> (String, String) {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let (host, path) = match rest.find('/') {
                Some(i) => (&rest[..i], &rest[i..]),
                None => (rest, ""),
            };
            (format!("{scheme}://{host}"), path.to_string())
        }
        None => (url.to_string(), String::new()),
    }
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn str_of(c: &Map<String, Value>, k: &str) -> String {
    c.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn priority(v: Option<&Value>) -> i64 {
    v.and_then(|x| x.as_i64().or_else(|| x.as_str().and_then(|s| s.parse().ok())))
        .filter(|p| *p != 0)
        .unwrap_or(3)
}

// -- finished downloads ------------------------------------------------------------------------------

/// SABnzbd history entries sent by Hörwerk (`ours`) that are done and not told yet: (id, failed, name, error).
pub fn downloads_to_tell(items: &[Value], ours: &[String], told: &[String]) -> Vec<(String, bool, String, String)> {
    let text = |v: &Value| match v {
        Value::Null => String::new(),
        Value::String(x) => x.clone(),
        other => other.to_string(),
    };
    items
        .iter()
        .filter(|i| i["done"] == true)
        .filter_map(|i| {
            let id = i["id"].as_str()?.to_string();
            (ours.contains(&id) && !told.contains(&id))
                .then(|| (id, i["status"] == "Failed", text(&i["name"]), text(&i["error"])))
        })
        .collect()
}

/// Every 30 s: tell about finished / failed downloads that were sent to SABnzbd (from the search or for a
/// request); a finished one makes the inbox look at once. Returns the ids told about.
pub fn watch_downloads(app: &crate::app::App) -> Vec<String> {
    if app.usenet.configured()["sab"] != true {
        return Vec::new();
    }
    let since = text::now() - 14.0 * 86400.0;
    // SABnzbd's id -> the request it was loaded for
    let sent: std::collections::HashMap<String, Option<i64>> = {
        let c = app.db.lock();
        let Ok(mut st) = c.prepare("SELECT data FROM grabs WHERE time > ?") else {
            return Vec::new();
        };
        st.query_map([since], |r| r.get::<_, String>(0))
            .map(|rows| {
                rows.flatten()
                    .filter_map(|d| serde_json::from_str::<Value>(&d).ok())
                    .filter_map(|v| Some((v["nzo_id"].as_str()?.to_string(), v["request_id"].as_i64())))
                    .collect()
            })
            .unwrap_or_default()
    };
    if sent.is_empty() {
        return Vec::new();
    }
    let ours: Vec<String> = sent.keys().cloned().collect();
    let Ok(activity) = app.usenet.activity(15) else {
        return Vec::new(); // SABnzbd away for a moment: next time
    };
    let mut told: Vec<String> = app
        .db
        .get("ntfy_downloads_told")
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let items = activity["items"].as_array().cloned().unwrap_or_default();
    let new = downloads_to_tell(&items, &ours, &told);
    for (id, failed, name, error) in &new {
        let about = About::request(sent.get(id).copied().flatten());
        if *failed {
            let msg = format!("{name}\n{error}");
            app.notifier.send_about(
                "download_failed",
                &t("Download fehlgeschlagen", &[]),
                msg.trim(),
                Some(4),
                about,
            );
        } else {
            app.notifier
                .send_about("download_done", &t("Download fertig", &[]), name, None, about);
            text::info(name, &t("SABnzbd ist fertig – der Eingang übernimmt", &[]));
            app.pipeline.scan_now();
        }
        told.push(id.clone());
    }
    if !new.is_empty() {
        told.sort();
        let keep = told.len().saturating_sub(500);
        let _ = app.db.put("ntfy_downloads_told", &json!(told[keep..]));
    }
    new.into_iter().map(|x| x.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_downloads_are_told_once() {
        let items = vec![
            json!({"id": "a", "done": true, "status": "Completed", "name": "Eins"}),
            json!({"id": "b", "done": true, "status": "Failed", "name": "Zwei", "error": "CRC"}),
            json!({"id": "c", "done": false, "status": "Downloading", "name": "Drei"}),
            json!({"id": "d", "done": true, "status": "Completed", "name": "Fremd"}),
            json!({"id": "e", "done": true, "status": "Completed", "name": "Schon gesagt"}),
        ];
        let ours: Vec<String> = ["a", "b", "c", "e"].map(String::from).into();
        let got = downloads_to_tell(&items, &ours, &["e".to_string()]);
        assert_eq!(
            got,
            vec![
                ("a".to_string(), false, "Eins".to_string(), String::new()),
                ("b".to_string(), true, "Zwei".to_string(), "CRC".to_string())
            ]
        );
    }

    /// Tapping a message opens the book or the request it is about, not the tab that was used last.
    #[test]
    fn a_message_opens_what_it_is_about() {
        let n = Notifier::with_poster(
            Db::memory(),
            Arc::new(|_: &str, _: &Value, _: &[(String, String)]| Ok(())),
        );
        n.update_config(&json!({"url": "https://ntfy.example/familie", "app_url": "https://hw.example/"}))
            .unwrap();
        let click = |event: &str, about: About| {
            n.message(event, "", "", None, about).1["click"]
                .as_str()
                .unwrap()
                .to_string()
        };
        for event in ["review", "duplicate", "failed", "filed"] {
            assert_eq!(
                click(event, About::Job("ab12cd34ef")),
                "https://hw.example/books?job=ab12cd34ef"
            );
        }
        assert_eq!(
            click("request_failed", About::Request(7)),
            "https://hw.example/requests?id=7"
        );
        // a download: its request – or the list of downloads when nobody asked for it
        assert_eq!(
            click("download_failed", About::request(Some(7))),
            "https://hw.example/requests?id=7"
        );
        for event in ["download_sent", "download_done", "download_failed"] {
            assert_eq!(
                click(event, About::request(None)),
                "https://hw.example/settings/transfers"
            );
        }
        assert_eq!(
            click("library_duplicates", About::Event),
            "https://hw.example/books?issue=duplicates"
        );
    }

    #[test]
    fn secrets_stay_with_their_server() {
        let db = Db::memory();
        type Sent = Vec<(String, Value, Vec<(String, String)>)>;
        let seen: Arc<Mutex<Sent>> = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let n = Notifier::with_poster(
            db,
            Arc::new(move |u: &str, b: &Value, h: &[(String, String)]| {
                log.lock().unwrap().push((u.into(), b.clone(), h.to_vec()));
                Ok(())
            }),
        );
        let cfg = n
            .update_config(&json!({"url": "ntfy.example/familie", "token": "geheim"}))
            .unwrap();
        assert_eq!(
            (cfg["url"].as_str(), cfg["topic"].as_str(), cfg["token_set"].as_bool()),
            (Some("https://ntfy.example"), Some("familie"), Some(true))
        );
        assert!(cfg.get("token").is_none());
        n.update_config(&json!({"url": "https://ntfy.example", "topic": "familie"}))
            .unwrap();
        assert_eq!(n.public_config()["token_set"], true); // same server: kept
        n.update_config(&json!({"url": "https://anderer.example", "topic": "familie"}))
            .unwrap();
        assert_eq!(n.public_config()["token_set"], false); // another server: gone
        assert!(n.update_config(&json!({"url": "https://u:p@x.example"})).is_err());
        assert!(
            n.update_config(&json!({"url": "https://x.example", "topic": "a b"}))
                .is_err()
        );
        n.test().unwrap();
        let sent = seen.lock().unwrap();
        assert_eq!(sent[0].0, "https://anderer.example");
        assert_eq!(sent[0].1["topic"], "familie");
    }
}
