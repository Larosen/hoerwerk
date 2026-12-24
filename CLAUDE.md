# Working on Hörwerk

Read [docs/development.md](docs/development.md) – build, tests and the part map – and follow its section
**Before a change ships** for every change: reproduce in a real browser (admin and family account, wide and phone
width, German and English, the unhappy paths), write the failing test first, keep `e2e/sweep.spec.ts` and
`contract/routes.json` complete, and run the checks CI runs before calling anything done: `scripts/check.sh` before
every push, plus the tests of what was changed. The rules under **What went wrong before** there are binding, too.

- German is the source language of the UI and the server; every text goes through `t("…")`, the English text into
  `static/i18n/en.json` (`python3 tests/test_i18n.py --missing`).
- Commits, pull requests, the changelog and release notes are written in English. Changes go under
  `## Unreleased` in `CHANGELOG.md`; the version number is not raised in a pull request.
- `static/*.js` is built from `frontend/src` (`npm run build`) and not committed.
