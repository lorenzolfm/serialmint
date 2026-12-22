#!/usr/bin/env bash
set -o errexit -o nounset -o pipefail

site_html="${1:-site/index.html}"
runbooks_dir="${2:-docs/runbooks}"
admin_proto="${3:-proto/serialmint/admin/v1/admin.proto}"
site_js="${4:-site/app.js}"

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

if [ ! -f "$site_js" ]; then
  echo "missing site script: ${site_js}" >&2
  exit 1
fi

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

mapfile -t head_issues < <(
  awk '
    BEGIN {
      RS = "<"
      app_scripts = 0
      font_links = 0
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
      is_stylesheet = (lower ~ /^link[[:space:]]/ && lower ~ /rel=["'\'']stylesheet["'\'']/)
      if (is_stylesheet && tag ~ /fonts\.googleapis\.com\/css/) {
        font_links += 1
      }
    }
    END {
      if (app_scripts == 0) {
        print "missing app.js script tag"
      }
      if (font_links > 1) {
        printf "multiple Google Fonts stylesheet links (%d)\n", font_links
      }
    }
  ' "$site_html"
)
wait "$!"

for issue in "${head_issues[@]}"; do
  fail "${site_html} has ${issue}"
done

theme_key="$(sed -nE 's/^ *const THEME_STORAGE_KEY = "([^"]+)";$/\1/p' "$site_js")"
theme_dark="$(sed -nE 's/^ *\[THEMES\.DARK\]: .*[{ ]color: "([^"]+)".*$/\1/p' "$site_js")"
theme_light="$(sed -nE 's/^ *\[THEMES\.LIGHT\]: .*[{ ]color: "([^"]+)".*$/\1/p' "$site_js")"

if [ -z "$theme_key" ] || [ -z "$theme_dark" ] || [ -z "$theme_light" ]; then
  fail "no theme storage key or theme colors parsed from ${site_js}"
else
  for snippet in \
    "localStorage.getItem(\"${theme_key}\")" \
    "stored === \"light\" ? \"${theme_light}\" : \"${theme_dark}\""; do
    if ! grep --quiet --fixed-strings -- "$snippet" "$site_html"; then
      fail "${site_html} inline theme script does not match ${site_js}: expected ${snippet}"
    fi
  done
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
  ResolvePendingMelt
  GetSolvency
  GetControls
  SetControls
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

for rpc in "${tracked_rpcs[@]}"; do
  if ! in_list "$rpc" "${proto_rpcs[@]}"; then
    fail "tracked RPC ${rpc} is missing from ${admin_proto}"
  fi
  if ! grep --quiet --fixed-strings --word-regexp "$rpc" "$site_html"; then
    fail "${site_html} does not mention tracked admin RPC ${rpc}"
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

if [ "$failures" -ne 0 ]; then
  exit 1
fi
