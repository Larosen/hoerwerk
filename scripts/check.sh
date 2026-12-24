#!/usr/bin/env bash
# The quick checks of the CI, side by side, in about a minute: scripts/check.sh – before every push. A forgotten import or
# translation otherwise costs a whole round of the CI. (The tests themselves are not in here, see docs/development.md.)
set -u
cd "$(dirname "$0")/.." || exit 2
out=$(mktemp -d); trap 'rm -rf "$out"' EXIT
names=()
check() { local name=$1; shift; names+=("$name"); ( "$@" >"$out/$name" 2>&1; echo $? >"$out/$name.code" ) & }
in_rust() { cd rust && "$@"; }
python_tests() { local f; for f in tests/test_*.py; do python3 -W ignore "$f" || return 1; done; }

check format in_rust cargo fmt --check
check clippy in_rust cargo clippy --all-targets --locked -- -D warnings
check types npm run check
check texts-and-ci python_tests
check ruff ruff check contract tests
wait
bad=0
for name in "${names[@]}"; do
  if [ "$(cat "$out/$name.code")" = 0 ]; then echo "ok      $name"; else bad=1; echo "FAILED  $name"; tail -30 "$out/$name"; fi
done
exit $bad
