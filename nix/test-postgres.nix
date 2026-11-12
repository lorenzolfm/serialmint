# A program that keeps the Postgres that tests commit on, with a template of `migrations/` to clone.
# `database::testing` does the cloning, from what `up` prints, and it refuses any other URL.
#
# One `up` comes before a run, so the tests themselves never race to start it. Two runs at one
# moment meet at the lock below.
{ pkgs, postgres }:
{ directory }:
pkgs.writeShellApplication {
  name = "test-postgres";
  runtimeInputs = [
    (postgres.cluster {
      inherit directory;
      reach = postgres.socket;
      # The one database that is always there, as clones come and go.
      database = "postgres";
      settings = {
        fsync = "off";
        synchronous_commit = "off";
        full_page_writes = "off";

        # Well above what a run opens: a session and a few clients for each test, on each core, for
        # each `--jobs`. SSI's bookkeeping is server-wide and sized by this, at ten transactions
        # for each, and it holds each one that commits while any test holds one open, as two in
        # database/tests/transactions.rs do for half a second. A run commits about 37,000 in all,
        # most of them in its first second, as every test starts. At 500 the pool ran out in half
        # the runs once the REST tests came, and at 1000 in most runs once a sample's create read
        # its secret's blind index first (#34), and once the crons' tests came (#36). Each wait for
        # a lock held one open too, for seconds, as it ran at this server's SERIALIZABLE, until
        # database/src/lock.rs ran its sessions at READ COMMITTED. `ssi-check` below says when it
        # isn't enough. `sweep` in database/src/testing.rs lists at most twice this, as each live
        # clone holds one.
        max_connections = "2000";

        # In the data directory and not in /dev/shm, where a killed server leaves its segments and
        # removing the directory wouldn't reach them.
        dynamic_shared_memory_type = "mmap";
      };
    })
    postgres.postgresql
    pkgs.coreutils
    pkgs.diesel-cli
    pkgs.findutils
    pkgs.flock
  ];
  inheritPath = false;
  text = ''
    # As in `cluster`, for the lock, which is the one file this program makes itself.
    umask 077

    # What the slowest `up` could take: an initdb and every migration.
    lock_wait_seconds_max=120

    # A run of edits to a migration leaves a template for each, in RAM. Each is small and quick to
    # build again, so this is well above what switching between branches needs.
    template_count_max=8

    # How long `ssi-check` gives a run's backends to go, as they report their counters when they do.
    backend_wait_tenths_max=10

    # The shell's can ask for SCRAM, as .envrc's does, and this cluster asks for nothing.
    export PGREQUIREAUTH=none

    # A lock on a file, so that a kill at any moment releases it. In the directory, whose owner
    # `postgres-cluster directory` checks. `remove` leaves this file, as a run that waits on one
    # that has gone would hold a lock that the next run can't see.
    take_lock() {
      exec 9> "$1/lock"
      if ! flock --timeout "$lock_wait_seconds_max" 9; then
        echo "another run has held $1/lock for $lock_wait_seconds_max seconds" >&2
        exit 1
      fi
    }

    sql() {
      psql --no-psqlrc --tuples-only --no-align --quiet --set=ON_ERROR_STOP=1 \
        --dbname="$(postgres-cluster url)" --command="$1"
    }

    # The one read of migrations/, which the hash and the build both take, so that a branch switched
    # or a file saved during a build can't leave a template named for one and holding another. Not
    # diesel's lock, which is there only while it writes a new migration. In the directory, so that
    # `remove` takes it, and the next `up` what a killed one left.
    migrations_copy() {
      copy="$(mktemp -d "$1/migrations.XXXXXX")"
      find migrations -type f ! -name .diesel_lock \
        -exec cp --parents --target-directory="$copy" {} +
    }

    # Names and contents, in an order that no locale changes, as a rename reorders what runs. Of the
    # copy, from inside it, so that the names are what they were in the checkout.
    migrations_hash() {
      find migrations -type f -print0 |
        LC_ALL=C sort --zero-terminated |
        xargs --null --no-run-if-empty sha256sum |
        sha256sum |
        cut --characters=1-32
    }

    # Keeps the newest `$2` of the databases whose names start with `$1`, so that what a limit
    # keeps is what was built last.
    drop_all_but_newest() {
      sql "SELECT datname FROM pg_database WHERE starts_with(datname::text, '$1')
           ORDER BY oid DESC OFFSET $2" |
        while read -r name; do
          sql "DROP DATABASE $name WITH (FORCE)"
        done
    }

    # Under another name until it is whole, so that the template's name means it is. No client can
    # connect to it after this, as one connected would stop every clone.
    template_build() {
      building="test_building_$1"
      sql "CREATE DATABASE $building TEMPLATE template0"
      diesel migration run --database-url "$(postgres-cluster url "$building")" \
        --migration-dir "$2" > /dev/null
      sql "ALTER DATABASE $building ALLOW_CONNECTIONS false"
      sql "ALTER DATABASE $building RENAME TO test_template_$1"
    }

    up() {
      directory="$(postgres-cluster directory)"
      take_lock "$directory"

      # What a killed initdb, `remove` or `up` left. Nothing else reads these, and this lock means
      # no `start` or other `up` is running.
      rm -rf "$directory"/data.* "$directory"/migrations.*

      # Each clone logs its checkpoints, and this is RAM, so it holds one run at a time. Before the
      # start, whose failure says to read what it wrote here.
      : > "$directory/log"

      # The lock's file descriptor stays out of this, as the server would inherit it, and hold the
      # lock for as long as it runs.
      postgres-cluster start 9>&- > /dev/null

      # What a killed build left, for the same reason.
      drop_all_but_newest test_building_ 0

      migrations_copy "$directory"

      # The one shape that `database::testing` takes as a template's name, so another would read
      # there as a URL that came from somewhere else.
      hash="$(cd "$copy" && migrations_hash)"
      if [[ ! "$hash" =~ ^[0-9a-f]{32}$ ]]; then
        echo "the hash of migrations/ is '$hash', where database::testing takes 32 hex digits" >&2
        exit 1
      fi
      exists="$(sql "SELECT 1 FROM pg_database WHERE datname = 'test_template_$hash'")"
      if [ "$exists" != 1 ]; then
        template_build "$hash" "$copy/migrations"
        drop_all_but_newest test_template_ "$template_count_max"
      fi
      rm -rf "$copy"

      postgres-cluster url "test_template_$hash"
    }

    # SSI keeps track of each committed transaction that overlaps a running one, in a pool that is
    # sized by max_connections and that every database shares. When the pool runs out, it moves the
    # oldest into this SLRU, and from there a transaction in one test's database can fail because of
    # another's, which reads as a flake from nowhere. Nothing else touches this SLRU, so any use of
    # it means that happened.
    #
    # The counter outlives a run, and only a report resets it, so what a killed run or one beside
    # this one left is reported by a later check. The gap is the moment between the read and the
    # reset, two connections apart, where what another run's backends add is lost.
    ssi_check() {
      # A backend reports its counters as it exits, a moment after its test has gone. Bounded, as
      # another run's backends may stay.
      for ((tenth = 0; tenth < backend_wait_tenths_max; tenth++)); do
        backends="$(sql "SELECT count(*) FROM pg_stat_activity
                         WHERE backend_type = 'client backend' AND pid <> pg_backend_pid()")"
        if [ "$backends" = 0 ]; then
          break
        fi
        sleep 0.1
      done

      used="$(sql "SELECT blks_zeroed + blks_hit + blks_read + blks_written
                   FROM pg_stat_slru WHERE name = 'serializable'")"
      if [ -z "$used" ]; then
        echo "pg_stat_slru has no row named serializable, so nothing can see SSI run out" >&2
        exit 1
      fi
      if [ "$used" != 0 ]; then
        sql "SELECT pg_stat_reset_slru('serializable')" > /dev/null
        echo "SSI's bookkeeping ran out since the last check, so a test can have failed" >&2
        echo "because of another's. Raise max_connections in nix/test-postgres.nix, or find" >&2
        echo "what holds a serializable transaction open while the others commit." >&2
        exit 1
      fi
    }

    # Everything but the lock, whichever way the last run ended. No server, no socket and no segment
    # stays behind, and the next `up` makes it all again. `data` goes aside first, in one step, as
    # half of it would stop every later `start`, and `up` removes what is aside if this is killed.
    remove() {
      directory="$(postgres-cluster directory)"
      take_lock "$directory"
      postgres-cluster stop 9>&-
      if [ -d "$directory/data" ]; then
        mv --no-target-directory "$directory/data" "$directory/data.removed"
      fi
      find "$directory" -mindepth 1 -maxdepth 1 ! -name lock -exec rm -rf {} +
    }

    case "$#:$*" in
      1:up) up ;;
      1:ssi-check) ssi_check ;;
      1:remove) remove ;;
      *)
        echo "usage: test-postgres up|ssi-check|remove" >&2
        exit 2
        ;;
    esac
  '';
}
