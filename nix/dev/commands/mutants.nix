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
        builtins.replaceStrings [ "-" ] [ "_" ] pkgs.stdenv.hostPlatform.rust.rustcTarget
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
      pkgs.sccache
    ]
    ++ lib.optionals pkgs.stdenv.hostPlatform.isLinux [ pkgs.mold ];
  text = ''
    export_build_env() {
      export CARGO_PROFILE_DEV_DEBUG="''${CARGO_PROFILE_DEV_DEBUG:-0}"
      ${linkerEnv}
    }

    if [ "$#" -eq 1 ] && [ "$1" = --warm-cache ]; then
      export_build_env
      unset CARGO_TARGET_DIR
      exec cargo test --no-run --workspace --locked
    fi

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

    mode=scoped
    set_passthrough() {
      if [ "$mode" = scoped ]; then
        mode=passthrough
      fi
    }

    to_nextest=false
    in_place=false
    user_output=
    expect_value=
    stage1_args=()
    stage2_jobs_args=()
    stage2_args=()
    in_diff_stage1_indices=()
    in_diff_stage2_indices=()

    record_in_diff() {
      in_diff_stage1_indices+=("''${#stage1_args[@]}")
      stage1_args+=("$1")
      in_diff_stage2_indices+=("''${#stage2_args[@]}")
      stage2_args+=("$1")
    }

    for arg in "$@"; do
      refuse_nextest "$arg"
      if [ "$to_nextest" = true ]; then
        stage1_args+=("$arg")
        stage2_args+=("$arg")
        continue
      fi

      if [ -n "$expect_value" ]; then
        case "$expect_value" in
          output)
            user_output="$arg"
            stage1_args+=("$arg")
            ;;
          drop)
            stage1_args+=("$arg")
            ;;
          workers)
            stage1_args+=("$arg")
            stage2_jobs_args=(--jobs "$arg")
            ;;
          baseline)
            if [ "$arg" = skip ]; then
              refuse "--baseline skip"
            fi
            stage1_args+=("$arg")
            stage2_args+=("$arg")
            ;;
          line-col)
            if [ "$arg" = false ]; then
              set_passthrough
            fi
            stage1_args+=("$arg")
            stage2_args+=("$arg")
            ;;
          in-diff)
            record_in_diff "$arg"
            ;;
          cargo-arg | cargo-test-arg | keep)
            stage1_args+=("$arg")
            stage2_args+=("$arg")
            ;;
        esac
        expect_value=
        continue
      fi

      case "$arg" in
        --)
          to_nextest=true
          stage1_args+=("$arg")
          stage2_args+=("$arg")
          ;;
        -t | -t* | --timeout | --timeout=* | --minimum-test-timeout | --minimum-test-timeout=* \
          | --config | --config=* | --no-config | --baseline=skip)
          refuse "$arg"
          ;;
        --baseline)
          expect_value=baseline
          stage1_args+=("$arg")
          stage2_args+=("$arg")
          ;;
        --cargo-test-arg=*)
          refuse_nextest "''${arg#--cargo-test-arg=}"
          stage1_args+=("$arg")
          stage2_args+=("$arg")
          ;;
        --cargo-test-arg)
          expect_value=cargo-test-arg
          stage1_args+=("$arg")
          stage2_args+=("$arg")
          ;;
        --cargo-arg=*)
          refuse_nextest "''${arg#--cargo-arg=}"
          stage1_args+=("$arg")
          stage2_args+=("$arg")
          ;;
        --cargo-arg | -C)
          expect_value=cargo-arg
          stage1_args+=("$arg")
          stage2_args+=("$arg")
          ;;
        -C?*)
          value="''${arg#-C}"
          refuse_nextest "''${value#=}"
          stage1_args+=("$arg")
          stage2_args+=("$arg")
          ;;
        -h | --help | --version | --list | --list-files | --completions=* | --emit-schema=* \
          | --Zmutate-file=*)
          mode=info_only
          ;;
        --completions | --emit-schema | --Zmutate-file)
          mode=info_only
          expect_value=keep
          ;;
        --in-place)
          in_place=true
          set_passthrough
          ;;
        --check | --iterate | --test-workspace=* | --test-package=* | --line-col=false)
          set_passthrough
          ;;
        --test-workspace | --test-package)
          set_passthrough
          expect_value=keep
          ;;
        --line-col)
          expect_value=line-col
          stage1_args+=("$arg")
          stage2_args+=("$arg")
          ;;
        -o | --output)
          expect_value=output
          stage1_args+=("$arg")
          ;;
        --output=*)
          user_output="''${arg#--output=}"
          stage1_args+=("$arg")
          ;;
        -o?*)
          value="''${arg#-o}"
          user_output="''${value#=}"
          stage1_args+=("$arg")
          ;;
        -j | --jobs)
          expect_value=workers
          stage1_args+=("$arg")
          ;;
        --jobs=* | -j?*)
          stage1_args+=("$arg")
          stage2_jobs_args=("$arg")
          ;;
        -D | --in-diff)
          expect_value=in-diff
          stage1_args+=(--in-diff)
          stage2_args+=(--in-diff)
          ;;
        --in-diff=*)
          stage1_args+=(--in-diff)
          stage2_args+=(--in-diff)
          record_in_diff "''${arg#--in-diff=}"
          ;;
        -D?*)
          value="''${arg#-D}"
          stage1_args+=(--in-diff)
          stage2_args+=(--in-diff)
          record_in_diff "''${value#=}"
          ;;
        --shard | --sharding | -p | --package | -f | --file | -F | --re)
          expect_value=drop
          stage1_args+=("$arg")
          ;;
        --shard=* | --sharding=* | --package=* | -p?* | --file=* | -f?* | --re=* | -F?*)
          stage1_args+=("$arg")
          ;;
        --cap-lints | --profile | --copy-target | --copy-vcs | --gitignore | -L | --level \
          | --build-timeout | --build-timeout-multiplier | --timeout-multiplier | --test-tool \
          | --jobserver | --jobserver-tasks | --features | -e | --exclude | -E | --exclude-re \
          | --skip-calls | --skip-calls-defaults | --error | -d | --dir | --manifest-path \
          | --annotations | --colors)
          expect_value=keep
          stage1_args+=("$arg")
          stage2_args+=("$arg")
          ;;
        *)
          stage1_args+=("$arg")
          stage2_args+=("$arg")
          ;;
      esac
    done
    for variable in CARGO_MUTANTS_MINIMUM_TEST_TIMEOUT NEXTEST_RETRIES; do
      if [ -n "''${!variable+set}" ]; then
        refuse "$variable"
      fi
    done

    root="$PWD"
    if [ "$mode" = info_only ]; then
      cd "$OLDPWD"
      exec cargo mutants --dir "$root" --workspace "$@"
    fi

    export_build_env
    if [ "$in_place" = false ]; then
      unset CARGO_TARGET_DIR
    fi

    if [ "$mode" = passthrough ]; then
      ${onTestPostgres ''(cd "$OLDPWD" && cargo mutants --dir "$root" --workspace "$@")''}
      exit 0
    fi

    scratch=
    cleanup_scratch() {
      if [ -n "$scratch" ]; then
        rm -rf "$scratch"
      fi
    }
    trap cleanup_scratch EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM

    ensure_scratch() {
      if [ -z "$scratch" ]; then
        scratch="$(mktemp -d "''${TMPDIR:-/tmp}/serialmint-mutants.XXXXXX")"
      fi
    }

    for ((idx = 0; idx < ''${#in_diff_stage1_indices[@]}; idx++)); do
      s1_idx="''${in_diff_stage1_indices[$idx]}"
      s2_idx="''${in_diff_stage2_indices[$idx]}"
      diff_path="''${stage1_args[$s1_idx]}"
      if (
        cd "$OLDPWD" && [ -e "$diff_path" ] && [ ! -f "$diff_path" ] && [ ! -d "$diff_path" ]
      ); then
        ensure_scratch
        diff_copy="$scratch/in-diff-$idx.diff"
        (cd "$OLDPWD" && cat -- "$diff_path") > "$diff_copy"
        stage1_args[s1_idx]="$diff_copy"
        stage2_args[s2_idx]="$diff_copy"
      fi
    done

    listed_count="$(
      cd "$OLDPWD" \
        && cargo mutants --dir "$root" --workspace --list --json "''${stage1_args[@]}" \
        | jq -rs '
          if length == 0 then
            0
          elif length == 1 and (.[0] | type == "array") then
            .[0] | length
          else
            error("expected a JSON array")
          end
        '
    )"
    if [[ ! "$listed_count" =~ ^[0-9]+$ ]]; then
      echo "dev mutants: unexpected --list --json count: $listed_count" >&2
      exit 1
    fi
    if [ "$listed_count" -eq 0 ]; then
      (cd "$OLDPWD" && cargo mutants --dir "$root" --workspace "''${stage1_args[@]}")
      exit 0
    fi

    metadata="$(cargo metadata --manifest-path "$root/Cargo.toml" --no-deps --format-version 1)"

    rdeps_of() {
      jq -r --arg start "$1" '
        .workspace_members as $ws
        | [ .packages[] | select(.id as $id | $ws | index($id)) ] as $pkgs
        | ($pkgs | map(.name)) as $names
        | if ($names | index($start)) == null then
            error("dev mutants: package \($start) is not a workspace member")
          else
            .
          end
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
        | reduce range(0; ($names | length)) as $_ (
            [$start];
            (. + ([ .[] | ($direct_rdeps[.] // [])[] ])) | unique
          )
        | map(select(. != $start))
        | .[]
      ' <<< "$metadata"
    }

    stage2_parallel_mutants_min=4

    run_scoped() {
      local stage1_status=0
      (
        cd "$OLDPWD"
        cargo mutants --dir "$root" --workspace --test-workspace=false "''${stage1_args[@]}"
      ) || stage1_status=$?

      if [ "$stage1_status" -eq 0 ]; then
        return 0
      fi
      if [ "$stage1_status" -ne 2 ]; then
        return "$stage1_status"
      fi

      local effective_output="''${user_output:-''${CARGO_MUTANTS_OUTPUT:-}}"
      local stage1_out_dir
      if [ -n "$effective_output" ]; then
        stage1_out_dir="$(cd "$OLDPWD" && cd -- "$effective_output" && pwd)/mutants.out"
      else
        stage1_out_dir="$root/mutants.out"
      fi
      local stage1_outcomes="$stage1_out_dir/outcomes.json"
      if [ ! -f "$stage1_outcomes" ]; then
        echo "dev mutants: missing stage 1 outcomes at $stage1_outcomes" >&2
        return 1
      fi

      local stage1_counts
      stage1_counts="$(
        jq -r '
          [ .outcomes[] | select(.scenario | type == "object") ] as $mutants
          | [
              ([ $mutants[] | select(.summary == "MissedMutant") ] | length),
              ([ $mutants[]
                | select(.summary != "CaughtMutant"
                    and .summary != "Unviable"
                    and .summary != "MissedMutant") ] | length)
            ] | @tsv
        ' "$stage1_outcomes"
      )"
      local stage1_missed_total stage1_other_failures
      IFS=$'\t' read -r stage1_missed_total stage1_other_failures <<< "$stage1_counts"
      if [ "$stage1_missed_total" -eq 0 ]; then
        echo "dev mutants: stage 1 exited 2 but $stage1_outcomes lists 0 missed mutants" >&2
        return 1
      fi
      if [ "$stage1_other_failures" -ne 0 ]; then
        echo "dev mutants: stage 1 had $stage1_other_failures non-missed failure(s)" >&2
        return 1
      fi

      local missed_pkgs=()
      mapfile -t missed_pkgs < <(
        jq -r '
          [.outcomes[]
            | select((.scenario | type == "object") and .summary == "MissedMutant")
            | .scenario.Mutant.package]
          | unique | .[]
        ' "$stage1_outcomes"
      )
      wait "$!"
      if [ "''${#missed_pkgs[@]}" -eq 0 ]; then
        echo "dev mutants: stage 1 missed mutants named no packages" >&2
        return 1
      fi

      ensure_scratch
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
            | select((.scenario | type == "object")
                and .summary == "MissedMutant"
                and .scenario.Mutant.package == $pkg)
            | .scenario.Mutant.name
          ' "$stage1_outcomes"
        )
        wait "$!"
        local count="''${#missed_names[@]}"
        if [ "$count" -eq 0 ]; then
          echo "dev mutants: stage 1 missed package $pkg listed 0 mutants" >&2
          return 1
        fi
        local rdeps=()
        mapfile -t rdeps < <(rdeps_of "$pkg")
        wait "$!"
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
              | select((.scenario | type == "object")
                  and .summary == "MissedMutant"
                  and .scenario.Mutant.package == $pkg)
              | .scenario.Mutant.file]
            | unique | .[]
          ' "$stage1_outcomes"
        )
        wait "$!"

        local escaped
        while IFS= read -r escaped; do
          filter_args+=(-F "^''${escaped}$")
        done < <(
          jq -r --arg pkg "$pkg" '
            .outcomes[]
            | select((.scenario | type == "object")
                and .summary == "MissedMutant"
                and .scenario.Mutant.package == $pkg)
            | .scenario.Mutant.name
            | gsub("(?<c>[\\\\.+*?()|\\[\\]{}^$])"; "\\\(.c)")
          ' "$stage1_outcomes"
        )
        wait "$!"
      done

      if [ $((final_missed + stage2_expected)) -ne "$stage1_missed_total" ]; then
        echo "dev mutants: stage 1 missed mutant count mismatch" >&2
        return 1
      fi

      if [ "$stage2_expected" -eq 0 ]; then
        return 2
      fi

      local file_args=()
      local missed_path
      while IFS= read -r missed_path; do
        file_args+=(-f "$missed_path")
      done < <(printf '%s\n' "''${!file_set[@]}" | sort)
      wait "$!"

      local test_pkg_names=()
      mapfile -t test_pkg_names < <(printf '%s\n' "''${!rdep_set[@]}" | sort)
      wait "$!"
      local test_pkg_args=()
      local rdep_name
      for rdep_name in "''${test_pkg_names[@]}"; do
        test_pkg_args+=(--test-package "$rdep_name")
      done

      echo "dev mutants: re-testing $stage2_expected surviving mutant(s)" \
        "against: ''${test_pkg_names[*]}"

      local jobs_args=()
      if [ "$stage2_expected" -ge "$stage2_parallel_mutants_min" ]; then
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
      case "$stage2_status" in
        0 | 2 | 3)
          if [ ! -f "$stage2_outcomes" ]; then
            echo "dev mutants: missing stage 2 outcomes at $stage2_outcomes" >&2
            return 1
          fi
          local expected_json="$stage2_root/expected.json"
          jq -R -s 'split("\n") | map(select(length > 0))' \
            "$stage2_expected_names" > "$expected_json"

          local stage2_counts
          stage2_counts="$(
            jq -r --slurpfile expected "$expected_json" '
              ($expected[0]) as $exp
              | [ .outcomes[]
                  | select((.scenario | type == "object")
                      and (.scenario.Mutant.name as $n | $exp | index($n) != null))
                ] as $matched
              | ($exp - ($matched | map(.scenario.Mutant.name))) as $missing
              | [ $matched[] | select(.summary == "CaughtMutant") ] as $caught
              | [ $matched[] | select(.summary == "Unviable") ] as $unviable
              | [ $matched[] | select(.summary == "Timeout") ] as $timeout
              | [ $matched[] | select(.summary == "MissedMutant") ] as $missed
              | [ $matched[]
                  | select(.summary != "CaughtMutant"
                      and .summary != "Unviable"
                      and .summary != "Timeout"
                      and .summary != "MissedMutant")
                ] as $unexpected
              | [
                  ($missing | length),
                  ($unexpected | length),
                  ($caught | length),
                  ($unviable | length),
                  ($timeout | length),
                  ($missed | length)
                ] | @tsv
            ' "$stage2_outcomes"
          )"
          local missing_count unexpected_count stage2_caught stage2_unviable \
            stage2_timeouts still_missed
          IFS=$'\t' read -r missing_count unexpected_count stage2_caught stage2_unviable \
            stage2_timeouts still_missed <<< "$stage2_counts"

          if [ "$missing_count" -ne 0 ]; then
            echo "dev mutants: stage 2 skipped $missing_count expected mutant(s)" >&2
            return 1
          fi
          if [ "$unexpected_count" -ne 0 ]; then
            echo "dev mutants: stage 2 had $unexpected_count unexpected outcome(s)" >&2
            return 1
          fi
          local stage2_accounted=$((
            stage2_caught + stage2_unviable + stage2_timeouts + still_missed
          ))
          if [ "$stage2_accounted" -ne "$stage2_expected" ]; then
            echo "dev mutants: stage 2 outcome count ($stage2_accounted) != $stage2_expected" >&2
            return 1
          fi

          jq -r --slurpfile expected "$expected_json" '
            .outcomes[]
            | select((.scenario | type == "object")
                and .summary == "CaughtMutant"
                and (.scenario.Mutant.name as $n | $expected[0] | index($n) != null))
            | .scenario.Mutant.name
          ' "$stage2_outcomes" >> "$stage1_out_dir/caught.txt"
          jq -r --slurpfile expected "$expected_json" '
            .outcomes[]
            | select((.scenario | type == "object")
                and .summary == "Unviable"
                and (.scenario.Mutant.name as $n | $expected[0] | index($n) != null))
            | .scenario.Mutant.name
          ' "$stage2_outcomes" >> "$stage1_out_dir/unviable.txt"
          jq -r --slurpfile expected "$expected_json" '
            .outcomes[]
            | select((.scenario | type == "object")
                and .summary == "Timeout"
                and (.scenario.Mutant.name as $n | $expected[0] | index($n) != null))
            | .scenario.Mutant.name
          ' "$stage2_outcomes" >> "$stage1_out_dir/timeout.txt"
          jq -r --slurpfile expected "$expected_json" '
            .outcomes[]
            | select((.scenario | type == "object")
                and .summary == "MissedMutant"
                and (.scenario.Mutant.name as $n | $expected[0] | index($n) != null))
            | .scenario.Mutant.name
          ' "$stage2_outcomes" >> "$remaining_missed"
          mv "$remaining_missed" "$stage1_out_dir/missed.txt"

          final_missed=$((final_missed + still_missed))
          if [ "$stage2_timeouts" -ne 0 ]; then
            return 3
          fi
          if [ "$final_missed" -ne 0 ]; then
            return 2
          fi
          return 0
          ;;
        *)
          return "$stage2_status"
          ;;
      esac
    }

    ${onTestPostgres "run_scoped"}
  '';
}
