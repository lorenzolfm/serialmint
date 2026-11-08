{
  pkgs,
  toolchain,
  lineWidth,
  ...
}:
let
  # `cargo fmt` exits 0 when rustfmt dies by a signal. A shell hands it the status as a number.
  rustfmt = pkgs.writeShellScript "rustfmt" ''
    ${toolchain}/bin/rustfmt "$@" || exit
  '';
in
{
  name = "fmt";
  usage = "[--check]";
  help = "format the rust and nix files and check each line's width; --check changes nothing";
  tools = [
    toolchain
    pkgs.diffutils
    pkgs.git
    pkgs.nixfmt
    lineWidth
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

    # What neither formatter can break, with or without --check, over each file that git would
    # commit, as the flake's check reads what it tracks. Not one that is deleted, as above.
    files=()
    while IFS= read -r -d "" file; do
      if [ -e "$file" ]; then
        files+=("$file")
      fi
    done < <(git ls-files -z --cached --others --exclude-standard)

    line-width "''${files[@]}"
  '';
}
