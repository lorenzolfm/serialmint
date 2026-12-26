{
  lib,
  ci,
  jobs,
  packages,
}:
let
  deploy = lib.findSingle (
    step: step.name == "deploy"
  ) (throw "ci.toml has no deploy step") (throw "ci.toml has two deploy steps") ci.steps;

  names = map (step: step.name);
  needed = lib.filter (step: step.name != "deploy") ci.steps;
  gates = lib.attrNames jobs ++ names needed;

  jobList = lib.attrValues jobs;
  paths = map (job: job.drvPath) jobList;
  distinct = lib.assertMsg (lib.allUnique paths) "ci.toml: two jobs build the same derivation";

  built = map (package: package.drvPath) (lib.concatMap (job: job.builds or [ ]) jobList);
  covered =
    name: package:
    lib.assertMsg (lib.elem package.drvPath (paths ++ built)) "ci.toml: no gate builds ${name}";

  same =
    list: listed: expected:
    let
      missing = lib.subtractLists listed expected;
      unknown = lib.subtractLists expected listed;
    in
    lib.assertMsg (missing == [ ] && unknown == [ ]) (
      "ci.toml: ${list} misses [${lib.concatStringsSep ", " missing}]"
      + " and has the unknown [${lib.concatStringsSep ", " unknown}]"
    );

  noneOf =
    why: steps:
    lib.assertMsg (steps == [ ]) "ci.toml: ${why} [${lib.concatStringsSep ", " (names steps)}]";
  noneMayFail = noneOf "remove allow_failure, or the deploy passes over a failure of" (
    lib.filter (step: step.allow_failure or false) ci.steps
  );
  noneMaySkip = noneOf "remove when, or the deploy is skipped along with" (
    lib.filter (step: step ? when) needed
  );
in
noneMayFail
&& noneMaySkip
&& distinct
&& lib.all lib.id (lib.mapAttrsToList covered packages)
&& same "the deploy step's needs" deploy.needs gates
