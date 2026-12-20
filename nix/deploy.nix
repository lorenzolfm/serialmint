{ pkgs, image }:
pkgs.writeShellApplication {
  name = "deploy";
  runtimeInputs = [
    pkgs.coreutils
    pkgs.gh
    pkgs.git
    pkgs.gnugrep
    pkgs.gnused
    pkgs.jq
    pkgs.python3
    pkgs.skopeo
  ];
  runtimeEnv.IMAGE = image;
  text = builtins.readFile ./deploy.sh;
}
