# Hörwerk

**Vom CD-Rip zum fertigen Hörbuch in Audiobookshelf oder Plex – in einem Durchgang, mit sauberen Metadaten und zuverlässiger Verarbeitung deutscher Umlaute.**

[![Build](https://github.com/Larosen/hoerwerk/actions/workflows/docker.yml/badge.svg)](https://github.com/Larosen/hoerwerk/actions/workflows/docker.yml)
[![Release](https://img.shields.io/github/v/release/Larosen/hoerwerk)](CHANGELOG.md)
[![Lizenz: PolyForm Noncommercial](https://img.shields.io/badge/Lizenz-PolyForm%20Noncommercial-blue)](LICENSE)

[English](README.md) · **Deutsch**

![Der Rundgang: ein CD-Rip wird zu einer M4B, die Bibliothek, eine Anfrage kommt an, Vorschläge mit Details](docs/screenshots/de/demo.webp)

## Warum Hörwerk?

CD-Rips in `CD1`/`CD2`-Ordnern, MP3s namens `Track 01`, falsche Cover und fehlende Sprecher: Mit mehreren Werkzeugen
kostete ein Hörbuch einen Abend, und an Umlauten scheiterte oft etwas. Hörwerk erledigt das alles automatisch – für
alle, die ihre Hörbücher auf einem NAS oder Server haben.

## Was es kann

- **Eingang → Bibliothek.** Ordner ablegen (MP3, M4A, FLAC, `CD1`/`CD2` …) und **eine M4B mit Kapiteln** bekommen,
  abgelegt als `Autor/Serie/03 - Titel`, mit Cover, Sprecher, Serie und Beschreibung.
- **Deutsche Titel, zuverlässig gefunden.** Umlaute und Sonderzeichen in jeder Schreibweise (`ä`, `ae`, `a`); auch ISBNs.
- **Anfragen für die Familie.** Familienkonten suchen und fragen an, du gibst frei, Hörwerk besorgt das Hörbuch und
  zeigt den Fortschritt. Einem Autor oder Sprecher **folgen**, und jedes neue Hörbuch kommt von selbst.
- **Eine Suche, die Hörbücher versteht.** Jedes Release wird vor dem Laden geprüft: richtiges Hörbuch, Sprache,
  ungekürzt und die *richtige Aufnahme*. LibriVox (gemeinfrei) ist eingebaut.
- **Eine Bibliothek, die sich selbst aufräumt.** Nicht verknüpfte Hörbücher werden im Hintergrund zugeordnet, Doppelte und
  schlechte Kapitelnamen gefunden, bessere Releases ersetzen alte Fassungen erst nach einer Prüfung. In Audiobookshelf
  bleiben keine verwaisten Einträge.
- **Empfehlungen.** *Entdecken* lernt aus dem Hörverlauf jedes Nutzers in Audiobookshelf oder Plex, dazu Kritikertipps.
- **Hell, Dunkel und OLED, auch als App** auf dem Home-Bildschirm von iPhone und iPad ([Anleitung](docs/iphone-app.md)).
- **Klein und abgesichert.** Ein Rust-Programm, eigenes schlankes ffmpeg in einer Sandbox, Zweitfaktor, signierte Images.

| Anfragen mit Fortschritt | Entdecken |
|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/de/requests-dark.png"><img src="docs/screenshots/de/requests.png" alt="Anfragen"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/de/discover-dark.png"><img src="docs/screenshots/de/discover.png" alt="Entdecken"></picture> |

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/de/library-dark.png"><img src="docs/screenshots/de/library.png" alt="Die Bibliothek mit den Aufräum-Kacheln"></picture>

<p align="center"><img src="docs/screenshots/de/phone-requests.png" width="260" alt="Anfragen auf dem Handy"> &nbsp; <img src="docs/screenshots/de/phone-discover.png" width="260" alt="Entdecken auf dem Handy im OLED-Schema"></p>

## Schnellstart

**Unraid:** *Docker → Add Container*, als Template
`https://raw.githubusercontent.com/Larosen/hoerwerk/main/unraid/hoerwerk.xml`, Eingang und Bibliothek eintragen,
`http://<unraid-ip>:8080` öffnen und das Admin-Konto anlegen.

**docker compose:**

```bash
curl -O https://raw.githubusercontent.com/Larosen/hoerwerk/main/docker-compose.yml
# die beiden Ordnerpfade und PUID/PGID (siehe `id`) eintragen, dann:
docker compose up -d
```

Image: `ghcr.io/larosen/hoerwerk:latest` (oder eine feste Version wie `:1.0.19`) – amd64 und arm64, jede Woche für
Sicherheitsupdates neu gebaut, mit cosign signiert.

## Was es nicht ist

- **Kein Player.** Hörwerk füllt die Bibliothek; gehört wird mit Audiobookshelf, Plex oder jeder App, die M4B spielt.
- **Keine Quelle für Hörbücher.** Es arbeitet mit *deinen* Dateien, *deinem* SABnzbd und *deinen* Indexern. Die einzige
  eingebaute Quelle ist LibriVox. Es entfernt keinen Kopierschutz.
- **Auf amd64-Hardware erprobt.** arm64 (Raspberry Pi, NAS mit Apple-Chip) nutzt dasselbe Tag und wird in der CI geprüft.

## Dokumentation

| | |
|---|---|
| [Hörbücher](docs/guide.md) | Eingang, Hochladen, Zuordnung, Doppelte, Kapitel, Fassungen, Audiobookshelf und Plex |
| [Downloads, Entdecken, Anfragen](docs/downloads.md) | SABnzbd und Indexer, LibriVox, Vorschläge, Anfragen der Familie |
| [Konfiguration](docs/configuration.md) | Konten, Zugriff von außen, Benachrichtigungen, Variablen, Backup |
| [Hörwerk als App](docs/iphone-app.md) | auf den Home-Bildschirm von iPhone und iPad legen, Schritt für Schritt |
| [Sicherheit](SECURITY.md) | wovor Hörwerk schützt und wie das getestet wird |
| [Changelog](CHANGELOG.md) · [Roadmap](docs/ROADMAP.md) · [Entwicklung](docs/development.md) | |

> Hörwerk verwaltet Audiodateien, die du nutzen darfst – eigene Käufe, eigene Aufnahmen oder gemeinfreie Werke.
> Es enthält keine Medien und steht in keiner Verbindung zu Audible, Amazon, Apple, LibriVox oder anderen genannten
> Diensten. Die Hörbücher in den Screenshots sind gemeinfreie Klassiker, ihre Cover nutzen gemeinfreie Kunstwerke ([Nachweise](docs/screenshots/CREDITS.md)).

## Entstehung

Entwickelt mit Unterstützung von Claude Opus 5.5 und Claude Fable 5.2.

## Mitmachen

Fehler, Ideen und gute Quellen für Empfehlungen: bitte ein [Issue](https://github.com/Larosen/hoerwerk/issues) eröffnen.

## Lizenz

[PolyForm Noncommercial License 1.0.0](LICENSE): kostenlos für nichtkommerzielle Nutzung – eigene Bibliothek, Familie,
Hobbyprojekt, Forschung oder Gemeinnütziges; Weitergeben und Ändern zu denselben Bedingungen. Für kommerzielle Nutzung
bitte ein Issue eröffnen. Hörwerk ist *source-available*, kein Open Source im Sinne der OSI.

Das Image enthält FFmpeg ohne GPL-Teile ([LGPL 2.1](https://www.ffmpeg.org/legal.html), [Bauskript](docker/build-ffmpeg.sh));
die Lizenzen aller Rust-Bibliotheken stehen in [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md).

Inspiriert von [auto-m4b](https://github.com/seanap/auto-m4b) und [beets-audible](https://github.com/Neurrone/beets-audible);
Kapiteldaten über [Audnexus](https://github.com/laxamentumtech/audnexus).
