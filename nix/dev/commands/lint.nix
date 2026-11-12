{ pkgs, ... }:
# The rules that clippy can't check and a script can, on Nix, the protocol, the modules, the layers,
# the code's ast-grep rules and the migrations, and how many migrations a change adds. Each reads
# files and compiles nothing. Every rule runs, and the command fails after the last if any failed,
# so one run shows every break.
{
  name = "lint";
  usage = "[--against <commit>]";
  help = "the rules clippy can't check; --against is the commit they compare with";
  tools = [
    pkgs.ast-grep
    pkgs.buf
    pkgs.coreutils
    pkgs.deadnix
    pkgs.gawk
    pkgs.git
    pkgs.gnugrep
    pkgs.gnutar
    pkgs.statix
  ];
  text = ''
    case "$#" in
      0)
        # Not `main`, which nothing moves after a merge in a checkout.
        if ! against="$(git merge-base HEAD origin/main)"; then
          echo "dev lint: HEAD has no merge base with origin/main: name one with --against" >&2
          exit 2
        fi
        ;;
      2)
        if [ "$1" != --against ]; then
          echo "usage: dev lint [--against <commit>]" >&2
          exit 2
        fi
        against="$2"
        ;;
      *)
        echo "usage: dev lint [--against <commit>]" >&2
        exit 2
        ;;
    esac

    # A name that is no commit stops here, and not below as a commit without buf.yaml, which passes.
    if ! commit="$(git rev-parse --verify --quiet "$against^{commit}")"; then
      echo "dev lint: \"$against\" names no commit" >&2
      exit 2
    fi
    against="$commit"

    # Into the array that $1 names, each file of the pathspecs after it that git would commit and is
    # there to read: not one that is deleted and not yet staged. `wait` gives git's status, which a
    # process substitution doesn't.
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

    # Each rule in a subshell, with errexit on, so that a step that fails inside stops the rule and
    # fails it. A function called as `if` tests it runs with errexit off, so it can't be called so.
    failed=()
    rule() {
      local name="$1" status
      shift
      set +o errexit
      (
        set -o errexit
        "$@"
      )
      status=$?
      set -o errexit
      if [ "$status" -ne 0 ]; then
        failed+=("$name")
      fi
    }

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

    # Against the commit's proto, as git holds it, so an edit not yet committed is compared too, and
    # by the commit's rules. buf takes them from the tree's buf.yaml otherwise, so a change could
    # loosen them to pass itself. One that loosens them holds the changes after it, and a module
    # that moves fails here. A commit from before buf.yaml has no rules to hold the protocol to,
    # so it gives nothing to compare with: that is what let the protocol take buf's names when buf
    # came.
    breaking() {
      local tracked
      # Empty when the commit has no buf.yaml, and a failure when git does.
      tracked="$(git ls-tree --name-only "$against" -- buf.yaml)"
      if [ -z "$tracked" ]; then
        echo "dev lint: $against has no buf.yaml, so there is no protocol to break" >&2
        return 0
      fi
      # Not local, so that the trap still has it on the exit of the subshell that `rule` runs this
      # in, which a failure exits too, and which keeps it from any other rule.
      base="$(mktemp --directory)"
      trap 'rm -rf -- "$base"' EXIT
      git archive "$against" buf.yaml proto | tar --extract --directory "$base"
      buf breaking --config "$base/buf.yaml" --against "$base"
    }

    # A module is a file named for it, beside the directory of its children. A pathspec's `*` takes
    # a `/` too, so `*/mod.rs` is one in any directory.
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

    # A feature knows no transport. The compiler stops `crate::grpc` and `crate::proto`, which are
    # the bin's, but not tonic, prost or axum, which the lib depends on too, as one package. Any
    # mention, a comment's too, and the crates that start with their names.
    layers() {
      local features=() status=0
      files features 'src/features/*' 'src/features.rs'
      if [ "''${#features[@]}" -eq 0 ]; then
        return 0
      fi
      grep --with-filename --line-number --perl-regexp '\b(tonic|prost|axum)(\b|[_-])' \
        "''${features[@]}" >&2 || status=$?
      case "$status" in
        0)
          echo "a feature above names a transport: that belongs in src/grpc or src/rest" >&2
          return 1
          ;;
        1) return 0 ;;
        *) return "$status" ;;
      esac
    }

    # What sgconfig.yml names. Each rule's own cases first, so that a rule that has come to match
    # nothing doesn't pass the tree for it.
    ast_grep() {
      ast-grep test --config sgconfig.yml
      ast-grep scan --config sgconfig.yml
    }

    # What migrations.awk holds them to. Not diesel's setup migration, which `diesel setup` writes
    # with its own IF EXISTS, and which no one edits.
    migrations() {
      local sql=()
      files sql 'migrations/*.sql' ':(exclude)migrations/00000000000000_diesel_initial_setup/'
      if [ "''${#sql[@]}" -eq 0 ]; then
        return 0
      fi
      gawk --file ${../migrations.awk} "''${sql[@]}"
    }

    # At most one migration that the commit doesn't hold: two in one change can't be told from one
    # split by mistake, and a revert has to undo both. A directory, as git and diesel see one, so a
    # file of one not yet committed counts too, as `files` lists it. Not diesel's setup migration,
    # which a new repo's first change adds beside its first own.
    one_migration() {
      local now=() before=() added=() file rest migration
      local -A held=() seen=()
      files now 'migrations/*/*' ':(exclude)migrations/00000000000000_diesel_initial_setup/'
      # Each path the commit holds under migrations/, as migrations/<name>. With -z, as `files`
      # lists them: git quotes a name with a byte past ASCII, a quote or a backslash otherwise, and
      # it would then never match the tree's.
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

    rule nix nix_files
    rule proto proto
    rule breaking breaking
    rule modules modules
    rule layers layers
    rule ast-grep ast_grep
    rule migrations migrations
    rule one-migration one_migration

    if [ "''${#failed[@]}" -ne 0 ]; then
      echo "dev lint: these rules failed: ''${failed[*]}" >&2
      exit 1
    fi
  '';
}
