#!/usr/bin/env bash

if [ "${BASH_SOURCE[0]:-}" = "$0" ]; then
  printf '%s\n' "drift-lib.sh must be sourced, not executed" >&2
  exit 1
fi

if [ -n "${drift_prefix+x}" ] || [ -n "${drift_parsed_hint+x}" ] ||
  [ -n "${drift_failure_count+x}" ]; then
  printf '%s\n' "drift-lib.sh: already loaded or drift state already set" >&2
  exit 1
fi

drift_failure_count=0

require_drift_init() {
  if [ -z "${drift_prefix+x}" ] || [ -z "$drift_prefix" ]; then
    printf '%s\n' "drift-lib.sh: init_drift_check must be called first" >&2
    exit 1
  fi
  if [[ ! "${drift_failure_count:-}" =~ ^[0-9]+$ ]]; then
    printf '%s\n' "drift-lib.sh: drift_failure_count must be a non-negative integer" >&2
    exit 1
  fi
}

init_drift_check() {
  if [ -n "${drift_prefix+x}" ]; then
    printf '%s\n' "drift-lib.sh: init_drift_check already called" >&2
    exit 1
  fi
  if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
    printf '%s\n' "drift-lib.sh: init_drift_check expects 1 or 2 arguments" >&2
    exit 1
  fi
  if [ -z "$1" ]; then
    printf '%s\n' "drift-lib.sh: init_drift_check requires a non-empty prefix" >&2
    exit 1
  fi
  if [ "$#" -eq 2 ] && [ -z "$2" ]; then
    printf '%s\n' "drift-lib.sh: init_drift_check hint must not be empty" >&2
    exit 1
  fi
  readonly drift_prefix="$1"
  if [ "$#" -eq 2 ]; then
    readonly drift_parsed_hint="$2"
  else
    readonly drift_parsed_hint
  fi
}

fail() {
  require_drift_init
  if [ "$#" -ne 1 ] || [ -z "$1" ]; then
    printf '%s\n' "${drift_prefix}: fail requires a non-empty message" >&2
    exit 1
  fi
  printf '%s: %s\n' "$drift_prefix" "$1" >&2
  drift_failure_count=$((drift_failure_count + 1))
}

parsed() {
  require_drift_init
  if [ "$#" -ne 2 ] || [ -z "$1" ]; then
    printf '%s\n' "${drift_prefix}: parsed requires a non-empty name and a value" >&2
    exit 1
  fi
  if [ -z "$2" ]; then
    if [ -n "${drift_parsed_hint+x}" ]; then
      printf '%s: found no %s: %s\n' "$drift_prefix" "$1" "$drift_parsed_hint" >&2
    else
      printf '%s: found no %s\n' "$drift_prefix" "$1" >&2
    fi
    exit 1
  fi
}

only_first() {
  if [ "$#" -ne 2 ]; then
    printf '%s\n' "drift-lib.sh: only_first requires two lists" >&2
    exit 1
  fi
  LC_ALL=C comm -23 <(LC_ALL=C sort --unique <<< "$1") <(LC_ALL=C sort --unique <<< "$2")
}

each_missing() {
  require_drift_init
  if [ "$#" -ne 3 ] || [ -z "$3" ]; then
    printf '%s\n' "${drift_prefix}: each_missing requires two lists and a non-empty message" >&2
    exit 1
  fi
  local item missing
  missing="$(only_first "$1" "$2")"
  while IFS= read -r item; do
    if [ -n "$item" ]; then
      fail "${item} $3"
    fi
  done <<< "$missing"
}

code_above_tests() {
  if [ "$#" -ne 1 ] || [ ! -f "$1" ]; then
    printf '%s\n' "drift-lib.sh: code_above_tests requires an existing file" >&2
    exit 1
  fi
  awk '/^#\[cfg\(test\)\]/ { exit } { print }' < "$1"
}

finish_drift_check() {
  require_drift_init
  if [ "$drift_failure_count" -gt 0 ]; then
    exit 1
  fi
}
