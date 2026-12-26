#!/usr/bin/env bash
set -euo pipefail

base="$(git merge-base HEAD "${GARIMPO_BASE_SHA:-HEAD^1}")"
echo "comparing with $base"

failed=()
check() {
  local name="$1"
  shift
  echo "$name:"
  "$@" || failed+=("$name")
}

check package-revision bash nix/check-package-revision.sh
check lint dev lint --compare-only "$base"
check migrations-grow dev migrations-grow --against "$base"

if [ "${#failed[@]}" -ne 0 ]; then
  echo "failed: ${failed[*]}" >&2
  exit 1
fi
