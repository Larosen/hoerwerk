# Hörwerk

**Your audiobooks, tidy at last.** Put a CD rip or a folder of MP3s in, and get back one finished audiobook with
chapters, cover, narrator and series – ready for Audiobookshelf or Plex.

[![Build](https://github.com/Larosen/hoerwerk/actions/workflows/docker.yml/badge.svg)](https://github.com/Larosen/hoerwerk/actions/workflows/docker.yml)
[![Release](https://img.shields.io/github/v/release/Larosen/hoerwerk)](CHANGELOG.md)
[![License: PolyForm Noncommercial](https://img.shields.io/badge/license-PolyForm%20Noncommercial-blue)](LICENSE)

**English** · [Deutsch](README.de.md)

![The tour: a CD rip becomes one M4B, the library, a request arrives, suggestions with details](docs/screenshots/en/tour.gif)

## What it does

- **Drop in, done.** MP3, M4A, FLAC or a box of ten CDs becomes one M4B per book, filed as `Author/Series/03 - Title`.
- **Tidies the library you have.** It shows what is wrong – chapters called "Track 01", missing details, wrong matches,
  doubles, badly named folders – and fixes what is beyond doubt by itself.
- **Loses nothing.** Originals and replaced versions go to a recycle bin first, your NAS's own if it has one.
- **Brings the family in.** Everyone has an account, wishes for books, follows authors and gets a message (ntfy or
  Telegram) when a book has arrived.
- **Suggests what fits.** *Discover* learns from what each person listens to and adds tips from critics.
- **Stays at home.** Your hardware, no cloud, no tracking. It also works as an [app on the iPhone](docs/iphone-app.md).

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/en/library-dark.png"><img src="docs/screenshots/en/library.png" alt="The library with its tidy-up tiles"></picture>

| Wishes of the family | Discover |
|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/en/requests-dark.png"><img src="docs/screenshots/en/requests.png" alt="Requests"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/en/discover-dark.png"><img src="docs/screenshots/en/discover.png" alt="Discover"></picture> |

<p align="center"><img src="docs/screenshots/en/phone-requests.png" width="260" alt="Requests on the phone"> &nbsp; <img src="docs/screenshots/en/phone-discover.png" width="260" alt="Discover on the phone in the OLED scheme"></p>

## Set up in five minutes

You need two folders: an **inbox** for new books and your **library**, the folder Audiobookshelf or Plex reads.

**Unraid:** *Docker → Add Container*, template
`https://raw.githubusercontent.com/Larosen/hoerwerk/main/unraid/hoerwerk.xml`, choose the two folders, start it.

**Synology, QNAP, TrueNAS or any computer with Docker** (Intel/AMD or ARM, 64-bit):

```bash
curl -O https://raw.githubusercontent.com/Larosen/hoerwerk/main/docker-compose.yml
# set the two folders and PUID/PGID (the command `id` shows them), then:
docker compose up -d
```

Open `http://<address-of-your-server>:8080` and create your account. *First steps* on the start page shows the rest.

> **Start with a copy of a few books.** Hörwerk moves, renames and rewrites files. The recycle bin helps, but it is no
> backup.

## Good to know

- **Not a player:** listen with Audiobookshelf, Plex or any app that plays M4B.
- **Not a source of books:** Hörwerk contains none and removes no copy protection. It works with your CDs, purchases
  without DRM, your own recordings and free readings from [LibriVox](https://librivox.org), which it can load itself.
  Use it only for audio you have the right to use.
- **Versions:** `ghcr.io/larosen/hoerwerk:latest`, or a fixed one such as `:1.4.1`.

## Documentation

[Audiobooks](docs/guide.md) · [Discover and requests](docs/downloads.md) · [Configuration](docs/configuration.md) ·
[iPhone app](docs/iphone-app.md) · [Security](SECURITY.md) · [Changelog](CHANGELOG.md) · [Roadmap](docs/ROADMAP.md) ·
[Development](docs/development.md)

Questions, bugs and ideas: open an [issue](https://github.com/Larosen/hoerwerk/issues).

## License

[PolyForm Noncommercial 1.0.0](LICENSE) with additional terms: free for noncommercial use. Training AI models with it
and having AI systems rebuild it for other products is not permitted. For commercial use, open an issue. Hörwerk is
source-available, not open source in the OSI sense. The image contains [FFmpeg](docker/build-ffmpeg.sh) without GPL
parts (LGPL 2.1) and [these Rust libraries](THIRD-PARTY-LICENSES.md).

Built with the help of Claude Opus 5.6 and Claude Fable 5.2. Ideas from [auto-m4b](https://github.com/seanap/auto-m4b)
and [beets-audible](https://github.com/Neurrone/beets-audible), chapter data from
[Audnexus](https://github.com/laxamentumtech/audnexus).

<sub>Hörwerk has no connection to the services and products named here. The books in the screenshots are public-domain
classics with public-domain artwork ([credits](docs/screenshots/CREDITS.md)).</sub>
