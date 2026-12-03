# Hörwerk

**Hörwerk makes a CD rip into a finished audiobook for Audiobookshelf or Plex. It does this in one step, with correct metadata and correct German umlauts.**

[![Build](https://github.com/Larosen/hoerwerk/actions/workflows/docker.yml/badge.svg)](https://github.com/Larosen/hoerwerk/actions/workflows/docker.yml)
[![Release](https://img.shields.io/github/v/release/Larosen/hoerwerk)](CHANGELOG.md)
[![License: PolyForm Noncommercial](https://img.shields.io/badge/license-PolyForm%20Noncommercial-blue)](LICENSE)

**English** · [Deutsch](README.de.md)

![The tour: a CD rip becomes one M4B, the library, a request arrives, suggestions with details](docs/screenshots/en/demo.webp)

## Why Hörwerk?

CD rips in `CD1`/`CD2` folders, MP3s called `Track 01`, wrong covers and missing narrators: with many tools, one book
took one evening, and German umlauts often broke something. Hörwerk does all these steps automatically – for
self-hosters with audiobooks on a NAS or server.

## What it does

- **Inbox to library.** Put a folder in the inbox (MP3, M4A, FLAC, `CD1`/`CD2` …). You get **one M4B with chapters** in
  `Author/Series/03 - Title`, with cover, narrator, series and description.
- **German titles, found reliably.** Umlauts and special characters in every spelling (`ä`, `ae`, `a`); ISBNs work too.
- **Requests for the family.** Family accounts find and request books, you approve, Hörwerk gets them and shows the
  progress. **Follow** an author or narrator to get each new book.
- **A search for audiobooks.** Each release is checked before the download: correct book, language, unabridged and the
  *correct recording*. LibriVox (public domain) is built in.
- **A library that tidies itself.** Unlinked books are matched in the background, duplicates and poor chapter names are
  found, better releases replace old copies only after a check. Audiobookshelf keeps no orphaned entries.
- **Recommendations.** *Discover* learns from each listener's history in Audiobookshelf or Plex and adds tips from critics.
- **Light, dark and OLED, also as a home-screen app** on iPhone and iPad ([how to](docs/iphone-app.md)).
- **Small and safe.** One Rust program, its own small ffmpeg in a sandbox, two-factor login, signed images.

| Requests with live progress | Discover |
|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/en/requests-dark.png"><img src="docs/screenshots/en/requests.png" alt="Requests"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/en/discover-dark.png"><img src="docs/screenshots/en/discover.png" alt="Discover"></picture> |

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/en/library-dark.png"><img src="docs/screenshots/en/library.png" alt="The library with its tidy-up tiles"></picture>

<p align="center"><img src="docs/screenshots/en/phone-requests.png" width="260" alt="Requests on the phone"> &nbsp; <img src="docs/screenshots/en/phone-discover.png" width="260" alt="Discover on the phone in the OLED scheme"></p>

## Quick start

**Unraid:**

1. Go to *Docker → Add Container*.
2. Use the template `https://raw.githubusercontent.com/Larosen/hoerwerk/main/unraid/hoerwerk.xml`.
3. Set the inbox folder and the library folder.
4. Open `http://<unraid-ip>:8080` and make the admin account.

**docker compose:**

```bash
curl -O https://raw.githubusercontent.com/Larosen/hoerwerk/main/docker-compose.yml
# set the two folder paths and PUID/PGID (see `id`). Then:
docker compose up -d
```

Image: `ghcr.io/larosen/hoerwerk:latest` or a fixed version such as `:1.0.19` – amd64 and arm64, rebuilt each week for
security updates, signed with cosign.

## What it is not

- **No player.** Hörwerk fills the library. Listen with Audiobookshelf, Plex or an app that plays M4B.
- **No source of books.** It uses *your* files, *your* SABnzbd and *your* indexers. The only built-in source is
  LibriVox. It does not remove copy protection.
- **Tested on amd64 hardware.** arm64 (Raspberry Pi, Apple-silicon NAS) uses the same tag and is tested in CI.

## Documentation

| | |
|---|---|
| [Audiobooks](docs/guide.md) | inbox, upload, matching, duplicates, chapters, editions, Audiobookshelf and Plex |
| [Downloads, discover, requests](docs/downloads.md) | SABnzbd and indexers, LibriVox, suggestions, family requests |
| [Configuration](docs/configuration.md) | accounts, access from outside, notifications, variables, backup |
| [Hörwerk as an app](docs/iphone-app.md) | put it on the iPhone and iPad home screen, step by step |
| [Security](SECURITY.md) | what Hörwerk protects against and how that is tested |
| [Changelog](CHANGELOG.md) · [Roadmap](docs/ROADMAP.md) · [Development](docs/development.md) | |

> Use Hörwerk only for audio that you have the right to use: your purchases, your recordings or public-domain works.
> Hörwerk contains no media. It has no connection to Audible, Amazon, Apple, LibriVox or other services in this text.
> The books in the screenshots are public-domain classics. Their covers use public-domain artwork ([credits](docs/screenshots/CREDITS.md)).

## How it came about

Built with the help of Claude Opus 5.5 and Claude Fable 5.2.

## Contributing

Bugs, ideas and good sources of recommendations: open an [issue](https://github.com/Larosen/hoerwerk/issues).

## License

[PolyForm Noncommercial License 1.0.0](LICENSE): free for noncommercial use – your library, your family, a hobby
project, research or a charity; share and change it on the same terms. For commercial use, open an issue. Hörwerk is
*source-available*, not open source in the OSI sense.

The image contains FFmpeg built without GPL parts ([LGPL 2.1](https://www.ffmpeg.org/legal.html),
[build script](docker/build-ffmpeg.sh)); the licenses of all Rust libraries are in [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md).

Ideas from [auto-m4b](https://github.com/seanap/auto-m4b) and [beets-audible](https://github.com/Neurrone/beets-audible).
Chapter data from [Audnexus](https://github.com/laxamentumtech/audnexus).
