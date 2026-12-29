#!/usr/bin/env bash

failures=0
drift_prefix=""
drift_parsed_hint=""

init_drift_check() {
  drift_prefix="$1"
  drift_parsed_hint="${2:-}"
}

fail() {
  echo "${drift_prefix}: $1" >&2
  failures=$((failures + 1))
}

parsed() {
  if [ -z "$2" ]; then
    if [ -n "$drift_parsed_hint" ]; then
      echo "${drift_prefix}: found no $1: ${drift_parsed_hint}" >&2
    else
      echo "${drift_prefix}: found no $1" >&2
    fi
    exit 1
  fi
}

only_first() {
  comm -23 <(sort --unique <<< "$1") <(sort --unique <<< "$2")
}

each_missing() {
  local item missing
  missing="$(only_first "$1" "$2")"
  while IFS= read -r item; do
    if [ -n "$item" ]; then
      fail "${item} $3"
    fi
  done <<< "$missing"
}

code_above_tests() {
  awk '/^#\[cfg\(test\)\]/ { exit } { print }' "$1"
}

finish_drift_check() {
  if [ "$failures" -ne 0 ]; then
    exit 1
  fi
}
