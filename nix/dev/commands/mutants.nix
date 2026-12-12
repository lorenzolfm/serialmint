{
  pkgs,
  buildTools,
  testTools,
  onTestPostgres,
  localTestPostgres,
  ...
}:
let
  inherit (pkgs) lib;

  linkerEnv = lib.optionalString pkgs.stdenv.hostPlatform.isLinux (
    let
      target = lib.toUpper (
        builtins.replaceStrings [ "-" ] [ "_" ] pkgs.stdenv.targetPlatform.rust.rustcTarget
      );
      variable = "CARGO_TARGET_${target}_RUSTFLAGS";
    in
    ''
      if [ -n "''${${variable}:-}" ]; then
        export ${variable}="''${${variable}} -C link-arg=-fuse-ld=mold"
      else
        export ${variable}="-C link-arg=-fuse-ld=mold"
      fi
    ''
  );
in
{
  name = "mutants";
  usage = "[args...]";
  help = "cargo mutants on nextest; --in-diff <file> takes only the lines of a diff";
  tools =
    buildTools
    ++ testTools
    ++ [
      localTestPostgres
      pkgs.cargo-mutants
      pkgs.git
      pkgs.jq
    ]
    ++ lib.optionals pkgs.stdenv.hostPlatform.isLinux [ pkgs.mold ];
  text = ''
    refuse() {
      echo "dev mutants: $1 is refused, as the flake checks .cargo/mutants.toml's timeout" >&2
      exit 2
    }
    refuse_nextest() {
      case "$1" in
        --retries | --retries=* | --config-file | --config-file=* | --tool-config-file \
          | --tool-config-file=*)
          refuse "$1"
          ;;
      esac
    }

    to_nextest=false
    previous=
    info_only=false
    passthrough=false
    user_output=
    expect_value=
    stage2_jobs_args=()
    stage2_args=()

    for arg in "$@"; do
      refuse_nextest "$arg"
      if [ "$to_nextest" = true ]; then
        stage2_args+=("$arg")
        previous="$arg"
        continue
      fi

      if [ -n "$expect_value" ]; then
        case "$expect_value" in
          output) user_output="$arg" ;;
          drop) ;;
          workers) stage2_jobs_args=(--jobs "$arg") ;;
          line-col)
            if [ "$arg" = false ]; then
              passthrough=true
            fi
            stage2_args+=("$arg")
            ;;
          cargo-arg)
            stage2_args+=(--cargo-arg "$arg")
            ;;
        esac
        expect_value=
        previous="$arg"
        continue
      fi

      case "$arg" in
        --)
          to_nextest=true
          stage2_args+=("$arg")
          ;;
        -t | -t* | --timeout | --timeout=* | --minimum-test-timeout | --minimum-test-timeout=* \
          | --config | --config=* | --no-config | --baseline=skip)
          refuse "$arg"
          ;;
        skip)
          if [ "$previous" = --baseline ]; then refuse "--baseline skip"; fi
          stage2_args+=("$arg")
          ;;
        --cargo-test-arg=*)
          refuse_nextest "''${arg#--cargo-test-arg=}"
          stage2_args+=("$arg")
          ;;
        --cargo-arg=*)
          refuse_nextest "''${arg#--cargo-arg=}"
          stage2_args+=("$arg")
          ;;
        --cargo-arg | -C)
          expect_value=cargo-arg
          ;;
        -C?*)
          value="''${arg#-C}"
          refuse_nextest "''${value#=}"
          stage2_args+=("$arg")
          ;;
        -h | --help | --version | --list | --list-files | --completions | --completions=* \
          | --emit-schema | --emit-schema=* | --Zmutate-file | --Zmutate-file=*)
          info_only=true
          ;;
        --check | --iterate | --in-place | --test-workspace | --test-workspace=* \
          | --test-package | --test-package=* | --line-col=false)
          passthrough=true
          ;;
        --line-col)
          expect_value=line-col
          stage2_args+=("$arg")
          ;;
        -o | --output)
          expect_value=output
          ;;
        --output=*)
          user_output="''${arg#--output=}"
          ;;
        -o?*)
          user_output="''${arg#-o}"
          ;;
        -j | --jobs)
          expect_value=workers
          ;;
        --jobs=*)
          stage2_jobs_args=("$arg")
          ;;
        -j?*)
          stage2_jobs_args=("$arg")
          ;;
        --shard | --sharding | -p | --package | -f | --file | -F | --re)
          expect_value=drop
          ;;
        --shard=* | --sharding=* | --package=* | -p?* | --file=* | -f?* | --re=* | -F?*)
          ;;
        *)
          stage2_args+=("$arg")
          ;;
      esac
      previous="$arg"
    done
    for variable in CARGO_MUTANTS_MINIMUM_TEST_TIMEOUT NEXTEST_RETRIES; do
      if [ -n "''${!variable+set}" ]; then
        refuse "$variable"
      fi
    done

    root="$PWD"
    if [ "$info_only" = true ]; then
      cd "$OLDPWD"
      exec cargo mutants --dir "$root" --workspace "$@"
    fi

    export CARGO_PROFILE_DEV_DEBUG="''${CARGO_PROFILE_DEV_DEBUG:-0}"
    ${linkerEnv}

    if [ "$passthrough" = true ]; then
      ${onTestPostgres ''(cd "$OLDPWD" && cargo mutants --dir "$root" --workspace "$@")''}
      exit 0
    fi

    listed="$(cd "$OLDPWD" && cargo mutants --dir "$root" --workspace --list --json "$@")"
    mapfile -t mutated_pkgs < <(jq -r '[.[].package] | unique | .[]' <<< "$listed")
    if [ "''${#mutated_pkgs[@]}" -eq 0 ]; then
      (cd "$OLDPWD" && cargo mutants --dir "$root" --workspace "$@")
      exit 0
    fi

    metadata="$(cargo metadata --manifest-path "$root/Cargo.toml" --no-deps --format-version 1)"

    rdeps_of() {
      jq -r --arg start "$1" '
        .workspace_members as $ws
        | [ .packages[] | select(.id as $id | $ws | index($id)) ] as $pkgs
        | ($pkgs | map(.name)) as $names
        | (reduce $pkgs[] as $p ({};
            . + { ($p.name): (
              [ $p.dependencies[]
                | select(.path != null)
                | .name
                | select(. as $n | $names | index($n))
              ] | unique
            ) }
          )) as $deps
        | (reduce $names[] as $n ({}; . + { ($n): [] })) as $empty
        | (reduce ($deps | to_entries[]) as $e ($empty;
            reduce $e.value[] as $d (.;
              if $d != $e.key then .[$d] += [$e.key] else . end
            )
          )) as $direct_rdeps
        | def visit($seen; $queue):
            if ($queue | length) == 0 then $seen
            else
              ($queue[0]) as $cur
              | ($queue[1:]) as $rest
              | (($direct_rdeps[$cur] // [])
                  | map(select(. as $x | ($seen | index($x)) == null))) as $next
              | visit($seen + $next; $rest + $next)
            end;
        visit([$start]; [$start]) | map(select(. != $start)) | unique | .[]
      ' <<< "$metadata"
    }

    unset CARGO_TARGET_DIR
    scratch="$(mktemp -d "''${TMPDIR:-/tmp}/cashu-mint-mutants.XXXXXX")"
    trap 'rm -rf "$scratch"' EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM

    run_scoped() {
      local stage1_status=0
      (
        cd "$OLDPWD"
        cargo mutants --dir "$root" --workspace --test-workspace=false "$@"
      ) || stage1_status=$?

      if [ "$stage1_status" -eq 0 ]; then
        return 0
      fi
      if [ "$stage1_status" -ne 2 ]; then
        return "$stage1_status"
      fi

      local stage1_out_dir
      if [ -n "$user_output" ]; then
        stage1_out_dir="$(cd "$OLDPWD" && cd -- "$user_output" && pwd)/mutants.out"
      else
        stage1_out_dir="$root/mutants.out"
      fi
      local stage1_outcomes="$stage1_out_dir/outcomes.json"

      local missed_pkgs=()
      mapfile -t missed_pkgs < <(
        jq -r '
          [.outcomes[] | select(.summary == "MissedMutant") | .scenario.Mutant.package]
          | unique | .[]
        ' "$stage1_outcomes"
      )

      local stage2_root="$scratch/stage2"
      mkdir "$stage2_root"
      local remaining_missed="$stage2_root/missed.txt"
      : > "$remaining_missed"
      local final_missed=0
      local stage2_pkgs=()
      local stage2_expected=0
      local stage2_expected_names="$stage2_root/expected.txt"
      : > "$stage2_expected_names"
      local filter_args=()
      local -A rdep_set=()
      local -A file_set=()
      local pkg
      for pkg in "''${missed_pkgs[@]}"; do
        local missed_names=()
        mapfile -t missed_names < <(
          jq -r --arg pkg "$pkg" '
            .outcomes[]
            | select(.summary == "MissedMutant" and .scenario.Mutant.package == $pkg)
            | .scenario.Mutant.name
          ' "$stage1_outcomes"
        )
        local count="''${#missed_names[@]}"
        local rdeps=()
        mapfile -t rdeps < <(rdeps_of "$pkg")
        if [ "''${#rdeps[@]}" -eq 0 ]; then
          printf '%s\n' "''${missed_names[@]}" >> "$remaining_missed"
          final_missed=$((final_missed + count))
          continue
        fi

        stage2_pkgs+=(-p "$pkg")
        stage2_expected=$((stage2_expected + count))
        printf '%s\n' "''${missed_names[@]}" >> "$stage2_expected_names"
        local rdep
        for rdep in "''${rdeps[@]}"; do
          rdep_set["$rdep"]=1
        done

        local missed_file
        while IFS= read -r missed_file; do
          file_set["$missed_file"]=1
        done < <(
          jq -r --arg pkg "$pkg" '
            [.outcomes[]
              | select(.summary == "MissedMutant" and .scenario.Mutant.package == $pkg)
              | .scenario.Mutant.file]
            | unique | .[]
          ' "$stage1_outcomes"
        )

        local escaped
        while IFS= read -r escaped; do
          filter_args+=(-F "^''${escaped}$")
        done < <(
          jq -r --arg pkg "$pkg" '
            .outcomes[]
            | select(.summary == "MissedMutant" and .scenario.Mutant.package == $pkg)
            | .scenario.Mutant.name
            | gsub("(?<c>[\\\\.+*?()|\\[\\]{}^$])"; "\\\(.c)")
          ' "$stage1_outcomes"
        )
      done

      if [ "$stage2_expected" -eq 0 ]; then
        return 2
      fi

      local file_args=()
      local missed_path
      while IFS= read -r missed_path; do
        file_args+=(-f "$missed_path")
      done < <(printf '%s\n' "''${!file_set[@]}" | sort)

      local test_pkg_names=()
      mapfile -t test_pkg_names < <(printf '%s\n' "''${!rdep_set[@]}" | sort)
      local test_pkg_args=()
      local rdep_name
      for rdep_name in "''${test_pkg_names[@]}"; do
        test_pkg_args+=(--test-package "$rdep_name")
      done

      echo "dev mutants: re-testing $stage2_expected surviving mutant(s)" \
        "against: ''${test_pkg_names[*]}"

      local jobs_args=()
      if [ "$stage2_expected" -ge 4 ]; then
        jobs_args=("''${stage2_jobs_args[@]}")
      else
        jobs_args=(--jobs 1)
      fi

      local stage2_out="$stage2_root/out"
      mkdir "$stage2_out"
      local stage2_status=0
      (
        cd "$OLDPWD"
        cargo mutants --dir "$root" --workspace "''${stage2_pkgs[@]}" --test-workspace=false \
          "''${test_pkg_args[@]}" "''${jobs_args[@]}" --output "$stage2_out" \
          "''${file_args[@]}" "''${filter_args[@]}" "''${stage2_args[@]}"
      ) || stage2_status=$?

      local stage2_dir="$stage2_out/mutants.out"
      local stage2_outcomes="$stage2_dir/outcomes.json"
      if [ "$stage2_status" -eq 0 ] || [ "$stage2_status" -eq 2 ]; then
        local expected_json="$stage2_root/expected.json"
        jq -R -s 'split("\n") | map(select(length > 0))' "$stage2_expected_names" > "$expected_json"
        local missing_count
        missing_count="$(
          jq -r --slurpfile expected "$expected_json" '
            ($expected[0] - [
              .outcomes[]
              | select(.scenario | type == "object")
              | .scenario.Mutant.name
            ]) | length
          ' "$stage2_outcomes"
        )"
        if [ "$missing_count" -ne 0 ]; then
          echo "dev mutants: stage 2 skipped $missing_count expected mutant(s)" >&2
          return 1
        fi

        jq -r --slurpfile expected "$expected_json" '
          .outcomes[]
          | select(.summary == "CaughtMutant" and (.scenario.Mutant.name as $n
              | $expected[0] | index($n) != null))
          | .scenario.Mutant.name
        ' "$stage2_outcomes" >> "$stage1_out_dir/caught.txt"
        jq -r --slurpfile expected "$expected_json" '
          .outcomes[]
          | select(.summary == "Unviable" and (.scenario.Mutant.name as $n
              | $expected[0] | index($n) != null))
          | .scenario.Mutant.name
        ' "$stage2_outcomes" >> "$stage1_out_dir/unviable.txt"
        jq -r --slurpfile expected "$expected_json" '
          .outcomes[]
          | select(.summary == "Timeout" and (.scenario.Mutant.name as $n
              | $expected[0] | index($n) != null))
          | .scenario.Mutant.name
        ' "$stage2_outcomes" >> "$stage1_out_dir/timeout.txt"
        jq -r --slurpfile expected "$expected_json" '
          .outcomes[]
          | select(.summary == "MissedMutant" and (.scenario.Mutant.name as $n
              | $expected[0] | index($n) != null))
          | .scenario.Mutant.name
        ' "$stage2_outcomes" >> "$remaining_missed"
        mv "$remaining_missed" "$stage1_out_dir/missed.txt"

        local still_missed
        still_missed="$(
          jq -r --slurpfile expected "$expected_json" '
            [.outcomes[]
              | select(.summary == "MissedMutant" and (.scenario.Mutant.name as $n
                  | $expected[0] | index($n) != null))]
            | length
          ' "$stage2_outcomes"
        )"
        final_missed=$((final_missed + still_missed))
      elif [ "$stage2_status" -ne 0 ]; then
        return "$stage2_status"
      fi

      if [ "$final_missed" -ne 0 ]; then
        return 2
      fi
      return 0
    }

    ${onTestPostgres ''run_scoped "$@"''}
  '';
}
