{ pkgs, buildTools, ... }:
{
  name = "run";
  usage = "[args...]";
  help = "the server: GRPC_SOCKET or else 127.0.0.1:50051, REST_SOCKET or else 127.0.0.1:8080";
  tools = buildTools ++ [ pkgs.git ];
  # exec, so that ctrl-c and a SIGTERM reach the server.
  text = ''
    export GRPC_SOCKET="''${GRPC_SOCKET:-127.0.0.1:50051}"
    export REST_SOCKET="''${REST_SOCKET:-127.0.0.1:8080}"
    exec cargo run --locked "$@"
  '';
}
