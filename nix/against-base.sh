#!/usr/bin/env bash
set -euo pipefail

base="$(git merge-base HEAD "${GARIMPO_BASE_SHA:-HEAD^1}")"
if [ "$1" = lint ]; then
  bash nix/check-package-revision.sh
fi
exec dev "$1" --against "$base"
