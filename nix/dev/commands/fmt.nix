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
  help = "format the rust, nix and proto, and check each line's width; --check changes nothing";
  tools = [
    toolchain
    pkgs.diffutils
    pkgs.buf
    pkgs.git
    pkgs.nixfmt
    lineWidth
  ];
  text = ''
    case "$#:$*" in
      0:)
        check=()
        proto=(--write)
        ;;
      1:--check)
        check=(--check)
        proto=(--diff --exit-code)
        ;;
      *)
        echo "usage: dev fmt [--check]" >&2
        exit 2
        ;;
    esac

    # Sets the array named by the first argument to each file that git would commit under the
    # pathspecs after it. Not one that is deleted and not yet staged: it is still in the index, and
    # nixfmt and line-width fail on it.
    existing_files() {
      local -n existing="$1"
      shift
      existing=()
      local file
      while IFS= read -r -d "" file; do
        if [ -e "$file" ]; then
          existing+=("$file")
        fi
      done < <(git ls-files -z --cached --others --exclude-standard -- "$@")
      # errexit doesn't see a process substitution fail, so its status is waited for.
      wait "$!"
      # Each pathspec here holds flake.nix, so no file is a bug. Given none, nixfmt reads stdin and
      # line-width checks nothing, and both would pass.
      if [ "''${#existing[@]}" -eq 0 ]; then
        echo "dev fmt: git lists no file under ''${*:-the tree}" >&2
        exit 1
      fi
    }

    RUSTFMT=${rustfmt} cargo fmt --all "''${check[@]}"

    # Declared here, as ShellCheck can't see a nameref assign them.
    declare -a nix_files
    existing_files nix_files '*.nix'
    nixfmt "''${check[@]}" "''${nix_files[@]}"

    # Over the modules that buf.yaml names.
    buf format "''${proto[@]}"

    # What neither formatter can break, with or without --check, over each file that git would
    # commit, as the flake's check reads what it tracks.
    declare -a tracked_files
    existing_files tracked_files
    line-width "''${tracked_files[@]}"
  '';
}
