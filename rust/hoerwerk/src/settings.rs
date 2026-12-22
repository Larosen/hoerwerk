//! Settings the UI can change; the environment only provides the defaults. Defaults, allowed values and the
//! environment variables come from contract/settings.json – the same file the Python version is checked against.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::db::Db;
use crate::text::t;

const CONTRACT: &str = include_str!("../../../contract/settings.json");
pub const OLD_DEFAULT_FOLDER: &str = "{author}/[{series}/][{series_position} - ]{title}"; // v3.0

pub struct Settings {
    pub defaults: Map<String, Value>,
    pub choices: BTreeMap<String, Vec<String>>,
}

fn spec() -> Value {
    serde_json::from_str(CONTRACT).expect("contract/settings.json is valid JSON")
}

/// The commit the image was built from (set by the Dockerfile) – short, hex only; None outside an image.
pub fn commit() -> Option<String> {
    let c: String = std::env::var("HOERWERK_COMMIT")
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_hexdigit)
        .take(7)
        .collect();
    (c.len() == 7).then_some(c)
}

pub fn version() -> String {
    spec()["version"].as_str().unwrap_or("0").to_string()
}

impl Settings {
    pub fn new(env: &BTreeMap<String, String>) -> Self {
        let spec = spec();
        let mut defaults = spec["defaults"].as_object().cloned().unwrap_or_default();
        for (var, how) in spec["env"].as_object().into_iter().flatten() {
            let Some(raw) = env.get(var) else { continue };
            let key = how["key"].as_str().unwrap_or_default().to_string();
            let value = match how["type"].as_str() {
                Some("bool") => json!(matches!(
                    raw.trim().to_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )),
                Some("int") => match raw.trim().parse::<i64>() {
                    Ok(n) => json!(n),
                    Err(_) => continue,
                },
                Some("float") => match raw.trim().parse::<f64>() {
                    Ok(n) => json!(n),
                    Err(_) => continue,
                },
                _ => json!(if how["lower"].as_bool() == Some(true) {
                    raw.to_lowercase()
                } else {
                    raw.clone()
                }),
            };
            defaults.insert(key, value);
        }
        let choices = spec["choices"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| {
                (
                    k.clone(),
                    v.as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect(),
                )
            })
            .collect();
        Settings { defaults, choices }
    }

    pub fn get(&self, db: &Db) -> Map<String, Value> {
        let mut saved = db
            .get("settings")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        if saved.get("ab_folder_template").and_then(Value::as_str) == Some(OLD_DEFAULT_FOLDER) {
            saved.remove("ab_folder_template"); // saved with the v3.0 default: follow the new default
        }
        let mut out = self.defaults.clone();
        for (k, v) in saved {
            if out.contains_key(&k) {
                out.insert(k, v);
            }
        }
        out
    }

    pub fn update(&self, db: &Db, changes: Map<String, Value>) -> rusqlite::Result<Map<String, Value>> {
        let mut saved = db
            .get("settings")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        saved.extend(changes);
        db.put("settings", &Value::Object(saved))?;
        Ok(self.get(db))
    }

    /// Clean a change from the browser like the Python version: unknown keys dropped, types as the default's,
    /// allowed values and ranges checked. Err: the field and a refusal in words (named by its label in the form).
    /// The settings PUT and the import both go through here, so both refuse the same things.
    pub fn clean(&self, data: &Map<String, Value>) -> Result<Map<String, Value>, Refused> {
        let mut out = Map::new();
        for (k, v) in data {
            let Some(default) = self.defaults.get(k) else { continue };
            let bad = || Refused::invalid(k);
            let value = match default {
                Value::String(_) => match v {
                    Value::String(s) => json!(s),
                    Value::Null => json!(""),
                    other => json!(other.to_string()),
                },
                Value::Bool(_) => match v {
                    Value::Bool(b) => json!(b),
                    Value::Number(n) => json!(n.as_f64() != Some(0.0)),
                    Value::String(s) => json!(!s.is_empty()),
                    _ => return Err(bad()),
                },
                Value::Number(n) if n.is_i64() || n.is_u64() => match v {
                    Value::Number(x) => json!(x.as_f64().map(|f| f.trunc() as i64).ok_or_else(bad)?),
                    Value::String(s) => json!(s.trim().parse::<i64>().map_err(|_| bad())?),
                    Value::Bool(b) => json!(i64::from(*b)),
                    _ => return Err(bad()),
                },
                Value::Number(_) => match v {
                    Value::Number(x) => json!(x.as_f64().ok_or_else(bad)?),
                    Value::String(s) => json!(s.trim().parse::<f64>().map_err(|_| bad())?),
                    _ => return Err(bad()),
                },
                _ => v.clone(),
            };
            if let (Some((min, max)), Some(n)) = (range(k), value.as_f64())
                && !(min..=max).contains(&n)
            {
                return Err(Refused::out_of_range(k, min, max));
            }
            out.insert(k.clone(), value);
        }
        if let Some(Value::String(s)) = out.get_mut("discover_trusted_authors") {
            *s = s.chars().take(4000).collect();
        }
        for (k, allowed) in &self.choices {
            if let Some(v) = out.get(k)
                && !allowed.iter().any(|a| Some(a.as_str()) == v.as_str())
            {
                return Err(Refused::invalid(k));
            }
        }
        Ok(out)
    }
}

/// A change the server refuses: which field (the name of the form control) and why, in words.
#[derive(Debug, Clone, PartialEq)]
pub struct Refused {
    pub field: String,
    pub message: String,
}

impl Refused {
    fn invalid(key: &str) -> Self {
        Refused {
            field: key.to_string(),
            message: t("{label}: ungültiger Wert", &[("label", &label(key))]),
        }
    }

    fn out_of_range(key: &str, min: f64, max: f64) -> Self {
        let message = if max.is_infinite() {
            t(
                "{label}: bitte mindestens {min} angeben",
                &[("label", &label(key)), ("min", &number(min))],
            )
        } else {
            t(
                "{label}: bitte einen Wert von {min} bis {max} angeben",
                &[("label", &label(key)), ("min", &number(min)), ("max", &number(max))],
            )
        };
        Refused {
            field: key.to_string(),
            message,
        }
    }
}

/// 0.5 -> "0,5" (German) / "0.5" (English); whole numbers without decimals.
pub fn number(n: f64) -> String {
    let text = if n.fract() == 0.0 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    };
    if crate::text::language() == "en" {
        text
    } else {
        text.replace('.', ",")
    }
}

/// The allowed numbers of a setting – what the form says (min/max of the field, the help text beside it).
fn range(key: &str) -> Option<(f64, f64)> {
    Some(match key {
        "ab_threshold" => (0.5, 1.0),
        "library_autofix_min" => (0.0, 100.0),
        "bin_days" => (0.0, 3650.0),
        "library_rescan_hours" | "wanted_interval_hours" => (1.0, 168.0),
        "ab_settle" | "ab_scan_interval" | "discover_min_count" => (0.0, f64::INFINITY),
        "discover_min_rating" => (0.0, 5.0),
        "request_quota" => (0.0, 1000.0),
        _ => return None,
    })
}

/// What the form calls a setting (the text of its label) – never the internal key.
pub fn label(key: &str) -> String {
    match key {
        "language" => t("Sprache", &[]),
        "public_url" => t("Öffentliche Adresse", &[]),
        "bitrate" => t("AAC-Bitrate", &[]),
        "force_mono" => t("In Mono umwandeln", &[]),
        "log_debug" => t("Debug-Protokoll", &[]),
        "audio_quality" => t("Qualität", &[]),
        "chapter_titles" => t("Kapitelnamen", &[]),
        "ab_watch" => t("Eingangsordner automatisch überwachen", &[]),
        "ab_region" => t("Audible-Shop", &[]),
        "ab_match" => t("Erkennung", &[]),
        "ab_threshold" => t("Mindest-Trefferquote", &[]),
        "ab_folder_template" => t("Ordner in der Bibliothek", &[]),
        "ab_file_template" => t("Dateiname", &[]),
        "ab_chapters" => t("Kapitel", &[]),
        "ab_cover_source" => t("Cover", &[]),
        "ab_originals" => t("Originale im Eingang danach", &[]),
        "ab_scan_interval" => t("Sekunden zwischen zwei Prüfungen des Eingangs", &[]),
        "ab_fallback" => t("Weitere Quellen fragen", &[]),
        "library_autofix" => t("Bücher der Bibliothek selbst zuordnen", &[]),
        "library_autofix_min" => t("Trefferquote in Prozent", &[]),
        "ab_duplicates" => t("Schon in der Bibliothek", &[]),
        "ab_library_originals" => t("Alte Fassung beim Umwandeln der Bibliothek", &[]),
        "bin_days" => t("Tage, bis Einträge im Papierkorb gelöscht werden", &[]),
        "bin_nas" => t("Papierkorb des NAS benutzen", &[]),
        "library_rescan_hours" => t("Stunden zwischen zwei Durchläufen", &[]),
        "ab_settle" => t("Wartezeit, bis ein Ordner als fertig kopiert gilt", &[]),
        "narrator_in_artist" => t("Sprecher im Interpreten-Tag", &[]),
        "keep_series_in_title" => t("„, Band 3“ im Titel lassen", &[]),
        "keep_series_in_subtitle" => t("Serien-Untertitel behalten", &[]),
        "write_desc" => t("desc.txt (Beschreibung)", &[]),
        "write_reader" => t("reader.txt (Sprecher)", &[]),
        "write_cover" => t("cover.jpg", &[]),
        "write_abs" => t("metadata.json (Audiobookshelf)", &[]),
        "discover_min_rating" => t("Mindestbewertung", &[]),
        "discover_min_count" => t("Mindestanzahl Bewertungen", &[]),
        "discover_unabridged" => t("Nur ungekürzte Hörbücher", &[]),
        "discover_german" => t("Nur deutschsprachige", &[]),
        "discover_nonfiction_store" => t("Alle Sachbücher in „Für dich“ zeigen", &[]),
        "discover_trusted_authors" => t("Weitere anerkannte Sachbuch-Autoren", &[]),
        "discover_genre" => t("Genre bei Entdecken", &[]),
        "request_quota" => t("Monatslimit", &[]),
        "admin_totp_required" => t("Zweitfaktor für Administratoren", &[]),
        "show_help" => t("Erklärboxen „So funktioniert's“ zeigen", &[]),
        "wanted_interval_hours" => t("Anfragen ohne Fund erneut suchen (Stunden)", &[]),
        other => other.to_string(),
    }
}

/// Defaults that changed for new installs: an install from before keeps how it behaved. Once, at the start – a
/// database without "installed" comes from a version before the marker.
pub fn keep_earlier_behaviour(db: &Db, env: &BTreeMap<String, String>) {
    if db.get("installed").is_some() {
        return;
    }
    let mut saved = db
        .get("settings")
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    if !env.contains_key("BIN_DAYS") {
        saved.entry("bin_days").or_insert(json!(0)); // _fertig and _ersetzt were never emptied
    }
    if db.put("settings", &Value::Object(saved)).is_ok() {
        let _ = db.put("installed", &json!(0));
    }
}

/// ``https://host[:port]`` (no path, no trailing slash) or "" – anything else is no usable address.
pub fn public_url(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() {
        return String::new();
    }
    let with_scheme = if text.contains("://") {
        text.to_string()
    } else {
        format!("https://{text}")
    };
    let Some((scheme, rest)) = with_scheme.split_once("://") else {
        return String::new();
    };
    let scheme = scheme.to_lowercase();
    if scheme != "http" && scheme != "https" {
        return String::new();
    }
    let authority = rest.trim_end_matches('/');
    if authority.is_empty() || authority.contains(['/', '?', '#', '@', ' ']) {
        return String::new();
    }
    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        match stripped.split_once(']') {
            Some((h, p)) => (format!("[{h}]"), p.strip_prefix(':').map(String::from)),
            None => return String::new(),
        }
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), Some(p.to_string())),
            None => (authority.to_string(), None),
        }
    };
    if host.is_empty() || host.trim_matches(['[', ']']).is_empty() {
        return String::new();
    }
    let host = host.to_lowercase();
    match port {
        Some(p) if !p.is_empty() => match p.parse::<u16>() {
            Ok(p) => format!("{scheme}://{host}:{p}"),
            Err(_) => String::new(),
        },
        Some(_) => String::new(),
        None => format!("{scheme}://{host}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_environment() {
        let env: BTreeMap<String, String> = [
            ("MATCH_MODE".into(), "off".into()),
            ("SETTLE_SECONDS".into(), "0".into()),
            ("AUDIOBOOK_WATCH".into(), "no".into()),
        ]
        .into();
        let s = Settings::new(&env);
        assert_eq!(s.defaults["ab_match"], "off");
        assert_eq!(s.defaults["ab_settle"], 0);
        assert_eq!(s.defaults["ab_watch"], false);
        assert_eq!(s.defaults["audio_quality"], "high");
    }

    #[test]
    fn cleaning_like_python() {
        let s = Settings::new(&BTreeMap::new());
        let ok = s
            .clean(&serde_json::from_str(r#"{"audio_quality":"original","ab_settle":"30","x":1}"#).unwrap())
            .unwrap();
        assert_eq!(ok["audio_quality"], "original");
        assert_eq!(ok["ab_settle"], 30);
        assert!(!ok.contains_key("x"));
        assert!(
            s.clean(&serde_json::from_str(r#"{"audio_quality":"laut"}"#).unwrap())
                .is_err()
        );
        assert!(
            s.clean(&serde_json::from_str(r#"{"ab_region":"xx"}"#).unwrap())
                .is_err()
        );
    }

    #[test]
    fn older_installs_keep_their_bins() {
        let s = Settings::new(&BTreeMap::new());
        let old = Db::memory(); // no "installed": from before
        keep_earlier_behaviour(&old, &BTreeMap::new());
        assert_eq!(s.get(&old)["bin_days"], 0);
        s.update(&old, serde_json::from_str(r#"{"bin_days":14}"#).unwrap())
            .unwrap();
        keep_earlier_behaviour(&old, &BTreeMap::new()); // only once
        assert_eq!(s.get(&old)["bin_days"], 14);

        let fresh = Db::memory();
        fresh.put("installed", &json!(1.0)).unwrap();
        keep_earlier_behaviour(&fresh, &BTreeMap::new());
        assert_eq!(s.get(&fresh)["bin_days"], 30);

        let env: BTreeMap<String, String> = [("BIN_DAYS".into(), "7".into())].into();
        let by_env = Db::memory();
        keep_earlier_behaviour(&by_env, &env);
        assert_eq!(Settings::new(&env).get(&by_env)["bin_days"], 7);
    }

    #[test]
    fn public_addresses() {
        assert_eq!(public_url("hoerbuecher.example.de"), "https://hoerbuecher.example.de");
        assert_eq!(public_url("https://HB.example.de:8443/"), "https://hb.example.de:8443");
        for bad in [
            "javascript:alert(1)",
            "https://x.de/pfad",
            "ftp://x.de",
            "https://user@x.de",
            "https://x.de:99999",
        ] {
            assert_eq!(public_url(bad), "", "{bad}");
        }
    }
}
