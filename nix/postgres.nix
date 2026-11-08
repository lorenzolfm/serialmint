# The one Postgres, and the one way to start it, whether for a checkout, for one run of a command,
# for the tests, or inside a derivation.
{ pkgs }:
let
  inherit (pkgs) lib;

  # `getBin`, as a devshell or a derivation that names the package takes its `dev` output, and that
  # brings LLVM and clang along.
  postgresql = lib.getBin pkgs.postgresql_18;

  # How a client reaches a cluster. Each sets the same variables and the same two functions, which
  # the rest of the program below reads.
  loopback = ''
    host=127.0.0.1
    password_file="$directory/password"
    password_args=(--pwfile="$password_file")

    # Any account can hold the port while the cluster is down, and a server can ask for the
    # password in the clear. SCRAM never sends it, so a client that requires SCRAM gives it to
    # no one. .envrc requires the same of what runs in the shell.
    auth=scram-sha-256
    require_auth="$auth"

    # No socket: its path has a length limit that a deep checkout passes, and its default directory
    # doesn't exist in the sandbox.
    listen_options="-c listen_addresses=$host -c unix_socket_directories='''"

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

    # Loopback has no owner, so any account on the machine can reach the port, and a superuser
    # can run programs as whoever started the server. Hence a password, and not `trust`. Random
    # and per cluster, so that no tracked file holds one.
    ensure_password() {
      ensure_directory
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

    start_expect_reach() {
      start_expect listen_addresses 127.0.0.1
    }
  '';

  # A socket in the directory, which only this account can enter, so that the directory's mode is
  # what keeps every other account out. So no port for an account or a checkout to hold, and nothing
  # for a client to send: whoever can reach this socket can read the data anyway, and a password
  # would only cost each connection a SCRAM exchange, 23 ms against 0.7 ms in a debug build.
  socket = ''
    host="$directory"
    password=""
    password_args=()
    auth=trust

    # What libpq calls a server that asks for nothing. The shell's can ask for SCRAM, as .envrc's
    # does, and that would refuse this.
    require_auth=none

    listen_options="-c listen_addresses=''' -c unix_socket_directories=$directory \
      -c unix_socket_permissions=0700"

    # Only names the socket's file, so nothing else can land on it.
    port=5432

    # What a URL and a setting would each have to escape. A path too long for a socket is refused
    # by the server when it starts.
    if [[ ! "$directory" =~ ^[A-Za-z0-9/._-]+$ ]]; then
      echo "$directory has a character that a URL or a setting would have to escape" >&2
      exit 2
    fi

    ensure_password() {
      :
    }

    start_expect_reach() {
      start_expect listen_addresses ""
      start_expect unix_socket_permissions 0700
    }
  '';

  # A program that runs one cluster, kept in `directory`, a shell expression. Fixed when the program
  # is built and not passed when it runs, so that every call reaches the same cluster.
  #
  # `database` is what the URL names, and `start` makes it if it isn't there. `settings` are server
  # settings on top of the ones every cluster has, and `start` reads each one back. Each value is
  # written as `SHOW` prints it.
  cluster =
    {
      directory,
      reach ? loopback,
      database ? "scaffold",
      settings ? { },
    }:
    let
      eachSetting =
        separator: format: lib.concatStringsSep separator (lib.mapAttrsToList format settings);

      # Each goes into the program unquoted, and into `--options`, a statement and a comparison
      # with what `SHOW` prints, so a space or a quote would split it or end it.
      isPlain = text: builtins.match "[A-Za-z0-9._-]+" text != null;
      assertPlain =
        what: text:
        let
          message = "postgres.cluster: ${what} '${text}' needs quoting";
        in
        lib.assertMsg (isPlain text) message;
    in
    assert assertPlain "the database" database;
    assert lib.all (assertPlain "the setting") (lib.attrNames settings);
    assert lib.all (assertPlain "a setting's value") (lib.attrValues settings);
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
        user=postgres
        database=${database}

        # A connection over loopback or a socket is made or refused at once, so one that waits has
        # reached something that isn't Postgres, and libpq has no limit of its own.
        connect_timeout_seconds=10

        # Only this user reads the password or the data.
        umask 077

        # Another account can make a path under /dev/shm or /tmp first, and `mkdir -p` takes what
        # it finds, which would put the data where that account can read it. Those directories are
        # sticky, so a directory that passes this stays this account's. `stat` doesn't follow a
        # link, so a link fails on its type.
        ensure_directory() {
          mkdir -p "$directory"
          actual="$(stat --format='%F %u %a' "$directory")"
          if [ "$actual" != "directory $(id -u) 700" ]; then
            echo "$directory has to be a directory of this account's, with mode 700." >&2
            echo "Its type, owner and mode are $actual. Another account may have made it first." >&2
            exit 1
          fi
        }

        ${reach}

        start() {
          ensure_directory
          ensure_password

          # `data` means initdb finished, as each start runs it in a directory of its own, and moves
          # that here at the end. `mv` won't replace a directory that holds anything, so when many
          # get here at once the first wins and the rest remove theirs. If it failed for any other
          # reason there is no `data`, and `pg_ctl` below stops there. A killed initdb leaves a
          # directory that nothing reads. Locale and encoding are named, as initdb otherwise reads
          # them from the environment, and the sandbox has none. The builtin locale sorts the same
          # on every system. The settings go to initdb too, as its own backend otherwise runs on the
          # defaults, and a kill leaves their segments in /dev/shm: 428 of them after 300 kills.
          if [ ! -d "$data" ]; then
            unpublished="$(mktemp -d "$data.XXXXXX")"
            initdb --pgdata="$unpublished" --username="$user" "''${password_args[@]}" \
              --auth="$auth" --encoding=UTF8 --locale=C \
              --locale-provider=builtin --builtin-locale=C.UTF-8 \
              ${eachSetting " " (name: value: "--set=${name}=${value}")} > /dev/null
            mv --no-target-directory "$unpublished" "$data" 2> /dev/null || rm -rf "$unpublished"
          fi

          # On the command line and not in postgresql.conf, as this outranks that file and ALTER
          # SYSTEM, and a cluster made by an older version of this script gets these at its next
          # start.
          if ! pg_ctl status --pgdata="$data" > /dev/null; then
            if ! pg_ctl start --silent --pgdata="$data" --log="$directory/log" --wait --timeout=30 \
              --options="$listen_options -c port=$port \
                -c default_transaction_isolation=serializable ${
                  eachSetting " " (name: value: "-c ${name}=${value}")
                }"; then
              # What pg_ctl says is only to read the log. The reason is at its end.
              tail -n 5 "$directory/log" >&2
              exit 1
            fi
          fi

          # Through the environment and not the URL, which `ps` shows to every account. This also
          # ends a run on a running cluster that the URL wouldn't reach, on a port set since it
          # started or with a password made since then.
          export PGHOST="$host" PGPORT="$port" PGUSER="$user" PGPASSWORD="$password" \
            PGREQUIREAUTH="$require_auth" PGCONNECT_TIMEOUT="$connect_timeout_seconds"
          exists="$(start_query postgres "SELECT 1 FROM pg_database WHERE datname = '$database'")"
          if [ "$exists" != 1 ]; then
            createdb "$database"
          fi

          # Nothing else reads back what the options above ask for, and a server that was already
          # running kept what it started with. Asked of the database that the URL names, as a
          # setting on a database outranks the command line. Written out and not taken from the
          # variables above, so that a change to those fails here too.
          start_expect default_transaction_isolation serializable
          start_expect_reach
          ${eachSetting "\n" (name: value: "start_expect ${name} ${value}")}

          echo "postgres is up on $host:$port"
        }

        start_query() {
          psql --no-psqlrc --dbname="$1" --tuples-only --no-align --command="$2"
        }

        start_expect() {
          actual="$(start_query "$database" "SHOW $1")"
          if [ "$actual" != "$2" ]; then
            echo "postgres on $host:$port has $1 = $actual, where this expects $2." >&2
            echo "If it started before this script changed, restart it:" >&2
            echo "dev down, then dev up, or for the tests' cluster, dev test-stop." >&2
            exit 1
          fi
        }

        stop() {
          if [ -d "$data" ] && pg_ctl status --pgdata="$data" > /dev/null; then
            pg_ctl stop --silent --pgdata="$data" --mode=fast --wait --timeout=30
          fi
        }

        # The limit goes in the URL, so that it reaches every client and not only `start`. A
        # socket's path is the host, with its slashes escaped.
        url_of() {
          printf 'postgres://%s@%s:%s/%s?connect_timeout=%s\n' \
            "$1" "''${host//\//%2F}" "$port" "$2" "$connect_timeout_seconds"
        }

        url() {
          ensure_password
          url_of "$user''${password:+:$password}" "$1"
        }

        # For a client that prints the URL it was given, as diesel does when it can't connect. The
        # password goes through the environment, so that URL has none. A program by its full path,
        # as this script has a PATH of its own.
        run() {
          ensure_password
          DATABASE_URL="$(url_of "$user" "$database")"
          export DATABASE_URL PGPASSWORD="$password" PGREQUIREAUTH="$require_auth"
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
          1:url) url "$database" ;;
          2:url\ *) url "$2" ;;
          1:directory)
            ensure_directory
            printf '%s\n' "$directory"
            ;;
          *)
            echo "usage: postgres-cluster start|stop|url [database]|directory|run program..." >&2
            exit 2
            ;;
        esac
      '';
    };
in
{
  inherit postgresql cluster socket;
}
