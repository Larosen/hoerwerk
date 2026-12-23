//! Telegram's Bot API (https://core.telegram.org/bots/api) as a way for notifications: send a message, find out
//! who has written to the bot. The bot's token is part of the address there, so no address may reach a message or
//! the log (`http` leaves it out of the debug log), and only a token that looks like one is put into it.

use serde_json::{Value, json};

use crate::http;
use crate::text::t;

pub const API: &str = "https://api.telegram.org";

/// Why Telegram did not do it, in words for people.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Fault {
    pub message: String,
    /// too many messages: seconds until the next one is taken
    pub wait: Option<u64>,
    pub bad_token: bool,
}

/// "123456789:AAE…" as @BotFather hands it out
pub fn valid_token(token: &str) -> bool {
    token.split_once(':').is_some_and(|(id, key)| {
        (1..=20).contains(&id.len())
            && id.chars().all(|c| c.is_ascii_digit())
            && (20..=100).contains(&key.len())
            && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

/// A number (groups have a negative one) or the @name of a public channel
pub fn valid_chat(chat: &str) -> bool {
    if let Some(name) = chat.strip_prefix('@') {
        return (4..=32).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    }
    let digits = chat.strip_prefix('-').unwrap_or(chat);
    digits.chars().all(|c| c.is_ascii_digit()) && !digits.is_empty() && chat.parse::<i64>().is_ok()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Telegram counts in UTF-16 units (at most 4096 per message)
fn cut(s: &str, units: usize) -> String {
    let mut left = units;
    s.chars()
        .take_while(|c| {
            let fits = c.len_utf16() <= left;
            left = left.saturating_sub(c.len_utf16());
            fits
        })
        .collect()
}

/// Telegram makes no link of a name without a dot (http://tower:8080)
fn can_be_a_link(url: &str) -> bool {
    let host = url
        .split_once("://")
        .map_or("", |x| x.1)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    host.contains('.') || host.starts_with('[')
}

/// A number goes out as a number
pub fn chat_id(chat: &str) -> Value {
    chat.parse::<i64>().map_or_else(|_| json!(chat), |n| json!(n))
}

/// What `sendMessage` gets. Titles and names come from tags and shops: they stay text.
pub fn body(chat: &str, icon: &str, title: &str, message: &str, link: &str, quiet: bool) -> Value {
    let mut text = format!("<b>{}</b>", escape(cut(&format!("{icon} {title}"), 250).trim()));
    let message = cut(message.trim(), 3000);
    if !message.is_empty() {
        text.push_str(&format!("\n{}", escape(&message)));
    }
    if can_be_a_link(link) {
        text.push_str(&format!(
            "\n\n<a href=\"{}\">{}</a>",
            escape(link),
            escape(&t("In Hörwerk öffnen", &[]))
        ));
    } else if !link.is_empty() {
        text.push_str(&format!("\n\n{}", escape(link)));
    }
    json!({"chat_id": chat_id(chat), "text": text, "parse_mode": "HTML",
           "disable_notification": quiet, "link_preview_options": {"is_disabled": true}})
}

/// One call of the Bot API: its `result`, or why not.
fn call(api: &str, token: &str, method: &str, body: &Value) -> Result<Value, Fault> {
    if !valid_token(token) {
        return Err(refusal(401, &Value::Null));
    }
    let url = format!("{}/bot{token}/{method}", api.trim_end_matches('/'));
    match http::post(&url)
        .json(body)
        .timeout(15)
        .no_redirect()
        .limit(4 << 20)
        .send()
    {
        Ok(r) => match r.json() {
            Some(mut a) if r.ok() && a["ok"] == true => Ok(a["result"].take()),
            a => Err(refusal(r.status, &a.unwrap_or_default())),
        },
        Err(e) => Err(Fault {
            message: t("Telegram nicht erreichbar: {reason}", &[("reason", &e)]),
            ..Fault::default()
        }),
    }
}

/// What a refusal means and what to do about it.
fn refusal(status: u16, answer: &Value) -> Fault {
    let said = answer["description"].as_str().unwrap_or("");
    let moved = answer["parameters"]["migrate_to_chat_id"].as_i64();
    let message = match status {
        // a token that never was one is "Not Found" there
        401 | 404 => t("Telegram: Der Bot-Token stimmt nicht", &[]),
        403 => t(
            "Telegram: Der Bot darf dir nicht schreiben – öffne ihn in Telegram und tippe auf „Start“; in einer Gruppe muss er Mitglied sein",
            &[],
        ),
        409 => t(
            "Telegram: Die Nachrichten an den Bot holt schon ein anderes Programm ab – bitte die Chat-ID von Hand eintragen",
            &[],
        ),
        429 => t("Telegram: zu viele Nachrichten – bitte später noch einmal", &[]),
        _ if moved.is_some() => t(
            "Telegram: Die Gruppe hat eine neue Chat-ID: {id}",
            &[("id", &moved.unwrap_or_default().to_string())],
        ),
        400 if said.contains("chat not found") => t(
            "Telegram: Chat nicht gefunden – stimmt die Chat-ID, und hast du dem Bot schon geschrieben?",
            &[],
        ),
        _ if !said.is_empty() => t("Telegram: {error}", &[("error", said)]),
        _ => t("Telegram: {error}", &[("error", &http::status_text(status))]),
    };
    Fault {
        message,
        wait: (status == 429).then(|| answer["parameters"]["retry_after"].as_u64().unwrap_or(5)),
        bad_token: matches!(status, 401 | 404),
    }
}

pub fn send(api: &str, token: &str, body: &Value) -> Result<(), Fault> {
    call(api, token, "sendMessage", body).map(|_| ())
}

/// The bot's name and the chats that wrote to it lately (Telegram keeps that for a day): `{bot, chats: [{id, name, group}]}`
pub fn chats(api: &str, token: &str) -> Result<Value, Fault> {
    let me = call(api, token, "getMe", &json!({}))?;
    let updates = call(
        api,
        token,
        "getUpdates",
        &json!({"offset": -100, "limit": 100, "timeout": 0}),
    )?;
    Ok(json!({"bot": me["username"].as_str().unwrap_or(""), "chats": chats_of(&updates)}))
}

fn chats_of(updates: &Value) -> Vec<Value> {
    let mut found: Vec<Value> = Vec::new();
    for update in updates.as_array().into_iter().flatten() {
        let Some(chat) = ["message", "edited_message", "channel_post", "my_chat_member"]
            .iter()
            .map(|k| &update[*k]["chat"])
            .find(|c| c["id"].is_i64())
        else {
            continue;
        };
        let id = chat["id"].to_string();
        if found.iter().any(|f| f["id"] == *id) {
            continue;
        }
        let name = ["title", "first_name", "last_name"]
            .iter()
            .filter_map(|k| chat[*k].as_str())
            .collect::<Vec<_>>()
            .join(" ");
        found.push(json!({"id": id, "name": name.trim(), "group": chat["type"] != "private"}));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_token_gets_into_the_address() {
        assert!(valid_token("123456789:AAE-nur_ein_Beispiel_ohne_Bot"));
        for bad in [
            "",
            "abc",
            "123456:",
            "12a:aaaaaaaaaaaaaaaaaaaaaaaa",
            "1:aaaaaaaaaaaaaaaaaaaa/../getMe",
            "1:aaaaaaaaaaaaaaaaaaaa?x",
        ] {
            assert!(!valid_token(bad), "{bad}");
        }
        for good in ["4711", "-1001234567890", "@hoerbuch_kanal"] {
            assert!(valid_chat(good), "{good}");
        }
        for bad in [
            "",
            "-",
            "Anna",
            "@",
            "@a-b",
            "12 34",
            "99999999999999999999999",
            "+4711",
        ] {
            assert!(!valid_chat(bad), "{bad}");
        }
    }

    #[test]
    fn a_long_message_fits_whatever_it_is_made_of() {
        for c in ["a", "ä", "📚", "<"] {
            let b = body(
                "1",
                "📚",
                &c.repeat(5000),
                &c.repeat(5000),
                "https://hw.example/books",
                false,
            );
            let shown = b["text"].as_str().unwrap().replace("&lt;", "<");
            assert!(shown.encode_utf16().count() < 4096, "{c}");
        }
    }

    #[test]
    fn names_stay_text_and_links_only_where_telegram_takes_them() {
        let text = |link: &str| {
            body("1", "📚", "<b>\"x\"", "A & B", link, false)["text"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(text(""), "<b>📚 &lt;b&gt;&quot;x&quot;</b>\nA &amp; B");
        assert!(text("https://hw.example/books?a=1&b=2").contains("<a href=\"https://hw.example/books?a=1&amp;b=2\">"));
        assert!(text("http://192.168.1.10:8080/books").contains("<a href="));
        assert!(text("http://tower:8080/books").ends_with("\n\nhttp://tower:8080/books"));
        assert_eq!(body("1", "", "Titel", " ", "", true)["text"], "<b>Titel</b>");
    }

    #[test]
    fn too_many_messages_says_how_long_to_wait() {
        let busy =
            json!({"ok": false, "description": "Too Many Requests: retry after 7", "parameters": {"retry_after": 7}});
        assert_eq!(refusal(429, &busy).wait, Some(7));
        assert_eq!(refusal(429, &Value::Null).wait, Some(5));
        assert_eq!(refusal(400, &busy).wait, None);
    }
}
