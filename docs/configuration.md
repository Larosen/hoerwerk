# Notifications, accounts, configuration and security

[← README](../README.md)

## Notifications (ntfy, Telegram)

Push messages to your phone via [ntfy](https://ntfy.sh) – ntfy.sh or your own server – or via a Telegram bot. One of
them is enough; with both set up every message goes both ways, and an error of one does not touch the other.

**ntfy**

1. Install the ntfy app and subscribe to a topic, e.g. `audiobooks-1234`.
2. **⚙︎ Settings → Notifications → ntfy**: server, topic, optionally an access token (or user + password).
3. **Send test message**.

**Telegram**

1. In Telegram open [@BotFather](https://t.me/BotFather), send `/newbot`, choose a name and copy the bot token.
2. **⚙︎ Settings → Notifications → Telegram**: enter the token.
3. Write to your new bot (tap *Start*), or add it to a group the family shares.
4. **Find chat** lists who wrote to the bot during the last day; tap your chat, **Save**, **Send test message**.

Clearing the chat ID switches Telegram off and deletes the token. Family members can enter their own chat ID (or ntfy
topic) under *Account*; the admin sees the IDs with *Find chat* once they have written to the bot. The messages (book
titles, names of requesters) pass through Telegram's servers.

**For both:** *What is reported* holds the events, the priority (1 and 2 arrive silently on Telegram) and the address
that links in messages open – empty: the public address from *General*.

| Event | Default |
|---|---|
| Audiobook filed | on |
| Audiobook needs review | on |
| Already in the library | on |
| Error with an audiobook | on |
| New book request | on |
| Book request failed | on |
| Download sent to SABnzbd | off |
| Download finished in SABnzbd | off |
| Download failed in SABnzbd | on |
| Audiobookshelf: scan failed | on |
| Plex scan failed | on |

Token and password stay on the server; they are not sent to another server if you change the address.
Messages use the language of the interface.

## Log

**Settings → Log** (`/settings/logs`) shows what happened: books found, converted, matched and filed, media server scans, warnings
and errors. Filter by level or text, follow it live, download it as a file. The same lines are in the container log
(`docker logs hoerwerk`).

## Accounts and access from outside

Without signing in Hörwerk only shows the login page. On the **first visit** you create the admin account (with the
setup code from `docker logs hoerwerk`; it is created anew on every start until an account exists). If you had
`AUTH_USER`/`AUTH_PASS` set, they become the admin account automatically.

* **Accounts** (*Settings → Accounts*, `/settings/users`, admins only): create family accounts (generate an initial password and pass it on), role,
  rights (*see all requests*, *no approval*, *interactive search*), monthly quota (*Default*, *Unlimited* or a number), lock, reset password, delete.
  Deleting asks what happens to the account's requests: *keep* them (without a name), delete *all*, or only those of
  the *last N days* – for an account that suddenly floods Hörwerk with rubbish. Running downloads stop; optionally the
  audiobooks downloaded for those requests leave the library too (and Audiobookshelf drops their entries with its next
  scan). A book somebody else asked for as well, or an upgrade of a book that was there before, stays. Before
  anything goes, the dialog says how many requests and books it would take.
  Everyone starts on *Discover*; family accounts only see *Discover*, *Search* and *Requests* (the first time with a
  short three-step guide) – inbox, library, settings and log stay with admins. Below: the
  **admin log** (who changed what, when, with IP).
* **Invitations** (*Settings → Accounts*, like Wizarr): create a link and send it e.g. via WhatsApp. Whoever opens it
  picks their own name and password, gets a family account and is signed in right away. Per link: a note ("Mum"),
  validity (1, 7, 30 days or unlimited), how often it can be used, quota. The list shows open, used (by whom), expired
  or revoked; revoking works any time. A link never creates an admin. Links always point to the public address (*Settings → General*), also when created at home;
  if it is not set yet, the invitations section says where to enter it.
  Passwords must meet the rules (12+ characters, mixed or a sentence, no name, no “Hörwerk”) – a checklist shows what
  is missing while typing, with a pointer to password managers. Wrong links count like wrong passwords (block
  after 5 tries, `auth.log` → CrowdSec); a single-use link yields only one account even when opened at the same time.
* **Account** (your name, top right, `/account`, everyone): change password, set up a **second factor** (authenticator app such
  as Aegis, 2FAS, Google/Microsoft Authenticator), own ntfy topic and Telegram chat, see and sign out devices, and
  **How Hörwerk sees you** (your address, through which proxy, HTTPS) – to check a reverse proxy.
  With *Admins need a second factor* (*Settings → Sign-in & security*) admins without one only reach their account.
* "Stay signed in" lasts 30 days (extended while used), otherwise 12 hours.

### Sign-in through a provider (OpenID Connect)

If you already run an identity provider – **Authelia, Authentik, Keycloak, Pocket ID, Kanidm, Zitadel** or any other
OpenID Connect service – the family can sign in with it instead of a second password. Hörwerk follows the current
rules for this (OpenID Connect Core, OAuth 2.0 Security Best Current Practice RFC 9700): authorization code with
**PKCE S256**, `state` bound to the browser by a short-lived cookie, `nonce`, the RFC 9207 `iss` parameter against
mix-up attacks, and a signed ID token checked against the provider's keys (RS256/384/512, PS256/384/512, ES256/384,
EdDSA; never `none` or a shared-secret HS*).

1. At the provider, create a **confidential client** (with a secret) for the authorization-code flow with PKCE S256,
   scopes `openid profile email groups`, and enter this **redirect URI** exactly:
   `https://<your public address>/api/auth/sso/callback` (*Settings → Sign-in & security* shows it with a button to
   copy it, taken from the public address under *Settings → General*). A public client without a secret works too
   (PKCE only), if the provider offers one. Hörwerk asks only for the scopes the provider lists as supported.
2. Under *Settings → Sign-in & security → Sign-in through a provider*, enter the **issuer** – the provider's address.
   When you leave the field (or click *Check*), Hörwerk looks the provider up: a pasted address of the discovery
   document (`…/.well-known/openid-configuration`) or one without `https://` is tidied up, the line below says
   whether sign-in page and keys answer, and for Authentik, Keycloak, Authelia, Pocket ID, Zitadel and Kanidm the
   **name on the button** is filled in where still empty (for Kanidm also the client ID, part of its issuer). Enter
   client ID and secret, then *Save & check*: Hörwerk fetches the discovery document and the keys again. What is
   missing or does not fit is said at the field, and nothing typed is lost (the issuer must match the document –
   Hörwerk takes over its spelling –, `https://` is required, only `http://localhost` is allowed for tests). The
   secret stays on the server; it is kept when you save again, and dropped when the issuer moves to another address.
3. Choose how accounts are found:
   * **Connect yourself (default):** everyone signs in once with their password and clicks *Connect* under
     *Account*. From then on the button signs them in.
   * **Create accounts at the first sign-in:** whoever the provider lets through gets a family account (name from
     `preferred_username`).
   * **Match existing accounts by user name:** only if nobody at the provider can choose their own user name –
     otherwise someone could take over an account. Hörwerk **never** matches by e-mail address, and never takes over an
     account that is already connected to someone else.
4. Optional groups (claim `groups`, from the ID token or the userinfo endpoint; Keycloak's leading `/` is ignored):
   * **Only this group** – everyone else is turned away (and it is logged).
   * **Admin group** – members become admins, everyone else family accounts; checked at every sign-in. The last admin
     is never demoted this way.
5. **Only through the provider:** family accounts can no longer use a password. Admins keep theirs as an emergency
   way in should the provider be down.

*Turn off* takes the button off the login page and keeps the details: *Save & check* turns sign-in on again.
*Delete details* (offered once it is off) removes the provider's details and the secret.

A Hörwerk second factor is still asked for after the provider, unless the provider reports a second factor itself
(`amr` contains `mfa`, `otp`, `hwk`, `swk`, `fpt`, `face` …). Sign-ins through the provider (and refusals, with the reason) are in `auth.log`
like any other; changes to the setting are in the admin log. Admins can see under *Accounts* who is connected and
undo it.
An account made by such a sign-in has no password of its own: its second factor is switched off with a current
code alone. If the provider's user information cannot be read, the sign-in fails and nothing changes (unless the ID
token already carries everything the settings need).

**Authelia** (4.39 or newer; issuer = Authelia's address, e.g. `https://auth.example.com`). Authelia puts most
claims only into the userinfo endpoint – Hörwerk reads them there, no claims policy needed:

```yaml
identity_providers:
  oidc:
    clients:
      - client_id: hoerwerk
        client_name: Hörwerk
        client_secret: '$pbkdf2-sha512$310000$…'   # authelia crypto hash generate pbkdf2 --variant sha512
        public: false
        authorization_policy: two_factor          # then Hörwerk does not ask for its own second factor
        require_pkce: true
        pkce_challenge_method: S256
        redirect_uris:
          - https://audiobooks.example.com/api/auth/sso/callback
        scopes: [openid, profile, email, groups]
        response_types: [code]
        grant_types: [authorization_code]
        token_endpoint_auth_method: client_secret_basic
```

**Authentik:** *Applications → Create with provider → OAuth2/OpenID*, client type *Confidential*, redirect URI
*strict* as above, a signing key (RS256 or ES256) selected – otherwise authentik signs with HS256, which Hörwerk
refuses. Issuer: `https://authentik.example.com/application/o/<slug>/` (the slash at the end is fine). Groups come
with the `profile` scope.

**Keycloak:** issuer `https://keycloak.example.com/realms/<realm>`. Client with *Client authentication* on,
*Standard flow* only, *PKCE method* S256 (Advanced). For groups, create a client scope named `groups` with a
*Group Membership* mapper (*Add to ID token* and *Add to userinfo* on) and add it to the client – Keycloak refuses
a scope the client does not have. Without a `groups` scope in the realm, Hörwerk does not ask for it: sign-in works,
just without groups.

**Pocket ID:** issuer = Pocket ID's address; add an OIDC client with the callback URL above and *PKCE* on. Pocket ID
signs in with passkeys; if it does not report that in `amr`, Hörwerk still asks for its own second factor for
accounts that have one – you can then remove it there.

**Kanidm:** issuer `https://idm.example.com/oauth2/openid/<client name>`; Kanidm requires PKCE and signs with ES256,
both supported. Map the scopes with `kanidm system oauth2 update-scope-map <client name> <group> openid profile email groups`.

**On the internet via Pangolin:**
1. Create a Pangolin resource pointing at `http://<unraid-ip>:8080` (Pangolin does HTTPS).
   Pangolin's own login can stay in front as well – safer, but you sign in twice.
2. Set `TRUSTED_PROXIES` to the address Newt/Pangolin arrives from (e.g. `172.18.0.0/16` for the Docker network or the
   IP of the Newt container). Only then the log shows the visitors' real IP.
3. Enter the public address under *Settings → General* (e.g. `https://audiobooks.example.com`) – Hörwerk only answers
   under IP addresses, home-network names and this address (protection against DNS rebinding). More names go into
   `ALLOWED_HOSTS`. In Pangolin, set the health check path to `/api/health`.
4. **CrowdSec:** every failed login is in `/config/logs/auth.log` with its IP. Parser, scenarios and examples for
   Vector or the CrowdSec agent are in [contrib/crowdsec](../contrib/crowdsec/README.md). Hörwerk itself blocks an IP for
   15 minutes after 5 failures; CrowdSec then bans it right at the VPS.

## Configuration

Almost everything can be changed in **⚙︎ Settings** (`/settings`); the environment only provides the starting values.
Settings are a page of their own with an overview: system check, general, inbox & library, M4B conversion, indexers &
SABnzbd, downloads (while downloads are on), Audiobookshelf & Plex, discover & requests, notifications, accounts,
sign-in & security and log – each area with its own address
(e.g. `/settings/health`), so bookmarks and the browser's back/forward work. The same goes for the tabs: `/books`,
`/search`, `/discover`, `/requests`.

**System check** (`/settings/health`, similar to Vaultwarden's diagnostics) shows at a glance:
* **Connection & proxy:** which address Hörwerk sees you as, whether the reverse proxy is in `TRUSTED_PROXIES` (else an
  error with the line to add), whether HTTPS arrives, `ALLOWED_HOSTS`, whether live updates get through the proxy,
  whether the address in notifications fits. Proxies in the own network that send `X-Forwarded-For` but are not
  trusted (e.g. Newt after a restart with a new IP) show up here and in the log.
* **Security:** admins without a second factor, sign-in log for CrowdSec, addresses blocked right now. Hörwerk blocks
  an address for 15 minutes after 5 failed logins; *Settings → Sign-in & security* lists them and **Unblock** frees
  one at once – no terminal needed. Blocks by CrowdSec or a firewall are managed there.
* **Storage:** inbox, library, config present, writable, free space.
* **Services:** indexers, SABnzbd, Audiobookshelf, Plex (tested live), ntfy, Telegram, Audible.
  Audiobookshelf entries whose folder is gone (shown as *missing* there) are cleared up: after every scan Hörwerk
  removes the entries whose book lies without a fault in another folder – the same ASIN, or the same author and title,
  first among Audiobookshelf's own healthy entries, then in Hörwerk's library – also when Hörwerk was restarted in
  between. *Reconcile with Audiobookshelf* lists all of them, the replaced ones
  ticked, the others (no replacement in the library) to tick by hand. Only the entry goes, never a file; when most of
  the library looks missing (a share not mounted, Audiobookshelf seeing other folders) nothing is removed.
  The same check also works the other way: books in the library that Audiobookshelf does not show at all (not
  scanned yet, no read access to the folder, an `.ignore` file), with a button that has Audiobookshelf scan now.
  When it knows hardly any of them, it is told once that Audiobookshelf probably reads another folder.
* **System:** version, ffmpeg and sandbox, queues, clock (matters for second-factor codes). If the sandbox is not
  active, the **?** below the hint says why – kernel without Landlock, Landlock not switched on at boot (with the
  steps for Unraid's Syslinux configuration or GRUB) or Docker forbidding it – and what to do.

The "How it works" boxes on the pages can be hidden for everybody under *Settings → General*.

**Without signing in** there is only the login page and what it needs: no app page, no app code, no API (except signing
in and `/api/health`, which without login only says `{"ok": true}` – no version). A bookmark to a sub-page leads to the
login first and then exactly there. Settings and inbox are for admins only.
Settings, presets, history, the audiobook list, the library index and all credentials live in the SQLite database
`/config/hoerwerk.db` (permissions 600). Once a day Hörwerk writes a consistent copy to
`/config/backups/hoerwerk-<weekday>.db` (the last seven days) – to restore, stop Hörwerk and put the copy in place as
`hoerwerk.db`.

`/config/covers` (pictures from the shops) and `/config/thumbs` (the covers of the library, made small for lists and the
detail view, at most 256 MB) are caches: they can be deleted at any time and are filled again.

**Backup, pinning a version, going back:** `/config` is all Hörwerk needs backed up (your audiobooks live in your own
library share). Every version is its own image – `ghcr.io/larosen/hoerwerk:1.4.1` instead of `:latest` stays on that
version (rebuilt weekly with security updates until work on the next version begins); what changed is in the
[changelog](../CHANGELOG.md). To go back, set
the older tag and start the container again; if the database was changed by the newer version, put a backup copy from
before the update in place. Books that Hörwerk replaced are not deleted but moved to `_ersetzt` in the inbox – move the
folder back into the library to restore one. `_fertig` and `_ersetzt` are the bin: what lands there is deleted after
`BIN_DAYS` days (new installs: 30; older installs keep everything until a period is set). The days count from
the moment Hörwerk first sees an entry there, not from the file date. A NAS share with its own recycle bin (Synology,
QNAP, Unraid, TrueNAS) needs no second one: Hörwerk finds it and moves old files into it, below the same path – a
delete from inside a container would otherwise bypass that bin. Mount the share itself (not only a subfolder) so
Hörwerk can see it.

| Variable | Default | Meaning |
|---|---|---|
| `APP_LANGUAGE` | `de` | Interface and notifications: `en` or `de` |
| `PUID` / `PGID` | `99` / `100` | User/group for all file access |
| `UMASK` | `000` | Permissions of new files and folders |
| `INBOX_DIR` / `LIBRARY_DIR` | `/inbox` / `/audiobooks` | Audiobook inbox and library |
| `AUDIBLE_REGION` | `de` | Audible store: `de us uk fr it es ca au in jp` |
| `MATCH_MODE` | `auto` | `auto` (clear matches automatically), `review` (always ask), `off` (only convert) |
| `MATCH_THRESHOLD` | `0.8` | Minimum confidence for automatic filing |
| `FOLDER_TEMPLATE` | `{author}/[{series}/][{series_position:2} - ]{title}` | Folder in the library |
| `FILE_TEMPLATE` | `{title}` | File name of the M4B |
| `CHAPTERS` | `auto` | Chapter names from Audible: `auto`, `audible`, `files` |
| `COVER_SOURCE` | `audible` | `audible` (store, full resolution) or `local` |
| `INBOX_ORIGINALS` | `archive` | Originals afterwards: `archive` (to `_fertig`) or `delete` |
| `SETTLE_SECONDS` | `120` | How long an inbox folder must stay unchanged |
| `SCAN_INTERVAL` | `60` | Seconds between two inbox checks |
| `LIBRARY_AUTOFIX` | `true` | Match and complete the library's books by itself in the background where the edition is sure |
| `LIBRARY_AUTOFIX_MIN` | `0` | Also take over a suggestion in the background from this match rate in percent on (its length has to fit); `0`: only what is beyond doubt |
| `METADATA_FALLBACK` | `true` | Ask Audnexus, Apple Books, Open Library, the German National Library, Apple Music (CDs) and the audiobook publishers (penguin.de, Argon, Der Audio Verlag, Hörbuch Hamburg, Penguin Random House, Penguin UK) when Audible finds nothing suitable |
| `WRITE_ABS_METADATA` | `true` | Write `metadata.json` for Audiobookshelf |
| `DUPLICATES` | `ask` | Book already in the library: `ask`, `skip`, `keep` |
| `LIBRARY_RESCAN_HOURS` | `6` | How often the library is rescanned |
| `LIBRARY_ORIGINALS` | `archive` | Old single files after “To M4B”: `archive` (to `_ersetzt`) or `delete` |
| `BIN_DAYS` | `30` | Days until what lies in `_fertig` and `_ersetzt` is deleted; `0`: never (installs from before keep `0`) |
| `BIN_USE_NAS` | `true` | When the share has its own recycle bin (Synology `#recycle`, QNAP `@Recycle`, Unraid `.Recycle.Bin`, TrueNAS `.recycle`), old files go there instead of `_fertig`/`_ersetzt` – the NAS empties it by its own rules |
| `NARRATOR_IN_ARTIST` | `false` | Narrator also in the artist tag |
| `KEEP_SERIES_IN_TITLE` | `true` | Keep “…, Band 3” in the title |
| `WRITE_DESC` / `WRITE_READER` | `false` | Write `desc.txt`, `reader.txt` (only needed without `metadata.json`) |
| `WRITE_COVER` | `true` | Write `cover.jpg` (used by Audiobookshelf and Plex) |
| `DISCOVER_MIN_RATING` / `DISCOVER_MIN_COUNT` | `4.3` / `50` | Discover: minimum rating and number of ratings |
| `DISCOVER_UNABRIDGED` / `DISCOVER_GERMAN` | `true` | Discover: unabridged only / German only |
| `DISCOVER_NONFICTION_STORE` | `false` | Discover: all non-fiction in "For you" (otherwise only by established authors) |
| `DISCOVER_TRUSTED_AUTHORS` | – | Discover: more established non-fiction authors, comma-separated |
| `WANTED_INTERVAL_HOURS` | `12` | Requests without a match: hours until the next search |
| `ADMIN_TOTP_REQUIRED` | `false` | Admins need a second factor |
| `CPU_CORES` | half the cores | Parallel ffmpeg processes per book |
| `ENCODE_WORKERS` | `1` | Books encoded at the same time |
| `IO_WORKERS` | `2` | Parallel matching/tagging/filing steps |
| `NICE` | `10` | CPU priority of ffmpeg (0 = normal) |
| `FFMPEG_SANDBOX` | `auto` | ffmpeg in a Landlock sandbox: `auto`, `require`, `off` |
| `FFMPEG_MEMORY_MB` | `4096` | Memory limit per ffmpeg process |
| `AUDIO_QUALITY` | `high` | `standard`, `high` or `original` – how much bitrate readings and radio plays keep |
| `AAC_BITRATE` | `auto` | `auto` (like the source, capped by `AUDIO_QUALITY`) or a fixed value |
| `FORCE_MONO` | `false` | Output mono |
| `CHAPTER_TITLES` | `auto` | `auto`, `filename` or `tag` |
| `TRUSTED_PROXIES` | – | IPs/networks of the reverse proxy (Pangolin/Newt, Traefik), e.g. `172.18.0.0/16` – only from there `X-Forwarded-For` counts |
| `COOKIE_SECURE` | `auto` | Login cookie only over HTTPS: `auto` (when the proxy reports HTTPS), `true`, `false` |
| `REQUEST_QUOTA` | `5` | Book requests per user and month (adjustable per account) |
| `TELEGRAM_API` | – | Address of an own [Telegram Bot API server](https://github.com/tdlib/telegram-bot-api). Empty: `https://api.telegram.org` |
| `AUTH_USER` / `AUTH_PASS` | – | Only for upgrading: becomes the admin account on first start |
| `ALLOWED_HOSTS` | – | Names Hörwerk answers under (protection against DNS rebinding). Empty: IP addresses, `localhost`, home-network names (`tower`, `*.local`, `*.lan`, `*.fritz.box` …) and the public address from the settings; through a proxy in `TRUSTED_PROXIES` every name the proxy forwards. Set: exactly these names, e.g. `audiobooks.example.com,*.example.com` (IPs and `localhost` always work). `*` = any name as before 7.13 (not recommended). Invalid values (with `https://` or a path) stop the start with a message. `/api/health` answers under any name – for the Docker and Pangolin health checks |
| `METRICS_TOKEN` | – | Switches on `GET /api/metrics` (Prometheus text format: queues, jobs by status, requests, library, uptime, held locks – counts only). Only with `Authorization: Bearer <token>`; without the variable the address does not exist. Prometheus: `authorization: { credentials: <token> }` in the scrape job |

SABnzbd, the optional indexer, Audiobookshelf, Plex, ntfy and Telegram are set up in the interface, not via variables.

## Security

Short version – details, tests and component versions in [SECURITY.md](../SECURITY.md):

* Accounts with login; on the internet only behind a reverse proxy with HTTPS (e.g. Pangolin) and with
  `TRUSTED_PROXIES`. Failed logins are in `/config/logs/auth.log` with their IP – ready for CrowdSec.
* Mount only the folders you need; the container runs without Linux capabilities and with `no-new-privileges`.
* Downloaded files are never executed. ffmpeg is an own minimal build (audio only, no network code) running in a
  Landlock sandbox that can only read the book's files.
* API keys, tokens and passwords (SABnzbd, indexer, Audiobookshelf, Plex, ntfy, Telegram) stay on the server and are never sent
  to the browser.
