{
  pkgs,
  postgres,
  sandboxTestPostgres,
  onTestPostgres,
}:
pkgs.runCommand "serialmint-test-postgres"
  {
    nativeBuildInputs = [
      postgres.postgresql
      sandboxTestPostgres
    ];

    __darwinAllowLocalNetworking = true;
  }
  ''
    fail() {
      echo "$1" >&2
      exit 1
    }

    expect_failure() {
      reason="$1"
      shift
      if "$@" > /dev/null 2> "$NIX_BUILD_TOP/stderr"; then
        fail "$* passed, where it has to fail and say: $reason"
      fi
      grep --quiet --fixed-strings "$reason" "$NIX_BUILD_TOP/stderr" ||
        fail "$* failed for another reason: $(cat "$NIX_BUILD_TOP/stderr")"
    }

    sql_on() {
      psql --no-psqlrc --tuples-only --no-align --quiet --set=ON_ERROR_STOP=1 \
        --dbname="$server/$1" --command="$2"
    }

    sql() {
      sql_on postgres "$1"
    }

    database_of() {
      name="''${1##*/}"
      printf '%s\n' "''${name%%\?*}"
    }

    oid_of() {
      sql "SELECT oid FROM pg_database WHERE datname = '$(database_of "$1")'"
    }

    count_named() {
      sql "SELECT count(*) FROM pg_database WHERE starts_with(datname::text, '$1')"
    }

    same_migrations_keep_the_template() {
      first_oid="$(oid_of "$first")"
      [ -n "$first_oid" ] || fail "the first up named a database that doesn't exist"
      [ "$(test-postgres up)" = "$first" ] || fail "a second up named another template"
      [ "$(oid_of "$first")" = "$first_oid" ] || fail "a second up built the template again"
    }

    a_template_takes_no_connections() {
      expect_failure "is not currently accepting connections" \
        psql --no-psqlrc --dbname="$first" --command='SELECT 1'
    }

    a_changed_migration_builds_a_new_template() {
      echo 'CREATE TABLE changed (id INT);' >> "$migration/up.sql"
      changed="$(test-postgres up)"
      [ "$changed" != "$first" ] || fail "changing a migration kept the template"
      [ -n "$(oid_of "$first")" ] || fail "changing a migration removed the first template"

      sql "CREATE DATABASE clone_of_changed TEMPLATE $(database_of "$changed")"
      tables="$(sql_on clone_of_changed "SELECT count(*) FROM information_schema.tables
                                         WHERE table_name IN ('first', 'changed')")"
      [ "$tables" = 2 ] || fail "the new template doesn't hold the changed migration"
      sql "DROP DATABASE clone_of_changed"

      mv "$migration" migrations/2000-01-02-000000_first
      migration=migrations/2000-01-02-000000_first
      [ "$(test-postgres up)" != "$changed" ] || fail "renaming a migration kept the template"
    }

    a_template_holds_what_its_name_says() {
      editor=migrations/2000-01-03-000000_editor
      edited=migrations/2000-01-04-000000_edited
      mkdir "$editor" "$edited"
      echo "COPY (SELECT 'CREATE TABLE edited (id INT);')
              TO PROGRAM 'cat >> $NIX_BUILD_TOP/$edited/up.sql';" > "$editor/up.sql"
      echo 'SELECT 1;' > "$editor/down.sql"
      echo 'SELECT 1;' > "$edited/up.sql"
      echo 'DROP TABLE IF EXISTS edited;' > "$edited/down.sql"

      template="$(test-postgres up)"
      sql "CREATE DATABASE clone_of_edited TEMPLATE $(database_of "$template")"
      tables="$(sql_on clone_of_edited "SELECT count(*) FROM information_schema.tables
                                        WHERE table_name = 'edited'")"
      sql "DROP DATABASE clone_of_edited"
      [ "$tables" = 0 ] || fail "a template holds what a migration became during its build"
      [ "$(test-postgres up)" != "$template" ] || fail "an edit during a build kept the template"

      rm -r "$editor" "$edited"
    }

    copies_of_migrations() {
      find "$directory" -mindepth 1 -maxdepth 1 -name 'migrations.*' | wc --lines
    }

    a_failed_build_names_no_template() {
      echo 'NOT SQL;' > "$migration/up.sql"
      expect_failure "syntax error" test-postgres up
      [ "$(count_named test_building_)" = 1 ] ||
        fail "this case no longer leaves a build behind, so it shows nothing"
      [ "$(copies_of_migrations)" = 1 ] ||
        fail "this case no longer leaves a copy of migrations/ behind, so it shows nothing"

      echo 'CREATE TABLE fixed (id INT);' > "$migration/up.sql"
      test-postgres up > /dev/null
      [ "$(count_named test_building_)" = 0 ] || fail "the next up left a killed build's database"
      [ "$(copies_of_migrations)" = 0 ] || fail "the next up left a killed build's copy"
    }

    templates_have_a_limit_that_keeps_the_newest() {
      for edit in 1 2 3 4 5 6 7 8 9 10; do
        echo "CREATE TABLE edit_$edit (id INT);" >> "$migration/up.sql"
        newest="$(test-postgres up)"
      done
      [ "$(count_named test_template_)" = 8 ] || fail "edits left other than eight templates"
      [ -n "$(oid_of "$newest")" ] || fail "the limit on templates took the newest"
    }

    exhaust_ssi() {
      sql "CREATE DATABASE ssi"
      sql_on ssi 'CREATE TABLE t (id INT)'
      mkfifo "$NIX_BUILD_TOP/holder"
      psql --no-psqlrc --quiet --dbname="$server/ssi" < "$NIX_BUILD_TOP/holder" > /dev/null &
      holder=$!
      exec 8> "$NIX_BUILD_TOP/holder"
      echo 'BEGIN; INSERT INTO t VALUES (0); SELECT count(*) FROM t;' >&8

      for ((tenth = 0; tenth < 100; tenth++)); do
        open="$(sql "SELECT count(*) FROM pg_stat_activity
                     WHERE datname = 'ssi' AND state = 'idle in transaction'")"
        if [ "$open" = 1 ]; then
          break
        fi
        sleep 0.1
      done
      [ "$open" = 1 ] || fail "the transaction that has to stay open never got there"

      echo 'INSERT INTO t VALUES (1); SELECT count(*) FROM t;' > "$NIX_BUILD_TOP/txn.sql"
      pgbench --no-vacuum --file="$NIX_BUILD_TOP/txn.sql" --transactions=96000 \
        "$server/ssi" > /dev/null
      echo 'ROLLBACK;' >&8
      exec 8>&-
      wait "$holder"
      sql "DROP DATABASE ssi"
    }

    ssi_running_out_fails_the_check() {
      test-postgres ssi-check || fail "ssi-check failed with nothing run out"
      exhaust_ssi
      test-postgres up > /dev/null
      expect_failure "ran out" test-postgres ssi-check
      test-postgres ssi-check || fail "ssi-check reported the same thing twice"
    }

    the_log_holds_one_run() {
      echo 'from an earlier run' >> "$directory/log"
      test-postgres up > /dev/null
      if grep --quiet --fixed-strings 'from an earlier run' "$directory/log"; then
        fail "up kept the log of an earlier run"
      fi
    }

    remove_leaves_only_the_lock() {
      postmaster="$(head -n 1 "$directory/data/postmaster.pid")"
      test-postgres remove
      [ "$(find "$directory" -mindepth 1)" = "$directory/lock" ] ||
        fail "remove left: $(find "$directory" -mindepth 1)"
      if kill -0 "$postmaster" 2> /dev/null; then
        fail "remove left the server running"
      fi
    }

    up_at_once() {
      at_once=()
      for index in 1 2 3 4 5 6 7 8; do
        test-postgres up > "$NIX_BUILD_TOP/at-once-$index" &
        at_once+=($!)
      done
      for pid in "''${at_once[@]}"; do
        wait "$pid" || fail "an up beside others failed"
      done
      [ "$(sort --unique "$NIX_BUILD_TOP"/at-once-* | wc --lines)" = 1 ] ||
        fail "up beside others named more than one template"
    }

    many_at_once_all_pass() {
      up_at_once
      for round in 1 2 3 4 5; do
        pg_ctl stop --silent --pgdata="$directory/data" --mode=fast --wait
        echo "CREATE TABLE round_$round (id INT);" >> "$migration/up.sql"
        up_at_once
      done
    }

    a_directory_others_can_reach_is_refused() {
      test-postgres remove
      chmod 755 "$directory"
      expect_failure "has to be a directory of this account's" test-postgres up

      rm -rf "$directory"
      mkdir --mode=700 "$NIX_BUILD_TOP/elsewhere"
      ln -s "$NIX_BUILD_TOP/elsewhere" "$directory"
      expect_failure "has to be a directory of this account's" test-postgres up
      rm "$directory"
    }

    wait_for_removal() {
      for ((tick = 0; tick < 150; tick++)); do
        if [ ! -e "$1" ]; then
          if kill -0 "$2" 2>/dev/null; then
            fail "cleanup left Postgres running"
          fi
          return
        fi
        sleep 0.1
      done
      fail "cleanup left $1"
    }

    idle_server_is_removed() {
      SERIALMINT_TEST_POSTGRES_IDLE_SECONDS=1 test-postgres up > /dev/null
      wait_for_removal "$directory" "$(head -1 "$directory/data/postmaster.pid")"
    }

    cleanup_survives_a_killed_group() {
      SERIALMINT_TEST_POSTGRES_IDLE_SECONDS=2 ${pkgs.python3}/bin/python3 -c '
    import os
    import signal
    import subprocess

    os.setsid()
    subprocess.run(["test-postgres", "up"], check=True)
    os.killpg(0, signal.SIGKILL)
    ' > /dev/null &
      launcher=$!
      wait "$launcher" && fail "the launcher survived"
      [ "$?" = 137 ] || fail "the launcher failed before SIGKILL"
      wait_for_removal "$directory" "$(head -1 "$directory/data/postmaster.pid")"
    }

    sibling_up() (
      cd sibling
      SERIALMINT_TEST_POSTGRES_IDLE_SECONDS=0 test-postgres up > /dev/null
    )

    disabling_cleanup_keeps_the_server() {
      SERIALMINT_TEST_POSTGRES_IDLE_SECONDS=1 test-postgres up > /dev/null
      postmaster="$(head -1 "$directory/data/postmaster.pid")"
      test-postgres up > /dev/null
      sleep 2
      sibling_up
      kill -0 "$postmaster" || fail "zero timeout stopped the server"
      test-postgres remove
    }

    sweep_recovers_a_dead_worker() {
      SERIALMINT_TEST_POSTGRES_IDLE_SECONDS=60 test-postgres up > /dev/null
      kill -KILL "$(cat "$directory/reaper.pid")"
      postmaster="$(head -1 "$directory/data/postmaster.pid")"
      touch -d '2 minutes ago' "$directory/idle"
      sibling_up
      wait_for_removal "$directory" "$postmaster"
    }

    sweep_reaches_all_abandoned_directories() {
      abandoned=()
      for index in {1..65}; do
        checkout="$PWD/missing-$index"
        checksum="$(printf '%s' "$checkout" | cksum)"
        path="$NIX_BUILD_TOP/pg-''${checksum%% *}"
        mkdir -m 700 "$path"
        touch "$path/lock"
        printf '%s' "$checkout" > "$path/worktree"
        echo 0 > "$path/idle"
        abandoned+=("$path")
      done
      sibling_up
      for ((tick = 0; tick < 150; tick++)); do
        remaining=0
        for path in "''${abandoned[@]}"; do
          if [ -e "$path" ]; then
            remaining=$((remaining + 1))
          fi
        done
        if [ "$remaining" = 0 ]; then
          return
        fi
        sleep 0.1
      done
      fail "sweep skipped $remaining abandoned directories"
    }

    hold_server() {
      started="$(stat --format=%y "$directory/idle")"
      sleep 2
      sibling_up
      sleep 1
      sql "SELECT 1" > /dev/null || fail "cleanup stopped a server in use"
      [ "$(stat --format=%y "$directory/idle")" = "$started" ] ||
        fail "cleanup changed the idle timestamp during a run"
    }

    active_server_is_kept() (
      export SERIALMINT_TEST_POSTGRES_IDLE_SECONDS=1
      ${onTestPostgres "hold_server"}
      wait_for_removal "$directory" "$(head -1 "$directory/data/postmaster.pid")"
    )

    sweep_removes_a_missing_checkout() {
      sibling_up
      sibling="$(cd sibling && test-postgres directory)"
      postmaster="$(head -1 "$sibling/data/postmaster.pid")"
      rm -r sibling
      test-postgres up > /dev/null
      wait_for_removal "$sibling" "$postmaster"
    }

    cd "$NIX_BUILD_TOP"
    export SERIALMINT_TEST_POSTGRES_IDLE_SECONDS=0
    directory="$(test-postgres directory)"
    migration=migrations/2000-01-01-000000_first
    mkdir -p "$migration"
    echo 'CREATE TABLE first (id INT);' > "$migration/up.sql"
    echo 'DROP TABLE first;' > "$migration/down.sql"

    trap 'test-postgres remove' EXIT
    first="$(test-postgres up)"
    server="''${first%/*}"
    export PGREQUIREAUTH=none

    same_migrations_keep_the_template
    a_template_takes_no_connections
    a_changed_migration_builds_a_new_template
    a_template_holds_what_its_name_says
    a_failed_build_names_no_template
    templates_have_a_limit_that_keeps_the_newest
    ssi_running_out_fails_the_check
    the_log_holds_one_run
    remove_leaves_only_the_lock
    many_at_once_all_pass
    a_directory_others_can_reach_is_refused

    mkdir sibling
    cp -r migrations sibling/
    expect_failure "invalid test Postgres idle timeout" \
      env SERIALMINT_TEST_POSTGRES_IDLE_SECONDS=-1 test-postgres up
    idle_server_is_removed
    cleanup_survives_a_killed_group
    disabling_cleanup_keeps_the_server
    mkdir -m 700 "$NIX_BUILD_TOP/pg-0"
    mkfifo "$NIX_BUILD_TOP/pg-0/lock"
    sweep_recovers_a_dead_worker
    sweep_reaches_all_abandoned_directories
    active_server_is_kept
    sweep_removes_a_missing_checkout

    touch "$out"
  ''
