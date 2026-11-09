{ pkgs, ... }:
let
  lgtm = import ../../lgtm.nix { inherit pkgs; };
in
{
  name = "lgtm";
  usage = "";
  help = "Loki, Tempo, Mimir and Grafana, with Alloy as the one OTLP endpoint, until ctrl-c";
  tools = [ lgtm ];
  # exec, so that ctrl-c reaches the script, which stops each and removes their data.
  text = ''
    exec lgtm
  '';
}
