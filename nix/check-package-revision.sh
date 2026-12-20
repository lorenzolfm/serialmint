#!/usr/bin/env bash
set -euo pipefail

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
git clone --quiet --local --no-checkout . "$work"
revision="$(git rev-parse HEAD)"
cd "$work"
git checkout --quiet --detach "$revision"

package() {
  nix eval --no-update-lock-file --raw .#serialmint.drvPath
}

before="$(package)"
printf '\n' >> README.md
git -c user.name=ci -c user.email=ci@localhost -c commit.gpgSign=false \
  commit --quiet -m "Change documentation only" -- README.md
after="$(package)"
if [ "$before" != "$after" ]; then
  echo "A README change rebuilt serialmint: $before -> $after" >&2
  exit 1
fi
