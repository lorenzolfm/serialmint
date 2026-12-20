{ pkgs, ... }:
{
  name = "migrations-grow";
  usage = "--against <commit>";
  help = "no migration that <commit> holds changed, and each new one sorts after them";
  tools = [
    pkgs.coreutils
    pkgs.git
  ];
  text = ''
    if [ "$#" -ne 2 ] || [ "$1" != --against ]; then
      echo "usage: dev migrations-grow --against <commit>" >&2
      exit 2
    fi
    if ! against="$(git rev-parse --verify --quiet "$2^{commit}")"; then
      echo "dev migrations-grow: \"$2\" names no commit" >&2
      exit 2
    fi
    export LC_ALL=C

    changed="$(git diff --no-renames --name-only --diff-filter=a "$against" HEAD -- migrations/)"
    if [ -n "$changed" ]; then
      printf '%s\n' "$changed" >&2
      echo "a database that ran these never sees the change: add a new migration" >&2
      exit 1
    fi

    newest="$(git ls-tree --name-only "$against" migrations/ | sort | tail -n 1)"
    git diff --no-renames --name-only --diff-filter=A "$against" HEAD -- migrations/ |
      cut -d / -f 1,2 | sort -u |
      while read -r added; do
        if [[ ! "$added" > "$newest" ]]; then
          echo "$added has to sort after $newest, which $2 holds: rename it" >&2
          exit 1
        fi
      done
  '';
}
