#!/usr/bin/env bash
set -euo pipefail

base="$(git merge-base HEAD "${GARIMPO_BASE_SHA:-HEAD^1}")"
exec dev "$1" --against "$base"
