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
            # A test reads it with `include_str!`, to show that the tracked settings boot.
            ./.env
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

          # The migrations, as the tests clone a template of them. So a new migration rebuilds the
          # package, as its tests run on it.
          testSrc = pkgs.lib.fileset.toSource {
            root = ./.;
            fileset = pkgs.lib.fileset.unions [
              cargoFiles
              ./.config/nextest.toml
              ./migrations
            ];
          };

          # `dev` and the devshell build from this one list.
          buildTools = [
            toolchain
            pkgs.coreutils
            pkgs.protobuf
            pkgs.stdenv.cc
          ];

          postgres = import ./nix/postgres.nix { inherit pkgs; };

          # What the tests run over, here and in `dev test`.
          testRun = "--workspace";

          # nextest runs no doctests, and `cargo test` has no limit on one, so a limit on the whole
          # run is what ends a hung doctest.
          doctestLimit = "timeout 10m";

          testPostgres = import ./nix/test-postgres.nix { inherit pkgs postgres; };

          # The cluster that a build's tests commit on, gone with the build. Each derivation that
          # names it gets one of its own. Not in `common`, as what `buildDepsOnly` takes is what
          # rebuilds the dependencies, and this changes with nix/postgres.nix.
          sandboxTestPostgres = testPostgres {
            directory = ''"$NIX_BUILD_TOP/test-postgres"'';
          };

          # One command's tests on that cluster, here and in `dev`. Over what the shell holds, whose
          # URL .envrc points at the checkout's own database, and whose PGREQUIREAUTH asks for what
          # this cluster doesn't do. `ssi-check` runs after a failure too, as what it looks for is
          # one cause of a failure. Trimmed, as a newline before the `||` wouldn't parse.
          onTestPostgres = command: ''
            DATABASE_URL="$(test-postgres up)"
            export DATABASE_URL PGREQUIREAUTH=none

            status=0
            ${pkgs.lib.trim command} || status=$?
            test-postgres ssi-check || status=$?
            if [ "$status" -ne 0 ]; then
              exit "$status"
            fi
          '';

          # What the derivations share. `--workspace`, as cargo otherwise takes only the root
          # package, and what only another member depends on would compile again on every change to
          # the code.
          common = {
            pname = "scaffold";
            inherit version src;
            strictDeps = true;
            cargoExtraArgs = "--locked --workspace";
            nativeBuildInputs = [ pkgs.protobuf ];
            nativeCheckInputs = [ pkgs.cargo-nextest ];
          };

          deps = craneLib.buildDepsOnly common;

          # The tests run in the sandbox as part of the build, in the profile that ships, so a
          # system whose package builds is one whose package passes them.
          scaffold = craneLib.buildPackage (
            common
            // {
              src = testSrc;
              cargoArtifacts = deps;
              nativeCheckInputs = common.nativeCheckInputs ++ [ sandboxTestPostgres ];

              # The tests talk over loopback, which Darwin's sandbox otherwise refuses.
              __darwinAllowLocalNetworking = true;

              NEXTEST_SHOW_PROGRESS = "counter";
              # A subshell, as the phase's own EXIT trap belongs to stdenv.
              checkPhaseCargoCommand = ''
                (
                  trap 'test-postgres remove' EXIT

                  ${onTestPostgres ''
                    cargo nextest run --cargo-profile "$CARGO_PROFILE" --profile ci \
                      --test-threads "$NIX_BUILD_CORES" --locked ${testRun}
                  ''}

                  ${doctestLimit} cargo test --profile "$CARGO_PROFILE" --doc --locked ${testRun}
                )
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
          # image, and it is `service.version` on everything the image exports. `RUST_LOG` is the
          # tracked `.env`'s, which the image doesn't ship, so a deployment that sets neither still
          # boots, and one that sets either replaces the image's.
          revision = self.rev or "dirty";
          uncheckedImage = pkgs.dockerTools.buildLayeredImage {
            name = common.pname;
            tag = "local";
            config = {
              Entrypoint = [ binary ];
              Env = [
                "SERVICE_VERSION=${revision}"
                "RUST_LOG=info"
              ];
              User = "65532:65532";
              Labels = {
                "org.opencontainers.image.revision" = revision;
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

          # clippy only warns of a `clippy.toml` path that it can't resolve, and `-D warnings`
          # doesn't reach that warning, as it is no lint. So a mistyped path turns its lint off and
          # the run passes. This runs `command`, its output where it would go, and fails on any
          # warning that points into `clippy.toml`: by where it points and not by what it says,
          # which differs with how the path is wrong ("does not refer to a reachable function",
          # "expected a function, found a struct") and can differ with the nightly. A path whose
          # crate clippy hasn't loaded gets no warning at all, which `db/tests/clippy_canaries.rs`
          # catches. A function of shell, and not a script, as crane's `cargoWithProfile` is one. It
          # leaves `$clippy_log` to its caller to remove: the sandbox goes, and `dev clippy` traps.
          clippyGated = command: ''
            clippy_log="$(mktemp)"
            { ${command} 2>&1 1>&3 | tee "$clippy_log" >&2; } 3>&1
            if grep --quiet --extended-regexp 'clippy\.toml:[0-9]+:[0-9]+' "$clippy_log"; then
              echo "clippy.toml has a path above that clippy can't resolve, so its lint is off" >&2
              exit 1
            fi
          '';

          # Against the dependencies the build compiled, so it compiles none of them again. `-D
          # warnings`, as every lint in Cargo.toml is set to `warn`, so without it the run always
          # passes and gates nothing.
          clippy = craneLib.cargoClippy (
            common
            // {
              src = lintSrc;
              cargoArtifacts = deps;
              # In place of crane's, which runs clippy ungated.
              buildPhase = ''
                runHook preBuild
                ${clippyGated "cargoWithProfile clippy --locked ${clippyRun} -- -D warnings"}
                runHook postBuild
              '';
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

          # The width of a line: rustfmt's, which every file is held to. rustfmt wraps a comment to
          # `comment_width`, so the two are one number.
          rustfmtConfig = builtins.fromTOML (builtins.readFile ./rustfmt.toml);
          width =
            assert pkgs.lib.assertMsg (
              rustfmtConfig.comment_width == rustfmtConfig.max_width
            ) "rustfmt.toml: comment_width and max_width differ";
            rustfmtConfig.max_width;

          lineWidth = import ./nix/line-width.nix { inherit pkgs width; };

          # Every file the flake holds, which is every file git tracks. So an edit to any file runs
          # it again, which costs one read of each.
          lineWidthCheck =
            pkgs.runCommand "scaffold-line-width"
              {
                nativeBuildInputs = [
                  lineWidth
                  pkgs.findutils
                ];
                src = pkgs.lib.fileset.toSource {
                  root = ./.;
                  fileset = ./.;
                };
              }
              ''
                cd "$src"
                find . -type f -print0 | xargs --null line-width
                touch "$out"
              '';

          # A field's `select_expression` is one value, as `db::queries` says: a tuple of columns
          # there is read by position, which `db::Run`'s shape can't see inside a struct. This
          # refuses one that opens with a parenthesis, across lines too, as rustfmt leaves an
          # attribute's contents as they are. Not a tuple that a function or a constant gives.
          selectExpressionsAreOneValue =
            pkgs.runCommand "scaffold-select-expressions"
              {
                nativeBuildInputs = [ pkgs.gnugrep ];
                src = pkgs.lib.fileset.toSource {
                  root = ./.;
                  fileset = pkgs.lib.fileset.fileFilter (file: file.hasExt "rs") ./.;
                };
              }
              ''
                cd "$src"
                status=0
                found="$(grep --recursive --files-with-matches --null-data --perl-regexp \
                  'select_expression\s*=\s*\(' .)" || status=$?
                case "$status" in
                  0)
                    printf '%s\n' "$found" >&2
                    echo "a select_expression is one value: give each column a field of its own" >&2
                    exit 1
                    ;;
                  1) ;;
                  *) exit "$status" ;;
                esac
                touch "$out"
              '';

          # What rots with nothing to check it: a down.sql that doesn't revert, and a schema.rs that
          # isn't what the migrations make. A down.sql can fail to revert without failing to run, so
          # each revert is compared with the schema from before that migration ran. One at a time,
          # as the migration that made a table would drop what a later down.sql left on it, and
          # reverting them all would show nothing. Not diesel's own table, which a revert leaves
          # behind. Not the data, as a good revert of seeded rows can leave a sequence further on.
          # Not what a dump of the schema leaves out, so a down.sql that leaves behind a role, or a
          # setting on the database, passes.
          #
          # Each path is named, as in `cargoFiles`, so one that is gone fails the evaluation. There
          # is no migration yet, so migrations/.gitkeep holds the directory, as diesel fails without
          # one. It stays: the job's step refuses a removal, and it sorts before any migration.
          migrations =
            pkgs.runCommand "scaffold-migrations"
              {
                nativeBuildInputs = [
                  (postgres.cluster { directory = ''"$NIX_BUILD_TOP/postgres"''; })
                  pkgs.diesel-cli
                  postgres.postgresql
                ];
                src = pkgs.lib.fileset.toSource {
                  root = ./.;
                  fileset = pkgs.lib.fileset.unions [
                    ./db/src/schema.rs
                    ./diesel.toml
                    ./migrations
                  ];
                };

                # The cluster listens on loopback, which Darwin's sandbox otherwise refuses.
                __darwinAllowLocalNetworking = true;
              }
              ''
                cd "$src"

                trap 'postgres-cluster stop' EXIT
                postgres-cluster start
                DATABASE_URL="$(postgres-cluster url)"
                export DATABASE_URL

                # A fixed key, as pg_dump writes a random one into each dump otherwise.
                dump() {
                  pg_dump --schema-only --restrict-key=check \
                    --exclude-table=__diesel_schema_migrations "$DATABASE_URL"
                }

                # With no migrations the pattern below would otherwise stand for itself.
                shopt -s nullglob

                # Through a directory that grows, as `diesel migration run` runs all that it finds.
                one_at_a_time="$NIX_BUILD_TOP/one-at-a-time"
                mkdir "$one_at_a_time"
                names=()
                for migration in migrations/*; do
                  name="$(basename "$migration")"
                  names+=("$name")
                  dump > "$NIX_BUILD_TOP/before-$name"
                  ln -s "$src/$migration" "$one_at_a_time/"
                  diesel migration run --migration-dir "$one_at_a_time"
                done

                # Last to first, the order that diesel reverts them in.
                for ((index = ''${#names[@]} - 1; index >= 0; index--)); do
                  name="''${names[index]}"
                  diesel migration revert --number=1 --migration-dir "$one_at_a_time"
                  dump > "$NIX_BUILD_TOP/reverted"
                  if ! diff -u "$NIX_BUILD_TOP/before-$name" "$NIX_BUILD_TOP/reverted"; then
                    echo "the down.sql of $name left behind what the diff above shows" >&2
                    exit 1
                  fi
                done

                diesel migration run

                # `start` read its settings back before any migration ran, and a setting that a
                # migration puts on the database or the role outranks the command line.
                if ! postgres-cluster start; then
                  echo "a migration changed a setting that postgres-cluster start reads back" >&2
                  exit 1
                fi

                # No column or domain has a default. A default is the schema deciding for the code,
                # so a writer that forgot the column still writes, and `DEFAULT now()` puts the
                # server's clock in a row whose other times are `conn.now()`. An identity column has
                # no default here, and a generated one is computed. Not diesel's own table, and not
                # the system's schemas, as `information_schema.time_stamp` has one.
                defaults="$(psql "$DATABASE_URL" --no-psqlrc --tuples-only --no-align --command "
                  SELECT format('the column %s.%I', c.oid::regclass, a.attname)
                    FROM pg_attrdef d
                    JOIN pg_attribute a ON (a.attrelid, a.attnum) = (d.adrelid, d.adnum)
                    JOIN pg_class c ON c.oid = d.adrelid
                    JOIN pg_namespace n ON n.oid = c.relnamespace
                   WHERE a.attgenerated = '''
                     AND c.relname <> '__diesel_schema_migrations'
                     AND n.nspname NOT IN ('pg_catalog', 'information_schema')
                  UNION ALL
                  SELECT format('the domain %s', t.oid::regtype)
                    FROM pg_type t
                    JOIN pg_namespace n ON n.oid = t.typnamespace
                   WHERE t.typtype = 'd'
                     AND t.typdefault IS NOT NULL
                     AND n.nspname NOT IN ('pg_catalog', 'information_schema')
                   ORDER BY 1")"
                if [ -n "$defaults" ]; then
                  echo "$defaults" >&2
                  echo "each has a default, and the migrations give none:" \
                    "the code writes each value" >&2
                  exit 1
                fi

                diesel print-schema > "$NIX_BUILD_TOP/schema.rs"
                if ! diff -u db/src/schema.rs "$NIX_BUILD_TOP/schema.rs"; then
                  echo "db/src/schema.rs isn't what the migrations make: run dev schema" >&2
                  exit 1
                fi

                touch "$out"
              '';

          testPostgresCheck = import ./nix/test-postgres-check.nix {
            inherit pkgs postgres sandboxTestPostgres;
          };

          # The project CLI, and the only place the recipes are written down. They live in
          # nix/dev/commands, one file for each command, as nix strings, and the Postgres ones call
          # nix/postgres.nix, as the sandbox starts the same cluster. A script on disk would be a
          # second way to run them, one that bypasses the pinned toolchain, so `nix develop` and
          # `nix run .#dev` are the only ways in. writeShellApplication runs shellcheck over each
          # command at build time.
          dev = import ./nix/dev {
            inherit
              pkgs
              toolchain
              buildTools
              clippyRun
              clippyGated
              testRun
              doctestLimit
              onTestPostgres
              postgres
              testPostgres
              lineWidth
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
            inherit
              clippy
              fmtRust
              fmtNix
              migrations
              ;
            lineWidth = lineWidthCheck;
            inherit selectExpressionsAreOneValue;
            testPostgres = testPostgresCheck;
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
              pkgs.diesel-cli
              pkgs.grpcurl
              postgres.postgresql
            ];

            shellHook = ''
              rust="$(rustc --version | cut -d' ' -f2)"
              echo "scaffold: rust $rust; run 'dev help' for the command set" >&2
            '';
          };
        };

      bySystem = nixpkgs.lib.genAttrs systems build;
    in
    {
      devShells = nixpkgs.lib.mapAttrs (_: built: { default = built.shell; }) bySystem;

      packages = nixpkgs.lib.mapAttrs (_: built: built.packages) bySystem;

      # clippy, the formatters, the migrations and the tests' cluster.
      checks = nixpkgs.lib.mapAttrs (_: built: built.checks) bySystem;

      formatter = nixpkgs.lib.mapAttrs (_: built: built.formatter) bySystem;
    };
}
