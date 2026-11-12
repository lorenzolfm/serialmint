{ pkgs }:
# Fails on an item of `database::queries` that only the tests use and that isn't behind
# `cfg(feature = "testing")`, as `database::queries` says, so that the build which ships holds none.
# Run from the root of a copy of the workspace, which it edits, as the flake's sandbox is.
#
# `dead_code` sees none of it, as each item is `pub`, and its callers are in other crates. So each
# is probed, as test-only-queries.awk says, and the workspace is checked as it ships: its libraries
# and binaries, and no test, so neither `cfg(test)` nor the feature, which only the tests turn on.
# The compiler then names the probe of each item that is there and of each use of one, wherever it
# is. A use counts unless it is in the item itself, such as a derive's, or in an impl whose header
# names it. An item with no use that counts is taken out, behind `cfg(any())`, and the workspace
# checked again, so that what only it used is found too, until a check finds nothing new.
#
# What the compiler doesn't warn of, it doesn't see. A use under an `expect(deprecated)` is one,
# and the check after the item is taken out fails, saying so. A use that counts and that the build
# needn't make still counts: one in a method, which has no probe of its own, in an impl of another
# type, or in a `pub use` that re-exports the item. So an item that only those use isn't found.
#
# The canaries below go into the copy with it, so that a toolchain that stops giving either probe's
# note fails this, and doesn't pass it with nothing seen: an item that only another uses and its
# own impl names, which nothing uses, one behind the feature, and one that the root package's
# library uses.
pkgs.writeShellApplication {
  name = "test-only-queries";
  runtimeInputs = [
    pkgs.coreutils
    pkgs.findutils
    pkgs.gawk
    pkgs.gnused
    pkgs.jq
  ];
  text = ''
    if [ "$#" -ne 0 ]; then
      echo "usage: test-only-queries, from the root of a copy of the workspace" >&2
      exit 2
    fi
    for file in database/src/queries.rs src/lib.rs; do
      if [ ! -f "$file" ]; then
        echo "test-only-queries: there is no $file here: run it from the root of the workspace" >&2
        exit 2
      fi
    done

    work="$(mktemp --directory)"
    trap 'rm -rf -- "$work"' EXIT

    cat >> database/src/queries.rs <<'EOF'

    #[derive(Debug)]
    pub struct TestOnlyQueriesCanaryRow;

    impl TestOnlyQueriesCanaryRow {
        fn new() -> Self {
            TestOnlyQueriesCanaryRow
        }
    }

    pub fn test_only_queries_canary() -> TestOnlyQueriesCanaryRow {
        TestOnlyQueriesCanaryRow::new()
    }

    #[cfg(feature = "testing")]
    pub fn test_only_queries_gated_canary() {}

    pub fn test_only_queries_used_canary() {}
    EOF
    cat >> src/lib.rs <<'EOF'

    const _: fn() = database::queries::test_only_queries_used_canary;
    EOF

    mapfile -t files < <(
      find database/src \
        \( -path database/src/queries.rs -o -path 'database/src/queries/*.rs' \) -type f |
        LC_ALL=C sort
    )
    wait "$!"
    touch "$work/items" "$work/impls"
    for file in "''${files[@]}"; do
      last="$(wc --lines < "$work/items")"
      gawk --file ${./test-only-queries.awk} -v file="$file" -v items="$work/items" \
        -v impls="$work/impls" -v last="$last" "$file" > "$work/probed"
      cat "$work/probed" > "$file"
    done

    # Each line of what the compiler said, as `exists <id>` for an item that is there, and as
    # `use <id> <file> <line>` for a use of one.
    # shellcheck disable=SC2016 # jq's, as are those below.
    seen='
      select(.reason == "compiler-message") | .message
      | if .code.code == "unfulfilled_lint_expectations" then
          .children[].message | capture("^test-only-queries (?<id>[0-9]+)$") | "exists\t\(.id)"
        elif .code.code == "deprecated" then
          (.message | capture(": test-only-queries (?<id>[0-9]+)$")) as $probe
          | .spans[] | select(.is_primary)
          | "use\t\($probe.id)\t\(.file_name)\t\(.line_start)"
        else empty end
    '
    # shellcheck disable=SC2016
    errors='
      select(.reason == "compiler-message" and .message.level == "error") | .message.rendered
    '
    # Each item that is there and has no use that counts, as `item <id>`, and each impl that names
    # one in its header, as `impl <file> <line>`, from the items, the impls and what the compiler
    # said. An impl's own items are those that its header uses.
    # shellcheck disable=SC2016 # gawk's.
    unused='
      FILENAME == ARGV[1] { file[$1] = $2; start[$1] = $3; end[$1] = $4; next }
      FILENAME == ARGV[2] { impls++; at[impls] = $1; from[impls] = $2; head[impls] = $3
        to[impls] = $4; next }
      $1 == "exists" { exists[$2] = 1; next }
      $1 == "use" { uses++; id[uses] = $2; in_file[uses] = $3; line[uses] = $4 }
      END {
        for (use = 1; use <= uses; use++) {
          for (impl = 1; impl <= impls; impl++) {
            if (in_file[use] == at[impl] && line[use] >= from[impl] && line[use] <= head[impl]) {
              own[impl, id[use]] = 1
            }
          }
        }
        for (use = 1; use <= uses; use++) {
          item = id[use]
          if (in_file[use] == file[item] && line[use] >= start[item] && line[use] <= end[item]) {
            continue
          }
          counts = 1
          for (impl = 1; impl <= impls; impl++) {
            if (in_file[use] == at[impl] && line[use] >= from[impl] && line[use] <= to[impl] \
              && (impl, item) in own) {
              counts = 0
            }
          }
          if (counts) {
            used[item] = 1
          }
        }
        for (item in exists) {
          if (!(item in used)) {
            print "item\t" item
            for (impl = 1; impl <= impls; impl++) {
              if ((impl, item) in own && !(impl in out)) {
                out[impl] = 1
                print "impl\t" at[impl] "\t" from[impl]
              }
            }
          }
        }
      }
    '

    # Each check takes out one item at least, or is the last, so there are at most one more than
    # there are items.
    items="$(wc --lines < "$work/items")"
    touch "$work/found"
    round=1
    while :; do
      if [ "$round" -gt "$((items + 1))" ]; then
        echo "test-only-queries: $round checks, for $items items" >&2
        exit 1
      fi
      status=0
      cargo check --locked --release --workspace --lib --bins --message-format=json \
        > "$work/messages" || status=$?
      if [ "$status" -ne 0 ]; then
        jq --raw-output "$errors" "$work/messages" >&2
        if [ "$round" -gt 1 ]; then
          echo "test-only-queries: the workspace fails without an item it took out, which" \
            "something uses that the compiler doesn't warn of: see above" >&2
        fi
        exit "$status"
      fi
      jq --raw-output "$seen" "$work/messages" > "$work/seen"
      if [ "$round" -eq 1 ]; then
        cp "$work/seen" "$work/first"
      fi

      gawk --field-separator '\t' "$unused" "$work/items" "$work/impls" "$work/seen" \
        > "$work/unused"
      if [ ! -s "$work/unused" ]; then
        break
      fi
      gawk --field-separator '\t' '$1 == "item" { print $2 }' "$work/unused" >> "$work/found"

      # Each behind a `cfg(any())`, in place of its probe's `deprecated`, or of an impl's `cfg`.
      while IFS=$'\t' read -r kind first second; do
        if [ "$kind" = item ]; then
          IFS=$'\t' read -r _ file start _ < <(gawk -v id="$first" '$1 == id' "$work/items")
          line=$((start - 2))
          want="#[deprecated = \"test-only-queries $first\"]"
        else
          file="$first"
          line=$((second - 1))
          want="#[cfg(all())]"
        fi
        if [ "$(sed --quiet "''${line}p" "$file")" != "$want" ]; then
          echo "test-only-queries: $file:$line isn't $want" >&2
          exit 1
        fi
        sed --in-place "''${line}s/.*/#[cfg(any())]/" "$file"
      done < "$work/unused"
      round=$((round + 1))
    done

    # Each item as `<kind> <name>`, and whether the first check saw it there and the last used it.
    gawk --field-separator '\t' '
      FILENAME == ARGV[1] { found[$1] = 1; next }
      FILENAME == ARGV[2] { if ($1 == "exists") { there[$2] = 1 }; next }
      { printf "%s\t%s\t%d\t%s\t%s\n", $1, $2, $5, $6, ($1 in there) ($1 in found) }
    ' "$work/found" "$work/first" "$work/items" > "$work/report"

    # What each canary is: there and found, behind the feature and so not there, and there and
    # used. The flags are the first check's `there` and the found, in that order.
    canaries=(
      "struct TestOnlyQueriesCanaryRow:11"
      "fn test_only_queries_canary:11"
      "fn test_only_queries_gated_canary:00"
      "fn test_only_queries_used_canary:10"
    )
    status=0
    for canary in "''${canaries[@]}"; do
      item="''${canary%:*}"
      want="''${canary##*:}"
      got="$(gawk --field-separator '\t' -v item="$item" '$4 == item { print $5 }' "$work/report")"
      if [ "$got" != "$want" ]; then
        echo "test-only-queries: the canary $item is \"$got\" and not \"$want\" (there, found)," \
          "so the compiler doesn't say what this reads" >&2
        status=1
      fi
    done
    if [ "$status" -ne 0 ]; then
      exit 1
    fi

    gawk --field-separator '\t' '
      $5 == "11" && $4 !~ / (TestOnlyQueriesCanaryRow|test_only_queries_[a-z_]*canary)$/ {
        printf "%s:%d: %s\n", $2, $3, $4
        found = 1
      }
      END { exit found }
    ' "$work/report" >&2 || {
      echo "only the tests use each above: put it behind #[cfg(feature = \"testing\")]" >&2
      exit 1
    }
  '';
}
