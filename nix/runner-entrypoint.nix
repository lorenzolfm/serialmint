{
  pkgs,
  systems,
}:
pkgs.writeShellApplication {
  name = "garimpo-job-run";
  runtimeInputs = [
    pkgs.coreutils
    pkgs.findutils
    pkgs.gnugrep
  ]
  ++ pkgs.lib.optional pkgs.stdenv.hostPlatform.isLinux pkgs.acl;
  excludeShellChecks = [ "SC2329" ];
  text = ''
    umask 077

    readonly SEGMENT_BYTES_MAX=255
    readonly PATH_BYTES_MAX=4096
    readonly CRASH_KIND_BYTES_MAX=9
    readonly SHA256_HEX_LEN=64
    readonly LOG_TAIL_BYTES_MAX=1048576
    readonly CRASH_ARTIFACTS_MAX=4096
    readonly CORPUS_FILES_MAX=100000
    readonly CORPUS_MERGE_CHUNK_SIZE=256
    readonly CORPUS_MERGE_COPY_PROCS=4
    readonly MUTATION_DIFFS_MAX=100000
    readonly MUTATION_DIFF_DEPTH_MAX=4
    readonly WAIT_INTERRUPTS_MAX=1024
    readonly FUZZ_MERGE_RESERVE_MAX_SECONDS=30
    readonly FUZZ_CHILD_GRACE_MIN_SECONDS=2
    readonly FUZZ_CHILD_GRACE_MAX_SECONDS=15
    readonly FUZZ_KILL_GRACE_MIN_SECONDS=2
    readonly FUZZ_KILL_GRACE_MAX_SECONDS=5
    readonly FUZZ_MERGE_MARGIN_SECONDS=15
    readonly LIBFUZZER_INTERRUPTED_EXIT=72
    readonly CHILD_TERM_GRACE_POLLS=50
    readonly SNAPSHOT_FIRST_SECONDS=1
    readonly SNAPSHOT_MAX_SECONDS=32

    die() {
      local code="$1"
      shift
      printf 'garimpo-job-run: %s\n' "$*" >&2
      exit "$code"
    }

    validate_segment() {
      local LC_ALL=C
      local name="$1" value="$2"
      [ -n "$name" ] || die 1 "internal invariant: empty segment name"
      if [ -z "$value" ]; then
        die 64 "$name must not be empty"
      fi
      if [ "''${#value}" -gt "$SEGMENT_BYTES_MAX" ]; then
        die 64 "$name exceeds $SEGMENT_BYTES_MAX bytes"
      fi
      if [[ "$value" == *".."* ]] || [[ "$value" == *"/"* ]] || [[ "$value" == *"\\"* ]]; then
        die 64 "$name contains forbidden path characters: $value"
      fi
      if [[ "$value" =~ [[:space:][:cntrl:]] ]]; then
        die 64 "$name contains whitespace or control characters"
      fi
      if [[ ! "$value" =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]]; then
        die 64 "$name is not a valid path segment: $value"
      fi
      [ "''${#value}" -ge 1 ] || die 1 "internal invariant: empty validated segment"
      [ "''${#value}" -le "$SEGMENT_BYTES_MAX" ] ||
        die 1 "internal invariant: segment exceeds max bytes"
    }

    normalize_abs_dir() {
      local LC_ALL=C
      local name="$1" value="$2"
      [ -n "$name" ] || die 1 "internal invariant: empty directory variable name"
      if [ -z "$value" ]; then
        die 64 "$name must not be empty"
      fi
      if [ "''${#value}" -gt "$PATH_BYTES_MAX" ]; then
        die 64 "$name exceeds $PATH_BYTES_MAX bytes"
      fi
      if [[ "$value" != /* ]]; then
        die 64 "$name must be an absolute path: $value"
      fi
      if [[ "$value" =~ [[:space:][:cntrl:]] ]] || [[ "$value" == *"\\"* ]]; then
        die 64 "$name contains whitespace, control characters, or backslashes"
      fi
      if [[ "$value" == *"//"* ]]; then
        die 64 "$name contains empty segments: $value"
      fi
      if [ "$value" = "/" ]; then
        die 64 "$name must not be /"
      fi
      if [[ "$value" == */ ]]; then
        value="''${value%/}"
      fi
      if [ -z "$value" ] || [ "$value" = "/" ]; then
        die 64 "$name must not be /"
      fi
      case "$value/" in
        *"/../"* | *"/./"*)
          die 64 "$name contains traversal segments: $value"
          ;;
      esac
      [[ "$value" == /* ]] || die 1 "internal invariant: normalized path is not absolute"
      [[ "$value" != */ ]] || die 1 "internal invariant: normalized path ends with /"
      printf '%s' "$value"
    }

    reject_overlapping_dirs() {
      local left_name="$1" left="$2" right_name="$3" right="$4"
      [[ "$left" == /* ]] || die 1 "internal invariant: left path is not absolute"
      [[ "$right" == /* ]] || die 1 "internal invariant: right path is not absolute"
      if [ "$left" = "$right" ] || [[ "$left" == "$right/"* ]] ||
        [[ "$right" == "$left/"* ]]; then
        die 64 "$left_name ($left) and $right_name ($right) must not overlap"
      fi
    }

    validate_positive_int() {
      local LC_ALL=C
      local name="$1" value="$2"
      [ -n "$name" ] || die 1 "internal invariant: empty integer variable name"
      if [[ ! "$value" =~ ^[1-9][0-9]*$ ]] || [ "''${#value}" -gt 9 ]; then
        die 64 "$name must be a positive integer: $value"
      fi
      [ "$value" -ge 1 ] || die 1 "internal invariant: integer not positive"
    }

    validate_fuzz_commit() {
      local LC_ALL=C
      local target_name="$1" value="$2" max_crash_name_len
      [ -n "$target_name" ] || die 1 "internal invariant: empty target name"
      if [[ ! "$value" =~ ^[0-9a-fA-F]{7,40}$ ]]; then
        die 64 "GARIMPO_COMMIT_SHA must be 7-40 hex characters for fuzz runs: $value"
      fi
      max_crash_name_len=$((
        ''${#target_name} + 1 + ''${#value} + 1 + CRASH_KIND_BYTES_MAX + 1 + SHA256_HEX_LEN
      ))
      if [ "$max_crash_name_len" -gt "$SEGMENT_BYTES_MAX" ]; then
        die 64 "target and commit exceed maximum crash filename length ($SEGMENT_BYTES_MAX bytes)"
      fi
      printf '%s' "''${value,,}"
    }

    is_cargo_mutants_cmd() {
      [ "$#" -ge 2 ] && { [ "$1" = "cargo" ] || [[ "$1" == */cargo ]]; } && [ "$2" = "mutants" ]
    }

    reject_fuzzer_override() {
      local arg
      for arg in "$@"; do
        case "$arg" in
          -artifact_prefix | -artifact_prefix=* | -exact_artifact_path | -exact_artifact_path=* \
            | -max_total_time | -max_total_time=*)
            die 64 "do not pass $arg; garimpo-job-run manages budget and artifact_prefix"
            ;;
        esac
      done
    }

    reject_output_override() {
      local arg
      for arg in "$@"; do
        case "$arg" in
          --) return 0 ;;
          -o | -o* | --output | --output=*)
            die 64 "do not pass $arg; garimpo-job-run manages --output"
            ;;
        esac
      done
    }

    verify_no_symlink_ancestors() {
      local current="$1" rel="$2" segment
      local -a segments=()
      if [ -L "$current" ]; then
        die 1 "refusing symlink directory component: $current"
      fi
      IFS='/' read -r -a segments <<< "$rel"
      for segment in "''${segments[@]}"; do
        [ -n "$segment" ] || continue
        current="$current/$segment"
        if [ -L "$current" ]; then
          die 1 "refusing symlink directory component: $current"
        fi
      done
    }

    ensure_diff_dir() {
      local dir="$1" relative="$2" depth
      [ -d "$dir" ] && [ ! -L "$dir" ] || die 1 "invalid report directory: $dir"
      [[ "$relative" == diff/* ]] || die 1 "invalid diff path: $relative"
      for ((depth = 0; depth < MUTATION_DIFF_DEPTH_MAX; depth++)); do
        dir="$dir/''${relative%%/*}"
        relative="''${relative#*/}"
        if [ -L "$dir" ]; then
          die 1 "refusing symlink output directory: $dir"
        fi
        if [ ! -d "$dir" ]; then
          mkdir -- "$dir"
          if [ -n "$worker_uid" ]; then
            setfacl -P --set "u::rwx,u:$worker_uid:--x,g::---,o::---" -- "$dir"
          fi
        fi
        [[ "$relative" == */* ]] || return 0
      done
      die 1 "mutation diff path exceeds depth limit"
    }

    ATOMIC_COPY_SEQ=0
    active_stage_dir=""

    atomic_copy() {
      local src="$1" dst="$2" dst_dir tmp_dst
      [ -n "$src" ] || die 1 "internal invariant: atomic_copy empty source"
      [ -n "$dst" ] || die 1 "internal invariant: atomic_copy empty destination"
      [[ "$dst" == /* ]] || die 1 "internal invariant: atomic_copy destination not absolute"
      if [ -L "$src" ] || [ ! -f "$src" ]; then
        die 1 "refusing to copy symlink or non-regular source: $src"
      fi
      if [ -L "$dst" ] || [ -d "$dst" ]; then
        die 1 "refusing to overwrite symlink or directory destination: $dst"
      fi
      dst_dir="''${dst%/*}"
      [ -d "$dst_dir" ] && [ ! -L "$dst_dir" ] || die 1 "invalid output directory: $dst_dir"
      case "$3" in
        worker | private) ;;
        *) die 1 "invalid output access: $3" ;;
      esac
      ATOMIC_COPY_SEQ=$((ATOMIC_COPY_SEQ + 1))
      tmp_dst="$dst_dir/.tmp.$$.$ATOMIC_COPY_SEQ"
      if [ -n "$worker_uid" ] || [ -e "$tmp_dst" ] || [ -L "$tmp_dst" ]; then
        tmp_dst="$(mktemp "$dst_dir/.tmp.XXXXXX")"
      fi
      if ! cp --no-dereference -- "$src" "$tmp_dst"; then
        rm --force -- "$tmp_dst"
        return 1
      fi
      if [ -L "$tmp_dst" ] || [ ! -f "$tmp_dst" ]; then
        rm --force -- "$tmp_dst"
        die 1 "refusing symlink or non-regular file after copy: $src"
      fi
      if [ -n "$worker_uid" ] && [ "$3" = worker ]; then
        if ! setfacl -P --set "u::rw-,u:$worker_uid:r--,g::---,o::---" -- "$tmp_dst"; then
          rm --force -- "$tmp_dst"
          die 1 "cannot grant worker read access to $dst"
        fi
      fi
      if ! mv --force --no-target-directory -- "$tmp_dst" "$dst"; then
        rm --force -- "$tmp_dst"
        return 1
      fi
      if [ -L "$dst" ] || [ ! -f "$dst" ]; then
        die 1 "internal invariant: atomic_copy destination invalid after rename: $dst"
      fi
    }

    classify_log_tail() {
      local LC_ALL=C
      local log_file="$1"
      if [ -s "$log_file" ]; then
        if grep --text --quiet --fixed-strings 'panicked at ' -- "$log_file"; then
          printf 'panic'
          return 0
        fi
        if grep --text --quiet --fixed-strings 'ERROR: AddressSanitizer:' -- "$log_file" ||
          grep --text --quiet --fixed-strings 'SUMMARY: AddressSanitizer:' -- "$log_file" ||
          grep --text --quiet --fixed-strings 'runtime error:' -- "$log_file"; then
          printf 'asan'
          return 0
        fi
        if grep --text --quiet --fixed-strings \
          'ERROR: libFuzzer: out-of-memory' -- "$log_file" ||
          grep --text --quiet --fixed-strings \
            'SUMMARY: libFuzzer: out-of-memory' -- "$log_file"; then
          printf 'oom'
          return 0
        fi
        if grep --text --quiet --fixed-strings 'ERROR: libFuzzer: timeout' -- "$log_file" ||
          grep --text --quiet --fixed-strings 'SUMMARY: libFuzzer: timeout' -- "$log_file" ||
          grep --text --quiet --extended-regexp \
            '^[[:space:]]*ALARM: working on the last Unit' -- "$log_file"; then
          printf 'timeout'
          return 0
        fi
        if grep --text --quiet --fixed-strings 'ERROR: LeakSanitizer:' -- "$log_file" ||
          grep --text --quiet --fixed-strings 'SUMMARY: LeakSanitizer:' -- "$log_file"; then
          printf 'leak'
          return 0
        fi
      fi
      printf 'crash'
    }

    harvest_crashes() {
      local LC_ALL=C
      local crash_dir="$1" dest_dir="$2" log_file="$3"
      local entry artifact base sha kind log_fallback dest_name dest_path
      local list_file hashes_file count=0
      [ -d "$crash_dir" ] && [ ! -L "$crash_dir" ] ||
        die 1 "internal invariant: invalid crash_dir: $crash_dir"
      [ -d "$dest_dir" ] && [ ! -L "$dest_dir" ] ||
        die 1 "internal invariant: invalid crashes dest_dir: $dest_dir"
      list_file="$(mktemp "$run_tmp/crashes-list.XXXXXX")"
      hashes_file="$(mktemp "$run_tmp/crashes-hashes.XXXXXX")"
      find -P "$crash_dir" -maxdepth 1 -type f ! -name '.*' -print0 |
        head --zero-terminated --lines="$((CRASH_ARTIFACTS_MAX + 1))" |
        LC_ALL=C sort --zero-terminated > "$list_file"
      if [ -s "$list_file" ]; then
        log_fallback="$(classify_log_tail "$log_file")"
        xargs --null --no-run-if-empty sha256sum --zero -- < "$list_file" > "$hashes_file"
        while IFS= read -r -d "" entry; do
          count=$((count + 1))
          if [ "$count" -gt "$CRASH_ARTIFACTS_MAX" ]; then
            die 1 "crash artifact count exceeds limit ($CRASH_ARTIFACTS_MAX)"
          fi
          sha="''${entry%%  *}"
          artifact="''${entry#*  }"
          if [[ ! "$sha" =~ ^[0-9a-f]{64}$ ]]; then
            die 1 "internal invariant: invalid sha256 digest: $sha"
          fi
          if [ -L "$artifact" ] || [ ! -f "$artifact" ]; then
            die 1 "refusing to hash symlink or non-regular file: $artifact"
          fi
          base="''${artifact##*/}"
          case "$base" in
            oom-*) kind="oom" ;;
            timeout-*) kind="timeout" ;;
            leak-*) kind="leak" ;;
            slow-unit-* | slow_unit-*) kind="slow_unit" ;;
            *) kind="$log_fallback" ;;
          esac
          case "$kind" in
            panic | asan | oom | timeout | leak | slow_unit | crash) ;;
            *)
              die 1 "internal invariant: unexpected crash kind: $kind"
              ;;
          esac
          dest_name="''${target}-''${commit}-''${kind}-''${sha}"
          if [ "''${#dest_name}" -gt "$SEGMENT_BYTES_MAX" ]; then
            die 1 "crash filename exceeds $SEGMENT_BYTES_MAX bytes: $dest_name"
          fi
          dest_path="$dest_dir/$dest_name"
          if [ -L "$dest_path" ] || { [ -e "$dest_path" ] && [ ! -f "$dest_path" ]; }; then
            die 1 "destination path is not a regular file: $dest_path"
          fi
          if [ ! -f "$dest_path" ]; then
            atomic_copy "$artifact" "$dest_path" worker
          fi
        done < "$hashes_file"
      fi
      rm --force -- "$list_file" "$hashes_file"
    }

    publish_corpus_chunk() {
      local LC_ALL=C
      local dest_dir="$1" chunk_file="$2" stage_dir i
      local -n _publish_srcs="$3" _publish_shas="$4"
      [ -d "$dest_dir" ] && [ ! -L "$dest_dir" ] ||
        die 1 "internal invariant: invalid corpus dest_dir: $dest_dir"
      [ -n "$chunk_file" ] || die 1 "internal invariant: empty corpus chunk_file"
      [ "''${#_publish_srcs[@]}" -gt 0 ] ||
        die 1 "internal invariant: empty corpus chunk"
      [ "''${#_publish_srcs[@]}" -le "$CORPUS_MERGE_CHUNK_SIZE" ] ||
        die 1 "internal invariant: corpus chunk exceeds limit ($CORPUS_MERGE_CHUNK_SIZE)"
      [ "''${#_publish_srcs[@]}" -eq "''${#_publish_shas[@]}" ] ||
        die 1 "internal invariant: corpus chunk array length mismatch"
      stage_dir="$(mktemp --directory "$dest_dir/.stage.XXXXXX")"
      active_stage_dir="$stage_dir"
      if [ -n "$worker_uid" ]; then
        if ! setfacl -P --remove-default -- "$stage_dir"; then
          rm --recursive --force -- "$stage_dir"
          active_stage_dir=""
          die 1 "cannot clear default ACL on corpus staging directory: $stage_dir"
        fi
      fi
      for ((i = 0; i < ''${#_publish_srcs[@]}; i++)); do
        printf '%s\0%s\0' "''${_publish_srcs[i]}" "$stage_dir/''${_publish_shas[i]}"
      done > "$chunk_file"
      if ! xargs --null --no-run-if-empty --max-args=2 --max-procs="$CORPUS_MERGE_COPY_PROCS" \
        cp --no-dereference --no-preserve=mode,ownership -- < "$chunk_file"; then
        rm --recursive --force -- "$stage_dir"
        active_stage_dir=""
        die 1 "failed to copy corpus chunk into staging directory: $stage_dir"
      fi
      if find -P "$stage_dir" -mindepth 1 \( -type l -o ! -type f \) \
        -print -quit | grep --quiet .; then
        rm --recursive --force -- "$stage_dir"
        active_stage_dir=""
        die 1 "refusing symlink or non-regular file after corpus copy: $stage_dir"
      fi
      if ! find -P "$stage_dir" -mindepth 1 -maxdepth 1 -type f -print0 |
        xargs --null --no-run-if-empty mv --force --target-directory="$dest_dir" --; then
        rm --recursive --force -- "$stage_dir"
        active_stage_dir=""
        die 1 "failed to publish corpus chunk into $dest_dir"
      fi
      if ! rmdir -- "$stage_dir"; then
        rm --recursive --force -- "$stage_dir"
        active_stage_dir=""
        die 1 "internal invariant: corpus staging directory not empty after move: $stage_dir"
      fi
      active_stage_dir=""
    }

    merge_corpus() {
      local LC_ALL=C
      local work_dir="$1" dest_dir="$2" deadline="''${3:-}"
      local entry input sha dest_path list_file hashes_file chunk_file
      local count=0 copied=0 chunk_count=0
      local -A seen_sha=()
      local chunk_srcs=() chunk_shas=()
      [ -d "$work_dir" ] && [ ! -L "$work_dir" ] ||
        die 1 "internal invariant: invalid work_dir: $work_dir"
      [ -d "$dest_dir" ] && [ ! -L "$dest_dir" ] ||
        die 1 "internal invariant: invalid corpus dest_dir: $dest_dir"
      list_file="$(mktemp "$run_tmp/corpus-list.XXXXXX")"
      hashes_file="$(mktemp "$run_tmp/corpus-hashes.XXXXXX")"
      chunk_file="$(mktemp "$run_tmp/corpus-chunk.XXXXXX")"
      find -P "$work_dir" -mindepth 1 -maxdepth 4 \( -name '.*' -prune \) \
        -o \( -type f -print0 \) |
        head --zero-terminated --lines="$((CORPUS_FILES_MAX + 1))" |
        LC_ALL=C sort --zero-terminated > "$list_file"
      if [ -s "$list_file" ]; then
        xargs --null --no-run-if-empty sha256sum --zero -- < "$list_file" > "$hashes_file"
        while IFS= read -r -d "" entry; do
          count=$((count + 1))
          if [ "$count" -gt "$CORPUS_FILES_MAX" ]; then
            die 1 "discovered corpus file count exceeds limit ($CORPUS_FILES_MAX)"
          fi
          sha="''${entry%%  *}"
          input="''${entry#*  }"
          if [[ ! "$sha" =~ ^[0-9a-f]{64}$ ]]; then
            die 1 "internal invariant: invalid sha256 digest: $sha"
          fi
          if [ -L "$input" ] || [ ! -f "$input" ]; then
            die 1 "refusing to hash symlink or non-regular file: $input"
          fi
          dest_path="$dest_dir/$sha"
          if [ -L "$dest_path" ] || { [ -e "$dest_path" ] && [ ! -f "$dest_path" ]; }; then
            die 1 "destination path is not a regular file: $dest_path"
          fi
          if [ -n "''${seen_sha[$sha]:-}" ]; then
            continue
          fi
          seen_sha["$sha"]=1
          if [ ! -f "$dest_path" ]; then
            if [ -n "$deadline" ] && [ "$SECONDS" -ge "$deadline" ]; then
              printf 'garimpo-job-run: corpus merge stopped at deadline after %d new files\n' \
                "$copied" >&2
              chunk_srcs=()
              chunk_shas=()
              chunk_count=0
              break
            fi
            chunk_srcs+=("$input")
            chunk_shas+=("$sha")
            chunk_count=$((chunk_count + 1))
            if [ "$chunk_count" -ge "$CORPUS_MERGE_CHUNK_SIZE" ]; then
              publish_corpus_chunk "$dest_dir" "$chunk_file" chunk_srcs chunk_shas
              copied=$((copied + chunk_count))
              chunk_srcs=()
              chunk_shas=()
              chunk_count=0
            fi
          fi
        done < "$hashes_file"
        if [ "$chunk_count" -gt 0 ]; then
          if [ -n "$deadline" ] && [ "$SECONDS" -ge "$deadline" ]; then
            printf 'garimpo-job-run: corpus merge stopped at deadline after %d new files\n' \
              "$copied" >&2
          else
            publish_corpus_chunk "$dest_dir" "$chunk_file" chunk_srcs chunk_shas
            copied=$((copied + chunk_count))
          fi
        fi
      fi
      rm --force -- "$list_file" "$hashes_file" "$chunk_file"
    }

    copy_mutation_outputs() {
      local LC_ALL=C
      local out_root="$1" report_dir="$2"
      local src_dir="" diff_file rel_path rel_dir list_file validated_list stage_dir
      local src_parent dst_parent count=0
      local -A target_dirs=()
      [ -d "$out_root" ] && [ ! -L "$out_root" ] ||
        die 1 "internal invariant: invalid mutants out_root: $out_root"
      [ -d "$report_dir" ] && [ ! -L "$report_dir" ] ||
        die 1 "internal invariant: invalid report_dir: $report_dir"
      if [ -L "$out_root/mutants.out" ]; then
        die 1 "refusing symlink mutation output directory: $out_root/mutants.out"
      fi
      if [ -d "$out_root/mutants.out" ] && [ -e "$out_root/mutants.out/outcomes.json" ]; then
        src_dir="$out_root/mutants.out"
      elif [ -e "$out_root/outcomes.json" ]; then
        src_dir="$out_root"
      elif [ -d "$out_root/mutants.out" ]; then
        src_dir="$out_root/mutants.out"
      else
        src_dir="$out_root"
      fi

      if [ -L "$src_dir/mutants.json" ]; then
        die 1 "refusing symlink mutation inventory: $src_dir/mutants.json"
      fi
      if [ -f "$src_dir/mutants.json" ]; then
        atomic_copy "$src_dir/mutants.json" "$report_dir/mutants.json" worker
      fi
      if [ -L "$src_dir/diff" ]; then
        die 1 "refusing symlink mutation diff directory: $src_dir/diff"
      fi

      validated_list="$(mktemp "$run_tmp/validated-diffs.XXXXXX")"
      if [ -d "$src_dir/diff" ]; then
        list_file="$(mktemp "$run_tmp/diff-list.XXXXXX")"
        find -P "$src_dir/diff" -mindepth 1 -maxdepth "$MUTATION_DIFF_DEPTH_MAX" \
          \( -name '.*' -prune \) \
          -o \( -type f -print0 \) |
          head --zero-terminated --lines="$((MUTATION_DIFFS_MAX + 1))" |
          LC_ALL=C sort --zero-terminated > "$list_file"
        while IFS= read -r -d "" diff_file; do
          count=$((count + 1))
          if [ "$count" -gt "$MUTATION_DIFFS_MAX" ]; then
            die 1 "mutation diff count exceeds limit ($MUTATION_DIFFS_MAX)"
          fi
          if [ -L "$diff_file" ] || [ ! -f "$diff_file" ]; then
            die 1 "refusing to copy symlink or non-regular source: $diff_file"
          fi
          rel_path="''${diff_file#"$src_dir"/}"
          if [ -z "$rel_path" ] || [ "$rel_path" = "$diff_file" ] ||
            [[ "$rel_path" == /* ]] || [[ "$rel_path" == *".."* ]]; then
            die 1 "internal invariant: unsafe diff relative path: $rel_path"
          fi
          rel_dir="''${rel_path%/*}"
          if [ -z "''${target_dirs[$rel_dir]:-}" ]; then
            ensure_diff_dir "$report_dir" "$rel_path"
            target_dirs["$rel_dir"]=1
          fi
          if [ -L "$report_dir/$rel_path" ] ||
            { [ -e "$report_dir/$rel_path" ] && [ ! -f "$report_dir/$rel_path" ]; }; then
            die 1 "destination path is not a regular file: $report_dir/$rel_path"
          fi
          printf '%s\0' "$rel_path"
        done < "$list_file" >> "$validated_list"
        rm --force -- "$list_file"
      fi

      list_file="$(mktemp "$run_tmp/top-diff-list.XXXXXX")"
      find -P "$src_dir" -maxdepth 1 -type f ! -name '.*' -name '*.diff' -print0 |
        head --zero-terminated --lines="$((MUTATION_DIFFS_MAX + 1))" |
        LC_ALL=C sort --zero-terminated > "$list_file"
      while IFS= read -r -d "" diff_file; do
        count=$((count + 1))
        if [ "$count" -gt "$MUTATION_DIFFS_MAX" ]; then
          die 1 "mutation diff count exceeds limit ($MUTATION_DIFFS_MAX)"
        fi
        if [ -L "$diff_file" ] || [ ! -f "$diff_file" ]; then
          die 1 "refusing to copy symlink or non-regular source: $diff_file"
        fi
        rel_path="''${diff_file#"$src_dir"/}"
        if [ -z "$rel_path" ] || [ "$rel_path" = "$diff_file" ] ||
          [[ "$rel_path" == /* ]] || [[ "$rel_path" == *".."* ]]; then
          die 1 "internal invariant: unsafe top-level diff path: $rel_path"
        fi
        if [ -L "$report_dir/$rel_path" ] ||
          { [ -e "$report_dir/$rel_path" ] && [ ! -f "$report_dir/$rel_path" ]; }; then
          die 1 "destination path is not a regular file: $report_dir/$rel_path"
        fi
        target_dirs["."]=1
        printf '%s\0' "$rel_path"
      done < "$list_file" >> "$validated_list"
      rm --force -- "$list_file"

      if [ -s "$validated_list" ]; then
        stage_dir="$(mktemp --directory "$report_dir/.stage.XXXXXX")"
        active_stage_dir="$stage_dir"
        if [ -n "$worker_uid" ]; then
          if ! setfacl -P --remove-default -- "$stage_dir"; then
            rm --recursive --force -- "$stage_dir"
            active_stage_dir=""
            die 1 "cannot clear default ACL on mutation staging directory: $stage_dir"
          fi
        fi
        if ! (
          cd -- "$src_dir"
          xargs --null --no-run-if-empty \
            cp --no-dereference --no-preserve=mode,ownership --parents \
              --target-directory="$stage_dir" -- < "$validated_list"
        ); then
          rm --recursive --force -- "$stage_dir"
          active_stage_dir=""
          die 1 "failed to stage mutation diffs into $stage_dir"
        fi
        if find -P "$stage_dir" -mindepth 1 \
          \( -type l -o \( ! -type f -a ! -type d \) \) \
          -print -quit | grep --quiet .; then
          rm --recursive --force -- "$stage_dir"
          active_stage_dir=""
          die 1 "refusing symlink or non-regular file after diff copy: $stage_dir"
        fi
        if [ -n "$worker_uid" ]; then
          if ! find -P "$stage_dir" -type f -print0 |
            xargs --null --no-run-if-empty \
              setfacl -P --set "u::rw-,u:$worker_uid:r--,g::---,o::---" --; then
            rm --recursive --force -- "$stage_dir"
            active_stage_dir=""
            die 1 "cannot grant worker read access to staged mutation diffs"
          fi
        fi
        for rel_dir in "''${!target_dirs[@]}"; do
          if [ "$rel_dir" = "." ]; then
            src_parent="$stage_dir"
            dst_parent="$report_dir"
          else
            src_parent="$stage_dir/$rel_dir"
            dst_parent="$report_dir/$rel_dir"
          fi
          if ! find -P "$src_parent" -mindepth 1 -maxdepth 1 -type f -print0 |
            xargs --null --no-run-if-empty mv --force --target-directory="$dst_parent" --; then
            rm --recursive --force -- "$stage_dir"
            active_stage_dir=""
            die 1 "failed to publish mutation diffs into $dst_parent"
          fi
        done
        if find -P "$stage_dir" -mindepth 1 ! -type d -print -quit | grep --quiet .; then
          rm --recursive --force -- "$stage_dir"
          active_stage_dir=""
          die 1 "internal invariant: staged mutation diffs remained after move: $stage_dir"
        fi
        rm --recursive --force -- "$stage_dir"
        active_stage_dir=""
      fi
      rm --force -- "$validated_list"

      if [ -L "$src_dir/missed.txt" ]; then
        die 1 "refusing symlink mutation output: $src_dir/missed.txt"
      fi
      if [ -f "$src_dir/missed.txt" ]; then
        atomic_copy "$src_dir/missed.txt" "$report_dir/missed.txt" private
      fi
      if [ -L "$src_dir/outcomes.json" ]; then
        die 1 "refusing symlink mutation output: $src_dir/outcomes.json"
      fi
      if [ -f "$src_dir/outcomes.json" ]; then
        atomic_copy "$src_dir/outcomes.json" "$report_dir/outcomes.json" worker
      fi
    }

    snapshot_json() {
      local src="$1" dst="$2" staged="$run_tmp/snapshot.json"
      if [ -L "$src" ] || [ ! -f "$src" ]; then
        return 0
      fi
      if ! cp --no-dereference -- "$src" "$staged" 2>/dev/null; then
        rm --force -- "$staged"
        return 0
      fi
      if tail --lines=1 -- "$staged" \
        | grep --text --quiet --extended-regexp '^([[{].*)?[]}]$'; then
        atomic_copy "$staged" "$dst" worker
      fi
      rm --force -- "$staged"
    }

    snapshot_mutation_outputs() {
      local LC_ALL=C
      local src_dir="$1/mutants.out" report_dir="$2"
      local list_file unseen_file diff_file base dst_path stage_dir find_status count=0
      [ -d "$report_dir" ] && [ ! -L "$report_dir" ] ||
        die 1 "internal invariant: invalid snapshot report_dir: $report_dir"
      if [ -L "$src_dir" ] || [ ! -f "$src_dir/outcomes.json" ]; then
        return 0
      fi
      if [ ! -f "$report_dir/mutants.json" ]; then
        snapshot_json "$src_dir/mutants.json" "$report_dir/mutants.json"
      fi
      if [ -d "$src_dir/diff" ] && [ ! -L "$src_dir/diff" ]; then
        if [ -L "$report_dir/diff" ]; then
          die 1 "refusing symlink output directory: $report_dir/diff"
        fi
        list_file="$(mktemp "$run_tmp/snapshot-list.XXXXXX")"
        unseen_file="$(mktemp "$run_tmp/snapshot-unseen.XXXXXX")"
        {
          find_status=0
          find -P "$src_dir/diff" -mindepth 1 -maxdepth 1 -type f ! -name '.*' \
            -name '*.diff' -print0 || find_status=$?
          if [ "$find_status" -ne 0 ] && [ "$find_status" -ne 141 ]; then
            exit "$find_status"
          fi
        } | head --zero-terminated --lines="$MUTATION_DIFFS_MAX" > "$list_file"
        while IFS= read -r -d "" diff_file; do
          count=$((count + 1))
          if [ "$count" -gt "$MUTATION_DIFFS_MAX" ]; then
            break
          fi
          base="''${diff_file##*/}"
          dst_path="$report_dir/diff/$base"
          if [ -L "$dst_path" ] || { [ -e "$dst_path" ] && [ ! -f "$dst_path" ]; }; then
            die 1 "destination path is not a regular file: $dst_path"
          fi
          if [ ! -e "$dst_path" ] && [ ! -L "$diff_file" ] && [ -f "$diff_file" ]; then
            printf '%s\0' "$diff_file"
          fi
        done < "$list_file" > "$unseen_file"
        if [ -s "$unseen_file" ]; then
          ensure_diff_dir "$report_dir" "diff/snapshot.diff"
          stage_dir="$(mktemp --directory "$report_dir/.stage.XXXXXX")"
          snapshot_stage_dir="$stage_dir"
          if [ -n "$worker_uid" ]; then
            if ! setfacl -P --remove-default -- "$stage_dir"; then
              rm --recursive --force -- "$stage_dir"
              snapshot_stage_dir=""
              die 1 "cannot clear default ACL on snapshot staging directory: $stage_dir"
            fi
          fi
          if ! xargs --null --no-run-if-empty \
            cp --no-dereference --no-preserve=mode,ownership \
              --target-directory="$stage_dir" -- < "$unseen_file"; then
            rm --recursive --force -- "$stage_dir"
            snapshot_stage_dir=""
            die 1 "failed to stage snapshot diffs into $stage_dir"
          fi
          if find -P "$stage_dir" -mindepth 1 \
            \( -type l -o ! -type f \) -print -quit | grep --quiet .; then
            rm --recursive --force -- "$stage_dir"
            snapshot_stage_dir=""
            die 1 "refusing symlink or non-regular file in snapshot staging"
          fi
          if [ -n "$worker_uid" ]; then
            if ! find -P "$stage_dir" -mindepth 1 -maxdepth 1 -type f -print0 |
              xargs --null --no-run-if-empty \
                setfacl -P --set "u::rw-,u:$worker_uid:r--,g::---,o::---" --; then
              rm --recursive --force -- "$stage_dir"
              snapshot_stage_dir=""
              die 1 "cannot grant worker read access to staged snapshot diffs"
            fi
          fi
          if ! find -P "$stage_dir" -mindepth 1 -maxdepth 1 -type f -print0 |
            xargs --null --no-run-if-empty mv --force \
              --target-directory="$report_dir/diff" --; then
            rm --recursive --force -- "$stage_dir"
            snapshot_stage_dir=""
            die 1 "failed to publish snapshot diffs into $report_dir/diff"
          fi
          if ! rmdir -- "$stage_dir"; then
            rm --recursive --force -- "$stage_dir"
            snapshot_stage_dir=""
            die 1 "internal invariant: snapshot staging directory not empty after move"
          fi
          snapshot_stage_dir=""
        fi
        rm --force -- "$list_file" "$unseen_file"
      fi
      snapshot_json "$src_dir/outcomes.json" "$report_dir/outcomes.json"
    }

    if [ "$#" -gt 0 ] && [ "$1" = "--" ]; then
      shift
    fi
    if [ "$#" -eq 0 ]; then
      die 64 "missing target command"
    fi
    if [ -z "$1" ]; then
      die 64 "target command must not be empty"
    fi
    if [[ "$1" == -* ]]; then
      die 64 "target command must not start with '-': $1"
    fi

    run_id="''${GARIMPO_RUN_ID:-}"
    project="''${GARIMPO_PROJECT:-}"
    target="''${GARIMPO_TARGET:-}"
    kind="''${GARIMPO_KIND:-}"
    commit_raw="''${GARIMPO_COMMIT_SHA:-''${GARIMPO_COMMIT_REF:-}}"
    budget="''${GARIMPO_TIME_BUDGET_SECONDS:-}"
    seed_corpus_raw="''${GARIMPO_SEED_CORPUS_DIR:-}"

    worker_uid="''${GARIMPO_WORKER_UID:-}"
    if [ -n "$worker_uid" ]; then
      if [[ ! "$worker_uid" =~ ^[1-9][0-9]{0,9}$ ]] || ((worker_uid >= 4294967295)); then
        die 64 "invalid GARIMPO_WORKER_UID"
      fi
      if [ "$worker_uid" = "$EUID" ]; then
        worker_uid=""
      fi
    fi

    validate_segment "GARIMPO_RUN_ID" "$run_id"
    validate_segment "GARIMPO_PROJECT" "$project"
    validate_segment "GARIMPO_TARGET" "$target"
    if [[ "$target" == *- ]]; then
      die 64 "GARIMPO_TARGET must not end with '-': $target"
    fi
    validate_segment "GARIMPO_COMMIT_SHA" "$commit_raw"

    data_dir="$(normalize_abs_dir "GARIMPO_DATA_DIR" "''${GARIMPO_DATA_DIR-/data}")"
    tmp_root="$(normalize_abs_dir "TMPDIR" "''${TMPDIR-/tmp}")"
    reject_overlapping_dirs "GARIMPO_DATA_DIR" "$data_dir" "TMPDIR" "$tmp_root"
    seed_corpus=""
    if [ -n "$seed_corpus_raw" ]; then
      seed_corpus="$(normalize_abs_dir "GARIMPO_SEED_CORPUS_DIR" "$seed_corpus_raw")"
    fi

    commit=""
    case "$kind" in
      fuzz)
        if [ -z "$budget" ]; then
          die 64 "GARIMPO_TIME_BUDGET_SECONDS is required for fuzz runs"
        fi
        validate_positive_int "GARIMPO_TIME_BUDGET_SECONDS" "$budget"
        commit="$(validate_fuzz_commit "$target" "$commit_raw")"
        reject_fuzzer_override "''${@:2}"
        ;;
      mutation)
        if [ -n "$budget" ]; then
          validate_positive_int "GARIMPO_TIME_BUDGET_SECONDS" "$budget"
        fi
        if is_cargo_mutants_cmd "$@"; then
          reject_output_override "''${@:3}"
        else
          reject_output_override "''${@:2}"
        fi
        ;;
      *)
        die 64 "GARIMPO_KIND must be 'fuzz' or 'mutation' (got '$kind')"
        ;;
    esac

    child_pid=""
    watchdog_pid=""
    tee_pid=""
    diag_pid=""
    termination_signal=""
    signal_count=0
    signal_forwarded=0
    child_exit=0
    cleanup_paths=()

    compute_fuzz_schedule() {
      local total="$1" reserve
      reserve=$((total / 10))
      if [ "$reserve" -gt "$FUZZ_MERGE_RESERVE_MAX_SECONDS" ]; then
        reserve="$FUZZ_MERGE_RESERVE_MAX_SECONDS"
      fi
      if [ "$reserve" -ge "$total" ]; then
        reserve=0
      fi
      fuzz_budget=$((total - reserve))
      [ "$fuzz_budget" -ge 1 ] || die 1 "internal invariant: non-positive fuzz_budget"
      [ "$fuzz_budget" -le "$total" ] || die 1 "internal invariant: fuzz_budget exceeds budget"

      fuzz_child_grace="$reserve"
      if [ "$fuzz_child_grace" -lt "$FUZZ_CHILD_GRACE_MIN_SECONDS" ]; then
        fuzz_child_grace="$FUZZ_CHILD_GRACE_MIN_SECONDS"
      fi
      if [ "$fuzz_child_grace" -gt "$FUZZ_CHILD_GRACE_MAX_SECONDS" ]; then
        fuzz_child_grace="$FUZZ_CHILD_GRACE_MAX_SECONDS"
      fi

      fuzz_kill_grace="$reserve"
      if [ "$fuzz_kill_grace" -lt "$FUZZ_KILL_GRACE_MIN_SECONDS" ]; then
        fuzz_kill_grace="$FUZZ_KILL_GRACE_MIN_SECONDS"
      fi
      if [ "$fuzz_kill_grace" -gt "$FUZZ_KILL_GRACE_MAX_SECONDS" ]; then
        fuzz_kill_grace="$FUZZ_KILL_GRACE_MAX_SECONDS"
      fi

      fuzz_term_after=$((fuzz_budget + fuzz_child_grace))
      fuzz_merge_deadline=$((SECONDS + total + FUZZ_MERGE_MARGIN_SECONDS))
    }

    start_snapshots() {
      local out_root="$1" report_dir="$2"
      (
        sleep_pid=""
        is_stopping=0
        snapshot_stage_dir=""
        cleanup_snapshots() {
          if [ -n "$snapshot_stage_dir" ]; then
            rm --recursive --force -- "$snapshot_stage_dir"
            snapshot_stage_dir=""
          fi
        }
        on_snapshots_stop() {
          is_stopping=1
          if [ -n "$sleep_pid" ]; then
            kill -TERM "$sleep_pid" 2>/dev/null || true
          fi
        }
        trap cleanup_snapshots EXIT
        trap on_snapshots_stop TERM INT
        pause="$SNAPSHOT_FIRST_SECONDS"
        while [ "$is_stopping" -eq 0 ] && kill -0 "$$" 2>/dev/null; do
          sleep "$pause" &
          sleep_pid=$!
          wait "$sleep_pid" 2>/dev/null || true
          sleep_pid=""
          if [ "$is_stopping" -eq 0 ] && kill -0 "$$" 2>/dev/null; then
            snapshot_mutation_outputs "$out_root" "$report_dir"
          fi
          pause=$((pause * 2))
          if [ "$pause" -gt "$SNAPSHOT_MAX_SECONDS" ]; then
            pause="$SNAPSHOT_MAX_SECONDS"
          fi
        done
      ) &
      watchdog_pid=$!
    }

    stop_watchdog() {
      if [ -n "$watchdog_pid" ]; then
        kill -TERM "$watchdog_pid" 2>/dev/null || true
        set +o errexit
        wait "$watchdog_pid" 2>/dev/null
        set -o errexit
        watchdog_pid=""
      fi
    }

    cleanup() {
      stop_watchdog
      if [ -n "$child_pid" ]; then
        kill -TERM "$child_pid" 2>/dev/null || true
      fi
      if [ -n "$tee_pid" ]; then
        kill -KILL "$tee_pid" 2>/dev/null || true
        wait "$tee_pid" 2>/dev/null || true
        tee_pid=""
      fi
      if [ -n "$diag_pid" ]; then
        kill -KILL "$diag_pid" 2>/dev/null || true
        wait "$diag_pid" 2>/dev/null || true
        diag_pid=""
      fi
      if [ -n "$active_stage_dir" ]; then
        rm --recursive --force -- "$active_stage_dir"
        active_stage_dir=""
      fi
      if [ "''${#cleanup_paths[@]}" -gt 0 ]; then
        rm --recursive --force -- "''${cleanup_paths[@]}"
      fi
    }

    forward_signal() {
      local sig="$1"
      termination_signal="$sig"
      signal_count=$((signal_count + 1))
      if [ -n "$child_pid" ]; then
        signal_forwarded=1
        kill "-$sig" "$child_pid" 2>/dev/null || true
      fi
    }

    wait_for_child() {
      local LC_ALL=C
      local pid="$1" status=0 before_count attempt=0 poll=0
      [[ "$pid" =~ ^[1-9][0-9]*$ ]] || die 1 "internal invariant: invalid child pid: $pid"
      while [ "$attempt" -lt "$WAIT_INTERRUPTS_MAX" ] && [ -z "$termination_signal" ]; do
        attempt=$((attempt + 1))
        before_count="$signal_count"
        set +o errexit
        wait "$pid"
        status=$?
        set -o errexit
        if [ "$signal_count" -eq "$before_count" ] || ! kill -0 "$pid" 2>/dev/null; then
          child_exit="$status"
          return 0
        fi
      done
      if [ -z "$termination_signal" ]; then
        die 1 "exceeded maximum signal interrupts ($WAIT_INTERRUPTS_MAX) waiting for child $pid"
      fi
      while [ "$poll" -lt "$CHILD_TERM_GRACE_POLLS" ]; do
        if ! kill -0 "$pid" 2>/dev/null; then
          set +o errexit
          wait "$pid"
          child_exit=$?
          set -o errexit
          return 0
        fi
        poll=$((poll + 1))
        sleep 0.1 || true
      done
      kill -KILL "$pid" 2>/dev/null || true
      set +o errexit
      wait "$pid"
      child_exit=$?
      set -o errexit
    }

    wait_for_helper() {
      local LC_ALL=C
      local pid="$1" poll=0
      [[ "$pid" =~ ^[1-9][0-9]*$ ]] || die 1 "internal invariant: invalid helper pid: $pid"
      while [ "$poll" -lt "$CHILD_TERM_GRACE_POLLS" ]; do
        if ! kill -0 "$pid" 2>/dev/null; then
          set +o errexit
          wait "$pid" 2>/dev/null
          set -o errexit
          return 0
        fi
        poll=$((poll + 1))
        sleep 0.1 || true
      done
      kill -KILL "$pid" 2>/dev/null || true
      set +o errexit
      wait "$pid" 2>/dev/null
      set -o errexit
    }

    trap cleanup EXIT
    trap 'forward_signal TERM' TERM
    trap 'forward_signal INT' INT

    if [ "$kind" = "fuzz" ]; then
      binary="$1"
      shift
      corpus_dir="$data_dir/projects/$project/corpus/$target"
      crashes_dir="$data_dir/projects/$project/crashes/$run_id"
      verify_no_symlink_ancestors "$data_dir" "projects/$project/corpus/$target"
      verify_no_symlink_ancestors "$data_dir" "projects/$project/crashes/$run_id"
      mkdir --parents -- "$corpus_dir" "$crashes_dir"

      run_tmp="$(mktemp --directory "$tmp_root/garimpo-run.XXXXXX")"
      cleanup_paths=("$run_tmp")
      work_corpus="$run_tmp/corpus"
      crash_tmp="$run_tmp/crashes"
      mkdir --parents -- "$work_corpus" "$crash_tmp"

      log_fifo="$run_tmp/fuzzer.fifo"
      diag_fifo="$run_tmp/diag.fifo"
      log_file="$run_tmp/fuzzer.log"
      mkfifo "$log_fifo" "$diag_fifo"

      compute_fuzz_schedule "$budget"
      budget_marker="$run_tmp/budget-expired"

      fuzzer_args=("$work_corpus" "$corpus_dir")
      if [ -n "$seed_corpus" ]; then
        if [ -L "$seed_corpus" ]; then
          die 64 "GARIMPO_SEED_CORPUS_DIR must not be a symlink: $seed_corpus"
        fi
        if [ -d "$seed_corpus" ] && [ "$seed_corpus" != "$corpus_dir" ]; then
          fuzzer_args+=("$seed_corpus")
        fi
      fi
      fuzzer_args+=(
        "-max_total_time=$fuzz_budget"
        "-artifact_prefix=$crash_tmp/"
        "$@"
      )

      if [ -n "$termination_signal" ]; then
        if [ "$termination_signal" = "INT" ]; then
          exit 130
        fi
        exit 143
      fi

      (
        trap "" TERM INT
        exec tail --bytes="$LOG_TAIL_BYTES_MAX" < "$diag_fifo" > "$log_file"
      ) &
      diag_pid=$!

      (
        trap "" TERM INT
        exec tee -- "$diag_fifo" < "$log_fifo"
      ) &
      tee_pid=$!

      "$binary" "''${fuzzer_args[@]}" > "$log_fifo" 2>&1 &
      child_pid=$!
      if [ -n "$termination_signal" ] && [ "$signal_forwarded" -eq 0 ]; then
        signal_forwarded=1
        kill "-$termination_signal" "$child_pid" 2>/dev/null || true
      fi

      (
        sleep_pid=""
        on_watchdog_stop() {
          if [ -n "$sleep_pid" ]; then
            kill -TERM "$sleep_pid" 2>/dev/null || true
          fi
          exit 0
        }
        trap on_watchdog_stop TERM INT
        sleep "$fuzz_term_after" &
        sleep_pid=$!
        wait "$sleep_pid" 2>/dev/null || exit 0
        sleep_pid=""
        if kill -0 "$child_pid" 2>/dev/null; then
          printf 'garimpo-job-run: fuzz child %s exceeded %ss budget; sending SIGTERM\n' \
            "$child_pid" "$budget" >&2
          : > "$budget_marker"
          kill -TERM "$child_pid" 2>/dev/null || true
          sleep "$fuzz_kill_grace" &
          sleep_pid=$!
          wait "$sleep_pid" 2>/dev/null || exit 0
          sleep_pid=""
          if kill -0 "$child_pid" 2>/dev/null; then
            printf 'garimpo-job-run: fuzz child %s ignored SIGTERM; sending SIGKILL\n' \
              "$child_pid" >&2
            kill -KILL "$child_pid" 2>/dev/null || true
          fi
        fi
      ) &
      watchdog_pid=$!

      wait_for_child "$child_pid"
      child_pid=""
      stop_watchdog
      if [ -f "$budget_marker" ] && [ -z "$termination_signal" ]; then
        case "$child_exit" in
          "$LIBFUZZER_INTERRUPTED_EXIT" | 143)
            printf 'garimpo-job-run: fuzz child stopped at its budget (exit %s)\n' \
              "$child_exit" >&2
            child_exit=0
            ;;
        esac
      fi

      wait_for_helper "$tee_pid"
      tee_pid=""
      wait_for_helper "$diag_pid"
      diag_pid=""

      harvest_crashes "$crash_tmp" "$crashes_dir" "$log_file"
      merge_corpus "$work_corpus" "$corpus_dir" "$fuzz_merge_deadline"
      if [ "$child_exit" -eq 0 ] && [ -n "$termination_signal" ]; then
        if [ "$termination_signal" = "INT" ]; then
          exit 130
        fi
        exit 143
      fi

      exit "$child_exit"
    fi

    report_dir="$data_dir/projects/$project/reports/$run_id"
    verify_no_symlink_ancestors "$data_dir" "projects/$project/reports/$run_id"
    mkdir --parents -- "$report_dir"

    run_tmp="$(mktemp --directory "$tmp_root/garimpo-run.XXXXXX")"
    cleanup_paths=("$run_tmp")
    mutants_out="$run_tmp/mutants-out"
    mkdir --parents -- "$mutants_out"

    if [ -L "$report_dir/changes.diff" ]; then
      die 1 "refusing symlink mutation diff file: $report_dir/changes.diff"
    fi
    if [ -L "$report_dir/src" ]; then
      die 1 "refusing symlink mutation source directory: $report_dir/src"
    fi
    if [ -d "$report_dir/src" ]; then
      if find -P "$report_dir/src" \( -type l -o \( ! -type f -a ! -type d \) \) \
        -print -quit | grep --quiet .; then
        die 1 "refusing symlink or special file inside mutation source directory: $report_dir/src"
      fi
      staged_src="$run_tmp/src"
      cp --recursive --no-dereference --no-preserve=ownership -- "$report_dir/src" "$staged_src"
      chmod --recursive u+rwX,go-rwx -- "$staged_src"
      if [ -f "$PWD/.cargo/config.toml" ] && [ ! -L "$PWD/.cargo/config.toml" ]; then
        cargo_home="$run_tmp/cargo-home"
        mkdir --parents -- "$cargo_home"
        cp --no-dereference -- "$PWD/.cargo/config.toml" "$cargo_home/config.toml"
        export CARGO_HOME="$cargo_home"
      fi
      cd "$staged_src"
    fi

    if is_cargo_mutants_cmd "$@"; then
      cargo_bin="$1"
      shift 2
      mutation_cmd=("$cargo_bin" mutants --output "$mutants_out" "$@")
    else
      mutation_bin="$1"
      shift
      mutation_cmd=("$mutation_bin" --output "$mutants_out" "$@")
    fi

    if [ -n "$termination_signal" ]; then
      if [ "$termination_signal" = "INT" ]; then
        exit 130
      fi
      exit 143
    fi

    "''${mutation_cmd[@]}" &
    child_pid=$!
    if [ -n "$termination_signal" ] && [ "$signal_forwarded" -eq 0 ]; then
      signal_forwarded=1
      kill "-$termination_signal" "$child_pid" 2>/dev/null || true
    fi

    start_snapshots "$mutants_out" "$report_dir"
    wait_for_child "$child_pid"
    child_pid=""
    stop_watchdog

    copy_mutation_outputs "$mutants_out" "$report_dir"
    if [ "$termination_signal" = "INT" ]; then
      exit 130
    fi
    if [ -n "$termination_signal" ]; then
      exit 143
    fi

    exit "$child_exit"
  '';
  meta = {
    description = "Container entrypoint wrapper for garimpo fuzzing and mutation jobs";
    homepage = "https://github.com/lorenzolfm/garimpo";
    license = pkgs.lib.licenses.asl20;
    mainProgram = "garimpo-job-run";
    platforms = systems;
  };
}
