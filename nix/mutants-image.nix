{
  pkgs,
  craneLib,
  toolchain,
  src,
  garimpoToml,
  homepage,
  runnerEntrypoint,
}:
let
  inherit (pkgs) lib;

  manifest = builtins.fromTOML (builtins.readFile garimpoToml);
  mutationTargets = manifest.mutation_targets or [ ];
  serialmintMutants = lib.findFirst (
    target: target.name == "serialmint-mutants"
  ) null mutationTargets;
  scope = serialmintMutants.scope or [ ];
  args = [ "--package=${serialmintMutants.package}" ] ++ scope;
  separator = lib.lists.findFirstIndex (arg: arg == "--") (lib.length args) args;
  mutantOptions = lib.take separator args;

  scopeArgs =
    assert lib.assertMsg (
      serialmintMutants != null
    ) "garimpo.toml: missing mutation_targets entry named serialmint-mutants";
    assert lib.assertMsg (
      (serialmintMutants.tool or null) == "cargo_mutants"
    ) "garimpo.toml: serialmint-mutants tool must be cargo_mutants";
    assert lib.assertMsg (
      (serialmintMutants.nix_flake_attr or null) == "mutantsImage"
    ) "garimpo.toml: serialmint-mutants nix_flake_attr must be mutantsImage";
    assert lib.assertMsg (
      (serialmintMutants.package or null) == "cashu"
    ) "garimpo.toml: serialmint-mutants package must be cashu";
    assert lib.assertMsg (lib.elem "--test-workspace=false" mutantOptions)
      "garimpo.toml: serialmint-mutants scope must include --test-workspace=false";
    assert lib.assertMsg (lib.all (
      arg: arg != "--package" && !(lib.hasPrefix "-p" arg)
    ) mutantOptions) "garimpo.toml: use --package=NAME for extra serialmint-mutants packages";
    args;

  packageArgs = lib.filter (lib.hasPrefix "--package=") mutantOptions;

  vendor = craneLib.vendorCargoDeps { cargoLock = ../Cargo.lock; };

  tools = [
    runnerEntrypoint
    toolchain
    pkgs.cargo-mutants
    pkgs.cargo-nextest
    pkgs.stdenv.cc
    pkgs.coreutils
    pkgs.bash
    pkgs.findutils
    pkgs.gnugrep
    pkgs.procps
  ];

  workspace =
    pkgs.runCommand "serialmint-mutants-workspace"
      {
        inherit src;
        nativeBuildInputs = tools;
      }
      ''
        set -euo pipefail
        mkdir --parents "$out/workspace"
        cp --recursive --no-preserve=mode "$src"/. "$out/workspace/"
        test -f "$out/workspace/.cargo/mutants.toml"
        test -f "$out/workspace/.config/nextest.toml"
        printf '\n' >> "$out/workspace/.cargo/config.toml"
        cat ${vendor}/config.toml >> "$out/workspace/.cargo/config.toml"

        export HOME="$TMPDIR"
        export CARGO_NET_OFFLINE=true
        export CARGO_TARGET_DIR="$TMPDIR/target"

        cd "$out/workspace"
        cargo metadata --offline --locked --format-version 1 > /dev/null
        cargo mutants --list --shard 0/1 ${lib.escapeShellArgs scopeArgs} > "$TMPDIR/mutants"
        test -s "$TMPDIR/mutants"
      '';

  verifiedAt =
    revision:
    let
      uncheckedMutantsImage = pkgs.dockerTools.buildLayeredImage {
        name = "serialmint-mutants";
        tag = "local";
        contents = [
          pkgs.dockerTools.binSh
          pkgs.dockerTools.fakeNss
          runnerEntrypoint
        ];
        extraCommands = ''
          cp --recursive --no-preserve=mode ${workspace}/workspace workspace
          mkdir --parents data tmp
          chmod 1777 tmp
        '';
        config = {
          Entrypoint = [ "${lib.getExe runnerEntrypoint}" ];
          WorkingDir = "/workspace";
          User = "65532:65532";
          Env = [
            "PATH=${lib.makeBinPath tools}:/bin"
            "HOME=/tmp"
            "SERVICE_VERSION=${revision}"
            "CARGO_NET_OFFLINE=true"
            "CARGO_PROFILE_TEST_DEBUG=0"
            "CARGO_INCREMENTAL=0"
            "GARIMPO_CARGO_VENDOR=${vendor}"
            "NEXTEST_TEST_THREADS=4"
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
      name = "mutants";
      uncheckedImage = uncheckedMutantsImage;
      expectedEntrypoint = [ (lib.getExe runnerEntrypoint) ];
      expectedRevision = revision;
      expectedSource = homepage;
      expectedWorkingDir = "/workspace";
      expectedEnv = [
        "HOME=/tmp"
        "CARGO_NET_OFFLINE=true"
        "CARGO_PROFILE_TEST_DEBUG=0"
        "CARGO_INCREMENTAL=0"
        "NEXTEST_TEST_THREADS=4"
        "RUST_BACKTRACE=1"
      ];
      requiredDirs = [
        "data"
        "tmp"
        "workspace"
      ];
      checkJobRun = true;
      extraRuntimeInputs = [ pkgs.gnused ];
      extraChecks = ''
        if ! jq -e '.config.Env | any(startswith("PATH=") and length > 5)' "$config" >/dev/null
        then
          echo "mutants image missing PATH Env entry" >&2
          exit 1
        fi
        path_env="$(
          jq -r '.config.Env[] | select(startswith("PATH=")) | ltrimstr("PATH=")' "$config" |
            head -n 1
        )"
        vendor_env="$(
          jq -r \
            '.config.Env[] | select(startswith("GARIMPO_CARGO_VENDOR="))
             | ltrimstr("GARIMPO_CARGO_VENDOR=")' \
            "$config" | head -n 1
        )"
        if [ -z "$vendor_env" ]; then
          echo "mutants image missing GARIMPO_CARGO_VENDOR Env entry" >&2
          exit 1
        fi

        IFS=':' read -r -a path_dirs <<< "$path_env"
        for required_tool in cargo cargo-mutants cargo-nextest cc; do
          tool_found=0
          for dir in "''${path_dirs[@]}"; do
            [ -n "$dir" ] || continue
            candidate="$(resolve_in_rootfs "$rootfs$dir/$required_tool")"
            if [ -x "$candidate" ]; then
              tool_found=1
              break
            fi
          done
          if [ "$tool_found" -ne 1 ]; then
            echo "mutants image PATH missing executable tool: $required_tool" >&2
            exit 1
          fi
        done

        for required_file in \
          Cargo.toml \
          Cargo.lock \
          cashu/Cargo.toml \
          cashu/src/lib.rs \
          .cargo/config.toml \
          .cargo/mutants.toml \
          .config/nextest.toml; do
          if [ ! -f "$rootfs/workspace/$required_file" ]; then
            echo "mutants image missing /workspace/$required_file" >&2
            exit 1
          fi
          if [ -z "$(find "$rootfs/workspace/$required_file" -maxdepth 0 -perm -u+w -print -quit)" ]
          then
            echo "mutants image /workspace/$required_file is missing u+w mode bit" >&2
            exit 1
          fi
        done
        if ! grep --quiet --fixed-strings '[source.crates-io]' \
          "$rootfs/workspace/.cargo/config.toml"
        then
          echo "mutants image .cargo/config.toml does not configure [source.crates-io]" >&2
          exit 1
        fi
        vendor_dir="$(
          sed -nE 's/^directory = "([^"]+)"$/\1/p' "$rootfs/workspace/.cargo/config.toml" |
            head -n 1
        )"
        if [ -z "$vendor_dir" ]; then
          echo "mutants image .cargo/config.toml missing vendored crate directory" >&2
          exit 1
        fi
        case "$vendor_dir" in
          "$vendor_env" | "$vendor_env"/*) ;;
          *)
            echo "mutants image vendor dir ($vendor_dir) is outside $vendor_env" >&2
            exit 1
            ;;
        esac
        resolved_vendor="$(resolve_in_rootfs "$rootfs$vendor_dir")"
        if [ ! -d "$resolved_vendor" ]; then
          echo "mutants image missing vendored crate directory in rootfs: $vendor_dir" >&2
          exit 1
        fi
        sample_crate="$(find "$resolved_vendor" -mindepth 1 -maxdepth 1 -print -quit)"
        if [ -z "$sample_crate" ]; then
          echo "mutants image vendored crate directory is empty: $vendor_dir" >&2
          exit 1
        fi
        resolved_crate="$(resolve_in_rootfs "$sample_crate")"
        if [ ! -f "$resolved_crate/Cargo.toml" ]; then
          echo "mutants image vendored crate missing Cargo.toml in rootfs: $sample_crate" >&2
          exit 1
        fi
      '';
    };

  imageAt = revision: (verifiedAt revision).image;

  checkAt =
    revision:
    let
      verified = verifiedAt revision;
    in
    pkgs.runCommand "serialmint-mutants-image-check"
      {
        builds = [ verified.image ];
        nativeBuildInputs = tools;
      }
      ''
        set -euo pipefail
        test -e ${verified.image}

        work_dir="$TMPDIR/workspace"
        cp --recursive --no-preserve=mode "${workspace}/workspace" "$work_dir"

        cd "$work_dir"
        HOME="$TMPDIR" \
        CARGO_NET_OFFLINE=true \
        CARGO_TARGET_DIR="$TMPDIR/target" \
        CARGO_PROFILE_TEST_DEBUG=0 \
        CARGO_INCREMENTAL=0 \
          cargo mutants --list --shard 0/1 ${lib.escapeShellArgs scopeArgs} > "$TMPDIR/mutants-list"
        test -s "$TMPDIR/mutants-list"
        HOME="$TMPDIR" \
        CARGO_NET_OFFLINE=true \
        CARGO_TARGET_DIR="$TMPDIR/target" \
        CARGO_PROFILE_TEST_DEBUG=0 \
        CARGO_INCREMENTAL=0 \
          cargo nextest run --offline --locked \
            ${lib.escapeShellArgs packageArgs} \
            --profile=default

        touch "$out"
      '';
in
{
  inherit
    vendor
    workspace
    imageAt
    checkAt
    ;
}
