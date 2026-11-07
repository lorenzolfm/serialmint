{
  description = "scaffold: a Rust service to copy and build on";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";
    rust-overlay.url = "github:oxalica/rust-overlay";
    rust-overlay.inputs.nixpkgs.follows = "nixpkgs";
    crane.url = "github:ipetkov/crane";
  };

  outputs =
    {
      self,
      nixpkgs,
      rust-overlay,
      crane,
      ...
    }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];

      cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
      inherit (cargoToml.package) version;

      # Everything the flake makes, for one system.
      build =
        system:
        let
          pkgs = import nixpkgs {
            inherit system;
            overlays = [ rust-overlay.overlays.default ];
          };

          # Pinned in rust-toolchain.toml, which rustup reads too, so that every build and every run
          # of clippy is of one rust, whatever the system has. Read from there and not written again
          # here, so that the two cannot name two rusts.
          toolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;

          # crane builds the dependencies in a derivation of their own, so a change to our code
          # leaves it as it was: a cache hit.
          #
          # It writes TOML with remarshal, and not with crane-utils, a tool that it builds on
          # nixpkgs' rust: a second rust in the store.
          craneLib = ((crane.mkLib pkgs).overrideToolchain toolchain).overrideScope (
            _: prev: { writeTOML = prev.writeTOMLViaRemarshal; }
          );

          # The source is filtered to what cargo reads, so editing anything else is a cache hit. By
          # name and not by directory, as a directory left off this list drops out without a word:
          # cargo finds no `tests/` in the sandbox, and the build passes without running them.
          cargoFiles = pkgs.lib.fileset.unions [
            (craneLib.fileset.cargoTomlAndLock ./.)
            (craneLib.fileset.rust ./.)
            ./proto
          ];

          src = pkgs.lib.fileset.toSource {
            root = ./.;
            fileset = cargoFiles;
          };

          # clippy reads clippy.toml too, which no build does. It has a source of its own, so that
          # editing it rebuilds no package.
          lintSrc = pkgs.lib.fileset.toSource {
            root = ./.;
            fileset = pkgs.lib.fileset.unions [
              cargoFiles
              ./clippy.toml
            ];
          };

          testSrc = pkgs.lib.fileset.toSource {
            root = ./.;
            fileset = pkgs.lib.fileset.unions [
              cargoFiles
              ./.config/nextest.toml
            ];
          };

          # `dev` and the devshell build from this one list.
          buildTools = [
            toolchain
            pkgs.coreutils
            pkgs.protobuf
            pkgs.stdenv.cc
          ];

          # What the tests run over, here and in `dev test`.
          testRun = "--workspace";

          # nextest runs no doctests, and `cargo test` has no limit on one, so a limit on the whole
          # run is what ends a hung doctest.
          doctestLimit = "timeout 10m";

          # What the derivations share.
          common = {
            pname = "scaffold";
            inherit version src;
            strictDeps = true;
            cargoExtraArgs = "--locked";
            nativeBuildInputs = [ pkgs.protobuf ];
            nativeCheckInputs = [ pkgs.cargo-nextest ];
          };

          deps = craneLib.buildDepsOnly common;

          # The tests run in the sandbox as part of the build, in the profile that ships, so a system
          # whose package builds is one whose package passes them.
          scaffold = craneLib.buildPackage (
            common
            // {
              src = testSrc;
              cargoArtifacts = deps;

              # The tests talk over loopback, which Darwin's sandbox otherwise refuses.
              __darwinAllowLocalNetworking = true;

              NEXTEST_SHOW_PROGRESS = "counter";
              checkPhaseCargoCommand = ''
                cargo nextest run --cargo-profile "$CARGO_PROFILE" --profile ci \
                  --test-threads "$NIX_BUILD_CORES" --locked ${testRun}
                ${doctestLimit} cargo test --profile "$CARGO_PROFILE" --doc --locked ${testRun}
              '';

              meta = {
                description = "A Rust service to copy and build on";
                homepage = "https://github.com/lorenzolfm/scaffold";
                mainProgram = "scaffold";
                platforms = systems;
              };
            }
          );

          binary = pkgs.lib.getExe scaffold;

          # The package and what it links. The user is a number, as the image has no /etc/passwd to
          # name one in. The commit is read here and nowhere else, so a new commit rebuilds only the
          # image.
          uncheckedImage = pkgs.dockerTools.buildLayeredImage {
            name = common.pname;
            tag = "local";
            config = {
              Entrypoint = [ binary ];
              User = "65532:65532";
              Labels = {
                "org.opencontainers.image.revision" = self.rev or "dirty";
                "org.opencontainers.image.source" = scaffold.meta.homepage;
              };
            };
          };

          # An image that would run as root, or with anything but the package's binary in a `bin`,
          # doesn't build, as a package whose tests fail doesn't. That catches a shell or a compiler
          # under any name, as long as it installs to a `bin`, as they do. A list of names wouldn't,
          # and couldn't say "gcc": the binary links gcc's runtime libraries, and those stay.
          image = pkgs.runCommand "scaffold-image.tar.gz" { nativeBuildInputs = [ pkgs.jq ]; } ''
            tar -xzf ${uncheckedImage}

            config=$(jq -r '.[0].Config' manifest.json)
            user=$(jq -r '.config.User // ""' "$config")
            case "''${user%%:*}" in
              "" | 0 | root)
                echo "the image would run as root" >&2
                exit 1
                ;;
            esac

            jq -r '.[0].Layers[]' manifest.json | while read -r layer; do
              tar --list --absolute-names --file "$layer"
            done > files
            if grep -E '(^|/)s?bin/.' files | grep -vxF '${binary}'; then
              echo "the image holds the programs above, and it should hold only ${binary}" >&2
              exit 1
            fi

            ln -s ${uncheckedImage} "$out"
          '';

          # The run of clippy, which `dev clippy` makes in the tree you are editing and the check
          # below makes in the sandbox. Both in release, crane's profile, so that they read the same
          # `cfg(debug_assertions)`. Code behind that cfg is linted by neither.
          clippyRun = "--all-targets --workspace";

          # Against the dependencies the build compiled, so it compiles none of them again. `-D
          # warnings`, as every lint in Cargo.toml is set to `warn`, so without it the run always
          # passes and gates nothing.
          clippy = craneLib.cargoClippy (
            common
            // {
              src = lintSrc;
              cargoArtifacts = deps;
              cargoClippyExtraArgs = "${clippyRun} -- -D warnings";
              # A check: nothing to test, and no `target/` that anything builds on.
              doCheck = false;
              doInstallCargoArtifacts = false;
            }
          );

          fmtRust = craneLib.cargoFmt {
            inherit (common) pname version;
            src = pkgs.lib.fileset.toSource {
              root = ./.;
              fileset = pkgs.lib.fileset.unions [
                cargoFiles
                ./rustfmt.toml
              ];
            };
            cargoExtraArgs = "--all";
            doInstallCargoArtifacts = false;
          };

          fmtNix =
            pkgs.runCommand "scaffold-fmt-nix"
              {
                nativeBuildInputs = [ pkgs.nixfmt ];
                src = pkgs.lib.fileset.toSource {
                  root = ./.;
                  fileset = pkgs.lib.fileset.fileFilter (file: file.hasExt "nix") ./.;
                };
              }
              ''
                find "$src" -name '*.nix' -exec nixfmt --check {} +
                touch "$out"
              '';

          # The project CLI, and the only place the recipes are written down. They live in
          # nix/dev/commands, one file for each command, as nix strings. A script on disk would be a
          # second way to run them, one that bypasses the pinned toolchain, so `nix develop` and
          # `nix run .#dev` are the only ways in. writeShellApplication runs shellcheck over each
          # command at build time.
          dev = import ./nix/dev {
            inherit
              pkgs
              toolchain
              buildTools
              clippyRun
              testRun
              doctestLimit
              ;
            testTools = common.nativeCheckInputs;
          };
        in
        {
          packages = {
            # `dev` is exposed so that `nix run .#dev -- clippy` works without a devshell.
            inherit dev scaffold;
            default = scaffold;
          }
          # Darwin would put a Mach-O binary in a Linux image, so it has no image to build.
          // pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux { inherit image; };

          checks = {
            inherit clippy fmtRust fmtNix;
          };

          formatter = pkgs.writeShellApplication {
            name = "scaffold-fmt";
            # `nix fmt` can name paths, and an older nix always names one. `dev fmt` takes none, as
            # it formats the whole tree, which covers them. `--check` is the one word that goes
            # through.
            text = ''
              args=()
              for arg in "$@"; do
                if [ "$arg" = --check ]; then
                  args=(--check)
                fi
              done
              exec ${pkgs.lib.getExe dev} fmt "''${args[@]}"
            '';
          };

          shell = pkgs.mkShell {
            packages = buildTools ++ [
              dev
              pkgs.cargo-nextest
              pkgs.grpcurl
            ];

            shellHook = ''
              echo "scaffold: rust $(rustc --version | cut -d' ' -f2); run 'dev help' for the command set" >&2
            '';
          };
        };

      bySystem = nixpkgs.lib.genAttrs systems build;
    in
    {
      devShells = nixpkgs.lib.mapAttrs (_: built: { default = built.shell; }) bySystem;

      packages = nixpkgs.lib.mapAttrs (_: built: built.packages) bySystem;

      # clippy and the formatters.
      checks = nixpkgs.lib.mapAttrs (_: built: built.checks) bySystem;

      formatter = nixpkgs.lib.mapAttrs (_: built: built.formatter) bySystem;
    };
}
