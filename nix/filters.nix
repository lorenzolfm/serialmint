{
  pkgs,
  system,
  root,
  inputs,
  files,
  jobs,
  builds,
}:
let
  inherit (pkgs) lib;

  eachAlone =
    grouped: lib.attrsets.unionOfDisjoint (removeAttrs grouped [ "lint" ]) grouped.lint.passthru;
  alone = eachAlone jobs;

  built = alone // builds;
  readsItsOwn =
    check: source:
    lib.assertMsg (
      "${built.${check}.src}" == "${source}"
    ) "flake.nix: the src of ${check} isn't sources.${check}, so nothing proves what it reads";

  failsWithout =
    check: part:
    pkgs.testers.testBuildFailure (
      built.${check}.overrideAttrs { src = files.sourceWithout check part; }
    );
  compileAllThatTestOnlyQueriesDoes = [
    "clippy"
    "serialmint"
    "tests"
  ];
  provenApart =
    check: parts:
    if lib.elem check compileAllThatTestOnlyQueriesDoes then
      removeAttrs parts (lib.attrNames files.reads.testOnlyQueries)
    else
      parts;
  failures = lib.concatMapAttrs (
    check: parts:
    lib.mapAttrs' (part: _: {
      name = "${check}-without-${part}";
      value = failsWithout check part;
    }) (provenApart check parts)
  ) files.reads;

  otherTree = lib.fileset.toSource {
    inherit root;
    fileset = lib.fileset.difference root files.unread;
  };
  other = (import "${otherTree}/flake.nix").outputs (
    inputs
    // {
      self = other // {
        outPath = "${otherTree}";
        rev = "0123456789abcdef0123456789abcdef01234567";
      };
    }
  );

  derivationOf = job: builtins.unsafeDiscardStringContext job.drvPath;
  there = eachAlone other.lib.${system}.jobs;
  rebuilt = lib.filterAttrs (name: job: derivationOf job != derivationOf there.${name}) (
    removeAttrs alone files.wholeTreeNames
  );
  report = lib.concatStrings (
    lib.mapAttrsToList (name: job: ''
      ${name}:
        ${derivationOf job}
        ${derivationOf there.${name}}
    '') rebuilt
  );
in
assert lib.all lib.id (lib.mapAttrsToList readsItsOwn files.sources);
pkgs.runCommand "serialmint-filters"
  {
    inherit report;
    passAsFile = [ "report" ];
    failures = pkgs.linkFarm "serialmint-checks-without-a-part" failures;
  }
  ''
    if [ -s "$reportPath" ]; then
      cat "$reportPath" >&2
      echo "each job above is built again for another commit that differs only in files that" \
        "nix/files.nix lists as unread. Compare the two with nix derivation show" >&2
      exit 1
    fi
    ln --symbolic "$failures" "$out"
  ''
