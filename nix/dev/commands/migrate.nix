{ pkgs, localPostgres, ... }:
let
  diesel = pkgs.lib.getExe pkgs.diesel-cli;
in
{
  name = "migrate";
  usage = "[args...]";
  help = "run the pending migrations on this checkout's Postgres, or on what --database-url names";
  tools = [ localPostgres ];
  # Not the DATABASE_URL of the environment. A shell that direnv doesn't reach, as in a script or
  # after a `cd` inside a command, still holds the URL of the checkout it started in, and this
  # would run these migrations on that database.
  #
  # Another server is named on the command, and nothing of this cluster goes with it, as this
  # cluster's password would outrank a PGPASSWORD or a .pgpass of yours for that server.
  text = ''
    for arg in "$@"; do
      case "$arg" in
        --database-url | --database-url=*)
          exec ${diesel} migration run "$@"
          ;;
      esac
    done

    exec postgres-cluster run ${diesel} migration run "$@"
  '';
}
