# The one Postgres, and the one way to start it, whether for a checkout, for one run of a command,
# or inside a derivation.
{ pkgs }:
let
  # `getBin`, as a devshell or a derivation that names the package takes its `dev` output, and that
  # brings LLVM and clang along.
  postgresql = pkgs.lib.getBin pkgs.postgresql_18;
in
{
  inherit postgresql;

  # A program that runs one cluster, kept in `directory`, a shell expression. Fixed when the program
  # is built and not passed when it runs, so that every call reaches the same cluster.
  cluster =
    { directory }:
    pkgs.writeShellApplication {
      name = "postgres-cluster";
      runtimeInputs = [
        postgresql
        pkgs.coreutils
      ];
      inheritPath = false;
      text = ''
        directory=${directory}
        data="$directory/data"
        password_file="$directory/password"
        host=127.0.0.1
        user=postgres
        database=scaffold

        # A connection over loopback is made or refused at once, so one that waits has reached
        # something that isn't Postgres, and libpq has no limit of its own.
        connect_timeout_seconds=10

        # Any account can hold the port while the cluster is down, and a server can ask for the
        # password in the clear. SCRAM never sends it, so a client that requires SCRAM gives it to
        # no one. .envrc requires the same of what runs in the shell.
        auth=scram-sha-256

        # A port for each directory, so that two checkouts run side by side with nothing to set up.
        # Under the ephemeral ports of Linux and macOS, so that an outgoing connection can't hold
        # it. When two directories land on one port, `start` fails on the second, and its password
        # keeps it out of the first's cluster. POSTGRES_PORT is the way out.
        port_first=10000
        port_count=20000
        port="''${POSTGRES_PORT:-}"
        if [ -z "$port" ]; then
          checksum="$(printf '%s' "$directory" | cksum)"
          port="$((port_first + ''${checksum%% *} % port_count))"
        fi

        # No leading zero, which Postgres reads as octal and a URL as decimal, so that the server
        # and its URL can't name two ports.
        if [[ ! "$port" =~ ^[1-9][0-9]{0,4}$ ]] || [ "$port" -gt 65535 ]; then
          echo "POSTGRES_PORT is not a port from 1 to 65535: $port" >&2
          exit 2
        fi

        # Only this user reads the password or the data.
        umask 077

        # Loopback has no owner, so any account on the machine can reach the port, and a superuser
        # can run programs as whoever started the server. Hence a password, and not `trust`. Random
        # and per cluster, so that no tracked file holds one.
        ensure_password() {
          mkdir -p "$directory"
          if [ ! -s "$password_file" ]; then
            # A new password can't reach a cluster made with the old one, so a URL with it would
            # only fail later, and with less to say.
            if [ -d "$data" ]; then
              echo "$data was made with the password in $password_file, which is gone." >&2
              echo "Restore that file, or remove $directory and lose the data." >&2
              exit 1
            fi

            # Direnv can ask for the URL while `dev up` runs, so several can get here at once. Each
            # writes a file of its own, and `ln` won't replace one that exists, so the first wins
            # and all of them read its password. If `ln` failed for any other reason there is no
            # file, and the read below stops there.
            candidate="$(mktemp "$password_file.XXXXXX")"
            od -An -tx1 -N32 /dev/urandom | tr -d ' \n' > "$candidate"
            ln "$candidate" "$password_file" 2> /dev/null || true
            rm -f "$candidate"
          fi

          # What `url` writes with no escaping, so it has to be what was generated.
          password="$(cat "$password_file")"
          if [[ ! "$password" =~ ^[0-9a-f]{64}$ ]]; then
            echo "$password_file does not hold 64 hex digits" >&2
            exit 1
          fi
        }

        start() {
          ensure_password

          # `data` means initdb finished, as each start runs it in a directory of its own, and moves
          # that here at the end. `mv` won't replace a directory that holds anything, so when many
          # get here at once the first wins and the rest remove theirs. If it failed for any other
          # reason there is no `data`, and `pg_ctl` below stops there. A killed initdb leaves a
          # directory that nothing reads. Locale and encoding are named, as initdb otherwise reads
          # them from the environment, and the sandbox has none. The builtin locale sorts the same
          # on every system.
          if [ ! -d "$data" ]; then
            unpublished="$(mktemp -d "$data.XXXXXX")"
            initdb --pgdata="$unpublished" --username="$user" --pwfile="$password_file" \
              --auth="$auth" --encoding=UTF8 --locale=C \
              --locale-provider=builtin --builtin-locale=C.UTF-8 > /dev/null
            mv --no-target-directory "$unpublished" "$data" 2> /dev/null || rm -rf "$unpublished"
          fi

          # On the command line and not in postgresql.conf, as this outranks that file and ALTER
          # SYSTEM, and a cluster made by an older version of this script gets these at its next
          # start. No socket: its path has a length limit that a deep checkout passes, and its
          # default directory doesn't exist in the sandbox.
          if ! pg_ctl status --pgdata="$data" > /dev/null; then
            if ! pg_ctl start --silent --pgdata="$data" --log="$directory/log" --wait --timeout=30 \
              --options="-c listen_addresses=$host -c port=$port \
                -c unix_socket_directories=''' \
                -c default_transaction_isolation=serializable"; then
              # What pg_ctl says is only to read the log. The reason is at its end.
              tail -n 5 "$directory/log" >&2
              exit 1
            fi
          fi

          # Through the environment and not the URL, which `ps` shows to every account. This also
          # ends a run on a running cluster that the URL wouldn't reach, on a port set since it
          # started or with a password made since then.
          export PGHOST="$host" PGPORT="$port" PGUSER="$user" PGPASSWORD="$password" \
            PGREQUIREAUTH="$auth" PGCONNECT_TIMEOUT="$connect_timeout_seconds"
          exists="$(start_query postgres "SELECT 1 FROM pg_database WHERE datname = '$database'")"
          if [ "$exists" != 1 ]; then
            createdb "$database"
          fi

          # Nothing else reads back what the options above ask for, and a server that was already
          # running kept what it started with. Asked of the database that the URL names, as a
          # setting on a database outranks the command line. Written out and not taken from the
          # variables above, so that a change to those fails here too.
          start_expect default_transaction_isolation serializable
          start_expect listen_addresses 127.0.0.1

          echo "postgres is up on $host:$port"
        }

        start_query() {
          psql --no-psqlrc --dbname="$1" --tuples-only --no-align --command="$2"
        }

        start_expect() {
          actual="$(start_query "$database" "SHOW $1")"
          if [ "$actual" != "$2" ]; then
            echo "postgres on $host:$port has $1 = $actual, where this expects $2." >&2
            echo "If it started before this script changed, restart it: dev down, then dev up." >&2
            exit 1
          fi
        }

        stop() {
          if [ -d "$data" ] && pg_ctl status --pgdata="$data" > /dev/null; then
            pg_ctl stop --silent --pgdata="$data" --mode=fast --wait --timeout=30
          fi
        }

        # The limit goes in the URL, so that it reaches every client and not only `start`.
        url_of() {
          printf 'postgres://%s@%s:%s/%s?connect_timeout=%s\n' \
            "$1" "$host" "$port" "$database" "$connect_timeout_seconds"
        }

        url() {
          ensure_password
          url_of "$user:$password"
        }

        # For a client that prints the URL it was given, as diesel does when it can't connect. The
        # password goes through the environment, so that URL has none. A program by its full path,
        # as this script has a PATH of its own.
        run() {
          ensure_password
          DATABASE_URL="$(url_of "$user")"
          export DATABASE_URL PGPASSWORD="$password" PGREQUIREAUTH="$auth"
          exec "$@"
        }

        # What `run` runs follows the word, so it can't be part of the match below.
        if [ "$#" -gt 1 ] && [ "$1" = run ]; then
          shift
          run "$@"
        fi

        case "$#:$*" in
          1:start) start ;;
          1:stop) stop ;;
          1:url) url ;;
          *)
            echo "usage: postgres-cluster start|stop|url|run program [args...]" >&2
            exit 2
            ;;
        esac
      '';
    };
}
