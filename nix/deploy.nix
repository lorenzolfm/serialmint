{
  pkgs,
  image,
  adminImage,
  checkPhase ? null,
}:
let
  grow = import ./dev/commands/migrations-grow.nix { inherit pkgs; };
  migrationsGrow = pkgs.writeShellApplication {
    inherit (grow) name text;
    runtimeInputs = grow.tools;
  };
in
pkgs.writeShellApplication {
  name = "deploy";
  inherit checkPhase;
  runtimeInputs = [
    pkgs.coreutils
    pkgs.cosign
    pkgs.gh
    pkgs.git
    pkgs.gnugrep
    pkgs.gnused
    pkgs.jq
    pkgs.openssh
    pkgs.python3
    pkgs.skopeo
    migrationsGrow
  ];
  runtimeEnv = {
    IMAGE = image;
    ADMIN_IMAGE = adminImage;
  };
  text = builtins.readFile ./deploy.sh;
}
