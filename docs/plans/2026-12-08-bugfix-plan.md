# Bug-fix pass 2026-12-08 – Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Fix the reproduced bugs found in a release-readiness pass, each with a test that fails first.

**Architecture:** Three independent root-cause fixes in three files of `rust/hoerwerk/src` (`media.rs`,
`publishers.rs`, `encoder.rs`); no shared interfaces, so they can be done in any order. Each one is a commit with
its test and a line under "Unreleased → Fixed" in `CHANGELOG.md`.

**Tech Stack:** Rust 1.100 (workspace in `rust/`), unit tests inside the modules, system ffmpeg for tests that need
real audio.

**Spec:** the task brief (find and fix real bugs, TDD, no speculative refactors) and the behaviour the README,
CHANGELOG and `docs/` promise.

## How the candidates were collected

- Baseline, all green before any change: `cargo test --release --locked` (168 + 13 tests), contract tests
  (`test_tags`, `test_contract`: 81 tests), `python -m unittest discover -s tests` (8), `ruff check contract tests`,
  `npm run check`/`build`, Playwright e2e (75 passed).
- A temporary panic fuzzer over ~100 pure parsing functions (words, chapters, releases, publishers, penguin,
  audible, discover, filing, usenet, htmlent …) with unicode/control/odd-separator input, 12 000 rounds: no panic
  in reachable code (only `publishers::Publisher::serves`, see "not fixed"). Not committed.
- A black-box API probe (every route of `contract/routes.json` with odd path parameters, query values and body
  types): no 5xx. Not committed.
- Reading the newest code paths end to end (Unreleased features: second copies in a folder, publisher pages,
  shared covers, track fingerprint) and the job life cycle against `docs/JOBS.md`.

## Candidates by severity

| # | severity | bug | root cause | status |
|---|---|---|---|---|
| 1 | high | A book on two CDs whose tracks are equally long (a rip split at fixed lengths: 5:00, 5:00, …) is taken for "the same CD twice": CD2 is left out of the M4B (half the book missing) and the library check offers CD2's files for deletion as a duplicate | `media::second_set` (folder branch) decides "copy" from track lengths alone; unlike `media::copies` it never compares the content | Task 1 |
| 2 | medium | A publisher page saying "Laufzeit: 1 Stunde 12 Minuten" gives a runtime of 12 minutes (wrong length checks, false "files much longer" alarm, worse ranking) | `publishers::minutes` knows "Stunden", "Std.", "hours", "h" but not the singular "Stunde" | Task 2 |
| S1 | high (security) | With `AUTH_USER`/`AUTH_PASS` set but the insert of that admin failing at the start (database busy or damaged), `POST /api/auth/setup` accepts an empty setup code: anyone who reaches the server becomes admin | `first_account` ignores the insert error and returns before a setup code is made; `setup` compares the input with an empty code | Task 4 (found in the security audit, `2026-12-08-security-audit.md`) |
| 3 | low | A chapter title (or tag) with a carriage return or a NUL character is cut off in the M4B; after a NUL the rest of the title is read as a line of its own | `encoder::esc` escapes `= ; # \ \n` but not `\r`; NUL cannot be escaped in ffmetadata at all | Task 3 |

Found but deliberately not fixed (see the report at the end of the session):

- **Cancel vs. a worker taking the job (race):** `Pipeline::cancel` sets `slot.cancel`, then locks the job;
  `Pipeline::step` resets `slot.cancel` under the job lock when it takes a queued job. If the worker wins the lock
  in between, the cancel is lost. Window of microseconds, not reproducible deterministically without
  instrumentation; the user can cancel again. Fixing it means changing the cancel protocol of the engine – out of
  scope for a minimal fix.
- **`docs/JOBS.md` vs. `retry`:** the spec says retry continues at `finish` when the M4B still exists; the code
  always starts again at `prepare` (and also allows retry from `cancelled`). The code's behaviour is deliberate
  (the comment explains the re-read); it is documentation drift, not a defect.
- **`Publisher::serves` slices bytes:** panics for a 13-byte string with a multi-byte character at index 3, but
  its only caller passes a normalised ISBN-13 (ASCII digits). Unreachable.
- **`accounts::check_name` lets DEL and C1 control characters through:** cosmetic, the name is only shown as text.

## Global Constraints

- No test is skipped, disabled or weakened; no dependency changes.
- Code style as in the module (German/English comments as around them, `cargo fmt`, clippy `-D warnings`).
- One commit per bug (test + fix + CHANGELOG line), message style as in `git log` (imperative, plain English),
  ending with the two attribution lines of the brief.
- CHANGELOG: a line under `## Unreleased` → `### Fixed`. README.de.md has no changelog, nothing to update there.

## Review Focus

- Two real copies of a CD (sync tool, "CD1 (1)") must still be found after Task 1 – the existing test
  `a_second_copy_of_the_whole_book_is_found` keeps covering the length logic; the new test adds real files.
- An M4B beside its MP3s (format branch) cannot be compared byte for byte and stays as it is.
- "1 Stunde" must not turn "Stundenbuch" or similar words into hours (the `\b` stays).
- Tags written through `ffmetadata` (genre) go through the same `esc` – they get the same fix.

---

### Task 1: A second folder counts as a copy only when its content is the same

**Files:**
- Modify: `rust/hoerwerk/src/media.rs` (`second_set`, `duplicates`)
- Test: `rust/hoerwerk/src/media.rs` (tests module)

**Interfaces:**
- `pub fn second_set(files: &[(String, f64, u64)], same: &dyn Fn(&str, &str) -> bool) -> Option<(Vec<String>, String)>`
  – `same(a, b)` says whether two files (relative names) hold the same recording; used only in the folder branch,
  on the longest track of the first folder and its namesake in the second (else the second folder's longest);
  only a byte copy counts, a re-encoded copy is left to the job's length warning.
- `duplicates` passes `|a, b| same_bytes(&folder.join(a), &folder.join(b))`.

- [ ] Step 1: test `two_cds_with_equally_long_tracks_are_no_copy`: with ffmpeg, `CD1/01..06.mp3` and
  `CD2/01..06.mp3`, each 60 s, different tones per CD; `assert!(duplicates(&dir, &files).is_empty())`. A byte copy
  of CD1 as `CD1 (1)` in a second temp dir must still be found (all of `CD1 (1)/…` dropped). Skips when ffmpeg is
  missing (same pattern as `robust::broken_m4b_files`).
- [ ] Step 2: run `cargo test --release -p hoerwerk two_cds_with_equally_long_tracks` → FAIL (CD2 reported as copy).
- [ ] Step 3: add the `same` parameter, check the longest pair in the folder branch; existing unit test passes
  `&|_, _| true`.
- [ ] Step 4: run the media tests → PASS.
- [ ] Step 5: CHANGELOG line, commit.

### Task 2: "1 Stunde" is an hour

**Files:** Modify/Test: `rust/hoerwerk/src/publishers.rs` (`minutes`, tests module)

- [ ] Step 1: test `a_single_hour_is_read`: `assert_eq!(minutes("1 Stunde 12 Minuten"), 72)`,
  `assert_eq!(minutes("1 Stunde"), 60)`, `assert_eq!(minutes("60 Stunden 0 Minuten"), 3600)`.
- [ ] Step 2: run → FAIL (12).
- [ ] Step 3: hours alternative `stunden?` instead of `stunden`.
- [ ] Step 4: run → PASS. Step 5: CHANGELOG line, commit.

### Task 3: Carriage returns and NUL in chapter titles

**Files:** Modify/Test: `rust/hoerwerk/src/encoder.rs` (`esc`, tests module)

- [ ] Step 1: test `chapter_titles_survive_carriage_returns_and_nul`: `ffmetadata` of chapters
  `"One\rTwo"` and `"Th\0ree"` contains `title=One\\\rTwo` and `title=Three` and no NUL byte; with ffmpeg, an M4B
  built from it has the chapter titles `"One\rTwo"` and `"Three"` (read back with ffprobe).
- [ ] Step 2: run → FAIL. Step 3: `esc` escapes `\r` and leaves out `\0`. Step 4: run → PASS.
- [ ] Step 5: CHANGELOG line, commit.

### Task 4: The first-account setup never opens without its code

**Files:** Modify `rust/hoerwerk/src/main.rs` (`first_account`), `rust/hoerwerk/src/web/api.rs` (`setup`),
`static/i18n/en.json` (new log text); Test: `contract/test_contract.py`
`Lifecycle.test_failed_first_admin_leaves_no_open_setup`.

- [ ] Step 1: black-box test: start once without `AUTH_USER` (database made, no account), add a trigger that
  aborts every insert into `users`, start with `AUTH_USER`/`AUTH_PASS`, drop the trigger, then
  `POST /api/auth/setup {"code": ""}` and `{"code": "   "}` must be 403.
- [ ] Step 2: run → FAIL (200, "mallory" is admin).
- [ ] Step 3: `first_account` logs the failed insert and falls through to making the setup code; `setup` refuses
  when `app.setup_code` is empty.
- [ ] Step 4: run → PASS; `python -m unittest discover -s tests` (i18n) → OK. Step 5: CHANGELOG, commit.

### Final verification

`cargo fmt --check`, `cargo clippy --release --all-targets --locked -- -D warnings`, `cargo test --release --locked`,
`ruff check contract tests`, `python -m unittest discover -s tests -v`, contract tests, `npm run check`, e2e.
