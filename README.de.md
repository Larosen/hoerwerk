# Hörwerk

**Endlich Ordnung bei deinen Hörbüchern.** Du legst einen CD-Rip oder einen Ordner mit MP3s hinein und bekommst ein
fertiges Hörbuch zurück: mit Kapiteln, Cover, Sprecher und Serie, bereit in Audiobookshelf oder Plex, und jedes
Hörbuch an seinem Platz.

[![Build](https://github.com/Larosen/hoerwerk/actions/workflows/docker.yml/badge.svg)](https://github.com/Larosen/hoerwerk/actions/workflows/docker.yml)
[![Release](https://img.shields.io/github/v/release/Larosen/hoerwerk)](CHANGELOG.md)
[![Lizenz: PolyForm Noncommercial](https://img.shields.io/badge/Lizenz-PolyForm%20Noncommercial-blue)](LICENSE)

[English](README.md) · **Deutsch**

![Der Rundgang: ein CD-Rip wird zu einer M4B, die Bibliothek, eine Anfrage kommt an, Vorschläge mit Details](docs/screenshots/de/tour.gif)

## Gemacht für zu Hause

In vielen Haushalten steht ein Server oder NAS mit Hörbüchern darauf: über die Jahre gerippte CDs, ohne Kopierschutz
gekaufte Downloads, freie gemeinfreie Lesungen. Oft herrscht dort Chaos: `CD1`- und `CD2`-Ordner, Dateien namens
`Track 01`, ein falsches Cover, kein Sprecher, und Umlaute, an denen etwas scheitert. Ein einziges Hörbuch von Hand
aufzuräumen kann einen ganzen Abend kosten.

Hörwerk nimmt dir diese Arbeit ab. Du richtest es einmal ein, und ab dann legst du Hörbücher hinein und sie kommen
ordentlich wieder heraus. Ein Terminal brauchst du dafür nie. Eine Liste auf der Startseite zeigt, was noch fehlt, und
jeder Schritt ist einen Fingertipp entfernt.

## Was du bekommst

- **Ablegen, fertig.** Eine M4B pro Hörbuch, mit Kapiteln, abgelegt als `Autor/Serie/03 - Titel`. Cover, Sprecher,
  Serie und Beschreibung sind dabei. MP3, M4A, FLAC und CD-Rips funktionieren, auch eine Box mit zehn CDs in zehn
  Ordnern.
- **Eine Bibliothek, die sich selbst aufräumt.** Hörwerk liest die Hörbücher ein, die du schon hast, und zeigt auf
  wenigen Kacheln, was fehlt: Kapitel namens „Track 01“, kein Sprecher oder Jahr, Bücher mit der falschen Fassung
  verknüpft, Bücher, die doppelt da sind. Was zweifelsfrei ist, erledigt Hörwerk selbst, der Rest ist einen
  Fingertipp entfernt.
- **Player, die deine Hörbücher kennen.** Audiobookshelf und Plex bekommen saubere Tags und eine `metadata.json`.
  Serien stehen in der richtigen Reihenfolge, Sprecher sind genannt, Cover sind scharf. So zeigen die Apps deine
  Bibliothek wie ein Shop.
- **Deutsche Titel, zuverlässig gefunden.** `ä`, `ae` oder `a`, mit oder ohne ISBN: Hörwerk findet das richtige Buch.
- **Nichts geht verloren.** Originale und ersetzte Fassungen kommen erst in einen Papierkorb. Hat dein NAS einen
  eigenen (Synology, QNAP, Unraid, TrueNAS), benutzt Hörwerk diesen. So zahlst du den Speicherplatz nie doppelt.
- **Die Familie macht mit.** Alle bekommen ein eigenes Konto, um in der Bibliothek zu stöbern und sich Hörbücher zu
  wünschen. Sobald du ein gewünschtes Hörbuch in den Eingang legst, erkennt Hörwerk es, legt es ab und sagt der
  Person Bescheid, die es sich gewünscht hat. Du kannst auch einem Autor oder Sprecher folgen und erfährst von neuen
  Hörbüchern.
- **Tipps, die passen.** *Entdecken* lernt aus dem, was jede Person hört, und ergänzt Empfehlungen aus der Kritik.
- **Angenehm für die Augen.** Hell, dunkel und echtes Schwarz für OLED-Displays, auf Wunsch automatisch nach Tageszeit – und die helle Farbwelt auf warmem Papier oder weißerem Leinen, wie jede Person mag.
  Hörwerk läuft auch als App auf dem Home-Bildschirm von iPhone und iPad ([Anleitung](docs/iphone-app.md)).
- **Privat und sicher.** Alles läuft auf deiner eigenen Hardware: keine Cloud, kein Konto bei uns, kein Tracking. Die
  Anmeldung hat einen Zweitfaktor oder läuft über dein eigenes Authelia, Authentik, Keycloak oder Pocket ID
  ([Anleitung](docs/configuration.md#sign-in-through-a-provider-openid-connect)), und ffmpeg läuft in einer eigenen Sandbox. Passwörter sind mit einem Verfahren gespeichert, das
  auch gegen künftige Quantencomputer als sicher gilt ([Details](SECURITY.md#quantum-computers)).
- **Rücksichtsvoll zu den Diensten, die es fragt.** Die Angaben zu den Büchern kommen aus öffentlichen Katalogen
  (Audible, Audnexus, BookBeat, MusicBrainz und andere). Hörwerk hält Abstand zwischen den Anfragen, und Arbeit im
  Hintergrund hat einen festen Anteil pro Stunde und pro Tag: Eine Bibliothek mit tausenden Hörbüchern wird über ein
  paar Tage angesehen, nicht auf einen Schlag ([Details](docs/guide.md#more-metadata-sources)).

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/de/library-dark.png"><img src="docs/screenshots/de/library.png" alt="Die Bibliothek mit den Aufräum-Kacheln"></picture>

| Wünsche der Familie | Entdecken |
|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/de/requests-dark.png"><img src="docs/screenshots/de/requests.png" alt="Anfragen"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/de/discover-dark.png"><img src="docs/screenshots/de/discover.png" alt="Entdecken"></picture> |

<p align="center"><img src="docs/screenshots/de/phone-requests.png" width="260" alt="Anfragen auf dem Handy"> &nbsp; <img src="docs/screenshots/de/phone-discover.png" width="260" alt="Entdecken auf dem Handy im OLED-Schema"></p>

## Woher deine Hörbücher kommen

Hörwerk enthält keine Hörbücher und besorgt dir auch keine. Es setzt dort an, wo andere Werkzeuge dich mit einem
Haufen Dateien zurücklassen:

- **Deine CDs.** Ein CD-Ripper macht aus jeder CD einen Ordner mit Tracks; Hörwerk fügt sie zu einem Hörbuch mit
  Kapiteln zusammen. Gute Ripper: [Exact Audio Copy](https://www.exactaudiocopy.de/) (Windows),
  [fre:ac](https://www.freac.org/) (Windows, macOS, Linux), [XLD](https://tmkk.undo.jp/xld/index_e.html) (macOS),
  [whipper](https://github.com/whipper-team/whipper) oder [abcde](https://abcde.einval.com/) (Linux). Auch die
  Musik-Apps von Windows und macOS können CDs importieren.
- **Gekaufte Downloads ohne Kopierschutz.** Manche Shops und Verlage verkaufen Hörbücher als MP3-Dateien ohne DRM,
  zum Beispiel [Libro.fm](https://libro.fm/); sie kommen meist als ZIP mit Dutzenden Tracks.
- **Freie, gemeinfreie Lesungen.** Bei [LibriVox](https://librivox.org) lesen Freiwillige Bücher, deren
  Urheberrecht abgelaufen ist. Hörwerk kann LibriVox durchsuchen und ein Hörbuch direkt in den Eingang laden.
- **Eigene Aufnahmen.** Mit [Audacity](https://www.audacityteam.org/) digitalisierte Kassetten oder Schallplatten,
  eine Lesung für die Enkel.

Hörwerk entfernt keinen Kopierschutz. Hörbücher aus einem Abo oder einem Shop mit DRM bleiben in dessen App.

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
`ghcr.io/larosen/hoerwerk:latest` oder eine feste Version wie `:1.3.1`. Es wird jede Woche mit Sicherheitsupdates
neu gebaut und mit cosign signiert.

**Zum Ausprobieren?** Fang mit einer Kopie einiger Hörbücher an, nicht mit der einzigen Kopie deiner ganzen
Bibliothek. Hörwerk verschiebt, benennt um und schreibt Dateien neu; Originale kommen in den Papierkorb, aber ein
Backup ist immer eine gute Idee.

## Was es nicht ist

- **Kein Player.** Hörwerk füllt die Bibliothek. Gehört wird mit Audiobookshelf, Plex oder jeder App, die M4B spielt.
- **Keine Quelle für Hörbücher.** Hörwerk enthält keine Medien und verweist auf keine Quelle dafür. Es arbeitet mit
  den Dateien, die du in den Eingang legst. Wer selbst einen Usenet-Downloader (SABnzbd) betreibt, kann ihn als Admin
  in den Einstellungen verbinden; das ist bei einer neuen Installation ausgeschaltet und nur für Inhalte gedacht, die
  du herunterladen darfst.

## Dokumentation

| | |
|---|---|
| [Hörbücher](docs/guide.md) | Eingang, Hochladen, Zuordnung, Doppelte, Kapitel, Fassungen, Audiobookshelf und Plex |
| [Entdecken, Anfragen, LibriVox](docs/downloads.md) | Vorschläge, Wünsche der Familie, freie Hörbücher, optionale Downloads |
| [Konfiguration](docs/configuration.md) | Konten, Zugriff von außen, Benachrichtigungen, Papierkorb, Variablen, Backup |
| [Hörwerk als App](docs/iphone-app.md) | auf den Home-Bildschirm von iPhone und iPad legen, Schritt für Schritt |
| [Sicherheit](SECURITY.md) | wovor Hörwerk schützt und wie das getestet wird |
| [Changelog](CHANGELOG.md) · [Roadmap](docs/ROADMAP.md) · [Entwicklung](docs/development.md) | |

> Hörwerk verwaltet Audiodateien, die du nutzen darfst – eigene Käufe, eigene Aufnahmen oder gemeinfreie Werke.
> Es enthält keine Medien und steht in keiner Verbindung zu Audible, Amazon, Apple, BookBeat, Libro.fm, LibriVox oder
> anderen genannten Diensten und Werkzeugen; ihre Namen sagen nur, wohin ein Link führt oder woher Angaben stammen. Die Hörbücher in den Screenshots sind gemeinfreie Klassiker, ihre Cover nutzen gemeinfreie Kunstwerke ([Nachweise](docs/screenshots/CREDITS.md)).

## Für Menschen, nicht für Maschinen

Hörwerk ist für Privathaushalte gemacht, für Menschen, die ihre Hörbücher lieben und dafür keine Technik-Profis werden
wollen. Jede Entscheidung darin misst sich an einer Frage: Würde jemand, der noch nie ein Terminal gesehen hat,
verstehen, was passiert, und Hörwerk seine Hörbücher anvertrauen?

Diesen Code, seine Texte oder sein Design zum Training von KI-Modellen zu verwenden oder wesentliche Teile davon von
KI-Systemen für andere Produkte nachbauen zu lassen, ist nicht erlaubt ([Lizenz](LICENSE)). Zu Hause nutzen, daraus
lernen und mitmachen ist ausdrücklich willkommen – mit oder ohne Code-Assistenten.

## Entstehung

Entwickelt mit Unterstützung von Claude Opus 5.5 und Claude Fable 5.2.

## Mitmachen

Fehler, Ideen und gute Quellen für Empfehlungen: bitte ein [Issue](https://github.com/Larosen/hoerwerk/issues) eröffnen.

## Lizenz

[PolyForm Noncommercial License 1.0.0](LICENSE): kostenlos für nichtkommerzielle Nutzung – eigene Bibliothek, Familie,
Hobbyprojekt, Forschung oder Gemeinnütziges; Weitergeben und Ändern zu denselben Bedingungen. Zusätzlich schließt die
Lizenz KI-Training aus und das Nachbauen von Hörwerk durch KI-Systeme für andere Produkte. Für kommerzielle Nutzung
bitte ein Issue eröffnen. Hörwerk ist *source-available*, kein Open Source im Sinne der OSI.

Das Image enthält FFmpeg ohne GPL-Teile ([LGPL 2.1](https://www.ffmpeg.org/legal.html), [Bauskript](docker/build-ffmpeg.sh));
die Lizenzen aller Rust-Bibliotheken stehen in [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md).

Inspiriert von [auto-m4b](https://github.com/seanap/auto-m4b) und [beets-audible](https://github.com/Neurrone/beets-audible);
Kapiteldaten über [Audnexus](https://github.com/laxamentumtech/audnexus).
