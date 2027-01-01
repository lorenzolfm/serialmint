{ pkgs, ... }:
let
  comments = ../../../.config/ast-grep/comments;
  retired =
    let
      parsed = builtins.fromTOML (builtins.readFile ../../../.config/protocol-retired.toml);
      isName = name: builtins.isString name && name != "";
      areNames = names: builtins.isList names && pkgs.lib.all isName names;
    in
    assert pkgs.lib.assertMsg
      (
        builtins.attrNames parsed == [
          "rpcs"
          "services"
        ]
        && areNames parsed.rpcs
        && areNames parsed.services
      )
      (
        ".config/protocol-retired.toml: expected services = [ \"package.Service\" ]"
        + " and rpcs = [ \"package.Service.Rpc\" ]"
      );
    parsed;
  bashNames = [
    ".env"
    ".envrc"
    ".gitignore"
    "pre-commit"
  ];
  scanned = {
    extensions = [
      "awk"
      "css"
      "html"
      "js"
      "nix"
      "proto"
      "rs"
      "sh"
      "sql"
      "svelte"
      "toml"
      "ts"
      "yaml"
      "yml"
    ];
    names = bashNames ++ [ "Dockerfile" ];
  };
  unscanned = {
    extensions = [
      "conf"
      "jpg"
      "json"
      "lock"
      "md"
      "pub"
      "svg"
      "webp"
      "woff2"
    ];
    names = [
      ".gitkeep"
      "LICENSE"
    ];
    directories = [ "fuzz/corpus" ];
  };
  patterns =
    types:
    pkgs.lib.concatStringsSep " | " (
      map (extension: "*.${pkgs.lib.escapeShellArg extension}") types.extensions
      ++ map pkgs.lib.escapeShellArg types.names
    );
  directoryExcludes =
    directories:
    pkgs.lib.concatMapStringsSep " " (
      directory: pkgs.lib.escapeShellArg ":(exclude)${directory}"
    ) directories;
  grammar = language: "${pkgs.tree-sitter-grammars."tree-sitter-${language}"}/parser";
  runBlock = {
    kind = "block_node";
    inside = {
      kind = "block_mapping_pair";
      has = {
        field = "key";
        regex = "^run$";
      };
    };
  };
  commentsConfig = pkgs.writeText "comments.yml" (
    builtins.toJSON {
      ruleDirs = [ "${comments}/rules" ];
      testConfigs = [ { testDir = "${comments}/rule-tests"; } ];
      customLanguages = pkgs.lib.genAttrs [ "awk" "dockerfile" "proto" "sql" "toml" ] (language: {
        libraryPath = grammar language;
        extensions = [ language ];
      });
      languageGlobs = {
        bash = bashNames;
        dockerfile = [ "Dockerfile" ];
        html = [ "*.svelte" ];
      };
      languageInjections = [
        {
          hostLanguage = "nix";
          rule = {
            kind = "indented_string_expression";
            pattern = "$CONTENT";
          };
          injected = "bash";
        }
        {
          hostLanguage = "yaml";
          rule = {
            kind = "block_scalar";
            pattern = "$CONTENT";
            inside = runBlock;
          };
          injected = "bash";
        }
      ];
    }
  );
  haskellLib = pkgs.haskell.lib.compose;
  hadolint = haskellLib.justStaticExecutables (
    pkgs.haskellPackages.hadolint.override {
      language-docker = haskellLib.doJailbreak pkgs.haskellPackages.language-docker;
      spdx = haskellLib.doJailbreak pkgs.haskellPackages.spdx;
    }
  );
  actionlintConfig = pkgs.writeText "actionlint.yml" (
    builtins.toJSON {
      paths.".github/workflows/**".ignore = [
        "^unexpected key \"queue\" for \"concurrency\" section\\."
      ];
    }
  );
  biomeConfig = pkgs.writeText "biome.json" (
    builtins.toJSON {
      linter = {
        enabled = true;
        rules = {
          preset = "recommended";
          complexity.useOptionalChain = "off";
          style.noDescendingSpecificity = "off";
          suspicious.noDuplicateProperties = "off";
        };
      };
    }
  );
in
{
  name = "lint";
  usage = "[--against <commit> | --without-base | --compare-only <commit>]";
  help = "the rules clippy can't check; some compare with a commit, and --compare-only runs those";
  tools = [
    pkgs.actionlint
    pkgs.ast-grep
    pkgs.bash
    pkgs.biome
    pkgs.buf
    pkgs.coreutils
    pkgs.deadnix
    pkgs.diffutils
    pkgs.gawk
    pkgs.git
    pkgs.gnugrep
    pkgs.gnused
    pkgs.gnutar
    hadolint
    pkgs.jq
    pkgs.shellcheck
    pkgs.statix
    pkgs.superhtml
  ];
  text = ''
    case "$#:''${1:-}" in
      0:)
        rules=all
        if ! against="$(git merge-base HEAD origin/main)"; then
          echo "dev lint: HEAD has no merge base with origin/main: name one with --against" >&2
          exit 2
        fi
        ;;
      2:--against)
        rules=all
        against="$2"
        ;;
      1:--without-base) rules=tree ;;
      2:--compare-only)
        rules=base
        against="$2"
        ;;
      *)
        echo "usage: dev lint [--against <commit> | --without-base | --compare-only <commit>]" >&2
        exit 2
        ;;
    esac

    if [ "$rules" != tree ]; then
      if ! commit="$(git rev-parse --verify --quiet "$against^{commit}")"; then
        echo "dev lint: \"$against\" names no commit" >&2
        exit 2
      fi
      against="$commit"
    fi

    files() {
      local -n into="$1"
      shift
      local listed=() file
      mapfile -d "" listed < <(git ls-files -z --cached --others --exclude-standard "$@")
      wait "$!"
      into=()
      for file in "''${listed[@]}"; do
        if [ -e "$file" ]; then
          into+=("$file")
        fi
      done
    }

    ${import ../../side-by-side.nix}

    nix_files() {
      local nix=()
      files nix '*.nix'
      local status=0
      statix check . || status=1
      deadnix --fail "''${nix[@]}" || status=1
      return "$status"
    }

    proto() {
      buf lint
    }

    retired=${pkgs.lib.escapeShellArg (builtins.toJSON retired)}

    protocol_as_json() {
      buf build --exclude-source-info --output '-#format=json'
    }

    retired_protocol() {
      local served
      served="$(protocol_as_json | jq --compact-output --argjson retired "$retired" \
        '[.file[] | .package as $package | .service[]? | "\($package).\(.name)" as $service
          | ($service | select(IN($retired.services[]))),
            (.method[]? | "\($service).\(.name)" | select(IN($retired.rpcs[])))]')"
      if [ "$served" != "[]" ]; then
        echo "$served" >&2
        echo "each above is in .config/protocol-retired.toml and still served: take it off" \
          "the list" >&2
        return 1
      fi
    }

    breaking() {
      local packages found unexcused status=0
      base="$(mktemp --directory)"
      trap 'rm -rf -- "$base"' EXIT
      git archive "$against" buf.yaml proto | tar --extract --directory "$base"
      found="$(buf breaking --config "$base/buf.yaml" --against "$base" --error-format json)" ||
        status=$?
      case "$status" in
        0) return 0 ;;
        100) ;;
        *) return "$status" ;;
      esac
      packages="$(protocol_as_json | jq --compact-output \
        '[.file[] | {key: "proto/\(.name)", value: .package}] | from_entries')"
      unexcused="$(jq --raw-output --argjson retired "$retired" --argjson packages "$packages" '
        def service: [.message
          | capture("service \"(?<service>.+)\" was deleted from package \"(?<package>.+)\"")
          | "\(.package).\(.service)"];
        def rpc: $packages[.path // ""] as $package | [.message
          | capture("RPC \"(?<rpc>.+)\" on service \"(?<service>.+)\" was deleted")
          | select($package != null)
          | "\($package).\(.service).\(.rpc)"];
        def within(names): length == 1 and (.[0] | IN(names[]));
        def excused:
          (.type == "PACKAGE_SERVICE_NO_DELETE" and (service | within($retired.services)))
          or (.type == "RPC_NO_DELETE" and (rpc | within($retired.rpcs)));
        select(excused | not)
        | "\(.path):\(.start_line):\(.start_column):\(.message)"' <<< "$found")"
      if [ -z "$unexcused" ]; then
        return 0
      fi
      echo "$unexcused" >&2
      return 1
    }

    modules() {
      local found=()
      files found mod.rs '*/mod.rs'
      if [ "''${#found[@]}" -eq 0 ]; then
        return 0
      fi
      printf '%s\n' "''${found[@]}" >&2
      echo "each above is a mod.rs: name the file for its module, beside its directory" >&2
      return 1
    }

    layers() {
      local features=() status=0
      files features 'features/src/*'
      if [ "''${#features[@]}" -eq 0 ]; then
        return 0
      fi
      grep --with-filename --line-number --perl-regexp '\b(tonic|prost|axum)(\b|[_-])' \
        "''${features[@]}" >&2 || status=$?
      case "$status" in
        0)
          echo "a feature above names a transport: that belongs in handlers/src/grpc or" \
            "handlers/src/rest" >&2
          return 1
          ;;
        1) return 0 ;;
        *) return "$status" ;;
      esac
    }

    clippy_configs() {
      local configs=()
      files configs '*/clippy.toml'
      if [ "''${#configs[@]}" -eq 0 ]; then
        return 0
      fi
      gawk '
        function finish(file) {
          if (file == "" || file == root) {
            return
          }
          for (key in root_settings) {
            if (!(key in settings) || settings[key] != root_settings[key]) {
              printf "%s: missing or mismatched root clippy.toml setting %s = %s\n",
                file, key, root_settings[key] > "/dev/stderr"
              status = 1
            }
          }
          for (entry in root_paths) {
            if (!(entry in paths)) {
              split(entry, parts, SUBSEP)
              printf "%s: missing root clippy.toml %s path %s\n",
                file, parts[1], parts[2] > "/dev/stderr"
              status = 1
            }
          }
        }
        FNR == 1 {
          finish(current)
          current = FILENAME
          if (root == "") {
            root = FILENAME
          }
          section = ""
          in_array = 0
          delete settings
          delete paths
        }
        /^\[\[[a-z-]+\]\]/ {
          section = $0
          sub(/^\[\[/, "", section)
          sub(/\]\].*$/, "", section)
          in_array = 0
          next
        }
        /^[a-z-]+[[:space:]]*=[[:space:]]*\[/ {
          match($0, /^([a-z-]+)[[:space:]]*=/, m)
          section = m[1]
          in_array = 1
          if (match($0, /path[[:space:]]*=[[:space:]]*"([^"]+)"/, p)) {
            if (FILENAME == root) {
              root_paths[section, p[1]] = 1
            } else {
              paths[section, p[1]] = 1
            }
          }
          if ($0 ~ /\][[:space:]]*$/) {
            in_array = 0
            section = ""
          }
          next
        }
        in_array {
          if (match($0, /path[[:space:]]*=[[:space:]]*"([^"]+)"/, p)) {
            if (FILENAME == root) {
              root_paths[section, p[1]] = 1
            } else {
              paths[section, p[1]] = 1
            }
          }
          if ($0 ~ /\][[:space:]]*$/) {
            in_array = 0
            section = ""
          }
          next
        }
        section != "" && match($0, /^path[[:space:]]*=[[:space:]]*"([^"]+)"/, p) {
          if (FILENAME == root) {
            root_paths[section, p[1]] = 1
          } else {
            paths[section, p[1]] = 1
          }
          next
        }
        section == "" && match($0, /^([a-z-]+)[[:space:]]*=[[:space:]]*(.+)$/, m) {
          val = m[2]
          sub(/[[:space:]]+$/, "", val)
          if (FILENAME == root) {
            root_settings[m[1]] = val
          } else {
            settings[m[1]] = val
          }
        }
        END {
          finish(current)
          if (length(root_settings) == 0 || length(root_paths) == 0) {
            print "clippy.toml: parsed no root settings or paths" > "/dev/stderr"
            exit 1
          }
          exit status
        }
      ' clippy.toml "''${configs[@]}"
    }

    ast_grep() {
      ast-grep test --config sgconfig.yml
      ast-grep scan --config sgconfig.yml
    }

    comments() {
      local tree=() unread=() file status=0
      files tree -- ${directoryExcludes unscanned.directories}
      for file in "''${tree[@]}"; do
        case "''${file##*/}" in
          ${patterns scanned}) ;;
          ${patterns unscanned}) ;;
          *) unread+=("$file") ;;
        esac
      done
      ast-grep test --config ${commentsConfig} --custom-languages allow
      ast-grep scan --config ${commentsConfig} --custom-languages allow -- "''${tree[@]}" ||
        status=1
      if [ "''${#unread[@]}" -ne 0 ]; then
        printf '%s\n' "''${unread[@]}" >&2
        echo "no comment rule reads the type of each file above: give it a rule in" \
          ".config/ast-grep/comments, or list it as unscanned in nix/dev/commands/lint.nix" >&2
        status=1
      fi
      return "$status"
    }

    doctests() {
      local found=() orphans=() listings=() undeclared=() file name listing root status
      files found 'src/doctests/*' '*/src/doctests/*'
      for file in "''${found[@]}"; do
        name="''${file##*/}"
        name="''${name%.rs}"
        listing="''${file%/*}.rs"
        if [ "$name.rs" != "''${file##*/}" ] || [[ ! "$name" =~ ^[a-z0-9_]+$ ]]; then
          orphans+=("$file")
          continue
        fi
        if [ ! -e "$listing" ]; then
          orphans+=("$file")
          continue
        fi
        status=0
        grep --quiet --extended-regexp "^[[:space:]]*$name:" -- "$listing" || status=$?
        case "$status" in
          0) ;;
          1) orphans+=("$file") ;;
          *) return "$status" ;;
        esac
      done
      files listings src/doctests.rs '*/src/doctests.rs'
      for listing in "''${listings[@]}"; do
        root="''${listing%doctests.rs}lib.rs"
        if [ ! -e "$root" ]; then
          undeclared+=("$listing")
          continue
        fi
        status=0
        grep --quiet --null-data --perl-regexp \
          '(^|\n)#\[cfg\(doctest\)\]\nmod doctests;\n' -- "$root" || status=$?
        case "$status" in
          0) ;;
          1) undeclared+=("$listing") ;;
          *) return "$status" ;;
        esac
      done
      if [ "''${#orphans[@]}" -eq 0 ] && [ "''${#undeclared[@]}" -eq 0 ]; then
        return 0
      fi
      if [ "''${#orphans[@]}" -ne 0 ]; then
        printf '%s\n' "''${orphans[@]}" >&2
        echo "each above is a doctest its doctests.rs doesn't name, so rustdoc never runs it" >&2
      fi
      if [ "''${#undeclared[@]}" -ne 0 ]; then
        printf '%s\n' "''${undeclared[@]}" >&2
        echo "each above is a doctests.rs that its lib.rs doesn't declare as" \
          "#[cfg(doctest)] mod doctests;, so rustdoc never runs it" >&2
      fi
      return 1
    }

    migrations() {
      local all=() sql=() bad=() missing_up=() file rest dir base status=0
      local -A dirs=() has_up=()
      files all 'migrations/' ':(exclude)migrations/.gitkeep' \
        ':(exclude)migrations/00000000000000_diesel_initial_setup/'
      for file in "''${all[@]}"; do
        rest="''${file#migrations/}"
        if [[ "$rest" != */* ]]; then
          bad+=("$file")
          continue
        fi
        dir="''${rest%%/*}"
        base="''${rest#*/}"
        dirs["$dir"]=1
        case "$base" in
          up.sql)
            has_up["$dir"]=1
            sql+=("$file")
            ;;
          down.sql)
            sql+=("$file")
            ;;
          metadata.toml) ;;
          *) bad+=("$file") ;;
        esac
      done
      for dir in "''${!dirs[@]}"; do
        if [ -z "''${has_up["$dir"]:-}" ]; then
          missing_up+=("migrations/$dir")
        fi
      done
      if [ "''${#bad[@]}" -ne 0 ]; then
        printf '%s\n' "''${bad[@]}" >&2
        echo "each migration holds only up.sql, down.sql and optional metadata.toml" >&2
        status=1
      fi
      if [ "''${#missing_up[@]}" -ne 0 ]; then
        printf '%s\n' "''${missing_up[@]}" >&2
        echo "each migration above has no up.sql" >&2
        status=1
      fi
      env LC_ALL=C gawk --assign attested=.config/migrations-last-release.toml \
        --file ${../migrations.awk} "''${sql[@]}" || status=1
      return "$status"
    }

    one_migration() {
      local now=() before=() added=() file rest migration
      local -A held=() seen=()
      files now 'migrations/*/*' ':(exclude)migrations/00000000000000_diesel_initial_setup/'
      mapfile -d "" before < <(git ls-tree -z --name-only "$against" -- migrations/)
      wait "$!"
      for migration in "''${before[@]}"; do
        held["$migration"]=1
      done
      for file in "''${now[@]}"; do
        rest="''${file#migrations/}"
        migration="migrations/''${rest%%/*}"
        if [ -z "''${held["$migration"]:-}" ] && [ -z "''${seen["$migration"]:-}" ]; then
          seen["$migration"]=1
          added+=("$migration")
        fi
      done
      if [ "''${#added[@]}" -le 1 ]; then
        return 0
      fi
      printf '%s\n' "''${added[@]}" >&2
      echo "these are ''${#added[@]} new migrations against $against: a change adds one at most" >&2
      return 1
    }

    workflows() {
      local found=()
      files found '.github/workflows/*.yml' '.github/workflows/*.yaml'
      if [ "''${#found[@]}" -eq 0 ]; then
        return 0
      fi
      actionlint -config-file ${actionlintConfig} -- "''${found[@]}"
    }

    shell_scripts() {
      local found=()
      files found '*.sh' '.githooks/*' ':(exclude)nix/deploy.sh'
      if [ "''${#found[@]}" -eq 0 ]; then
        return 0
      fi
      shellcheck --external-sources --source-path=SCRIPTDIR:. -- "''${found[@]}"
    }

    dockerfiles() {
      local found=()
      files found Dockerfile '*/Dockerfile'
      if [ "''${#found[@]}" -eq 0 ]; then
        return 0
      fi
      hadolint -- "''${found[@]}"
    }

    site_biome() {
      local found=()
      files found 'site/*.js' 'site/*.css'
      if [ "''${#found[@]}" -eq 0 ]; then
        return 0
      fi
      biome lint --error-on-warnings --config-path ${biomeConfig} -- "''${found[@]}"
    }

    site_html() {
      local found=()
      files found 'site/*.html'
      if [ "''${#found[@]}" -eq 0 ]; then
        return 0
      fi
      superhtml check "''${found[@]}"
    }

    site_drift() {
      bash .github/scripts/check-site-drift.sh
    }

    admin_refusal_drift() {
      bash .github/scripts/check-admin-refusal-drift.sh
    }

    quickstart() {
      gawk '
        BEGIN {
          read_guard = "cat \"$LND_TLS_CERT_PATH\" \"$LND_MACAROON_PATH\" > /dev/null &&"
          guard = "(umask 077 && set -C && cat > .env.override <<EOF"
        }
        {
          previous = FNR == 1 ? "" : line
          line = $0
        }
        index(line, guard) {
          if (previous == read_guard) {
            guarded[FILENAME] = 1
          } else {
            printf "%s:%d: writes .env.override without the LND path guard\n",
              FILENAME, FNR > "/dev/stderr"
            status = 1
          }
          next
        }
        line ~ /process environment +> +\.env\.override/ { next }
        line ~ /(^|[^>])>\|?[[:space:]]*(\.\/)?\.env\.override/ ||
        line ~ /(^|[^[:alnum:]_])(tee|install)[[:space:]].*\.env\.override/ {
          printf "%s:%d: writes .env.override without the guard\n",
            FILENAME, FNR > "/dev/stderr"
          status = 1
        }
        END {
          for (i = 1; i < ARGC; i++) {
            if (!(ARGV[i] in guarded)) {
              printf "%s: no guarded .env.override snippet\n", ARGV[i] > "/dev/stderr"
              status = 1
            }
          }
          if (status) {
            printf "create .env.override with:\n%s\n%s\n", read_guard, guard > "/dev/stderr"
          }
          exit status
        }
      ' README.md
    }

    runbooks() {
      local found=() linked=() index file status=0
      local -A held=() listed=()
      index="$(gawk '
        /^### Day-2 Runbooks$/ { inside = 1; next }
        /^##?#? / { inside = 0 }
        inside { print }
      ' README.md)"
      mapfile -t linked < <(gawk '
        {
          while (match($0, /\]\(docs\/runbooks\/[^)#]+/)) {
            print substr($0, RSTART + 2, RLENGTH - 2)
            $0 = substr($0, RSTART + RLENGTH)
          }
        }
      ' <<< "$index")
      wait "$!"
      for file in "''${linked[@]}"; do
        listed["$file"]=1
      done
      files found 'docs/runbooks/*.md'
      for file in "''${found[@]}"; do
        held["$file"]=1
        if [ -z "''${listed["$file"]:-}" ]; then
          echo "$file: README.md has no link to it under Day-2 Runbooks" >&2
          status=1
        fi
      done
      for file in "''${linked[@]}"; do
        if [ -z "''${held["$file"]:-}" ]; then
          echo "README.md: Day-2 Runbooks links to $file, which doesn't exist" >&2
          status=1
        fi
      done
      return "$status"
    }

    docs_drift() {
      local runbook_files=() docs=() matched=0 status=0
      files runbook_files 'docs/runbooks/*.md'
      docs=(README.md "''${runbook_files[@]}" site/index.html)
      grep --line-number --fixed-strings --word-regexp -- 'serialmint serve' \
        "''${docs[@]}" >&2 || matched=$?
      if [ "$matched" -eq 0 ]; then
        echo "each line above names 'serialmint serve': the server runs as bare 'serialmint'" >&2
        status=1
      elif [ "$matched" -ne 1 ]; then
        echo "docs-drift: grep could not read every doc" >&2
        status=1
      fi
      bash .github/scripts/check-docs-drift.sh || status=1
      return "$status"
    }

    start_tree_rules() {
      start nix nix_files
      start proto proto
      start retired-protocol retired_protocol
      start modules modules
      start layers layers
      start clippy-configs clippy_configs
      start ast-grep ast_grep
      start comments comments
      start doctests doctests
      start migrations migrations
      start workflows workflows
      start shell-scripts shell_scripts
      start dockerfiles dockerfiles
      start site-biome site_biome
      start site-html site_html
      start site-drift site_drift
      start admin-refusal-drift admin_refusal_drift
      start quickstart quickstart
      start runbooks runbooks
      start docs-drift docs_drift
    }

    start_base_rules() {
      start breaking breaking
      start one-migration one_migration
    }

    case "$rules" in
      all)
        start_tree_rules
        start_base_rules
        ;;
      tree) start_tree_rules ;;
      base) start_base_rules ;;
    esac
    finish
  '';
}
