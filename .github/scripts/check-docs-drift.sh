#!/usr/bin/env bash
set -o errexit -o nounset -o pipefail
export LC_ALL=C

failures=0

fail() {
  echo "docs drift: $1" >&2
  failures=$((failures + 1))
}

parsed() {
  if [ -z "$2" ]; then
    echo "docs drift: found no $1: update check-docs-drift.sh if they moved" >&2
    exit 1
  fi
}

lines() {
  printf '%s\n' "$@"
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

readme_rows() {
  awk -v heading="$1" '
    /^#+ / {
      if ($0 == heading) {
        inside = 1
      } else if (index($0, " ") <= index(heading, " ")) {
        inside = 0
      }
    }
    inside && /^\| `/ { print }
  ' README.md
}

first_cells() {
  cut --delimiter '`' --fields 2
}

help_text() {
  awk -v name="$1:" '
    $1 == "const" && $2 == name { inside = 1; next }
    inside && /^";$/ { exit }
    inside { print }
  ' src/commands.rs
}

root_help="$(help_text ROOT_HELP)"
parsed "ROOT_HELP in src/commands.rs" "$root_help"
admin_help="$(help_text ADMIN_HELP)"
parsed "ADMIN_HELP in src/commands.rs" "$admin_help"

process_only_variables=(
  SERIALMINT_ADMIN_ENDPOINT
  SERIALMINT_ADMIN_CA_CERT
  SERIALMINT_ADMIN_SESSION
  XDG_RUNTIME_DIR
  HOME
)

rejected_variables=(
  OTEL_EXPORTER_OTLP_TRACES_HEADERS
  OTEL_EXPORTER_OTLP_LOGS_HEADERS
  OTEL_EXPORTER_OTLP_METRICS_HEADERS
)

prose_variables=(
  ALLOW_TRACKED_DEV_KEYS
)

variables_without_default=(
  ALLOW_TRACKED_DEV_KEYS
  DATABASE_URL
  DATABASE_TLS_CERT
  PODS_MAX
  DB_POOL_PUBLIC_MAX
  DB_POOL_ADMIN_MAX
  DB_POOL_OUTBOX_MAX
  DB_POOL_CRONS_MAX
  LND_PAY_MACAROON
  MCP_SOCKET
  MINT_LIABILITIES_MAX
  MINT_NAME
  MINT_DESCRIPTION
  MINT_DESCRIPTION_LONG
  MINT_CONTACT
  MINT_MOTD
  MINT_ICON_URL
  MINT_URLS
  MINT_TOS_URL
  SERIALMINT_COMMIT
)

environment="$(code_above_tests src/environment.rs | tr '\n' ' ')"
literals="$(grep --only-matching --perl-regexp \
  '(?<!env!\()"\K[A-Z][A-Z0-9_]*[A-Z0-9](?=")' <<< "$environment" || true)"
parsed "variables in src/environment.rs" "$literals"
prefixes="$(grep --only-matching --perl-regexp \
  'quote_endpoint_limits\( *"\K[A-Z_]+(?=")' <<< "$environment" || true)"
parsed "rate limit prefixes in src/environment.rs" "$prefixes"
suffixes="$(grep --only-matching --perl-regexp \
  '"\{prefix\}\K[A-Z_]+(?=")' <<< "$environment" || true)"
parsed "rate limit suffixes in src/environment.rs" "$suffixes"
variables="$(
  only_first "$literals" "$prefixes"
  while IFS= read -r prefix; do
    while IFS= read -r suffix; do
      echo "${prefix}${suffix}"
    done <<< "$suffixes"
  done <<< "$prefixes"
)"

variable_rows="$(readme_rows '## Environment Variables' | first_cells |
  grep --extended-regexp '^[A-Z][A-Z0-9_]*$' || true)"
parsed "variables under Environment Variables in README.md" "$variable_rows"
each_missing "$variable_rows" "$variables" \
  "is under Environment Variables in README.md, but src/environment.rs doesn't read it"

without_row="$(only_first "$variables" "$variable_rows")"
excused="$(lines "${process_only_variables[@]}" "${rejected_variables[@]}" "${prose_variables[@]}")"
each_missing "$without_row" "$excused" \
  "is read by src/environment.rs, but no table under Environment Variables in README.md has it"
each_missing "$excused" "$without_row" \
  "needs no README.md row in check-docs-drift.sh, but it has one or nothing reads it"

env_keys="$(sed --quiet --regexp-extended 's/^([A-Z_][A-Z0-9_]*)=.*/\1/p' .env)"
parsed "variables in .env" "$env_keys"
without_default="$(only_first "$variables" "$env_keys")"
excused="$(lines "${process_only_variables[@]}" "${rejected_variables[@]}" \
  "${variables_without_default[@]}")"
each_missing "$without_default" "$excused" \
  "is read by src/environment.rs, but .env has no default and check-docs-drift.sh doesn't excuse it"
each_missing "$excused" "$without_default" \
  "needs no .env default in check-docs-drift.sh, but it has one or nothing reads it"

for variable in "${process_only_variables[@]}" "${prose_variables[@]}"; do
  if ! grep --quiet --fixed-strings --word-regexp -- "$variable" README.md; then
    fail "${variable} is read by src/environment.rs, but README.md doesn't name it"
  fi
done
for variable in "${process_only_variables[@]}"; do
  if ! grep --quiet --fixed-strings --word-regexp -- "$variable" <<< "$admin_help"; then
    fail "${variable} is read by src/environment.rs, but serialmint admin --help doesn't name it"
  fi
done

protobuf_packages=(
  serialmint.v1
  serialmint.admin.v1
)

names="$(grep --recursive --no-filename --only-matching --perl-regexp --include='*.rs' \
  '"\Kserialmint(\.[a-z0-9_]+)+(?=")' src ./*/src || true)"
metrics="$(only_first "$names" "$(lines "${protobuf_packages[@]}")")"
parsed "serialmint.* metrics in the source" "$metrics"
metric_rows="$(readme_rows '#### Metrics' | first_cells | grep '^serialmint_' || true)"
parsed "serialmint_* metrics under Metrics in README.md" "$metric_rows"
documented_metrics=""
while IFS= read -r metric; do
  exported="${metric//./_}"
  if row="$(grep --extended-regexp "^${exported}(_seconds|_sat)?(_total)?\$" \
    <<< "$metric_rows")"; then
    documented_metrics+="${row}"$'\n'
  else
    fail "${metric} is in the source, but no ${exported}* is under Metrics in README.md"
  fi
done <<< "$metrics"
each_missing "$metric_rows" "$documented_metrics" \
  "is under Metrics in README.md, but the source names no such metric"

number_words=(
  zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen
  sixteen seventeen eighteen nineteen twenty
)

crons="$(for file in src/cron.rs src/crons.rs; do
  code_above_tests "$file" | tr '\n' ' ' |
    grep --only-matching --perl-regexp 'Cron::new\( *"\K[^"]+' || true
done)"
parsed "crons in src/cron.rs and src/crons.rs" "$crons"
cron_rows="$(readme_rows '### Background Crons' | first_cells | grep --invert-match '\.' || true)"
parsed "crons under Background Crons in README.md" "$cron_rows"
each_missing "$crons" "$cron_rows" \
  "is a cron in the source, but isn't under Background Crons in README.md"
each_missing "$cron_rows" "$crons" \
  "is under Background Crons in README.md, but isn't a cron in the source"
cron_help="$(awk '
  /^Keys:$/ { inside = 1; next }
  inside && /^$/ { exit }
  inside { print $1 }
' src/commands.rs)"
parsed "crons under Keys in src/commands.rs" "$cron_help"
each_missing "$crons" "$cron_help" \
  "is a cron in the source, but serialmint admin crons --help doesn't list it"
each_missing "$cron_help" "$crons" \
  "is in serialmint admin crons --help, but isn't a cron in the source"

cron_count="$(sort --unique <<< "$crons" | wc --lines)"
scheduled_count="$(awk '
  /^pub static CRONS:/ { inside = 1; next }
  inside && /^\];/ { exit }
  inside && NF { count += 1 }
  END { if (count) print count }
' src/crons.rs)"
parsed "entries of CRONS in src/crons.rs" "$scheduled_count"
built_in_count="$(sed --quiet --regexp-extended \
  's/^const BUILT_IN_COUNT: usize = ([0-9]+);$/\1/p' src/cron.rs)"
parsed "BUILT_IN_COUNT in src/cron.rs" "$built_in_count"
registered_count="$((scheduled_count + built_in_count))"
if [ "$cron_count" -ne "$registered_count" ]; then
  fail "parsed ${cron_count} cron names, but the source registers ${registered_count} crons"
fi

counted="$(tr --squeeze-repeats '\n' ' ' < README.md | grep --only-matching --perl-regexp \
  "\b($(IFS='|' && echo "${number_words[*]}"))(?= (\[?background crons|static keys))" || true)"
parsed "number of background crons in README.md" "$counted"
each_missing "$counted" "${number_words[$cron_count]:-}" \
  "background crons is what README.md counts, but the source has ${cron_count}"

checks="$(for file in src/doctor.rs src/readiness.rs; do
  code_above_tests "$file" | grep --only-matching --perl-regexp '\bname: "\K[a-z_]+(?=")' || true
done | sort --unique)"
parsed "doctor checks in src/doctor.rs and src/readiness.rs" "$checks"
while IFS= read -r check; do
  if ! grep --quiet --fixed-strings -- "\`${check}\`" README.md; then
    fail "${check} is a serialmint doctor check, but README.md doesn't name it"
  fi
done <<< "$checks"

actions_not_in_summaries=(
  "controls set"
  "permissions methods"
  "totp enrol"
  "totp confirm"
  "totp remove"
)

subcommands="$(
  code_above_tests src/commands.rs |
    grep --only-matching --perl-regexp '"serialmint admin \K[a-z-]+( [a-z-]+)?(?= --help")' || true
  code_above_tests src/commands.rs | awk '
    /^  serialmint admin [a-z-]+/ { group = $3 }
    /^Subcommands:$/ { inside = 1; next }
    /^$/ { inside = 0 }
    inside { print group, $1 }
  '
)"
parsed "admin subcommands in src/commands.rs" "$subcommands"
each_missing "$(lines "${actions_not_in_summaries[@]}")" "$subcommands" \
  "is excused in check-docs-drift.sh, but isn't an admin subcommand"
groups="$(cut --delimiter ' ' --fields 1 <<< "$subcommands" | sort --unique)"
actions="$(grep ' ' <<< "$subcommands" | sort --unique || true)"
parsed "actions of admin subcommands in src/commands.rs" "$actions"

subcommand_rows="$(
  {
    readme_rows '### Direct-Database Subcommands'
    readme_rows '### gRPC Operator Subcommands'
  } | sed 's/^| .serialmint admin /| `/' | grep --invert-match '^| .serialmint. ' || true
)"
parsed "admin subcommands in README.md" "$subcommand_rows"
documented_groups="$(first_cells <<< "$subcommand_rows" | cut --delimiter ' ' --fields 1)"
each_missing "$groups" "$documented_groups" \
  "is an admin subcommand, but no Subcommands table in README.md has it"
each_missing "$documented_groups" "$groups" \
  "is in a Subcommands table in README.md, but isn't an admin subcommand"

check_summary() {
  local command="$1" help="$2" group="$3" word="$4" summary
  summary="$(grep --extended-regexp "^  (admin )?${group} " <<< "$help" || true)"
  if [ -z "$summary" ]; then
    fail "${group} is an admin subcommand, but ${command} doesn't list it"
  elif ! grep --quiet --ignore-case --fixed-strings --word-regexp -- "$word" <<< "$summary"; then
    fail "${group} can ${word}, but its line in ${command} doesn't say so"
  fi
}

while IFS= read -r group; do
  check_summary "serialmint --help" "$root_help" "$group" "$group"
  check_summary "serialmint admin --help" "$admin_help" "$group" "$group"
done <<< "$groups"

summarized="$(only_first "$actions" "$(lines "${actions_not_in_summaries[@]}")")"
while read -r group action; do
  check_summary "serialmint --help" "$root_help" "$group" "${action%%-*}"
  check_summary "serialmint admin --help" "$admin_help" "$group" "${action%%-*}"
done <<< "$summarized"

while read -r group action; do
  row="$(grep "^| \`${group}[\` ]" <<< "$subcommand_rows" || true)"
  if [ -n "$row" ] && ! grep --quiet --extended-regexp "[^a-z-]${action}([^a-z-]|\$)" \
    <<< "$row"; then
    fail "${group} ${action} is an admin subcommand, but its Subcommands row in README.md omits it"
  fi
done <<< "$actions"

if [ "$failures" -ne 0 ]; then
  exit 1
fi
