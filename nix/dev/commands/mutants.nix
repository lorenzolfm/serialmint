{
  pkgs,
  buildTools,
  testTools,
  onTestPostgres,
  localTestPostgres,
  ...
}:
{
  name = "mutants";
  usage = "[args...]";
  help = "cargo mutants on nextest; --in-diff <file> takes only the lines of a diff";
  tools =
    buildTools
    ++ testTools
    ++ [
      localTestPostgres
      pkgs.cargo-mutants
      pkgs.git
    ];
  # `dev` runs this from the root. Back to where it was called, so that a relative `--in-diff` path
  # means what it says, and `--dir` keeps the root as what gets mutated. `--workspace`, as from the
  # root cargo-mutants takes the root package alone, and a member would pass with no mutant tried.
  #
  # Each run of the tests clones the one template, however many `--jobs` run at once. The `cd` in a
  # subshell, as the cluster's directory comes from the root, for `ssi-check` too.
  #
  # The flake checks the timeout in `.cargo/mutants.toml` against nextest's limit in
  # `.config/nextest.toml`, so what would set another of either is refused. `--baseline=skip`, as
  # cargo-mutants then takes 300s, whatever `minimum_test_timeout` says. nextest takes what is past
  # `--` and in each `-C` or `--cargo-test-arg`, as its own word or after the option's `=`, so its
  # options that set retries or another config are refused there too.
  text = ''
    refuse() {
      echo "dev mutants: $1 is refused, as the flake checks .cargo/mutants.toml's timeout" >&2
      exit 2
    }
    refuse_nextest() {
      case "$1" in
        --retries | --retries=* | --config-file | --config-file=* | --tool-config-file \
          | --tool-config-file=*)
          refuse "$1"
          ;;
      esac
    }

    to_nextest=false
    previous=
    for arg in "$@"; do
      refuse_nextest "$arg"
      if [ "$to_nextest" = false ]; then
        case "$arg" in
          --) to_nextest=true ;;
          -t | -t* | --timeout | --timeout=* | --minimum-test-timeout | --minimum-test-timeout=* \
            | --config | --config=* | --no-config | --baseline=skip)
            refuse "$arg"
            ;;
          skip) if [ "$previous" = --baseline ]; then refuse "--baseline skip"; fi ;;
          --cargo-test-arg=*) refuse_nextest "''${arg#--cargo-test-arg=}" ;;
          --cargo-arg=*) refuse_nextest "''${arg#--cargo-arg=}" ;;
          -C?*)
            value="''${arg#-C}"
            refuse_nextest "''${value#=}"
            ;;
        esac
      fi
      previous="$arg"
    done
    for variable in CARGO_MUTANTS_MINIMUM_TEST_TIMEOUT NEXTEST_RETRIES; do
      if [ -n "''${!variable+set}" ]; then
        refuse "$variable"
      fi
    done

    root="$PWD"
    ${onTestPostgres ''(cd "$OLDPWD" && cargo mutants --dir "$root" --workspace "$@")''}
  '';
}
