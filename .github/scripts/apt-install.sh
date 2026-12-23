#!/usr/bin/env bash
# Installs Ubuntu packages on a CI runner:  .github/scripts/apt-install.sh ffmpeg nasm
#
# The runners fetch from the Azure mirror first. Now and then it crawls (75 kB/s: a quarter of an hour for ffmpeg and
# what it needs, instead of 20 seconds). It gets two minutes; after that the rest comes from Ubuntu's own servers,
# which are next in the runner's mirror list. What was fetched is kept, and only the fetching is ever cut off – never
# dpkg at work.
set -euo pipefail

mirrors=${APT_MIRRORS:-/etc/apt/apt-mirrors.txt}
patience=${APT_PATIENCE:-120}

fetch() {
  sudo timeout --kill-after=10 "$1" apt-get -o Acquire::Retries=3 -o Acquire::http::Timeout=30 update &&
    sudo timeout --kill-after=10 "$1" apt-get -o Acquire::Retries=3 -o Acquire::http::Timeout=30 \
      install -y --no-install-recommends --download-only "${@:2}"
}

if ! fetch "$patience" "$@"; then
  echo "::warning::the package mirror is slow or away – trying the next one"
  if [ -f "$mirrors" ] && grep -qv azure "$mirrors"; then
    sudo sed -i '/azure/d' "$mirrors"
  fi
  fetch $((patience * 4)) "$@"
fi
sudo apt-get install -y --no-install-recommends "$@"
