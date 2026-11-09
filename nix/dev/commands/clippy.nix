{
  pkgs,
  buildTools,
  clippyRun,
  clippyGated,
  ...
}:
{
  name = "clippy";
  usage = "[args...]";
  help = "cargo clippy over every target, warnings denied";
  tools = buildTools ++ [
    pkgs.git
    pkgs.gnugrep
  ];
  # `clippyGated` saves clippy's output to `$clippy_log` and leaves the file to its caller, as an
  # EXIT trap in the flake check would be stdenv's. This one runs on Ctrl-C too.
  #
  # cargo's stderr goes through a pipe, so cargo sees no terminal: it colours nothing, draws no
  # progress bar and gives rustc no width to fit diagnostics to, unless told. The width goes to
  # clippy and not to cargo, which has no setting for it, so a terminal of a new width lints the
  # workspace's crates again.
  text = ''
    trap 'rm -f "''${clippy_log:-}"' EXIT

    diagnostic_width=()
    if [ -t 2 ]; then
      if [ -z "''${NO_COLOR:-}" ]; then
        export CARGO_TERM_COLOR="''${CARGO_TERM_COLOR:-always}"
      fi
      columns="$(stty size <&2 | cut --delimiter=' ' --fields=2)" || columns=""
      case "$columns" in
        "" | 0 | *[!0-9]*) ;;
        *)
          export CARGO_TERM_PROGRESS_WHEN="''${CARGO_TERM_PROGRESS_WHEN:-always}"
          export CARGO_TERM_PROGRESS_WIDTH="''${CARGO_TERM_PROGRESS_WIDTH:-$columns}"
          diagnostic_width=(--diagnostic-width="$columns")
          ;;
      esac
    fi

    clippy() {
      cargo clippy --locked --release ${clippyRun} "$@" -- -D warnings "''${diagnostic_width[@]}"
    }

    ${clippyGated ''clippy "$@"''}
  '';
}
