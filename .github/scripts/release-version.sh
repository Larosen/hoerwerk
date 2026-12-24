#!/usr/bin/env bash
# release-version.sh – the version of this checkout, and whether an image of it may carry that version's name:
#   version=1.4.1
#   own=true
# A released version stays what was released: once its tag is there, an image is only "1.4.1" when it holds the same
# program (the weekly rebuild with security updates). Later changes go to "latest" alone, until the next version.
set -euo pipefail
version=$(sed -n 's/^version = "\(.*\)"/\1/p' rust/hoerwerk/Cargo.toml | head -1)
test -n "$version"
own=true
# (no answer from the server ends this with an error: not knowing is not "not released yet")
tag=$(git ls-remote origin "refs/tags/v$version")
if [ -n "$tag" ]; then
  git fetch --quiet --depth 1 origin "refs/tags/v$version"
  # what the Dockerfile puts into the image
  git diff --quiet FETCH_HEAD HEAD -- Dockerfile docker frontend static rust package.json package-lock.json tsconfig.json \
    contract/settings.json contract/routes.json scripts/third-party-licenses.py LICENSE || own=false
fi
echo "version=$version"
echo "own=$own"
