# Hörwerk

**Endlich Ordnung bei deinen Hörbüchern.** Du legst einen CD-Rip oder einen Ordner mit MP3s hinein und bekommst ein
fertiges Hörbuch zurück: mit Kapiteln, Cover, Sprecher und Serie, bereit für Audiobookshelf oder Plex.

[![Build](https://github.com/Larosen/hoerwerk/actions/workflows/docker.yml/badge.svg)](https://github.com/Larosen/hoerwerk/actions/workflows/docker.yml)
[![Release](https://img.shields.io/github/v/release/Larosen/hoerwerk)](CHANGELOG.md)
[![Lizenz: PolyForm Noncommercial](https://img.shields.io/badge/Lizenz-PolyForm%20Noncommercial-blue)](LICENSE)

[English](README.md) · **Deutsch**

![Der Rundgang: ein CD-Rip wird zu einer M4B, die Bibliothek, eine Anfrage kommt an, Vorschläge mit Details](docs/screenshots/de/tour.gif)

## Was es macht

- **Ablegen, fertig.** Aus MP3, M4A, FLAC oder einer Box mit zehn CDs wird eine M4B pro Hörbuch, abgelegt als
  `Autor/Serie/03 - Titel`.
- **Räumt deine Bibliothek auf.** Hörwerk zeigt, was nicht stimmt – Kapitel namens „Track 01“, fehlende Angaben, falsche
  Zuordnungen, Doppelte, schlecht benannte Ordner –, und behebt selbst, was zweifelsfrei ist.
- **Verliert nichts.** Originale und ersetzte Fassungen kommen erst in einen Papierkorb, wenn vorhanden in den deines NAS.
- **Holt die Familie dazu.** Alle haben ein Konto, wünschen sich Hörbücher, folgen Autoren und bekommen eine Nachricht
  (ntfy oder Telegram), wenn ein Hörbuch da ist.
- **Schlägt Passendes vor.** *Entdecken* lernt aus dem, was jede Person hört, und ergänzt Tipps aus der Kritik.
- **Bleibt zu Hause.** Deine Hardware, keine Cloud, kein Tracking. Läuft auch als [App auf dem iPhone](docs/iphone-app.md).

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/de/library-dark.png"><img src="docs/screenshots/de/library.png" alt="Die Bibliothek mit den Aufräum-Kacheln"></picture>

| Wünsche der Familie | Entdecken |
|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/de/requests-dark.png"><img src="docs/screenshots/de/requests.png" alt="Anfragen"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/de/discover-dark.png"><img src="docs/screenshots/de/discover.png" alt="Entdecken"></picture> |

<p align="center"><img src="docs/screenshots/de/phone-requests.png" width="260" alt="Anfragen auf dem Handy"> &nbsp; <img src="docs/screenshots/de/phone-discover.png" width="260" alt="Entdecken auf dem Handy im OLED-Schema"></p>

## In fünf Minuten eingerichtet

Du brauchst zwei Ordner: einen **Eingang** für neue Hörbücher und deine **Bibliothek**, also den Ordner, den
Audiobookshelf oder Plex liest.

**Unraid:** *Docker → Add Container*, als Template
`https://raw.githubusercontent.com/Larosen/hoerwerk/main/unraid/hoerwerk.xml`, die beiden Ordner auswählen, starten.

**Synology, QNAP, TrueNAS oder jeder Rechner mit Docker** (Intel/AMD oder ARM, 64 Bit):

```bash
curl -O https://raw.githubusercontent.com/Larosen/hoerwerk/main/docker-compose.yml
# die beiden Ordner und PUID/PGID eintragen (der Befehl `id` zeigt sie), dann:
docker compose up -d
```

`http://<adresse-deines-servers>:8080` öffnen und dein Konto anlegen. *Erste Schritte* auf der Startseite zeigt den Rest.

> **Fang mit einer Kopie einiger Hörbücher an.** Hörwerk verschiebt, benennt um und schreibt Dateien neu. Der Papierkorb
> hilft, ersetzt aber kein Backup.

## Gut zu wissen

- **Kein Player:** Gehört wird mit Audiobookshelf, Plex oder jeder App, die M4B spielt.
- **Keine Quelle für Hörbücher:** Hörwerk enthält keine und entfernt keinen Kopierschutz. Es arbeitet mit deinen CDs,
  Käufen ohne DRM, eigenen Aufnahmen und freien Lesungen von [LibriVox](https://librivox.org), die es selbst laden kann.
  Benutze es nur für Audio, das du nutzen darfst.
- **Versionen:** `ghcr.io/larosen/hoerwerk:latest` oder eine feste wie `:1.4.1`.

## Dokumentation (englisch)

[Hörbücher](docs/guide.md) · [Entdecken und Anfragen](docs/downloads.md) · [Konfiguration](docs/configuration.md) ·
[iPhone-App](docs/iphone-app.md) · [Sicherheit](SECURITY.md) · [Changelog](CHANGELOG.md) · [Roadmap](docs/ROADMAP.md) ·
[Entwicklung](docs/development.md)

Fragen, Fehler und Ideen: bitte ein [Issue](https://github.com/Larosen/hoerwerk/issues) eröffnen.

## Lizenz

[PolyForm Noncommercial 1.0.0](LICENSE) mit Zusatzbedingungen: kostenlos für nichtkommerzielle Nutzung. KI-Modelle damit
zu trainieren oder es von KI-Systemen für andere Produkte nachbauen zu lassen, ist nicht erlaubt. Für kommerzielle
Nutzung bitte ein Issue eröffnen. Hörwerk ist source-available, kein Open Source im Sinne der OSI. Das Image enthält
[FFmpeg](docker/build-ffmpeg.sh) ohne GPL-Teile (LGPL 2.1) und [diese Rust-Bibliotheken](THIRD-PARTY-LICENSES.md).

Entwickelt mit Unterstützung von Claude Opus 5.6 und Claude Fable 5.2. Inspiriert von
[auto-m4b](https://github.com/seanap/auto-m4b) und [beets-audible](https://github.com/Neurrone/beets-audible),
Kapiteldaten von [Audnexus](https://github.com/laxamentumtech/audnexus).

<sub>Hörwerk steht in keiner Verbindung zu den genannten Diensten und Produkten. Die Hörbücher in den Screenshots sind
gemeinfreie Klassiker mit gemeinfreien Kunstwerken ([Nachweise](docs/screenshots/CREDITS.md)).</sub>
