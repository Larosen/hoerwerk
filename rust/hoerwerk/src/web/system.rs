//! What runs here and the health check page: connection & proxy, security, storage, services,
//! system – each check: group, ok/warn/error/info, what to do.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde_json::{Value, json};

use super::{Reply, Req, json_reply};
use crate::app::App;
use crate::text::{self, now, t};
use crate::{media, settings};

type Params = HashMap<String, String>;

fn check(group: &str, status: &str, title: String, detail: String, hint: String, id: &str) -> Value {
    json!({"id": if id.is_empty() { title.clone() } else { id.to_string() }, "group": group, "status": status, "title": title, "detail": detail, "hint": hint})
}

/// The "?" behind a hint: why it is shown and what to do – and a way to the page that fixes it.
fn explain(checks: &mut [Value], sandbox: &Value, blocked: usize) {
    for c in checks.iter_mut() {
        match c["id"].as_str() {
            Some("blocked") if blocked > 0 => {
                c["link"] = json!("/settings/security#blockedBox");
                c["link_text"] = json!(t("Gesperrte Adressen ansehen und freigeben", &[]));
            }
            Some("sandbox") if c["status"] == "warn" => c["help"] = sandbox_help(sandbox),
            Some("bin") => {
                c["link"] = json!("/settings/library#binBox");
                c["link_text"] = json!(t("Papierkorb ansehen", &[]));
            }
            _ => {}
        }
    }
}

fn sandbox_help(sb: &Value) -> Value {
    let why = t(
        "ffmpeg läuft auch so in einem eigenen Prozess mit Seccomp-Filter und Grenzen für Speicher und Dateigröße. Landlock verbietet ihm zusätzlich jeden Dateizugriff außer auf das Hörbuch, das gerade umgewandelt wird – eine zweite Wand, falls eine präparierte Audiodatei eine Lücke in ffmpeg ausnutzt.",
        &[],
    );
    let (cause, steps): (String, Vec<String>) = match (sb["mode"].as_str(), sb["reason"].as_str()) {
        (Some("off"), _) => (
            t("Die Abschottung ist mit FFMPEG_SANDBOX=off ausgeschaltet.", &[]),
            vec![t(
                "In der Container-Konfiguration FFMPEG_SANDBOX auf `auto` setzen (oder die Variable löschen) und den Container neu starten.",
                &[],
            )],
        ),
        (_, Some("disabled")) => (
            t(
                "Der Kernel des Servers kann Landlock, es wurde beim Start aber nicht eingeschaltet.",
                &[],
            ),
            vec![
                t(
                    "Im Terminal des Servers (nicht im Container) `cat /sys/kernel/security/lsm` eingeben. Das ist die Liste der aktiven Schutzmodule, z. B. `lockdown,capability,yama,apparmor`.",
                    &[],
                ),
                t(
                    "Unraid: Main → Flash (Boot Device) → Syslinux Configuration. In der Zeile `append` des Standard-Eintrags `lsm=landlock,` und dahinter genau die Liste von eben anhängen, z. B. `append initrd=/bzroot lsm=landlock,lockdown,capability,yama,apparmor`.",
                    &[],
                ),
                t(
                    "Andere Systeme: dasselbe in `GRUB_CMDLINE_LINUX` in `/etc/default/grub` eintragen, danach `update-grub`.",
                    &[],
                ),
                t(
                    "Server neu starten, dann hier „Erneut prüfen“. Ein Tippfehler in der Liste schaltet andere Schutzmodule ab – deshalb die vorhandene Liste vollständig übernehmen.",
                    &[],
                ),
            ],
        ),
        (_, Some("blocked")) => (
            t(
                "Docker verbietet den Aufruf (Seccomp-Profil). Ältere Docker-Versionen kennen Landlock noch nicht.",
                &[],
            ),
            vec![
                t(
                    "Docker aktualisieren – bei Unraid kommt Docker mit dem Unraid-Update.",
                    &[],
                ),
                t(
                    "Nicht empfohlen: `--security-opt seccomp=unconfined` würde dem ganzen Container mehr erlauben, als Landlock an Schutz bringt.",
                    &[],
                ),
            ],
        ),
        _ => (
            t(
                "Der Kernel des Servers enthält Landlock nicht (es gibt es ab Linux 5.13, Kernel-Option CONFIG_SECURITY_LANDLOCK).",
                &[],
            ),
            vec![
                t(
                    "Unraid: Das hängt vom Kernel der Unraid-Version ab und lässt sich nicht selbst einschalten. Nach einem Unraid-Update hier erneut prüfen.",
                    &[],
                ),
                t(
                    "Andere Systeme: einen Kernel mit Landlock verwenden – die meisten aktuellen Distributionen bringen ihn mit.",
                    &[],
                ),
            ],
        ),
    };
    json!({"cause": cause, "steps": steps, "why": why})
}

fn when(ts: f64) -> String {
    let tm = text::local(ts);
    format!(
        "{:02}.{:02}. {:02}:{:02}",
        tm.tm_mday,
        tm.tm_mon + 1,
        tm.tm_hour,
        tm.tm_min
    )
}

fn free_gb(path: &Path) -> f64 {
    let Ok(c) = std::ffi::CString::new(path.display().to_string()) else {
        return -1.0;
    };
    // SAFETY: statvfs only writes into the struct we own
    unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut st) != 0 {
            return -1.0;
        }
        (st.f_bavail as f64 * st.f_frsize as f64) / 1e9
    }
}

fn writable(path: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(path.display().to_string()) else {
        return false;
    };
    // SAFETY: access only reads the path
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

/// Folder there, writable, enough space – one line per folder.
fn dir_check(name: &str, path: &Path) -> Value {
    let id = format!("dir-{name}");
    let p = path.display().to_string();
    if !path.is_dir() {
        return check(
            "storage",
            "error",
            t("{name}: {path} fehlt", &[("name", name), ("path", &p)]),
            t("Ordner im Docker-Template einbinden.", &[]),
            String::new(),
            &id,
        );
    }
    let gb = free_gb(path);
    let free = if gb >= 0.0 {
        let tb = gb >= 1024.0;
        let n = format!("{:.1}", if tb { gb / 1024.0 } else { gb });
        let n = if text::language() == "de" {
            n.replace('.', ",")
        } else {
            n
        };
        if tb {
            t("{gb} TB frei", &[("gb", &n)])
        } else {
            t("{gb} GB frei", &[("gb", &n)])
        }
    } else {
        String::new()
    };
    if !writable(path) {
        // SAFETY: getuid has no preconditions
        let uid = unsafe { libc::getuid() }.to_string();
        return check(
            "storage",
            "error",
            t("{name}: {path} nicht beschreibbar", &[("name", name), ("path", &p)]),
            t("Rechte prüfen (PUID/PGID, läuft als UID {uid}).", &[("uid", &uid)]),
            String::new(),
            &id,
        );
    }
    if (0.0..5.0).contains(&gb) {
        return check(
            "storage",
            "warn",
            t("{name}: nur noch {free}", &[("name", name), ("free", &free)]),
            p,
            t(
                "Beim Umwandeln braucht ein Hörbuch kurzzeitig etwa seine doppelte Größe.",
                &[],
            ),
            &id,
        );
    }
    check("storage", "ok", format!("{name}: {free}"), p, String::new(), &id)
}

pub async fn system(app: Arc<App>, _: Req, _: Params) -> Reply {
    let (ff, sb) = tokio::task::spawn_blocking(|| (media::ffmpeg_version(), media::sandbox_status()))
        .await
        .unwrap_or_default();
    json_reply(
        json!({"version": settings::version(), "commit": settings::commit(), "ffmpeg": ff, "sandbox": sb,
                      "queues": app.engine.stats()}),
    )
}

/// For Docker, Pangolin & co.: alive. The version only for signed-in users (no help for attackers).
pub fn alive(signed_in: bool) -> Value {
    if signed_in {
        json!({"ok": true, "version": settings::version(), "commit": settings::commit()})
    } else {
        json!({"ok": true})
    }
}

/// `dispatch` answers `/api/health` itself, before everything else; this is the route's entry in the table.
pub async fn health(_: Arc<App>, req: Req, _: Params) -> Reply {
    json_reply(alive(req.user.is_some()))
}

/// What lies in `_fertig` and `_ersetzt` and how long it stays. Blocking (walks the folders).
fn bin_state(app: &App) -> Value {
    let bins: Vec<Value> = [app.pipeline.done_bin(), app.pipeline.replaced_bin()]
        .iter()
        .map(|p| {
            let (items, bytes) = crate::trash::usage(p);
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            json!({"name": name, "items": items, "bytes": bytes})
        })
        .collect();
    let bytes: u64 = bins.iter().filter_map(|b| b["bytes"].as_u64()).sum();
    let items: u64 = bins.iter().filter_map(|b| b["items"].as_u64()).sum();
    let nas: Vec<String> = app
        .pipeline
        .nas_bins()
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    json!({"bins": bins, "items": items, "bytes": bytes, "size": crate::text::human_size(bytes), "days": app.bin_days(),
           "nas": nas})
}

pub async fn bins(app: Arc<App>, _: Req, _: Params) -> Reply {
    let a = app.clone();
    let state = tokio::task::spawn_blocking(move || bin_state(&a))
        .await
        .unwrap_or_else(|_| json!({}));
    json_reply(state)
}

/// "Papierkorb leeren": everything in `_fertig` and `_ersetzt` goes now.
pub async fn empty_bins(app: Arc<App>, req: Req, _: Params) -> Reply {
    let a = app.clone();
    let out = tokio::task::spawn_blocking(move || {
        let mut out = crate::trash::Swept::default();
        for bin in [a.pipeline.done_bin(), a.pipeline.replaced_bin()] {
            let x = crate::trash::empty(&bin);
            out.removed += x.removed;
            out.freed += x.freed;
        }
        out
    })
    .await
    .unwrap_or_default();
    let size = crate::text::human_size(out.freed);
    app.audit(
        &req.user_name(),
        &req.ip,
        "bin_emptied",
        &format!("{} · {size}", out.removed),
    );
    text::info(
        "Papierkorb",
        &t(
            "Papierkorb geleert: {n} Einträge, {size} frei",
            &[("n", &out.removed.to_string()), ("size", &size)],
        ),
    );
    json_reply(json!({"removed": out.removed, "freed": out.freed, "size": size}))
}

/// "Erste Schritte" for admins: which steps of the setup are done. The page names, explains and links each step;
/// the optional one (family) never keeps the list open.
pub async fn setup_steps(app: Arc<App>, req: Req, _: Params) -> Reply {
    let folders = [&app.cfg.inbox, &app.cfg.library]
        .iter()
        .all(|p| p.is_dir() && writable(p));
    let configured = |c: &Value| !c["url"].as_str().unwrap_or("").is_empty() && c["token_set"] == true;
    let media = configured(&app.abs.public_config()) || configured(&app.plex.public_config());
    let books = app.library.stats()["books"].as_u64().unwrap_or(0);
    let users = app.accounts.list(&app.db);
    let totp = users
        .iter()
        .any(|u| u["id"].as_i64() == Some(req.user_id()) && u["totp"] == true);
    let family = users.len() > 1 || !crate::invites::list(&app.db).is_empty();
    let hidden = super::api::prefs(&app, req.user_id())
        .get("setup_hidden")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let steps = [
        ("folders", folders, false),
        ("media", media, false),
        ("first_book", books > 0, false),
        ("totp", totp, false),
        ("family", family, true),
    ];
    let open = steps.iter().filter(|(_, done, optional)| !done && !optional).count();
    json_reply(json!({
        "steps": steps.iter().map(|(id, done, optional)| json!({"id": id, "done": done, "optional": optional})).collect::<Vec<_>>(),
        "open": open, "books": books, "hidden": hidden,
    }))
}

pub async fn diagnostics(app: Arc<App>, req: Req, _: Params) -> Reply {
    let mut checks: Vec<Value> = Vec::new();
    let mut add = |group: &str, status: &str, title: String, detail: String, hint: String, id: &str| {
        checks.push(check(group, status, title, detail, hint, id))
    };
    let conn = &req.conn;
    let peer = conn["peer"].as_str().unwrap_or("").to_string();
    let none = String::new;

    // -- connection & proxy (this very request) --
    add(
        "connection",
        "info",
        t("Hörwerk sieht dich als {ip}", &[("ip", &req.ip)]),
        if peer != req.ip {
            t("Über {peer}", &[("peer", &peer)])
        } else {
            none()
        },
        none(),
        "ip",
    );
    if conn["proxied"] == true {
        if conn["trusted"] == true {
            let xff = conn["forwarded_for"].as_str().filter(|x| !x.is_empty()).unwrap_or("–");
            add(
                "connection",
                "ok",
                t("Reverse-Proxy {peer} ist vertrauenswürdig", &[("peer", &peer)]),
                t("X-Forwarded-For: {xff}", &[("xff", xff)]),
                none(),
                "proxy",
            );
        } else {
            add(
                "connection",
                "error",
                t(
                    "Reverse-Proxy {peer} steht nicht in TRUSTED_PROXIES",
                    &[("peer", &peer)],
                ),
                t(
                    "Alle Besucher erscheinen mit der Adresse des Proxys (Anmelde-Sperre, CrowdSec).",
                    &[],
                ),
                format!("TRUSTED_PROXIES={peer}"),
                "proxy",
            );
        }
    } else if !app.cfg.trusted_proxies.is_empty() {
        let nets: Vec<String> = app
            .cfg
            .trusted_proxies
            .iter()
            .map(|n| format!("{}/{}", n.addr, n.prefix))
            .collect();
        add(
            "connection",
            "ok",
            t("Direkt verbunden (ohne Proxy)", &[]),
            t("Vertrauenswürdige Proxys: {nets}", &[("nets", &nets.join(", "))]),
            none(),
            "proxy",
        );
    } else {
        add(
            "connection",
            "info",
            t("Direkt verbunden, kein Reverse-Proxy eingerichtet", &[]),
            t(
                "Für den Zugriff aus dem Internet: Reverse-Proxy mit HTTPS davor und TRUSTED_PROXIES setzen.",
                &[],
            ),
            none(),
            "proxy",
        );
    }
    let mut untrusted: Vec<(String, (f64, f64))> = app
        .untrusted_proxies
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .map(|(k, v)| (k.clone(), *v))
        .collect();
    untrusted.sort_by(|a, b| a.0.cmp(&b.0));
    for (p, (seen, _)) in untrusted.into_iter().filter(|(p, _)| *p != peer) {
        add(
            "connection",
            "warn",
            t(
                "{peer} schickte X-Forwarded-For, ist aber nicht vertrauenswürdig",
                &[("peer", &p)],
            ),
            t(
                "Zuletzt {ago}. Wenn das dein Proxy ist (z. B. Newt nach einem Neustart mit neuer IP): eintragen.",
                &[("ago", &when(seen))],
            ),
            format!("TRUSTED_PROXIES={p}"),
            &format!("untrusted-{p}"),
        );
    }
    if conn["proxied"] == true {
        if conn["trusted"] != true {
            // an untrusted proxy's X-Forwarded-Proto is ignored by design, so "kein HTTPS" would only repeat the error above
            add(
                "connection",
                "info",
                t("HTTPS wird geprüft, sobald der Proxy vertrauenswürdig ist", &[]),
                t(
                    "Hörwerk liest „X-Forwarded-Proto“ nur von Proxys in TRUSTED_PROXIES.",
                    &[],
                ),
                none(),
                "https",
            );
        } else if req.https {
            add(
                "connection",
                "ok",
                t("HTTPS erkannt – das Anmelde-Cookie ist nur über HTTPS gültig", &[]),
                none(),
                none(),
                "https",
            );
        } else {
            add(
                "connection",
                "warn",
                t("Der Proxy meldet kein HTTPS", &[]),
                t(
                    "Ohne „X-Forwarded-Proto: https“ vom vertrauenswürdigen Proxy wird das Anmelde-Cookie ohne „Secure“ gesetzt.",
                    &[],
                ),
                "COOKIE_SECURE=true".into(),
                "https",
            );
        }
    }
    let pub_url = app
        .settings()
        .get("public_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !pub_url.is_empty() {
        let host = app.public_host();
        let local = match host.parse::<IpAddr>() {
            Ok(IpAddr::V4(v4)) => v4.is_private() || v4.is_loopback() || v4.is_link_local() || v4.is_unspecified(),
            Ok(IpAddr::V6(v6)) => {
                v6.is_loopback() || (v6.segments()[0] & 0xfe00) == 0xfc00 || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
            Err(_) => host == "localhost" || host == "tower" || !host.contains('.'),
        };
        let plain = pub_url.starts_with("http:");
        let detail = if local {
            t(
                "Das ist keine Adresse aus dem Internet – Einladungslinks funktionieren so nur zu Hause.",
                &[],
            )
        } else if plain {
            t("Ohne HTTPS gehen Passwörter unverschlüsselt durchs Netz.", &[])
        } else {
            t("Einladungslinks zeigen hierher.", &[])
        };
        add(
            "connection",
            if local || plain { "warn" } else { "ok" },
            t("Öffentliche Adresse: {url}", &[("url", &pub_url)]),
            detail,
            none(),
            "public_url",
        );
    } else {
        add(
            "connection",
            "warn",
            t(
                "Keine öffentliche Adresse eingetragen – Einladungslinks gehen erst danach",
                &[],
            ),
            t("Einstellungen → Allgemein.", &[]),
            "https://hoerwerk.example.de".into(),
            "public_url",
        );
    }
    let host = super::hosts::host_name(conn["host"].as_str().unwrap_or(""));
    if app.cfg.allowed_hosts.contains("*") {
        add(
            "connection",
            "warn",
            t("ALLOWED_HOSTS=* – Hörwerk antwortet unter jedem Namen", &[]),
            t(
                "Kein Schutz gegen DNS-Rebinding. Besser die eigenen Namen eintragen.",
                &[],
            ),
            format!("ALLOWED_HOSTS={host}"),
            "hosts",
        );
    } else if !app.cfg.allowed_hosts.is_empty() {
        let mut names: Vec<&String> = app.cfg.allowed_hosts.iter().collect();
        names.sort();
        let list = names.iter().map(|x| x.as_str()).collect::<Vec<_>>().join(", ");
        add(
            "connection",
            "ok",
            t("Erlaubte Namen: {hosts}", &[("hosts", &list)]),
            t("Aufgerufen als {host}", &[("host", &host)]),
            none(),
            "hosts",
        );
    } else {
        add(
            "connection",
            "ok",
            t(
                "Hörwerk antwortet unter IP-Adressen, Namen aus dem Heimnetz und der öffentlichen Adresse",
                &[],
            ),
            t("Schutz gegen DNS-Rebinding. Weitere Namen: ALLOWED_HOSTS.", &[]),
            none(),
            "hosts",
        );
    }
    let mut refused: Vec<(String, f64)> = app
        .refused_hosts
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .map(|(k, v)| (k.clone(), v.0))
        .collect();
    refused.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    for (name, seen) in refused.into_iter().take(5) {
        add(
            "connection",
            "warn",
            t("Aufruf als „{host}“ abgelehnt", &[("host", &name)]),
            t(
                "Zuletzt {ago}. Wenn das deine Adresse ist: als öffentliche Adresse eintragen oder ALLOWED_HOSTS setzen.",
                &[("ago", &when(seen))],
            ),
            format!("ALLOWED_HOSTS={name}"),
            &format!("refused-{name}"),
        );
    }
    if !app.library_ready.load(Ordering::SeqCst) {
        let err = app.library_error.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let (status, title, detail) = if err.is_empty() {
            (
                "warn",
                t("Bibliothek wird eingelesen – Hörbücher werden danach verarbeitet", &[]),
                t(
                    "Erst wenn Hörwerk die Bibliothek kennt, prüft es neue Hörbücher auf Doppelte.",
                    &[],
                ),
            )
        } else {
            (
                "error",
                t("Bibliothek nicht lesbar – es wird nichts verarbeitet", &[]),
                err,
            )
        };
        add("connection", status, title, detail, none(), "library-ready");
    }
    let backup_error = app.db_backup.lock().unwrap_or_else(|p| p.into_inner()).1.clone();
    if !backup_error.is_empty() {
        add(
            "storage",
            "error",
            t("Tägliche Datenbank-Sicherung fehlgeschlagen", &[]),
            t("{error} – neuer Versuch jede Stunde.", &[("error", &backup_error)]),
            none(),
            "db-backup",
        );
    }

    // -- security --
    let users = app.accounts.list(&app.db);
    let no_totp: Vec<&str> = users
        .iter()
        .filter(|u| u["role"] == "admin" && u["totp"] != true && u["disabled"] != true)
        .filter_map(|u| u["name"].as_str())
        .collect();
    if !no_totp.is_empty() {
        add(
            "security",
            "warn",
            t("Admins ohne Zweitfaktor: {names}", &[("names", &no_totp.join(", "))]),
            t(
                "Unter Konto → Zweitfaktor einrichten; danach unter Anmeldung & Sicherheit „Admins brauchen einen Zweitfaktor“ einschalten.",
                &[],
            ),
            none(),
            "totp",
        );
    } else {
        add(
            "security",
            "ok",
            t("Alle Admins haben einen Zweitfaktor", &[]),
            none(),
            none(),
            "totp",
        );
    }
    if !app.setting_bool("admin_totp_required") {
        add(
            "security",
            "info",
            t("Zweitfaktor für Admins ist nicht Pflicht", &[]),
            none(),
            none(),
            "totp_required",
        );
    }
    let logs = app.cfg.config_dir.join("logs");
    let log = logs.join("auth.log").display().to_string();
    if logs.is_dir() && writable(&logs) {
        add(
            "security",
            "ok",
            t("Anmelde-Protokoll für CrowdSec: {path}", &[("path", &log)]),
            none(),
            none(),
            "authlog",
        );
    } else {
        add(
            "security",
            "error",
            t("Anmelde-Protokoll nicht schreibbar: {path}", &[("path", &log)]),
            none(),
            none(),
            "authlog",
        );
    }
    let blocked = app.accounts.blocked_count();
    let title = match blocked {
        0 => t("Keine Adresse wegen Fehlversuchen gesperrt", &[]),
        1 => t("1 Adresse gerade wegen Fehlversuchen gesperrt", &[]),
        n => t(
            "{n} Adressen gerade wegen Fehlversuchen gesperrt",
            &[("n", &n.to_string())],
        ),
    };
    add(
        "security",
        if blocked > 0 { "warn" } else { "ok" },
        title,
        none(),
        none(),
        "blocked",
    );

    // -- storage --
    for (name, path) in [
        (t("Eingang", &[]), app.cfg.inbox.clone()),
        (t("Bibliothek", &[]), app.cfg.library.clone()),
        (t("Konfiguration", &[]), app.cfg.config_dir.clone()),
    ] {
        checks.push(dir_check(&name, &path));
    }
    let a = app.clone();
    let bin = tokio::task::spawn_blocking(move || bin_state(&a))
        .await
        .unwrap_or_else(|_| json!({}));
    let (bin_bytes, days) = (bin["bytes"].as_u64().unwrap_or(0), bin["days"].as_i64().unwrap_or(0));
    let size = bin["size"].as_str().unwrap_or("").to_string();
    let nas: Vec<&str> = bin["nas"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if !nas.is_empty() {
        checks.push(check(
            "storage",
            "ok",
            t(
                "Alte Dateien kommen in den Papierkorb des NAS: {path}",
                &[("path", &nas.join(", "))],
            ),
            t(
                "Das NAS leert ihn nach seinen eigenen Regeln – kein zweiter Papierkorb, keine doppelten Daten.",
                &[],
            ),
            String::new(),
            "nas-bin",
        ));
    }
    // with the NAS's bin in use, ours only shows when something is still in it
    if nas.is_empty() || bin_bytes > 0 {
        checks.push(check(
            "storage",
            if days == 0 && bin_bytes >= 20_000_000_000 {
                "warn"
            } else {
                "info"
            },
            if bin_bytes == 0 {
                t("Papierkorb (_fertig, _ersetzt) ist leer", &[])
            } else {
                t("Papierkorb (_fertig, _ersetzt): {size}", &[("size", &size)])
            },
            if days > 0 {
                t(
                    "Was dort liegt, wird nach {days} Tagen gelöscht.",
                    &[("days", &days.to_string())],
                )
            } else {
                t(
                    "Wird nie geleert – unter Eingang & Bibliothek lässt sich eine Frist einstellen.",
                    &[],
                )
            },
            String::new(),
            "bin",
        ));
    }
    let mut add = |group: &str, status: &str, title: String, detail: String, hint: String, id: &str| {
        checks.push(check(group, status, title, detail, hint, id))
    };

    // -- services (the page tests the connected ones itself, one by one) --
    let src = app.usenet.public_config();
    let (abs_cfg, plex_cfg, ntfy) = (
        app.abs.public_config(),
        app.plex.public_config(),
        app.notifier.public_config(),
    );
    if src["on"] != true {
        add(
            "services",
            "info",
            t("Downloads über Indexer und SABnzbd sind ausgeschaltet", &[]),
            none(),
            none(),
            "indexers",
        );
    } else if src["indexers"].as_array().is_none_or(|a| a.is_empty()) {
        add(
            "services",
            "info",
            t(
                "Kein Indexer eingerichtet – Anfragen werden nicht automatisch besorgt",
                &[],
            ),
            none(),
            none(),
            "indexers",
        );
    }
    if src["on"] == true && src["sab"]["apikey_set"] != true {
        add(
            "services",
            "info",
            t("SABnzbd nicht eingerichtet", &[]),
            none(),
            none(),
            "sab",
        );
    }
    if ntfy["telegram_configured"] == true {
        let (status, title) = match ntfy["telegram_error"].as_str() {
            Some(e) => ("error", e.to_string()),
            None => ("ok", t("Telegram eingerichtet", &[])),
        };
        add("services", status, title, none(), none(), "telegram");
    }
    if ntfy["configured"] == true {
        match ntfy["last_error"].as_str() {
            Some(e) => add("services", "error", e.to_string(), none(), none(), "ntfy"),
            None => add(
                "services",
                "ok",
                t(
                    "ntfy eingerichtet ({topic})",
                    &[("topic", ntfy["topic"].as_str().unwrap_or(""))],
                ),
                none(),
                none(),
                "ntfy",
            ),
        }
    } else if ntfy["telegram_configured"] != true {
        add(
            "services",
            "info",
            t(
                "Keine Benachrichtigungen aufs Handy – weder ntfy noch Telegram ist eingerichtet",
                &[],
            ),
            none(),
            none(),
            "ntfy",
        );
    }
    let region = app
        .settings()
        .get("ab_region")
        .and_then(Value::as_str)
        .unwrap_or("de")
        .to_string();
    let (shop, ff, sb) = tokio::task::spawn_blocking(move || {
        let url = format!(
            "{}/1.0/catalog/categories?root=Genres",
            crate::audible::api_host(&region)
        );
        (
            crate::audible::get_json(&url).map(|_| ()),
            media::ffmpeg_version(),
            media::sandbox_status(),
        )
    })
    .await
    .unwrap_or_else(|_| {
        (
            Err(crate::audible::AudibleError("intern".into())),
            String::new(),
            json!({}),
        )
    });
    match shop {
        Ok(()) => add(
            "services",
            "ok",
            t("Audible-Shop erreichbar", &[]),
            none(),
            none(),
            "audible",
        ),
        Err(e) => add(
            "services",
            "error",
            t("Audible-Shop nicht erreichbar: {error}", &[("error", &e.0)]),
            t(
                "Ohne Audible keine Erkennung, Tags und Vorschläge – Internetzugang des Containers prüfen.",
                &[],
            ),
            none(),
            "audible",
        ),
    }

    // -- system --
    add(
        "system",
        "ok",
        t(
            "Hörwerk {version}, läuft seit {since}",
            &[
                (
                    "version",
                    &match settings::commit() {
                        Some(c) => format!("{} ({c})", settings::version()),
                        None => settings::version(),
                    },
                ),
                ("since", &when(app.started)),
            ],
        ),
        none(),
        none(),
        "version",
    );
    add(
        "system",
        if ff == t("nicht gefunden", &[]) { "error" } else { "ok" },
        t("ffmpeg {version}", &[("version", &ff)]),
        none(),
        none(),
        "ffmpeg",
    );
    if sb["active"] == true {
        add(
            "system",
            "ok",
            t(
                "ffmpeg abgeschottet (Landlock ABI {abi})",
                &[("abi", &sb["landlock_abi"].to_string())],
            ),
            none(),
            none(),
            "sandbox",
        );
    } else if sb["mode"] == "off" {
        add(
            "system",
            "warn",
            t("ffmpeg ohne Abschottung", &[]),
            t("Ausgeschaltet mit FFMPEG_SANDBOX=off.", &[]),
            none(),
            "sandbox",
        );
    } else {
        add(
            "system",
            "warn",
            t("ffmpeg ohne Abschottung", &[]),
            t("Landlock ist nicht verfügbar. Kein Fehler, aber weniger Schutz.", &[]),
            none(),
            "sandbox",
        );
    }
    let q = app.engine.stats();
    let n = |a: &str, b: &str| q[a][b].to_string();
    add(
        "system",
        "info",
        t(
            "Warteschlangen: Umwandeln {e} aktiv / {ew} wartend, Erkennen & Ablegen {i} / {iw}",
            &[
                ("e", &n("encode", "running")),
                ("ew", &n("encode", "waiting")),
                ("i", &n("io", "running")),
                ("iw", &n("io", "waiting")),
            ],
        ),
        none(),
        none(),
        "queues",
    );
    let indexers: Vec<Value> = src["indexers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| src["on"] == true && i["enabled"] != false && i["apikey_set"] == true)
        .map(|i| json!({"id": i["id"], "name": if i["name"].as_str().is_some_and(|n| !n.is_empty()) { i["name"].clone() } else { i["url"].clone() }}))
        .collect();
    let ntfy_cfg = app
        .db
        .get("ntfy")
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    explain(&mut checks, &sb, app.accounts.blocked_count());
    json_reply(json!({
        "checks": checks, "server_time": now(), "app_url": app.notifier.link_base(&ntfy_cfg), "version": settings::version(),
        "services": {"indexers": indexers, "sab": src["on"] == true && src["sab"]["apikey_set"] == true && src["sab"]["url"].as_str().is_some_and(|u| !u.is_empty()),
                     "abs": !abs_cfg["url"].as_str().unwrap_or("").is_empty() && abs_cfg["token_set"] == true,
                     "plex": !plex_cfg["url"].as_str().unwrap_or("").is_empty() && plex_cfg["token_set"] == true},
    }))
}
