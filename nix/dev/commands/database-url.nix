{ localPostgres, ... }:
{
  name = "database-url";
  usage = "";
  help = "print the URL of this checkout's Postgres, which is what .envrc exports";
  tools = [ localPostgres ];
  text = ''
    exec postgres-cluster url
  '';
}
