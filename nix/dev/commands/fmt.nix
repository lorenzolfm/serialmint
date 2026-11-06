{ pkgs, toolchain, ... }:
let
  # `cargo fmt` exits 0 when rustfmt dies by a signal. A shell hands it the status as a number.
  rustfmt = pkgs.writeShellScript "rustfmt" ''
    ${toolchain}/bin/rustfmt "$@" || exit
  '';
in
{
  name = "fmt";
  usage = "[--check]";
  help = "format the rust and nix files; --check only says what would change";
  tools = [
    toolchain
    pkgs.diffutils
    pkgs.git
    pkgs.nixfmt
  ];
  text = ''
    case "$#:$*" in
      0:)
        rust=()
        nix=()
        ;;
      1:--check)
        rust=(--check)
        nix=(--check)
        ;;
      *)
        echo "usage: dev fmt [--check]" >&2
        exit 2
        ;;
    esac

    RUSTFMT=${rustfmt} cargo fmt --all "''${rust[@]}"

    # A file that is deleted and not yet staged is still in the index, and nixfmt fails on it.
    files=()
    while IFS= read -r -d "" file; do
      if [ -e "$file" ]; then
        files+=("$file")
      fi
    done < <(git ls-files -z --cached --others --exclude-standard '*.nix')

    nixfmt "''${nix[@]}" "''${files[@]}"
  '';
}
