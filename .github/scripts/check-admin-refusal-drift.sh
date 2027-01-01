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

source "$(dirname -- "${BASH_SOURCE[0]}")/drift-lib.sh"
init_drift_check "admin refusal drift" "update check-admin-refusal-drift.sh"

backend_reasons="$(
  code_above_tests "$refusal_rs" | awk '
    {
      while (match($0, /"[A-Z][A-Z0-9_]*"/)) {
        print substr($0, RSTART + 1, RLENGTH - 2)
        $0 = substr($0, RSTART + RLENGTH)
      }
    }
  '
)"
parsed "refusal reasons in ${refusal_rs}" "$backend_reasons"

frontend_reasons="$(
  awk '
    /^const REFUSALS = \{$/ { inside = 1; next }
    /^\};$/ { inside = 0 }
    inside && match($0, /^\t[A-Z][A-Z0-9_]*:/) {
      print substr($0, 2, RLENGTH - 2)
    }
    match($0, /^\tif \(reason === \x27[A-Z][A-Z0-9_]*\x27\) return /) {
      split($0, quoted, "\x27")
      print quoted[2]
    }
  ' "$failure_ts"
)"
parsed "mapped refusal reasons in ${failure_ts}" "$frontend_reasons"

each_missing "$backend_reasons" "$frontend_reasons" \
  "is in ${refusal_rs} but missing from ${failure_ts}"
each_missing "$frontend_reasons" "$backend_reasons" \
  "is in ${failure_ts} but missing from ${refusal_rs}"

finish_drift_check
