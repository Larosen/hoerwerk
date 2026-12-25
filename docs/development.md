# Development

[← README](../README.md)

The server is a single Rust program (`rust/hoerwerk`), plus `hw-run` (the jail for ffmpeg) and `hw-tags` (M4B
tags). The UI is TypeScript (`frontend/src`), compiled to `static/`.

```bash
(cd rust && cargo build --release)              # server, hw-run, hw-tags -> rust/target/release/
npm ci && npm run build                         # TypeScript (frontend/src) -> static/*.js
(cd rust && cargo test)                         # unit tests, also against the golden files in contract/golden
pip install -r requirements-dev.txt             # test tools (mutagen, ruff)
python3 contract/run.py                         # API contract against the server (needs ffmpeg, no network)
python3 -m unittest discover -s tests           # every text translated
npm run check                                   # type check
npx playwright install chromium && npx playwright test   # click-through tests against a real server
E2E_SERVER=rust/target/debug/hoerwerk E2E_PORT=8100 E2E_ROOT=e2e/.run2 npx playwright test e2e/app.spec.ts   # against a debug build, beside another run
INBOX_DIR=/tmp/inbox LIBRARY_DIR=/tmp/lib CONFIG_DIR=/tmp/br PORT=8080 rust/target/release/hoerwerk
```

**Translations:** German is the source language. Every text is wrapped in `t("…")` (Rust and TypeScript);
`static/i18n/en.json` holds the English text. `python3 tests/test_i18n.py --missing` lists texts that still
need a translation – the tests fail while one is missing.

CI checks every pull request: format, Clippy and unit tests, licenses and advisories of every crate, the API
contract (with the system ffmpeg and with the own ffmpeg 9 in the mandatory jail), type check, click-through tests
against the source and against the finished Docker image.

| Part | Files (`rust/hoerwerk/src/`) |
|---|---|
| Start & wiring | `main.rs`, `config.rs`, `app.rs`, `settings.rs` |
| Web | `web/mod.rs` (checks, pages, live updates), `web/api.rs` (routes), `web/*.rs`, `web/hosts.rs` |
| Covers | `web/covers.rs` (shop pictures), `web/thumbs.rs` (library covers made small) |
| Data | `db.rs` (SQLite), `migrations/` |
| Jobs | `engine.rs`, `pipeline.rs`, `uploads.rs` |
| Audio | `encoder.rs`, `chapters.rs`, `quality.rs`, `media.rs`; `rust/hw-run`, `docker/build-ffmpeg.sh` |
| Metadata | `audible.rs`, `links.rs`, `tagger.rs`, `rust/hw-tags` |
| Library & downloads | `filing.rs`, `library.rs`, `folders.rs` (moving books whose folder is wrong, after a preview), `usenet.rs`, `releases.rs`, `matching.rs` (does a release name this book?), `edition.rs`, `packs.rs`, `requests.rs` |
| Accounts & security | `accounts.rs`, `invites.rs`, `totp.rs`, `authlog.rs` |
| Notifications & log | `notify.rs`, `telegram.rs`, `text.rs` |
| Media servers & listening | `mediaservers.rs`, `listening.rs`, `stats.rs` |
| Discover | `discover.rs`, `pdftext.rs`, `trusted_authors.txt`, `frontend/src/discover.ts` |
| Interface | `frontend/src/*.ts`, `static/index.html`, `static/style.css`, `static/i18n/en.json`; E2E tests in `e2e/` |
| API contract | `contract/` (routes, schema, settings, golden files, tests) |

## Before a change ships

Every change is seen working in a real browser before it is called done – an error that a click would have shown
must never reach a release.

1. **Reproduce first.** Start the server with the test folders (`node e2e/setup.mjs`, then the command in
   `playwright.config.ts`) and go through the changed flow by hand or with a short Playwright script: as admin and as
   a family account, at 1280 px and at phone width (390 px), in German and in English, light and dark. Try the
   unhappy paths too: empty and invalid input, a server error (`page.route(…)` answering 500), no network.
   Anything that reaches the shops (matching, search terms, lookups) is also tried **with the internet** and with
   the files real collections hold – umlauts in tags and names in old code pages (ID3v1, Windows-1252, DOS 850),
   a Mac's decomposed letters, long names, odd characters: what the offline tests' stand-ins answer cannot show
   that a real shop finds nothing.
2. **Red, then green.** Write the test that fails without the fix, watch it fail, then fix. A bug found by hand gets
   a test in `e2e/` or `contract/` so it cannot come back.
3. **Keep the guards complete.** They find whole classes of mistakes, but only where they look:
   - `contract/golden/release_names.json` holds books with the names of their releases (loaded by itself, left to a
     person, another book), `contract/golden/chapter_names.json` lists of chapter names with what they become. A name
     that was judged or cleaned wrongly goes in there first, then the rule is changed.
   - Other results of the chapter rules need a new `VERSION` of the library check (`health.rs`), or the lists show old
     findings until something else raises it; the test `other_chapter_rules_need_a_new_version_of_the_check` says so.
   - `e2e/sweep.spec.ts` opens every page and view (`ADMIN_PAGES`, `FAMILY_PAGES`, `SETTINGS`, `VIEWS`): console
     errors, failed requests, horizontal overflow, "undefined"/"NaN"/unfilled `{placeholders}`, German on English
     pages, duplicate ids, unnamed fields and buttons, broken pictures; every bookmark survives the sign-in; every
     save, action and instantly saved switch keeps the input, says what failed and claims no success when the server
     refuses; no list loads forever or claims something it could not load. **A new page, settings section or filter
     goes into these lists.**
   - `contract/test_contract.py` → `Robustness` sends every route in `contract/routes.json` broken JSON, wrong
     types, huge and odd values and odd ids, as admin and as a family account: never a 500, every refusal a JSON
     `error` in words, the server stays up. **A new route goes into `routes.json`.**
4. **Patterns that keep the guards green:** load lists with `loadList()` (placeholders, *Retry* on failure); a
   control that saves at once puts back the stored value when saving fails and shows the error; every text the
   server writes down goes through `t("…")` (so the page can show it in the other language later); outgoing
   requests go through `http::Call`, whose errors are already in words.
5. **Run the checks CI runs:** `scripts/check.sh` before every push (format, Clippy, types, texts, lint – about a
   minute), and the tests of what was changed. Altogether CI runs `cargo fmt --check`, `cargo clippy --release --all-targets --locked -- -D warnings`,
   `cargo test`, the contract tests, `python3 tests/test_i18n.py`, `npm run check`, `npm run build`,
   `npx playwright test`. The click-through tests run without internet (a dead proxy in `playwright.config.ts`)
   and so do the contract tests (`OFFLINE` in `contract/harness.py`), so they never depend on a catalog answering;
   `HW_LIVE=1 python3 -m unittest test_contract.Internet test_search_live` (in `contract/`) asks the real shops, and CI
   does so weekly.

### What went wrong before, as rules

- **Nothing that may wait runs on the async workers.** Handlers already run on the blocking pool (`web/mod.rs`); whatever
  they start for a disk, a lock or another server goes through `web::blocking`.
- **A lock within an expression lives until the end of the statement.** `slot.say(&slot.lock().name)` locks the job twice
  and stood the server still. Take the value first. The order is files, list of jobs, one job; `Slot::lock` and
  `no_job_locked` (`pipeline.rs`) turn a violation into an error a test can see.
- **Never write back what was read before a network call.** Decisions were undone that way: read, change and write in
  one step under the database lock (`Requests::update`, `update_prefs`).
- **An error is not an empty answer.** "Could not be read" and "is not there" lead to different things: a failed look at a
  folder, a file, a shop or a media server keeps what is known and says so.
- **The only copy of a book is never deleted by a clean-up.** Files go aside first, are deleted last, and every step can be
  repeated after a restart ([JOBS.md](JOBS.md)).
- **A test cleans up after itself or stays in the browser** (`page.route`): the click-through files share one server and
  run in the order of their names. New tests go into a file of their own per topic, in `contract/` and in `e2e/`.

## README screenshots

`scripts/screenshots/shoot.mjs` makes the screenshots (light and dark) and the animated demo `tour.gif` in `docs/screenshots/en` and `docs/screenshots/de`.
It starts the real server and shows a demo library in the browser: public-domain books (`books.mjs`). Their covers use
public-domain artwork from Wikimedia Commons (`art.mjs`, cached in `scripts/screenshots/.art`) with own typography
(`covers.mjs`). The script writes the credits to `docs/screenshots/CREDITS.md`.

```bash
npm run build && (cd rust && cargo build --release) && node scripts/screenshots/shoot.mjs
```

It needs ffmpeg for the animation. Set `PW_CHROMIUM` to use another Chromium binary.

`node scripts/screenshots/social.mjs` makes `docs/screenshots/social-preview.png` from them: the picture GitHub shows for
links to the repository. GitHub has no API for it – after a change upload it under *Settings →
General → Social preview*.
