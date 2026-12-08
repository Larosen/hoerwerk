# Security audit 2026-12-08 (focused)

Scope: a focused, source-first review of the areas that matter for an instance reachable from the internet –
authentication and rights of the web UI/API, path traversal in the library and file endpoints, command injection
into ffmpeg, SSRF through metadata sources and cover addresses, XSS in the frontend, container hardening and unsafe
defaults. Revision: `567d9ae` (branch `claude/gallant-hawking-511etf`). This is not a complete audit; areas not
named below were not reviewed in depth.

Method: reading the code paths end to end, local tests against the real server binary with throwaway folders
(`contract/harness.py`), a black-box probe of every route in `contract/routes.json` with odd path parameters,
query values and body types (no 5xx), and a panic fuzzer over the pure parsers (no reachable panic). No deployed
instance or external service was contacted.

## Confirmed findings

### S1 – Setup without code after a failed `AUTH_USER` import (high, fixed in `e90151a`)

- **Who / what:** an unauthenticated visitor who can reach the port.
- **Condition:** `AUTH_USER`/`AUTH_PASS` are set (the README's compose file and the Unraid template offer them for
  the first admin), the database has no account yet, and inserting that admin fails at the start. The connection
  waits up to 30 s for a lock (`busy_timeout` in `db.rs`), so a short-lived lock is not enough; the realistic
  triggers are a damaged database or a full or read-only `/config` (a second process holding a write lock for
  longer than 30 s would also do).
- **Path:** `main.rs` `first_account` ignored the result of the `INSERT` (`let _ = …`) and returned before a setup
  code was made, so `app.setup_code` stayed `""`. `web/api.rs` `setup` only checked "no account yet" and
  `code.trim().to_uppercase() != app.setup_code` – an empty or blank code matched.
- **Result (reproduced locally):** `POST /api/auth/setup {"code": "", "name": "mallory", …}` → 200, `mallory` is
  admin with a session cookie. Admin rights include settings, downloads, users and deleting books.
- **Fix:** the failed insert is logged and the normal setup code is made (the owner can still set up from the log);
  `setup` refuses whenever there is no setup code and compares the code in constant time (`accaaf9`). Regression
  tests: `web::api::setup_code_tests::the_setup_code_needs_to_exist_and_match` and
  `contract/test_contract.py` `Lifecycle.test_failed_first_admin_leaves_no_open_setup` (an insert-aborting trigger
  stands in for the failing insert).
- **Severity reasoning:** full takeover of the instance by an unauthenticated actor, but only in a start-up failure
  state that is uncommon – high rather than critical.

## Checked and found sound (no finding)

| area | what was checked | where |
|---|---|---|
| Request pipeline | one `dispatch` for everything: host allowlist (DNS rebinding), static files, CSRF (custom header + `Sec-Fetch-Site` + `Origin` vs `Host`), route table from `contract/routes.json`, session before reading the body, admin check, second factor for admins when required, body limits and read timeout, panic → numbered 500 without details | `web/mod.rs` |
| Route rights | every `user`/`public` route in `routes.json` read; handlers that act on a request check ownership (`visible`, `searcher`), statistics of other accounts only for admins, `GET /api/settings` holds no secrets (keys live in `sources`/`notify`, admin-only, shown masked) | `web/requests.rs`, `contract/settings.json` |
| Sign-in | scrypt (N=2^15), constant-time compare, login brake per IP (/64 for IPv6) and per account, TOTP with replay memory, tickets limited to 5 tries, cookie `HttpOnly; SameSite=Lax`, `Secure` behind a trusted HTTPS proxy, the last admin cannot be removed or demoted | `accounts.rs`, `totp.rs`, `web/api.rs` |
| Redirects | `next` after sign-in is checked on the server (`safe_next`) and in the page (fixed list of pages) | `web/sso.rs`, `frontend/src/login.ts` |
| Path traversal | library endpoints go through `library_path` (canonicalised, must stay below the canonical library root and not be the root); delete through `delete_from_library` (same rule); static files canonicalised below `static/`; upload paths through `clean_path` (no `..`, no leading `.`/`_`, no control or reserved characters) and per-user sessions; inbox delete/ignore only for top-level entries that are no symlinks; symlinked audio files and folders are ignored | `web/library.rs`, `pipeline.rs`, `web/mod.rs`, `uploads.rs`, `media.rs` |
| File names from metadata | template values cannot add folders (`/` → `-`), `..` and dots/spaces at the ends are trimmed, parts capped at 180 bytes | `filing.rs` |
| ffmpeg | no shell anywhere: argument vectors, absolute paths (a name starting with `-` cannot become an option), `-protocol_whitelist file` and a demuxer whitelist on every input, concat lists quoted, metadata file escaped (and `\r`/NUL fixed in `b244464`), ffmpeg/ffprobe run under `hw-run` (Landlock read/write lists, seccomp, no network, resource limits); the image's ffmpeg is built without network protocols | `encoder.rs`, `media.rs`, `rust/hw-run`, `Dockerfile` |
| SSRF | covers and shop pages are fetched with `public_only`: the resolver used for the actual connection drops every non-global address (no second lookup to rebind), each redirect is checked again, size limits, https only for the cover proxy; `GET /api/cover` needs a session and only returns real JPEG/PNG | `http.rs`, `audible.rs`, `web/covers.rs` |
| XML | DTDs refused before parsing indexer answers (`xml_doc`), `roxmltree` without DTD for the National Library | `usenet.rs`, `audible.rs` |
| XSS | the UI builds DOM nodes with `el()` (text, never HTML); `innerHTML` only for own static markup; `href`/`src` only `https?://`, `/`, `#`, `blob:` or `otpauth://totp/`; CSP `script-src 'self'` without `unsafe-inline` also blocks `javascript:` URLs | `frontend/src/core.ts`, `web/mod.rs` |
| Secrets at rest | the database is created `0600`, backups in a `0700` folder, the WAL inherits the database's mode | `db.rs`, `app.rs` |
| Container | `no-new-privileges`, `cap_drop: ALL` with only CHOWN/SETUID/SETGID for the switch to PUID/PGID, the process runs as PUID/PGID via `setpriv --clear-groups`, tini, health check without network tools | `docker-compose.yml`, `docker/entrypoint.sh`, `Dockerfile` |

## Observations (not vulnerabilities, no change made)

- **`UMASK=000` is the image default** (Unraid convention, documented). Library, inbox and log files are created
  world-writable/readable on the host. The database itself is protected by its explicit `0600`. Users outside
  Unraid get `UMASK: "002"` in the compose file.
- **A database created by an older version keeps its old mode**: `Db::open` sets `0600` only for a new file.
  Whether old installs have a wider mode depends on how they were created; not observable from source.
- **`FFMPEG_SANDBOX=auto`** runs ffmpeg without the jail on a kernel without Landlock and says so in the
  diagnostics; `require` is available for those who want to refuse instead.
- **The setup code has 48 bits** and each wrong try costs one second; with at most 96 connections that is far
  beyond reach, so no extra brake is needed.
- **Follow-up: `Accounts::count` turns a database error into 0** (`accounts.rs`, `count`: `.unwrap_or(0)`). Where
  "no accounts" opens something – the first-account setup, `first_account` at the start – a failing query reads as
  an empty install. The setup is closed by its code now (S1), so this is not exploitable on its own, but `count`
  should report the error and the callers should treat it as "accounts may exist". Not changed in this pass.
- **Plain HTTP on port 8080** is the default; access from outside is documented through a reverse proxy
  (`docs/configuration.md`), which also makes the session cookie `Secure`.
