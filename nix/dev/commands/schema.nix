{ pkgs, postgres, ... }:
{
  name = "schema";
  usage = "";
  help = "regenerate database/src/schema.rs from the migrations, rewriting it only if it changed";
  tools = [
    (postgres.cluster { directory = ''"$THROWAWAY_POSTGRES"''; })
    pkgs.coreutils
    pkgs.diesel-cli
    pkgs.diffutils
  ];
  # No rustfmt in the tools, as diesel runs one if it finds one, and the migrations check has none,
  # so the bytes would differ. A rust in the tools would fail that check.
  #
  # On a cluster of its own, made and removed here, as diesel prints what a database holds, and a
  # checkout's also holds what another branch ran and what a migration was before someone edited it.
  # So this needs no `dev up`, and writes to no database that DATABASE_URL names.
  #
  # Its port comes from its new directory, so a POSTGRES_PORT set for the checkout's own cluster is
  # dropped. That port can be in use: `start` says so, and the next run gets another.
  #
  # An unchanged file keeps its mtime, so that cargo doesn't rebuild the crate. The new one is made
  # beside it and moved, so that a failure or a ctrl-c never leaves half a file. mktemp makes it
  # 0600, which mv would keep.
  text = ''
    unset POSTGRES_PORT

    THROWAWAY_POSTGRES="$(mktemp -d)"
    export THROWAWAY_POSTGRES
    candidate="$(mktemp database/src/.schema.rs.XXXXXX)"

    # Ignores signals, as one here would end this between stopping the cluster and removing it, and
    # leave its directory behind. `stop` has a limit, so this ends.
    cleanup() {
      trap "" INT TERM HUP
      rm -f "$candidate"
      postgres-cluster stop
      rm -rf "$THROWAWAY_POSTGRES"
    }
    trap cleanup EXIT

    # And so does starting. A signal during initdb would have this remove the directory while
    # initdb's server still writes to it, and the removal can lose.
    trap "" INT TERM HUP
    postgres-cluster start > /dev/null
    trap - INT TERM HUP

    DATABASE_URL="$(postgres-cluster url)"
    export DATABASE_URL
    diesel migration run > /dev/null

    diesel print-schema > "$candidate"
    if cmp --silent "$candidate" database/src/schema.rs; then
      echo "database/src/schema.rs is up to date"
    else
      chmod 644 "$candidate"
      mv "$candidate" database/src/schema.rs
      echo "database/src/schema.rs changed"
    fi
  '';
}
