{
  pkgs,
  craneLib,
  version,
  src,
  garimpoToml,
  homepage,
  runnerEntrypoint,
}:
let
  inherit (pkgs) lib;

  manifest = builtins.fromTOML (builtins.readFile garimpoToml);
  fuzzTargetEntries = manifest.fuzz_targets or [ ];
  declaredTargets = lib.sort builtins.lessThan (map (target: target.name) fuzzTargetEntries);
  isValidSegment =
    value:
    builtins.isString value
    && builtins.match "[A-Za-z0-9][A-Za-z0-9._-]*" value != null
    && !(lib.hasInfix ".." value)
    && !(lib.hasSuffix "-" value);
  validTargets =
    lib.allUnique declaredTargets
    && lib.all (
      target:
      isValidSegment (target.name or null)
      && (target.nix_flake_attr or null) == "fuzzImage"
      && (target.binary or null) == "/targets/${target.name}"
      && (target.seed_corpus_dir or null) == "/corpus/${target.name}"
      && builtins.isInt (target.max_len or null)
      && target.max_len > 0
      && builtins.isInt (target.timeout_seconds or null)
      && target.timeout_seconds > 0
    ) fuzzTargetEntries;

  fuzzRustflags = lib.concatStringsSep " " [
    "-C passes=sancov-module"
    "-C llvm-args=-sanitizer-coverage-level=4"
    "-C llvm-args=-sanitizer-coverage-inline-8bit-counters"
    "-C llvm-args=-sanitizer-coverage-pc-table"
    "-C llvm-args=-sanitizer-coverage-trace-compares"
    "--cfg fuzzing"
    "-C debug-assertions=on"
    "-C overflow-checks=on"
  ];

  hostTarget = pkgs.stdenv.hostPlatform.rust.rustcTarget;
  hostTargetEnv = lib.toUpper (builtins.replaceStrings [ "-" ] [ "_" ] hostTarget);

  fuzzVendorDir = craneLib.vendorCargoDeps { cargoLock = ../fuzz/Cargo.lock; };

  fuzzBuilt =
    assert lib.assertMsg (declaredTargets != [ ]) "garimpo.toml: fuzz_targets must not be empty";
    assert lib.assertMsg validTargets
      "garimpo.toml: fuzz_targets must set nix_flake_attr, /targets/<name>, and /corpus/<name>";
    craneLib.mkCargoDerivation {
      pname = "serialmint-fuzz";
      inherit version src;
      strictDeps = true;
      cargoArtifacts = null;
      cargoVendorDir = fuzzVendorDir;
      doInstallCargoArtifacts = false;
      doCheck = false;
      CARGO_BUILD_TARGET = hostTarget;
      "CARGO_TARGET_${hostTargetEnv}_RUSTFLAGS" = fuzzRustflags;
      buildPhaseCargoCommand = ''
        cargo build --manifest-path fuzz/Cargo.toml --release --locked --bins \
          --target-dir "$PWD/fuzz/target"
      '';
      installPhaseCommand = ''
        mkdir --parents "$out/targets"
        cp --recursive fuzz/corpus "$out/corpus"
        shopt -s nullglob
        built_count=0
        for file in fuzz/fuzz_targets/*.rs; do
          name="''${file##*/}"
          name="''${name%.rs}"
          bin="fuzz/target/${hostTarget}/release/$name"
          if [ ! -x "$bin" ]; then
            echo "serialmint-fuzz: missing built binary $bin" >&2
            exit 1
          fi
          if [ ! -d "$out/corpus/$name" ]; then
            echo "serialmint-fuzz: missing seed corpus $out/corpus/$name" >&2
            exit 1
          fi
          "$bin" -runs=0 "$out/corpus/$name"
          install -m 0755 "$bin" "$out/targets/$name"
          built_count=$((built_count + 1))
        done
        if [ "$built_count" -eq 0 ]; then
          echo "serialmint-fuzz: found no fuzz targets" >&2
          exit 1
        fi
      '';
    };

  keptReferences = [
    pkgs.stdenv.cc.libc.out
    pkgs.stdenv.cc.cc.lib
  ];

  fuzzTargets =
    pkgs.runCommand "serialmint-fuzz-targets"
      {
        nativeBuildInputs = [
          pkgs.coreutils
          pkgs.gnugrep
          pkgs.removeReferencesTo
        ];
        allowedReferences = keptReferences;
      }
      ''
        set -euo pipefail
        cp --recursive --no-preserve=mode ${fuzzBuilt} "$out"
        chmod +x "$out"/targets/*
        refs_file="$(mktemp)"
        trap 'rm --force "$refs_file"' EXIT
        grep_status=0
        grep --binary-files=text --only-matching --no-filename --extended-regexp \
          "$NIX_STORE/[0-9a-z]{32}-[0-9A-Za-z+._?=-]+" "$out"/targets/* \
          > "$refs_file" || grep_status=$?
        case "$grep_status" in
          0 | 1) ;;
          *) exit "$grep_status" ;;
        esac
        while IFS= read -r path; do
          [ -n "$path" ] || continue
          case " ${toString keptReferences} " in
            *" $path "*) ;;
            *) remove-references-to -t "$path" "$out"/targets/* ;;
          esac
        done < <(LC_ALL=C sort --unique "$refs_file")
        shopt -s nullglob
        verified_count=0
        for target in "$out"/targets/*; do
          name="''${target##*/}"
          "$target" -runs=0 "$out/corpus/$name"
          "$target" -help=1 >/dev/null 2>&1
          verified_count=$((verified_count + 1))
        done
        if [ "$verified_count" -eq 0 ]; then
          echo "serialmint-fuzz-targets: verified no fuzz targets" >&2
          exit 1
        fi
      '';

  expectedTargetsFile = pkgs.writeText "serialmint-fuzz-expected-targets" (
    lib.concatMapStrings (name: "${name}\n") declaredTargets
  );

  verifiedAt =
    revision:
    let
      uncheckedFuzzImage = pkgs.dockerTools.buildLayeredImage {
        name = "serialmint-fuzz";
        tag = "local";
        contents = [
          fuzzTargets
          runnerEntrypoint
        ];
        extraCommands = ''
          rm --recursive --force corpus
          cp --recursive --dereference --no-preserve=mode ${fuzzTargets}/corpus corpus
          mkdir --parents data tmp
          chmod 1777 tmp
        '';
        config = {
          Entrypoint = [ "${lib.getExe runnerEntrypoint}" ];
          User = "65532:65532";
          Env = [
            "PATH=/bin"
            "HOME=/tmp"
            "SERVICE_VERSION=${revision}"
            "RUST_BACKTRACE=1"
          ];
          Labels = {
            "org.opencontainers.image.revision" = revision;
            "org.opencontainers.image.source" = homepage;
          };
        };
      };
    in
    import ./verify-image.nix {
      inherit pkgs;
      name = "fuzz";
      uncheckedImage = uncheckedFuzzImage;
      expectedEntrypoint = [ (lib.getExe runnerEntrypoint) ];
      expectedRevision = revision;
      expectedSource = homepage;
      expectedEnv = [
        "PATH=/bin"
        "HOME=/tmp"
        "RUST_BACKTRACE=1"
      ];
      requiredDirs = [
        "data"
        "tmp"
      ];
      checkJobRun = true;
      extraRuntimeInputs = [ pkgs.diffutils ];
      extraChecks = ''
        resolved_targets_dir="$(resolve_in_rootfs "$rootfs/targets")"
        if [ ! -d "$resolved_targets_dir" ]; then
          echo "fuzz image missing /targets directory" >&2
          exit 1
        fi
        (
          cd "$resolved_targets_dir"
          find . -maxdepth 1 -mindepth 1 -printf '%f\n' | LC_ALL=C sort
        ) > "$work/actual-targets"
        if ! diff -u ${expectedTargetsFile} "$work/actual-targets"; then
          echo "fuzz image /targets differs from garimpo.toml" >&2
          exit 1
        fi

        if [ ! -d "$rootfs/corpus" ] || [ -L "$rootfs/corpus" ]; then
          echo "fuzz image /corpus must be a real directory, not a symlink" >&2
          exit 1
        fi
        (
          cd "$rootfs/corpus"
          find . -maxdepth 1 -mindepth 1 -type d -printf '%f\n' | LC_ALL=C sort
        ) > "$work/actual-corpora"
        if ! diff -u ${expectedTargetsFile} "$work/actual-corpora"; then
          echo "fuzz image /corpus differs from garimpo.toml" >&2
          exit 1
        fi

        while IFS= read -r name; do
          resolved_target="$(resolve_in_rootfs "$resolved_targets_dir/$name")"
          if [ ! -x "$resolved_target" ]; then
            echo "fuzz image target is not executable: /targets/$name" >&2
            exit 1
          fi
          if [ ! -d "$rootfs/corpus/$name" ] || [ -L "$rootfs/corpus/$name" ]; then
            echo "fuzz image seed corpus must be a real directory: /corpus/$name" >&2
            exit 1
          fi
          if [ -z "$(find "$rootfs/corpus/$name" -maxdepth 1 -type f -print -quit)" ]; then
            echo "fuzz image seed corpus is empty: /corpus/$name" >&2
            exit 1
          fi
        done < ${expectedTargetsFile}
      '';
    };

  imageAt = revision: (verifiedAt revision).image;

  checkAt =
    revision:
    let
      verified = verifiedAt revision;
    in
    pkgs.runCommand "serialmint-fuzz-image-check"
      {
        builds = [ verified.image ];
        nativeBuildInputs = [
          pkgs.coreutils
          pkgs.findutils
          runnerEntrypoint
        ];
      }
      ''
        set -euo pipefail
        test -e ${verified.image}

        data_dir="$TMPDIR/data"
        tmp_dir="$TMPDIR/tmp"
        mkdir --parents "$data_dir" "$tmp_dir"
        run_smoke() {
          local smoke_target="$1" max_len="$2" timeout_seconds="$3" smoke_start smoke_elapsed
          local corpus_out
          smoke_start="$SECONDS"
          GARIMPO_RUN_ID="smoke-$smoke_target" \
          GARIMPO_PROJECT="serialmint" \
          GARIMPO_TARGET="$smoke_target" \
          GARIMPO_KIND="fuzz" \
          GARIMPO_COMMIT_SHA="${revision}" \
          GARIMPO_TIME_BUDGET_SECONDS="1" \
          GARIMPO_SEED_CORPUS_DIR="${fuzzTargets}/corpus/$smoke_target" \
          GARIMPO_DATA_DIR="$data_dir" \
          TMPDIR="$tmp_dir" \
          HOME="$tmp_dir" \
            garimpo-job-run "${fuzzTargets}/targets/$smoke_target" \
              "-max_len=$max_len" "-timeout=$timeout_seconds"
          smoke_elapsed=$((SECONDS - smoke_start))
          if [ "$smoke_elapsed" -gt 20 ]; then
            echo "garimpo-job-run smoke run exceeded 20s for $smoke_target: ''${smoke_elapsed}s" >&2
            exit 1
          fi
          corpus_out="$data_dir/projects/serialmint/corpus/$smoke_target"
          if [ -z "$(find "$corpus_out" -type f -print -quit)" ]; then
            echo "garimpo-job-run smoke run left no corpus files for $smoke_target" >&2
            exit 1
          fi
        }
        ${lib.concatMapStringsSep "\n        " (
          target:
          "run_smoke ${lib.escapeShellArg target.name} ${toString target.max_len} "
          + "${toString target.timeout_seconds}"
        ) fuzzTargetEntries}

        touch "$out"
      '';
in
{
  inherit
    fuzzBuilt
    fuzzTargets
    imageAt
    checkAt
    ;
}
