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
  text = ''
    root="$PWD"
    ${onTestPostgres ''(cd "$OLDPWD" && cargo mutants --dir "$root" --workspace "$@")''}
  '';
}
