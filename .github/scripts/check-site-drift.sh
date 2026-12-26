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

number() {
  local value
  value="$(sed -nE "s/$2/\1/p" "$1" | tr -d _)"
  if [[ ! "$value" =~ ^[0-9]+$ ]]; then
    echo "site drift: no single number matches '$2' in $1" >&2
    exit 1
  fi
  printf '%s\n' "$value"
}

constant() {
  number "$1" "^[a-z ]*const $2: [a-z0-9]+ = ([0-9_]+);\$"
}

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
page_says "Every transaction runs at SERIALIZABLE, reads too"
attempts_max="$(constant "$transaction_rs" ATTEMPTS_MAX)"
page_says "up to ${attempts_max} attempts in all"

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
page_says "The tests race ${racers} real swaps of one coin, and 1 gets through"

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
page_says "There are ${#cron_schedule[@]} crons"

if ! diff <(printf '%s\n' "${cron_schedule[@]}" | sort) \
  <(printf '%s\n' "${documented_schedule[@]}" | sort) >&2; then
  fail "the crons in ${readme} are not the ones in src/cron.rs and src/crons.rs"
fi

mapfile -t documented_tools < <(section_rows '### MCP Server')
page_says "There are ${#documented_tools[@]} tools, and all of them read"
mapfile -t page_tools < <(
  sed -nE 's/^<p class="call"><code>([a-z_]+)<\/code><\/p>$/\1/p' "$site_html"
)
if [ "${#page_tools[@]}" -eq 0 ]; then
  fail "no MCP tools parsed from ${site_html}"
fi
for tool in "${page_tools[@]}"; do
  if ! in_list "$tool" "${documented_tools[@]}"; then
    fail "${site_html} calls ${tool}, which ${readme} does not list under MCP Server"
  fi
done
mapfile -t page_members < <(
  awk '/<div class="answer">/ { inside = 1 } inside; /<\/pre>/ { inside = 0 }' "$site_html" |
    grep --only-matching --perl-regexp '"\K[a-z_]+(?=":)' | sort --unique
)
if [ "${#page_members[@]}" -eq 0 ]; then
  fail "no members of an MCP answer parsed from ${site_html}"
fi
answers_rs="handlers/src/mcp/tools/answers.rs"
for member in "${page_members[@]}"; do
  if ! grep --quiet --extended-regexp "^        ${member}: " "$answers_rs"; then
    fail "${site_html} shows ${member} in an MCP answer, which ${answers_rs} does not have"
  fi
done

refusal_code() {
  number handlers/src/rest/cashu.rs "^ *Self::$1 => ([0-9]+),\$"
}

spent_code="$(refusal_code ProofsAlreadySpent)"
page_says "{\"detail\":\"proofs already spent\",\"code\":${spent_code}}"

if ! grep --quiet --extended-regexp '^  hashed_secret cashu_point PRIMARY KEY,$' \
  migrations/*_proofs_and_blind_signatures/up.sql; then
  fail "a coin is no longer the primary key of its row, as ${site_html} says"
fi

mapfile -t documented_nuts < <(section_rows '### Supported NUTs')
page_nuts="$(sed -nE 's/.*NUT 00 to ([0-9]+), ([0-9, ]+) and ([0-9]+).*/\1 \2 \3/p' \
  <<< "$page_text" | tr -d ,)"
read -r -a page_numbers <<< "$page_nuts"
if [ "${#page_numbers[@]}" -eq 0 ]; then
  fail "no list of NUTs parsed from ${site_html}"
else
  mapfile -t shown_nuts < <(
    seq -f %02g 0 "${page_numbers[0]}"
    printf '%s\n' "${page_numbers[@]:1}"
  )
  if [ "${shown_nuts[*]}" != "${documented_nuts[*]}" ]; then
    fail "${site_html} shows NUTs ${shown_nuts[*]}, ${readme} lists ${documented_nuts[*]}"
  fi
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
