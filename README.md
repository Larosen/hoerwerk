# Hörwerk

**Your audiobooks, tidy at last.** Put a folder of MP3s or a CD rip in, and get back a finished audiobook with
chapters, cover, narrator and series. It is ready in Audiobookshelf or Plex, and every book is in its place.

[![Build](https://github.com/Larosen/hoerwerk/actions/workflows/docker.yml/badge.svg)](https://github.com/Larosen/hoerwerk/actions/workflows/docker.yml)
[![Release](https://img.shields.io/github/v/release/Larosen/hoerwerk)](CHANGELOG.md)
[![License: PolyForm Noncommercial](https://img.shields.io/badge/license-PolyForm%20Noncommercial-blue)](LICENSE)

**English** · [Deutsch](README.de.md)

![The tour: a CD rip becomes one M4B, the library, a request arrives, suggestions with details](docs/screenshots/en/tour.gif)

## Made for your home

Many households have a server or NAS at home with audiobooks on it. Often the books are a mess: `CD1` and `CD2`
folders, files called `Track 01`, a wrong cover, no narrator, and umlauts that break something. Tidying one book by hand
can take an evening.

Hörwerk does that work for you. Install it once, and from then on you put books in and they come out tidy. You never
have to open a terminal for it. A checklist on the start page shows what is still missing, and each step is one tap
away.

## What you get

- **Drop in, done.** One M4B per book, with chapters, in `Author/Series/03 - Title`. Cover, narrator, series and
  description come with it. MP3, M4A, FLAC and CD rips all work.
- **Players that know your books.** Audiobookshelf and Plex get clean tags and a `metadata.json`. Series are in the
  right order, narrators are listed, and covers are sharp, so the apps show your library the way a shop would.
- **German titles, found reliably.** `ä`, `ae` or `a`, with or without ISBN: Hörwerk still finds the right book.
- **The family can join in.** Everyone gets an account to browse and request books. You approve a request, Hörwerk
  gets the book, and everyone can watch the progress. You can also follow an author or narrator, and new books come
  by themselves.
- **Tips that fit.** *Discover* learns from what each person listens to and adds recommendations from critics.
- **Nothing gets lost.** Originals and replaced versions go to a recycle bin first. If your NAS has its own (Synology,
  QNAP, Unraid, TrueNAS), Hörwerk uses that one, so you never pay twice for the space.
- **Easy on the eyes.** Light, dark and true black for OLED screens, automatically by day and night if you like.
  Hörwerk also works as an app on the iPhone and iPad home screen ([how to](docs/iphone-app.md)).
- **Private and safe.** Everything runs on your own hardware: no cloud, no account with us, no tracking. Sign-in has a
  second factor or goes through your own Authelia, Authentik, Keycloak or Pocket ID
  ([how to](docs/configuration.md#sign-in-through-a-provider-openid-connect)), and ffmpeg runs in its own sandbox. Passwords are stored with a method that is considered safe against
  future quantum computers too ([details](SECURITY.md#quantum-computers)).

| Requests with live progress | Discover |
|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/en/requests-dark.png"><img src="docs/screenshots/en/requests.png" alt="Requests"></picture> | <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/en/discover-dark.png"><img src="docs/screenshots/en/discover.png" alt="Discover"></picture> |

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/en/library-dark.png"><img src="docs/screenshots/en/library.png" alt="The library with its tidy-up tiles"></picture>

<p align="center"><img src="docs/screenshots/en/phone-requests.png" width="260" alt="Requests on the phone"> &nbsp; <img src="docs/screenshots/en/phone-discover.png" width="260" alt="Discover on the phone in the OLED scheme"></p>

## Set up in five minutes

You need two folders: an **inbox** where new books arrive, and your **library**, the folder that Audiobookshelf or Plex
reads.

**Unraid:** *Docker → Add Container*, template
`https://raw.githubusercontent.com/Larosen/hoerwerk/main/unraid/hoerwerk.xml`, choose the two folders, start it.

**Synology, QNAP, TrueNAS or any computer with Docker:**

```bash
curl -O https://raw.githubusercontent.com/Larosen/hoerwerk/main/docker-compose.yml
# set the two folders and PUID/PGID (the command `id` shows them), then:
docker compose up -d
```

Then open `http://<address-of-your-server>:8080` and create your account. The *First steps* card on the start page walks
you through the rest.

**Runs on:** NAS and servers with Intel/AMD or ARM 64-bit processors: Unraid, Synology and QNAP with container support,
TrueNAS, Raspberry Pi 4 and 5 (64-bit system), and Windows or Mac with Docker Desktop. Image:
`ghcr.io/larosen/hoerwerk:latest` or a fixed version such as `:1.2.6`. It is rebuilt every week with security updates
and signed with cosign.

## What it is not

- **Not a player.** Hörwerk fills the library. Listen with Audiobookshelf, Plex or any app that plays M4B.
- **Not a source of books.** It works with *your* files, *your* SABnzbd and *your* indexers. The only built-in source
  is LibriVox, which is public domain. It does not remove copy protection.

## Documentation

| | |
|---|---|
| [Audiobooks](docs/guide.md) | inbox, upload, matching, duplicates, chapters, editions, Audiobookshelf and Plex |
| [Downloads, discover, requests](docs/downloads.md) | SABnzbd and indexers, LibriVox, suggestions, family requests |
| [Configuration](docs/configuration.md) | accounts, access from outside, notifications, recycle bin, variables, backup |
| [Hörwerk as an app](docs/iphone-app.md) | put it on the iPhone and iPad home screen, step by step |
| [Security](SECURITY.md) | what Hörwerk protects against and how that is tested |
| [Changelog](CHANGELOG.md) · [Roadmap](docs/ROADMAP.md) · [Development](docs/development.md) | |

> Use Hörwerk only for audio that you have the right to use: your purchases, your recordings or public-domain works.
> Hörwerk contains no media. It has no connection to Audible, Amazon, Apple, LibriVox or other services in this text.
> The books in the screenshots are public-domain classics. Their covers use public-domain artwork ([credits](docs/screenshots/CREDITS.md)).

## For people, not for machines

Hörwerk is made for private households, for people who love their audiobooks and do not want to be technicians.
Every decision in it is measured by one question: would someone who has never seen a terminal understand what happens
and trust Hörwerk with their books?

The author does not permit using this code, its texts or its design to train AI models, or having AI systems reproduce
substantial parts of it for other products. You are welcome to use Hörwerk at home, learn from it and contribute.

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
