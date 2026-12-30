{
  description = "serialmint: bolt11 Cashu mint";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";
    rust-overlay.url = "github:oxalica/rust-overlay";
    rust-overlay.inputs.nixpkgs.follows = "nixpkgs";
    crane.url = "github:ipetkov/crane";
    advisory-db = {
      url = "github:rustsec/advisory-db";
      flake = false;
    };
  };

  outputs =
    inputs@{
      self,
      nixpkgs,
      rust-overlay,
      crane,
      advisory-db,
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

      build =
        system:
        let
          pkgs = import nixpkgs {
            inherit system;
            overlays = [ rust-overlay.overlays.default ];
          };

          toolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;

          craneLib = ((crane.mkLib pkgs).overrideToolchain toolchain).overrideScope (
            _: prev: { writeTOML = prev.writeTOMLViaRemarshal; }
          );

          files = import ./nix/files.nix {
            inherit (pkgs) lib;
            root = ./.;
          };
          inherit (files) sources;

          integrationTests = pkgs.writeText "serialmint-integration-tests" (
            pkgs.lib.concatMapStrings (file: "${file}\n") (
              pkgs.lib.sort builtins.lessThan files.integrationTests
            )
          );
          seesEveryTest = ''
            cargo metadata --no-deps --offline --format-version 1 |
              ${pkgs.lib.getExe pkgs.jq} --raw-output '
                (.workspace_root + "/") as $root
                | .packages[].targets[] | select(.kind == ["test"])
                | "./" + (.src_path | ltrimstr($root))
              ' | LC_ALL=C sort > "$NIX_BUILD_TOP/integration-tests"
            if ! diff -u ${integrationTests} "$NIX_BUILD_TOP/integration-tests"; then
              echo "cargo sees other integration tests here than the repository holds" >&2
              exit 1
            fi
          '';

          failsWithoutA = name: ''
            if [ -z "$(find . -type f -name '${name}' -print -quit)" ]; then
              echo "there is no ${name} here to check" >&2
              exit 1
            fi
          '';

          buildTools = [
            toolchain
            pkgs.coreutils
            pkgs.protobuf
            pkgs.stdenv.cc
          ];

          postgres = import ./nix/postgres.nix { inherit pkgs; };

          testRun = "--workspace";

          testTools = [ pkgs.cargo-nextest ];

          threadsMin = toString 8;

          doctestLimit = "timeout 10m";

          testPostgres = import ./nix/test-postgres.nix { inherit pkgs postgres; };

          sandboxTestPostgres = testPostgres {
            prefix = ''"$NIX_BUILD_TOP/pg"'';
          };

          onTestPostgres = command: ''
            ${import ./nix/test-postgres-lock.nix {
              inherit pkgs;
              command = "test-postgres";
              mode = "shared";
            }}
            DATABASE_URL="$(test-postgres up 8>&-)"
            export DATABASE_URL PGREQUIREAUTH=none

            status=0
            ${pkgs.lib.trim command} || status=$?
            test-postgres ssi-check || status=$?
            touch "$directory/idle"
            exec 8>&-
            if [ "$status" -ne 0 ]; then
              exit "$status"
            fi
          '';

          common = {
            pname = "serialmint";
            inherit version;
            src = sources.serialmint;
            strictDeps = true;
            cargoExtraArgs = "--locked --workspace";
            nativeBuildInputs = [ pkgs.protobuf ];
          };

          deps = craneLib.buildDepsOnly (
            common
            // {
              buildPhaseCargoCommand = "cargoWithProfile build ${common.cargoExtraArgs}";
              doCheck = false;
            }
          );

          rustTargetEnv = pkgs.lib.toUpper (
            builtins.replaceStrings [ "-" ] [ "_" ] pkgs.stdenv.hostPlatform.rust.rustcTarget
          );

          testCommon =
            common
            // {
              CARGO_PROFILE = "dev";
              CARGO_PROFILE_DEV_DEBUG = "0";
            }
            // pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
              nativeBuildInputs = common.nativeBuildInputs ++ [ pkgs.mold ];
              "CARGO_TARGET_${rustTargetEnv}_RUSTFLAGS" = "-C link-arg=-fuse-ld=mold";
            };

          onDeps = deps: {
            cargoArtifacts = deps;
            doCheck = false;
            doInstallCargoArtifacts = false;
            preBuild = ''
              touch "$NIX_BUILD_TOP/deps-unpacked"
            '';
            preInstall = ''
              cargo metadata --no-deps --offline --format-version 1 |
                ${pkgs.lib.getExe pkgs.jq} --raw-output '.packages[].name' |
                LC_ALL=C sort > "$NIX_BUILD_TOP/own-packages"
              find target/*/build -name invoked.timestamp \
                -newer "$NIX_BUILD_TOP/deps-unpacked" -printf '%P\n' |
                cut --delimiter=/ --fields=1 |
                LC_ALL=C sort --unique > "$NIX_BUILD_TOP/built-packages"
              LC_ALL=C comm -12 "$NIX_BUILD_TOP/own-packages" "$NIX_BUILD_TOP/built-packages" \
                > "$NIX_BUILD_TOP/own-packages-built"
              if [ ! -s "$NIX_BUILD_TOP/own-packages-built" ]; then
                echo "cargo's timestamps show no package of the workspace as built," \
                  "so they don't show what was built again either" >&2
                exit 1
              fi
              LC_ALL=C comm -13 "$NIX_BUILD_TOP/own-packages" "$NIX_BUILD_TOP/built-packages" \
                > "$NIX_BUILD_TOP/packages-built-again"
              if [ -s "$NIX_BUILD_TOP/packages-built-again" ]; then
                cat "$NIX_BUILD_TOP/packages-built-again" >&2
                echo "${deps.name} leaves out a build of each package above, so every commit" \
                  "builds it again: add what this runs to its cargo commands" >&2
                exit 1
              fi
            '';
          };

          keeping = deps: {
            builds = [ deps ];
            postInstall = ''
              ln --symbolic --target-directory="$out" ${deps}
            '';
          };

          depsTest = craneLib.buildDepsOnly (
            testCommon
            // {
              pname = "${common.pname}-test";
              buildPhaseCargoCommand = ''
                cargoWithProfile test --no-run --locked ${testRun}
              '';
              doCheck = false;
            }
          );

          tests = craneLib.mkCargoDerivation (
            testCommon
            // onDeps depsTest
            // keeping depsTest
            // {
              pnameSuffix = "-tests";
              src = sources.tests;
              nativeBuildInputs = testCommon.nativeBuildInputs ++ [
                pkgs.cargo-nextest
                sandboxTestPostgres
              ];

              __darwinAllowLocalNetworking = true;

              NEXTEST_SHOW_PROGRESS = "counter";
              buildPhaseCargoCommand = ''
                ${seesEveryTest}
                (
                  trap 'exec 8>&-; test-postgres remove' EXIT

                  test_threads="$NIX_BUILD_CORES"
                  if [ "$test_threads" -lt ${threadsMin} ]; then
                    test_threads=${threadsMin}
                  fi

                  ${onTestPostgres ''
                    cargo nextest run --cargo-profile "$CARGO_PROFILE" --profile ci \
                      --test-threads "$test_threads" --locked ${testRun}
                  ''}

                  ${doctestLimit} cargo test --profile "$CARGO_PROFILE" --doc --locked ${testRun}
                )
              '';
            }
          );

          serialmint = craneLib.buildPackage (
            common
            // onDeps deps
            // {
              meta = {
                description = "Bolt11 Cashu mint";
                homepage = "https://github.com/lorenzolfm/serialmint";
                mainProgram = "serialmint";
                platforms = systems;
              };
            }
          );

          binary = pkgs.lib.getExe serialmint;

          revisionOf = commit: if commit == null then "dirty" else commit;
          imageAt =
            commit:
            let
              revision = revisionOf commit;
              uncheckedImage = pkgs.dockerTools.buildLayeredImage {
                name = common.pname;
                tag = "local";
                contents = [ pkgs.dockerTools.caCertificates ];
                config = {
                  Entrypoint = [ binary ];
                  Env = pkgs.lib.optional (commit != null) "SERIALMINT_COMMIT=${revision}" ++ [
                    "SERVICE_VERSION=${revision}"
                    "RUST_LOG=info"
                    "DRAIN_SECONDS=4"
                    "MIGRATE_WAIT_SECONDS=60"
                    "ADMIN_HASHER_SLOTS=2"
                    "ADMIN_ERROR_FLOOR_MILLIS=1000"
                    "TRUSTED_PROXIES=none"
                  ];
                  User = "65532:65532";
                  Labels = {
                    "org.opencontainers.image.revision" = revision;
                    "org.opencontainers.image.source" = serialmint.meta.homepage;
                  };
                };
              };
            in
            pkgs.runCommand "serialmint-image.tar.gz" { nativeBuildInputs = [ pkgs.jq ]; } ''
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
              if ! grep -qE '^(\./|/)?etc/ssl/certs/ca-bundle\.crt$' files; then
                echo "the image has no system root certificates, so its TLS trusts no server" >&2
                exit 1
              fi

              ln -s ${uncheckedImage} "$out"
            '';

          adminWeb = import ./nix/admin-web.nix {
            inherit pkgs;
            src = sources.adminWeb;
            source = serialmint.meta.homepage;
          };

          adminImage = import ./nix/admin-image.nix {
            inherit pkgs;
            web = adminWeb;
            source = serialmint.meta.homepage;
          };

          runnerEntrypoint = import ./nix/runner-entrypoint.nix { inherit pkgs systems; };

          fuzzImage = import ./nix/fuzz-image.nix {
            inherit
              pkgs
              craneLib
              version
              runnerEntrypoint
              ;
            src = sources.fuzzBuilt;
            garimpoToml = ./garimpo.toml;
            inherit (serialmint.meta) homepage;
          };

          mutantsImage = import ./nix/mutants-image.nix {
            inherit
              pkgs
              craneLib
              toolchain
              runnerEntrypoint
              ;
            src = sources.mutantsWorkspace;
            garimpoToml = ./garimpo.toml;
            inherit (serialmint.meta) homepage;
          };

          shippedAt = commit: {
            image = imageAt commit;
            adminImage = adminImage.imageAt (revisionOf commit);
          };

          batchImagesAt = commit: {
            fuzzImage = fuzzImage.imageAt (revisionOf commit);
            mutantsImage = mutantsImage.imageAt (revisionOf commit);
          };

          clippyRun = "--all-targets --workspace";

          isolatedCrates = [
            "blind_index"
            "cashu"
            "database"
            "features"
            "handlers"
            "keytext"
            "mcp"
            "password"
            "seal"
            "stop"
            "totp"
            "webauthn"
          ];

          clippyGated = command: ''
            clippy_log="$(mktemp)"
            { ${pkgs.lib.trim command} 2>&1 1>&3 | tee "$clippy_log" >&2; } 3>&1
            if grep --quiet --extended-regexp 'clippy\.toml:[0-9]+:[0-9]+' "$clippy_log"; then
              echo "clippy.toml has a path above that clippy can't resolve, so its lint is off" >&2
              rm -f "$clippy_log"
              exit 1
            fi
            rm -f "$clippy_log"
          '';

          clippyRuns = [ clippyRun ] ++ map (crate: "-p ${crate} --lib") isolatedCrates;

          testOnlyQueriesRun = "--workspace --lib --bins";

          depsCheck = craneLib.buildDepsOnly (
            common
            // {
              pname = "${common.pname}-check";
              buildPhaseCargoCommand = pkgs.lib.concatMapStringsSep "\n" (
                run: "cargoWithProfile check --locked ${run}"
              ) (clippyRuns ++ [ testOnlyQueriesRun ]);
              doCheck = false;
            }
          );

          clippy = craneLib.cargoClippy (
            common
            // onDeps depsCheck
            // keeping depsCheck
            // {
              src = sources.clippy;
              buildPhase = ''
                runHook preBuild
                ${seesEveryTest}
                ${pkgs.lib.concatMapStringsSep "\n" (
                  run: clippyGated "cargoWithProfile clippy --locked ${run} -- -D warnings"
                ) clippyRuns}
                runHook postBuild
              '';
            }
          );

          testOnlyQueries = craneLib.mkCargoDerivation (
            common
            // onDeps depsCheck
            // {
              pnameSuffix = "-test-only-queries";
              src = sources.testOnlyQueries;
              nativeBuildInputs = common.nativeBuildInputs ++ [
                (import ./nix/test-only-queries.nix { inherit pkgs testOnlyQueriesRun; })
              ];
              buildPhaseCargoCommand = "test-only-queries";
            }
          );

          denyRun = "--locked --workspace check advisories bans sources";

          deny = {
            tools = [
              toolchain
              pkgs.cargo-deny
              pkgs.coreutils
              pkgs.findutils
              pkgs.git
              pkgs.gnused
            ];
            src = sources.deny;
            text = ''
              export CARGO_HOME="$HOME/cargo"
              mkdir "$CARGO_HOME"
              cp ${craneLib.vendorCargoDeps { src = sources.deny; }}/config.toml "$CARGO_HOME"

              databases="$HOME/advisory-dbs"
              database="$databases/advisory-db-3157b0e258782691"
              mkdir "$databases"
              cp --recursive --no-preserve=mode ${advisory-db} "$database"
              export GIT_AUTHOR_DATE="@${toString advisory-db.lastModified}"
              export GIT_COMMITTER_DATE="$GIT_AUTHOR_DATE"
              git -C "$database" -c init.defaultBranch=main init --quiet
              git -C "$database" add --all
              git -C "$database" -c user.name=nix -c user.email=nix@localhost \
                commit --quiet --message ${advisory-db.rev}

              sed --expression "/^\[advisories\]$/a db-path = \"$databases\"" \
                --expression 's/^yanked = .*$/yanked = "allow"/' \
                deny.toml > "$HOME/deny.toml"

              cp --recursive --no-preserve=mode . "$HOME/repository"
              cd "$HOME/repository"
              find . -name Cargo.toml -printf '%h/src\n' | while read -r crate; do
                mkdir --parents "$crate"
                touch "$crate/lib.rs"
              done
              cargo deny --offline --config "$HOME/deny.toml" ${denyRun}
            '';
          };

          fmtRust =
            let
              rustfmt = import ./nix/rustfmt.nix { inherit pkgs toolchain; };
            in
            {
              tools = [
                toolchain
                pkgs.coreutils
                pkgs.diffutils
              ];
              src = sources.fmtRust;
              text = ''
                ${seesEveryTest}
                RUSTFMT=${rustfmt} cargo fmt --all -- --check
                RUSTFMT=${rustfmt} cargo fmt --manifest-path fuzz/Cargo.toml --all -- --check
              '';
            };

          fmtNix = {
            tools = [
              pkgs.findutils
              pkgs.nixfmt
            ];
            src = sources.fmtNix;
            text = ''
              ${failsWithoutA "*.nix"}
              find . -name '*.nix' -exec nixfmt --check {} +
            '';
          };

          fmtProto = {
            tools = [
              pkgs.buf
              pkgs.diffutils
            ];
            src = sources.fmtProto;
            text = "buf format --diff --exit-code";
          };

          rustfmtConfig = builtins.fromTOML (builtins.readFile ./rustfmt.toml);
          width = rustfmtConfig.max_width;

          mutantsConfig = builtins.fromTOML (builtins.readFile ./.cargo/mutants.toml);
          mutantTimeoutSeconds =
            assert pkgs.lib.assertMsg (
              mutantsConfig ? minimum_test_timeout
            ) ".cargo/mutants.toml: minimum_test_timeout is not set";
            mutantsConfig.minimum_test_timeout;
          nextestConfig = builtins.fromTOML (builtins.readFile ./.config/nextest.toml);
          nextestDefault = nextestConfig.profile.default;
          wholeSeconds =
            file: name: duration:
            let
              seconds = builtins.match "([0-9]+)s" duration;
            in
            assert pkgs.lib.assertMsg (
              seconds != null
            ) "${file}: ${name}, ${duration}, is not in whole seconds";
            pkgs.lib.toInt (builtins.head seconds);
          longest = pkgs.lib.foldl' pkgs.lib.max 0;
          slowTimeoutLimitSeconds =
            where: timeout:
            let
              file = ".config/nextest.toml: ${where}";
            in
            assert pkgs.lib.assertMsg (builtins.isAttrs timeout)
              "${file}: slow-timeout is unset or a bare period, which ends no test";
            assert pkgs.lib.assertMsg (
              timeout ? terminate-after
            ) "${file}: slow-timeout has no terminate-after, so it ends no test";
            assert pkgs.lib.assertMsg (
              (timeout.on-timeout or "fail") == "fail"
            ) "${file}: slow-timeout's on-timeout, ${timeout.on-timeout}, passes a hung test";
            wholeSeconds file "slow-timeout's period" timeout.period * timeout.terminate-after
            + wholeSeconds file "slow-timeout's grace-period" (timeout.grace-period or "10s");
          retriedSeconds =
            where: limit: retries:
            let
              file = ".config/nextest.toml: ${where}";
              policy = if builtins.isInt retries then { count = retries; } else retries;
              backoff = policy.backoff or "fixed";
              seconds = name: wholeSeconds file "retries' ${name}";
              delay = seconds "delay" (policy.delay or "0s");
              maxDelay = pkgs.lib.mapNullable (seconds "max-delay") (policy.max-delay or null);
              capped = next: if maxDelay == null then next else pkgs.lib.min next maxDelay;
              exponential =
                builtins.foldl'
                  (delays: _: {
                    next = capped (delays.next * 2);
                    sum = delays.sum + delays.next;
                  })
                  {
                    next = capped delay;
                    sum = 0;
                  }
                  (builtins.genList (_: null) policy.count);
              delaysSeconds = if backoff == "fixed" then policy.count * delay else exponential.sum;
            in
            assert pkgs.lib.assertMsg (builtins.elem backoff [
              "fixed"
              "exponential"
            ]) "${file}: retries' backoff, ${backoff}, is neither fixed nor exponential";
            (policy.count + 1) * limit + delaysSeconds;
          nextestLimitSeconds =
            let
              overrides = nextestDefault.overrides or [ ];
              nameOf = override: "the override for ${override.filter or "a platform"}";
              overridesWith = name: builtins.filter (override: override ? ${name}) overrides;
              limitOf = override: slowTimeoutLimitSeconds (nameOf override) override.slow-timeout;
              profileTimeout = nextestDefault.slow-timeout or null;
              limit = longest (
                [ (slowTimeoutLimitSeconds "profile.default" profileTimeout) ]
                ++ map limitOf (overridesWith "slow-timeout")
              );
              retried = override: retriedSeconds (nameOf override) limit override.retries;
            in
            longest (
              [ (retriedSeconds "profile.default" limit (nextestDefault.retries or 0)) ]
              ++ map retried (overridesWith "retries")
            );
          mutantsRunDefaultProfile = pkgs.lib.assertMsg (builtins.elem "--profile=default" (
            mutantsConfig.additional_cargo_test_args or [ ]
          )) ".cargo/mutants.toml: additional_cargo_test_args doesn't pin --profile=default";
          mutantsPassNoNextestConfig =
            let
              cargoArgs = mutantsConfig.additional_cargo_args or [ ];
              testArgs = mutantsConfig.additional_cargo_test_args or [ ];
              passed = cargoArgs ++ testArgs;
              options = "--(retries|config-file|tool-config-file)(=.*)?";
              found = builtins.filter (arg: builtins.match options arg != null) passed;
            in
            pkgs.lib.assertMsg (
              found == [ ]
            ) ".cargo/mutants.toml: ${builtins.head found} changes the config the check reads";
          testStartSecondsMax = 60;
          mutantTimeoutOutlastsNextest =
            pkgs.lib.assertMsg (mutantTimeoutSeconds > testStartSecondsMax + nextestLimitSeconds)
              (
                ".cargo/mutants.toml: minimum_test_timeout, ${toString mutantTimeoutSeconds}s, "
                + "is not above the ${toString testStartSecondsMax}s a test may wait to start "
                + "and the ${toString nextestLimitSeconds}s that .config/nextest.toml gives it"
              );

          lineWidth = import ./nix/line-width.nix { inherit pkgs width; };

          lineWidthCheck = {
            tools = [
              lineWidth
              pkgs.findutils
            ];
            src = sources.lineWidth;
            text = ''
              ${failsWithoutA "*"}
              find . -type f -print0 | xargs --null line-width
            '';
          };

          devLint =
            let
              command = import ./nix/dev/commands/lint.nix { inherit pkgs; };
            in
            {
              inherit (command) tools;
              src = sources.devLint;
              text = ''
                cp --recursive . "$HOME/repository"
                chmod --recursive u+w "$HOME/repository"
                cd "$HOME/repository"
                git init --quiet
                git add --force .
                set -- --without-base
                ${command.text}
              '';
            };

          vulnixWhitelist =
            let
              inherit (pkgs) lib;
              entries = builtins.fromTOML (builtins.readFile ./vulnix.toml);
              listOf =
                matches: values:
                builtins.isList values
                && values != [ ]
                && lib.all (value: builtins.isString value && matches value) values;
              right =
                entry:
                builtins.isAttrs entry
                &&
                  builtins.attrNames entry == [
                    "comment"
                    "cve"
                    "until"
                  ]
                && listOf (cve: builtins.match "CVE-[0-9]{4}-[0-9]{4,}" cve != null) entry.cve
                && listOf (line: builtins.match "[[:space:]]*" line == null) entry.comment
                && builtins.isString entry.until
                && builtins.match "[0-9]{4}-[0-9]{2}-[0-9]{2}" entry.until != null;
              wrong = lib.filterAttrs (_: entry: !right entry) entries;
            in
            assert lib.assertMsg (wrong == { }) (
              "vulnix.toml: these need CVE ids in cve, a YYYY-MM-DD in until and lines in comment, "
              + "and nothing else: "
              + toString (builtins.attrNames wrong)
            );
            {
              tools = [ pkgs.coreutils ];
              text = ''
                latest="$(date --utc --date 'today + 6 months' +%F)"
                entries=(${
                  lib.escapeShellArgs (
                    lib.concatLists (
                      lib.mapAttrsToList (name: entry: [
                        name
                        entry.until
                      ]) entries
                    )
                  )
                })
                for ((index = 0; index < ''${#entries[@]}; index += 2)); do
                  name="''${entries[index]}"
                  until="''${entries[index + 1]}"
                  if [ "$(date --utc --date "$until" +%F 2>/dev/null)" != "$until" ]; then
                    echo "vulnix.toml: $name's until, $until, is no day of the calendar" >&2
                    exit 1
                  fi
                  if [[ "$until" > "$latest" ]]; then
                    echo "vulnix.toml: $name's until, $until, is past $latest," \
                      "6 months from today" >&2
                    exit 1
                  fi
                done
              '';
            };

          selectExpressionsAreOneValue = {
            tools = [
              pkgs.findutils
              pkgs.gnugrep
            ];
            src = sources.selectExpressionsAreOneValue;
            text = ''
              ${failsWithoutA "*.rs"}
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
            '';
          };

          attestedLastRelease =
            let
              parsed = builtins.fromTOML (builtins.readFile ./.config/migrations-last-release.toml);
              names = parsed.migrations or null;
            in
            assert pkgs.lib.assertMsg (
              builtins.attrNames parsed == [ "migrations" ]
              && builtins.isList names
              && pkgs.lib.all (name: builtins.isString name && name != "") names
            ) ".config/migrations-last-release.toml: expected migrations = [ \"...\" ]";
            names;

          migrations =
            pkgs.runCommand "serialmint-migrations"
              {
                nativeBuildInputs = [
                  (postgres.cluster { directory = ''"$NIX_BUILD_TOP/postgres"''; })
                  pkgs.diesel-cli
                  pkgs.gawk
                  postgres.postgresql
                ];
                src = sources.migrations;

                __darwinAllowLocalNetworking = true;
              }
              ''
                cd "$src"

                trap 'postgres-cluster stop' EXIT
                postgres-cluster start
                DATABASE_URL="$(postgres-cluster url)"
                export DATABASE_URL

                dump() {
                  pg_dump --schema-only --restrict-key=check \
                    --exclude-table=__diesel_schema_migrations "$DATABASE_URL"
                }

                catalog() {
                  psql "$DATABASE_URL" --no-psqlrc --quiet --tuples-only --no-align \
                    --field-separator=$'\t' --set=ON_ERROR_STOP=1 <<'SQL'
                  CREATE FUNCTION pg_temp.domain_rejects_null(type_oid oid) RETURNS boolean
                    LANGUAGE plpgsql AS $$
                  DECLARE
                    schema_name name;
                    type_name name;
                    base oid;
                  BEGIN
                    SELECT n.nspname, t.typname, t.typbasetype
                      INTO schema_name, type_name, base
                      FROM pg_type t
                      JOIN pg_namespace n ON n.oid = t.typnamespace
                     WHERE t.oid = type_oid;
                    IF base IS NULL OR base = 0 THEN
                      RETURN FALSE;
                    END IF;
                    EXECUTE format('SELECT NULL::%I.%I', schema_name, type_name);
                    RETURN FALSE;
                  EXCEPTION
                    WHEN not_null_violation OR check_violation THEN
                      RETURN TRUE;
                  END
                  $$;
                  SELECT 'rel', c.oid, n.nspname, c.relname, c.relkind
                    FROM pg_class c
                    JOIN pg_namespace n ON n.oid = c.relnamespace
                   WHERE c.relkind IN ('r', 'p', 'v', 'm', 'S', 'f', 'c')
                     AND c.relname <> '__diesel_schema_migrations'
                     AND n.nspname !~ '^pg_'
                     AND n.nspname <> 'information_schema';
                  SELECT 'att', a.attrelid, a.attnum, n.nspname, c.relname, c.relkind,
                         a.attname, a.atttypid, a.atttypmod, a.attcollation, a.attnotnull,
                         a.attidentity, a.attgenerated, pg_temp.domain_rejects_null(a.atttypid)
                    FROM pg_attribute a
                    JOIN pg_class c ON c.oid = a.attrelid
                    JOIN pg_namespace n ON n.oid = c.relnamespace
                   WHERE a.attnum > 0
                     AND NOT a.attisdropped
                     AND c.relkind IN ('r', 'p', 'v', 'm', 'f', 'c')
                     AND c.relname <> '__diesel_schema_migrations'
                     AND n.nspname !~ '^pg_'
                     AND n.nspname <> 'information_schema';
                  SELECT 'typ', t.oid, n.nspname, t.typname, t.typtype, t.typnotnull
                    FROM pg_type t
                    JOIN pg_namespace n ON n.oid = t.typnamespace
                   WHERE t.typtype IN ('c', 'd', 'e', 'r', 'm')
                     AND (t.typrelid = 0 OR EXISTS (
                       SELECT 1 FROM pg_class c WHERE c.oid = t.typrelid AND c.relkind = 'c'
                     ))
                     AND n.nspname !~ '^pg_'
                     AND n.nspname <> 'information_schema';
                  SELECT 'enm', e.oid, e.enumtypid, n.nspname, t.typname, e.enumlabel
                    FROM pg_enum e
                    JOIN pg_type t ON t.oid = e.enumtypid
                    JOIN pg_namespace n ON n.oid = t.typnamespace
                   WHERE n.nspname !~ '^pg_'
                     AND n.nspname <> 'information_schema';
                  SELECT 'prc', p.oid, n.nspname, p.proname,
                         pg_get_function_identity_arguments(p.oid), p.prorettype,
                         CASE WHEN p.prokind IN ('f', 'p', 'w')
                           THEN md5(pg_get_functiondef(p.oid))
                           ELSE '''
                         END
                    FROM pg_proc p
                    JOIN pg_namespace n ON n.oid = p.pronamespace
                   WHERE n.nspname !~ '^pg_'
                     AND n.nspname <> 'information_schema';
                  SELECT 'trg', t.oid, t.tgrelid, n.nspname, c.relname, t.tgname,
                         t.tgenabled, md5(pg_get_triggerdef(t.oid))
                    FROM pg_trigger t
                    JOIN pg_class c ON c.oid = t.tgrelid
                    JOIN pg_namespace n ON n.oid = c.relnamespace
                   WHERE NOT t.tgisinternal
                     AND n.nspname !~ '^pg_'
                     AND n.nspname <> 'information_schema';
                  SELECT 'idx', i.indexrelid, i.indrelid, n.nspname, c.relname, ic.relname,
                         i.indisunique
                    FROM pg_index i
                    JOIN pg_class c ON c.oid = i.indrelid
                    JOIN pg_class ic ON ic.oid = i.indexrelid
                    JOIN pg_namespace n ON n.oid = c.relnamespace
                   WHERE c.relname <> '__diesel_schema_migrations'
                     AND n.nspname !~ '^pg_'
                     AND n.nspname <> 'information_schema';
                  SELECT 'con', con.oid,
                         CASE WHEN con.conrelid <> 0 THEN 'rel' ELSE 'typ' END,
                         CASE WHEN con.conrelid <> 0 THEN con.conrelid ELSE con.contypid END,
                         n.nspname,
                         CASE WHEN con.conrelid <> 0 THEN c.relname ELSE t.typname END,
                         con.conname, con.contype
                    FROM pg_constraint con
                    JOIN pg_namespace n ON n.oid = con.connamespace
                    LEFT JOIN pg_class c ON c.oid = con.conrelid
                    LEFT JOIN pg_type t ON t.oid = con.contypid
                   WHERE con.contype IN ('c', 'f', 'p', 'u', 'x', 'n')
                     AND (c.relname IS NULL OR c.relname <> '__diesel_schema_migrations')
                     AND n.nspname !~ '^pg_'
                     AND n.nspname <> 'information_schema';
                SQL
                }

                declare -A attested=()
                ${pkgs.lib.concatMapStringsSep "\n                " (
                  name: "attested[${pkgs.lib.escapeShellArg name}]=1"
                ) attestedLastRelease}

                shopt -s nullglob

                one_at_a_time="$NIX_BUILD_TOP/one-at-a-time"
                mkdir "$one_at_a_time"
                names=()
                declare -A seen=()
                for migration in migrations/*; do
                  name="$(basename "$migration")"
                  names+=("$name")
                  seen["$name"]=1
                  dump > "$NIX_BUILD_TOP/before-$name"
                  catalog > "$NIX_BUILD_TOP/catalog-before-$name"
                  ln -s "$src/$migration" "$one_at_a_time/"
                  diesel migration run --migration-dir "$one_at_a_time"
                  catalog > "$NIX_BUILD_TOP/catalog-after-$name"
                  is_attested=0
                  if [ -n "''${attested["$name"]:-}" ]; then
                    is_attested=1
                  fi
                  gawk --assign migration="$name" --assign attested="$is_attested" \
                    --file ${./nix/migrations-catalog.awk} \
                    "$NIX_BUILD_TOP/catalog-before-$name" "$NIX_BUILD_TOP/catalog-after-$name"
                done

                for name in "''${!attested[@]}"; do
                  if [ -z "''${seen["$name"]:-}" ]; then
                    echo "$name in .config/migrations-last-release.toml names no migration" >&2
                    exit 1
                  fi
                done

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

                if ! postgres-cluster start; then
                  echo "a migration changed a setting that postgres-cluster start reads back" >&2
                  exit 1
                fi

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
                  SELECT format('the column %s.%I, GENERATED BY DEFAULT',
                                c.oid::regclass, a.attname)
                    FROM pg_attribute a
                    JOIN pg_class c ON c.oid = a.attrelid
                    JOIN pg_namespace n ON n.oid = c.relnamespace
                   WHERE a.attidentity = 'd'
                     AND NOT a.attisdropped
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

                first_normal_object_id=16384
                commented="$(psql "$DATABASE_URL" --no-psqlrc --tuples-only --no-align --command "
                  SELECT pg_describe_object(d.classoid, d.objoid, d.objsubid)
                    FROM pg_description d
                   WHERE d.objoid >= $first_normal_object_id
                  UNION ALL
                  SELECT pg_describe_object(s.classoid, s.objoid, 0)
                    FROM pg_shdescription s
                   WHERE s.objoid >= $first_normal_object_id
                   ORDER BY 1")"
                if [ -n "$commented" ]; then
                  echo "$commented" >&2
                  echo "each has a COMMENT ON: say it in a name, a type or a check" >&2
                  exit 1
                fi

                diesel print-schema > "$NIX_BUILD_TOP/schema.rs"
                if ! diff -u database/src/schema.rs "$NIX_BUILD_TOP/schema.rs"; then
                  echo "database/src/schema.rs isn't what the migrations make: run dev schema" >&2
                  exit 1
                fi

                touch "$out"
              '';

          testPostgresCheck = import ./nix/test-postgres-check.nix {
            inherit
              pkgs
              postgres
              sandboxTestPostgres
              onTestPostgres
              ;
          };

          dev = import ./nix/dev {
            inherit
              pkgs
              toolchain
              buildTools
              clippyRun
              clippyGated
              isolatedCrates
              denyRun
              testRun
              testTools
              doctestLimit
              onTestPostgres
              postgres
              testPostgres
              lineWidth
              ;
          };
          formatter = pkgs.writeShellApplication {
            name = "serialmint-fmt";
            text = ''
              args=()
              for arg in "$@"; do
                case "$arg" in
                  --check) args=(--check) ;;
                  .) ;;
                  -*)
                    echo "nix fmt: unknown option '$arg'" >&2
                    exit 2
                    ;;
                  *) echo "nix fmt: ignored '$arg', as dev fmt formats the whole tree" >&2 ;;
                esac
              done
              exec ${pkgs.lib.getExe dev} fmt "''${args[@]}"
            '';
          };

          deployScript =
            let
              script = import ./nix/deploy.nix {
                inherit pkgs;
                image = "/image";
                adminImage = "/admin-image";
                checkPhase = "";
              };
            in
            {
              tools = [ pkgs.shellcheck ];
              text = "shellcheck ${pkgs.lib.getExe script}";
            };

          lint = import ./nix/lint.nix {
            inherit pkgs;
            builds = [ dev ];
            checks = {
              inherit
                deny
                devLint
                fmtNix
                fmtProto
                fmtRust
                selectExpressionsAreOneValue
                vulnixWhitelist
                ;
              formatter = {
                tools = [ dev ];
                text = ''
                  dev help > /dev/null
                  test -x ${pkgs.lib.getExe formatter}
                '';
              };
              lineWidth = lineWidthCheck;
            }
            // pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux { inherit deployScript; };
          };

          checkedCommit = "0123456789abcdef0123456789abcdef01234567";
          checkedImage = imageAt checkedCommit;

          imageStarts =
            pkgs.runCommand "serialmint-image-starts"
              {
                builds = [
                  checkedImage
                  deps
                  serialmint
                ];
                nativeBuildInputs = [
                  (postgres.cluster {
                    directory = ''"$NIX_BUILD_TOP/postgres"'';
                    reach = postgres.socket;
                    settings = {
                      fsync = "off";
                      synchronous_commit = "off";
                      full_page_writes = "off";
                    };
                  })
                  pkgs.jq
                  pkgs.openssl
                  pkgs.patchelf
                ];
              }
              ''
                tar -xzf ${checkedImage}
                config=$(jq -r '.[0].Config' manifest.json)

                label=$(jq -r '.config.Labels["org.opencontainers.image.revision"]' "$config")
                if [ "$label" != ${checkedCommit} ]; then
                  echo "the image's label says $label and this build is of ${checkedCommit}" >&2
                  exit 1
                fi

                if ! jq --exit-status --arg binary ${binary} '.config.Entrypoint == [$binary]' \
                  "$config" > /dev/null; then
                  echo "the image's entrypoint is $(jq -c '.config.Entrypoint' "$config")," \
                    "not ${binary}" >&2
                  exit 1
                fi
                if ! jq -e --arg rev "$label" '
                  (.config.Env | map(select(startswith("SERVICE_VERSION=")))) ==
                    ["SERVICE_VERSION=" + $rev] and
                  (.config.Env | map(select(startswith("SERIALMINT_COMMIT=")))) ==
                    ["SERIALMINT_COMMIT=" + $rev]
                ' "$config" > /dev/null; then
                  echo "the image environment disagrees with its revision" >&2
                  exit 1
                fi
                mapfile -t environment < <(jq -r '.config.Env[]' "$config")

                root="$NIX_BUILD_TOP/root"
                mkdir "$root"
                jq -r '.[0].Layers[]' manifest.json | while read -r layer; do
                  tar --extract --file "$layer" --directory "$root"
                done
                chmod --recursive a-w "$root"
                libraries=("$root"/nix/store/*/lib)
                loader=(
                  "$root$(patchelf --print-interpreter "$root${binary}")"
                  --library-path "$(IFS=:; echo "''${libraries[*]}")"
                )
                "''${loader[@]}" --list "$root${binary}" | tee linked
                if grep --fixed-strings ' => ' linked | grep --invert-match --fixed-strings \
                  " => $root/"; then
                  echo "the image lacks each library above, which its program links" >&2
                  exit 1
                fi

                logs="$NIX_BUILD_TOP/logs"
                pid=""
                stop() {
                  if [ -n "$pid" ]; then
                    kill "$pid" 2> /dev/null || true
                    wait "$pid" || true
                  fi
                  postgres-cluster stop
                }
                trap stop EXIT
                postgres-cluster start

                blind_index_key=$(openssl rand -base64 64)
                mint_seed=$(openssl rand -base64 64)
                lnd_tls_cert=$(
                  printf -- '-----BEGIN CERTIFICATE-----\naW1hZ2U=\n-----END CERTIFICATE-----\n' \
                    | base64 | tr -d '\n'
                )
                database_url="$(postgres-cluster url)"
                cd "$root"
                env --ignore-environment "''${environment[@]}" \
                  GRPC_SOCKET=127.0.0.1:0 \
                  REST_SOCKET=127.0.0.1:0 \
                  ADMIN_GRPC_SOCKET=127.0.0.1:0 \
                  WEBAUTHN_RELYING_PARTY_ID=localhost \
                  WEBAUTHN_ORIGIN=http://localhost \
                  DATABASE_URL="$database_url" \
                  CIPHER_KEY_SENSITIVE="$(openssl rand -base64 32)" \
                  CIPHER_KEY_REGULAR="$(openssl rand -base64 32)" \
                  CIPHER_KEY_TOTP="$(openssl rand -base64 32)" \
                  CIPHER_KEY_ADMIN_LOG="$(openssl rand -base64 32)" \
                  BLIND_INDEX_KEY="''${blind_index_key//$'\n'/}" \
                  MINT_SEED="''${mint_seed//$'\n'/}" \
                  LND_ENDPOINT=https://127.0.0.1:1 \
                  LND_TLS_CERT="$lnd_tls_cert" \
                  LND_MACAROON="$(openssl rand -hex 32)" \
                  "''${loader[@]}" --argv0 ${binary} "$root${binary}" > "$logs" 2>&1 &
                pid=$!

                timeout 60 tail --pid="$pid" --follow /dev/null || true
                cat "$logs"
                if kill -0 "$pid" 2> /dev/null; then
                  echo "the image stayed running despite unreachable LND" >&2
                  exit 1
                fi
                status=0
                wait "$pid" || status=$?
                pid=""
                if [ "$status" != 1 ]; then
                  echo "the image exited with $status, expected 1 when LND is unreachable" >&2
                  exit 1
                fi
                for line in ' migration run version=' ' migrated count=' ' stopped error=LND: '; do
                  if ! grep --quiet --fixed-strings -- "$line" "$logs"; then
                    echo "the image's logs have no line with '$line'" >&2
                    exit 1
                  fi
                done
                if grep --quiet --fixed-strings -- ' listening ' "$logs"; then
                  echo "the image opened listening sockets despite LND probe failure" >&2
                  exit 1
                fi

                mkdir "$out"
                ln --symbolic --target-directory="$out" ${deps} ${serialmint}
              '';

          packagesAt =
            commit:
            {
              inherit
                adminWeb
                deps
                depsCheck
                depsTest
                dev
                serialmint
                ;
              default = serialmint;
            }
            // pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux (
              shippedAt commit // batchImagesAt commit
            )
            // pkgs.lib.optionalAttrs deploys {
              deploy = import ./nix/deploy.nix (shippedAt commit // { inherit pkgs; });
            };
          packages = packagesAt (self.rev or null);

          checks = {
            inherit
              clippy
              lint
              migrations
              testOnlyQueries
              tests
              ;
            testPostgres = testPostgresCheck;
          }
          // (
            if pkgs.stdenv.hostPlatform.isLinux then
              {
                adminImage = adminImage.servesAt checkedCommit;
                fuzzImage = fuzzImage.checkAt checkedCommit;
                image = imageStarts;
                mutantsImage = mutantsImage.checkAt checkedCommit;
              }
            else
              {
                inherit adminWeb;
                package = serialmint;
              }
          );

          ci = pkgs.lib.importTOML ./ci.toml;
          outputOf = pkgs.lib.removePrefix "packages.{system}.";
          jobs =
            checks
            // pkgs.lib.listToAttrs (
              map (output: {
                name = pkgs.lib.replaceStrings [ "{system}" ] [ system ] output;
                value = packages.${outputOf output};
              }) (ci.nix.extra_outputs or [ ])
            );

          filters = import ./nix/filters.nix {
            inherit
              pkgs
              system
              inputs
              files
              jobs
              ;
            root = ./.;
            builds = {
              inherit adminWeb serialmint;
              inherit (fuzzImage) fuzzBuilt;
              mutantsWorkspace = mutantsImage.workspace;
            };
          };

          oneJobPerBuild = import ./nix/one-job-per-build.nix { inherit pkgs sources jobs; };

          deploys = system == "x86_64-linux";
          deployWaitsForEveryGate = import ./nix/deploy-gates.nix {
            inherit ci jobs;
            inherit (pkgs) lib;
            packages = removeAttrs (packagesAt checkedCommit) [ "deploy" ];
          };
        in
        {
          inherit filters jobs oneJobPerBuild;

          packages =
            packages
            // pkgs.lib.optionalAttrs deploys {
              deploy =
                assert deployWaitsForEveryGate;
                packages.deploy;
            };

          checks =
            assert mutantTimeoutOutlastsNextest;
            assert mutantsRunDefaultProfile;
            assert mutantsPassNoNextestConfig;
            assert !deploys || deployWaitsForEveryGate;
            checks;

          inherit formatter;

          shell = pkgs.mkShell {
            packages = buildTools ++ [
              dev
              pkgs.cargo-nextest
              pkgs.diesel-cli
              pkgs.grpcurl
              postgres.postgresql
            ];

            shellHook = ''
              if top="$(git rev-parse --show-toplevel 2>/dev/null)" &&
                [ -x "$top/.githooks/pre-commit" ]; then
                shim="$(printf '%s\n' '#!/bin/sh' 'if [ -x .githooks/pre-commit ]; then' \
                  '  exec .githooks/pre-commit "$@"' 'fi')"
                hooks="$(git rev-parse --path-format=absolute --git-common-dir)/hooks"
                if hooks_path="$(git config --get core.hooksPath)"; then
                  if [ "$hooks_path" != .githooks ]; then
                    echo "serialmint: core.hooksPath is $hooks_path, so .githooks/pre-commit" \
                      "never runs" >&2
                  fi
                elif [ ! -e "$hooks/pre-commit" ]; then
                  mkdir -p "$hooks"
                  printf '%s\n' "$shim" >"$hooks/pre-commit.$$"
                  chmod +x "$hooks/pre-commit.$$"
                  mv -f "$hooks/pre-commit.$$" "$hooks/pre-commit"
                elif [ "$(cat "$hooks/pre-commit")" != "$shim" ]; then
                  echo "serialmint: $hooks/pre-commit is not the shim, so .githooks/pre-commit" \
                    "never runs" >&2
                fi
              fi
              rust="$(rustc --version | cut -d' ' -f2)"
              echo "serialmint: rust $rust; run 'dev help' for the command set" >&2
            '';
          };
        };

      bySystem = nixpkgs.lib.genAttrs systems build;
    in
    {
      devShells = nixpkgs.lib.mapAttrs (_: built: { default = built.shell; }) bySystem;

      packages = nixpkgs.lib.mapAttrs (_: built: built.packages) bySystem;

      checks = nixpkgs.lib.mapAttrs (_: built: built.checks) bySystem;

      formatter = nixpkgs.lib.mapAttrs (_: built: built.formatter) bySystem;

      lib = nixpkgs.lib.mapAttrs (_: built: {
        inherit (built) filters jobs oneJobPerBuild;
      }) bySystem;
    };
}
