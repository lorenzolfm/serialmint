#!/usr/bin/env bash
set -o errexit -o nounset -o pipefail
export LC_ALL=C

refusal_rs="${1:-handlers/src/grpc/admin/refusal.rs}"
failure_ts="${2:-admin/src/lib/api/failure.ts}"

for file in "$refusal_rs" "$failure_ts"; do
  if [ ! -f "$file" ]; then
    echo "admin refusal drift: missing file: ${file}" >&2
    exit 1
  fi
done

failures=0

fail() {
  echo "admin refusal drift: $1" >&2
  failures=$((failures + 1))
}

parsed() {
  if [ -z "$2" ]; then
    echo "admin refusal drift: found no $1: update check-admin-refusal-drift.sh" >&2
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

backend_reasons="$(
  awk '
    /^#\[cfg\(test\)\]/ { exit }
    /^const [A-Z0-9_]+: &str = "[A-Z][A-Z0-9_]*";$/ {
      line = $0
      sub(/^[^"]*"/, "", line)
      sub(/".*$/, "", line)
      print line
      next
    }
    /^refusals! \{/ { inside = 1; next }
    inside && /^\}/ { inside = 0; next }
    inside {
      rest = $0
      while (match(rest, /"[A-Z][A-Z0-9_]*"/)) {
        print substr(rest, RSTART + 1, RLENGTH - 2)
        rest = substr(rest, RSTART + RLENGTH)
      }
    }
  ' "$refusal_rs"
)"
parsed "refusal reasons in ${refusal_rs}" "$backend_reasons"

frontend_reasons="$(
  awk '
    /^const REFUSALS: Record<RefusalReason, string> = \{/ { inside = 1; next }
    inside && /^\};/ { inside = 0; next }
    inside && /^[[:space:]]*[A-Z][A-Z0-9_]*:/ {
      key = $0
      sub(/^[[:space:]]*/, "", key)
      sub(/:.*$/, "", key)
      print key
      next
    }
    /reason === \x27[A-Z][A-Z0-9_]*\x27/ {
      rest = $0
      while (match(rest, /reason === \x27[A-Z][A-Z0-9_]*\x27/)) {
        item = substr(rest, RSTART + 12, RLENGTH - 13)
        print item
        rest = substr(rest, RSTART + RLENGTH)
      }
    }
  ' "$failure_ts"
)"
parsed "mapped refusal reasons in ${failure_ts}" "$frontend_reasons"

each_missing "$backend_reasons" "$frontend_reasons" \
  "is in ${refusal_rs} but missing from ${failure_ts}"
each_missing "$frontend_reasons" "$backend_reasons" \
  "is in ${failure_ts} but missing from ${refusal_rs}"

if [ "$failures" -ne 0 ]; then
  exit 1
fi
