{
  lib,
  ci,
  jobs,
  packages,
}:
let
  stepNamed =
    name:
    lib.findSingle (
      step: step.name == name
    ) (throw "ci.toml has no ${name} step") (throw "ci.toml has two ${name} steps") ci.steps;
  deploy = stepNamed "deploy";
  filters = stepNamed "filters";

  names = map (step: step.name);
  needed = lib.filter (
    step:
    !(lib.elem step.name [
      deploy.name
      filters.name
    ])
  ) ci.steps;
  gates = lib.attrNames jobs ++ names needed;

  shared = lib.intersectLists (names ci.steps) (lib.attrNames jobs);
  namesApart = lib.assertMsg (shared == [ ]) (
    "ci.toml: garimpo refuses a step with the name of a flake check: "
    + lib.concatStringsSep ", " shared
  );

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

  filtersNeverOnPush = lib.assertMsg (
    filters.when.event == [
      "pull_request"
      "workflow_dispatch"
    ]
  ) "ci.toml: filters must run on pull requests and in manual runs, never on a push";
in
noneMayFail
&& noneMaySkip
&& filtersNeverOnPush
&& namesApart
&& distinct
&& lib.all lib.id (lib.mapAttrsToList covered packages)
&& same "the deploy step's needs" deploy.needs gates
