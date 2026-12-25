#!/usr/bin/env bash
set -o errexit -o nounset -o pipefail

site_html="${1:-site/index.html}"
runbooks_dir="${2:-docs/runbooks}"
admin_proto="${3:-proto/serialmint/admin/v1/admin.proto}"
site_js="${4:-site/app.js}"
readme="${5:-README.md}"
site_css="${6:-site/styles.css}"
transaction_rs="${7:-database_runtime/src/transaction.rs}"

if [ ! -f "$site_html" ]; then
  echo "missing site file: ${site_html}" >&2
  exit 1
fi

if [ ! -d "$runbooks_dir" ]; then
  echo "missing runbooks directory: ${runbooks_dir}" >&2
  exit 1
fi

if [ ! -f "$admin_proto" ]; then
  echo "missing admin proto: ${admin_proto}" >&2
  exit 1
fi

for file in "$site_js" "$readme" "$site_css" "$transaction_rs"; do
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

shopt -s nullglob
runbooks=("${runbooks_dir}"/*.md)
shopt -u nullglob

if [ "${#runbooks[@]}" -eq 0 ]; then
  fail "no runbook markdown files found under ${runbooks_dir}"
fi

link_prefix='href="https://github.com/lorenzolfm/serialmint/blob/main/docs/runbooks/'
mapfile -t linked_runbooks < <(
  awk -v prefix="$link_prefix" '{
    rest = $0
    while ((start = index(rest, prefix)) > 0) {
      rest = substr(rest, start + length(prefix))
      name = rest
      sub(/[#"].*/, "", name)
      print name
    }
  }' "$site_html"
)

for runbook in "${runbooks[@]}"; do
  name="$(basename "$runbook")"
  if ! in_list "$name" "${linked_runbooks[@]}"; then
    fail "${site_html} does not link to docs/runbooks/${name}"
  fi
done

for name in "${linked_runbooks[@]}"; do
  if [ ! -f "${runbooks_dir}/${name}" ]; then
    fail "${site_html} links to missing runbook docs/runbooks/${name}"
  fi
done

if ! grep --quiet --extended-regexp 'WalletBalance|onchain:read' "$site_html"; then
  fail "${site_html} must mention WalletBalance or onchain:read"
fi

if ! grep --quiet --fixed-strings 'serialmint doctor' "$site_html"; then
  fail "${site_html} must mention serialmint doctor"
fi

readme_has_heading() {
  local heading="$1"
  grep --quiet --extended-regexp "^#+ ${heading}\$" "$readme"
}

heading_anchor() {
  tr '[:upper:]' '[:lower:]' <<< "$1" |
    sed -E 's/[^a-z0-9 -]//g; s/ +/-/g'
}

readme_link_prefix='href="https://github.com/lorenzolfm/serialmint#'
for heading in 'CLI Reference' 'Admin Methods' 'Admin Web Page'; do
  if ! readme_has_heading "$heading"; then
    fail "${readme} is missing heading '${heading}'"
  fi
  anchor="$(heading_anchor "$heading")"
  if ! grep --quiet --fixed-strings "${readme_link_prefix}${anchor}\"" "$site_html"; then
    fail "${site_html} does not link to ${readme} #${anchor}"
  fi
done

mapfile -t head_issues < <(
  awk '
    BEGIN {
      RS = "<"
      app_scripts = 0
    }
    {
      tag = $0
      sub(/>.*/, "", tag)
      lower = tolower(tag)
      if (lower ~ /^script[[:space:]]/ && tag ~ /src=["'\''](\.\/)?app\.js["'\'']/) {
        app_scripts += 1
        if (lower !~ /[[:space:]](defer|async)([[:space:]=]|$)/) {
          print "synchronous app.js script tag"
        }
      }
      loads = (lower ~ /^(script|img|source|iframe|video|audio|image)[[:space:]]/ ||
        (lower ~ /^link[[:space:]]/ && lower !~ /rel=["'\'']canonical["'\'']/))
      if (loads && lower ~ /(src|srcset|href)=["'\''](https?:)?\/\//) {
        print "a resource from another host: <" tag ">"
      }
    }
    END {
      if (app_scripts == 0) {
        print "missing app.js script tag"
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

page_text="$(tr '\n' ' ' < "$site_html" | sed -E 's/<[^>]*>//g; s/[[:space:]]+/ /g')"

page_says() {
  if ! grep --quiet --fixed-strings -- "$1" <<< "$page_text"; then
    fail "${site_html} does not say '$1', which is what the code has"
  fi
}

transaction_code="$(code_above_tests "$transaction_rs")"
if ! grep --quiet --extended-regexp \
  'ISOLATION LEVEL SERIALIZABLE .* NOT DEFERRABLE' <<< "$transaction_code"; then
  fail "${transaction_rs} no longer declares SERIALIZABLE ... NOT DEFERRABLE"
fi
page_says "SERIALIZABLE NOT DEFERRABLE"

if ! grep --quiet --ignore-case --extended-regexp \
  'BLIND_INDEX_KEY[^.]*lookup|lookup[^.]*BLIND_INDEX_KEY' <<< "$page_text"; then
  fail "${site_html} must explain BLIND_INDEX_KEY lookup tags"
fi

if ! grep --quiet --ignore-case --extended-regexp \
  'LND_TLS_CERT[^.]*pin[^.]*DER|DER[^.]*pin[^.]*LND_TLS_CERT' <<< "$page_text"; then
  fail "${site_html} must explain LND_TLS_CERT end-entity DER certificate pinning"
fi

grouped() {
  sed -E ':group; s/^([0-9]+)([0-9]{3})/\1,\2/; t group' <<< "$1"
}

mint_max="$(constant features/src/mint.rs AMOUNT_MAX)"
melt_max="$(constant features/src/melt.rs AMOUNT_MAX)"
if [ "$mint_max" != "$melt_max" ]; then
  fail "the mint and melt maximums differ (${mint_max}, ${melt_max}) but the page gives one"
fi
page_says "up to $(grouped "$mint_max") sat at a time"

denominations="$(constant features/src/keysets.rs DENOMINATION_COUNT)"
page_says "one key for each value, ${denominations} in all"
page_says "from 1 sat up to $(grouped "$((1 << (denominations - 1)))")"

entries() {
  awk -v start="$2" '
    index($0, start) == 1 { inside = 1; next }
    inside && /^\];/ { exit }
    inside && NF { count += 1 }
    END { print count + 0 }
  ' "$1"
}

crons="$(entries src/crons.rs 'pub static CRONS:')"
handlers="$(entries src/messages.rs 'pub static HANDLERS:')"
page_says "cron_and_outbox: ${crons} crons and ${handlers} outbox handlers registered"

refusal_code() {
  number handlers/src/rest/cashu.rs "^ *Self::$1 => ([0-9]+),\$"
}

for refusal in MintingDisabled MeltingDisabled; do
  code="$(refusal_code "$refusal")"
  if ! grep --quiet --fixed-strings "\"code\":${code}}" "$site_js"; then
    fail "${site_js} does not answer with code '${code}' for ${refusal}"
  fi
done

spent_code="$(refusal_code ProofsAlreadySpent)"
page_says "\"code\":${spent_code}}"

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
