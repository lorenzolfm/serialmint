#!/usr/bin/env bash
set -o errexit -o nounset -o pipefail

site_html="${1:-site/index.html}"
admin_proto="${2:-proto/serialmint/admin/v1/admin.proto}"
readme="${3:-README.md}"
site_css="${4:-site/styles.css}"
transaction_rs="${5:-database_runtime/src/transaction.rs}"

if [ ! -f "$site_html" ]; then
  echo "missing site file: ${site_html}" >&2
  exit 1
fi

if [ ! -f "$admin_proto" ]; then
  echo "missing admin proto: ${admin_proto}" >&2
  exit 1
fi

for file in "$readme" "$site_css" "$transaction_rs"; do
  if [ ! -f "$file" ]; then
    echo "missing file: ${file}" >&2
    exit 1
  fi
done

failures=0

fail() {
  echo "site drift: $1" >&2
  failures=$((failures + 1))
}

in_list() {
  local needle="$1"
  shift
  local item
  for item in "$@"; do
    if [ "$item" = "$needle" ]; then
      return 0
    fi
  done
  return 1
}

if ! grep --quiet --fixed-strings 'serialmint doctor' "$site_html"; then
  fail "${site_html} must mention serialmint doctor"
fi

mapfile -t linked_anchors < <(
  grep --only-matching --extended-regexp \
    'href="https://github.com/lorenzolfm/serialmint#[^"]+' "$site_html" | sed 's/.*#//'
)
mapfile -t readme_anchors < <(
  sed -nE 's/^#+ //p' "$readme" | tr '[:upper:]' '[:lower:]' | sed -E 's/[^a-z0-9 _-]//g; s/ /-/g'
)

for anchor in "${linked_anchors[@]}"; do
  if ! in_list "$anchor" "${readme_anchors[@]}"; then
    fail "${site_html} links to #${anchor}, which is not a heading in ${readme}"
  fi
done

for anchor in connect-an-agent admin-web-page day-2-runbooks; do
  if ! in_list "$anchor" "${linked_anchors[@]}"; then
    fail "${site_html} does not link to #${anchor} in ${readme}"
  fi
done

mapfile -t head_issues < <(
  awk '
    BEGIN {
      RS = "<"
    }
    {
      tag = $0
      sub(/>.*/, "", tag)
      lower = tolower(tag)
      loads = (lower ~ /^(script|img|source|iframe|video|audio|image)[[:space:]]/ ||
        (lower ~ /^link[[:space:]]/ && lower !~ /rel=["'\'']canonical["'\'']/))
      if (loads && lower ~ /(src|srcset|href)=["'\''](https?:)?\/\//) {
        print "a resource from another host: <" tag ">"
      }
    }
  ' "$site_html"
)
wait "$!"

for issue in "${head_issues[@]}"; do
  fail "${site_html} has ${issue}"
done

if grep --quiet --ignore-case --extended-regexp \
  '(url\(["'\'']?|@import[[:space:]]+["'\''])(https?:)?//' "$site_css"; then
  fail "${site_css} loads a resource from another host"
fi

tracked_rpcs=(
  RotateKeyset
  ListKeysets
  ListPendingMelts
  ReconcileStuckMelt
  ListDeadMessages
  ReviveMessage
  DismissMessage
  ListAdminLogs
  ListAdmins
  GetSolvency
  GetControls
  SetControls
  GetActivity
  CreateMcpToken
  ListMcpTokens
  RevokeMcpToken
)

untracked_auth_rpcs=(
  SignIn
  SignOut
  ChangePassword
  WhoAmI
  EnrolTotp
  ConfirmTotp
  RemoveTotp
  BeginAddPasskey
  FinishAddPasskey
  ListPasskeys
  RemovePasskey
  BeginPasskeySignIn
  FinishPasskeySignIn
  BeginPasskeyStepUp
  GrantPermission
  RevokePermission
  ListPermissions
  SetCronEnabled
  ListCrons
)

mapfile -t proto_rpcs < <(
  awk '/^[[:space:]]*rpc[[:space:]]+[A-Za-z0-9_]+\(/ {
    sub(/^[[:space:]]*rpc[[:space:]]+/, "")
    sub(/\(.*/, "")
    print
  }' "$admin_proto"
)

if [ "${#proto_rpcs[@]}" -eq 0 ]; then
  fail "no rpc definitions parsed from ${admin_proto}"
fi

section_rows() {
  awk -v heading="$1" '
    /^#+ / { inside = ($0 == heading) }
    inside && /^\| [`0-9]/ {
      split($0, cells, "|")
      gsub(/^ +| +$|`/, "", cells[2])
      print cells[2]
    }
  ' "$readme"
}

mapfile -t documented_rpcs < <(section_rows '### Admin Methods')

for rpc in "${documented_rpcs[@]}"; do
  if ! in_list "$rpc" "${tracked_rpcs[@]}"; then
    fail "${readme} lists ${rpc} under Admin Methods, which is not a tracked admin RPC"
  fi
done

for rpc in "${tracked_rpcs[@]}"; do
  if ! in_list "$rpc" "${proto_rpcs[@]}"; then
    fail "tracked RPC ${rpc} is missing from ${admin_proto}"
  fi
  if ! in_list "$rpc" "${documented_rpcs[@]}"; then
    fail "${readme} does not list tracked admin RPC ${rpc} under Admin Methods"
  fi
done

for rpc in "${untracked_auth_rpcs[@]}"; do
  if ! in_list "$rpc" "${proto_rpcs[@]}"; then
    fail "untracked RPC ${rpc} is missing from ${admin_proto}"
  fi
done

for rpc in "${proto_rpcs[@]}"; do
  if ! in_list "$rpc" "${tracked_rpcs[@]}" && ! in_list "$rpc" "${untracked_auth_rpcs[@]}"; then
    fail "new RPC ${rpc} in ${admin_proto} is not categorized in check-site-drift.sh"
  fi
done

code_above_tests() {
  awk '/^#\[cfg\(test\)\]/ { exit } { print }' "$1"
}

page_text="$(tr '\n' ' ' < "$site_html" | sed -E 's/<[^>]*>//g; s/&nbsp;/ /g; s/[[:space:]]+/ /g')"

page_says() {
  if ! grep --quiet --fixed-strings -- "$1" <<< "$page_text"; then
    fail "${site_html} does not say '$1', which is what the code has"
  fi
}

write_begin="ISOLATION LEVEL SERIALIZABLE READ WRITE NOT DEFERRABLE"
if ! grep --quiet --fixed-strings "$write_begin" <<< "$(code_above_tests "$transaction_rs")"; then
  fail "${transaction_rs} no longer begins a write with ${write_begin}"
fi
read_begin="ISOLATION LEVEL SERIALIZABLE READ ONLY NOT DEFERRABLE"
if ! grep --quiet --fixed-strings "$read_begin" <<< "$(code_above_tests "$transaction_rs")"; then
  fail "${transaction_rs} no longer begins a read with ${read_begin}"
fi
page_says "The mint always runs Postgres on its strictest setting"

within() {
  local value
  value="$(awk -v start="$2" 'index($0, start) { inside = 1 } inside' "$1" |
    grep --max-count=1 --only-matching --perl-regexp "$3" || true)"
  if [ -z "$value" ]; then
    echo "site drift: nothing matches '$3' after '$2' in $1" >&2
    exit 1
  fi
  printf '%s\n' "$value"
}

racers="$(within features/src/swap.rs 'fn concurrent_double_spend_behind_barrier' \
  'const RACERS: usize = \K[0-9]+')"
page_says "Our tests send one coin in ${racers} times at once, and it goes through once"

interval_of() {
  local file="$1" interval="$2"
  if [[ "$interval" =~ ^[A-Z_]+$ ]]; then
    interval="$(sed -nE "s/^const ${interval}: std::time::Duration = (.*);\$/\1/p" "$file")"
  fi
  if [[ ! "$interval" =~ ^std::time::Duration::from_(hours|mins|secs)\(([0-9]+)\)$ ]]; then
    echo "site drift: no interval parsed from '$2' in $file" >&2
    exit 1
  fi
  printf '%s%s\n' "${BASH_REMATCH[2]}" "${BASH_REMATCH[1]:0:1}"
}

cron_schedule=()
for file in src/cron.rs src/crons.rs; do
  while read -r key interval; do
    interval="$(interval_of "$file" "$interval")"
    cron_schedule+=("${key} every ${interval}")
  done < <(
    code_above_tests "$file" | tr '\n' ' ' |
      grep --only-matching --perl-regexp 'Cron::new\( *"\K[^"]+", *[^,]+' | sed 's/", */ /'
  )
done
mapfile -t documented_schedule < <(
  awk '
    /^#+ / { inside = ($0 == "### Background Crons") }
    inside && /^\| `/ {
      split($0, cells, "|")
      gsub(/^ +| +$|`/, "", cells[2])
      gsub(/^ +| +$/, "", cells[3])
      if (cells[3] ~ /^[0-9]+[smh]$/) print cells[2] " every " cells[3]
    }
  ' "$readme"
)

if ! diff <(printf '%s\n' "${cron_schedule[@]}" | sort) \
  <(printf '%s\n' "${documented_schedule[@]}" | sort) >&2; then
  fail "the crons in ${readme} are not the ones in src/cron.rs and src/crons.rs"
fi

mapfile -t documented_tools < <(section_rows '### MCP Server')
mapfile -t page_tools < <(
  sed -nE 's/^<p class="call">Looked up with <code>([a-z_]+)<\/code><\/p>$/\1/p' "$site_html"
)
if [ "${#page_tools[@]}" -eq 0 ]; then
  fail "no MCP tools parsed from ${site_html}"
fi
for tool in "${page_tools[@]}"; do
  if ! in_list "$tool" "${documented_tools[@]}"; then
    fail "${site_html} calls ${tool}, which ${readme} does not list under MCP Server"
  fi
done
if ! grep --quiet --extended-regexp '^  hashed_secret cashu_point PRIMARY KEY,$' \
  migrations/*_proofs_and_blind_signatures/up.sql; then
  fail "a coin is no longer the primary key of its row, as ${site_html} says"
fi

mapfile -t documented_nuts < <(section_rows '### Supported NUTs')
nuts_under() {
  awk -v caption="<caption>$1</caption>" '
    $0 == caption { inside = 1 }
    /^<\/table>$/ { inside = 0 }
    inside
  ' "$site_html" | sed -nE 's/^href="[^"]+">([0-9]+)<\/a><\/th>$/\1/p'
}
mapfile -t shown_nuts < <(nuts_under "Works today")
if [ "${shown_nuts[*]}" != "${documented_nuts[*]}" ]; then
  fail "${site_html} shows NUTs ${shown_nuts[*]}, ${readme} lists ${documented_nuts[*]}"
fi
mapfile -t missing_nuts < <(nuts_under "Not yet")
if [ "${#missing_nuts[@]}" -eq 0 ]; then
  fail "no missing NUTs parsed from ${site_html}"
fi
for nut in "${missing_nuts[@]}"; do
  if [ "$nut" != 02 ] && in_list "$nut" "${documented_nuts[@]}"; then
    fail "${site_html} says NUT ${nut} is missing, and ${readme} lists it as supported"
  fi
done
if grep --quiet --extended-regexp '^const VERSION_V3\b' cashu/src/keyset_id.rs; then
  fail "${site_html} says version 3 keys are missing, and cashu/src/keyset_id.rs has them"
fi

mapfile -t announced_nuts < <(
  sed -nE 's/^ {8}\("([0-9]+)", .*\),$/\1/p' handlers/src/rest/keysets.rs
)
if [ "${#announced_nuts[@]}" -eq 0 ]; then
  fail "no NUTs parsed from /v1/info in handlers/src/rest/keysets.rs"
fi
for nut in "${announced_nuts[@]}"; do
  if ! in_list "$(printf '%02d' "$nut")" "${documented_nuts[@]}"; then
    fail "${readme} does not list NUT ${nut}, which /v1/info announces"
  fi
done

mapfile -t routes < <(
  for file in handlers/src/rest.rs handlers/src/rest/*.rs; do
    code_above_tests "$file" | tr '\n' ' ' |
      grep --only-matching --extended-regexp '\.route\( *"[^"]+", *axum::routing::[a-z_]+' |
      sed -E 's/.*"([^"]+)".*::([a-z_]+)$/\U\2\E \1/' || true
  done | sort
)
mapfile -t documented_routes < <(section_rows '### Endpoints' | sort)
if [ "${#routes[@]}" -eq 0 ] || [ "${routes[*]}" != "${documented_routes[*]}" ]; then
  fail "the routes under Endpoints in ${readme} are not the ones in handlers/src/rest"
  diff <(printf '%s\n' "${routes[@]}") <(printf '%s\n' "${documented_routes[@]}") >&2 || true
fi

if [ "$failures" -ne 0 ]; then
  exit 1
fi
