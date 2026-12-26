{
  pkgs,
  builds,
  checks,
}:
let
  inherit (pkgs) lib;

  program =
    name: check:
    lib.getExe (
      pkgs.writeShellApplication {
        inherit name;
        inherit (check) text;
        runtimeInputs = check.tools;
        inheritPath = false;
      }
    );

  start =
    name: check: src:
    "start ${name} alone ${name} ${program name check} ${src}\n";

  run =
    name: attributes: starts:
    pkgs.runCommand name attributes ''
      ${import ./side-by-side.nix}

      alone() {
        export HOME="$NIX_BUILD_TOP/$1" TMPDIR="$NIX_BUILD_TOP/$1"
        mkdir "$HOME"
        cd "''${3:-$HOME}"
        exec "$2"
      }

      ${starts}
      finish
      mkdir "$out"
      for build in ''${builds:-}; do
        ln --symbolic --target-directory="$out" "$build"
      done
    '';

  one =
    name: check:
    run "serialmint-lint-${name}" { src = check.src or null; } (start name check ''"''${src:-}"'');
in
run "serialmint-lint" {
  inherit builds;
  passthru = lib.mapAttrs one checks;
} (lib.concatStrings (lib.mapAttrsToList (name: check: start name check (check.src or "")) checks))
