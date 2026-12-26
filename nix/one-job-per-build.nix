{
  pkgs,
  sources,
  jobs,
}:
let
  inherit (pkgs) lib;

  sourcePaths = lib.concatMapStrings (
    source: "${builtins.unsafeDiscardStringContext "${source}"}\n"
  ) (lib.attrValues sources);

  derivations = lib.concatStrings (
    lib.mapAttrsToList (
      name: job: "${name} ${builtins.unsafeDiscardOutputDependency job.drvPath}\n"
    ) jobs
  );
in
pkgs.runCommand "serialmint-one-job-per-build" { nativeBuildInputs = [ pkgs.gawk ]; } ''
  gawk --file ${./one-job-per-build.awk} \
    ${pkgs.writeText "serialmint-source-paths" sourcePaths} \
    ${pkgs.writeText "serialmint-derivations-of-jobs" derivations}
  touch "$out"
''
