# Hörwerk

**Endlich Ordnung bei deinen Hörbüchern.** Du legst einen Ordner mit MP3s oder einen CD-Rip hinein und bekommst ein
fertiges Hörbuch zurück: mit Kapiteln, Cover, Sprecher und Serie, bereit in Audiobookshelf oder Plex, und jedes
Hörbuch an seinem Platz.

[![Build](https://github.com/Larosen/hoerwerk/actions/workflows/docker.yml/badge.svg)](https://github.com/Larosen/hoerwerk/actions/workflows/docker.yml)
[![Release](https://img.shields.io/github/v/release/Larosen/hoerwerk)](CHANGELOG.md)
[![Lizenz: PolyForm Noncommercial](https://img.shields.io/badge/Lizenz-PolyForm%20Noncommercial-blue)](LICENSE)

[English](README.md) · **Deutsch**

![Der Rundgang: ein CD-Rip wird zu einer M4B, die Bibliothek, eine Anfrage kommt an, Vorschläge mit Details](docs/screenshots/de/tour.gif)

## Gemacht für zu Hause

In vielen Haushalten steht ein Server oder NAS mit Hörbüchern darauf. Oft herrscht dort Chaos: `CD1`- und
`CD2`-Ordner, Dateien namens `Track 01`, ein falsches Cover, kein Sprecher, und Umlaute, an denen etwas scheitert. Ein
einziges Hörbuch von Hand aufzuräumen kann einen ganzen Abend kosten.

Hörwerk nimmt dir diese Arbeit ab. Du richtest es einmal ein, und ab dann legst du Hörbücher hinein und sie kommen
ordentlich wieder heraus. Ein Terminal brauchst du dafür nie. Eine Liste auf der Startseite zeigt, was noch fehlt, und
jeder Schritt ist einen Fingertipp entfernt.

## Was du bekommst

- **Ablegen, fertig.** Eine M4B pro Hörbuch, mit Kapiteln, abgelegt als `Autor/Serie/03 - Titel`. Cover, Sprecher,
  Serie und Beschreibung sind dabei. MP3, M4A, FLAC und CD-Rips funktionieren.
- **Player, die deine Hörbücher kennen.** Audiobookshelf und Plex bekommen saubere Tags und eine `metadata.json`.
  Serien stehen in der richtigen Reihenfolge, Sprecher sind genannt, Cover sind scharf. So zeigen die Apps deine
  Bibliothek wie ein Shop.
- **Deutsche Titel, zuverlässig gefunden.** `ä`, `ae` oder `a`, mit oder ohne ISBN: Hörwerk findet das richtige Buch.
- **Die Familie macht mit.** Alle bekommen ein eigenes Konto zum Stöbern und Anfragen. Du gibst eine Anfrage frei,
  Hörwerk besorgt das Hörbuch, und alle sehen den Fortschritt. Du kannst einem Autor oder Sprecher folgen, dann kommen
  neue Hörbücher von selbst.
- **Tipps, die passen.** *Entdecken* lernt aus dem, was jede Person hört, und ergänzt Empfehlungen aus der Kritik.
- **Nichts geht verloren.** Originale und ersetzte Fassungen kommen erst in einen Papierkorb. Hat dein NAS einen
  eigenen (Synology, QNAP, Unraid, TrueNAS), benutzt Hörwerk diesen. So zahlst du den Speicherplatz nie doppelt.
- **Angenehm für die Augen.** Hell, dunkel und echtes Schwarz für OLED-Displays, auf Wunsch automatisch nach Tageszeit.
  Hörwerk läuft auch als App auf dem Home-Bildschirm von iPhone und iPad ([Anleitung](docs/iphone-app.md)).
- **Privat und sicher.** Alles läuft auf deiner eigenen Hardware: keine Cloud, kein Konto bei uns, kein Tracking. Die
  Anmeldung hat einen Zweitfaktor oder läuft über dein eigenes Authelia, Authentik, Keycloak oder Pocket ID
  ([Anleitung](docs/configuration.md#sign-in-through-a-provider-openid-connect)), und ffmpeg läuft in einer eigenen Sandbox. Passwörter sind mit einem Verfahren gespeichert, das
  auch gegen künftige Quantencomputer als sicher gilt ([Details](SECURITY.md#quantum-computers)).

| Anfragen mit Fortschritt | Entdecken |
|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/de/requests-dark.png"><img src="docs/screenshots/de/requests.png" alt="Anfragen"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/de/discover-dark.png"><img src="docs/screenshots/de/discover.png" alt="Entdecken"></picture> |

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/de/library-dark.png"><img src="docs/screenshots/de/library.png" alt="Die Bibliothek mit den Aufräum-Kacheln"></picture>

<p align="center"><img src="docs/screenshots/de/phone-requests.png" width="260" alt="Anfragen auf dem Handy"> &nbsp; <img src="docs/screenshots/de/phone-discover.png" width="260" alt="Entdecken auf dem Handy im OLED-Schema"></p>

## In fünf Minuten eingerichtet

Du brauchst zwei Ordner: einen **Eingang**, in dem neue Hörbücher ankommen, und deine **Bibliothek**, also den Ordner,
den Audiobookshelf oder Plex liest.

**Unraid:** *Docker → Add Container*, als Template
`https://raw.githubusercontent.com/Larosen/hoerwerk/main/unraid/hoerwerk.xml`, die beiden Ordner auswählen, starten.

**Synology, QNAP, TrueNAS oder jeder Rechner mit Docker:**

```bash
curl -O https://raw.githubusercontent.com/Larosen/hoerwerk/main/docker-compose.yml
# die beiden Ordner und PUID/PGID eintragen (der Befehl `id` zeigt sie), dann:
docker compose up -d
```

Danach `http://<adresse-deines-servers>:8080` öffnen und dein Konto anlegen. Die Karte *Erste Schritte* auf der
Startseite führt dich durch den Rest.

**Läuft auf:** NAS und Servern mit Intel/AMD- oder ARM-64-Bit-Prozessor: Unraid, Synology und QNAP mit Container-
Unterstützung, TrueNAS, Raspberry Pi 4 und 5 (64-Bit-System) sowie Windows oder Mac mit Docker Desktop. Image:
`ghcr.io/larosen/hoerwerk:latest` oder eine feste Version wie `:1.2.1`. Es wird jede Woche mit Sicherheitsupdates
neu gebaut und mit cosign signiert.

## Was es nicht ist

- **Kein Player.** Hörwerk füllt die Bibliothek. Gehört wird mit Audiobookshelf, Plex oder jeder App, die M4B spielt.
- **Keine Quelle für Hörbücher.** Es arbeitet mit *deinen* Dateien, *deinem* SABnzbd und *deinen* Indexern. Die einzige
  eingebaute Quelle ist LibriVox, und die ist gemeinfrei. Es entfernt keinen Kopierschutz.

## Dokumentation

| | |
|---|---|
| [Hörbücher](docs/guide.md) | Eingang, Hochladen, Zuordnung, Doppelte, Kapitel, Fassungen, Audiobookshelf und Plex |
| [Downloads, Entdecken, Anfragen](docs/downloads.md) | SABnzbd und Indexer, LibriVox, Vorschläge, Anfragen der Familie |
| [Konfiguration](docs/configuration.md) | Konten, Zugriff von außen, Benachrichtigungen, Papierkorb, Variablen, Backup |
| [Hörwerk als App](docs/iphone-app.md) | auf den Home-Bildschirm von iPhone und iPad legen, Schritt für Schritt |
| [Sicherheit](SECURITY.md) | wovor Hörwerk schützt und wie das getestet wird |
| [Changelog](CHANGELOG.md) · [Roadmap](docs/ROADMAP.md) · [Entwicklung](docs/development.md) | |

> Hörwerk verwaltet Audiodateien, die du nutzen darfst – eigene Käufe, eigene Aufnahmen oder gemeinfreie Werke.
> Es enthält keine Medien und steht in keiner Verbindung zu Audible, Amazon, Apple, LibriVox oder anderen genannten
> Diensten. Die Hörbücher in den Screenshots sind gemeinfreie Klassiker, ihre Cover nutzen gemeinfreie Kunstwerke ([Nachweise](docs/screenshots/CREDITS.md)).

## Für Menschen, nicht für Maschinen

Hörwerk ist für Privathaushalte gemacht, für Menschen, die ihre Hörbücher lieben und dafür keine Technik-Profis werden
wollen. Jede Entscheidung darin misst sich an einer Frage: Würde jemand, der noch nie ein Terminal gesehen hat,
verstehen, was passiert, und Hörwerk seine Hörbücher anvertrauen?

Der Autor erlaubt nicht, diesen Code, seine Texte oder sein Design zum Training von KI-Modellen zu verwenden oder
wesentliche Teile davon von KI-Systemen für andere Produkte nachbauen zu lassen. Zu Hause nutzen, daraus lernen und
mitmachen ist ausdrücklich willkommen.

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
