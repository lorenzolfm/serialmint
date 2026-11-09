{ pkgs, buildTools, ... }:
{
  name = "run";
  usage = "[args...]";
  help = "the server, on the settings in .env and .env.override";
  tools = buildTools ++ [ pkgs.git ];
  # exec, so that ctrl-c and a SIGTERM reach the server.
  text = ''
    exec cargo run --locked "$@"
  '';
}
